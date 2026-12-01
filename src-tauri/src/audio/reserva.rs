//! Reserva de la tarjeta frente a WirePlumber/PulseAudio con el protocolo
//! `org.freedesktop.ReserveDevice1` (§4.1). WirePlumber tiene cada tarjeta
//! con prioridad −20; el reproductor la pide con prioridad 10, como JACK.
//!
//! La reserva la retiene el motor durante toda la sesión: soltarla y volver
//! a pedirla en milisegundos hacía que WirePlumber perdiera la tarjeta.

use zbus::blocking::{Connection, Proxy};
use zbus::fdo::{RequestNameFlags, RequestNameReply};
use zbus::interface;

pub const PRIORIDAD: i32 = 10;

struct Objeto {
    dispositivo: String,
}

#[interface(name = "org.freedesktop.ReserveDevice1")]
impl Objeto {
    /// Otro programa pide la tarjeta: solo se cede a uno de mayor prioridad.
    fn request_release(&self, priority: i32) -> bool {
        priority > PRIORIDAD
    }

    #[zbus(property)]
    fn priority(&self) -> i32 {
        PRIORIDAD
    }

    #[zbus(property)]
    fn application_name(&self) -> String {
        "Acracia".into()
    }

    #[zbus(property)]
    fn application_device_name(&self) -> String {
        self.dispositivo.clone()
    }
}

/// Mientras exista, la tarjeta es del reproductor.
pub struct Reserva {
    conexion: Connection,
    nombre: String,
    pub tarjeta: i32,
}

impl Reserva {
    /// Reserva la tarjeta `tarjeta` (índice ALSA). Siempre antes de abrir el
    /// PCM, aunque la tarjeta parezca libre.
    pub fn pedir(tarjeta: i32, dispositivo: &str) -> Result<Self, String> {
        let nombre = format!("org.freedesktop.ReserveDevice1.Audio{tarjeta}");
        let ruta = format!("/org/freedesktop/ReserveDevice1/Audio{tarjeta}");
        let e = |e: zbus::Error| format!("Reserva D-Bus de la tarjeta {tarjeta}: {e}");
        let conexion = Connection::session().map_err(e)?;
        conexion
            .object_server()
            .at(ruta.as_str(), Objeto { dispositivo: dispositivo.into() })
            .map_err(e)?;
        let banderas = RequestNameFlags::DoNotQueue | RequestNameFlags::AllowReplacement;
        let r = conexion.request_name_with_flags(nombre.as_str(), banderas).map_err(e)?;
        if r != RequestNameReply::PrimaryOwner && r != RequestNameReply::AlreadyOwner {
            // Alguien la tiene: pedirle que la suelte.
            let proxy = Proxy::new(&conexion, nombre.as_str(), ruta.as_str(), "org.freedesktop.ReserveDevice1")
                .map_err(e)?;
            let cedida: bool = proxy.call("RequestRelease", &(PRIORIDAD,)).map_err(e)?;
            if !cedida {
                return Err(format!("Otro programa con más prioridad tiene la tarjeta {tarjeta}"));
            }
            let banderas = banderas | RequestNameFlags::ReplaceExisting;
            let r = conexion.request_name_with_flags(nombre.as_str(), banderas).map_err(e)?;
            if r != RequestNameReply::PrimaryOwner && r != RequestNameReply::AlreadyOwner {
                return Err(format!("No se pudo reservar la tarjeta {tarjeta}"));
            }
        }
        Ok(Reserva { conexion, nombre, tarjeta })
    }
}

impl Drop for Reserva {
    fn drop(&mut self) {
        let _ = self.conexion.release_name(self.nombre.as_str());
    }
}

/// Índice ALSA de la tarjeta de un nombre `hw:CARD=<id>,DEV=<n>` o `hw:<n>,<m>`.
pub fn indice_tarjeta(dispositivo: &str) -> Option<i32> {
    let resto = dispositivo.strip_prefix("hw:")?;
    let tarjeta = resto.split(',').next()?;
    let tarjeta = tarjeta.strip_prefix("CARD=").unwrap_or(tarjeta);
    if let Ok(n) = tarjeta.parse::<i32>() {
        return Some(n);
    }
    let c = std::ffi::CString::new(tarjeta).ok()?;
    alsa::card::Card::from_str(&c).ok().map(|c| c.get_index())
}
