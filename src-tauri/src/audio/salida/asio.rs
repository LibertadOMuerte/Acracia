//! Salida ASIO (§4b), solo Windows de 64 bits.
//!
//! Habla directamente con la interfaz COM `IASIO` del driver, sin el SDK de
//! Steinberg: los drivers se buscan en el registro (`HKLM\SOFTWARE\ASIO`), se
//! crean con `CoCreateInstance` (en ASIO el IID es el propio CLSID del driver)
//! y se llaman por su tabla de métodos, cuyo orden es el ABI público de ASIO
//! 2. Así no hace falta descargar el SDK, ni `CPAL_ASIO_DIR`, ni LLVM/Clang.
//!
//! Orden de llamadas: `init` → `getChannels` → `canSampleRate` /
//! `setSampleRate` con la frecuencia **exacta** de la pista (si el driver no
//! la acepta, se rechaza: no se remuestrea) → `getChannelInfo` (el driver
//! dicta el tipo de muestra) → `getBufferSize` → `createBuffers` → `start`.
//!
//! Hilos:
//! - Un **hilo de control** propio (COM de apartamento único, como espera la
//!   mayoría de drivers) crea el driver, lo arranca, bombea mensajes de
//!   Windows y atiende los avisos del driver: `kAsioResetRequest` y el cambio
//!   de tamaño de búfer reinician el driver ahí mismo, sin tocar el motor; un
//!   cambio de frecuencia a otra distinta de la pista es un error (ya no sería
//!   bit-perfect).
//! - El **hilo del driver** llama a `bufferSwitch`: saca del búfer circular
//!   (`puente.rs`) los bytes ya convertidos al tipo del driver, con su huella
//!   CRC, y los reparte en un búfer por canal (ASIO no intercala). Sin
//!   asignaciones ni bloqueos.
//!
//! ASIO solo admite un driver abierto por proceso: mientras uno está en uso,
//! abrir otro (o diagnosticar) devuelve un error claro.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::core::{GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Com::{CLSIDFromString, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ,
};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE};

use super::por_eventos::{self, Abierto, Arranque, SalidaPorEventos};
use super::puente::Consumidor;
use super::{ErrorApertura, Modo};
use crate::audio::formato::{FormatoMuestra, OpcionesSalida, Origen, BITS_DOP, BITS_S32};
use crate::audio::tiempo_real::{Latido, Zona, PRIORIDAD_DRIVER_ASIO};
use crate::tiempo::MS_POR_SEGUNDO;

// ---------------------------------------------------------------------------
// ABI de ASIO 2 (tipos de 32 bits `long` en Windows).

type Long = i32;
type AsioBool = i32;
type AsioError = i32;

const ASE_OK: AsioError = 0;
const ASE_SUCCESS: AsioError = 0x3f4847a0;
/// Errores de ASIO y su explicación.
const NOMBRES_ERROR: [(AsioError, &str); 7] = [
    (-1000, "ASE_NotPresent (no hay dispositivo)"),
    (-999, "ASE_HWMalfunction (fallo del hardware)"),
    (-998, "ASE_InvalidParameter (parámetro no válido)"),
    (-997, "ASE_InvalidMode (modo no válido)"),
    (-996, "ASE_SPNotAdvancing (el reloj no avanza)"),
    (-995, "ASE_NoClock (sin reloj)"),
    (-994, "ASE_NoMemory (sin memoria)"),
];

// Tipos de muestra (ASIOSampleType).
const ST_INT16_LSB: Long = 16;
const ST_INT24_LSB: Long = 17;
const ST_INT32_LSB: Long = 18;
const ST_FLOAT32_LSB: Long = 19;
const ST_INT32_LSB24: Long = 27;
/// Tipo de muestra que no se pudo leer.
const TIPO_DESCONOCIDO: Long = -1;
/// Todos los tipos de muestra, para los informes (`ASIOST…`).
const NOMBRES_TIPO: [(Long, &str); 21] = [
    (0, "Int16MSB"),
    (1, "Int24MSB"),
    (2, "Int32MSB"),
    (3, "Float32MSB"),
    (4, "Float64MSB"),
    (8, "Int32MSB16"),
    (9, "Int32MSB18"),
    (10, "Int32MSB20"),
    (11, "Int32MSB24"),
    (ST_INT16_LSB, "Int16LSB"),
    (ST_INT24_LSB, "Int24LSB"),
    (ST_INT32_LSB, "Int32LSB"),
    (ST_FLOAT32_LSB, "Float32LSB"),
    (20, "Float64LSB"),
    (24, "Int32LSB16"),
    (25, "Int32LSB18"),
    (26, "Int32LSB20"),
    (ST_INT32_LSB24, "Int32LSB24"),
    (32, "DSDInt8LSB1"),
    (33, "DSDInt8MSB1"),
    (40, "DSDInt8NER8"),
];

// Selectores de asioMessage.
const K_SELECTOR_SUPPORTED: Long = 1;
const K_ENGINE_VERSION: Long = 2;
const K_RESET_REQUEST: Long = 3;
const K_BUFFER_SIZE_CHANGE: Long = 4;
const K_RESYNC_REQUEST: Long = 5;
const K_LATENCIES_CHANGED: Long = 6;

/// Bytes del nombre de un canal o de una fuente de reloj (`char[32]`).
const NOMBRE_ASIO: usize = 32;
/// Búferes para el nombre del driver y sus mensajes de error (más de lo que
/// pide el ABI: 32 y 124).
const NOMBRE_DRIVER_MAX: usize = 64;
const MENSAJE_MAX: usize = 128;
/// Fuentes de reloj que se piden al driver.
const RELOJES_MAX: usize = 16;

// ---------------------------------------------------------------------------
// Tiempos y tamaños.

/// Letras UTF-16 de un valor y del nombre de una clave del registro.
const VALOR_REGISTRO_MAX: usize = 512;
const NOMBRE_CLAVE_MAX: usize = 256;
/// Paso de la espera mientras se bombean mensajes.
const PASO_BOMBEO: Duration = Duration::from_millis(5);
/// Plazo para que el driver confirme un cambio de frecuencia, y cada cuánto
/// se le pregunta.
const PLAZO_FRECUENCIA: Duration = Duration::from_secs(2);
const SONDEO_FRECUENCIA: Duration = Duration::from_millis(20);
/// Frames por mitad de búfer como mínimo, y los que se piden en el
/// diagnóstico si el driver no dice los suyos.
const FRAMES_MIN: i32 = 16;
const FRAMES_DIAGNOSTICO: i32 = 512;
/// Tras preparar el driver se espera esto por si pide reiniciarse, hasta
/// estas veces; entre un reinicio y la nueva carga se espera la pausa.
const ESPERA_AVISO_REINICIO: Duration = Duration::from_millis(30);
const REINICIOS_MAX: u32 = 3;
const PAUSA_REINICIO: Duration = Duration::from_millis(200);
/// Lo que puede tardar en abrirse el driver.
const PLAZO_APERTURA: Duration = Duration::from_secs(15);
/// Espera del hilo de control entre avisos del driver.
const ESPERA_CONTROL: Duration = Duration::from_millis(5);
/// Avisos del driver para el hilo de control (bits).
const AVISO_REINICIAR: u32 = 1;
const AVISO_RESINCRONIZAR: u32 = 2;
const AVISO_FRECUENCIA: u32 = 4;
/// Diagnóstico: salidas que se describen, silencio que se reproduce en cada
/// frecuencia y periodos de menos que se toleran antes de hablar de cortes.
const SALIDAS_INFORME_MAX: i32 = 4;
const PRUEBA_SONIDO: Duration = Duration::from_millis(500);
const LLAMADAS_MARGEN: u64 = 2;

fn ok(e: AsioError) -> bool {
    e == ASE_OK || e == ASE_SUCCESS
}

fn nombre_error(e: AsioError) -> &'static str {
    NOMBRES_ERROR.iter().find(|(c, _)| *c == e).map_or("error desconocido", |(_, n)| n)
}

fn nombre_tipo(t: Long) -> String {
    match NOMBRES_TIPO.iter().find(|(c, _)| *c == t) {
        Some((_, n)) => format!("ASIOST{n}"),
        None => format!("tipo {t}"),
    }
}

/// Formato de bytes que coincide exactamente con el tipo del driver: así el
/// hilo de tiempo real solo copia bytes, sin convertir.
fn formato_de_tipo(t: Long) -> Option<FormatoMuestra> {
    match t {
        ST_INT16_LSB => Some(FormatoMuestra::S16),
        ST_INT24_LSB => Some(FormatoMuestra::S24Empaquetado),
        ST_INT32_LSB => Some(FormatoMuestra::S32 { validos: BITS_S32 }),
        ST_INT32_LSB24 => Some(FormatoMuestra::S24En32Bajo),
        ST_FLOAT32_LSB => Some(FormatoMuestra::F32),
        _ => None,
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct InfoCanal {
    channel: Long,
    is_input: AsioBool,
    is_active: AsioBool,
    channel_group: Long,
    tipo: Long,
    nombre: [u8; NOMBRE_ASIO],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct InfoBufer {
    is_input: AsioBool,
    channel_num: Long,
    buffers: [*mut c_void; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FuenteReloj {
    index: Long,
    associated_channel: Long,
    associated_group: Long,
    is_current_source: AsioBool,
    nombre: [u8; NOMBRE_ASIO],
}

/// ASIOSamples / ASIOTimeStamp: 64 bits partidos, la parte alta primero.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Entero64 {
    hi: u32,
    lo: u32,
}

impl Entero64 {
    fn valor(&self) -> u64 {
        ((self.hi as u64) << u32::BITS) | self.lo as u64
    }
}

#[repr(C)]
struct Llamadas {
    buffer_switch: unsafe extern "C" fn(Long, AsioBool),
    sample_rate_did_change: unsafe extern "C" fn(f64),
    asio_message: unsafe extern "C" fn(Long, Long, *mut c_void, *mut f64) -> Long,
    buffer_switch_time_info: unsafe extern "C" fn(*mut c_void, Long, AsioBool) -> *mut c_void,
}

#[repr(C)]
struct IAsio {
    vt: *const Vtabla,
}

type Yo = *mut IAsio;

/// Tabla de métodos de `IASIO` (hereda de `IUnknown`), en el orden del ABI.
#[repr(C)]
struct Vtabla {
    query_interface: unsafe extern "system" fn(Yo, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(Yo) -> u32,
    release: unsafe extern "system" fn(Yo) -> u32,
    init: unsafe extern "system" fn(Yo, *mut c_void) -> AsioBool,
    get_driver_name: unsafe extern "system" fn(Yo, *mut u8),
    get_driver_version: unsafe extern "system" fn(Yo) -> Long,
    get_error_message: unsafe extern "system" fn(Yo, *mut u8),
    start: unsafe extern "system" fn(Yo) -> AsioError,
    stop: unsafe extern "system" fn(Yo) -> AsioError,
    get_channels: unsafe extern "system" fn(Yo, *mut Long, *mut Long) -> AsioError,
    get_latencies: unsafe extern "system" fn(Yo, *mut Long, *mut Long) -> AsioError,
    get_buffer_size: unsafe extern "system" fn(Yo, *mut Long, *mut Long, *mut Long, *mut Long) -> AsioError,
    can_sample_rate: unsafe extern "system" fn(Yo, f64) -> AsioError,
    get_sample_rate: unsafe extern "system" fn(Yo, *mut f64) -> AsioError,
    set_sample_rate: unsafe extern "system" fn(Yo, f64) -> AsioError,
    get_clock_sources: unsafe extern "system" fn(Yo, *mut FuenteReloj, *mut Long) -> AsioError,
    set_clock_source: unsafe extern "system" fn(Yo, Long) -> AsioError,
    get_sample_position: unsafe extern "system" fn(Yo, *mut Entero64, *mut Entero64) -> AsioError,
    get_channel_info: unsafe extern "system" fn(Yo, *mut InfoCanal) -> AsioError,
    create_buffers: unsafe extern "system" fn(Yo, *mut InfoBufer, Long, Long, *mut Llamadas) -> AsioError,
    dispose_buffers: unsafe extern "system" fn(Yo) -> AsioError,
    control_panel: unsafe extern "system" fn(Yo) -> AsioError,
    future: unsafe extern "system" fn(Yo, Long, *mut c_void) -> AsioError,
    output_ready: unsafe extern "system" fn(Yo) -> AsioError,
}

#[link(name = "ole32")]
extern "system" {
    fn CoCreateInstance(clsid: *const GUID, exterior: *mut c_void, contexto: u32, iid: *const GUID, ppv: *mut *mut c_void) -> HRESULT;
}

fn texto_c(b: &[u8]) -> String {
    let fin = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    // Los drivers usan la página de códigos ANSI; para nombres y mensajes
    // basta con Latin-1.
    b[..fin].iter().map(|&c| c as char).collect::<String>().trim().to_string()
}

// ---------------------------------------------------------------------------
// Registro de drivers.

/// Un driver ASIO instalado.
#[derive(Debug, Clone)]
pub struct DriverInstalado {
    /// Nombre de la clave del registro (es el que va en `asio:<nombre>`).
    pub nombre: String,
    pub descripcion: String,
    clsid: GUID,
}

impl DriverInstalado {
    /// FlexASIO pasa por el modo compartido de Windows: no es bit-perfect.
    pub fn compartido(&self) -> bool {
        es_compartido(&self.nombre) || es_compartido(&self.descripcion)
    }

    /// Nombre para mostrar.
    pub fn visible(&self) -> &str {
        if self.descripcion.is_empty() {
            &self.nombre
        } else {
            &self.descripcion
        }
    }
}

fn es_compartido(nombre: &str) -> bool {
    nombre.to_lowercase().contains("flexasio")
}

fn ancho(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn valor_texto(clave: HKEY, valor: &str) -> Option<String> {
    let nombre = ancho(valor);
    let mut buf = [0u16; VALOR_REGISTRO_MAX];
    let mut bytes = (buf.len() * size_of::<u16>()) as u32;
    let r = unsafe {
        RegGetValueW(
            clave,
            PCWSTR::null(),
            PCWSTR(nombre.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut bytes),
        )
    };
    if r != ERROR_SUCCESS {
        return None;
    }
    let n = (bytes as usize / size_of::<u16>()).min(buf.len());
    let fin = buf[..n].iter().position(|&c| c == 0).unwrap_or(n);
    Some(String::from_utf16_lossy(&buf[..fin]))
}

/// Drivers ASIO de 64 bits registrados en el sistema.
pub fn listar() -> Vec<DriverInstalado> {
    let mut v = Vec::new();
    unsafe {
        let mut raiz = HKEY::default();
        let ruta = ancho("SOFTWARE\\ASIO");
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(ruta.as_ptr()), None, KEY_READ, &mut raiz) != ERROR_SUCCESS {
            return v;
        }
        for i in 0.. {
            let mut nombre = [0u16; NOMBRE_CLAVE_MAX];
            let mut largo = nombre.len() as u32;
            let r = RegEnumKeyExW(
                raiz,
                i,
                Some(windows::core::PWSTR(nombre.as_mut_ptr())),
                &mut largo,
                None,
                None,
                None,
                None,
            );
            if r != ERROR_SUCCESS {
                break;
            }
            let nombre = String::from_utf16_lossy(&nombre[..largo as usize]);
            let mut sub = HKEY::default();
            let ruta_sub = ancho(&nombre);
            if RegOpenKeyExW(raiz, PCWSTR(ruta_sub.as_ptr()), None, KEY_READ, &mut sub) != ERROR_SUCCESS {
                continue;
            }
            let clsid = valor_texto(sub, "CLSID");
            let descripcion = valor_texto(sub, "Description").unwrap_or_default();
            let _ = RegCloseKey(sub);
            let Some(clsid) = clsid else { continue };
            let texto = ancho(clsid.trim());
            let Ok(clsid) = CLSIDFromString(PCWSTR(texto.as_ptr())) else { continue };
            v.push(DriverInstalado { nombre, descripcion, clsid });
        }
        let _ = RegCloseKey(raiz);
    }
    v
}

fn buscar(nombre: &str) -> Result<DriverInstalado, ErrorApertura> {
    let lista = listar();
    lista.iter().find(|d| d.nombre == nombre).or_else(|| lista.iter().find(|d| d.nombre.eq_ignore_ascii_case(nombre))).cloned().ok_or_else(|| {
        let hay: Vec<_> = lista.iter().map(|d| d.nombre.as_str()).collect();
        ErrorApertura::dispositivo(if hay.is_empty() {
            format!("El driver ASIO «{nombre}» ya no está instalado (no hay ningún driver ASIO de 64 bits registrado).")
        } else {
            format!("El driver ASIO «{nombre}» ya no está instalado. Drivers disponibles: {}.", hay.join(", "))
        })
    })
}

// ---------------------------------------------------------------------------
// Uso exclusivo del driver, COM y mensajes.

static EN_USO: AtomicBool = AtomicBool::new(false);

/// Solo puede haber un driver ASIO cargado por proceso.
struct Uso(());

impl Uso {
    fn tomar() -> Option<Uso> {
        (!EN_USO.swap(true, Ordering::AcqRel)).then_some(Uso(()))
    }
}

impl Drop for Uso {
    fn drop(&mut self) {
        EN_USO.store(false, Ordering::Release);
    }
}

fn ocupado() -> ErrorApertura {
    ErrorApertura::dispositivo("Ya hay un driver ASIO abierto en el reproductor (ASIO solo admite uno a la vez). Espera a que se cierre y vuelve a intentarlo.")
}

/// COM de apartamento único en el hilo de control, como el SDK de ASIO.
struct Com(bool);

impl Com {
    fn iniciar() -> Com {
        Com(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Algunos drivers usan ventanas ocultas en el hilo que los creó.
fn bombear_mensajes() {
    unsafe {
        let mut m = MSG::default();
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

/// Espera bombeando mensajes.
fn esperar(t: Duration) {
    let fin = Instant::now() + t;
    while Instant::now() < fin {
        bombear_mensajes();
        std::thread::sleep(PASO_BOMBEO);
    }
}

// ---------------------------------------------------------------------------
// Driver cargado.

struct Driver {
    p: Yo,
    buferes: bool,
    en_marcha: bool,
}

impl Driver {
    /// Crea e inicia el driver.
    fn cargar(d: &DriverInstalado) -> Result<Driver, ErrorApertura> {
        let mut p: *mut c_void = std::ptr::null_mut();
        let hr = unsafe { CoCreateInstance(&d.clsid, std::ptr::null_mut(), CLSCTX_INPROC_SERVER.0, &d.clsid, &mut p) };
        if hr.is_err() || p.is_null() {
            return Err(ErrorApertura::dispositivo(format!(
                "No se pudo cargar el driver ASIO «{}» (0x{:08X}). Puede que esté mal instalado o que sea solo de 32 bits.",
                d.visible(),
                hr.0 as u32
            )));
        }
        let driver = Driver { p: p as Yo, buferes: false, en_marcha: false };
        if unsafe { (driver.vt().init)(driver.p, std::ptr::null_mut()) } == 0 {
            let detalle = driver.mensaje();
            return Err(ErrorApertura::dispositivo(format!(
                "El driver ASIO «{}» no se pudo iniciar{}. Comprueba que el DAC está conectado y encendido, y que ningún otro programa está usando su driver ASIO.",
                d.visible(),
                if detalle.is_empty() { String::new() } else { format!(": {detalle}") }
            )));
        }
        Ok(driver)
    }

    fn vt(&self) -> &Vtabla {
        unsafe { &*(*self.p).vt }
    }

    fn mensaje(&self) -> String {
        let mut b = [0u8; MENSAJE_MAX];
        unsafe { (self.vt().get_error_message)(self.p, b.as_mut_ptr()) };
        texto_c(&b)
    }

    /// Mensaje de un error de una llamada.
    fn explicar(&self, e: AsioError) -> String {
        let m = self.mensaje();
        if m.is_empty() {
            nombre_error(e).to_string()
        } else {
            format!("{} — «{m}»", nombre_error(e))
        }
    }

    fn nombre(&self) -> String {
        let mut b = [0u8; NOMBRE_DRIVER_MAX];
        unsafe { (self.vt().get_driver_name)(self.p, b.as_mut_ptr()) };
        texto_c(&b)
    }

    fn version(&self) -> i32 {
        unsafe { (self.vt().get_driver_version)(self.p) }
    }

    fn canales(&self) -> Result<(i32, i32), AsioError> {
        let (mut e, mut s) = (0, 0);
        let r = unsafe { (self.vt().get_channels)(self.p, &mut e, &mut s) };
        if ok(r) { Ok((e, s)) } else { Err(r) }
    }

    fn info_canal(&self, canal: i32) -> Result<InfoCanal, AsioError> {
        let mut i = InfoCanal { channel: canal, is_input: 0, is_active: 0, channel_group: 0, tipo: 0, nombre: [0; NOMBRE_ASIO] };
        let r = unsafe { (self.vt().get_channel_info)(self.p, &mut i) };
        if ok(r) { Ok(i) } else { Err(r) }
    }

    fn tamanos(&self) -> Result<(i32, i32, i32, i32), AsioError> {
        let (mut a, mut b, mut c, mut d) = (0, 0, 0, 0);
        let r = unsafe { (self.vt().get_buffer_size)(self.p, &mut a, &mut b, &mut c, &mut d) };
        if ok(r) { Ok((a, b, c, d)) } else { Err(r) }
    }

    fn latencias(&self) -> Option<(i32, i32)> {
        let (mut e, mut s) = (0, 0);
        ok(unsafe { (self.vt().get_latencies)(self.p, &mut e, &mut s) }).then_some((e, s))
    }

    fn acepta(&self, f: u32) -> bool {
        ok(unsafe { (self.vt().can_sample_rate)(self.p, f as f64) })
    }

    fn frecuencia(&self) -> Option<f64> {
        let mut f = 0.0;
        ok(unsafe { (self.vt().get_sample_rate)(self.p, &mut f) }).then_some(f)
    }

    fn poner_frecuencia(&self, f: u32) -> AsioError {
        unsafe { (self.vt().set_sample_rate)(self.p, f as f64) }
    }

    fn relojes(&self) -> Vec<FuenteReloj> {
        let mut v = [FuenteReloj { index: 0, associated_channel: 0, associated_group: 0, is_current_source: 0, nombre: [0; NOMBRE_ASIO] }; RELOJES_MAX];
        let mut n: Long = v.len() as Long;
        if !ok(unsafe { (self.vt().get_clock_sources)(self.p, v.as_mut_ptr(), &mut n) }) {
            return Vec::new();
        }
        v[..(n.clamp(0, RELOJES_MAX as Long) as usize)].to_vec()
    }

    fn posicion(&self) -> Option<u64> {
        let (mut m, mut t) = (Entero64::default(), Entero64::default());
        ok(unsafe { (self.vt().get_sample_position)(self.p, &mut m, &mut t) }).then(|| m.valor())
    }

    /// Pone la frecuencia exacta y espera a que el driver la confirme.
    fn fijar_frecuencia(&self, f: u32) -> Result<(), String> {
        if self.frecuencia() == Some(f as f64) {
            return Ok(());
        }
        if !self.acepta(f) {
            return Err(format!("el driver no acepta {f} Hz"));
        }
        let r = self.poner_frecuencia(f);
        if !ok(r) {
            return Err(format!("el driver rechazó el cambio a {f} Hz: {}", self.explicar(r)));
        }
        let inicio = Instant::now();
        loop {
            if self.frecuencia() == Some(f as f64) {
                return Ok(());
            }
            if inicio.elapsed() > PLAZO_FRECUENCIA {
                let actual = self.frecuencia().map(|x| format!("{x} Hz")).unwrap_or_else(|| "desconocida".into());
                return Err(format!("pedido {f} Hz, el driver sigue en {actual}"));
            }
            esperar(SONDEO_FRECUENCIA);
        }
    }

    /// Crea los búferes de las salidas `0..canales` con `frames` por mitad.
    fn crear_buferes(&mut self, canales: usize, frames: i32) -> Result<Vec<[*mut u8; 2]>, AsioError> {
        let mut infos: Vec<InfoBufer> = (0..canales)
            .map(|c| InfoBufer { is_input: 0, channel_num: c as Long, buffers: [std::ptr::null_mut(); 2] })
            .collect();
        let r = unsafe {
            (self.vt().create_buffers)(self.p, infos.as_mut_ptr(), canales as Long, frames, &LLAMADAS as *const Llamadas as *mut Llamadas)
        };
        if !ok(r) {
            return Err(r);
        }
        self.buferes = true;
        Ok(infos.iter().map(|i| [i.buffers[0] as *mut u8, i.buffers[1] as *mut u8]).collect())
    }

    fn arrancar(&mut self) -> Result<(), AsioError> {
        let r = unsafe { (self.vt().start)(self.p) };
        if ok(r) {
            self.en_marcha = true;
            Ok(())
        } else {
            Err(r)
        }
    }

    /// Para el driver: cuando vuelve, ya no llama a `bufferSwitch`.
    fn parar(&mut self) {
        if self.en_marcha {
            unsafe { (self.vt().stop)(self.p) };
            self.en_marcha = false;
        }
    }

    fn soltar_buferes(&mut self) {
        self.parar();
        if self.buferes {
            unsafe { (self.vt().dispose_buffers)(self.p) };
            self.buferes = false;
        }
    }

    fn admite_output_ready(&self) -> bool {
        ok(unsafe { (self.vt().output_ready)(self.p) })
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        self.soltar_buferes();
        // ASIOExit del SDK: soltar la única referencia descarga el driver.
        unsafe { (self.vt().release)(self.p) };
    }
}

// ---------------------------------------------------------------------------
// Estado del hilo de tiempo real (lo usa `bufferSwitch`).

struct Rt {
    /// `None` en el diagnóstico: se entrega silencio.
    consumidor: Option<Consumidor>,
    latido: Option<Latido>,
    /// Búfer de cada canal, mitades 0 y 1.
    buferes: Vec<[*mut u8; 2]>,
    frames: usize,
    bytes_muestra: usize,
    /// Un periodo intercalado, tal como sale del puente.
    intercalado: Vec<u8>,
    entregados: u64,
    driver: Yo,
    output_ready: bool,
    llamadas: AtomicU64,
}

impl Rt {
    fn new(driver: &Driver, buferes: Vec<[*mut u8; 2]>, frames: usize, formato: FormatoMuestra) -> Rt {
        let bytes_muestra = formato.bytes();
        Rt {
            consumidor: None,
            latido: None,
            intercalado: vec![0; frames * buferes.len() * bytes_muestra],
            buferes,
            frames,
            bytes_muestra,
            entregados: 0,
            driver: driver.p,
            output_ready: driver.admite_output_ready(),
            llamadas: AtomicU64::new(0),
        }
    }

    /// Un periodo del driver. Tiempo real: sin asignaciones ni bloqueos.
    fn periodo(&mut self, mitad: usize) {
        self.llamadas.fetch_add(1, Ordering::Relaxed);
        let datos = &mut self.intercalado[..];
        match &mut self.consumidor {
            Some(c) => {
                let compartido = &*c.compartido as *const super::puente::Compartido;
                // SAFETY: `compartido` vive en un Arc que el consumidor mantiene.
                let compartido = unsafe { &*compartido };
                if compartido.vaciar.load(Ordering::Acquire) {
                    c.descartar();
                    self.entregados = 0;
                    compartido.reproducidos.store(0, Ordering::Release);
                    compartido.vaciar.store(false, Ordering::Release);
                    if let Some(l) = &mut self.latido {
                        l.pausa();
                    }
                }
                if compartido.pausado.load(Ordering::Acquire) {
                    // Silencio (DoP: DSD marcado, para que el DAC no salga de
                    // DSD). Si sonaba, antes sale su fundido, que es audio de
                    // la pista.
                    let reales = c.silencio(datos).reales;
                    self.entregados += reales as u64;
                    compartido.reproducidos.store(self.entregados, Ordering::Release);
                    if let Some(l) = &mut self.latido {
                        l.pausa();
                    }
                } else {
                    let reales = {
                        let _zona = Zona::entrar();
                        if let Some(l) = &mut self.latido {
                            l.marcar(&compartido.estadisticas);
                        }
                        c.llenar(datos).reales
                    };
                    self.entregados += reales as u64;
                    compartido.reproducidos.store(self.entregados, Ordering::Release);
                }
            }
            // Cero es silencio en todos los tipos admitidos (también en flotante).
            None => datos.fill(0),
        }
        let b = self.bytes_muestra;
        let paso = self.buferes.len() * b;
        for (canal, par) in self.buferes.iter().enumerate() {
            let destino = par[mitad & 1];
            if destino.is_null() {
                continue;
            }
            let mut origen = canal * b;
            for f in 0..self.frames {
                // SAFETY: el driver reservó `frames` muestras de `b` bytes por mitad.
                unsafe { std::ptr::copy_nonoverlapping(datos.as_ptr().add(origen), destino.add(f * b), b) };
                origen += paso;
            }
        }
        if self.output_ready {
            unsafe { ((*(*self.driver).vt).output_ready)(self.driver) };
        }
    }
}

static RT: AtomicPtr<Rt> = AtomicPtr::new(std::ptr::null_mut());

// Avisos del driver para el hilo de control.
static AVISOS: AtomicU32 = AtomicU32::new(0);
static FRECUENCIA_AVISADA: AtomicU64 = AtomicU64::new(0);

static LLAMADAS: Llamadas = Llamadas {
    buffer_switch: cambio_de_bufer,
    sample_rate_did_change: cambio_de_frecuencia,
    asio_message: mensaje_asio,
    buffer_switch_time_info: cambio_de_bufer_con_tiempo,
};

unsafe extern "C" fn cambio_de_bufer(mitad: Long, _directo: AsioBool) {
    let p = RT.load(Ordering::Acquire);
    if !p.is_null() {
        // SAFETY: el hilo de control no toca `Rt` mientras el driver está en
        // marcha, y lo retira de `RT` después de pararlo.
        (*p).periodo(mitad as usize);
    }
}

unsafe extern "C" fn cambio_de_bufer_con_tiempo(tiempo: *mut c_void, mitad: Long, directo: AsioBool) -> *mut c_void {
    cambio_de_bufer(mitad, directo);
    tiempo
}

unsafe extern "C" fn cambio_de_frecuencia(f: f64) {
    FRECUENCIA_AVISADA.store(f.to_bits(), Ordering::Release);
    AVISOS.fetch_or(AVISO_FRECUENCIA, Ordering::AcqRel);
}

unsafe extern "C" fn mensaje_asio(selector: Long, valor: Long, _mensaje: *mut c_void, _opt: *mut f64) -> Long {
    match selector {
        K_SELECTOR_SUPPORTED => matches!(
            valor,
            K_ENGINE_VERSION | K_RESET_REQUEST | K_BUFFER_SIZE_CHANGE | K_RESYNC_REQUEST | K_LATENCIES_CHANGED
        ) as Long,
        K_ENGINE_VERSION => 2,
        K_RESET_REQUEST | K_BUFFER_SIZE_CHANGE => {
            AVISOS.fetch_or(AVISO_REINICIAR, Ordering::AcqRel);
            1
        }
        K_RESYNC_REQUEST => {
            AVISOS.fetch_or(AVISO_RESINCRONIZAR, Ordering::AcqRel);
            1
        }
        K_LATENCIES_CHANGED => 1,
        // kAsioSupportsTimeInfo y el resto: no (se usa bufferSwitch normal).
        _ => 0,
    }
}

// ---------------------------------------------------------------------------
// Apertura.

/// Driver listo para arrancar con los búferes creados.
struct Preparado {
    driver: Driver,
    rt: Box<Rt>,
    formato: FormatoMuestra,
    tipo: Long,
    frames: i32,
    latencia: Option<i32>,
}

fn preparar(d: &DriverInstalado, origen: &Origen) -> Result<Preparado, ErrorApertura> {
    let mut driver = Driver::cargar(d)?;
    let visible = d.visible();
    let canales = origen.canales as usize;
    let (_, salidas) = driver
        .canales()
        .map_err(|e| ErrorApertura::dispositivo(format!("El driver ASIO «{visible}» no informa de sus canales: {}", driver.explicar(e))))?;
    if (salidas as usize) < canales {
        return Err(ErrorApertura::formato(format!(
            "La pista tiene {canales} canales y el driver ASIO «{visible}» solo {salidas} salidas."
        )));
    }
    let f = origen.frecuencia;
    driver.fijar_frecuencia(f).map_err(|e| {
        ErrorApertura::formato(format!(
            "ASIO «{visible}»: {e}. No se remuestrea para no perder el bit-perfect; prueba con otra salida o con la frecuencia de salida fija."
        ))
    })?;
    // El driver dicta el tipo de muestra; tiene que ser el mismo en todos los canales.
    let mut tipo = None;
    for c in 0..canales as i32 {
        let i = driver
            .info_canal(c)
            .map_err(|e| ErrorApertura::dispositivo(format!("ASIO «{visible}»: no se pudo leer el canal {c}: {}", driver.explicar(e))))?;
        match tipo {
            None => tipo = Some(i.tipo),
            Some(t) if t != i.tipo => {
                return Err(ErrorApertura::dispositivo(format!(
                    "ASIO «{visible}»: los canales usan tipos distintos ({} y {}).",
                    nombre_tipo(t),
                    nombre_tipo(i.tipo)
                )))
            }
            _ => {}
        }
    }
    let tipo = tipo.unwrap_or(TIPO_DESCONOCIDO);
    let formato = formato_de_tipo(tipo).ok_or_else(|| {
        ErrorApertura::dispositivo(format!("ASIO «{visible}»: el tipo de muestra {} no está soportado.", nombre_tipo(tipo)))
    })?;
    let (_, _, preferido, _) = driver
        .tamanos()
        .map_err(|e| ErrorApertura::dispositivo(format!("ASIO «{visible}»: no informa del tamaño de búfer: {}", driver.explicar(e))))?;
    let frames = preferido.max(FRAMES_MIN);
    let buferes = driver.crear_buferes(canales, frames).map_err(|e| {
        ErrorApertura::dispositivo(format!("ASIO «{visible}»: no se pudieron crear los búferes: {}", driver.explicar(e)))
    })?;
    let latencia = driver.latencias().map(|(_, s)| s);
    let rt = Box::new(Rt::new(&driver, buferes, frames as usize, formato));
    Ok(Preparado { driver, rt, formato, tipo, frames, latencia })
}

/// Prepara el driver; si pide reiniciarse durante la preparación (algunos lo
/// hacen tras cambiar de frecuencia), lo vuelve a cargar.
fn preparar_con_reinicios(d: &DriverInstalado, origen: &Origen) -> Result<Preparado, ErrorApertura> {
    let mut intento = 0;
    loop {
        AVISOS.store(0, Ordering::Release);
        let p = preparar(d, origen)?;
        esperar(ESPERA_AVISO_REINICIO);
        let avisos = AVISOS.swap(0, Ordering::AcqRel);
        intento += 1;
        if avisos & AVISO_REINICIAR == 0 || intento >= REINICIOS_MAX {
            return Ok(p);
        }
        drop(p);
        esperar(PAUSA_REINICIO);
    }
}

pub fn abrir(nombre: &str, origen: &Origen, opciones: OpcionesSalida) -> Result<SalidaPorEventos, ErrorApertura> {
    let driver = buscar(nombre)?;
    let uso = Uso::tomar().ok_or_else(ocupado)?;
    por_eventos::lanzar("asio", origen, opciones, PLAZO_APERTURA, move |arranque| {
        hilo_control(driver, arranque);
        drop(uso);
    })
}

fn detalle(p: &Preparado, d: &DriverInstalado, version: i32, frecuencia: u32) -> String {
    let mut t = format!("ASIO «{}» v{version} · {}", d.visible(), nombre_tipo(p.tipo));
    if let Some(l) = p.latencia {
        t.push_str(&format!(" · latencia de salida {l} frames ({:.1} ms)", l as f64 * MS_POR_SEGUNDO / frecuencia as f64));
    }
    if p.rt.output_ready {
        t.push_str(" · outputReady");
    }
    if d.compartido() {
        t.push_str(" · pasa por el mezclador de Windows: NO es bit-perfect");
    }
    t
}

fn hilo_control(d: DriverInstalado, arranque: Arranque) {
    let _com = Com::iniciar();
    let origen = arranque.origen().clone();
    let f = origen.frecuencia;
    let mut p = match preparar_con_reinicios(&d, &origen) {
        Ok(p) => p,
        Err(e) => return arranque.fallo(e),
    };
    let periodo = Duration::from_secs_f64(p.frames as f64 / f as f64);
    let nombre = {
        let n = p.driver.nombre();
        if n.is_empty() { d.visible().to_string() } else { n }
    };
    let abierto = Abierto {
        api: "ASIO",
        modo: if d.compartido() { Modo::Compartido } else { Modo::Exclusivo },
        nombre,
        formato: p.formato,
        frames_bufer: p.frames as u32,
        periodo,
        detalle: detalle(&p, &d, p.driver.version(), f),
    };
    let formato = p.formato;
    let Some(consumidor) = arranque.listo(abierto) else { return };
    let compartido = consumidor.compartido.clone();
    // El hilo de tiempo real es del driver: su prioridad la pone el driver.
    compartido.estadisticas.prioridad.store(PRIORIDAD_DRIVER_ASIO, Ordering::Relaxed);
    p.rt.latido = Some(Latido::new(periodo, &compartido.estadisticas));
    p.rt.consumidor = Some(consumidor);

    let mut actual = Some(p);
    'arranque: while let Some(p) = actual.as_mut() {
        RT.store(&mut *p.rt, Ordering::Release);
        if let Err(e) = p.driver.arrancar() {
            compartido.perder(format!("El driver ASIO no arrancó: {}", p.driver.explicar(e)));
            break;
        }
        // Vigilancia: con el driver en marcha, `bufferSwitch` llega en cada
        // periodo (también en pausa, con silencio). Si calla 2 s, el DAC se
        // desconectó o el driver se colgó: se avisa al motor en vez de dejarlo
        // esperando con el búfer lleno.
        let mut vistas = p.rt.llamadas.load(Ordering::Relaxed);
        let mut ultima = Instant::now();
        loop {
            bombear_mensajes();
            if compartido.detener.load(Ordering::Acquire) {
                break 'arranque;
            }
            if let Some(p) = actual.as_ref() {
                let n = p.rt.llamadas.load(Ordering::Relaxed);
                if n != vistas {
                    vistas = n;
                    ultima = Instant::now();
                } else if ultima.elapsed() > Duration::from_secs(2) {
                    compartido.perder(
                        "El DAC dejó de pedir datos al driver ASIO (¿se desconectó el USB?).".into(),
                    );
                    break 'arranque;
                }
            }
            let avisos = AVISOS.swap(0, Ordering::AcqRel);
            if avisos & AVISO_FRECUENCIA != 0 {
                let nueva = f64::from_bits(FRECUENCIA_AVISADA.load(Ordering::Acquire));
                if nueva != f as f64 && nueva > 0.0 {
                    compartido.poner_error(format!(
                        "El driver ASIO cambió la frecuencia a {nueva} Hz mientras sonaba una pista de {f} Hz (¿otro programa o el panel de control del DAC?). Se detiene para no reproducir a una frecuencia equivocada."
                    ));
                    break 'arranque;
                }
            }
            if avisos & AVISO_REINICIAR != 0 {
                // Reinicio pedido por el driver (p. ej. cambio de búfer en su
                // panel): se para, se recarga y se sigue con el mismo puente.
                let mut viejo = actual.take().unwrap();
                viejo.driver.parar();
                RT.store(std::ptr::null_mut(), Ordering::Release);
                let consumidor = viejo.rt.consumidor.take();
                let entregados = viejo.rt.entregados;
                drop(viejo);
                esperar(PAUSA_REINICIO);
                match preparar_con_reinicios(&d, &origen) {
                    Ok(mut nuevo) if nuevo.formato == formato => {
                        let periodo = Duration::from_secs_f64(nuevo.frames as f64 / f as f64);
                        nuevo.rt.latido = Some(Latido::new(periodo, &compartido.estadisticas));
                        nuevo.rt.consumidor = consumidor;
                        // La cuenta de frames sonados sigue: si volviera a
                        // cero, el motor creería que falta todo por sonar.
                        nuevo.rt.entregados = entregados;
                        actual = Some(nuevo);
                        continue 'arranque;
                    }
                    Ok(nuevo) => {
                        compartido.poner_error(format!(
                            "Tras reiniciarse, el driver ASIO cambió el tipo de muestra a {}.",
                            nombre_tipo(nuevo.tipo)
                        ));
                    }
                    // Lo normal al desenchufar el DAC: el driver pide
                    // reiniciarse y ya no encuentra el aparato.
                    Err(e) => compartido.perder(format!("El driver ASIO pidió reiniciarse y no volvió: {e}")),
                }
                break 'arranque;
            }
            std::thread::sleep(ESPERA_CONTROL);
        }
    }
    if let Some(p) = actual.as_mut() {
        p.driver.parar();
    }
    RT.store(std::ptr::null_mut(), Ordering::Release);
    drop(actual);
}

// ---------------------------------------------------------------------------
// Diagnóstico.

/// Frecuencias de `candidatas` que el driver acepta (`canSampleRate`), si
/// sus muestras son enteras de 24 o 32 bits (DoP); ninguna si son de 16
/// bits o coma flotante. `None` si no se pudo cargar el driver (ocupado,
/// desconectado): se volverá a preguntar otro día.
pub fn frecuencias_enteras(nombre: &str, candidatas: &[u32]) -> Option<Vec<u32>> {
    let d = buscar(nombre).ok()?;
    if d.compartido() {
        return Some(Vec::new());
    }
    let uso = Uso::tomar()?;
    let candidatas = candidatas.to_vec();
    let hilo = std::thread::Builder::new().name("asio-dop".into()).spawn(move || {
        let _com = Com::iniciar();
        let r = (|| {
            let driver = Driver::cargar(&d).ok()?;
            let (_, salidas) = driver.canales().ok()?;
            if salidas < 1 {
                return Some(Vec::new());
            }
            let formato = formato_de_tipo(driver.info_canal(0).ok()?.tipo);
            if !formato.is_some_and(|f| f != FormatoMuestra::F32 && f.bits_validos() >= BITS_DOP) {
                return Some(Vec::new());
            }
            Some(candidatas.into_iter().filter(|&f| driver.acepta(f)).collect())
        })();
        drop(uso);
        r
    });
    hilo.ok()?.join().ok()?
}

/// Informe del driver ASIO `nombre`: canales, tipo de muestra, búferes,
/// relojes y, frecuencia por frecuencia, si la acepta, si cambia de verdad y
/// si llega a sonar (silencio digital durante medio segundo).
pub fn diagnostico(nombre: &str, linea: &mut dyn FnMut(String)) {
    let lista = listar();
    linea(format!("Drivers ASIO de 64 bits instalados: {}", lista.len()));
    for d in &lista {
        linea(format!(
            "  · {}{}{}",
            d.nombre,
            if d.descripcion.is_empty() || d.descripcion == d.nombre { String::new() } else { format!(" — {}", d.descripcion) },
            if d.compartido() { " (modo compartido de Windows: no bit-perfect)" } else { "" }
        ));
    }
    let Some(d) = lista.iter().find(|d| d.nombre == nombre).cloned() else {
        linea(format!("No se encontró el driver «{nombre}»."));
        return;
    };
    let Some(uso) = Uso::tomar() else {
        linea(ocupado().mensaje);
        return;
    };
    // Todo en un hilo propio con COM de apartamento único.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let hilo = std::thread::Builder::new().name("asio-diagnostico".into()).spawn(move || {
        let _com = Com::iniciar();
        diagnosticar(&d, &mut |l| {
            let _ = tx.send(l);
        });
        drop(uso);
    });
    match hilo {
        Ok(h) => {
            for l in rx {
                linea(l);
            }
            let _ = h.join();
        }
        Err(e) => linea(format!("No se pudo crear el hilo del diagnóstico: {e}")),
    }
}

fn diagnosticar(d: &DriverInstalado, linea: &mut dyn FnMut(String)) {
    linea(String::new());
    linea(format!("Driver: {}", d.visible()));
    let driver = match Driver::cargar(d) {
        Ok(x) => x,
        Err(e) => return linea(e.mensaje),
    };
    linea(format!("Nombre interno: {} · versión {}", driver.nombre(), driver.version()));
    let salidas = match driver.canales() {
        Ok((e, s)) => {
            linea(format!("Canales: {e} de entrada, {s} de salida"));
            s
        }
        Err(e) => return linea(format!("getChannels falló: {}", driver.explicar(e))),
    };
    for c in 0..salidas.min(SALIDAS_INFORME_MAX) {
        match driver.info_canal(c) {
            Ok(i) => linea(format!("  salida {c}: «{}» · {}", texto_c(&i.nombre), nombre_tipo(i.tipo))),
            Err(e) => linea(format!("  salida {c}: getChannelInfo falló: {}", driver.explicar(e))),
        }
    }
    match driver.tamanos() {
        Ok((min, max, pref, gran)) => linea(format!("Búfer: mínimo {min}, máximo {max}, preferido {pref}, granularidad {gran} frames")),
        Err(e) => linea(format!("getBufferSize falló: {}", driver.explicar(e))),
    }
    let relojes = driver.relojes();
    if !relojes.is_empty() {
        let v: Vec<String> = relojes
            .iter()
            .map(|r| format!("{}{}", texto_c(&r.nombre), if r.is_current_source != 0 { " (actual)" } else { "" }))
            .collect();
        linea(format!("Relojes: {}", v.join(", ")));
    }
    let inicial = driver.frecuencia();
    linea(format!("Frecuencia actual: {}", inicial.map(|f| format!("{f} Hz")).unwrap_or_else(|| "desconocida".into())));
    drop(driver);

    let canales = salidas.clamp(0, 2) as usize;
    if canales == 0 {
        return linea("El driver no tiene salidas.".into());
    }
    linea(String::new());
    linea("Prueba por frecuencia (silencio digital, 0,5 s):".into());
    for f in super::FRECUENCIAS_DIAGNOSTICO {
        let texto = probar_frecuencia(d, f, canales);
        linea(format!("  {:>6} Hz: {texto}", f));
    }
    // Se deja el driver como estaba.
    if let Some(f0) = inicial {
        if let Ok(driver) = Driver::cargar(d) {
            let _ = driver.fijar_frecuencia(f0 as u32);
        }
    }
}

fn probar_frecuencia(d: &DriverInstalado, f: u32, canales: usize) -> String {
    AVISOS.store(0, Ordering::Release);
    let mut driver = match Driver::cargar(d) {
        Ok(x) => x,
        Err(e) => return format!("no se pudo cargar: {}", e.mensaje),
    };
    if !driver.acepta(f) {
        return "no la acepta (canSampleRate)".into();
    }
    let inicio = Instant::now();
    if let Err(e) = driver.fijar_frecuencia(f) {
        return format!("la acepta, pero {e}");
    }
    let cambio = inicio.elapsed();
    let tipo = driver.info_canal(0).map(|i| i.tipo).unwrap_or(TIPO_DESCONOCIDO);
    let Some(formato) = formato_de_tipo(tipo) else {
        return format!("cambia, pero el tipo {} no está soportado", nombre_tipo(tipo));
    };
    let frames = driver.tamanos().map(|t| t.2).unwrap_or(FRAMES_DIAGNOSTICO).max(FRAMES_MIN);
    let buferes = match driver.crear_buferes(canales, frames) {
        Ok(b) => b,
        Err(e) => return format!("cambia, pero createBuffers falló: {}", driver.explicar(e)),
    };
    let mut rt = Box::new(Rt::new(&driver, buferes, frames as usize, formato));
    RT.store(&mut *rt, Ordering::Release);
    let pos0 = driver.posicion();
    let r = match driver.arrancar() {
        Ok(()) => {
            esperar(PRUEBA_SONIDO);
            let pos1 = driver.posicion();
            driver.parar();
            let llamadas = rt.llamadas.load(Ordering::Relaxed);
            let esperadas = (f as f64 * PRUEBA_SONIDO.as_secs_f64() / frames as f64).round() as u64;
            let avance = match (pos0, pos1) {
                (Some(a), Some(b)) => format!(", reloj +{} muestras", b.saturating_sub(a)),
                _ => String::new(),
            };
            let estado = if llamadas == 0 {
                "NO SUENA: el driver no pidió datos"
            } else if llamadas + LLAMADAS_MARGEN < esperadas / 2 {
                "suena con cortes"
            } else {
                "OK"
            };
            format!(
                "{estado} ({} en {} ms; {llamadas} periodos de {frames} frames, esperados ~{esperadas}{avance})",
                nombre_tipo(tipo),
                cambio.as_millis()
            )
        }
        Err(e) => format!("cambia, pero start falló: {}", driver.explicar(e)),
    };
    RT.store(std::ptr::null_mut(), Ordering::Release);
    drop(driver);
    drop(rt);
    let avisos = AVISOS.swap(0, Ordering::AcqRel);
    if avisos & AVISO_REINICIAR != 0 {
        format!("{r} · el driver pidió reiniciarse")
    } else {
        r
    }
}
