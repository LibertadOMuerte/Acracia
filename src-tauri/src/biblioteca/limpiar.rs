//! Limpieza de lo que se enseña en la interfaz, al leer la base de datos (no al escanear: así vale para la
//! biblioteca que ya está indexada y la base guarda lo que hay en los archivos, que es lo que usan los
//! duplicados).
//!
//! - Álbumes con restos de la descarga: «[M] El Mal Querer [95094922] [2018]» → «El Mal Querer». Se quitan
//!   los corchetes y llaves con números, códigos de una o dos letras o datos de calidad/tienda, los paréntesis
//!   que solo llevan el año o la calidad, «2018 - » delante y el «Artista - » delante si es el del álbum.
//! - Pistas sin etiquetas: el título sale del nombre del archivo sin el número delante («01 - Título»), y el
//!   artista, en vez de «Artista desconocido», de «Artista - Título» en el archivo, de una carpeta
//!   «Artista - Álbum» o de la carpeta de encima del álbum (Música/Artista/Álbum/pista), nunca de la carpeta
//!   que se añadió a la biblioteca ni de una genérica como Descargas.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::Path;

use super::duplicados::SIN_ARTISTA;
use super::Pista;

/// Longitud máxima de una sigla de tienda o calidad entre corchetes.
const LETRAS_SIGLA_MAX: usize = 2;
/// Cifras de un año.
const CIFRAS_ANIO: usize = 4;
/// Número de pista (o de disco-pista, «1-03») delante del título.
const CIFRAS_PISTA_MAX: usize = 3;
const CIFRAS_DISCO_MAX: usize = 2;

/// Palabras que, solas en unos corchetes, son datos de la descarga y no parte del nombre.
const RUIDO: &[&str] = &[
    "flac", "mp3", "aac", "alac", "wav", "aiff", "dsd", "dsf", "ogg", "opus", "m4a", "ape", "wv", "lossless", "hires",
    "hi-res", "hr", "web", "webrip", "cd", "cdrip", "rip", "vinyl", "vinilo", "lp", "bit", "bits", "khz", "kbps", "vbr",
    "cbr", "v0", "v2", "qobuz", "tidal", "deezer", "bandcamp", "itunes", "amazon", "spotify", "explicit", "clean",
    "mqa", "stereo", "mono", "estéreo", "remaster", "remastered",
];

/// Carpetas genéricas en minúsculas y sin acentos, como las devuelve sin_acentos_min.
const GENERICAS: &[&str] = &[
    "musica", "music", "musique", "mi musica", "my music", "descargas", "downloads", "escritorio",
    "desktop", "documentos", "documents", "audio", "mp3", "flac", "albums", "albumes", "varios",
    "various", "various artists", "va", "otros", "nueva carpeta", "new folder", "temp", "tmp",
];

fn es_numero(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// Un trozo de dentro de unos corchetes: número (id, año, 24, 96, 320), número con unidad (24bit, 96khz,
/// 320kbps), código corto (M, E) o palabra de calidad/tienda.
fn token_ruido(t: &str, corto_vale: bool) -> bool {
    let t = t.to_lowercase();
    if t.is_empty() || es_numero(&t) || RUIDO.contains(&t.as_str()) {
        return true;
    }
    let cifras = t.chars().take_while(|c| c.is_ascii_digit() || *c == '.').count();
    if cifras > 0 && RUIDO.contains(&&t[cifras..]) {
        return true;
    }
    corto_vale && t.chars().count() <= LETRAS_SIGLA_MAX && t.chars().all(|c| c.is_alphabetic())
}

fn dentro_es_ruido(dentro: &str, corchete: bool) -> bool {
    let trozos: Vec<&str> = dentro
        .split(|c: char| c.is_whitespace() || matches!(c, '-' | '_' | ',' | '/' | '.' | '+' | '|' | '~'))
        .filter(|t| !t.is_empty())
        .collect();
    if trozos.is_empty() {
        return true;
    }
    if !corchete {
        // en paréntesis solo el año suelto o datos de calidad: «(Deluxe)», «(EP)» o «(Live)» se quedan
        let un_ano = trozos.len() == 1 && trozos[0].len() == CIFRAS_ANIO && es_numero(trozos[0]);
        return un_ano || trozos.iter().all(|t| !es_numero(t) && token_ruido(t, false)) || calidad(&trozos);
    }
    trozos.iter().all(|t| token_ruido(t, true))
}

/// «24bit 96khz», «24-96», «16 44.1»: números con alguna unidad de calidad y nada más.
fn calidad(trozos: &[&str]) -> bool {
    let con_unidad = trozos.iter().any(|t| {
        let t = t.to_lowercase();
        let c = t.chars().take_while(|c| c.is_ascii_digit()).count();
        c > 0 && matches!(&t[c..], "bit" | "bits" | "khz" | "kbps")
    });
    con_unidad && trozos.iter().all(|t| token_ruido(t, false))
}

/// Quita los grupos entre corchetes, llaves o paréntesis que son ruido.
fn sin_grupos_ruido(s: &str) -> String {
    let mut fuera = String::with_capacity(s.len());
    let cs: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let cierre = match cs[i] {
            '[' => Some(']'),
            '{' => Some('}'),
            '(' => Some(')'),
            _ => None,
        };
        if let Some(cierre) = cierre {
            if let Some(fin) = cs[i + 1..].iter().position(|&c| c == cierre) {
                let dentro: String = cs[i + 1..i + 1 + fin].iter().collect();
                if dentro_es_ruido(&dentro, cs[i] != '(') {
                    i += fin + 2;
                    fuera.push(' ');
                    continue;
                }
            }
        }
        fuera.push(cs[i]);
        i += 1;
    }
    fuera
}

fn espacios(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Quita separadores sueltos en los bordes («- », « _», «·»).
fn sin_bordes(s: &str) -> String {
    s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '_' | '–' | '—' | '·' | '.' | ',' | '|'))
        .to_string()
}

fn sin_acentos_min(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            c => c,
        })
        .collect()
}

/// «Artista - Resto» → (Artista, Resto), con guion rodeado de espacios (o « – »).
fn partir_guion(s: &str) -> Option<(String, String)> {
    for sep in [" - ", " – ", " — "] {
        if let Some(i) = s.find(sep) {
            let (a, b) = (sin_bordes(&s[..i]), sin_bordes(&s[i + sep.len()..]));
            if !a.is_empty() && !b.is_empty() {
                return Some((a, b));
            }
        }
    }
    None
}

/// «2018 - Álbum», «01. Título», «01 Título», «1-03 Título» → sin el número delante.
fn sin_numero_delante(s: &str) -> String {
    let t = s.trim_start();
    let cifras = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if cifras == 0 || cifras > CIFRAS_ANIO {
        return s.to_string();
    }
    let mut resto = &t[cifras..];
    // disco-pista: «1-03»
    if let Some(r) = resto.strip_prefix('-') {
        let c2 = r.chars().take_while(|c| c.is_ascii_digit()).count();
        if (1..=CIFRAS_PISTA_MAX).contains(&c2) && cifras <= CIFRAS_DISCO_MAX {
            resto = &r[c2..];
        }
    }
    let sep = resto.chars().take_while(|c| c.is_whitespace() || matches!(c, '-' | '.' | '_' | ')' | '–')).count();
    if sep == 0 {
        return s.to_string();
    }
    let r = sin_bordes(&resto[resto.char_indices().nth(sep).map(|(i, _)| i).unwrap_or(resto.len())..]);
    if r.is_empty() || (cifras == CIFRAS_ANIO && !resto.trim_start().starts_with(['-', '–', '.'])) {
        // «1999» solo o «2001 Una odisea…» (año sin guion): se deja
        return s.to_string();
    }
    r
}

fn con_espacios(s: &str) -> String {
    if s.contains('_') && !s.contains(' ') {
        s.replace('_', " ")
    } else {
        s.to_string()
    }
}

/// El nombre de un álbum sin los restos de la descarga.
pub fn album(album: &str, artista: &str) -> String {
    let mut s = espacios(&sin_grupos_ruido(&con_espacios(album)));
    s = sin_bordes(&s);
    // «2018 - Álbum»
    let t = sin_numero_delante(&s);
    if t != s && s.chars().take_while(|c| c.is_ascii_digit()).count() == CIFRAS_ANIO {
        s = t;
    }
    // «Artista - Álbum» cuando el artista es el del álbum
    if artista != SIN_ARTISTA {
        if let Some((a, b)) = partir_guion(&s) {
            if sin_acentos_min(&a) == sin_acentos_min(artista) {
                s = b;
            }
        }
    }
    let s = sin_bordes(&espacios(&s));
    if s.is_empty() {
        album.trim().to_string()
    } else {
        s
    }
}

fn generica(nombre: &str) -> bool {
    let n = sin_acentos_min(nombre.trim());
    n.is_empty() || n.ends_with(':') || GENERICAS.contains(&n.as_str())
}

/// Las raíces se normalizan una sola vez por consulta, incluso con miles de pistas sin etiquetas.
pub(super) struct Raices(HashSet<String>);

impl Raices {
    pub(super) fn nuevas(rutas: &[String]) -> Self {
        Self(rutas.iter().map(|r| normalizar_ruta(r)).collect())
    }

    fn contiene(&self, carpeta: &Path) -> bool {
        !self.0.is_empty() && self.0.contains(&normalizar_ruta(&carpeta.to_string_lossy()))
    }
}

fn normalizar_ruta(ruta: &str) -> String {
    ruta.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// Limpia una pista aislada para mostrarla en la interfaz.
pub fn pista(p: &mut Pista, raices: &[String]) {
    limpiar_pista(p, &Raices::nuevas(raices));
}

pub(super) fn limpiar_pista(p: &mut Pista, raices: &Raices) {
    let ruta = Path::new(&p.ruta);
    let stem = ruta.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let carpeta = ruta.parent();
    let nombre_carpeta = carpeta.and_then(|d| d.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let sin_artista = p.artista == SIN_ARTISTA;
    let mut deducido: Option<String> = None;

    // título sin etiqueta = nombre del archivo
    if p.titulo == stem {
        let mut t = espacios(&sin_grupos_ruido(&con_espacios(&stem)));
        if p.numero.is_none() {
            let c = t.chars().take_while(|c| c.is_ascii_digit()).count();
            if (1..=CIFRAS_PISTA_MAX).contains(&c) {
                p.numero = t[..c].parse().ok().filter(|n| *n > 0);
            }
        }
        t = sin_numero_delante(&t);
        if let Some((a, b)) = partir_guion(&t) {
            if sin_artista && !es_numero(&a) {
                deducido = Some(a);
                t = b;
            } else if !sin_artista && sin_acentos_min(&a) == sin_acentos_min(&p.artista) {
                t = b;
            }
        }
        let t = sin_bordes(&t);
        if !t.is_empty() {
            p.titulo = t;
        }
    }

    // carpeta «Artista - Álbum»
    if sin_artista && deducido.is_none() {
        if let Some((a, _)) = partir_guion(&espacios(&sin_grupos_ruido(&con_espacios(&nombre_carpeta)))) {
            let a = sin_numero_delante(&a);
            if !es_numero(&a) && !generica(&a) {
                deducido = Some(a);
            }
        }
    }
    // Música/Artista/Álbum/pista: la de encima del álbum, si no es una de las carpetas de la biblioteca
    if sin_artista && deducido.is_none() {
        if let Some(abuela) = carpeta.and_then(|d| d.parent()) {
            let nombre = abuela.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if !raices.contiene(abuela) && !generica(&nombre) && !generica(&nombre_carpeta) && abuela.parent().is_some() {
                deducido = Some(espacios(&con_espacios(&nombre)));
            }
        }
    }
    if let Some(a) = deducido.filter(|a| !a.is_empty()) {
        p.artista = a.clone();
        if p.artista_album == SIN_ARTISTA {
            p.artista_album = a;
        }
    }

    // álbum sin etiqueta = nombre de la carpeta: «Artista - Álbum» → «Álbum»
    let artista_alb = if p.artista_album != SIN_ARTISTA { &p.artista_album } else { &p.artista };
    p.album = album(&p.album, artista_alb);
    if p.album != nombre_carpeta && sin_artista && p.album.contains(" - ") {
        if let Some((a, b)) = partir_guion(&p.album) {
            if sin_acentos_min(&a) == sin_acentos_min(&p.artista) {
                p.album = b;
            }
        }
    }
}

/// Limpia todas y las ordena como la consulta (artista del álbum, álbum, disco, número, título), porque al
/// limpiar cambian los nombres por los que se ordenaba.
pub fn todas(v: &mut [Pista], raices: &[String]) {
    let raices = Raices::nuevas(raices);
    for p in v.iter_mut() {
        limpiar_pista(p, &raices);
    }
    v.sort_by(|a, b| {
        comparar_texto(&a.artista_album, &b.artista_album)
            .then_with(|| comparar_texto(&a.album, &b.album))
            .then_with(|| a.disco.cmp(&b.disco))
            .then_with(|| a.numero.cmp(&b.numero))
            .then_with(|| comparar_texto(&a.titulo, &b.titulo))
    });
}

// Dentro de un mismo álbum casi siempre coinciden artista y álbum byte a byte.
fn comparar_texto(a: &str, b: &str) -> Ordering {
    if a == b {
        Ordering::Equal
    } else {
        a.to_lowercase().cmp(&b.to_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(ruta: &str, titulo: &str, artista: &str, album: &str) -> Pista {
        Pista {
            id: 1,
            ruta: ruta.into(),
            titulo: titulo.into(),
            artista: artista.into(),
            album: album.into(),
            artista_album: artista.into(),
            numero: None,
            disco: None,
            duracion: 0.0,
            frecuencia: None,
            bits: None,
            canales: None,
            formato: "FLAC".into(),
            genero: String::new(),
        }
    }

    #[test]
    fn album_sin_restos_de_descarga() {
        assert_eq!(album("[M] El Mal Querer [95094922] [2018]", "Rosalía"), "El Mal Querer");
        assert_eq!(album("In Rainbows (2007) [FLAC 24-96]", "Radiohead"), "In Rainbows");
        assert_eq!(album("Radiohead - In Rainbows", "Radiohead"), "In Rainbows");
        assert_eq!(album("2016 - Blackstar {WEB}", "David Bowie"), "Blackstar");
        assert_eq!(album("Kind_of_Blue", "Miles Davis"), "Kind of Blue");
        assert_eq!(album("Blonde (24bit-44.1kHz)", "Frank Ocean"), "Blonde");
    }

    #[test]
    fn album_que_no_se_toca() {
        assert_eq!(album("1999", "Prince"), "1999");
        assert_eq!(album("Random Access Memories (Deluxe)", "Daft Punk"), "Random Access Memories (Deluxe)");
        assert_eq!(album("Live at Leeds (Live)", "The Who"), "Live at Leeds (Live)");
        assert_eq!(album("2001: Una odisea", "X"), "2001: Una odisea");
        assert_eq!(album("Zankyosanka / Asa ga kuru", "Aimer"), "Zankyosanka / Asa ga kuru");
        assert_eq!(album("[]", "X"), "[]");
        assert_eq!(album("Sweet - Sour", "Otro"), "Sweet - Sour");
    }

    #[test]
    fn sin_etiquetas_saca_artista_y_titulo_del_archivo() {
        let mut a = p("D:/Rips/Varios/03 - Björk - Hidden Place.flac", "03 - Björk - Hidden Place", SIN_ARTISTA, "Varios");
        pista(&mut a, &["D:/Rips".into()]);
        assert_eq!((a.artista.as_str(), a.titulo.as_str(), a.numero), ("Björk", "Hidden Place", Some(3)));
        assert_eq!(a.artista_album, "Björk");
    }

    #[test]
    fn sin_etiquetas_saca_el_artista_de_la_carpeta() {
        let mut a = p("D:/Rips/Rosalía - El Mal Querer [2018]/01. Malamente.flac", "01. Malamente", SIN_ARTISTA, "Rosalía - El Mal Querer [2018]");
        pista(&mut a, &["D:/Rips".into()]);
        assert_eq!((a.artista.as_str(), a.album.as_str(), a.titulo.as_str()), ("Rosalía", "El Mal Querer", "Malamente"));

        let mut b = p("C:/Users/x/Music/Aimer/Zankyosanka/1 Zankyosanka.flac", "1 Zankyosanka", SIN_ARTISTA, "Zankyosanka");
        pista(&mut b, &["C:/Users/x/Music".into()]);
        assert_eq!((b.artista.as_str(), b.titulo.as_str()), ("Aimer", "Zankyosanka"));
    }

    #[test]
    fn nunca_la_carpeta_de_la_biblioteca_ni_una_generica() {
        let mut a = p("D:/Rips/Album suelto/pista.flac", "pista", SIN_ARTISTA, "Album suelto");
        pista(&mut a, &["D:/Rips".into()]);
        assert_eq!(a.artista, SIN_ARTISTA);
        let mut b = p("C:/Users/x/Downloads/Album/pista.mp3", "pista", SIN_ARTISTA, "Album");
        pista(&mut b, &["C:/Users/x".into()]);
        assert_eq!(b.artista, SIN_ARTISTA);
    }

    #[test]
    fn raices_y_carpetas_genericas_admiten_acentos_y_barras_distintas() {
        let mut pistas = [
            p("D:/Música/Rips/Disco/uno.flac", "uno", SIN_ARTISTA, "Disco"),
            p("D:/Mi Música/Disco/dos.flac", "dos", SIN_ARTISTA, "Disco"),
        ];
        todas(&mut pistas, &[r"d:\MÚSICA\rips\".into()]);
        assert!(pistas.iter().all(|p| p.artista == SIN_ARTISTA));
    }

    #[test]
    fn el_orden_es_estable_con_mayusculas_discos_y_titulos_repetidos() {
        let mut pistas = [
            p("1", "Éter", "Björk", "Disco"),
            p("2", "aire", "BJÖRK", "disco"),
            p("3", "AIRE", "Björk", "Disco"),
            p("4", "A", "Björk", "Disco"),
            p("5", "Z", "Aimer", "Otro"),
        ];
        pistas[3].disco = Some(2);
        todas(&mut pistas, &[]);
        assert_eq!(pistas.each_ref().map(|p| p.ruta.as_str()), ["5", "2", "3", "1", "4"]);
    }

    #[test]
    fn con_etiquetas_solo_se_limpia_el_album() {
        let mut a = p("D:/x/y/01.flac", "Malamente", "Rosalía", "[M] El Mal Querer [95094922] [2018]");
        pista(&mut a, &[]);
        assert_eq!((a.titulo.as_str(), a.artista.as_str(), a.album.as_str()), ("Malamente", "Rosalía", "El Mal Querer"));
    }
}
