//! Álbumes partidos por etiquetas que solo difieren en signos, mayúsculas o acentos («Where Do We Go?» y
//! «Where Do We Go»): se busca el álbum en MusicBrainz, se comprueba qué lanzamiento contiene las pistas de la
//! biblioteca y, cuando la persona lo confirma, se escriben en los archivos el álbum, el artista del álbum y el
//! número de pista correctos. Las ediciones con otro nombre («Bodypop (Special Edition)») nunca se juntan. Antes de escribir se guardan las etiquetas que
//! había, para poder deshacer el último cambio.
//!
//! La interfaz (ui/revisar.js) decide qué álbumes revisar y qué archivos cambiar; aquí solo se busca y se escribe.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::red::{codificar, SERVICIO_NO_DISPONIBLE};
use crate::tiempo::MS_POR_SEGUNDO;

type R<T> = Result<T, String>;

pub(super) const RAIZ: &str = "https://musicbrainz.org/ws/2";
pub(super) const AGENTE_MB: &str = concat!("Acracia/", env!("CARGO_PKG_VERSION"), " ( reproductor de escritorio )");
/// Lanzamientos que se miran como mucho por búsqueda (cada uno es una petición).
const MAX_LANZAMIENTOS: usize = 6;
const INTERVALO_MB: Duration = Duration::from_millis(1_100);
/// Lo que se espera cada respuesta: a ratos MusicBrainz acepta la conexión y no contesta nada.
const PLAZO_RESPUESTA_MB: Duration = Duration::from_secs(12);
/// Pasado este tiempo desde la primera petición ya no se repite.
const PLAZO_REINTENTOS_MB: Duration = Duration::from_secs(20);
const REINTENTO_MB: Duration = Duration::from_secs(2);
const SIN_CONEXION_MB: &str = "No hay conexión con MusicBrainz. Revisa internet.";
const SIN_RESPUESTA_MB: &str = "MusicBrainz no contesta. Prueba en un rato.";
const OCUPADO_MB: &str = "MusicBrainz está saturado. Prueba en un rato.";
/// Resultados que se piden al buscar los lanzamientos de un álbum.
const LIMITE_LANZAMIENTOS: usize = 8;

// ---------------------------------------------------------------- MusicBrainz

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct PistaMb {
    pub disco: u32,
    pub numero: u32,
    pub titulo: String,
    /// segundos (0 si MusicBrainz no la sabe)
    pub duracion: f64,
    /// artista de la pista (el del lanzamiento si no trae el suyo)
    pub artista: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Lanzamiento {
    pub id: String,
    /// grupo del lanzamiento (carátula de respaldo)
    pub grupo: String,
    pub titulo: String,
    pub artista: String,
    pub fecha: String,
    pub pistas: Vec<PistaMb>,
    /// cuántos de los títulos de la biblioteca están en este lanzamiento
    pub coinciden: usize,
}

/// MusicBrainz pide no pasar de una petición por segundo.
pub(super) fn esperar_turno() {
    static ULTIMA: Mutex<Option<Instant>> = Mutex::new(None);
    let mut u = ULTIMA.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = *u {
        let pasado = t.elapsed();
        if pasado < INTERVALO_MB {
            std::thread::sleep(INTERVALO_MB - pasado);
        }
    }
    *u = Some(Instant::now());
}

/// Búsqueda de MusicBrainz: `entidad` (`release`, `recording`…) con la
/// consulta de Lucene `consulta`, como mucho `limite` resultados.
pub(super) fn buscar_mb(entidad: &str, consulta: &str, limite: usize) -> R<Value> {
    pedir(&format!("{RAIZ}/{entidad}/?query={}&fmt=json&limit={limite}", codificar(consulta)))
}

/// Por qué no salió una petición a MusicBrainz.
enum Fallo {
    /// saturado o sin contestar: vale la pena repetir
    Pasajero(&'static str),
    Definitivo(String),
}

pub(super) fn pedir(url: &str) -> R<Value> {
    pedir_con_plazos(url, PLAZO_RESPUESTA_MB, PLAZO_REINTENTOS_MB)
}

fn pedir_con_plazos(url: &str, respuesta: Duration, reintentos: Duration) -> R<Value> {
    let inicio = Instant::now();
    loop {
        esperar_turno();
        match pedir_una_vez(url, respuesta) {
            Ok(v) => return Ok(v),
            Err(Fallo::Definitivo(e)) => return Err(e),
            Err(Fallo::Pasajero(e)) if inicio.elapsed() + REINTENTO_MB >= reintentos => return Err(e.into()),
            Err(Fallo::Pasajero(_)) => std::thread::sleep(REINTENTO_MB),
        }
    }
}

fn pedir_una_vez(url: &str, plazo: Duration) -> Result<Value, Fallo> {
    let peticion = crate::red::agente().get(url).timeout(plazo).set("User-Agent", AGENTE_MB).set("Accept", "application/json");
    let respuesta = peticion.call().map_err(|e| match e {
        // MusicBrainz responde así cuando recibe demasiadas peticiones, de esta app o de todo el mundo
        ureq::Error::Status(SERVICIO_NO_DISPONIBLE, _) => Fallo::Pasajero(OCUPADO_MB),
        ureq::Error::Status(c, _) => Fallo::Definitivo(format!("MusicBrainz respondió con el código {c}.")),
        ureq::Error::Transport(t) if matches!(t.kind(), ureq::ErrorKind::Dns | ureq::ErrorKind::ConnectionFailed) => {
            Fallo::Definitivo(SIN_CONEXION_MB.into())
        }
        ureq::Error::Transport(_) => Fallo::Pasajero(SIN_RESPUESTA_MB),
    })?;
    let texto = respuesta.into_string().map_err(|_| Fallo::Pasajero(SIN_RESPUESTA_MB))?;
    serde_json::from_str(&texto).map_err(|e| Fallo::Definitivo(format!("Respuesta de MusicBrainz ilegible: {e}")))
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
pub(super) fn mismo_titulo(a: &str, b: &str) -> bool {
    let (la, lb) = (llano(a), llano(b));
    !la.is_empty() && (la == lb || (!base(a).is_empty() && base(a) == base(b)))
}

/// Comillas fuera: van dentro de una frase entre comillas en la consulta de Lucene.
pub(super) fn frase(s: &str) -> String {
    s.chars().filter(|c| *c != '"' && *c != '\\').collect::<String>().trim().to_string()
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
            let duracion = t.get("length").and_then(Value::as_f64).unwrap_or(0.0) / MS_POR_SEGUNDO;
            let propio = credito(t.get("artist-credit").or_else(|| t.get("recording").and_then(|r| r.get("artist-credit"))));
            let artista = if propio.is_empty() { artista.clone() } else { propio };
            pistas.push(PistaMb { disco, numero, titulo, duracion, artista });
        }
    }
    let grupo = v.get("release-group").and_then(|g| g.get("id")).and_then(Value::as_str).unwrap_or("").to_string();
    Some(Lanzamiento { id, grupo, titulo, artista, fecha, pistas, coinciden: 0 })
}

pub(super) fn credito(v: Option<&Value>) -> String {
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
        let v = buscar_mb("release", &consulta, LIMITE_LANZAMIENTOS)?;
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
        let v = pedir(&format!("{RAIZ}/release/{id}?inc=recordings+artist-credits+release-groups&fmt=json"))?;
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

mod edicion;
pub use edicion::{deshacer, escribir, escribir_con, hay_deshacer, Cambio, Imagen, Resultado};

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::file::TaggedFileExt;
    use lofty::tag::ItemKey;
    use std::path::Path;

    /// Servidor de mentira: atiende una conexión por respuesta, en orden (`None`: acepta y no contesta).
    fn servidor(respuestas: Vec<Option<(u16, &'static str)>>) -> String {
        use std::io::{Read, Write};
        let escucha = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", escucha.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut calladas = Vec::new();
            for r in respuestas {
                let (mut c, _) = escucha.accept().unwrap();
                match r {
                    Some((codigo, cuerpo)) => {
                        let _ = c.read(&mut [0; 2048]);
                        let _ = write!(c, "HTTP/1.1 {codigo} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{cuerpo}", cuerpo.len());
                    }
                    None => calladas.push(c),
                }
            }
        });
        url
    }

    const RESPUESTA_CORTA: Duration = Duration::from_millis(300);

    #[test]
    fn repite_si_musicbrainz_no_contesta_o_esta_saturado() {
        let url = servidor(vec![None, Some((503, "{}")), Some((200, r#"{"count":1}"#))]);
        let v = pedir_con_plazos(&url, RESPUESTA_CORTA, PLAZO_REINTENTOS_MB).unwrap();
        assert_eq!(v["count"], 1);
    }

    #[test]
    fn se_rinde_y_dice_por_que() {
        let sin_reintentos = Duration::ZERO;
        assert_eq!(pedir_con_plazos(&servidor(vec![None]), RESPUESTA_CORTA, sin_reintentos).unwrap_err(), SIN_RESPUESTA_MB);
        assert_eq!(pedir_con_plazos(&servidor(vec![Some((503, "{}"))]), RESPUESTA_CORTA, sin_reintentos).unwrap_err(), OCUPADO_MB);
        // nadie escucha en ese puerto: no se repite
        let cerrado = servidor(vec![]);
        std::thread::sleep(RESPUESTA_CORTA);
        assert_eq!(pedir_con_plazos(&cerrado, PLAZO_RESPUESTA_MB, PLAZO_REINTENTOS_MB).unwrap_err(), SIN_CONEXION_MB);
    }

    fn l(titulo: &str, pistas: &[&str]) -> Lanzamiento {
        Lanzamiento {
            id: titulo.into(),
            grupo: String::new(),
            titulo: titulo.into(),
            artista: "And One".into(),
            fecha: String::new(),
            pistas: pistas
                .iter()
                .enumerate()
                .map(|(i, t)| PistaMb {
                    disco: 1,
                    numero: i as u32 + 1,
                    titulo: t.to_string(),
                    duracion: 0.0,
                    artista: "And One".into(),
                })
                .collect(),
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
        let titulos: Vec<String> =
            ["Body", "Traveller", "Steine sind Steine", "Military Fashion Show"].iter().map(|s| s.to_string()).collect();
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
        assert_eq!(
            l.pistas[1],
            PistaMb { disco: 1, numero: 2, titulo: "bad guy".into(), duracion: 194.0, artista: "Billie Eilish".into() }
        );
        assert_eq!(contar_coincidencias(&l, &["Bad Guy".to_string(), "Xanny".to_string()]), 1);
    }

    #[test]
    fn escribe_y_deshace() {
        let dir = std::env::temp_dir().join(format!("acracia-etiquetas-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ruta = dir.join("bad guy.flac");
        // FLAC mínimo con etiquetas, hecho con ffmpeg si está; si no, la prueba no aplica
        let ok = std::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=44100:cl=stereo",
                "-t",
                "0.2",
                "-metadata",
                "title=bad guy",
                "-metadata",
                "artist=Billie Eilish",
                "-metadata",
                "album=WHEN WE ALL FALL ASLEEP, WHERE DO WE GO",
                "-metadata",
                "track=2",
            ])
            .arg(&ruta)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return;
        }
        let antes = md5_audio(&ruta);
        let registro = dir.join("registro.json");
        let r = ruta.to_string_lossy().into_owned();
        let res = escribir(
            &[Cambio {
                ruta: r.clone(),
                album: Some("WHEN WE ALL FALL ASLEEP, WHERE DO WE GO?".into()),
                artista_album: Some("Billie Eilish".into()),
                ..Default::default()
            }],
            &registro,
        );
        assert_eq!(res.escritos, 1, "{:?}", res.errores);
        let p = crate::biblioteca::leer(&ruta).unwrap();
        assert_eq!(p.album, "WHEN WE ALL FALL ASLEEP, WHERE DO WE GO?");
        assert_eq!(p.artista_album, "Billie Eilish");
        assert_eq!(p.titulo, "bad guy");
        assert_eq!(p.numero, Some(2));
        assert_eq!(md5_audio(&ruta), antes);
        assert_eq!(hay_deshacer(&registro).unwrap(), 1);
        let res = deshacer(&registro);
        assert_eq!(res.escritos, 1, "{:?}", res.errores);
        let p = crate::biblioteca::leer(&ruta).unwrap();
        assert_eq!(p.album, "WHEN WE ALL FALL ASLEEP, WHERE DO WE GO");
        assert_eq!(p.titulo, "bad guy");
        assert_eq!(md5_audio(&ruta), antes);
        assert_eq!(hay_deshacer(&registro).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn md5_audio(ruta: &Path) -> String {
        let o = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-i"])
            .arg(ruta)
            .args(["-map", "0:a", "-f", "md5", "-"])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let hash = String::from_utf8_lossy(&o.stdout).trim().to_string();
        assert!(hash.starts_with("MD5="));
        hash
    }

    /// Un MP3 sin etiquetas (como los bajados de un vídeo): título, artista, álbum, año y carátula; el audio no
    /// cambia; deshacer lo deja como estaba.
    #[test]
    fn mp3_sin_nada_con_caratula() {
        let dir = std::env::temp_dir().join(format!("acracia-mp3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ruta = dir.join("Billie Eilish - bad guy (Official Video).mp3");
        let ok = std::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=1",
                "-map_metadata",
                "-1",
                "-id3v2_version",
                "0",
                "-write_id3v1",
                "0",
            ])
            .arg(&ruta)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return;
        }
        let antes = md5_audio(&ruta);
        let jpg: Vec<u8> = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 0xFF, 0xD9];
        let r = ruta.to_string_lossy().into_owned();
        let portada = Imagen::de_bytes("image/jpeg", &jpg);
        let registro = dir.join("registro.json");
        let c = Cambio {
            ruta: r.clone(),
            titulo: Some("bad guy".into()),
            artista: Some("Billie Eilish".into()),
            album: Some("WHEN WE ALL FALL ASLEEP, WHERE DO WE GO?".into()),
            artista_album: Some("Billie Eilish".into()),
            numero: Some(2),
            disco: None,
            fecha: Some("2019-03-29".into()),
        };
        let res = escribir_con(&[c], Some(&portada), &registro);
        assert_eq!(res.escritos, 1, "{:?}", res.errores);
        let p = crate::biblioteca::leer(&ruta).unwrap();
        assert_eq!((p.titulo.as_str(), p.artista.as_str(), p.numero), ("bad guy", "Billie Eilish", Some(2)));
        let (mime, datos) = crate::biblioteca::portada::leer(&ruta).unwrap();
        assert_eq!((mime.as_str(), datos), ("image/jpeg", jpg));
        let tag = lofty::read_from_path(&ruta).unwrap();
        assert_eq!(tag.primary_tag().unwrap().get_string(&ItemKey::RecordingDate), Some("2019-03-29"));
        assert_eq!(md5_audio(&ruta), antes, "el audio no se toca");
        let res = deshacer(&registro);
        assert_eq!(res.escritos, 1, "{:?}", res.errores);
        let p = crate::biblioteca::leer(&ruta).unwrap();
        assert_eq!(p.artista, "Artista desconocido");
        assert_eq!(p.titulo, "Billie Eilish - bad guy (Official Video)");
        assert!(lofty::read_from_path(&ruta).unwrap().tags().iter().all(|t| t.pictures().is_empty()));
        assert_eq!(md5_audio(&ruta), antes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn pista_prueba(nombre: &str) -> (std::path::PathBuf, Cambio) {
        let dir = crate::biblioteca::tests::temporal(nombre);
        let ruta = dir.join("pista.flac");
        let ok = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-f", "lavfi", "-i", "sine=frequency=730:duration=0.1", "-metadata", "title=Anterior"])
            .arg(&ruta)
            .status()
            .unwrap();
        assert!(ok.success());
        (dir, Cambio { ruta: ruta.to_string_lossy().into_owned(), titulo: Some("Nuevo".into()), ..Default::default() })
    }

    #[test]
    fn relectura_parcial_no_explora_ni_borra_otras_pistas() {
        use crate::biblioteca::{releer_etiquetas, Biblioteca};
        let (dir, c) = pista_prueba("relectura-parcial");
        let mut b = Biblioteca::abrir(&dir.join("biblioteca.sqlite3")).unwrap();
        b.agregar_carpeta(dir.to_str().unwrap()).unwrap();
        let otra = dir.join("otra.flac");
        std::fs::copy(&c.ruta, &otra).unwrap();
        assert_eq!(b.escanear().nuevas, 2);
        std::fs::remove_file(otra).unwrap();
        let registro = dir.join("registro.json");
        let r = escribir(&[c], &registro);
        assert_eq!(r.escritos, 1);
        let b = std::sync::Mutex::new(b);
        let resumen = releer_etiquetas(&b, &r.actualizadas).unwrap();
        assert!(resumen.errores.is_empty());
        assert_eq!((resumen.actualizadas, resumen.eliminadas), (1, 0));
        let pistas = b.lock().unwrap().pistas();
        assert_eq!(pistas.len(), 2);
        assert_eq!(pistas.iter().filter(|p| p.titulo == "Nuevo").count(), 1);
        let r = deshacer(&registro);
        assert_eq!(releer_etiquetas(&b, &r.actualizadas).unwrap().actualizadas, 1);
        assert!(b.lock().unwrap().pistas().iter().all(|p| p.titulo == "Anterior"));
    }

    #[test]
    fn registro_danado_y_portada_truncada_no_tocan_original() {
        let (dir, c) = pista_prueba("registro-roto");
        let registro = dir.join("registro.json");
        let original = std::fs::read(&c.ruta).unwrap();
        std::fs::write(&registro, b"[").unwrap();
        assert!(hay_deshacer(&registro).is_err());
        assert_eq!(escribir(std::slice::from_ref(&c), &registro).escritos, 0);
        assert_eq!(std::fs::read(&registro).unwrap(), b"[");
        let mala = Imagen::de_bytes("image/jpeg", &[0xff, 0xd8, 0xff, 0x00]);
        let otro = dir.join("otro.json");
        assert_eq!(escribir_con(std::slice::from_ref(&c), Some(&mala), &otro).escritos, 0);
        assert!(!otro.exists());
        let imposible = dir.join("inexistente").join("registro.json");
        assert_eq!(escribir(std::slice::from_ref(&c), &imposible).escritos, 0);
        assert_eq!(std::fs::read(&c.ruta).unwrap(), original);
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 2);
    }

    #[test]
    fn deshacer_parcial_permite_reintentar_sin_repetir_el_resto() {
        let (dir, a) = pista_prueba("reintento");
        let registro = dir.join("registro.json");
        let b = Cambio { ruta: dir.join("otra.flac").to_string_lossy().into_owned(), ..a.clone() };
        std::fs::copy(&a.ruta, &b.ruta).unwrap();
        let r = escribir(&[a.clone(), b.clone(), a.clone()], &registro);
        assert_eq!((r.escritos, r.errores.len()), (2, 1));
        let fuera = dir.join("fuera.flac");
        std::fs::rename(&b.ruta, &fuera).unwrap();
        let r = deshacer(&registro);
        assert_eq!((r.escritos, r.errores.len()), (1, 1));
        assert_eq!(hay_deshacer(&registro).unwrap(), 1);
        std::fs::rename(fuera, &b.ruta).unwrap();
        assert_eq!(deshacer(&registro).escritos, 1);
        assert_eq!(hay_deshacer(&registro).unwrap(), 0);
        for ruta in [a.ruta, b.ruta] {
            assert_eq!(crate::biblioteca::leer(Path::new(&ruta)).unwrap().titulo, "Anterior");
        }
    }

    #[test]
    fn conflicto_externo_y_registro_anterior() {
        let (dir, c) = pista_prueba("conflicto");
        let registro = dir.join("registro.json");
        assert_eq!(escribir(std::slice::from_ref(&c), &registro).escritos, 1);
        let otro = Cambio { titulo: Some("Externo".into()), ..c.clone() };
        let alterno = dir.join("alterno.json");
        assert_eq!(escribir(&[otro], &alterno).escritos, 1);
        assert_eq!(deshacer(&registro).escritos, 0);
        assert_eq!(crate::biblioteca::leer(Path::new(&c.ruta)).unwrap().titulo, "Externo");
        assert_eq!(deshacer(&alterno).escritos, 1);
        assert_eq!(deshacer(&registro).escritos, 1);
        let viejo = serde_json::json!([[{"ruta": c.ruta, "album":"Original", "campos":["album"]}]]);
        std::fs::write(&registro, viejo.to_string()).unwrap();
        assert_eq!(deshacer(&registro).escritos, 1);
        assert_eq!(crate::biblioteca::leer(Path::new(&c.ruta)).unwrap().album, "Original");
    }

    #[test]
    fn cambios_simultaneos_conservan_los_dos_lotes() {
        let (dir, c) = pista_prueba("simultaneos");
        let registro = dir.join("registro.json");
        std::thread::scope(|scope| {
            for nombre in ["uno", "dos"] {
                let cambio = Cambio { titulo: Some(nombre.into()), ..c.clone() };
                let registro = &registro;
                scope.spawn(move || assert_eq!(escribir(&[cambio], registro).escritos, 1));
            }
        });
        for _ in 0..2 {
            assert_eq!(deshacer(&registro).escritos, 1);
        }
        assert_eq!(crate::biblioteca::leer(Path::new(&c.ruta)).unwrap().titulo, "Anterior");
    }

    #[test]
    fn enlaces_y_archivos_de_solo_lectura_se_conservan() {
        let (dir, c) = pista_prueba("protegido");
        let registro = dir.join("registro.json");
        let original = std::fs::read(&c.ruta).unwrap();
        let permisos = std::fs::metadata(&c.ruta).unwrap().permissions();
        let mut solo_lectura = permisos.clone();
        solo_lectura.set_readonly(true);
        std::fs::set_permissions(&c.ruta, solo_lectura).unwrap();
        let r = escribir(std::slice::from_ref(&c), &registro);
        std::fs::set_permissions(&c.ruta, permisos).unwrap();
        assert_eq!(r.escritos, 0);
        let enlace = dir.join("enlace.flac");
        std::fs::hard_link(&c.ruta, &enlace).unwrap();
        let r = escribir(std::slice::from_ref(&c), &registro);
        assert_eq!(r.escritos, 0);
        assert_eq!(std::fs::read(&c.ruta).unwrap(), original);
        assert!(!registro.exists());
    }
}
