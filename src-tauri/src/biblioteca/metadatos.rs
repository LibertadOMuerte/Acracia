//! Buscar los datos de una canción suelta (título, artista, álbum, n.º, año y carátula) para las que llegan sin
//! etiquetas o con las de una descarga de vídeo («Artista - Canción (Official Video)», artista «ArtistaVEVO»).
//!
//! Dos caminos, los dos con MusicBrainz:
//! - por texto: título y artista (limpios de los restos de la descarga) en la búsqueda de grabaciones;
//! - por sonido: la huella acústica (Chromaprint, `rusty-chromaprint`) en AcoustID, que dice qué grabaciones de
//!   MusicBrainz suenan así aunque el nombre no diga nada.
//!
//! Cada grabación sale en varios lanzamientos (el álbum, el sencillo, recopilatorios, directos…): se proponen
//! los candidatos ordenados para que gane el álbum de estudio original, y la persona elige. Nada se escribe aquí:
//! la escritura y el deshacer son los de `etiquetas.rs`. La carátula viene del Cover Art Archive.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use super::duplicados::SIN_ARTISTA;
use super::etiquetas::{base, buscar_mb, credito, frase, llano, pedir, AGENTE_MB, RAIZ};
use super::Biblioteca;
use crate::red::NO_ENCONTRADO;
use crate::tiempo::MS_POR_SEGUNDO;

type R<T> = Result<T, String>;

// ---------------------------------------------------------------- constantes

const MAX_CANCIONES: usize = 12;
const MAX_DISCOS: usize = 12;
const MAX_HUELLAS: usize = 8;
/// Resultados que se piden a MusicBrainz al buscar grabaciones y discos.
const LIMITE_GRABACIONES: usize = 25;
const LIMITE_DISCOS: usize = 40;
const MAX_CARATULA_MIB: usize = 16;
const MAX_CARATULA_BYTES: usize = MAX_CARATULA_MIB * 1024 * 1024;
/// «01 Canción»: número de pista delante, de hasta 3 cifras.
const CIFRAS_NUMERO_PISTA_MAX: usize = 3;
/// Palabras de la aclaración que dicen que es otra versión de la canción.
const OTRA_VERSION: &[&str] = &["live", "remix", "edit", "mix", "acoustic", "instrumental", "atmos", "video", "demo", "karaoke", "cover", "version", "remaster", "mono", "a cappella", "acapella", "sped", "slowed"];

// Puntos de un lanzamiento para una grabación (búsqueda de la canción).
// Las tablas dan lo que se suma; lo que no está en ellas, el valor «OTRO».
const RESTA_VIDEO: i32 = 60;
/// Aclaración que no es lo pedido: si dice que es otra versión, más.
const RESTA_OTRA_VERSION: i32 = 30;
const RESTA_ACLARACION: i32 = 8;
/// Las palabras de una aclaración que cuentan como pedidas tienen más letras que esto.
const LETRAS_PALABRA_PEDIDA: usize = 2;
const PUNTOS_ESTADO: &[(&str, i32)] =
    &[("Official", 0), ("Promotion", -10), ("Withdrawn", -25), ("Cancelled", -25), ("Bootleg", -30), ("Pseudo-Release", -30)];
const PUNTOS_OTRO_ESTADO: i32 = -5;
const RESTA_SECUNDARIO: &[(&str, i32)] = &[("Compilation", 25), ("Live", 30), ("DJ-mix", 45), ("Remix", 30), ("Soundtrack", 5)];
const RESTA_OTRO_SECUNDARIO: i32 = 12;
const PUNTOS_PRIMARIO: &[(&str, i32)] = &[("Album", 10), ("EP", 6), ("Single", 3), ("Broadcast", -20)];
const PUNTOS_OTRO_PRIMARIO: i32 = -8;
const RESTA_VARIOS_ARTISTAS: i32 = 10;
/// El álbum no lleva letras latinas y lo pedido sí.
const RESTA_OTRA_ESCRITURA: i32 = 15;
/// Diferencia de duración (s, hasta) y sus puntos; más allá, `PUNTOS_DURACION_LEJANA`.
const PUNTOS_DURACION: &[(f64, i32)] = &[(3.0, 15), (8.0, 6), (20.0, -8)];
const PUNTOS_DURACION_LEJANA: i32 = -30;
/// Una grabación suelta, sin lanzamiento, parte con menos puntos.
const RESTA_SIN_LANZAMIENTO: i32 = 20;

// Puntos de un disco (búsqueda del álbum).
const PUNTOS_ESTADO_DISCO: &[(&str, i32)] = &[("Official", 0), ("Promotion", -10), ("Bootleg", -30), ("Pseudo-Release", -30)];
const PUNTOS_OTRO_ESTADO_DISCO: i32 = -15;
const PUNTOS_PRIMARIO_DISCO: &[(&str, i32)] = &[("Album", 6), ("EP", 3), ("Single", 3)];
const PUNTOS_OTRO_PRIMARIO_DISCO: i32 = 0;
const RESTA_SECUNDARIO_DISCO: i32 = 8;
/// Pistas: las mismas que el álbum; de más (se resta una por pista, con un
/// tope); de menos (no caben todas).
const PUNTOS_MISMAS_PISTAS: i32 = 20;
const PUNTOS_PISTAS_DE_MAS: i32 = 8;
const PEOR_PISTAS_DE_MAS: i32 = -10;
const PUNTOS_FALTAN_PISTAS: i32 = -25;
/// A igualdad, el CD o el digital antes que vinilo o casete (caras A/B,
/// números raros).
const RESTA_VINILO_CASETE: i32 = 2;

// Huella acústica.
/// Servicio que reconoce la huella.
const ACOUSTID: &str = "https://api.acoustid.org/v2/lookup";
/// Se reconocen los primeros 2 minutos.
const SEGUNDOS_HUELLA: u64 = 120;
/// Muestras enteras de 32 bits a 16 bits, y flotantes a 16 bits.
const BITS_A_16: u32 = 16;
const ESCALA_16_BITS: f64 = i16::MAX as f64;
/// Errores de AcoustID con mensaje propio.
const ACOUSTID_CLAVE_INVALIDA: i64 = 4;
const ACOUSTID_OCUPADO: i64 = 14;
/// Parecido de AcoustID: 0–1 a 0–100, y lo mínimo que se acepta.
const PARECIDO_MAX: f64 = 100.0;
const PARECIDO_MIN: u32 = 50;
/// Cover Art Archive, de donde se bajan las carátulas.
const CAA: &str = "https://coverartarchive.org";

/// Palabras que, dentro de unos paréntesis o corchetes, son cosa del vídeo y no del nombre de la canción.
const RUIDO_VIDEO: &[&str] = &[
    "official", "oficial", "video", "vídeo", "videoclip", "clip", "audio", "lyric", "lyrics", "letra", "letras",
    "visualizer", "visualiser", "hd", "hq", "4k", "1080p", "720p", "480p", "mv", "m/v", "music", "musical",
    "subtitulado", "subtitulada", "sub", "español", "espanol", "full", "version", "versión", "color", "coded",
    "remastered", "remasterizado", "remaster", "explicit", "clean", "premiere", "estreno", "high", "quality",
];

// ---------------------------------------------------------------- limpiar lo que se busca

/// ¿Es ruido de vídeo lo de dentro de unos paréntesis? Todas sus palabras tienen que serlo (o años), y al menos
/// una de las fuertes (video, lyric, audio, visualizer…): «(Live)» o «(Acoustic)» se quedan.
fn grupo_de_video(dentro: &str) -> bool {
    let palabras: Vec<String> = dentro
        .split(|c: char| c.is_whitespace() || matches!(c, '-' | '_' | ',' | '/' | '|' | '.' | '&' | '+'))
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .collect();
    if palabras.is_empty() {
        return true;
    }
    let fuerte = palabras.iter().any(|p| {
        matches!(
            p.as_str(),
            "video" | "vídeo" | "videoclip" | "clip" | "lyric" | "lyrics" | "letra" | "letras" | "visualizer" | "visualiser" | "audio" | "hd" | "hq" | "4k" | "1080p" | "720p" | "mv" | "m/v"
        )
    });
    fuerte && palabras.iter().all(|p| RUIDO_VIDEO.contains(&p.as_str()) || p.chars().all(|c| c.is_ascii_digit()))
}

/// Quita «(Official Video)», «[Lyrics]», «【MV】» y lo que va tras « | »; también «ft. X» / «(feat. X)», que en
/// MusicBrainz va en el artista y no en el título.
fn sin_ruido(t: &str) -> String {
    let t = t.split(" | ").next().unwrap_or(t);
    let mut out = String::new();
    let mut resto = t;
    while let Some(i) = resto.find(['(', '[', '【', '{']) {
        let abre = resto[i..].chars().next().unwrap_or('(');
        let cierra = match abre {
            '(' => ')',
            '[' => ']',
            '【' => '】',
            _ => '}',
        };
        let tras = &resto[i + abre.len_utf8()..];
        let Some(j) = tras.find(cierra) else { break };
        let dentro = &tras[..j];
        let feat = {
            let d = dentro.trim_start().to_lowercase();
            d.starts_with("feat") || d.starts_with("ft.") || d.starts_with("ft ") || d.starts_with("con ")
        };
        out.push_str(&resto[..i]);
        if !grupo_de_video(dentro) && !feat {
            out.push(abre);
            out.push_str(dentro);
            out.push(cierra);
        }
        resto = &tras[j + cierra.len_utf8()..];
    }
    out.push_str(resto);
    out.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches(|c: char| c == '-' || c == '–' || c.is_whitespace()).to_string()
}

/// «Canción ft. Otro» / «Artista feat. Otro» sin paréntesis: lo de detrás fuera (MusicBrainz busca mejor
/// con el artista principal).
fn sin_feat(t: &str) -> String {
    let bajo = t.to_lowercase();
    for marca in [" feat. ", " feat ", " ft. ", " ft ", " featuring "] {
        if let Some(i) = bajo.find(marca) {
            if i > 0 {
                return t[..i].trim().to_string();
            }
        }
    }
    t.trim().to_string()
}

/// Artista de un canal de vídeo: «BillieEilishVEVO» → «BillieEilish», «Billie Eilish - Topic» → «Billie Eilish».
fn artista_limpio(a: &str) -> String {
    let mut a = a.trim().to_string();
    for fin in [" - Topic", " - Tema", "VEVO", "Vevo", " Official", " Oficial"] {
        if a.len() > fin.len() && a.ends_with(fin) {
            a.truncate(a.len() - fin.len());
        }
    }
    let a = a.trim().to_string();
    if a == SIN_ARTISTA {
        String::new()
    } else {
        a
    }
}

/// Lo que se busca para una pista: título y artista sin los restos de la descarga. Si el título trae
/// «Artista - Canción» y el artista falta o es el canal (o es ese mismo artista), se parte.
pub fn consulta(titulo: &str, artista: &str) -> (String, String) {
    let mut artista = artista_limpio(artista);
    let mut t = sin_ruido(titulo);
    for guion in [" - ", " – ", " — "] {
        if let Some(i) = t.find(guion) {
            let (a, b) = (t[..i].trim().to_string(), t[i + guion.len()..].trim().to_string());
            let a_llano = llano(&a);
            let canal = artista.is_empty() || llano(&artista).replace(' ', "") == a_llano.replace(' ', "") || !b.is_empty() && llano(&artista).contains(&a_llano);
            if !a.is_empty() && !b.is_empty() && canal && !a.chars().all(|c| c.is_ascii_digit()) {
                artista = a;
                t = sin_ruido(&b);
            }
            break;
        }
    }
    // «01 Canción» / «01. Canción»: el número de pista fuera
    let cifras = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if (1..=CIFRAS_NUMERO_PISTA_MAX).contains(&cifras) && t.len() > cifras {
        let resto = t[cifras..].trim_start_matches(['.', '-', '_', ' ', ')']);
        if !resto.is_empty() {
            t = resto.to_string();
        }
    }
    (sin_feat(&t), sin_feat(&artista))
}

// ---------------------------------------------------------------- candidatos

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Candidato {
    /// grabación de MusicBrainz
    pub grabacion: String,
    /// lanzamiento (para la carátula y para enlazar)
    pub lanzamiento: String,
    /// grupo del lanzamiento (carátula de respaldo)
    pub grupo: String,
    pub titulo: String,
    pub artista: String,
    pub album: String,
    pub artista_album: String,
    /// «2019-03-29», «2019» o vacío
    pub fecha: String,
    pub numero: Option<u32>,
    pub disco: Option<u32>,
    /// discos del lanzamiento (si hay más de uno se escribe el disco)
    pub discos: u32,
    /// pistas del lanzamiento
    pub pistas: u32,
    /// «Álbum», «Sencillo», «EP», «Recopilatorio», «En directo»…
    pub tipo: String,
    /// aclaración de MusicBrainz («radio edit», «live, 2019…»)
    pub nota: String,
    /// segundos (0 si no se sabe)
    pub duracion: f64,
    /// lo que encaja (para ordenar; no se enseña)
    pub puntos: i32,
    /// 0–100 si salió por la huella acústica
    pub huella: Option<u32>,
}

/// Tipo primario y tipos secundarios del grupo de un lanzamiento.
fn tipos_de_grupo(rg: Option<&Value>) -> (String, Vec<String>) {
    let primario = rg.map(|r| texto(r, "primary-type")).unwrap_or_default();
    let secundarios = rg
        .and_then(|r| r.get("secondary-types"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    (primario, secundarios)
}

fn texto(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string()
}

fn nombre_tipo(primario: &str, secundarios: &[String]) -> String {
    for s in secundarios {
        let n = match s.as_str() {
            "Live" => "En directo",
            "Compilation" => "Recopilatorio",
            "Remix" => "Remezclas",
            "DJ-mix" => "Sesión de DJ",
            "Soundtrack" => "Banda sonora",
            "Demo" => "Maqueta",
            _ => continue,
        };
        return n.to_string();
    }
    match primario {
        "Album" => "Álbum",
        "Single" => "Sencillo",
        "EP" => "EP",
        "Broadcast" => "Emisión",
        "" => "",
        _ => "Otro",
    }
    .to_string()
}

/// ¿Lleva letras latinas? (para no proponer la edición japonesa a quien busca en letras latinas)
fn latino(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_alphabetic())
}

/// Puntos de un lanzamiento para una grabación: gana el álbum de estudio oficial y la duración parecida.
#[allow(clippy::too_many_arguments)]
fn puntuar(base_pts: i32, video: bool, nota: &str, pedido: &str, estado: &str, primario: &str, secundarios: &[String], artista_album: &str, album: &str, dur_mb: f64, dur: f64) -> i32 {
    let mut p = base_pts;
    if video {
        p -= RESTA_VIDEO;
    }
    let pedido = llano(pedido);
    if !nota.is_empty() {
        let n = llano(nota);
        let otra = OTRA_VERSION.iter().any(|w| n.split(' ').any(|x| x.starts_with(w)));
        // si se busca «… (live)» la aclaración «live» es justo lo pedido
        let pedida = n.split(' ').filter(|w| w.len() > LETRAS_PALABRA_PEDIDA).any(|w| pedido.split(' ').any(|x| x == w));
        if !pedida {
            p -= if otra { RESTA_OTRA_VERSION } else { RESTA_ACLARACION };
        }
    }
    p += de_tabla(PUNTOS_ESTADO, estado, PUNTOS_OTRO_ESTADO);
    for s in secundarios {
        p -= de_tabla(RESTA_SECUNDARIO, s, RESTA_OTRO_SECUNDARIO);
    }
    p += de_tabla(PUNTOS_PRIMARIO, primario, PUNTOS_OTRO_PRIMARIO);
    if llano(artista_album) == "various artists" {
        p -= RESTA_VARIOS_ARTISTAS;
    }
    if !latino(album) && latino(&pedido) {
        p -= RESTA_OTRA_ESCRITURA;
    }
    if dur > 0.0 && dur_mb > 0.0 {
        let d = (dur - dur_mb).abs();
        p += PUNTOS_DURACION.iter().find(|&&(hasta, _)| d <= hasta).map_or(PUNTOS_DURACION_LEJANA, |&(_, puntos)| puntos);
    }
    p
}

/// Los puntos de `clave` en una tabla de puntos, u `otro` si no está.
fn de_tabla(tabla: &[(&str, i32)], clave: &str, otro: i32) -> i32 {
    tabla.iter().find(|(k, _)| *k == clave).map_or(otro, |&(_, puntos)| puntos)
}

/// Los candidatos de una respuesta de la búsqueda de grabaciones (`/recording/?query=…`). `huellas`: puntos de
/// AcoustID por grabación (vacío si se buscó por texto). `dur`: duración del archivo en segundos.
pub fn candidatos_de_json(v: &Value, pedido: &str, dur: f64, huellas: &HashMap<String, u32>) -> Vec<Candidato> {
    let mut out: Vec<Candidato> = Vec::new();
    for g in v.get("recordings").and_then(Value::as_array).into_iter().flatten() {
        let grabacion = texto(g, "id");
        let titulo = texto(g, "title");
        if grabacion.is_empty() || titulo.is_empty() {
            continue;
        }
        let artista = credito(g.get("artist-credit"));
        let dur_g = g.get("length").and_then(Value::as_f64).unwrap_or(0.0) / MS_POR_SEGUNDO;
        let nota = texto(g, "disambiguation");
        let video = g.get("video").and_then(Value::as_bool).unwrap_or(false);
        let primera = texto(g, "first-release-date");
        let huella = huellas.get(&grabacion).copied();
        let base_pts = match huella {
            // por la huella, lo que cuenta es lo que dice AcoustID; la búsqueda solo trae los lanzamientos
            Some(h) => h as i32,
            None => g.get("score").and_then(Value::as_i64).unwrap_or(0) as i32,
        };
        let lanzamientos = g.get("releases").and_then(Value::as_array).cloned().unwrap_or_default();
        if lanzamientos.is_empty() {
            // grabación suelta, sin lanzamiento: solo título y artista
            out.push(Candidato {
                grabacion: grabacion.clone(),
                lanzamiento: String::new(),
                grupo: String::new(),
                titulo: titulo.clone(),
                artista: artista.clone(),
                album: String::new(),
                artista_album: String::new(),
                fecha: primera.clone(),
                numero: None,
                disco: None,
                discos: 0,
                pistas: 0,
                tipo: String::new(),
                nota: nota.clone(),
                duracion: dur_g,
                puntos: puntuar(base_pts - RESTA_SIN_LANZAMIENTO, video, &nota, pedido, "", "", &[], "", "", dur_g, dur),
                huella,
            });
            continue;
        }
        for l in &lanzamientos {
            let rg = l.get("release-group");
            let (primario, secundarios) = tipos_de_grupo(rg);
            let album = texto(l, "title");
            let artista_album = match l.get("artist-credit") {
                Some(c) => credito(Some(c)),
                None => artista.clone(),
            };
            let medio = l.get("media").and_then(Value::as_array).and_then(|m| m.first());
            let disco = medio.and_then(|m| m.get("position")).and_then(Value::as_u64).map(|n| n as u32);
            let numero = medio.and_then(|m| m.get("track-offset")).and_then(Value::as_u64).map(|n| n as u32 + 1);
            let pista = medio.and_then(|m| m.get("track")).and_then(Value::as_array).and_then(|t| t.first());
            let dur_p = pista.and_then(|t| t.get("length")).and_then(Value::as_f64).map(|x| x / MS_POR_SEGUNDO).unwrap_or(dur_g);
            // el título de la pista en ese lanzamiento puede llevar mayúsculas distintas: manda el de la grabación,
            // salvo que la pista diga otra cosa (p. ej. «(music video)»)
            let fecha = {
                let f = texto(l, "date");
                if f.is_empty() {
                    primera.clone()
                } else {
                    f
                }
            };
            let total = l.get("track-count").and_then(Value::as_u64).unwrap_or(0) as u32;
            let pistas_disco = medio.and_then(|m| m.get("track-count")).and_then(Value::as_u64).unwrap_or(0) as u32;
            // discos: si el disco de la pista es el 2.º o hay más pistas que las de su disco, hay varios
            let discos = match disco {
                Some(d) if d > 1 => d,
                _ if total > pistas_disco && pistas_disco > 0 => 2,
                _ => 1,
            };
            let puntos = puntuar(base_pts, video, &nota, pedido, &texto(l, "status"), &primario, &secundarios, &artista_album, &album, dur_p, dur);
            out.push(Candidato {
                grabacion: grabacion.clone(),
                lanzamiento: texto(l, "id"),
                grupo: rg.map(|r| texto(r, "id")).unwrap_or_default(),
                titulo: titulo.clone(),
                artista: artista.clone(),
                album,
                artista_album,
                fecha,
                numero,
                disco,
                discos,
                pistas: total,
                tipo: nombre_tipo(&primario, &secundarios),
                nota: nota.clone(),
                duracion: dur_p,
                puntos,
                huella,
            });
        }
    }
    ordenar(out)
}

/// Mejor primero; se queda un candidato por canción y álbum (las reediciones del mismo año sobran) y como mucho 12.
fn ordenar(mut v: Vec<Candidato>) -> Vec<Candidato> {
    v.sort_by(|a, b| {
        b.puntos
            .cmp(&a.puntos)
            // a igualdad, el más antiguo (el original antes que la reedición); sin fecha, al final
            .then_with(|| (a.fecha.is_empty()).cmp(&b.fecha.is_empty()))
            .then_with(|| a.fecha.cmp(&b.fecha))
    });
    let mut vistos = std::collections::HashSet::new();
    // un grupo de lanzamientos = el mismo disco en todas sus reediciones: basta con el mejor (y más antiguo)
    v.retain(|c| {
        let disco = if c.grupo.is_empty() { llano(&c.album) } else { c.grupo.clone() };
        vistos.insert(format!("{}|{}|{}|{}", llano(&c.titulo), disco, llano(&c.artista_album), llano(&c.nota)))
    });
    v.truncate(MAX_CANCIONES);
    v
}

/// Busca por título y artista. `dur`: duración del archivo (ayuda a elegir la versión).
pub fn buscar(titulo: &str, artista: &str, dur: f64) -> R<Vec<Candidato>> {
    let (t, a) = (frase(titulo), frase(artista));
    if t.is_empty() {
        return Err("Escribe el título.".into());
    }
    let pedido = format!("{t} {a}");
    let exacta = if a.is_empty() { format!("recording:\"{t}\"") } else { format!("recording:\"{t}\" AND artist:\"{a}\"") };
    let v = buscar_mb("recording", &exacta, LIMITE_GRABACIONES)?;
    let mut c = candidatos_de_json(&v, &pedido, dur, &HashMap::new());
    if c.is_empty() {
        // sin comillas: Lucene busca las palabras sueltas (erratas, signos, otro orden)
        let suelta = if a.is_empty() { format!("recording:({t})") } else { format!("recording:({t}) AND artist:({a})") };
        let v = buscar_mb("recording", &suelta, LIMITE_GRABACIONES)?;
        c = candidatos_de_json(&v, &pedido, dur, &HashMap::new());
        // la búsqueda suelta trae de todo: solo lo que se parece al título pedido
        c.retain(|x| base(&x.titulo).contains(&base(titulo)) || base(titulo).contains(&base(&x.titulo)));
    }
    Ok(c)
}

// ---------------------------------------------------------------- álbum entero

/// Un lanzamiento de la búsqueda de discos (sin sus pistas: se piden al elegirlo).
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Disco {
    pub id: String,
    pub grupo: String,
    pub titulo: String,
    pub artista: String,
    pub fecha: String,
    pub pais: String,
    /// «CD», «Digital Media», «12" Vinyl»… (el del primer medio, con «×2» si hay más)
    pub formato: String,
    pub pistas: u32,
    pub tipo: String,
    /// aclaración («discbox», «deluxe»…)
    pub nota: String,
    pub puntos: i32,
}

/// Los discos de una respuesta de la búsqueda de lanzamientos, mejor primero. `cuantas`: pistas que tiene el
/// álbum en la biblioteca (gana el disco que tiene justo esas).
pub fn discos_de_json(v: &Value, cuantas: usize) -> Vec<Disco> {
    let mut out: Vec<Disco> = Vec::new();
    for l in v.get("releases").and_then(Value::as_array).into_iter().flatten() {
        let id = texto(l, "id");
        if id.is_empty() {
            continue;
        }
        let rg = l.get("release-group");
        let (primario, secundarios) = tipos_de_grupo(rg);
        let medios = l.get("media").and_then(Value::as_array).cloned().unwrap_or_default();
        let formato = {
            let f = medios.first().map(|m| texto(m, "format")).unwrap_or_default();
            if medios.len() > 1 { format!("{f} ×{}", medios.len()) } else { f }
        };
        let pistas = l.get("track-count").and_then(Value::as_u64).unwrap_or(0) as u32;
        let artista = credito(l.get("artist-credit"));
        let mut p = l.get("score").and_then(Value::as_i64).unwrap_or(0) as i32;
        p += de_tabla(PUNTOS_ESTADO_DISCO, &texto(l, "status"), PUNTOS_OTRO_ESTADO_DISCO);
        p += de_tabla(PUNTOS_PRIMARIO_DISCO, &primario, PUNTOS_OTRO_PRIMARIO_DISCO);
        p -= RESTA_SECUNDARIO_DISCO * secundarios.len() as i32;
        if cuantas > 0 && pistas > 0 {
            let (n, c) = (pistas as i64, cuantas as i64);
            p += if n == c {
                PUNTOS_MISMAS_PISTAS
            } else if n > c {
                (PUNTOS_PISTAS_DE_MAS - (n - c) as i32).max(PEOR_PISTAS_DE_MAS)
            } else {
                PUNTOS_FALTAN_PISTAS
            };
        }
        if medios.iter().any(|m| texto(m, "format").contains("Vinyl") || texto(m, "format").contains("Cassette")) {
            p -= RESTA_VINILO_CASETE;
        }
        out.push(Disco {
            id,
            grupo: rg.map(|r| texto(r, "id")).unwrap_or_default(),
            titulo: texto(l, "title"),
            artista,
            fecha: texto(l, "date"),
            pais: texto(l, "country"),
            formato,
            pistas,
            tipo: nombre_tipo(&primario, &secundarios),
            nota: texto(l, "disambiguation"),
            puntos: p,
        });
    }
    out.sort_by(|a, b| b.puntos.cmp(&a.puntos).then_with(|| (a.fecha.is_empty()).cmp(&b.fecha.is_empty())).then_with(|| a.fecha.cmp(&b.fecha)));
    // la misma edición en varios países: basta con una (misma obra, mismas pistas, mismo formato)
    let mut vistos = std::collections::HashSet::new();
    out.retain(|d| vistos.insert(format!("{}|{}|{}|{}", d.grupo, d.pistas, d.formato, llano(&d.nota))));
    out.truncate(MAX_DISCOS);
    out
}

/// Busca el disco por su nombre y artista.
pub fn buscar_discos(album: &str, artista: &str, cuantas: usize) -> R<Vec<Disco>> {
    let (t, a) = (frase(album), frase(artista));
    if t.is_empty() {
        return Err("Escribe el álbum.".into());
    }
    let exacta = if a.is_empty() { format!("release:\"{t}\"") } else { format!("release:\"{t}\" AND artist:\"{a}\"") };
    let v = buscar_mb("release", &exacta, LIMITE_DISCOS)?;
    let mut d = discos_de_json(&v, cuantas);
    if d.is_empty() {
        let suelta = if a.is_empty() { format!("release:({t})") } else { format!("release:({t}) AND artist:({a})") };
        let v = buscar_mb("release", &suelta, LIMITE_DISCOS)?;
        d = discos_de_json(&v, cuantas);
    }
    Ok(d)
}

/// Un disco con todas sus pistas (para emparejarlas con las de la biblioteca).
pub fn disco(id: &str) -> R<super::etiquetas::Lanzamiento> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Err("Disco no válido.".into());
    }
    let v = pedir(&format!("{RAIZ}/release/{id}?inc=recordings+artist-credits+release-groups&fmt=json"))?;
    super::etiquetas::lanzamiento_de_json(&v).ok_or_else(|| "MusicBrainz no devolvió el disco.".to_string())
}

// ---------------------------------------------------------------- huella acústica (AcoustID)

/// Clave de aplicación de AcoustID con la que se compila Acracia (variable de entorno ACRACIA_ACOUSTID al
/// compilar); si no hay, la persona pone la suya en la ventana.
pub fn clave_incluida() -> Option<&'static str> {
    option_env!("ACRACIA_ACOUSTID").map(str::trim).filter(|s| !s.is_empty())
}

pub fn clave(b: &Biblioteca) -> Option<String> {
    b.ajuste("acoustid_clave").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).or_else(|| clave_incluida().map(str::to_string))
}

/// Huella de Chromaprint (la de `fpcalc`, comprimida y en base64) de los dos primeros minutos y duración entera
/// en segundos.
pub fn huella(ruta: &Path) -> R<(String, f64)> {
    use rusty_chromaprint::{Configuration, FingerprintCompressor};
    let (bruta, dur) = huella_bruta(ruta)?;
    let comprimida = FingerprintCompressor::from(&Configuration::preset_test2()).compress(&bruta);
    use base64::Engine;
    Ok((base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(comprimida), dur))
}

fn huella_bruta(ruta: &Path) -> R<(Vec<u32>, f64)> {
    use crate::audio::formato::Bloque;
    use rusty_chromaprint::{Configuration, Fingerprinter};

    let mut dec = crate::audio::decodificador::Decodificador::abrir(ruta)?;
    let (frecuencia, canales) = (dec.origen().frecuencia, dec.origen().canales.max(1) as u32);
    if dec.origen().dop {
        return Err("No se puede reconocer un DSD por DoP.".into());
    }
    let config = Configuration::preset_test2();
    let mut fp = Fingerprinter::new(&config);
    fp.start(frecuencia, canales).map_err(|e| format!("Huella: {e:?}"))?;
    let tope = frecuencia as u64 * canales as u64 * SEGUNDOS_HUELLA;
    let mut leidas = 0u64;
    let mut buf: Vec<i16> = Vec::new();
    while leidas < tope {
        let Some(b) = dec.siguiente()? else { break };
        buf.clear();
        match b {
            Bloque::Entero(v) => buf.extend(v.iter().map(|&x| (x >> BITS_A_16) as i16)),
            Bloque::Flotante(v) => buf.extend(v.iter().map(|&x| (x.clamp(-1.0, 1.0) * ESCALA_16_BITS).round() as i16)),
        }
        let quedan = (tope - leidas) as usize;
        let n = buf.len().min(quedan);
        // múltiplo de los canales
        let n = n - n % canales as usize;
        fp.consume(&buf[..n]);
        leidas += n as u64;
    }
    fp.finish();
    if fp.fingerprint().is_empty() {
        return Err("El audio es demasiado corto para reconocerlo.".into());
    }
    let dur = dec.duracion().filter(|d| *d > 0.0).unwrap_or(leidas as f64 / (frecuencia as f64 * canales as f64));
    Ok((fp.fingerprint().to_vec(), dur))
}

/// Grabaciones de MusicBrainz que AcoustID da para una huella, con su parecido (0–100), mejor primero.
pub fn grabaciones_de_acoustid(v: &Value) -> R<Vec<(String, u32)>> {
    if v.get("status").and_then(Value::as_str) != Some("ok") {
        let codigo = v.get("error").and_then(|e| e.get("code")).and_then(Value::as_i64).unwrap_or(0);
        let msj = v.get("error").and_then(|e| e.get("message")).and_then(Value::as_str).unwrap_or("error");
        return Err(match codigo {
            ACOUSTID_CLAVE_INVALIDA => "La clave de AcoustID no vale.".to_string(),
            ACOUSTID_OCUPADO => "AcoustID está ocupado; prueba en un momento.".to_string(),
            _ => format!("AcoustID: {msj}"),
        });
    }
    let mut out: Vec<(String, u32)> = Vec::new();
    for r in v.get("results").and_then(Value::as_array).into_iter().flatten() {
        let puntos = (r.get("score").and_then(Value::as_f64).unwrap_or(0.0) * PARECIDO_MAX).round() as u32;
        if puntos < PARECIDO_MIN {
            continue;
        }
        for g in r.get("recordings").and_then(Value::as_array).into_iter().flatten() {
            if let Some(id) = g.get("id").and_then(Value::as_str) {
                if !out.iter().any(|(x, _)| x == id) {
                    out.push((id.to_string(), puntos));
                }
            }
        }
    }
    out.sort_by(|a, b| b.1.cmp(&a.1));
    out.truncate(MAX_HUELLAS);
    Ok(out)
}

/// Reconoce el archivo por cómo suena: huella → AcoustID → lanzamientos en MusicBrainz.
pub fn reconocer(ruta: &Path, clave: &str) -> R<Vec<Candidato>> {
    let (fp, dur) = huella(ruta)?;
    let cuerpo = [("client", clave.to_string()), ("duration", format!("{}", dur.round() as u64)), ("fingerprint", fp), ("meta", "recordings".to_string()), ("format", "json".to_string())];
    let pares: Vec<(&str, &str)> = cuerpo.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let respuesta = match crate::red::agente().post(ACOUSTID).set("User-Agent", AGENTE_MB).send_form(&pares) {
        Ok(r) => r,
        // AcoustID responde los errores (clave mala…) con 400 y el motivo en JSON
        Err(ureq::Error::Status(_, r)) => r,
        Err(ureq::Error::Transport(t)) => return Err(format!("No se pudo conectar con AcoustID: {t}")),
    };
    let texto = respuesta.into_string().map_err(|e| format!("Respuesta de AcoustID cortada: {e}"))?;
    let v: Value = serde_json::from_str(&texto).map_err(|_| "Respuesta de AcoustID ilegible.".to_string())?;
    let grabaciones = grabaciones_de_acoustid(&v)?;
    if grabaciones.is_empty() {
        return Ok(Vec::new());
    }
    let consulta = grabaciones.iter().map(|(id, _)| format!("rid:{id}")).collect::<Vec<_>>().join(" OR ");
    let mb = buscar_mb("recording", &consulta, LIMITE_GRABACIONES)?;
    let huellas: HashMap<String, u32> = grabaciones.into_iter().collect();
    Ok(candidatos_de_json(&mb, "", dur, &huellas))
}

// ---------------------------------------------------------------- carátula (Cover Art Archive)

fn bajar(url: &str) -> R<Option<(String, Vec<u8>)>> {
    match crate::red::agente().get(url).set("User-Agent", AGENTE_MB).call() {
        Ok(r) => {
            let mut bytes = Vec::new();
            r.into_reader().take(MAX_CARATULA_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|e| format!("Carátula cortada: {e}"))?;
            if bytes.len() > MAX_CARATULA_BYTES {
                return Err(format!("La carátula supera los {MAX_CARATULA_MIB} MiB."));
            }
            Ok(super::portada::mime_de(&bytes).map(|m| (m.to_string(), bytes)))
        }
        Err(ureq::Error::Status(NO_ENCONTRADO, _)) => Ok(None), // no tiene carátula
        Err(ureq::Error::Status(c, _)) => Err(format!("Cover Art Archive respondió con el código {c}")),
        Err(ureq::Error::Transport(t)) => Err(format!("No se pudo conectar con Cover Art Archive: {t}")),
    }
}

/// Portada delantera del lanzamiento (o, si no tiene, la de su grupo). `tam`: 250, 500 o 1200 px.
pub fn caratula(lanzamiento: &str, grupo: &str, tam: u32) -> R<Option<(String, Vec<u8>)>> {
    let id_ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    if id_ok(lanzamiento) {
        if let Some(x) = bajar(&format!("{CAA}/release/{lanzamiento}/front-{tam}"))? {
            return Ok(Some(x));
        }
    }
    if id_ok(grupo) {
        return bajar(&format!("{CAA}/release-group/{grupo}/front-{tam}"));
    }
    Ok(None)
}

// ---------------------------------------------------------------- canciones sin datos

/// ¿Le faltan datos a esta pista, tal y como está en la base (lo que dicen sus etiquetas)? Sin título (el
/// título es el nombre del archivo), sin artista, o con los de una descarga de vídeo.
pub fn falta(ruta: &str, titulo: &str, artista: &str) -> bool {
    let stem = Path::new(ruta).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if ruta.contains(".iso#") || crate::audio::dsd::es_dsd(Path::new(ruta)) {
        return false;
    }
    if artista == SIN_ARTISTA || titulo == stem {
        return true;
    }
    sin_ruido(titulo) != titulo.split_whitespace().collect::<Vec<_>>().join(" ") || artista_limpio(artista) != artista.trim()
}

impl Biblioteca {
    /// Ids de las pistas que parecen no tener datos (ver `falta`).
    pub fn sin_datos(&self) -> Vec<i64> {
        let Ok(mut st) = self.db.prepare("SELECT id, ruta, titulo, artista FROM pistas WHERE duplicado_de IS NULL") else {
            return Vec::new();
        };
        st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))
            .map(|it| it.flatten().filter(|(_, ruta, t, a)| falta(ruta, t, a)).map(|(id, ..)| id).collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limpia_lo_de_youtube() {
        assert_eq!(consulta("Billie Eilish - bad guy (Official Music Video)", "BillieEilishVEVO"), ("bad guy".into(), "Billie Eilish".into()));
        assert_eq!(consulta("Rosalía - MALAMENTE (Cap.1: Augurio) [Video Oficial]", ""), ("MALAMENTE (Cap.1: Augurio)".into(), "Rosalía".into()));
        assert_eq!(consulta("Soda Stereo - De Música Ligera (Official Audio) | HD", "Soda Stereo - Topic"), ("De Música Ligera".into(), "Soda Stereo".into()));
        assert_eq!(consulta("Bad Bunny ft. Drake - MIA (Lyrics/Letra)", "Artista desconocido"), ("MIA".into(), "Bad Bunny".into()));
        assert_eq!(consulta("Taki Taki ft. Selena Gomez", "DJ Snake"), ("Taki Taki".into(), "DJ Snake".into()));
        assert_eq!(consulta("Despacito (feat. Daddy Yankee)", "Luis Fonsi"), ("Despacito".into(), "Luis Fonsi".into()));
        // lo que no es del vídeo se queda
        assert_eq!(consulta("Hurt (Live)", "Johnny Cash"), ("Hurt (Live)".into(), "Johnny Cash".into()));
        assert_eq!(consulta("03 - Paranoid Android", "Radiohead"), ("Paranoid Android".into(), "Radiohead".into()));
        // con artista de verdad y un guion dentro del título, no se parte
        assert_eq!(consulta("Rock - Paper - Scissors", "Katie Melua"), ("Rock - Paper - Scissors".into(), "Katie Melua".into()));
    }

    #[test]
    fn sabe_que_falta() {
        assert!(falta("C:/m/Billie Eilish - bad guy.mp3", "Billie Eilish - bad guy", "Artista desconocido"));
        assert!(falta("C:/m/x.mp3", "bad guy (Official Video)", "BillieEilishVEVO"));
        assert!(!falta("C:/m/02 bad guy.flac", "bad guy", "Billie Eilish"));
        assert!(!falta("C:/m/02 Hurt.flac", "Hurt (Live)", "Johnny Cash"));
    }

    /// Respuesta real de MusicBrainz (2026-12-10, recortada) para «bad guy» de Billie Eilish.
    const BAD_GUY: &str = r#"{"recordings":[
 {"id":"694da04d","score":100,"title":"bad guy","length":194000,"video":null,"artist-credit":[{"name":"Billie Eilish"}],"first-release-date":"2019-03-29","releases":[
  {"id":"d262ed02","title":"L'Intégrale de ses albums","status":"Official","date":"2025-11-21","track-count":43,"artist-credit":[{"name":"Billie Eilish"}],"release-group":{"id":"cb32","primary-type":"Album","secondary-types":["Compilation"]},"media":[{"position":1,"track-count":17,"track-offset":1,"track":[{"number":"2","title":"bad guy","length":194080}]}]},
  {"id":"9dc71fdf","title":"WHEN WE ALL FALL ASLEEP, WHERE DO WE GO?","status":"Official","date":"2025","track-count":14,"artist-credit":[{"name":"Billie Eilish"}],"release-group":{"id":"7237","primary-type":"Album"},"media":[{"position":1,"track-count":14,"track-offset":1,"track":[{"number":"A2","title":"bad guy"}]}]},
  {"id":"12a9535f","title":"Girl Power | International Women's day","status":"Withdrawn","track-count":57,"artist-credit":[{"name":"Various Artists"}],"release-group":{"id":"f68d","primary-type":"Album","secondary-types":["Compilation"]},"media":[{"position":1,"track-count":57,"track-offset":44,"track":[{"number":"45","title":"Bad Guy","length":194000}]}]},
  {"id":"1f556c78","title":"WHEN WE ALL FALL ASLEEP, WHERE DO WE GO?","status":"Official","track-count":17,"artist-credit":[{"name":"Billie Eilish"}],"release-group":{"id":"7237","primary-type":"Album"},"media":[{"position":1,"track-count":17,"track-offset":1,"track":[{"number":"2","title":"bad guy","length":194000}]}]}]},
 {"id":"f8c8ea7a","score":100,"title":"bad guy","length":175000,"disambiguation":"radio edit","video":null,"artist-credit":[{"name":"Billie Eilish"}],"first-release-date":"2019-06-14","releases":[
  {"id":"4e3b40d6","title":"Disco Radio Winter","status":"Official","date":"2019-10-25","track-count":40,"artist-credit":[{"name":"Various Artists"}],"release-group":{"id":"ef0e","primary-type":"Album","secondary-types":["Compilation"]},"media":[{"position":2,"track-count":20,"track-offset":14,"track":[{"number":"15","title":"bad guy","length":177360}]}]}]},
 {"id":"74420eef","score":100,"title":"bad guy","disambiguation":"live, 2019-11-06: Third Man Records, Nashville, TN, United States","video":null,"artist-credit":[{"name":"Billie Eilish"}],"first-release-date":"2019-12-06","releases":[
  {"id":"70d10dbc","title":"Live at Third Man Records","status":"Official","date":"2019-12-06","track-count":10,"artist-credit":[{"name":"Billie Eilish"}],"release-group":{"id":"fbd0","primary-type":"Album","secondary-types":["Live"]},"media":[{"position":1,"track-count":10,"track-offset":2,"track":[{"number":"A3","title":"bad guy"}]}]}]},
 {"id":"20aeeea6","score":100,"title":"bad guy","length":194080,"disambiguation":"Dolby Atmos","video":null,"artist-credit":[{"name":"Billie Eilish"}],"first-release-date":"2019-03-29","releases":[
  {"id":"27fa99cb","title":"WHEN WE ALL FALL ASLEEP, WHERE DO WE GO?","status":"Official","date":"2019-03-29","track-count":14,"artist-credit":[{"name":"Billie Eilish"}],"release-group":{"id":"7237","primary-type":"Album"},"media":[{"position":1,"track-count":14,"track-offset":1,"track":[{"number":"2","title":"bad guy","length":194080}]}]}]},
 {"id":"5fa39768","score":100,"title":"bad guy","length":205000,"disambiguation":"music video","video":true,"artist-credit":[{"name":"Billie Eilish"}],"first-release-date":"2019-03-29","releases":[
  {"id":"8279c36a","title":"bad guy","status":"Official","date":"2019-03-29","track-count":1,"artist-credit":[{"name":"Billie Eilish"}],"release-group":{"id":"a101","primary-type":"Single"},"media":[{"position":1,"track-count":1,"track-offset":0,"track":[{"number":"1","title":"bad guy","length":205000}]}]},
  {"id":"232d1735","title":"ホエン・ウィー・オール・フォール・アスリープ、ホエア・ドゥー・ウィー・ゴー?","status":"Official","date":"2020-12-18","track-count":26,"artist-credit":[{"name":"ビリー・アイリッシュ"}],"release-group":{"id":"7237","primary-type":"Album"},"media":[{"position":2,"track-count":8,"track-offset":0,"track":[{"number":"1","title":"bad guy (music video)","length":207000}]}]}]}
]}"#;

    #[test]
    fn el_album_de_estudio_gana() {
        let v: Value = serde_json::from_str(BAD_GUY).unwrap();
        let c = candidatos_de_json(&v, "bad guy Billie Eilish", 194.1, &HashMap::new());
        let p = &c[0];
        assert_eq!(p.album, "WHEN WE ALL FALL ASLEEP, WHERE DO WE GO?");
        assert_eq!(p.grabacion, "694da04d");
        assert_eq!(p.numero, Some(2));
        assert_eq!(p.disco, Some(1));
        assert_eq!(p.discos, 1);
        assert_eq!(p.artista_album, "Billie Eilish");
        assert_eq!(p.tipo, "Álbum");
        // el CD sin fecha toma la de la grabación
        assert!(p.fecha.starts_with("2019"), "{}", p.fecha);
        // el vídeo, el directo y la recopilación van detrás
        let pos = |id: &str| c.iter().position(|x| x.lanzamiento == id).unwrap_or(99);
        assert!(pos("70d10dbc") > 2);
        assert!(pos("8279c36a") > 2);
        assert!(pos("12a9535f") > pos("d262ed02"));
        assert_eq!(c.iter().filter(|x| llano(&x.album) == llano("WHEN WE ALL FALL ASLEEP, WHERE DO WE GO?") && x.fecha.starts_with("2019") && x.nota.is_empty()).count(), 1, "una sola reedición igual");
        // disco 2 de 40 pistas: varios discos
        let radio = c.iter().find(|x| x.lanzamiento == "4e3b40d6").unwrap();
        assert_eq!((radio.disco, radio.discos, radio.numero), (Some(2), 2, Some(15)));
    }

    #[test]
    fn la_duracion_elige_la_version() {
        let v: Value = serde_json::from_str(BAD_GUY).unwrap();
        // un archivo de 2:55 es el «radio edit»
        let c = candidatos_de_json(&v, "bad guy Billie Eilish", 175.0, &HashMap::new());
        let pos = |id: &str| c.iter().position(|x| x.grabacion == id).unwrap();
        assert!(pos("f8c8ea7a") < pos("74420eef"));
    }

    #[test]
    fn lee_acoustid() {
        let ok: Value = serde_json::from_str(r#"{"status":"ok","results":[{"id":"a","score":0.97,"recordings":[{"id":"694da04d"},{"id":"20aeeea6"}]},{"id":"b","score":0.3,"recordings":[{"id":"zz"}]}]}"#).unwrap();
        assert_eq!(grabaciones_de_acoustid(&ok).unwrap(), vec![("694da04d".to_string(), 97), ("20aeeea6".to_string(), 97)]);
        let mal: Value = serde_json::from_str(r#"{"error": {"code": 4, "message": "invalid API key"}, "status": "error"}"#).unwrap();
        assert_eq!(grabaciones_de_acoustid(&mal).unwrap_err(), "La clave de AcoustID no vale.");
        // por la huella manda AcoustID: la grabación con más parecido gana aunque la búsqueda diga otra cosa
        let v: Value = serde_json::from_str(BAD_GUY).unwrap();
        let h: HashMap<String, u32> = [("694da04d".to_string(), 97), ("74420eef".to_string(), 60)].into_iter().collect();
        let c = candidatos_de_json(&v, "", 194.0, &h);
        assert_eq!(c[0].grabacion, "694da04d");
        assert_eq!(c[0].huella, Some(97));
    }

    /// La huella se parece a la de `fpcalc` (Chromaprint oficial), si está instalado: no es idéntica bit a bit
    /// porque el remuestreo a 11 025 Hz no es el mismo, pero AcoustID compara por parecido.
    #[test]
    fn huella_como_fpcalc() {
        let dir = std::env::temp_dir().join(format!("acracia-huella-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ruta = dir.join("tono.flac");
        // algo con cambios (ruido rosa con un barrido), no un tono fijo
        let hecho = std::process::Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "anoisesrc=d=30:c=pink:r=44100:a=0.3:s=7", "-f", "lavfi", "-i", "sine=f=220:d=30",
                "-filter_complex", "[0][1]amix=inputs=2,vibrato=f=0.5:d=0.9,aformat=channel_layouts=stereo", "-sample_fmt", "s16"])
            .arg(&ruta)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        let fpcalc = std::process::Command::new("fpcalc").args(["-raw", "-plain"]).arg(&ruta).output();
        let (true, Ok(salida)) = (hecho, fpcalc) else { return };
        if !salida.status.success() {
            return;
        }
        let suya: Vec<u32> = String::from_utf8_lossy(&salida.stdout).trim().split(',').filter_map(|x| x.trim().parse::<i64>().ok()).map(|x| x as u32).collect();
        let (nuestra, dur) = huella_bruta(&ruta).unwrap();
        assert!((dur - 30.0).abs() < 0.1, "{dur}");
        let n = suya.len().min(nuestra.len());
        assert!(n > 100 && (suya.len() as i64 - nuestra.len() as i64).abs() < 5, "{} {}", suya.len(), nuestra.len());
        let distintos: u32 = (0..n).map(|i| (suya[i] ^ nuestra[i]).count_ones()).sum();
        let tasa = distintos as f64 / (n as f64 * 32.0);
        eprintln!("huella: {n} subhuellas, {:.2} % de bits distintos", tasa * 100.0);
        assert!(tasa < 0.1, "bits distintos: {:.1} %", tasa * 100.0);
        assert!(!huella(&ruta).unwrap().0.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Respuesta real de MusicBrainz (2026-12-10, recortada) para «In Rainbows» de Radiohead.
    #[test]
    fn el_disco_con_esas_pistas_gana() {
        let v: Value = serde_json::from_str(r#"{"releases":[
 {"id":"ea92a194","score":100,"title":"In Rainbows","status":"Official","date":"2007-12-03","country":"GB","track-count":28,"disambiguation":"discbox","artist-credit":[{"name":"Radiohead"}],"release-group":{"id":"6e33","primary-type":"Album"},"media":[{"format":"12\" Vinyl","track-count":6},{"format":"12\" Vinyl","track-count":4},{"format":"CD","track-count":10},{"format":"Enhanced CD","track-count":8}]},
 {"id":"cb05d8c5","score":100,"title":"In Rainbows","status":"Official","date":"2009-06-09","country":"XW","track-count":18,"artist-credit":[{"name":"Radiohead"}],"release-group":{"id":"6e33","primary-type":"Album"},"media":[{"format":"Digital Media","track-count":10},{"format":"Digital Media","track-count":8}]},
 {"id":"cd061329","score":100,"title":"In Rainbows","status":"Official","date":"2008-01-01","country":"US","track-count":10,"disambiguation":"united pressing","artist-credit":[{"name":"Radiohead"}],"release-group":{"id":"6e33","primary-type":"Album"},"media":[{"format":"12\" Vinyl","track-count":10}]},
 {"id":"3b408cb5","score":100,"title":"In Rainbows","status":"Official","date":"2007-12-26","country":"JP","track-count":10,"artist-credit":[{"name":"Radiohead"}],"release-group":{"id":"6e33","primary-type":"Album"},"media":[{"format":"CD","track-count":10}]},
 {"id":"3e71085d","score":100,"title":"In Rainbows","status":"Promotion","date":"2008","country":"US","track-count":18,"artist-credit":[{"name":"Radiohead"}],"release-group":{"id":"6e33","primary-type":"Album"},"media":[{"format":"CD-R","track-count":18}]},
 {"id":"68e18fe3","score":100,"title":"In Rainbows","status":"Official","date":"2010-05-26","country":"JP","track-count":18,"artist-credit":[{"name":"Radiohead"}],"release-group":{"id":"6e33","primary-type":"Album"},"media":[{"format":"CD","track-count":10},{"format":"CD","track-count":8}]}
]}"#).unwrap();
        let d = discos_de_json(&v, 10);
        assert_eq!(d[0].id, "3b408cb5", "{:?}", d.iter().map(|x| &x.id).collect::<Vec<_>>());
        assert_eq!((d[0].pistas, d[0].formato.as_str(), d[0].tipo.as_str()), (10, "CD", "Álbum"));
        // con las 18 (el disco extra), la edición de dos discos
        let d = discos_de_json(&v, 18);
        assert!(d[0].pistas == 18 && d[0].formato.ends_with("×2"), "{:?}", d[0]);
    }
}