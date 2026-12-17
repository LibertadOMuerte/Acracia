//! Duplicados: la misma pista (o el mismo álbum) en dos sitios de la biblioteca.
//!
//! Dos archivos son la misma pista si coinciden artista del álbum, álbum, disco,
//! número y título (sin distinguir mayúsculas ni espacios de más) y la duración
//! difiere en un segundo o menos. Sin etiquetas («Artista desconocido») además
//! tiene que coincidir el tamaño del archivo, porque ahí el álbum y el título
//! salen de la carpeta y del nombre del archivo.
//!
//! De cada grupo se queda la mejor copia (sin pérdida antes que con pérdida, luego
//! más bits, luego más frecuencia; si empatan, la que entró antes) y las demás se
//! ocultan. Siguen en la base de datos para no releerlas en cada escaneo.

use std::collections::HashMap;

/// Artista de las pistas sin etiquetas.
pub const SIN_ARTISTA: &str = "Artista desconocido";
/// Diferencia de duración (s) hasta la que dos pistas son la misma.
const TOLERANCIA_S: f64 = 1.0;

/// Lo que hace falta de cada pista para compararla.
#[derive(Debug, Clone)]
pub struct Candidata {
    pub id: i64,
    pub titulo: String,
    pub artista: String,
    pub album: String,
    pub artista_album: String,
    pub numero: Option<u32>,
    pub disco: Option<u32>,
    pub duracion: f64,
    pub frecuencia: Option<u32>,
    pub bits: Option<u8>,
    pub formato: String,
    /// Solo hace falta (y solo se lee) en las pistas sin etiquetas.
    pub tamano: Option<u64>,
}

pub fn sin_etiquetas(artista: &str) -> bool {
    artista == SIN_ARTISTA
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

fn sin_perdida(c: &Candidata) -> bool {
    c.bits.is_some() && !matches!(c.formato.as_str(), "MP3" | "OGG" | "OGA" | "OPUS" | "AAC")
}

/// Mejor copia primero.
fn rango(c: &Candidata) -> (bool, u8, u32, std::cmp::Reverse<i64>) {
    (sin_perdida(c), c.bits.unwrap_or(0), c.frecuencia.unwrap_or(0), std::cmp::Reverse(c.id))
}

/// Lo que tienen que compartir dos pistas para ser la misma: artista del
/// álbum, álbum, disco, número y título normalizados, y el tamaño solo si
/// no tienen etiquetas.
type Clave = (String, String, u32, Option<u32>, String, Option<u64>);

/// Devuelve (pista oculta, pista que se queda) por cada duplicado.
pub fn buscar(pistas: &[Candidata]) -> Vec<(i64, i64)> {
    let mut grupos: HashMap<Clave, Vec<&Candidata>> = HashMap::new();
    for c in pistas {
        let tamano = if sin_etiquetas(&c.artista) {
            match c.tamano {
                Some(t) => Some(t),
                None => continue, // sin etiquetas y sin tamaño: no hay con qué compararla
            }
        } else {
            None
        };
        let clave = (norm(&c.artista_album), norm(&c.album), c.disco.unwrap_or(1), c.numero, norm(&c.titulo), tamano);
        grupos.entry(clave).or_default().push(c);
    }
    let mut fuera = Vec::new();
    for (_, mut g) in grupos {
        if g.len() < 2 {
            continue;
        }
        g.sort_by(|a, b| a.duracion.total_cmp(&b.duracion));
        // racimos por duración: cada uno empieza en la más corta y abarca hasta un segundo más
        let mut i = 0;
        while i < g.len() {
            let mut j = i + 1;
            while j < g.len() && g[j].duracion - g[i].duracion <= TOLERANCIA_S {
                j += 1;
            }
            if j - i > 1 {
                let racimo = &g[i..j];
                let mejor = racimo.iter().max_by_key(|c| rango(c)).unwrap();
                for c in racimo {
                    if c.id != mejor.id {
                        fuera.push((c.id, mejor.id));
                    }
                }
            }
            i = j;
        }
    }
    fuera.sort();
    fuera
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Formato {
        codec: &'static str,
        bits: Option<u8>,
        hz: u32,
    }

    const FLAC_CD: Formato = Formato { codec: "FLAC", bits: Some(16), hz: 44_100 };
    const FLAC_24: Formato = Formato { codec: "FLAC", bits: Some(24), hz: 96_000 };
    const MP3: Formato = Formato { codec: "MP3", bits: None, hz: 44_100 };

    fn pista(id: i64, titulo: &str, album: &str, n: u32, dur: f64, formato: Formato) -> Candidata {
        Candidata {
            id,
            titulo: titulo.into(),
            artista: "Radiohead".into(),
            album: album.into(),
            artista_album: "Radiohead".into(),
            numero: Some(n),
            disco: None,
            duracion: dur,
            frecuencia: Some(formato.hz),
            bits: formato.bits,
            formato: formato.codec.into(),
            tamano: None,
        }
    }

    #[test]
    fn mismo_album_en_dos_carpetas() {
        let v = vec![
            pista(1, "Nude", "In Rainbows", 3, 255.0, FLAC_CD),
            pista(2, "Reckoner", "In Rainbows", 7, 290.0, FLAC_CD),
            pista(3, "nude ", "IN RAINBOWS", 3, 255.02, FLAC_CD),
            pista(4, "Reckoner", "In  Rainbows", 7, 290.0, FLAC_CD),
        ];
        assert_eq!(buscar(&v), vec![(3, 1), (4, 2)]);
    }

    #[test]
    fn se_queda_la_mejor_copia() {
        let v = vec![
            pista(1, "Nude", "In Rainbows", 3, 255.05, MP3),
            pista(2, "Nude", "In Rainbows", 3, 255.0, FLAC_CD),
            pista(3, "Nude", "In Rainbows", 3, 255.0, FLAC_24),
        ];
        assert_eq!(buscar(&v), vec![(1, 3), (2, 3)]);
    }

    #[test]
    fn no_junta_lo_distinto() {
        let v = vec![
            // otra versión (dura bastante más), otro álbum, otro número
            pista(1, "Nude", "In Rainbows", 3, 255.0, FLAC_CD),
            pista(2, "Nude", "In Rainbows", 3, 262.0, FLAC_CD),
            pista(3, "Nude", "In Rainbows Disk 2", 3, 255.0, FLAC_CD),
            pista(4, "Nude", "In Rainbows", 4, 255.0, FLAC_CD),
        ];
        assert!(buscar(&v).is_empty());
    }

    #[test]
    fn sin_etiquetas_pide_el_mismo_tamano() {
        let mut a = pista(1, "pista01", "Descargas", 0, 200.0, MP3);
        a.artista = SIN_ARTISTA.into();
        a.artista_album = SIN_ARTISTA.into();
        a.numero = None;
        let mut b = a.clone();
        b.id = 2;
        let mut c = a.clone();
        c.id = 3;
        a.tamano = Some(1000);
        b.tamano = Some(1000);
        c.tamano = Some(2000);
        assert_eq!(buscar(&[a, b, c]), vec![(2, 1)]);
    }
}
