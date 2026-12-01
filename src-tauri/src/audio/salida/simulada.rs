//! DAC simulado que **tira** de los datos desde un hilo propio cada 10 ms,
//! como hace WASAPI por eventos. No suena. Sirve para probar sin hardware
//! todo lo que rodea al hilo de tiempo real: búfer circular, vaciado, pausa,
//! auditor de la verificación bit-perfect y contadores (asignaciones,
//! underruns, retrasos).
//!
//! `simulado-tr:` descarta los datos; `simulado-tr:<ruta>` añade a ese
//! archivo los bytes entregados (sin el silencio de relleno).

use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::por_eventos::{self, Abierto, SalidaPorEventos};
use super::{ErrorApertura, Modo};
use crate::audio::formato::{FormatoMuestra, OpcionesSalida, Origen};
use crate::audio::tiempo_real::{Latido, Zona};

/// Cable USB del DAC simulado (pruebas de desconexión en caliente).
static DESCONECTADO: AtomicBool = AtomicBool::new(false);

/// Desenchufa (`true`) o vuelve a enchufar el DAC simulado.
pub fn desconectar(si: bool) {
    DESCONECTADO.store(si, Ordering::Release);
}

pub fn desconectado() -> bool {
    DESCONECTADO.load(Ordering::Acquire)
}

pub fn abrir(ruta: &str, origen: &Origen, opciones: OpcionesSalida) -> Result<SalidaPorEventos, ErrorApertura> {
    let formato = FormatoMuestra::preferencias(origen)[0];
    let frecuencia = origen.frecuencia;
    let bytes_frame = formato.bytes() * origen.canales as usize;
    let ruta = ruta.to_string();
    por_eventos::lanzar("simulado-tr", origen, opciones, Duration::from_secs(5), move |arranque| {
        let mut archivo = None;
        if !ruta.is_empty() {
            match OpenOptions::new().create(true).append(true).open(&ruta) {
                Ok(a) => archivo = Some(a),
                Err(e) => return arranque.fallo(ErrorApertura::dispositivo(format!("No se puede crear {ruta}: {e}"))),
            }
        }
        let periodo = Duration::from_millis(10);
        let frames_bufer = (frecuencia / 100).max(1);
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
            (m, p, crate::audio::tiempo_real::plataforma::fijar_pila(192 * 1024))
        };
        let Some(mut consumidor) = arranque.listo(abierto) else { return };
        let compartido = consumidor.compartido.clone();
        #[cfg(windows)]
        {
            compartido.estadisticas.prioridad.store(prioridad, Ordering::Relaxed);
            if pila_fijada {
                compartido.estadisticas.memoria.fetch_or(2, Ordering::Relaxed);
            }
        }
        let mut bufer = vec![0u8; frames_bufer as usize * bytes_frame];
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
            if compartido.pausado.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(5));
                latido.pausa();
                siguiente = Instant::now();
                continue;
            }
            let ahora = Instant::now();
            if siguiente > ahora {
                std::thread::sleep(siguiente - ahora);
            } else if ahora - siguiente > periodo * 4 {
                siguiente = ahora;
            }
            siguiente += periodo;
            let reales = {
                let _zona = Zona::entrar();
                latido.marcar(&compartido.estadisticas);
                consumidor.llenar(&mut bufer)
            };
            entregados += reales as u64;
            compartido.reproducidos.store(entregados, Ordering::Release);
            if let Some(a) = &mut archivo {
                if let Err(e) = a.write_all(&bufer[..reales * bytes_frame]) {
                    compartido.poner_error(format!("No se pudo escribir en {ruta}: {e}"));
                    break;
                }
            }
        }
    })
}
