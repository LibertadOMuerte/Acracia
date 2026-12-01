//! Buscador de perfiles de AutoEQ (<https://github.com/jaakkopasanen/AutoEq>).
//!
//! AutoEQ publica en GitHub perfiles de corrección para unos 9000
//! auriculares, cada uno medido por una o varias fuentes (oratory1990,
//! crinacle, Rtings…). Su índice (`results/INDEX.md`) es una lista de
//! enlaces `- [Modelo](./fuente/equipo tipo/Modelo) by …`; cada carpeta
//! tiene `Modelo ParametricEQ.txt` (Equalizer APO, que ya sabe importar
//! `perfiles.rs`) y `Modelo.csv` (la medida, con la columna `raw`).
//!
//! - El índice se descarga una vez y se guarda; se renueva si tiene más de
//!   7 días. Sin conexión se usa el guardado, y si no lo hay, la lista de
//!   perfiles ya descargados.
//! - Cada perfil aplicado se guarda (perfil + medida + `info.json`) y
//!   después se usa sin conexión.
//! - Todo lo que llega de la red se trata como datos: las rutas del índice
//!   se validan antes de usarlas en una URL o en el disco, y cada descarga
//!   tiene un tamaño máximo.
//!
//! El mismo índice sirve para buscar solo la **medida** de unos auriculares
//! (su respuesta en frecuencia en bruto, sin perfil): AutoEQ publica en
//! `measurements/<fuente>/data/<tipo>/[<equipo>/]<Modelo>.csv` las medidas
//! de todas sus fuentes salvo crinacle (que no permite publicar las suyas en
//! bruto). Si una no está ahí se usa la columna `raw` del CSV de
//! `results/`, que es la misma medida. Se guardan en `<datos>/autoeq/medidas`.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::comandos::peq::{aplicar_peq, preparar_importacion, Importacion, VistaPeq};
use crate::{App, R};

const REPO: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master";
const BASE: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results";
const INDICE_MAX: usize = 8 << 20;
const PERFIL_MAX: usize = 256 << 10;
const MEDIDA_MAX: usize = 4 << 20;
const CADUCIDAD_INDICE: Duration = Duration::from_secs(7 * 24 * 3600);
const MODELOS_MAX: usize = 40;
/// Sufijo del nombre de una medida que viene de AutoEQ: solo esas se
/// sustituyen al aplicar otro perfil (una medida propia se conserva).
const SUFIJO_MEDIDA: &str = " (AutoEQ)";

/// Un perfil del índice.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entrada {
    pub modelo: String,
    /// Quién lo midió (oratory1990, crinacle…).
    pub fuente: String,
    /// Equipo de medida (GRAS 43AG-7, 711…), si el índice lo dice.
    pub equipo: String,
    /// over-ear, in-ear o earbud.
    pub tipo: String,
    /// Ruta dentro de `results/`, sin codificar: `fuente/carpeta/Modelo`.
    pub ruta: String,
}

/// Lo que se guarda junto a cada perfil descargado.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Info {
    #[serde(flatten)]
    entrada: Entrada,
    descargado: u64,
    #[serde(default)]
    usado: u64,
    #[serde(default)]
    con_medida: bool,
}

struct Indice {
    entradas: Vec<Entrada>,
    /// Nombre normalizado y el mismo sin espacios, por entrada.
    claves: Vec<(String, String)>,
    /// Fecha del índice (segundos Unix); `None` si es la lista de guardados.
    fecha: Option<u64>,
}

impl Indice {
    fn nuevo(entradas: Vec<Entrada>, fecha: Option<u64>) -> Self {
        let claves = entradas
            .iter()
            .map(|e| {
                let n = normalizar(&e.modelo);
                let c = n.replace(' ', "");
                (n, c)
            })
            .collect();
        Indice { entradas, claves, fecha }
    }
}

struct Estado {
    dir: PathBuf,
    indice: Option<Arc<Indice>>,
    /// Aviso del último intento de cargar el índice (sin conexión…).
    aviso: Option<String>,
    /// Ya se intentó renovar el índice en esta sesión.
    renovado: bool,
}

static ESTADO: OnceLock<Mutex<Estado>> = OnceLock::new();

/// Carpeta de la caché (`<datos>/autoeq`). Se llama al arrancar.
pub fn iniciar(dir: PathBuf) {
    let _ = ESTADO.set(Mutex::new(Estado { dir, indice: None, aviso: None, renovado: false }));
}

fn estado() -> R<std::sync::MutexGuard<'static, Estado>> {
    ESTADO.get().ok_or("AutoEQ no está iniciado")?.lock().map_err(|_| "AutoEQ bloqueado".to_string())
}

fn ahora() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ---------- Índice ----------

/// Lee `INDEX.md`. Las líneas que no tienen la forma esperada o cuya ruta
/// no es válida se ignoran.
pub fn leer_indice(texto: &str) -> Vec<Entrada> {
    let mut entradas = Vec::new();
    for linea in texto.lines() {
        let Some(resto) = linea.trim().strip_prefix("- [") else { continue };
        let Some(i) = resto.find("](./") else { continue };
        let modelo = resto[..i].trim();
        let resto = &resto[i + 4..];
        // El enlace termina en «) by …»; el modelo puede llevar paréntesis.
        let Some(j) = resto.rfind(") by ") else { continue };
        let Some(ruta) = decodificar(&resto[..j]) else { continue };
        if let Some(e) = entrada_de_ruta(&ruta, modelo) {
            entradas.push(e);
        }
    }
    entradas
}

/// `fuente/equipo tipo/Modelo` → entrada, si la ruta es segura.
fn entrada_de_ruta(ruta: &str, modelo: &str) -> Option<Entrada> {
    if !ruta_valida(ruta) {
        return None;
    }
    let partes: Vec<&str> = ruta.split('/').collect();
    let [fuente, carpeta, dir] = partes[..] else { return None };
    let modelo = if modelo.is_empty() { dir } else { modelo };
    let (equipo, tipo) = ["over-ear", "in-ear", "earbud"]
        .iter()
        .find_map(|t| carpeta.strip_suffix(t).map(|e| (e.trim().to_string(), t.to_string())))
        .unwrap_or_else(|| (carpeta.to_string(), String::new()));
    Some(Entrada { modelo: modelo.to_string(), fuente: fuente.to_string(), equipo, tipo, ruta: ruta.to_string() })
}

/// Tres tramos sin `..`, separadores de Windows ni caracteres de control:
/// la ruta llega de la red (o de la interfaz) y se usa en una URL.
fn ruta_valida(ruta: &str) -> bool {
    let partes: Vec<&str> = ruta.split('/').collect();
    partes.len() == 3
        && partes.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 200
                && *p != "."
                && *p != ".."
                && !p.chars().any(|c| c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '#'))
        })
}

fn decodificar(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn codificar(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn url(ruta: &str, archivo: &str) -> String {
    let mut u = String::from(BASE);
    for p in ruta.split('/') {
        u.push('/');
        u.push_str(&codificar(p));
    }
    if !archivo.is_empty() {
        u.push('/');
        u.push_str(&codificar(archivo));
    }
    u
}

// ---------- Búsqueda ----------

/// Minúsculas, sin tildes y sin signos: «Sennheiser HD-650» → «sennheiser hd 650».
fn normalizar(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut espacio = true;
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' | 'ø' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            '+' | '&' => c,
            c if c.is_alphanumeric() => c,
            _ => ' ',
        };
        if c == ' ' {
            if !espacio {
                out.push(' ');
            }
            espacio = true;
        } else {
            out.push(c);
            espacio = false;
        }
    }
    out.trim_end().to_string()
}

/// Orden de las fuentes de un mismo modelo: primero las que miden con
/// equipos de referencia y más perfiles revisados (el orden que recomienda
/// AutoEQ), y dentro de una fuente, el equipo más fiel.
fn rango_fuente(e: &Entrada) -> (u8, u8) {
    let fuente = match e.fuente.as_str() {
        "oratory1990" => 0,
        "crinacle" => 1,
        "Rtings" => 2,
        "Innerfidelity" => 3,
        "Super Review" => 4,
        "HypetheSonics" => 5,
        "Headphone.com Legacy" => 6,
        _ => 7,
    };
    let equipo = match e.equipo.as_str() {
        "GRAS 43AG-7" | "Bruel & Kjaer 4620" | "Bruel & Kjaer 5128" => 0,
        "" => 1,
        "711" | "GRAS RA0045" | "HMS II.3" => 2,
        _ => 3,
    };
    (fuente, equipo)
}

/// AutoEQ publica la medida en bruto de todas las fuentes menos crinacle.
fn tiene_medida(e: &Entrada) -> bool {
    e.fuente != "crinacle"
}

/// Dónde está la medida en bruto en `measurements/`. Las de Rtings con
/// equipo (HMS II.3) están en la carpeta `rtings`, en minúsculas.
fn url_medida(e: &Entrada) -> Option<String> {
    if e.tipo.is_empty() || !ruta_valida(&e.ruta) {
        return None;
    }
    let fuente = if e.fuente == "Rtings" && !e.equipo.is_empty() { "rtings" } else { e.fuente.as_str() };
    let nombre = e.ruta.rsplit('/').next()?;
    let mut tramos = vec!["measurements", fuente, "data", e.tipo.as_str()];
    if !e.equipo.is_empty() {
        tramos.push(&e.equipo);
    }
    let archivo = format!("{nombre}.csv");
    tramos.push(&archivo);
    let mut u = String::from(REPO);
    for t in tramos {
        u.push('/');
        u.push_str(&codificar(t));
    }
    Some(u)
}

#[derive(Debug, Serialize)]
pub struct Fuente {
    pub fuente: String,
    pub equipo: String,
    pub ruta: String,
    /// Está descargado: se puede aplicar sin conexión.
    pub guardado: bool,
}

#[derive(Debug, Serialize)]
pub struct Modelo {
    pub modelo: String,
    pub tipo: String,
    pub fuentes: Vec<Fuente>,
}

#[derive(Debug, Serialize)]
pub struct Busqueda {
    pub modelos: Vec<Modelo>,
    /// Hay más modelos que coinciden de los que se muestran.
    pub mas: bool,
    /// Perfiles en el índice.
    pub total: usize,
    /// Fecha del índice (segundos Unix); `None` si solo hay guardados.
    pub fecha_indice: Option<u64>,
    pub guardados: usize,
    pub aviso: Option<String>,
}

/// Modelos que coinciden con el texto, del más parecido al menos, con sus
/// fuentes ordenadas. Cada palabra del texto tiene que aparecer en el
/// nombre (también pegada: «hd650» encuentra «HD 650»).
pub fn buscar_en(entradas: &[Entrada], claves: &[(String, String)], texto: &str, guardados: &HashSet<String>, solo_medidas: bool) -> (Vec<Modelo>, bool) {
    let q = normalizar(texto);
    if q.is_empty() {
        return (Vec::new(), false);
    }
    let palabras: Vec<&str> = q.split(' ').collect();
    let qc: String = palabras.concat();
    let mut hallados: Vec<(u8, usize, &str, usize)> = Vec::new();
    for (i, (n, c)) in claves.iter().enumerate() {
        if !palabras.iter().all(|p| n.contains(p) || c.contains(p)) || (solo_medidas && !tiene_medida(&entradas[i])) {
            continue;
        }
        let al_inicio = |p: &str| n.starts_with(p) || n.contains(&format!(" {p}"));
        let puntos = if *c == qc {
            0
        } else if c.starts_with(&qc) {
            1
        } else if palabras.iter().all(|p| al_inicio(p)) {
            2
        } else {
            3
        };
        hallados.push((puntos, n.len(), entradas[i].modelo.as_str(), i));
    }
    hallados.sort_by_cached_key(|h| (h.0, h.1, h.2.to_lowercase()));
    let mut orden: Vec<&str> = Vec::new();
    let mut grupos: HashMap<&str, Vec<&Entrada>> = HashMap::new();
    for (_, _, modelo, i) in &hallados {
        let g = grupos.entry(modelo).or_default();
        if g.is_empty() {
            orden.push(modelo);
        }
        g.push(&entradas[*i]);
    }
    let mas = orden.len() > MODELOS_MAX;
    let modelos = orden
        .into_iter()
        .take(MODELOS_MAX)
        .map(|m| {
            let mut fuentes = grupos.remove(m).unwrap_or_default();
            fuentes.sort_by(|a, b| (rango_fuente(a), &a.fuente, &a.equipo).cmp(&(rango_fuente(b), &b.fuente, &b.equipo)));
            fuentes.dedup_by(|a, b| a.ruta == b.ruta);
            // El tipo más común entre sus fuentes (casi siempre es uno).
            let tipo = fuentes.first().map(|e| e.tipo.clone()).unwrap_or_default();
            Modelo {
                modelo: m.to_string(),
                tipo,
                fuentes: fuentes
                    .into_iter()
                    .map(|e| Fuente { fuente: e.fuente.clone(), equipo: e.equipo.clone(), ruta: e.ruta.clone(), guardado: guardados.contains(&e.ruta) })
                    .collect(),
            }
        })
        .collect();
    (modelos, mas)
}

// ---------- Red ----------

pub(crate) fn agente() -> &'static ureq::Agent {
    static AGENTE: OnceLock<ureq::Agent> = OnceLock::new();
    AGENTE.get_or_init(|| {
        // Certificados de Mozilla y además los del sistema: Windows no
        // siempre tiene todas las raíces descargadas, y un proxy de empresa
        // usa la suya.
        let mut raices = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        if let Ok(propios) = rustls_native_certs::load_native_certs() {
            raices.add_parsable_certificates(propios);
        }
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("versiones de TLS")
            .with_root_certificates(raices)
            .with_no_client_auth();
        ureq::AgentBuilder::new()
            .tls_config(Arc::new(tls))
            .try_proxy_from_env(true)
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(45))
            .user_agent(concat!("ReproductorHiFi/", env!("CARGO_PKG_VERSION")))
            .build()
    })
}

/// Descarga una URL; `Ok(None)` si no existe (404).
fn descargar(url: &str, max: usize) -> R<Option<Vec<u8>>> {
    let respuesta = match agente().get(url).call() {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) => return Ok(None),
        Err(ureq::Error::Status(c, _)) => return Err(format!("GitHub respondió con el código {c}")),
        Err(ureq::Error::Transport(t)) => {
            use ureq::ErrorKind as K;
            let detalle = match t.kind() {
                K::Dns => "no se encuentra el servidor".to_string(),
                K::ConnectionFailed => "no se pudo conectar".to_string(),
                K::Io => "la conexión se cortó o tardó demasiado".to_string(),
                K::ProxyConnect | K::InvalidProxyUrl | K::ProxyUnauthorized => "el proxy no deja pasar".to_string(),
                _ => t.to_string(),
            };
            return Err(format!("Sin conexión con GitHub ({detalle})"));
        }
    };
    let mut datos = Vec::new();
    respuesta.into_reader().take(max as u64 + 1).read_to_end(&mut datos).map_err(|e| format!("La descarga se cortó: {e}"))?;
    if datos.len() > max {
        return Err("La descarga es más grande de lo esperado; se descarta".into());
    }
    Ok(Some(datos))
}

/// Escribe sin dejar un archivo a medias si algo falla.
fn escribir(ruta: &Path, datos: &[u8]) -> R<()> {
    let tmp = ruta.with_extension("tmp");
    std::fs::write(&tmp, datos).map_err(|e| format!("No se pudo guardar {}: {e}", ruta.display()))?;
    std::fs::rename(&tmp, ruta).map_err(|e| format!("No se pudo guardar {}: {e}", ruta.display()))
}

// ---------- Caché ----------

/// Carpeta de un perfil: nombre legible (corto, por el límite de rutas de
/// Windows) más un hash de la ruta para que no choquen.
/// `sub` es `perfiles` o `medidas`.
fn carpeta(dir: &Path, sub: &str, ruta: &str) -> PathBuf {
    let legible: String = ruta
        .replace('/', " - ")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '(' | ')') { c } else { '_' })
        .take(60)
        .collect();
    let legible = legible.trim().trim_end_matches('.');
    dir.join(sub).join(format!("{legible} {:08x}", crc32fast::hash(ruta.as_bytes())))
}

fn leer_guardados(dir: &Path, sub: &str) -> Vec<Info> {
    let Ok(lista) = std::fs::read_dir(dir.join(sub)) else { return Vec::new() };
    lista
        .flatten()
        .filter_map(|d| std::fs::read(d.path().join("info.json")).ok())
        .filter_map(|b| serde_json::from_slice::<Info>(&b).ok())
        .filter(|i| ruta_valida(&i.entrada.ruta))
        .collect()
}

/// Índice en memoria; lo carga del disco o de la red si hace falta.
/// `renovar` lo descarga aunque el guardado sea reciente.
fn obtener_indice(renovar: bool) -> R<(Arc<Indice>, Option<String>)> {
    // Una carga a la vez: la búsqueda que llega mientras se descarga el
    // índice espera y usa el mismo.
    static CARGA: Mutex<()> = Mutex::new(());
    let _carga = CARGA.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, actual, renovado) = {
        let e = estado()?;
        (e.dir.clone(), e.indice.clone(), e.renovado)
    };
    let caducado = |i: &Indice| i.fecha.is_none_or(|f| ahora().saturating_sub(f) > CADUCIDAD_INDICE.as_secs());
    if let Some(i) = &actual {
        if !renovar && (renovado || !caducado(i)) {
            let aviso = estado()?.aviso.clone();
            return Ok((i.clone(), aviso));
        }
    }
    let archivo = dir.join("INDEX.md");
    let del_disco = || -> Option<Indice> {
        let fecha = std::fs::metadata(&archivo).ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
        let texto = std::fs::read_to_string(&archivo).ok()?;
        let entradas = leer_indice(&texto);
        (!entradas.is_empty()).then(|| Indice::nuevo(entradas, Some(fecha)))
    };
    let guardado = if actual.is_none() { del_disco() } else { None };
    let base = actual.or(guardado.map(Arc::new));
    let (indice, aviso) = match base {
        Some(i) if !renovar && (renovado || !caducado(&i)) => (i, None),
        base => {
            // Descargar (no hay índice, está caducado o se pidió).
            let red = descargar(&format!("{BASE}/INDEX.md"), INDICE_MAX);
            match red {
                Ok(Some(datos)) => {
                    let texto = String::from_utf8_lossy(&datos);
                    let entradas = leer_indice(&texto);
                    if entradas.len() < 100 {
                        let e = "El índice de AutoEQ descargado no tiene el formato esperado".to_string();
                        match base {
                            Some(i) => (i, Some(e)),
                            None => return Err(e),
                        }
                    } else {
                        let _ = std::fs::create_dir_all(&dir);
                        let _ = escribir(&archivo, &datos);
                        (Arc::new(Indice::nuevo(entradas, Some(ahora()))), None)
                    }
                }
                Ok(None) => {
                    let e = "AutoEQ ya no publica el índice en la dirección esperada".to_string();
                    match base {
                        Some(i) => (i, Some(e)),
                        None => return Err(e),
                    }
                }
                Err(e) => match base {
                    Some(i) => (i, Some(format!("{e}: se usa el índice guardado"))),
                    None => {
                        // Sin índice: al menos los perfiles ya descargados.
                        let mut guardados: Vec<Entrada> = leer_guardados(&dir, "perfiles").into_iter().map(|i| i.entrada).collect();
                        let ya: HashSet<String> = guardados.iter().map(|e| e.ruta.clone()).collect();
                        guardados.extend(leer_guardados(&dir, "medidas").into_iter().map(|i| i.entrada).filter(|e| !ya.contains(&e.ruta)));
                        if guardados.is_empty() {
                            return Err(format!("{e}. Hace falta conexión la primera vez para descargar el índice de AutoEQ."));
                        }
                        (Arc::new(Indice::nuevo(guardados, None)), Some(format!("{e}: solo se buscan los perfiles ya descargados")))
                    }
                },
            }
        }
    };
    let mut e = estado()?;
    e.indice = Some(indice.clone());
    e.aviso = aviso.clone();
    e.renovado = true;
    Ok((indice, aviso))
}

/// `medidas`: busca solo medidas (sin crinacle) y marca como guardadas
/// las medidas descargadas (sueltas o con un perfil).
fn busqueda(texto: &str, renovar: bool, medidas: bool) -> R<Busqueda> {
    let dir = estado()?.dir.clone();
    let mut guardados = leer_guardados(&dir, if medidas { "medidas" } else { "perfiles" });
    let mut rutas: HashSet<String> = guardados.iter().map(|i| i.entrada.ruta.clone()).collect();
    if medidas {
        rutas.extend(leer_guardados(&dir, "perfiles").into_iter().filter(|i| i.con_medida).map(|i| i.entrada.ruta));
    }
    if normalizar(texto).is_empty() && !renovar {
        // Sin texto: los perfiles guardados, del último usado al primero
        // (sin tocar la red).
        guardados.sort_by_key(|i| std::cmp::Reverse(i.usado.max(i.descargado)));
        let (indice, aviso) = {
            let e = estado()?;
            (e.indice.clone(), e.aviso.clone())
        };
        let (fecha, total) = indice.map_or((None, 0), |i| (i.fecha, i.entradas.iter().filter(|e| !medidas || tiene_medida(e)).count()));
        let modelos = guardados
            .iter()
            .take(MODELOS_MAX)
            .map(|i| Modelo {
                modelo: i.entrada.modelo.clone(),
                tipo: i.entrada.tipo.clone(),
                fuentes: vec![Fuente { fuente: i.entrada.fuente.clone(), equipo: i.entrada.equipo.clone(), ruta: i.entrada.ruta.clone(), guardado: true }],
            })
            .collect();
        return Ok(Busqueda { modelos, mas: false, total, fecha_indice: fecha, guardados: rutas.len(), aviso });
    }
    let (indice, aviso) = obtener_indice(renovar)?;
    let (modelos, mas) = buscar_en(&indice.entradas, &indice.claves, texto, &rutas, medidas);
    let total = if medidas { indice.entradas.iter().filter(|e| tiene_medida(e)).count() } else { indice.entradas.len() };
    Ok(Busqueda { modelos, mas, total, fecha_indice: indice.fecha, guardados: rutas.len(), aviso })
}

/// El perfil (texto APO) y la medida de una ruta: del disco si ya se
/// descargó, si no de la red, y se guarda. Devuelve también si vino de la
/// caché.
fn perfil(ruta: &str) -> R<(Entrada, String, Option<String>, bool)> {
    if !ruta_valida(ruta) {
        return Err("Ruta de perfil no válida".into());
    }
    let (dir, indice) = {
        let e = estado()?;
        (e.dir.clone(), e.indice.clone())
    };
    let carpeta = carpeta(&dir, "perfiles", ruta);
    let leer_info = || std::fs::read(carpeta.join("info.json")).ok().and_then(|b| serde_json::from_slice::<Info>(&b).ok());
    if let (Some(mut info), Ok(texto)) = (leer_info(), std::fs::read_to_string(carpeta.join("ParametricEQ.txt"))) {
        if info.entrada.ruta == ruta {
            let medida = std::fs::read_to_string(carpeta.join("medida.csv")).ok();
            info.usado = ahora();
            let _ = serde_json::to_vec_pretty(&info).map(|b| escribir(&carpeta.join("info.json"), &b));
            return Ok((info.entrada, texto, medida, true));
        }
    }
    let entrada = indice
        .and_then(|i| i.entradas.iter().find(|e| e.ruta == ruta).cloned())
        .or_else(|| entrada_de_ruta(ruta, ""))
        .ok_or("Ruta de perfil no válida")?;
    let nombre = ruta.rsplit('/').next().unwrap_or_default();
    let texto = descargar(&url(ruta, &format!("{nombre} ParametricEQ.txt")), PERFIL_MAX)?
        .ok_or_else(|| format!("AutoEQ no tiene perfil paramétrico de «{}» ({})", entrada.modelo, entrada.fuente))?;
    let texto = crate::audio::perfiles::leer_texto(&texto)?;
    // La medida es opcional: si falla, el perfil se aplica igual.
    let medida = descargar(&url(ruta, &format!("{nombre}.csv")), MEDIDA_MAX).ok().flatten().map(|b| String::from_utf8_lossy(&b).into_owned());
    std::fs::create_dir_all(&carpeta).map_err(|e| format!("No se pudo crear {}: {e}", carpeta.display()))?;
    escribir(&carpeta.join("ParametricEQ.txt"), texto.as_bytes())?;
    if let Some(m) = &medida {
        escribir(&carpeta.join("medida.csv"), m.as_bytes())?;
    }
    let info = Info { entrada: entrada.clone(), descargado: ahora(), usado: ahora(), con_medida: medida.is_some() };
    escribir(&carpeta.join("info.json"), &serde_json::to_vec_pretty(&info).map_err(|e| e.to_string())?)?;
    Ok((entrada, texto, medida, false))
}

/// La medida en bruto (CSV) de una ruta: de la caché (la de las medidas o
/// la que vino con un perfil) o de la red, y se guarda. Devuelve también si
/// vino de la caché.
fn medida(ruta: &str) -> R<(Entrada, String, bool)> {
    if !ruta_valida(ruta) {
        return Err("Ruta de medida no válida".into());
    }
    let (dir, indice) = {
        let e = estado()?;
        (e.dir.clone(), e.indice.clone())
    };
    for sub in ["medidas", "perfiles"] {
        let c = carpeta(&dir, sub, ruta);
        let info = std::fs::read(c.join("info.json")).ok().and_then(|b| serde_json::from_slice::<Info>(&b).ok());
        if let (Some(mut info), Ok(csv)) = (info, std::fs::read_to_string(c.join("medida.csv"))) {
            if info.entrada.ruta == ruta {
                info.usado = ahora();
                let _ = serde_json::to_vec_pretty(&info).map(|b| escribir(&c.join("info.json"), &b));
                return Ok((info.entrada, csv, true));
            }
        }
    }
    let entrada = indice
        .and_then(|i| i.entradas.iter().find(|e| e.ruta == ruta).cloned())
        .or_else(|| entrada_de_ruta(ruta, ""))
        .ok_or("Ruta de medida no válida")?;
    if !tiene_medida(&entrada) {
        return Err(format!("{} no permite publicar sus medidas en bruto: AutoEQ solo tiene sus perfiles", entrada.fuente));
    }
    let nombre = ruta.rsplit('/').next().unwrap_or_default();
    // Primero la medida tal cual (`measurements/`, unos 9 kB); si no está,
    // la columna `raw` del CSV de `results/`.
    let mut datos = None;
    if let Some(u) = url_medida(&entrada) {
        datos = descargar(&u, MEDIDA_MAX)?;
    }
    if datos.is_none() {
        datos = descargar(&url(ruta, &format!("{nombre}.csv")), MEDIDA_MAX)?;
    }
    let datos = datos.ok_or_else(|| format!("AutoEQ no tiene la medida de «{}» ({})", entrada.modelo, entrada.fuente))?;
    let csv = crate::audio::perfiles::leer_texto(&datos)?;
    // Que se pueda leer antes de guardarla.
    crate::audio::perfiles::leer_medida(&csv, nombre).map_err(|e| format!("La medida de AutoEQ no se pudo leer: {e}"))?;
    let c = carpeta(&dir, "medidas", ruta);
    std::fs::create_dir_all(&c).map_err(|e| format!("No se pudo crear {}: {e}", c.display()))?;
    escribir(&c.join("medida.csv"), csv.as_bytes())?;
    let info = Info { entrada: entrada.clone(), descargado: ahora(), usado: ahora(), con_medida: true };
    escribir(&c.join("info.json"), &serde_json::to_vec_pretty(&info).map_err(|e| e.to_string())?)?;
    Ok((entrada, csv, false))
}

/// Nombre con que se muestra una medida de AutoEQ.
fn nombre_medida(e: &Entrada) -> String {
    let equipo = if e.equipo.is_empty() { String::new() } else { format!(", {}", e.equipo) };
    format!("{} · {}{equipo}{SUFIJO_MEDIDA}", e.modelo, e.fuente)
}

// ---------- Comandos ----------

/// Busca modelos en el índice de AutoEQ. Texto vacío: los perfiles ya
/// guardados. `renovar` descarga el índice de nuevo.
#[tauri::command]
pub async fn autoeq_buscar(texto: String, renovar: Option<bool>, medidas: Option<bool>) -> R<Busqueda> {
    let renovar = renovar.unwrap_or(false);
    let medidas = medidas.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || busqueda(&texto, renovar, medidas)).await.map_err(|e| e.to_string())?
}

#[derive(Serialize)]
pub struct MedidaCargada {
    vista: VistaPeq,
    entrada: Entrada,
    /// Leída de la caché (sin red).
    sin_red: bool,
}

/// Descarga (o lee de la caché) la medida en bruto de unos auriculares y la
/// carga en la gráfica del PEQ, igual que «Respuesta de auriculares…» con
/// un archivo. No toca los filtros.
#[tauri::command]
pub async fn autoeq_medida(app: State<'_, App>, ruta: String) -> R<MedidaCargada> {
    let (entrada, csv, sin_red) = tauri::async_runtime::spawn_blocking(move || medida(&ruta)).await.map_err(|e| e.to_string())??;
    let m = crate::audio::perfiles::leer_medida(&csv, &nombre_medida(&entrada))?;
    let mut config = app.peq.lock().map_err(|_| "PEQ bloqueado".to_string())?.clone();
    config.medida = Some(m);
    let vista = aplicar_peq(&app, config, true)?;
    Ok(MedidaCargada { vista, entrada, sin_red })
}

#[derive(Serialize)]
pub struct Aplicado {
    importacion: Importacion,
    entrada: Entrada,
    /// El perfil se leyó de la caché (sin red).
    sin_red: bool,
    /// "cargada" (la de AutoEQ), "conservada" (había una propia) o
    /// "no_hay" (AutoEQ no publica medida de esta fuente).
    medida: &'static str,
}

/// Descarga (o lee de la caché) el perfil paramétrico de AutoEQ y lo
/// prepara como una importación más. No lo aplica: la interfaz comprueba
/// el salto de volumen y lo aplica con `peq_definir`, igual que al importar
/// un archivo.
#[tauri::command]
pub async fn autoeq_aplicar(app: State<'_, App>, ruta: String) -> R<Aplicado> {
    let (entrada, texto, csv, sin_red) = tauri::async_runtime::spawn_blocking(move || perfil(&ruta)).await.map_err(|e| e.to_string())??;
    let nombre = format!("{} · {}", entrada.modelo, entrada.fuente);
    let mut importado = crate::audio::perfiles::importar(&texto, &nombre)?;
    importado.formato = "AutoEQ (paramétrico)".into();
    // La medida de los auriculares: la de AutoEQ sustituye a otra de
    // AutoEQ o a ninguna; una medida propia se conserva.
    let actual = app.peq.lock().map_err(|_| "PEQ bloqueado".to_string())?.medida.clone();
    let propia = actual.as_ref().is_some_and(|m| !m.nombre.ends_with(SUFIJO_MEDIDA));
    let (medida, estado_medida) = match (&csv, propia) {
        (_, true) => (actual, "conservada"),
        (Some(csv), false) => match crate::audio::perfiles::leer_medida(csv, &format!("{nombre}{SUFIJO_MEDIDA}")) {
            Ok(m) => (Some(crate::audio::peq::Medida { visible: actual.as_ref().is_none_or(|a| a.visible), ..m }), "cargada"),
            Err(_) => (None, "no_hay"),
        },
        (None, false) => (None, "no_hay"),
    };
    importado.config.medida = medida;
    let importacion = preparar_importacion(&app, importado, nombre).await?;
    Ok(Aplicado { importacion, entrada, sin_red, medida: estado_medida })
}

#[cfg(test)]
mod pruebas {
    use super::*;

    const INDICE: &str = "# Index\nThis is a list of all equalization profiles.\n\n\
- [Sennheiser HD 650](./oratory1990/over-ear/Sennheiser%20HD%20650) by oratory1990\n\
- [Sennheiser HD 650](./crinacle/GRAS%2043AG-7%20over-ear/Sennheiser%20HD%20650) by crinacle on GRAS 43AG-7\n\
- [Sennheiser HD 650](./Innerfidelity/over-ear/Sennheiser%20HD%20650) by Innerfidelity\n\
- [Sennheiser HD 650 (2020)](./crinacle/GRAS%2043AG-7%20over-ear/Sennheiser%20HD%20650%20(2020)) by crinacle on GRAS 43AG-7\n\
- [Sennheiser HD 600](./oratory1990/over-ear/Sennheiser%20HD%20600) by oratory1990\n\
- [1MORE Aero (ANC Off)](./HypetheSonics/GRAS%20RA0045%20in-ear/1MORE%20Aero%20(ANC%20Off)) by HypetheSonics on GRAS RA0045\n\
- [Bad](./../etc/passwd) by nadie\n\
- [Malo](./a/b/..) by nadie\n\
- [Sony WH-1000XM4](./Rtings/HMS%20II.3%20over-ear/Sony%20WH-1000XM4) by Rtings on HMS II.3\n";

    fn indice() -> Indice {
        Indice::nuevo(leer_indice(INDICE), Some(0))
    }

    #[test]
    fn lee_el_indice_y_descarta_rutas_peligrosas() {
        let e = leer_indice(INDICE);
        assert_eq!(e.len(), 7);
        assert_eq!(e[1], Entrada {
            modelo: "Sennheiser HD 650".into(),
            fuente: "crinacle".into(),
            equipo: "GRAS 43AG-7".into(),
            tipo: "over-ear".into(),
            ruta: "crinacle/GRAS 43AG-7 over-ear/Sennheiser HD 650".into(),
        });
        assert_eq!(e[5].modelo, "1MORE Aero (ANC Off)");
        assert_eq!(e[5].equipo, "GRAS RA0045");
        assert_eq!(e[5].tipo, "in-ear");
        assert!(e.iter().all(|e| !e.ruta.contains("..")));
        assert!(!ruta_valida("a/b/c\\d"));
        assert!(!ruta_valida("a/b"));
    }

    #[test]
    fn url_codificada() {
        assert_eq!(
            url("oratory1990/over-ear/Sennheiser HD 650", "Sennheiser HD 650 ParametricEQ.txt"),
            "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/oratory1990/over-ear/Sennheiser%20HD%20650/Sennheiser%20HD%20650%20ParametricEQ.txt"
        );
        assert_eq!(decodificar("a%20(b)%26c").as_deref(), Some("a (b)&c"));
        assert_eq!(decodificar("%2"), None);
    }

    #[test]
    fn busca_por_palabras_y_pegado() {
        let i = indice();
        let nada = HashSet::new();
        for q in ["hd650", "HD 650", "senn 650", "Sennheiser HD-650"] {
            let (m, _) = buscar_en(&i.entradas, &i.claves, q, &nada, false);
            assert_eq!(m[0].modelo, "Sennheiser HD 650", "{q}");
            assert!(m.iter().any(|m| m.modelo == "Sennheiser HD 650 (2020)"), "{q}");
            assert!(!m.iter().any(|m| m.modelo == "Sennheiser HD 600"), "{q}");
        }
        // Fuentes en orden de preferencia.
        let (m, _) = buscar_en(&i.entradas, &i.claves, "hd 650", &nada, false);
        let f: Vec<&str> = m[0].fuentes.iter().map(|f| f.fuente.as_str()).collect();
        assert_eq!(f, ["oratory1990", "crinacle", "Innerfidelity"]);
        let (m, _) = buscar_en(&i.entradas, &i.claves, "xm4", &nada, false);
        assert_eq!(m[0].modelo, "Sony WH-1000XM4");
        let (m, _) = buscar_en(&i.entradas, &i.claves, "aero anc", &nada, false);
        assert_eq!(m.len(), 1);
        let (m, _) = buscar_en(&i.entradas, &i.claves, "  ", &nada, false);
        assert!(m.is_empty());
    }

    #[test]
    fn marca_los_guardados() {
        let i = indice();
        let g: HashSet<String> = ["crinacle/GRAS 43AG-7 over-ear/Sennheiser HD 650".to_string()].into();
        let (m, _) = buscar_en(&i.entradas, &i.claves, "hd 650", &g, false);
        assert!(!m[0].fuentes[0].guardado);
        assert!(m[0].fuentes[1].guardado);
    }

    #[test]
    fn carpeta_corta_y_distinta() {
        let d = Path::new("/x");
        let a = carpeta(d, "perfiles", "crinacle/GRAS 43AG-7 over-ear/Moondrop x Crinacle DUSK (Diffuse-tilted DSP)");
        let b = carpeta(d, "perfiles", "DHRME/in-ear/Moondrop x Crinacle DUSK (Diffuse-tilted DSP)");
        assert_ne!(a, b);
        assert!(a.file_name().unwrap().len() <= 70);
    }

    #[test]
    fn medidas_sin_crinacle_y_url() {
        let i = indice();
        let (m, _) = buscar_en(&i.entradas, &i.claves, "hd 650", &HashSet::new(), true);
        let f: Vec<&str> = m[0].fuentes.iter().map(|f| f.fuente.as_str()).collect();
        assert_eq!(f, ["oratory1990", "Innerfidelity"]);
        // «HD 650 (2020)» solo lo midió crinacle: no aparece.
        assert!(!m.iter().any(|m| m.modelo == "Sennheiser HD 650 (2020)"));
        let e = |r: &str| i.entradas.iter().find(|e| e.ruta == r).unwrap().clone();
        assert_eq!(
            url_medida(&e("oratory1990/over-ear/Sennheiser HD 650")).unwrap(),
            "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/measurements/oratory1990/data/over-ear/Sennheiser%20HD%20650.csv"
        );
        assert_eq!(
            url_medida(&e("Rtings/HMS II.3 over-ear/Sony WH-1000XM4")).unwrap(),
            "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/measurements/rtings/data/over-ear/HMS%20II.3/Sony%20WH-1000XM4.csv"
        );
        assert_eq!(
            url_medida(&e("HypetheSonics/GRAS RA0045 in-ear/1MORE Aero (ANC Off)")).unwrap(),
            "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/measurements/HypetheSonics/data/in-ear/GRAS%20RA0045/1MORE%20Aero%20%28ANC%20Off%29.csv"
        );
        assert_eq!(nombre_medida(&e("Rtings/HMS II.3 over-ear/Sony WH-1000XM4")), "Sony WH-1000XM4 · Rtings, HMS II.3 (AutoEQ)");
    }

    /// Medidas contra GitHub con caché: `AUTOEQ_DIR=<carpeta>`; con
    /// `AUTOEQ_SIN_RED=1` (y sin red) tienen que salir de la caché.
    #[test]
    #[ignore]
    fn medidas_con_cache() {
        let dir = PathBuf::from(std::env::var("AUTOEQ_DIR").expect("AUTOEQ_DIR"));
        let sin_red = std::env::var("AUTOEQ_SIN_RED").is_ok();
        iniciar(dir.clone());
        let b = busqueda("hd 660s", false, true).unwrap();
        println!("total medidas {} aviso {:?} guardadas {}", b.total, b.aviso, b.guardados);
        assert!(b.modelos.iter().all(|m| m.fuentes.iter().all(|f| f.fuente != "crinacle")));
        let mut probadas = 0;
        for m in b.modelos.iter().take(4) {
            for f in &m.fuentes {
                match medida(&f.ruta) {
                    Ok((e, csv, cache)) => {
                        let md = crate::audio::perfiles::leer_medida(&csv, &nombre_medida(&e)).unwrap();
                        println!("{} · {} {} puntos cache={cache}", e.modelo, e.fuente, md.puntos.len());
                        assert!(md.puntos.len() > 100);
                        if sin_red {
                            assert!(cache);
                        }
                        probadas += 1;
                    }
                    Err(err) => {
                        println!("{} · {}: {err}", m.modelo, f.fuente);
                        assert!(sin_red && !f.guardado, "{err}");
                    }
                }
            }
        }
        assert!(probadas > 0);
        let vacia = busqueda("", false, true).unwrap();
        assert!(!vacia.modelos.is_empty());
    }

    /// Cada entrada no crinacle del índice real tiene su medida en
    /// `measurements/` o en `results/` (una de cada `MEDIDAS_PASO`, por
    /// defecto 25): `cargo test --lib medidas_reales -- --ignored`.
    #[test]
    #[ignore]
    fn medidas_reales() {
        let paso: usize = std::env::var("MEDIDAS_PASO").ok().and_then(|p| p.parse().ok()).unwrap_or(25);
        let datos = descargar(&format!("{BASE}/INDEX.md"), INDICE_MAX).unwrap().unwrap();
        let e = leer_indice(&String::from_utf8_lossy(&datos));
        let (mut bien, mut de_results, mut mal) = (0, 0, Vec::new());
        for x in e.iter().filter(|x| tiene_medida(x)).step_by(paso) {
            let nombre = x.ruta.rsplit('/').next().unwrap();
            let directa = url_medida(x).and_then(|u| descargar(&u, MEDIDA_MAX).unwrap());
            let d = match directa {
                Some(d) => Some(d),
                None => {
                    de_results += 1;
                    descargar(&url(&x.ruta, &format!("{nombre}.csv")), MEDIDA_MAX).unwrap()
                }
            };
            match d.map(|d| crate::audio::perfiles::leer_medida(&String::from_utf8_lossy(&d), "m")) {
                Some(Ok(m)) if m.puntos.len() > 100 => bien += 1,
                otro => mal.push((x.ruta.clone(), otro.map(|r| r.map(|m| m.puntos.len())))),
            }
        }
        println!("bien {bien}, de results {de_results}, mal {}: {:?}", mal.len(), mal);
        assert!(mal.len() * 100 <= bien, "demasiadas sin medida");
    }

    /// Caché completa contra GitHub. Con `AUTOEQ_DIR=<carpeta>`; si se repite
    /// con `HTTPS_PROXY=http://127.0.0.1:1` (sin red) tiene que seguir
    /// funcionando con lo guardado: `AUTOEQ_SIN_RED=1` (y `AUTOEQ_CADUCADO=1`
    /// si `INDEX.md` tiene más de 7 días).
    #[test]
    #[ignore]
    fn flujo_con_cache() {
        let dir = PathBuf::from(std::env::var("AUTOEQ_DIR").expect("AUTOEQ_DIR"));
        let sin_red = std::env::var("AUTOEQ_SIN_RED").is_ok();
        iniciar(dir.clone());
        let b = busqueda("hd650", false, false).unwrap();
        println!("total {} fecha {:?} aviso {:?} guardados {}", b.total, b.fecha_indice, b.aviso, b.guardados);
        let ruta = b.modelos[0].fuentes[0].ruta.clone();
        let (e, texto, medida, cache) = perfil(&ruta).unwrap();
        println!("{} · {} cache={cache} medida={}", e.modelo, e.fuente, medida.is_some());
        assert!(texto.contains("Filter 1:"));
        if sin_red {
            assert!(cache);
            // Con el índice caducado se intenta renovar, falla y se avisa.
            assert_eq!(b.aviso.is_some(), std::env::var("AUTOEQ_CADUCADO").is_ok());
            let vacia = busqueda("", false, false).unwrap();
            assert!(vacia.modelos.iter().any(|m| m.fuentes[0].ruta == ruta));
            // Un perfil no guardado falla con un mensaje claro.
            let otro = b.modelos[0].fuentes.iter().find(|f| !f.guardado).map(|f| f.ruta.clone());
            if let Some(o) = otro {
                let err = perfil(&o).unwrap_err();
                println!("sin red: {err}");
                assert!(err.contains("Sin conexión"));
            }
        } else {
            assert!(dir.join("INDEX.md").exists());
            assert!(medida.is_some());
        }
    }

    /// Datos reales para probar la interfaz con Playwright (sin Tauri):
    /// `AUTOEQ_DIR=<carpeta> cargo test --lib volcar_para_ui -- --ignored`.
    #[test]
    #[ignore]
    fn volcar_para_ui() {
        let dir = PathBuf::from(std::env::var("AUTOEQ_DIR").expect("AUTOEQ_DIR"));
        iniciar(dir.clone());
        let mut busquedas = serde_json::Map::new();
        for q in ["", "h", "hd", "hd6", "hd65", "hd650", "sennheiser hd 6", "zero", "truthear zero", "xyzzy"] {
            busquedas.insert(q.into(), serde_json::to_value(busqueda(q, false, false).unwrap()).unwrap());
        }
        let vista = |config: crate::audio::peq::Config| {
            let fs = 44_100.0;
            let f: Vec<f64> = (0..360).map(|i| 20.0 * (22_000.0f64 / 20.0).powf(i as f64 / 359.0)).collect();
            let (bandas_db, total_db) = config.curvas(fs, &f);
            let (m, me) = match &config.medida {
                Some(m) => {
                    let (a, b) = m.curvas(&f, &config.respuesta_db(fs, &f));
                    (Some(a), Some(b))
                }
                None => (None, None),
            };
            serde_json::json!({
                "config": config, "frecuencia_muestreo": 44100, "preamp_efectivo": config.preamp_con(fs, None), "preamp_auto": null,
                "frecuencias": f, "bandas_db": bandas_db, "total_db": total_db, "grafica_db": config.curva_grafica(fs, &f),
                "medida_db": m, "medida_eq_db": me, "nivel_db": config.nivel_db_con(fs, None),
            })
        };
        let mut aplicados = serde_json::Map::new();
        for ruta in ["oratory1990/over-ear/Sennheiser HD 650", "crinacle/GRAS 43AG-7 over-ear/Sennheiser HD 650"] {
            let (e, texto, csv, sin_red) = perfil(ruta).unwrap();
            let nombre = format!("{} · {}", e.modelo, e.fuente);
            let mut imp = crate::audio::perfiles::importar(&texto, &nombre).unwrap();
            imp.config.medida = csv.map(|c| crate::audio::perfiles::leer_medida(&c, &format!("{nombre}{SUFIJO_MEDIDA}")).unwrap());
            aplicados.insert(ruta.into(), serde_json::json!({
                "importacion": { "formato": "AutoEQ (paramétrico)", "nombre": nombre, "avisos": imp.avisos, "elegir_filtros": false, "diferencia_cookbook": null, "vista": vista(imp.config.clone().saneada()) },
                "entrada": e, "sin_red": sin_red, "medida": "cargada",
            }));
        }
        let base = vista(crate::audio::peq::Config::default());
        let todo = serde_json::json!({ "busquedas": busquedas, "aplicados": aplicados, "base": base });
        std::fs::write(dir.join("ui.json"), serde_json::to_vec(&todo).unwrap()).unwrap();
    }

    /// Índice real (lo descarga): `cargo test --lib autoeq -- --ignored`.
    #[test]
    #[ignore]
    fn indice_real() {
        let datos = descargar(&format!("{BASE}/INDEX.md"), INDICE_MAX).unwrap().unwrap();
        let e = leer_indice(&String::from_utf8_lossy(&datos));
        assert!(e.len() > 5000, "{}", e.len());
        let i = Indice::nuevo(e, None);
        let (m, _) = buscar_en(&i.entradas, &i.claves, "hd650", &HashSet::new(), false);
        assert_eq!(m[0].modelo, "Sennheiser HD 650");
        assert_eq!(m[0].fuentes[0].fuente, "oratory1990");
        let r = &m[0].fuentes[0].ruta;
        let t = descargar(&url(r, "Sennheiser HD 650 ParametricEQ.txt"), PERFIL_MAX).unwrap().unwrap();
        let texto = String::from_utf8_lossy(&t);
        let p = crate::audio::perfiles::importar(&texto, "HD 650").unwrap();
        assert!(p.config.bandas.len() >= 5);
        let csv = descargar(&url(r, "Sennheiser HD 650.csv"), MEDIDA_MAX).unwrap().unwrap();
        let m = crate::audio::perfiles::leer_medida(&String::from_utf8_lossy(&csv), "m").unwrap();
        assert!(m.puntos.len() > 100);
    }
}
