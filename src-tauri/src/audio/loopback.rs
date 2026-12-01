//! Comprobación bit-perfect por **loopback digital**: se reproduce una pista
//! por la salida, se graba lo que vuelve por una entrada digital (S/PDIF,
//! AES, o un cable virtual) y se compara muestra a muestra con el archivo.
//!
//! A diferencia de la huella CRC de `verificacion.rs` (que demuestra qué
//! bytes se entregaron al driver), esto demuestra qué bits salieron del
//! aparato: incluye al driver y al hardware. Necesita una salida digital
//! conectada a una entrada digital; con un DAC que solo tiene salida
//! analógica no se puede hacer.
//!
//! Aquí está la parte que no depende del sistema: alinear la grabación con
//! la referencia y compararlas. La grabación en vivo está en
//! `salida/wasapi.rs` (`capturar`).

use super::formato::FormatoMuestra;

/// Resultado de comparar una grabación con la referencia.
#[derive(Debug, Clone, PartialEq)]
pub struct Resultado {
    /// Se encontró el comienzo de la pista dentro de la grabación.
    pub encontrado: bool,
    /// Bits a los que se hizo la comparación.
    pub bits: u32,
    /// Frames de la grabación anteriores al comienzo de la pista.
    pub desfase: usize,
    /// Frames comparados.
    pub comparados: usize,
    /// La grabación termina antes que la pista.
    pub incompleta: bool,
    /// Muestras distintas y frame (de la pista) de la primera.
    pub diferentes: usize,
    pub primera: Option<usize>,
}

impl Resultado {
    pub fn identico(&self) -> bool {
        self.encontrado && self.diferentes == 0 && self.comparados > 0
    }

    pub fn texto(&self, bits_fuente: u32) -> String {
        if !self.encontrado {
            return "NO COINCIDE: el comienzo de la pista no aparece en la grabación. La señal llegó modificada \
                    (volumen, remuestreo, mezclador del sistema o mejoras de audio) o la entrada no recibe esa salida."
                .into();
        }
        let alcance = if self.bits < bits_fuente {
            format!(" (solo se pudieron comparar {} de los {bits_fuente} bits de la pista)", self.bits)
        } else {
            String::new()
        };
        if self.diferentes == 0 {
            format!(
                "{}: {} frames idénticos a {} bits{alcance}{} · la pista empieza en el frame {} de la grabación",
                if self.bits < bits_fuente { "COINCIDE EN PARTE" } else { "BIT-PERFECT" },
                self.comparados,
                self.bits,
                if self.incompleta { " · la grabación termina antes que la pista" } else { "" },
                self.desfase
            )
        } else {
            format!(
                "NO ES BIT-PERFECT: {} muestras distintas en {} frames comparados a {} bits{alcance}; la primera en el frame {} de la pista",
                self.diferentes,
                self.comparados,
                self.bits,
                self.primera.unwrap_or(0)
            )
        }
    }
}

/// Bytes del dispositivo → muestras de 32 bits justificadas a la izquierda.
pub fn a_muestras(bytes: &[u8], formato: FormatoMuestra) -> Option<Vec<i32>> {
    Some(match formato {
        FormatoMuestra::S16 => bytes.chunks_exact(2).map(|b| (i16::from_le_bytes([b[0], b[1]]) as i32) << 16).collect(),
        FormatoMuestra::S24Empaquetado => bytes.chunks_exact(3).map(|b| i32::from_le_bytes([0, b[0], b[1], b[2]])).collect(),
        FormatoMuestra::S24En32Bajo => {
            bytes.chunks_exact(4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]) << 8).collect()
        }
        FormatoMuestra::S32 { .. } => bytes.chunks_exact(4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect(),
        FormatoMuestra::F32 => return None,
    })
}

fn mascara(bits: u32) -> i32 {
    let bits = bits.clamp(1, 32);
    if bits == 32 {
        -1
    } else {
        !((1u32 << (32 - bits)) - 1) as i32
    }
}

/// Busca la pista dentro de la grabación y compara. Las dos van intercaladas
/// y justificadas a la izquierda en 32 bits; `bits` son los bits válidos que
/// se comparan (los de la entrada de grabación).
pub fn comparar(referencia: &[i32], grabacion: &[i32], canales: usize, bits: u32) -> Resultado {
    let canales = canales.max(1);
    let m = mascara(bits);
    let mut r = Resultado { encontrado: false, bits, desfase: 0, comparados: 0, incompleta: false, diferentes: 0, primera: None };
    let frames_ref = referencia.len() / canales;
    let frames_grab = grabacion.len() / canales;
    // Primer frame de la pista que no es silencio digital: el silencio del
    // principio no se distingue del que graba la entrada antes de empezar.
    let Some(inicio) = (0..frames_ref).find(|&f| referencia[f * canales..(f + 1) * canales].iter().any(|&x| x & m != 0)) else {
        return r;
    };
    let largo = (frames_ref - inicio).min(512);
    let aguja = &referencia[inicio * canales..(inicio + largo) * canales];
    if frames_grab < largo {
        return r;
    }
    let primero = aguja[0] & m;
    let hallado = (0..=frames_grab - largo).find(|&f| {
        grabacion[f * canales] & m == primero
            && grabacion[f * canales..(f + largo) * canales].iter().zip(aguja).all(|(a, b)| a & m == b & m)
    });
    let Some(en) = hallado else { return r };
    r.encontrado = true;
    r.desfase = en.saturating_sub(inicio);
    let n = (frames_ref - inicio).min(frames_grab - en);
    r.comparados = n;
    r.incompleta = n < frames_ref - inicio;
    let a = &referencia[inicio * canales..(inicio + n) * canales];
    let b = &grabacion[en * canales..(en + n) * canales];
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        if x & m != y & m {
            r.diferentes += 1;
            r.primera.get_or_insert(inicio + i / canales);
        }
    }
    r
}

/// Compara a los bits de la entrada y, si no coincide y la pista tiene más de
/// 16 bits, prueba a 16: distingue "algo recorta a 16 bits" de "la señal
/// llega modificada".
pub fn comparar_con_diagnostico(referencia: &[i32], grabacion: &[i32], canales: usize, bits: u32) -> (Resultado, Option<String>) {
    let r = comparar(referencia, grabacion, canales, bits);
    if r.identico() || bits <= 16 {
        return (r, None);
    }
    let a16 = comparar(referencia, grabacion, canales, 16);
    let pista = a16.identico().then(|| {
        "A 16 bits sí coincide: algo en la cadena recorta o redondea a 16 bits (formato de la salida o de la entrada de grabación).".to_string()
    });
    (r, pista)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn pista(n: usize) -> Vec<i32> {
        let mut x = 0x1234_5678u32;
        let mut v = vec![0i32; 20]; // silencio digital al principio
        v.extend((0..n).map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x as i32) & mascara(24)
        }));
        v
    }

    #[test]
    fn encuentra_la_pista_y_la_da_por_identica() {
        let p = pista(20_000);
        let mut g = vec![0i32; 2 * 777];
        g.extend_from_slice(&p);
        g.extend(vec![0i32; 500]);
        let r = comparar(&p, &g, 2, 24);
        assert!(r.identico(), "{r:?}");
        assert_eq!(r.desfase, 777);
        assert_eq!(r.comparados, 10_000);
        assert!(!r.incompleta);
    }

    #[test]
    fn detecta_un_bit_cambiado_y_el_recorte_a_16_bits() {
        let p = pista(20_000);
        let mut g = vec![0i32; 64];
        g.extend_from_slice(&p);
        g[64 + 20 + 9001] ^= 1 << 8;
        let r = comparar(&p, &g, 2, 24);
        assert!(r.encontrado && !r.identico());
        assert_eq!(r.diferentes, 1);
        assert_eq!(r.primera, Some(10 + 4500));

        let recortada: Vec<i32> = p.iter().map(|x| x & mascara(16)).collect();
        let (r, pista) = comparar_con_diagnostico(&p, &recortada, 2, 24);
        assert!(!r.identico());
        assert!(pista.unwrap().contains("16 bits"));
    }

    #[test]
    fn una_senal_con_otro_volumen_no_se_encuentra() {
        let p = pista(8_000);
        let g: Vec<i32> = p.iter().map(|x| x / 2).collect();
        assert!(!comparar(&p, &g, 2, 24).encontrado);
    }

    #[test]
    fn convierte_los_formatos_del_dispositivo() {
        assert_eq!(a_muestras(&[0x34, 0x12], FormatoMuestra::S16).unwrap(), vec![0x1234_0000]);
        assert_eq!(a_muestras(&[0x56, 0x34, 0x92], FormatoMuestra::S24Empaquetado).unwrap(), vec![0x9234_5600u32 as i32]);
        assert_eq!(a_muestras(&[0x56, 0x34, 0x12, 0x00], FormatoMuestra::S24En32Bajo).unwrap(), vec![0x1234_5600]);
        assert!(a_muestras(&[0; 4], FormatoMuestra::F32).is_none());
    }
}
