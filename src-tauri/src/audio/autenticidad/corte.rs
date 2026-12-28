//! El corte del espectro: dónde acaba la banda y de qué tipo es ese final.
//!
//! Un códec con pérdida (o un remuestreador) corta en seco y deja silencio
//! digital por encima. La posición del corte no basta para saberlo: una
//! masterización que cae suave, una cinta o un vinilo también «acaban» en
//! algún sitio. Lo que los separa, como mide FLAC Detective, es:
//!
//! - El escalón: cuánto cae el espectro en 500 Hz junto al corte (un muro cae
//!   20–50 dB; una pendiente, 4–6).
//! - El suelo: lo que queda encima, frente a la banda de 10–14 kHz. Un códec
//!   deja silencio digital (≤ −58 dB); la cinta, el vinilo o un micro dejan su
//!   ruido.
//! - La constancia: el filtro de un códec está en toda la pista; un pasaje
//!   oscuro, no.

use serde::{Deserialize, Serialize};

use super::{media_db, percentil};

// ---------------------------------------------------------------------------
// Constantes
// ---------------------------------------------------------------------------

/// Ancho de las bandas en que llega resumido el espectro.
pub const BANDA_HZ: f64 = 100.0;

// Búsqueda (el «acantilado»)
/// Se busca desde aquí: más abajo sería un filtro buscado (teléfono, radio).
const CORTE_DESDE_HZ: f64 = 8_000.0;
/// Banda de transición del filtro, entre «debajo» y «encima» del corte.
const TRANSICION_HZ: f64 = 400.0;
/// Ancho de la banda de debajo del corte que se promedia.
const DEBAJO_HZ: f64 = 1_000.0;
/// Espectro mínimo por encima del corte para juzgarlo.
const ENCIMA_MIN_HZ: f64 = 600.0;
/// Percentil del nivel por encima del corte: tolera algún pitido suelto.
const PERCENTIL_ENCIMA: f64 = 0.9;
/// Caída mínima entre debajo y encima para hablar de corte.
pub const CAIDA_MIN_DB: f64 = 20.0;

// Escalón
/// Distancia en que se mide la caída, y zona a cada lado del corte donde se busca.
const PASO_ESCALON_HZ: f64 = 500.0;
const ZONA_ESCALON_HZ: f64 = 1_000.0;
/// Caída mínima en ese paso para que sea un muro y no una pendiente.
const ESCALON_MIN_DB: f64 = 12.0;
/// Desde aquí el filtro de un MP3 a 320 kb/s y el antialias de una grabación
/// caen igual de suave: el escalón no separa y decide el suelo.
const ESCALON_HASTA_HZ: f64 = 19_500.0;

// Suelo
/// Banda de referencia (la música bajo cualquier corte de códec)…
const REFERENCIA_DESDE_HZ: f64 = 10_000.0;
const REFERENCIA_HASTA_HZ: f64 = 14_000.0;
/// …o, si el corte cae más abajo, la que va de tanto a tanto bajo el corte.
const REFERENCIA_BAJA_DESDE_HZ: f64 = 5_000.0;
const REFERENCIA_BAJA_HASTA_HZ: f64 = 1_000.0;
/// El suelo se lee desde tanto por encima del corte…
const SUELO_HUECO_HZ: f64 = 1_000.0;
/// …o, si no cabe, desde esta fracción de Nyquist, y hasta esta otra (lo
/// pegado a Nyquist es el filtro antialias).
const SUELO_DESDE_NYQUIST: f64 = 0.961;
const SUELO_HASTA_NYQUIST: f64 = 0.993;
/// Bandas mínimas de suelo para leerlo.
const SUELO_BANDAS_MIN: usize = 5;
/// Suelo (frente a la referencia) por debajo del cual hay silencio digital.
/// FLAC Detective: ningún genuino de 155 bajo −58 dB; los códecs, −62 a −70.
const SUELO_DIGITAL_DB: f64 = -58.0;
/// En una pista floja la referencia queda baja y esa cuenta no llega: también
/// es silencio digital un suelo a menos de tanto del redondeo del formato (el
/// dither triangular le suma 4,8 dB; el ruido de una cinta o un micro queda
/// decenas de dB más arriba).
const MARGEN_REDONDEO_DB: f64 = 10.0;

// Constancia
/// Ancho de las bandas de debajo y de encima del corte en cada tramo, y
/// separación desde el corte.
const TRAMO_BANDA_HZ: f64 = 1_000.0;
const TRAMO_SEPARACION_HZ: f64 = 500.0;
/// Parte de los tramos con señal junto al corte que tienen que mostrarlo, y
/// tramos así necesarios (o todos los que haya, si son menos).
const FRACCION_CONSTANCIA: f64 = 0.75;
const TRAMOS_CONSTANCIA_MIN: usize = 3;

// ---------------------------------------------------------------------------
// Resultado
// ---------------------------------------------------------------------------

/// De qué tipo es el final de la banda.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Forma {
    /// Muro y silencio digital encima: un códec o un remuestreador.
    Seco,
    /// Muro con ruido encima (cinta, vinilo, micro): un límite analógico.
    ConRuido,
    /// Caída gradual: la música se apaga sola.
    Gradual,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Corte {
    pub hz: f64,
    pub escalon_db: f64,
    /// Lo que queda encima, frente a la referencia (`None`: pegado a Nyquist).
    pub suelo_db: Option<f64>,
    /// `None` si no hay suelo que leer.
    pub forma: Option<Forma>,
    /// Se ve en toda la pista.
    pub constante: bool,
}

impl Corte {
    /// Un muro seco en toda la pista: lo que deja un códec o un remuestreador.
    pub fn es_digital(&self) -> bool {
        self.forma == Some(Forma::Seco) && self.constante
    }

    /// Un muro en toda la pista aunque tenga ruido encima (lo que queda de un
    /// códec si luego se recorta o se le suma ruido). Una emisión o una cinta
    /// subidas también lo dejan; un rolloff analógico, nunca (cae suave).
    pub fn es_muro(&self) -> bool {
        self.constante && self.hz < ESCALON_HASTA_HZ && self.escalon_db >= ESCALON_MIN_DB && self.forma.is_some_and(|f| f != Forma::Gradual)
    }
}

/// Busca el corte en el espectro medio (`bandas`: nivel en dB de cada banda de
/// `BANDA_HZ`) y lo comprueba en cada tramo (`tramos`, igual que `bandas`).
/// `redondeo_db` es el nivel por banda del redondeo del formato (enteros).
pub fn analizar(bandas: &[f64], tramos: &[Vec<f64>], nyquist: f64, redondeo_db: Option<f64>) -> Option<Corte> {
    let (k, abajo, arriba) = acantilado(bandas)?;
    // El corte: la primera banda que cae por debajo de la mitad del escalón.
    let mitad = (abajo + arriba) / 2.0;
    let borde = (k - banda(DEBAJO_HZ)..bandas.len()).find(|&i| bandas[i] < mitad).unwrap_or(k);
    let hz = borde as f64 * BANDA_HZ;
    let escalon_db = escalon(bandas, borde);
    let suelo = suelo(bandas, borde, nyquist);
    let forma = suelo.map(|(nivel, referencia)| {
        let digital = nivel - referencia <= SUELO_DIGITAL_DB || redondeo_db.is_some_and(|r| nivel <= r + MARGEN_REDONDEO_DB);
        if escalon_db < ESCALON_MIN_DB && hz < ESCALON_HASTA_HZ {
            Forma::Gradual
        } else if digital {
            Forma::Seco
        } else {
            Forma::ConRuido
        }
    });
    let suelo_db = suelo.map(|(nivel, referencia)| nivel - referencia);
    Some(Corte { hz, escalon_db, suelo_db, forma, constante: constante(bandas, tramos, borde) })
}

fn banda(hz: f64) -> usize {
    (hz / BANDA_HZ).round() as usize
}

/// La banda con más caída entre la media de debajo y casi todo lo de encima:
/// (banda, nivel de debajo, nivel de encima), si cae al menos `CAIDA_MIN_DB`.
fn acantilado(bandas: &[f64]) -> Option<(usize, f64, f64)> {
    let (debajo, transicion, encima_min) = (banda(DEBAJO_HZ), banda(TRANSICION_HZ), banda(ENCIMA_MIN_HZ));
    let total = bandas.len();
    let desde = banda(CORTE_DESDE_HZ).max(debajo);
    if total < desde + transicion + encima_min {
        return None;
    }
    let mut mejor: Option<(usize, f64, f64, f64)> = None;
    for k in desde..=total - transicion - encima_min {
        let abajo = media_db(&bandas[k - debajo..k]);
        let arriba = percentil(&bandas[k + transicion..], PERCENTIL_ENCIMA);
        let caida = abajo - arriba;
        if mejor.is_none_or(|(_, c, _, _)| caida > c) {
            mejor = Some((k, caida, abajo, arriba));
        }
    }
    mejor.filter(|&(_, caida, _, _)| caida >= CAIDA_MIN_DB).map(|(k, _, abajo, arriba)| (k, abajo, arriba))
}

/// La mayor caída en `PASO_ESCALON_HZ` cerca del borde.
fn escalon(bandas: &[f64], borde: usize) -> f64 {
    let (paso, zona) = (banda(PASO_ESCALON_HZ), banda(ZONA_ESCALON_HZ));
    (borde.saturating_sub(zona)..borde + zona)
        .filter(|&i| i + paso < bandas.len())
        .map(|i| bandas[i] - bandas[i + paso])
        .fold(f64::NEG_INFINITY, f64::max)
}

/// (nivel del suelo, nivel de referencia), en dB, o `None` si no cabe.
fn suelo(bandas: &[f64], borde: usize, nyquist: f64) -> Option<(f64, f64)> {
    let hz = borde as f64 * BANDA_HZ;
    let desde_hz = (hz + SUELO_HUECO_HZ).min(nyquist * SUELO_DESDE_NYQUIST);
    let (desde, hasta) = (banda(desde_hz.max(hz + TRANSICION_HZ)), banda(nyquist * SUELO_HASTA_NYQUIST).min(bandas.len()));
    if hasta < desde + SUELO_BANDAS_MIN {
        return None;
    }
    let (ref_desde, ref_hasta) = if hz >= REFERENCIA_HASTA_HZ + REFERENCIA_BAJA_HASTA_HZ {
        (REFERENCIA_DESDE_HZ, REFERENCIA_HASTA_HZ)
    } else {
        (hz - REFERENCIA_BAJA_DESDE_HZ, hz - REFERENCIA_BAJA_HASTA_HZ)
    };
    let referencia = percentil(&bandas[banda(ref_desde)..banda(ref_hasta)], 0.5);
    Some((percentil(&bandas[desde..hasta], 0.5), referencia))
}

/// ¿Se ve el corte en casi todos los tramos que tienen señal junto a él? Un
/// tramo tiene señal si debajo del corte supera en `CAIDA_MIN_DB` lo que el
/// espectro medio deja encima, y muestra el corte si él mismo cae eso.
fn constante(bandas: &[f64], tramos: &[Vec<f64>], borde: usize) -> bool {
    let (ancho, separacion) = (banda(TRAMO_BANDA_HZ), banda(TRAMO_SEPARACION_HZ));
    let debajo = |t: &[f64]| {
        let trozo = t.get(borde.saturating_sub(separacion + ancho)..borde.saturating_sub(separacion))?;
        (!trozo.is_empty()).then(|| media_db(trozo))
    };
    let encima = |t: &[f64]| {
        let trozo = &t[(borde + separacion).min(t.len())..(borde + separacion + ancho).min(t.len())];
        (!trozo.is_empty()).then(|| percentil(trozo, 0.5))
    };
    let Some(encima_medio) = encima(bandas) else { return false };
    let leidos: Vec<&Vec<f64>> = tramos.iter().filter(|t| !t.is_empty()).collect();
    let mut con_senal = 0;
    let mut con_muro = 0;
    for t in &leidos {
        let (Some(d), Some(e)) = (debajo(t), encima(t)) else { continue };
        if d < encima_medio + CAIDA_MIN_DB {
            continue;
        }
        con_senal += 1;
        if d - e >= CAIDA_MIN_DB {
            con_muro += 1;
        }
    }
    let minimo = TRAMOS_CONSTANCIA_MIN.min(leidos.len()).max(1);
    con_senal >= minimo && con_muro as f64 >= FRACCION_CONSTANCIA * con_senal as f64
}

#[cfg(test)]
mod pruebas {
    use super::*;

    const NYQUIST: f64 = 22_050.0;
    const MUSICA_DB: f64 = -60.0;
    const SILENCIO_DB: f64 = -130.0;

    /// Espectro en bandas: música con pendiente suave hasta `hz` y luego lo
    /// que diga `encima(hz)`.
    fn espectro(corte_hz: f64, encima: impl Fn(f64) -> f64) -> Vec<f64> {
        let total = (NYQUIST * 0.995 / BANDA_HZ) as usize;
        (0..total)
            .map(|b| {
                let hz = b as f64 * BANDA_HZ;
                if hz < corte_hz { MUSICA_DB - hz / 2_000.0 } else { encima(hz) }
            })
            .collect()
    }

    #[test]
    fn un_muro_con_silencio_digital_en_toda_la_pista_es_seco() {
        let e = espectro(16_000.0, |_| SILENCIO_DB);
        let c = analizar(&e, &vec![e.clone(); 16], NYQUIST, None).unwrap();
        assert!((c.hz - 16_000.0).abs() <= BANDA_HZ, "{c:?}");
        assert_eq!((c.forma, c.constante, c.es_digital()), (Some(Forma::Seco), true, true));
    }

    #[test]
    fn en_una_pista_floja_el_redondeo_del_formato_es_silencio_digital() {
        // La música queda a solo 45 dB del redondeo: frente a la referencia no
        // llega a −58 dB, pero encima no hay más que el redondeo.
        let redondeo = MUSICA_DB - 45.0;
        let e = espectro(16_000.0, |_| redondeo);
        let c = analizar(&e, &vec![e.clone(); 16], NYQUIST, Some(redondeo)).unwrap();
        assert!(c.suelo_db.unwrap() > SUELO_DIGITAL_DB, "{c:?}");
        assert_eq!(c.forma, Some(Forma::Seco));
        let sin_formato = analizar(&e, &vec![e.clone(); 16], NYQUIST, None).unwrap();
        assert_eq!(sin_formato.forma, Some(Forma::ConRuido));
    }

    #[test]
    fn un_muro_con_ruido_encima_es_analogico() {
        let e = espectro(15_000.0, |_| MUSICA_DB - 35.0);
        let c = analizar(&e, &vec![e.clone(); 16], NYQUIST, None).unwrap();
        assert_eq!(c.forma, Some(Forma::ConRuido), "{c:?}");
        assert!(!c.es_digital());
    }

    #[test]
    fn una_caida_suave_hasta_el_silencio_es_gradual() {
        // 6 dB/kHz desde 12 kHz hasta el silencio.
        let e = espectro(12_000.0, |hz| (MUSICA_DB - 6.0 - (hz - 12_000.0) * 0.006).max(SILENCIO_DB));
        if let Some(c) = analizar(&e, &vec![e.clone(); 16], NYQUIST, None) {
            assert_ne!(c.forma, Some(Forma::Seco), "{c:?}");
        }
    }

    #[test]
    fn un_muro_que_solo_sale_en_un_pasaje_no_es_constante() {
        let oscuro = espectro(16_000.0, |_| SILENCIO_DB);
        let brillante = espectro(NYQUIST, |_| SILENCIO_DB);
        let mut tramos = vec![brillante; 15];
        tramos.push(oscuro.clone());
        let c = analizar(&oscuro, &tramos, NYQUIST, None).unwrap();
        assert_eq!(c.forma, Some(Forma::Seco));
        assert!(!c.constante && !c.es_digital(), "{c:?}");
    }
}
