//! Sonoridad integrada según ITU-R BS.1770-4 / EBU R128 (LUFS), para la
//! comparación A/B del PEQ con el volumen igualado (§5.3).
//!
//! - **Ponderación K**: *shelf* de agudos (+4 dB por encima de ~1.7 kHz,
//!   la cabeza) y pasa-altos de ~38 Hz (curva RLB), con los coeficientes
//!   recalculados para cada frecuencia de muestreo (los de la norma son
//!   para 48 kHz).
//! - **Bloques** de 400 ms con 75 % de solape, puerta absoluta de −70 LUFS
//!   y relativa de −10 LU: los silencios y los pasajes muy bajos no cuentan.
//! - Se acumula la energía por tramos de 100 ms en posiciones absolutas de
//!   la pista, así que el análisis por trozos en paralelo (`pico.rs`) suma
//!   sus resultados y da lo mismo que de una pasada.

use std::f64::consts::PI;

/// Pesos de los canales (BS.1770): los frontales 1, los envolventes 1.41 y
/// el LFE no cuenta. Solo se conoce el orden en 5.1 / 7.1.
fn pesos(canales: usize) -> Vec<f64> {
    match canales {
        6 => vec![1.0, 1.0, 1.0, 0.0, 1.41, 1.41],
        8 => vec![1.0, 1.0, 1.0, 0.0, 1.41, 1.41, 1.41, 1.41],
        n => vec![1.0; n.max(1)],
    }
}

/// Biquad en forma directa II transpuesta, `f64`.
#[derive(Clone, Copy, Debug)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
}

impl Biquad {
    /// Magnitud al cuadrado en `f` Hz.
    fn magnitud2(&self, f: f64, fs: f64) -> f64 {
        let w = 2.0 * PI * f / fs;
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let nr = self.b[0] + self.b[1] * c1 + self.b[2] * c2;
        let ni = -(self.b[1] * s1 + self.b[2] * s2);
        let dr = 1.0 + self.a[0] * c1 + self.a[1] * c2;
        let di = -(self.a[0] * s1 + self.a[1] * s2);
        (nr * nr + ni * ni) / (dr * dr + di * di)
    }
}

/// Las dos etapas de la ponderación K a `fs`. Los parámetros analógicos son
/// los que reproducen exactamente los coeficientes de la norma a 48 kHz
/// (los mismos que usa libebur128).
fn etapas_k(fs: f64) -> [Biquad; 2] {
    // Etapa 1: shelf de agudos.
    let f0 = 1681.974450955533;
    let g = 3.999843853973347;
    let q = 0.7071752369554196;
    let k = (PI * f0 / fs).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let shelf = Biquad {
        b: [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0],
        a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
    };
    // Etapa 2: pasa-altos (RLB).
    let f0 = 38.13547087602444;
    let q = 0.5003270373238773;
    let k = (PI * f0 / fs).tan();
    let a0 = 1.0 + k / q + k * k;
    let pasa_altos = Biquad { b: [1.0, -2.0, 1.0], a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0] };
    [shelf, pasa_altos]
}

/// Ponderación K al cuadrado (potencia) en `f` Hz, a la frecuencia `fs`.
pub fn ponderacion_k2(f: f64, fs: f64) -> f64 {
    etapas_k(fs).iter().map(|b| b.magnitud2(f, fs)).product()
}

/// Energía ponderada por tramos de 100 ms, en posiciones absolutas de la
/// pista. Se puede sumar con la de otro trozo de la misma pista.
#[derive(Clone, Debug, Default)]
pub struct Energias {
    /// Frames por tramo (100 ms).
    tramo: usize,
    /// Índice del primer tramo de `sumas`.
    primero: i64,
    /// Suma de muestras² ponderadas de cada tramo.
    sumas: Vec<f64>,
    /// Frame (absoluto) siguiente al último medido: el tramo que lo
    /// contiene no está completo y no cuenta.
    fin: i64,
}

impl Energias {
    /// Añade la energía de otro trozo de la misma pista (misma frecuencia).
    pub fn sumar(&mut self, otra: &Energias) {
        if otra.sumas.is_empty() {
            self.fin = self.fin.max(otra.fin);
            return;
        }
        if self.sumas.is_empty() {
            let fin = self.fin.max(otra.fin);
            *self = otra.clone();
            self.fin = fin;
            return;
        }
        let primero = self.primero.min(otra.primero);
        let ultimo = (self.primero + self.sumas.len() as i64).max(otra.primero + otra.sumas.len() as i64);
        let mut sumas = vec![0.0; (ultimo - primero) as usize];
        for e in [&*self, otra] {
            let desde = (e.primero - primero) as usize;
            for (s, v) in sumas[desde..].iter_mut().zip(&e.sumas) {
                *s += v;
            }
        }
        self.primero = primero;
        self.sumas = sumas;
        self.fin = self.fin.max(otra.fin);
    }

    /// Sonoridad integrada en LUFS (con las dos puertas). `None` si no hay
    /// ningún bloque por encima de −70 LUFS (silencio) o nada medido.
    pub fn integrada(&self) -> Option<f64> {
        if self.tramo == 0 || self.sumas.is_empty() {
            return None;
        }
        // Solo los tramos completos.
        let completos = ((self.fin.div_euclid(self.tramo as i64) - self.primero).max(0) as usize).min(self.sumas.len());
        let s = &self.sumas[..completos];
        let n = self.tramo as f64;
        let mut bloques: Vec<f64> = s.windows(4).map(|w| (w[0] + w[1] + w[2] + w[3]) / (4.0 * n)).collect();
        if bloques.is_empty() && !s.is_empty() {
            // Menos de 400 ms: un solo bloque con lo que haya.
            bloques.push(s.iter().sum::<f64>() / (s.len() as f64 * n));
        }
        let lufs = |z: f64| -0.691 + 10.0 * z.log10();
        let umbral_absoluto = 10f64.powf((-70.0 + 0.691) / 10.0);
        let media = |umbral: f64| {
            let (suma, cuenta) = bloques.iter().filter(|&&z| z > umbral).fold((0.0, 0usize), |(s, c), &z| (s + z, c + 1));
            (cuenta > 0).then(|| suma / cuenta as f64)
        };
        let relativa = media(umbral_absoluto)? * 0.1; // −10 LU
        media(relativa.max(umbral_absoluto)).map(lufs)
    }
}

/// Medidor de sonoridad para señal intercalada.
pub struct MedidorSonoridad {
    canales: usize,
    pesos: Vec<f64>,
    etapas: [Biquad; 2],
    /// Estado (dos valores por etapa) de cada canal.
    estados: Vec<[[f64; 2]; 2]>,
    /// Frame absoluto de la próxima muestra.
    pos: i64,
    energias: Energias,
}

impl MedidorSonoridad {
    /// `pos`: frame absoluto de la primera muestra que se le va a pasar.
    pub fn new(frecuencia: u32, canales: u16, pos: i64) -> Self {
        let fs = frecuencia.max(1) as f64;
        let canales = canales.max(1) as usize;
        let tramo = ((fs / 10.0).round() as usize).max(1);
        MedidorSonoridad {
            canales,
            pesos: pesos(canales),
            etapas: etapas_k(fs),
            estados: vec![[[0.0; 2]; 2]; canales],
            pos,
            energias: Energias { tramo, primero: 0, sumas: Vec::new(), fin: pos },
        }
    }

    /// Filtra `muestras`; con `contar` además acumula su energía (sin él
    /// solo calienta los filtros, como el precalentamiento de un trozo).
    pub fn medir(&mut self, muestras: &[f64], contar: bool) {
        let tramo = self.energias.tramo as i64;
        for frame in muestras.chunks_exact(self.canales) {
            let mut e = 0.0;
            for ((x, estado), peso) in frame.iter().zip(&mut self.estados).zip(&self.pesos) {
                let mut y = *x;
                for (b, s) in self.etapas.iter().zip(estado.iter_mut()) {
                    let salida = b.b[0] * y + s[0];
                    s[0] = b.b[1] * y - b.a[0] * salida + s[1];
                    s[1] = b.b[2] * y - b.a[1] * salida;
                    y = salida;
                }
                e += peso * y * y;
            }
            if contar {
                let i = self.pos.div_euclid(tramo);
                let en = &mut self.energias;
                if en.sumas.is_empty() {
                    en.primero = i;
                }
                let k = (i - en.primero) as usize;
                if k >= en.sumas.len() {
                    en.sumas.resize(k + 1, 0.0);
                }
                en.sumas[k] += e;
                en.fin = self.pos + 1;
            }
            self.pos += 1;
        }
    }

    pub fn energias(&self) -> &Energias {
        &self.energias
    }

    pub fn into_energias(self) -> Energias {
        self.energias
    }
}

/// Cuánto cambia la sonoridad una curva (`respuesta_db` en `frecuencias`
/// logarítmicas), en dB, con ruido rosa como música típica y la
/// ponderación K. Es la estimación mientras no se ha medido la pista.
pub fn diferencia_estimada(fs: f64, frecuencias: &[f64], respuesta_db: &[f64]) -> f64 {
    // Rejilla logarítmica: el ruido rosa tiene la misma energía en cada
    // punto, así que solo pesa la ponderación K.
    let (mut con, mut sin) = (0.0, 0.0);
    for (&f, &r) in frecuencias.iter().zip(respuesta_db) {
        let k = ponderacion_k2(f, fs);
        sin += k;
        con += k * 10f64.powf(r / 10.0);
    }
    if sin > 0.0 && con > 0.0 { 10.0 * (con / sin).log10() } else { 0.0 }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn seno(fs: f64, f: f64, amplitud: f64, segundos: f64, canales: usize) -> Vec<f64> {
        (0..(fs * segundos) as usize)
            .flat_map(|i| std::iter::repeat((2.0 * PI * f * i as f64 / fs).sin() * amplitud).take(canales))
            .collect()
    }

    /// EBU Tech 3341, prueba 1: un seno de 1 kHz con pico a −23 dBFS en los
    /// dos canales mide −23 LUFS (±0.1). En mono con pico 1: −3.01 LUFS.
    #[test]
    fn calibracion_1khz() {
        for fs in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            let mut m = MedidorSonoridad::new(fs as u32, 1, 0);
            m.medir(&seno(fs, 1000.0, 1.0, 5.0, 1), true);
            let l = m.energias().integrada().unwrap();
            assert!((l - -3.01).abs() < 0.1, "{fs}: {l}");
            let mut m = MedidorSonoridad::new(fs as u32, 2, 0);
            m.medir(&seno(fs, 1000.0, 10f64.powf(-23.0 / 20.0), 20.0, 2), true);
            let l = m.energias().integrada().unwrap();
            assert!((l - -23.0).abs() < 0.1, "{fs}: estéreo {l}");
        }
    }

    /// Los coeficientes recalculados a 48 kHz son los de la norma.
    #[test]
    fn coeficientes_de_la_norma() {
        let [s, h] = etapas_k(48_000.0);
        let esperado_s = ([1.53512485958697, -2.69169618940638, 1.19839281085285], [-1.69065929318241, 0.73248077421585]);
        let esperado_h = ([1.0, -2.0, 1.0], [-1.99004745483398, 0.99007225036621]);
        for (a, b) in s.b.iter().zip(esperado_s.0).chain(s.a.iter().zip(esperado_s.1)) {
            assert!((a - b).abs() < 1e-9, "{a} {b}");
        }
        for (a, b) in h.b.iter().zip(esperado_h.0).chain(h.a.iter().zip(esperado_h.1)) {
            assert!((a - b).abs() < 1e-9, "{a} {b}");
        }
    }

    /// La puerta relativa ignora los pasajes 20 dB más bajos y la absoluta
    /// el silencio.
    #[test]
    fn puertas() {
        let fs = 48_000.0;
        let mut x = seno(fs, 1000.0, 0.5, 10.0, 2);
        x.extend(vec![0.0; 2 * 48_000 * 10]);
        x.extend(seno(fs, 1000.0, 0.05, 10.0, 2));
        let mut m = MedidorSonoridad::new(48_000, 2, 0);
        m.medir(&x, true);
        let mut solo = MedidorSonoridad::new(48_000, 2, 0);
        solo.medir(&seno(fs, 1000.0, 0.5, 10.0, 2), true);
        let (a, b) = (m.energias().integrada().unwrap(), solo.energias().integrada().unwrap());
        // Solo cuentan de más los bloques que pisan los cambios.
        assert!((a - b).abs() < 0.1, "{a} {b}");
        let mut silencio = MedidorSonoridad::new(48_000, 2, 0);
        silencio.medir(&vec![0.0; 96_000], true);
        assert_eq!(silencio.energias().integrada(), None);
    }

    /// Medir por trozos (con precalentamiento) y sumar da lo mismo que de una
    /// pasada.
    #[test]
    fn por_trozos_igual_que_de_corrido() {
        let fs = 44_100;
        let mut semilla = 3u64;
        let x: Vec<f64> = (0..fs * 2 * 7)
            .map(|i| {
                semilla = semilla.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let r = (semilla >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
                r * (1.0 + (i as f64 / 30_000.0).sin())
            })
            .collect();
        let mut entero = MedidorSonoridad::new(fs as u32, 2, 0);
        entero.medir(&x, true);
        let mut total = Energias::default();
        let frames = x.len() / 2;
        let cortes = [0, 70_001, 150_000, frames];
        for w in cortes.windows(2) {
            let calentar = w[0].saturating_sub(20_000);
            let mut m = MedidorSonoridad::new(fs as u32, 2, calentar as i64);
            m.medir(&x[calentar * 2..w[0] * 2], false);
            m.medir(&x[w[0] * 2..w[1] * 2], true);
            total.sumar(m.energias());
        }
        let (a, b) = (entero.energias().integrada().unwrap(), total.integrada().unwrap());
        assert!((a - b).abs() < 1e-6, "{a} {b}");
    }

    /// Ruido rosa y un realce de +6 dB en toda la banda: +6 dB.
    #[test]
    fn estimacion_de_una_curva_plana() {
        let f: Vec<f64> = (0..200).map(|i| 20.0 * 1000f64.powf(i as f64 / 199.0)).collect();
        let r = vec![6.0; f.len()];
        assert!((diferencia_estimada(48_000.0, &f, &r) - 6.0).abs() < 1e-9);
        // Un realce solo en graves profundos cuenta poco (pasa-altos K).
        let r: Vec<f64> = f.iter().map(|&f| if f < 40.0 { 10.0 } else { 0.0 }).collect();
        assert!(diferencia_estimada(48_000.0, &f, &r) < 1.0);
    }
}
