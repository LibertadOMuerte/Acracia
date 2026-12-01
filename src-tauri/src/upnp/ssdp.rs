//! Descubrimiento SSDP: anuncia el renderer en la red (`NOTIFY`) y contesta
//! a las búsquedas (`M-SEARCH`) de los puntos de control.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, Socket, Type};

use super::descripcion::{SERVICIOS, TIPO_DISPOSITIVO};
use super::http::{fecha_http, ip_local_hacia, servidor};

const GRUPO: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const PUERTO: u16 = 1900;
const VIDA: u64 = 1800;
/// Cada cuánto se repite el anuncio (bastante menos que la vida, por si se
/// pierde algún datagrama).
const REANUNCIO: Duration = Duration::from_secs(300);

/// Interfaces IPv4 por las que se anuncia (sin bucle local ni autoconfiguradas).
pub fn interfaces() -> Vec<Ipv4Addr> {
    let mut v: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified() => Some(ip),
            _ => None,
        })
        .collect();
    v.sort();
    v.dedup();
    v
}

/// (NT/ST, USN) de todo lo que se anuncia.
fn objetivos(uuid: &str) -> Vec<(String, String)> {
    let u = format!("uuid:{uuid}");
    let mut v = vec![
        ("upnp:rootdevice".to_string(), format!("{u}::upnp:rootdevice")),
        (u.clone(), u.clone()),
        (TIPO_DISPOSITIVO.to_string(), format!("{u}::{TIPO_DISPOSITIVO}")),
    ];
    for s in SERVICIOS {
        v.push((s.tipo.to_string(), format!("{u}::{}", s.tipo)));
    }
    v
}

fn ubicacion(ip: IpAddr, puerto: u16) -> String {
    format!("http://{ip}:{puerto}/descripcion.xml")
}

pub struct Ssdp {
    parar: Arc<AtomicBool>,
    hilos: Vec<std::thread::JoinHandle<()>>,
    uuid: String,
    puerto: u16,
}

impl Ssdp {
    pub fn iniciar(uuid: String, puerto_http: u16) -> Result<Ssdp, String> {
        let socket = abrir_receptor().map_err(|e| format!("No se pudo abrir el puerto SSDP (UDP 1900): {e}"))?;
        let parar = Arc::new(AtomicBool::new(false));
        let mut hilos = Vec::new();
        {
            let (parar, uuid) = (parar.clone(), uuid.clone());
            hilos.push(
                std::thread::Builder::new()
                    .name("ssdp-busquedas".into())
                    .spawn(move || atender_busquedas(socket, &uuid, puerto_http, &parar))
                    .map_err(|e| e.to_string())?,
            );
        }
        {
            let (parar, uuid) = (parar.clone(), uuid.clone());
            hilos.push(
                std::thread::Builder::new()
                    .name("ssdp-anuncios".into())
                    .spawn(move || anunciar_periodicamente(&uuid, puerto_http, &parar))
                    .map_err(|e| e.to_string())?,
            );
        }
        Ok(Ssdp { parar, hilos, uuid, puerto: puerto_http })
    }

    /// Para los hilos y se despide (`ssdp:byebye`) para que los puntos de
    /// control lo quiten de la lista enseguida.
    pub fn detener(mut self) {
        self.parar.store(true, Ordering::Relaxed);
        for h in self.hilos.drain(..) {
            let _ = h.join();
        }
        anunciar(&self.uuid, self.puerto, false);
    }
}

fn abrir_receptor() -> std::io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    // El servicio «Descubrimiento SSDP» de Windows (y otros programas) ya
    // usan el puerto 1900: se comparte.
    s.set_reuse_address(true)?;
    #[cfg(all(unix, not(target_os = "solaris")))]
    {
        let _ = s.set_reuse_port(true);
    }
    s.bind(&SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PUERTO)).into())?;
    s.set_multicast_loop_v4(true)?;
    s.set_read_timeout(Some(Duration::from_millis(500)))?;
    let u: UdpSocket = s.into();
    unirse(&u, &mut Vec::new());
    Ok(u)
}

/// Se une al grupo multicast en las interfaces que aún no tenía.
fn unirse(s: &UdpSocket, unidas: &mut Vec<Ipv4Addr>) {
    let todas = interfaces();
    if todas.is_empty() && unidas.is_empty() {
        let _ = s.join_multicast_v4(&GRUPO, &Ipv4Addr::UNSPECIFIED);
        unidas.push(Ipv4Addr::UNSPECIFIED);
    }
    for ip in todas {
        if !unidas.contains(&ip) && s.join_multicast_v4(&GRUPO, &ip).is_ok() {
            unidas.push(ip);
        }
    }
}

fn atender_busquedas(s: UdpSocket, uuid: &str, puerto: u16, parar: &AtomicBool) {
    let mut buf = [0u8; 4096];
    let mut unidas = Vec::new();
    unirse(&s, &mut unidas);
    let mut revisado = Instant::now();
    let respuesta = UdpSocket::bind(("0.0.0.0", 0)).ok();
    while !parar.load(Ordering::Relaxed) {
        if revisado.elapsed() > Duration::from_secs(30) {
            // Interfaces nuevas (otra red Wi-Fi, un cable que se conecta).
            unirse(&s, &mut unidas);
            revisado = Instant::now();
        }
        let (n, origen) = match s.recv_from(&mut buf) {
            Ok(x) => x,
            Err(_) => continue,
        };
        let texto = String::from_utf8_lossy(&buf[..n]);
        if !texto.starts_with("M-SEARCH") {
            continue;
        }
        let cab = |nombre: &str| {
            texto.lines().skip(1).filter_map(|l| l.split_once(':')).find(|(k, _)| k.trim().eq_ignore_ascii_case(nombre)).map(|(_, v)| v.trim().to_string())
        };
        if !cab("MAN").is_some_and(|m| m.trim_matches('"').eq_ignore_ascii_case("ssdp:discover")) {
            continue;
        }
        let Some(st) = cab("ST") else { continue };
        let coincide: Vec<(String, String)> = objetivos(uuid)
            .into_iter()
            .filter(|(nt, _)| st == "ssdp:all" || st.eq_ignore_ascii_case(nt) || version_compatible(&st, nt))
            .map(|(nt, usn)| if st == "ssdp:all" { (nt, usn) } else { (st.clone(), usn) })
            .collect();
        if coincide.is_empty() {
            continue;
        }
        let Some(ip) = ip_local_hacia(origen.ip()) else { continue };
        let Some(r) = &respuesta else { continue };
        for (st, usn) in coincide {
            let m = format!(
                "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age={VIDA}\r\nDATE: {}\r\nEXT:\r\nLOCATION: {}\r\nSERVER: {}\r\nST: {st}\r\nUSN: {usn}\r\nBOOTID.UPNP.ORG: 1\r\nCONFIGID.UPNP.ORG: 1\r\n\r\n",
                fecha_http(),
                ubicacion(ip, puerto),
                servidor()
            );
            let _ = r.send_to(m.as_bytes(), origen);
        }
    }
}

/// Una búsqueda de `...:Servicio:1` también encuentra la versión que se
/// tiene si es mayor o igual (no es el caso aquí, pero un punto de control
/// puede buscar `AVTransport:1` aunque exista `:2`).
fn version_compatible(st: &str, nt: &str) -> bool {
    let (Some((a, va)), Some((b, vb))) = (st.rsplit_once(':'), nt.rsplit_once(':')) else { return false };
    a.eq_ignore_ascii_case(b) && a.starts_with("urn:") && va.parse::<u32>().ok().zip(vb.parse::<u32>().ok()).is_some_and(|(x, y)| x <= y)
}

fn anunciar(uuid: &str, puerto: u16, vivo: bool) {
    let mut ips = interfaces();
    if ips.is_empty() {
        ips.push(Ipv4Addr::UNSPECIFIED);
    }
    for ip in ips {
        let Ok(s) = UdpSocket::bind((ip, 0)) else { continue };
        let _ = s.set_multicast_ttl_v4(4);
        let _ = s.set_multicast_loop_v4(true);
        let destino = SocketAddrV4::new(GRUPO, PUERTO);
        for (nt, usn) in objetivos(uuid) {
            let m = if vivo {
                format!(
                    "NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nCACHE-CONTROL: max-age={VIDA}\r\nLOCATION: {}\r\nNT: {nt}\r\nNTS: ssdp:alive\r\nSERVER: {}\r\nUSN: {usn}\r\nBOOTID.UPNP.ORG: 1\r\nCONFIGID.UPNP.ORG: 1\r\n\r\n",
                    ubicacion(IpAddr::V4(ip), puerto),
                    servidor()
                )
            } else {
                format!("NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nNT: {nt}\r\nNTS: ssdp:byebye\r\nUSN: {usn}\r\nBOOTID.UPNP.ORG: 1\r\nCONFIGID.UPNP.ORG: 1\r\n\r\n")
            };
            let _ = s.send_to(m.as_bytes(), destino);
        }
    }
}

fn anunciar_periodicamente(uuid: &str, puerto: u16, parar: &AtomicBool) {
    // Al arrancar, un adiós (por si quedó un anuncio de una sesión que se
    // cerró mal con otra dirección) y tres anuncios seguidos.
    anunciar(uuid, puerto, false);
    for _ in 0..3 {
        anunciar(uuid, puerto, true);
        if esperar(parar, Duration::from_millis(300)) {
            return;
        }
    }
    let mut ips = interfaces();
    let mut ultimo = Instant::now();
    loop {
        if esperar(parar, Duration::from_secs(5)) {
            return;
        }
        let ahora = interfaces();
        if ahora != ips || ultimo.elapsed() >= REANUNCIO {
            ips = ahora;
            anunciar(uuid, puerto, true);
            ultimo = Instant::now();
        }
    }
}

/// Espera `t` salvo que haya que parar (devuelve `true` entonces).
fn esperar(parar: &AtomicBool, t: Duration) -> bool {
    let fin = Instant::now() + t;
    while Instant::now() < fin {
        if parar.load(Ordering::Relaxed) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    parar.load(Ordering::Relaxed)
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn versiones() {
        assert!(super::version_compatible("urn:schemas-upnp-org:device:MediaRenderer:1", "urn:schemas-upnp-org:device:MediaRenderer:1"));
        assert!(!super::version_compatible("urn:schemas-upnp-org:device:MediaRenderer:2", "urn:schemas-upnp-org:device:MediaRenderer:1"));
    }
}
