//! Puente de muestras entre el motor (empuja) y la función de tiempo real de
//! la tarjeta (tira), §4b. Búfer circular de un productor y un consumidor,
//! sin bloqueos ni asignaciones en el lado de tiempo real. Solo transporta
//! bytes ya convertidos al formato del dispositivo.
//!
//! Junto a los bytes viajan, por colas igual de ligeras, las **marcas** de
//! comienzo de tramo (motor → tiempo real) y los **sellos** CRC de lo
//! entregado (tiempo real → motor) de `verificacion.rs`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::audio::formato::FormatoMuestra;
use crate::audio::tiempo_real::Estadisticas;
use crate::audio::verificacion::{Auditor, ColaMarcas, Marca, Modo, Sello};

/// Estado compartido entre los dos lados.
#[derive(Default)]
pub struct Compartido {
    pub estadisticas: Estadisticas,
    /// Frames que realmente sonaron (los publica el lado de tiempo real a
    /// partir del reloj del dispositivo).
    pub reproducidos: AtomicU64,
    /// El motor pide descartar todo lo pendiente; el lado de tiempo real lo
    /// pone a `false` cuando terminó.
    pub vaciar: AtomicBool,
    pub pausado: AtomicBool,
    pub detener: AtomicBool,
    /// Mientras se drena, el búfer vacío no cuenta como underrun.
    pub drenando: AtomicBool,
    /// El motor ya mandó datos desde la apertura o el último vaciado: a partir
    /// de ahí, un búfer vacío es un underrun.
    pub con_datos: AtomicBool,
    pub error: Mutex<Option<String>>,
    /// El error es que el dispositivo se fue (desconectado o colgado): el
    /// motor pausa y espera a que vuelva en lugar de detenerse.
    pub perdido: AtomicBool,
}

impl Compartido {
    pub fn poner_error(&self, e: String) {
        if let Ok(mut g) = self.error.lock() {
            g.get_or_insert(e);
        }
    }

    /// El dispositivo desapareció: error y marca de pérdida.
    pub fn perder(&self, e: String) {
        self.perdido.store(true, Ordering::Release);
        self.poner_error(e);
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|g| g.clone())
    }
}

pub struct Productor {
    cola: Producer<u8>,
    marcas: Producer<Marca>,
    sellos: Consumer<Sello>,
    pub compartido: Arc<Compartido>,
    bytes_frame: usize,
    /// Frames escritos desde la apertura o el último vaciado.
    pub escritos: u64,
}

pub struct Consumidor {
    cola: Consumer<u8>,
    marcas: Consumer<Marca>,
    sellos: Producer<Sello>,
    auditor: Auditor,
    pub compartido: Arc<Compartido>,
    bytes_frame: usize,
}

impl ColaMarcas for Consumer<Marca> {
    fn mirar(&self) -> Option<Marca> {
        self.peek().ok().copied()
    }
    fn sacar(&mut self) {
        let _ = self.pop();
    }
}

/// Crea un puente con capacidad para `frames` frames del formato dado.
pub fn crear(frames: usize, formato: FormatoMuestra, canales: u16, frecuencia: u32) -> (Productor, Consumidor) {
    let bytes_frame = formato.bytes() * canales.max(1) as usize;
    let (p, c) = RingBuffer::new(frames * bytes_frame);
    let (pm, cm) = RingBuffer::new(64);
    let (ps, cs) = RingBuffer::new(1024);
    let compartido = Arc::new(Compartido::default());
    (
        Productor { cola: p, marcas: pm, sellos: cs, compartido: compartido.clone(), bytes_frame, escritos: 0 },
        Consumidor {
            cola: c,
            marcas: cm,
            sellos: ps,
            auditor: Auditor::new(formato, canales, frecuencia),
            compartido,
            bytes_frame,
        },
    )
}

impl Productor {
    /// Escribe todos los bytes; espera mientras el búfer esté lleno.
    pub fn escribir(&mut self, mut bytes: &[u8]) -> Result<(), String> {
        debug_assert_eq!(bytes.len() % self.bytes_frame, 0);
        self.escritos += (bytes.len() / self.bytes_frame) as u64;
        while !bytes.is_empty() {
            if let Some(e) = self.compartido.error() {
                return Err(e);
            }
            if self.compartido.detener.load(Ordering::Acquire) {
                return Err("Salida detenida".into());
            }
            let n = self.cola.slots().min(bytes.len());
            if n == 0 {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            let mut trozo = self.cola.write_chunk(n).map_err(|e| e.to_string())?;
            let (a, b) = trozo.as_mut_slices();
            let na = a.len();
            a.copy_from_slice(&bytes[..na]);
            b.copy_from_slice(&bytes[na..n]);
            trozo.commit_all();
            self.compartido.con_datos.store(true, Ordering::Release);
            bytes = &bytes[n..];
        }
        Ok(())
    }

    /// El próximo bloque que se escriba empieza el tramo `id` (0 = ninguno).
    pub fn marcar(&mut self, id: u32, modo: Modo) {
        let _ = self.marcas.push(Marca { frame: self.escritos, id, modo });
    }

    /// Recoge los sellos que haya emitido el lado de tiempo real.
    pub fn sellos(&mut self, mut f: impl FnMut(Sello)) {
        while let Ok(s) = self.sellos.pop() {
            f(s);
        }
    }

    /// Memoria del búfer circular (para fijarla en RAM). Solo es válida
    /// mientras no se haya escrito nada.
    pub fn memoria(&mut self) -> (*const u8, usize) {
        let capacidad = self.cola.buffer().capacity();
        match self.cola.write_chunk_uninit(capacidad) {
            Ok(mut trozo) => {
                let (a, _) = trozo.as_mut_slices();
                (a.as_ptr() as *const u8, a.len())
            }
            Err(_) => (std::ptr::null(), 0),
        }
    }

    pub fn pendientes_en_cola(&self) -> usize {
        (self.cola.buffer().capacity() - self.cola.slots()) / self.bytes_frame
    }

    pub fn retraso(&self) -> i64 {
        self.escritos as i64 - self.compartido.reproducidos.load(Ordering::Acquire) as i64
    }

    /// Pide al lado de tiempo real que descarte todo y espera a que lo haga.
    pub fn vaciar(&mut self) -> Result<(), String> {
        self.compartido.con_datos.store(false, Ordering::Release);
        self.compartido.vaciar.store(true, Ordering::Release);
        let inicio = Instant::now();
        while self.compartido.vaciar.load(Ordering::Acquire) {
            if let Some(e) = self.compartido.error() {
                return Err(e);
            }
            if inicio.elapsed() > Duration::from_secs(2) {
                return Err("La salida no respondió al vaciar".into());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        self.escritos = 0;
        // Los sellos de lo descartado ya no sirven.
        while self.sellos.pop().is_ok() {}
        Ok(())
    }

    /// Espera a que suene todo lo escrito.
    pub fn drenar(&mut self, tiempo_max: Duration) -> Result<(), String> {
        self.compartido.drenando.store(true, Ordering::Release);
        let inicio = Instant::now();
        let r = loop {
            if let Some(e) = self.compartido.error() {
                break Err(e);
            }
            if self.retraso() <= 0 || inicio.elapsed() > tiempo_max {
                break Ok(());
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        self.compartido.drenando.store(false, Ordering::Release);
        r
    }
}

impl Consumidor {
    /// Llena `destino` (bytes del dispositivo) y devuelve cuántos frames
    /// eran datos reales; si no alcanzan, completa con silencio y lo cuenta
    /// como underrun. Tiempo real: sin asignaciones ni bloqueos.
    pub fn llenar(&mut self, destino: &mut [u8]) -> usize {
        let disponibles = self.cola.slots() / self.bytes_frame * self.bytes_frame;
        let n = disponibles.min(destino.len());
        if n > 0 {
            if let Ok(trozo) = self.cola.read_chunk(n) {
                let (a, b) = trozo.as_slices();
                destino[..a.len()].copy_from_slice(a);
                destino[a.len()..n].copy_from_slice(b);
                trozo.commit_all();
            }
        }
        // Huella de lo que se entrega al driver (y fin de tramo, aunque no
        // haya datos nuevos).
        let sellos = &mut self.sellos;
        self.auditor.procesar(&destino[..n], &mut self.marcas, |s| {
            let _ = sellos.push(s);
        });
        if n < destino.len() {
            destino[n..].fill(0);
            let drenando = self.compartido.drenando.load(Ordering::Relaxed);
            let con_datos = self.compartido.con_datos.load(Ordering::Relaxed);
            // Antes de recibir datos (al arrancar) o al drenar no es un underrun.
            if con_datos && !drenando {
                self.compartido.estadisticas.underruns.fetch_add(1, Ordering::Relaxed);
            }
        }
        n / self.bytes_frame
    }

    /// Descarta todo lo pendiente (para `vaciar`).
    pub fn descartar(&mut self) {
        let n = self.cola.slots();
        if let Ok(t) = self.cola.read_chunk(n) {
            t.commit_all();
        }
        while self.marcas.pop().is_ok() {}
        self.auditor.reiniciar();
    }

    pub fn disponibles_frames(&self) -> usize {
        self.cola.slots() / self.bytes_frame
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use crate::audio::tiempo_real::{asignaciones_de_este_hilo, Zona};

    #[test]
    fn transporta_bytes_en_orden_y_rellena_silencio() {
        let (mut p, mut c) = crear(8, FormatoMuestra::S16, 2, 44100);
        let datos: Vec<u8> = (0..24).collect();
        p.escribir(&datos).unwrap();
        let mut d = [0xFFu8; 32];
        assert_eq!(c.llenar(&mut d), 6);
        assert_eq!(&d[..24], &datos[..]);
        assert!(d[24..].iter().all(|&b| b == 0));
        assert_eq!(c.compartido.estadisticas.underruns.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn el_lado_de_tiempo_real_no_asigna_memoria() {
        let (mut p, mut c) = crear(44100, FormatoMuestra::S32 { validos: 32 }, 2, 44100);
        let datos: Vec<u8> = (0..8 * 30_000u32).map(|i| if i % 4 < 2 { 0 } else { (i * 31) as u8 }).collect();
        p.marcar(1, Modo::Exacta { bits: 16 });
        p.escribir(&datos).unwrap();
        p.marcar(0, Modo::Transporte);
        let mut destino = vec![0u8; 8 * 441];
        let antes = asignaciones_de_este_hilo();
        {
            let _z = Zona::entrar();
            for _ in 0..80 {
                c.llenar(&mut destino);
            }
            c.descartar();
        }
        assert_eq!(asignaciones_de_este_hilo(), antes);
        // Y el tramo quedó sellado entero.
        let mut ultimo = None;
        p.sellos(|s| ultimo = Some(s));
        let s = ultimo.unwrap();
        assert!(s.fin && !s.sucio);
        assert_eq!(s.frames, 30_000);
    }
}
