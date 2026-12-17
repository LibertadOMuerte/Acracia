//! Salida que **tira** de los datos desde un hilo de tiempo real propio
//! (WASAPI por eventos; también el DAC simulado de pruebas). Aquí está todo
//! lo que no depende del dispositivo: el lanzamiento del hilo, el puente con
//! el motor y la implementación de `Salida`. El cuerpo del hilo lo pone cada
//! dispositivo.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::Duration;

use super::puente::{self, Consumidor, Productor};
use super::{Comun, ErrorApertura, Modo, Negociado, Salida};
use crate::audio::formato::{Bloque, FormatoMuestra, OpcionesSalida, Origen};
use crate::audio::tiempo_real::{InfoTiempoReal, MemoriaFijada, MEMORIA_BUFER_FIJADO};
use crate::audio::verificacion;

/// Capacidad del puente: un cuarto de segundo (~250 ms de margen entre el
/// motor y la tarjeta), al menos estos frames y nunca menos de estos búferes
/// del dispositivo.
const FRACCIONES_SEGUNDO_PUENTE: usize = 4;
const FRAMES_PUENTE_MIN: usize = 4096;
const BUFERES_DISPOSITIVO_PUENTE: usize = 4;
/// Al drenar se espera lo que queda en el puente más este margen.
const MARGEN_DRENAR: Duration = Duration::from_millis(500);
/// Lo que se espera a que termine el hilo al detener, y cada cuánto se mira.
const PLAZO_DETENER: Duration = Duration::from_secs(3);
const SONDEO_DETENER: Duration = Duration::from_millis(5);
/// Lo más que se espera a que el cable se calle (fundido de salida y búfer
/// del dispositivo) antes de cerrar o de mover el volumen del DAC, y cada
/// cuánto se mira. Lo normal son unas decenas de ms; si el dispositivo no
/// responde, se sigue igual.
const PLAZO_CALLAR: Duration = Duration::from_millis(250);
const SONDEO_CALLAR: Duration = Duration::from_millis(1);

/// Lo que el hilo consiguió abrir.
pub struct Abierto {
    pub api: &'static str,
    pub modo: Modo,
    pub nombre: String,
    pub formato: FormatoMuestra,
    /// Frames del búfer del dispositivo.
    pub frames_bufer: u32,
    pub periodo: Duration,
    /// Texto de verificación para la ruta de señal.
    pub detalle: String,
}

struct Entrega {
    abierto: Abierto,
    productor: Productor,
    memoria: MemoriaFijada,
}

/// Lo que recibe el cuerpo del hilo para completar la apertura.
pub struct Arranque {
    origen: Origen,
    tx: mpsc::Sender<Result<Entrega, ErrorApertura>>,
    cancelar: Arc<AtomicBool>,
}

impl Arranque {
    pub fn origen(&self) -> &Origen {
        &self.origen
    }

    /// Quien pidió abrir ya no espera (se agotó el tiempo): hay que soltar
    /// el dispositivo y salir.
    pub fn cancelado(&self) -> bool {
        self.cancelar.load(Ordering::Acquire)
    }

    /// El dispositivo está abierto con `abierto.formato`: crea el puente y
    /// entrega el lado del motor. Devuelve el lado de tiempo real, o `None`
    /// si ya nadie espera (el hilo debe cerrar el dispositivo y terminar).
    pub fn listo(self, abierto: Abierto) -> Option<Consumidor> {
        let frames = (self.origen.frecuencia as usize / FRACCIONES_SEGUNDO_PUENTE)
            .max(FRAMES_PUENTE_MIN)
            .max(abierto.frames_bufer as usize * BUFERES_DISPOSITIVO_PUENTE);
        let (mut productor, consumidor) =
            puente::crear(
                frames,
                abierto.formato,
                self.origen.canales,
                self.origen.frecuencia,
                self.origen.dop,
                abierto.frames_bufer as usize,
            );
        let mut memoria = MemoriaFijada::default();
        let (puntero, bytes) = productor.memoria();
        if bytes > 0 && memoria.fijar(puntero, bytes) {
            consumidor.compartido.estadisticas.memoria.fetch_or(MEMORIA_BUFER_FIJADO, Ordering::Relaxed);
        }
        if self.cancelado() || self.tx.send(Ok(Entrega { abierto, productor, memoria })).is_err() {
            return None;
        }
        Some(consumidor)
    }

    pub fn fallo(self, e: ErrorApertura) {
        let _ = self.tx.send(Err(e));
    }
}

/// Lanza el hilo de tiempo real y espera a que abra el dispositivo.
pub fn lanzar(
    nombre_hilo: &str,
    origen: &Origen,
    opciones: OpcionesSalida,
    espera: Duration,
    cuerpo: impl FnOnce(Arranque) + Send + 'static,
) -> Result<SalidaPorEventos, ErrorApertura> {
    let (tx, rx) = mpsc::channel();
    let cancelar = Arc::new(AtomicBool::new(false));
    let arranque = Arranque { origen: origen.clone(), tx, cancelar: cancelar.clone() };
    let hilo = std::thread::Builder::new()
        .name(nombre_hilo.into())
        .spawn(move || cuerpo(arranque))
        .map_err(|e| ErrorApertura::dispositivo(format!("No se pudo crear el hilo de audio: {e}")))?;
    match rx.recv_timeout(espera) {
        Ok(Ok(e)) => Ok(SalidaPorEventos {
            comun: Comun::new(origen, e.abierto.formato, opciones, false),
            abierto: e.abierto,
            _memoria: e.memoria,
            productor: e.productor,
            hilo: Some(hilo),
        }),
        Ok(Err(e)) => {
            let _ = hilo.join();
            Err(e)
        }
        Err(_) => {
            // El hilo sigue intentándolo: se le avisa para que, en cuanto
            // termine, suelte el dispositivo en vez de quedarse con él.
            cancelar.store(true, Ordering::Release);
            Err(ErrorApertura::dispositivo(
                "El dispositivo no respondió al abrirlo. Comprueba que sigue conectado y vuelve a intentarlo.",
            ))
        }
    }
}

pub struct SalidaPorEventos {
    abierto: Abierto,
    comun: Comun,
    // Se suelta antes que el productor: la memoria aún existe al desfijarla.
    _memoria: MemoriaFijada,
    productor: Productor,
    hilo: Option<JoinHandle<()>>,
}

impl SalidaPorEventos {
    /// Espera a que el cable se calle (ver `puente::Continuidad`), mientras
    /// el hilo de tiempo real siga vivo.
    fn esperar_callado(&self) {
        let inicio = std::time::Instant::now();
        let vivo = || self.hilo.as_ref().is_some_and(|h| !h.is_finished());
        while self.productor.compartido.sonando.load(Ordering::Acquire) && vivo() && inicio.elapsed() < PLAZO_CALLAR {
            std::thread::sleep(SONDEO_CALLAR);
        }
    }

    /// Pasa a la referencia los sellos que haya emitido el hilo de tiempo real.
    fn recoger_sellos(&mut self) {
        let referencia = &mut self.comun.referencia;
        self.productor.sellos(|s| referencia.sello(s));
    }
}

impl Salida for SalidaPorEventos {
    fn comun(&self) -> &Comun {
        &self.comun
    }

    fn comun_mut(&mut self) -> &mut Comun {
        &mut self.comun
    }

    fn escribir(&mut self, bloque: &Bloque) -> Result<(), String> {
        self.comun.convertir(bloque);
        let r = self.productor.escribir(&self.comun.bytes);
        self.recoger_sellos();
        r
    }

    fn espera_hueco(&mut self, frames: usize) -> Duration {
        super::duracion_frames(self.productor.falta_hueco(frames), self.comun.origen.frecuencia)
    }

    fn retraso(&mut self) -> i64 {
        self.productor.retraso().max(0)
    }

    fn pausar(&mut self) -> Result<(), String> {
        self.productor.compartido.pausado.store(true, Ordering::Release);
        Ok(())
    }

    fn continuar(&mut self) -> Result<(), String> {
        self.productor.compartido.pausado.store(false, Ordering::Release);
        Ok(())
    }

    fn vaciar(&mut self) -> Result<(), String> {
        let r = self.productor.vaciar();
        self.comun.vaciar();
        r
    }

    fn drenar(&mut self) -> Result<(), String> {
        let max = MARGEN_DRENAR
            + Duration::from_secs_f64(self.productor.retraso().max(0) as f64 / self.comun.origen.frecuencia as f64);
        let r = self.productor.drenar(max);
        self.recoger_sellos();
        r
    }

    fn esperar_silencio(&mut self) {
        self.esperar_callado();
    }

    fn detener(&mut self) {
        // Nunca se corta con señal en el cable: primero se pausa (el hilo
        // de tiempo real la lleva a cero con su fundido) y se espera a que
        // suene lo que guardaba el dispositivo.
        self.productor.compartido.pausado.store(true, Ordering::Release);
        self.esperar_callado();
        self.productor.compartido.detener.store(true, Ordering::Release);
        if let Some(h) = self.hilo.take() {
            // Un driver colgado tras desconectar el DAC podría no volver
            // nunca de `stop`: se espera un tiempo razonable y, si no, se
            // abandona el hilo para que el motor siga respondiendo.
            let inicio = std::time::Instant::now();
            while !h.is_finished() && inicio.elapsed() < PLAZO_DETENER {
                std::thread::sleep(SONDEO_DETENER);
            }
            if h.is_finished() {
                let _ = h.join();
            } else {
                eprintln!("salida: el hilo de audio no terminó; se abandona");
            }
        }
    }

    fn verificar(&self) -> Option<String> {
        Some(format!(
            "{} · {} Hz · búfer de {} frames ({})",
            self.comun.conversor.formato().nombre(),
            self.comun.origen.frecuencia,
            self.abierto.frames_bufer,
            self.abierto.detalle
        ))
    }

    fn negociado(&self) -> Negociado {
        let underruns = self.productor.compartido.estadisticas.underruns.load(Ordering::Relaxed);
        self.comun.negociado(self.abierto.api, self.abierto.modo, &self.abierto.nombre, underruns)
    }

    fn marcar(&mut self, id: u32, desde_inicio: bool, md5: Option<[u8; crate::audio::verificacion::BYTES_MD5]>) {
        // Primero la referencia (cierra el tramo anterior), después la marca
        // que verá el hilo de tiempo real.
        let modo = self.comun.marcar(id, desde_inicio, md5);
        self.productor.marcar(id, modo, desde_inicio);
    }

    fn fin_tramo(&mut self, pista_completa: bool) {
        self.comun.fin_tramo(pista_completa);
        self.productor.marcar(0, verificacion::Modo::Transporte, false);
    }

    fn verificacion(&mut self, id: u32) -> Option<verificacion::Estado> {
        self.recoger_sellos();
        self.comun.referencia.estado(id)
    }

    fn tiempo_real(&self) -> Option<InfoTiempoReal> {
        Some(self.productor.compartido.estadisticas.info())
    }

    fn dispositivo_perdido(&self) -> bool {
        self.productor.compartido.perdido.load(Ordering::Acquire)
    }
}

impl Drop for SalidaPorEventos {
    fn drop(&mut self) {
        self.detener();
    }
}
