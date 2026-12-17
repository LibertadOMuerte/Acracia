//! Cliente HTTP de la aplicación (AutoEQ, MusicBrainz, AcoustID, Cover Art
//! Archive, el instalador de Equalizer APO) y el escape de URL.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

const PLAZO_CONEXION: Duration = Duration::from_secs(10);
const PLAZO_PETICION: Duration = Duration::from_secs(45);
/// Respuestas que se tratan aparte.
pub const NO_ENCONTRADO: u16 = 404;
pub const SERVICIO_NO_DISPONIBLE: u16 = 503;
/// Escape de URL: `%` y dos cifras hexadecimales.
const LARGO_ESCAPE: usize = 3;
const BASE_HEX: u32 = 16;

fn cliente_http() -> ureq::AgentBuilder {
    let mut raices = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    if let Ok(propios) = rustls_native_certs::load_native_certs() {
        raices.add_parsable_certificates(propios);
    }
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("versiones de TLS")
        .with_root_certificates(raices)
        .with_no_client_auth();
    ureq::AgentBuilder::new().tls_config(Arc::new(tls)).timeout_connect(PLAZO_CONEXION)
}

/// El agente compartido: certificados de Mozilla y además los del sistema
/// (Windows no siempre tiene todas las raíces descargadas, y un proxy de
/// empresa usa la suya), y el proxy del entorno.
pub fn agente() -> &'static ureq::Agent {
    static AGENTE: OnceLock<ureq::Agent> = OnceLock::new();
    AGENTE.get_or_init(|| {
        cliente_http()
            .try_proxy_from_env(true)
            .timeout(PLAZO_PETICION)
            .user_agent(concat!("ReproductorHiFi/", env!("CARGO_PKG_VERSION")))
            .build()
    })
}

/// Escapa todo menos los caracteres no reservados de una URL
/// (letras y cifras ASCII, `-`, `.`, `_`, `~`).
pub fn codificar(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * LARGO_ESCAPE);
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Deshace los `%XX` de una URL; `None` si un escape está mal o el
/// resultado no es UTF-8.
pub fn decodificar(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + LARGO_ESCAPE)?).ok()?;
            out.push(u8::from_str_radix(h, BASE_HEX).ok()?);
            i += LARGO_ESCAPE;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn ida_y_vuelta() {
        let s = "oratory1990/over-ear/Sennheiser HD 650 (2020)?#ñ";
        let c = codificar(s);
        assert_eq!(c, "oratory1990%2Fover-ear%2FSennheiser%20HD%20650%20%282020%29%3F%23%C3%B1");
        assert_eq!(decodificar(&c).as_deref(), Some(s));
        assert_eq!(decodificar("%zz"), None);
        assert_eq!(decodificar("%4"), None);
    }
}
