//! La EQ del reproductor como respuesta al impulso para el filtro
//! `Convolution` de Equalizer APO (§6).
//!
//! La respuesta se obtiene pasando un impulso unitario por el **mismo
//! procesador** del PEQ que suena en modo exclusivo (`peq::Peq`), a la
//! frecuencia del dispositivo: bandas *matched* o Cookbook (según
//! `Config::filtros`) y la curva gráfica, con su fase. Así APO suena igual
//! que el reproductor y no con sus biquads del *Cookbook*, que a 44.1/48 kHz
//! se apartan de la curva analógica cerca de Nyquist.
//!
//! La cola se corta cuando lo que queda está 140 dB por debajo de la
//! energía total, y se comprueba contra la respuesta calculada del PEQ
//! (`Config::respuesta_db`) después de pasar los coeficientes a 32 bits,
//! que es como los lee APO.

use realfft::RealFftPlanner;

use crate::audio::peq::{self, Config, Peq, Tipo};

/// Frecuencias para las que se prepara un archivo: APO elige el suyo según
/// la frecuencia a la que trabaja el dispositivo (`If: sampleRate == …`).
pub const FRECUENCIAS: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

/// Duración máxima de la respuesta (s). Una campana estrecha en graves
/// (Q 10 a 20 Hz) tarda ~2 s en caer 140 dB.
const DURACION_MAX_S: f64 = 4.0;
/// Lo que se descarta de la cola, respecto a la energía total (−140 dB).
const COLA_RELATIVA: f64 = 1e-14;
const LONGITUD_MIN: usize = 1024;

/// Respuesta al impulso de la EQ a una frecuencia de muestreo.
#[derive(Debug, Clone)]
pub struct Impulso {
    pub fs: u32,
    /// Coeficientes en 32 bits (lo que se escribe en el WAV).
    pub coeficientes: Vec<f32>,
    /// Mayor diferencia entre la respuesta del archivo y la del PEQ del
    /// reproductor de 20 Hz a 20 kHz (o 0.45·fs), en dB, y dónde (Hz).
    pub error_db: f64,
    pub error_hz: f64,
}

impl Impulso {
    pub fn duracion_s(&self) -> f64 {
        self.coeficientes.len() as f64 / self.fs as f64
    }
}

/// ¿Hay algo que filtrar (bandas o curva gráfica)? Un PEQ sin bandas pero
/// con preamp manual solo necesita la línea `Preamp:`.
pub fn hay_filtros(config: &Config) -> bool {
    config.activado
        && (config.bandas.iter().any(|b| b.activa && b.ganancia_db != 0.0) || config.grafica_efectiva().is_some())
}

/// Preamp fijo para el modo sistema (§6, regla 2): el manual, o con «Auto»
/// el mayor realce de la curva redondeado hacia abajo a 0.1 dB, porque no
/// se sabe qué sonará.
pub fn preamp_sistema(config: &Config, fs: f64) -> f64 {
    if !config.activado || config.plana() {
        0.0
    } else if config.preamp_auto {
        -(config.realce_maximo(fs) * 10.0 - 1e-9).ceil() / 10.0 + 0.0
    } else {
        config.preamp_db
    }
}

/// Frecuencias (log) en las que se compara: de 20 Hz a 20 kHz o 0.45·fs.
pub fn rejilla(fs: f64) -> Vec<f64> {
    let hasta = 20_000.0f64.min(0.45 * fs);
    (0..=480).map(|i| 20.0 * (hasta / 20.0).powf(i as f64 / 480.0)).collect()
}

/// La configuración sin preamp ni medida (lo que va al FIR).
fn sin_preamp(config: &Config) -> Config {
    Config { preamp_auto: false, preamp_db: 0.0, medida: None, ..config.clone() }
}

/// Respuesta al impulso de `config` a `fs`. `None` si no hay filtros.
pub fn impulso(config: &Config, fs: u32) -> Option<Impulso> {
    if !hay_filtros(config) {
        return None;
    }
    // La cola cae hasta valores denormales: sin esto, cientos de ms.
    peq::sin_denormales();
    let c = sin_preamp(config);
    let fsf = fs as f64;
    let mut procesador = Peq::new(c.clone());
    procesador.formato(fs, 1);
    let maximo = ((fsf * DURACION_MAX_S) as usize).next_power_of_two();
    let mut h = vec![0.0f64; maximo];
    h[0] = 1.0;
    let mut energia = 0.0;
    for trozo in h.chunks_mut(4096) {
        procesador.procesar(trozo);
        // Cuando un trozo entero ya está 200 dB por debajo de lo acumulado,
        // lo que falta es silencio a efectos prácticos.
        let e: f64 = trozo.iter().map(|x| x * x).sum();
        if energia > 0.0 && e < energia * 1e-20 {
            break;
        }
        energia += e;
    }

    // Corte de la cola: lo que queda detrás está por debajo de −140 dB de
    // la energía total (y cada muestra, por debajo de −140 dB del pico).
    let total: f64 = h.iter().map(|x| x * x).sum();
    let pico = h.iter().fold(0.0f64, |m, x| m.max(x.abs()));
    let mut cola = 0.0;
    let mut n = h.len();
    while n > 1 {
        let x = h[n - 1];
        if cola + x * x > total * COLA_RELATIVA || x.abs() > pico * 1e-7 {
            break;
        }
        cola += x * x;
        n -= 1;
    }
    let l = n.max(LONGITUD_MIN).next_multiple_of(LONGITUD_MIN).min(h.len());
    h.truncate(l);
    // Fundido de las últimas muestras (ya muy por debajo de −140 dB): sin
    // escalón al final aunque la cola no hubiera acabado de caer.
    let fundido = (l / 16).min(4096);
    for i in 0..fundido {
        let t = (i as f64 + 0.5) / fundido as f64;
        h[l - 1 - i] *= (0.5 - 0.5 * (std::f64::consts::PI * t).cos()).min(1.0);
    }
    let coeficientes: Vec<f32> = h.iter().map(|&x| x as f32).collect();

    let (error_db, error_hz) = error_frente_al_peq(&c, fsf, &coeficientes);
    Some(Impulso { fs, coeficientes, error_db, error_hz })
}

/// Magnitud (dB) de un FIR en las frecuencias pedidas. Por debajo de
/// 1 kHz, la transformada exacta en esa frecuencia (las campanas estrechas
/// en graves cambian varios dB en 1 Hz); por encima, una FFT con relleno de
/// ceros interpolada entre bins (< 0.2 Hz).
pub fn respuesta_fir_db(coef: &[f32], fs: f64, frecuencias: &[f64]) -> Vec<f64> {
    let m = (4 * coef.len()).next_power_of_two().max(1 << 18);
    let mut fft_db: Option<Vec<f64>> = None;
    frecuencias
        .iter()
        .map(|&f| {
            if f < 1_000.0 {
                return 10.0 * dtft(coef, f / fs).max(1e-300).log10();
            }
            let db = fft_db.get_or_insert_with(|| {
                let mut planner = RealFftPlanner::<f64>::new();
                let fft = planner.plan_fft_forward(m);
                let mut entrada = fft.make_input_vec();
                for (e, &c) in entrada.iter_mut().zip(coef) {
                    *e = c as f64;
                }
                let mut salida = fft.make_output_vec();
                fft.process(&mut entrada, &mut salida).expect("tamaños de la FFT");
                salida.iter().map(|z| 10.0 * z.norm_sqr().max(1e-300).log10()).collect()
            });
            let x = f * m as f64 / fs;
            let i = (x.floor() as usize).min(db.len() - 2);
            let t = x - i as f64;
            db[i] * (1.0 - t) + db[i + 1] * t
        })
        .collect()
}

/// |H(e^{jω})|² en la frecuencia normalizada `nu` (= f/fs), con el fasor
/// girado por recurrencia y recalculado cada 1024 muestras.
fn dtft(coef: &[f32], nu: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * nu;
    let (sp, cp) = (-w).sin_cos();
    let (mut re, mut im) = (0.0, 0.0);
    for (b, bloque) in coef.chunks(1024).enumerate() {
        let (mut s, mut c) = (-(w * (b * 1024) as f64)).sin_cos();
        for &h in bloque {
            re += h as f64 * c;
            im += h as f64 * s;
            let c2 = c * cp - s * sp;
            s = s * cp + c * sp;
            c = c2;
        }
    }
    re * re + im * im
}

fn error_frente_al_peq(c: &Config, fs: f64, coef: &[f32]) -> (f64, f64) {
    let f = rejilla(fs);
    let esperado = c.respuesta_db(fs, &f);
    let real = respuesta_fir_db(coef, fs, &f);
    maxima_diferencia(&f, &esperado, &real)
}

fn maxima_diferencia(f: &[f64], a: &[f64], b: &[f64]) -> (f64, f64) {
    f.iter().zip(a.iter().zip(b)).map(|(&f, (a, b))| ((a - b).abs(), f)).fold((0.0, 0.0), |m, x| if x.0 > m.0 { x } else { m })
}

/// Respuesta de la misma EQ hecha con los biquads de Equalizer APO
/// (Cookbook, `Filter:` y `GraphicEQ:`), en dB. La curva gráfica se toma
/// como la del reproductor (APO hace su propio FIR, muy parecido).
pub fn respuesta_biquads_db(config: &Config, fs: f64, frecuencias: &[f64]) -> Vec<f64> {
    let c = sin_preamp(config);
    let grafica = c.curva_grafica(fs, frecuencias).filter(|_| c.grafica_efectiva().is_some());
    frecuencias
        .iter()
        .enumerate()
        .map(|(i, &f)| {
            let bandas: f64 = c
                .bandas
                .iter()
                .filter(|b| c.activado && b.activa && b.ganancia_db != 0.0)
                .map(|b| 10.0 * peq::magnitud2_cookbook(b.tipo, b.frecuencia.min(0.49 * fs), b.ganancia_db, b.q, fs, f).log10())
                .sum();
            bandas + grafica.as_ref().map_or(0.0, |g| g[i])
        })
        .collect()
}

/// Cuánto se aparta la EQ hecha con biquads de APO de la del reproductor a
/// `fs`: (dB, Hz). Con `filtros = cookbook` las bandas coinciden.
pub fn diferencia_biquads(config: &Config, fs: f64) -> (f64, f64) {
    if !hay_filtros(config) {
        return (0.0, 0.0);
    }
    let f = rejilla(fs);
    let c = sin_preamp(config);
    maxima_diferencia(&f, &c.respuesta_db(fs, &f), &respuesta_biquads_db(&c, fs, &f))
}

/// Archivo WAV mono en coma flotante de 32 bits (formato 3, con `fact`),
/// que es lo que lee libsndfile en APO.
pub fn wav(coef: &[f32], fs: u32) -> Vec<u8> {
    let datos = coef.len() * 4;
    let mut v = Vec::with_capacity(58 + datos);
    let u32le = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    v.extend_from_slice(b"RIFF");
    u32le(&mut v, (4 + 26 + 12 + 8 + datos) as u32);
    v.extend_from_slice(b"WAVE");
    v.extend_from_slice(b"fmt ");
    u32le(&mut v, 18);
    v.extend_from_slice(&3u16.to_le_bytes()); // WAVE_FORMAT_IEEE_FLOAT
    v.extend_from_slice(&1u16.to_le_bytes()); // mono: APO lo aplica a todos los canales
    u32le(&mut v, fs);
    u32le(&mut v, fs * 4);
    v.extend_from_slice(&4u16.to_le_bytes());
    v.extend_from_slice(&32u16.to_le_bytes());
    v.extend_from_slice(&0u16.to_le_bytes()); // cbSize
    v.extend_from_slice(b"fact");
    u32le(&mut v, 4);
    u32le(&mut v, coef.len() as u32);
    v.extend_from_slice(b"data");
    u32le(&mut v, datos as u32);
    for c in coef {
        v.extend_from_slice(&c.to_le_bytes());
    }
    v
}

/// Lee un WAV escrito por `wav` (pruebas).
pub fn leer_wav(bytes: &[u8]) -> Option<(u32, Vec<f32>)> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut i = 12;
    let mut fs = None;
    while i + 8 <= bytes.len() {
        let id = &bytes[i..i + 4];
        let n = u32::from_le_bytes(bytes[i + 4..i + 8].try_into().ok()?) as usize;
        let cuerpo = bytes.get(i + 8..i + 8 + n)?;
        if id == b"fmt " {
            let formato = u16::from_le_bytes(cuerpo[0..2].try_into().ok()?);
            let canales = u16::from_le_bytes(cuerpo[2..4].try_into().ok()?);
            let bits = u16::from_le_bytes(cuerpo[14..16].try_into().ok()?);
            if formato != 3 || canales != 1 || bits != 32 {
                return None;
            }
            fs = Some(u32::from_le_bytes(cuerpo[4..8].try_into().ok()?));
        } else if id == b"data" {
            let v = cuerpo.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
            return Some((fs?, v));
        }
        i += 8 + n + (n & 1);
    }
    None
}

/// Línea `Filter:` de APO para una banda, con la precisión completa (APO
/// lee decimales). `LSC`/`HSC`: frecuencia central y Q, como aquí.
pub fn linea_filtro(tipo: Tipo, frecuencia: f64, ganancia_db: f64, q: f64) -> String {
    let t = match tipo {
        Tipo::Campana => "PK",
        Tipo::Graves => "LSC",
        Tipo::Agudos => "HSC",
    };
    format!("Filter: ON {t} Fc {} Hz Gain {} dB Q {}", corto(frecuencia, 2), corto(ganancia_db, 2), corto(q, 4))
}

/// Número con hasta `d` decimales, sin ceros de sobra.
pub fn corto(v: f64, d: usize) -> String {
    let s = format!("{:.*}", d, v);
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    if s == "-0" { "0".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::grafica::{Grafica, Interpolacion};
    use crate::audio::peq::{Banda, Filtros};

    fn banda(id: u32, tipo: Tipo, f: f64, g: f64, q: f64) -> Banda {
        Banda { id, tipo, frecuencia: f, ganancia_db: g, q, activa: true }
    }

    fn perfil() -> Config {
        Config {
            bandas: vec![
                banda(1, Tipo::Graves, 105.0, 5.5, 0.7),
                banda(2, Tipo::Campana, 2_400.0, -3.2, 2.0),
                banda(3, Tipo::Campana, 6_200.0, 4.0, 4.0),
                banda(4, Tipo::Agudos, 10_000.0, -2.5, 0.7),
                banda(5, Tipo::Campana, 18_000.0, 3.0, 1.5),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn el_fir_suena_como_el_peq() {
        for filtros in [Filtros::Analogicos, Filtros::Cookbook] {
            let c = Config { filtros, ..perfil() };
            for fs in FRECUENCIAS {
                let i = impulso(&c, fs).unwrap();
                assert!(i.error_db < 0.01, "{filtros:?} {fs}: {} dB a {} Hz", i.error_db, i.error_hz);
                assert!(i.duracion_s() < 1.0, "{fs}: {} s", i.duracion_s());
            }
        }
    }

    #[test]
    fn graves_estrechos_y_curva_grafica() {
        let mut c = perfil();
        c.bandas.push(banda(9, Tipo::Campana, 20.0, -6.0, 10.0));
        c.grafica = Some(Grafica {
            nombre: "x".into(),
            puntos: vec![[20.0, 2.0], [200.0, -1.0], [2000.0, 3.0], [20000.0, -4.0]],
            activa: true,
            interpolacion: Interpolacion::Lineal,
        });
        for fs in [44_100, 192_000] {
            let i = impulso(&c, fs).unwrap();
            assert!(i.error_db < 0.02, "{fs}: {} dB a {} Hz", i.error_db, i.error_hz);
            assert!(i.duracion_s() <= DURACION_MAX_S);
        }
    }

    #[test]
    fn sin_filtros_no_hay_fir() {
        assert!(impulso(&Config::default(), 48_000).is_none());
        let apagado = Config { activado: false, ..perfil() };
        assert!(impulso(&apagado, 48_000).is_none());
        let solo_preamp = Config { preamp_auto: false, preamp_db: -3.0, ..Default::default() };
        assert!(impulso(&solo_preamp, 48_000).is_none());
        assert_eq!(preamp_sistema(&solo_preamp, 48_000.0), -3.0);
    }

    #[test]
    fn preamp_auto_es_el_realce_maximo_hacia_abajo() {
        let c = perfil();
        let p = preamp_sistema(&c, 48_000.0);
        let r = c.realce_maximo(48_000.0);
        assert!(p <= -r && p > -r - 0.1 - 1e-9, "{p} {r}");
        assert_eq!(p, (p * 10.0).round() / 10.0);
        let manual = Config { preamp_auto: false, preamp_db: -7.5, ..perfil() };
        assert_eq!(preamp_sistema(&manual, 48_000.0), -7.5);
    }

    #[test]
    fn biquads_de_apo_frente_al_peq() {
        // Con «Como suena en Poweramp» (Cookbook) los biquads de APO son
        // los mismos filtros.
        let c = Config { filtros: Filtros::Cookbook, ..perfil() };
        assert!(diferencia_biquads(&c, 48_000.0).0 < 1e-6);
        // Con la curva analógica, la campana de 18 kHz se aparta bastante a
        // 44.1/48 kHz y casi nada a 96 kHz.
        let (d48, f48) = diferencia_biquads(&perfil(), 48_000.0);
        let (d96, _) = diferencia_biquads(&perfil(), 96_000.0);
        assert!(d48 > 0.5 && f48 > 10_000.0, "{d48} {f48}");
        assert!(d96 < d48, "{d96} {d48}");
    }

    #[test]
    fn wav_ida_y_vuelta() {
        let i = impulso(&perfil(), 48_000).unwrap();
        let b = wav(&i.coeficientes, 48_000);
        assert_eq!(&b[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize, b.len() - 8);
        let (fs, v) = leer_wav(&b).unwrap();
        assert_eq!(fs, 48_000);
        assert_eq!(v, i.coeficientes);
    }

    #[test]
    fn lineas_de_filtro() {
        assert_eq!(linea_filtro(Tipo::Campana, 1000.0, -3.25, 1.41421), "Filter: ON PK Fc 1000 Hz Gain -3.25 dB Q 1.4142");
        assert_eq!(linea_filtro(Tipo::Graves, 105.5, 5.0, 0.7), "Filter: ON LSC Fc 105.5 Hz Gain 5 dB Q 0.7");
        assert_eq!(linea_filtro(Tipo::Agudos, 10_000.0, -0.004, 0.707), "Filter: ON HSC Fc 10000 Hz Gain 0 dB Q 0.707");
    }

    /// Con perfiles reales: `PERFILES_DIR=<dir> cargo test --release --lib
    /// sistema_perfiles_reales -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn sistema_perfiles_reales() {
        let Ok(dir) = std::env::var("PERFILES_DIR") else { return };
        let mut rutas: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
        rutas.sort();
        for ruta in rutas {
            let Ok(texto) = crate::audio::perfiles::leer_texto(&std::fs::read(&ruta).unwrap()) else { continue };
            let Ok(r) = crate::audio::perfiles::importar(&texto, "x") else { continue };
            for filtros in [Filtros::Analogicos, Filtros::Cookbook] {
                let c = Config { filtros, ..r.config.clone() };
                if !hay_filtros(&c) {
                    continue;
                }
                println!("{} · {} · {:?} · {} bandas{}", ruta.file_name().unwrap().to_string_lossy(), r.formato, filtros, c.bandas_activas(), if c.grafica_efectiva().is_some() { " + gráfica" } else { "" });
                for fs in FRECUENCIAS {
                    let t = std::time::Instant::now();
                    let i = impulso(&c, fs).unwrap();
                    let (bq, bq_hz) = diferencia_biquads(&c, fs as f64);
                    println!(
                        "  {fs:>6} Hz: FIR {:>7} coef ({:.3} s) se aparta {:.4} dB a {:.0} Hz · biquads de APO {:.2} dB a {:.0} Hz · preamp {} dB · {:.0} ms",
                        i.coeficientes.len(), i.duracion_s(), i.error_db, i.error_hz, bq, bq_hz, corto(preamp_sistema(&c, fs as f64), 1), t.elapsed().as_secs_f64() * 1000.0
                    );
                }
            }
        }
    }
}
