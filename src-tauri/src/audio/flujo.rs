//! Pistas que llegan por HTTP (renderer UPnP/OpenHome, `upnp/`).
//!
//! Cada URL se descarga en segundo plano a un archivo temporal, y la pista
//! se reproduce desde ese archivo **mientras se descarga**: el decodificador
//! recibe un lector que, si pide bytes que aún no han llegado, espera a que
//! lleguen. Así el resto del motor (análisis del pico real, búsqueda con
//! precisión de muestra, gapless, verificación) trabaja con una ruta normal,
//! y la pista siguiente se descarga entera antes de que haga falta.
//!
//! Si la conexión se corta a mitad, se reanuda donde iba (cabecera `Range`)
//! unas cuantas veces antes de dar la descarga por fallida.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use symphonia::core::io::MediaSource;

/// Sin bytes nuevos durante este tiempo, la lectura falla (la pista termina
/// con un error en lugar de colgar el motor).
const ESPERA_MAXIMA: Duration = Duration::from_secs(30);
/// Reintentos si la conexión se corta a mitad.
const REINTENTOS: u32 = 5;
const TROZO: usize = 64 * 1024;

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Progreso {
    /// Bytes ya escritos en el archivo temporal.
    pub bytes: u64,
    /// Tamaño total, si el servidor lo dice.
    pub total: Option<u64>,
    pub terminada: bool,
    pub error: Option<String>,
    /// Tipo MIME que dio el servidor.
    pub tipo: Option<String>,
}

pub struct Descarga {
    pub url: String,
    pub ruta: PathBuf,
    progreso: Mutex<Progreso>,
    cambio: Condvar,
    cancelada: AtomicBool,
}

impl Descarga {
    pub fn progreso(&self) -> Progreso {
        self.progreso.lock().map(|p| p.clone()).unwrap_or_default()
    }

    /// Espera hasta que haya `bytes` descargados (o la descarga termine o
    /// falle), como mucho `espera`. Devuelve el progreso de ese momento.
    pub fn esperar(&self, bytes: u64, espera: Duration) -> Progreso {
        let limite = Instant::now() + espera;
        let Ok(mut p) = self.progreso.lock() else { return Progreso::default() };
        while p.bytes < bytes && !p.terminada && p.error.is_none() && !self.cancelada.load(Ordering::Relaxed) {
            let ahora = Instant::now();
            if ahora >= limite {
                break;
            }
            p = match self.cambio.wait_timeout(p, limite - ahora) {
                Ok((g, _)) => g,
                Err(_) => return Progreso::default(),
            };
        }
        p.clone()
    }

    fn cancelar(&self) {
        self.cancelada.store(true, Ordering::Relaxed);
        self.cambio.notify_all();
    }

    fn actualizar(&self, f: impl FnOnce(&mut Progreso)) {
        if let Ok(mut p) = self.progreso.lock() {
            f(&mut p);
        }
        self.cambio.notify_all();
    }
}

struct Registro {
    dir: PathBuf,
    descargas: Vec<Arc<Descarga>>,
}

static CONTADOR: AtomicU64 = AtomicU64::new(0);

fn registro() -> &'static Mutex<Registro> {
    static R: OnceLock<Mutex<Registro>> = OnceLock::new();
    R.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("ReproductorHiFi-upnp-{}", std::process::id()));
        Mutex::new(Registro { dir, descargas: Vec::new() })
    })
}

/// Carpeta de los temporales (se puede cambiar antes de la primera descarga).
pub fn fijar_carpeta(dir: PathBuf) {
    if let Ok(mut r) = registro().lock() {
        r.dir = dir;
    }
}

fn agente() -> &'static ureq::Agent {
    static AGENTE: OnceLock<ureq::Agent> = OnceLock::new();
    AGENTE.get_or_init(|| {
        let mut raices = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        if let Ok(propios) = rustls_native_certs::load_native_certs() {
            raices.add_parsable_certificates(propios);
        }
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("versiones de TLS")
            .with_root_certificates(raices)
            .with_no_client_auth();
        // Sin proxy: los flujos vienen de la red de casa o del CDN del
        // servicio. Sin límite total (una pista en alta resolución puede
        // tardar), pero sí entre lecturas.
        ureq::AgentBuilder::new()
            .tls_config(Arc::new(tls))
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(30))
            .user_agent(concat!("ReproductorHiFi/", env!("CARGO_PKG_VERSION"), " UPnP/1.0 DLNADOC/1.50"))
            .build()
    })
}

/// Extensión del archivo temporal (para que Symphonia sepa qué es) según
/// el tipo MIME o la URL.
pub fn extension_para(mime: Option<&str>, url: &str) -> &'static str {
    let mime = mime.unwrap_or("").to_ascii_lowercase();
    let m = mime.split(';').next().unwrap_or("").trim();
    match m {
        "audio/flac" | "audio/x-flac" => return "flac",
        "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/vnd.wave" => return "wav",
        "audio/aiff" | "audio/x-aiff" => return "aiff",
        "audio/mpeg" | "audio/mp3" | "audio/x-mpeg" => return "mp3",
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" | "audio/aac" | "audio/x-aac" | "audio/vnd.dlna.adts" => {
            return if m.contains("aac") || m.contains("adts") { "aac" } else { "m4a" };
        }
        "audio/ogg" | "audio/x-ogg" | "application/ogg" | "audio/vorbis" => return "ogg",
        _ => {}
    }
    let camino = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    const CONOCIDAS: [(&str, &str); 11] = [
        ("flac", "flac"), ("wav", "wav"), ("aiff", "aiff"), ("aif", "aiff"), ("mp3", "mp3"), ("m4a", "m4a"),
        ("mp4", "m4a"), ("alac", "m4a"), ("aac", "aac"), ("ogg", "ogg"), ("oga", "ogg"),
    ];
    for (ext, como) in CONOCIDAS {
        if camino.ends_with(&format!(".{ext}")) {
            return como;
        }
    }
    "flac"
}

/// Empieza a descargar `url` y devuelve la descarga (su `ruta` ya existe y
/// se puede abrir). `mime` es el tipo que anuncia quien la pide (DIDL-Lite);
/// solo se usa para la extensión.
pub fn descargar(url: &str, mime: Option<&str>) -> io::Result<Arc<Descarga>> {
    let n = CONTADOR.fetch_add(1, Ordering::Relaxed);
    let dir = registro().lock().map(|r| r.dir.clone()).unwrap_or_else(|_| std::env::temp_dir());
    std::fs::create_dir_all(&dir)?;
    let ruta = dir.join(format!("pista-{n:05}.{}", extension_para(mime, url)));
    let archivo = File::create(&ruta)?;
    let d = Arc::new(Descarga {
        url: url.to_string(),
        ruta,
        progreso: Mutex::new(Progreso::default()),
        cambio: Condvar::new(),
        cancelada: AtomicBool::new(false),
    });
    if let Ok(mut r) = registro().lock() {
        r.descargas.push(d.clone());
    }
    let hilo = d.clone();
    std::thread::Builder::new()
        .name("descarga-upnp".into())
        .spawn(move || bajar(hilo, archivo))?;
    Ok(d)
}

fn bajar(d: Arc<Descarga>, mut archivo: File) {
    let mut escritos = 0u64;
    let mut intentos = 0u32;
    let mut buf = vec![0u8; TROZO];
    loop {
        if d.cancelada.load(Ordering::Relaxed) {
            return;
        }
        let mut peticion = agente().get(&d.url).set("Icy-MetaData", "0");
        if escritos > 0 {
            peticion = peticion.set("Range", &format!("bytes={escritos}-"));
        }
        let respuesta = match peticion.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(c, _)) => {
                d.actualizar(|p| p.error = Some(format!("El servidor respondió con el código {c}")));
                return;
            }
            Err(e) => {
                intentos += 1;
                if intentos > REINTENTOS {
                    d.actualizar(|p| p.error = Some(format!("No se pudo descargar: {e}")));
                    return;
                }
                std::thread::sleep(Duration::from_millis(500 * intentos as u64));
                continue;
            }
        };
        if escritos > 0 && respuesta.status() != 206 {
            // El servidor no sabe reanudar: no se puede seguir sin repetir.
            d.actualizar(|p| p.error = Some("La conexión se cortó y el servidor no permite reanudar".into()));
            return;
        }
        if escritos == 0 {
            let total = respuesta.header("Content-Length").and_then(|v| v.trim().parse::<u64>().ok());
            let tipo = respuesta.header("Content-Type").map(str::to_string);
            d.actualizar(|p| {
                p.total = total;
                p.tipo = tipo;
            });
        }
        let mut lector = respuesta.into_reader();
        let fallo = loop {
            if d.cancelada.load(Ordering::Relaxed) {
                return;
            }
            match lector.read(&mut buf) {
                Ok(0) => break None,
                Ok(n) => {
                    if let Err(e) = archivo.write_all(&buf[..n]) {
                        d.actualizar(|p| p.error = Some(format!("No se pudo escribir el temporal: {e}")));
                        return;
                    }
                    escritos += n as u64;
                    intentos = 0;
                    d.actualizar(|p| p.bytes = escritos);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => break Some(e),
            }
        };
        let total = d.progreso().total;
        let completa = match total {
            Some(t) => escritos >= t,
            None => fallo.is_none(),
        };
        if completa {
            let _ = archivo.flush();
            d.actualizar(|p| p.terminada = true);
            return;
        }
        intentos += 1;
        if intentos > REINTENTOS || total.is_none() {
            let motivo = fallo.map(|e| e.to_string()).unwrap_or_else(|| "la conexión se cerró antes de tiempo".into());
            d.actualizar(|p| p.error = Some(format!("Descarga incompleta: {motivo}")));
            return;
        }
        std::thread::sleep(Duration::from_millis(300 * intentos as u64));
    }
}

/// Descarga entera una URL pequeña (la portada de una pista). Devuelve los
/// bytes y el tipo MIME.
pub fn bajar_pequeno(url: &str, max: u64) -> Result<(Vec<u8>, String), String> {
    let r = agente().get(url).timeout(Duration::from_secs(15)).call().map_err(|e| e.to_string())?;
    let tipo = r.header("Content-Type").unwrap_or("image/jpeg").split(';').next().unwrap_or("").trim().to_string();
    let mut v = Vec::new();
    r.into_reader().take(max + 1).read_to_end(&mut v).map_err(|e| e.to_string())?;
    if v.len() as u64 > max {
        return Err("demasiado grande".into());
    }
    Ok((v, tipo))
}

/// La descarga de esta ruta, si es un temporal de una descarga activa.
pub fn buscar(ruta: &Path) -> Option<Arc<Descarga>> {
    let r = registro().lock().ok()?;
    r.descargas.iter().find(|d| d.ruta == ruta).cloned()
}

/// Cancela y borra todas las descargas menos las de `rutas`.
pub fn conservar(rutas: &[PathBuf]) {
    let fuera: Vec<Arc<Descarga>> = {
        let Ok(mut r) = registro().lock() else { return };
        let (dentro, fuera) = r.descargas.drain(..).partition(|d| rutas.contains(&d.ruta));
        r.descargas = dentro;
        fuera
    };
    for d in fuera {
        d.cancelar();
        // En Windows, si alguien aún lo tiene abierto, se borra al cerrarlo.
        let _ = std::fs::remove_file(&d.ruta);
    }
}

/// Borra todos los temporales (al apagar el renderer o salir).
pub fn limpiar() {
    conservar(&[]);
    if let Ok(r) = registro().lock() {
        let _ = std::fs::remove_dir_all(&r.dir);
    }
}

/// Abre una pista para el decodificador: un archivo normal, o el temporal
/// de una descarga en curso con un lector que espera a los bytes que faltan.
pub fn abrir(ruta: &Path) -> io::Result<Box<dyn MediaSource>> {
    let archivo = File::open(ruta)?;
    match buscar(ruta) {
        Some(d) if !d.progreso().terminada => Ok(Box::new(LectorFlujo { archivo, descarga: d, pos: 0 })),
        _ => Ok(Box::new(archivo)),
    }
}

/// ¿Es el temporal de una descarga que aún no ha terminado?
pub fn en_curso(ruta: &Path) -> bool {
    buscar(ruta).is_some_and(|d| {
        let p = d.progreso();
        !p.terminada && p.error.is_none()
    })
}

/// Espera a que termine la descarga de esta ruta (si lo es), como mucho
/// `espera`. Para formatos que necesitan el archivo entero al abrirlos
/// (MP4 con el índice al final).
pub fn esperar_completa(ruta: &Path, espera: Duration) {
    if let Some(d) = buscar(ruta) {
        d.esperar(u64::MAX, espera);
    }
}

struct LectorFlujo {
    archivo: File,
    descarga: Arc<Descarga>,
    pos: u64,
}

impl Read for LectorFlujo {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let p = self.descarga.esperar(self.pos + 1, ESPERA_MAXIMA);
        if self.pos >= p.bytes {
            if p.terminada || p.total.is_some_and(|t| self.pos >= t) {
                return Ok(0);
            }
            if let Some(e) = p.error {
                return Err(io::Error::other(e));
            }
            if self.descarga.cancelada.load(Ordering::Relaxed) {
                return Err(io::Error::other("descarga cancelada"));
            }
            return Err(io::Error::new(io::ErrorKind::TimedOut, "el flujo dejó de llegar"));
        }
        let max = ((p.bytes - self.pos) as usize).min(buf.len());
        self.archivo.seek(SeekFrom::Start(self.pos))?;
        let n = self.archivo.read(&mut buf[..max])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for LectorFlujo {
    fn seek(&mut self, desde: SeekFrom) -> io::Result<u64> {
        let nueva = match desde {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
            SeekFrom::End(d) => {
                let p = self.descarga.progreso();
                let total = match p.total {
                    Some(t) => t,
                    None => {
                        // Sin tamaño conocido, el final es el de la descarga
                        // entera.
                        let p = self.descarga.esperar(u64::MAX, ESPERA_MAXIMA);
                        if !p.terminada {
                            return Err(io::Error::new(io::ErrorKind::Unsupported, "flujo sin tamaño conocido"));
                        }
                        p.bytes
                    }
                };
                total as i128 + d as i128
            }
        };
        if nueva < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "posición negativa"));
        }
        self.pos = nueva as u64;
        Ok(self.pos)
    }
}

impl MediaSource for LectorFlujo {
    fn is_seekable(&self) -> bool {
        let p = self.descarga.progreso();
        p.total.is_some() || p.terminada
    }

    fn byte_len(&self) -> Option<u64> {
        let p = self.descarga.progreso();
        p.total.or(if p.terminada { Some(p.bytes) } else { None })
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn extensiones() {
        assert_eq!(extension_para(Some("audio/flac"), "http://x/y"), "flac");
        assert_eq!(extension_para(Some("audio/x-flac;q=1"), "http://x/y"), "flac");
        assert_eq!(extension_para(None, "http://x/a.MP3?t=1"), "mp3");
        assert_eq!(extension_para(Some("audio/mp4"), "http://x/y"), "m4a");
        assert_eq!(extension_para(None, "http://x/stream"), "flac");
    }
}
