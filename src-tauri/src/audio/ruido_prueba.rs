//! Ruido reproducible para pruebas de audio. Cada prueba mantiene su propia semilla.

// Parámetros del generador congruencial de 64 bits empleado por los bancos.
const MULTIPLICADOR: u64 = 6_364_136_223_846_793_005;
const INCREMENTO: u64 = 1_442_695_040_888_963_407;
const DESCARTAR: u32 = u64::BITS - f64::MANTISSA_DIGITS;
const ESCALA: f64 = (1u64 << f64::MANTISSA_DIGITS) as f64;

/// Devuelve una muestra en [-0.5, 0.5) usando los bits altos.
pub fn muestra(semilla: &mut u64) -> f64 {
    *semilla = semilla.wrapping_mul(MULTIPLICADOR).wrapping_add(INCREMENTO);
    (*semilla >> DESCARTAR) as f64 / ESCALA - 0.5
}
