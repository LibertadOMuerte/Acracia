//! Motor de audio: decodificación, salida exclusiva y ruta de señal.

/// Decibelios: 20·log10 de una amplitud y 10·log10 de una potencia.
pub const DB_AMPLITUD: f64 = 20.0;
pub const DB_POTENCIA: f64 = 10.0;
/// Hercios en un kilohercio y en un megahercio.
pub const HZ_POR_KHZ: f64 = 1000.0;
pub const HZ_POR_MHZ: f64 = 1_000_000.0;
/// Banda audible.
pub const AUDIBLE_DESDE_HZ: f64 = 20.0;
pub const AUDIBLE_HASTA_HZ: f64 = 20_000.0;

pub mod album;
pub mod ape;
mod cache_disenos;
pub mod cadena;
pub mod carga;
pub mod autenticidad;
pub mod decodificador;
pub mod dispositivos;
pub mod dither;
pub mod dsd;
pub mod dst;
pub mod modulador;
pub mod sacd;
pub mod exportacion;
pub mod loopback;
pub mod objetivos;
pub mod opus;
pub mod formato;
pub mod grafica;
pub mod medidor;
pub mod espectro;
pub mod motor;
pub mod peq;
pub mod pico;
pub mod perfiles;
pub mod remuestreo;
#[cfg(test)]
mod ruido_prueba;
pub mod replaygain;
pub mod retardo_mp4;
pub mod salida;
pub mod senal;
pub mod sonoridad;
pub mod tiempo_real;
pub mod verificacion;
pub mod volumen;
pub mod wav;

#[cfg(target_os = "linux")]
pub mod reserva;

/// `pasos + 1` frecuencias de 20 Hz a `hasta`, repartidas en escala
/// logarítmica.
pub fn rejilla_audible(hasta: f64, pasos: usize) -> Vec<f64> {
    (0..=pasos).map(|i| AUDIBLE_DESDE_HZ * (hasta / AUDIBLE_DESDE_HZ).powf(i as f64 / pasos as f64)).collect()
}
