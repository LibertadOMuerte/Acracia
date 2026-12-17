//! DAC simulado que **tira** de los datos desde un hilo propio cada 10 ms,
//! como hace WASAPI por eventos. No suena. Sirve para probar sin hardware
//! todo lo que rodea al hilo de tiempo real: búfer circular, vaciado, pausa,
//! auditor de la verificación bit-perfect y contadores (asignaciones,
//! underruns, retrasos).
//!
//! `simulado-tr:` descarta los datos; `simulado-tr:<ruta>` añade a ese
//! archivo los bytes entregados (sin el silencio de relleno);
//! `simulado-cable:<ruta>` graba todo lo que sale por el cable.

use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use super::por_eventos::{self, Abierto, SalidaPorEventos};
use super::{ErrorApertura, Modo};
use crate::audio::formato::{FormatoMuestra, OpcionesSalida, Origen};
use crate::audio::tiempo_real::{Latido, Zona};
#[cfg(windows)]
use crate::audio::tiempo_real::{MEMORIA_PILA_FIJADA, PILA_TIEMPO_REAL};

/// Identificadores del DAC simulado: graba lo entregado o todo el cable.
pub const PREFIJO: &str = "simulado-tr:";
pub const PREFIJO_CABLE: &str = "simulado-cable:";

/// Lo que puede tardar en abrirse.
const PLAZO_APERTURA: Duration = Duration::from_secs(5);
/// Periodo del DAC simulado (10 ms: una centésima de segundo de frames).
const PERIODO: Duration = Duration::from_millis(10);
const PERIODOS_POR_SEGUNDO: u32 = 100;
/// Espera del hilo en pausa.
const ESPERA_EN_PAUSA: Duration = Duration::from_millis(5);
/// Si el hilo va más de estos periodos tarde, deja de recuperar el retraso.
const PERIODOS_ATRASO_MAX: u32 = 4;

/// Cable USB del DAC simulado (pruebas de desconexión en caliente).
static DESCONECTADO: AtomicBool = AtomicBool::new(false);
/// Pruebas: frecuencia de palabra DoP más alta que acepta el DAC simulado
/// (0: todas), para ejercitar la vuelta atrás cuando un DAC rechaza una.
static DOP_MAXIMO: AtomicU32 = AtomicU32::new(0);

/// Desenchufa (`true`) o vuelve a enchufar el DAC simulado.
pub fn desconectar(si: bool) {
    DESCONECTADO.store(si, Ordering::Release);
}

pub fn desconectado() -> bool {
    DESCONECTADO.load(Ordering::Acquire)
}

pub fn limitar_dop(frecuencia: u32) {
    DOP_MAXIMO.store(frecuencia, Ordering::Release);
}

/// `cable`: graba todo lo que sale (silencios y fundidos incluidos).
pub fn abrir(ruta: &str, cable: bool, origen: &Origen, opciones: OpcionesSalida) -> Result<SalidaPorEventos, ErrorApertura> {
    let maximo = DOP_MAXIMO.load(Ordering::Acquire);
    if origen.dop && maximo > 0 && origen.frecuencia > maximo {
        return Err(ErrorApertura::formato(format!("El DAC simulado no acepta {} Hz.", origen.frecuencia)));
    }
    let formato = FormatoMuestra::preferencias(origen)[0];
    let frecuencia = origen.frecuencia;
    let bytes_frame = formato.bytes() * origen.canales as usize;
    let ruta = ruta.to_string();
    por_eventos::lanzar("simulado-tr", origen, opciones, PLAZO_APERTURA, move |arranque| {
        let mut archivo = None;
        if !ruta.is_empty() {
            match OpenOptions::new().create(true).append(true).open(&ruta) {
                Ok(a) => archivo = Some(a),
                Err(e) => return arranque.fallo(ErrorApertura::dispositivo(format!("No se puede crear {ruta}: {e}"))),
            }
        }
        let periodo = PERIODO;
        let frames_bufer = (frecuencia / PERIODOS_POR_SEGUNDO).max(1);
        let abierto = Abierto {
            api: "Simulado",
            modo: Modo::Exclusivo,
            nombre: "DAC simulado por eventos".into(),
            formato,
            frames_bufer,
            periodo,
            detalle: "simulado, hilo de tiempo real".into(),
        };
        // En Windows el hilo se prepara igual que el de WASAPI, para poder
        // comprobar la prioridad y la memoria fijada sin un DAC.
        #[cfg(windows)]
        let (_mmcss, prioridad, pila_fijada) = {
            let (m, p) = crate::audio::tiempo_real::plataforma::pro_audio();
            (m, p, crate::audio::tiempo_real::plataforma::fijar_pila(PILA_TIEMPO_REAL))
        };
        let Some(mut consumidor) = arranque.listo(abierto) else { return };
        let compartido = consumidor.compartido.clone();
        #[cfg(windows)]
        {
            compartido.estadisticas.prioridad.store(prioridad, Ordering::Relaxed);
            if pila_fijada {
                compartido.estadisticas.memoria.fetch_or(MEMORIA_PILA_FIJADA, Ordering::Relaxed);
            }
        }
        let mut bufer = vec![0u8; frames_bufer as usize * bytes_frame];
        // DoP: como WASAPI y ASIO, el flujo sigue en pausa (con silencio DSD)
        // y el archivo guarda todo lo que llega al DAC, silencio incluido,
        // para comprobar que nunca ve un frame sin marcador.
        let dop = consumidor.es_dop();
        let mut latido = Latido::new(periodo, &compartido.estadisticas);
        let mut entregados = 0u64;
        let mut siguiente = Instant::now();
        loop {
            if compartido.detener.load(Ordering::Acquire) {
                break;
            }
            if desconectado() {
                // Como WASAPI cuando se desenchufa el DAC.
                compartido.perder("El DAC simulado se desconectó.".into());
                break;
            }
            if compartido.vaciar.load(Ordering::Acquire) {
                consumidor.descartar();
                entregados = 0;
                compartido.reproducidos.store(0, Ordering::Release);
                compartido.vaciar.store(false, Ordering::Release);
                latido.pausa();
            }
            let pausado = compartido.pausado.load(Ordering::Acquire);
            // Como WASAPI: el flujo se para en pausa cuando el cable ya calló.
            if pausado && !dop && consumidor.callado() {
                std::thread::sleep(ESPERA_EN_PAUSA);
                latido.pausa();
                siguiente = Instant::now();
                continue;
            }
            let ahora = Instant::now();
            if siguiente > ahora {
                std::thread::sleep(siguiente - ahora);
            } else if ahora - siguiente > periodo * PERIODOS_ATRASO_MAX {
                siguiente = ahora;
            }
            siguiente += periodo;
            let entrega = {
                let _zona = Zona::entrar();
                latido.marcar(&compartido.estadisticas);
                if pausado {
                    consumidor.silencio(&mut bufer)
                } else {
                    consumidor.llenar(&mut bufer)
                }
            };
            entregados += entrega.reales as u64;
            compartido.reproducidos.store(entregados, Ordering::Release);
            let grabar = if dop || cable { 0..bufer.len() } else { entrega.datos };
            if let Some(a) = &mut archivo {
                if let Err(e) = a.write_all(&bufer[grabar]) {
                    compartido.poner_error(format!("No se pudo escribir en {ruta}: {e}"));
                    break;
                }
            }
        }
    })
}
