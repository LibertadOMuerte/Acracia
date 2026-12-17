//! Abrir y guardar archivos desde los comandos, con los diálogos del
//! sistema.

use std::path::{Path, PathBuf};

use tauri_plugin_dialog::DialogExt;

use crate::R;

/// Un archivo de texto que leer (perfil, medida, curva).
pub struct Abrir<'a> {
    /// Título del diálogo.
    pub titulo: &'a str,
    /// Descripción y extensiones del filtro principal del diálogo.
    pub filtro: (&'a str, &'a [&'a str]),
    /// Tamaño máximo; más grande no puede ser lo que se busca.
    pub max_bytes: u64,
    /// Qué se busca, para el error de tamaño («un perfil de EQ»).
    pub que: &'a str,
}

/// Lee `ruta` (si la da la interfaz) o el archivo que se elija en el
/// diálogo. Devuelve el nombre del archivo y su texto, o `None` si se
/// cancela. Mira el tamaño antes de leer: un archivo enorme elegido por
/// error no se carga en memoria.
pub fn leer(ventana: &tauri::Window, ruta: Option<String>, a: &Abrir) -> R<Option<(String, String)>> {
    let ruta = match ruta.filter(|r| !r.is_empty()) {
        Some(r) => PathBuf::from(r),
        None => {
            let elegida = dialogo(ventana)
                .set_title(a.titulo)
                .add_filter(a.filtro.0, a.filtro.1)
                .add_filter("Todos los archivos", &["*"])
                .blocking_pick_file();
            let Some(r) = elegida.and_then(|r| r.into_path().ok()) else { return Ok(None) };
            r
        }
    };
    let no_se_pudo = |e: std::io::Error| format!("No se pudo leer {}: {e}", ruta.display());
    if std::fs::metadata(&ruta).map_err(no_se_pudo)?.len() > a.max_bytes {
        return Err(format!("El archivo es demasiado grande para ser {}", a.que));
    }
    let bytes = std::fs::read(&ruta).map_err(no_se_pudo)?;
    let texto = crate::audio::perfiles::leer_texto(&bytes)?;
    Ok(Some((nombre_de(&ruta), texto)))
}

/// Pregunta dónde guardar. `filtros`: (descripción, extensión); si el
/// usuario no escribe extensión, se pone la del primero. `None` si se
/// cancela.
pub fn elegir_destino(ventana: &tauri::Window, titulo: &str, nombre: &str, filtros: &[(&str, &str)]) -> Option<PathBuf> {
    let mut d = dialogo(ventana).set_title(titulo).set_file_name(nombre);
    for (descripcion, ext) in filtros {
        d = d.add_filter(*descripcion, &[*ext]);
    }
    let mut ruta = d.blocking_save_file()?.into_path().ok()?;
    if ruta.extension().is_none() {
        if let Some((_, ext)) = filtros.first() {
            ruta.set_extension(ext);
        }
    }
    Some(ruta)
}

/// Diálogo de archivos con la ventana como dueña: en Windows se abre
/// delante de ella (sin dueño salía detrás y parecía que el botón no
/// respondía) y la deja en espera mientras está abierto.
pub fn dialogo(ventana: &tauri::Window) -> tauri_plugin_dialog::FileDialogBuilder<tauri::Wry> {
    ventana.dialog().file().set_parent(ventana)
}

/// ¿Tiene esta extensión (sin distinguir mayúsculas)?
pub fn con_extension(ruta: &Path, ext: &str) -> bool {
    ruta.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

pub fn escribir(ruta: &Path, texto: &str) -> R<()> {
    std::fs::write(ruta, texto.as_bytes()).map_err(|e| format!("No se pudo escribir {}: {e}", ruta.display()))
}

pub fn nombre_de(ruta: &Path) -> String {
    ruta.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}
