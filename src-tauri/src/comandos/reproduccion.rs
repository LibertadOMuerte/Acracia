//! La ventana, la salida de audio y la reproducción: lo que se manda al
//! motor y lo que se lee de él.

use tauri::{Manager, State};

use crate::audio::{self, dispositivos::Dispositivo, formato::OpcionesSalida, motor::Comando, motor::Estado};
use crate::{bib, bloquear, poner_ajuste_json, sistema, App, R};

/// Título de la ventana (barra de tareas, Alt+Tab) y aviso del icono de la
/// bandeja con lo que suena; vacío, «Acracia».
#[tauri::command]
pub fn ventana_titulo(app: tauri::AppHandle, texto: String) {
    let t: String = texto.trim().chars().take(120).collect();
    let titulo = if t.is_empty() { "Acracia".to_string() } else { format!("{t} · Acracia") };
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_title(&titulo);
    }
    if let Some(b) = app.tray_by_id("principal") {
        // Windows corta el aviso de la bandeja a 127 caracteres.
        let corto: String = titulo.chars().take(127).collect();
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

#[tauri::command]
pub fn elegir_dispositivo(app: State<'_, App>, id: String) -> R<()> {
    bib(&app).poner_ajuste("dispositivo", &id)?;
    // En modo sistema el motor usa esa salida en compartido (§6).
    sistema::interfaz::elegir_dispositivo(&app, &id);
    Ok(())
}

#[tauri::command]
pub fn reproducir(app: State<'_, App>, ids: Vec<i64>, indice: usize) -> R<()> {
    let b = bib(&app);
    let cola = ids.iter().filter_map(|id| b.ruta_de(*id)).collect();
    app.motor.enviar(Comando::Reproducir { cola, indice });
    Ok(())
}

/// Cambia lo que suena detrás de la pista en curso sin cortarla
/// (reproducción aleatoria encendida o apagada a mitad de la cola).
#[tauri::command]
pub fn cambiar_siguientes(app: State<'_, App>, ids: Vec<i64>) -> R<()> {
    let b = bib(&app);
    let rutas = ids.iter().filter_map(|id| b.ruta_de(*id)).collect();
    app.motor.enviar(Comando::CambiarSiguientes(rutas));
    Ok(())
}

/// Pistas elegidas en la biblioteca: se miden ya (preamp automático o
/// protección de picos) por si el usuario las pone.
#[tauri::command]
pub fn preanalizar(app: State<'_, App>, ids: Vec<i64>) -> R<()> {
    let b = bib(&app);
    let rutas = ids.iter().filter_map(|id| b.ruta_de(*id)).collect();
    app.motor.enviar(Comando::Preanalizar(rutas));
    Ok(())
}

#[tauri::command]
pub fn pausar(app: State<'_, App>) {
    app.motor.enviar(Comando::Pausar);
}

#[tauri::command]
pub fn continuar(app: State<'_, App>) {
    app.motor.enviar(Comando::Continuar);
}

#[tauri::command]
pub fn detener(app: State<'_, App>) {
    app.motor.enviar(Comando::Detener);
}

#[tauri::command]
pub fn siguiente(app: State<'_, App>) {
    app.motor.enviar(Comando::Siguiente);
}

#[tauri::command]
pub fn anterior(app: State<'_, App>) {
    app.motor.enviar(Comando::Anterior);
}

#[tauri::command]
pub fn buscar(app: State<'_, App>, segundos: f64) {
    app.motor.enviar(Comando::Buscar(segundos));
}

#[tauri::command]
pub fn estado(app: State<'_, App>) -> Estado {
    app.motor.estado()
}

/// Nivel de cada canal desde la última lectura, para el medidor L/R:
/// `[pico_izq, pico_der, rms_izq, rms_der]` (1.0 = 0 dBFS).
#[tauri::command]
pub fn niveles() -> [f32; 4] {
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
        for _ in 0..40 {
            if m.estado().reproduccion == audio::motor::Reproduccion::Detenido {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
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
