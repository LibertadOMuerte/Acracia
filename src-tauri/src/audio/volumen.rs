//! Volumen por hardware del DAC (§8.2 punto 11, §4e).
//!
//! El volumen se cambia en el propio aparato, nunca en las muestras: lo que
//! el reproductor entrega sigue siendo bit-perfect y la huella CRC lo sigue
//! comprobando. Si el aparato no tiene volumen por hardware se dice, y no se
//! sustituye por un volumen digital.
//!
//! - **WASAPI:** `IAudioEndpointVolume` del extremo. Solo se ofrece si
//!   `QueryHardwareSupport` dice que el volumen es del aparato: en modo
//!   exclusivo Windows no aplica volumen por software (el control no haría
//!   nada) y en compartido lo aplicaría su mezclador, en digital.
//! - **ASIO:** el estándar no tiene control de volumen. Se usa el del mismo
//!   DAC visto como extremo de Windows: el volumen por hardware es del
//!   aparato y vale para cualquier driver que lo esté usando. El extremo se
//!   sugiere por el nombre y se puede elegir a mano.
//! - **ALSA (`hw:`):** el control de volumen del mezclador de la tarjeta (en
//!   un DAC USB, la «feature unit» del propio DAC).
//! - **Resto** (PipeWire compartido, simulado, archivo): sin volumen por
//!   hardware.
//!
//! Al arrancar no se toca el volumen: se lee el que tenga el aparato.

use serde::Serialize;

/// Valor guardado del enlace de ASIO que significa «ninguno».
pub const SIN_ENLACE: &str = "ninguno";
/// Palabras que no sirven para emparejar un driver ASIO con su extremo de
/// Windows (las llevan casi todos los nombres).
const GENERICAS: [&str; 16] = [
    "asio", "usb", "audio", "driver", "device", "dac", "speakers", "speaker", "altavoces", "auriculares",
    "headphones", "output", "salida", "digital", "high", "definition",
];
/// Letras mínimas de una palabra para emparejar nombres (más cortas son
/// siglas o números de modelo que se repiten).
const LETRAS_MIN_PALABRA: usize = 3;

/// Solo para `examples/prueba_volumen` bajo Wine, que dice que ningún
/// extremo tiene volumen por hardware: trata el volumen del extremo como si
/// lo fuera para ejercitar las llamadas de lectura y escritura. La
/// aplicación nunca lo activa.
static FORZAR_HARDWARE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Estado del volumen de la salida elegida.
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct Volumen {
    /// Hay volumen por hardware y se puede mover.
    pub hardware: bool,
    /// Qué se controla: el extremo de Windows o el control del mezclador.
    pub nombre: String,
    /// Por dónde: «IAudioEndpointVolume», «mezclador ALSA».
    pub via: String,
    /// Nivel actual y rango. En dB, salvo que el driver no dé la escala en
    /// dB (`en_db` falso): entonces son pasos del control.
    pub nivel: f64,
    pub minimo: f64,
    pub maximo: f64,
    /// Paso del control (0 si no se sabe).
    pub paso: f64,
    pub en_db: bool,
    /// Silencio por hardware: `None` si el aparato no lo tiene.
    pub silencio: Option<bool>,
    /// Si no hay volumen por hardware, por qué (se muestra tal cual).
    pub motivo: Option<String>,
    /// Con ASIO: qué extremo de Windows lleva el volumen.
    pub asio: Option<EnlaceAsio>,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct EnlaceAsio {
    pub driver: String,
    /// Extremo cuyo volumen se usa (elegido o sugerido), si hay.
    pub enlazado: Option<String>,
    /// `true` si lo eligió el usuario; `false` si es la sugerencia por nombre.
    pub elegido: bool,
    /// Extremos de Windows con volumen por hardware.
    pub candidatos: Vec<Candidato>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Candidato {
    pub id: String,
    pub nombre: String,
    /// El nombre se parece al del driver ASIO.
    pub sugerido: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cambio {
    /// Nivel absoluto, en la unidad de `Volumen::nivel`.
    Nivel(f64),
    Silencio(bool),
}

#[doc(hidden)]
pub fn forzar_hardware_para_pruebas() {
    FORZAR_HARDWARE.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[allow(dead_code)]
fn forzado() -> bool {
    FORZAR_HARDWARE.load(std::sync::atomic::Ordering::Relaxed)
}

fn sin_hardware(nombre: impl Into<String>, via: &str, motivo: impl Into<String>) -> Volumen {
    Volumen { nombre: nombre.into(), via: via.into(), motivo: Some(motivo.into()), ..Default::default() }
}

/// Lleva un nivel pedido al rango del control (y a su paso, si lo tiene).
pub fn ajustar(v: &Volumen, nivel: f64) -> f64 {
    if !nivel.is_finite() {
        return v.nivel;
    }
    let mut n = nivel.clamp(v.minimo, v.maximo);
    if v.paso > 0.0 {
        n = v.minimo + ((n - v.minimo) / v.paso).round() * v.paso;
        n = n.clamp(v.minimo, v.maximo);
    }
    n
}

/// Palabras de un nombre que sirven para emparejar un driver ASIO con su
/// extremo de Windows (sin las genéricas).
fn palabras(nombre: &str) -> Vec<String> {
    nombre
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|p| p.chars().count() >= LETRAS_MIN_PALABRA && !GENERICAS.contains(p))
        .map(str::to_string)
        .collect()
}

/// ¿El extremo `extremo` parece el mismo aparato que el driver ASIO?
pub fn parecido(driver: &str, extremo: &str) -> bool {
    let a = palabras(driver);
    let b = palabras(extremo);
    a.iter().any(|p| b.contains(p))
}

/// Elige el extremo de un driver ASIO: el guardado (si sigue existiendo),
/// ninguno si así se eligió, o el único sugerido por el nombre.
pub fn elegir_enlace(driver: &str, guardado: Option<&str>, mut candidatos: Vec<Candidato>) -> EnlaceAsio {
    for c in &mut candidatos {
        c.sugerido = parecido(driver, &c.nombre);
    }
    let (enlazado, elegido) = match guardado.filter(|g| !g.is_empty()) {
        Some(SIN_ENLACE) => (None, true),
        Some(id) if candidatos.iter().any(|c| c.id == id) => (Some(id.to_string()), true),
        _ => {
            let sugeridos: Vec<_> = candidatos.iter().filter(|c| c.sugerido).collect();
            (if sugeridos.len() == 1 { Some(sugeridos[0].id.clone()) } else { None }, false)
        }
    };
    EnlaceAsio { driver: driver.to_string(), enlazado, elegido, candidatos }
}

/// Estado del volumen de la salida `dispositivo` (identificador como en
/// `dispositivos.rs`). `enlace_asio`: extremo guardado para el driver ASIO.
pub fn estado(dispositivo: &str, enlace_asio: Option<&str>) -> Volumen {
    if let Some(v) = simulado::estado(dispositivo) {
        return v;
    }
    plataforma::estado(dispositivo, enlace_asio).unwrap_or_else(|| otro(dispositivo))
}

/// Cambia el volumen o el silencio y devuelve el estado nuevo.
pub fn cambiar(dispositivo: &str, enlace_asio: Option<&str>, cambio: Cambio) -> Result<Volumen, String> {
    if let Some(r) = simulado::cambiar(dispositivo, cambio) {
        return r;
    }
    plataforma::cambiar(dispositivo, enlace_asio, cambio)
        .unwrap_or_else(|| Err(otro(dispositivo).motivo.unwrap_or_default()))
}

/// Volumen por hardware de mentira para las salidas `simulado…`, solo para
/// las pruebas (`simular`): sin él no tienen volumen. Apunta cada cambio
/// con su hora para comprobar cuándo lo mueve el motor.
pub mod simulado {
    use std::sync::Mutex;
    use std::time::Instant;

    use super::{ajustar, Cambio, Volumen};

    /// Rango del volumen simulado, en dB.
    const MINIMO_DB: f64 = -60.0;
    const MAXIMO_DB: f64 = 0.0;

    struct Control {
        nivel: f64,
        cambios: Vec<(Instant, f64)>,
    }

    static CONTROL: Mutex<Option<Control>> = Mutex::new(None);

    fn volumen(nivel: f64) -> Volumen {
        Volumen {
            hardware: true,
            nombre: "simulado".into(),
            via: "simulado".into(),
            nivel,
            minimo: MINIMO_DB,
            maximo: MAXIMO_DB,
            paso: 0.0,
            en_db: true,
            ..Default::default()
        }
    }

    /// Da volumen por hardware (en dB, −60…0) a las salidas simuladas.
    #[doc(hidden)]
    pub fn simular(nivel: f64) {
        *CONTROL.lock().unwrap_or_else(|e| e.into_inner()) = Some(Control { nivel, cambios: Vec::new() });
    }

    /// El DAC simulado cambia de volumen por su cuenta (no cuenta como cambio).
    #[doc(hidden)]
    pub fn poner(nivel: f64) {
        if let Some(c) = CONTROL.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            c.nivel = nivel;
        }
    }

    /// Cambios hechos con `cambiar` (hora, nivel nuevo).
    #[doc(hidden)]
    pub fn cambios() -> Vec<(Instant, f64)> {
        CONTROL.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|c| c.cambios.clone()).unwrap_or_default()
    }

    pub(super) fn estado(dispositivo: &str) -> Option<Volumen> {
        if !dispositivo.starts_with("simulado") {
            return None;
        }
        CONTROL.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|c| volumen(c.nivel))
    }

    pub(super) fn cambiar(dispositivo: &str, cambio: Cambio) -> Option<Result<Volumen, String>> {
        if !dispositivo.starts_with("simulado") {
            return None;
        }
        let mut g = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
        let c = g.as_mut()?;
        Some(match cambio {
            Cambio::Nivel(n) => {
                c.nivel = ajustar(&volumen(c.nivel), n);
                c.cambios.push((Instant::now(), c.nivel));
                Ok(volumen(c.nivel))
            }
            Cambio::Silencio(_) => Err("El aparato no tiene silencio por hardware.".into()),
        })
    }
}

/// Salidas sin control de volumen.
fn otro(dispositivo: &str) -> Volumen {
    if dispositivo.starts_with("simulado") || dispositivo.starts_with("archivo:") {
        return sin_hardware("", "", "La salida de prueba no tiene volumen.");
    }
    if dispositivo.starts_with("alsa-compartido:") {
        return sin_hardware(
            "PipeWire",
            "",
            "En compartido el volumen es digital y lo pone PipeWire. El reproductor no lo toca.",
        );
    }
    sin_hardware("", "", "Esta salida no tiene volumen por hardware en este sistema.")
}

// ---------------------------------------------------------------------------
// Windows: IAudioEndpointVolume.

#[cfg(windows)]
mod plataforma {
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{eRender, IMMDevice};
    use windows::Win32::System::Com::CLSCTX_ALL;

    use super::{elegir_enlace, sin_hardware, Cambio, Candidato, Volumen};
    use crate::audio::salida::wasapi;

    /// `ENDPOINT_HARDWARE_SUPPORT_VOLUME` y `_MUTE` (endpointvolume.h).
    const SOPORTE_VOLUMEN: u32 = 0x1;
    const SOPORTE_SILENCIO: u32 = 0x2;
    const VIA: &str = "IAudioEndpointVolume";

    struct Control {
        v: IAudioEndpointVolume,
        soporte: u32,
    }

    fn control(d: &IMMDevice) -> Result<Control, String> {
        unsafe {
            let v: IAudioEndpointVolume =
                d.Activate(CLSCTX_ALL, None).map_err(|e| format!("Windows no da el control de volumen del aparato: {}", wasapi::explicar(e.code())))?;
            let mut soporte = v.QueryHardwareSupport().unwrap_or(0);
            if super::forzado() {
                soporte |= SOPORTE_VOLUMEN | SOPORTE_SILENCIO;
            }
            Ok(Control { v, soporte })
        }
    }

    fn leer(c: &Control, nombre: String) -> Volumen {
        let mut vol = Volumen { nombre, via: VIA.into(), en_db: true, ..Default::default() };
        unsafe {
            let (mut min, mut max, mut paso) = (0f32, 0f32, 0f32);
            if c.v.GetVolumeRange(&mut min, &mut max, &mut paso).is_err() {
                vol.motivo = Some("El driver no da el rango de su volumen por hardware.".into());
                return vol;
            }
            let Ok(nivel) = c.v.GetMasterVolumeLevel() else {
                vol.motivo = Some("El driver no da el nivel de su volumen por hardware.".into());
                return vol;
            };
            vol.hardware = true;
            vol.minimo = min as f64;
            vol.maximo = max as f64;
            vol.paso = paso.max(0.0) as f64;
            vol.nivel = nivel as f64;
            if c.soporte & SOPORTE_SILENCIO != 0 {
                vol.silencio = c.v.GetMute().ok().map(|b| b.as_bool());
            }
        }
        vol
    }

    fn sin_volumen_del_aparato(nombre: String, exclusivo: bool) -> Volumen {
        sin_hardware(
            nombre,
            VIA,
            if exclusivo {
                "El DAC no ofrece volumen por hardware. En exclusivo no hay volumen digital: ajústalo en el DAC o el amplificador."
            } else {
                "Sin volumen por hardware: en compartido manda el volumen de Windows. El reproductor no lo toca."
            },
        )
    }

    /// Extremo de Windows de una salida WASAPI, o el enlazado a un driver
    /// ASIO.
    enum Destino {
        Wasapi { id: String, exclusivo: bool },
        Asio { driver: String },
    }

    fn destino(dispositivo: &str) -> Option<Destino> {
        if let Some(id) = dispositivo.strip_prefix("wasapi:") {
            return Some(Destino::Wasapi { id: id.into(), exclusivo: true });
        }
        if let Some(id) = dispositivo.strip_prefix("wasapi-compartido:") {
            return Some(Destino::Wasapi { id: id.into(), exclusivo: false });
        }
        dispositivo.strip_prefix("asio:").map(|d| Destino::Asio { driver: d.into() })
    }

    /// Extremos activos con volumen por hardware.
    fn candidatos() -> Vec<Candidato> {
        let mut v = Vec::new();
        for d in wasapi::extremos(eRender) {
            let Ok(c) = control(&d) else { continue };
            if c.soporte & SOPORTE_VOLUMEN == 0 {
                continue;
            }
            if let Some(id) = wasapi::id_de(&d) {
                v.push(Candidato { id, nombre: wasapi::nombre_amigable(&d), sugerido: false });
            }
        }
        v
    }

    fn nombre_driver(driver: &str) -> String {
        #[cfg(target_pointer_width = "64")]
        if let Some(d) = crate::audio::salida::asio::listar().into_iter().find(|d| d.nombre == driver) {
            return d.visible().to_string();
        }
        driver.to_string()
    }

    /// Abre el control de la salida, o explica por qué no hay.
    fn abrir(dispositivo: &str, enlace: Option<&str>) -> Option<Result<(Control, Volumen), Volumen>> {
        wasapi::iniciar_com();
        Some(match destino(dispositivo)? {
            Destino::Wasapi { id, exclusivo } => {
                let d = match wasapi::dispositivo(&id) {
                    Ok(d) => d,
                    Err(e) => return Some(Err(sin_hardware("", VIA, e))),
                };
                let nombre = wasapi::nombre_amigable(&d);
                match control(&d) {
                    Err(e) => Err(sin_hardware(nombre, VIA, e)),
                    Ok(c) if c.soporte & SOPORTE_VOLUMEN == 0 => Err(sin_volumen_del_aparato(nombre, exclusivo)),
                    Ok(c) => {
                        let v = leer(&c, nombre);
                        if v.hardware { Ok((c, v)) } else { Err(v) }
                    }
                }
            }
            Destino::Asio { driver } => {
                let visible = nombre_driver(&driver);
                let enlace_asio = elegir_enlace(&visible, enlace, candidatos());
                let elegido = enlace_asio.enlazado.clone().and_then(|id| {
                    let d = wasapi::dispositivo(&id).ok()?;
                    let c = control(&d).ok()?;
                    let v = leer(&c, wasapi::nombre_amigable(&d));
                    v.hardware.then_some((c, v))
                });
                match elegido {
                    Some((c, mut v)) => {
                        v.asio = Some(enlace_asio);
                        Ok((c, v))
                    }
                    None => {
                        let motivo = if enlace_asio.candidatos.is_empty() {
                            "ASIO no tiene volumen y ninguna salida de Windows lo tiene por hardware. Ajústalo en el DAC o el amplificador."
                        } else if enlace_asio.elegido {
                            "ASIO no tiene volumen y elegiste no usar el de Windows. Ajústalo en el DAC o el amplificador."
                        } else {
                            "ASIO no tiene volumen. Si tu DAC lo tiene por hardware, elige su salida en «Volumen con ASIO»."
                        };
                        let mut v = sin_hardware(visible, "ASIO", motivo);
                        v.asio = Some(enlace_asio);
                        Err(v)
                    }
                }
            }
        })
    }

    pub fn estado(dispositivo: &str, enlace: Option<&str>) -> Option<Volumen> {
        Some(match abrir(dispositivo, enlace)? {
            Ok((_, v)) => v,
            Err(v) => v,
        })
    }

    pub fn cambiar(dispositivo: &str, enlace: Option<&str>, cambio: Cambio) -> Option<Result<Volumen, String>> {
        let (c, v) = match abrir(dispositivo, enlace)? {
            Ok(x) => x,
            Err(v) => return Some(Err(v.motivo.unwrap_or_else(|| "Sin volumen por hardware.".into()))),
        };
        let r = unsafe {
            match cambio {
                Cambio::Nivel(n) => c.v.SetMasterVolumeLevel(super::ajustar(&v, n) as f32, std::ptr::null()),
                Cambio::Silencio(s) if v.silencio.is_some() => c.v.SetMute(s, std::ptr::null()),
                Cambio::Silencio(_) => return Some(Err("El aparato no tiene silencio por hardware.".into())),
            }
        };
        if let Err(e) = r {
            return Some(Err(format!("El driver rechazó el cambio de volumen: {}", wasapi::explicar(e.code()))));
        }
        let mut nuevo = leer(&c, v.nombre.clone());
        nuevo.asio = v.asio;
        Some(Ok(nuevo))
    }
}

// ---------------------------------------------------------------------------
// Linux: mezclador ALSA de la tarjeta.

#[cfg(target_os = "linux")]
mod plataforma {
    use alsa::mixer::{Mixer, Selem, SelemChannelId, SelemId};

    use super::{ajustar, sin_hardware, Cambio, Volumen};

    const VIA: &str = "mezclador ALSA";
    /// Controles de reproducción, del preferido al último; los demás van
    /// detrás de todos.
    const PREFERIDOS: [&[&str]; 5] = [&["Master"], &["PCM"], &["Headphone", "Headphones"], &["Speaker"], &["Front"]];

    /// `hw:CARD=BHD,DEV=0` → `hw:CARD=BHD`; `hw:1,0` → `hw:1`.
    pub fn tarjeta(id: &str) -> Option<String> {
        let resto = id.strip_prefix("hw:")?;
        let carta = resto.split(',').next()?;
        (!carta.is_empty()).then(|| format!("hw:{carta}"))
    }

    /// Preferencia de los controles de reproducción: el principal primero.
    fn prioridad(nombre: &str) -> u32 {
        PREFERIDOS.iter().position(|nombres| nombres.contains(&nombre)).unwrap_or(PREFERIDOS.len()) as u32
    }

    /// El control de volumen de reproducción principal de la tarjeta.
    fn elegido(m: &Mixer) -> Option<SelemId> {
        let mut mejor: Option<(u32, SelemId)> = None;
        for e in m.iter() {
            let Some(s) = Selem::new(e) else { continue };
            if !s.has_playback_volume() {
                continue;
            }
            let Ok(id) = s.get_id().get_name().map(str::to_string) else { continue };
            let p = prioridad(&id);
            if mejor.as_ref().is_none_or(|(q, _)| p < *q) {
                mejor = Some((p, SelemId::new(&id, s.get_id().get_index())));
            }
        }
        mejor.map(|(_, id)| id)
    }

    fn leer(s: &Selem, nombre: &str) -> Volumen {
        let mut v = Volumen { hardware: true, nombre: nombre.to_string(), via: VIA.into(), ..Default::default() };
        let canal = SelemChannelId::mono();
        let (lo, hi) = s.get_playback_volume_range();
        let (dlo, dhi) = s.get_playback_db_range();
        if dhi.0 > dlo.0 {
            v.en_db = true;
            v.minimo = dlo.to_db() as f64;
            v.maximo = dhi.to_db() as f64;
            v.paso = if hi > lo { (v.maximo - v.minimo) / (hi - lo) as f64 } else { 0.0 };
            v.nivel = s.get_playback_vol_db(canal).map(|d| d.to_db() as f64).unwrap_or(v.minimo);
        } else {
            v.minimo = lo as f64;
            v.maximo = hi as f64;
            v.paso = 1.0;
            v.nivel = s.get_playback_volume(canal).unwrap_or(lo) as f64;
        }
        if s.has_playback_switch() {
            // En ALSA el interruptor vale 1 cuando suena.
            v.silencio = s.get_playback_switch(canal).ok().map(|x| x == 0);
        }
        v
    }

    fn abrir(dispositivo: &str) -> Option<Result<(Mixer, SelemId, String), Volumen>> {
        let tarjeta = tarjeta(dispositivo)?;
        let m = match Mixer::new(&tarjeta, false) {
            Ok(m) => m,
            Err(e) => return Some(Err(sin_hardware(tarjeta.clone(), VIA, format!("No se pudo abrir el mezclador de {tarjeta}: {e}")))),
        };
        Some(match elegido(&m) {
            Some(id) => {
                let nombre = format!("«{}» de {tarjeta}", id.get_name().unwrap_or("?"));
                Ok((m, id, nombre))
            }
            None => Err(sin_hardware(
                tarjeta,
                VIA,
                "El DAC no tiene volumen por hardware. No hay volumen digital: ajústalo en el DAC o el amplificador.",
            )),
        })
    }

    pub fn estado(dispositivo: &str, _enlace: Option<&str>) -> Option<Volumen> {
        Some(match abrir(dispositivo)? {
            Ok((m, id, nombre)) => match m.find_selem(&id) {
                Some(s) => leer(&s, &nombre),
                None => sin_hardware(nombre, VIA, "El control de volumen desapareció del mezclador."),
            },
            Err(v) => v,
        })
    }

    pub fn cambiar(dispositivo: &str, _enlace: Option<&str>, cambio: Cambio) -> Option<Result<Volumen, String>> {
        let (m, id, nombre) = match abrir(dispositivo)? {
            Ok(x) => x,
            Err(v) => return Some(Err(v.motivo.unwrap_or_default())),
        };
        let Some(s) = m.find_selem(&id) else { return Some(Err("El control de volumen desapareció del mezclador.".into())) };
        let v = leer(&s, &nombre);
        let r = match cambio {
            Cambio::Nivel(n) => {
                let n = ajustar(&v, n);
                if v.en_db {
                    s.set_playback_db_all(alsa::mixer::MilliBel::from_db(n as f32), alsa::Round::Floor)
                } else {
                    s.set_playback_volume_all(n.round() as i64)
                }
            }
            Cambio::Silencio(si) if v.silencio.is_some() => s.set_playback_switch_all(if si { 0 } else { 1 }),
            Cambio::Silencio(_) => return Some(Err("El aparato no tiene silencio por hardware.".into())),
        };
        if let Err(e) = r {
            return Some(Err(format!("ALSA rechazó el cambio de volumen: {e}")));
        }
        // Leer de nuevo lo que quedó (el driver redondea a su paso).
        let _ = m.handle_events();
        Some(Ok(match m.find_selem(&id) {
            Some(s) => leer(&s, &nombre),
            None => v,
        }))
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod plataforma {
    use super::{Cambio, Volumen};
    pub fn estado(_: &str, _: Option<&str>) -> Option<Volumen> {
        None
    }
    pub fn cambiar(_: &str, _: Option<&str>, _: Cambio) -> Option<Result<Volumen, String>> {
        None
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn cand(id: &str, nombre: &str) -> Candidato {
        Candidato { id: id.into(), nombre: nombre.into(), sugerido: false }
    }

    #[test]
    fn empareja_driver_asio_con_su_extremo() {
        assert!(parecido("TempoTec USB Audio Driver", "Altavoces (Sonata BHD TempoTec)"));
        assert!(!parecido("TempoTec USB Audio Driver", "Altavoces (Realtek High Definition Audio)"));
        // Las palabras genéricas no cuentan.
        assert!(!parecido("USB Audio ASIO Driver", "Altavoces (USB Audio Device)"));
    }

    #[test]
    fn enlace_asio() {
        let c = vec![cand("a", "Altavoces (Realtek(R) Audio)"), cand("b", "Altavoces (TempoTec Sonata BHD)")];
        // Sin elegir: la única sugerencia.
        let e = elegir_enlace("TempoTec ASIO", None, c.clone());
        assert_eq!(e.enlazado.as_deref(), Some("b"));
        assert!(!e.elegido);
        assert!(e.candidatos[1].sugerido && !e.candidatos[0].sugerido);
        // Elegido a mano.
        let e = elegir_enlace("TempoTec ASIO", Some("a"), c.clone());
        assert_eq!((e.enlazado.as_deref(), e.elegido), (Some("a"), true));
        // «Ninguno».
        let e = elegir_enlace("TempoTec ASIO", Some(SIN_ENLACE), c.clone());
        assert_eq!((e.enlazado, e.elegido), (None, true));
        // Guardado que ya no existe: vuelve a la sugerencia.
        let e = elegir_enlace("TempoTec ASIO", Some("z"), c.clone());
        assert_eq!((e.enlazado.as_deref(), e.elegido), (Some("b"), false));
        // Sin parecido: no se adivina.
        let e = elegir_enlace("ASIO4ALL v2", None, c);
        assert_eq!(e.enlazado, None);
    }

    #[test]
    fn ajusta_al_rango_y_al_paso() {
        let v = Volumen { hardware: true, minimo: -127.5, maximo: 0.0, paso: 0.5, en_db: true, nivel: -20.0, ..Default::default() };
        assert_eq!(ajustar(&v, 6.0), 0.0);
        assert_eq!(ajustar(&v, -200.0), -127.5);
        assert_eq!(ajustar(&v, -20.3), -20.5);
        assert_eq!(ajustar(&v, -20.2), -20.0);
        assert_eq!(ajustar(&v, f64::NAN), -20.0);
    }

    #[test]
    fn salidas_sin_volumen() {
        let v = estado("simulado:", None);
        assert!(!v.hardware && v.motivo.is_some());
        let v = estado("alsa-compartido:default", None);
        assert!(!v.hardware && v.motivo.unwrap().contains("PipeWire"));
        assert!(cambiar("simulado:", None, Cambio::Nivel(-10.0)).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn nombre_de_tarjeta() {
        assert_eq!(plataforma::tarjeta("hw:CARD=BHD,DEV=0").as_deref(), Some("hw:CARD=BHD"));
        assert_eq!(plataforma::tarjeta("hw:1,0").as_deref(), Some("hw:1"));
        assert_eq!(plataforma::tarjeta("alsa-compartido:default"), None);
    }
}
