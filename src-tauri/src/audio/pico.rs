//! Preamp automático por pico real (§5.3): antes de que suene una pista con
//! el PEQ se mide su pico real (*true peak*, sobremuestreo 4x) **después**
//! del PEQ y el preamp se ajusta para que quede en −1 dBTP. Sin limitador.
//!
//! - **Medidor** (`MedidorPico`): interpolación 4x con un sinc de 32
//!   coeficientes por fase y ventana de Kaiser, más exacto que el filtro de
//!   48 coeficientes de la recomendación ITU-R BS.1770. Los tramos que no
//!   pueden superar el pico ya medido (cota exacta: suma de |coeficientes| ×
//!   máximo del tramo) no se interpolan.
//! - **Análisis** (`analizar`): decodifica la pista entera por trozos en
//!   paralelo; cada trozo empieza antes de su inicio el tiempo que tarda en
//!   asentarse el filtro más lento, para medir con el estado real.
//! - **Sonoridad** (EBU R128, `sonoridad.rs`): en la misma pasada se mide
//!   la sonoridad integrada de la pista con y sin la EQ, para la
//!   comparación A/B con el volumen igualado.
//! - **Caché** (`Almacen`): el resultado depende solo del archivo y de las
//!   bandas/curva, así que se guarda en disco y la segunda vez es inmediato.
//! - **Analizador**: hilo de fondo al que el motor pide pistas con tres
//!   prioridades (`Prioridad`): la que va a sonar ya, la que el usuario
//!   acaba de elegir en la biblioteca, y las siguientes de la cola por
//!   adelantado.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use super::decodificador::Decodificador;
use super::formato::{Bloque, ESCALA_PCM_I32};
use super::DB_AMPLITUD;
use super::peq::{self, Config, Peq};
use super::cadena::{Ajustes, Cadena};
use super::remuestreo::Fase;
use super::sonoridad::{Energias, MedidorSonoridad};

/// Pico real máximo después del PEQ con el preamp automático.
pub const OBJETIVO_DBTP: f64 = -1.0;
/// Pico real máximo de una fuente en coma flotante (MP3, AAC, Vorbis) que
/// suena sin PEQ (§3.2): se baja solo
/// lo justo para que ni las muestras ni los picos entre muestras pasen del
/// fondo de escala. Como el pico real incluye las muestras, la salida del
/// reproductor no recorta nunca.
pub const OBJETIVO_FUENTE_DBTP: f64 = 0.0;
/// Margen para el dither por debajo de `OBJETIVO_FUENTE_DBTP`.
const MARGEN_DITHER_DB: f64 = 0.001;

/// Coeficientes a cada lado del punto interpolado.
const MITAD: usize = 16;
const TAPS: usize = 2 * MITAD;
/// Sobremuestreo.
const FASES: usize = 4;
const BETA_KAISER: f64 = 8.0;
/// Serie de la función de Bessel: términos como mucho y fracción de la suma
/// a la que se corta.
const BESSEL_TERMINOS: u32 = 60;
const BESSEL_TOLERANCIA: f64 = 1e-17;
/// Pico mínimo al pasar a dB (evita log(0)).
const PICO_MIN: f64 = 1e-20;
/// Precalentamiento de cada trozo del análisis (lo que tarda en asentarse la
/// EQ, dentro de estos límites).
const CALENTAMIENTO_MIN_S: f64 = 0.2;
const CALENTAMIENTO_MAX_S: f64 = 30.0;
/// Hilos del análisis y duración mínima de cada trozo: por debajo, el
/// precalentamiento pesa más que lo que se gana en paralelo.
const HILOS_MAX: usize = 8;
const TROZO_MIN_S: f64 = 20.0;
/// Almacén de medidas: campos de cada línea (firma en hexadecimal).
const CAMPOS_ALMACEN: usize = 5;
const BASE_HEX: u32 = 16;
/// Parte del máximo que queda ocupada al olvidar lo más antiguo (en
/// cuartos): así no se reescribe el archivo con cada medida nueva.
const CUARTOS_TRAS_OLVIDAR: u64 = 3;
/// Fechas de modificación: los picos guardan nanosegundos; la biblioteca,
/// segundos.
const NANOS_POR_SEGUNDO: u128 = 1_000_000_000;
/// EQ distintas cuyas medidas de pista se guardan: las más recientes.
const FIRMAS_PISTAS_MAX: usize = 8;

/// Preamp (≤ 0 dB) que deja en `OBJETIVO_DBTP` una pista cuyo pico real
/// después del PEQ, sin preamp, es `pico_db`.
pub fn preamp_de_pico(pico_db: f64) -> f64 {
    (OBJETIVO_DBTP - pico_db).min(0.0) + 0.0
}

/// Atenuación (≤ 0 dB) que deja en `OBJETIVO_FUENTE_DBTP` una fuente cuyo
/// pico real es `pico_db`. Las que ya caben no se tocan.
pub fn atenuacion_de_pico(pico_db: f64) -> f64 {
    if pico_db <= OBJETIVO_FUENTE_DBTP {
        return 0.0;
    }
    // Una milésima de dB más (≈ 4 LSB a 16 bits, 1000 a 24): que el dither
    // de la salida tampoco toque el tope de escala.
    OBJETIVO_FUENTE_DBTP - MARGEN_DITHER_DB - pico_db
}

/// Configuración con la que se mide el pico real de la fuente tal como sale
/// del decodificador (sin PEQ). Siempre la misma, para que la caché sirva
/// sea cual sea el PEQ apagado o plano que haya.
pub fn config_fuente() -> Config {
    Config { activado: false, ..Default::default() }
}

/// Firma de `config_fuente()`.
pub fn firma_fuente() -> u64 {
    static F: OnceLock<u64> = OnceLock::new();
    *F.get_or_init(|| firma(&config_fuente()))
}

/// Conversión a la frecuencia de salida fija con la que se mide una pista:
/// el pico se mide en la señal **remuestreada**, tal como llega al DAC. No
/// basta con el pico real de la fuente: el filtro quita lo que hay por
/// encima de la nueva frecuencia de Nyquist y, en fase mínima o intermedia,
/// desplaza la fase cerca de ese corte; las dos cosas cambian la forma de
/// onda, y los picos pueden subir (medido con un master fuerte en 24/96 a
/// 44.1 kHz: +0.8 dBTP la fuente, +1.5 dBTP remuestreada en fase mínima).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Remuestreo {
    pub salida: u32,
    pub fase: Fase,
}

/// Firma de la medida con el PEQ `config` por la cadena `cadena`. Con la
/// cadena directa es la de siempre (`firma`): las medidas guardadas valen.
pub fn firma_cadena(config: &Config, cadena: Option<Ajustes>) -> u64 {
    let base = firma(config);
    match cadena.filter(|c| !c.directa() && config.activado) {
        None => base,
        Some(c) => {
            let mut h = DefaultHasher::new();
            base.hash(&mut h);
            "cadena".hash(&mut h);
            c.fija.hash(&mut h);
            // La fase solo cuenta si hay algún remuestreo.
            c.fase.hash(&mut h);
            (c.sobremuestreo && config.admite_sobremuestreo()).hash(&mut h);
            h.finish()
        }
    }
}

/// Firma del pico de la fuente remuestreada (sin PEQ).
pub fn firma_fuente_remuestreada(r: Remuestreo) -> u64 {
    let mut h = DefaultHasher::new();
    firma_fuente().hash(&mut h);
    "remuestreo".hash(&mut h);
    r.hash(&mut h);
    h.finish()
}

struct Interpolador {
    /// Coeficientes de las fases 1/4, 2/4 y 3/4 (la fase 0 es la muestra).
    h: [[f64; TAPS]; FASES - 1],
    /// Mayor suma de |coeficientes| de una fase: un punto interpolado nunca
    /// supera esto por el máximo de las muestras que usa.
    suma_abs: f64,
}

fn bessel_i0(x: f64) -> f64 {
    let mut suma = 1.0;
    let mut termino = 1.0;
    let y = x * x / 4.0;
    for k in 1..BESSEL_TERMINOS {
        termino *= y / (k * k) as f64;
        suma += termino;
        if termino < suma * BESSEL_TOLERANCIA {
            break;
        }
    }
    suma
}

fn interpolador() -> &'static Interpolador {
    static I: OnceLock<Interpolador> = OnceLock::new();
    I.get_or_init(|| {
        let mut h = [[0.0; TAPS]; FASES - 1];
        let mut suma_abs: f64 = 0.0;
        let ancho = MITAD as f64 + 0.5;
        for (k, fase) in h.iter_mut().enumerate() {
            let tau = (k + 1) as f64 / FASES as f64;
            for (i, c) in fase.iter_mut().enumerate() {
                // Muestra i = posición i − (MITAD − 1) respecto al punto m.
                let t = tau - (i as f64 - (MITAD as f64 - 1.0));
                let sinc = if t == 0.0 { 1.0 } else { (std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t) };
                let r = t / ancho;
                let ventana = bessel_i0(BETA_KAISER * (1.0 - r * r).max(0.0).sqrt()) / bessel_i0(BETA_KAISER);
                *c = sinc * ventana;
            }
            let suma: f64 = fase.iter().sum();
            for c in fase.iter_mut() {
                *c /= suma;
            }
            suma_abs = suma_abs.max(fase.iter().map(|c| c.abs()).sum());
        }
        Interpolador { h, suma_abs }
    })
}

/// Medidor de pico real con sobremuestreo 4x, para señal intercalada.
pub struct MedidorPico {
    canales: usize,
    /// Últimas `TAPS − 1` muestras de cada canal.
    colas: Vec<Vec<f64>>,
    /// Trabajo: cola + bloque de un canal.
    ext: Vec<f64>,
    pico: f64,
}

impl MedidorPico {
    pub fn new(canales: usize) -> Self {
        Self::con_piso(canales, 0.0)
    }

    /// Como `new`, partiendo de un pico lineal ya conocido (el de otras
    /// pistas del mismo álbum): lo que no puede superarlo no se interpola.
    pub fn con_piso(canales: usize, piso: f64) -> Self {
        let canales = canales.max(1);
        MedidorPico { canales, colas: vec![vec![0.0; TAPS - 1]; canales], ext: Vec::new(), pico: piso.max(0.0) }
    }

    /// Pico real lineal medido hasta ahora.
    pub fn pico(&self) -> f64 {
        self.pico
    }

    pub fn pico_db(&self) -> f64 {
        DB_AMPLITUD * self.pico.max(PICO_MIN).log10()
    }

    /// Mide `muestras`. Con `contar = false` solo alimenta la historia (el
    /// precalentamiento de un trozo, que se mide en el trozo anterior).
    pub fn medir(&mut self, muestras: &[f64], contar: bool) {
        let ip = interpolador();
        let n = muestras.len() / self.canales;
        if n == 0 {
            return;
        }
        for c in 0..self.canales {
            self.ext.clear();
            self.ext.extend_from_slice(&self.colas[c]);
            self.ext.extend(muestras[c..].iter().step_by(self.canales).take(n));
            if contar {
                let maximo = self.ext.iter().fold(0.0f64, |m, v| m.max(v.abs()));
                // Las muestras nuevas (las de la cola ya se contaron).
                let pico_muestras = self.ext[TAPS - 1..].iter().fold(0.0f64, |m, v| m.max(v.abs()));
                self.pico = self.pico.max(pico_muestras);
                // Solo se interpola si algún punto podría superar el pico.
                if maximo * ip.suma_abs > self.pico {
                    // Punto m entre ext[m] y ext[m+1]; usa ext[m+1−MITAD .. m+1+MITAD].
                    // Se interpolan los huecos cuyo último dato es nuevo.
                    for inicio in 0..n {
                        let ventana = &self.ext[inicio..inicio + TAPS];
                        for fase in &ip.h {
                            let mut y = 0.0;
                            for (a, b) in ventana.iter().zip(fase) {
                                y += a * b;
                            }
                            self.pico = self.pico.max(y.abs());
                        }
                    }
                }
            }
            let cola = &mut self.colas[c];
            let largo = self.ext.len();
            cola.copy_from_slice(&self.ext[largo - (TAPS - 1)..]);
        }
    }

    /// Cierra la medida: interpola los últimos huecos con ceros detrás.
    pub fn terminar(&mut self) {
        let ceros = vec![0.0; MITAD * self.canales];
        self.medir(&ceros, true);
    }
}

/// Lo que de la configuración cambia el pico después del PEQ: las bandas que
/// suenan y la curva gráfica (no el preamp, ni la medida de auriculares).
pub fn firma(config: &Config) -> u64 {
    let mut h = DefaultHasher::new();
    let activado = config.activado;
    activado.hash(&mut h);
    // El diseño analógico es el de siempre: no cambia las firmas guardadas.
    if config.filtros != Default::default() {
        config.filtros.hash(&mut h);
    }
    // Van en serie: el orden de las bandas no cambia el pico, así que tampoco
    // la firma (ordenarlas, o quitar una y ponerla en otro sitio).
    let mut bandas: Vec<&peq::Banda> = config.bandas.iter().filter(|b| activado && b.activa && b.ganancia_db != 0.0).collect();
    bandas.sort_by(|a, b| {
        a.frecuencia
            .total_cmp(&b.frecuencia)
            .then((a.tipo as u8).cmp(&(b.tipo as u8)))
            .then(a.ganancia_db.total_cmp(&b.ganancia_db))
            .then(a.q.total_cmp(&b.q))
    });
    for b in bandas {
        (b.tipo as u8).hash(&mut h);
        b.frecuencia.to_bits().hash(&mut h);
        b.ganancia_db.to_bits().hash(&mut h);
        b.q.to_bits().hash(&mut h);
    }
    if let Some(g) = config.grafica_efectiva() {
        g.interpolacion.hash(&mut h);
        for p in &g.puntos {
            p[0].to_bits().hash(&mut h);
            p[1].to_bits().hash(&mut h);
        }
    }
    h.finish()
}

/// Sonoridad integrada de una pista (EBU R128) sin y con la EQ.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sonoridad {
    /// Medida de antes de que existiera (caché antigua): hay que repetirla.
    SinMedir,
    /// Ningún bloque por encima de −70 LUFS.
    Silencio,
    /// LUFS de la fuente (sin EQ ni preamp) y después del PEQ (sin preamp).
    Lufs { seco: f64, eq: f64 },
}

impl Sonoridad {
    /// Cuánto sube la EQ (sin preamp) la sonoridad de la pista, en dB.
    pub fn diferencia(&self) -> Option<f64> {
        match *self {
            Sonoridad::Lufs { seco, eq } => Some(eq - seco),
            _ => None,
        }
    }
}

/// Resultado del análisis de una pista con una configuración.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Medicion {
    /// Pico real después del PEQ, sin preamp (dBTP).
    pub pico_db: f64,
    pub sonoridad: Sonoridad,
}

/// Pico real (dBTP) de la pista después del PEQ de `config`, sin preamp.
/// `cancelar` lo interrumpe (devuelve error).
pub fn analizar(ruta: &Path, config: &Config, cancelar: &AtomicBool) -> Result<f64, String> {
    analizar_todo(ruta, config, cancelar).map(|m| m.pico_db)
}

/// Pico real (dBTP) de la pista sin PEQ, remuestreada como en la salida.
pub fn analizar_remuestreada(ruta: &Path, r: Remuestreo, cancelar: &AtomicBool) -> Result<f64, String> {
    analizar_con(ruta, &config_fuente(), Some(r), cancelar).map(|m| m.pico_db)
}

/// El volumen de una pista tal como está en el archivo (EBU R128).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Volumen {
    /// Sonoridad integrada; `None` si es silencio.
    pub lufs: Option<f64>,
    /// Pico real (dBTP); `None` si es silencio digital.
    pub pico_db: Option<f64>,
    /// Rango de sonoridad (LU); `None` si es demasiado corta.
    pub rango: Option<f64>,
}

/// Mide la pista entera sin PEQ. `cancelar` lo interrumpe (devuelve error).
pub fn medir_volumen(ruta: &Path, cancelar: &AtomicBool) -> Result<Volumen, String> {
    let p = analizar_entera(ruta, &config_fuente(), None, Modo::completo(), cancelar)?;
    Ok(Volumen { lufs: p.seco.integrada(), pico_db: Some(p.pico_db).filter(|_| p.seco.hay_senal()), rango: p.seco.rango() })
}

/// Lo que mide un trozo: pico real y energía ponderada sin y con EQ.
struct Parcial {
    pico_db: f64,
    seco: Energias,
    eq: Energias,
}

/// Pico real después del PEQ y sonoridad con y sin EQ, de una pasada por
/// trozos en paralelo.
pub fn analizar_todo(ruta: &Path, config: &Config, cancelar: &AtomicBool) -> Result<Medicion, String> {
    analizar_con(ruta, config, None, cancelar)
}

/// Como `analizar_todo`, y con `remuestreo` el pico se mide después de
/// convertir a esa frecuencia (si la pista tiene otra).
pub fn analizar_con(ruta: &Path, config: &Config, remuestreo: Option<Remuestreo>, cancelar: &AtomicBool) -> Result<Medicion, String> {
    let via = remuestreo.map(|r| Ajustes { fija: Some(r.salida), fase: r.fase, sobremuestreo: false });
    analizar_via(ruta, config, via, cancelar)
}

/// Como `analizar_todo`, con la señal por la `cadena` de la salida.
pub fn analizar_cadena(ruta: &Path, config: &Config, cadena: Option<Ajustes>, cancelar: &AtomicBool) -> Result<Medicion, String> {
    analizar_via(ruta, config, cadena, cancelar)
}
/// Cómo llega la señal a la salida (`None`: directa, como sin PEQ).
type Via = Option<Ajustes>;

/// Cómo se mide una pista.
#[derive(Debug, Clone, Copy)]
struct Modo {
    /// Hilos como mucho (trozos de la pista en paralelo).
    hilos: usize,
    /// Medir también la sonoridad (la comparación A/B la necesita; el pico
    /// de un álbum, no).
    sonoridad: bool,
    /// Pico lineal del que se parte: los tramos que no pueden superarlo no
    /// se interpolan, y el resultado nunca baja de él.
    piso: f64,
}

impl Modo {
    /// Todo, con todos los hilos: la pista que va a sonar.
    fn completo() -> Self {
        let hilos = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, HILOS_MAX);
        Modo { hilos, sonoridad: true, piso: 0.0 }
    }
}

fn analizar_via(ruta: &Path, config: &Config, via: Via, cancelar: &AtomicBool) -> Result<Medicion, String> {
    analizar_modo(ruta, config, via, Modo::completo(), cancelar)
}

/// Pico real (dBTP) de la pista con el PEQ `config` por la `cadena` de la
/// salida, en un solo hilo y sin la sonoridad: lo que hace falta para el
/// pico de un álbum (`album.rs`). `piso_db` es el pico de lo ya medido del
/// álbum: lo que no puede superarlo no se interpola (la cota es exacta) y el
/// resultado nunca baja de él.
pub fn pico_para_album(ruta: &Path, config: &Config, cadena: Option<Ajustes>, piso_db: f64, cancelar: &AtomicBool) -> Result<f64, String> {
    // La misma vía que la medida de la pista (`pedir_cadena`).
    let via = cadena.filter(|c| !c.directa());
    let piso = if piso_db.is_finite() { 10f64.powf(piso_db / DB_AMPLITUD) } else { 0.0 };
    analizar_modo(ruta, config, via, Modo { hilos: 1, sonoridad: false, piso }, cancelar).map(|m| m.pico_db)
}

fn analizar_modo(ruta: &Path, config: &Config, via: Via, modo: Modo, cancelar: &AtomicBool) -> Result<Medicion, String> {
    let p = analizar_entera(ruta, config, via, modo, cancelar)?;
    let sonoridad = match (p.seco.integrada(), p.eq.integrada()) {
        (Some(seco), Some(eq)) => Sonoridad::Lufs { seco, eq },
        _ => Sonoridad::Silencio,
    };
    Ok(Medicion { pico_db: p.pico_db, sonoridad })
}

/// La pista entera, por trozos en paralelo y sumados.
fn analizar_entera(ruta: &Path, config: &Config, via: Via, modo: Modo, cancelar: &AtomicBool) -> Result<Parcial, String> {
    let remuestreo = via;
    let mut c = config.clone();
    c.preamp_auto = false;
    c.preamp_db = 0.0;
    let dec = Decodificador::abrir(ruta)?;
    let duracion = dec.duracion().unwrap_or(0.0);
    // El pasa-altos de la ponderación K también necesita asentarse.
    let calentamiento = c.asentamiento_s().clamp(CALENTAMIENTO_MIN_S, CALENTAMIENTO_MAX_S);
    let trozos = if duracion > 0.0 { ((duracion / TROZO_MIN_S) as usize).clamp(1, modo.hilos.max(1)) } else { 1 };
    let parciales: Vec<Result<Parcial, String>> = if trozos == 1 {
        vec![trozo(dec, &c, remuestreo, Tramo { inicio: 0.0, fin: None, calentamiento: 0.0 }, modo, cancelar)]
    } else {
        drop(dec);
        let paso = duracion / trozos as f64;
        std::thread::scope(|s| {
            let tareas: Vec<_> = (0..trozos)
                .map(|i| {
                    let c = &c;
                    s.spawn(move || {
                        let dec = Decodificador::abrir(ruta)?;
                        let inicio = i as f64 * paso;
                        let fin = (i + 1 < trozos).then(|| (i + 1) as f64 * paso);
                        trozo(dec, c, remuestreo, Tramo { inicio, fin, calentamiento }, modo, cancelar)
                    })
                })
                .collect();
            tareas.into_iter().map(|t| t.join().unwrap_or_else(|_| Err("El análisis falló".into()))).collect()
        })
    };
    let mut total = Parcial { pico_db: f64::NEG_INFINITY, seco: Energias::default(), eq: Energias::default() };
    for r in parciales {
        let p = r?;
        total.pico_db = total.pico_db.max(p.pico_db);
        total.seco.sumar(&p.seco);
        total.eq.sumar(&p.eq);
    }
    Ok(total)
}

/// Una etapa de la cadena a la frecuencia `r` que empezó en el frame `pos0`
/// de la pista: lleva la cuenta de sus frames para saber qué parte de cada
/// bloque cae entre dos instantes de la pista (en frames de la pista).
struct Cuenta {
    fs: f64,
    r: f64,
    pos0: i64,
    emitidos: i64,
}

impl Cuenta {
    fn new(fs: f64, r: u32, pos0: i64) -> Self {
        Cuenta { fs, r: r as f64, pos0, emitidos: 0 }
    }

    /// Primer frame de la etapa que suena en o después del frame `f` de la
    /// pista (relativo al comienzo del trozo).
    fn a_etapa(&self, f: i64) -> i64 {
        if self.r == self.fs { f - self.pos0 } else { ((f - self.pos0) as f64 * self.r / self.fs).ceil() as i64 }
    }

    /// Frame absoluto de la etapa donde empieza el trozo (para alinear los
    /// bloques de sonoridad de los trozos).
    fn inicio_absoluto(&self) -> i64 {
        (self.pos0 as i128 * self.r as i128 / self.fs as i128) as i64
    }

    /// Reparte un bloque de `n` frames: (antes de `desde`, de `desde` a
    /// `hasta`, el resto), en muestras intercaladas.
    fn partes(&mut self, n: usize, canales: usize, desde: i64, hasta: Option<i64>) -> (usize, usize) {
        let n = n as i64;
        let d = (self.a_etapa(desde) - self.emitidos).clamp(0, n);
        let h = hasta.map_or(n, |h| (self.a_etapa(h) - self.emitidos).clamp(0, n)).max(d);
        self.emitidos += n;
        (d as usize * canales, h as usize * canales)
    }
}

/// Lo que mide un trozo: de `inicio` a `fin` segundos (hasta el final si
/// `None`), empezando a procesar `calentamiento` segundos antes.
#[derive(Debug, Clone, Copy)]
struct Tramo {
    inicio: f64,
    fin: Option<f64>,
    calentamiento: f64,
}

/// Mide un `Tramo` de la pista. La señal sigue la misma cadena que en la
/// salida (`cadena::planificar`): subida, PEQ y bajada.
fn trozo(
    mut dec: Decodificador,
    config: &Config,
    via: Via,
    Tramo { inicio, fin, calentamiento }: Tramo,
    modo: Modo,
    cancelar: &AtomicBool,
) -> Result<Parcial, String> {
    peq::sin_denormales();
    let origen = dec.origen().clone();
    let fs = origen.frecuencia.max(1) as f64;
    let canales = origen.canales.max(1) as usize;
    let mut pos = if inicio > 0.0 { (dec.buscar((inicio - calentamiento).max(0.0))? * fs).round() as i64 } else { 0 };
    let desde = (inicio * fs).round() as i64;
    // La sonoridad, exactamente hasta el final del trozo (el siguiente
    // empieza ahí).
    let hasta_sonoridad = fin.map(|f| (f * fs).round() as i64);
    // Un poco más allá del final: el medidor necesita las muestras de
    // después para interpolar los últimos huecos.
    let hasta = fin.map(|f| (f * fs).round() as i64 + MITAD as i64);
    // La cadena de la salida: remuestreo antes y/o después del PEQ.
    let ajustes = via.unwrap_or_default();
    let plan = ajustes.planificar(origen.frecuencia, config);
    let mut cadena = Cadena::new(plan, origen.canales, ajustes.fase);
    let mut peq = Peq::new(config.clone());
    peq.formato(plan.peq, origen.canales);
    let pos0 = pos;
    // Las muestras de salida llegan con el retardo de los filtros (y lo que
    // retienen para su ventana): se decodifica algo más para medirlas.
    let decodificar_hasta = hasta.map(|h| h + cadena.retencion());
    let mut cuenta_peq = Cuenta::new(fs, plan.peq, pos0);
    let mut cuenta_salida = Cuenta::new(fs, plan.salida, pos0);
    let mut medidor = MedidorPico::con_piso(canales, modo.piso);
    let mut son_seco = MedidorSonoridad::new(origen.frecuencia, origen.canales, pos);
    let mut son_eq = MedidorSonoridad::new(plan.peq, origen.canales, cuenta_peq.inicio_absoluto());
    let mut v: Vec<f64> = Vec::new();
    let medir_tramos = |m: &mut dyn FnMut(&[f64], bool), x: &[f64], (d, h): (usize, usize)| {
        m(&x[..d], false);
        m(&x[d..h], true);
        m(&x[h..], false);
    };
    let mut terminado = false;
    loop {
        if cancelar.load(Ordering::Relaxed) {
            return Err("cancelado".into());
        }
        v.clear();
        match dec.siguiente()? {
            Some(Bloque::Entero(e)) => v.extend(e.iter().map(|&m| m as f64 / ESCALA_PCM_I32)),
            Some(Bloque::Flotante(f)) => v.extend_from_slice(&f),
            None => terminado = true,
        }
        let frames = (v.len() / canales) as i64;
        // Sonoridad sin EQ, a la frecuencia de la pista.
        let corte = (desde - pos).clamp(0, frames) as usize * canales;
        let fin_sonoridad = hasta_sonoridad.map_or(frames, |h| (h - pos).clamp(0, frames)) as usize * canales;
        if modo.sonoridad {
            medir_tramos(&mut |x, c| son_seco.medir(x, c), &v, (corte, fin_sonoridad.max(corte)));
        }
        pos += frames;
        // La cadena (al final, lo que retenían sus filtros): en el centro,
        // el PEQ y la sonoridad con EQ a su frecuencia; el pico, en lo que
        // llega a la salida.
        let centro = |x: &mut Vec<f64>| {
            if !peq.plano() {
                peq.procesar(x);
            }
            let tramos = cuenta_peq.partes(x.len() / canales, canales, desde, hasta_sonoridad);
            if modo.sonoridad {
                medir_tramos(&mut |m, c| son_eq.medir(m, c), x, tramos);
            }
        };
        if terminado {
            cadena.terminar(&mut v, centro);
        } else {
            cadena.procesar(&mut v, centro);
        }
        let tramos = cuenta_salida.partes(v.len() / canales, canales, desde, hasta);
        medir_tramos(&mut |x, c| medidor.medir(x, c), &v, tramos);
        if terminado {
            medidor.terminar();
            break;
        }
        if decodificar_hasta.is_some_and(|h| pos >= h) {
            break;
        }
    }
    Ok(Parcial { pico_db: medidor.pico_db(), seco: son_seco.into_energias(), eq: son_eq.into_energias() })
}

/// Caché en disco de picos medidos: `firma tamaño mtime medida ruta` por
/// línea, con `medida` = `pico|lufs_seco|lufs_eq` (`pico|-` si la pista es
/// silencio; solo `pico` en las líneas de antes de medir la sonoridad). Una
/// entrada vale mientras el archivo no cambie (tamaño y fecha). Las líneas
/// se añaden al final; una repetida sustituye a la de antes.
///
/// Limpieza (`compactar`, `limpiar`): se olvida lo más antiguo cuando el
/// archivo llega a su máximo (`limitar`, `cache.rs`), las medidas de las EQ más antiguas (quedan las
/// `FIRMAS_PISTAS_MAX` últimas) y, cuando se sabe qué hay en la biblioteca,
/// las pistas que ya no están o cambiaron desde que se midieron.
#[derive(Default)]
pub struct Almacen {
    archivo: Option<PathBuf>,
    entradas: HashMap<(PathBuf, u64), Guardada>,
    lineas: usize,
    /// Lo que ocupa el archivo y lo que puede ocupar (`None`: sin límite).
    bytes: u64,
    max_bytes: Option<u64>,
    /// Contador de lo guardado, para saber qué es lo más antiguo.
    orden: u64,
}

/// ¿Está la pista en la biblioteca con esta fecha de modificación (ns)?
pub type EnBiblioteca<'a> = &'a dyn Fn(&Path, u128) -> bool;

/// Una medida guardada, con la huella del archivo cuando se midió.
#[derive(Debug, Clone, Copy)]
struct Guardada {
    tamano: u64,
    mtime: u128,
    medicion: Medicion,
    orden: u64,
}

fn leer_medicion(texto: &str) -> Option<Medicion> {
    let mut partes = texto.split('|');
    let pico_db = partes.next()?.parse::<f64>().ok().filter(|p| p.is_finite())?;
    let sonoridad = match (partes.next(), partes.next()) {
        (None, _) => Sonoridad::SinMedir,
        (Some("-"), None) => Sonoridad::Silencio,
        (Some(a), Some(b)) => match (a.parse::<f64>(), b.parse::<f64>()) {
            (Ok(seco), Ok(eq)) if seco.is_finite() && eq.is_finite() => Sonoridad::Lufs { seco, eq },
            _ => Sonoridad::SinMedir,
        },
        _ => Sonoridad::SinMedir,
    };
    Some(Medicion { pico_db, sonoridad })
}

fn escribir_medicion(m: &Medicion) -> String {
    match m.sonoridad {
        Sonoridad::SinMedir => format!("{}", m.pico_db),
        Sonoridad::Silencio => format!("{}|-", m.pico_db),
        Sonoridad::Lufs { seco, eq } => format!("{}|{seco}|{eq}", m.pico_db),
    }
}

fn huella(ruta: &Path) -> Option<(u64, u128)> {
    // Pista de un ISO de SACD: la huella del ISO.
    let m = std::fs::metadata(super::sacd::archivo_real(ruta)).ok()?;
    let mtime = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some((m.len(), mtime))
}

fn linea_almacen(ruta: &Path, firma: u64, g: &Guardada) -> String {
    format!("{firma:016x}\t{}\t{}\t{}\t{}\n", g.tamano, g.mtime, escribir_medicion(&g.medicion), ruta.to_string_lossy())
}

impl Almacen {
    /// Cuánto puede ocupar el archivo.
    pub fn limitar(&mut self, max_bytes: u64) {
        self.max_bytes = Some(max_bytes);
        if self.lleno() {
            self.compactar();
        }
    }

    fn lleno(&self) -> bool {
        self.max_bytes.is_some_and(|m| self.bytes > m)
    }

    pub fn abrir(archivo: PathBuf) -> Self {
        // Lo que dejara a medias una reescritura interrumpida.
        let _ = std::fs::remove_file(archivo.with_extension("tmp"));
        let mut a = Almacen { archivo: Some(archivo.clone()), ..Default::default() };
        if let Ok(texto) = std::fs::read_to_string(&archivo) {
            a.bytes = texto.len() as u64;
            for linea in texto.lines() {
                let mut campos = linea.splitn(CAMPOS_ALMACEN, '\t');
                let (Some(f), Some(t), Some(m), Some(p), Some(r)) = (campos.next(), campos.next(), campos.next(), campos.next(), campos.next()) else {
                    continue;
                };
                let (Ok(f), Ok(tamano), Ok(mtime), Some(medicion)) = (u64::from_str_radix(f, BASE_HEX), t.parse(), m.parse(), leer_medicion(p)) else { continue };
                a.orden += 1;
                a.entradas.insert((PathBuf::from(r), f), Guardada { tamano, mtime, medicion, orden: a.orden });
                a.lineas += 1;
            }
        }
        a
    }

    /// Pico guardado para la pista y la configuración, si el archivo no ha
    /// cambiado desde que se midió.
    pub fn consultar(&self, ruta: &Path, firma: u64) -> Option<f64> {
        self.medicion(ruta, firma).map(|m| m.pico_db)
    }

    /// Todo lo medido de la pista con la configuración.
    pub fn medicion(&self, ruta: &Path, firma: u64) -> Option<Medicion> {
        let g = *self.entradas.get(&(ruta.to_path_buf(), firma))?;
        (huella(ruta)? == (g.tamano, g.mtime)).then_some(g.medicion)
    }

    pub fn guardar(&mut self, ruta: &Path, firma: u64, medicion: Medicion) {
        let Some((tamano, mtime)) = huella(ruta) else { return };
        self.orden += 1;
        let g = Guardada { tamano, mtime, medicion, orden: self.orden };
        self.entradas.insert((ruta.to_path_buf(), firma), g);
        let Some(archivo) = &self.archivo else { return };
        if ruta.to_string_lossy().contains('\n') {
            return;
        }
        if let Some(dir) = archivo.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(archivo) {
            let linea = linea_almacen(ruta, firma, &g);
            let _ = f.write_all(linea.as_bytes());
            self.lineas += 1;
            self.bytes += linea.len() as u64;
        }
        if self.lleno() {
            self.compactar();
        }
    }

    /// Limpieza: con `biblioteca` (¿está la pista en la biblioteca con esta
    /// fecha de modificación en ns?) olvida las pistas que ya no están o
    /// cambiaron, y siempre las medidas de las EQ más antiguas. Reescribe el
    /// archivo solo si quitó algo (o tenía líneas repetidas).
    pub fn limpiar(&mut self, biblioteca: Option<EnBiblioteca<'_>>) {
        let antes = self.entradas.len();
        if let Some(esta) = biblioteca {
            self.entradas.retain(|(ruta, _), g| esta(ruta, g.mtime));
        }
        let mut ultima: HashMap<u64, u64> = HashMap::new();
        for ((_, firma), g) in &self.entradas {
            let u = ultima.entry(*firma).or_insert(0);
            *u = (*u).max(g.orden);
        }
        if ultima.len() > FIRMAS_PISTAS_MAX {
            let mut firmas: Vec<(u64, u64)> = ultima.into_iter().collect();
            firmas.sort_by_key(|&(_, orden)| std::cmp::Reverse(orden));
            let quedan: std::collections::HashSet<u64> = firmas.iter().take(FIRMAS_PISTAS_MAX).map(|&(f, _)| f).collect();
            self.entradas.retain(|(_, f), _| quedan.contains(f));
        }
        if self.entradas.len() != antes || self.lineas != self.entradas.len() {
            self.compactar();
        }
    }

    /// Reescribe el archivo sin duplicados (y sin lo más antiguo si se pasa).
    fn compactar(&mut self) {
        let mut v: Vec<(&(PathBuf, u64), &Guardada)> = self.entradas.iter().collect();
        v.sort_by_key(|(_, g)| g.orden);
        let lineas: Vec<String> = v.iter().map(|((r, f), g)| linea_almacen(r, *f, g)).collect();
        let mut total: u64 = lineas.iter().map(|l| l.len() as u64).sum();
        let mut sobran = 0;
        if let Some(max) = self.max_bytes.filter(|&m| total > m) {
            let queda = max / 4 * CUARTOS_TRAS_OLVIDAR;
            while total > queda {
                total -= lineas[sobran].len() as u64;
                sobran += 1;
            }
        }
        let viejas: Vec<(PathBuf, u64)> = v[..sobran].iter().map(|(k, _)| (*k).clone()).collect();
        let texto = lineas[sobran..].concat();
        for k in &viejas {
            self.entradas.remove(k);
        }
        let Some(archivo) = &self.archivo else { return };
        let tmp = archivo.with_extension("tmp");
        if std::fs::write(&tmp, texto).is_ok() && std::fs::rename(&tmp, archivo).is_ok() {
            self.lineas = self.entradas.len();
            self.bytes = total;
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

type Clave = (PathBuf, u64);

/// Con qué prioridad se mide una pista.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prioridad {
    /// La que va a sonar ahora: pasa delante y cancela lo que se esté
    /// midiendo (que vuelve a la cola si sigue sirviendo).
    Urgente,
    /// La que el usuario acaba de elegir en la biblioteca (y la de detrás):
    /// delante de lo de fondo, sin cancelar nada.
    Elegida,
    /// Las siguientes de la cola: al final, por orden.
    Fondo,
}

/// Una medida pedida.
#[derive(Clone)]
struct Pedido {
    clave: Clave,
    config: Config,
    via: Via,
    prioridad: Prioridad,
}

struct Trabajo {
    clave: Clave,
    config: Config,
    via: Via,
    cancelar: Arc<AtomicBool>,
}

/// Resultado de un análisis.
pub struct Medido {
    pub ruta: PathBuf,
    pub firma: u64,
    pub pico_db: f64,
    pub sonoridad: Sonoridad,
}

/// Analizador en segundo plano con caché. Lo usa el hilo del motor; hace
/// un análisis cada vez (cada uno ya usa varios núcleos).
pub struct Analizador {
    almacen: Almacen,
    tx: Sender<Trabajo>,
    rx: Receiver<(Clave, Result<Medicion, String>)>,
    en_curso: Option<(Pedido, Arc<AtomicBool>)>,
    cola: VecDeque<Pedido>,
    /// Último preamp medido con cada firma (de cualquier pista): sirve de
    /// estimación mientras se mide una pista nueva.
    ultimo: HashMap<u64, f64>,
    /// Última diferencia de sonoridad con y sin EQ medida con cada firma:
    /// estimación para la comparación A/B mientras se mide una pista nueva.
    ultima_diferencia: HashMap<u64, f64>,
    /// Lo que llegó mientras se esperaba una medida (`esperar`): lo da el
    /// siguiente `recibir`, como si llegara entonces.
    aparte: Vec<Medido>,
}

impl Default for Analizador {
    fn default() -> Self {
        Self::new()
    }
}

impl Analizador {
    pub fn new() -> Self {
        let (tx, rx_trabajo) = mpsc::channel::<Trabajo>();
        let (tx_res, rx) = mpsc::channel();
        let _ = std::thread::Builder::new().name("pico-real".into()).spawn(move || {
            peq::sin_denormales();
            for t in rx_trabajo {
                let r = if t.cancelar.load(Ordering::Relaxed) {
                    Err("cancelado".into())
                } else {
                    analizar_via(&t.clave.0, &t.config, t.via, &t.cancelar)
                };
                if tx_res.send((t.clave, r)).is_err() {
                    break;
                }
            }
        });
        Analizador {
            almacen: Almacen::default(),
            tx,
            rx,
            en_curso: None,
            cola: VecDeque::new(),
            ultimo: HashMap::new(),
            ultima_diferencia: HashMap::new(),
            aparte: Vec::new(),
        }
    }

    pub fn abrir_almacen(&mut self, archivo: PathBuf) {
        let max = self.almacen.max_bytes;
        self.almacen = Almacen::abrir(archivo);
        if let Some(max) = max {
            self.almacen.limitar(max);
        }
    }

    /// Cuánto puede ocupar el archivo de los picos de pista.
    pub fn limitar_almacen(&mut self, max_bytes: u64) {
        self.almacen.limitar(max_bytes);
    }

    /// Limpia los picos de pista guardados (`Almacen::limpiar`): con la
    /// biblioteca leída, fuera las pistas que no están o cambiaron desde que
    /// se midieron (otra fecha de modificación).
    pub fn limpiar_almacen(&mut self, biblioteca: Option<&super::album::Albumes>) {
        match biblioteca.filter(|b| !b.is_empty()) {
            Some(b) => {
                let esta = |ruta: &Path, mtime_ns: u128| b.mtime(ruta).is_some_and(|s| (mtime_ns / NANOS_POR_SEGUNDO) as i64 == s);
                self.almacen.limpiar(Some(&esta));
            }
            None => self.almacen.limpiar(None),
        }
    }

    /// Pico ya conocido (caché) de la pista con esta firma.
    pub fn consultar(&mut self, ruta: &Path, firma: u64) -> Option<f64> {
        let p = self.almacen.consultar(ruta, firma)?;
        self.ultimo.insert(firma, preamp_de_pico(p));
        Some(p)
    }

    /// Sonoridad ya medida (caché) de la pista con esta firma.
    pub fn sonoridad(&mut self, ruta: &Path, firma: u64) -> Option<Sonoridad> {
        let s = self.almacen.medicion(ruta, firma)?.sonoridad;
        if let Some(d) = s.diferencia() {
            self.ultima_diferencia.insert(firma, d);
        }
        Some(s)
    }

    /// Diferencia de sonoridad con y sin EQ medida en la última pista con
    /// esta firma (estimación mientras se mide la que suena).
    pub fn diferencia_estimada(&self, firma: u64) -> Option<f64> {
        self.ultima_diferencia.get(&firma).copied()
    }

    /// ¿Ya está todo medido (pico y sonoridad) para la pista y la firma?
    fn completa(&self, ruta: &Path, firma: u64) -> bool {
        self.almacen.medicion(ruta, firma).is_some_and(|m| m.sonoridad != Sonoridad::SinMedir)
    }

    /// Preamp estimado para una firma mientras no hay medida de la pista:
    /// el último medido con esa misma configuración, si lo hay.
    pub fn estimado(&self, firma: u64) -> Option<f64> {
        self.ultimo.get(&firma).copied()
    }

    /// ¿Se está midiendo (o está en cola) esta pista con esta firma?
    pub fn pendiente(&self, ruta: &Path, firma: u64) -> bool {
        let es = |c: &Clave| c.0 == ruta && c.1 == firma;
        self.en_curso.as_ref().is_some_and(|(p, _)| es(&p.clave)) || self.cola.iter().any(|p| es(&p.clave))
    }

    /// ¿Se está midiendo ahora mismo esta pista con esta firma?
    pub fn midiendo(&self, ruta: &Path, firma: u64) -> bool {
        self.en_curso.as_ref().is_some_and(|(p, _)| p.clave.0 == ruta && p.clave.1 == firma)
    }

    /// Pistas en cola o en curso (para las pruebas y el diagnóstico).
    pub fn pendientes(&self) -> usize {
        self.cola.len() + self.en_curso.is_some() as usize
    }

    /// Olvida lo pedido para la selección anterior de la biblioteca que aún
    /// no ha empezado (el usuario eligió otra pista).
    pub fn olvidar_elegidas(&mut self) {
        self.cola.retain(|p| p.prioridad != Prioridad::Elegida);
    }

    /// Pide medir una pista. `urgente`: pasa delante y cancela lo que se
    /// esté midiendo si es otra cosa (la pista que va a sonar no espera a
    /// la siguiente de la cola).
    pub fn pedir(&mut self, ruta: &Path, config: &Config, urgente: bool) {
        self.pedir_con(ruta, config, None, if urgente { Prioridad::Urgente } else { Prioridad::Fondo });
    }

    /// Como `pedir`, por la cadena de la salida.
    pub fn pedir_en(&mut self, ruta: &Path, config: &Config, cadena: Option<Ajustes>, urgente: bool) {
        self.pedir_cadena(ruta, config, cadena, if urgente { Prioridad::Urgente } else { Prioridad::Fondo });
    }

    /// Pide medir una pista con la prioridad dada. Con `remuestreo`, el pico
    /// de la fuente (sin PEQ) remuestreada como en la salida.
    pub fn pedir_con(&mut self, ruta: &Path, config: &Config, remuestreo: Option<Remuestreo>, prioridad: Prioridad) {
        let firma = match remuestreo {
            Some(r) => firma_fuente_remuestreada(r),
            None => firma(config),
        };
        self.pedir_via(ruta, config, firma, remuestreo.map(|r| Ajustes { fija: Some(r.salida), fase: r.fase, sobremuestreo: false }), prioridad);
    }

    /// Pide medir una pista con el PEQ `config` por la cadena de la salida
    /// (frecuencia fija y sobremuestreo). Firma: `firma_cadena`.
    pub fn pedir_cadena(&mut self, ruta: &Path, config: &Config, cadena: Option<Ajustes>, prioridad: Prioridad) {
        let firma = firma_cadena(config, cadena);
        let via = cadena.filter(|c| !c.directa());
        self.pedir_via(ruta, config, firma, via, prioridad);
    }

    fn pedir_via(&mut self, ruta: &Path, config: &Config, firma: u64, via: Via, prioridad: Prioridad) {
        let clave = (ruta.to_path_buf(), firma);
        if self.completa(&clave.0, clave.1) {
            return;
        }
        if let Some((p, _)) = &mut self.en_curso {
            if p.clave == clave {
                // Ya se está midiendo: como mucho sube de prioridad (para
                // no cancelarla si llega otra urgente).
                if prioridad == Prioridad::Urgente {
                    p.prioridad = Prioridad::Urgente;
                }
                return;
            }
        }
        // Si ya estaba en cola con más prioridad, la conserva.
        let antes = self.cola.iter().position(|p| p.clave == clave).map(|i| self.cola.remove(i).unwrap().prioridad);
        let prioridad = match antes {
            Some(a) if (a as u8) < (prioridad as u8) => a,
            _ => prioridad,
        };
        let pedido = Pedido { clave, config: config.clone(), via, prioridad };
        match prioridad {
            Prioridad::Urgente => {
                // Lo que se esté midiendo se cancela; si es de la misma
                // configuración (la pista siguiente, una elegida) vuelve a la
                // cola detrás de esta, para no perderla.
                let mut devuelta = None;
                if let Some((p, cancelar)) = &self.en_curso {
                    if p.prioridad != Prioridad::Urgente {
                        cancelar.store(true, Ordering::Relaxed);
                        if p.clave.1 == pedido.clave.1 {
                            devuelta = Some(p.clone());
                        }
                    }
                }
                // Lo que había en cola deja de interesar si la configuración
                // cambió; se queda solo lo de la firma nueva.
                let firma = pedido.clave.1;
                self.cola.retain(|p| p.clave.1 == firma);
                let delante = self.cola.iter().take_while(|p| p.prioridad == Prioridad::Urgente).count();
                self.cola.insert(delante, pedido);
                if let Some(d) = devuelta {
                    self.cola.insert(delante + 1, d);
                }
            }
            Prioridad::Elegida => {
                let delante = self.cola.iter().take_while(|p| p.prioridad != Prioridad::Fondo).count();
                self.cola.insert(delante, pedido);
            }
            Prioridad::Fondo => self.cola.push_back(pedido),
        }
        self.despachar();
    }

    /// Olvida lo pendiente (p. ej. al detener) y cancela lo que esté en curso.
    pub fn cancelar_todo(&mut self) {
        self.cola.clear();
        if let Some((_, c)) = &self.en_curso {
            c.store(true, Ordering::Relaxed);
        }
    }

    fn despachar(&mut self) {
        if self.en_curso.is_some() {
            return;
        }
        while let Some(p) = self.cola.pop_front() {
            // Pudo quedar medida mientras esperaba (otra petición igual).
            if self.completa(&p.clave.0, p.clave.1) {
                continue;
            }
            let cancelar = Arc::new(AtomicBool::new(false));
            let trabajo = Trabajo { clave: p.clave.clone(), config: p.config.clone(), via: p.via, cancelar: cancelar.clone() };
            if self.tx.send(trabajo).is_ok() {
                self.en_curso = Some((p, cancelar));
            }
            return;
        }
    }

    fn anotar(&mut self, clave: Clave, r: Result<Medicion, String>) -> Option<Medido> {
        // Solo hay una en curso; si se canceló y se volvió a pedir, la copia
        // espera en la cola.
        if self.en_curso.as_ref().is_some_and(|(p, _)| p.clave == clave) {
            self.en_curso = None;
        }
        self.despachar();
        match r {
            Ok(m) if m.pico_db.is_finite() => {
                self.almacen.guardar(&clave.0, clave.1, m);
                self.ultimo.insert(clave.1, preamp_de_pico(m.pico_db));
                if let Some(d) = m.sonoridad.diferencia() {
                    self.ultima_diferencia.insert(clave.1, d);
                }
                Some(Medido { ruta: clave.0, firma: clave.1, pico_db: m.pico_db, sonoridad: m.sonoridad })
            }
            Ok(_) => None,
            Err(e) => {
                if e != "cancelado" {
                    eprintln!("pico real: {}: {e}", clave.0.display());
                }
                None
            }
        }
    }

    /// Resultados que han llegado (sin esperar).
    pub fn recibir(&mut self) -> Vec<Medido> {
        let mut v = std::mem::take(&mut self.aparte);
        while let Ok((clave, r)) = self.rx.try_recv() {
            v.extend(self.anotar(clave, r));
        }
        v
    }

    /// Espera, como mucho `tope`, a que esté medida la pista con esta firma
    /// (pedida antes). Lo que llegue mientras queda para `recibir`.
    /// `None`: no se llegó a medir (tardó más, falló o no estaba pedida).
    pub fn esperar(&mut self, ruta: &Path, firma: u64, tope: Duration) -> Option<f64> {
        let hasta = Instant::now() + tope;
        loop {
            if let Some(p) = self.consultar(ruta, firma) {
                return Some(p);
            }
            if !self.pendiente(ruta, firma) {
                return None;
            }
            let (clave, r) = self.rx.recv_timeout(hasta.checked_duration_since(Instant::now())?).ok()?;
            if let Some(m) = self.anotar(clave, r) {
                self.aparte.push(m);
            }
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use std::f64::consts::PI;

    const TOLERANCIA_DB: f64 = 0.01;
    const PICO_PRUEBA: f64 = 0.99;

    fn normalizar_pico(x: &mut [f64]) {
        let pico = x.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        assert!(pico > 0.0);
        let factor = PICO_PRUEBA / pico;
        x.iter_mut().for_each(|v| *v *= factor);
    }

    /// Una senoidal a fs/4 con fase de 45° tiene las muestras en ±0.707 del
    /// pico: el pico de muestra se queda 3 dB corto; el real, no.
    #[test]
    fn mide_el_pico_entre_muestras() {
        let mut m = MedidorPico::new(1);
        let x: Vec<f64> = (0..4096).map(|i| (PI / 2.0 * i as f64 + PI / 4.0).sin()).collect();
        let pico_muestras = x.iter().fold(0.0f64, |a, v| a.max(v.abs()));
        assert!((20.0 * pico_muestras.log10() + 3.01).abs() < TOLERANCIA_DB);
        // El arranque brusco (ceros antes) sí tiene picos de Gibbs reales:
        // se mide a partir de la muestra 1000.
        m.medir(&x[..1000], false);
        m.medir(&x[1000..], true);
        assert!(m.pico_db().abs() < TOLERANCIA_DB, "pico real {} dB", m.pico_db());
        // Un tono cerca de Nyquist (0.45·fs): con 4x el punto más alto puede
        // caer entre dos interpolados; el error máximo teórico es 1 −
        // cos(π·0.45/4) = 0.55 dB (lo mismo que admite BS.1770).
        for fase in [0.0, 0.3, 1.1] {
            let mut m = MedidorPico::new(2);
            let x: Vec<f64> = (0..8192).flat_map(|i| {
                let v = 0.5 * (2.0 * PI * 0.45 * i as f64 + fase).sin();
                [v, -v]
            }).collect();
            m.medir(&x[..2000], false);
            m.medir(&x[2000..], true);
            let error = m.pico_db() - 20.0 * 0.5f64.log10();
            assert!(error <= 0.01 && error > -0.56, "{}", m.pico_db());
        }
    }

    /// Medir por bloques de cualquier tamaño da lo mismo que de una vez.
    #[test]
    fn no_depende_del_troceo() {
        let x: Vec<f64> = (0..20_000).map(|i| ((i * 7919) % 2003) as f64 / 1001.5 - 1.0).collect();
        let mut a = MedidorPico::new(2);
        a.medir(&x, true);
        let mut b = MedidorPico::new(2);
        for t in x.chunks(126) {
            b.medir(t, true);
        }
        assert_eq!(a.pico(), b.pico());
        assert!(a.pico() >= 1.0);
    }

    /// WAV de 16 bits estéreo en un directorio temporal.
    fn wav(nombre: &str, fs: u32, muestras: &[f64]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pico-pruebas-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ruta = dir.join(nombre);
        let datos: Vec<u8> = muestras.iter().flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes()).collect();
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + datos.len() as u32).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&fs.to_le_bytes());
        b.extend_from_slice(&(fs * 4).to_le_bytes());
        b.extend_from_slice(&4u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(datos.len() as u32).to_le_bytes());
        b.extend_from_slice(&datos);
        std::fs::write(&ruta, b).unwrap();
        ruta
    }

    /// Procesa la pista de corrido con `preamp_db` y mide el pico real.
    fn de_corrido(ruta: &Path, config: &Config, preamp_db: f64) -> f64 {
        let mut c = config.clone();
        c.preamp_auto = false;
        c.preamp_db = preamp_db;
        let mut dec = Decodificador::abrir(ruta).unwrap();
        let o = dec.origen().clone();
        let mut p = Peq::new(c);
        p.formato(o.frecuencia, o.canales);
        let mut m = MedidorPico::new(o.canales as usize);
        while let Some(b) = dec.siguiente().unwrap() {
            let mut v: Vec<f64> = match b {
                Bloque::Entero(e) => e.iter().map(|&x| x as f64 / ESCALA_PCM_I32).collect(),
                Bloque::Flotante(f) => f,
            };
            p.procesar(&mut v);
            m.medir(&v, true);
        }
        m.terminar();
        m.pico_db()
    }

    fn banda(tipo: super::super::peq::Tipo, f: f64, g: f64, q: f64) -> super::super::peq::Banda {
        super::super::peq::Banda { id: 0, tipo, frecuencia: f, ganancia_db: g, q, activa: true }
    }

    /// Hallazgos 1 y 3 (§5.4: «≤ −1 dBTP con el preamp automático»): el
    /// análisis por trozos en paralelo da el mismo pico que procesar la
    /// pista entera de corrido, y con el preamp resultante la salida queda
    /// en −1 dBTP.
    #[test]
    fn el_preamp_deja_la_salida_en_menos_1_dbtp() {
        use super::super::peq::Tipo;
        let fs = 44_100;
        // 50 s de «música»: graves con pulsación y ruido, al límite.
        let mut semilla = 7u64;
        let mut x: Vec<f64> = (0..fs as usize * 50)
            .flat_map(|i| {
                let ruido = crate::audio::ruido_prueba::muestra(&mut semilla);
                let t = i as f64 / fs as f64;
                let v = 0.5 * (2.0 * PI * 55.0 * t).sin() * (0.6 + 0.4 * (2.0 * PI * 0.7 * t).sin()) + 0.3 * ruido;
                [v, 0.9 * v]
            })
            .collect();
        normalizar_pico(&mut x);
        let ruta = wav("musica.wav", fs, &x);
        let c = Config {
            bandas: vec![banda(Tipo::Graves, 40.0, 9.0, 0.7), banda(Tipo::Campana, 3000.0, 4.0, 2.0), banda(Tipo::Agudos, 9000.0, -3.0, 0.7)],
            ..Config::default()
        };
        let medido = analizar(&ruta, &c, &AtomicBool::new(false)).unwrap();
        let referencia = de_corrido(&ruta, &c, 0.0);
        assert!((medido - referencia).abs() < TOLERANCIA_DB, "por trozos {medido} dBTP, de corrido {referencia} dBTP");
        let preamp = preamp_de_pico(medido);
        assert!(preamp < -1.0);
        let salida = de_corrido(&ruta, &c, preamp);
        assert!((salida - OBJETIVO_DBTP).abs() < TOLERANCIA_DB, "salida {salida} dBTP");
        // La cota de antes bajaba mucho más de lo necesario.
        assert!(c.preamp_efectivo(fs as f64) < preamp - 1.0);
        // La sonoridad por trozos es la de una pasada, con y sin EQ.
        let m = analizar_todo(&ruta, &c, &AtomicBool::new(false)).unwrap();
        let (seco, eq) = sonoridad_de_corrido(&ruta, &c);
        let Sonoridad::Lufs { seco: s, eq: e } = m.sonoridad else { panic!("{:?}", m.sonoridad) };
        assert!((s - seco).abs() < TOLERANCIA_DB && (e - eq).abs() < TOLERANCIA_DB, "por trozos {s}/{e}, de corrido {seco}/{eq}");
        // Graves +9 dB: la EQ sube la sonoridad.
        assert!(e - s > 1.0, "{s} {e}");
    }

    fn sonoridad_de_corrido(ruta: &Path, config: &Config) -> (f64, f64) {
        let mut dec = Decodificador::abrir(ruta).unwrap();
        let o = dec.origen().clone();
        let mut p = Peq::new(Config { preamp_auto: false, preamp_db: 0.0, ..config.clone() });
        p.formato(o.frecuencia, o.canales);
        let mut seco = MedidorSonoridad::new(o.frecuencia, o.canales, 0);
        let mut eq = MedidorSonoridad::new(o.frecuencia, o.canales, 0);
        while let Some(b) = dec.siguiente().unwrap() {
            let mut v: Vec<f64> = match b {
                Bloque::Entero(e) => e.iter().map(|&x| x as f64 / ESCALA_PCM_I32).collect(),
                Bloque::Flotante(f) => f,
            };
            seco.medir(&v, true);
            p.procesar(&mut v);
            eq.medir(&v, true);
        }
        (seco.energias().integrada().unwrap(), eq.energias().integrada().unwrap())
    }

    /// Hallazgo 3: con solo cortes el pico también puede subir (la fase
    /// cambia la forma de onda). Antes «Auto» dejaba 0 dB y recortaba.
    #[test]
    fn con_solo_cortes_tambien_evita_el_recorte() {
        use super::super::peq::Tipo;
        let fs = 44_100;
        // Onda cuadrada de banda limitada a 60 Hz, al límite.
        let mut x: Vec<f64> = (0..fs as usize * 8)
            .flat_map(|i| {
                let t = i as f64 / fs as f64;
                let v: f64 = (0..60).map(|k| {
                    let n = (2 * k + 1) as f64;
                    (2.0 * PI * 60.0 * n * t).sin() / n
                }).sum();
                [v, v]
            })
            .collect();
        normalizar_pico(&mut x);
        let ruta = wav("cuadrada.wav", fs, &x);
        let c = Config {
            bandas: vec![banda(Tipo::Graves, 105.0, -6.0, 0.7)],
            ..Config::default()
        };
        assert_eq!(c.preamp_efectivo(fs as f64), 0.0, "la cota de antes no bajaba nada");
        let sin_preamp = de_corrido(&ruta, &c, 0.0);
        assert!(sin_preamp > 0.0, "el corte sube el pico: {sin_preamp} dBTP");
        let preamp = preamp_de_pico(analizar(&ruta, &c, &AtomicBool::new(false)).unwrap());
        let salida = de_corrido(&ruta, &c, preamp);
        assert!(salida <= OBJETIVO_DBTP + TOLERANCIA_DB, "salida {salida} dBTP con preamp {preamp} dB");
    }

    #[test]
    fn la_cache_sobrevive_y_caduca_si_cambia_el_archivo() {
        let ruta = wav("cache.wav", 8000, &[0.1, -0.1, 0.2, -0.2]);
        let archivo = ruta.with_file_name("picos.txt");
        let _ = std::fs::remove_file(&archivo);
        let mut a = Almacen::abrir(archivo.clone());
        a.guardar(&ruta, 42, Medicion { pico_db: 3.25, sonoridad: Sonoridad::Lufs { seco: -9.5, eq: -7.25 } });
        a.guardar(&ruta, 44, Medicion { pico_db: -200.0, sonoridad: Sonoridad::Silencio });
        // Una línea de antes de medir la sonoridad: vale el pico.
        let mut f = std::fs::OpenOptions::new().append(true).open(&archivo).unwrap();
        writeln!(f, "{:016x}\t{}\t{}\t-2.5\t{}", 45, huella(&ruta).unwrap().0, huella(&ruta).unwrap().1, ruta.display()).unwrap();
        let b = Almacen::abrir(archivo.clone());
        assert_eq!(b.consultar(&ruta, 42), Some(3.25));
        assert_eq!(b.medicion(&ruta, 42).unwrap().sonoridad, Sonoridad::Lufs { seco: -9.5, eq: -7.25 });
        assert_eq!(b.medicion(&ruta, 44).unwrap().sonoridad, Sonoridad::Silencio);
        assert_eq!(b.medicion(&ruta, 45), Some(Medicion { pico_db: -2.5, sonoridad: Sonoridad::SinMedir }));
        assert_eq!(b.consultar(&ruta, 43), None);
        // Otro contenido (otro tamaño): la medida ya no vale.
        wav("cache.wav", 8000, &[0.1, -0.1, 0.2, -0.2, 0.3, 0.3]);
        assert_eq!(Almacen::abrir(archivo).consultar(&ruta, 42), None);
    }

    #[test]
    fn el_almacen_no_pasa_de_su_maximo_y_olvida_lo_mas_antiguo() {
        let dir = std::env::temp_dir().join(format!("almacen-maximo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (pista, archivo) = (dir.join("a.flac"), dir.join("picos.txt"));
        std::fs::write(&pista, b"x").unwrap();
        let mut a = Almacen::abrir(archivo.clone());
        const MAXIMO: u64 = 2000;
        a.limitar(MAXIMO);
        for firma in 0..100 {
            a.guardar(&pista, firma, Medicion { pico_db: -1.0, sonoridad: Sonoridad::SinMedir });
            assert!(std::fs::metadata(&archivo).unwrap().len() <= MAXIMO);
            assert_eq!(a.bytes, std::fs::metadata(&archivo).unwrap().len());
        }
        assert_eq!(a.consultar(&pista, 0), None);
        assert_eq!(a.consultar(&pista, 99), Some(-1.0));
        assert_eq!(Almacen::abrir(archivo).consultar(&pista, 99), Some(-1.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preamp_para_menos_1_dbtp() {
        assert_eq!(preamp_de_pico(3.5), -4.5);
        assert_eq!(preamp_de_pico(-3.0), 0.0);
    }

    #[test]
    fn la_firma_ignora_preamp_y_medida() {
        use super::super::peq::{Banda, Tipo};
        let mut c = Config::default();
        c.bandas.push(Banda { id: 1, tipo: Tipo::Campana, frecuencia: 1000.0, ganancia_db: 3.0, q: 1.0, activa: true });
        let f = firma(&c);
        let mut d = c.clone();
        d.preamp_db = -7.0;
        d.preamp_auto = false;
        d.bandas[0].id = 9;
        assert_eq!(firma(&d), f);
        d.bandas[0].ganancia_db = 3.5;
        assert_ne!(firma(&d), f);
        // Sonar como Poweramp es otra EQ: otro pico.
        let mut e = c.clone();
        e.filtros = super::super::peq::Filtros::Cookbook;
        assert_ne!(firma(&e), f);
    }

    #[test]
    fn la_firma_no_depende_del_orden_de_las_bandas() {
        use super::super::peq::{Banda, Tipo};
        let banda = |id, tipo, frecuencia, ganancia_db, q| Banda { id, tipo, frecuencia, ganancia_db, q, activa: true };
        // Ordenadas, con dos en la misma frecuencia.
        let c = Config {
            bandas: vec![
                banda(1, Tipo::Graves, 85.0, 4.0, 1.1),
                banda(2, Tipo::Campana, 1000.0, -2.0, 1.0),
                banda(3, Tipo::Campana, 1000.0, 3.0, 2.0),
                banda(4, Tipo::Agudos, 6000.0, 1.5, 0.7),
            ],
            ..Default::default()
        };
        let f = firma(&c);
        // La de antes (en el orden de la lista): lo guardado sigue valiendo.
        let mut h = DefaultHasher::new();
        true.hash(&mut h);
        for b in &c.bandas {
            (b.tipo as u8).hash(&mut h);
            b.frecuencia.to_bits().hash(&mut h);
            b.ganancia_db.to_bits().hash(&mut h);
            b.q.to_bits().hash(&mut h);
        }
        assert_eq!(f, h.finish());
        for orden in [[3, 2, 1, 0], [0, 2, 1, 3], [2, 0, 3, 1], [1, 3, 0, 2]] {
            let mut d = c.clone();
            d.bandas = orden.iter().map(|&i| c.bandas[i].clone()).collect();
            assert_eq!(firma(&d), f, "{orden:?}");
        }
        // Quitar una banda es otra EQ; volver a ponerla al final, con otro
        // identificador, es la de antes.
        let mut d = c.clone();
        let mut quitada = d.bandas.remove(1);
        assert_ne!(firma(&d), f);
        quitada.id = 9;
        d.bandas.push(quitada);
        assert_eq!(firma(&d), f);
        d.bandas[0].ganancia_db = 4.5;
        assert_ne!(firma(&d), f);
    }
}
