//! Blindaje del hilo de tiempo real.
//!
//! El hilo que alimenta al driver (WASAPI por eventos) tiene que cumplir un
//! plazo en cada periodo del dispositivo. Aquí está lo que lo protege y lo
//! que permite **demostrar** que está protegido:
//!
//! - **Prioridad:** MMCSS "Pro Audio" con prioridad crítica (Windows).
//! - **Memoria fijada:** el búfer circular y la pila del hilo se fijan en
//!   RAM (`VirtualLock`), para que un fallo de página no cueste un periodo.
//! - **Cero asignaciones:** un asignador global contador registra cualquier
//!   operación de memoria dinámica hecha desde dentro de la zona de tiempo
//!   real. El número se muestra en la ruta de señal y debe ser 0.
//! - **Underruns y retrasos contados:** búfer circular vacío (el motor no
//!   llegó a tiempo) y despertares tardíos del hilo (el sistema no lo
//!   planificó a tiempo), con el peor intervalo medido.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;

/// Pila que fija el hilo de tiempo real antes de empezar.
pub const PILA_TIEMPO_REAL: usize = 192 * 1024;
/// Niveles de `Estadisticas::prioridad`.
pub const PRIORIDAD_NORMAL: u32 = 0;
pub const PRIORIDAD_PRO_AUDIO: u32 = 1;
pub const PRIORIDAD_PRO_AUDIO_CRITICA: u32 = 2;
pub const PRIORIDAD_DRIVER_ASIO: u32 = 3;
/// Bits de `Estadisticas::memoria`.
pub const MEMORIA_BUFER_FIJADO: u32 = 1;
pub const MEMORIA_PILA_FIJADA: u32 = 2;
/// Con doble búfer hay un periodo entero de margen: si pasan casi dos entre
/// despertares, el dispositivo se quedó sin datos.
pub(crate) const PERIODOS_RETRASO: f64 = 1.9;
/// Microsegundos en un milisegundo.
const US_POR_MS: f64 = 1000.0;

thread_local! {
    static EN_ZONA: Cell<bool> = const { Cell::new(false) };
    /// Operaciones de memoria dinámica hechas por este hilo dentro de una
    /// zona de tiempo real.
    static ASIGNACIONES: Cell<u64> = const { Cell::new(0) };
}

#[inline]
fn contar() {
    if EN_ZONA.try_with(|z| z.get()).unwrap_or(false) {
        let _ = ASIGNACIONES.try_with(|a| a.set(a.get() + 1));
    }
}

/// Asignador del sistema que cuenta lo que se pide desde tiempo real.
pub struct AsignadorContador;

unsafe impl GlobalAlloc for AsignadorContador {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        contar();
        System.alloc(l)
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        contar();
        System.alloc_zeroed(l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        contar();
        System.realloc(p, l, n)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        contar();
        System.dealloc(p, l)
    }
}

/// Asignaciones que el hilo actual ha hecho dentro de zonas de tiempo real.
pub fn asignaciones_de_este_hilo() -> u64 {
    ASIGNACIONES.try_with(|a| a.get()).unwrap_or(0)
}

/// Mientras vive, el hilo actual está en la zona de tiempo real y cualquier
/// asignación de memoria queda registrada.
pub struct Zona(());

impl Zona {
    pub fn entrar() -> Self {
        EN_ZONA.with(|z| z.set(true));
        Zona(())
    }
}

impl Drop for Zona {
    fn drop(&mut self) {
        let _ = EN_ZONA.try_with(|z| z.set(false));
    }
}

/// Contadores que publica el hilo de tiempo real (solo atómicos).
#[derive(Default)]
pub struct Estadisticas {
    /// Periodos en los que el búfer circular no tenía datos suficientes.
    pub underruns: AtomicU64,
    /// Despertares con casi dos periodos de separación: el hilo llegó tarde.
    pub retrasos: AtomicU64,
    pub periodos: AtomicU64,
    pub max_intervalo_us: AtomicU64,
    pub periodo_us: AtomicU64,
    /// Operaciones de memoria dinámica hechas por el hilo dentro de la zona
    /// de tiempo real (debe ser 0).
    pub asignaciones: AtomicU64,
    /// `PRIORIDAD_*`: normal, MMCSS Pro Audio, MMCSS Pro Audio crítica o
    /// hilo del driver ASIO (su prioridad la pone el driver).
    pub prioridad: AtomicU32,
    /// Bits `MEMORIA_*`: búfer circular fijado, pila fijada.
    pub memoria: AtomicU32,
}

impl Estadisticas {
    pub fn info(&self) -> InfoTiempoReal {
        let memoria = self.memoria.load(Ordering::Relaxed);
        InfoTiempoReal {
            prioridad: match self.prioridad.load(Ordering::Relaxed) {
                PRIORIDAD_PRO_AUDIO_CRITICA => "MMCSS Pro Audio (crítica)".into(),
                PRIORIDAD_PRO_AUDIO => "MMCSS Pro Audio".into(),
                PRIORIDAD_DRIVER_ASIO => "hilo del driver ASIO".into(),
                _ => "prioridad normal".into(),
            },
            mmcss: self.prioridad.load(Ordering::Relaxed) > PRIORIDAD_NORMAL,
            bufer_fijado: memoria & MEMORIA_BUFER_FIJADO != 0,
            pila_fijada: memoria & MEMORIA_PILA_FIJADA != 0,
            asignaciones: self.asignaciones.load(Ordering::Relaxed),
            underruns: self.underruns.load(Ordering::Relaxed),
            retrasos: self.retrasos.load(Ordering::Relaxed),
            periodos: self.periodos.load(Ordering::Relaxed),
            periodo_ms: self.periodo_us.load(Ordering::Relaxed) as f64 / US_POR_MS,
            max_intervalo_ms: self.max_intervalo_us.load(Ordering::Relaxed) as f64 / US_POR_MS,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct InfoTiempoReal {
    pub prioridad: String,
    pub mmcss: bool,
    pub bufer_fijado: bool,
    pub pila_fijada: bool,
    pub asignaciones: u64,
    pub underruns: u64,
    pub retrasos: u64,
    pub periodos: u64,
    pub periodo_ms: f64,
    pub max_intervalo_ms: f64,
}

/// Mide el intervalo entre despertares del hilo de tiempo real.
pub struct Latido {
    ultimo: Option<Instant>,
    limite: Duration,
}

impl Latido {
    pub fn new(periodo: Duration, e: &Estadisticas) -> Self {
        e.periodo_us.store(periodo.as_micros() as u64, Ordering::Relaxed);
        Latido { ultimo: None, limite: periodo.mul_f64(PERIODOS_RETRASO) }
    }

    /// Un despertar del hilo. Sin asignaciones.
    #[inline]
    pub fn marcar(&mut self, e: &Estadisticas) {
        let ahora = Instant::now();
        if let Some(u) = self.ultimo {
            let dt = ahora - u;
            e.max_intervalo_us.fetch_max(dt.as_micros() as u64, Ordering::Relaxed);
            if dt > self.limite {
                e.retrasos.fetch_add(1, Ordering::Relaxed);
            }
        }
        e.periodos.fetch_add(1, Ordering::Relaxed);
        e.asignaciones.store(asignaciones_de_este_hilo(), Ordering::Relaxed);
        self.ultimo = Some(ahora);
    }

    /// Pausa o vaciado: el próximo intervalo no cuenta.
    pub fn pausa(&mut self) {
        self.ultimo = None;
    }
}

/// Memoria fijada en RAM; se libera al soltarla.
#[derive(Default)]
pub struct MemoriaFijada {
    rangos: Vec<(usize, usize)>,
}

impl MemoriaFijada {
    /// Fija `[puntero, puntero + bytes)`. Devuelve si se consiguió.
    pub fn fijar(&mut self, puntero: *const u8, bytes: usize) -> bool {
        if bytes == 0 {
            return true;
        }
        if plataforma::fijar(puntero, bytes) {
            self.rangos.push((puntero as usize, bytes));
            true
        } else {
            false
        }
    }
}

impl Drop for MemoriaFijada {
    fn drop(&mut self) {
        for &(p, n) in &self.rangos {
            plataforma::soltar(p as *const u8, n);
        }
    }
}

#[cfg(windows)]
pub mod plataforma {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{PRIORIDAD_NORMAL, PRIORIDAD_PRO_AUDIO, PRIORIDAD_PRO_AUDIO_CRITICA};

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Memory::{VirtualLock, VirtualUnlock};
    use windows::Win32::System::Threading::{
        AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, AvSetMmThreadPriority, GetCurrentProcess,
        GetCurrentThread, GetCurrentThreadStackLimits, GetProcessWorkingSetSize, SetProcessWorkingSetSize,
        SetThreadPriority, AVRT_PRIORITY_CRITICAL, THREAD_PRIORITY_ABOVE_NORMAL,
    };

    /// Margen sobre la memoria fijada al ampliar el conjunto de trabajo, y
    /// holgura de su máximo.
    const MARGEN_CONJUNTO: usize = 8 << 20;
    const HOLGURA_CONJUNTO_MAX: usize = 32 << 20;
    /// Página de memoria, y páginas que se dejan sin tocar al final de la
    /// reserva de pila (página de guarda).
    const PAGINA: usize = 4096;
    const PAGINAS_GUARDA: usize = 16;

    /// Registro del hilo en MMCSS; se revierte al soltarlo.
    pub struct Mmcss(HANDLE);

    impl Drop for Mmcss {
        fn drop(&mut self) {
            unsafe {
                let _ = AvRevertMmThreadCharacteristics(self.0);
            }
        }
    }

    /// Registra el hilo actual en la tarea "Pro Audio" de MMCSS. Devuelve el
    /// registro y el nivel conseguido (`PRIORIDAD_*`).
    pub fn pro_audio() -> (Option<Mmcss>, u32) {
        unsafe {
            let mut tarea = 0u32;
            match AvSetMmThreadCharacteristicsW(windows::core::w!("Pro Audio"), &mut tarea) {
                Ok(h) => {
                    let critica = AvSetMmThreadPriority(h, AVRT_PRIORITY_CRITICAL).is_ok();
                    (Some(Mmcss(h)), if critica { PRIORIDAD_PRO_AUDIO_CRITICA } else { PRIORIDAD_PRO_AUDIO })
                }
                Err(_) => (None, PRIORIDAD_NORMAL),
            }
        }
    }

    /// El hilo del motor (decodificación y DSP) por encima de lo normal, para
    /// que una tarea de fondo no lo retrase.
    pub fn prioridad_motor() {
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        }
    }

    static FIJADO: AtomicUsize = AtomicUsize::new(0);

    /// `VirtualLock` solo puede fijar hasta el mínimo del conjunto de trabajo
    /// del proceso: se amplía lo necesario antes de fijar.
    fn ampliar_conjunto_de_trabajo(extra: usize) {
        unsafe {
            let proceso = GetCurrentProcess();
            let (mut min, mut max) = (0usize, 0usize);
            if GetProcessWorkingSetSize(proceso, &mut min, &mut max).is_err() {
                return;
            }
            let necesario = FIJADO.load(Ordering::Relaxed) + extra + MARGEN_CONJUNTO;
            if min < necesario {
                let _ = SetProcessWorkingSetSize(proceso, necesario, max.max(necesario + HOLGURA_CONJUNTO_MAX));
            }
        }
    }

    pub fn fijar(puntero: *const u8, bytes: usize) -> bool {
        ampliar_conjunto_de_trabajo(bytes);
        let ok = unsafe { VirtualLock(puntero as *const _, bytes).is_ok() };
        if ok {
            FIJADO.fetch_add(bytes, Ordering::Relaxed);
        }
        ok
    }

    pub fn soltar(puntero: *const u8, bytes: usize) {
        unsafe {
            let _ = VirtualUnlock(puntero as *const _, bytes);
        }
        let _ = FIJADO.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |f| Some(f.saturating_sub(bytes)));
    }

    /// Reserva y fija los próximos `bytes` de pila del hilo actual, para que
    /// el bucle de tiempo real no provoque fallos de página al crecer.
    #[inline(never)]
    pub fn fijar_pila(bytes: usize) -> bool {
        unsafe {
            let (mut bajo, mut alto) = (0usize, 0usize);
            GetCurrentThreadStackLimits(&mut bajo, &mut alto);
            let aqui = &bajo as *const usize as usize;
            // Sin acercarse al final de la reserva (página de guarda).
            let desde = aqui.saturating_sub(bytes).max(bajo + PAGINAS_GUARDA * PAGINA) & !(PAGINA - 1);
            if desde >= aqui || alto <= desde {
                return false;
            }
            // Tocar cada página de arriba abajo la confirma (la pila crece
            // hacia direcciones bajas, de página de guarda en página de guarda).
            let mut p = (aqui & !(PAGINA - 1)).saturating_sub(PAGINA);
            while p >= desde {
                std::ptr::write_volatile(p as *mut u8, 0);
                p -= PAGINA;
            }
            fijar(desde as *const u8, alto - desde)
        }
    }
}

#[cfg(not(windows))]
pub mod plataforma {
    //! Fuera de Windows no hay hilo de tiempo real propio (ALSA se alimenta
    //! desde el hilo del motor), así que no se fija nada.
    pub fn fijar(_puntero: *const u8, _bytes: usize) -> bool {
        false
    }
    pub fn soltar(_puntero: *const u8, _bytes: usize) {}
    pub fn prioridad_motor() {}
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn el_contador_solo_ve_la_zona_de_tiempo_real() {
        let antes = asignaciones_de_este_hilo();
        let fuera = vec![1u8; 4096];
        assert_eq!(asignaciones_de_este_hilo(), antes);
        {
            let _z = Zona::entrar();
            let dentro = vec![2u8; 4096];
            std::hint::black_box(&dentro);
        }
        // Una asignación y una liberación dentro de la zona.
        assert_eq!(asignaciones_de_este_hilo(), antes + 2);
        drop(fuera);
        assert_eq!(asignaciones_de_este_hilo(), antes + 2);
    }

    #[test]
    fn latido_cuenta_los_despertares_tardios() {
        let e = Estadisticas::default();
        let mut l = Latido::new(Duration::from_millis(5), &e);
        l.marcar(&e);
        std::thread::sleep(Duration::from_millis(5));
        l.marcar(&e);
        assert_eq!(e.retrasos.load(Ordering::Relaxed), 0);
        std::thread::sleep(Duration::from_millis(25));
        l.marcar(&e);
        assert_eq!(e.retrasos.load(Ordering::Relaxed), 1);
        l.pausa();
        std::thread::sleep(Duration::from_millis(25));
        l.marcar(&e);
        assert_eq!(e.retrasos.load(Ordering::Relaxed), 1);
        assert!(e.max_intervalo_us.load(Ordering::Relaxed) >= 25_000);
    }
}
