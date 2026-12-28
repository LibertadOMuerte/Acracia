//! Acracia: arranque de la aplicación y estado compartido. Los comandos que
//! la interfaz (ui/) llama con `invoke` están en `comandos/`, por tema.

pub mod arranque;
pub mod audio;
pub mod autoeq;
pub mod biblioteca;
pub mod cache;
mod comandos;
pub mod escucha;
pub mod estadisticas;
pub mod multimedia;
#[cfg(windows)]
pub mod powershell;
pub mod red;
#[cfg(windows)]
pub mod registro;
pub mod sesion;
pub mod sistema;
pub mod tiempo;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tauri::{Emitter, Manager};

use audio::dispositivos;
use audio::formato::OpcionesSalida;
use audio::motor::{Comando, Motor};
use audio::peq;
use biblioteca::Biblioteca;

/// Asignador que cuenta las operaciones de memoria hechas desde el hilo de
/// tiempo real, para poder mostrar que son cero (`audio/tiempo_real.rs`).
/// Frecuencia de muestreo que se supone cuando no suena nada.
pub(crate) const FRECUENCIA_POR_DEFECTO: u32 = 44_100;

#[global_allocator]
static ASIGNADOR: audio::tiempo_real::AsignadorContador = audio::tiempo_real::AsignadorContador;

pub struct App {
    motor: Motor,
    biblioteca: Arc<Mutex<Biblioteca>>,
    peq: Mutex<peq::Config>,
    /// Perfil B de la comparación A/B (`None`: la fuente sin EQ). No se
    /// guarda: es de la sesión.
    perfil_b: Mutex<Option<peq::Config>>,
    salida: Mutex<OpcionesSalida>,
    /// Curva objetivo elegida para la gráfica del PEQ (no toca la señal).
    objetivo: Mutex<Option<audio::objetivos::Objetivo>>,
    /// Carpeta de las curvas objetivo importadas.
    dir_objetivos: std::path::PathBuf,
    /// Carpeta de las miniaturas de las portadas (biblioteca/miniaturas.rs).
    dir_miniaturas: std::path::PathBuf,
    /// Cuánta caché puede usar el programa y dónde está.
    cache: cache::Cache,
    /// Perfiles de escucha: la EQ de cada salida.
    escucha: Mutex<escucha::Escucha>,
    /// Análisis de la calidad real de las pistas, en segundo plano.
    calidad: Arc<biblioteca::calidad::Trabajo>,
    /// Actualiza la biblioteca sola cuando cambian sus carpetas.
    vigia: biblioteca::vigia::Vigia,
}

impl App {
    /// La configuración del PEQ en uso.
    fn peq_actual(&self) -> peq::Config {
        bloquear(&self.peq).clone()
    }

    /// Frecuencia a la que trabaja el PEQ: la de salida si se remuestrea
    /// hacia arriba, si no la de la pista (44,1 kHz si no suena nada). Las
    /// curvas y los FIR se calculan a esta frecuencia.
    fn frecuencia_peq(&self) -> u32 {
        let e = self.motor.estado();
        e.frecuencia_peq.or(e.frecuencia).unwrap_or(FRECUENCIA_POR_DEFECTO)
    }

    /// La salida elegida en el motor y, si es ASIO, la salida de Windows
    /// que lleva su volumen.
    fn salida_y_enlace(&self) -> (String, Option<String>) {
        let dispositivo = self.motor.estado().dispositivo;
        let enlace = bib(self).enlace_asio(&dispositivo);
        (dispositivo, enlace)
    }
}

type R<T> = Result<T, String>;

/// Bloquea un mutex aunque un hilo haya fallado (panic) con él tomado. Lo
/// que guardan (ajustes y la conexión a la base de datos, que deshace sola
/// una transacción a medias) sigue siendo válido, y así un fallo puntual no
/// deja la biblioteca o el PEQ inservibles hasta reiniciar el programa.
pub(crate) fn bloquear<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn bib(app: &App) -> MutexGuard<'_, Biblioteca> {
    bloquear(&app.biblioteca)
}

/// Lee un ajuste guardado en JSON; si falta o no se entiende, el valor por
/// defecto.
fn ajuste_json<T: serde::de::DeserializeOwned + Default>(b: &Biblioteca, clave: &str) -> T {
    b.ajuste(clave).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Guarda un ajuste en JSON.
fn poner_ajuste_json<T: serde::Serialize>(b: &Biblioteca, clave: &str, valor: &T) -> R<()> {
    b.poner_ajuste(clave, &serde_json::to_string(valor).map_err(|e| e.to_string())?)
}

/// Pasa al motor las pistas y álbumes de la biblioteca (preamp por álbum y
/// limpieza de los picos guardados). Lee la tabla de pistas entera: fuera
/// del hilo de la interfaz.
pub(crate) fn enviar_albumes(motor: &audio::motor::Manejador, b: &Mutex<Biblioteca>) {
    match bloquear(b).albumes() {
        Ok(a) => motor.enviar(Comando::Albumes(Arc::new(a))),
        Err(e) => eprintln!("Álbumes de la biblioteca: {e}"),
    }
}

/// Al abrir el programa: lee los ajustes, arranca el motor y los vigías, y
/// prepara la bandeja y la ventana.
fn preparar(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let datos = app.path().app_data_dir()?;
    let b = Biblioteca::abrir(&datos.join("biblioteca.sqlite3"))?;
    // El DAC simulado ya no se ofrece (solo para pruebas): si quedó elegido, la primera salida de verdad.
    let dispositivo = b
        .ajuste("dispositivo")
        .filter(|d| d != dispositivos::ID_SIMULADO || dispositivos::simulado_visible())
        .or_else(|| dispositivos::listar().into_iter().next().map(|d| d.id))
        .unwrap_or_default();
    let config = ajuste_json::<peq::Config>(&b, "peq").saneada();
    // Perfiles de escucha: la salida elegida empieza con su propia EQ, y las
    // de las otras salidas de Windows van también a Equalizer APO.
    let mut escucha = escucha::Escucha::leer(&b);
    let clave = escucha::clave(&dispositivo, b.enlace_asio(&dispositivo).as_deref());
    let config = escucha.arrancar(&escucha::Salida { clave, ..Default::default() }, &config);
    let _ = escucha.guardar(&b);
    sistema::interfaz::fijar_otras(escucha.para_windows());
    let salida = ajuste_json::<OpcionesSalida>(&b, "salida").saneadas();
    // Modo sistema (§6): la salida en compartido y el PEQ apagado.
    let (dispositivo_motor, config_motor) = sistema::interfaz::al_arrancar(&b, &dispositivo, &config);
    arranque::al_arrancar(&b);
    let motor = Motor::iniciar_con(dispositivo_motor, config_motor, salida);
    let ajustes_cache = ajuste_json::<cache::Ajustes>(&b, cache::CLAVE).saneados();
    motor.enviar(Comando::Cache(ajustes_cache));
    let picos = datos.join("picos_reales.txt");
    motor.enviar(Comando::CachePicos(picos.clone()));
    let atenuador = b.ajuste("atenuador_db").and_then(|t| t.parse::<f64>().ok()).unwrap_or(0.0);
    motor.enviar(Comando::Atenuar(atenuador));
    autoeq::iniciar(datos.join("autoeq"));
    let dir_objetivos = datos.join("objetivos");
    let objetivo = b
        .ajuste("curva_objetivo")
        .filter(|id| !id.is_empty())
        .and_then(|id| audio::objetivos::buscar(&dir_objetivos, &id));
    // Volumen del DAC: ReplayGain y la salida de Windows de cada driver ASIO.
    motor.enviar(Comando::ReplayGain(ajuste_json(&b, "replaygain")));
    motor.enviar(Comando::EnlacesAsio(b.enlaces_asio()));
    // La cola de la última vez, en pausa donde iba (no suena sola).
    sesion::retomar(&b, &motor);
    let dir_miniaturas = datos.join("miniaturas");
    let poda = biblioteca::miniaturas::podar_en_segundo_plano(dir_miniaturas.clone(), ajustes_cache.reparto().miniaturas);
    let cache = cache::Cache {
        ajustes: Mutex::new(ajustes_cache),
        rutas: vec![dir_miniaturas.clone(), picos.with_file_name(audio::album::ARCHIVO), picos],
        poda: Some(poda),
    };
    // Fuera de la carpeta de la aplicación, para que nada lo borre (ver estadisticas.rs).
    let dir_estadisticas = app.path().data_dir().map(|d| d.join(estadisticas::CARPETA)).unwrap_or_else(|_| datos.clone());
    let estadisticas = Arc::new(estadisticas::Registro::abrir(&dir_estadisticas, &b));
    let vigia = motor.manejador();
    let biblioteca = Arc::new(Mutex::new(b));
    let (m, b) = (motor.manejador(), biblioteca.clone());
    let _ = std::thread::Builder::new().name("albumes".into()).spawn(move || enviar_albumes(&m, &b));
    sesion::iniciar(vigia, biblioteca.clone(), estadisticas.clone());
    // Lo que cambia en las carpetas de música: a la biblioteca, al motor y a la interfaz.
    let (m, b, ventana) = (motor.manejador(), biblioteca.clone(), app.handle().clone());
    let vigia_carpetas = biblioteca::vigia::iniciar(biblioteca.clone(), move |cambio| {
        if cambio.pistas() {
            enviar_albumes(&m, &b);
        }
        let _ = ventana.emit_to("main", "biblioteca-cambio", cambio);
    });
    app.manage(App {
        motor,
        biblioteca,
        peq: Mutex::new(config),
        perfil_b: Mutex::new(None),
        salida: Mutex::new(salida),
        objetivo: Mutex::new(objetivo),
        dir_objetivos,
        dir_miniaturas,
        cache,
        escucha: Mutex::new(escucha),
        calidad: Arc::default(),
        vigia: vigia_carpetas,
    });
    // Horas escuchadas, primer uso y número de serie (la ventana del logo), aparte de App.
    app.manage(estadisticas);
    sistema::interfaz::iniciar(app.handle());
    // Bandeja del sistema. La ventana empieza oculta (tauri.conf.json): se
    // muestra salvo al arrancar con la sesión (`--bandeja`).
    if let Err(e) = arranque::crear_bandeja(app.handle()) {
        eprintln!("No se pudo crear el icono de la bandeja: {e}");
    }
    if !arranque::arranca_en_bandeja() {
        arranque::mostrar(app.handle());
    }
    // Teclas multimedia y panel de Windows con lo que suena.
    multimedia::iniciar(app.handle());
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    use comandos::{archivo as ca, bajas as cj, biblioteca as cb, cache as ch, calidad as cc, escucha as ce, objetivos as co, peq as cp, reproduccion as cr, volumen as cv};
    // Nombre e icono con que Windows ve el programa (panel multimedia): antes de crear la ventana.
    multimedia::identidad();
    tauri::Builder::default()
        // Una sola instancia: abrir el programa otra vez (o desde el inicio
        // de Windows con él ya abierto) muestra la ventana de la que corre.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| arranque::mostrar(app)))
        .plugin(tauri_plugin_dialog::init())
        .on_window_event(|ventana, evento| {
            // «Al cerrar, seguir en la bandeja»: la X oculta la ventana.
            if let tauri::WindowEvent::CloseRequested { api, .. } = evento {
                if ventana.label() == "main" && arranque::cerrar_a_bandeja() {
                    api.prevent_close();
                    let _ = ventana.hide();
                }
            }
        })
        .setup(preparar)
        .invoke_handler(tauri::generate_handler![
            // Ventana y reproducción
            cr::ventana_titulo,
            cr::pantalla_completa,
            cr::listar_dispositivos,
            cr::elegir_dispositivo,
            cr::reproducir,
            cr::preanalizar,
            cr::cambiar_siguientes,
            cr::pausar,
            cr::continuar,
            cr::detener,
            cr::siguiente,
            cr::anterior,
            cr::buscar,
            cr::estado,
            cr::niveles,
            cr::espectro,
            cr::salida_obtener,
            cr::salida_definir,
            cr::diagnostico_salida,
            // Caché
            ch::cache_obtener,
            ch::cache_definir,
            ch::cache_preamp_entero,
            // Biblioteca
            cb::carpetas,
            cb::agregar_carpeta,
            cb::quitar_carpeta,
            cb::escanear,
            ca::ver_en_carpeta,
            ca::archivo_ficha,
            ca::archivo_medir,
            ca::archivo_dejar_de_medir,
            cj::biblioteca_quitar,
            cj::biblioteca_quitadas,
            cj::biblioteca_recuperar,
            cj::eliminar_preparar,
            cj::eliminar,
            cb::vigilancia_obtener,
            cb::vigilancia_definir,
            cb::mb_buscar_album,
            cb::etiquetas_escribir,
            cb::etiquetas_deshacer,
            cb::etiquetas_hay_deshacer,
            cb::metadatos_consulta,
            cb::metadatos_sin_datos,
            cb::metadatos_buscar,
            cb::metadatos_clave,
            cb::metadatos_poner_clave,
            cb::metadatos_reconocer,
            cb::metadatos_caratula,
            cb::metadatos_escribir,
            cb::metadatos_buscar_discos,
            cb::metadatos_disco,
            cb::pistas,
            cb::portada,
            cb::portada_binaria,
            cb::portada_miniatura,
            biblioteca::listas::listas,
            biblioteca::listas::lista_crear,
            biblioteca::listas::lista_renombrar,
            biblioteca::listas::lista_borrar,
            biblioteca::listas::lista_agregar,
            biblioteca::listas::lista_quitar,
            biblioteca::listas::lista_pistas,
            biblioteca::historial::historial,
            biblioteca::historial::historial_quitar,
            biblioteca::historial::historial_vaciar,
            estadisticas::estadisticas_escucha,
            // Calidad real (FLAC falsos)
            cc::calidad_analizar,
            cc::calidad_estado,
            cc::calidad_parar,
            cc::calidad_informes,
            cc::calidad_espectro,
            // PEQ
            cp::peq_obtener,
            cp::peq_definir,
            cp::peq_importar,
            cp::peq_exportar,
            cp::peq_previsualizar,
            cp::peq_comparar,
            cp::peq_perfil_b,
            cp::peq_intercambiar,
            cp::peq_cargar_medida,
            cp::peq_presets,
            cp::peq_guardar_preset,
            cp::peq_borrar_preset,
            // Perfiles de escucha (la EQ de cada salida)
            ce::peq_nombre,
            ce::escucha_obtener,
            ce::escucha_definir,
            ce::escucha_asignar,
            ce::escucha_auriculares,
            ce::escucha_olvidar,
            autoeq::autoeq_buscar,
            autoeq::autoeq_aplicar,
            autoeq::autoeq_medida,
            // Curvas objetivo y medidas
            co::objetivos_lista,
            co::objetivo_elegir,
            co::objetivo_importar,
            co::objetivo_borrar,
            co::objetivo_desde_eq,
            co::objetivo_editar,
            co::objetivo_exportar,
            co::medida_exportar,
            // Volumen y ReplayGain
            cv::volumen_obtener,
            cv::atenuador_definir,
            cv::volumen_definir,
            cv::volumen_enlazar_asio,
            cv::replaygain_obtener,
            cv::replaygain_definir,
            // Modo sistema (Equalizer APO)
            sistema::interfaz::sistema_estado,
            sistema::interfaz::sistema_definir,
            sistema::interfaz::sistema_abrir,
            sistema::interfaz::sistema_quitar,
            sistema::interfaz::apo_instalar,
            sistema::interfaz::dispositivo_elegido,
            // Arranque con Windows y bandeja
            arranque::arranque_estado,
            arranque::arranque_definir,
            arranque::bandeja_estado,
            arranque::bandeja_mostrar
        ])
        .build(tauri::generate_context!())
        .expect("error al iniciar la aplicación")
        .run(|app, evento| {
            // Al cerrar: soltar el DAC antes de que el proceso termine (Tauri
            // sale sin destruir el motor).
            if let tauri::RunEvent::Exit = evento {
                if let Some(a) = app.try_state::<App>() {
                    // Primero, dónde iba la cola: se retoma al volver a abrir.
                    sesion::guardar(&bib(&a), &a.motor.estado());
                    if !a.motor.cerrar(audio::motor::PLAZO_CIERRE) {
                        eprintln!("El motor no se cerró a tiempo; se sale igualmente.");
                    }
                }
            }
        });
}
