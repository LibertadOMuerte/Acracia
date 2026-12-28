//! Calidad real de un archivo, como el AudioScan de Audirvana: mira si un
//! FLAC (o cualquier archivo sin pérdida) es lo que dice ser o viene de un
//! MP3/AAC/Vorbis, de un CD subido a hi-res o de 16 bits rellenados hasta 24.
//!
//! Se decodifican `TRAMOS` trozos repartidos por la pista (sin el principio
//! ni el final, que suelen ser silencio) y se reúnen pruebas independientes,
//! como hace FLAC Detective:
//!
//! - El corte del espectro (`corte`): dónde acaba la banda y si es el muro
//!   seco de un códec (escalón, silencio digital encima, en toda la pista) o
//!   el final natural o analógico de la grabación.
//! - La huella del códec (`huella`): la rejilla de su transformada, que solo
//!   deja un archivo que pasó por MP3, AAC o Vorbis.
//! - Los bits que se usan de verdad: el O lógico de todas las muestras (los
//!   bits bajos siempre a cero son relleno) y, si se usan todos, si caen pegados
//!   a la rejilla de 16 bits (16 bits con un poco de ruido encima).
//! - Los canales (uno mudo, iguales o en contrafase) y la continua.
//!
//! Para no dar por falso lo que no lo es, «viene de un códec» pide dos pruebas
//! que no dependen una de otra (el corte y la huella); con una sola queda en
//! duda. Los bits rellenados y el sobremuestreo con silencio digital por
//! encima del Nyquist de origen se bastan solos: son aritmética, no indicios.
//!
//! Solo lee: no escribe nada ni toca la ruta de señal. El DSD no se analiza
//! (tampoco lo hace Audirvana): su ruido ultrasónico es parte del formato.

pub mod corte;
pub mod huella;

use std::path::Path;
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};

use self::corte::{Corte, Forma, BANDA_HZ};
use self::huella::{Codec, Lectura, Rejillas};
use super::decodificador::Decodificador;
use super::formato::{Bloque, Origen, TipoFuente, BITS_S16, BITS_S24, BITS_S32, ESCALA_PCM_I32};
use super::{DB_AMPLITUD, DB_POTENCIA};

// ---------------------------------------------------------------------------
// Constantes
// ---------------------------------------------------------------------------

/// Versión del análisis: al cambiar los criterios se sube, y los informes
/// guardados con otra se rehacen (`biblioteca/calidad.rs`).
pub const VERSION: u32 = 2;

// Lectura
/// Trozos repartidos por la pista, y ventanas de FFT seguidas en cada uno.
const TRAMOS: usize = 16;
const VENTANAS_POR_TRAMO: usize = 6;
/// Parte de la pista que se salta al principio y al final.
const MARGEN_EXTREMOS: f64 = 0.05;
/// Por debajo de tantos tramos de duración, la pista se lee seguida.
const TRAMOS_PARA_SALTAR: f64 = 2.0 * TRAMOS as f64;

// Espectro
/// Resolución buscada de la FFT: el tamaño es la potencia de dos que la da
/// (8192 a 44,1 kHz, 16384 a 96 kHz…).
const RESOLUCION_FFT_HZ: f64 = 6.0;
/// Las bandas pegadas a Nyquist no cuentan (el filtro antialias vive ahí).
const FRACCION_NYQUIST_UTIL: f64 = 0.995;
/// Puntos de la gráfica, de 0 Hz a Nyquist.
const PUNTOS_GRAFICA: usize = 320;
/// Nivel que se da al silencio digital, en dBFS.
const SUELO_DB: f64 = -180.0;
/// Escala de la FFT con ventana de Hann: un seno a fondo de escala da 0 dB.
const ESCALA_HANN: f64 = 4.0;
/// Energía de la ventana de Hann por muestra (Σw²/n), y varianza del redondeo
/// en pasos al cuadrado: dan el nivel por bin del redondeo de un formato.
const ENERGIA_HANN: f64 = 0.375;
const VARIANZA_REDONDEO: f64 = 1.0 / 12.0;
/// Décimas: los números del informe se guardan con una cifra decimal.
const DECIMAS: f64 = 10.0;

// Códec con pérdida
/// Se juzga solo con la pista a 44,1 kHz o más (Nyquist de un CD).
const NYQUIST_CD_HZ: f64 = 22_050.0;
/// Un corte seco hasta aquí puede ser de un códec con pérdida (LAME filtra a
/// 20,5 kHz un MP3 de 320 kb/s; Opus, a 20); más arriba es el antialias de la
/// grabación.
const PERDIDA_HASTA_HZ: f64 = 20_500.0;
/// Corte aproximado de LAME para cada tasa, en kb/s: el primero que no se
/// pasa da la tasa equivalente.
const TASAS_POR_CORTE: [(f64, u32); 6] =
    [(11_500.0, 64), (15_200.0, 96), (16_800.0, 128), (17_800.0, 160), (18_900.0, 192), (19_600.0, 256)];
const TASA_MAXIMA_KBPS: u32 = 320;

// Huella del códec
/// La huella solo se busca en lo que un códec escribe tal cual: de 32 a 48 kHz.
const HUELLA_DESDE_HZ: u32 = 32_000;
const HUELLA_HASTA_HZ: u32 = 48_000;
/// Trozos en que se mide, repartidos por la pista entre los tramos con
/// señal; vale el que más la muestra.
const TROZOS_HUELLA: usize = 3;
/// Banda en que se mide cuánta señal tiene un tramo, y parte de la del tramo
/// más fuerte (en dB) que hace falta para medir en él.
const RIQUEZA_DESDE_HZ: f64 = 2_000.0;
const RIQUEZA_HASTA_HZ: f64 = 16_000.0;
const RIQUEZA_MIN_DB: f64 = -30.0;
/// Razón mínima de la rejilla para hablar de huella. Los originales medidos
/// dan ≤ 1,25 (FLAC Detective, con su medida: ≤ 1,49); lo que pasó por el
/// códec, de 2 a 20.
const UMBRAL_HUELLA: f64 = 2.0;

// Sobremuestreo
/// Frecuencias de origen de un archivo subido, de menor a mayor: un CD
/// (44,1/48 kHz) o un hi-res a 88,2/96 kHz dentro de uno a 176,4/192 kHz.
const ORIGEN_CD_MAYOR: u32 = 48_000;
const ORIGENES: [u32; 4] = [44_100, ORIGEN_CD_MAYOR, 88_200, 96_000];
/// El filtro de un remuestreador acaba como mucho esto por encima del
/// Nyquist de origen.
const HOLGURA_NYQUIST: f64 = 1.03;

// Bits
/// Una muestra está «pegada» a la rejilla de 16 bits si se aparta de ella a lo
/// sumo tantos pasos de 24 bits (12 de 256: el 9,8 % de las muestras de un
/// 24 bits de verdad cae ahí por azar).
const PASOS_24_CERCA: i64 = 12;
/// Muestras pegadas (de las que suenan) a partir de las que son 16 bits con
/// ruido encima: así salen el 97 % o más.
const FRACCION_PEGADAS: f64 = 0.9;
/// Solo cuentan las muestras de al menos tantos pasos de 16 bits (el ruido de
/// un silencio cae siempre cerca del cero) y hace falta este número de ellas.
const PASOS_16_SUENA: i64 = 16;
const MUESTRAS_PEGADAS_MIN: u64 = 10_000;

// Canales y continua
/// Un canal es mudo si su energía queda tanto por debajo del otro.
const CANAL_MUDO_DB: f64 = -100.0;
/// Canales iguales si su diferencia queda tanto por debajo de la señal.
const MONO_DB: f64 = -90.0;
/// Correlación por debajo de la que los canales están en contrafase.
const CORRELACION_CONTRAFASE: f64 = -0.5;
/// Continua que se avisa (dBFS): la de una grabación analógica digitalizada.
const CONTINUA_DB: f64 = -66.0;

// ---------------------------------------------------------------------------
// Resultado
// ---------------------------------------------------------------------------

/// La calidad, como la clasifica Audirvana.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Calidad {
    /// MP3, AAC… (o algo que viene de ellos).
    ConPerdida,
    /// Menos de 16 bits de verdad.
    MenosDe16,
    /// 16 bits a 44,1 o 48 kHz.
    Cd,
    /// Más de 16 bits o más de 48 kHz.
    HiRes,
}

/// ¿Es lo que dice ser?
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Veredicto {
    Autentico,
    /// Una sola prueba, o menos calidad de la que dice sin dejar de ser buena.
    Dudoso,
    Falso,
}

/// Cuánto se sabe de que viene de un códec con pérdida.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Certeza {
    /// El corte y la huella del códec: dos pruebas.
    Segura,
    /// Solo una de las dos.
    Posible,
}

/// Huella del códec que más se ve, con su razón.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Huella {
    pub codec: Codec,
    pub razon: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "tipo", rename_all = "snake_case")]
pub enum Aviso {
    /// Un canal en silencio (0 = izquierdo).
    CanalMudo { canal: u16 },
    /// Los dos canales son iguales: mono dentro de estéreo.
    Mono,
    /// Los canales están en contrafase.
    Contrafase,
    /// Continua (el nivel más alto de los canales, en dBFS).
    Continua { db: f64 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Informe {
    pub veredicto: Veredicto,
    /// La calidad que dice el archivo y la que se ha medido.
    pub declarada: Calidad,
    pub detectada: Calidad,
    pub codec: String,
    pub frecuencia: u32,
    pub canales: u16,
    /// Bits que dice el archivo (sin pérdida en enteros) y los que se usan.
    pub bits: Option<u32>,
    pub bits_reales: Option<u32>,
    /// Frecuencia del corte; `None`: llega hasta Nyquist.
    pub corte_hz: Option<f64>,
    /// Tipo de corte, si se ve en toda la pista, y sus medidas: la caída en
    /// 500 Hz y lo que queda encima frente a la banda de 10–14 kHz (dB).
    pub forma: Option<Forma>,
    pub en_toda: Option<bool>,
    pub escalon_db: Option<f64>,
    pub suelo_db: Option<f64>,
    /// Huella de un códec con pérdida, si la hay.
    pub huella: Option<Huella>,
    /// Viene de un códec con pérdida, y tasa equivalente aproximada de MP3.
    pub perdida: Option<Certeza>,
    pub kbps: Option<u32>,
    /// Frecuencia de la que se subió el archivo, si se subió.
    pub desde_hz: Option<u32>,
    pub avisos: Vec<Aviso>,
    /// Segundos de audio analizados.
    pub segundos: f64,
}

/// Espectro medio para la gráfica: `PUNTOS_GRAFICA` niveles en dBFS
/// repartidos de 0 Hz a Nyquist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Espectro {
    pub nyquist_hz: f64,
    pub db: Vec<f32>,
}

/// Analiza el archivo. Error si no se puede abrir, es DSD o no suena.
pub fn analizar(ruta: &Path) -> Result<(Informe, Espectro), String> {
    let mut dec = Decodificador::abrir(ruta)?;
    let origen = dec.origen().clone();
    if origen.dsd.is_some() {
        return Err("El DSD no se analiza".into());
    }
    let mut a = Acumulador::nuevo(&origen);
    leer(&mut dec, &mut a)?;
    a.terminar(&origen)
}

// ---------------------------------------------------------------------------
// Lectura por tramos
// ---------------------------------------------------------------------------

fn leer(dec: &mut Decodificador, a: &mut Acumulador) -> Result<(), String> {
    let tramo_s = (VENTANAS_POR_TRAMO * a.n) as f64 / a.frecuencia as f64;
    let util = dec.duracion().map(|d| d * (1.0 - 2.0 * MARGEN_EXTREMOS));
    match (dec.duracion(), util) {
        (Some(d), Some(u)) if u > TRAMOS_PARA_SALTAR * tramo_s => {
            for i in 0..TRAMOS {
                let posicion = d * MARGEN_EXTREMOS + u * (i as f64 + 0.5) / TRAMOS as f64;
                if dec.buscar(posicion).is_err() {
                    // Sin búsqueda: se sigue leyendo de corrido desde donde esté.
                    return leer_seguido(dec, a, TRAMOS * VENTANAS_POR_TRAMO);
                }
                a.cortar();
                let meta = a.ventanas + VENTANAS_POR_TRAMO;
                while a.ventanas < meta {
                    match dec.siguiente()? {
                        Some(b) => a.alimentar(&b),
                        None => break,
                    }
                }
            }
            Ok(())
        }
        _ => leer_seguido(dec, a, TRAMOS * VENTANAS_POR_TRAMO),
    }
}

/// Lee de corrido hasta tener `ventanas` o acabar la pista.
fn leer_seguido(dec: &mut Decodificador, a: &mut Acumulador, ventanas: usize) -> Result<(), String> {
    while a.ventanas < ventanas {
        match dec.siguiente()? {
            Some(b) => a.alimentar(&b),
            None => break,
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Medidas
// ---------------------------------------------------------------------------

/// Sumas de los dos primeros canales, para la continua y los avisos de canales.
#[derive(Default)]
struct Sumas {
    muestras: u64,
    l: f64,
    r: f64,
    ll: f64,
    rr: f64,
    lr: f64,
    diferencia: f64,
}

/// Muestras (de las que suenan) y cuántas caen pegadas a la rejilla de 16 bits.
#[derive(Default)]
struct Rejilla16 {
    suenan: u64,
    pegadas: u64,
}

impl Rejilla16 {
    /// Una muestra entera alineada a la izquierda en 32 bits.
    fn contar(&mut self, m: i32) {
        let paso_16 = 1i64 << (BITS_S32 - BITS_S16);
        let paso_24 = 1i64 << (BITS_S32 - BITS_S24);
        let v = m as i64;
        if v.abs() < PASOS_16_SUENA * paso_16 {
            return;
        }
        self.suenan += 1;
        let resto = v.rem_euclid(paso_16);
        if resto.min(paso_16 - resto) <= PASOS_24_CERCA * paso_24 {
            self.pegadas += 1;
        }
    }

    fn son_16_con_ruido(&self) -> bool {
        self.suenan >= MUESTRAS_PEGADAS_MIN && self.pegadas as f64 >= FRACCION_PEGADAS * self.suenan as f64
    }
}

/// El tramo que se está leyendo: sus bandas y sus muestras en mono.
#[derive(Default)]
struct Tramo {
    potencia: Vec<f64>,
    ventanas: usize,
    mono: Vec<f32>,
}

struct Acumulador {
    frecuencia: u32,
    canales: usize,
    /// Tamaño de la FFT y su plan.
    n: usize,
    fft: Arc<dyn RealToComplex<f64>>,
    ventana_hann: Vec<f64>,
    entrada: Vec<f64>,
    salida: Vec<Complex<f64>>,
    temporal: Vec<Complex<f64>>,
    potencia_ventana: Vec<f64>,
    /// Muestras de cada canal que esperan a completar una ventana.
    pendientes: Vec<Vec<f64>>,
    /// Potencia media por bin (suma de ventanas, media de canales).
    potencia: Vec<f64>,
    ventanas: usize,
    /// Bandas de cada tramo ya leído (nivel en dB) y el que se está leyendo.
    tramos: Vec<Vec<f64>>,
    tramo: Tramo,
    /// Si se busca la huella, las muestras de cada tramo con su riqueza.
    huella: bool,
    trozos: Vec<(f64, Vec<f32>)>,
    /// O lógico de todas las muestras enteras (bits que se usan).
    bits_usados: u32,
    rejilla_16: Rejilla16,
    sumas: Sumas,
}

impl Acumulador {
    fn nuevo(origen: &Origen) -> Self {
        let frecuencia = origen.frecuencia.max(1);
        let canales = origen.canales.max(1) as usize;
        let n = ((frecuencia as f64 / RESOLUCION_FFT_HZ).ceil() as usize).next_power_of_two();
        let fft = RealFftPlanner::<f64>::new().plan_fft_forward(n);
        let ventana_hann = (0..n).map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos()).collect();
        let huella = !origen.con_perdida() && (HUELLA_DESDE_HZ..=HUELLA_HASTA_HZ).contains(&frecuencia);
        Acumulador {
            frecuencia,
            canales,
            n,
            entrada: fft.make_input_vec(),
            salida: fft.make_output_vec(),
            temporal: fft.make_scratch_vec(),
            fft,
            ventana_hann,
            potencia_ventana: vec![0.0; n / 2 + 1],
            pendientes: vec![Vec::new(); canales],
            potencia: vec![0.0; n / 2 + 1],
            ventanas: 0,
            tramos: Vec::new(),
            tramo: Tramo::default(),
            huella,
            trozos: Vec::new(),
            bits_usados: 0,
            rejilla_16: Rejilla16::default(),
            sumas: Sumas::default(),
        }
    }

    /// Hercios por bin de la FFT.
    fn hz_por_bin(&self) -> f64 {
        self.frecuencia as f64 / self.n as f64
    }

    fn bandas(&self) -> usize {
        ((self.frecuencia as f64 / 2.0 * FRACCION_NYQUIST_UTIL) / BANDA_HZ).floor() as usize
    }

    /// Tras una búsqueda: lo que quedaba a medias ya no es continuo.
    fn cortar(&mut self) {
        self.pendientes.iter_mut().for_each(Vec::clear);
        self.cerrar_tramo();
    }

    fn alimentar(&mut self, bloque: &Bloque) {
        match bloque {
            Bloque::Entero(v) => {
                for frame in v.chunks_exact(self.canales) {
                    for &m in frame {
                        self.bits_usados |= m as u32;
                        self.rejilla_16.contar(m);
                    }
                    self.frame(frame.iter().map(|&m| m as f64 / ESCALA_PCM_I32));
                }
            }
            Bloque::Flotante(v) => {
                for frame in v.chunks_exact(self.canales) {
                    self.frame(frame.iter().copied());
                }
            }
        }
        while self.pendientes[0].len() >= self.n {
            self.ventana();
            self.pendientes.iter_mut().for_each(|p| {
                p.drain(..self.n);
            });
        }
    }

    /// Un frame: a la espera de su ventana, al mono del tramo y a las sumas
    /// de los canales.
    fn frame(&mut self, muestras: impl Iterator<Item = f64>) {
        let mut suma = 0.0;
        for (canal, m) in muestras.enumerate() {
            self.pendientes[canal].push(m);
            suma += m;
        }
        if self.huella {
            self.tramo.mono.push((suma / self.canales as f64) as f32);
        }
        let l = *self.pendientes[0].last().unwrap_or(&0.0);
        let r = if self.canales > 1 { *self.pendientes[1].last().unwrap_or(&0.0) } else { l };
        let s = &mut self.sumas;
        s.muestras += 1;
        s.l += l;
        s.r += r;
        s.ll += l * l;
        s.rr += r * r;
        s.lr += l * r;
        s.diferencia += (l - r) * (l - r);
    }

    fn ventana(&mut self) {
        self.potencia_ventana.iter_mut().for_each(|p| *p = 0.0);
        let escala = (ESCALA_HANN / self.n as f64).powi(2) / self.canales as f64;
        for canal in 0..self.canales {
            for ((e, &m), &w) in self.entrada.iter_mut().zip(&self.pendientes[canal]).zip(&self.ventana_hann) {
                *e = m * w;
            }
            if self.fft.process_with_scratch(&mut self.entrada, &mut self.salida, &mut self.temporal).is_err() {
                return;
            }
            for (p, x) in self.potencia_ventana.iter_mut().zip(&self.salida) {
                *p += x.norm_sqr() * escala;
            }
        }
        for (total, p) in self.potencia.iter_mut().zip(&self.potencia_ventana) {
            *total += p;
        }
        let tramo = &mut self.tramo.potencia;
        tramo.resize(self.potencia_ventana.len(), 0.0);
        for (total, p) in tramo.iter_mut().zip(&self.potencia_ventana) {
            *total += p;
        }
        self.tramo.ventanas += 1;
        self.ventanas += 1;
        if self.tramo.ventanas >= VENTANAS_POR_TRAMO {
            self.cerrar_tramo();
        }
    }

    /// Guarda las bandas del tramo y, si se busca la huella, sus muestras.
    fn cerrar_tramo(&mut self) {
        let tramo = std::mem::take(&mut self.tramo);
        if tramo.ventanas == 0 {
            return;
        }
        let bandas = self.a_bandas(&tramo.potencia, tramo.ventanas);
        if self.huella && tramo.mono.len() >= huella::muestras_necesarias() {
            let (desde, hasta) = ((RIQUEZA_DESDE_HZ / BANDA_HZ) as usize, ((RIQUEZA_HASTA_HZ / BANDA_HZ) as usize).min(bandas.len()));
            let riqueza = bandas.get(desde..hasta).map_or(0.0, |b| b.iter().map(|&d| 10f64.powf(d / DB_POTENCIA)).sum());
            self.trozos.push((riqueza, tramo.mono));
        }
        self.tramos.push(bandas);
    }

    /// Los trozos en que se busca la huella: repartidos por la pista entre los
    /// que tienen señal.
    fn trozos_huella(&self) -> Vec<&[f32]> {
        let mayor = self.trozos.iter().map(|(r, _)| *r).fold(0.0, f64::max);
        let minima = mayor * 10f64.powf(RIQUEZA_MIN_DB / DB_POTENCIA);
        let con_senal: Vec<&[f32]> = self.trozos.iter().filter(|(r, _)| *r > 0.0 && *r >= minima).map(|(_, x)| x.as_slice()).collect();
        let k = TROZOS_HUELLA.min(con_senal.len());
        (0..k).map(|j| con_senal[(2 * j + 1) * con_senal.len() / (2 * k)]).collect()
    }

    /// Nivel por bin del redondeo del formato (solo en enteros).
    fn redondeo_db(&self, origen: &Origen) -> Option<f64> {
        let TipoFuente::Entera { bits } = origen.tipo else { return None };
        let paso = 2f64.powi(1 - bits as i32);
        Some(a_db(paso * paso * VARIANZA_REDONDEO * ENERGIA_HANN * self.n as f64 * (ESCALA_HANN / self.n as f64).powi(2)))
    }

    fn terminar(mut self, origen: &Origen) -> Result<(Informe, Espectro), String> {
        self.cerrar_tramo();
        if self.ventanas == 0 {
            return Err("Demasiado corta para analizarla".into());
        }
        let espectro = self.espectro();
        let bandas = self.a_bandas(&self.potencia, self.ventanas);
        if bandas.iter().all(|&d| d <= SUELO_DB) {
            return Err("La pista está en silencio".into());
        }
        let trozos = self.trozos_huella();
        let huella = if trozos.is_empty() {
            None
        } else {
            let mut rejillas = Rejillas::nuevas();
            trozos.iter().map(|x| rejillas.medir(x)).reduce(Lectura::mayor)
        };
        let medidas = Medidas {
            corte: corte::analizar(&bandas, &self.tramos, self.frecuencia as f64 / 2.0, self.redondeo_db(origen)),
            huella,
            bits_reales: self.bits_reales(origen),
            avisos: self.avisos(),
            segundos: (self.ventanas * self.n) as f64 / self.frecuencia as f64,
        };
        Ok((juzgar(origen, &medidas), espectro))
    }

    /// Nivel medio de cada banda de `BANDA_HZ`, en dB, de una suma de
    /// potencias de `ventanas` ventanas.
    fn a_bandas(&self, potencia: &[f64], ventanas: usize) -> Vec<f64> {
        let bandas = self.bandas();
        let hz = self.hz_por_bin();
        let mut suma = vec![0.0; bandas];
        let mut cuenta = vec![0usize; bandas];
        for (i, p) in potencia.iter().enumerate() {
            let b = (i as f64 * hz / BANDA_HZ) as usize;
            if b < bandas {
                suma[b] += p;
                cuenta[b] += 1;
            }
        }
        suma.iter().zip(&cuenta).map(|(&s, &k)| a_db(s / (k.max(1) * ventanas) as f64)).collect()
    }

    fn espectro(&self) -> Espectro {
        let nyquist = self.frecuencia as f64 / 2.0;
        let bins = self.potencia.len();
        let db = (0..PUNTOS_GRAFICA)
            .map(|i| {
                let desde = i * bins / PUNTOS_GRAFICA;
                let hasta = ((i + 1) * bins / PUNTOS_GRAFICA).max(desde + 1).min(bins);
                let media = self.potencia[desde..hasta].iter().sum::<f64>() / ((hasta - desde) * self.ventanas) as f64;
                decimas(a_db(media)) as f32
            })
            .collect();
        Espectro { nyquist_hz: nyquist, db }
    }

    /// Bits que se usan de verdad (solo en fuentes enteras con sonido): 16 si
    /// los de debajo son relleno o ruido pegado a la rejilla de 16 bits.
    fn bits_reales(&self, origen: &Origen) -> Option<u32> {
        let TipoFuente::Entera { bits } = origen.tipo else { return None };
        if self.bits_usados == 0 {
            return None;
        }
        let usados = (BITS_S32 - self.bits_usados.trailing_zeros()).min(bits);
        Some(if usados > BITS_S16 && self.rejilla_16.son_16_con_ruido() { BITS_S16 } else { usados })
    }

    fn avisos(&self) -> Vec<Aviso> {
        let s = &self.sumas;
        let mut avisos = Vec::new();
        if s.muestras == 0 {
            return avisos;
        }
        let n = s.muestras as f64;
        if self.canales > 1 {
            let mayor = s.ll.max(s.rr);
            let mudo = |e: f64| mayor > 0.0 && a_db(e / mayor) < CANAL_MUDO_DB;
            if mudo(s.ll) {
                avisos.push(Aviso::CanalMudo { canal: 0 });
            } else if mudo(s.rr) {
                avisos.push(Aviso::CanalMudo { canal: 1 });
            } else if mayor > 0.0 && a_db(s.diferencia / mayor) < MONO_DB {
                avisos.push(Aviso::Mono);
            } else if s.ll > 0.0 && s.rr > 0.0 && s.lr / (s.ll * s.rr).sqrt() < CORRELACION_CONTRAFASE {
                avisos.push(Aviso::Contrafase);
            }
        }
        let continua = (s.l / n).abs().max((s.r / n).abs());
        let db = DB_AMPLITUD * continua.max(f64::MIN_POSITIVE).log10();
        if db >= CONTINUA_DB {
            avisos.push(Aviso::Continua { db: decimas(db) });
        }
        avisos
    }
}

/// Potencia a dB, con el silencio en `SUELO_DB`.
fn a_db(potencia: f64) -> f64 {
    if potencia > 0.0 {
        (DB_POTENCIA * potencia.log10()).max(SUELO_DB)
    } else {
        SUELO_DB
    }
}

/// Media de unos niveles en dB, hecha en potencia.
fn media_db(niveles: &[f64]) -> f64 {
    let p = niveles.iter().map(|&d| 10f64.powf(d / DB_POTENCIA)).sum::<f64>() / niveles.len().max(1) as f64;
    a_db(p)
}

fn percentil(niveles: &[f64], q: f64) -> f64 {
    let mut v = niveles.to_vec();
    v.sort_by(|a, b| a.total_cmp(b));
    v[((v.len() - 1) as f64 * q).round() as usize]
}

fn decimas(v: f64) -> f64 {
    (v * DECIMAS).round() / DECIMAS
}

// ---------------------------------------------------------------------------
// Veredicto
// ---------------------------------------------------------------------------

struct Medidas {
    corte: Option<Corte>,
    huella: Option<Lectura>,
    bits_reales: Option<u32>,
    avisos: Vec<Aviso>,
    segundos: f64,
}

/// Lo que dice ser el archivo.
fn calidad_declarada(origen: &Origen) -> Calidad {
    let hi_frecuencia = origen.frecuencia > ORIGEN_CD_MAYOR;
    match origen.tipo {
        TipoFuente::Flotante { con_perdida: true } => Calidad::ConPerdida,
        TipoFuente::Flotante { con_perdida: false } => Calidad::HiRes,
        TipoFuente::Entera { bits } if bits < BITS_S16 => Calidad::MenosDe16,
        TipoFuente::Entera { bits } if bits > BITS_S16 || hi_frecuencia => Calidad::HiRes,
        TipoFuente::Entera { .. } => Calidad::Cd,
    }
}

/// Tasa de un MP3 que corta en `hz` (aproximada).
fn kbps_por_corte(hz: f64) -> u32 {
    TASAS_POR_CORTE.iter().find(|(hasta, _)| hz <= *hasta).map_or(TASA_MAXIMA_KBPS, |&(_, kbps)| kbps)
}

/// La huella del códec que más se ve, si pasa el umbral.
fn huella_vista(lectura: Option<Lectura>) -> Option<Huella> {
    let l = lectura?;
    Codec::TODOS
        .into_iter()
        .filter_map(|codec| l.razon(codec).map(|razon| Huella { codec, razon: decimas(razon) }))
        .filter(|h| h.razon >= UMBRAL_HUELLA)
        .max_by(|a, b| a.razon.total_cmp(&b.razon))
}

/// ¿Corta como un códec? Un muro seco en toda la pista, por debajo del
/// antialias, en una pista de al menos la frecuencia de un CD.
fn corte_de_codec(origen: &Origen, corte: Option<Corte>) -> Option<Corte> {
    corte.filter(|c| c.es_digital() && c.hz <= PERDIDA_HASTA_HZ && de_cd_o_mas(origen))
}

/// Un muro con ruido encima: no basta para acusar, pero corrobora la huella.
fn muro_de_codec(origen: &Origen, corte: Option<Corte>) -> Option<Corte> {
    corte.filter(|c| c.es_muro() && de_cd_o_mas(origen))
}

fn de_cd_o_mas(origen: &Origen) -> bool {
    origen.frecuencia as f64 / 2.0 >= NYQUIST_CD_HZ
}

/// Frecuencia de la que viene un archivo subido: la menor cuyo Nyquist deja
/// pasar un corte seco en toda la pista.
fn subido_desde(frecuencia: u32, corte: Option<Corte>) -> Option<u32> {
    let c = corte.filter(Corte::es_digital)?.hz;
    ORIGENES.into_iter().find(|&o| o < frecuencia && c <= o as f64 / 2.0 * HOLGURA_NYQUIST)
}

fn juzgar(origen: &Origen, m: &Medidas) -> Informe {
    let declarada = calidad_declarada(origen);
    let sin_perdida = !origen.con_perdida();
    // Dos pruebas independientes para acusar: el corte y la huella. Una sola
    // deja la duda; un muro con ruido encima solo corrobora la huella.
    let corte_codec = corte_de_codec(origen, m.corte);
    let huella = huella_vista(m.huella);
    let corte_visto = corte_codec.or_else(|| muro_de_codec(origen, m.corte).filter(|_| huella.is_some()));
    let perdida = match (corte_visto.is_some(), huella.is_some()) {
        (true, true) => Some(Certeza::Segura),
        (false, false) => None,
        _ => Some(Certeza::Posible),
    };
    let desde_hz = if origen.frecuencia > ORIGEN_CD_MAYOR { subido_desde(origen.frecuencia, m.corte) } else { None };
    let bits = match origen.tipo {
        TipoFuente::Entera { bits } => Some(bits),
        TipoFuente::Flotante { .. } => None,
    };
    let relleno_16 = matches!((bits, m.bits_reales), (Some(b), Some(r)) if b >= BITS_S24 && r <= BITS_S16);
    let menos_de_16 = m.bits_reales.is_some_and(|r| r < BITS_S16);
    let frecuencia_real = desde_hz.unwrap_or(origen.frecuencia);

    let detectada = if !sin_perdida || perdida == Some(Certeza::Segura) {
        Calidad::ConPerdida
    } else if menos_de_16 {
        Calidad::MenosDe16
    } else if m.bits_reales.or(bits).is_none_or(|b| b > BITS_S16) || frecuencia_real > ORIGEN_CD_MAYOR {
        Calidad::HiRes
    } else {
        Calidad::Cd
    };

    let desde_cd = desde_hz.is_some_and(|d| d <= ORIGEN_CD_MAYOR);
    let veredicto = if !sin_perdida {
        // Un MP3 es lo que dice ser.
        Veredicto::Autentico
    } else if perdida == Some(Certeza::Segura) || desde_cd || relleno_16 {
        Veredicto::Falso
    } else if perdida.is_some() || desde_hz.is_some() || menos_de_16 {
        Veredicto::Dudoso
    } else {
        Veredicto::Autentico
    };
    // La tasa de MP3 solo tiene sentido si el corte es de códec y la huella
    // no dice que fue otro.
    let kbps = corte_visto.filter(|_| huella.is_none_or(|h| h.codec == Codec::Mp3)).map(|c| kbps_por_corte(c.hz));

    Informe {
        veredicto,
        declarada,
        detectada,
        codec: origen.codec.clone(),
        frecuencia: origen.frecuencia,
        canales: origen.canales,
        bits,
        bits_reales: m.bits_reales,
        corte_hz: m.corte.map(|c| c.hz),
        forma: m.corte.and_then(|c| c.forma),
        en_toda: m.corte.map(|c| c.constante),
        escalon_db: m.corte.map(|c| decimas(c.escalon_db)),
        suelo_db: m.corte.and_then(|c| c.suelo_db).map(decimas),
        huella: if sin_perdida { huella } else { None },
        perdida: if sin_perdida { perdida } else { None },
        kbps: if sin_perdida { kbps } else { None },
        desde_hz,
        avisos: m.avisos.clone(),
        segundos: decimas(m.segundos),
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    /// Frames de cada señal de prueba (potencia de dos, para la FFT que la filtra).
    const FRAMES: usize = 1 << 18;
    const NIVEL: f64 = 0.25;
    const BITS_DITHER_CD: u32 = 16;
    /// Corte del AAC simulado.
    const CORTE_AAC_HZ: f64 = 16_000.0;
    /// Ruido sumado tras el códec y siseo de una cinta (amplitud).
    const RUIDO_TRAS_CODEC: f64 = 1e-3;
    const SISEO: f64 = 2e-3;
    /// Margen con que se lee el corte de una señal de prueba.
    const MARGEN_CORTE_HZ: f64 = 500.0;
    const CORTE_MP3_128_HZ: f64 = 16_500.0;

    fn cerca_de(corte: Option<f64>, hz: f64) -> bool {
        corte.is_some_and(|c| (c - hz).abs() <= MARGEN_CORTE_HZ)
    }

    fn origen(frecuencia: u32, bits: u32) -> Origen {
        Origen { frecuencia, canales: 2, tipo: TipoFuente::Entera { bits }, codec: "FLAC".into(), dsd: None, dop: false }
    }

    fn azar(semilla: u64) -> impl FnMut() -> f64 {
        let mut estado = semilla;
        move || {
            estado ^= estado << 13;
            estado ^= estado >> 7;
            estado ^= estado << 17;
            (estado >> 11) as f64 / (1u64 << 53) as f64 - 0.5
        }
    }

    /// Ruido de banda completa (o cortado en seco en `corte_hz`), con la
    /// inclinación de la música real, más el dither de `bits_dither` bits.
    fn ruido(frecuencia: u32, corte_hz: Option<f64>, bits_dither: u32, semilla: u64) -> Vec<f64> {
        let mut a = azar(semilla);
        let mut planificador = RealFftPlanner::<f64>::new();
        let (ida, vuelta) = (planificador.plan_fft_forward(FRAMES), planificador.plan_fft_inverse(FRAMES));
        let mut x: Vec<f64> = (0..FRAMES).map(|_| a()).collect();
        let mut espectro = ida.make_output_vec();
        ida.process(&mut x, &mut espectro).unwrap();
        for (i, c) in espectro.iter_mut().enumerate() {
            let hz = i as f64 * frecuencia as f64 / FRAMES as f64;
            let fuera = corte_hz.is_some_and(|c| hz > c);
            *c *= if fuera { 0.0 } else { 1.0 / (1.0 + hz / 1000.0).sqrt() };
        }
        espectro[0] = Complex::new(0.0, 0.0);
        vuelta.process(&mut espectro, &mut x).unwrap();
        let pico = x.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        let lsb = 2f64.powi(1 - bits_dither as i32);
        x.iter().map(|v| v / pico * NIVEL + (a() + a()) * lsb).collect()
    }

    /// Intercala y cuantiza a `bits` (enteros alineados a la izquierda).
    fn entero(l: &[f64], r: &[f64], bits: u32) -> Bloque {
        let paso = 2f64.powi(BITS_S32 as i32 - bits as i32);
        let cuantizar = |v: f64| ((v * ESCALA_PCM_I32 / paso).round() * paso).clamp(i32::MIN as f64, i32::MAX as f64) as i32;
        Bloque::Entero(l.iter().zip(r).flat_map(|(&a, &b)| [cuantizar(a), cuantizar(b)]).collect())
    }

    fn analizar_bloque(o: &Origen, b: &Bloque) -> Informe {
        let mut a = Acumulador::nuevo(o);
        a.alimentar(b);
        a.terminar(o).unwrap().0
    }

    /// Un canal que pasó por el AAC simulado, con `ruido_encima` sumado luego.
    fn por_un_codec(semilla: u64, ruido_encima: f64) -> Vec<f64> {
        let lineas = (CORTE_AAC_HZ / NYQUIST_CD_HZ * huella::LINEAS_MDCT as f64) as usize;
        let x: Vec<f32> = ruido(44_100, None, BITS_DITHER_CD, semilla).iter().map(|&v| v as f32).collect();
        let mut a = azar(semilla + 10);
        huella::por_un_codec_aac(&x, lineas).into_iter().map(|v| f64::from(v) + a() * ruido_encima).collect()
    }

    fn estereo(frecuencia: u32, corte_hz: Option<f64>, bits_dither: u32, bits: u32) -> Informe {
        let (l, r) = (ruido(frecuencia, corte_hz, bits_dither, 1), ruido(frecuencia, corte_hz, bits_dither, 2));
        analizar_bloque(&origen(frecuencia, bits), &entero(&l, &r, bits))
    }

    #[test]
    fn un_cd_de_verdad_es_autentico() {
        let i = estereo(44_100, None, BITS_DITHER_CD, 16);
        assert_eq!((i.veredicto, i.detectada, i.corte_hz, i.huella), (Veredicto::Autentico, Calidad::Cd, None, None));
        assert_eq!(i.bits_reales, Some(16));
        assert!(i.avisos.is_empty(), "{:?}", i.avisos);
    }

    #[test]
    fn lo_que_paso_por_un_codec_es_falso() {
        // Corte a 16 kHz y líneas flojas a cero: corte seco y huella de AAC.
        let i = analizar_bloque(&origen(44_100, 16), &entero(&por_un_codec(1, 0.0), &por_un_codec(2, 0.0), 16));
        assert_eq!((i.veredicto, i.detectada, i.perdida), (Veredicto::Falso, Calidad::ConPerdida, Some(Certeza::Segura)), "{i:?}");
        assert_eq!((i.forma, i.en_toda), (Some(Forma::Seco), Some(true)));
        assert_eq!(i.huella.map(|h| h.codec), Some(Codec::Aac));
        assert_eq!(i.kbps, None, "la tasa de MP3 no vale para un AAC");
        assert!(cerca_de(i.corte_hz, CORTE_AAC_HZ), "{:?}", i.corte_hz);
    }

    #[test]
    fn la_huella_con_un_muro_ruidoso_tambien_es_falso() {
        // Como antes, pero con ruido encima del corte (recortes o ruido sumado
        // tras el códec): el muro ya no es seco, pero corrobora la huella.
        let (l, r) = (por_un_codec(1, RUIDO_TRAS_CODEC), por_un_codec(2, RUIDO_TRAS_CODEC));
        let i = analizar_bloque(&origen(44_100, 16), &entero(&l, &r, 16));
        assert_eq!(i.forma, Some(Forma::ConRuido), "{i:?}");
        assert_eq!((i.veredicto, i.perdida), (Veredicto::Falso, Some(Certeza::Segura)), "{i:?}");
        assert_eq!(i.huella.map(|h| h.codec), Some(Codec::Aac));
    }

    #[test]
    fn un_corte_seco_sin_huella_queda_en_duda() {
        let i = estereo(44_100, Some(CORTE_MP3_128_HZ), BITS_DITHER_CD, 16);
        assert_eq!((i.veredicto, i.perdida, i.huella), (Veredicto::Dudoso, Some(Certeza::Posible), None), "{i:?}");
        assert_eq!((i.forma, i.en_toda, i.kbps), (Some(Forma::Seco), Some(true), Some(128)));
        assert!(cerca_de(i.corte_hz, CORTE_MP3_128_HZ), "{:?}", i.corte_hz);
    }

    #[test]
    fn una_banda_corta_con_ruido_encima_es_autentica() {
        // Como una cinta: la música acaba a 15 kHz, pero el siseo sigue.
        let siseo = |semilla| {
            let mut a = azar(semilla);
            let musica = ruido(44_100, Some(15_000.0), BITS_DITHER_CD, semilla);
            musica.iter().map(|v| v + a() * SISEO).collect::<Vec<_>>()
        };
        let i = analizar_bloque(&origen(44_100, 16), &entero(&siseo(1), &siseo(2), 16));
        assert_eq!((i.veredicto, i.perdida), (Veredicto::Autentico, None), "{i:?}");
        assert_ne!(i.forma, Some(Forma::Seco));
    }

    #[test]
    fn un_corte_de_mp3_a_320_sin_huella_queda_en_duda() {
        let i = estereo(44_100, Some(20_200.0), BITS_DITHER_CD, 16);
        assert_eq!((i.veredicto, i.perdida, i.kbps), (Veredicto::Dudoso, Some(Certeza::Posible), Some(TASA_MAXIMA_KBPS)), "{i:?}");
    }

    #[test]
    fn un_cd_subido_a_96_khz_es_falso() {
        // El dither del CD queda bajo su Nyquist: encima, silencio digital.
        let i = estereo(96_000, Some(21_000.0), BITS_S24, 24);
        assert_eq!((i.veredicto, i.desde_hz, i.perdida), (Veredicto::Falso, Some(44_100), None), "{i:?}");
    }

    #[test]
    fn un_hi_res_de_verdad_es_autentico() {
        let i = estereo(96_000, None, BITS_S24, 24);
        assert_eq!((i.veredicto, i.detectada, i.bits_reales), (Veredicto::Autentico, Calidad::HiRes, Some(24)), "{i:?}");
    }

    #[test]
    fn subir_de_96_a_192_khz_queda_en_duda() {
        let i = estereo(192_000, Some(46_000.0), BITS_S24, 24);
        assert_eq!((i.veredicto, i.desde_hz), (Veredicto::Dudoso, Some(96_000)), "{i:?}");
    }

    #[test]
    fn dieciseis_bits_rellenados_hasta_veinticuatro_es_falso() {
        let (l, r) = (ruido(44_100, None, BITS_DITHER_CD, 1), ruido(44_100, None, BITS_DITHER_CD, 2));
        let Bloque::Entero(v) = entero(&l, &r, 16) else { unreachable!() };
        let i = analizar_bloque(&origen(44_100, 24), &Bloque::Entero(v));
        assert_eq!((i.veredicto, i.bits_reales, i.detectada), (Veredicto::Falso, Some(16), Calidad::Cd));
    }

    #[test]
    fn dieciseis_bits_con_ruido_hasta_veinticuatro_es_falso() {
        // 16 bits y luego unos pocos pasos de 24 bits de ruido: se usan los 24.
        let (l, r) = (ruido(44_100, None, BITS_DITHER_CD, 1), ruido(44_100, None, BITS_DITHER_CD, 2));
        let Bloque::Entero(v) = entero(&l, &r, 16) else { unreachable!() };
        let mut a = azar(9);
        let paso_24 = 1i32 << (BITS_S32 - BITS_S24);
        let ruidoso = v.iter().map(|&m| m.saturating_add((a() * 8.0).round() as i32 * paso_24)).collect();
        let i = analizar_bloque(&origen(44_100, 24), &Bloque::Entero(ruidoso));
        assert_eq!((i.veredicto, i.bits_reales), (Veredicto::Falso, Some(16)), "{i:?}");
    }

    #[test]
    fn avisa_de_canales_raros_y_de_la_continua() {
        let l = ruido(44_100, None, BITS_DITHER_CD, 1);
        let r = ruido(44_100, None, BITS_DITHER_CD, 2);
        let menos: Vec<f64> = l.iter().map(|v| -v).collect();
        let cero = vec![0.0; l.len()];
        let o = origen(44_100, 16);
        let avisos = |a: &[f64], b: &[f64]| analizar_bloque(&o, &entero(a, b, 16)).avisos;
        assert_eq!(avisos(&l, &l), vec![Aviso::Mono]);
        assert_eq!(avisos(&l, &menos), vec![Aviso::Contrafase]);
        assert_eq!(avisos(&l, &cero), vec![Aviso::CanalMudo { canal: 1 }]);
        let desplazado: Vec<f64> = r.iter().map(|v| v + 0.003).collect();
        assert!(matches!(avisos(&l, &desplazado).as_slice(), [Aviso::Continua { .. }]));
    }

    #[test]
    fn un_mp3_es_lo_que_dice_ser() {
        let (l, r) = (ruido(44_100, Some(CORTE_MP3_128_HZ), BITS_DITHER_CD, 1), ruido(44_100, Some(CORTE_MP3_128_HZ), BITS_DITHER_CD, 2));
        let o = Origen { tipo: TipoFuente::Flotante { con_perdida: true }, codec: "MP3".into(), ..origen(44_100, 16) };
        let b = Bloque::Flotante(l.iter().zip(&r).flat_map(|(&a, &b)| [a, b]).collect());
        let i = analizar_bloque(&o, &b);
        assert_eq!((i.veredicto, i.declarada, i.detectada, i.bits), (Veredicto::Autentico, Calidad::ConPerdida, Calidad::ConPerdida, None));
        assert_eq!((i.perdida, i.huella), (None, None));
    }
}
