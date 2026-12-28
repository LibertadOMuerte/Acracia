//! Cuánto procesador se lleva la medida de los picos de álbum (`album.rs`).
//! Opciones › Ecualizador › Preamplificación › «Uso del procesador».
//!
//! Hecho como lo resuelven otros: Roon deja elegir cuántos núcleos van al
//! análisis de fondo; Windows Defender no pasa de media del 50 % del
//! procesador; el indexador de Windows frena mientras se usa el equipo; macOS
//! aplaza el trabajo de fondo con batería, y Windows 11 lo lleva a los
//! núcleos eficientes y a la frecuencia más baja (EcoQoS).
//!
//! - **Automático** (por defecto): el repaso de la biblioteca usa un solo
//!   hilo (`HILOS_AUTOMATICO_MAX`) y nunca más de una cuarta parte del
//!   procesador (`PARTE_AUTOMATICA`): con menos de cuatro núcleos, además
//!   descansa entre pista y pista (en un Pentium de dos núcleos, ~25 %). Va con
//!   prioridad de fondo (CPU, disco y memoria) y EcoQoS, y se para con
//!   batería o ahorro de energía, con un juego o una presentación a pantalla
//!   completa y mientras otros programas ocupan más de `CARGA_PAUSA` del
//!   procesador. El álbum que suena se mide con la mitad de los núcleos,
//!   también de fondo, pero sin pausas: es el que se está escuchando.
//! - **N núcleos**: N hilos para todo, sin pausas ni descansos y con una
//!   prioridad solo algo por debajo de la normal (sin EcoQoS, que lo
//!   frenaría): lo más rápido que se pueda sin quitarle el sitio a lo que se
//!   esté usando.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Parte del procesador que usa el repaso de la biblioteca en automático.
const PARTE_AUTOMATICA: f64 = 0.25;
/// Hilos del repaso en automático: uno, para que con el reproductor en
/// reposo apenas se note (en un equipo de 16 hilos, ~6 % del procesador).
const HILOS_AUTOMATICO_MAX: usize = 1;
/// El álbum que suena, en automático: la mitad de los núcleos, como mucho
/// `HILOS_PEDIDO_MAX`.
const PARTE_NUCLEOS_PEDIDO: usize = 2;
const HILOS_PEDIDO_MAX: usize = 8;
/// Carga de los demás programas (fracción de todo el procesador) a partir
/// de la cual el repaso se para, y por debajo de la cual sigue.
const CARGA_PAUSA: f64 = 0.5;
const CARGA_SIGUE: f64 = 0.3;
/// `SYSTEM_POWER_STATUS` de Windows: sin corriente (con batería) y ahorro
/// de energía encendido.
#[cfg(windows)]
const SIN_CORRIENTE: u8 = 0;
#[cfg(windows)]
const AHORRO_ENCENDIDO: u8 = 1;
/// La carga de los demás se mide sobre al menos este intervalo (antes,
/// vale la última medida).
#[cfg(windows)]
const MUESTREO: Duration = Duration::from_secs(2);

/// Qué se mide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trabajo {
    /// El repaso de toda la biblioteca.
    Repaso,
    /// El álbum que suena o el elegido.
    Pedido,
}

/// Cómo se mide.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    pub hilos: usize,
    /// Fracción del tiempo que trabaja cada hilo (1: sin descansos).
    pub ritmo: f64,
    /// Prioridad de fondo y EcoQoS; si no, algo por debajo de la normal.
    pub fondo: bool,
    /// Se para cuando el equipo lo necesita (`esperar`).
    pub pausas: bool,
}

/// Núcleos lógicos del equipo.
pub fn nucleos() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// El plan para `trabajo` con los núcleos elegidos en Opciones (`None`:
/// automático) en un equipo de `nucleos` núcleos lógicos.
pub fn plan(elegidos: Option<usize>, trabajo: Trabajo, nucleos: usize) -> Plan {
    let nucleos = nucleos.max(1);
    if let Some(n) = elegidos {
        return Plan { hilos: n.clamp(1, nucleos), ritmo: 1.0, fondo: false, pausas: false };
    }
    match trabajo {
        Trabajo::Pedido => Plan {
            hilos: (nucleos / PARTE_NUCLEOS_PEDIDO).clamp(1, HILOS_PEDIDO_MAX),
            ritmo: 1.0,
            fondo: true,
            pausas: false,
        },
        Trabajo::Repaso => {
            let cuota = nucleos as f64 * PARTE_AUTOMATICA;
            let hilos = (cuota.floor() as usize).clamp(1, HILOS_AUTOMATICO_MAX);
            Plan { hilos, ritmo: (cuota / hilos as f64).min(1.0), fondo: true, pausas: true }
        }
    }
}

/// Lo que descansa un hilo tras `trabajo` para trabajar solo la fracción
/// `ritmo` del tiempo.
pub fn descanso(trabajo: Duration, ritmo: f64) -> Duration {
    if ritmo >= 1.0 || ritmo <= 0.0 {
        return Duration::ZERO;
    }
    trabajo.mul_f64(1.0 / ritmo - 1.0)
}

/// ¿Debe esperar el repaso? Con batería o ahorro de energía, con algo a
/// pantalla completa que no es Acracia (un juego, una presentación) o con
/// el procesador ocupado por otros programas.
pub fn esperar() -> bool {
    sistema::con_bateria() || sistema::pantalla_completa_ajena() || ocupado()
}

/// Con histéresis: se para por encima de `CARGA_PAUSA` y sigue por debajo
/// de `CARGA_SIGUE`, para no ir a tirones.
fn ocupado() -> bool {
    static OCUPADO: AtomicBool = AtomicBool::new(false);
    let Some(carga) = sistema::carga_ajena() else { return false };
    let ahora = if OCUPADO.load(Ordering::Relaxed) { carga > CARGA_SIGUE } else { carga > CARGA_PAUSA };
    OCUPADO.store(ahora, Ordering::Relaxed);
    ahora
}

/// Prioridad del hilo que llama (`Plan::fondo`).
pub fn prioridad(fondo: bool) {
    sistema::prioridad(fondo);
}

#[cfg(windows)]
mod sistema {
    use std::sync::Mutex;
    use std::time::Instant;

    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetCurrentThread, GetProcessTimes, GetSystemTimes, SetThreadInformation, SetThreadPriority,
        ThreadPowerThrottling, THREAD_MODE_BACKGROUND_BEGIN, THREAD_POWER_THROTTLING_CURRENT_VERSION, THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        THREAD_POWER_THROTTLING_STATE, THREAD_PRIORITY_BELOW_NORMAL,
    };
    use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    use super::{AHORRO_ENCENDIDO, MUESTREO, SIN_CORRIENTE};

    pub fn con_bateria() -> bool {
        let mut s = SYSTEM_POWER_STATUS::default();
        if unsafe { GetSystemPowerStatus(&mut s) }.is_err() {
            return false;
        }
        s.ACLineStatus == SIN_CORRIENTE || s.SystemStatusFlag == AHORRO_ENCENDIDO
    }

    /// Un juego o una presentación a pantalla completa (Windows no avisa
    /// entonces de nada) que no sea la propia ventana de Acracia.
    pub fn pantalla_completa_ajena() -> bool {
        let Ok(estado) = (unsafe { SHQueryUserNotificationState() }) else { return false };
        if ![QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, QUNS_PRESENTATION_MODE].contains(&estado) {
            return false;
        }
        let mut proceso = 0u32;
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut proceso)) };
        proceso != unsafe { GetCurrentProcessId() }
    }

    fn unir(f: FILETIME) -> u64 {
        (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)
    }

    /// Tiempos acumulados (en todos los núcleos): ocupado del sistema,
    /// total del sistema y de este proceso.
    fn tiempos() -> Option<(u64, u64, u64)> {
        let (mut libre, mut nucleo, mut usuario) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        unsafe { GetSystemTimes(Some(&mut libre), Some(&mut nucleo), Some(&mut usuario)) }.ok()?;
        let (mut creado, mut fin, mut p_nucleo, mut p_usuario) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        unsafe { GetProcessTimes(GetCurrentProcess(), &mut creado, &mut fin, &mut p_nucleo, &mut p_usuario) }.ok()?;
        // El tiempo de núcleo del sistema incluye el libre.
        let total = unir(nucleo) + unir(usuario);
        Some((total.saturating_sub(unir(libre)), total, unir(p_nucleo) + unir(p_usuario)))
    }

    struct Muestra {
        cuando: Instant,
        tiempos: (u64, u64, u64),
        carga: Option<f64>,
    }

    /// Fracción del procesador que ocupan los demás programas desde la
    /// muestra anterior.
    pub fn carga_ajena() -> Option<f64> {
        static ULTIMA: Mutex<Option<Muestra>> = Mutex::new(None);
        let mut ultima = ULTIMA.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(m) = ultima.as_ref().filter(|m| m.cuando.elapsed() < MUESTREO) {
            return m.carga;
        }
        let ahora = tiempos()?;
        let carga = ultima.as_ref().and_then(|m| {
            let (ocupado, total, propio) = (ahora.0 - m.tiempos.0, ahora.1 - m.tiempos.1, ahora.2 - m.tiempos.2);
            (total > 0).then(|| ocupado.saturating_sub(propio) as f64 / total as f64)
        });
        *ultima = Some(Muestra { cuando: Instant::now(), tiempos: ahora, carga });
        carga
    }

    pub fn prioridad(fondo: bool) {
        let eco = THREAD_POWER_THROTTLING_STATE {
            Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: if fondo { THREAD_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
        };
        unsafe {
            let hilo = GetCurrentThread();
            let _ = SetThreadPriority(hilo, if fondo { THREAD_MODE_BACKGROUND_BEGIN } else { THREAD_PRIORITY_BELOW_NORMAL });
            // Antes de Windows 11 puede no estar: se queda sin EcoQoS.
            let _ = SetThreadInformation(hilo, ThreadPowerThrottling, std::ptr::from_ref(&eco).cast(), size_of::<THREAD_POWER_THROTTLING_STATE>() as u32);
        }
    }
}

#[cfg(not(windows))]
mod sistema {
    pub fn con_bateria() -> bool {
        false
    }

    pub fn pantalla_completa_ajena() -> bool {
        false
    }

    pub fn carga_ajena() -> Option<f64> {
        None
    }

    pub fn prioridad(_fondo: bool) {}
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn automatico_no_pasa_de_una_cuarta_parte_del_procesador() {
        for nucleos in [1, 2, 3, 4, 6, 8, 12, 16, 20, 32, 64] {
            let p = plan(None, Trabajo::Repaso, nucleos);
            let uso = p.hilos as f64 * p.ritmo / nucleos as f64;
            assert!(uso <= PARTE_AUTOMATICA + 1e-9, "{nucleos} núcleos: {uso}");
            assert!(p.hilos >= 1 && p.hilos <= HILOS_AUTOMATICO_MAX && p.fondo && p.pausas);
        }
        // Un Pentium de dos núcleos: un hilo que trabaja la mitad del tiempo.
        assert_eq!(plan(None, Trabajo::Repaso, 2), Plan { hilos: 1, ritmo: 0.5, fondo: true, pausas: true });
        // Con muchos, uno sin descansos.
        assert_eq!(plan(None, Trabajo::Repaso, 16), Plan { hilos: 1, ritmo: 1.0, fondo: true, pausas: true });
    }

    #[test]
    fn el_album_que_suena_va_sin_pausas_y_lo_elegido_es_lo_elegido() {
        let p = plan(None, Trabajo::Pedido, 2);
        assert_eq!((p.hilos, p.ritmo, p.pausas), (1, 1.0, false));
        assert_eq!(plan(None, Trabajo::Pedido, 32).hilos, HILOS_PEDIDO_MAX);
        for t in [Trabajo::Repaso, Trabajo::Pedido] {
            assert_eq!(plan(Some(20), t, 20), Plan { hilos: 20, ritmo: 1.0, fondo: false, pausas: false });
            // Más de los que hay: los que hay.
            assert_eq!(plan(Some(64), t, 8).hilos, 8);
        }
    }

    #[test]
    fn el_descanso_deja_trabajar_solo_la_parte_pedida() {
        assert_eq!(descanso(Duration::from_secs(1), 0.5), Duration::from_secs(1));
        assert_eq!(descanso(Duration::from_secs(1), 0.25), Duration::from_secs(3));
        assert_eq!(descanso(Duration::from_secs(1), 1.0), Duration::ZERO);
    }
}
