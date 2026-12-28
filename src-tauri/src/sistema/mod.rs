//! Modo SISTEMA (§6): la misma EQ del reproductor para todo Windows con
//! Equalizer APO, y el interruptor EXCLUSIVO / SISTEMA.
//!
//! - `apo.rs`: dónde está APO y en qué salidas (registro de Windows).
//! - `fir.rs`: la EQ como respuesta al impulso exacta por frecuencia.
//! - `archivos.rs`: `config.txt` (bloque con `Include`), `sistema.txt` y los WAV.
//! - `interfaz.rs`: el interruptor, la escritura en segundo plano y los
//!   comandos de Tauri.
//!
//! Aparte, `papelera.rs`: la Papelera de reciclaje, y `explorador.rs`: ver un
//! archivo en su carpeta.

pub mod apo;
pub mod archivos;
pub mod explorador;
pub mod fir;
pub mod interfaz;
pub mod papelera;
