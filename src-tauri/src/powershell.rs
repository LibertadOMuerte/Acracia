//! PowerShell sin ventana (solo Windows). Lo usa Equalizer APO
//! (`sistema/apo.rs`).

use std::os::windows::process::CommandExt;
use std::process::{Command, Output};

/// `CREATE_NO_WINDOW`: el proceso no abre una consola.
const SIN_VENTANA: u32 = 0x0800_0000;

/// Texto entre comillas simples de PowerShell.
pub fn comillas(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// El script en UTF-16 y base64, como lo pide `-EncodedCommand`.
pub fn codificar(script: &str) -> String {
    use base64::Engine as _;
    let utf16: Vec<u8> = script.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
    base64::engine::general_purpose::STANDARD.encode(utf16)
}

/// La orden que ejecuta `script` sin ventana, para ajustarla antes de
/// lanzarla con `ejecutar_orden`.
pub fn orden(script: &str) -> Command {
    let mut c = Command::new("powershell.exe");
    c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &codificar(script)])
        .creation_flags(SIN_VENTANA);
    c
}

pub fn ejecutar_orden(mut c: Command) -> Result<Output, String> {
    c.output().map_err(|e| format!("No se pudo ejecutar PowerShell: {e}"))
}

/// Ejecuta `script` y espera a que acabe.
pub fn ejecutar(script: &str) -> Result<Output, String> {
    ejecutar_orden(orden(script))
}
