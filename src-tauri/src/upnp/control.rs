//! Estado del renderer y acciones de sus servicios: UPnP AV (AVTransport,
//! RenderingControl, ConnectionManager) y OpenHome (Product, Playlist,
//! Time, Info, Volume).
//!
//! El renderer no tiene motor propio: manda las pistas (los temporales de
//! `audio/flujo.rs`) al motor de la aplicación, con la siguiente ya en su
//! cola para el paso gapless, y sigue lo que suena leyendo su estado. Si el
//! usuario pone otra cosa desde la propia aplicación, el renderer pasa a
//! «parado» sin tocar nada.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use base64::Engine as _;

use super::xml::{self, escribir_tiempo, escapar, leer_tiempo, Accion, Didl};
use crate::audio::decodificador::Decodificador;
use crate::audio::flujo::{self, Descarga};
use crate::audio::formato::TipoFuente;
use crate::audio::motor::{Comando, Estado, Manejador, Reproduccion};
use crate::audio::volumen::{Cambio, Volumen};

/// Lo que el renderer necesita de la aplicación además del motor.
pub trait Entorno: Send + Sync {
    /// Volumen por hardware de la salida elegida.
    fn volumen(&self) -> Volumen;
    fn cambiar_volumen(&self, cambio: Cambio) -> Result<Volumen, String>;
}

/// Formatos que se aceptan (los que decodifica el motor).
pub const PROTOCOLOS: &[&str] = &[
    "http-get:*:audio/flac:*",
    "http-get:*:audio/x-flac:*",
    "http-get:*:audio/wav:*",
    "http-get:*:audio/x-wav:*",
    "http-get:*:audio/wave:*",
    "http-get:*:audio/aiff:*",
    "http-get:*:audio/x-aiff:*",
    "http-get:*:audio/mpeg:*",
    "http-get:*:audio/mp4:*",
    "http-get:*:audio/x-m4a:*",
    "http-get:*:audio/aac:*",
    "http-get:*:audio/ogg:*",
    "http-get:*:application/ogg:*",
];

pub fn protocolos() -> String {
    PROTOCOLOS.join(",")
}

/// Pistas como máximo en la lista de OpenHome.
const PISTAS_MAX: usize = 1000;
/// Antes de empezar una pista se espera a tener esto descargado (o la
/// pista entera, si es más corta), como mucho `ESPERA_BUFER`.
const BUFER: u64 = 2 << 20;
const ESPERA_BUFER: Duration = Duration::from_secs(8);
/// La pista siguiente se pasa al motor cuando tiene su cabecera.
const CABECERA: u64 = 128 << 10;
/// Tiempo que se da al motor para empezar una pista (abre el archivo y
/// quizá mide el pico real para el preamp automático).
const ESPERA_MOTOR: Duration = Duration::from_secs(20);
/// Una subida de volumen desde el punto de control no pasa de esto por
/// orden (como el aviso de la interfaz para saltos ≥ 6 dB).
const SUBIDA_MAX_DB: f64 = 6.0;

pub type Fallo = (u16, &'static str);

#[derive(Clone)]
struct Pista {
    n: u64,
    uri: String,
    meta: String,
    didl: Didl,
    descarga: Option<Arc<Descarga>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fuente {
    /// Lista de OpenHome (`SourceIndex` 0).
    Lista,
    /// UPnP AV (`SourceIndex` 1).
    Av,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Deseado {
    Parado,
    Sonando,
    Pausado,
}

/// Formato de la pista que suena, leído de su cabecera.
#[derive(Clone, Default)]
struct Detalles {
    n: u64,
    frecuencia: u32,
    bits: u32,
    codec: String,
    sin_perdida: bool,
}

/// Lo que se muestra en la interfaz de la aplicación.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Resumen {
    /// El renderer tiene una pista elegida y está sonando, en pausa o cargando.
    pub controlando: bool,
    pub cargando: bool,
    pub estado: String,
    /// Temporal de lo que suena (coincide con `Estado::ruta` del motor).
    pub ruta: Option<String>,
    pub titulo: Option<String>,
    pub artista: Option<String>,
    pub album: Option<String>,
    pub portada: Option<String>,
    pub uri: Option<String>,
    /// Desde dónde se controla (IP del último punto de control).
    pub cliente: Option<String>,
    /// UPnP AV o la lista de OpenHome.
    pub modo: String,
    pub pistas_lista: usize,
    pub descargado: Option<u64>,
    pub total: Option<u64>,
    pub error: Option<String>,
}

pub struct Nucleo {
    pub nombre: String,
    yo: Weak<Mutex<Nucleo>>,
    motor: Manejador,
    entorno: Arc<dyn Entorno>,
    serie: u64,
    fuente: Fuente,
    av: Option<Pista>,
    av_sig: Option<Pista>,
    lista: Vec<(u32, Pista)>,
    prox_id: u32,
    oh_id: u32,
    repetir: bool,
    aleatorio: bool,
    token: u32,
    jugadas: HashSet<u32>,
    /// Siguiente elegida al azar para la pista `.0` (para que no cambie
    /// entre que se pasa al motor y que suena).
    azar_de: Option<(u64, Option<u64>)>,
    deseado: Deseado,
    /// La pista elegida (la que suena o va a sonar).
    actual: Option<u64>,
    /// Se está llenando el búfer antes de pasarla al motor.
    cargando: bool,
    generacion: u64,
    gen_siguiente: u64,
    /// Temporales que se han pasado al motor → pista.
    rutas: HashMap<PathBuf, u64>,
    /// Siguiente que ya tiene el motor en cola.
    siguiente_en_motor: Option<u64>,
    /// Se mandó una pista al motor y aún no ha empezado.
    esperando: Option<(PathBuf, Instant)>,
    busqueda: Option<f64>,
    ultima_pos: f64,
    ultima_dur: Option<f64>,
    pub error: Option<String>,
    pistas_sonadas: u32,
    pub cliente: Option<String>,
    detalles: Option<Detalles>,
    volumen: Option<(Instant, Volumen)>,
    estado_motor: Estado,
    /// Últimas descargas, por si la misma URL vuelve a llegar.
    recientes: VecDeque<Arc<Descarga>>,
}

/// Descargas recientes que se conservan además de las que están en uso.
const RECIENTES: usize = 3;

impl Nucleo {
    pub fn nuevo(nombre: String, motor: Manejador, entorno: Arc<dyn Entorno>) -> Arc<Mutex<Nucleo>> {
        Arc::new_cyclic(|yo| {
            Mutex::new(Nucleo {
                nombre,
                yo: yo.clone(),
                motor,
                entorno,
                serie: 0,
                fuente: Fuente::Av,
                av: None,
                av_sig: None,
                lista: Vec::new(),
                prox_id: 1,
                oh_id: 0,
                repetir: false,
                aleatorio: false,
                token: 0,
                jugadas: HashSet::new(),
                azar_de: None,
                deseado: Deseado::Parado,
                actual: None,
                cargando: false,
                generacion: 0,
                gen_siguiente: 0,
                rutas: HashMap::new(),
                siguiente_en_motor: None,
                esperando: None,
                busqueda: None,
                ultima_pos: 0.0,
                ultima_dur: None,
                error: None,
                pistas_sonadas: 0,
                cliente: None,
                detalles: None,
                volumen: None,
                estado_motor: Estado::default(),
                recientes: VecDeque::new(),
            })
        })
    }

    // -----------------------------------------------------------------
    // Pistas

    fn nueva_pista(&mut self, uri: &str, meta: &str) -> Pista {
        self.serie += 1;
        Pista { n: self.serie, uri: uri.trim().to_string(), meta: meta.to_string(), didl: xml::leer_didl(meta), descarga: None }
    }

    fn pista(&self, n: u64) -> Option<&Pista> {
        self.av
            .iter()
            .chain(self.av_sig.iter())
            .chain(self.lista.iter().map(|(_, p)| p))
            .find(|p| p.n == n)
    }

    fn pista_mut(&mut self, n: u64) -> Option<&mut Pista> {
        if self.av.as_ref().is_some_and(|p| p.n == n) {
            return self.av.as_mut();
        }
        if self.av_sig.as_ref().is_some_and(|p| p.n == n) {
            return self.av_sig.as_mut();
        }
        self.lista.iter_mut().map(|(_, p)| p).find(|p| p.n == n)
    }

    fn id_de(&self, n: u64) -> Option<u32> {
        self.lista.iter().find(|(_, p)| p.n == n).map(|(i, _)| *i)
    }

    fn n_de_id(&self, id: u32) -> Option<u64> {
        self.lista.iter().find(|(i, _)| *i == id).map(|(_, p)| p.n)
    }

    /// Pista elegida de la fuente activa (aunque no suene).
    fn elegida(&self) -> Option<&Pista> {
        if let Some(p) = self.actual.and_then(|n| self.pista(n)) {
            return Some(p);
        }
        match self.fuente {
            Fuente::Av => self.av.as_ref(),
            Fuente::Lista => self.n_de_id(self.oh_id).and_then(|n| self.pista(n)),
        }
    }

    /// Descarga (o la que ya había) de la pista `n`. Si la misma URL se
    /// bajó hace poco para otra pista que ya no está (el punto de control
    /// vuelve a mandar la misma), se reutiliza.
    fn asegurar_descarga(&mut self, n: u64) -> Result<Arc<Descarga>, String> {
        let p = self.pista(n).ok_or("La pista ya no está")?;
        if let Some(d) = &p.descarga {
            let pr = d.progreso();
            if pr.error.is_none() && d.ruta.exists() {
                return Ok(d.clone());
            }
        }
        let uri = p.uri.clone();
        if !(uri.starts_with("http://") || uri.starts_with("https://")) {
            return Err(format!("Solo se pueden reproducir direcciones http(s): {uri}"));
        }
        let mime = p.didl.mime().map(str::to_string);
        let reciente = self.recientes.iter().find(|d| d.url == uri && d.progreso().error.is_none() && d.ruta.exists()).cloned();
        let d = match reciente {
            Some(d) if !self.todas().any(|q| q.n != n && q.descarga.as_ref().is_some_and(|x| x.ruta == d.ruta)) => d,
            _ => {
                let d = flujo::descargar(&uri, mime.as_deref()).map_err(|e| format!("No se pudo crear el temporal: {e}"))?;
                self.recientes.push_front(d.clone());
                self.recientes.truncate(RECIENTES);
                d
            }
        };
        if let Some(p) = self.pista_mut(n) {
            p.descarga = Some(d.clone());
        }
        Ok(d)
    }

    fn todas(&self) -> impl Iterator<Item = &Pista> {
        self.av.iter().chain(self.av_sig.iter()).chain(self.lista.iter().map(|(_, p)| p))
    }

    /// Borra los temporales que ya no hacen falta (los de la pista que
    /// suena, la elegida y la siguiente se quedan).
    fn limpiar_descargas(&mut self) {
        let mut quedan: Vec<u64> = Vec::new();
        quedan.extend(self.actual);
        quedan.extend(self.sonando_en_motor());
        if let Some(a) = self.actual {
            quedan.extend(self.siguiente_de(a));
        }
        quedan.extend(self.siguiente_en_motor);
        quedan.extend(self.av.as_ref().map(|p| p.n));
        quedan.extend(self.av_sig.as_ref().map(|p| p.n));
        let mut rutas: Vec<PathBuf> =
            quedan.iter().filter_map(|n| self.pista(*n)).filter_map(|p| p.descarga.as_ref().map(|d| d.ruta.clone())).collect();
        rutas.extend(self.recientes.iter().map(|d| d.ruta.clone()));
        flujo::conservar(&rutas);
        self.rutas.retain(|r, _| rutas.contains(r));
        // Las pistas que se quedaron sin temporal lo vuelven a pedir si suenan.
        let quitar: Vec<u64> = self
            .av
            .iter()
            .chain(self.av_sig.iter())
            .chain(self.lista.iter().map(|(_, p)| p))
            .filter(|p| p.descarga.as_ref().is_some_and(|d| !rutas.contains(&d.ruta)))
            .map(|p| p.n)
            .collect();
        for n in quitar {
            if let Some(p) = self.pista_mut(n) {
                p.descarga = None;
            }
        }
    }

    // -----------------------------------------------------------------
    // Orden de reproducción

    fn azar(max: usize) -> usize {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        (h.finish() % max.max(1) as u64) as usize
    }

    /// Pista que va detrás de `n` según la fuente.
    fn siguiente_de(&mut self, n: u64) -> Option<u64> {
        if self.av.as_ref().is_some_and(|p| p.n == n) {
            return self.av_sig.as_ref().map(|p| p.n);
        }
        let i = self.lista.iter().position(|(_, p)| p.n == n)?;
        if self.aleatorio {
            if let Some((de, sig)) = self.azar_de {
                if de == n && sig.is_none_or(|s| self.pista(s).is_some()) {
                    return sig;
                }
            }
            let id = self.lista[i].0;
            let mut libres: Vec<u32> =
                self.lista.iter().map(|(x, _)| *x).filter(|x| *x != id && !self.jugadas.contains(x)).collect();
            if libres.is_empty() && self.repetir {
                libres = self.lista.iter().map(|(x, _)| *x).filter(|x| *x != id).collect();
            }
            let sig = (!libres.is_empty()).then(|| libres[Self::azar(libres.len())]).and_then(|x| self.n_de_id(x));
            self.azar_de = Some((n, sig));
            return sig;
        }
        if i + 1 < self.lista.len() {
            Some(self.lista[i + 1].1.n)
        } else if self.repetir {
            self.lista.first().map(|(_, p)| p.n)
        } else {
            None
        }
    }

    fn anterior_de(&self, n: u64) -> Option<u64> {
        let i = self.lista.iter().position(|(_, p)| p.n == n)?;
        if i > 0 {
            Some(self.lista[i - 1].1.n)
        } else if self.repetir {
            self.lista.last().map(|(_, p)| p.n)
        } else {
            None
        }
    }

    // -----------------------------------------------------------------
    // Motor

    fn sonando_en_motor(&self) -> Option<u64> {
        let e = &self.estado_motor;
        if e.reproduccion == Reproduccion::Detenido {
            return None;
        }
        e.ruta.as_ref().and_then(|r| self.rutas.get(Path::new(r))).copied()
    }

    /// El motor está con una pista del renderer (sonando o en pausa).
    fn motor_nuestro(&self) -> bool {
        self.sonando_en_motor().is_some()
    }

    /// Pasa a ser la elegida la pista `n` (y la anterior siguiente de AV
    /// pasa a ser la actual).
    fn hacer_actual(&mut self, n: u64) {
        if self.av_sig.as_ref().is_some_and(|p| p.n == n) {
            self.av = self.av_sig.take();
            self.fuente = Fuente::Av;
        }
        if let Some(id) = self.id_de(n) {
            self.oh_id = id;
            self.jugadas.insert(id);
        }
        if self.actual != Some(n) {
            self.pistas_sonadas = self.pistas_sonadas.wrapping_add(1);
            self.detalles = None;
        }
        self.actual = Some(n);
        self.ultima_pos = 0.0;
        self.ultima_dur = self.pista(n).and_then(|p| p.didl.duracion);
    }

    /// Empieza la pista `n` en `pos` segundos: descarga, espera al búfer y
    /// se la pasa al motor con la siguiente detrás.
    fn iniciar(&mut self, n: u64, pos: f64) {
        self.generacion += 1;
        self.gen_siguiente += 1;
        let g = self.generacion;
        self.hacer_actual(n);
        self.error = None;
        let d = match self.asegurar_descarga(n) {
            Ok(d) => d,
            Err(e) => {
                self.error = Some(e);
                self.deseado = Deseado::Parado;
                self.cargando = false;
                return;
            }
        };
        if self.deseado == Deseado::Parado {
            self.deseado = Deseado::Sonando;
        }
        self.cargando = true;
        self.esperando = None;
        self.busqueda = (pos > 0.0).then_some(pos);
        // Lo que suene del renderer se para (sin soltar el DAC) mientras se
        // llena el búfer de la nueva.
        if self.motor_nuestro() && self.estado_motor.reproduccion == Reproduccion::Reproduciendo {
            self.motor.enviar(Comando::Pausar);
        }
        // La siguiente empieza a bajar ya.
        if let Some(s) = self.siguiente_de(n) {
            let _ = self.asegurar_descarga(s);
        }
        self.limpiar_descargas();
        let yo = self.yo.clone();
        let _ = std::thread::Builder::new().name("upnp-bufer".into()).spawn(move || {
            let p = d.esperar(1, ESPERA_BUFER);
            let umbral = p.total.map_or(BUFER, |t| t.min(BUFER));
            let p = d.esperar(umbral, ESPERA_BUFER);
            let Some(nucleo) = yo.upgrade() else { return };
            let Ok(mut nu) = nucleo.lock() else { return };
            if nu.generacion != g {
                return;
            }
            nu.cargando = false;
            if p.bytes == 0 {
                nu.error = Some(p.error.unwrap_or_else(|| "El servidor no envió nada".into()));
                nu.deseado = Deseado::Parado;
                return;
            }
            nu.pasar_al_motor(n, d.ruta.clone());
        });
    }

    fn pasar_al_motor(&mut self, n: u64, ruta: PathBuf) {
        let mut cola = vec![ruta.clone()];
        self.rutas.insert(ruta.clone(), n);
        self.siguiente_en_motor = None;
        if let Some(s) = self.siguiente_de(n) {
            if let Some(d) = self.pista(s).and_then(|p| p.descarga.clone()) {
                let pr = d.progreso();
                if pr.terminada || pr.bytes >= CABECERA {
                    cola.push(d.ruta.clone());
                    self.rutas.insert(d.ruta.clone(), s);
                    self.siguiente_en_motor = Some(s);
                }
            }
        }
        self.motor.enviar(Comando::Reproducir { cola, indice: 0 });
        if let Some(pos) = self.busqueda.take() {
            self.motor.enviar(Comando::Buscar(pos));
        }
        if self.deseado == Deseado::Pausado {
            self.motor.enviar(Comando::Pausar);
        }
        self.esperando = Some((ruta, Instant::now()));
        if self.siguiente_en_motor.is_none() {
            self.programar_siguiente();
        }
    }

    /// Pone en la cola del motor la pista que va detrás de la que suena (o
    /// la quita si ya no hay ninguna), en cuanto tenga su cabecera.
    fn programar_siguiente(&mut self) {
        self.gen_siguiente += 1;
        let g = self.gen_siguiente;
        let Some(actual) = self.actual else { return };
        let sig = self.siguiente_de(actual);
        if sig == self.siguiente_en_motor {
            return;
        }
        let Some(s) = sig else {
            self.siguiente_en_motor = None;
            if self.motor_nuestro() || self.esperando.is_some() {
                self.motor.enviar(Comando::CambiarSiguientes(Vec::new()));
            }
            return;
        };
        let d = match self.asegurar_descarga(s) {
            Ok(d) => d,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        self.limpiar_descargas();
        let yo = self.yo.clone();
        let _ = std::thread::Builder::new().name("upnp-siguiente".into()).spawn(move || {
            let p = d.esperar(CABECERA, Duration::from_secs(60));
            let Some(nucleo) = yo.upgrade() else { return };
            let Ok(mut nu) = nucleo.lock() else { return };
            if nu.gen_siguiente != g || nu.actual != Some(actual) || p.bytes == 0 {
                return;
            }
            if nu.motor_nuestro() || nu.esperando.is_some() {
                nu.rutas.insert(d.ruta.clone(), s);
                nu.siguiente_en_motor = Some(s);
                nu.motor.enviar(Comando::CambiarSiguientes(vec![d.ruta.clone()]));
            }
        });
    }

    fn parar(&mut self) {
        self.generacion += 1;
        self.gen_siguiente += 1;
        self.cargando = false;
        self.esperando = None;
        self.busqueda = None;
        if self.motor_nuestro() {
            self.motor.enviar(Comando::Detener);
        }
        self.deseado = Deseado::Parado;
        self.siguiente_en_motor = None;
    }

    fn reproducir(&mut self) -> Result<(), Fallo> {
        if self.cargando {
            self.deseado = Deseado::Sonando;
            return Ok(());
        }
        if self.motor_nuestro() {
            if self.estado_motor.reproduccion == Reproduccion::Pausado {
                self.motor.enviar(Comando::Continuar);
            }
            self.deseado = Deseado::Sonando;
            return Ok(());
        }
        let n = match self.fuente {
            Fuente::Av => self.av.as_ref().map(|p| p.n),
            Fuente::Lista => self.n_de_id(self.oh_id).or_else(|| self.lista.first().map(|(_, p)| p.n)),
        };
        let Some(n) = n else { return Err((701, "No hay nada que reproducir")) };
        self.deseado = Deseado::Sonando;
        self.iniciar(n, 0.0);
        Ok(())
    }

    fn pausar(&mut self) {
        if self.deseado == Deseado::Parado {
            return;
        }
        if self.motor_nuestro() && self.estado_motor.reproduccion == Reproduccion::Reproduciendo {
            self.motor.enviar(Comando::Pausar);
        }
        self.deseado = Deseado::Pausado;
    }

    fn buscar(&mut self, s: f64) {
        let s = s.max(0.0);
        if self.cargando || self.esperando.is_some() {
            self.busqueda = Some(s);
        } else if self.motor_nuestro() {
            self.motor.enviar(Comando::Buscar(s));
            self.ultima_pos = s;
        }
    }

    /// Lee el estado del motor y sigue lo que ha pasado: cambio de pista
    /// (gapless), fin de la cola, pausa desde la aplicación, o que la
    /// aplicación se puso a reproducir otra cosa.
    pub fn vigilar(&mut self) {
        let e = self.motor.estado();
        self.estado_motor = e.clone();
        if self.cargando {
            return;
        }
        let nuestro = e.ruta.as_ref().and_then(|r| self.rutas.get(Path::new(r))).copied();
        if let Some((ruta, t)) = &self.esperando {
            let empezo = e.reproduccion != Reproduccion::Detenido && e.ruta.as_deref().map(Path::new) == Some(ruta.as_path());
            if empezo {
                self.esperando = None;
            } else if t.elapsed() > ESPERA_MOTOR || (e.reproduccion == Reproduccion::Detenido && e.error.is_some() && t.elapsed() > Duration::from_secs(1)) {
                self.esperando = None;
                self.error = Some(e.error.clone().unwrap_or_else(|| "El motor no pudo empezar la pista".into()));
                self.deseado = Deseado::Parado;
                return;
            } else {
                return;
            }
        }
        if self.deseado == Deseado::Parado {
            return;
        }
        if e.reproduccion == Reproduccion::Detenido {
            // Terminó la cola del motor, o se paró desde la aplicación.
            let natural = self.ultima_dur.is_none_or(|d| self.ultima_pos >= d - 5.0) || e.error.is_some();
            if let Some(err) = &e.error {
                self.error = Some(err.clone());
            }
            let sig = self.actual.and_then(|a| self.siguiente_de(a));
            match sig {
                Some(s) if natural => self.iniciar(s, 0.0),
                _ => {
                    self.deseado = Deseado::Parado;
                    self.siguiente_en_motor = None;
                    if self.fuente == Fuente::Lista && natural && sig.is_none() && !self.repetir {
                        // Fin de la lista: se queda en la primera, como un
                        // reproductor normal.
                        self.jugadas.clear();
                    }
                }
            }
            return;
        }
        match nuestro {
            Some(n) => {
                if Some(n) != self.actual || self.siguiente_en_motor == Some(n) {
                    // Paso gapless a la siguiente.
                    self.siguiente_en_motor = None;
                    self.hacer_actual(n);
                    self.programar_siguiente();
                    self.limpiar_descargas();
                }
                self.ultima_pos = e.posicion;
                if let Some(d) = e.duracion.filter(|d| *d > 0.0) {
                    self.ultima_dur = Some(d);
                }
                self.deseado = if e.reproduccion == Reproduccion::Pausado { Deseado::Pausado } else { Deseado::Sonando };
                if self.detalles.as_ref().is_none_or(|d| d.n != n) {
                    self.detalles = self.leer_detalles(n);
                }
            }
            None => {
                // La aplicación está reproduciendo otra cosa.
                self.deseado = Deseado::Parado;
                self.siguiente_en_motor = None;
            }
        }
    }

    fn leer_detalles(&self, n: u64) -> Option<Detalles> {
        let ruta = self.pista(n)?.descarga.as_ref()?.ruta.clone();
        let d = Decodificador::abrir(&ruta).ok()?;
        let o = d.origen();
        let (bits, sin_perdida) = match o.tipo {
            TipoFuente::Entera { bits } => (bits, true),
            TipoFuente::Flotante { con_perdida } => (if con_perdida { 0 } else { 32 }, !con_perdida),
        };
        Some(Detalles { n, frecuencia: o.frecuencia, bits, codec: o.codec.clone(), sin_perdida })
    }

    // -----------------------------------------------------------------
    // Estado que ven los puntos de control

    fn pos_dur(&self) -> (f64, f64) {
        let dur = self.ultima_dur.or_else(|| self.elegida().and_then(|p| p.didl.duracion)).unwrap_or(0.0);
        let pos = if self.motor_nuestro() { self.estado_motor.posicion } else { 0.0 };
        (pos, dur)
    }

    fn estado_av(&self) -> &'static str {
        if self.elegida().is_none() && self.av.is_none() {
            return "NO_MEDIA_PRESENT";
        }
        if self.cargando || self.esperando.is_some() {
            return "TRANSITIONING";
        }
        match self.deseado {
            Deseado::Parado => "STOPPED",
            Deseado::Sonando => "PLAYING",
            Deseado::Pausado => "PAUSED_PLAYBACK",
        }
    }

    fn estado_oh(&self) -> &'static str {
        if self.fuente != Fuente::Lista {
            return "Stopped";
        }
        if self.cargando || self.esperando.is_some() {
            return "Buffering";
        }
        match self.deseado {
            Deseado::Parado => "Stopped",
            Deseado::Sonando => "Playing",
            Deseado::Pausado => "Paused",
        }
    }

    fn acciones_av(&self) -> String {
        let mut a = vec!["Play", "Stop"];
        if self.deseado == Deseado::Sonando {
            a.push("Pause");
        }
        if self.motor_nuestro() {
            a.push("Seek");
        }
        if self.av_sig.is_some() {
            a.push("Next");
        }
        a.push("Previous");
        a.join(",")
    }

    /// Variables de AVTransport que van en `LastChange`.
    pub fn variables_av(&self) -> Vec<(String, String)> {
        let p = self.elegida();
        let (_, dur) = self.pos_dur();
        let sig = if self.fuente == Fuente::Av { self.av_sig.as_ref() } else { None };
        vec![
            ("TransportState".into(), self.estado_av().into()),
            ("TransportStatus".into(), if self.error.is_some() { "ERROR_OCCURRED" } else { "OK" }.into()),
            ("PlaybackStorageMedium".into(), if p.is_some() { "NETWORK" } else { "NONE" }.into()),
            ("PossiblePlaybackStorageMedia".into(), "NETWORK".into()),
            ("CurrentPlayMode".into(), "NORMAL".into()),
            ("TransportPlaySpeed".into(), "1".into()),
            ("NumberOfTracks".into(), if p.is_some() { "1" } else { "0" }.into()),
            ("CurrentTrack".into(), if p.is_some() { "1" } else { "0" }.into()),
            ("CurrentTrackDuration".into(), escribir_tiempo(dur)),
            ("CurrentMediaDuration".into(), escribir_tiempo(dur)),
            ("CurrentTrackURI".into(), p.map(|p| p.uri.clone()).unwrap_or_default()),
            ("CurrentTrackMetaData".into(), p.map(|p| p.meta.clone()).unwrap_or_default()),
            ("AVTransportURI".into(), p.map(|p| p.uri.clone()).unwrap_or_default()),
            ("AVTransportURIMetaData".into(), p.map(|p| p.meta.clone()).unwrap_or_default()),
            ("NextAVTransportURI".into(), sig.map(|p| p.uri.clone()).unwrap_or_default()),
            ("NextAVTransportURIMetaData".into(), sig.map(|p| p.meta.clone()).unwrap_or_default()),
            ("CurrentTransportActions".into(), self.acciones_av()),
        ]
    }

    fn vol(&mut self, fresco: bool) -> Volumen {
        if let Some((t, v)) = &self.volumen {
            if !fresco && t.elapsed() < Duration::from_millis(900) {
                return v.clone();
            }
        }
        let v = self.entorno.volumen();
        self.volumen = Some((Instant::now(), v.clone()));
        v
    }

    pub fn variables_rc(&mut self) -> Vec<(String, String)> {
        let v = self.vol(false);
        vec![
            ("Volume".into(), porcentaje(&v).to_string()),
            ("Mute".into(), if v.silencio == Some(true) { "1" } else { "0" }.into()),
            ("VolumeDB".into(), volumen_db_256(&v).to_string()),
        ]
    }

    pub fn variables_cm(&self) -> Vec<(String, String)> {
        vec![
            ("SourceProtocolInfo".into(), String::new()),
            ("SinkProtocolInfo".into(), protocolos()),
            ("CurrentConnectionIDs".into(), "0".into()),
        ]
    }

    fn fuentes_xml() -> String {
        "<SourceList><Source><Name>Playlist</Name><Type>Playlist</Type><Visible>true</Visible></Source><Source><Name>UpnpAv</Name><Type>UpnpAv</Type><Visible>false</Visible></Source></SourceList>".into()
    }

    pub fn variables_producto(&self) -> Vec<(String, String)> {
        vec![
            ("ManufacturerName".into(), "Acracia".into()),
            ("ManufacturerInfo".into(), String::new()),
            ("ManufacturerUrl".into(), String::new()),
            ("ManufacturerImageUri".into(), String::new()),
            ("ModelName".into(), "Acracia".into()),
            ("ModelInfo".into(), "Renderer bit-perfect con PEQ".into()),
            ("ModelUrl".into(), String::new()),
            ("ModelImageUri".into(), String::new()),
            ("ProductRoom".into(), self.nombre.clone()),
            ("ProductName".into(), self.nombre.clone()),
            ("ProductInfo".into(), String::new()),
            ("ProductUrl".into(), String::new()),
            ("ProductImageUri".into(), String::new()),
            ("Standby".into(), "0".into()),
            ("SourceIndex".into(), if self.fuente == Fuente::Lista { "0" } else { "1" }.into()),
            ("SourceCount".into(), "2".into()),
            ("SourceXml".into(), Self::fuentes_xml()),
            ("Attributes".into(), "Info Time Volume".into()),
        ]
    }

    fn id_array(&self) -> String {
        let mut b = Vec::with_capacity(self.lista.len() * 4);
        for (id, _) in &self.lista {
            b.extend_from_slice(&id.to_be_bytes());
        }
        base64::engine::general_purpose::STANDARD.encode(b)
    }

    pub fn variables_lista(&self) -> Vec<(String, String)> {
        let id = if self.fuente == Fuente::Lista || self.actual.and_then(|n| self.id_de(n)).is_some() { self.oh_id } else { 0 };
        vec![
            ("TransportState".into(), self.estado_oh().into()),
            ("Repeat".into(), bool01(self.repetir)),
            ("Shuffle".into(), bool01(self.aleatorio)),
            ("Id".into(), id.to_string()),
            ("TracksMax".into(), PISTAS_MAX.to_string()),
            ("ProtocolInfo".into(), protocolos()),
            ("IdArray".into(), self.id_array()),
        ]
    }

    pub fn variables_tiempo(&self) -> Vec<(String, String)> {
        let (pos, dur) = self.pos_dur();
        vec![
            ("TrackCount".into(), self.pistas_sonadas.to_string()),
            ("Duration".into(), (dur.round() as u64).to_string()),
            ("Seconds".into(), (pos.floor().max(0.0) as u64).to_string()),
        ]
    }

    fn detalles_info(&self) -> (u64, u32, u32, u32, bool, String) {
        let (_, dur) = self.pos_dur();
        let d = self.detalles.clone().filter(|d| Some(d.n) == self.actual).unwrap_or_default();
        let p = self.elegida();
        let bits = if d.bits > 0 { d.bits } else { p.and_then(|p| p.didl.bits).unwrap_or(0) };
        let fs = if d.frecuencia > 0 { d.frecuencia } else { p.and_then(|p| p.didl.frecuencia).unwrap_or(0) };
        let tam = p.and_then(|p| p.descarga.as_ref()).and_then(|d| d.progreso().total);
        let tasa = match (tam, dur > 0.0) {
            (Some(t), true) => (t as f64 * 8.0 / dur) as u32,
            _ => 0,
        };
        (dur.round() as u64, tasa, bits, fs, d.sin_perdida, d.codec)
    }

    pub fn variables_info(&self) -> Vec<(String, String)> {
        let p = self.elegida();
        let (dur, tasa, bits, fs, sin_perdida, codec) = self.detalles_info();
        vec![
            ("TrackCount".into(), self.pistas_sonadas.to_string()),
            ("DetailsCount".into(), self.pistas_sonadas.to_string()),
            ("MetatextCount".into(), "0".into()),
            ("Uri".into(), p.map(|p| p.uri.clone()).unwrap_or_default()),
            ("Metadata".into(), p.map(|p| p.meta.clone()).unwrap_or_default()),
            ("Duration".into(), dur.to_string()),
            ("BitRate".into(), tasa.to_string()),
            ("BitDepth".into(), bits.to_string()),
            ("SampleRate".into(), fs.to_string()),
            ("Lossless".into(), bool01(sin_perdida)),
            ("CodecName".into(), codec),
            ("Metatext".into(), String::new()),
        ]
    }

    pub fn variables_volumen(&mut self) -> Vec<(String, String)> {
        let v = self.vol(false);
        vec![
            ("Volume".into(), porcentaje(&v).to_string()),
            ("Mute".into(), bool01(v.silencio == Some(true))),
            ("Balance".into(), "0".into()),
            ("Fade".into(), "0".into()),
            ("VolumeLimit".into(), "100".into()),
            ("VolumeMax".into(), "100".into()),
            ("VolumeUnity".into(), "100".into()),
            ("VolumeSteps".into(), "100".into()),
            ("VolumeMilliDbPerStep".into(), milidb_por_paso(&v).to_string()),
            ("BalanceMax".into(), "0".into()),
            ("FadeMax".into(), "0".into()),
        ]
    }

    /// Variables con evento de un servicio (para AVTransport y
    /// RenderingControl, las que van dentro de `LastChange`).
    pub fn variables(&mut self, servicio: &str) -> Vec<(String, String)> {
        match servicio {
            "AVTransport" => self.variables_av(),
            "RenderingControl" => self.variables_rc(),
            "ConnectionManager" => self.variables_cm(),
            "Product" => self.variables_producto(),
            "Playlist" => self.variables_lista(),
            "Time" => self.variables_tiempo(),
            "Info" => self.variables_info(),
            "Volume" => self.variables_volumen(),
            _ => Vec::new(),
        }
    }

    pub fn resumen(&self) -> Resumen {
        let p = self.elegida();
        let progreso = p.and_then(|p| p.descarga.as_ref()).map(|d| d.progreso());
        Resumen {
            controlando: self.deseado != Deseado::Parado || self.cargando,
            cargando: self.cargando || self.esperando.is_some(),
            estado: self.estado_av().into(),
            ruta: p.and_then(|p| p.descarga.as_ref()).map(|d| d.ruta.to_string_lossy().into_owned()),
            titulo: p.and_then(|p| p.didl.titulo.clone()),
            artista: p.and_then(|p| p.didl.artista.clone()),
            album: p.and_then(|p| p.didl.album.clone()),
            portada: p.and_then(|p| p.didl.portada.clone()),
            uri: p.map(|p| p.uri.clone()),
            cliente: self.cliente.clone(),
            modo: if self.fuente == Fuente::Lista { "OpenHome" } else { "UPnP AV" }.into(),
            pistas_lista: self.lista.len(),
            descargado: progreso.as_ref().map(|p| p.bytes),
            total: progreso.and_then(|p| p.total),
            error: self.error.clone(),
        }
    }

    /// Al apagar el renderer: si el motor está con una pista suya, se para.
    pub fn apagar(&mut self) {
        self.estado_motor = self.motor.estado();
        self.parar();
        self.av = None;
        self.av_sig = None;
        self.lista.clear();
        self.actual = None;
        self.recientes.clear();
        flujo::limpiar();
    }

    // -----------------------------------------------------------------
    // Acciones

    pub fn accion(&mut self, servicio: &str, a: &Accion) -> Result<Vec<(&'static str, String)>, Fallo> {
        // El estado del motor al día antes de contestar.
        self.estado_motor = self.motor.estado();
        match servicio {
            "AVTransport" => self.accion_av(a),
            "RenderingControl" => self.accion_rc(a),
            "ConnectionManager" => self.accion_cm(a),
            "Product" => self.accion_producto(a),
            "Playlist" => self.accion_lista(a),
            "Time" => {
                let v = self.variables_tiempo();
                match a.nombre.as_str() {
                    "Time" => Ok(salidas(&v, &["TrackCount", "Duration", "Seconds"])),
                    _ => Err((401, "Invalid Action")),
                }
            }
            "Info" => self.accion_info(a),
            "Volume" => self.accion_volumen(a),
            _ => Err((401, "Invalid Action")),
        }
    }

    fn accion_av(&mut self, a: &Accion) -> Result<Vec<(&'static str, String)>, Fallo> {
        if a.arg("InstanceID").is_some_and(|i| i.trim() != "0") {
            return Err((718, "Invalid InstanceID"));
        }
        let v = self.variables_av();
        let val = |n: &str| v.iter().find(|(k, _)| k == n).map(|(_, x)| x.clone()).unwrap_or_default();
        match a.nombre.as_str() {
            "SetAVTransportURI" => {
                let uri = a.arg("CurrentURI").unwrap_or("").trim().to_string();
                let meta = a.arg("CurrentURIMetaData").unwrap_or("").to_string();
                let seguia = self.deseado == Deseado::Sonando || (self.cargando && self.deseado != Deseado::Pausado);
                self.parar_si_otra_fuente(Fuente::Av);
                self.fuente = Fuente::Av;
                self.av_sig = None;
                self.error = None;
                if uri.is_empty() {
                    self.parar();
                    self.av = None;
                    self.actual = None;
                    self.limpiar_descargas();
                    return Ok(vec![]);
                }
                let p = self.nueva_pista(&uri, &meta);
                let n = p.n;
                self.av = Some(p);
                if seguia {
                    self.iniciar(n, 0.0);
                } else {
                    self.parar();
                    self.actual = Some(n);
                    self.ultima_dur = self.pista(n).and_then(|p| p.didl.duracion);
                    // Empieza a bajar ya: el Play llega enseguida.
                    if let Err(e) = self.asegurar_descarga(n) {
                        self.error = Some(e);
                        return Err((714, "Illegal MIME-type"));
                    }
                    self.limpiar_descargas();
                }
                Ok(vec![])
            }
            "SetNextAVTransportURI" => {
                let uri = a.arg("NextURI").unwrap_or("").trim().to_string();
                let meta = a.arg("NextURIMetaData").unwrap_or("").to_string();
                self.av_sig = if uri.is_empty() { None } else { Some(self.nueva_pista(&uri, &meta)) };
                if self.fuente == Fuente::Av && self.av.is_some() {
                    if self.motor_nuestro() || self.cargando || self.esperando.is_some() {
                        self.programar_siguiente();
                    } else if let Some(n) = self.av_sig.as_ref().map(|p| p.n) {
                        let _ = self.asegurar_descarga(n);
                        self.limpiar_descargas();
                    }
                }
                Ok(vec![])
            }
            "GetMediaInfo" => Ok(vec![
                ("NrTracks", val("NumberOfTracks")),
                ("MediaDuration", val("CurrentMediaDuration")),
                ("CurrentURI", val("AVTransportURI")),
                ("CurrentURIMetaData", val("AVTransportURIMetaData")),
                ("NextURI", val("NextAVTransportURI")),
                ("NextURIMetaData", val("NextAVTransportURIMetaData")),
                ("PlayMedium", val("PlaybackStorageMedium")),
                ("RecordMedium", "NOT_IMPLEMENTED".into()),
                ("WriteStatus", "NOT_IMPLEMENTED".into()),
            ]),
            "GetTransportInfo" => Ok(vec![
                ("CurrentTransportState", val("TransportState")),
                ("CurrentTransportStatus", val("TransportStatus")),
                ("CurrentSpeed", "1".into()),
            ]),
            "GetPositionInfo" => {
                let (pos, _) = self.pos_dur();
                let t = escribir_tiempo(pos);
                Ok(vec![
                    ("Track", val("CurrentTrack")),
                    ("TrackDuration", val("CurrentTrackDuration")),
                    ("TrackMetaData", val("CurrentTrackMetaData")),
                    ("TrackURI", val("CurrentTrackURI")),
                    ("RelTime", t.clone()),
                    ("AbsTime", t),
                    ("RelCount", "2147483647".into()),
                    ("AbsCount", "2147483647".into()),
                ])
            }
            "GetDeviceCapabilities" => Ok(vec![
                ("PlayMedia", "NETWORK".into()),
                ("RecMedia", "NOT_IMPLEMENTED".into()),
                ("RecQualityModes", "NOT_IMPLEMENTED".into()),
            ]),
            "GetTransportSettings" => Ok(vec![("PlayMode", "NORMAL".into()), ("RecQualityMode", "NOT_IMPLEMENTED".into())]),
            "GetCurrentTransportActions" => Ok(vec![("Actions", self.acciones_av())]),
            "Play" => {
                self.reproducir()?;
                Ok(vec![])
            }
            "Pause" => {
                self.pausar();
                Ok(vec![])
            }
            "Stop" => {
                self.parar();
                Ok(vec![])
            }
            "Seek" => {
                let unidad = a.arg("Unit").unwrap_or("REL_TIME").trim().to_ascii_uppercase();
                let objetivo = a.arg("Target").unwrap_or("").trim();
                match unidad.as_str() {
                    "REL_TIME" | "ABS_TIME" => {
                        let s = leer_tiempo(objetivo).ok_or((711, "Illegal seek target"))?;
                        self.buscar(s);
                    }
                    "TRACK_NR" => {
                        if objetivo.parse::<u32>().ok() != Some(1) {
                            return Err((711, "Illegal seek target"));
                        }
                        self.buscar(0.0);
                    }
                    _ => return Err((710, "Seek mode not supported")),
                }
                Ok(vec![])
            }
            "Next" => {
                let Some(n) = self.av_sig.as_ref().map(|p| p.n) else { return Err((711, "No next track")) };
                if self.deseado == Deseado::Parado {
                    self.hacer_actual(n);
                } else {
                    self.iniciar(n, 0.0);
                }
                Ok(vec![])
            }
            "Previous" => {
                self.buscar(0.0);
                Ok(vec![])
            }
            "SetPlayMode" => Ok(vec![]),
            _ => Err((401, "Invalid Action")),
        }
    }

    /// Al cambiar entre la lista de OpenHome y UPnP AV, lo que sonaba de
    /// la otra fuente se para.
    fn parar_si_otra_fuente(&mut self, nueva: Fuente) {
        if self.fuente != nueva {
            self.parar();
            self.actual = None;
        }
    }

    fn cambiar_volumen(&mut self, porc: Option<f64>, silencio: Option<bool>) -> Result<(), Fallo> {
        let v = self.vol(true);
        if !v.hardware {
            // Sin volumen por hardware no se toca la señal (bit-perfect).
            return Ok(());
        }
        if let Some(s) = silencio {
            if v.silencio.is_some() {
                self.entorno.cambiar_volumen(Cambio::Silencio(s)).map_err(|_| (501, "Action Failed"))?;
            }
        }
        if let Some(p) = porc {
            let mut nivel = nivel_de_porcentaje(&v, p);
            nivel = limitar_subida(&v, nivel);
            self.entorno.cambiar_volumen(Cambio::Nivel(nivel)).map_err(|_| (501, "Action Failed"))?;
        }
        self.volumen = None;
        Ok(())
    }

    fn accion_rc(&mut self, a: &Accion) -> Result<Vec<(&'static str, String)>, Fallo> {
        if a.arg("InstanceID").is_some_and(|i| i.trim() != "0") {
            return Err((702, "Invalid InstanceID"));
        }
        match a.nombre.as_str() {
            "ListPresets" => Ok(vec![("CurrentPresetNameList", "FactoryDefaults".into())]),
            "SelectPreset" => Ok(vec![]),
            "GetMute" => {
                let v = self.vol(true);
                Ok(vec![("CurrentMute", bool01(v.silencio == Some(true)))])
            }
            "SetMute" => {
                let s = leer_bool(a.arg("DesiredMute").unwrap_or("0"));
                self.cambiar_volumen(None, Some(s))?;
                Ok(vec![])
            }
            "GetVolume" => {
                let v = self.vol(true);
                Ok(vec![("CurrentVolume", porcentaje(&v).to_string())])
            }
            "SetVolume" => {
                let p: f64 = a.arg("DesiredVolume").and_then(|x| x.trim().parse().ok()).ok_or((402, "Invalid Args"))?;
                self.cambiar_volumen(Some(p.clamp(0.0, 100.0)), None)?;
                Ok(vec![])
            }
            "GetVolumeDB" => {
                let v = self.vol(true);
                Ok(vec![("CurrentVolume", volumen_db_256(&v).to_string())])
            }
            "SetVolumeDB" => {
                let x: f64 = a.arg("DesiredVolume").and_then(|x| x.trim().parse().ok()).ok_or((402, "Invalid Args"))?;
                let v = self.vol(true);
                if v.hardware && v.en_db {
                    let nivel = limitar_subida(&v, crate::audio::volumen::ajustar(&v, x / 256.0));
                    self.entorno.cambiar_volumen(Cambio::Nivel(nivel)).map_err(|_| (501, "Action Failed"))?;
                    self.volumen = None;
                }
                Ok(vec![])
            }
            "GetVolumeDBRange" => {
                let v = self.vol(true);
                let (min, max) = if v.hardware && v.en_db { ((v.minimo * 256.0) as i64, (v.maximo * 256.0) as i64) } else { (0, 0) };
                Ok(vec![("MinValue", min.to_string()), ("MaxValue", max.to_string())])
            }
            _ => Err((401, "Invalid Action")),
        }
    }

    fn accion_cm(&mut self, a: &Accion) -> Result<Vec<(&'static str, String)>, Fallo> {
        match a.nombre.as_str() {
            "GetProtocolInfo" => Ok(vec![("Source", String::new()), ("Sink", protocolos())]),
            "GetCurrentConnectionIDs" => Ok(vec![("ConnectionIDs", "0".into())]),
            "GetCurrentConnectionInfo" => {
                if a.arg("ConnectionID").is_some_and(|c| c.trim() != "0") {
                    return Err((706, "Invalid connection reference"));
                }
                Ok(vec![
                    ("RcsID", "0".into()),
                    ("AVTransportID", "0".into()),
                    ("ProtocolInfo", String::new()),
                    ("PeerConnectionManager", String::new()),
                    ("PeerConnectionID", "-1".into()),
                    ("Direction", "Input".into()),
                    ("Status", "OK".into()),
                ])
            }
            _ => Err((401, "Invalid Action")),
        }
    }

    fn accion_producto(&mut self, a: &Accion) -> Result<Vec<(&'static str, String)>, Fallo> {
        let v = self.variables_producto();
        let val = |n: &str| v.iter().find(|(k, _)| k == n).map(|(_, x)| x.clone()).unwrap_or_default();
        match a.nombre.as_str() {
            "Manufacturer" => Ok(vec![
                ("Name", val("ManufacturerName")),
                ("Info", val("ManufacturerInfo")),
                ("Url", val("ManufacturerUrl")),
                ("ImageUri", val("ManufacturerImageUri")),
            ]),
            "Model" => Ok(vec![("Name", val("ModelName")), ("Info", val("ModelInfo")), ("Url", val("ModelUrl")), ("ImageUri", val("ModelImageUri"))]),
            "Product" => Ok(vec![
                ("Room", val("ProductRoom")),
                ("Name", val("ProductName")),
                ("Info", val("ProductInfo")),
                ("Url", val("ProductUrl")),
                ("ImageUri", val("ProductImageUri")),
            ]),
            "Standby" => Ok(vec![("Value", "0".into())]),
            "SetStandby" => {
                if leer_bool(a.arg("Value").unwrap_or("0")) {
                    self.parar();
                }
                Ok(vec![])
            }
            "SourceCount" => Ok(vec![("Value", "2".into())]),
            "SourceXml" => Ok(vec![("Value", Self::fuentes_xml())]),
            "SourceIndex" => Ok(vec![("Value", val("SourceIndex"))]),
            "SetSourceIndex" | "SetSourceIndexByName" => {
                let x = a.arg("Value").unwrap_or("").trim().to_string();
                let nueva = match x.as_str() {
                    "0" | "Playlist" => Fuente::Lista,
                    "1" | "UpnpAv" => Fuente::Av,
                    _ => return Err((800, "Source not found")),
                };
                self.parar_si_otra_fuente(nueva);
                self.fuente = nueva;
                Ok(vec![])
            }
            "Source" => {
                let i: u32 = a.arg("Index").and_then(|x| x.trim().parse().ok()).ok_or((402, "Invalid Args"))?;
                let (n, t, vis) = match i {
                    0 => ("Playlist", "Playlist", "1"),
                    1 => ("UpnpAv", "UpnpAv", "0"),
                    _ => return Err((800, "Source not found")),
                };
                Ok(vec![("SystemName", n.into()), ("Type", t.into()), ("Name", n.into()), ("Visible", vis.into())])
            }
            "Attributes" => Ok(vec![("Value", val("Attributes"))]),
            "SourceXmlChangeCount" => Ok(vec![("Value", "0".into())]),
            _ => Err((401, "Invalid Action")),
        }
    }

    fn lista_cambio(&mut self) {
        self.token = self.token.wrapping_add(1);
        self.azar_de = None;
        if self.fuente == Fuente::Lista && (self.motor_nuestro() || self.cargando || self.esperando.is_some()) {
            self.programar_siguiente();
        }
    }

    /// Empieza la pista `n` de la lista (la fuente pasa a ser la lista).
    fn tocar_de_lista(&mut self, n: u64) {
        self.parar_si_otra_fuente(Fuente::Lista);
        self.fuente = Fuente::Lista;
        if self.deseado == Deseado::Parado {
            self.deseado = Deseado::Sonando;
        }
        self.iniciar(n, 0.0);
    }

    fn accion_lista(&mut self, a: &Accion) -> Result<Vec<(&'static str, String)>, Fallo> {
        let num = |n: &str| -> Result<i64, Fallo> { a.arg(n).and_then(|x| x.trim().parse().ok()).ok_or((402, "Invalid Args")) };
        match a.nombre.as_str() {
            "Play" => {
                self.parar_si_otra_fuente(Fuente::Lista);
                self.fuente = Fuente::Lista;
                self.reproducir()?;
                Ok(vec![])
            }
            "Pause" => {
                if self.fuente == Fuente::Lista {
                    self.pausar();
                }
                Ok(vec![])
            }
            "Stop" => {
                if self.fuente == Fuente::Lista {
                    self.parar();
                }
                Ok(vec![])
            }
            "Next" | "Previous" => {
                let actual = self.actual.filter(|n| self.id_de(*n).is_some()).or_else(|| self.n_de_id(self.oh_id));
                let destino = match actual {
                    Some(n) if a.nombre == "Next" => self.siguiente_de(n),
                    Some(n) => self.anterior_de(n),
                    None => self.lista.first().map(|(_, p)| p.n),
                };
                match destino {
                    Some(n) if self.deseado != Deseado::Parado || self.fuente != Fuente::Lista => self.tocar_de_lista(n),
                    Some(n) => self.hacer_actual(n),
                    None => {}
                }
                Ok(vec![])
            }
            "SetRepeat" => {
                self.repetir = leer_bool(a.arg("Value").unwrap_or("0"));
                self.lista_cambio_orden();
                Ok(vec![])
            }
            "Repeat" => Ok(vec![("Value", bool01(self.repetir))]),
            "SetShuffle" => {
                self.aleatorio = leer_bool(a.arg("Value").unwrap_or("0"));
                self.jugadas.clear();
                self.jugadas.insert(self.oh_id);
                self.lista_cambio_orden();
                Ok(vec![])
            }
            "Shuffle" => Ok(vec![("Value", bool01(self.aleatorio))]),
            "SeekSecondAbsolute" => {
                let s = num("Value")?;
                if self.fuente == Fuente::Lista {
                    self.buscar(s as f64);
                }
                Ok(vec![])
            }
            "SeekSecondRelative" => {
                let s = num("Value")?;
                if self.fuente == Fuente::Lista {
                    let (pos, _) = self.pos_dur();
                    self.buscar(pos + s as f64);
                }
                Ok(vec![])
            }
            "SeekId" => {
                let id = num("Value")? as u32;
                let n = self.n_de_id(id).ok_or((800, "Id not found"))?;
                self.tocar_de_lista(n);
                Ok(vec![])
            }
            "SeekIndex" => {
                let i = num("Value")? as usize;
                let n = self.lista.get(i).map(|(_, p)| p.n).ok_or((801, "Index out of range"))?;
                self.tocar_de_lista(n);
                Ok(vec![])
            }
            "TransportState" => Ok(vec![("Value", self.estado_oh().into())]),
            "Id" => Ok(vec![("Value", self.oh_id.to_string())]),
            "Read" => {
                let id = num("Id")? as u32;
                let p = self.n_de_id(id).and_then(|n| self.pista(n)).ok_or((800, "Id not found"))?;
                Ok(vec![("Uri", p.uri.clone()), ("Metadata", p.meta.clone())])
            }
            "ReadList" => {
                let mut s = String::from("<TrackList>");
                for id in a.arg("IdList").unwrap_or("").split(|c: char| c.is_whitespace() || c == ',') {
                    let Ok(id) = id.parse::<u32>() else { continue };
                    if let Some(p) = self.n_de_id(id).and_then(|n| self.pista(n)) {
                        s.push_str(&format!("<Entry><Id>{id}</Id><Uri>{}</Uri><Metadata>{}</Metadata></Entry>", escapar(&p.uri), escapar(&p.meta)));
                    }
                }
                s.push_str("</TrackList>");
                Ok(vec![("TrackList", s)])
            }
            "Insert" => {
                if self.lista.len() >= PISTAS_MAX {
                    return Err((801, "Playlist full"));
                }
                let despues = num("AfterId")? as u32;
                let pos = if despues == 0 {
                    0
                } else {
                    self.lista.iter().position(|(i, _)| *i == despues).map(|i| i + 1).ok_or((800, "Id not found"))?
                };
                let uri = a.arg("Uri").unwrap_or("").to_string();
                let meta = a.arg("Metadata").unwrap_or("").to_string();
                let p = self.nueva_pista(&uri, &meta);
                let id = self.prox_id;
                self.prox_id = self.prox_id.wrapping_add(1).max(1);
                self.lista.insert(pos, (id, p));
                self.lista_cambio();
                Ok(vec![("NewId", id.to_string())])
            }
            "DeleteId" => {
                let id = num("Value")? as u32;
                let Some(i) = self.lista.iter().position(|(x, _)| *x == id) else { return Ok(vec![]) };
                let n = self.lista[i].1.n;
                let era_actual = self.actual == Some(n) && self.fuente == Fuente::Lista;
                let seguir = era_actual && self.deseado != Deseado::Parado;
                // La que iba detrás, antes de quitarla.
                let detras = if era_actual { self.lista.get(i + 1).map(|(_, p)| p.n) } else { None };
                self.lista.remove(i);
                self.jugadas.remove(&id);
                if era_actual {
                    self.parar();
                    self.actual = None;
                    self.oh_id = 0;
                    if let Some(d) = detras {
                        if seguir {
                            self.tocar_de_lista(d);
                        } else {
                            self.hacer_actual(d);
                        }
                    }
                }
                self.lista_cambio();
                self.limpiar_descargas();
                Ok(vec![])
            }
            "DeleteAll" => {
                if self.fuente == Fuente::Lista {
                    self.parar();
                    self.actual = None;
                }
                self.lista.clear();
                self.oh_id = 0;
                self.jugadas.clear();
                self.lista_cambio();
                self.limpiar_descargas();
                Ok(vec![])
            }
            "TracksMax" => Ok(vec![("Value", PISTAS_MAX.to_string())]),
            "IdArray" => Ok(vec![("Token", self.token.to_string()), ("Array", self.id_array())]),
            "IdArrayChanged" => {
                let t = num("Token")? as u32;
                Ok(vec![("Value", bool01(t != self.token))])
            }
            "ProtocolInfo" => Ok(vec![("Value", protocolos())]),
            _ => Err((401, "Invalid Action")),
        }
    }

    /// Cambió el orden (repetir, aleatorio) sin cambiar las pistas.
    fn lista_cambio_orden(&mut self) {
        self.azar_de = None;
        if self.fuente == Fuente::Lista && (self.motor_nuestro() || self.cargando || self.esperando.is_some()) {
            self.programar_siguiente();
        }
    }

    fn accion_info(&mut self, a: &Accion) -> Result<Vec<(&'static str, String)>, Fallo> {
        let v = self.variables_info();
        let val = |n: &str| v.iter().find(|(k, _)| k == n).map(|(_, x)| x.clone()).unwrap_or_default();
        match a.nombre.as_str() {
            "Counters" => Ok(vec![("TrackCount", val("TrackCount")), ("DetailsCount", val("DetailsCount")), ("MetatextCount", val("MetatextCount"))]),
            "Track" => Ok(vec![("Uri", val("Uri")), ("Metadata", val("Metadata"))]),
            "Details" => Ok(vec![
                ("Duration", val("Duration")),
                ("BitRate", val("BitRate")),
                ("BitDepth", val("BitDepth")),
                ("SampleRate", val("SampleRate")),
                ("Lossless", val("Lossless")),
                ("CodecName", val("CodecName")),
            ]),
            "Metatext" => Ok(vec![("Value", String::new())]),
            _ => Err((401, "Invalid Action")),
        }
    }

    fn accion_volumen(&mut self, a: &Accion) -> Result<Vec<(&'static str, String)>, Fallo> {
        match a.nombre.as_str() {
            "Characteristics" => {
                let v = self.vol(true);
                Ok(vec![
                    ("VolumeMax", "100".into()),
                    ("VolumeUnity", "100".into()),
                    ("VolumeSteps", "100".into()),
                    ("VolumeMilliDbPerStep", milidb_por_paso(&v).to_string()),
                    ("BalanceMax", "0".into()),
                    ("FadeMax", "0".into()),
                ])
            }
            "SetVolume" => {
                let p: f64 = a.arg("Value").and_then(|x| x.trim().parse().ok()).ok_or((402, "Invalid Args"))?;
                self.cambiar_volumen(Some(p.clamp(0.0, 100.0)), None)?;
                Ok(vec![])
            }
            "VolumeInc" | "VolumeDec" => {
                let v = self.vol(true);
                let p = porcentaje(&v) as f64 + if a.nombre == "VolumeInc" { 1.0 } else { -1.0 };
                self.cambiar_volumen(Some(p.clamp(0.0, 100.0)), None)?;
                Ok(vec![])
            }
            "Volume" => {
                let v = self.vol(true);
                Ok(vec![("Value", porcentaje(&v).to_string())])
            }
            "SetMute" => {
                self.cambiar_volumen(None, Some(leer_bool(a.arg("Value").unwrap_or("0"))))?;
                Ok(vec![])
            }
            "Mute" => {
                let v = self.vol(true);
                Ok(vec![("Value", bool01(v.silencio == Some(true)))])
            }
            "Balance" | "Fade" => Ok(vec![("Value", "0".into())]),
            "SetBalance" | "BalanceInc" | "BalanceDec" | "SetFade" | "FadeInc" | "FadeDec" => Ok(vec![]),
            "VolumeLimit" => Ok(vec![("Value", "100".into())]),
            _ => Err((401, "Invalid Action")),
        }
    }
}

fn salidas(v: &[(String, String)], nombres: &[&'static str]) -> Vec<(&'static str, String)> {
    nombres.iter().map(|n| (*n, v.iter().find(|(k, _)| k == n).map(|(_, x)| x.clone()).unwrap_or_default())).collect()
}

fn bool01(b: bool) -> String {
    if b { "1" } else { "0" }.into()
}

fn leer_bool(s: &str) -> bool {
    matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
}

// ---------------------------------------------------------------------
// Volumen: el 0–100 de los puntos de control sobre el control del DAC

/// Parte baja del rango que se usa (dB por debajo del máximo): por debajo
/// apenas se oye, y así cada paso de 1 % son 0,6 dB.
const RANGO_UTIL_DB: f64 = 60.0;

fn piso(v: &Volumen) -> f64 {
    if v.en_db {
        v.minimo.max(v.maximo - RANGO_UTIL_DB)
    } else {
        v.minimo
    }
}

pub fn porcentaje(v: &Volumen) -> u32 {
    if !v.hardware || v.maximo <= v.minimo {
        return 100;
    }
    let p = piso(v);
    if v.nivel <= v.minimo + 1e-6 {
        return 0;
    }
    let x = ((v.nivel - p) / (v.maximo - p) * 100.0).round();
    x.clamp(if v.nivel > p { 1.0 } else { 0.0 }, 100.0) as u32
}

pub fn nivel_de_porcentaje(v: &Volumen, porc: f64) -> f64 {
    if porc <= 0.0 {
        return v.minimo;
    }
    let p = piso(v);
    crate::audio::volumen::ajustar(v, p + porc.min(100.0) / 100.0 * (v.maximo - p))
}

/// Subidas de como mucho `SUBIDA_MAX_DB` por orden (en pasos sin escala
/// de dB, un 10 % del rango).
fn limitar_subida(v: &Volumen, nivel: f64) -> f64 {
    let max = if v.en_db { SUBIDA_MAX_DB } else { (v.maximo - v.minimo) * 0.1 };
    let actual = v.nivel.max(piso(v));
    if nivel > actual + max {
        crate::audio::volumen::ajustar(v, actual + max)
    } else {
        nivel
    }
}

fn volumen_db_256(v: &Volumen) -> i64 {
    if v.hardware && v.en_db {
        (v.nivel * 256.0).round() as i64
    } else {
        0
    }
}

fn milidb_por_paso(v: &Volumen) -> u32 {
    if v.hardware && v.en_db {
        ((v.maximo - piso(v)) * 10.0).round() as u32
    } else {
        0
    }
}

/// Envuelve las variables de AVTransport o RenderingControl en el XML de
/// `LastChange`.
pub fn last_change(servicio: &str, variables: &[(String, String)]) -> String {
    let ns = if servicio == "AVTransport" { "AVT" } else { "RCS" };
    let mut s = format!("<Event xmlns=\"urn:schemas-upnp-org:metadata-1-0/{ns}/\"><InstanceID val=\"0\">");
    for (n, v) in variables {
        if ns == "RCS" {
            s.push_str(&format!("<{n} channel=\"Master\" val=\"{}\"/>", escapar(v)));
        } else {
            s.push_str(&format!("<{n} val=\"{}\"/>", escapar(v)));
        }
    }
    s.push_str("</InstanceID></Event>");
    s
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn vol(nivel: f64) -> Volumen {
        Volumen { hardware: true, nivel, minimo: -96.0, maximo: 0.0, paso: 0.5, en_db: true, silencio: Some(false), ..Default::default() }
    }

    #[test]
    fn volumen_en_porcentaje() {
        assert_eq!(porcentaje(&vol(0.0)), 100);
        assert_eq!(porcentaje(&vol(-30.0)), 50);
        assert_eq!(porcentaje(&vol(-96.0)), 0);
        assert_eq!(nivel_de_porcentaje(&vol(-30.0), 50.0), -30.0);
        assert_eq!(nivel_de_porcentaje(&vol(-30.0), 0.0), -96.0);
        // Subida de -30 dB a 100 % → se queda en -24 dB.
        let v = vol(-30.0);
        assert_eq!(limitar_subida(&v, nivel_de_porcentaje(&v, 100.0)), -24.0);
        // Bajar no se limita.
        assert_eq!(limitar_subida(&v, -90.0), -90.0);
    }
}
