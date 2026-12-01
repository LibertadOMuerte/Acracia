//! Servidor HTTP mínimo para la descripción, el control (SOAP) y los
//! eventos (GENA) del renderer, y el envío de los eventos a los puntos de
//! control suscritos.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::xml::escapar;

/// Cabecera y cuerpo más grandes que se aceptan.
const CABECERA_MAX: usize = 64 * 1024;
const CUERPO_MAX: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Peticion {
    pub metodo: String,
    pub ruta: String,
    pub cabeceras: Vec<(String, String)>,
    pub cuerpo: Vec<u8>,
    pub origen: SocketAddr,
    /// Dirección local por la que llegó (la que hay que anunciar a ese
    /// cliente).
    pub local: SocketAddr,
}

impl Peticion {
    pub fn cabecera(&self, nombre: &str) -> Option<&str> {
        self.cabeceras.iter().find(|(n, _)| n.eq_ignore_ascii_case(nombre)).map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct Respuesta {
    pub codigo: u16,
    pub cabeceras: Vec<(String, String)>,
    pub cuerpo: Vec<u8>,
}

impl Respuesta {
    pub fn nueva(codigo: u16) -> Self {
        Respuesta { codigo, cabeceras: Vec::new(), cuerpo: Vec::new() }
    }

    pub fn xml(codigo: u16, cuerpo: String) -> Self {
        Respuesta { codigo, cabeceras: vec![("Content-Type".into(), "text/xml; charset=\"utf-8\"".into())], cuerpo: cuerpo.into_bytes() }
    }

    pub fn con(mut self, nombre: &str, valor: impl Into<String>) -> Self {
        self.cabeceras.push((nombre.into(), valor.into()));
        self
    }
}

fn motivo(codigo: u16) -> &'static str {
    match codigo {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        412 => "Precondition Failed",
        500 => "Internal Server Error",
        _ => "OK",
    }
}

/// Lo que hace el servidor con cada petición. La segunda parte se ejecuta
/// después de enviar la respuesta (el primer evento de una suscripción
/// tiene que llegar después de la respuesta al SUBSCRIBE).
pub type Manejador = dyn Fn(&Peticion) -> (Respuesta, Option<Box<dyn FnOnce() + Send>>) + Send + Sync;

/// Atiende conexiones hasta que `parar` se pone a `true`.
pub fn servir(escucha: TcpListener, manejador: Arc<Manejador>, parar: Arc<AtomicBool>) {
    let _ = escucha.set_nonblocking(true);
    while !parar.load(Ordering::Relaxed) {
        match escucha.accept() {
            Ok((conexion, origen)) => {
                let m = manejador.clone();
                let _ = std::thread::Builder::new().name("upnp-http".into()).spawn(move || {
                    let _ = atender(conexion, origen, &*m);
                });
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(40)),
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn atender(mut c: TcpStream, origen: SocketAddr, m: &Manejador) -> io::Result<()> {
    c.set_nonblocking(false)?;
    c.set_read_timeout(Some(Duration::from_secs(15)))?;
    c.set_write_timeout(Some(Duration::from_secs(15)))?;
    let local = c.local_addr()?;
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    // Peticiones seguidas en la misma conexión (keep-alive).
    loop {
        let Some(p) = leer_peticion(&mut c, &mut buf, origen, local)? else { return Ok(()) };
        let cerrar = p.cabecera("Connection").is_some_and(|v| v.eq_ignore_ascii_case("close"));
        let cabeza = p.metodo == "HEAD";
        let (r, despues) = m(&p);
        escribir(&mut c, &r, cabeza, cerrar)?;
        if let Some(f) = despues {
            f();
        }
        if cerrar {
            return Ok(());
        }
    }
}

fn leer_peticion(c: &mut TcpStream, buf: &mut Vec<u8>, origen: SocketAddr, local: SocketAddr) -> io::Result<Option<Peticion>> {
    let mut trozo = [0u8; 8192];
    let fin_cab = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        if buf.len() > CABECERA_MAX {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "cabecera demasiado grande"));
        }
        let n = match c.read(&mut trozo) {
            Ok(n) => n,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => return Ok(None),
            Err(e) => return Err(e),
        };
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&trozo[..n]);
    };
    let cab = String::from_utf8_lossy(&buf[..fin_cab]).into_owned();
    let mut lineas = cab.split("\r\n");
    let primera = lineas.next().unwrap_or("");
    let mut partes = primera.split_whitespace();
    let metodo = partes.next().unwrap_or("").to_ascii_uppercase();
    let ruta = partes.next().unwrap_or("/").to_string();
    let cabeceras: Vec<(String, String)> = lineas
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_string(), v.trim().to_string()))
        .collect();
    let largo = cabeceras
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("Content-Length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    if largo > CUERPO_MAX {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "cuerpo demasiado grande"));
    }
    let inicio = fin_cab + 4;
    while buf.len() < inicio + largo {
        let n = c.read(&mut trozo)?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&trozo[..n]);
    }
    let cuerpo = buf[inicio..inicio + largo].to_vec();
    buf.drain(..inicio + largo);
    Ok(Some(Peticion { metodo, ruta, cabeceras, cuerpo, origen, local }))
}

fn escribir(c: &mut TcpStream, r: &Respuesta, cabeza: bool, cerrar: bool) -> io::Result<()> {
    let mut s = format!("HTTP/1.1 {} {}\r\n", r.codigo, motivo(r.codigo));
    for (n, v) in &r.cabeceras {
        s.push_str(&format!("{n}: {v}\r\n"));
    }
    s.push_str(&format!("Content-Length: {}\r\n", r.cuerpo.len()));
    s.push_str(&format!("Server: {}\r\n", servidor()));
    s.push_str(&format!("Date: {}\r\n", fecha_http()));
    if cerrar {
        s.push_str("Connection: close\r\n");
    }
    s.push_str("\r\n");
    c.write_all(s.as_bytes())?;
    if !cabeza {
        c.write_all(&r.cuerpo)?;
    }
    c.flush()
}

pub fn servidor() -> String {
    let so = if cfg!(windows) { "Windows" } else { "Linux" };
    format!("{so} UPnP/1.0 ReproductorHiFi/{}", env!("CARGO_PKG_VERSION"))
}

/// Fecha en formato RFC 1123 (UTC), sin dependencias.
pub fn fecha_http() -> String {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let dias = (s / 86400) as i64;
    let (h, mi, se) = ((s / 3600) % 24, (s / 60) % 60, s % 60);
    // Algoritmo de días civiles (H. Hinnant).
    let z = dias + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let a = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    const DIAS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MESES: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{}, {:02} {} {} {:02}:{:02}:{:02} GMT", DIAS[(dias.rem_euclid(7)) as usize], d, MESES[(m - 1) as usize], a, h, mi, se)
}

// ---------------------------------------------------------------------------
// Eventos (GENA)

struct Suscripcion {
    servicio: &'static str,
    destinos: Vec<String>,
    vence: Instant,
    seq: u32,
    /// Ya recibió el estado inicial (SEQ 0): antes no se le manda nada más.
    lista: bool,
}

/// Suscripciones activas y cola de envío de eventos.
pub struct Eventos {
    subs: Mutex<HashMap<String, Suscripcion>>,
    tx: Mutex<Sender<Envio>>,
}

struct Envio {
    sid: String,
    destinos: Vec<String>,
    seq: u32,
    cuerpo: String,
}

/// Duración de una suscripción si el punto de control no pide otra.
const DURACION: u64 = 1800;

impl Eventos {
    pub fn new() -> Arc<Self> {
        let (tx, rx) = mpsc::channel();
        let ev = Arc::new(Eventos { subs: Mutex::new(HashMap::new()), tx: Mutex::new(tx) });
        let _ = std::thread::Builder::new().name("upnp-eventos".into()).spawn(move || enviar_eventos(rx));
        ev
    }

    /// SUBSCRIBE (nueva o renovación). Devuelve la respuesta y, si es nueva,
    /// el SID para mandarle el estado inicial.
    pub fn suscribir(&self, servicio: &'static str, p: &Peticion) -> (Respuesta, Option<String>) {
        let segundos = p
            .cabecera("TIMEOUT")
            .and_then(|t| t.trim().strip_prefix("Second-").map(str::to_string))
            .and_then(|t| if t.eq_ignore_ascii_case("infinite") { Some(DURACION) } else { t.parse().ok() })
            .unwrap_or(DURACION)
            .clamp(60, 86400);
        let mut subs = match self.subs.lock() {
            Ok(s) => s,
            Err(_) => return (Respuesta::nueva(500), None),
        };
        let ahora = Instant::now();
        subs.retain(|_, s| s.vence > ahora);
        if let Some(sid) = p.cabecera("SID") {
            // Renovación.
            if p.cabecera("CALLBACK").is_some() || p.cabecera("NT").is_some() {
                return (Respuesta::nueva(400), None);
            }
            return match subs.get_mut(sid) {
                Some(s) => {
                    s.vence = ahora + Duration::from_secs(segundos);
                    (Respuesta::nueva(200).con("SID", sid).con("TIMEOUT", format!("Second-{segundos}")), None)
                }
                None => (Respuesta::nueva(412), None),
            };
        }
        if !p.cabecera("NT").is_some_and(|n| n.eq_ignore_ascii_case("upnp:event")) {
            return (Respuesta::nueva(412), None);
        }
        let destinos: Vec<String> = p
            .cabecera("CALLBACK")
            .unwrap_or("")
            .split('<')
            .filter_map(|t| t.split('>').next())
            .map(|t| t.trim().to_string())
            .filter(|t| t.starts_with("http://"))
            .collect();
        if destinos.is_empty() {
            return (Respuesta::nueva(412), None);
        }
        let sid = format!("uuid:{}", super::uuid_aleatorio());
        subs.insert(sid.clone(), Suscripcion { servicio, destinos, vence: ahora + Duration::from_secs(segundos), seq: 0, lista: false });
        (Respuesta::nueva(200).con("SID", sid.clone()).con("TIMEOUT", format!("Second-{segundos}")), Some(sid))
    }

    pub fn cancelar(&self, p: &Peticion) -> Respuesta {
        let Some(sid) = p.cabecera("SID") else { return Respuesta::nueva(412) };
        match self.subs.lock().ok().and_then(|mut s| s.remove(sid)) {
            Some(_) => Respuesta::nueva(200),
            None => Respuesta::nueva(412),
        }
    }

    pub fn hay_suscritos(&self, servicio: &str) -> bool {
        self.subs.lock().is_ok_and(|s| s.values().any(|x| x.servicio == servicio && x.vence > Instant::now()))
    }

    /// Primer evento de una suscripción nueva: todas las variables.
    pub fn notificar_inicial(&self, servicio: &str, sid: &str, variables: &[(String, String)]) {
        self.enviar(servicio, Some(sid), variables);
    }

    /// Manda las variables que cambiaron a las suscripciones del servicio.
    pub fn notificar(&self, servicio: &str, variables: &[(String, String)]) {
        self.enviar(servicio, None, variables);
    }

    fn enviar(&self, servicio: &str, sid: Option<&str>, variables: &[(String, String)]) {
        if variables.is_empty() {
            return;
        }
        let mut cuerpo = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<e:propertyset xmlns:e=\"urn:schemas-upnp-org:event-1-0\">");
        for (n, v) in variables {
            cuerpo.push_str(&format!("<e:property><{n}>{}</{n}></e:property>", escapar(v)));
        }
        cuerpo.push_str("</e:propertyset>");
        let Ok(mut subs) = self.subs.lock() else { return };
        let ahora = Instant::now();
        let Ok(tx) = self.tx.lock() else { return };
        for (id, s) in subs.iter_mut() {
            if s.servicio != servicio || s.vence <= ahora {
                continue;
            }
            match sid {
                Some(x) if x != id => continue,
                Some(_) => s.lista = true,
                None if !s.lista => continue,
                None => {}
            }
            let _ = tx.send(Envio { sid: id.clone(), destinos: s.destinos.clone(), seq: s.seq, cuerpo: cuerpo.clone() });
            s.seq = if s.seq == u32::MAX { 1 } else { s.seq + 1 };
        }
    }

    pub fn olvidar_todo(&self) {
        if let Ok(mut s) = self.subs.lock() {
            s.clear();
        }
    }
}

fn enviar_eventos(rx: Receiver<Envio>) {
    while let Ok(e) = rx.recv() {
        for destino in &e.destinos {
            if enviar_uno(destino, &e).is_ok() {
                break;
            }
        }
    }
}

fn enviar_uno(destino: &str, e: &Envio) -> io::Result<()> {
    let sin = destino.strip_prefix("http://").ok_or_else(|| io::Error::other("URL"))?;
    let (anfitrion, ruta) = match sin.find('/') {
        Some(i) => (&sin[..i], &sin[i..]),
        None => (sin, "/"),
    };
    let dir = if anfitrion.contains(':') { anfitrion.to_string() } else { format!("{anfitrion}:80") };
    let dir = dir.to_socket_addrs()?.next().ok_or_else(|| io::Error::other("dirección"))?;
    let mut c = TcpStream::connect_timeout(&dir, Duration::from_secs(2))?;
    c.set_write_timeout(Some(Duration::from_secs(3)))?;
    c.set_read_timeout(Some(Duration::from_secs(3)))?;
    let cab = format!(
        "NOTIFY {ruta} HTTP/1.1\r\nHOST: {anfitrion}\r\nCONTENT-TYPE: text/xml; charset=\"utf-8\"\r\nNT: upnp:event\r\nNTS: upnp:propchange\r\nSID: {}\r\nSEQ: {}\r\nCONTENT-LENGTH: {}\r\nCONNECTION: close\r\n\r\n",
        e.sid,
        e.seq,
        e.cuerpo.len()
    );
    c.write_all(cab.as_bytes())?;
    c.write_all(e.cuerpo.as_bytes())?;
    c.flush()?;
    // La respuesta no importa, pero se espera un poco para no cortar antes.
    let mut r = [0u8; 256];
    let _ = c.read(&mut r);
    Ok(())
}

/// IP de esta máquina que ve `otro` (la de la interfaz por la que se sale
/// hacia él).
pub fn ip_local_hacia(otro: IpAddr) -> Option<IpAddr> {
    let s = std::net::UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    s.connect((otro, 9)).ok()?;
    s.local_addr().ok().map(|a| a.ip())
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn fecha() {
        let f = super::fecha_http();
        assert!(f.ends_with(" GMT") && f.len() == 29, "{f}");
    }
}
