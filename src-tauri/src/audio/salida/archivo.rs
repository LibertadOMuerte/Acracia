//! Salida de pruebas: simula un DAC exclusivo y escribe en un archivo los
//! bytes exactamente como los recibiría el dispositivo. Sirve para las
//! pruebas de nulo de la cadena completa sin hardware.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::time::{Duration, Instant};

use super::{Comun, ErrorApertura, Modo, Negociado, Salida};
use crate::audio::formato::{Bloque, FormatoMuestra, OpcionesSalida, Origen};

/// Audio pendiente con el que se bloquea la escritura: un quinto de segundo
/// (200 ms), como el búfer de un DAC.
const FRACCION_SEGUNDO_PENDIENTE: u64 = 5;
/// Cada cuánto se mira el reloj simulado mientras se espera.
const SONDEO_RELOJ: Duration = Duration::from_millis(5);

/// Formatos y frecuencias que acepta el DAC simulado.
#[derive(Debug, Clone)]
pub struct Capacidades {
    pub formatos: Vec<FormatoMuestra>,
    pub frecuencias: Vec<u32>,
}

pub struct SalidaArchivo {
    ruta: String,
    archivo: Option<File>,
    comun: Comun,
    /// Con ritmo de tiempo real (dispositivo `simulado:`): se comporta como
    /// un DAC con 200 ms de búfer, para probar el motor y la interfaz sin
    /// hardware. Los datos se descartan.
    reloj: Option<Reloj>,
}

struct Reloj {
    inicio: Instant,
    escritos: u64,
    /// Frames que "sonaron" antes del último arranque (pausa o vaciado).
    acumulado: u64,
    pausado: bool,
}

impl Reloj {
    fn sonados(&self, frecuencia: u32) -> u64 {
        let ahora = if self.pausado { 0 } else { (self.inicio.elapsed().as_secs_f64() * frecuencia as f64) as u64 };
        (self.acumulado + ahora).min(self.escritos)
    }

    /// Frames escritos que aún no han sonado.
    fn pendientes(&self, frecuencia: u32) -> u64 {
        self.escritos - self.sonados(frecuencia)
    }
}

/// Frames pendientes con los que se bloquea la escritura.
fn pendientes_max(frecuencia: u32) -> u64 {
    frecuencia as u64 / FRACCION_SEGUNDO_PENDIENTE
}

impl SalidaArchivo {
    pub fn abrir(
        ruta: &str,
        origen: &Origen,
        capacidades: Option<Capacidades>,
        opciones: OpcionesSalida,
    ) -> Result<Self, ErrorApertura> {
        let formato = match &capacidades {
            None => FormatoMuestra::preferencias(origen)[0],
            Some(c) => {
                if !c.frecuencias.contains(&origen.frecuencia) {
                    return Err(ErrorApertura::formato(format!(
                        "El dispositivo no acepta {} Hz (no se remuestrea)",
                        origen.frecuencia
                    )));
                }
                *FormatoMuestra::preferencias(origen)
                    .iter()
                    .find(|f| c.formatos.contains(f))
                    .ok_or_else(|| ErrorApertura::formato("Ningún formato compatible"))?
            }
        };
        let archivo = OpenOptions::new()
            .create(true)
            .append(true)
            .open(ruta)
            .map_err(|e| ErrorApertura::dispositivo(format!("No se puede crear {ruta}: {e}")))?;
        Ok(SalidaArchivo {
            ruta: ruta.into(),
            archivo: Some(archivo),
            comun: Comun::new(origen, formato, opciones, true),
            reloj: None,
        })
    }

    /// DAC simulado con ritmo de tiempo real (no escribe nada).
    pub fn simulado(origen: &Origen, opciones: OpcionesSalida) -> Self {
        let formato = FormatoMuestra::preferencias(origen)[0];
        SalidaArchivo {
            ruta: "DAC simulado".into(),
            archivo: None,
            comun: Comun::new(origen, formato, opciones, true),
            reloj: Some(Reloj { inicio: Instant::now(), escritos: 0, acumulado: 0, pausado: false }),
        }
    }
}

impl Salida for SalidaArchivo {
    fn comun(&self) -> &Comun {
        &self.comun
    }

    fn comun_mut(&mut self) -> &mut Comun {
        &mut self.comun
    }

    fn escribir(&mut self, bloque: &Bloque) -> Result<(), String> {
        let frecuencia = self.comun.origen.frecuencia;
        let frames = bloque.frames(self.comun.origen.canales) as u64;
        self.comun.convertir(bloque);
        let bytes = std::mem::take(&mut self.comun.bytes);
        let escrito = match &mut self.archivo {
            Some(a) => a.write_all(&bytes).map_err(|e| e.to_string()),
            None => Ok(()),
        };
        if escrito.is_ok() {
            self.comun.entregado(&bytes);
        }
        self.comun.bytes = bytes;
        escrito?;
        if let Some(r) = &mut self.reloj {
            r.escritos += frames;
            let max = pendientes_max(frecuencia);
            while r.pendientes(frecuencia) > max {
                std::thread::sleep(SONDEO_RELOJ);
            }
        }
        Ok(())
    }

    fn espera_hueco(&mut self, frames: usize) -> Duration {
        let f = self.comun.origen.frecuencia;
        let Some(r) = &self.reloj else { return Duration::ZERO };
        // `escribir` bloquea mientras, con el bloque, pasen de `max`; un
        // bloque mayor que eso espera dentro de `escribir` lo que sobra.
        let max = pendientes_max(f);
        let falta = (r.pendientes(f) + (frames as u64).min(max)).saturating_sub(max);
        super::duracion_frames(falta as usize, f)
    }

    fn retraso(&mut self) -> i64 {
        let f = self.comun.origen.frecuencia;
        self.reloj.as_ref().map(|r| r.pendientes(f) as i64).unwrap_or(0)
    }
    fn pausar(&mut self) -> Result<(), String> {
        let f = self.comun.origen.frecuencia;
        if let Some(r) = &mut self.reloj {
            if !r.pausado {
                r.acumulado = r.sonados(f);
                r.pausado = true;
            }
        }
        Ok(())
    }
    fn continuar(&mut self) -> Result<(), String> {
        if let Some(r) = &mut self.reloj {
            if r.pausado {
                r.pausado = false;
                r.inicio = Instant::now();
            }
        }
        Ok(())
    }
    fn vaciar(&mut self) -> Result<(), String> {
        self.comun.vaciar();
        if let Some(r) = &mut self.reloj {
            r.escritos = 0;
            r.acumulado = 0;
            r.inicio = Instant::now();
        }
        Ok(())
    }
    fn drenar(&mut self) -> Result<(), String> {
        let f = self.comun.origen.frecuencia;
        if let Some(r) = &self.reloj {
            while r.sonados(f) < r.escritos && !r.pausado {
                std::thread::sleep(SONDEO_RELOJ);
            }
        }
        if let Some(a) = &mut self.archivo {
            a.flush().map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    fn detener(&mut self) {
        if let Some(a) = &mut self.archivo {
            let _ = a.flush();
        }
    }

    fn verificar(&self) -> Option<String> {
        Some(format!(
            "{} · {} Hz · {} ({})",
            self.comun.conversor.formato().nombre(),
            self.comun.origen.frecuencia,
            crate::audio::senal::canales(self.comun.origen.canales),
            if self.reloj.is_some() { "simulado" } else { "archivo" }
        ))
    }

    fn negociado(&self) -> Negociado {
        let api = if self.reloj.is_some() { "Simulado" } else { "Archivo" };
        self.comun.negociado(api, Modo::Exclusivo, &self.ruta, 0)
    }
}
