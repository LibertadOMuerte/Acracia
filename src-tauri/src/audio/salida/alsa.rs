//! Salida ALSA (Linux, §4).
//!
//! Exclusiva: `hw:` sin capa `plug`, frecuencia exacta (si el DAC no la
//! acepta se rechaza), formato que conserva todos los bits, dither solo al
//! reducir bits y verificación en `/proc/asound`. La reserva de la tarjeta
//! frente a WirePlumber la retiene el motor durante la sesión (`reserva.rs`).
//!
//! Compartida: el dispositivo `default` (PipeWire), que puede remuestrear.

use std::time::{Duration, Instant};

use alsa::pcm::{Access, Format, HwParams, State, PCM};
use alsa::{Direction, ValueOr};

use super::{Comun, ErrorApertura, Modo, Negociado, Salida};
use crate::audio::formato::{Bloque, FormatoMuestra, OpcionesSalida, Origen, BITS_S32};

/// `EBUSY` de Linux: el dispositivo está ocupado.
const EBUSY: i32 = 16;
/// Mientras PipeWire termina de cerrar se reintenta hasta este plazo, con
/// esta pausa.
const PLAZO_OCUPADO: Duration = Duration::from_secs(2);
const PAUSA_OCUPADO: Duration = Duration::from_millis(50);
/// Búfer y periodo que se piden a la tarjeta, en microsegundos.
const BUFER_US: u32 = 200_000;
const PERIODO_US: u32 = 50_000;

pub struct SalidaAlsa {
    nombre: String,
    modo: Modo,
    pcm: PCM,
    comun: Comun,
    pausa_hw: bool,
    pausado: bool,
    tarjeta: Option<(i32, u32, u32)>,
    /// Frames del búfer negociado con el driver.
    bufer: usize,
}

fn formato_alsa(f: FormatoMuestra) -> Format {
    match f {
        FormatoMuestra::S16 => Format::S16LE,
        FormatoMuestra::S24Empaquetado => Format::S243LE,
        FormatoMuestra::S24En32Bajo => Format::S24LE,
        FormatoMuestra::S32 { .. } => Format::S32LE,
        FormatoMuestra::F32 => Format::FloatLE,
    }
}

/// Abre el PCM reintentando hasta 2 s mientras PipeWire termina de cerrar (EBUSY).
fn abrir_pcm(nombre: &str) -> Result<PCM, ErrorApertura> {
    let inicio = Instant::now();
    loop {
        match PCM::new(nombre, Direction::Playback, false) {
            Ok(p) => return Ok(p),
            Err(e) if e.errno() == EBUSY && inicio.elapsed() < PLAZO_OCUPADO => {
                std::thread::sleep(PAUSA_OCUPADO);
            }
            Err(e) if e.errno() == EBUSY => {
                return Err(ErrorApertura::dispositivo(format!("{nombre} está ocupado por otro programa")));
            }
            Err(e) => return Err(ErrorApertura::dispositivo(format!("No se puede abrir {nombre}: {e}"))),
        }
    }
}

impl SalidaAlsa {
    pub fn abrir(nombre: &str, origen: &Origen, modo: Modo, opciones: OpcionesSalida) -> Result<Self, ErrorApertura> {
        let pcm = abrir_pcm(nombre)?;
        Self::configurar(pcm, nombre, origen, modo, opciones)
    }

    fn configurar(
        pcm: PCM,
        nombre: &str,
        origen: &Origen,
        modo: Modo,
        opciones: OpcionesSalida,
    ) -> Result<Self, ErrorApertura> {
        // Los fallos genéricos de ALSA son del dispositivo; los de formato
        // (frecuencia, canales) son de la pista y se indican aparte.
        let disp = |e: alsa::Error| ErrorApertura::dispositivo(e.to_string());
        let formato = {
            let hwp = HwParams::any(&pcm).map_err(disp)?;
            hwp.set_access(Access::RWInterleaved).map_err(disp)?;
            hwp.set_channels(origen.canales as u32)
                .map_err(|_| ErrorApertura::formato(format!("El dispositivo no acepta {} canales", origen.canales)))?;
            if modo == Modo::Exclusivo {
                hwp.set_rate_resample(false).map_err(disp)?;
            }
            if hwp.test_rate(origen.frecuencia).is_err() {
                return Err(ErrorApertura::formato(format!(
                    "El DAC no acepta {} Hz. No se remuestrea: elige otro dispositivo o la salida compartida.",
                    origen.frecuencia
                )));
            }
            hwp.set_rate(origen.frecuencia, ValueOr::Nearest).map_err(disp)?;
            let candidatos = if modo == Modo::Exclusivo {
                FormatoMuestra::preferencias(origen)
            } else {
                vec![FormatoMuestra::S32 { validos: BITS_S32 }, FormatoMuestra::S16]
            };
            let formato = candidatos
                .into_iter()
                .find(|f| hwp.test_format(formato_alsa(*f)).is_ok())
                .ok_or_else(|| ErrorApertura::formato("El dispositivo no acepta ningún formato entero conocido"))?;
            hwp.set_format(formato_alsa(formato)).map_err(disp)?;
            hwp.set_buffer_time_near(BUFER_US, ValueOr::Nearest).map_err(disp)?;
            hwp.set_period_time_near(PERIODO_US, ValueOr::Nearest).map_err(disp)?;
            pcm.hw_params(&hwp)
                .map_err(|e| ErrorApertura::dispositivo(format!("No se pudo configurar el dispositivo: {e}")))?;
            formato
        };
        let actual = pcm.hw_params_current().map_err(disp)?;
        let frecuencia = actual.get_rate().map_err(disp)?;
        if frecuencia != origen.frecuencia {
            return Err(ErrorApertura::formato(format!(
                "El DAC negoció {frecuencia} Hz en lugar de {} Hz; no se remuestrea",
                origen.frecuencia
            )));
        }
        let pausa_hw = actual.can_pause();
        let bufer = actual.get_buffer_size().map_err(disp)?.max(0) as usize;
        drop(actual);
        let tarjeta = pcm.info().ok().map(|i| (i.get_card(), i.get_device(), i.get_subdevice()));
        Ok(SalidaAlsa {
            nombre: nombre.into(),
            modo,
            pcm,
            comun: Comun::new(origen, formato, opciones, true),
            pausa_hw,
            pausado: false,
            tarjeta,
            bufer,
        })
    }
}

impl Salida for SalidaAlsa {
    fn comun(&self) -> &Comun {
        &self.comun
    }

    fn comun_mut(&mut self) -> &mut Comun {
        &mut self.comun
    }

    fn escribir(&mut self, bloque: &Bloque) -> Result<(), String> {
        let bytes_frame = self.comun.bytes_frame();
        self.comun.convertir(bloque);
        // Se toma el búfer para no pedir prestado `self` dos veces.
        let bytes = std::mem::take(&mut self.comun.bytes);
        let mut resto = &bytes[..];
        let mut r = Ok(());
        while !resto.is_empty() {
            match self.pcm.io_bytes().writei(resto) {
                Ok(frames) => {
                    // Lo que el driver acaba de aceptar pasa por el auditor.
                    self.comun.entregado(&resto[..frames * bytes_frame]);
                    resto = &resto[frames * bytes_frame..];
                }
                Err(e) => {
                    if let Err(e2) = self.pcm.try_recover(e, true) {
                        r = Err(format!("Error de escritura ALSA: {e2}"));
                        break;
                    }
                }
            }
        }
        self.comun.bytes = bytes;
        r
    }

    fn espera_hueco(&mut self, frames: usize) -> Duration {
        // En un error (xrun) no se espera: `escribir` lo recupera.
        let Ok(libres) = self.pcm.avail_update() else { return Duration::ZERO };
        let falta = frames.min(self.bufer).saturating_sub(libres.max(0) as usize);
        super::duracion_frames(falta, self.comun.origen.frecuencia)
    }

    fn retraso(&mut self) -> i64 {
        match self.pcm.state() {
            State::Running | State::Paused | State::Draining => self.pcm.delay().unwrap_or(0),
            State::Prepared => self.pcm.avail_update().map(|a| {
                let buf = self.pcm.hw_params_current().and_then(|h| h.get_buffer_size()).unwrap_or(0);
                (buf - a).max(0)
            }).unwrap_or(0),
            _ => 0,
        }
    }

    fn pausar(&mut self) -> Result<(), String> {
        if self.pausado {
            return Ok(());
        }
        self.pausado = true;
        if self.pausa_hw && self.pcm.state() == State::Running {
            self.pcm.pause(true).map_err(|e| e.to_string())
        } else {
            // Sin pausa por hardware se descarta lo pendiente (drop/prepare).
            self.pcm.drop().map_err(|e| e.to_string())?;
            self.pcm.prepare().map_err(|e| e.to_string())
        }
    }

    fn continuar(&mut self) -> Result<(), String> {
        if !self.pausado {
            return Ok(());
        }
        self.pausado = false;
        if self.pcm.state() == State::Paused {
            self.pcm.pause(false).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn vaciar(&mut self) -> Result<(), String> {
        self.comun.vaciar();
        self.pcm.drop().map_err(|e| e.to_string())?;
        self.pcm.prepare().map_err(|e| e.to_string())
    }

    fn drenar(&mut self) -> Result<(), String> {
        if self.pcm.state() == State::Running {
            self.pcm.drain().map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn detener(&mut self) {
        let _ = self.pcm.drop();
    }

    fn verificar(&self) -> Option<String> {
        let (c, d, s) = self.tarjeta?;
        let ruta = format!("/proc/asound/card{c}/pcm{d}p/sub{s}/hw_params");
        let texto = std::fs::read_to_string(&ruta).ok()?;
        let campo = |k: &str| {
            texto.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim_start_matches(':').trim().to_string()))
        };
        let formato = campo("format")?;
        let frecuencia = campo("rate")?;
        let canales = campo("channels").unwrap_or_default();
        Some(format!("{formato} · {frecuencia} · {canales} canales (confirmado por el kernel)"))
    }

    fn negociado(&self) -> Negociado {
        self.comun.negociado("ALSA", self.modo, &self.nombre, 0)
    }
}
