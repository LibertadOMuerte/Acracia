//! Exportación de la EQ a otros programas (§5.1f). Cada archivo se vuelve
//! a importar idéntico con `perfiles::importar`:
//!
//! - **Squiglink / Equalizer APO**: `Preamp: -6.2 dB` y
//!   `Filter 1: ON PK Fc 105 Hz Gain 5.50 dB Q 0.700`, **exactamente** el
//!   texto que exporta squig.link: nada más en el archivo, Fc en Hz
//!   enteros, ganancia con 2 decimales y Q con 3 (squig.link rechaza con
//!   «invalid EQ» lo que se sale de ahí). Shelves como `LSC`/`HSC`
//!   (frecuencia central y Q, igual que aquí). Vuelve a importarse con las
//!   bandas redondeadas a esa precisión (< 0.01 dB de diferencia).
//! - **Wavelet**: `GraphicEQ: 20 13.83; 21 13.40; …` en las 127
//!   frecuencias de AutoEq, con la respuesta **real** del PEQ (bandas y
//!   curva gráfica) muestreada a la frecuencia a la que trabaja.
//! - **Poweramp**: el JSON de sus presets, con sus dos bandas de tono a
//!   0 dB delante como los que genera AutoEq.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::grafica::{Curva, Grafica, Interpolacion};
use super::peq::{Config, Filtros, Tipo};
use super::{rejilla_audible, AUDIBLE_DESDE_HZ, AUDIBLE_HASTA_HZ, HZ_POR_KHZ};

/// Frecuencias a las que calculan los biquads los programas de destino.
const FS_44K1: f64 = 44_100.0;
const FS_48K: f64 = 48_000.0;
/// El preamp se redondea hacia abajo a décimas de dB (con este margen para
/// que un valor exacto no baje otra décima).
const PREAMP_PASOS_POR_DB: f64 = 10.0;
const PREAMP_EPSILON: f64 = 1e-9;
/// Decimales que escribe squig.link.
const DECIMALES_PREAMP: usize = 1;
const DECIMALES_FRECUENCIA: usize = 0;
const DECIMALES_GANANCIA: usize = 2;
const DECIMALES_Q: usize = 3;
/// Pasos de las rejillas (de 20 Hz a 20 kHz, en escala logarítmica) con las
/// que se comparan el redondeo de squig.link, la curva de Wavelet y los
/// biquads del Cookbook.
const PUNTOS_REDONDEO: usize = 600;
const PUNTOS_WAVELET: usize = 1200;
const PUNTOS_COOKBOOK: usize = 400;
/// La comparación con la curva de Wavelet llega como mucho hasta aquí.
const HASTA_FRACCION_FS: f64 = 0.49;
/// Dos decimales en los puntos de Wavelet.
const CENTESIMAS: f64 = 100.0;
/// Diferencias por debajo de las cuales no se avisa (dB).
const ERROR_REDONDEO_DB: f64 = 0.01;
const DESVIACION_WAVELET_DB: f64 = 0.5;
const DIFERENCIA_COOKBOOK_DB: f64 = 0.5;
/// Poweramp: códigos de tipo de banda y los dos controles de tono (graves y
/// agudos: frecuencia y Q) que van primero, a 0 dB, como en AutoEq.
pub(super) const POWERAMP_GRAVES: i64 = 0;
pub(super) const POWERAMP_AGUDOS: i64 = 1;
pub(super) const POWERAMP_CAMPANA: i64 = 3;
const POWERAMP_TONO_GRAVES: (i64, f64) = (90, 0.8);
const POWERAMP_TONO_AGUDOS: (i64, f64) = (10_000, 0.6);
/// Frecuencias de la curva de Wavelet: las 127 que usa AutoEq
/// (`20·1.0563ⁿ` truncadas, hasta 19871 Hz).
pub const FRECUENCIAS_WAVELET: [u32; 127] = [
    20, 21, 22, 23, 24, 26, 27, 29, 30, 32, 34, 36, 38, 40, 43, 45, 48, 50, 53, 56, 59, 63, 66, 70, 74, 78, 83, 87, 92, 97, 103, 109,
    115, 121, 128, 136, 143, 151, 160, 169, 178, 188, 199, 210, 222, 235, 248, 262, 277, 292, 309, 326, 345, 364, 385, 406, 429, 453,
    479, 506, 534, 565, 596, 630, 665, 703, 743, 784, 829, 875, 924, 977, 1032, 1090, 1151, 1216, 1284, 1357, 1433, 1514, 1599, 1689,
    1784, 1885, 1991, 2103, 2221, 2347, 2479, 2618, 2766, 2921, 3086, 3260, 3443, 3637, 3842, 4058, 4287, 4528, 4783, 5052, 5337, 5637,
    5955, 6290, 6644, 7018, 7414, 7831, 8272, 8738, 9230, 9749, 10298, 10878, 11490, 12137, 12821, 13543, 14305, 15110, 15961, 16860,
    17809, 18812, 19871,
];

/// Programa para el que se exporta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Destino {
    Squiglink,
    Wavelet,
    Poweramp,
}

impl Destino {
    pub fn nombre(self) -> &'static str {
        match self {
            Destino::Squiglink => "Squiglink / Equalizer APO",
            Destino::Wavelet => "Wavelet (GraphicEQ)",
            Destino::Poweramp => "Poweramp",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Destino::Squiglink | Destino::Wavelet => "txt",
            Destino::Poweramp => "json",
        }
    }

    /// Final del nombre de archivo propuesto (como los de squig.link y
    /// AutoEq).
    pub fn sufijo(self) -> &'static str {
        match self {
            Destino::Squiglink => "Filters",
            Destino::Wavelet => "GraphicEQ",
            Destino::Poweramp => "Poweramp",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Exportado {
    pub texto: String,
    /// Una línea con lo que lleva el archivo.
    pub resumen: String,
    /// Lo que no se pudo llevar tal cual.
    pub avisos: Vec<String>,
}

/// Escribe `v` con al menos `decimales` decimales (como squig.link), o con
/// los que hagan falta para que se lea exactamente el mismo número.
fn numero(v: f64, decimales: usize) -> String {
    let v = if v == 0.0 { 0.0 } else { v }; // sin «-0.00»
    let corto = format!("{v:.decimales$}");
    if corto.parse::<f64>().ok() == Some(v) {
        corto
    } else {
        format!("{v}")
    }
}

/// Exporta `config` para `destino`. `fs` es la frecuencia a la que trabaja
/// el PEQ (la respuesta real de la curva de Wavelet depende de ella);
/// `nombre`, el del preset de Poweramp.
pub fn exportar(config: &Config, destino: Destino, fs: f64, nombre: &str) -> Result<Exportado, String> {
    // Se exporta la EQ aunque el interruptor general esté apagado.
    let mut c = config.clone().saneada();
    c.activado = true;
    c.medida = None;
    let grafica = c.grafica.as_ref().filter(|g| !g.plana()).cloned();
    let hay_bandas = c.bandas.iter().any(|b| b.activa && b.ganancia_db != 0.0);
    if !hay_bandas && grafica.is_none() && c.bandas.is_empty() {
        return Err("No hay ecualización que exportar: añade alguna banda o importa un perfil.".into());
    }
    let mut avisos = Vec::new();
    if !config.activado {
        avisos.push("El ecualizador está apagado; se exportó igualmente su curva.".into());
    }
    let r = match destino {
        Destino::Squiglink => squiglink(&c, grafica.as_ref(), &mut avisos),
        Destino::Wavelet => wavelet(&c, fs, &mut avisos),
        Destino::Poweramp => poweramp(&c, nombre, &mut avisos),
    }?;
    if destino != Destino::Wavelet && hay_bandas {
        if let Some(a) = aviso_cookbook(&c, destino) {
            avisos.push(a);
        }
    }
    Ok(Exportado { texto: r.0, resumen: r.1, avisos })
}

/// Preamp que se escribe: el manual o, con «Auto», el que evita recortes
/// con esta curva en cualquier programa (la mayor de las ganancias de la
/// curva analógica y de los biquads del Cookbook a 44.1 y 48 kHz, redondeada
/// hacia abajo a 0.1 dB).
fn preamp(c: &Config) -> f64 {
    if !c.preamp_auto {
        return c.preamp_db;
    }
    let mut realce: f64 = 0.0;
    for (filtros, fs) in [(c.filtros, FS_48K), (Filtros::Analogicos, FS_48K), (Filtros::Cookbook, FS_44K1), (Filtros::Cookbook, FS_48K)] {
        let mut x = c.clone();
        x.filtros = filtros;
        realce = realce.max(x.realce_maximo(fs));
    }
    // `+ 0.0`: sin realce, 0 y no −0.
    -((realce * PREAMP_PASOS_POR_DB - PREAMP_EPSILON).ceil().max(0.0) / PREAMP_PASOS_POR_DB) + 0.0
}

fn texto_preamp(db: f64) -> String {
    format!("{} dB", numero(db, DECIMALES_PREAMP))
}

/// Exactamente como squig.link: `Preamp: -0.2 dB` y una línea
/// `Filter N: ON PK Fc 3730 Hz Gain 0.00 dB Q 1.410` por banda, separadas
/// por `\n` y sin nada más (ni comentarios ni `GraphicEQ`), con esos
/// decimales fijos.
fn squiglink(c: &Config, grafica: Option<&Grafica>, avisos: &mut Vec<String>) -> Result<(String, String), String> {
    if c.bandas.is_empty() {
        return Err("Squig.link solo admite filtros paramétricos y esta EQ es una curva gráfica: expórtala para Wavelet.".into());
    }
    // Redondeado como lo escribe squig.link (sin «-0.0»).
    let fijo = |v: f64, d: usize| {
        let m = 10f64.powi(d as i32);
        (v * m).round() / m + 0.0
    };
    let p = fijo(preamp(c), DECIMALES_PREAMP);
    let mut lineas = vec![format!("Preamp: {p:.dp$} dB", dp = DECIMALES_PREAMP)];
    let mut redondeada = c.clone();
    redondeada.grafica = None;
    for (i, b) in c.bandas.iter().enumerate() {
        let tipo = match b.tipo {
            Tipo::Campana => "PK",
            Tipo::Graves => "LSC",
            Tipo::Agudos => "HSC",
        };
        let (f, g, q) = (fijo(b.frecuencia, DECIMALES_FRECUENCIA), fijo(b.ganancia_db, DECIMALES_GANANCIA), fijo(b.q, DECIMALES_Q));
        (redondeada.bandas[i].frecuencia, redondeada.bandas[i].ganancia_db, redondeada.bandas[i].q) = (f, g, q);
        lineas.push(format!(
            "Filter {}: {} {tipo} Fc {f:.df$} Hz Gain {g:.dg$} dB Q {q:.dq$}",
            i + 1,
            if b.activa { "ON" } else { "OFF" },
            df = DECIMALES_FRECUENCIA,
            dg = DECIMALES_GANANCIA,
            dq = DECIMALES_Q
        ));
    }
    if grafica.is_some() {
        avisos.push("Squig.link solo admite filtros: la curva gráfica no va en el archivo (expórtala para Wavelet).".into());
    }
    if redondeada.bandas != c.bandas {
        let mut exacta = c.clone();
        exacta.grafica = None;
        let f = rejilla_audible(AUDIBLE_HASTA_HZ, PUNTOS_REDONDEO);
        let (a, b) = (exacta.respuesta_db(FS_48K, &f), redondeada.respuesta_db(FS_48K, &f));
        let (error, donde) = f.iter().zip(a.iter().zip(&b)).map(|(&f, (x, y))| ((x - y).abs(), f)).fold((0.0, 0.0), |m, d| if d.0 > m.0 { d } else { m });
        avisos.push(if error < ERROR_REDONDEO_DB {
            format!("Squig.link redondea las bandas: la curva cambia menos de {ERROR_REDONDEO_DB} dB.")
        } else {
            format!(
                "Squig.link redondea las bandas: la curva cambia hasta {error:.2} dB (cerca de {}).",
                texto_frecuencia(donde)
            )
        });
    }
    if c.preamp_auto {
        avisos.push(format!(
            "Squig.link no tiene preamp automático: se escribió {}, lo justo para no recortar. Al reimportarlo puedes activar «Auto».",
            texto_preamp(p)
        ));
    }
    let n = c.bandas.len();
    let resumen = format!("{n} {} · preamp {}", if n == 1 { "filtro" } else { "filtros" }, texto_preamp(p));
    Ok((lineas.join("\n"), resumen))
}

/// Puntos de la curva de Wavelet: respuesta real del PEQ (sin preamp) en
/// las frecuencias de AutoEq, con dos decimales.
pub fn puntos_wavelet(c: &Config, fs: f64) -> Vec<[f64; 2]> {
    let f: Vec<f64> = FRECUENCIAS_WAVELET.iter().map(|&f| f as f64).collect();
    let r = c.respuesta_db(fs, &f);
    f.iter().zip(r).map(|(&f, db)| [f, ((db * CENTESIMAS).round() / CENTESIMAS) + 0.0]).collect()
}

/// Mayor diferencia entre la respuesta real del PEQ y la curva de puntos
/// unida con rectas (como la lee Wavelet y este reproductor), de 20 Hz a
/// 20 kHz o Nyquist: (dB, Hz).
pub fn desviacion_wavelet(c: &Config, fs: f64, puntos: &[[f64; 2]]) -> (f64, f64) {
    let hasta = AUDIBLE_HASTA_HZ.min(HASTA_FRACCION_FS * fs);
    let f = rejilla_audible(hasta, PUNTOS_WAVELET);
    let real = c.respuesta_db(fs, &f);
    let curva = Curva::con(puntos, Interpolacion::Lineal);
    f.iter().zip(real).map(|(&f, r)| ((curva.db(f) - r).abs(), f)).fold((0.0, AUDIBLE_DESDE_HZ), |m, d| if d.0 > m.0 { d } else { m })
}

fn wavelet(c: &Config, fs: f64, avisos: &mut Vec<String>) -> Result<(String, String), String> {
    let puntos = puntos_wavelet(c, fs);
    if puntos.iter().all(|p| p[1] == 0.0) {
        return Err("La curva es plana: no hay ecualización que exportar.".into());
    }
    let texto = format!(
        "GraphicEQ: {}",
        puntos.iter().map(|p| format!("{} {:.2}", p[0], p[1])).collect::<Vec<_>>().join("; ")
    );
    let (error, donde) = desviacion_wavelet(c, fs, &puntos);
    if error > DESVIACION_WAVELET_DB {
        avisos.push(format!(
            "Con {} puntos la curva se desvía hasta {error:.1} dB de la del PEQ cerca de {} (bandas muy estrechas). El resto sigue la curva con menos de {DESVIACION_WAVELET_DB} dB.",
            FRECUENCIAS_WAVELET.len(),
            texto_frecuencia(donde)
        ));
    }
    if !c.preamp_auto && c.preamp_db != 0.0 {
        avisos.push(format!(
            "El formato GraphicEQ de Wavelet no lleva preamp: el de {} no va en el archivo.",
            texto_preamp(c.preamp_db)
        ));
    }
    if c.bandas.iter().any(|b| !b.activa && b.ganancia_db != 0.0) {
        avisos.push("Las bandas desactivadas no suenan y no forman parte de la curva.".into());
    }
    let khz = fs / HZ_POR_KHZ;
    let resumen = format!(
        "curva de {} puntos (respuesta real a {} kHz, desviación máx. {error:.2} dB)",
        FRECUENCIAS_WAVELET.len(),
        if khz.fract() == 0.0 { format!("{khz:.0}") } else { format!("{khz:.1}") }
    );
    Ok((texto, resumen))
}

fn poweramp(c: &Config, nombre: &str, avisos: &mut Vec<String>) -> Result<(String, String), String> {
    let exportables: Vec<_> = c.bandas.iter().filter(|b| b.activa && b.ganancia_db != 0.0).collect();
    if c.grafica.as_ref().is_some_and(|g| !g.plana()) {
        if exportables.is_empty() {
            return Err("Poweramp solo admite bandas paramétricas y esta EQ es una curva gráfica: expórtala para Wavelet.".into());
        }
        avisos.push("Poweramp solo admite bandas: la curva gráfica no va en el archivo (expórtala para Wavelet).".into());
    }
    let desactivadas = c.bandas.iter().filter(|b| !b.activa && b.ganancia_db != 0.0).count();
    if desactivadas > 0 {
        avisos.push(format!(
            "Poweramp no tiene bandas desactivadas: {} no {} en el archivo.",
            if desactivadas == 1 { "la desactivada".to_string() } else { format!("las {desactivadas} desactivadas") },
            if desactivadas == 1 { "va" } else { "van" }
        ));
    }
    if c.bandas.iter().any(|b| b.activa && b.ganancia_db == 0.0) {
        avisos.push("Las bandas a 0 dB no cambian nada y no van en el archivo.".into());
    }
    let mut sin_grafica = c.clone();
    sin_grafica.grafica = None;
    let p = preamp(&sin_grafica);
    if c.preamp_auto {
        avisos.push(format!(
            "Poweramp no tiene preamp «Auto»: se escribió {}, lo justo para no recortar.",
            texto_preamp(p)
        ));
    }
    let frecuencia = |f: f64| if f.fract() == 0.0 { json!(f as i64) } else { json!(f) };
    // Las dos primeras son los controles de tono de Poweramp (graves y
    // agudos), a 0 dB, como en los presets de AutoEq.
    let tono = |tipo: i64, (frecuencia, q): (i64, f64)| {
        json!({"type": tipo, "channels": 0, "frequency": frecuencia, "q": q, "gain": 0.0, "color": 0})
    };
    let mut bandas = vec![tono(POWERAMP_GRAVES, POWERAMP_TONO_GRAVES), tono(POWERAMP_AGUDOS, POWERAMP_TONO_AGUDOS)];
    for b in &exportables {
        let tipo = match b.tipo {
            Tipo::Graves => POWERAMP_GRAVES,
            Tipo::Agudos => POWERAMP_AGUDOS,
            Tipo::Campana => POWERAMP_CAMPANA,
        };
        bandas.push(json!({
            "type": tipo,
            "channels": 0,
            "frequency": frecuencia(b.frecuencia),
            "q": b.q,
            "gain": b.ganancia_db,
            "color": 0
        }));
    }
    let nombre = if nombre.trim().is_empty() { "Acracia" } else { nombre.trim() };
    let preset = Value::Array(vec![json!({
        "name": nombre,
        "preamp": p,
        "parametric": true,
        "bands": bandas
    })]);
    let texto = serde_json::to_string_pretty(&preset).map_err(|e| e.to_string())?;
    let n = exportables.len();
    let resumen = format!("{n} {} · preamp {}", if n == 1 { "banda" } else { "bandas" }, texto_preamp(p));
    Ok((texto, resumen))
}

fn texto_frecuencia(f: f64) -> String {
    if f >= HZ_POR_KHZ {
        format!("{} kHz", format!("{:.1}", f / HZ_POR_KHZ).trim_end_matches(".0"))
    } else {
        format!("{f:.0} Hz")
    }
}

/// Squig.link, APO y Poweramp calculan las bandas con biquads del
/// Cookbook: si aquí suenan con la curva analógica, se dice cuánto cambian
/// los agudos allí (a 44.1 kHz, hasta 20 kHz).
fn aviso_cookbook(c: &Config, destino: Destino) -> Option<String> {
    if c.filtros == Filtros::Cookbook {
        return None;
    }
    let mut x = c.clone();
    x.grafica = None;
    if destino == Destino::Poweramp {
        x.bandas.retain(|b| b.activa);
    }
    let f = rejilla_audible(AUDIBLE_HASTA_HZ, PUNTOS_COOKBOOK);
    let analogica = x.respuesta_db(FS_44K1, &f);
    x.filtros = Filtros::Cookbook;
    let cookbook = x.respuesta_db(FS_44K1, &f);
    let (d, donde) = f
        .iter()
        .zip(analogica.iter().zip(&cookbook))
        .map(|(&f, (a, b))| (b - a, f))
        .fold((0.0f64, 0.0f64), |m, d| if d.0.abs() > m.0.abs() { d } else { m });
    (d.abs() >= DIFERENCIA_COOKBOOK_DB).then(|| {
        let programa = if destino == Destino::Poweramp { "Poweramp calcula" } else { "Squig.link y Equalizer APO calculan" };
        format!(
            "{programa} las bandas con el Cookbook: a 44.1 kHz habrá {:.1} dB {} a {} que aquí (a 88.2 kHz o más, casi igual).",
            d.abs(),
            if d < 0.0 { "menos" } else { "más" },
            texto_frecuencia(donde)
        )
    })
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use crate::audio::perfiles::importar;
    use crate::audio::peq::Banda;

    fn banda(id: u32, tipo: Tipo, frecuencia: f64, ganancia_db: f64, q: f64, activa: bool) -> Banda {
        Banda { id, tipo, frecuencia, ganancia_db, q, activa }
    }

    /// EQ con todo lo que puede llevar un perfil: decimales largos (de
    /// Poweramp o AutoEq), frecuencias con decimales, shelves, una banda
    /// apagada y otra a 0 dB, ids no consecutivos.
    fn completa() -> Config {
        Config {
            activado: true,
            preamp_db: -7.25,
            preamp_auto: false,
            bandas: vec![
                banda(3, Tipo::Graves, 27.5, 15.0, 0.7989561, true),
                banda(5, Tipo::Campana, 38.0, 3.6674619, 0.90083522, true),
                banda(6, Tipo::Campana, 319.0, 0.081814468, 4.0, true),
                banda(9, Tipo::Campana, 2800.0, -4.0, 1.41, false),
                banda(10, Tipo::Campana, 3730.0, 0.0, 1.41, true),
                banda(11, Tipo::Agudos, 12343.0, -2.3817711, 0.93655008, true),
            ],
            grafica: None,
            medida: None,
            filtros: Filtros::Analogicos,
        }
    }

    fn clave(b: &Banda) -> (Tipo, f64, f64, f64, bool) {
        (b.tipo, b.frecuencia, b.ganancia_db, b.q, b.activa)
    }

    #[test]
    fn numeros_como_squiglink_y_exactos() {
        assert_eq!(numero(3730.0, 0), "3730");
        assert_eq!(numero(27.5, 0), "27.5");
        assert_eq!(numero(0.0, 2), "0.00");
        assert_eq!(numero(-0.0, 2), "0.00");
        assert_eq!(numero(1.41, 3), "1.410");
        assert_eq!(numero(-0.2, 1), "-0.2");
        assert_eq!(numero(0.7989561, 3), "0.7989561");
        assert_eq!(numero(-2.3817711, 2), "-2.3817711");
    }

    /// Los dos archivos de squig.link que adjuntó el usuario: importarlos y
    /// volver a exportarlos da el mismo texto, byte a byte.
    #[test]
    fn squiglink_ida_y_vuelta_byte_a_byte() {
        let seis = "Preamp: -0.2 dB\nFilter 1: ON PK Fc 3730 Hz Gain 0.00 dB Q 1.410\nFilter 2: ON PK Fc 239 Hz Gain 0.00 dB Q 1.410\nFilter 3: ON PK Fc 161 Hz Gain 0.00 dB Q 1.410\nFilter 4: ON PK Fc 134 Hz Gain 0.00 dB Q 1.410\nFilter 5: ON PK Fc 718 Hz Gain 0.00 dB Q 1.410\nFilter 6: ON PK Fc 146 Hz Gain 0.00 dB Q 1.410";
        let fc = [835, 227, 49, 3016, 6353, 1197, 118, 201, 1444, 2013, 2844, 6561, 3648, 165, 623, 217, 495, 76];
        let dieciocho = std::iter::once("Preamp: -0.2 dB".to_string())
            .chain(fc.iter().enumerate().map(|(i, f)| format!("Filter {}: ON PK Fc {f} Hz Gain 0.00 dB Q 1.410", i + 1)))
            .collect::<Vec<_>>()
            .join("\n");
        for original in [seis, dieciocho.as_str()] {
            let r = importar(original, "SENNHEISER HD 660S Filters.txt").unwrap();
            assert_eq!(r.config.bandas.len(), original.lines().count() - 1, "las bandas a 0 dB se conservan");
            let e = exportar(&r.config, Destino::Squiglink, 44_100.0, "").unwrap();
            assert_eq!(e.texto, original);
            assert!(e.avisos.is_empty(), "{:?}", e.avisos);
        }
    }

    /// Cada línea tiene la forma exacta que escribe squig.link.
    fn forma_squiglink(texto: &str) {
        let decimales = |t: &str, d: usize| {
            let t = t.strip_prefix('-').unwrap_or(t);
            let (e, f) = t.split_once('.').unwrap_or((t, ""));
            !e.is_empty() && e.bytes().all(|c| c.is_ascii_digit()) && f.len() == d && f.bytes().all(|c| c.is_ascii_digit())
        };
        let mut lineas = texto.split('\n');
        let p = lineas.next().unwrap();
        let v = p.strip_prefix("Preamp: ").and_then(|r| r.strip_suffix(" dB")).unwrap_or_else(|| panic!("{p}"));
        assert!(decimales(v, 1), "{p}");
        for (i, l) in lineas.enumerate() {
            let t: Vec<&str> = l.split(' ').collect();
            assert_eq!(t.len(), 12, "{l}");
            assert_eq!(t[0], "Filter");
            assert_eq!(t[1], format!("{}:", i + 1));
            assert!(["ON", "OFF"].contains(&t[2]) && ["PK", "LSC", "HSC"].contains(&t[3]), "{l}");
            assert_eq!((t[4], t[6], t[7], t[9], t[10]), ("Fc", "Hz", "Gain", "dB", "Q"), "{l}");
            assert!(decimales(t[5], 0) && !t[5].starts_with('-'), "{l}");
            assert!(decimales(t[8], 2) && decimales(t[11], 3), "{l}");
        }
        assert!(!texto.ends_with('\n') && !texto.contains('\r') && !texto.contains('#'));
    }

    #[test]
    fn squiglink_ida_y_vuelta() {
        let mut casos = vec![completa()];
        // Preamp automático y shelves con Q alto.
        let mut c = completa();
        c.preamp_auto = true;
        c.bandas.push(banda(20, Tipo::Agudos, 8000.0, 6.0, 2.5, true));
        casos.push(c);
        // Con curva gráfica: no va en el archivo.
        let mut c = completa();
        c.grafica = Some(crate::audio::grafica::pruebas::ejemplo());
        casos.push(c);
        for original in casos {
            let e = exportar(&original, Destino::Squiglink, 48_000.0, "").unwrap();
            forma_squiglink(&e.texto);
            assert_eq!(e.avisos.iter().any(|a| a.contains("curva gráfica")), original.grafica.is_some());
            assert!(e.avisos.iter().any(|a| a.contains("redondea")), "{:?}", e.avisos);
            let r = importar(&e.texto, "x.txt").unwrap();
            let c = r.config;
            assert!(!c.preamp_auto && c.grafica.is_none());
            assert_eq!(c.bandas.len(), original.bandas.len());
            for (a, b) in c.bandas.iter().zip(&original.bandas) {
                assert_eq!((a.tipo, a.activa), (b.tipo, b.activa));
                assert!((a.frecuencia - b.frecuencia).abs() <= 0.5 && (a.ganancia_db - b.ganancia_db).abs() <= 0.005 && (a.q - b.q).abs() <= 0.0005, "{a:?} {b:?}");
            }
            assert!(r.avisos.iter().all(|a| a.contains("se desvía") || a.contains("puede recortar")), "{:?}", r.avisos);
            // La misma curva salvo el redondeo.
            let mut sin_grafica = original.clone();
            sin_grafica.grafica = None;
            let f: Vec<f64> = (0..=200).map(|i| 20.0 * 1000f64.powf(i as f64 / 200.0)).collect();
            let (a, b) = (sin_grafica.respuesta_db(48_000.0, &f), c.respuesta_db(48_000.0, &f));
            let error = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).fold(0.0, f64::max);
            // La banda de 27.5 Hz pasa a 28 Hz: el aviso dice cuánto cambia.
            assert!(error < 0.3, "{error}");
            assert!(e.avisos.iter().any(|a| a.contains(&format!("{error:.2} dB"))), "{error} {:?}", e.avisos);
        }
    }

    #[test]
    fn squiglink_no_admite_solo_una_curva_grafica() {
        let c = Config { grafica: Some(crate::audio::grafica::pruebas::ejemplo()), preamp_auto: true, ..Default::default() };
        assert!(exportar(&c, Destino::Squiglink, 44_100.0, "").unwrap_err().contains("Wavelet"));
    }

    #[test]
    fn preamp_auto_evita_recortes_en_cualquier_programa() {
        let mut c = completa();
        c.preamp_auto = true;
        let e = exportar(&c, Destino::Squiglink, 44_100.0, "").unwrap();
        let p: f64 = e.texto.lines().find_map(|l| l.strip_prefix("Preamp: ")).unwrap().trim_end_matches(" dB").parse().unwrap();
        for (filtros, fs) in [(Filtros::Analogicos, 44_100.0), (Filtros::Cookbook, 44_100.0), (Filtros::Cookbook, 48_000.0)] {
            let mut x = c.clone();
            x.filtros = filtros;
            assert!(p + x.realce_maximo(fs) <= 1e-9, "{p} + {}", x.realce_maximo(fs));
        }
        assert!(p + c.realce_maximo(48_000.0) > -0.1);
        assert!(e.avisos.iter().any(|a| a.contains("preamp automático")), "{:?}", e.avisos);
    }

    #[test]
    fn poweramp_ida_y_vuelta() {
        for auto in [false, true] {
            let mut original = completa();
            original.preamp_auto = auto;
            let e = exportar(&original, Destino::Poweramp, 44_100.0, "HD 660S").unwrap();
            let json: Value = serde_json::from_str(&e.texto).unwrap();
            assert_eq!(json[0]["name"], "HD 660S");
            assert_eq!(json[0]["bands"][0]["gain"], 0.0);
            assert_eq!(json[0]["bands"][2]["frequency"], 27.5);
            assert_eq!(json[0]["bands"][3]["frequency"], 38, "frecuencia entera como en Poweramp");
            let r = importar(&e.texto, "x.json").unwrap();
            assert!(r.elegir_filtros);
            let esperadas: Vec<_> = original.bandas.iter().filter(|b| b.activa && b.ganancia_db != 0.0).map(clave).collect();
            assert_eq!(r.config.bandas.iter().map(clave).collect::<Vec<_>>(), esperadas);
            assert_eq!(r.config.preamp_db, if auto { preamp(&original) } else { -7.25 });
            assert!(e.avisos.iter().any(|a| a.contains("desactivada")), "{:?}", e.avisos);
            assert_eq!(e.avisos.iter().any(|a| a.contains("«Auto»")), auto);
            // Suena igual: las bandas que no se exportan no sonaban.
            let f: Vec<f64> = (0..=200).map(|i| 20.0 * 1000f64.powf(i as f64 / 200.0)).collect();
            let (a, b) = (original.respuesta_db(48_000.0, &f), r.config.respuesta_db(48_000.0, &f));
            assert!(a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-9));
        }
    }

    #[test]
    fn poweramp_avisa_de_la_diferencia_cookbook() {
        let mut c = completa();
        c.bandas.push(banda(30, Tipo::Campana, 15_000.0, 6.0, 2.0, true));
        let e = exportar(&c, Destino::Poweramp, 44_100.0, "").unwrap();
        assert!(e.avisos.iter().any(|a| a.contains("Cookbook") && a.contains("menos")), "{:?}", e.avisos);
        c.filtros = Filtros::Cookbook;
        let e = exportar(&c, Destino::Poweramp, 44_100.0, "").unwrap();
        assert!(!e.avisos.iter().any(|a| a.contains("Cookbook")), "{:?}", e.avisos);
    }

    #[test]
    fn poweramp_no_admite_solo_una_curva_grafica() {
        let c = Config { grafica: Some(crate::audio::grafica::pruebas::ejemplo()), preamp_auto: true, ..Default::default() };
        assert!(exportar(&c, Destino::Poweramp, 44_100.0, "").unwrap_err().contains("Wavelet"));
    }

    /// La curva de Wavelet vuelve a importarse como curva gráfica y suena
    /// igual que las bandas: se compara la respuesta real de los dos PEQ
    /// (bandas con biquads y FIR de la curva importada).
    #[test]
    fn wavelet_ida_y_vuelta() {
        for fs in [44_100.0, 96_000.0] {
            let mut original = completa();
            original.preamp_auto = true;
            let e = exportar(&original, Destino::Wavelet, fs, "").unwrap();
            assert!(e.texto.starts_with("GraphicEQ: 20 "), "{}", &e.texto[..40]);
            assert_eq!(e.texto.matches(';').count(), 126);
            let r = importar(&e.texto, "x.txt").unwrap();
            assert_eq!(r.formato, "Wavelet / AutoEq (GraphicEQ)");
            let g = r.config.grafica.as_ref().unwrap();
            assert_eq!(g.puntos, puntos_wavelet(&original, fs));
            assert!(r.config.preamp_auto);
            let hasta = 19_871.0f64;
            let f: Vec<f64> = (0..=600).map(|i| 20.0 * (hasta / 20.0).powf(i as f64 / 600.0)).collect();
            let (a, b) = (original.respuesta_db(fs, &f), r.config.respuesta_db(fs, &f));
            let (error, donde) = f.iter().zip(a.iter().zip(&b)).map(|(&f, (x, y))| ((x - y).abs(), f)).fold((0.0, 0.0), |m, d| if d.0 > m.0 { d } else { m });
            assert!(error < 0.2, "a {fs} Hz: {error:.3} dB a {donde:.0} Hz");
            // El nivel de los puntos es el de la respuesta, sin normalizar.
            assert!((g.puntos[0][1] - a[0]).abs() < 0.01);
        }
    }

    #[test]
    fn wavelet_de_una_curva_grafica() {
        let original = Config { grafica: Some(crate::audio::grafica::pruebas::ejemplo()), preamp_auto: true, ..Default::default() };
        let e = exportar(&original, Destino::Wavelet, 48_000.0, "").unwrap();
        let r = importar(&e.texto, "x.txt").unwrap();
        let f: Vec<f64> = (0..=300).map(|i| 25.0 * (19_000.0f64 / 25.0).powf(i as f64 / 300.0)).collect();
        let (a, b) = (original.respuesta_db(48_000.0, &f), r.config.respuesta_db(48_000.0, &f));
        let error = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).fold(0.0, f64::max);
        assert!(error < 0.2, "{error}");
    }

    #[test]
    fn wavelet_avisa_de_bandas_muy_estrechas() {
        let c = Config { bandas: vec![banda(1, Tipo::Campana, 3000.0, -9.0, 12.0, true)], ..Default::default() };
        let e = exportar(&c, Destino::Wavelet, 48_000.0, "").unwrap();
        assert!(e.avisos.iter().any(|a| a.contains("se desvía")), "{:?}", e.avisos);
        let ancha = Config { bandas: vec![banda(1, Tipo::Campana, 3000.0, -9.0, 1.0, true)], ..Default::default() };
        assert!(exportar(&ancha, Destino::Wavelet, 48_000.0, "").unwrap().avisos.is_empty());
    }

    /// Con los perfiles reales del usuario (`PERFILES_DIR`): importa cada
    /// uno, lo exporta a los tres formatos, lo vuelve a importar y dice
    /// cuánto se separa la respuesta.
    #[test]
    #[ignore]
    fn perfiles_reales() {
        let Ok(dir) = std::env::var("PERFILES_DIR") else { return };
        let mut rutas: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
        rutas.sort();
        for ruta in rutas {
            let texto = crate::audio::perfiles::leer_texto(&std::fs::read(&ruta).unwrap()).unwrap();
            let Ok(r) = importar(&texto, "x") else { continue };
            println!("{} · {}", ruta.file_name().unwrap().to_string_lossy(), r.formato);
            for fs in [44_100.0, 96_000.0] {
                let f: Vec<f64> = (0..=600).map(|i| 20.0 * (19_871.0f64 / 20.0).powf(i as f64 / 600.0)).collect();
                let a = r.config.respuesta_db(fs, &f);
                for destino in [Destino::Squiglink, Destino::Wavelet, Destino::Poweramp] {
                    match exportar(&r.config, destino, fs, "x") {
                        Ok(e) => {
                            if let Ok(salida) = std::env::var("EXPORTAR_DIR") {
                                let nombre = format!("{} {} {}.{}", ruta.file_stem().unwrap().to_string_lossy(), fs as u32, destino.sufijo(), destino.extension());
                                std::fs::write(std::path::Path::new(&salida).join(nombre), &e.texto).unwrap();
                            }
                            let v = importar(&e.texto, "x").unwrap();
                            let b = v.config.respuesta_db(fs, &f);
                            let (error, donde) = f.iter().zip(a.iter().zip(&b)).map(|(&f, (x, y))| ((x - y).abs(), f)).fold((0.0, 0.0), |m, d| if d.0 > m.0 { d } else { m });
                            println!("  {fs} Hz {:<26} {error:.3} dB a {donde:.0} Hz · {} · {:?}", destino.nombre(), e.resumen, e.avisos);
                        }
                        Err(e) => println!("  {fs} Hz {:<26} {e}", destino.nombre()),
                    }
                }
            }
        }
    }

    #[test]
    fn nada_que_exportar() {
        assert!(exportar(&Config::default(), Destino::Squiglink, 44_100.0, "").is_err());
        assert!(exportar(&Config::default(), Destino::Wavelet, 44_100.0, "").is_err());
    }
}
