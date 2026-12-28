//! Quitar canciones de la biblioteca y borrarlas del disco
//! (`biblioteca/bajas.rs`).

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tauri::State;

use crate::audio::motor::{Comando, Manejador};
use crate::biblioteca::bajas::{self, Eliminadas, Previa, Quitadas};
use crate::biblioteca::ResumenEscaneo;
use crate::sistema::papelera;
use crate::{bib, bloquear, App, R};

/// Lo que se espera a que el motor suelte los archivos que se van a borrar.
const ESPERA_MOTOR: Duration = Duration::from_secs(2);
const SONDEO_MOTOR: Duration = Duration::from_millis(10);

/// Saca las pistas de la cola y espera a que el motor cierre sus archivos.
fn soltar(motor: &Manejador, rutas: &HashSet<PathBuf>) {
    motor.enviar(Comando::Olvidar(rutas.clone()));
    let inicio = Instant::now();
    while inicio.elapsed() < ESPERA_MOTOR && motor.estado().rutas_cola.is_some_and(|cola| cola.iter().any(|r| rutas.contains(r))) {
        std::thread::sleep(SONDEO_MOTOR);
    }
}

async fn en_segundo_plano<T: Send + 'static>(tarea: impl FnOnce() -> R<T> + Send + 'static) -> R<T> {
    tauri::async_runtime::spawn_blocking(tarea).await.map_err(|e| e.to_string())?
}

/// Quita estas pistas de la biblioteca sin tocar sus archivos.
#[tauri::command]
pub async fn biblioteca_quitar(app: State<'_, App>, ids: Vec<i64>) -> R<()> {
    let (b, motor) = (app.biblioteca.clone(), app.motor.manejador());
    en_segundo_plano(move || {
        let rutas = bloquear(&b).quitar(&ids)?;
        motor.enviar(Comando::Olvidar(rutas.into_iter().map(PathBuf::from).collect()));
        crate::enviar_albumes(&motor, &b);
        Ok(())
    })
    .await
}

#[tauri::command]
pub fn biblioteca_quitadas(app: State<'_, App>) -> R<Vec<Quitadas>> {
    bib(&app).quitadas()
}

/// Devuelve a la biblioteca lo quitado de un álbum.
#[tauri::command]
pub async fn biblioteca_recuperar(app: State<'_, App>, artista: String, album: String) -> R<ResumenEscaneo> {
    let (b, motor) = (app.biblioteca.clone(), app.motor.manejador());
    en_segundo_plano(move || {
        let r = bajas::recuperar(&b, &artista, &album)?;
        crate::enviar_albumes(&motor, &b);
        Ok(r)
    })
    .await
}

/// Qué se irá del disco, para confirmarlo.
#[tauri::command]
pub async fn eliminar_preparar(app: State<'_, App>, ids: Vec<i64>) -> R<Previa> {
    let b = app.biblioteca.clone();
    en_segundo_plano(move || bajas::preparar(&b, &ids)).await
}

/// Borra las pistas de `rutas` (las que dio `eliminar_preparar`): a la
/// Papelera o, con `definitivo`, para siempre.
#[tauri::command]
pub async fn eliminar(ventana: tauri::Window, app: State<'_, App>, rutas: Vec<String>, definitivo: bool) -> R<Eliminadas> {
    let (b, motor) = (app.biblioteca.clone(), app.motor.manejador());
    let duena = duena(&ventana);
    en_segundo_plano(move || {
        let a_la_papelera = |ruta: &std::path::Path| papelera::enviar(ruta, duena);
        let r = bajas::eliminar(&b, &rutas, |r| soltar(&motor, r), if definitivo { None } else { Some(&a_la_papelera) })?;
        if r.canciones > 0 {
            crate::enviar_albumes(&motor, &b);
        }
        Ok(r)
    })
    .await
}

/// La ventana, como la pide `papelera::enviar`.
fn duena(_ventana: &tauri::Window) -> isize {
    #[cfg(windows)]
    let duena = _ventana.hwnd().map_or(0, |h| h.0 as isize);
    #[cfg(not(windows))]
    let duena = 0;
    duena
}
