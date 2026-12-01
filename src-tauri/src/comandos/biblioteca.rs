//! Carpetas de música, escaneo, pistas y portadas, y la corrección de
//! etiquetas con MusicBrainz (`biblioteca/etiquetas.rs`). Las listas de
//! reproducción están en `biblioteca/listas.rs`.

use tauri::{Manager, State};
use tauri_plugin_dialog::DialogExt;

use crate::biblioteca::{self, Pista, ResumenEscaneo};
use crate::{bib, App, R};

#[tauri::command]
pub fn carpetas(app: State<'_, App>) -> R<Vec<String>> {
    Ok(bib(&app).carpetas())
}

#[tauri::command]
pub async fn agregar_carpeta(ventana: tauri::Window, app: State<'_, App>) -> R<Option<String>> {
    let elegida = ventana.dialog().file().set_title("Carpeta de música").blocking_pick_folder();
    let Some(ruta) = elegida.and_then(|r| r.into_path().ok()) else { return Ok(None) };
    let ruta = ruta.to_string_lossy().into_owned();
    bib(&app).agregar_carpeta(&ruta)?;
    Ok(Some(ruta))
}

#[tauri::command]
pub fn quitar_carpeta(app: State<'_, App>, ruta: String) -> R<()> {
    bib(&app).quitar_carpeta(&ruta)
}

#[tauri::command]
pub async fn escanear(app: State<'_, App>) -> R<ResumenEscaneo> {
    let b = app.biblioteca.clone();
    tauri::async_runtime::spawn_blocking(move || biblioteca::escanear_sin_bloquear(&b))
        .await
        .map_err(|e| e.to_string())?
}

/// Tras cambiar etiquetas: vuelve a leer la biblioteca para que se vean.
fn releer(b: &std::sync::Mutex<biblioteca::Biblioteca>) {
    if let Err(e) = biblioteca::escanear_sin_bloquear(b) {
        eprintln!("biblioteca: no se pudo releer tras cambiar etiquetas: {e}");
    }
}

// ---------- álbumes partidos: MusicBrainz y escritura de etiquetas (biblioteca/etiquetas.rs) ----------

fn registro_etiquetas(h: &tauri::AppHandle) -> R<std::path::PathBuf> {
    Ok(h.path().app_data_dir().map_err(|e| e.to_string())?.join("etiquetas_anteriores.json"))
}

/// Busca en MusicBrainz el lanzamiento que contiene estas pistas.
#[tauri::command]
pub async fn mb_buscar_album(artista: String, albumes: Vec<String>, titulos: Vec<String>) -> R<Option<biblioteca::etiquetas::Lanzamiento>> {
    tauri::async_runtime::spawn_blocking(move || biblioteca::etiquetas::buscar(&artista, &albumes, &titulos))
        .await
        .map_err(|e| e.to_string())?
}

/// Escribe las etiquetas corregidas (guardando antes las que había) y relee la biblioteca.
#[tauri::command]
pub async fn etiquetas_escribir(h: tauri::AppHandle, app: State<'_, App>, cambios: Vec<biblioteca::etiquetas::Cambio>) -> R<biblioteca::etiquetas::Resultado> {
    let registro = registro_etiquetas(&h)?;
    let b = app.biblioteca.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let r = biblioteca::etiquetas::escribir(&cambios, &registro);
        if r.escritos > 0 {
            releer(&b);
        }
        r
    })
    .await
    .map_err(|e| e.to_string())
}

/// Devuelve los archivos del último cambio a como estaban.
#[tauri::command]
pub async fn etiquetas_deshacer(h: tauri::AppHandle, app: State<'_, App>) -> R<biblioteca::etiquetas::Resultado> {
    let registro = registro_etiquetas(&h)?;
    let b = app.biblioteca.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let r = biblioteca::etiquetas::deshacer(&registro);
        if r.escritos > 0 {
            releer(&b);
        }
        r
    })
    .await
    .map_err(|e| e.to_string())
}

/// Cuántos archivos cambió el último lote que se puede deshacer (0 = nada).
#[tauri::command]
pub fn etiquetas_hay_deshacer(h: tauri::AppHandle) -> R<usize> {
    Ok(biblioteca::etiquetas::hay_deshacer(&registro_etiquetas(&h)?))
}

#[tauri::command]
pub fn pistas(app: State<'_, App>) -> R<Vec<Pista>> {
    Ok(bib(&app).pistas())
}

#[tauri::command]
pub async fn portada(app: State<'_, App>, id: i64) -> R<Option<String>> {
    let ruta = bib(&app).ruta_de(id);
    Ok(match ruta {
        Some(r) => tauri::async_runtime::spawn_blocking(move || biblioteca::portada(&r)).await.ok().flatten(),
        None => None,
    })
}
