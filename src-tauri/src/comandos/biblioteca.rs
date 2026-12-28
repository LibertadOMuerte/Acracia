//! Carpetas de música, escaneo, pistas y portadas, y la corrección de
//! etiquetas con MusicBrainz (`biblioteca/etiquetas.rs`). Las listas de
//! reproducción están en `biblioteca/listas.rs`.

use tauri::{Manager, State};

use crate::audio::motor::Manejador;
use crate::biblioteca::{self, Pista, ResumenEscaneo};
use crate::{bib, App, R};

/// Lados de las miniaturas del Cover Art Archive: la vista previa de «Datos de la
/// canción» y la que se escribe en las etiquetas (la mediana si falta la grande).
const CARATULA_VISTA_PREVIA_PX: u32 = 250;
const CARATULA_GRANDE_PX: u32 = 1200;
const CARATULA_MEDIANA_PX: u32 = 500;

#[tauri::command]
pub fn carpetas(app: State<'_, App>) -> R<Vec<String>> {
    bib(&app).carpetas()
}

#[tauri::command]
pub async fn agregar_carpeta(ventana: tauri::Window, app: State<'_, App>) -> R<Option<String>> {
    let elegida = super::archivos::dialogo(&ventana).set_title("Carpeta de música").blocking_pick_folder();
    let Some(ruta) = elegida.and_then(|r| r.into_path().ok()) else { return Ok(None) };
    let ruta = ruta.to_string_lossy().into_owned();
    bib(&app).agregar_carpeta(&ruta)?;
    app.vigia.carpetas();
    Ok(Some(ruta))
}

#[tauri::command]
pub fn quitar_carpeta(app: State<'_, App>, ruta: String) -> R<()> {
    bib(&app).quitar_carpeta(&ruta)?;
    app.vigia.carpetas();
    Ok(())
}

/// ¿La biblioteca se actualiza sola al cambiar sus carpetas?
#[tauri::command]
pub fn vigilancia_obtener(app: State<'_, App>) -> bool {
    biblioteca::vigia::activa(&bib(&app))
}

#[tauri::command]
pub fn vigilancia_definir(app: State<'_, App>, activa: bool) -> R<()> {
    biblioteca::vigia::guardar(&bib(&app), activa)?;
    app.vigia.activar(activa);
    Ok(())
}

#[tauri::command]
pub async fn escanear(app: State<'_, App>) -> R<ResumenEscaneo> {
    let b = app.biblioteca.clone();
    let motor = app.motor.manejador();
    tauri::async_runtime::spawn_blocking(move || {
        let r = biblioteca::escanear_sin_bloquear(&b);
        if r.as_ref().is_ok_and(|r| r.hay_cambios()) {
            crate::enviar_albumes(&motor, &b);
        }
        r
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Releer solo las pistas cambiadas incluso cuando el reloj del disco no
/// avanzó, y pasar al motor los álbumes como quedan.
fn releer(motor: &Manejador, b: &std::sync::Mutex<biblioteca::Biblioteca>, mut r: biblioteca::etiquetas::Resultado) -> biblioteca::etiquetas::Resultado {
    if r.actualizadas.is_empty() {
        return r;
    }
    match biblioteca::releer_etiquetas(b, &r.actualizadas) {
        Ok(resumen) => {
            r.errores.extend(resumen.errores);
            crate::enviar_albumes(motor, b);
        }
        Err(e) => r.errores.push(e),
    }
    r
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
    let motor = app.motor.manejador();
    tauri::async_runtime::spawn_blocking(move || {
        let r = biblioteca::etiquetas::escribir(&cambios, &registro);
        releer(&motor, &b, r)
    })
    .await
    .map_err(|e| e.to_string())
}

/// Devuelve los archivos del último cambio a como estaban.
#[tauri::command]
pub async fn etiquetas_deshacer(h: tauri::AppHandle, app: State<'_, App>) -> R<biblioteca::etiquetas::Resultado> {
    let registro = registro_etiquetas(&h)?;
    let b = app.biblioteca.clone();
    let motor = app.motor.manejador();
    tauri::async_runtime::spawn_blocking(move || {
        let r = biblioteca::etiquetas::deshacer(&registro);
        releer(&motor, &b, r)
    })
    .await
    .map_err(|e| e.to_string())
}

/// Cuántos archivos cambió el último lote que se puede deshacer (0 = nada).
#[tauri::command]
pub async fn etiquetas_hay_deshacer(h: tauri::AppHandle) -> R<usize> {
    let registro = registro_etiquetas(&h)?;
    tauri::async_runtime::spawn_blocking(move || biblioteca::etiquetas::hay_deshacer(&registro))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn pistas(app: State<'_, App>) -> R<Vec<Pista>> {
    let biblioteca = app.biblioteca.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let catalogo = crate::bloquear(&biblioteca).leer_catalogo()?;
        Ok(catalogo.para_mostrar())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Portada de la pista `id` (tipo MIME y bytes), leída fuera del hilo de los comandos.
async fn leer_portada(app: &App, id: i64) -> R<Option<(String, Vec<u8>)>> {
    let ruta = bib(app).ruta_de(id);
    let Some(ruta) = ruta else { return Ok(None) };
    tauri::async_runtime::spawn_blocking(move || biblioteca::portada::leer(&ruta))
        .await
        .map_err(|e| e.to_string())
}

/// Portada como URL `data:`, para los `<img>` de «Datos de la canción».
#[tauri::command]
pub async fn portada(app: State<'_, App>, id: i64) -> R<Option<String>> {
    Ok(leer_portada(&app, id).await?.map(|(mime, datos)| biblioteca::portada::url_data(&mime, &datos)))
}

/// Bytes de la portada, sin pasar por base64: la rejilla, la tabla y el álbum
/// abierto los decodifican fuera del hilo de la interfaz. Vacía = no hay portada.
/// Llega como ArrayBuffer solo si la CSP deja usar el protocolo IPC (`connect-src ipc:`).
#[tauri::command]
pub async fn portada_binaria(app: State<'_, App>, id: i64) -> R<tauri::ipc::Response> {
    let datos = leer_portada(&app, id).await?.map(|(_, datos)| datos).unwrap_or_default();
    Ok(tauri::ipc::Response::new(datos))
}

/// Miniatura de la portada para la rejilla, «Otros discos» y la tabla: unos
/// pocos KB guardados en disco (biblioteca/miniaturas.rs) en vez de la portada
/// entera. Vacía = no hay portada.
#[tauri::command]
pub async fn portada_miniatura(app: State<'_, App>, id: i64) -> R<tauri::ipc::Response> {
    let Some(ruta) = bib(&app).ruta_de(id) else { return Ok(tauri::ipc::Response::new(Vec::new())) };
    let dir = app.dir_miniaturas.clone();
    let datos = tauri::async_runtime::spawn_blocking(move || biblioteca::miniaturas::miniatura(&dir, &ruta))
        .await
        .map_err(|e| e.to_string())?;
    Ok(tauri::ipc::Response::new(datos))
}

// ---------- datos de una canción: MusicBrainz, AcoustID y Cover Art Archive (biblioteca/metadatos.rs) ----------

/// Título y artista que se buscan para una pista, sin los restos de la descarga.
#[tauri::command]
pub fn metadatos_consulta(titulo: String, artista: String) -> (String, String) {
    biblioteca::metadatos::consulta(&titulo, &artista)
}

/// Pistas que parecen no tener datos (sin etiquetas o con las de un vídeo).
#[tauri::command]
pub fn metadatos_sin_datos(app: State<'_, App>) -> Vec<i64> {
    bib(&app).sin_datos()
}

#[tauri::command]
pub async fn metadatos_buscar(titulo: String, artista: String, duracion: f64) -> R<Vec<biblioteca::metadatos::Candidato>> {
    tauri::async_runtime::spawn_blocking(move || biblioteca::metadatos::buscar(&titulo, &artista, duracion))
        .await
        .map_err(|e| e.to_string())?
}

#[derive(serde::Serialize)]
pub struct ClaveAcoustid {
    /// hay una clave con la que reconocer
    hay: bool,
    /// la puso la persona (si no, es la de la compilación)
    propia: bool,
}

#[tauri::command]
pub fn metadatos_clave(app: State<'_, App>) -> ClaveAcoustid {
    let propia = bib(&app).ajuste("acoustid_clave").is_some_and(|s| !s.trim().is_empty());
    ClaveAcoustid { hay: propia || biblioteca::metadatos::clave_incluida().is_some(), propia }
}

#[tauri::command]
pub fn metadatos_poner_clave(app: State<'_, App>, clave: String) -> R<()> {
    let clave: String = clave.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    bib(&app).poner_ajuste("acoustid_clave", &clave)
}

/// Reconoce la pista por cómo suena (huella acústica en AcoustID).
#[tauri::command]
pub async fn metadatos_reconocer(app: State<'_, App>, id: i64) -> R<Vec<biblioteca::metadatos::Candidato>> {
    let (ruta, clave) = {
        let b = bib(&app);
        (b.ruta_de(id).ok_or("La pista ya no está en la biblioteca.")?, biblioteca::metadatos::clave(&b))
    };
    let clave = clave.ok_or("Falta la clave de AcoustID.")?;
    tauri::async_runtime::spawn_blocking(move || biblioteca::metadatos::reconocer(&ruta, &clave))
        .await
        .map_err(|e| e.to_string())?
}

/// Carátula pequeña del lanzamiento, para enseñarla antes de escribir (URL `data:`).
#[tauri::command]
pub async fn metadatos_caratula(lanzamiento: String, grupo: String) -> R<Option<String>> {
    let r = tauri::async_runtime::spawn_blocking(move || biblioteca::metadatos::caratula(&lanzamiento, &grupo, CARATULA_VISTA_PREVIA_PX))
        .await
        .map_err(|e| e.to_string())??;
    Ok(r.map(|(mime, b)| biblioteca::portada::url_data(&mime, &b)))
}

#[derive(serde::Deserialize)]
pub struct CaratulaPedida {
    lanzamiento: String,
    grupo: String,
}

/// Escribe los datos elegidos (y la carátula, si se pide) guardando antes lo que había; relee la biblioteca.
#[tauri::command]
pub async fn metadatos_escribir(
    h: tauri::AppHandle,
    app: State<'_, App>,
    cambios: Vec<biblioteca::etiquetas::Cambio>,
    caratula: Option<CaratulaPedida>,
) -> R<biblioteca::etiquetas::Resultado> {
    let registro = registro_etiquetas(&h)?;
    let b = app.biblioteca.clone();
    let motor = app.motor.manejador();
    tauri::async_runtime::spawn_blocking(move || {
        let mut imagen = None;
        let mut errores = Vec::new();
        if let Some(c) = caratula {
            let img = biblioteca::metadatos::caratula(&c.lanzamiento, &c.grupo, CARATULA_GRANDE_PX)
                .and_then(|x| match x {
                    Some(x) => Ok(Some(x)),
                    None => biblioteca::metadatos::caratula(&c.lanzamiento, &c.grupo, CARATULA_MEDIANA_PX),
                });
            match img {
                Ok(Some((mime, bytes))) => {
                    imagen = Some(biblioteca::etiquetas::Imagen::de_bytes(&mime, &bytes));
                }
                Ok(None) => errores.push("No hay carátula para ese disco.".to_string()),
                Err(e) => errores.push(e),
            }
        }
        let mut r = biblioteca::etiquetas::escribir_con(&cambios, imagen.as_ref(), &registro);
        r.errores.extend(errores);
        releer(&motor, &b, r)
    })
    .await
    .map_err(|e| e.to_string())
}

/// Álbum entero: discos que se llaman así (`cuantas`: pistas del álbum en la biblioteca).
#[tauri::command]
pub async fn metadatos_buscar_discos(album: String, artista: String, cuantas: usize) -> R<Vec<biblioteca::metadatos::Disco>> {
    tauri::async_runtime::spawn_blocking(move || biblioteca::metadatos::buscar_discos(&album, &artista, cuantas))
        .await
        .map_err(|e| e.to_string())?
}

/// Un disco con todas sus pistas.
#[tauri::command]
pub async fn metadatos_disco(id: String) -> R<biblioteca::etiquetas::Lanzamiento> {
    tauri::async_runtime::spawn_blocking(move || biblioteca::metadatos::disco(&id))
        .await
        .map_err(|e| e.to_string())?
}
