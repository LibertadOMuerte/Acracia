//! Calidad real de las pistas (`biblioteca/calidad.rs`): analizar en segundo
//! plano, ver el progreso y leer los informes guardados.

use tauri::State;

use crate::audio::autenticidad::Espectro;
use crate::biblioteca::calidad::{Estado, Fila};
use crate::{bib, App, R};

/// Analiza estas pistas (toda la biblioteca si no se dice ninguna); con
/// `rehacer`, también las que ya tienen informe.
#[tauri::command]
pub fn calidad_analizar(app: State<'_, App>, ids: Vec<i64>, rehacer: bool) -> R<Estado> {
    app.calidad.empezar(&app.biblioteca, &ids, rehacer)
}

#[tauri::command]
pub fn calidad_estado(app: State<'_, App>) -> Estado {
    app.calidad.estado()
}

#[tauri::command]
pub fn calidad_parar(app: State<'_, App>) {
    app.calidad.parar();
}

/// Informes guardados de estas pistas (todos si no se dice ninguna).
#[tauri::command]
pub async fn calidad_informes(app: State<'_, App>, ids: Vec<i64>) -> R<Vec<Fila>> {
    let biblioteca = app.biblioteca.clone();
    tauri::async_runtime::spawn_blocking(move || crate::bloquear(&biblioteca).informes_calidad(&ids))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn calidad_espectro(app: State<'_, App>, id: i64) -> R<Option<Espectro>> {
    bib(&app).espectro_calidad(id)
}
