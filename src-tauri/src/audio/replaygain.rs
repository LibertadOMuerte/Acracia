//! ReplayGain aplicado con el volumen por hardware del DAC.
//!
//! Las muestras no se tocan: la salida sigue siendo bit-perfect. Lo que se
//! mueve es el volumen del propio aparato (`volumen.rs`), por la diferencia
//! de ganancia entre lo que sonaba y lo que suena.
//!
//! - Etiquetas: `REPLAYGAIN_TRACK_GAIN` / `REPLAYGAIN_ALBUM_GAIN` (FLAC,
//!   Vorbis, APE, ID3 `TXXX`, MP4 `----`) y, en Opus, `R128_TRACK_GAIN` /
//!   `R128_ALBUM_GAIN` (Q7.8 respecto a −23 LUFS: se pasan a la referencia
//!   de ReplayGain, −18 LUFS, sumando 5 dB).
//! - Modo álbum (por defecto): todas las pistas de un disco llevan la misma
//!   ganancia, así que dentro de un álbum el volumen no se mueve (gapless
//!   intacto) y se respetan las diferencias que quiso el máster. Si falta la
//!   del álbum se usa la de la pista, y al revés en modo pista.
//! - Sin etiquetas: 0 dB.
//! - Se guarda cuánto se ha movido el volumen (`aplicado`): el «volumen del
//!   usuario» es el del aparato menos eso. Si el usuario cambia el volumen
//!   (aquí, en Windows o en el DAC), el siguiente cambio parte de su nivel.
//! - Al encenderlo se toma el nivel actual como referencia; al apagarlo el
//!   volumen se queda como está (nunca sube de golpe por apagarlo).

use std::collections::HashMap;
use std::path::Path;

use lofty::file::TaggedFileExt;
use lofty::tag::ItemKey;
use serde::{Deserialize, Serialize};

/// Límites de lo que se aplica (etiquetas absurdas no deben llevar el volumen a ningún extremo).
pub const MINIMO_DB: f64 = -24.0;
pub const MAXIMO_DB: f64 = 12.0;
const PASOS_Q7_8_POR_DB: f64 = 256.0;
const AJUSTE_R128_DB: f64 = 5.0;
/// Pistas cuyas ganancias se recuerdan; al pasar de ahí se olvidan todas.
const CACHE_MAX: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Modo {
    #[default]
    Album,
    Pista,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct Ajustes {
    pub activo: bool,
    pub modo: Modo,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Ganancias {
    pub pista: Option<f64>,
    pub album: Option<f64>,
}

impl Ganancias {
    /// Ganancia que toca en `modo` (dB), ya limitada.
    pub fn para(&self, modo: Modo) -> f64 {
        let g = match modo {
            Modo::Album => self.album.or(self.pista),
            Modo::Pista => self.pista.or(self.album),
        };
        g.unwrap_or(0.0).clamp(MINIMO_DB, MAXIMO_DB)
    }
}

/// «-7.45 dB», «+1.2», «-7,45 dB» → dB.
pub fn numero(texto: &str) -> Option<f64> {
    let t = texto.trim().trim_end_matches(|c: char| c.is_alphabetic() || c.is_whitespace()).replace(',', ".");
    t.trim().parse::<f64>().ok().filter(|x| x.is_finite())
}

/// R128 (Opus): entero Q7.8 respecto a −23 LUFS → dB respecto a −18 LUFS.
pub fn r128(texto: &str) -> Option<f64> {
    texto.trim().parse::<i32>().ok().map(|q| q as f64 / PASOS_Q7_8_POR_DB + AJUSTE_R128_DB)
}

/// Ganancias de un archivo (lo que no está, `None`).
pub fn leer(ruta: &Path) -> Ganancias {
    let mut g = Ganancias::default();
    let Ok(archivo) = lofty::read_from_path(ruta) else { return g };
    for tag in archivo.tags() {
        for item in tag.items() {
            let Some(valor) = item.value().text() else { continue };
            let (pista, album) = match item.key() {
                ItemKey::ReplayGainTrackGain => (numero(valor), None),
                ItemKey::ReplayGainAlbumGain => (None, numero(valor)),
                ItemKey::Unknown(k) => {
                    let k = k.to_ascii_uppercase();
                    if k.ends_with("REPLAYGAIN_TRACK_GAIN") {
                        (numero(valor), None)
                    } else if k.ends_with("REPLAYGAIN_ALBUM_GAIN") {
                        (None, numero(valor))
                    } else if k == "R128_TRACK_GAIN" {
                        (r128(valor), None)
                    } else if k == "R128_ALBUM_GAIN" {
                        (None, r128(valor))
                    } else {
                        continue;
                    }
                }
                _ => continue,
            };
            g.pista = g.pista.or(pista);
            g.album = g.album.or(album);
        }
    }
    g
}

/// Lo que hace falta mientras suena.
#[derive(Debug, Default)]
pub struct Estado {
    pub ajustes: Ajustes,
    /// Cuánto se ha movido el volumen del DAC respecto al nivel del usuario (dB).
    pub aplicado: f64,
    /// Ruta y salida a las que corresponde `aplicado`.
    pub ruta: Option<String>,
    pub dispositivo: String,
    /// Ganancia de lo que suena (la que se quiso aplicar) y por qué no se pudo, si no se pudo.
    pub objetivo: Option<f64>,
    pub motivo: Option<String>,
    pub cache: HashMap<String, Ganancias>,
}

impl Estado {
    pub fn ganancias(&mut self, ruta: &str) -> Ganancias {
        if let Some(g) = self.cache.get(ruta) {
            return *g;
        }
        if self.cache.len() > CACHE_MAX {
            self.cache.clear();
        }
        let g = leer(Path::new(ruta));
        self.cache.insert(ruta.to_string(), g);
        g
    }
}

/// Nivel nuevo del DAC para pasar de `aplicado` a `objetivo` partiendo de `nivel`.
pub fn nivel_nuevo(nivel: f64, aplicado: f64, objetivo: f64) -> f64 {
    nivel - aplicado + objetivo
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_los_numeros() {
        assert_eq!(numero("-7.45 dB"), Some(-7.45));
        assert_eq!(numero("+1.20 dB"), Some(1.2));
        assert_eq!(numero(" -3,5 db "), Some(-3.5));
        assert_eq!(numero("dB"), None);
        // R128: −2560/256 = −10 dB respecto a −23 LUFS → −5 dB respecto a −18 LUFS
        assert_eq!(r128("-2560"), Some(-5.0));
    }

    #[test]
    fn album_o_pista_y_limites() {
        let g = Ganancias { pista: Some(-6.0), album: Some(-8.0) };
        assert_eq!(g.para(Modo::Album), -8.0);
        assert_eq!(g.para(Modo::Pista), -6.0);
        assert_eq!(Ganancias { pista: Some(-6.0), album: None }.para(Modo::Album), -6.0);
        assert_eq!(Ganancias::default().para(Modo::Album), 0.0);
        assert_eq!(Ganancias { pista: Some(40.0), album: None }.para(Modo::Pista), MAXIMO_DB);
    }

    #[test]
    fn el_nivel_del_usuario_se_conserva() {
        // El usuario escucha a −20 dB; suena un álbum a −8: el DAC baja a −28.
        let n1 = nivel_nuevo(-20.0, 0.0, -8.0);
        assert_eq!(n1, -28.0);
        // Sube él 3 dB (−25) y luego suena un álbum a −2: −25 + 8 − 2 = −19.
        assert_eq!(nivel_nuevo(-25.0, -8.0, -2.0), -19.0);
    }
}
