//! Salida WASAPI (Windows, §4b).
//!
//! Exclusiva: `AUDCLNT_SHAREMODE_EXCLUSIVE` + `EVENTCALLBACK` en un hilo
//! "Pro Audio", formato negociado con `IsFormatSupported` a la frecuencia
//! exacta del archivo (si no se acepta, se rechaza), manejo de
//! `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED` y posición con `IAudioClock`.
//!
//! Compartida: flotante de 32 bits con `AUTOCONVERTPCM`; Windows remuestrea a
//! la frecuencia de su mezclador (ruta PROCESADA).
//!
//! ## Apertura del dispositivo
//!
//! Todo ocurre en el hilo de tiempo real y con **un solo** `IAudioClient`
//! por intento: activar → negociar formato → inicializar. Si Windows
//! responde "ocupado" (`0x800700AA`, `ERROR_BUSY`, o
//! `AUDCLNT_E_DEVICE_IN_USE`) se suelta todo y se reintenta con un cliente
//! nuevo durante unos segundos: los drivers USB tardan en liberar el flujo
//! anterior y en cambiar de frecuencia, y el mezclador de Windows tarda en
//! ceder el dispositivo. Entre el cierre de un flujo exclusivo y la apertura
//! siguiente se deja además un tiempo mínimo de asentamiento.
//!
//! Si el dispositivo sigue ocupado, el mensaje dice a qué frecuencia y
//! formato se intentó, qué programas lo tienen abierto y a qué frecuencia lo
//! mantiene Windows. `diagnostico()` (ejemplo `diagnostico_wasapi`) hace la
//! prueba completa frecuencia por frecuencia.
//!
//! El hilo de tiempo real solo copia bytes desde el búfer circular; la
//! conversión y el dither se hacen en el hilo del motor.

use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{Interface, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::{PKEY_DeviceInterface_FriendlyName, PKEY_Device_FriendlyName};
use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE, PROPERTYKEY, RPC_E_CHANGED_MODE, S_OK, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::{
    KSDATAFORMAT_SUBTYPE_PCM, SPEAKER_BACK_LEFT, SPEAKER_BACK_RIGHT, SPEAKER_FRONT_CENTER, SPEAKER_FRONT_LEFT,
    SPEAKER_FRONT_RIGHT, SPEAKER_LOW_FREQUENCY, SPEAKER_SIDE_LEFT, SPEAKER_SIDE_RIGHT, WAVE_FORMAT_EXTENSIBLE,
};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

use super::por_eventos::{self, Abierto, Arranque, SalidaPorEventos};
use super::puente::Consumidor;
use super::{ErrorApertura, Modo};
use crate::audio::formato::{FormatoMuestra, OpcionesSalida, Origen, BITS_S16, BITS_S24, BITS_S32};
use crate::audio::tiempo_real::{plataforma, Latido, Zona, MEMORIA_PILA_FIJADA, PILA_TIEMPO_REAL};
use crate::audio::HZ_POR_KHZ;
use crate::tiempo::MS_POR_SEGUNDO;

/// `HRESULT_FROM_WIN32(ERROR_BUSY)`: "El recurso solicitado está en uso".
/// Lo devuelve el driver (no WASAPI) cuando no puede crear el flujo porque el
/// dispositivo, o su reloj, todavía está tomado.
pub const OCUPADO: HRESULT = HRESULT(0x800700AAu32 as i32);
/// `HRESULT_FROM_WIN32(ERROR_GEN_FAILURE)`.
const FALLO_GENERAL: HRESULT = HRESULT(0x8007001Fu32 as i32);

/// `HRESULT_FROM_WIN32(ERROR_NOT_FOUND)`.
const NO_ENCONTRADO: HRESULT = HRESULT(0x80070490u32 as i32);

/// Cuánto se insiste mientras el dispositivo responde "ocupado".
const PACIENCIA: Duration = Duration::from_millis(4000);
/// Tiempo mínimo entre cerrar un flujo exclusivo y abrir el siguiente.
const ASENTAMIENTO: Duration = Duration::from_millis(150);
/// Espera entre intentos de apertura: empieza aquí y se dobla hasta el máximo.
const REINTENTO_INICIAL: Duration = Duration::from_millis(60);
const REINTENTO_MAX: Duration = Duration::from_millis(500);
/// Margen para un driver lento, además del asentamiento y la paciencia.
const MARGEN_DRIVER_LENTO: Duration = Duration::from_secs(8);

/// Unidades de `REFERENCE_TIME` (100 ns) por segundo, y nanosegundos de una.
const REFTIME_POR_SEGUNDO: i64 = 10_000_000;
const NS_POR_REFTIME: u64 = 100;
/// Periodo si el driver no dice el suyo (10 ms).
const PERIODO_POR_DEFECTO: i64 = REFTIME_POR_SEGUNDO / 100;
/// Búfer que se pide en modo compartido (100 ms).
const BUFER_COMPARTIDO: i64 = REFTIME_POR_SEGUNDO / 10;

/// Bytes que `WAVEFORMATEXTENSIBLE` añade a `WAVEFORMATEX` (su `cbSize`).
const BYTES_EXTENSIBLE: u16 = (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16;
/// Altavoces de cada disposición de canales.
const ALTAVOCES_MONO: u32 = SPEAKER_FRONT_CENTER;
const ALTAVOCES_ESTEREO: u32 = SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT;
const ALTAVOCES_CUADRAFONICO: u32 = ALTAVOCES_ESTEREO | SPEAKER_BACK_LEFT | SPEAKER_BACK_RIGHT;
const ALTAVOCES_5_1: u32 = ALTAVOCES_CUADRAFONICO | SPEAKER_FRONT_CENTER | SPEAKER_LOW_FREQUENCY;
const ALTAVOCES_7_1: u32 = ALTAVOCES_5_1 | SPEAKER_SIDE_LEFT | SPEAKER_SIDE_RIGHT;

/// Letras UTF-16 de la ruta de un proceso (dos veces `MAX_PATH`).
const RUTA_PROCESO_MAX: usize = 520;

/// Espera del hilo de tiempo real con el flujo parado.
const ESPERA_PARADO: Duration = Duration::from_millis(5);
/// Espera del aviso del driver con el flujo en marcha, y cuántas seguidas
/// sin aviso (10 × 200 ms = 2 s) dan el dispositivo por perdido.
const ESPERA_EVENTO_MS: u32 = 200;
const SILENCIOS_MAX: u32 = 10;
/// Espera del aviso del driver fuera de la reproducción (pruebas y captura).
const ESPERA_EVENTO_LARGA_MS: u32 = 500;
/// Segundos de captura para los que se reserva memoria de entrada.
const SEGUNDOS_RESERVA_CAPTURA: usize = 30;

/// Diagnóstico: en estéreo, paciencia con un dispositivo ocupado, silencio
/// que se reproduce en cada prueba, pausa entre pruebas y bits que se prueban
/// (los segundos, también en los cambios rápidos de frecuencia).
const CANALES_DIAGNOSTICO: u16 = 2;
const PACIENCIA_DIAGNOSTICO: Duration = Duration::from_secs(8);
const SILENCIO_DIAGNOSTICO_MS: u64 = 400;
const PAUSA_ENTRE_PRUEBAS: Duration = Duration::from_secs(1);
const BITS_PRUEBA: [u32; 2] = [BITS_S16, BITS_S24];
const BITS_CAMBIO_RAPIDO: u32 = BITS_S24;
/// Familia de frecuencias de 48 kHz (para probar un cambio de familia).
const FAMILIA_48K: u32 = 48_000;

/// Momento en que se cerró el último flujo exclusivo.
static ULTIMO_CIERRE: Mutex<Option<Instant>> = Mutex::new(None);

/// Inicializa COM en modo multihilo en el hilo actual (idempotente).
pub fn iniciar_com() {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        if hr.is_err() && hr != RPC_E_CHANGED_MODE {
            eprintln!("CoInitializeEx: {hr:?}");
        }
    }
}

fn hex(hr: HRESULT) -> String {
    format!("0x{:08X}", hr.0 as u32)
}

fn ocupado(hr: HRESULT) -> bool {
    hr == OCUPADO || hr == AUDCLNT_E_DEVICE_IN_USE
}

/// Explica al usuario los errores habituales de WASAPI.
pub fn explicar(hr: HRESULT) -> String {
    match hr {
        OCUPADO => "El dispositivo está ocupado: otro programa, o el propio Windows, lo mantiene abierto.".into(),
        AUDCLNT_E_DEVICE_IN_USE => {
            "Otro programa está usando el dispositivo en modo exclusivo. Ciérralo e inténtalo de nuevo.".into()
        }
        AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED => "Windows no permite el modo exclusivo en este dispositivo. Actívalo en \
             Configuración de sonido → Propiedades del dispositivo → Opciones avanzadas → \
             \"Permitir que las aplicaciones tomen el control exclusivo de este dispositivo\"."
            .into(),
        AUDCLNT_E_UNSUPPORTED_FORMAT => "El dispositivo no acepta ese formato en modo exclusivo.".into(),
        AUDCLNT_E_DEVICE_INVALIDATED => {
            "El dispositivo se desconectó o Windows cambió su configuración. Vuelve a reproducir.".into()
        }
        AUDCLNT_E_RESOURCES_INVALIDATED => "Windows reinició el flujo de audio. Vuelve a reproducir.".into(),
        AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => "Tamaño de búfer no alineado (el driver rechazó el periodo).".into(),
        AUDCLNT_E_BUFFER_SIZE_ERROR | AUDCLNT_E_INVALID_DEVICE_PERIOD => {
            "El driver no aceptó el tamaño de búfer pedido.".into()
        }
        AUDCLNT_E_ENDPOINT_CREATE_FAILED => {
            "Windows no pudo abrir el dispositivo (está desconectado o su driver falló).".into()
        }
        AUDCLNT_E_SERVICE_NOT_RUNNING => "El servicio de audio de Windows no está en marcha.".into(),
        E_ACCESSDENIED => "Windows denegó el acceso al dispositivo.".into(),
        FALLO_GENERAL => "El driver del dispositivo falló (¿se desconectó?).".into(),
        NO_ENCONTRADO => "No se encontró el dispositivo: no hay ninguna salida de audio activa o se desconectó.".into(),
        _ => {
            let texto = hr.message();
            let texto = texto.trim();
            if texto.is_empty() {
                format!("Error de WASAPI {}", hex(hr))
            } else {
                format!("Error de WASAPI {}: {texto}", hex(hr))
            }
        }
    }
}

fn error(e: windows::core::Error) -> String {
    explicar(e.code())
}

/// Convierte un id de endpoint a UTF-16 con terminador.
fn ancho(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn enumerador() -> Result<IMMDeviceEnumerator, String> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(error) }
}

pub(crate) fn dispositivo(id: &str) -> Result<IMMDevice, String> {
    let e = enumerador()?;
    if id.is_empty() || id == "predeterminado" {
        return unsafe { e.GetDefaultAudioEndpoint(eRender, eConsole).map_err(error) };
    }
    let w = ancho(id);
    unsafe { e.GetDevice(PCWSTR(w.as_ptr())).map_err(|_| "El dispositivo ya no está disponible.".to_string()) }
}

fn propiedad(d: &IMMDevice, clave: &PROPERTYKEY) -> Option<String> {
    unsafe {
        let v = d.OpenPropertyStore(STGM_READ).and_then(|p| p.GetValue(clave)).ok()?;
        // Los nombres son cadenas (VT_LPWSTR): se leen directamente.
        let interno = &v.Anonymous.Anonymous;
        let texto = if interno.vt == VT_LPWSTR && !interno.Anonymous.pwszVal.is_null() {
            interno.Anonymous.pwszVal.to_string().ok()?
        } else {
            v.to_string()
        };
        (!texto.is_empty()).then_some(texto)
    }
}

pub fn nombre_amigable(d: &IMMDevice) -> String {
    propiedad(d, &PKEY_Device_FriendlyName).unwrap_or_else(|| "Dispositivo de audio".into())
}

pub fn id_de(d: &IMMDevice) -> Option<String> {
    unsafe {
        let p = d.GetId().ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

pub(crate) fn extremos(flujo: EDataFlow) -> Vec<IMMDevice> {
    let mut v = Vec::new();
    unsafe {
        let Ok(e) = enumerador() else { return v };
        let Ok(col) = e.EnumAudioEndpoints(flujo, DEVICE_STATE_ACTIVE) else { return v };
        for i in 0..col.GetCount().unwrap_or(0) {
            if let Ok(d) = col.Item(i) {
                v.push(d);
            }
        }
    }
    v
}

/// Lista (id, nombre) de las salidas activas.
pub fn listar() -> Result<Vec<(String, String)>, String> {
    iniciar_com();
    enumerador()?;
    Ok(extremos(eRender).iter().filter_map(|d| Some((id_de(d)?, nombre_amigable(d)))).collect())
}

/// Lista (id, nombre) de las entradas activas (para la prueba de loopback).
pub fn listar_entradas() -> Result<Vec<(String, String)>, String> {
    iniciar_com();
    enumerador()?;
    Ok(extremos(eCapture).iter().filter_map(|d| Some((id_de(d)?, nombre_amigable(d)))).collect())
}

pub(crate) fn formato_wave(f: FormatoMuestra, frecuencia: u32, canales: u16) -> WAVEFORMATEXTENSIBLE {
    let contenedor = (f.bytes() as u32 * u8::BITS) as u16;
    let (validos, sub) = match f {
        FormatoMuestra::F32 => (contenedor, KSDATAFORMAT_SUBTYPE_IEEE_FLOAT),
        _ => (f.bits_validos() as u16, KSDATAFORMAT_SUBTYPE_PCM),
    };
    let bloque = canales * contenedor / u8::BITS as u16;
    let mascara = match canales {
        1 => ALTAVOCES_MONO,
        2 => ALTAVOCES_ESTEREO,
        4 => ALTAVOCES_CUADRAFONICO,
        6 => ALTAVOCES_5_1,
        8 => ALTAVOCES_7_1,
        _ => 0,
    };
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: canales,
            nSamplesPerSec: frecuencia,
            nAvgBytesPerSec: frecuencia * bloque as u32,
            nBlockAlign: bloque,
            wBitsPerSample: contenedor,
            cbSize: BYTES_EXTENSIBLE,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: validos },
        dwChannelMask: mascara,
        SubFormat: sub,
    }
}

/// Orden de preferencia de WASAPI (§4b): para 16 bits, 16 → 32 (24 válidos)
/// → 24 empaquetado; para 24/32 bits o con pérdida, 32 (32 o 24 válidos) →
/// 24 empaquetado → 16.
fn candidatos(origen: &Origen) -> Vec<FormatoMuestra> {
    use FormatoMuestra::*;
    if origen.bits_efectivos() <= BITS_S16 {
        vec![S16, S32 { validos: BITS_S24 }, S32 { validos: BITS_S32 }, S24Empaquetado]
    } else {
        vec![S32 { validos: BITS_S32 }, S32 { validos: BITS_S24 }, S24Empaquetado, S16]
    }
}

/// Por qué falló un intento de apertura.
#[derive(Debug, Clone, Copy)]
enum Fallo {
    Sistema { hr: HRESULT, paso: &'static str, formato: Option<FormatoMuestra> },
    /// Ningún formato a la frecuencia de la pista.
    SinFormato,
    SinDispositivo,
}

impl Fallo {
    fn transitorio(&self) -> bool {
        matches!(self, Fallo::Sistema { hr, .. } if ocupado(*hr))
    }
}

fn sistema(paso: &'static str, formato: Option<FormatoMuestra>) -> impl Fn(windows::core::Error) -> Fallo {
    move |e| Fallo::Sistema { hr: e.code(), paso, formato }
}

/// Errores de `IsFormatSupported` que no hablan del formato sino del
/// dispositivo: no tiene sentido probar el formato siguiente.
fn del_dispositivo(hr: HRESULT) -> bool {
    ocupado(hr)
        || [
            AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED,
            AUDCLNT_E_DEVICE_INVALIDATED,
            AUDCLNT_E_SERVICE_NOT_RUNNING,
            AUDCLNT_E_ENDPOINT_CREATE_FAILED,
            E_ACCESSDENIED,
        ]
        .contains(&hr)
}

/// Errores con los que WASAPI dice que el dispositivo se fue mientras
/// sonaba (desenchufado, apagado, driver reiniciado): el motor pausa y
/// espera a que vuelva.
fn se_fue(hr: HRESULT) -> bool {
    [
        AUDCLNT_E_DEVICE_INVALIDATED,
        AUDCLNT_E_RESOURCES_INVALIDATED,
        AUDCLNT_E_ENDPOINT_CREATE_FAILED,
        AUDCLNT_E_SERVICE_NOT_RUNNING,
        FALLO_GENERAL,
        NO_ENCONTRADO,
    ]
    .contains(&hr)
}

/// ¿Está activa (enchufada y habilitada) la salida `id`? `""` es la
/// predeterminada: basta con que haya alguna.
pub fn presente(id: &str) -> Option<bool> {
    iniciar_com();
    let e = enumerador().ok()?;
    if id.is_empty() || id == "predeterminado" {
        return Some(unsafe { e.GetDefaultAudioEndpoint(eRender, eConsole) }.is_ok());
    }
    let w = ancho(id);
    let Ok(d) = (unsafe { e.GetDevice(PCWSTR(w.as_ptr())) }) else { return Some(false) };
    Some(unsafe { d.GetState() }.is_ok_and(|s| s == DEVICE_STATE_ACTIVE))
}

/// Para ASIO: busca entre todas las salidas de Windows (también las
/// desenchufadas) las del mismo aparato por el nombre. `Some(true)` si
/// alguna está activa, `Some(false)` si existen pero ninguna está activa y
/// `None` si ninguna se parece (no se puede saber).
pub fn presente_por_nombre(nombre: &str) -> Option<bool> {
    iniciar_com();
    let e = enumerador().ok()?;
    let mut alguna = false;
    unsafe {
        let col = e.EnumAudioEndpoints(eRender, DEVICE_STATE(DEVICE_STATEMASK_ALL)).ok()?;
        for i in 0..col.GetCount().unwrap_or(0) {
            let Ok(d) = col.Item(i) else { continue };
            if !crate::audio::volumen::parecido(nombre, &nombre_amigable(&d)) {
                continue;
            }
            if d.GetState().is_ok_and(|s| s == DEVICE_STATE_ACTIVE) {
                return Some(true);
            }
            alguna = true;
        }
    }
    alguna.then_some(false)
}

fn negociar(cliente: &IAudioClient, origen: &Origen) -> Result<FormatoMuestra, Fallo> {
    for f in candidatos(origen) {
        let w = formato_wave(f, origen.frecuencia, origen.canales);
        let hr = unsafe {
            cliente.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &w as *const _ as *const WAVEFORMATEX, None)
        };
        if hr == S_OK {
            return Ok(f);
        }
        if del_dispositivo(hr) {
            return Err(Fallo::Sistema { hr, paso: "consultar el formato", formato: Some(f) });
        }
    }
    Err(Fallo::SinFormato)
}

/// Frecuencias de `candidatas` que el driver dice aceptar en exclusivo con
/// enteros de 24 o 32 bits en estéreo (DoP). `None` si no se pudo preguntar
/// o el driver respondió algo que no es «sí» ni «formato no admitido» (por
/// ejemplo, ocupado): se volverá a preguntar otro día.
pub fn frecuencias_enteras(id: &str, candidatas: &[u32]) -> Option<Vec<u32>> {
    iniciar_com();
    let d = dispositivo(id).ok()?;
    let cliente: IAudioClient = unsafe { d.Activate(CLSCTX_ALL, None) }.ok()?;
    let formatos = [FormatoMuestra::S32 { validos: BITS_S32 }, FormatoMuestra::S32 { validos: BITS_S24 }, FormatoMuestra::S24Empaquetado];
    let mut aceptadas = Vec::new();
    for &hz in candidatas {
        let mut alguna = false;
        for f in formatos {
            let w = formato_wave(f, hz, 2);
            let hr = unsafe { cliente.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &w as *const _ as *const WAVEFORMATEX, None) };
            if hr == S_OK {
                alguna = true;
                break;
            }
            if hr != AUDCLNT_E_UNSUPPORTED_FORMAT {
                return None;
            }
        }
        if alguna {
            aceptadas.push(hz);
        }
    }
    Some(aceptadas)
}

struct Parametros {
    id: String,
    modo: Modo,
    origen: Origen,
}

/// Evento de Windows que se cierra al soltarlo.
struct Evento(HANDLE);

impl Drop for Evento {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Anota el momento del cierre cuando ya se soltaron las interfaces COM.
struct Cierre(bool);

impl Drop for Cierre {
    fn drop(&mut self) {
        if self.0 {
            if let Ok(mut g) = ULTIMO_CIERRE.lock() {
                *g = Some(Instant::now());
            }
        }
    }
}

/// Flujo abierto e inicializado. Los campos se sueltan en este orden: los
/// servicios, el cliente (ahí Windows libera el dispositivo), el evento y,
/// al final, la anotación del cierre.
struct Dispositivo {
    render: IAudioRenderClient,
    reloj: IAudioClock,
    cliente: IAudioClient,
    evento: Evento,
    _cierre: Cierre,
    formato: FormatoMuestra,
    frames_bufer: u32,
    periodo: Duration,
    nombre: String,
}

impl Drop for Dispositivo {
    fn drop(&mut self) {
        unsafe {
            let _ = self.cliente.Stop();
        }
    }
}

/// Inicializa `cliente`. Devuelve el cliente inicializado (puede ser otro),
/// los frames del búfer y el periodo en unidades de 100 ns.
unsafe fn inicializar(
    d: &IMMDevice,
    cliente: IAudioClient,
    p: &Parametros,
    w: &WAVEFORMATEXTENSIBLE,
) -> windows::core::Result<(IAudioClient, u32, i64)> {
    let pf = w as *const _ as *const WAVEFORMATEX;
    let (mut defecto, mut minimo) = (0i64, 0i64);
    cliente.GetDevicePeriod(Some(&mut defecto), Some(&mut minimo))?;
    let mut periodo = defecto.max(minimo);
    if periodo <= 0 {
        periodo = PERIODO_POR_DEFECTO;
    }
    match p.modo {
        Modo::Compartido => {
            let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            cliente.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFER_COMPARTIDO, 0, pf, None)?;
            let frames = cliente.GetBufferSize()?;
            Ok((cliente, frames, periodo))
        }
        Modo::Exclusivo => {
            let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
            let cliente = match cliente.Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, flags, periodo, periodo, pf, None) {
                Ok(()) => cliente,
                Err(e) if e.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
                    // Frecuente en HD Audio y DAC USB: el driver dice cuántos
                    // frames quiere; se recalcula el periodo y se inicializa
                    // un cliente nuevo (el anterior ya no sirve y se suelta
                    // antes de activar el siguiente).
                    let frames = cliente.GetBufferSize()?;
                    periodo = (REFTIME_POR_SEGUNDO as f64 * frames as f64 / p.origen.frecuencia as f64 + 0.5) as i64;
                    drop(cliente);
                    let nuevo: IAudioClient = d.Activate(CLSCTX_ALL, None)?;
                    nuevo.Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, flags, periodo, periodo, pf, None)?;
                    nuevo
                }
                Err(e) => return Err(e),
            };
            let frames = cliente.GetBufferSize()?;
            Ok((cliente, frames, periodo))
        }
    }
}

/// Un intento completo de apertura con un `IAudioClient` nuevo. Si falla, al
/// volver ya está todo liberado.
fn intentar(p: &Parametros) -> Result<Dispositivo, Fallo> {
    unsafe {
        let d = dispositivo(&p.id).map_err(|_| Fallo::SinDispositivo)?;
        let nombre = nombre_amigable(&d);
        let cliente: IAudioClient = d.Activate(CLSCTX_ALL, None).map_err(sistema("activar el dispositivo", None))?;
        let formato = match p.modo {
            Modo::Exclusivo => negociar(&cliente, &p.origen)?,
            Modo::Compartido => FormatoMuestra::F32,
        };
        let w = formato_wave(formato, p.origen.frecuencia, p.origen.canales);
        let (cliente, frames_bufer, periodo) =
            inicializar(&d, cliente, p, &w).map_err(sistema("inicializar el flujo", Some(formato)))?;
        let preparar = sistema("preparar el flujo", Some(formato));
        let evento = Evento(CreateEventW(None, false, false, None).map_err(&preparar)?);
        cliente.SetEventHandle(evento.0).map_err(&preparar)?;
        let render: IAudioRenderClient = cliente.GetService().map_err(&preparar)?;
        let reloj: IAudioClock = cliente.GetService().map_err(&preparar)?;
        Ok(Dispositivo {
            render,
            reloj,
            cliente,
            evento,
            _cierre: Cierre(p.modo == Modo::Exclusivo),
            formato,
            frames_bufer,
            periodo: Duration::from_nanos(periodo.max(1) as u64 * NS_POR_REFTIME),
            nombre,
        })
    }
}

/// Espera a que haya pasado el tiempo de asentamiento desde el último cierre.
fn esperar_asentamiento() {
    let ultimo = ULTIMO_CIERRE.lock().ok().and_then(|g| *g);
    if let Some(t) = ultimo {
        let pasado = t.elapsed();
        if pasado < ASENTAMIENTO {
            std::thread::sleep(ASENTAMIENTO - pasado);
        }
    }
}

/// Resultado de abrir con reintentos: cuántos intentos y cuánto tiempo.
struct Apertura {
    intentos: u32,
    duracion: Duration,
}

/// Abre el dispositivo insistiendo mientras responda "ocupado".
fn abrir_con_reintentos(
    p: &Parametros,
    paciencia: Duration,
    cancelado: &dyn Fn() -> bool,
) -> (Result<Dispositivo, Fallo>, Apertura) {
    if p.modo == Modo::Exclusivo {
        esperar_asentamiento();
    }
    let inicio = Instant::now();
    let mut espera = REINTENTO_INICIAL;
    let mut intentos = 0;
    loop {
        intentos += 1;
        match intentar(p) {
            Err(f) if f.transitorio() && inicio.elapsed() < paciencia && !cancelado() => {
                std::thread::sleep(espera);
                espera = (espera * 2).min(REINTENTO_MAX);
            }
            r => return (r, Apertura { intentos, duracion: inicio.elapsed() }),
        }
    }
}

// ---------------------------------------------------------------------------
// Quién tiene el dispositivo
// ---------------------------------------------------------------------------

fn nombre_proceso(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return format!("proceso {pid}");
        };
        let mut bufer = [0u16; RUTA_PROCESO_MAX];
        let mut n = bufer.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(bufer.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return format!("proceso {pid}");
        }
        let ruta = String::from_utf16_lossy(&bufer[..n as usize]);
        ruta.rsplit(['\\', '/']).next().unwrap_or(&ruta).to_string()
    }
}

/// Programas con una sesión de audio activa en este extremo (sin contar este
/// proceso).
fn sesiones_activas(d: &IMMDevice) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    unsafe {
        let Ok(gestor) = d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { return v };
        let Ok(lista) = gestor.GetSessionEnumerator() else { return v };
        for i in 0..lista.GetCount().unwrap_or(0) {
            let Ok(sesion) = lista.GetSession(i) else { continue };
            if sesion.GetState().ok() != Some(AudioSessionStateActive) {
                continue;
            }
            let Ok(s2) = sesion.cast::<IAudioSessionControl2>() else { continue };
            let nombre = if s2.IsSystemSoundsSession() == S_OK {
                "sonidos del sistema".to_string()
            } else {
                match s2.GetProcessId() {
                    Ok(pid) if pid == GetCurrentProcessId() => continue,
                    Ok(pid) if pid != 0 => nombre_proceso(pid),
                    _ => "un programa sin identificar".to_string(),
                }
            };
            if !v.contains(&nombre) {
                v.push(nombre);
            }
        }
    }
    v
}

/// Frecuencia y bits del formato compartido (el "formato predeterminado" de
/// Windows para el dispositivo).
fn formato_compartido(d: &IMMDevice) -> Option<(u32, u16)> {
    unsafe {
        let cliente: IAudioClient = d.Activate(CLSCTX_ALL, None).ok()?;
        let p = cliente.GetMixFormat().ok()?;
        if p.is_null() {
            return None;
        }
        let w = *p;
        let validos = if w.wFormatTag == WAVE_FORMAT_EXTENSIBLE as u16 && w.cbSize >= BYTES_EXTENSIBLE {
            (*(p as *const WAVEFORMATEXTENSIBLE)).Samples.wValidBitsPerSample
        } else {
            w.wBitsPerSample
        };
        CoTaskMemFree(Some(p as *const _));
        Some((w.nSamplesPerSec, validos))
    }
}

/// Uso de un extremo (salida o entrada) del mismo aparato.
struct Uso {
    nombre: String,
    entrada: bool,
    es_el_elegido: bool,
    programas: Vec<String>,
}

/// Sesiones activas en el extremo elegido y en los demás extremos del mismo
/// aparato (comparten reloj: un micrófono abierto a 48 kHz impide poner la
/// salida a 96 kHz).
fn usos_del_aparato(d: &IMMDevice) -> Vec<Uso> {
    let propio = id_de(d);
    let adaptador = propiedad(d, &PKEY_DeviceInterface_FriendlyName);
    let mut v = Vec::new();
    for (flujo, entrada) in [(eRender, false), (eCapture, true)] {
        for otro in extremos(flujo) {
            let es_el_elegido = id_de(&otro) == propio;
            let mismo = es_el_elegido || (adaptador.is_some() && propiedad(&otro, &PKEY_DeviceInterface_FriendlyName) == adaptador);
            if !mismo {
                continue;
            }
            v.push(Uso { nombre: nombre_amigable(&otro), entrada, es_el_elegido, programas: sesiones_activas(&otro) });
        }
    }
    v
}

fn lista(nombres: &[String]) -> String {
    match nombres {
        [] => String::new(),
        [a] => a.clone(),
        [resto @ .., ultimo] => format!("{} y {ultimo}", resto.join(", ")),
    }
}

/// Frase que explica quién tiene ocupado el dispositivo, para el mensaje de
/// error.
fn quien_lo_ocupa(p: &Parametros) -> String {
    let Ok(d) = dispositivo(&p.id) else { return String::new() };
    let mut texto = String::new();
    let usos = usos_del_aparato(&d);
    let mut culpables = Vec::new();
    for u in &usos {
        if u.programas.is_empty() {
            continue;
        }
        if u.es_el_elegido {
            culpables.push(lista(&u.programas));
        } else {
            let tipo = if u.entrada { "la entrada" } else { "la salida" };
            culpables.push(format!("{} (en {tipo} «{}» del mismo aparato)", lista(&u.programas), u.nombre));
        }
    }
    if culpables.is_empty() {
        texto.push_str(
            " No hay ningún otro programa con audio activo en él, así que lo retiene el driver \
             (flujo anterior sin terminar de cerrarse o cambio de frecuencia que no completa).",
        );
    } else {
        texto.push_str(&format!(
            " Ahora mismo lo usan: {}. Cierra esos programas o pausa su audio.",
            culpables.join("; ")
        ));
    }
    if let Some((hz, _)) = formato_compartido(&d) {
        if hz != p.origen.frecuencia {
            texto.push_str(&format!(
                " Windows lo tiene configurado a {hz} Hz; si solo falla con pistas de otra frecuencia, \
                 es el cambio de frecuencia lo que el driver rechaza. Para escucharlas de todos modos, \
                 pon «Frecuencia de salida» en «Fija a {} kHz»: se remuestrean en alta calidad.",
                hz as f64 / HZ_POR_KHZ
            ));
        }
    }
    texto.push_str(" Vuelve a pulsar reproducir; si se repite, pulsa «Diagnosticar la salida» y copia el informe.");
    texto
}

fn que_se_pidio(p: &Parametros, formato: Option<FormatoMuestra>) -> String {
    match formato {
        Some(f) => format!("{} Hz · {}", p.origen.frecuencia, f.nombre()),
        None => format!("{} Hz", p.origen.frecuencia),
    }
}

fn error_de_apertura(p: &Parametros, f: Fallo, a: &Apertura) -> ErrorApertura {
    match f {
        Fallo::SinDispositivo => ErrorApertura::dispositivo(
            "El dispositivo ya no está disponible. Comprueba que sigue conectado y elígelo de nuevo en la lista de salidas.",
        ),
        Fallo::SinFormato => ErrorApertura::formato(format!(
            "El DAC no acepta {} Hz en modo exclusivo con ningún formato. No se remuestrea: \
             elige la salida compartida para esta pista.",
            p.origen.frecuencia
        )),
        Fallo::Sistema { hr, paso, formato } if ocupado(hr) => {
            let modo = if p.modo == Modo::Exclusivo { " en modo exclusivo" } else { "" };
            ErrorApertura::dispositivo(format!(
                "El dispositivo está ocupado: Windows no dejó abrirlo{modo} a {} ({} intentos en {:.1} s; código {} al {paso}).{}",
                que_se_pidio(p, formato),
                a.intentos,
                a.duracion.as_secs_f64(),
                hex(hr),
                quien_lo_ocupa(p)
            ))
        }
        Fallo::Sistema { hr: AUDCLNT_E_UNSUPPORTED_FORMAT, formato, .. } => ErrorApertura::formato(format!(
            "El DAC aceptó {} al consultarlo pero lo rechazó al abrir. Elige la salida compartida para esta pista.",
            que_se_pidio(p, formato)
        )),
        Fallo::Sistema { hr, paso, formato } => ErrorApertura::dispositivo(format!(
            "{} (al {paso} a {}; código {})",
            explicar(hr),
            que_se_pidio(p, formato),
            hex(hr)
        )),
    }
}

// ---------------------------------------------------------------------------
// Salida
// ---------------------------------------------------------------------------

/// Abre la salida WASAPI `id` para `origen`.
pub fn abrir(id: &str, origen: &Origen, modo: Modo, opciones: OpcionesSalida) -> Result<SalidaPorEventos, ErrorApertura> {
    let p = Parametros { id: id.to_string(), modo, origen: origen.clone() };
    // La espera cubre el asentamiento, los reintentos y un driver lento.
    let espera = ASENTAMIENTO + PACIENCIA + MARGEN_DRIVER_LENTO;
    por_eventos::lanzar("wasapi-tr", origen, opciones, espera, move |arranque| hilo_tiempo_real(p, arranque))
}

fn hilo_tiempo_real(p: Parametros, arranque: Arranque) {
    iniciar_com();
    // Prioridad y pila fijada antes de abrir: valen para todo el hilo.
    let (_mmcss, prioridad) = plataforma::pro_audio();
    let pila_fijada = plataforma::fijar_pila(PILA_TIEMPO_REAL);

    let (resultado, apertura) = abrir_con_reintentos(&p, PACIENCIA, &|| arranque.cancelado());
    let d = match resultado {
        Ok(d) => d,
        Err(f) => return arranque.fallo(error_de_apertura(&p, f, &apertura)),
    };
    let detalle = match p.modo {
        Modo::Exclusivo => "aceptado en exclusivo, Windows no lo convierte".to_string(),
        Modo::Compartido => "entregado al mezclador de Windows, que remuestrea a su formato".to_string(),
    };
    let abierto = Abierto {
        api: "WASAPI",
        modo: p.modo,
        nombre: d.nombre.clone(),
        formato: d.formato,
        frames_bufer: d.frames_bufer,
        periodo: d.periodo,
        detalle,
    };
    // Si quien pidió abrir ya se cansó de esperar, `d` se suelta aquí y el
    // dispositivo queda libre.
    let Some(mut consumidor) = arranque.listo(abierto) else { return };
    let compartido = consumidor.compartido.clone();
    compartido.estadisticas.prioridad.store(prioridad, Ordering::Relaxed);
    if pila_fijada {
        compartido.estadisticas.memoria.fetch_or(MEMORIA_PILA_FIJADA, Ordering::Relaxed);
    }

    if let Err((e, paso)) = bucle(&p, &d, &mut consumidor) {
        // Ya fuera de la zona de tiempo real.
        let texto = format!("{} (al {paso}; código {})", explicar(e.code()), hex(e.code()));
        if se_fue(e.code()) {
            compartido.perder(texto);
        } else {
            compartido.poner_error(texto);
        }
    }
    drop(d);
}

type ErrorBucle = (windows::core::Error, &'static str);

/// Copia del búfer circular al búfer del dispositivo (o, en `pausa`, solo
/// silencio). Devuelve los frames de silencio que hubo que añadir.
#[inline]
unsafe fn llenar(
    d: &Dispositivo,
    consumidor: &mut Consumidor,
    frames: u32,
    bytes_frame: usize,
    pausa: bool,
) -> Result<u32, ErrorBucle> {
    if frames == 0 {
        return Ok(0);
    }
    let ptr = d.render.GetBuffer(frames).map_err(|e| (e, "pedir el búfer"))?;
    let destino = std::slice::from_raw_parts_mut(ptr, frames as usize * bytes_frame);
    let entrega = if pausa { consumidor.silencio(destino) } else { consumidor.llenar(destino) };
    d.render.ReleaseBuffer(frames, 0).map_err(|e| (e, "entregar el búfer"))?;
    Ok(frames - entrega.reales as u32)
}

/// Bucle de tiempo real: sin asignaciones de memoria ni bloqueos.
fn bucle(p: &Parametros, d: &Dispositivo, consumidor: &mut Consumidor) -> Result<(), ErrorBucle> {
    let compartido = consumidor.compartido.clone();
    let estadisticas = &compartido.estadisticas;
    let frecuencia = p.origen.frecuencia as u64;
    let bytes_frame = d.formato.bytes() * p.origen.canales as usize;
    let frecuencia_reloj = unsafe { d.reloj.GetFrequency().unwrap_or(frecuencia) }.max(1);
    let mut latido = Latido::new(d.periodo, estadisticas);
    let mut corriendo = false;
    // El búfer del dispositivo ya tiene datos (tras un `Stop` sin `Reset`
    // los conserva y `Start` continúa donde se quedó).
    let mut cargado = false;
    // Frames de silencio entregados desde el último vaciado: el reloj del
    // dispositivo los cuenta, pero no son audio de la pista.
    let mut relleno = 0u64;
    // Frames entregados al dispositivo desde el último `Reset` (lo que su
    // reloj puede llegar a contar).
    let mut entregados = 0u64;
    // DoP: el flujo nunca se para por una pausa; se le da silencio DSD
    // marcado para que el DAC no salga de DSD (relé y cambio de modo en cada
    // toque, como haría un flujo que se detiene o recibe ceros). En PCM se
    // para en pausa, pero solo cuando el cable ya calló (ver
    // `puente::Continuidad`): un `Stop` con señal es un corte en seco.
    let mantener_flujo = consumidor.es_dop();
    // Esperas seguidas de 200 ms sin aviso del driver.
    let mut silencios = 0u32;
    let libres = |d: &Dispositivo| -> Result<u32, ErrorBucle> {
        match p.modo {
            Modo::Exclusivo => Ok(d.frames_bufer),
            Modo::Compartido => {
                let ocupados = unsafe { d.cliente.GetCurrentPadding() }.map_err(|e| (e, "consultar el búfer"))?;
                Ok(d.frames_bufer.saturating_sub(ocupados))
            }
        }
    };

    let _zona = Zona::entrar();
    unsafe {
        loop {
            if compartido.detener.load(Ordering::Acquire) {
                return Ok(());
            }
            if compartido.vaciar.load(Ordering::Acquire) {
                if corriendo {
                    // En marcha no se para ni se vacía el dispositivo (sería
                    // cortar la señal en seco): suena lo que guarda, sigue el
                    // fundido de salida que prepara `descartar` y después lo
                    // nuevo. Sin `Reset` el reloj sigue: todo lo ya entregado
                    // no es de lo que viene.
                    relleno = entregados;
                } else {
                    // Parado: el dispositivo solo guarda silencio.
                    d.cliente.Reset().map_err(|e| (e, "vaciar el flujo"))?;
                    cargado = false;
                    relleno = 0;
                    entregados = 0;
                }
                consumidor.descartar();
                compartido.reproducidos.store(0, Ordering::Release);
                compartido.vaciar.store(false, Ordering::Release);
                latido.pausa();
            }
            let pausado = compartido.pausado.load(Ordering::Acquire);
            if pausado && corriendo && !mantener_flujo && consumidor.callado() {
                d.cliente.Stop().map_err(|e| (e, "pausar el flujo"))?;
                corriendo = false;
                latido.pausa();
            }
            if !pausado && !corriendo {
                if !cargado {
                    // Precargar el búfer antes de arrancar.
                    let n = libres(d)?;
                    relleno += llenar(d, consumidor, n, bytes_frame, false)? as u64;
                    entregados += n as u64;
                    cargado = true;
                }
                d.cliente.Start().map_err(|e| (e, "arrancar el flujo"))?;
                corriendo = true;
                latido.pausa();
                silencios = 0;
            }
            if !corriendo {
                std::thread::sleep(ESPERA_PARADO);
                continue;
            }
            if WaitForSingleObject(d.evento.0, ESPERA_EVENTO_MS) != WAIT_OBJECT_0 {
                latido.pausa();
                // Con el flujo en marcha el driver avisa en cada periodo. Si
                // calla durante 2 s, el dispositivo se fue (desconectado o
                // colgado): avisar al motor en vez de dejarlo esperando.
                silencios += 1;
                if silencios >= SILENCIOS_MAX {
                    return Err((AUDCLNT_E_DEVICE_INVALIDATED.into(), "esperar al dispositivo, que dejó de pedir datos"));
                }
                continue;
            }
            silencios = 0;
            latido.marcar(estadisticas);
            let n = libres(d)?;
            relleno += llenar(d, consumidor, n, bytes_frame, pausado)? as u64;
            entregados += n as u64;
            let mut pos = 0u64;
            d.reloj.GetPosition(&mut pos, None).map_err(|e| (e, "leer la posición"))?;
            let sonados = (pos as u128 * frecuencia as u128 / frecuencia_reloj as u128) as u64;
            compartido.reproducidos.store(sonados.saturating_sub(relleno), Ordering::Release);
        }
    }
}

// ---------------------------------------------------------------------------
// Diagnóstico
// ---------------------------------------------------------------------------

/// Reproduce `ms` milisegundos de silencio digital por un flujo abierto.
fn silencio(d: &Dispositivo, bytes_frame: usize, exclusivo: bool, ms: u64) -> Result<u32, ErrorBucle> {
    unsafe {
        let escribir = |frames: u32| -> Result<(), ErrorBucle> {
            if frames == 0 {
                return Ok(());
            }
            let ptr = d.render.GetBuffer(frames).map_err(|e| (e, "pedir el búfer"))?;
            std::slice::from_raw_parts_mut(ptr, frames as usize * bytes_frame).fill(0);
            d.render.ReleaseBuffer(frames, 0).map_err(|e| (e, "entregar el búfer"))
        };
        let libres = || -> Result<u32, ErrorBucle> {
            if exclusivo {
                Ok(d.frames_bufer)
            } else {
                Ok(d.frames_bufer.saturating_sub(d.cliente.GetCurrentPadding().map_err(|e| (e, "consultar el búfer"))?))
            }
        };
        escribir(libres()?)?;
        d.cliente.Start().map_err(|e| (e, "arrancar el flujo"))?;
        let inicio = Instant::now();
        let mut eventos = 0;
        while inicio.elapsed() < Duration::from_millis(ms) {
            if WaitForSingleObject(d.evento.0, ESPERA_EVENTO_LARGA_MS) != WAIT_OBJECT_0 {
                break;
            }
            eventos += 1;
            escribir(libres()?)?;
        }
        d.cliente.Stop().map_err(|e| (e, "detener el flujo"))?;
        Ok(eventos)
    }
}

/// Graba de la entrada `id` en modo exclusivo, al formato de `origen`, hasta
/// que `detener` se pone a `true`. Avisa por `listo` cuando ya está grabando
/// (con el nombre de la entrada y el formato). Para la comprobación por
/// loopback digital (`audio/loopback.rs`).
pub fn capturar(
    id: &str,
    origen: &Origen,
    detener: &std::sync::atomic::AtomicBool,
    listo: std::sync::mpsc::Sender<Result<(String, FormatoMuestra), String>>,
) -> Result<(FormatoMuestra, Vec<u8>), String> {
    iniciar_com();
    let p = Parametros { id: id.to_string(), modo: Modo::Exclusivo, origen: origen.clone() };
    let abrir = || -> Result<(IAudioClient, IAudioCaptureClient, Evento, FormatoMuestra, String), String> {
        unsafe {
            let d = extremos(eCapture)
                .into_iter()
                .find(|d| id_de(d).as_deref() == Some(id))
                .ok_or("No se encontró la entrada de grabación")?;
            let nombre = nombre_amigable(&d);
            let cliente: IAudioClient = d.Activate(CLSCTX_ALL, None).map_err(error)?;
            let formato = negociar(&cliente, origen).map_err(|f| match f {
                Fallo::Sistema { hr, .. } => explicar(hr),
                _ => format!(
                    "La entrada «{nombre}» no acepta {} Hz en modo exclusivo: tiene que grabar a la misma frecuencia que la pista",
                    origen.frecuencia
                ),
            })?;
            let w = formato_wave(formato, origen.frecuencia, origen.canales);
            let (cliente, _, _) = inicializar(&d, cliente, &p, &w).map_err(error)?;
            let evento = Evento(CreateEventW(None, false, false, None).map_err(error)?);
            cliente.SetEventHandle(evento.0).map_err(error)?;
            let captura: IAudioCaptureClient = cliente.GetService().map_err(error)?;
            cliente.Start().map_err(error)?;
            Ok((cliente, captura, evento, formato, nombre))
        }
    };
    let (cliente, captura, evento, formato) = match abrir() {
        Ok((c, k, e, f, nombre)) => {
            let _ = listo.send(Ok((nombre, f)));
            (c, k, e, f)
        }
        Err(e) => {
            let _ = listo.send(Err(e.clone()));
            return Err(e);
        }
    };
    let bytes_frame = formato.bytes() * origen.canales as usize;
    let mut datos: Vec<u8> = Vec::with_capacity(origen.frecuencia as usize * bytes_frame * SEGUNDOS_RESERVA_CAPTURA);
    let mut r = Ok(());
    unsafe {
        while !detener.load(Ordering::Acquire) {
            if WaitForSingleObject(evento.0, ESPERA_EVENTO_LARGA_MS) != WAIT_OBJECT_0 {
                continue;
            }
            // En exclusivo llega un paquete por evento.
            let mut puntero = std::ptr::null_mut::<u8>();
            let (mut frames, mut marcas) = (0u32, 0u32);
            if let Err(e) = captura.GetBuffer(&mut puntero, &mut frames, &mut marcas, None, None) {
                r = Err(error(e));
                break;
            }
            if frames == 0 {
                continue;
            }
            let n = frames as usize * bytes_frame;
            if marcas & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || puntero.is_null() {
                datos.resize(datos.len() + n, 0);
            } else {
                datos.extend_from_slice(std::slice::from_raw_parts(puntero, n));
            }
            if let Err(e) = captura.ReleaseBuffer(frames) {
                r = Err(error(e));
                break;
            }
        }
        let _ = cliente.Stop();
    }
    r.map(|()| (formato, datos))
}

/// Prueba el dispositivo `id` ("predeterminado" o un id de `listar`) en modo
/// exclusivo, frecuencia por frecuencia, con **silencio digital**, y escribe
/// un informe línea a línea. Sirve para saber por qué falla una apertura:
/// qué paso devuelve el error, si se arregla esperando y quién usa el aparato.
pub fn diagnostico(id: &str, linea: &mut dyn FnMut(String)) {
    iniciar_com();
    let d = match dispositivo(id) {
        Ok(d) => d,
        Err(e) => return linea(format!("No se pudo abrir el dispositivo: {e}")),
    };
    linea(format!("Dispositivo: {}", nombre_amigable(&d)));
    linea(format!("  id: {}", id_de(&d).unwrap_or_default()));
    if let Some(a) = propiedad(&d, &PKEY_DeviceInterface_FriendlyName) {
        linea(format!("  aparato/driver: {a}"));
    }
    match formato_compartido(&d) {
        Some((hz, bits)) => linea(format!("  formato compartido de Windows: {hz} Hz, {bits} bits")),
        None => linea("  formato compartido de Windows: no se pudo leer".into()),
    }
    linea("Extremos del mismo aparato y programas con audio activo:".into());
    for u in usos_del_aparato(&d) {
        linea(format!(
            "  {} «{}»{}: {}",
            if u.entrada { "entrada" } else { "salida " },
            u.nombre,
            if u.es_el_elegido { " (el elegido)" } else { "" },
            if u.programas.is_empty() { "nadie".into() } else { lista(&u.programas) }
        ));
    }

    // 1. Qué dice aceptar el driver.
    let formatos = [
        FormatoMuestra::S16,
        FormatoMuestra::S24Empaquetado,
        FormatoMuestra::S32 { validos: BITS_S24 },
        FormatoMuestra::S32 { validos: BITS_S32 },
    ];
    linea("Formatos que el driver dice aceptar en exclusivo (IsFormatSupported, estéreo):".into());
    let mut aceptadas = Vec::new();
    unsafe {
        match d.Activate::<IAudioClient>(CLSCTX_ALL, None) {
            Ok(cliente) => {
                for hz in super::FRECUENCIAS_DIAGNOSTICO {
                    let mut fila = format!("  {hz:>6} Hz:");
                    let mut alguna = false;
                    for f in formatos {
                        let w = formato_wave(f, hz, CANALES_DIAGNOSTICO);
                        let hr = cliente.IsFormatSupported(
                            AUDCLNT_SHAREMODE_EXCLUSIVE,
                            &w as *const _ as *const WAVEFORMATEX,
                            None,
                        );
                        if hr == S_OK {
                            alguna = true;
                            fila.push_str(&format!(" {}=sí", f.nombre()));
                        } else if hr != AUDCLNT_E_UNSUPPORTED_FORMAT {
                            fila.push_str(&format!(" {}={}", f.nombre(), hex(hr)));
                        }
                    }
                    if alguna {
                        aceptadas.push(hz);
                    } else {
                        fila.push_str(" ninguno");
                    }
                    linea(fila);
                }
            }
            Err(e) => linea(format!("  No se pudo activar el cliente: {}", explicar(e.code()))),
        }
    }

    // 2. Apertura real, primero con pausas largas y después cambiando rápido.
    let probar = |hz: u32, bits: u32, pausa_previa: Duration, linea: &mut dyn FnMut(String)| {
        std::thread::sleep(pausa_previa);
        let origen = Origen {
            frecuencia: hz,
            canales: CANALES_DIAGNOSTICO,
            tipo: crate::audio::formato::TipoFuente::Entera { bits },
            codec: "PCM".into(),
            ..Default::default()
        };
        let p = Parametros { id: id.to_string(), modo: Modo::Exclusivo, origen };
        // Primer intento sin reintentos, para ver el error tal cual.
        let inicio = Instant::now();
        let primero = intentar(&p);
        let ms_primero = inicio.elapsed().as_millis();
        let (resultado, texto) = match primero {
            Ok(d) => (Ok(d), format!("abre a la primera ({ms_primero} ms)")),
            Err(f) if f.transitorio() => {
                let Fallo::Sistema { hr, paso, .. } = f else { unreachable!() };
                let (r, a) = abrir_con_reintentos(&p, PACIENCIA_DIAGNOSTICO, &|| false);
                let texto = match &r {
                    Ok(_) => format!(
                        "OCUPADO a la primera ({} al {paso}), abre tras {} reintentos y {} ms",
                        hex(hr),
                        a.intentos,
                        inicio.elapsed().as_millis()
                    ),
                    Err(_) => format!(
                        "OCUPADO ({} al {paso}) y sigue ocupado tras {} reintentos en {:.1} s",
                        hex(hr),
                        a.intentos,
                        inicio.elapsed().as_secs_f64()
                    ),
                };
                (r, texto)
            }
            Err(f) => (Err(f), String::new()),
        };
        match resultado {
            Ok(d) => {
                let bytes_frame = d.formato.bytes() * CANALES_DIAGNOSTICO as usize;
                let sonido = match silencio(&d, bytes_frame, true, SILENCIO_DIAGNOSTICO_MS) {
                    Ok(eventos) => format!("{eventos} periodos de silencio entregados"),
                    Err((e, paso)) => format!("FALLA al {paso}: {} ({})", explicar(e.code()), hex(e.code())),
                };
                linea(format!(
                    "  {hz:>6} Hz / {bits} bits: {texto} · {} · búfer {} frames ({:.1} ms) · {sonido}",
                    d.formato.nombre(),
                    d.frames_bufer,
                    d.periodo.as_secs_f64() * MS_POR_SEGUNDO
                ));
                true
            }
            Err(Fallo::SinFormato) => {
                linea(format!("  {hz:>6} Hz / {bits} bits: el driver no acepta esta frecuencia"));
                false
            }
            Err(Fallo::SinDispositivo) => {
                linea(format!("  {hz:>6} Hz / {bits} bits: el dispositivo desapareció"));
                false
            }
            Err(Fallo::Sistema { hr, paso, formato }) => {
                let detalle = if texto.is_empty() {
                    format!("FALLA al {paso}{}: {} ({})", formato.map(|f| format!(" con {}", f.nombre())).unwrap_or_default(), explicar(hr), hex(hr))
                } else {
                    texto
                };
                linea(format!("  {hz:>6} Hz / {bits} bits: {detalle}"));
                false
            }
        }
    };

    linea("Apertura en exclusivo con 1 s de pausa entre pruebas:".into());
    let mut funcionan = Vec::new();
    for &hz in &aceptadas {
        for bits in BITS_PRUEBA {
            if probar(hz, bits, PAUSA_ENTRE_PRUEBAS, linea) && !funcionan.contains(&hz) {
                funcionan.push(hz);
            }
        }
    }
    if funcionan.len() >= 2 {
        linea("Cambios rápidos de frecuencia, sin pausa (como al pasar de una pista a otra):".into());
        let (a, b) = (funcionan[0], *funcionan.iter().find(|&&h| h % FAMILIA_48K == 0).unwrap_or(&funcionan[1]));
        let ultima = *funcionan.last().unwrap();
        for hz in [a, b, a, ultima, a, b] {
            probar(hz, BITS_CAMBIO_RAPIDO, Duration::ZERO, linea);
        }
    }
    linea("Programas con audio activo al terminar:".into());
    for u in usos_del_aparato(&d) {
        if !u.programas.is_empty() {
            linea(format!("  «{}»: {}", u.nombre, lista(&u.programas)));
        }
    }
    linea("Fin del diagnóstico.".into());
}
