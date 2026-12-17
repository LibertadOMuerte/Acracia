//! Volumen por hardware del DAC (§4e), el atenuador del reproductor y
//! ReplayGain por el volumen del DAC. Lo que pasa mientras suena (ReplayGain
//! antes de cada pista, recordar el nivel y restaurarlo si el DAC vuelve) lo
//! hace el motor; aquí solo están las órdenes de la interfaz.

use tauri::State;

use crate::audio::motor::{Comando, InfoReplayGain};
use crate::audio::replaygain;
use crate::audio::volumen::{self, cambiar, Cambio, Volumen};
use crate::{bib, poner_ajuste_json, App, R};

/// El atenuador va en décimas de dB.
const PASOS_ATENUADOR_POR_DB: f64 = 10.0;
/// Espera a que el motor publique el ReplayGain nuevo: tantas veces, con
/// esta pausa.
const ESPERAS_REPLAYGAIN: usize = 40;
const PAUSA_REPLAYGAIN: std::time::Duration = std::time::Duration::from_millis(5);

/// El motor apunta el volumen leído si es del propio DAC (por hardware).
fn visto(app: &App, dispositivo: &str, v: &Volumen) {
    if v.hardware {
        app.motor.enviar(Comando::VolumenVisto { dispositivo: dispositivo.to_string(), nivel: v.nivel });
    }
}

/// Atenuador del reproductor (dB, ≤ 0): se guarda y el motor lo aplica
/// solo con la salida en compartido (en exclusivo las muestras no se
/// tocan). El estado dice si se aplica (`salida_compartida`).
#[tauri::command]
pub fn atenuador_definir(app: State<'_, App>, db: f64) -> R<f64> {
    let db = if db.is_finite() { db.clamp(crate::audio::motor::ATENUADOR_MIN_DB, 0.0) } else { 0.0 };
    let db = (db * PASOS_ATENUADOR_POR_DB).round() / PASOS_ATENUADOR_POR_DB;
    bib(&app).poner_ajuste("atenuador_db", &db.to_string())?;
    app.motor.enviar(Comando::Atenuar(db));
    Ok(db)
}

/// Volumen por hardware de la salida elegida (o por qué no lo hay). Se lee
/// del aparato cada vez: si se cambia desde Windows o desde el DAC, la
/// interfaz lo ve.
#[tauri::command]
pub async fn volumen_obtener(app: State<'_, App>) -> R<Volumen> {
    let conectado = app.motor.estado().dac == crate::audio::motor::EstadoDac::Conectado;
    let (dispositivo, enlace) = app.salida_y_enlace();
    let d = dispositivo.clone();
    let v = tauri::async_runtime::spawn_blocking(move || volumen::estado(&d, enlace.as_deref()))
        .await
        .map_err(|e| e.to_string())?;
    if conectado {
        visto(&app, &dispositivo, &v);
    }
    Ok(v)
}

/// Cambia el volumen (`nivel`, en la unidad de `Volumen::nivel`) o el
/// silencio en el propio DAC. Nunca toca las muestras.
#[tauri::command]
pub async fn volumen_definir(app: State<'_, App>, nivel: Option<f64>, silencio: Option<bool>) -> R<Volumen> {
    let (dispositivo, enlace) = app.salida_y_enlace();
    let d = dispositivo.clone();
    let v = tauri::async_runtime::spawn_blocking(move || -> R<Volumen> {
        let enlace = enlace.as_deref();
        let mut v = None;
        if let Some(s) = silencio {
            v = Some(cambiar(&d, enlace, Cambio::Silencio(s))?);
        }
        if let Some(n) = nivel {
            v = Some(cambiar(&d, enlace, Cambio::Nivel(n))?);
        }
        Ok(v.unwrap_or_else(|| volumen::estado(&d, enlace)))
    })
    .await
    .map_err(|e| e.to_string())??;
    visto(&app, &dispositivo, &v);
    Ok(v)
}

/// Con ASIO: qué salida de Windows lleva el volumen del DAC. `id` vacío =
/// automático (por el nombre); `"ninguno"` = no usar ninguna.
#[tauri::command]
pub async fn volumen_enlazar_asio(app: State<'_, App>, id: String) -> R<Volumen> {
    let dispositivo = app.motor.estado().dispositivo;
    let Some(driver) = dispositivo.strip_prefix("asio:") else {
        return Err("La salida elegida no es ASIO".into());
    };
    let enlaces = {
        let b = bib(&app);
        b.poner_enlace_asio(driver, &id)?;
        b.enlaces_asio()
    };
    app.motor.enviar(Comando::EnlacesAsio(enlaces));
    tauri::async_runtime::spawn_blocking(move || volumen::estado(&dispositivo, Some(&id)))
        .await
        .map_err(|e| e.to_string())
}

// ---------- ReplayGain por el volumen del DAC (lo aplica el motor) ----------

#[tauri::command]
pub fn replaygain_obtener(app: State<'_, App>) -> InfoReplayGain {
    app.motor.estado().replaygain
}

/// Enciende/apaga ReplayGain o cambia de modo. Encender toma el volumen de
/// ahora como el del usuario; apagar deja el volumen como esté. Devuelve lo
/// que publica el motor al atenderlo (o lo que había, si tarda).
#[tauri::command]
pub async fn replaygain_definir(app: State<'_, App>, activo: bool, modo: replaygain::Modo) -> R<InfoReplayGain> {
    let ajustes = replaygain::Ajustes { activo, modo };
    poner_ajuste_json(&bib(&app), "replaygain", &ajustes)?;
    app.motor.enviar(Comando::ReplayGain(ajustes));
    let m = app.motor.manejador();
    tauri::async_runtime::spawn_blocking(move || {
        for _ in 0..ESPERAS_REPLAYGAIN {
            let rg = m.estado().replaygain;
            if rg.activo == activo && rg.modo == modo {
                return rg;
            }
            std::thread::sleep(PAUSA_REPLAYGAIN);
        }
        m.estado().replaygain
    })
    .await
    .map_err(|e| e.to_string())
}
