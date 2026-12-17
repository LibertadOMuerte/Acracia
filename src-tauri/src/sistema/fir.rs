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
/// Frecuencia del modo compartido de Windows cuando no se sabe la del
/// dispositivo (la que trae por defecto).
pub const FRECUENCIA_WINDOWS: u32 = 48_000;
/// Decimales del preamp en los archivos de APO.
pub const DECIMALES_PREAMP: usize = 1;

/// Duración máxima de la respuesta (s). Una campana estrecha en graves
/// (Q 10 a 20 Hz) tarda ~2 s en caer 140 dB.
const DURACION_MAX_S: f64 = 4.0;
/// Lo que se descarta de la cola, respecto a la energía total (−140 dB).
const COLA_RELATIVA: f64 = 1e-14;
/// Ninguna muestra de la cola que se corta pasa de −140 dB del pico.
const MUESTRA_COLA_RELATIVA: f64 = 1e-7;
/// Cuando un trozo entero ya está 200 dB por debajo de lo acumulado, lo
/// que falta es silencio a efectos prácticos.
const SILENCIO_RELATIVO: f64 = 1e-20;
/// La longitud es múltiplo de esto (y como mínimo esto).
const LONGITUD_MIN: usize = 1024;
/// Muestras que se pasan por el PEQ de cada vez.
const TROZO: usize = 4096;
/// Fundido final: 1/16 de la respuesta, como mucho 4096 muestras.
const FUNDIDO_DIVISOR: usize = 16;
const FUNDIDO_MAX: usize = 4096;
/// El impulso se calcula en mono: APO lo aplica a todos los canales.
const CANALES: u16 = 1;

/// Preamp «Auto» del modo sistema: el realce redondeado hacia abajo a
/// décimas de dB (sin que 3.0 pase a 3.1 por el error de coma flotante).
const PASOS_PREAMP_POR_DB: f64 = 10.0;
const EPSILON_REDONDEO: f64 = 1e-9;

/// Rejilla de comparación: puntos logarítmicos de 20 Hz a 20 kHz, o hasta
/// una fracción de fs si es más bajo.
const REJILLA_DESDE_HZ: f64 = 20.0;
const REJILLA_HASTA_HZ: f64 = 20_000.0;
const REJILLA_FRACCION_FS: f64 = 0.45;
const REJILLA_PASOS: usize = 480;
/// Por debajo de esta frecuencia, la transformada exacta en cada punto.
const TRANSFORMADA_EXACTA_HASTA_HZ: f64 = 1_000.0;
/// FFT para la respuesta: el filtro con ceros hasta 4 veces su largo y
/// como mínimo 2¹⁸ puntos.
const RELLENO_FFT: usize = 4;
const FFT_MIN: usize = 1 << 18;
/// La DTFT vuelve a calcular el fasor cada tantas muestras (sin deriva).
const BLOQUE_DTFT: usize = 1024;
/// Suelo para el logaritmo de una potencia nula.
const POTENCIA_MIN: f64 = 1e-300;
/// dB de una potencia (|H|²): 10·log10.
const DB_POTENCIA: f64 = 10.0;
/// Las bandas de APO no pasan de esta fracción de fs.
const BANDA_FRACCION_FS: f64 = 0.49;

/// Decimales de la línea `Filter:` de APO.
const DECIMALES_FRECUENCIA: usize = 2;
const DECIMALES_GANANCIA: usize = 2;
const DECIMALES_Q: usize = 4;

// WAV en coma flotante de 32 bits, mono, con `fact`.
const FORMATO_IEEE_FLOAT: u16 = 3;
const BYTES_MUESTRA: usize = std::mem::size_of::<f32>();
const BITS_MUESTRA: u16 = (BYTES_MUESTRA as u32 * u8::BITS) as u16;
const ALINEACION: u16 = CANALES * BYTES_MUESTRA as u16;
/// Bloque: identificador de 4 letras y tamaño en 32 bits.
const ID_BLOQUE: usize = 4;
const CABECERA_BLOQUE: usize = ID_BLOQUE + std::mem::size_of::<u32>();
/// Cabecera RIFF: «RIFF», tamaño y «WAVE».
const CABECERA_RIFF: usize = CABECERA_BLOQUE + ID_BLOQUE;
/// `fmt ` con `cbSize` (18 bytes) y `fact` con el número de muestras.
const TAM_FMT: usize = 18;
const TAM_FACT: usize = std::mem::size_of::<u32>();
/// Posiciones dentro de `fmt `.
const FMT_CANALES: usize = 2;
const FMT_FRECUENCIA: usize = 4;
const FMT_BITS: usize = 14;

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
        -(config.realce_maximo(fs) * PASOS_PREAMP_POR_DB - EPSILON_REDONDEO).ceil() / PASOS_PREAMP_POR_DB + 0.0
    } else {
        config.preamp_db
    }
}

/// Frecuencias (log) en las que se compara: de 20 Hz a 20 kHz o 0.45·fs.
pub fn rejilla(fs: f64) -> Vec<f64> {
    let hasta = REJILLA_HASTA_HZ.min(REJILLA_FRACCION_FS * fs);
    (0..=REJILLA_PASOS)
        .map(|i| REJILLA_DESDE_HZ * (hasta / REJILLA_DESDE_HZ).powf(i as f64 / REJILLA_PASOS as f64))
        .collect()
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
    procesador.formato(fs, CANALES);
    let maximo = ((fsf * DURACION_MAX_S) as usize).next_power_of_two();
    let mut h = vec![0.0f64; maximo];
    h[0] = 1.0;
    let mut energia = 0.0;
    for trozo in h.chunks_mut(TROZO) {
        procesador.procesar(trozo);
        let e: f64 = trozo.iter().map(|x| x * x).sum();
        if energia > 0.0 && e < energia * SILENCIO_RELATIVO {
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
        if cola + x * x > total * COLA_RELATIVA || x.abs() > pico * MUESTRA_COLA_RELATIVA {
            break;
        }
        cola += x * x;
        n -= 1;
    }
    let l = n.max(LONGITUD_MIN).next_multiple_of(LONGITUD_MIN).min(h.len());
    h.truncate(l);
    // Fundido de las últimas muestras (ya muy por debajo de −140 dB): sin
    // escalón al final aunque la cola no hubiera acabado de caer.
    let fundido = (l / FUNDIDO_DIVISOR).min(FUNDIDO_MAX);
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
    let m = (RELLENO_FFT * coef.len()).next_power_of_two().max(FFT_MIN);
    let mut fft_db: Option<Vec<f64>> = None;
    frecuencias
        .iter()
        .map(|&f| {
            if f < TRANSFORMADA_EXACTA_HASTA_HZ {
                return DB_POTENCIA * dtft(coef, f / fs).max(POTENCIA_MIN).log10();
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
                salida.iter().map(|z| DB_POTENCIA * z.norm_sqr().max(POTENCIA_MIN).log10()).collect()
            });
            let x = f * m as f64 / fs;
            let i = (x.floor() as usize).min(db.len() - 2);
            let t = x - i as f64;
            db[i] * (1.0 - t) + db[i + 1] * t
        })
        .collect()
}

/// |H(e^{jω})|² en la frecuencia normalizada `nu` (= f/fs), con el fasor
/// girado por recurrencia y recalculado cada `BLOQUE_DTFT` muestras.
fn dtft(coef: &[f32], nu: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * nu;
    let (sp, cp) = (-w).sin_cos();
    let (mut re, mut im) = (0.0, 0.0);
    for (b, bloque) in coef.chunks(BLOQUE_DTFT).enumerate() {
        let (mut s, mut c) = (-(w * (b * BLOQUE_DTFT) as f64)).sin_cos();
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
                .map(|b| DB_POTENCIA * peq::magnitud2_cookbook(b.tipo, b.frecuencia.min(BANDA_FRACCION_FS * fs), b.ganancia_db, b.q, fs, f).log10())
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
    let datos = coef.len() * BYTES_MUESTRA;
    let tam_riff = ID_BLOQUE + (CABECERA_BLOQUE + TAM_FMT) + (CABECERA_BLOQUE + TAM_FACT) + CABECERA_BLOQUE + datos;
    let mut v = Vec::with_capacity(CABECERA_BLOQUE + tam_riff);
    let u32le = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    v.extend_from_slice(b"RIFF");
    u32le(&mut v, tam_riff as u32);
    v.extend_from_slice(b"WAVE");
    v.extend_from_slice(b"fmt ");
    u32le(&mut v, TAM_FMT as u32);
    v.extend_from_slice(&FORMATO_IEEE_FLOAT.to_le_bytes());
    v.extend_from_slice(&CANALES.to_le_bytes());
    u32le(&mut v, fs);
    u32le(&mut v, fs * u32::from(ALINEACION));
    v.extend_from_slice(&ALINEACION.to_le_bytes());
    v.extend_from_slice(&BITS_MUESTRA.to_le_bytes());
    v.extend_from_slice(&0u16.to_le_bytes()); // cbSize
    v.extend_from_slice(b"fact");
    u32le(&mut v, TAM_FACT as u32);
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
    if bytes.len() < CABECERA_RIFF || &bytes[..ID_BLOQUE] != b"RIFF" || &bytes[CABECERA_BLOQUE..CABECERA_RIFF] != b"WAVE" {
        return None;
    }
    let u16le = |b: &[u8], i: usize| b[i..i + std::mem::size_of::<u16>()].try_into().ok().map(u16::from_le_bytes);
    let u32le = |b: &[u8], i: usize| b[i..i + std::mem::size_of::<u32>()].try_into().ok().map(u32::from_le_bytes);
    let mut i = CABECERA_RIFF;
    let mut fs = None;
    while i + CABECERA_BLOQUE <= bytes.len() {
        let id = &bytes[i..i + ID_BLOQUE];
        let n = u32le(bytes, i + ID_BLOQUE)? as usize;
        let cuerpo = bytes.get(i + CABECERA_BLOQUE..i + CABECERA_BLOQUE + n)?;
        if id == b"fmt " {
            let formato = u16le(cuerpo, 0)?;
            let canales = u16le(cuerpo, FMT_CANALES)?;
            let bits = u16le(cuerpo, FMT_BITS)?;
            if formato != FORMATO_IEEE_FLOAT || canales != CANALES || bits != BITS_MUESTRA {
                return None;
            }
            fs = Some(u32le(cuerpo, FMT_FRECUENCIA)?);
        } else if id == b"data" {
            let v = cuerpo.chunks_exact(BYTES_MUESTRA).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
            return Some((fs?, v));
        }
        i += CABECERA_BLOQUE + n + (n & 1);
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
    format!("Filter: ON {t} Fc {} Hz Gain {} dB Q {}", corto(frecuencia, DECIMALES_FRECUENCIA), corto(ganancia_db, DECIMALES_GANANCIA), corto(q, DECIMALES_Q))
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
        assert_eq!(linea_filtro(Tipo::Campana, 1000.0, -3.25, std::f64::consts::SQRT_2), "Filter: ON PK Fc 1000 Hz Gain -3.25 dB Q 1.4142");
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
