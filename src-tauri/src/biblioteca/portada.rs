//! Portada de una pista: la incrustada en sus etiquetas o, si no tiene, la
//! imagen `cover`, `folder` o `front` de su carpeta.

use std::path::{Path, PathBuf};

use base64::Engine;
use lofty::file::TaggedFileExt;
use lofty::picture::{Picture, PictureType};

/// Nombres de la portada en la carpeta del álbum, por preferencia.
const NOMBRES_EN_CARPETA: [&str; 3] = ["cover", "folder", "front"];
const EXTENSIONES_EN_CARPETA: [&str; 3] = ["jpg", "jpeg", "png"];
const MIME_JPEG: &str = "image/jpeg";
const MIME_PNG: &str = "image/png";
/// Firmas con las que empiezan los archivos JPEG y PNG.
const FIRMA_JPEG: [u8; 3] = [0xFF, 0xD8, 0xFF];
const FIRMA_PNG: [u8; 4] = [0x89, b'P', b'N', b'G'];
/// Tipo que se supone si ni la etiqueta ni los bytes lo dicen.
pub const MIME_POR_DEFECTO: &str = MIME_JPEG;

/// Tipo MIME por la firma de los bytes: JPEG o PNG, lo que admiten las etiquetas.
pub fn mime_de(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&FIRMA_JPEG) {
        Some(MIME_JPEG)
    } else if bytes.starts_with(&FIRMA_PNG) {
        Some(MIME_PNG)
    } else {
        None
    }
}

/// URL `data:` de una imagen, para un `<img>` de la interfaz.
pub fn url_data(mime: &str, datos: &[u8]) -> String {
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(datos))
}

/// Portada de la pista (tipo MIME y bytes), o None si no tiene.
pub fn leer(p: &Path) -> Option<(String, Vec<u8>)> {
    // Pista de un ISO: la portada de la carpeta del ISO.
    let real = crate::audio::sacd::archivo_real(p);
    incrustada(&real).or_else(|| de_carpeta(&real))
}

fn incrustada(p: &Path) -> Option<(String, Vec<u8>)> {
    // DSF (y algunos DFF): la de su etiqueta ID3.
    if crate::audio::dsd::es_dsd(p) {
        if let Some(imagen) = super::etiqueta_dsd(p).and_then(|t| elegir(t.pictures())) {
            return Some(imagen);
        }
    }
    let archivo = lofty::read_from_path(p).ok()?;
    archivo.tags().iter().find_map(|t| elegir(t.pictures()))
}

/// La portada delantera si la etiqueta la marca; si no, la primera imagen.
fn elegir(imagenes: &[Picture]) -> Option<(String, Vec<u8>)> {
    let imagen = imagenes.iter().find(|i| i.pic_type() == PictureType::CoverFront).or_else(|| imagenes.first())?;
    let mime = imagen.mime_type().map(|m| m.as_str()).or_else(|| mime_de(imagen.data())).unwrap_or(MIME_POR_DEFECTO);
    Some((mime.to_string(), imagen.data().to_vec()))
}

/// ¿El nombre de `p` es el de una portada de carpeta (`cover.jpg`…)?
pub fn es_de_carpeta(p: &Path) -> bool {
    let vale = |parte: Option<&std::ffi::OsStr>, valores: &[&str]| parte.and_then(|s| s.to_str()).is_some_and(|s| valores.contains(&s.to_ascii_lowercase().as_str()));
    vale(p.file_stem(), &NOMBRES_EN_CARPETA) && vale(p.extension(), &EXTENSIONES_EN_CARPETA)
}

fn de_carpeta(p: &Path) -> Option<(String, Vec<u8>)> {
    let entradas: Vec<PathBuf> = std::fs::read_dir(p.parent()?).ok()?.flatten().map(|e| e.path()).collect();
    let minusculas = |s: Option<&std::ffi::OsStr>| s.and_then(|s| s.to_str()).map(str::to_ascii_lowercase);
    NOMBRES_EN_CARPETA.iter().find_map(|nombre| {
        entradas
            .iter()
            .filter(|e| minusculas(e.file_stem()).as_deref() == Some(*nombre))
            .filter(|e| minusculas(e.extension()).is_some_and(|x| EXTENSIONES_EN_CARPETA.contains(&x.as_str())))
            // Un archivo que no se lee o no es una imagen no corta la búsqueda.
            .find_map(|e| {
                let datos = std::fs::read(e).ok()?;
                Some((mime_de(&datos)?.to_string(), datos))
            })
    })
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn la_de_la_carpeta_por_preferencia_y_sin_cortarse() {
        let dir = std::env::temp_dir().join(format!("portada-carpeta-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pista = dir.join("01.flac");
        std::fs::write(&pista, b"no es audio").unwrap();
        // «cover.jpg» que no es una imagen: se salta y gana «Folder.PNG».
        std::fs::write(dir.join("cover.jpg"), b"texto").unwrap();
        std::fs::write(dir.join("Folder.PNG"), FIRMA_PNG).unwrap();
        std::fs::write(dir.join("front.jpg"), FIRMA_JPEG).unwrap();
        assert_eq!(leer(&pista), Some((MIME_PNG.to_string(), FIRMA_PNG.to_vec())));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Con varias imágenes en la etiqueta gana la delantera, aunque no sea la primera. Necesita ffmpeg.
    #[test]
    fn la_delantera_aunque_no_sea_la_primera() {
        use lofty::config::WriteOptions;
        use lofty::picture::MimeType;
        use lofty::tag::{Tag, TagExt, TagType};
        let dir = std::env::temp_dir().join(format!("portada-etiqueta-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ruta = dir.join("01.flac");
        let hecho = std::process::Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "sine=f=440:d=1"])
            .arg(&ruta)
            .status()
            .is_ok_and(|s| s.success());
        if !hecho {
            std::fs::remove_dir_all(&dir).unwrap();
            panic!("No se pudo generar el FLAC de prueba con ffmpeg");
        }
        let mut tag = Tag::new(TagType::VorbisComments);
        tag.push_picture(Picture::new_unchecked(PictureType::CoverBack, Some(MimeType::Jpeg), None, FIRMA_JPEG.to_vec()));
        tag.push_picture(Picture::new_unchecked(PictureType::CoverFront, Some(MimeType::Png), None, FIRMA_PNG.to_vec()));
        tag.save_to_path(&ruta, WriteOptions::default()).unwrap();
        assert_eq!(leer(&ruta), Some((MIME_PNG.to_string(), FIRMA_PNG.to_vec())));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn url_data_en_base64() {
        assert_eq!(url_data(MIME_PNG, &FIRMA_PNG), "data:image/png;base64,iVBORw==");
        assert_eq!(mime_de(&FIRMA_JPEG), Some(MIME_JPEG));
        assert_eq!(mime_de(b"GIF8"), None);
    }
}
