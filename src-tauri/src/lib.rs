//! Acracia: arranque de la aplicación y estado compartido. Los comandos que
//! la interfaz (ui/) llama con `invoke` están en `comandos/`, por tema.

pub mod arranque;
pub mod audio;
pub mod autoeq;
pub mod biblioteca;
mod comandos;
pub mod sistema;
pub mod upnp;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tauri::Manager;

use audio::dispositivos;
use audio::formato::OpcionesSalida;
use audio::motor::{Comando, Motor};
use audio::peq;
use biblioteca::Biblioteca;

/// Asignador que cuenta las operaciones de memoria hechas desde el hilo de
/// tiempo real, para poder mostrar que son cero (`audio/tiempo_real.rs`).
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
        e.frecuencia_peq.or(e.frecuencia).unwrap_or(44_100)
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

/// Al abrir el programa: lee los ajustes, arranca el motor y los vigías, y
/// prepara la bandeja y la ventana.
fn preparar(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let datos = app.path().app_data_dir()?;
    let b = Biblioteca::abrir(&datos.join("biblioteca.sqlite3"))?;
    let dispositivo = b
        .ajuste("dispositivo")
        .or_else(|| dispositivos::listar().into_iter().next().map(|d| d.id))
        .unwrap_or_default();
    let config = ajuste_json::<peq::Config>(&b, "peq").saneada();
    let salida = ajuste_json::<OpcionesSalida>(&b, "salida").saneadas();
    // Modo sistema (§6): la salida en compartido y el PEQ apagado.
    let (dispositivo_motor, config_motor) = sistema::interfaz::al_arrancar(&b, &dispositivo, &config);
    arranque::al_arrancar(&b);
    let motor = Motor::iniciar_con(dispositivo_motor, config_motor, salida);
    motor.enviar(Comando::CachePicos(datos.join("picos_reales.txt")));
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
    let biblioteca = Arc::new(Mutex::new(b));
    app.manage(App {
        motor,
        biblioteca,
        peq: Mutex::new(config),
        perfil_b: Mutex::new(None),
        salida: Mutex::new(salida),
        objetivo: Mutex::new(objetivo),
        dir_objetivos,
    });
    // Renderer UPnP/OpenHome (si estaba encendido).
    upnp::interfaz::iniciar(app.handle());
    sistema::interfaz::iniciar(app.handle());
    // Bandeja del sistema. La ventana empieza oculta (tauri.conf.json): se
    // muestra salvo al arrancar con la sesión (`--bandeja`).
    if let Err(e) = arranque::crear_bandeja(app.handle()) {
        eprintln!("No se pudo crear el icono de la bandeja: {e}");
    }
    if !arranque::arranca_en_bandeja() {
        arranque::mostrar(app.handle());
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    use comandos::{biblioteca as cb, objetivos as co, peq as cp, reproduccion as cr, volumen as cv};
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
            // Biblioteca
            cb::carpetas,
            cb::agregar_carpeta,
            cb::quitar_carpeta,
            cb::escanear,
            cb::mb_buscar_album,
            cb::etiquetas_escribir,
            cb::etiquetas_deshacer,
            cb::etiquetas_hay_deshacer,
            cb::pistas,
            cb::portada,
            biblioteca::listas::listas,
            biblioteca::listas::lista_crear,
            biblioteca::listas::lista_renombrar,
            biblioteca::listas::lista_borrar,
            biblioteca::listas::lista_agregar,
            biblioteca::listas::lista_quitar,
            biblioteca::listas::lista_pistas,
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
            // Renderer UPnP
            upnp::interfaz::upnp_estado,
            upnp::interfaz::upnp_definir,
            upnp::interfaz::upnp_portada,
            upnp::interfaz::upnp_cortafuegos,
            upnp::interfaz::upnp_permitir_cortafuegos,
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
                // Antes que el motor: si suena una pista del renderer, la para
                // y se despide de la red.
                upnp::interfaz::al_salir(app);
                if let Some(a) = app.try_state::<App>() {
                    if !a.motor.cerrar(std::time::Duration::from_secs(5)) {
                        eprintln!("El motor no se cerró a tiempo; se sale igualmente.");
                    }
                }
            }
        });
}
