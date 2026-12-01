//! Renderer UPnP AV / OpenHome: la aplicación aparece en la red como un
//! reproductor al que apps como BubbleUPnP o mConnect (con la sesión de
//! Qobuz o TIDAL del propio usuario) mandan la URL de cada pista. El audio
//! va del servidor al PC directamente, sin pasar por el teléfono, y suena
//! con el motor de siempre: bit-perfect o con el PEQ, en modo exclusivo.
//!
//! - `ssdp.rs`: descubrimiento.
//! - `http.rs`: descripción, control SOAP y eventos GENA.
//! - `descripcion.rs`: XML del dispositivo y de los servicios.
//! - `control.rs`: estado del renderer y acciones.
//! - `audio/flujo.rs`: descarga de las pistas con búfer.
//! - `cortafuegos.rs`: regla del Firewall de Windows.
//! - `interfaz.rs`: comandos de Tauri.

pub mod control;
pub mod cortafuegos;
pub mod descripcion;
pub mod http;
pub mod interfaz;
pub mod ssdp;
pub mod xml;

use std::collections::HashMap;
use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::audio::motor::Manejador;
use control::{Entorno, Nucleo, Resumen};
use http::{Eventos, Peticion, Respuesta};

/// Puerto HTTP que se intenta primero (si está ocupado, otro cualquiera).
pub const PUERTO_PREFERIDO: u16 = 49_494;

const ICONO: &[u8] = include_bytes!("../../icons/128x128.png");

/// UUID v4 aleatorio (sin dependencias: `RandomState` lleva semillas al azar).
pub fn uuid_aleatorio() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut b = [0u8; 16];
    for (i, trozo) in b.chunks_mut(8).enumerate() {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_usize(i);
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        trozo.copy_from_slice(&h.finish().to_le_bytes());
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

pub struct Renderer {
    pub nombre: String,
    pub uuid: String,
    pub puerto: u16,
    nucleo: Arc<Mutex<Nucleo>>,
    eventos: Arc<Eventos>,
    parar: Arc<AtomicBool>,
    hilos: Vec<std::thread::JoinHandle<()>>,
    ssdp: Option<ssdp::Ssdp>,
}

impl Renderer {
    pub fn iniciar(nombre: String, uuid: String, puerto: u16, motor: Manejador, entorno: Arc<dyn Entorno>) -> Result<Renderer, String> {
        let escucha = TcpListener::bind(("0.0.0.0", puerto))
            .or_else(|_| TcpListener::bind(("0.0.0.0", 0)))
            .map_err(|e| format!("No se pudo abrir el servidor HTTP del renderer: {e}"))?;
        let puerto = escucha.local_addr().map_err(|e| e.to_string())?.port();
        let nucleo = Nucleo::nuevo(nombre.clone(), motor, entorno);
        let eventos = Eventos::new();
        let parar = Arc::new(AtomicBool::new(false));
        let mut hilos = Vec::new();

        let manejador: Arc<http::Manejador> = {
            let (nucleo, eventos, nombre, uuid) = (nucleo.clone(), eventos.clone(), nombre.clone(), uuid.clone());
            Arc::new(move |p: &Peticion| atender(p, &nucleo, &eventos, &nombre, &uuid))
        };
        {
            let parar = parar.clone();
            hilos.push(
                std::thread::Builder::new()
                    .name("upnp-servidor".into())
                    .spawn(move || http::servir(escucha, manejador, parar))
                    .map_err(|e| e.to_string())?,
            );
        }
        {
            let (nucleo, eventos, parar) = (nucleo.clone(), eventos.clone(), parar.clone());
            hilos.push(
                std::thread::Builder::new()
                    .name("upnp-vigilante".into())
                    .spawn(move || vigilar(&nucleo, &eventos, &parar))
                    .map_err(|e| e.to_string())?,
            );
        }
        let ssdp = match ssdp::Ssdp::iniciar(uuid.clone(), puerto) {
            Ok(s) => Some(s),
            Err(e) => {
                parar.store(true, Ordering::Relaxed);
                for h in hilos {
                    let _ = h.join();
                }
                return Err(e);
            }
        };
        Ok(Renderer { nombre, uuid, puerto, nucleo, eventos, parar, hilos, ssdp })
    }

    pub fn resumen(&self) -> Resumen {
        self.nucleo.lock().map(|n| n.resumen()).unwrap_or_default()
    }

    /// Para todo: se despide en la red, para la pista si suena una suya y
    /// borra los temporales.
    pub fn detener(mut self) {
        if let Some(s) = self.ssdp.take() {
            s.detener();
        }
        self.parar.store(true, Ordering::Relaxed);
        for h in self.hilos.drain(..) {
            let _ = h.join();
        }
        self.eventos.olvidar_todo();
        if let Ok(mut n) = self.nucleo.lock() {
            n.apagar();
        }
    }
}

/// Variables con evento, tal como se mandan (AVTransport y RenderingControl
/// dentro de `LastChange`).
fn envolver(servicio: &str, vars: &[(String, String)]) -> Vec<(String, String)> {
    match servicio {
        "AVTransport" | "RenderingControl" => vec![("LastChange".into(), control::last_change(servicio, vars))],
        _ => vars.to_vec(),
    }
}

/// Cada 200 ms: sigue al motor y manda a los suscritos lo que cambió.
fn vigilar(nucleo: &Arc<Mutex<Nucleo>>, eventos: &Eventos, parar: &AtomicBool) {
    let mut ultimo: HashMap<&'static str, Vec<(String, String)>> = HashMap::new();
    while !parar.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(200));
        let Ok(mut n) = nucleo.lock() else { return };
        n.vigilar();
        for s in descripcion::SERVICIOS {
            if !eventos.hay_suscritos(s.nombre) {
                ultimo.remove(s.nombre);
                continue;
            }
            let vars = n.variables(s.nombre);
            let antes = ultimo.get(s.nombre);
            let cambios: Vec<(String, String)> =
                vars.iter().filter(|(k, v)| antes.is_none_or(|a| a.iter().find(|(ka, _)| ka == k).map(|(_, va)| va) != Some(v))).cloned().collect();
            if !cambios.is_empty() && antes.is_some() {
                eventos.notificar(s.nombre, &envolver(s.nombre, &cambios));
            }
            ultimo.insert(s.nombre, vars);
        }
    }
}

fn atender(p: &Peticion, nucleo: &Arc<Mutex<Nucleo>>, eventos: &Arc<Eventos>, nombre: &str, uuid: &str) -> (Respuesta, Option<Box<dyn FnOnce() + Send>>) {
    let ruta = p.ruta.split('?').next().unwrap_or("/");
    let get = p.metodo == "GET" || p.metodo == "HEAD";
    if get && (ruta == "/descripcion.xml" || ruta == "/") {
        return (Respuesta::xml(200, descripcion::dispositivo(nombre, uuid)), None);
    }
    if get && ruta == "/icono.png" {
        let mut r = Respuesta::nueva(200).con("Content-Type", "image/png");
        r.cuerpo = ICONO.to_vec();
        return (r, None);
    }
    if let Some(n) = ruta.strip_prefix("/scpd/").and_then(|r| r.strip_suffix(".xml")) {
        return match descripcion::servicio(n) {
            Some(s) if get => (Respuesta::xml(200, descripcion::scpd(s)), None),
            _ => (Respuesta::nueva(404), None),
        };
    }
    if let Some(n) = ruta.strip_prefix("/control/") {
        let Some(s) = descripcion::servicio(n) else { return (Respuesta::nueva(404), None) };
        if p.metodo != "POST" {
            return (Respuesta::nueva(405), None);
        }
        let cuerpo = String::from_utf8_lossy(&p.cuerpo);
        let Some(mut a) = xml::leer_soap(&cuerpo) else {
            return (Respuesta::xml(500, xml::error_soap(401, "Invalid Action")), None);
        };
        if a.nombre.is_empty() {
            if let Some(n) = p.cabecera("SOAPACTION").and_then(|x| x.trim_matches('"').rsplit('#').next()) {
                a.nombre = n.to_string();
            }
        }
        let resultado = {
            let Ok(mut nu) = nucleo.lock() else { return (Respuesta::nueva(500), None) };
            nu.cliente = Some(p.origen.ip().to_string());
            nu.accion(s.nombre, &a)
        };
        return match resultado {
            Ok(salidas) => (Respuesta::xml(200, xml::respuesta_soap(s.tipo, &a.nombre, &salidas)), None),
            Err((codigo, texto)) => (Respuesta::xml(500, xml::error_soap(codigo, texto)), None),
        };
    }
    if let Some(n) = ruta.strip_prefix("/evento/") {
        let Some(s) = descripcion::servicio(n) else { return (Respuesta::nueva(404), None) };
        return match p.metodo.as_str() {
            "SUBSCRIBE" => {
                let (r, nueva) = eventos.suscribir(s.nombre, p);
                let despues: Option<Box<dyn FnOnce() + Send>> = nueva.map(|sid| {
                    let vars = nucleo.lock().map(|mut nu| nu.variables(s.nombre)).unwrap_or_default();
                    let eventos = eventos.clone();
                    let servicio = s.nombre;
                    Box::new(move || eventos.notificar_inicial(servicio, &sid, &envolver(servicio, &vars))) as Box<dyn FnOnce() + Send>
                });
                (r, despues)
            }
            "UNSUBSCRIBE" => (eventos.cancelar(p), None),
            _ => (Respuesta::nueva(405), None),
        };
    }
    (Respuesta::nueva(404), None)
}

/// Direcciones en las que se puede encontrar el renderer (para mostrarlas).
pub fn direcciones(puerto: u16) -> Vec<String> {
    ssdp::interfaces().into_iter().map(|ip| SocketAddr::from((ip, puerto)).to_string()).collect()
}
