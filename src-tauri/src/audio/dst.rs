//! DST (Direct Stream Transfer): la compresión sin pérdida del DSD que usan
//! casi todos los SACD multicanal y muchos estéreo (ISO/IEC 14496-3,
//! subparte 10). Aparece en las imágenes ISO de SACD y en los DFF con un
//! bloque `DST `.
//!
//! Cada trama (1/75 s) trae, para cada canal, un filtro de predicción de
//! hasta 128 coeficientes sobre los bits anteriores y una tabla de
//! probabilidades; el residuo de la predicción viene en un código
//! aritmético. Se admite todo lo que define la norma: segmentación de
//! filtros y tablas, mapeos distintos por canal, «media probabilidad» y
//! tramas sin comprimir. Implementación propia a partir de la norma.

/// Bits del estado de la predicción por canal: 16 bytes (128 bits).
const ESTADO: usize = 16;
/// Máximos de la norma.
const MAX_CANALES: usize = 6;
const MAX_FILTROS: usize = 2 * MAX_CANALES;
const MAX_SEG_F: usize = 4;
const MAX_SEG_P: usize = 8;
const MIN_SEG_F: usize = 1024;
const MIN_SEG_P: usize = 32;

/// Métodos de predicción de los coeficientes codificados (0, 1 y 2).
const METODOS_PRED: usize = 3;
/// Predicción de los coeficientes codificados, por método.
const PRED_FILTRO: [&[i32]; METODOS_PRED] = [&[-8], &[-16, 8], &[-9, -5, 6]];
const PRED_TABLA: [&[i32]; METODOS_PRED] = [&[-8], &[-16, 8], &[-24, 24, -8]];
/// Bits del método de predicción de los coeficientes.
const BITS_METODO: u32 = 2;
/// Bits del parámetro del código de Rice de los coeficientes.
const BITS_RICE_COEF: u32 = 3;
/// La predicción de un coeficiente viene multiplicada por 8; se divide
/// redondeando.
const ESCALA_PRED: i32 = 8;
const REDONDEO_PRED: i32 = ESCALA_PRED / 2;
/// Corrida más larga que se acepta en un código de Rice.
const MAX_CORRIDA: i32 = 1 << 16;

/// Bits por byte, y posición del bit más significativo de un byte.
const BITS_BYTE: usize = u8::BITS as usize;
const ULTIMO_BIT: usize = BITS_BYTE - 1;
/// Valores distintos de un byte (entradas de cada tabla de filtro).
const VALORES_BYTE: usize = 1 << u8::BITS;

/// Coeficientes de filtro: 9 bits con signo (−256..256).
const BITS_COEF_FILTRO: u32 = 9;
const COEF_FILTRO_MAX: i32 = 1 << (BITS_COEF_FILTRO - 1);
/// Probabilidades de las tablas: 7 bits más uno (1..=128).
const BITS_COEF_TABLA: u32 = 7;
const COEF_TABLA_MAX: i32 = 1 << BITS_COEF_TABLA;
/// Orden de un filtro (1..=128) y largo de una tabla (1..=64), menos uno.
const BITS_ORDEN_FILTRO: u32 = 7;
const BITS_LARGO_TABLA: u32 = 6;
/// Relleno de una trama sin comprimir tras el primer bit: 7 bits, de los
/// que se comprueban los 6 últimos (tienen que ser cero).
const BITS_RELLENO: u32 = 6;

/// Decodificador aritmético: registro de 12 bits, probabilidades de 8.
const BITS_ARITMETICO: u32 = 12;
const A_INICIAL: u32 = (1 << BITS_ARITMETICO) - 1;
/// Por debajo de este valor del registro se renormaliza.
const A_MINIMO: u32 = 1 << (BITS_ARITMETICO - 1);
const BITS_PROB: u32 = 8;
/// Probabilidad ½ (la «media probabilidad» y las tablas de un valor).
const PROB_MEDIA: u32 = 1 << (BITS_PROB - 1);
/// Bits del primer coeficiente que dan la probabilidad del bit X.
const MASCARA_PROB_X: i32 = 0x7F;
/// El índice en la tabla de probabilidades es |predicción| / 8.
const DESPLAZA_INDICE_TABLA: u32 = 3;
/// Estado inicial de la predicción (bits alternos, como pide la norma).
const ESTADO_INICIAL: u8 = 0xAA;

#[derive(Debug, Clone, PartialEq)]
pub struct ErrorDst(pub &'static str);

impl std::fmt::Display for ErrorDst {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "trama DST dañada: {}", self.0)
    }
}

type R<T> = Result<T, ErrorDst>;

/// Lector de bits, el más significativo primero. Más allá del final da
/// ceros (como pide la norma para el código aritmético).
struct Bits<'a> {
    datos: &'a [u8],
    pos: usize,
}

impl<'a> Bits<'a> {
    fn bit(&mut self) -> u32 {
        let b = self.datos.get(self.pos / BITS_BYTE).map_or(0, |&b| (b >> (ULTIMO_BIT - self.pos % BITS_BYTE)) & 1);
        self.pos += 1;
        b as u32
    }

    fn leer(&mut self, n: u32) -> u32 {
        (0..n).fold(0, |v, _| v << 1 | self.bit())
    }

    /// Con signo, complemento a dos de `n` bits.
    fn con_signo(&mut self, n: u32) -> i32 {
        let v = self.leer(n) as i32;
        if v >= 1 << (n - 1) {
            v - (1 << n)
        } else {
            v
        }
    }

    fn quedan(&self) -> usize {
        (self.datos.len() * BITS_BYTE).saturating_sub(self.pos)
    }

    /// Código de Rice con signo (`m` bits bajos).
    fn rice(&mut self, m: u32) -> R<i32> {
        let mut corrida = 0;
        while self.bit() == 0 {
            corrida += 1;
            if corrida > MAX_CORRIDA || self.quedan() == 0 {
                return Err(ErrorDst("código de Rice sin fin"));
            }
        }
        let n = (corrida << m) + self.leer(m) as i32;
        Ok(if n != 0 && self.bit() == 1 { -n } else { n })
    }
}

/// Bits necesarios para escribir números de 0 a `x` (como `Log2RoundUp`).
fn bits_para(x: usize) -> u32 {
    usize::BITS - x.leading_zeros()
}

/// Segmentación de una trama: para cada canal, la longitud de cada
/// segmento (en bits) y qué tabla usa.
#[derive(Clone, Default)]
struct Segmentos {
    /// (longitud en bits, 0 = hasta el final) por canal.
    largos: Vec<Vec<usize>>,
    tabla: Vec<Vec<usize>>,
}

impl Segmentos {
    fn leer(b: &mut Bits, canales: usize, bytes_canal: usize, max: usize, min_bits: usize) -> R<Self> {
        let mut s = Segmentos { largos: vec![Vec::new(); canales], tabla: vec![Vec::new(); canales] };
        let mut resolucion: Option<usize> = None;
        let maximo = bytes_canal - min_bits / BITS_BYTE;
        let mut leer_uno = |b: &mut Bits, definidos: usize, tam_max: usize| -> R<usize> {
            let r = match resolucion {
                Some(r) => r,
                None => {
                    let r = b.leer(bits_para(maximo)) as usize;
                    if r == 0 || r > maximo {
                        return Err(ErrorDst("resolución de segmento"));
                    }
                    resolucion = Some(r);
                    r
                }
            };
            let largo = b.leer(bits_para(tam_max / r)) as usize * r * BITS_BYTE;
            if largo < min_bits || largo > bytes_canal * BITS_BYTE - definidos - min_bits {
                return Err(ErrorDst("longitud de segmento"));
            }
            Ok(largo)
        };
        if b.bit() == 1 {
            // Igual en todos los canales.
            let (mut definidos, mut tam_max) = (0, maximo);
            let mut v = Vec::new();
            while b.bit() == 0 {
                if v.len() >= max {
                    return Err(ErrorDst("demasiados segmentos"));
                }
                let l = leer_uno(b, definidos, tam_max)?;
                definidos += l;
                tam_max -= l / BITS_BYTE;
                v.push(l);
            }
            v.push(0);
            s.largos = vec![v; canales];
        } else {
            for c in 0..canales {
                let (mut definidos, mut tam_max) = (0, maximo);
                loop {
                    if s.largos[c].len() >= max {
                        return Err(ErrorDst("demasiados segmentos"));
                    }
                    if b.bit() == 1 {
                        break;
                    }
                    let l = leer_uno(b, definidos, tam_max)?;
                    definidos += l;
                    tam_max -= l / BITS_BYTE;
                    s.largos[c].push(l);
                }
                s.largos[c].push(0);
            }
        }
        Ok(s)
    }

    /// Lee qué tabla usa cada segmento. Devuelve cuántas tablas hay.
    fn leer_mapa(&mut self, b: &mut Bits, max_tablas: usize) -> R<usize> {
        let canales = self.largos.len();
        let mut cuenta = 1usize;
        let siguiente = |b: &mut Bits, cuenta: &mut usize| -> R<usize> {
            let t = b.leer(bits_para(*cuenta)) as usize;
            if t == *cuenta {
                *cuenta += 1;
            } else if t > *cuenta {
                return Err(ErrorDst("número de tabla"));
            }
            Ok(t)
        };
        if b.bit() == 1 {
            let n = self.largos[0].len();
            let mut t = vec![0usize];
            for _ in 1..n {
                t.push(siguiente(b, &mut cuenta)?);
            }
            if self.largos.iter().any(|l| l.len() != n) {
                return Err(ErrorDst("mapeo común con segmentos distintos"));
            }
            self.tabla = vec![t; canales];
        } else {
            for c in 0..canales {
                let mut t = Vec::new();
                for s in 0..self.largos[c].len() {
                    t.push(if c == 0 && s == 0 { 0 } else { siguiente(b, &mut cuenta)? });
                }
                self.tabla[c] = t;
            }
        }
        if cuenta > max_tablas {
            return Err(ErrorDst("demasiadas tablas"));
        }
        Ok(cuenta)
    }

    /// Tabla de cada bit de un canal.
    fn por_bit(&self, canal: usize, bits: usize, destino: &mut Vec<u8>) {
        destino.clear();
        let (largos, tablas) = (&self.largos[canal], &self.tabla[canal]);
        for (i, (&l, &t)) in largos.iter().zip(tablas).enumerate() {
            let n = if i + 1 == largos.len() || l == 0 { bits.saturating_sub(destino.len()) } else { l };
            destino.extend(std::iter::repeat_n(t as u8, n.min(bits - destino.len())));
        }
        destino.resize(bits, *tablas.last().unwrap_or(&0) as u8);
    }
}

/// Lee coeficientes con o sin predicción (filtros y tablas de probabilidad).
fn leer_coeficientes(b: &mut Bits, largo: usize, pred: [&[i32]; METODOS_PRED], bits_coef: u32, filtro: bool) -> R<Vec<i32>> {
    let simple = |b: &mut Bits| if filtro { b.con_signo(bits_coef) } else { b.leer(bits_coef) as i32 + 1 };
    let mut v = Vec::with_capacity(largo);
    if b.bit() == 0 {
        for _ in 0..largo {
            v.push(simple(b));
        }
        return Ok(v);
    }
    let metodo = b.leer(BITS_METODO) as usize;
    if metodo == METODOS_PRED || pred[metodo].len() >= largo {
        return Err(ErrorDst("codificación de coeficientes"));
    }
    let p = pred[metodo];
    for _ in 0..p.len() {
        v.push(simple(b));
    }
    let m = b.leer(BITS_RICE_COEF);
    for j in p.len()..largo {
        let x: i32 = p.iter().enumerate().map(|(k, &c)| c * v[j - k - 1]).sum();
        let r = b.rice(m)?;
        let c = if x >= 0 { r - (x + REDONDEO_PRED) / ESCALA_PRED } else { r + (-x + REDONDEO_PRED - 1) / ESCALA_PRED };
        let valido = if filtro { (-COEF_FILTRO_MAX..COEF_FILTRO_MAX).contains(&c) } else { (1..=COEF_TABLA_MAX).contains(&c) };
        if !valido {
            return Err(ErrorDst("coeficiente fuera de rango"));
        }
        v.push(c);
    }
    Ok(v)
}

/// Decodificador aritmético (12 bits, probabilidades de 8 bits).
struct Aritmetico {
    a: u32,
    c: u32,
}

impl Aritmetico {
    fn new(b: &mut Bits) -> Self {
        Aritmetico { a: A_INICIAL, c: b.leer(BITS_ARITMETICO) }
    }

    /// Decodifica un bit con probabilidad `p`/256 de que sea 0.
    #[inline]
    fn bit(&mut self, b: &mut Bits, p: u32) -> u8 {
        let q = ((self.a >> BITS_PROB) | ((self.a >> (BITS_PROB - 1)) & 1)) * p;
        let h = self.a - q;
        let r = if self.c >= h {
            self.c -= h;
            self.a = q;
            0
        } else {
            self.a = h;
            1
        };
        while self.a < A_MINIMO {
            self.a <<= 1;
            self.c = self.c << 1 | b.bit();
        }
        r
    }
}

/// Probabilidad del primer bit (el «DST X bit», que no se usa).
fn prob_x(c: i32) -> u32 {
    ((c & MASCARA_PROB_X) as u8).reverse_bits() as u32 / 2 + 1
}

/// Decodificador de tramas DST de un flujo con `canales` canales y
/// `bytes_canal` bytes de DSD por canal en cada trama (4704 en DSD64).
pub struct Dst {
    canales: usize,
    bytes_canal: usize,
    /// Tablas de los filtros: [filtro][grupo de 8 bits][byte] → suma.
    tablas: Vec<[[i16; VALORES_BYTE]; ESTADO]>,
    filtro_bit: Vec<Vec<u8>>,
    tabla_bit: Vec<Vec<u8>>,
}

impl Dst {
    pub fn new(canales: usize, bytes_canal: usize) -> Result<Self, String> {
        if canales == 0 || canales > MAX_CANALES {
            return Err(format!("DST con {canales} canales no soportado"));
        }
        Ok(Dst { canales, bytes_canal, tablas: Vec::new(), filtro_bit: vec![Vec::new(); canales], tabla_bit: vec![Vec::new(); canales] })
    }

    /// Decodifica una trama a DSD intercalado por bytes (canal 0, canal 1…,
    /// MSB primero). Una trama dañada da silencio y el error.
    pub fn decodificar(&mut self, trama: &[u8], salida: &mut Vec<u8>) -> Result<(), ErrorDst> {
        let total = self.canales * self.bytes_canal;
        salida.clear();
        let r = self.interno(trama, salida);
        if r.is_err() || salida.len() != total {
            salida.clear();
            salida.resize(total, super::dsd::SILENCIO);
        }
        r
    }

    fn interno(&mut self, trama: &[u8], salida: &mut Vec<u8>) -> R<()> {
        let (canales, bytes_canal) = (self.canales, self.bytes_canal);
        let bits_canal = bytes_canal * BITS_BYTE;
        let total = canales * bytes_canal;
        let mut b = Bits { datos: trama, pos: 0 };
        if b.bit() == 0 {
            // Trama sin comprimir: 7 bits de relleno a cero y el DSD tal cual.
            b.bit();
            if b.leer(BITS_RELLENO) != 0 {
                return Err(ErrorDst("relleno"));
            }
            let n = trama.len().saturating_sub(1).min(total);
            salida.extend_from_slice(&trama[1..1 + n]);
            salida.resize(total, super::dsd::SILENCIO);
            return Ok(());
        }
        // Segmentación de filtros y de tablas de probabilidad.
        let p_igual_f = b.bit() == 1;
        let mut seg_f = Segmentos::leer(&mut b, canales, bytes_canal, MAX_SEG_F, MIN_SEG_F)?;
        let mut seg_p = if p_igual_f {
            let s = seg_f.clone();
            if s.largos.iter().any(|l| l.len() > MAX_SEG_P) || s.largos.iter().flatten().any(|&l| l != 0 && l < MIN_SEG_P) {
                return Err(ErrorDst("segmentos de tablas"));
            }
            s
        } else {
            Segmentos::leer(&mut b, canales, bytes_canal, MAX_SEG_P, MIN_SEG_P)?
        };
        // Mapeo de segmentos a filtros y tablas.
        let p_mapa_igual = b.bit() == 1;
        let n_filtros = seg_f.leer_mapa(&mut b, MAX_FILTROS)?;
        let n_tablas = if p_mapa_igual {
            if seg_p.largos.iter().zip(&seg_f.largos).any(|(p, f)| p.len() != f.len()) {
                return Err(ErrorDst("segmentos distintos en filtros y tablas"));
            }
            seg_p.tabla = seg_f.tabla.clone();
            n_filtros
        } else {
            seg_p.leer_mapa(&mut b, MAX_FILTROS)?
        };
        let media: Vec<bool> = (0..canales).map(|_| b.bit() == 1).collect();
        // Filtros.
        let mut filtros: Vec<Vec<i32>> = Vec::with_capacity(n_filtros);
        for _ in 0..n_filtros {
            let orden = b.leer(BITS_ORDEN_FILTRO) as usize + 1;
            filtros.push(leer_coeficientes(&mut b, orden, PRED_FILTRO, BITS_COEF_FILTRO, true)?);
        }
        // Tablas de probabilidad.
        let mut tablas_p: Vec<Vec<u32>> = Vec::with_capacity(n_tablas);
        for _ in 0..n_tablas {
            let largo = b.leer(BITS_LARGO_TABLA) as usize + 1;
            let t = if largo > 1 { leer_coeficientes(&mut b, largo, PRED_TABLA, BITS_COEF_TABLA, false)? } else { vec![PROB_MEDIA as i32] };
            tablas_p.push(t.into_iter().map(|v| v as u32).collect());
        }
        // Datos aritméticos: el primer bit tiene que ser 0.
        if b.bit() != 0 {
            return Err(ErrorDst("código aritmético"));
        }
        let mut ac = Aritmetico::new(&mut b);
        // Tablas de los filtros por grupos de 8 bits del estado.
        self.tablas.resize(n_filtros, [[0; VALORES_BYTE]; ESTADO]);
        for (t, h) in self.tablas.iter_mut().zip(&filtros) {
            for (g, grupo) in t.iter_mut().enumerate() {
                for (byte, v) in grupo.iter_mut().enumerate() {
                    let mut s = 0i32;
                    for bit in 0..BITS_BYTE {
                        if let Some(&c) = h.get(g * BITS_BYTE + bit) {
                            s += if byte >> bit & 1 == 1 { c } else { -c };
                        }
                    }
                    *v = i16::try_from(s).map_err(|_| ErrorDst("filtro desbordado"))?;
                }
            }
        }
        for c in 0..canales {
            seg_f.por_bit(c, bits_canal, &mut self.filtro_bit[c]);
            seg_p.por_bit(c, bits_canal, &mut self.tabla_bit[c]);
        }
        let medios: Vec<usize> = (0..canales).map(|c| filtros[seg_f.tabla[c][0]].len()).collect();
        let mut estado = [[ESTADO_INICIAL; ESTADO]; MAX_CANALES];
        salida.resize(total, 0);
        ac.bit(&mut b, prob_x(filtros[0][0]));
        for i in 0..bits_canal {
            let byte = (i / BITS_BYTE) * canales;
            let desplazamiento = ULTIMO_BIT - (i % BITS_BYTE);
            for c in 0..canales {
                let f = &self.tablas[self.filtro_bit[c][i] as usize];
                let st = &estado[c];
                let mut prediccion: i32 = 0;
                for g in 0..ESTADO {
                    prediccion += f[g][st[g] as usize] as i32;
                }
                let prediccion = prediccion as i16;
                let p = if media[c] && i < medios[c] {
                    PROB_MEDIA
                } else {
                    let t = &tablas_p[self.tabla_bit[c][i] as usize];
                    t[((prediccion as i32).unsigned_abs() as usize >> DESPLAZA_INDICE_TABLA).min(t.len() - 1)]
                };
                let residuo = ac.bit(&mut b, p);
                let v = ((prediccion as u16 >> (i16::BITS - 1)) as u8 ^ residuo) & 1;
                salida[byte + c] |= v << desplazamiento;
                // Estado: 128 bits desplazados, el más reciente en el bit 0 del byte 0.
                let st = &mut estado[c];
                let mut acarreo = v;
                for g in st.iter_mut() {
                    let sale = *g >> ULTIMO_BIT;
                    *g = *g << 1 | acarreo;
                    acarreo = sale;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod pruebas {
    //! Un codificador DST mínimo (un filtro y una tabla por canal, sin
    //! segmentar) para comprobar el decodificador, aquí y contra el de
    //! ffmpeg (`examples/prueba_dsd.rs`).
    use super::*;

    struct Escritor {
        bytes: Vec<u8>,
        bits: usize,
    }

    impl Escritor {
        fn bit(&mut self, v: u32) {
            if self.bits % BITS_BYTE == 0 {
                self.bytes.push(0);
            }
            if v & 1 == 1 {
                *self.bytes.last_mut().unwrap() |= (1u8 << ULTIMO_BIT) >> (self.bits % BITS_BYTE);
            }
            self.bits += 1;
        }
        fn escribir(&mut self, v: u32, n: u32) {
            for i in (0..n).rev() {
                self.bit(v >> i);
            }
        }
    }

    /// Codificador aritmético que corresponde a `Aritmetico` (precisión
    /// ilimitada en `bajo`: lista de bits con acarreo).
    struct CodAritmetico {
        bajo: Vec<u8>,
        a: u32,
    }

    impl CodAritmetico {
        fn sumar(&mut self, h: u32) {
            // `bajo` tiene 12 bits de fracción al final.
            let mut acarreo = h;
            let mut i = self.bajo.len();
            while acarreo > 0 {
                i -= 1;
                let s = self.bajo[i] as u32 + (acarreo & 1);
                self.bajo[i] = (s & 1) as u8;
                acarreo = (acarreo >> 1) + (s >> 1);
            }
        }
        fn bit(&mut self, r: u8, p: u32) {
            let q = ((self.a >> BITS_PROB) | ((self.a >> (BITS_PROB - 1)) & 1)) * p;
            let h = self.a - q;
            if r == 0 {
                self.sumar(h);
                self.a = q;
            } else {
                self.a = h;
            }
            while self.a < A_MINIMO {
                self.a <<= 1;
                self.bajo.push(0);
            }
        }
    }

    /// Comprime una trama (DSD intercalado por bytes) con un filtro de
    /// orden `orden` igual para todos los canales.
    pub fn codificar(dsd: &[u8], canales: usize, orden: usize) -> Vec<u8> {
        let bytes_canal = dsd.len() / canales;
        // Filtro sencillo: predice el bit por la media de los anteriores.
        let filtro: Vec<i32> = (0..orden).map(|k| if k < 8 { 60 - 7 * k as i32 } else { 0 }).collect();
        let tabla: Vec<u32> = (0..32).map(|k| 128u32.saturating_sub(k * 4).max(4)).collect();
        let mut w = Escritor { bytes: Vec::new(), bits: 0 };
        w.bit(1); // comprimida
        w.bit(1); // segmentos de tablas = de filtros
        w.bit(1); // iguales en todos los canales
        w.bit(1); // fin de canal: un segmento
        w.bit(1); // mapa de tablas = de filtros
        w.bit(1); // mapa igual en todos los canales
        for _ in 0..canales {
            w.bit(0); // sin media probabilidad
        }
        w.escribir(orden as u32 - 1, BITS_ORDEN_FILTRO);
        w.bit(0);
        for &c in &filtro {
            w.escribir((c & ((1 << BITS_COEF_FILTRO) - 1)) as u32, BITS_COEF_FILTRO);
        }
        w.escribir(tabla.len() as u32 - 1, BITS_LARGO_TABLA);
        w.bit(0);
        for &p in &tabla {
            w.escribir(p - 1, BITS_COEF_TABLA);
        }
        w.bit(0);
        // Datos aritméticos con las mismas tablas que el decodificador.
        let mut tablas = [[0i16; VALORES_BYTE]; ESTADO];
        for (g, grupo) in tablas.iter_mut().enumerate() {
            for (byte, v) in grupo.iter_mut().enumerate() {
                *v = (0..BITS_BYTE).map(|bit| filtro.get(g * BITS_BYTE + bit).map_or(0, |&c| if byte >> bit & 1 == 1 { c } else { -c })).sum::<i32>() as i16;
            }
        }
        let mut ac = CodAritmetico { bajo: vec![0; BITS_ARITMETICO as usize], a: A_INICIAL };
        ac.bit(0, prob_x(filtro[0]));
        let mut estado = vec![[ESTADO_INICIAL; ESTADO]; canales];
        for i in 0..bytes_canal * BITS_BYTE {
            for (c, st) in estado.iter_mut().enumerate() {
                let v = dsd[(i / BITS_BYTE) * canales + c] >> (ULTIMO_BIT - (i % BITS_BYTE)) & 1;
                let pred = (0..ESTADO).map(|g| tablas[g][st[g] as usize] as i32).sum::<i32>() as i16;
                let p = tabla[((pred as i32).unsigned_abs() as usize >> DESPLAZA_INDICE_TABLA).min(tabla.len() - 1)];
                ac.bit(((pred as u16 >> (i16::BITS - 1)) as u8 ^ v) & 1, p);
                let mut acarreo = v;
                for g in st.iter_mut() {
                    let sale = *g >> ULTIMO_BIT;
                    *g = *g << 1 | acarreo;
                    acarreo = sale;
                }
            }
        }
        for b in ac.bajo {
            w.bit(b as u32);
        }
        w.bytes
    }

    fn senal(canales: usize, bytes: usize) -> Vec<u8> {
        // Un modulador de 1.er orden con un seno lento: bits parecidos a DSD.
        let mut v = vec![0u8; canales * bytes];
        for c in 0..canales {
            let mut i1 = 0.0f64;
            for n in 0..bytes * 8 {
                let x = 0.4 * (n as f64 * 0.0007 * (c + 1) as f64).sin();
                let y = if i1 >= 0.0 { 1.0 } else { -1.0 };
                i1 += x - y;
                if y > 0.0 {
                    v[(n / BITS_BYTE) * canales + c] |= (1u8 << ULTIMO_BIT) >> (n % BITS_BYTE);
                }
            }
        }
        v
    }

    #[test]
    fn ida_y_vuelta() {
        for (canales, orden) in [(2, 8), (1, 32), (6, 128)] {
            let dsd = senal(canales, 4704);
            let trama = codificar(&dsd, canales, orden);
            let mut d = Dst::new(canales, 4704).unwrap();
            let mut s = Vec::new();
            d.decodificar(&trama, &mut s).unwrap();
            assert!(s == dsd, "{canales} canales, orden {orden}");
        }
    }

    #[test]
    fn trama_sin_comprimir_y_trama_rota() {
        let dsd = senal(2, 4704);
        let mut t = vec![0u8];
        t.extend_from_slice(&dsd);
        let mut d = Dst::new(2, 4704).unwrap();
        let mut s = Vec::new();
        d.decodificar(&t, &mut s).unwrap();
        assert_eq!(s, dsd);
        // Basura: error y silencio, sin colgarse.
        let basura: Vec<u8> = (0..3000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8 | 0x80).collect();
        let r = d.decodificar(&basura, &mut s);
        assert_eq!(s.len(), 2 * 4704);
        if r.is_err() {
            assert!(s.iter().all(|&b| b == crate::audio::dsd::SILENCIO));
        }
    }
}
