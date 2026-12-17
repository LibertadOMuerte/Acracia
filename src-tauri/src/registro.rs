//! Lectura del registro de Windows (solo Windows). La usan el inicio con
//! Windows (`arranque.rs`) y la detección de Equalizer APO (`sistema/apo.rs`).

use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::WIN32_ERROR;
use windows::Win32::System::Registry::{RegGetValueW, HKEY, REG_ROUTINE_FLAGS};

/// Bytes de más al leer (por si falta el terminador).
const HOLGURA: usize = 4;

/// Texto en UTF-16 terminado en 0, como lo piden las funciones de Windows.
pub fn ancho(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Bytes UTF-16 (little endian) de un valor de texto, a texto.
pub fn texto_utf16(b: &[u8]) -> String {
    let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&u)
}

/// Los bytes del valor `valor` de `raiz\clave`. El error es el código de
/// Windows (`ERROR_FILE_NOT_FOUND` si no existe).
pub fn leer(raiz: HKEY, clave: &str, valor: &str, tipos: REG_ROUTINE_FLAGS) -> Result<Vec<u8>, WIN32_ERROR> {
    let k = ancho(clave);
    let v = ancho(valor);
    // SAFETY: clave y valor terminados en 0 (`ancho`) que viven durante las
    // dos llamadas; el búfer tiene el tamaño que se le dice a Windows.
    unsafe {
        let mut tam: u32 = 0;
        let r = RegGetValueW(raiz, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), tipos, None, None, Some(&mut tam));
        if r.is_err() {
            return Err(r);
        }
        let mut buf = vec![0u8; tam as usize + HOLGURA];
        let mut tam = buf.len() as u32;
        let r = RegGetValueW(raiz, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), tipos, None, Some(buf.as_mut_ptr() as *mut c_void), Some(&mut tam));
        if r.is_err() {
            return Err(r);
        }
        buf.truncate(tam as usize);
        Ok(buf)
    }
}
