//! Comandos del PEQ: aplicar la EQ, la comparación A/B, importar y
//! exportar perfiles, la medida de los auriculares y los presets.

use tauri::State;

use super::archivos;
use crate::audio::{self, motor::Comando, motor::PreampAuto, peq};
use crate::biblioteca::Biblioteca;
use crate::{ajuste_json, bib, bloquear, poner_ajuste_json, sistema, App, FRECUENCIA_POR_DEFECTO, R};

/// Curvas de la gráfica: puntos logarítmicos de 20 Hz a 22 kHz, o hasta
/// casi Nyquist si la frecuencia es más baja.
const PUNTOS_CURVA: usize = 360;
const CURVA_DESDE_HZ: f64 = 20.0;
const CURVA_HASTA_HZ: f64 = 22_000.0;
const CURVA_FRACCION_FS: f64 = 0.499;
/// Al importar, diferencia entre los filtros Cookbook y los analógicos:
/// de 20 Hz a 20 kHz (tres décadas) en tantos pasos, a 44,1 kHz.
const COMPARACION_PASOS: usize = 400;
const COMPARACION_RANGO: f64 = 1000.0;
const COMPARACION_FS: f64 = 44_100.0;
/// Tamaño máximo de un perfil importado y de una medida.
const PERFIL_MAX_BYTES: u64 = 4 << 20;
const MEDIDA_MAX_BYTES: u64 = 16 << 20;

/// Lo que la interfaz necesita para dibujar el PEQ: la configuración y la
/// respuesta real de los filtros a la frecuencia de muestreo en uso.
#[derive(serde::Serialize)]
pub struct VistaPeq {
    config: peq::Config,
    frecuencia_muestreo: u32,
    preamp_efectivo: f64,
    /// Preamp automático medido por el motor para lo que suena (pico real
    /// de la pista con la EQ), si es de esta configuración.
    preamp_auto: Option<PreampAuto>,
    pub(crate) frecuencias: Vec<f64>,
    bandas_db: Vec<Vec<f64>>,
    total_db: Vec<f64>,
    /// Respuesta real del FIR de la curva gráfica, si hay una.
    grafica_db: Option<Vec<f64>>,
    /// Respuesta medida de los auriculares y la misma con la EQ (0 dB a
    /// 1 kHz; `null` fuera del rango medido).
    medida_db: Option<Vec<Option<f64>>>,
    medida_eq_db: Option<Vec<Option<f64>>>,
    /// Curva objetivo elegida (0 dB a 1 kHz; `null` fuera de su rango).
    pub(crate) objetivo_db: Option<Vec<Option<f64>>>,
    /// Nivel de escucha que deja esta configuración (ver `Config::nivel_db`).
    nivel_db: f64,
    /// Perfiles de escucha: el nombre del perfil de la salida en uso y la
    /// salida (`None` si no se recuerdan).
    perfil: Option<super::escucha::PerfilActivo>,
}

/// Resultado de importar un perfil de otro programa.
#[derive(serde::Serialize)]
pub struct Importacion {
    formato: String,
    nombre: String,
    avisos: Vec<String>,
    /// Perfil de Poweramp: se puede elegir cómo suenan las bandas.
    elegir_filtros: bool,
    /// Mayor diferencia entre sonar como en Poweramp y la curva analógica,
    /// a 44.1 kHz hasta 20 kHz: (dB, Hz).
    diferencia_cookbook: Option<(f64, f64)>,
    vista: VistaPeq,
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct Preset {
    pub(crate) nombre: String,
    pub(crate) config: peq::Config,
}

pub(crate) fn vista_peq(app: &App, config: peq::Config) -> VistaPeq {
    let estado = app.motor.estado();
    // Las curvas, a la frecuencia a la que trabaja el PEQ (la de salida si
    // se remuestrea hacia arriba).
    let fs = estado.frecuencia_peq.or(estado.frecuencia).unwrap_or(FRECUENCIA_POR_DEFECTO);
    // Preamp automático: el que mide el motor para la pista. Si la
    // configuración acaba de cambiar y aún no la ha medido, el motor
    // mantiene el que sonaba hasta tener la medida: es lo que se muestra.
    let auto = estado.preamp_auto.filter(|_| config.preamp_auto && config.activado && !config.plana());
    let mismo = auto.as_ref().is_some_and(|a| a.firma == format!("{:x}", audio::pico::firma(&config)));
    let auto_db = auto.as_ref().filter(|_| mismo || estado.reproduccion != audio::motor::Reproduccion::Detenido).map(|a| a.db);
    let hasta = CURVA_HASTA_HZ.min(CURVA_FRACCION_FS * fs as f64);
    let frecuencias: Vec<f64> = (0..PUNTOS_CURVA)
        .map(|i| CURVA_DESDE_HZ * (hasta / CURVA_DESDE_HZ).powf(i as f64 / (PUNTOS_CURVA - 1) as f64))
        .collect();
    let (bandas_db, total_db) = config.curvas(fs as f64, &frecuencias);
    let grafica_db = config.curva_grafica(fs as f64, &frecuencias);
    let (medida_db, medida_eq_db) = match &config.medida {
        Some(m) => {
            let (a, b) = m.curvas(&frecuencias, &config.respuesta_db(fs as f64, &frecuencias));
            (Some(a), Some(b))
        }
        None => (None, None),
    };
    let objetivo_db = Some(bloquear(&app.objetivo)).and_then(|o| o.as_ref().map(|o| o.relativa(&frecuencias)));
    VistaPeq {
        perfil: super::escucha::activo(app),
        objetivo_db,
        nivel_db: config.nivel_db_con(fs as f64, auto_db),
        medida_db,
        medida_eq_db,
        grafica_db,
        preamp_efectivo: config.preamp_con(fs as f64, auto_db),
        preamp_auto: auto.filter(|_| mismo),
        frecuencia_muestreo: fs,
        frecuencias,
        bandas_db,
        total_db,
        config,
    }
}

fn presets_guardados(b: &Biblioteca) -> Vec<Preset> {
    ajuste_json(b, "peq_presets")
}

#[tauri::command]
pub fn peq_obtener(app: State<'_, App>) -> R<VistaPeq> {
    let config = app.peq_actual();
    Ok(vista_peq(&app, config))
}

/// Aplica la configuración al motor. `guardar` la deja además como ajuste
/// persistente (la interfaz lo pide al soltar un control, no en cada paso de
/// un arrastre).
#[tauri::command]
pub fn peq_definir(app: State<'_, App>, config: peq::Config, guardar: bool) -> R<VistaPeq> {
    aplicar_peq(&app, config, guardar)
}

pub(crate) fn aplicar_peq(app: &App, config: peq::Config, guardar: bool) -> R<VistaPeq> {
    let config = config.saneada();
    *bloquear(&app.peq) = config.clone();
    enviar_peq(app, &config);
    if guardar {
        guardar_peq(app, &config)?;
    }
    Ok(vista_peq(app, config))
}

/// Deja la EQ guardada: la de siempre y la de la salida en uso (perfiles
/// de escucha).
pub(crate) fn guardar_peq(app: &App, config: &peq::Config) -> R<()> {
    // Orden de los cerrojos: primero los perfiles, después la biblioteca.
    let mut e = bloquear(&app.escucha);
    let b = bib(app);
    poner_ajuste_json(&b, "peq", config)?;
    if e.recordar(config) {
        e.guardar(&b)?;
    }
    Ok(())
}

/// Manda la EQ al motor y, en modo sistema, a Equalizer APO (el motor la
/// recibe apagada: nunca suenan las dos, §6).
pub(crate) fn enviar_peq(app: &App, config: &peq::Config) {
    app.motor.enviar(Comando::Peq(sistema::interfaz::para_motor(config)));
    sistema::interfaz::al_cambiar_peq(config);
}

/// Comparación A/B del PEQ con el volumen igualado: `a` (el PEQ) / `b`
/// (el perfil B, o la fuente sin EQ) eligen qué suena; `null` la termina.
/// El estado (lado, ganancias, sonoridad) llega por `estado().comparacion`.
#[tauri::command]
pub fn peq_comparar(app: State<'_, App>, lado: Option<peq::Lado>) {
    // En modo sistema la EQ la aplica APO: el reproductor no puede compararla.
    if lado.is_some() && sistema::interfaz::activo() {
        return;
    }
    app.motor.enviar(Comando::Comparar(lado));
}

/// Perfil del lado B de la comparación A/B (`null`: la fuente sin EQ).
/// Devuelve su vista (curvas) para dibujarla junto a la del PEQ.
#[tauri::command]
pub fn peq_perfil_b(app: State<'_, App>, config: Option<peq::Config>) -> R<Option<VistaPeq>> {
    let config = config.map(|c| peq::Config { activado: true, medida: None, ..c.saneada() });
    *bloquear(&app.perfil_b) = config.clone();
    app.motor.enviar(Comando::PerfilB(config.clone()));
    Ok(config.map(|c| vista_peq(&app, c)))
}

/// Intercambia los perfiles de la comparación: el B pasa a ser el PEQ (y
/// se guarda) y el que había pasa a B, sin cortar lo que suena. La medida
/// de los auriculares se queda en el PEQ. Devuelve las vistas del PEQ nuevo
/// y del B nuevo.
#[tauri::command]
pub fn peq_intercambiar(app: State<'_, App>) -> R<(VistaPeq, VistaPeq)> {
    let (a, b) = {
        let mut a = bloquear(&app.peq);
        let mut b = bloquear(&app.perfil_b);
        let Some(nuevo_a) = b.clone() else {
            return Err("No hay un perfil B que intercambiar".into());
        };
        let nuevo_a = peq::Config { medida: a.medida.clone(), ..nuevo_a };
        let nuevo_b = peq::Config { medida: None, ..a.clone() };
        *a = nuevo_a.clone();
        *b = Some(nuevo_b.clone());
        (nuevo_a, nuevo_b)
    };
    app.motor.enviar(Comando::Intercambiar);
    // Por si el motor no tenía la comparación en marcha: quedan igual.
    enviar_peq(&app, &a);
    app.motor.enviar(Comando::PerfilB(Some(b.clone())));
    guardar_peq(&app, &a)?;
    Ok((vista_peq(&app, a), vista_peq(&app, b)))
}

/// Lo que dejaría una configuración (curvas y nivel), sin aplicarla: la
/// interfaz lo usa para avisar antes de un salto grande de volumen.
#[tauri::command]
pub fn peq_previsualizar(app: State<'_, App>, config: peq::Config) -> VistaPeq {
    vista_peq(&app, config.saneada())
}

/// Importa un perfil de Equalizer APO, Wavelet/AutoEq o Poweramp (el
/// formato se detecta solo). No lo aplica: la interfaz comprueba antes el
/// salto de volumen y lo aplica con `peq_definir`. `ruta` vacía abre el
/// selector de archivos.
#[tauri::command]
pub async fn peq_importar(ventana: tauri::Window, app: State<'_, App>, ruta: Option<String>) -> R<Option<Importacion>> {
    let abrir = archivos::Abrir {
        titulo: "Importar perfil de ecualización",
        filtro: ("Perfiles de EQ (APO, Wavelet, Poweramp)", &["txt", "json", "cfg", "conf"]),
        max_bytes: PERFIL_MAX_BYTES,
        que: "un perfil de EQ",
    };
    let Some((nombre, texto)) = archivos::leer(&ventana, ruta, &abrir)? else { return Ok(None) };
    let mut importado = audio::perfiles::importar(&texto, &nombre)?;
    // La medida de los auriculares no es parte del perfil importado: se
    // conserva.
    importado.config.medida = bloquear(&app.peq).medida.clone();
    Ok(Some(preparar_importacion(&app, importado, nombre).await?))
}

/// Resultado de exportar la EQ.
#[derive(serde::Serialize)]
pub struct Exportacion {
    ruta: String,
    archivo: String,
    formato: String,
    resumen: String,
    avisos: Vec<String>,
}

/// Nombre con el que se propone el archivo (y el preset de Poweramp): el
/// que da la interfaz (el del perfil o preset cargado) o el de la medida de
/// los auriculares, sin extensión ni el sufijo de otra exportación.
fn nombre_exportacion(nombre: &str, config: &peq::Config) -> String {
    let mut n = nombre.trim().to_string();
    if n.is_empty() {
        n = config.medida.as_ref().map(|m| m.nombre.clone()).unwrap_or_default();
    }
    if let Some((base, ext)) = n.rsplit_once('.') {
        if ["txt", "json", "csv", "cfg", "conf"].contains(&ext.to_ascii_lowercase().as_str()) {
            n = base.to_string();
        }
    }
    for sufijo in [" (AutoEQ)", " ParametricEQ", " FixedBandEQ", " GraphicEQ", " Graphic Filters", " Filters", " Poweramp"] {
        if n.len() > sufijo.len() && n.to_ascii_lowercase().ends_with(&sufijo.to_ascii_lowercase()) {
            n.truncate(n.len() - sufijo.len());
        }
    }
    let n: String = n.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c }).collect();
    let n = n.trim().trim_end_matches('.').to_string();
    if n.is_empty() { "EQ".into() } else { n }
}

/// Exporta la EQ para squig.link / Equalizer APO, Wavelet o Poweramp:
/// prepara el archivo, pregunta dónde guardarlo y lo escribe. `None` si se
/// cancela. `config` es la que se ve en la interfaz.
#[tauri::command]
pub async fn peq_exportar(
    ventana: tauri::Window,
    app: State<'_, App>,
    config: peq::Config,
    destino: audio::exportacion::Destino,
    nombre: Option<String>,
) -> R<Option<Exportacion>> {
    // La respuesta real (curva de Wavelet), a la frecuencia a la que trabaja
    // el PEQ, como la gráfica.
    let fs = f64::from(app.frecuencia_peq());
    let base = nombre_exportacion(nombre.as_deref().unwrap_or(""), &config);
    // El FIR de una curva gráfica puede tardar unas décimas en diseñarse.
    let exportado = tauri::async_runtime::spawn_blocking({
        let base = base.clone();
        move || audio::exportacion::exportar(&config, destino, fs, &base)
    })
    .await
    .map_err(|e| e.to_string())??;
    let ext = destino.extension();
    let filtro = if ext == "json" { "Preset de Poweramp (json)" } else { "Texto (txt)" };
    let titulo = format!("Exportar la EQ para {}", destino.nombre());
    let propuesto = format!("{base} {}.{ext}", destino.sufijo());
    let Some(ruta) = archivos::elegir_destino(&ventana, &titulo, &propuesto, &[(filtro, ext)]) else { return Ok(None) };
    archivos::escribir(&ruta, &exportado.texto)?;
    Ok(Some(Exportacion {
        archivo: archivos::nombre_de(&ruta),
        ruta: ruta.display().to_string(),
        formato: destino.nombre().into(),
        resumen: exportado.resumen,
        avisos: exportado.avisos,
    }))
}

/// Lo común a importar un perfil (de un archivo o de AutoEQ): diseña el
/// FIR fuera del hilo del motor, mide la diferencia Cookbook si hace falta
/// y prepara la vista. No aplica nada.
pub(crate) async fn preparar_importacion(app: &App, importado: audio::perfiles::Importado, nombre: String) -> R<Importacion> {
    // El diseño del FIR puede tardar unas décimas a frecuencias altas: se
    // hace aquí (queda en caché) y no en el hilo del motor.
    let config = tauri::async_runtime::spawn_blocking({
        let config = importado.config.clone();
        // A la frecuencia a la que trabaja el PEQ (la de salida si se
        // remuestrea o sobremuestrea): la misma con la que la pedirá el
        // motor, para que la encuentre hecha.
        let fs = f64::from(app.frecuencia_peq());
        move || {
            config.realce_maximo(fs);
            config
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    let diferencia_cookbook = importado.elegir_filtros.then(|| {
        let frecuencias: Vec<f64> =
            (0..=COMPARACION_PASOS).map(|i| CURVA_DESDE_HZ * COMPARACION_RANGO.powf(i as f64 / COMPARACION_PASOS as f64)).collect();
        let mut c = config.clone();
        c.filtros = peq::Filtros::Analogicos;
        let analogica = c.respuesta_db(COMPARACION_FS, &frecuencias);
        c.filtros = peq::Filtros::Cookbook;
        let cookbook = c.respuesta_db(COMPARACION_FS, &frecuencias);
        frecuencias.iter().zip(analogica.iter().zip(&cookbook)).map(|(&f, (a, b))| (b - a, f)).fold((0.0f64, 0.0f64), |m, d| if d.0.abs() > m.0.abs() { d } else { m })
    });
    let vista = vista_peq(app, config.saneada());
    Ok(Importacion {
        formato: importado.formato,
        nombre,
        avisos: importado.avisos,
        elegir_filtros: importado.elegir_filtros,
        diferencia_cookbook,
        vista,
    })
}

/// Carga la respuesta en frecuencia medida de los auriculares (dos
/// columnas frecuencia/dB) en la configuración actual, para ver cómo queda
/// con la EQ. `ruta` vacía abre el selector de archivos.
#[tauri::command]
pub async fn peq_cargar_medida(ventana: tauri::Window, app: State<'_, App>, ruta: Option<String>) -> R<Option<VistaPeq>> {
    let abrir = archivos::Abrir {
        titulo: "Respuesta en frecuencia de los auriculares",
        filtro: ("Medidas (txt, csv)", &["txt", "csv", "frd", "dat"]),
        max_bytes: MEDIDA_MAX_BYTES,
        que: "una medida",
    };
    let Some((nombre, texto)) = archivos::leer(&ventana, ruta, &abrir)? else { return Ok(None) };
    let medida = audio::perfiles::leer_medida(&texto, &nombre)?;
    let mut config = app.peq_actual();
    config.medida = Some(medida);
    Ok(Some(aplicar_peq(&app, config, true)?))
}

#[tauri::command]
pub fn peq_presets(app: State<'_, App>) -> R<Vec<Preset>> {
    Ok(presets_guardados(&bib(&app)))
}

#[tauri::command]
pub fn peq_guardar_preset(app: State<'_, App>, nombre: String) -> R<Vec<Preset>> {
    let nombre = nombre.trim().to_string();
    if nombre.is_empty() {
        return Err("Escribe un nombre para el preset".into());
    }
    let config = app.peq_actual();
    let b = bib(&app);
    let mut lista = presets_guardados(&b);
    lista.retain(|p| p.nombre != nombre);
    lista.push(Preset { nombre, config });
    lista.sort_by_key(|p| p.nombre.to_lowercase());
    poner_ajuste_json(&b, "peq_presets", &lista)?;
    Ok(lista)
}

#[tauri::command]
pub fn peq_borrar_preset(app: State<'_, App>, nombre: String) -> R<Vec<Preset>> {
    let b = bib(&app);
    let mut lista = presets_guardados(&b);
    lista.retain(|p| p.nombre != nombre);
    poner_ajuste_json(&b, "peq_presets", &lista)?;
    Ok(lista)
}
