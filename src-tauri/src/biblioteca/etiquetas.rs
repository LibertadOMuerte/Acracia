//! Álbumes partidos por etiquetas que solo difieren en signos, mayúsculas o acentos («Where Do We Go?» y
//! «Where Do We Go»): se busca el álbum en MusicBrainz, se comprueba qué lanzamiento contiene las pistas de la
//! biblioteca y, cuando la persona lo confirma, se escriben en los archivos el álbum, el artista del álbum y el
//! número de pista correctos. Las ediciones con otro nombre («Bodypop (Special Edition)») nunca se juntan. Antes de escribir se guardan las etiquetas que
//! había, para poder deshacer el último cambio.
//!
//! La interfaz (ui/revisar.js) decide qué álbumes revisar y qué archivos cambiar; aquí solo se busca y se escribe.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use lofty::config::WriteOptions;
use lofty::file::TaggedFileExt;
use lofty::tag::{Accessor, ItemKey, Tag, TagExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;

type R<T> = Result<T, String>;

// ---------------------------------------------------------------- MusicBrainz

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct PistaMb {
    pub disco: u32,
    pub numero: u32,
    pub titulo: String,
    /// segundos (0 si MusicBrainz no la sabe)
    pub duracion: f64,
}

#[derive(Serialize, Clone, Debug)]
pub struct Lanzamiento {
    pub id: String,
    pub titulo: String,
    pub artista: String,
    pub fecha: String,
    pub pistas: Vec<PistaMb>,
    /// cuántos de los títulos de la biblioteca están en este lanzamiento
    pub coinciden: usize,
}

const RAIZ: &str = "https://musicbrainz.org/ws/2";
const AGENTE_MB: &str = concat!("Acracia/", env!("CARGO_PKG_VERSION"), " ( reproductor de escritorio )");
/// lanzamientos que se miran como mucho por búsqueda (cada uno es una petición)
const MAX_LANZAMIENTOS: usize = 6;

/// MusicBrainz pide no pasar de una petición por segundo.
fn esperar_turno() {
    static ULTIMA: Mutex<Option<Instant>> = Mutex::new(None);
    let mut u = ULTIMA.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = *u {
        let pasado = t.elapsed();
        if pasado < Duration::from_millis(1100) {
            std::thread::sleep(Duration::from_millis(1100) - pasado);
        }
    }
    *u = Some(Instant::now());
}

fn pedir(url: &str) -> R<Value> {
    for intento in 0..3 {
        esperar_turno();
        match crate::autoeq::agente().get(url).set("User-Agent", AGENTE_MB).set("Accept", "application/json").call() {
            Ok(r) => {
                let texto = r.into_string().map_err(|e| format!("Respuesta de MusicBrainz cortada: {e}"))?;
                return serde_json::from_str(&texto).map_err(|e| format!("Respuesta de MusicBrainz ilegible: {e}"));
            }
            // 503 = demasiadas peticiones: se espera y se repite
            Err(ureq::Error::Status(503, _)) if intento < 2 => std::thread::sleep(Duration::from_secs(2)),
            Err(ureq::Error::Status(c, _)) => return Err(format!("MusicBrainz respondió con el código {c}")),
            Err(ureq::Error::Transport(t)) => return Err(format!("No se pudo conectar con MusicBrainz: {t}")),
        }
    }
    Err("MusicBrainz está ocupado; prueba más tarde".into())
}

/// Texto para comparar: sin mayúsculas, acentos ni signos.
pub fn llano(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(|c| c.to_lowercase()) {
        let c = sin_acento(c);
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
    }
    out.trim_end().to_string()
}

fn sin_acento(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        _ => c,
    }
}

/// El título sin lo que va entre paréntesis o corchetes («Bodypop (Special Edition)» → «bodypop»).
pub fn base(s: &str) -> String {
    let mut out = String::new();
    let mut hondo = 0i32;
    for c in s.chars() {
        match c {
            '(' | '[' | '{' => hondo += 1,
            ')' | ']' | '}' => hondo = (hondo - 1).max(0),
            _ if hondo == 0 => out.push(c),
            _ => {}
        }
    }
    llano(&out)
}

/// ¿Es el mismo título de canción? Igual sin signos, o igual sin lo de entre paréntesis
/// («Bad Guy» y «bad guy (feat. …)»).
fn mismo_titulo(a: &str, b: &str) -> bool {
    let (la, lb) = (llano(a), llano(b));
    !la.is_empty() && (la == lb || (!base(a).is_empty() && base(a) == base(b)))
}

/// Comillas fuera: van dentro de una frase entre comillas en la consulta de Lucene.
fn frase(s: &str) -> String {
    s.chars().filter(|c| *c != '"' && *c != '\\').collect::<String>().trim().to_string()
}

fn codificar(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Lee un lanzamiento con sus pistas (`/release/{id}?inc=recordings+artist-credits`).
pub fn lanzamiento_de_json(v: &Value) -> Option<Lanzamiento> {
    let id = v.get("id")?.as_str()?.to_string();
    let titulo = v.get("title")?.as_str()?.to_string();
    let artista = credito(v.get("artist-credit"));
    let fecha = v.get("date").and_then(Value::as_str).unwrap_or("").to_string();
    let mut pistas = Vec::new();
    for (i, medio) in v.get("media").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let disco = medio.get("position").and_then(Value::as_u64).unwrap_or(i as u64 + 1) as u32;
        for (j, t) in medio.get("tracks").and_then(Value::as_array).into_iter().flatten().enumerate() {
            let numero = t
                .get("position")
                .and_then(Value::as_u64)
                .or_else(|| t.get("number").and_then(Value::as_str).and_then(|s| s.parse().ok()))
                .unwrap_or(j as u64 + 1) as u32;
            let titulo = t
                .get("title")
                .and_then(Value::as_str)
                .or_else(|| t.get("recording").and_then(|r| r.get("title")).and_then(Value::as_str))
                .unwrap_or("")
                .to_string();
            let duracion = t.get("length").and_then(Value::as_f64).unwrap_or(0.0) / 1000.0;
            pistas.push(PistaMb { disco, numero, titulo, duracion });
        }
    }
    Some(Lanzamiento { id, titulo, artista, fecha, pistas, coinciden: 0 })
}

fn credito(v: Option<&Value>) -> String {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|c| {
                    let n = c.get("name").and_then(Value::as_str).unwrap_or("");
                    format!("{n}{}", c.get("joinphrase").and_then(Value::as_str).unwrap_or(""))
                })
                .collect::<String>()
        })
        .unwrap_or_default()
}

/// Cuántos títulos de la biblioteca están en el lanzamiento.
pub fn contar_coincidencias(l: &Lanzamiento, titulos: &[String]) -> usize {
    titulos.iter().filter(|t| l.pistas.iter().any(|p| mismo_titulo(t, &p.titulo))).count()
}

/// Elige el mejor lanzamiento: el que contiene más pistas de la biblioteca; si empatan, el que se llama como el
/// nombre preferido (el del grupo más grande: así se reescriben menos archivos) y luego el más corto (la edición
/// normal antes que la de lujo).
pub fn elegir(mut ls: Vec<Lanzamiento>, titulos: &[String], preferido: &str) -> Option<Lanzamiento> {
    for l in &mut ls {
        l.coinciden = contar_coincidencias(l, titulos);
    }
    let pref = llano(preferido);
    ls.into_iter().filter(|l| l.coinciden > 0).max_by(|a, b| {
        a.coinciden
            .cmp(&b.coinciden)
            .then_with(|| (llano(&a.titulo) == pref).cmp(&(llano(&b.titulo) == pref)))
            .then_with(|| b.pistas.len().cmp(&a.pistas.len()))
    })
}

/// Busca en MusicBrainz el lanzamiento que mejor encaja con estas pistas. `albumes` son los nombres con que aparece
/// en la biblioteca (el primero, el preferido); `titulos`, las canciones de todos ellos.
pub fn buscar(artista: &str, albumes: &[String], titulos: &[String]) -> R<Option<Lanzamiento>> {
    let mut ids: Vec<String> = Vec::new();
    let mut vistos_base = std::collections::HashSet::new();
    for nombre in albumes {
        // se busca por el nombre entero: una edición con otro nombre («Bodypop (Special Edition)» frente a
        // «Bodypop») es otro álbum y nunca se propone
        let b = frase(nombre);
        if b.is_empty() || !vistos_base.insert(llano(&b)) {
            continue;
        }
        let consulta = format!("release:\"{}\" AND artist:\"{}\"", b, frase(artista));
        let v = pedir(&format!("{RAIZ}/release/?query={}&fmt=json&limit=8", codificar(&consulta)))?;
        for r in v.get("releases").and_then(Value::as_array).into_iter().flatten() {
            // la búsqueda es aproximada: solo los que se llaman como alguno de los nombres de la biblioteca
            // (igual sin mayúsculas ni signos)
            let t = r.get("title").and_then(Value::as_str).unwrap_or("");
            if !albumes.iter().any(|a| llano(a) == llano(t)) {
                continue;
            }
            if let Some(id) = r.get("id").and_then(Value::as_str) {
                if !ids.iter().any(|x| x == id) {
                    ids.push(id.to_string());
                }
            }
        }
    }
    let mut ls = Vec::new();
    let mut vistos = std::collections::HashSet::new();
    for id in ids.iter().take(MAX_LANZAMIENTOS * 2) {
        if ls.len() >= MAX_LANZAMIENTOS {
            break;
        }
        let v = pedir(&format!("{RAIZ}/release/{id}?inc=recordings+artist-credits&fmt=json"))?;
        if let Some(l) = lanzamiento_de_json(&v) {
            // reediciones con el mismo título y las mismas pistas: con una basta
            let firma = format!("{}|{}", llano(&l.titulo), l.pistas.iter().map(|p| llano(&p.titulo)).collect::<Vec<_>>().join("|"));
            if vistos.insert(firma) {
                ls.push(l);
            }
        }
    }
    Ok(elegir(ls, titulos, albumes.first().map(String::as_str).unwrap_or("")))
}

// ---------------------------------------------------------------- escribir y deshacer

/// Un archivo y las etiquetas que hay que ponerle (None = no se toca).
#[derive(Deserialize, Serialize, Clone, Debug, Default, PartialEq)]
pub struct Cambio {
    pub ruta: String,
    pub album: Option<String>,
    pub artista_album: Option<String>,
    pub numero: Option<u32>,
    pub disco: Option<u32>,
}

/// Lo que había antes en un archivo (None = no había esa etiqueta).
#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
struct Anterior {
    ruta: String,
    album: Option<String>,
    artista_album: Option<String>,
    numero: Option<u32>,
    disco: Option<u32>,
    /// qué campos cambió el lote (solo esos se restauran)
    campos: Vec<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Resultado {
    pub escritos: usize,
    pub errores: Vec<String>,
}

fn nombre(ruta: &str) -> String {
    Path::new(ruta).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| ruta.to_string())
}

/// Abre el archivo y devuelve su etiqueta principal; si solo tiene otra (un MP3 con ID3v1, por ejemplo) se copia
/// a la principal, así el archivo no se queda sin título ni artista al leerlo después.
fn con_etiqueta<T>(ruta: &str, f: impl FnOnce(&mut Tag) -> T) -> R<(T, Tag)> {
    let mut archivo = lofty::read_from_path(ruta).map_err(|e| format!("{}: {e}", nombre(ruta)))?;
    if archivo.primary_tag().is_none() {
        let tipo = archivo.primary_tag_type();
        let mut nueva = archivo.first_tag().cloned().unwrap_or_else(|| Tag::new(tipo));
        nueva.re_map(tipo);
        archivo.insert_tag(nueva);
    }
    let tag = archivo.primary_tag_mut().ok_or_else(|| format!("{}: no admite etiquetas", nombre(ruta)))?;
    let r = f(tag);
    Ok((r, tag.clone()))
}

fn guardar(ruta: &str, tag: &Tag) -> R<()> {
    tag.save_to_path(ruta, WriteOptions::default()).map_err(|e| format!("{}: {e}", nombre(ruta)))
}

fn aplicar(tag: &mut Tag, album: Option<&str>, artista: Option<&str>, numero: Option<u32>, disco: Option<u32>, campos: &[String]) {
    for c in campos {
        match c.as_str() {
            "album" => match album {
                Some(a) => tag.set_album(a.to_string()),
                None => tag.remove_album(),
            },
            "artista_album" => match artista {
                Some(a) => {
                    tag.insert_text(ItemKey::AlbumArtist, a.to_string());
                }
                None => tag.remove_key(&ItemKey::AlbumArtist),
            },
            "numero" => match numero {
                Some(n) => tag.set_track(n),
                None => tag.remove_track(),
            },
            "disco" => match disco {
                Some(n) => tag.set_disk(n),
                None => tag.remove_disk(),
            },
            _ => {}
        }
    }
}

fn leer_registro(registro: &Path) -> Vec<Vec<Anterior>> {
    std::fs::read_to_string(registro).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn guardar_registro(registro: &Path, lotes: &[Vec<Anterior>]) -> R<()> {
    // se guardan los 20 últimos lotes
    let desde = lotes.len().saturating_sub(20);
    let texto = serde_json::to_string_pretty(&lotes[desde..]).map_err(|e| e.to_string())?;
    std::fs::write(registro, texto).map_err(|e| format!("No se pudo guardar el registro para deshacer: {e}"))
}

/// Escribe los cambios. Primero se anota en `registro` lo que había, después se escribe cada archivo.
pub fn escribir(cambios: &[Cambio], registro: &Path) -> Resultado {
    let mut res = Resultado::default();
    let mut lote = Vec::new();
    let mut listos = Vec::new();
    for c in cambios {
        let mut campos = Vec::new();
        if c.album.is_some() {
            campos.push("album".to_string());
        }
        if c.artista_album.is_some() {
            campos.push("artista_album".to_string());
        }
        if c.numero.is_some() {
            campos.push("numero".to_string());
        }
        if c.disco.is_some() {
            campos.push("disco".to_string());
        }
        if campos.is_empty() {
            continue;
        }
        match con_etiqueta(&c.ruta, |t| Anterior {
            ruta: c.ruta.clone(),
            album: t.album().map(|s| s.to_string()),
            artista_album: t.get_string(&ItemKey::AlbumArtist).map(str::to_string),
            numero: t.track(),
            disco: t.disk(),
            campos: campos.clone(),
        }) {
            Ok((antes, tag)) => {
                lote.push(antes);
                listos.push((c, tag, campos));
            }
            Err(e) => res.errores.push(e),
        }
    }
    if lote.is_empty() {
        return res;
    }
    let mut lotes = leer_registro(registro);
    lotes.push(lote);
    if let Err(e) = guardar_registro(registro, &lotes) {
        // sin registro no se escribe nada: no se podría deshacer
        res.errores.push(e);
        return res;
    }
    for (c, mut tag, campos) in listos {
        aplicar(&mut tag, c.album.as_deref(), c.artista_album.as_deref(), c.numero, c.disco, &campos);
        match guardar(&c.ruta, &tag) {
            Ok(()) => res.escritos += 1,
            Err(e) => res.errores.push(e),
        }
    }
    res
}

/// ¿Hay algo que deshacer?
pub fn hay_deshacer(registro: &Path) -> usize {
    leer_registro(registro).last().map(|l| l.len()).unwrap_or(0)
}

/// Devuelve los archivos del último lote a como estaban.
pub fn deshacer(registro: &Path) -> Resultado {
    let mut res = Resultado::default();
    let mut lotes = leer_registro(registro);
    let Some(lote) = lotes.pop() else {
        return res;
    };
    for a in &lote {
        let hecho = con_etiqueta(&a.ruta, |t| {
            aplicar(t, a.album.as_deref(), a.artista_album.as_deref(), a.numero, a.disco, &a.campos);
        })
        .and_then(|(_, tag)| guardar(&a.ruta, &tag));
        match hecho {
            Ok(()) => res.escritos += 1,
            Err(e) => res.errores.push(e),
        }
    }
    if let Err(e) = guardar_registro(registro, &lotes) {
        res.errores.push(e);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(titulo: &str, pistas: &[&str]) -> Lanzamiento {
        Lanzamiento {
            id: titulo.into(),
            titulo: titulo.into(),
            artista: "And One".into(),
            fecha: String::new(),
            pistas: pistas.iter().enumerate().map(|(i, t)| PistaMb { disco: 1, numero: i as u32 + 1, titulo: t.to_string(), duracion: 0.0 }).collect(),
            coinciden: 0,
        }
    }

    #[test]
    fn llano_y_base() {
        assert_eq!(llano("WHEN WE ALL FALL ASLEEP, WHERE DO WE GO?"), llano("When We All Fall Asleep, Where Do We Go"));
        assert_eq!(base("Bodypop (Special Edition)"), "bodypop");
        assert_eq!(llano("Pétalos  — ¡Ñandú!"), "petalos nandu");
        assert!(mismo_titulo("bad guy", "Bad Guy"));
        assert!(mismo_titulo("Bad Guy (feat. X)", "bad guy"));
        assert!(!mismo_titulo("Xanny", "Bad Guy"));
    }

    #[test]
    fn elige_la_edicion_que_contiene_la_suelta() {
        let normal = l("Bodypop", &["Body", "Traveller", "Steine sind Steine"]);
        let especial = l("Bodypop (Special Edition)", &["Body", "Military Fashion Show", "Traveller", "Steine sind Steine"]);
        let titulos: Vec<String> = ["Body", "Traveller", "Steine sind Steine", "Military Fashion Show"].iter().map(|s| s.to_string()).collect();
        let e = elegir(vec![normal.clone(), especial.clone()], &titulos, "Bodypop").unwrap();
        assert_eq!(e.titulo, "Bodypop (Special Edition)");
        assert_eq!(e.coinciden, 4);
        // si las dos tienen todas, gana el nombre preferido
        let titulos: Vec<String> = ["Body", "Traveller"].iter().map(|s| s.to_string()).collect();
        assert_eq!(elegir(vec![especial, normal], &titulos, "Bodypop").unwrap().titulo, "Bodypop");
    }

    #[test]
    fn lee_un_lanzamiento_de_musicbrainz() {
        let v: Value = serde_json::from_str(
            r#"{"id":"abc","title":"WHEN WE ALL FALL ASLEEP, WHERE DO WE GO?","date":"2019-03-29",
            "artist-credit":[{"name":"Billie Eilish","joinphrase":""}],
            "media":[{"position":1,"tracks":[
              {"position":1,"number":"1","title":"!!!!!!!","length":13000},
              {"position":2,"number":"2","title":"bad guy","length":194000,"recording":{"title":"bad guy"}}]}]}"#,
        )
        .unwrap();
        let l = lanzamiento_de_json(&v).unwrap();
        assert_eq!(l.artista, "Billie Eilish");
        assert_eq!(l.pistas.len(), 2);
        assert_eq!(l.pistas[1], PistaMb { disco: 1, numero: 2, titulo: "bad guy".into(), duracion: 194.0 });
        assert_eq!(contar_coincidencias(&l, &["Bad Guy".to_string(), "Xanny".to_string()]), 1);
    }

    #[test]
    fn escribe_y_deshace() {
        let dir = std::env::temp_dir().join(format!("acracia-etiquetas-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ruta = dir.join("bad guy.flac");
        // FLAC mínimo con etiquetas, hecho con ffmpeg si está; si no, la prueba no aplica
        let ok = std::process::Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo", "-t", "0.2",
                "-metadata", "title=bad guy", "-metadata", "artist=Billie Eilish", "-metadata",
                "album=WHEN WE ALL FALL ASLEEP, WHERE DO WE GO", "-metadata", "track=2"])
            .arg(&ruta)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return;
        }
        let registro = dir.join("registro.json");
        let r = ruta.to_string_lossy().into_owned();
        let res = escribir(
            &[Cambio { ruta: r.clone(), album: Some("WHEN WE ALL FALL ASLEEP, WHERE DO WE GO?".into()), artista_album: Some("Billie Eilish".into()), ..Default::default() }],
            &registro,
        );
        assert_eq!(res.escritos, 1, "{:?}", res.errores);
        let p = crate::biblioteca::leer(&ruta).unwrap();
        assert_eq!(p.album, "WHEN WE ALL FALL ASLEEP, WHERE DO WE GO?");
        assert_eq!(p.artista_album, "Billie Eilish");
        assert_eq!(p.titulo, "bad guy");
        assert_eq!(p.numero, Some(2));
        assert_eq!(hay_deshacer(&registro), 1);
        let res = deshacer(&registro);
        assert_eq!(res.escritos, 1, "{:?}", res.errores);
        let p = crate::biblioteca::leer(&ruta).unwrap();
        assert_eq!(p.album, "WHEN WE ALL FALL ASLEEP, WHERE DO WE GO");
        assert_eq!(p.titulo, "bad guy");
        assert_eq!(hay_deshacer(&registro), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
