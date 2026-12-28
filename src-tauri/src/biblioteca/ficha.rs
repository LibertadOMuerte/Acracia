//! «Información del archivo»: lo que solo dice el propio archivo (tamaño,
//! fechas, tasa, etiquetas). El resto ya lo tiene la biblioteca.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::{ItemValue, Tag, TagType};
use serde::Serialize;

use crate::audio::replaygain::{self, Ganancias};
use crate::audio::sacd::archivo_real;

/// Una letra de canción entera sí cabe; lo que pase de aquí se corta.
const LARGO_MAXIMO_ETIQUETA: usize = 4000;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Ficha {
    /// El archivo de verdad (el ISO, en una pista de SACD).
    pub ruta: String,
    /// Es una pista de un SACD: el archivo y su tamaño son los del disco entero.
    pub disco: bool,
    pub tamano: u64,
    /// Fechas del archivo, en segundos desde 1970.
    pub modificado: Option<u64>,
    pub creado: Option<u64>,
    /// La del audio, si el formato la dice (kbps).
    pub tasa: Option<u32>,
    pub replaygain: Ganancias,
    /// Como están escritas, con los nombres de Vorbis sea cual sea el formato.
    pub etiquetas: Vec<(String, String)>,
}

pub fn leer(ruta: &Path) -> Result<Ficha, String> {
    let real = archivo_real(ruta);
    let datos = std::fs::metadata(&real).map_err(|_| "El archivo no está en su sitio")?;
    let segundos = |t: std::io::Result<SystemTime>| Some(t.ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs());
    let (tasa, etiquetas) = if crate::audio::dsd::es_dsd(&real) {
        (None, super::etiqueta_dsd(&real).iter().flat_map(textos).collect())
    } else {
        lofty::read_from_path(&real).map_or((None, Vec::new()), |a| (a.properties().audio_bitrate(), a.tags().iter().flat_map(textos).collect()))
    };
    Ok(Ficha {
        disco: real != ruta,
        tamano: datos.len(),
        modificado: segundos(datos.modified()),
        creado: segundos(datos.created()),
        tasa,
        replaygain: replaygain::leer(&real),
        etiquetas: sin_repetir(etiquetas),
        ruta: real.to_string_lossy().into_owned(),
    })
}

/// Las etiquetas con texto (las portadas y otros binarios, no).
fn textos(tag: &Tag) -> Vec<(String, String)> {
    tag.items()
        .filter_map(|item| {
            let (ItemValue::Text(valor) | ItemValue::Locator(valor)) = item.value() else { return None };
            let nombre = item.key().map_key(TagType::VorbisComments, true).or_else(|| item.key().map_key(tag.tag_type(), true))?;
            let valor = valor.trim_matches(|c: char| c.is_whitespace() || c == '\0');
            (!valor.is_empty()).then(|| (nombre.to_uppercase(), recortar(valor)))
        })
        .collect()
}

fn recortar(valor: &str) -> String {
    match valor.char_indices().nth(LARGO_MAXIMO_ETIQUETA) {
        Some((fin, _)) => format!("{}…", &valor[..fin]),
        None => valor.to_string(),
    }
}

/// Un MP3 puede llevar lo mismo en ID3v2, ID3v1 y APE.
fn sin_repetir(etiquetas: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut vistas = std::collections::HashSet::new();
    etiquetas.into_iter().filter(|e| vistas.insert(e.clone())).collect()
}

#[cfg(test)]
mod pruebas {
    use super::super::tests::temporal;
    use super::super::vigia::pruebas::wav_de;
    use super::*;
    use lofty::config::WriteOptions;
    use lofty::tag::{ItemKey, TagExt};

    #[test]
    fn datos_y_etiquetas_de_un_archivo() {
        let dir = temporal("ficha");
        let ruta = dir.join("canción.wav");
        wav_de(&ruta, 4410);
        let mut tag = Tag::new(TagType::Id3v2);
        tag.insert_text(ItemKey::TrackTitle, " Who am I ? ".into());
        tag.insert_text(ItemKey::AlbumArtist, "(K)NoW_NAME".into());
        tag.insert_text(ItemKey::ReplayGainTrackGain, "-15.60 dB".into());
        tag.save_to_path(&ruta, WriteOptions::default()).unwrap();

        let f = leer(&ruta).unwrap();
        assert_eq!((f.ruta.as_str(), f.disco), (ruta.to_str().unwrap(), false));
        assert_eq!(f.tamano, std::fs::metadata(&ruta).unwrap().len());
        assert!(f.modificado.is_some());
        assert_eq!(f.replaygain, Ganancias { pista: Some(-15.6), album: None });
        for (nombre, valor) in [("TITLE", "Who am I ?"), ("ALBUMARTIST", "(K)NoW_NAME")] {
            assert!(f.etiquetas.contains(&(nombre.into(), valor.into())), "{:?}", f.etiquetas);
        }
        std::fs::remove_file(&ruta).unwrap();
        assert!(leer(&ruta).is_err());
    }

    #[test]
    fn lo_repetido_una_vez_y_lo_larguisimo_cortado() {
        let e = |n: &str, v: &str| (n.to_string(), v.to_string());
        assert_eq!(sin_repetir(vec![e("TITLE", "a"), e("ARTIST", "b"), e("TITLE", "a"), e("ARTIST", "c")]), vec![e("TITLE", "a"), e("ARTIST", "b"), e("ARTIST", "c")]);
        let corta = recortar(&"ñ".repeat(LARGO_MAXIMO_ETIQUETA + 1));
        assert_eq!(corta.chars().count(), LARGO_MAXIMO_ETIQUETA + 1);
        assert!(corta.ends_with('…'));
    }
}
