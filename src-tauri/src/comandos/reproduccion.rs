//! La ventana, la salida de audio y la reproducción: lo que se manda al
//! motor y lo que se lee de él.

use tauri::{Manager, State};

use crate::audio::{self, dispositivos::Dispositivo, formato::OpcionesSalida, motor::Comando, motor::Estado};
use crate::{bib, bloquear, poner_ajuste_json, App, R};

/// Letras como máximo de lo que suena en el título de la ventana.
const TITULO_MAX_LETRAS: usize = 120;
/// Windows corta el aviso del icono de la bandeja a 127 caracteres.
const AVISO_BANDEJA_MAX_LETRAS: usize = 127;

/// Título de la ventana (barra de tareas, Alt+Tab) y aviso del icono de la
/// bandeja con lo que suena; vacío, «Acracia».
#[tauri::command]
pub fn ventana_titulo(app: tauri::AppHandle, texto: String) {
    let t: String = texto.trim().chars().take(TITULO_MAX_LETRAS).collect();
    let titulo = if t.is_empty() { "Acracia".to_string() } else { format!("{t} · Acracia") };
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_title(&titulo);
    }
    if let Some(b) = app.tray_by_id("principal") {
        let corto: String = titulo.chars().take(AVISO_BANDEJA_MAX_LETRAS).collect();
        let _ = b.set_tooltip(Some(corto));
    }
}

/// Pantalla completa para el reposo (el disco girando). Al entrar solo se pone si la ventana
/// está en primer plano y no lo estaba ya; devuelve si la cambió, para quitarla solo en ese caso.
#[tauri::command]
pub fn pantalla_completa(app: tauri::AppHandle, si: bool) -> bool {
    let Some(w) = app.get_webview_window("main") else { return false };
    if si {
        let enfocada = w.is_focused().unwrap_or(false);
        let ya = w.is_fullscreen().unwrap_or(false);
        let minimizada = w.is_minimized().unwrap_or(false);
        if !enfocada || ya || minimizada {
            return false;
        }
        w.set_fullscreen(true).is_ok()
    } else {
        w.set_fullscreen(false).is_ok()
    }
}

#[tauri::command]
pub async fn listar_dispositivos() -> Vec<Dispositivo> {
    tauri::async_runtime::spawn_blocking(audio::dispositivos::listar).await.unwrap_or_default()
}

/// Elige la salida. `nombre` y `api` (los de la lista) se guardan con su
/// perfil de escucha: la salida trae su propia EQ.
#[tauri::command]
pub async fn elegir_dispositivo(handle: tauri::AppHandle, id: String, nombre: Option<String>, api: Option<String>) -> R<()> {
    // Puede consultar Windows (salida predeterminada, Equalizer APO): fuera
    // del hilo de la interfaz.
    tauri::async_runtime::spawn_blocking(move || {
        let app = handle.state::<App>();
        bib(&app).poner_ajuste("dispositivo", &id)?;
        // En modo sistema el motor usa esa salida en compartido (§6).
        super::escucha::elegir_salida(&app, Some(&handle), &id, nombre, api)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn reproducir(app: State<'_, App>, ids: Vec<i64>, indice: usize) -> R<()> {
    if indice >= ids.len() {
        return Err("La pista elegida no está en la cola.".into());
    }
    let cola = bib(&app).rutas_de(&ids)?;
    app.motor.intentar_enviar(Comando::Reproducir { cola, indice })
}

/// Cambia lo que suena detrás de la pista en curso sin cortarla
/// (reproducción aleatoria encendida o apagada a mitad de la cola).
#[tauri::command]
pub fn cambiar_siguientes(app: State<'_, App>, ids: Vec<i64>) -> R<()> {
    let rutas = bib(&app).rutas_de(&ids)?;
    app.motor.intentar_enviar(Comando::CambiarSiguientes(rutas))
}

/// Pistas elegidas en la biblioteca: se miden ya (preamp automático o
/// protección de picos) por si el usuario las pone.
#[tauri::command]
pub fn preanalizar(app: State<'_, App>, ids: Vec<i64>) -> R<()> {
    let rutas = bib(&app).rutas_de(&ids)?;
    app.motor.intentar_enviar(Comando::Preanalizar(rutas))
}

#[tauri::command]
pub fn pausar(app: State<'_, App>) -> R<()> {
    app.motor.intentar_enviar(Comando::Pausar)
}

#[tauri::command]
pub fn continuar(app: State<'_, App>) -> R<()> {
    app.motor.intentar_enviar(Comando::Continuar)
}

#[tauri::command]
pub fn detener(app: State<'_, App>) -> R<()> {
    app.motor.intentar_enviar(Comando::Detener)
}

#[tauri::command]
pub fn siguiente(app: State<'_, App>) -> R<()> {
    app.motor.intentar_enviar(Comando::Siguiente)
}

#[tauri::command]
pub fn anterior(app: State<'_, App>) -> R<()> {
    app.motor.intentar_enviar(Comando::Anterior)
}

#[tauri::command]
pub fn buscar(app: State<'_, App>, segundos: f64) -> R<()> {
    app.motor.intentar_enviar(Comando::Buscar(segundos))
}

#[tauri::command]
pub fn estado(app: State<'_, App>) -> Estado {
    app.motor.estado()
}

/// Nivel de cada canal desde la última lectura, para el medidor L/R:
/// `[pico_izq, pico_der, rms_izq, rms_der]` (1.0 = 0 dBFS).
#[tauri::command]
pub fn niveles() -> [f32; audio::medidor::VALORES] {
    audio::medidor::tomar()
}

/// Espectro de lo que llega al DAC para el fondo de la gráfica del PEQ:
/// `audio::espectro::BANDAS` niveles en dBFS de 20 Hz a 20 kHz (escala
/// logarítmica). Vacío si no ha sonado nada desde la lectura anterior.
#[tauri::command]
pub fn espectro() -> Vec<f32> {
    audio::espectro::tomar()
}

#[tauri::command]
pub fn salida_obtener(app: State<'_, App>) -> R<OpcionesSalida> {
    Ok(*bloquear(&app.salida))
}

/// Resolución real del DAC y conformado de ruido del dither. Se aplica en
/// marcha (no hace falta reabrir la salida) y queda guardado.
#[tauri::command]
pub fn salida_definir(app: State<'_, App>, opciones: OpcionesSalida) -> R<OpcionesSalida> {
    let opciones = opciones.saneadas();
    *bloquear(&app.salida) = opciones;
    app.motor.enviar(Comando::Salida(opciones));
    poner_ajuste_json(&bib(&app), "salida", &opciones)?;
    Ok(opciones)
}

/// Informe de diagnóstico de la salida elegida (WASAPI o ASIO): detiene la
/// reproducción, prueba el dispositivo frecuencia por frecuencia con
/// silencio digital y devuelve el texto para copiarlo.
#[tauri::command]
pub async fn diagnostico_salida(app: State<'_, App>) -> R<String> {
    app.motor.enviar(Comando::Detener);
    let dispositivo = app.motor.estado().dispositivo;
    let m = app.motor.manejador();
    // La espera, fuera de los hilos de la interfaz.
    tauri::async_runtime::spawn_blocking(move || {
        // Dar tiempo al motor a soltar el dispositivo.
        const COMPROBACIONES: usize = 40;
        const INTERVALO: std::time::Duration = std::time::Duration::from_millis(50);
        for _ in 0..COMPROBACIONES {
            if m.estado().reproduccion == audio::motor::Reproduccion::Detenido {
                break;
            }
            std::thread::sleep(INTERVALO);
        }
        diagnosticar(&dispositivo)
    })
    .await
    .map_err(|e| e.to_string())
}

#[cfg(windows)]
fn diagnosticar(dispositivo: &str) -> String {
    let mut texto = String::new();
    let mut linea = |l: String| {
        texto.push_str(&l);
        texto.push('\n');
    };
    #[cfg(target_pointer_width = "64")]
    if let Some(nombre) = dispositivo.strip_prefix("asio:") {
        linea(format!("Acracia {} · diagnóstico ASIO", env!("CARGO_PKG_VERSION")));
        audio::salida::asio::diagnostico(nombre, &mut linea);
        return texto;
    }
    let Some(id) = dispositivo.strip_prefix("wasapi:").or_else(|| dispositivo.strip_prefix("wasapi-compartido:")) else {
        return format!("El diagnóstico solo existe para las salidas WASAPI y ASIO. Salida elegida: {dispositivo}");
    };
    linea(format!("Acracia {} · diagnóstico WASAPI", env!("CARGO_PKG_VERSION")));
    audio::salida::wasapi::diagnostico(id, &mut linea);
    texto
}

#[cfg(not(windows))]
fn diagnosticar(dispositivo: &str) -> String {
    format!("El diagnóstico solo existe para las salidas WASAPI y ASIO de Windows. Salida elegida: {dispositivo}")
}
