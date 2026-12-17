//! Verificación bit-perfect demostrable.
//!
//! Se calculan dos huellas CRC32 independientes del mismo tramo de audio:
//!
//! - **Referencia** (hilo del motor): sobre el PCM que entrega el
//!   decodificador, en la representación canónica del archivo (entero con
//!   signo, little-endian, a la profundidad de la fuente). Para un FLAC es la
//!   misma secuencia de bytes sobre la que el codificador calculó el MD5 de
//!   STREAMINFO, así que además se comprueba ese MD5.
//! - **Auditor** (lado de entrega): sobre los bytes que realmente se copian
//!   al búfer del driver (en WASAPI, dentro del hilo de tiempo real, después
//!   del búfer circular), devueltos a la misma representación canónica. Si el
//!   contenedor de salida es más ancho que la fuente, exige además que los
//!   bits de relleno sean cero.
//!
//! Cada cierto número de frames el auditor emite un **sello** (frames, CRC)
//! y el motor lo compara con su referencia. Si coinciden, lo entregado al
//! driver es idéntico bit a bit al PCM del archivo. El CRC32 de una pista
//! completa se puede reproducir fuera del reproductor:
//!
//! ```text
//! ffmpeg -i pista.flac -c:a pcm_s16le -f hash -hash crc32 -      (16 bits)
//! ffmpeg -i pista.flac -c:a pcm_s24le -f hash -hash crc32 -      (24 bits)
//! ```
//!
//! Con DSP, dither o fuentes con pérdida no existe un "PCM del archivo" que
//! comparar; el tramo se verifica entonces en modo **transporte**: lo que
//! produjo el conversor es lo que llegó al driver (ni pérdidas ni huecos).

use std::collections::VecDeque;

use serde::Serialize;
use symphonia::core::checksum::Md5;
use symphonia::core::io::Monitor;

use super::formato::{Bloque, FormatoMuestra, BITS_S16, BITS_S24, BITS_S32};

/// Bytes de una huella MD5.
pub const BYTES_MD5: usize = 16;
/// Sellos por segundo (uno cada cuarto de segundo), con un mínimo de frames
/// entre sellos.
const SELLOS_POR_SEGUNDO: u64 = 4;
const PASO_SELLOS_MIN: u64 = 2048;
/// Tampón de la forma canónica: se vacía cuando no cabe otra muestra.
const TAMPON_CANONICO: usize = 1536;
const BYTES_MUESTRA_MAX: usize = size_of::<i32>();
/// Tramos terminados que se conservan para poder mostrarlos.
const HISTORIAL: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "tipo", rename_all = "snake_case")]
pub enum Modo {
    /// Lo entregado debe contener exactamente el PCM de la fuente, de `bits`
    /// bits por muestra.
    Exacta { bits: u8 },
    /// Solo se comprueba que lo convertido llega íntegro al driver.
    Transporte,
}

/// Comienzo de un tramo en el flujo de frames escritos a la salida.
#[derive(Debug, Clone, Copy)]
pub struct Marca {
    /// Frame (desde la apertura o el último vaciado) en el que empieza.
    pub frame: u64,
    /// Identificador del tramo; 0 = fin del tramo anterior sin uno nuevo.
    pub id: u32,
    pub modo: Modo,
    /// El tramo empieza en el primer frame de la pista: si llega tras un
    /// silencio, entra tal cual (es el comienzo del archivo, no un corte).
    pub inicio_pista: bool,
}

/// Huella que emite el lado de entrega.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sello {
    pub id: u32,
    /// Frames del tramo cubiertos por `crc`.
    pub frames: u64,
    pub crc: u32,
    /// Había bits distintos de cero por debajo de la profundidad de la fuente.
    pub sucio: bool,
    /// El tramo terminó aquí.
    pub fin: bool,
}

/// Frames entre sellos (un cuarto de segundo).
pub fn paso_sellos(frecuencia: u32) -> u64 {
    (frecuencia as u64 / SELLOS_POR_SEGUNDO).max(PASO_SELLOS_MIN)
}

fn bytes_canonicos(bits: u8) -> usize {
    (bits as usize).div_ceil(u8::BITS as usize)
}

/// Alimenta `crc` con la representación canónica de muestras alineadas a la
/// izquierda. Devuelve `true` si alguna tenía bits por debajo de `bits`.
/// Sin asignaciones: se puede llamar desde el hilo de tiempo real.
#[inline]
fn canonizar(muestras: impl Iterator<Item = i32>, bits: u8, mut salida: impl FnMut(&[u8])) -> bool {
    let bc = bytes_canonicos(bits);
    let desplazamiento = i32::BITS - bits as u32;
    let mut tampon = [0u8; TAMPON_CANONICO];
    let mut n = 0;
    let mut sucio = 0u32;
    for m in muestras {
        if desplazamiento > 0 {
            sucio |= (m as u32) << bits;
        }
        let v = (m >> desplazamiento).to_le_bytes();
        tampon[n..n + bc].copy_from_slice(&v[..bc]);
        n += bc;
        if n + BYTES_MUESTRA_MAX > tampon.len() {
            salida(&tampon[..n]);
            n = 0;
        }
    }
    if n > 0 {
        salida(&tampon[..n]);
    }
    sucio != 0
}

/// ¿Coinciden byte a byte el formato del dispositivo y la forma canónica?
fn mismo_formato(formato: FormatoMuestra, bits: u8) -> bool {
    matches!(
        (formato, bits as u32),
        (FormatoMuestra::S16, BITS_S16) | (FormatoMuestra::S24Empaquetado, BITS_S24) | (FormatoMuestra::S32 { validos: BITS_S32 }, BITS_S32)
    )
}

// ---------------------------------------------------------------------------
// Lado de entrega
// ---------------------------------------------------------------------------

/// De dónde saca el auditor las marcas de comienzo de tramo.
pub trait ColaMarcas {
    fn mirar(&self) -> Option<Marca>;
    fn sacar(&mut self);
}

impl ColaMarcas for VecDeque<Marca> {
    fn mirar(&self) -> Option<Marca> {
        self.front().copied()
    }
    fn sacar(&mut self) {
        self.pop_front();
    }
}

struct TramoEntrega {
    id: u32,
    modo: Modo,
    crc: crc32fast::Hasher,
    frames: u64,
    sucio: bool,
    proximo: u64,
}

/// Calcula las huellas de lo que se entrega al driver. No asigna memoria ni
/// bloquea: en WASAPI vive dentro del hilo de tiempo real.
pub struct Auditor {
    formato: FormatoMuestra,
    bytes_muestra: usize,
    bytes_frame: usize,
    paso: u64,
    frecuencia: u32,
    /// Frames entregados desde la apertura o el último vaciado.
    consumidos: u64,
    actual: Option<TramoEntrega>,
}

impl Auditor {
    pub fn new(formato: FormatoMuestra, canales: u16, frecuencia: u32) -> Self {
        Auditor {
            formato,
            bytes_muestra: formato.bytes(),
            bytes_frame: formato.bytes() * canales.max(1) as usize,
            paso: paso_sellos(frecuencia),
            frecuencia,
            consumidos: 0,
            actual: None,
        }
    }

    /// Frames entregados desde la apertura o el último vaciado.
    pub fn consumidos(&self) -> u64 {
        self.consumidos
    }

    /// Tras un vaciado: el flujo vuelve a empezar en el frame 0.
    pub fn reiniciar(&mut self) {
        self.consumidos = 0;
        self.actual = None;
    }

    fn sello(t: &TramoEntrega, fin: bool) -> Sello {
        Sello { id: t.id, frames: t.frames, crc: t.crc.clone().finalize(), sucio: t.sucio, fin }
    }

    fn atender_marcas(&mut self, marcas: &mut impl ColaMarcas, emitir: &mut impl FnMut(Sello)) {
        while let Some(m) = marcas.mirar() {
            if m.frame > self.consumidos {
                break;
            }
            if let Some(t) = self.actual.take() {
                emitir(Self::sello(&t, true));
            }
            if m.id != 0 {
                self.actual = Some(TramoEntrega {
                    id: m.id,
                    modo: m.modo,
                    crc: crc32fast::Hasher::new(),
                    frames: 0,
                    sucio: false,
                    proximo: self.paso,
                });
            }
            marcas.sacar();
        }
    }

    /// `bytes` son frames completos que se acaban de entregar al driver, en
    /// orden. Hay que llamarla también con un bloque vacío cuando no hay
    /// datos, para que el fin de un tramo se selle.
    pub fn procesar(&mut self, bytes: &[u8], marcas: &mut impl ColaMarcas, mut emitir: impl FnMut(Sello)) {
        // Nivel L/R para el medidor de la interfaz.
        super::medidor::medir(self.formato, self.bytes_muestra, self.bytes_frame / self.bytes_muestra.max(1), bytes);
        // Espectro para el fondo de la gráfica del PEQ.
        super::espectro::alimentar(self.formato, self.bytes_muestra, self.bytes_frame / self.bytes_muestra.max(1), self.frecuencia, bytes);
        let mut resto = bytes;
        loop {
            self.atender_marcas(marcas, &mut emitir);
            if resto.is_empty() {
                return;
            }
            let mut n = (resto.len() / self.bytes_frame) as u64;
            if let Some(m) = marcas.mirar() {
                n = n.min(m.frame - self.consumidos);
            }
            if let Some(t) = &self.actual {
                n = n.min(t.proximo - t.frames);
            }
            let (ahora, despues) = resto.split_at(n as usize * self.bytes_frame);
            if let Some(t) = &mut self.actual {
                match t.modo {
                    Modo::Transporte => t.crc.update(ahora),
                    Modo::Exacta { bits } if mismo_formato(self.formato, bits) => t.crc.update(ahora),
                    Modo::Exacta { bits } => {
                        let formato = self.formato;
                        if formato.bits_validos() < bits as u32 || formato == FormatoMuestra::F32 {
                            t.sucio = true;
                        }
                        let crc = &mut t.crc;
                        let muestras = ahora.chunks_exact(self.bytes_muestra).map(|b| formato.leer_entero(b));
                        t.sucio |= canonizar(muestras, bits, |b| crc.update(b));
                    }
                }
                t.frames += n;
                if t.frames == t.proximo {
                    emitir(Self::sello(t, false));
                    t.proximo += self.paso;
                }
            }
            self.consumidos += n;
            resto = despues;
        }
    }
}

// ---------------------------------------------------------------------------
// Referencia (hilo del motor)
// ---------------------------------------------------------------------------

/// Resultado visible de la verificación de un tramo.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Estado {
    pub modo: Modo,
    /// Frames ya comparados (referencia frente a lo entregado).
    pub frames_verificados: u64,
    /// CRC32 acumulado en el último sello comparado.
    pub crc: u32,
    /// Ningún sello ha diferido hasta ahora.
    pub coincide: bool,
    /// Frame del tramo en el que apareció la primera diferencia.
    pub diferencia_en: Option<u64>,
    /// El tramo terminó y se comparó entero.
    pub completo: bool,
    /// El tramo empezó en el primer frame de la pista.
    pub desde_inicio: bool,
    /// MD5 del audio decodificado frente al de STREAMINFO (FLAC, pista
    /// completa). `None` si no aplica o aún no terminó.
    pub md5: Option<bool>,
}

struct TramoRef {
    id: u32,
    modo: Modo,
    crc: crc32fast::Hasher,
    frames: u64,
    proximo: u64,
    /// Sellos propios pendientes de comparar con los del lado de entrega.
    puntos: VecDeque<(u64, u32)>,
    /// (frames, crc) al cerrar el tramo.
    cierre: Option<(u64, u32)>,
    md5: Option<(Md5, [u8; BYTES_MD5])>,
    estado: Estado,
}

/// Huellas de referencia y comparación con los sellos del lado de entrega.
pub struct Referencia {
    paso: u64,
    canales: usize,
    tramos: VecDeque<TramoRef>,
}

impl Referencia {
    pub fn new(canales: u16, frecuencia: u32) -> Self {
        Referencia { paso: paso_sellos(frecuencia), canales: canales.max(1) as usize, tramos: VecDeque::new() }
    }

    fn actual(&mut self) -> Option<&mut TramoRef> {
        self.tramos.back_mut().filter(|t| t.cierre.is_none())
    }

    /// Empieza un tramo nuevo con el próximo bloque; cierra el anterior.
    pub fn marcar(&mut self, id: u32, modo: Modo, desde_inicio: bool, md5: Option<[u8; BYTES_MD5]>) {
        self.cerrar(false);
        let md5 = match modo {
            Modo::Exacta { .. } if desde_inicio => md5.filter(|m| m.iter().any(|&b| b != 0)).map(|m| (Md5::default(), m)),
            _ => None,
        };
        self.tramos.push_back(TramoRef {
            id,
            modo,
            crc: crc32fast::Hasher::new(),
            frames: 0,
            proximo: self.paso,
            puntos: VecDeque::new(),
            cierre: None,
            md5,
            estado: Estado {
                modo,
                frames_verificados: 0,
                crc: 0,
                coincide: true,
                diferencia_en: None,
                completo: false,
                desde_inicio,
                md5: None,
            },
        });
        while self.tramos.len() > HISTORIAL {
            self.tramos.pop_front();
        }
    }

    /// Cierra el tramo abierto. `pista_completa`: se decodificó hasta el
    /// final de la pista (para dar por bueno el MD5).
    pub fn cerrar(&mut self, pista_completa: bool) {
        if let Some(t) = self.actual() {
            t.cierre = Some((t.frames, t.crc.clone().finalize()));
            if let Some((md5, esperado)) = t.md5.take() {
                if pista_completa {
                    t.estado.md5 = Some(md5.md5() == esperado);
                }
            }
        }
    }

    /// Tras un vaciado de la salida: lo pendiente ya no se entregará.
    pub fn vaciar(&mut self) {
        self.cerrar(false);
        for t in &mut self.tramos {
            t.puntos.clear();
        }
    }

    /// PCM de la fuente (modo exacto): hay que llamarla con cada bloque
    /// entero que se manda a la salida, antes de convertirlo.
    pub fn fuente(&mut self, bloque: &Bloque) {
        let (canales, paso) = (self.canales, self.paso);
        let Some(t) = self.actual() else { return };
        let Modo::Exacta { bits } = t.modo else { return };
        let Bloque::Entero(muestras) = bloque else {
            // Un bloque flotante en un tramo exacto no puede ser bit-perfect.
            t.estado.coincide = false;
            return;
        };
        let mut resto = &muestras[..];
        while !resto.is_empty() {
            let n = ((t.proximo - t.frames) as usize * canales).min(resto.len());
            let (ahora, despues) = resto.split_at(n);
            let (crc, md5) = (&mut t.crc, &mut t.md5);
            canonizar(ahora.iter().copied(), bits, |b| {
                crc.update(b);
                if let Some((m, _)) = md5 {
                    m.process_buf_bytes(b);
                }
            });
            t.frames += (n / canales) as u64;
            if t.frames == t.proximo {
                t.puntos.push_back((t.frames, t.crc.clone().finalize()));
                t.proximo += paso;
            }
            resto = despues;
        }
    }

    /// Bytes ya convertidos al formato del dispositivo (modo transporte).
    pub fn convertido(&mut self, bytes: &[u8], bytes_frame: usize) {
        let paso = self.paso;
        let Some(t) = self.actual() else { return };
        if t.modo != Modo::Transporte {
            return;
        }
        let mut resto = bytes;
        while !resto.is_empty() {
            let n = ((t.proximo - t.frames) as usize * bytes_frame).min(resto.len());
            let (ahora, despues) = resto.split_at(n);
            t.crc.update(ahora);
            t.frames += (n / bytes_frame) as u64;
            if t.frames == t.proximo {
                t.puntos.push_back((t.frames, t.crc.clone().finalize()));
                t.proximo += paso;
            }
            resto = despues;
        }
    }

    /// Compara un sello del lado de entrega con la referencia.
    pub fn sello(&mut self, s: Sello) {
        let Some(t) = self.tramos.iter_mut().find(|t| t.id == s.id) else { return };
        if !t.estado.coincide {
            return;
        }
        // Los puntos intermedios anteriores a este sello ya no hacen falta.
        let mut esperado = None;
        while let Some(&(frames, crc)) = t.puntos.front() {
            if frames > s.frames {
                break;
            }
            t.puntos.pop_front();
            if frames == s.frames {
                esperado = Some(crc);
            }
        }
        if s.fin {
            if let Some((frames, crc)) = t.cierre {
                if frames == s.frames {
                    esperado = Some(crc);
                }
            }
        }
        let fallo = |t: &mut TramoRef| {
            t.estado.coincide = false;
            t.estado.diferencia_en = Some(t.estado.frames_verificados);
        };
        if s.sucio {
            return fallo(t);
        }
        match esperado {
            Some(crc) if crc == s.crc => {
                t.estado.frames_verificados = s.frames;
                t.estado.crc = s.crc;
                t.estado.completo = s.fin;
            }
            Some(_) => fallo(t),
            // Sello final con otro número de frames que la referencia: se
            // entregaron frames de más o de menos.
            None if s.fin && t.cierre.is_some() => fallo(t),
            None => {}
        }
    }

    pub fn estado(&self, id: u32) -> Option<Estado> {
        self.tramos.iter().find(|t| t.id == id).map(|t| t.estado.clone())
    }
}

// ---------------------------------------------------------------------------
// Verificación local: salidas que empujan (ALSA, archivo)
// ---------------------------------------------------------------------------

/// Para las salidas sin hilo de tiempo real: el auditor se ejecuta justo
/// después de cada escritura aceptada por el driver.
pub struct AuditorLocal {
    auditor: Auditor,
    marcas: VecDeque<Marca>,
    bytes_frame: usize,
    escritos: u64,
}

impl AuditorLocal {
    pub fn new(formato: FormatoMuestra, canales: u16, frecuencia: u32) -> Self {
        AuditorLocal {
            auditor: Auditor::new(formato, canales, frecuencia),
            marcas: VecDeque::new(),
            bytes_frame: formato.bytes() * canales.max(1) as usize,
            escritos: 0,
        }
    }

    pub fn marcar(&mut self, id: u32, modo: Modo) {
        self.marcas.push_back(Marca { frame: self.escritos, id, modo, inicio_pista: false });
    }

    /// `bytes` se acaban de entregar al driver.
    pub fn entregado(&mut self, bytes: &[u8], referencia: &mut Referencia) {
        self.escritos += (bytes.len() / self.bytes_frame) as u64;
        self.auditor.procesar(bytes, &mut self.marcas, |s| referencia.sello(s));
    }

    pub fn vaciar(&mut self) {
        self.marcas.clear();
        self.auditor.reiniciar();
        self.escritos = 0;
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use crate::audio::formato::{Conversor, Origen, TipoFuente};

    fn origen(bits: u32) -> Origen {
        Origen { frecuencia: 44100, canales: 2, tipo: TipoFuente::Entera { bits }, codec: "FLAC".into(), ..Default::default() }
    }

    fn ruido(n: usize, bits: u32) -> Vec<i32> {
        let mut x = 0x1234_5678_9ABC_DEF1u64;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                ((x >> 32) as i32) >> (32 - bits) << (32 - bits)
            })
            .collect()
    }

    /// Recorre todo el camino: referencia → conversor → auditor, en trozos de
    /// tamaño irregular, y devuelve el estado final del tramo 1.
    fn recorrer(bits: u32, formato: FormatoMuestra, alterar: Option<usize>) -> Estado {
        let o = origen(bits);
        let muestras = ruido(44100 * 2, bits);
        let mut referencia = Referencia::new(2, 44100);
        let mut local = AuditorLocal::new(formato, 2, 44100);
        let mut conversor = Conversor::new(formato, &o);
        referencia.marcar(1, Modo::Exacta { bits: bits as u8 }, true, None);
        local.marcar(1, Modo::Exacta { bits: bits as u8 });
        let mut todo = Vec::new();
        for trozo in muestras.chunks(2 * 1777) {
            let bloque = Bloque::Entero(trozo.to_vec());
            referencia.fuente(&bloque);
            conversor.convertir(&bloque, &mut todo);
        }
        if let Some(i) = alterar {
            todo[i] ^= 1;
        }
        referencia.cerrar(true);
        let bf = formato.bytes() * 2;
        for trozo in todo.chunks(bf * 1000) {
            local.entregado(trozo, &mut referencia);
        }
        local.marcar(0, Modo::Transporte);
        local.entregado(&[], &mut referencia);
        referencia.estado(1).unwrap()
    }

    #[test]
    fn coincide_en_todos_los_contenedores() {
        for (bits, formato) in [
            (16, FormatoMuestra::S16),
            (16, FormatoMuestra::S32 { validos: 32 }),
            (16, FormatoMuestra::S24Empaquetado),
            (24, FormatoMuestra::S24Empaquetado),
            (24, FormatoMuestra::S24En32Bajo),
            (24, FormatoMuestra::S32 { validos: 24 }),
            (24, FormatoMuestra::S32 { validos: 32 }),
            (32, FormatoMuestra::S32 { validos: 32 }),
        ] {
            let e = recorrer(bits, formato, None);
            assert!(e.coincide && e.completo, "{bits} bits en {formato:?}: {e:?}");
            assert_eq!(e.frames_verificados, 44100);
        }
    }

    #[test]
    fn el_crc_no_depende_del_contenedor() {
        let a = recorrer(16, FormatoMuestra::S16, None);
        let b = recorrer(16, FormatoMuestra::S32 { validos: 32 }, None);
        assert_eq!(a.crc, b.crc);
        // Y es el CRC32 estándar del PCM s16le.
        let crudo: Vec<u8> = ruido(44100 * 2, 16).iter().flat_map(|m| ((m >> 16) as i16).to_le_bytes()).collect();
        assert_eq!(a.crc, crc32fast::hash(&crudo));
    }

    #[test]
    fn detecta_un_solo_bit_alterado() {
        // En los datos y en el relleno de un contenedor más ancho.
        for (formato, byte) in [
            (FormatoMuestra::S16, 70_001),
            (FormatoMuestra::S32 { validos: 32 }, 4 * 30_000 + 3),
            (FormatoMuestra::S32 { validos: 32 }, 4 * 30_000),
        ] {
            let e = recorrer(16, formato, Some(byte));
            assert!(!e.coincide, "{formato:?} byte {byte}: {e:?}");
            assert!(e.diferencia_en.is_some());
        }
    }

    #[test]
    fn transporte_y_tramos_consecutivos() {
        // Como en el búfer circular: las marcas se ponen al escribir y el
        // auditor las encuentra más tarde, a mitad de un bloque entregado.
        let mut referencia = Referencia::new(2, 44100);
        let mut auditor = Auditor::new(FormatoMuestra::S16, 2, 44100);
        let mut marcas = VecDeque::new();
        let a: Vec<u8> = (0..4 * 30_000u32).map(|i| (i * 7) as u8).collect();
        let b: Vec<u8> = (0..4 * 12_345u32).map(|i| (i * 13) as u8).collect();
        referencia.marcar(1, Modo::Transporte, true, None);
        marcas.push_back(Marca { frame: 0, id: 1, modo: Modo::Transporte, inicio_pista: false });
        referencia.convertido(&a, 4);
        referencia.marcar(2, Modo::Transporte, true, None);
        marcas.push_back(Marca { frame: 30_000, id: 2, modo: Modo::Transporte, inicio_pista: false });
        referencia.convertido(&b, 4);
        referencia.cerrar(true);
        marcas.push_back(Marca { frame: 42_345, id: 0, modo: Modo::Transporte, inicio_pista: false });
        let mut junto = a.clone();
        junto.extend_from_slice(&b);
        let mut sellos = Vec::new();
        for trozo in junto.chunks(4 * 7001) {
            auditor.procesar(trozo, &mut marcas, |s| sellos.push(s));
        }
        auditor.procesar(&[], &mut marcas, |s| sellos.push(s));
        assert_eq!(sellos.iter().filter(|s| s.fin).count(), 2);
        for s in sellos {
            referencia.sello(s);
        }
        for (id, frames) in [(1, 30_000), (2, 12_345)] {
            let e = referencia.estado(id).unwrap();
            assert!(e.coincide && e.completo, "{e:?}");
            assert_eq!(e.frames_verificados, frames);
        }
        assert_eq!(referencia.estado(1).unwrap().crc, crc32fast::hash(&a));
        assert_eq!(referencia.estado(2).unwrap().crc, crc32fast::hash(&b));
    }

    #[test]
    fn frames_de_mas_o_de_menos_se_detectan() {
        let mut referencia = Referencia::new(2, 44100);
        let mut local = AuditorLocal::new(FormatoMuestra::S16, 2, 44100);
        let a = vec![7u8; 4 * 5000];
        referencia.marcar(1, Modo::Transporte, true, None);
        local.marcar(1, Modo::Transporte);
        referencia.convertido(&a, 4);
        // Al driver solo llegan 4999 de los 5000 frames.
        local.entregado(&a[..4 * 4999], &mut referencia);
        referencia.cerrar(false);
        local.marcar(0, Modo::Transporte);
        local.entregado(&[], &mut referencia);
        assert!(!referencia.estado(1).unwrap().coincide);
    }
}
