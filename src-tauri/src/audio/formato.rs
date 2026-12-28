//! Tipos comunes de la cadena de audio: descripción de la fuente, bloques de
//! muestras, formatos de salida y conversión al formato del dispositivo.
//!
//! La conversión es una copia exacta (bit-perfect) siempre que la fuente es
//! entera y cabe completa en la salida. Solo cuando hay que reducir bits
//! (fuente con más bits que la resolución de destino, señal en coma flotante
//! del PEQ o de un códec con pérdida) se aplica dither TPDF con conformado
//! de ruido (`dither.rs`), cuantizando a la resolución real del DAC.

use serde::{Deserialize, Serialize};

use super::dither::{Conformador, Medida};

// ---------------------------------------------------------------------------
// Constantes
// ---------------------------------------------------------------------------

/// Bits de cada formato de muestra entero.
pub(crate) const BITS_S16: u32 = 16;
pub(crate) const BITS_S24: u32 = 24;
pub(crate) const BITS_S32: u32 = 32;
/// Bits de una palabra DoP: marcador y dos bytes de DSD.
pub(crate) const BITS_DOP: u32 = BITS_S24;
/// El PCM de 8 bits va sin signo: se invierte el bit de signo.
const SIGNO_U8: u8 = 0x80;
/// Canales de una fuente que no los dice: estéreo.
pub(crate) const CANALES_POR_DEFECTO: u16 = 2;
/// Bits que haría falta conservar de una fuente en coma flotante.
const BITS_FUENTE_FLOTANTE: u32 = 32;
/// Fondo de escala de una muestra entera alineada a la izquierda (2³¹).
pub(crate) const ESCALA_PCM_I32: f64 = -(i32::MIN as f64);
/// Resoluciones del DAC que se aceptan, en bits.
const RESOLUCION_MIN: u32 = 8;
const RESOLUCION_MAX: u32 = BITS_S32;
/// Resolución que se supone para la señal en coma flotante si el usuario no
/// dice la del DAC (ningún DAC resuelve más).
const RESOLUCION_FLOTANTE: u32 = 24;
/// Error de cuantización máximo que se lleva al conformador, en LSB.
const ERROR_CONFORMADOR_MAX: f64 = 2.0;
/// Semilla del generador del dither.
const SEMILLA_DITHER: u64 = 0x9E37_79B9_7F4A_7C15;
/// Desplazamientos del xorshift64 (Marsaglia 13/7/17).
pub(crate) const XORSHIFT_A: u32 = 13;
pub(crate) const XORSHIFT_B: u32 = 7;
pub(crate) const XORSHIFT_C: u32 = 17;

/// Cómo representa el decodificador las muestras de una pista.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "tipo", rename_all = "snake_case")]
pub enum TipoFuente {
    /// PCM entero sin pérdida (FLAC, ALAC, WAV/AIFF PCM, WavPack). `bits` son
    /// los bits efectivos de la fuente; las muestras llegan como `i32`
    /// alineadas a la izquierda, con los bits sobrantes exactamente en cero.
    Entera { bits: u32 },
    /// Muestras en coma flotante (MP3, AAC, Vorbis, o PCM flotante).
    /// Nunca se recortan al decodificar: pueden superar ±1.0.
    Flotante { con_perdida: bool },
}

/// Descripción de la pista que se va a reproducir.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Origen {
    pub frecuencia: u32,
    pub canales: u16,
    pub tipo: TipoFuente,
    /// Nombre corto del códec ("FLAC", "MP3"...).
    pub codec: String,
    /// Frecuencia del DSD original (2 822 400 en DSD64), si la pista es DSD.
    #[serde(default)]
    pub dsd: Option<u32>,
    /// Las muestras son palabras DoP (DSD intacto en PCM de 24 bits): no se
    /// pueden procesar ni convertir, solo copiar.
    #[serde(default)]
    pub dop: bool,
}

impl Default for Origen {
    fn default() -> Self {
        Origen { frecuencia: crate::FRECUENCIA_POR_DEFECTO, canales: CANALES_POR_DEFECTO, tipo: TipoFuente::Entera { bits: BITS_S16 }, codec: String::new(), dsd: None, dop: false }
    }
}

impl Origen {
    /// Bits que haría falta conservar para no perder nada de la fuente.
    pub fn bits_efectivos(&self) -> u32 {
        match self.tipo {
            TipoFuente::Entera { bits } => bits,
            TipoFuente::Flotante { .. } => BITS_FUENTE_FLOTANTE,
        }
    }

    pub fn con_perdida(&self) -> bool {
        matches!(self.tipo, TipoFuente::Flotante { con_perdida: true })
    }

    pub fn es_entera(&self) -> bool {
        matches!(self.tipo, TipoFuente::Entera { .. })
    }
}

/// Bloque de muestras intercaladas que entrega el decodificador.
#[derive(Debug, Clone)]
pub enum Bloque {
    /// Enteros alineados a la izquierda (bit de signo en el bit 31).
    Entero(Vec<i32>),
    /// Flotantes en escala nominal ±1.0, sin recortar.
    Flotante(Vec<f64>),
}

impl Bloque {
    pub fn muestras(&self) -> usize {
        match self {
            Bloque::Entero(v) => v.len(),
            Bloque::Flotante(v) => v.len(),
        }
    }

    pub fn frames(&self, canales: u16) -> usize {
        self.muestras() / canales.max(1) as usize
    }

    /// Quita los primeros `frames` frames (búsqueda con precisión de muestra).
    pub fn descartar_inicio(&mut self, frames: usize, canales: u16) {
        let n = (frames * canales as usize).min(self.muestras());
        match self {
            Bloque::Entero(v) => {
                v.drain(..n);
            }
            Bloque::Flotante(v) => {
                v.drain(..n);
            }
        }
    }

    /// Se queda con los primeros `frames` frames (fin de la pista gapless).
    pub fn conservar_inicio(&mut self, frames: usize, canales: u16) {
        let n = (frames * canales as usize).min(self.muestras());
        match self {
            Bloque::Entero(v) => v.truncate(n),
            Bloque::Flotante(v) => v.truncate(n),
        }
    }
}

/// Formato de muestra que acepta el dispositivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum FormatoMuestra {
    /// 16 bits en 2 bytes.
    S16,
    /// 24 bits empaquetados en 3 bytes.
    S24Empaquetado,
    /// 24 bits en la parte baja de 4 bytes (S24_LE de ALSA).
    S24En32Bajo,
    /// Contenedor de 32 bits alineado a la izquierda con `validos` bits
    /// significativos (S32_LE de ALSA; WASAPI 32 con wValidBitsPerSample).
    S32 { validos: u32 },
    /// Flotante de 32 bits (solo para la salida compartida del sistema).
    F32,
}

impl FormatoMuestra {
    pub fn bytes(&self) -> usize {
        match self {
            FormatoMuestra::S16 => (BITS_S16 / u8::BITS) as usize,
            FormatoMuestra::S24Empaquetado => (BITS_S24 / u8::BITS) as usize,
            FormatoMuestra::S24En32Bajo | FormatoMuestra::S32 { .. } | FormatoMuestra::F32 => (BITS_S32 / u8::BITS) as usize,
        }
    }

    /// Bits significativos que llegan al DAC.
    pub fn bits_validos(&self) -> u32 {
        match self {
            FormatoMuestra::S16 => BITS_S16,
            FormatoMuestra::S24Empaquetado | FormatoMuestra::S24En32Bajo => BITS_S24,
            FormatoMuestra::S32 { validos } => *validos,
            FormatoMuestra::F32 => f32::MANTISSA_DIGITS,
        }
    }

    /// Lee una muestra escrita con `escribir_entero`, alineada a la izquierda
    /// (bit de signo en el bit 31). En flotante, los bits tal cual.
    #[inline]
    pub fn leer_entero(&self, b: &[u8]) -> i32 {
        match self {
            FormatoMuestra::S16 => (i16::from_le_bytes([b[0], b[1]]) as i32) << (BITS_S32 - BITS_S16),
            FormatoMuestra::S24Empaquetado => i32::from_le_bytes([0, b[0], b[1], b[2]]),
            FormatoMuestra::S24En32Bajo => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) << (BITS_S32 - BITS_S24),
            FormatoMuestra::S32 { .. } | FormatoMuestra::F32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        }
    }

    /// Multiplica por `ganancia` (0..=1) una muestra ya escrita en los bytes
    /// del dispositivo, sin dither (solo para los fundidos de un corte, ver
    /// `puente.rs`). Tiempo real: sin asignaciones.
    #[inline]
    pub fn escalar(&self, b: &mut [u8], ganancia: f64) {
        if *self == FormatoMuestra::F32 {
            let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64 * ganancia;
            b[..4].copy_from_slice(&(v as f32).to_le_bytes());
            return;
        }
        let v = (self.leer_entero(b) as f64 * ganancia).round() as i32;
        match self {
            FormatoMuestra::S16 => b[..2].copy_from_slice(&((v >> (BITS_S32 - BITS_S16)) as i16).to_le_bytes()),
            FormatoMuestra::S24Empaquetado => b[..3].copy_from_slice(&v.to_le_bytes()[1..]),
            FormatoMuestra::S24En32Bajo => b[..4].copy_from_slice(&(v >> (BITS_S32 - BITS_S24)).to_le_bytes()),
            FormatoMuestra::S32 { validos } => {
                // Los bits que el DAC no usa siguen a cero.
                let sobrantes = BITS_S32 - (*validos).min(BITS_S32);
                let mascara = if sobrantes == 0 { !0 } else { !((1i32 << sobrantes) - 1) };
                b[..4].copy_from_slice(&(v & mascara).to_le_bytes());
            }
            FormatoMuestra::F32 => unreachable!(),
        }
    }

    /// ¿Llegan enteras las palabras DoP? (los 24 bits altos intactos)
    pub fn lleva_dop(&self) -> bool {
        *self != FormatoMuestra::F32 && self.bits_validos() >= BITS_DOP
    }

    /// Escribe una muestra entera tal cual en los bytes del dispositivo; los
    /// bits que no caben se pierden. `valor` está alineado a la izquierda
    /// (bit de signo en el bit 31).
    #[inline]
    pub fn escribir_entero(&self, valor: i32, destino: &mut Vec<u8>) {
        match self {
            FormatoMuestra::S16 => destino.extend_from_slice(&((valor >> (BITS_S32 - BITS_S16)) as i16).to_le_bytes()),
            // Sin el byte bajo.
            FormatoMuestra::S24Empaquetado => destino.extend_from_slice(&valor.to_le_bytes()[1..]),
            FormatoMuestra::S24En32Bajo => destino.extend_from_slice(&(valor >> (BITS_S32 - BITS_S24)).to_le_bytes()),
            FormatoMuestra::S32 { .. } => destino.extend_from_slice(&valor.to_le_bytes()),
            FormatoMuestra::F32 => unreachable!("las muestras enteras no salen en flotante"),
        }
    }

    pub fn nombre(&self) -> String {
        match self {
            FormatoMuestra::S16 => "S16_LE".into(),
            FormatoMuestra::S24Empaquetado => "S24_3LE".into(),
            FormatoMuestra::S24En32Bajo => "S24_LE".into(),
            FormatoMuestra::S32 { validos: BITS_S32 } => "S32_LE".into(),
            FormatoMuestra::S32 { validos } => format!("S32_LE ({validos} bits válidos)"),
            FormatoMuestra::F32 => "FLOAT32_LE".into(),
        }
    }

    /// Orden de preferencia (§4.4): el primero que conserve todos los bits.
    pub fn preferencias(origen: &Origen) -> Vec<FormatoMuestra> {
        if origen.dop {
            // DoP necesita los 24 bits intactos: nunca 16.
            return vec![FormatoMuestra::S32 { validos: BITS_S32 }, FormatoMuestra::S24Empaquetado, FormatoMuestra::S24En32Bajo];
        }
        if origen.bits_efectivos() <= BITS_S16 {
            vec![
                FormatoMuestra::S16,
                FormatoMuestra::S32 { validos: BITS_S32 },
                FormatoMuestra::S24Empaquetado,
                FormatoMuestra::S24En32Bajo,
            ]
        } else {
            vec![
                FormatoMuestra::S32 { validos: BITS_S32 },
                FormatoMuestra::S24Empaquetado,
                FormatoMuestra::S24En32Bajo,
                FormatoMuestra::S16,
            ]
        }
    }
}

/// Generador aleatorio xorshift64 (rápido, sin asignaciones).
#[derive(Debug, Clone)]
struct Xorshift(u64);

impl Xorshift {
    fn siguiente(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << XORSHIFT_A;
        x ^= x >> XORSHIFT_B;
        x ^= x << XORSHIFT_C;
        self.0 = x;
        x
    }

    /// Uniforme en [-0.5, 0.5).
    fn uniforme(&mut self) -> f64 {
        (self.siguiente() >> (u64::BITS - f64::MANTISSA_DIGITS)) as f64 / (1u64 << f64::MANTISSA_DIGITS) as f64 - 0.5
    }

    /// TPDF de ±1 LSB (suma de dos uniformes).
    fn tpdf(&mut self) -> f64 {
        self.uniforme() + self.uniforme()
    }
}

/// Ajustes de la salida que elige el usuario.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpcionesSalida {
    /// Resolución real del DAC, en bits. `None` = automática: los bits
    /// válidos del formato negociado, con un máximo de 24 para la señal en
    /// coma flotante (ningún DAC resuelve más).
    #[serde(default)]
    pub resolucion_dac: Option<u32>,
    /// Conformado de ruido del dither (solo actúa por debajo de 24 bits).
    #[serde(default = "verdadero")]
    pub conformado: bool,
    /// Frecuencia de salida fija, en Hz. `None` = nativa: la salida se abre
    /// a la frecuencia de cada pista. Con una frecuencia fija, las pistas de
    /// otra frecuencia se remuestrean (`remuestreo.rs`) y las que ya la
    /// tienen salen intactas.
    #[serde(default)]
    pub frecuencia_fija: Option<u32>,
    /// Fase del filtro del remuestreo (mínima por defecto: sin pre-eco).
    #[serde(default)]
    pub fase_remuestreo: super::remuestreo::Fase,
    /// Sobremuestreo automático del PEQ (`cadena.rs`): con una EQ que a la
    /// frecuencia de la pista se aparta de su curva analógica, el PEQ
    /// trabaja a ×2ⁿ y vuelve. No toca nada con la EQ apagada o plana.
    #[serde(default)]
    pub sobremuestreo: bool,
    /// Cómo salen los DSD (DSF, DFF, SACD) en una salida exclusiva.
    #[serde(default)]
    pub dsd: SalidaDsd,
    /// Con el preamp automático del PEQ, todas las pistas de un álbum llevan
    /// el de su pico más alto (`album.rs`): el volumen no salta entre pistas.
    #[serde(default = "verdadero")]
    pub preamp_album: bool,
    /// Núcleos para medir los picos de álbum (`carga.rs`). `None` =
    /// automático: una parte del procesador según el equipo, a baja
    /// prioridad y con pausas cuando el equipo lo necesita.
    #[serde(default)]
    pub nucleos_analisis: Option<u16>,
}

/// Cómo se entregan las pistas DSD al DAC (`motor.rs`, `dsd.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SalidaDsd {
    /// DoP: sin EQ, el DSD intacto; con EQ, a PCM, EQ y remodulado a DSD.
    /// El DAC se queda siempre en modo DSD.
    #[default]
    Dop,
    /// DoP sin EQ; con EQ, PCM (el DAC cambia de modo al tocar la EQ).
    DopOPcm,
    /// Siempre PCM (DAC sin DoP).
    Pcm,
}

fn verdadero() -> bool {
    true
}

impl Default for OpcionesSalida {
    fn default() -> Self {
        OpcionesSalida { resolucion_dac: None, conformado: true, frecuencia_fija: None, fase_remuestreo: Default::default(), sobremuestreo: false, dsd: SalidaDsd::Dop, preamp_album: true, nucleos_analisis: None }
    }
}

impl OpcionesSalida {
    pub fn saneadas(mut self) -> Self {
        self.resolucion_dac = self.resolucion_dac.map(|r| r.clamp(RESOLUCION_MIN, RESOLUCION_MAX));
        self.frecuencia_fija = self.frecuencia_fija.filter(|f| super::remuestreo::FRECUENCIAS.contains(f));
        self.nucleos_analisis = self.nucleos_analisis.filter(|&n| n > 0);
        self
    }
}

/// Bits a los que se entrega la señal: los del formato negociado, limitados
/// por la resolución real del DAC.
pub fn bits_destino(origen: &Origen, formato: FormatoMuestra, opciones: &OpcionesSalida) -> u32 {
    let validos = formato.bits_validos();
    match opciones.resolucion_dac {
        Some(r) => validos.min(r.clamp(RESOLUCION_MIN, RESOLUCION_MAX)),
        // Una fuente entera que cabe en el formato se entrega intacta.
        None if origen.es_entera() => validos,
        None => validos.min(RESOLUCION_FLOTANTE),
    }
}

/// Lo que hace el conversor con la pista actual (para la ruta de señal).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct InfoDither {
    /// Bits a los que se cuantiza.
    pub bits: u32,
    /// Efecto del conformado de ruido, si está activo.
    pub conformado: Option<Medida>,
}

/// Convierte bloques del decodificador a bytes del formato del dispositivo.
/// Se ejecuta en el hilo del motor, nunca en el de tiempo real.
#[derive(Debug, Clone)]
pub struct Conversor {
    formato: FormatoMuestra,
    opciones: OpcionesSalida,
    origen: Origen,
    dither: bool,
    /// Bits a los que se cuantiza cuando hay dither.
    bits: u32,
    conformador: Option<Conformador>,
    azar: Xorshift,
    /// Muestras de la fuente que superaban el fondo de escala y hubo que
    /// recortar (solo puede pasar con señal en coma flotante).
    pub recortadas: u64,
}

impl Conversor {
    pub fn new(formato: FormatoMuestra, origen: &Origen) -> Self {
        Self::con_opciones(formato, origen, OpcionesSalida::default())
    }

    pub fn con_opciones(formato: FormatoMuestra, origen: &Origen, opciones: OpcionesSalida) -> Self {
        let mut c = Conversor {
            formato,
            opciones: opciones.saneadas(),
            origen: origen.clone(),
            dither: false,
            bits: formato.bits_validos(),
            conformador: None,
            azar: Xorshift(SEMILLA_DITHER),
            recortadas: 0,
        };
        c.preparar(origen);
        c
    }

    /// Ajusta el dither a la pista nueva (gapless con la misma salida abierta).
    pub fn preparar(&mut self, origen: &Origen) {
        self.origen = origen.clone();
        self.bits = bits_destino(origen, self.formato, &self.opciones);
        // DoP: las palabras se copian tal cual (el DSD va dentro); nunca dither.
        self.dither = self.formato != FormatoMuestra::F32 && origen.bits_efectivos() > self.bits && !origen.dop;
        let quiere = self.dither && self.opciones.conformado;
        let sirve = matches!(&self.conformador, Some(c)
            if c.frecuencia == origen.frecuencia && c.bits == self.bits && quiere);
        if !sirve {
            self.conformador =
                if quiere { Conformador::new(origen.frecuencia, self.bits, origen.canales) } else { None };
        }
    }

    /// Cambia los ajustes en marcha (no hace falta reabrir la salida).
    pub fn opciones(&mut self, opciones: OpcionesSalida) {
        self.opciones = opciones.saneadas();
        let origen = self.origen.clone();
        self.preparar(&origen);
    }

    pub fn dither(&self) -> bool {
        self.dither
    }

    /// Detalle del dither en uso, o `None` si la copia es exacta.
    pub fn info_dither(&self) -> Option<InfoDither> {
        self.dither.then(|| InfoDither { bits: self.bits, conformado: self.conformador.as_ref().map(|c| c.medida) })
    }

    pub fn formato(&self) -> FormatoMuestra {
        self.formato
    }

    /// Tras un vaciado: el historial del conformador ya no corresponde.
    pub fn reiniciar(&mut self) {
        if let Some(c) = &mut self.conformador {
            c.reiniciar();
        }
    }

    /// Convierte `bloque` y añade los bytes a `destino`.
    pub fn convertir(&mut self, bloque: &Bloque, destino: &mut Vec<u8>) {
        destino.reserve(bloque.muestras() * self.formato.bytes());
        if self.formato == FormatoMuestra::F32 {
            match bloque {
                Bloque::Entero(v) => {
                    for &m in v {
                        let f = m as f64 / ESCALA_PCM_I32;
                        destino.extend_from_slice(&(f as f32).to_le_bytes());
                    }
                }
                Bloque::Flotante(v) => {
                    for &f in v {
                        destino.extend_from_slice(&(f as f32).to_le_bytes());
                    }
                }
            }
            return;
        }
        match bloque {
            Bloque::Entero(v) if !self.dither => {
                // Copia exacta: los bits que no caben en el formato son cero.
                for &m in v {
                    self.escribir(m, destino);
                }
            }
            Bloque::Entero(v) => {
                let escala = (1u64 << (self.bits - 1)) as f64 / ESCALA_PCM_I32;
                self.cuantizar(v.iter().map(|&m| m as f64 * escala), destino);
            }
            Bloque::Flotante(v) => {
                let escala = (1u64 << (self.bits - 1)) as f64;
                self.cuantizar(v.iter().map(|&f| f * escala), destino);
            }
        }
    }

    /// Cuantiza a `self.bits` muestras expresadas en LSB de esa resolución,
    /// con dither TPDF y conformado de ruido si están activos.
    fn cuantizar(&mut self, muestras: impl Iterator<Item = f64>, destino: &mut Vec<u8>) {
        let bits = self.bits;
        let max = ((1u64 << (bits - 1)) - 1) as f64;
        let min = -((1u64 << (bits - 1)) as f64);
        let desplazamiento = BITS_S32 - bits;
        let canales = self.origen.canales.max(1) as usize;
        let mut canal = 0;
        for x in muestras {
            // Entrada del cuantizador: la muestra más el error anterior
            // filtrado (conformado de ruido).
            let v = match &self.conformador {
                Some(c) => x + c.correccion(canal),
                None => x,
            };
            let d = if self.dither { self.azar.tpdf() } else { 0.0 };
            let mut y = (v + d).round();
            if y > max {
                y = max;
                // Solo cuenta como recorte si la fuente se salía de escala,
                // no si fue el dither el que rozó el límite.
                if x > max + 0.5 {
                    self.recortadas += 1;
                }
            } else if y < min {
                y = min;
                if x < min - 0.5 {
                    self.recortadas += 1;
                }
            }
            if let Some(c) = &mut self.conformador {
                c.registrar(canal, (y - v).clamp(-ERROR_CONFORMADOR_MAX, ERROR_CONFORMADOR_MAX));
            }
            canal += 1;
            if canal == canales {
                canal = 0;
            }
            self.escribir((y as i32) << desplazamiento, destino);
        }
    }

    #[inline]
    fn escribir(&self, valor: i32, destino: &mut Vec<u8>) {
        self.formato.escribir_entero(valor, destino);
    }
}

/// Máscara de los `bits` altos de una muestra alineada a la izquierda
/// (de 1 a 32 bits).
pub fn mascara_bits(bits: u32) -> i32 {
    let bits = bits.clamp(1, BITS_S32);
    if bits == BITS_S32 {
        -1
    } else {
        !((1u32 << (BITS_S32 - bits)) - 1) as i32
    }
}

/// PCM entero little-endian intercalado de `bytes` bytes por muestra (el de
/// 1 byte, sin signo, como en WAV y APE) → `i32` alineado a la izquierda.
pub fn leer_pcm(datos: &[u8], bytes: usize) -> Vec<i32> {
    let formato = match bytes {
        1 => return datos.iter().map(|&b| ((b ^ SIGNO_U8) as i8 as i32) << (i32::BITS - u8::BITS)).collect(),
        2 => FormatoMuestra::S16,
        3 => FormatoMuestra::S24Empaquetado,
        _ => FormatoMuestra::S32 { validos: BITS_S32 },
    };
    datos.chunks_exact(formato.bytes()).map(|c| formato.leer_entero(c)).collect()
}

/// ¿Obliga este formato a reducir bits de la fuente? (Para decidir si la
/// salida abierta sirve para la pista siguiente.)
pub fn necesita_dither(origen: &Origen, formato: FormatoMuestra) -> bool {
    match formato {
        FormatoMuestra::F32 => false,
        _ => origen.bits_efectivos() > formato.bits_validos(),
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn origen(bits: u32) -> Origen {
        Origen { frecuencia: 44100, canales: 2, tipo: TipoFuente::Entera { bits }, codec: "FLAC".into(), ..Default::default() }
    }

    #[test]
    fn dieciseis_bits_exactos_en_todos_los_contenedores() {
        let valores: Vec<i16> = vec![0, 1, -1, 12345, -32768, 32767];
        let bloque = Bloque::Entero(valores.iter().map(|&v| (v as i32) << 16).collect());
        for f in FormatoMuestra::preferencias(&origen(16)) {
            let mut c = Conversor::new(f, &origen(16));
            assert!(!c.dither(), "{f:?}");
            let mut b = Vec::new();
            c.convertir(&bloque, &mut b);
            let leidos: Vec<i16> = b
                .chunks(f.bytes())
                .map(|ch| match f {
                    FormatoMuestra::S16 => i16::from_le_bytes([ch[0], ch[1]]),
                    FormatoMuestra::S24Empaquetado => (i32::from_le_bytes([0, ch[0], ch[1], ch[2]]) >> 16) as i16,
                    FormatoMuestra::S24En32Bajo => (i32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]) >> 8) as i16,
                    FormatoMuestra::S32 { .. } => (i32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]) >> 16) as i16,
                    FormatoMuestra::F32 => unreachable!(),
                })
                .collect();
            assert_eq!(leidos, valores, "{f:?}");
        }
    }

    #[test]
    fn veinticuatro_a_dieciseis_usa_dither() {
        let c = Conversor::new(FormatoMuestra::S16, &origen(24));
        assert!(c.dither());
        let c = Conversor::new(FormatoMuestra::S24Empaquetado, &origen(24));
        assert!(!c.dither());
    }

    #[test]
    fn flotante_recorta_solo_en_la_salida() {
        let o = Origen { frecuencia: 44100, canales: 1, tipo: TipoFuente::Flotante { con_perdida: true }, codec: "MP3".into(), ..Default::default() };
        let mut c = Conversor::new(FormatoMuestra::S32 { validos: 32 }, &o);
        let mut b = Vec::new();
        c.convertir(&Bloque::Flotante(vec![1.27, -1.15, 0.5]), &mut b);
        assert_eq!(c.recortadas, 2);
    }

    fn leer_s16(b: &[u8]) -> Vec<f64> {
        b.chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f64).collect()
    }

    /// Potencia media de `x` alrededor de `hz` (periodograma promediado).
    fn potencia(x: &[f64], fs: f64, hz: f64) -> f64 {
        let n = 2048;
        let mut total = 0.0;
        let mut bloques = 0;
        for trozo in x.chunks_exact(n) {
            for d in [-40.0, 0.0, 40.0] {
                let w = 2.0 * std::f64::consts::PI * (hz + d) / fs;
                let (mut re, mut im) = (0.0, 0.0);
                for (i, v) in trozo.iter().enumerate() {
                    let ventana = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos();
                    re += v * ventana * (w * i as f64).cos();
                    im += v * ventana * (w * i as f64).sin();
                }
                total += re * re + im * im;
            }
            bloques += 3;
        }
        total / bloques as f64
    }

    #[test]
    fn conformado_baja_el_ruido_audible_a_16_bits() {
        let o = Origen { frecuencia: 44100, canales: 1, tipo: TipoFuente::Flotante { con_perdida: false }, codec: "PCM".into(), ..Default::default() };
        // Tono de 1 kHz a -20 dBFS; el error es salida − entrada exacta.
        let n = 2048 * 60;
        let entrada: Vec<f64> = (0..n).map(|i| 0.1 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 44100.0).sin()).collect();
        let errores = |conformado: bool| {
            let mut c = Conversor::con_opciones(FormatoMuestra::S16, &o, OpcionesSalida { resolucion_dac: None, conformado, ..Default::default() });
            assert!(c.dither());
            assert_eq!(c.info_dither().unwrap().conformado.is_some(), conformado);
            let mut b = Vec::new();
            c.convertir(&Bloque::Flotante(entrada.clone()), &mut b);
            assert_eq!(c.recortadas, 0);
            let e: Vec<f64> = leer_s16(&b).iter().zip(&entrada).map(|(y, x)| y - x * 32768.0).collect();
            e
        };
        let (plano, con) = (errores(false), errores(true));
        // Sin sesgo y sin distorsión: el error medio es ~0 en los dos casos.
        for e in [&plano, &con] {
            let media = e.iter().sum::<f64>() / e.len() as f64;
            assert!(media.abs() < 0.02, "{media}");
        }
        // TPDF plano: potencia de LSB²/4.
        let pot = plano.iter().map(|e| e * e).sum::<f64>() / plano.len() as f64;
        assert!((pot - 0.25).abs() < 0.01, "{pot}");
        // En la zona más sensible del oído (3-4 kHz) el ruido baja mucho...
        let baja = 10.0 * (potencia(&con, 44100.0, 3500.0) / potencia(&plano, 44100.0, 3500.0)).log10();
        assert!(baja < -15.0, "{baja}");
        // ...a cambio de subir cerca de Nyquist.
        let sube = 10.0 * (potencia(&con, 44100.0, 21000.0) / potencia(&plano, 44100.0, 21000.0)).log10();
        assert!(sube > 8.0, "{sube}");
    }

    #[test]
    fn resolucion_del_dac_y_bypass() {
        let auto = OpcionesSalida::default();
        let s32 = FormatoMuestra::S32 { validos: 32 };
        // Automática: una fuente entera que cabe se copia tal cual.
        for bits in [16, 24, 32] {
            assert!(!Conversor::con_opciones(s32, &origen(bits), auto).dither());
        }
        // La señal flotante (PEQ, MP3) se cuantiza a 24 bits con TPDF plano.
        let f = Origen { frecuencia: 96000, canales: 2, tipo: TipoFuente::Flotante { con_perdida: false }, codec: "PCM".into(), ..Default::default() };
        let c = Conversor::con_opciones(s32, &f, auto);
        assert_eq!(c.info_dither(), Some(InfoDither { bits: 24, conformado: None }));
        // Con la resolución real declarada en 16 bits: 16 pasa intacto, 24 se reduce.
        let dac16 = OpcionesSalida { resolucion_dac: Some(16), ..Default::default() };
        assert!(!Conversor::con_opciones(s32, &origen(16), dac16).dither());
        let mut c = Conversor::con_opciones(s32, &origen(24), dac16);
        let info = c.info_dither().unwrap();
        assert_eq!(info.bits, 16);
        assert!(info.conformado.unwrap().audible_db < -14.0);
        // Lo cuantizado a 16 bits va en la parte alta del contenedor de 32.
        let mut b = Vec::new();
        c.convertir(&Bloque::Entero(vec![0x1234_5600, -0x0765_4300, 0x7FFF_FF00, i32::MIN]), &mut b);
        for m in b.chunks(4) {
            assert_eq!(m[0], 0);
            assert_eq!(m[1], 0);
        }
        // La resolución nunca supera lo que acepta el formato.
        let c = Conversor::con_opciones(FormatoMuestra::S16, &f, OpcionesSalida { resolucion_dac: Some(24), ..Default::default() });
        assert_eq!(c.info_dither().unwrap().bits, 16);
    }

    /// §5.3 «un solo paso de cuantización»: atenuación, PEQ, preamp y
    /// remuestreo trabajan en `f64` y la señal solo se convierte a entero
    /// una vez, en la salida. El error final frente a la cadena ideal en 64
    /// bits debe ser exactamente el de **una** cuantización con TPDF: media
    /// 0, potencia LSB²/4 (TPDF 1/6 + redondeo 1/12), blanco y sin relación
    /// con la señal. Con dos cuantizaciones sería ≥ 1/3 (o 1/2 con dos
    /// dither).
    #[test]
    fn una_sola_cuantizacion_en_toda_la_cadena() {
        use super::super::peq::{Banda, Config, Peq, Tipo};
        use super::super::remuestreo::{Fase, Remuestreador};
        let (fe, fs) = (96_000u32, 44_100u32);
        let n = fe as usize * 3;
        // Fuente 24/96 entera: tono y ruido.
        let mut azar = Xorshift(0x1234_5678);
        let fuente: Vec<i32> = (0..n)
            .flat_map(|i| {
                let v = 0.3 * (2.0 * std::f64::consts::PI * 997.0 * i as f64 / fe as f64).sin() + 0.05 * azar.uniforme();
                let m = (v * 8_388_608.0).round() as i32;
                [m << 8, (-m) << 8]
            })
            .collect();
        // Lo que hace el motor: entero → f64 → preamp y PEQ → remuestreo.
        let config = Config {
            preamp_auto: false,
            preamp_db: -3.0,
            bandas: vec![Banda { id: 0, tipo: Tipo::Campana, frecuencia: 1000.0, ganancia_db: 4.0, q: 1.0, activa: true }],
            ..Default::default()
        };
        let mut peq = Peq::new(config);
        peq.formato(fe, 2);
        let mut v: Vec<f64> = fuente.iter().map(|&m| m as f64 / ESCALA_PCM_I32).collect();
        peq.procesar(&mut v);
        let mut r = Remuestreador::con_fase(fe, fs, 2, Fase::Minima);
        let mut ideal = Vec::new();
        r.procesar(&v, &mut ideal);
        r.terminar(&mut ideal);
        // La única conversión a entero: 24 bits con TPDF.
        let o = Origen { frecuencia: fs, canales: 2, tipo: TipoFuente::Flotante { con_perdida: false }, codec: "FLAC".into(), ..Default::default() };
        let error = |y: &[f64]| -> Vec<f64> {
            let mut c = Conversor::con_opciones(FormatoMuestra::S24Empaquetado, &o, OpcionesSalida::default());
            assert_eq!(c.info_dither(), Some(InfoDither { bits: 24, conformado: None }));
            let mut b = Vec::new();
            c.convertir(&Bloque::Flotante(y.to_vec()), &mut b);
            assert_eq!(c.recortadas, 0);
            b.chunks(3)
                .zip(&ideal)
                .map(|(ch, x)| (i32::from_le_bytes([0, ch[0], ch[1], ch[2]]) >> 8) as f64 - x * 8_388_608.0)
                .collect()
        };
        let potencia = |e: &[f64]| e.iter().map(|v| v * v).sum::<f64>() / e.len() as f64;
        let e = error(&ideal);
        let media = e.iter().sum::<f64>() / e.len() as f64;
        assert!(media.abs() < 0.005, "media {media}");
        let p = potencia(&e);
        assert!((p - 0.25).abs() < 0.005, "potencia {p} LSB², esperada 0.25 (una cuantización)");
        // Blanco: sin correlación entre muestras consecutivas de un canal...
        let r1 = e.iter().zip(&e[2..]).map(|(a, b)| a * b).sum::<f64>() / e.len() as f64 / p;
        assert!(r1.abs() < 0.01, "autocorrelación {r1}");
        // ...ni con la señal.
        let rs = e.iter().zip(&ideal).map(|(a, x)| a * x).sum::<f64>()
            / (p * ideal.iter().map(|x| x * x).sum::<f64>()).sqrt()
            / (e.len() as f64).sqrt();
        assert!(rs.abs() < 0.01, "correlación con la señal {rs}");
        // Control: si algo cuantizara a 24 bits a mitad de la cadena (con su
        // propio dither), la prueba lo vería.
        let mut c = Conversor::con_opciones(FormatoMuestra::S24Empaquetado, &o, OpcionesSalida::default());
        let mut b = Vec::new();
        c.convertir(&Bloque::Flotante(ideal.clone()), &mut b);
        let intermedia: Vec<f64> = b.chunks(3).map(|ch| (i32::from_le_bytes([0, ch[0], ch[1], ch[2]]) >> 8) as f64 / 8_388_608.0).collect();
        let doble = potencia(&error(&intermedia));
        assert!(doble > 0.45, "dos cuantizaciones: {doble} LSB²");
        println!("una cuantización: {p:.4} LSB² (media {media:+.4}, autocorrelación {r1:+.4}, con la señal {rs:+.4}); con dos: {doble:.4} LSB²");
    }

    #[test]
    fn veinticuatro_bits_exactos() {
        let valores = [0i32, 1, -1, 0x7FFFFF, -0x800000, 0x123456, -0x654321];
        let bloque = Bloque::Entero(valores.iter().map(|v| v << 8).collect());
        for f in [FormatoMuestra::S24Empaquetado, FormatoMuestra::S24En32Bajo, FormatoMuestra::S32 { validos: 24 }, FormatoMuestra::S32 { validos: 32 }] {
            let mut c = Conversor::new(f, &origen(24));
            assert!(!c.dither());
            let mut b = Vec::new();
            c.convertir(&bloque, &mut b);
            let leidos: Vec<i32> = b
                .chunks(f.bytes())
                .map(|ch| match f {
                    FormatoMuestra::S24Empaquetado => i32::from_le_bytes([0, ch[0], ch[1], ch[2]]) >> 8,
                    FormatoMuestra::S24En32Bajo => i32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]),
                    _ => i32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]) >> 8,
                })
                .collect();
            assert_eq!(leidos, valores, "{f:?}");
        }
    }
}
