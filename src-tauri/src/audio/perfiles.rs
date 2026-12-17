//! Importación de perfiles de ecualización de otros programas, con
//! detección automática del formato:
//!
//! - **Equalizer APO**, paramétrico: `Preamp: -6 dB`,
//!   `Filter 1: ON PK Fc 100 Hz Gain -3 dB Q 1.41` (también `LSC`, `HSC`,
//!   `LS`, `HS`, `PEQ`, ancho en `BW Oct`, pendiente en dB).
//! - **Equalizer APO**, curva del editor gráfico:
//!   `GraphicEq:f0="10" … v0="15.5" … FilterLength="8191"`.
//! - **Wavelet / AutoEq** (`GraphicEQ: 20 13.83; 21 13.40; …`), que es
//!   también la sintaxis `GraphicEQ:` de APO.
//! - **Poweramp**: JSON con `preamp` y `bands` (`type` 0 = shelf de graves,
//!   1 = shelf de agudos, 3 = campana).
//!
//! Las bandas paramétricas van al PEQ de biquads *matched*; las curvas
//! gráficas, al FIR de fase mínima (`grafica.rs`).

use serde::Serialize;
use serde_json::Value;

use super::grafica::{Curva, Grafica, Interpolacion};
use super::exportacion::{POWERAMP_AGUDOS, POWERAMP_CAMPANA, POWERAMP_GRAVES};
use super::peq::{desviacion_maxima, Banda, Config, Medida, Tipo, BANDAS_MAX, DB_A, DB_RAIZ_A, FRECUENCIA_MAX, FRECUENCIA_MIN, GANANCIA_MAX, Q_MAX, Q_MIN};
use super::HZ_POR_KHZ;

/// Marcas de orden de bytes al principio de un texto.
const BOM_UTF16_LE: [u8; 2] = [0xFF, 0xFE];
const BOM_UTF16_BE: [u8; 2] = [0xFE, 0xFF];
const BOM_UTF8: [u8; 3] = [0xEF, 0xBB, 0xBF];
/// Se avisa de las bandas que a 44.1 kHz se desvían de su curva más que
/// esto, y del preamp manual que deja sin compensar (a 48 kHz) más que esto.
const FS_DESVIACION: f64 = 44_100.0;
const DESVIACION_AVISO_DB: f64 = 1.0;
const FS_MARGEN: f64 = 48_000.0;
const MARGEN_RECORTE_DB: f64 = 0.05;
/// Pendiente S de un shelf: límites, la de APO sin más datos y los dB por
/// octava que valen S = 1.
const PENDIENTE_MIN: f64 = 0.01;
const PENDIENTE_MAX: f64 = 4.0;
const PENDIENTE_POR_DEFECTO: f64 = 0.9;
const DB_OCTAVA_POR_PENDIENTE: f64 = 12.0;
/// Q de las bandas de Poweramp que no lo traen.
const Q_CAMPANA_POR_DEFECTO: f64 = 1.41;
const Q_SHELF_POR_DEFECTO: f64 = 0.707;
/// `channels` de Poweramp: los dos (0, o 3 como máscara), izquierdo o derecho.
const CANALES_AMBOS: i64 = 0;
const CANAL_IZQUIERDO: i64 = 1;
const CANAL_DERECHO: i64 = 2;
const CANALES_MASCARA: i64 = 3;
/// Una medida necesita al menos estas filas y cubrir al menos esta razón
/// entre la frecuencia más alta y la más baja (una década).
const PUNTOS_MEDIDA_MIN: usize = 10;
const RANGO_MEDIDA_MIN: f64 = 10.0;

#[derive(Debug, Clone, Serialize)]
pub struct Importado {
    /// Formato detectado, para mostrarlo.
    pub formato: String,
    pub config: Config,
    /// Lo que no se pudo trasladar tal cual.
    pub avisos: Vec<String>,
    /// El perfil viene de un programa con biquads del *Cookbook* (Poweramp):
    /// la interfaz ofrece elegir entre la curva analógica y sonar como allí.
    pub elegir_filtros: bool,
}

/// Lee un archivo de perfil (UTF-8, o UTF-16 con BOM como los guarda el
/// Bloc de notas).
pub fn leer_texto(bytes: &[u8]) -> Result<String, String> {
    let utf16 = |bytes: &[u8], le: bool| {
        let unidades: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
            .collect();
        String::from_utf16_lossy(&unidades)
    };
    if let Some(resto) = bytes.strip_prefix(&BOM_UTF16_LE) {
        Ok(utf16(resto, true))
    } else if let Some(resto) = bytes.strip_prefix(&BOM_UTF16_BE) {
        Ok(utf16(resto, false))
    } else {
        Ok(String::from_utf8_lossy(bytes.strip_prefix(&BOM_UTF8).unwrap_or(bytes)).into_owned())
    }
}

/// Detecta el formato e importa. `nombre` es el nombre del archivo (sin
/// ruta), para el nombre de la curva.
pub fn importar(texto: &str, nombre: &str) -> Result<Importado, String> {
    let texto = texto.trim_start_matches('\u{feff}').trim();
    if texto.is_empty() {
        return Err("El archivo está vacío".into());
    }
    let mut r = if texto.starts_with('[') || texto.starts_with('{') {
        poweramp(texto)?
    } else {
        apo(texto, nombre)?
    };
    r.config = r.config.saneada();
    if let Some(g) = &mut r.config.grafica {
        g.nombre = nombre.to_string();
    }
    // Bandas que un filtro de segundo orden no puede seguir a 44.1 kHz
    // (shelves con Q alto en agudos): se dice cuánto se desvían.
    for (i, b) in r.config.bandas.iter().enumerate().filter(|(_, b)| b.activa) {
        let (error, donde) = desviacion_maxima(b.tipo, b.frecuencia, b.ganancia_db, b.q, FS_DESVIACION);
        if error > DESVIACION_AVISO_DB {
            r.avisos.push(format!(
                "Banda {} ({} a {:.0} Hz, Q {:.2}): a 44.1/48 kHz se desvía hasta {error:.1} dB de su curva cerca de {:.1} kHz (resonancia pegada a Nyquist). A 88.2 kHz o más suena exacta.",
                i + 1,
                match b.tipo {
                    Tipo::Campana => "campana",
                    Tipo::Graves => "shelf de graves",
                    Tipo::Agudos => "shelf de agudos",
                },
                b.frecuencia,
                b.q,
                donde / HZ_POR_KHZ
            ));
        }
    }
    // Un preamp manual que no compensa el realce puede recortar.
    if !r.config.preamp_auto {
        let margen = r.config.realce_maximo(FS_MARGEN) + r.config.preamp_db;
        if margen > MARGEN_RECORTE_DB {
            r.avisos.push(format!(
                "El preamp del perfil ({:+.1} dB) deja {:.1} dB sin compensar y puede recortar. Activa «Auto».",
                r.config.preamp_db, margen
            ));
        }
    }
    Ok(r)
}

fn numero(s: &str) -> Option<f64> {
    let s = s.trim().trim_matches('"');
    s.parse::<f64>().ok().or_else(|| s.replace(',', ".").parse().ok()).filter(|v: &f64| v.is_finite())
}

/// Q de un *shelf* a partir de la pendiente S (definición del Cookbook,
/// la misma que usa Equalizer APO).
fn q_de_pendiente(ganancia_db: f64, s: f64) -> f64 {
    let a = 10f64.powf(ganancia_db / DB_A);
    let s = s.clamp(PENDIENTE_MIN, PENDIENTE_MAX);
    let v = (a + 1.0 / a) * (1.0 / s - 1.0) + 2.0;
    // v ≤ 0 sería un shelf imposible (S demasiado grande para la ganancia).
    1.0 / v.max(1.0 / (Q_MAX * Q_MAX)).sqrt()
}

/// Pendiente S equivalente a un Q (inversa de `q_de_pendiente`, como la
/// calcula APO para convertir la frecuencia de esquina).
fn pendiente_de_q(ganancia_db: f64, q: f64) -> f64 {
    let a = 10f64.powf(ganancia_db / DB_A);
    1.0 / ((1.0 / (q * q) - 2.0) / (a + 1.0 / a) + 1.0)
}

/// Q equivalente a un ancho de banda en octavas.
fn q_de_octavas(bw: f64) -> f64 {
    let p = 2f64.powf(bw);
    p.sqrt() / (p - 1.0)
}

/// Canal de un perfil de APO para el que se lee la configuración. El PEQ
/// aplica las mismas bandas a los dos canales, así que se lee una vez para
/// cada uno y se comparan.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Canal {
    Izquierdo,
    Derecho,
}

impl Canal {
    /// ¿La lista de `Channel:` (en mayúsculas) incluye este canal? En
    /// estéreo L es el canal 1 y R el 2.
    fn en(self, lista: &[String]) -> bool {
        let (nombre, numero) = match self {
            Canal::Izquierdo => ("L", "1"),
            Canal::Derecho => ("R", "2"),
        };
        lista.iter().any(|c| c == "ALL" || c == nombre || c == numero)
    }
}

/// Lo que se lee de un perfil de APO para un canal.
#[derive(Default)]
struct Apo {
    preamp: Option<f64>,
    bandas: Vec<Banda>,
    graficas: Vec<Vec<[f64; 2]>>,
    editor_grafico: bool,
    avisos: Vec<String>,
    omitidos: Vec<String>,
    reconocidas: usize,
    /// Hubo secciones `Channel:` que no son «all».
    por_canal: bool,
    /// Expresiones de los bloques `If:` (se carga solo la primera rama).
    condiciones: Vec<String>,
    /// Patrones de `Device:` distintos de «all» (se carga solo el primero).
    dispositivos: Vec<String>,
    /// Hubo órdenes en secciones solo de captura (micrófono).
    captura: bool,
}

impl Apo {
    /// ¿Suena lo mismo en este canal que en `otro`?
    fn igual_que(&self, otro: &Apo) -> bool {
        let clave = |b: &Banda| (b.tipo, b.frecuencia, b.ganancia_db, b.q, b.activa);
        self.preamp == otro.preamp
            && self.graficas == otro.graficas
            && self.bandas.len() == otro.bandas.len()
            && self.bandas.iter().zip(&otro.bandas).all(|(a, b)| clave(a) == clave(b))
    }

    fn vacio(&self) -> bool {
        self.bandas.iter().all(|b| !b.activa || b.ganancia_db == 0.0) && self.graficas.is_empty() && self.preamp.unwrap_or(0.0) == 0.0
    }
}

/// Un bloque `If:` abierto. Como no se pueden evaluar las condiciones de
/// APO (dependen del dispositivo, la frecuencia de muestreo…), se toma
/// siempre la primera rama.
struct Bloque {
    /// ¿Estaba activo lo que rodea al bloque?
    fuera: bool,
    /// ¿Se está en la primera rama?
    primera: bool,
}

/// Lee un perfil de APO tal como lo vería un canal, con las reglas de
/// Equalizer APO (`Channel:`, `If:`, `Device:`, `Stage:`).
fn apo_canal(texto: &str, canal: Canal) -> Result<Apo, String> {
    let mut a = Apo::default();
    let mut en_canal = true;
    let mut en_dispositivo = true;
    let mut en_etapa = true;
    let mut bloques: Vec<Bloque> = Vec::new();
    for linea in texto.lines() {
        let linea = linea.trim();
        if linea.is_empty() || linea.starts_with('#') {
            continue;
        }
        let Some((clave, valor)) = linea.split_once(':') else { continue };
        let clave_min = clave.trim().to_ascii_lowercase();
        let valor = valor.trim();
        // Órdenes de control: siempre se interpretan.
        match clave_min.as_str() {
            "if" => {
                let fuera = bloques.last().is_none_or(|b| b.fuera && b.primera);
                if fuera {
                    a.condiciones.push(valor.to_string());
                }
                bloques.push(Bloque { fuera, primera: true });
                continue;
            }
            "elseif" | "else" => {
                if let Some(b) = bloques.last_mut() {
                    b.primera = false;
                }
                continue;
            }
            "endif" => {
                bloques.pop();
                continue;
            }
            _ => {}
        }
        if !bloques.last().is_none_or(|b| b.fuera && b.primera) {
            continue;
        }
        match clave_min.as_str() {
            "channel" => {
                let lista: Vec<String> = valor.split_whitespace().map(|c| c.to_ascii_uppercase()).collect();
                if !lista.iter().any(|c| c == "ALL") {
                    a.por_canal = true;
                }
                en_canal = canal.en(&lista);
                continue;
            }
            "device" => {
                let patron = valor.trim().to_string();
                en_dispositivo = if patron.split(';').any(|p| p.trim().eq_ignore_ascii_case("all")) {
                    true
                } else {
                    if !a.dispositivos.contains(&patron) {
                        a.dispositivos.push(patron.clone());
                    }
                    a.dispositivos[0] == patron
                };
                continue;
            }
            "stage" => {
                let v = valor.to_ascii_lowercase();
                // Solo «capture» es la entrada (micrófono): no es para la salida.
                en_etapa = v.contains("pre-mix") || v.contains("post-mix") || !v.contains("capture");
                continue;
            }
            _ => {}
        }
        if !en_etapa {
            if matches!(clave_min.as_str(), "preamp" | "graphiceq") || clave_min.starts_with("filter") {
                a.captura = true;
            }
            continue;
        }
        if !en_dispositivo {
            continue;
        }
        let es_filtro = clave_min == "filter" || clave_min.strip_prefix("filter").is_some_and(|n| n.trim().parse::<u32>().is_ok());
        // Las órdenes reconocidas cuentan aunque sean de otro canal: el
        // archivo es un perfil de APO.
        if clave_min == "preamp" || clave_min == "graphiceq" || es_filtro {
            a.reconocidas += 1;
        }
        if !en_canal {
            continue;
        }
        match clave_min.as_str() {
            "preamp" => {
                let v = valor.split_whitespace().next().and_then(numero).ok_or_else(|| format!("Preamp no válido: «{linea}»"))?;
                // APO suma los preamp sucesivos.
                a.preamp = Some(a.preamp.unwrap_or(0.0) + v);
            }
            _ if es_filtro => filtro(&mut a, valor, linea),
            "graphiceq" => {
                let puntos = if valor.contains('=') {
                    a.editor_grafico = true;
                    grafica_editor(valor)?
                } else {
                    grafica_lista(valor)?
                };
                a.graficas.push(puntos);
            }
            "include" | "copy" | "delay" | "convolution" | "loudnesscorrection" | "vst" => {
                a.omitidos.push(clave.trim().to_string());
            }
            _ => {}
        }
    }
    Ok(a)
}

fn apo(texto: &str, nombre: &str) -> Result<Importado, String> {
    let izquierdo = apo_canal(texto, Canal::Izquierdo)?;
    if izquierdo.reconocidas == 0 {
        return Err("No se reconoce el formato. Se aceptan perfiles de Equalizer APO (Preamp/Filter o GraphicEQ), Wavelet/AutoEq (GraphicEQ) y Poweramp (JSON).".into());
    }
    let derecho = apo_canal(texto, Canal::Derecho)?;
    let mut avisos = Vec::new();
    // El PEQ aplica las mismas bandas a los dos canales: si el perfil los
    // trata distinto se carga uno (el izquierdo, salvo que solo el derecho
    // tenga EQ) y se dice. Si son iguales no hay nada que avisar: cada
    // canal recibe su EQ una sola vez.
    let mut a = if izquierdo.igual_que(&derecho) {
        izquierdo
    } else {
        let (elegido, descartado, nombre_e, nombre_d) = if izquierdo.vacio() && !derecho.vacio() {
            (derecho, izquierdo, "derecho", "izquierdo")
        } else {
            (izquierdo, derecho, "izquierdo", "derecho")
        };
        let describir = |c: &Apo| {
            let n = c.bandas.iter().filter(|b| b.activa).count();
            let mut d = format!("{n} {}", if n == 1 { "banda" } else { "bandas" });
            if let Some(p) = c.preamp {
                d.push_str(&format!(", preamp {p:+.1} dB"));
            }
            if !c.graficas.is_empty() {
                d.push_str(", curva gráfica");
            }
            d
        };
        avisos.push(format!(
            "El perfil trae una EQ distinta para cada canal. Aquí va la misma a los dos: se cargó la del canal {nombre_e} ({}) y se descartó la del {nombre_d} ({}).",
            describir(&elegido),
            describir(&descartado)
        ));
        elegido
    };
    if !a.condiciones.is_empty() {
        avisos.push(format!(
            "El perfil tiene bloques «If:» que dependen del equipo. Se cargó solo la primera rama de cada uno: {}.",
            a.condiciones.iter().map(|c| format!("«If: {c}»")).collect::<Vec<_>>().join(", ")
        ));
    }
    if a.dispositivos.len() > 1 {
        avisos.push(format!(
            "El perfil tiene secciones para {} dispositivos («Device:»). Se cargó solo la del primero: «{}».",
            a.dispositivos.len(),
            a.dispositivos[0]
        ));
    }
    if a.captura {
        avisos.push("Se omitieron las órdenes de la etapa de captura («Stage: capture»), que son para el micrófono.".into());
    }
    if !a.omitidos.is_empty() {
        a.omitidos.dedup();
        avisos.push(format!("Se omitieron órdenes de APO que no son de ecualización: {}.", a.omitidos.join(", ")));
    }
    avisos.append(&mut a.avisos);

    let grafica = match a.graficas.len() {
        0 => None,
        1 => Some(a.graficas.pop().unwrap_or_default()),
        n => {
            // APO aplica las curvas en serie: se suman en dB.
            avisos.push(format!("El perfil tiene {n} curvas GraphicEQ; se combinaron en una."));
            Some(sumar_graficas(&a.graficas, !a.editor_grafico))
        }
    };
    let parametrico = !a.bandas.is_empty() || a.preamp.is_some();
    let formato = match (parametrico, &grafica) {
        (true, None) => "Equalizer APO (paramétrico)",
        (true, Some(_)) => "Equalizer APO (paramétrico + GraphicEQ)",
        (false, Some(_)) if a.editor_grafico => "Equalizer APO (GraphicEQ del editor)",
        (false, Some(_)) => "Wavelet / AutoEq (GraphicEQ)",
        (false, None) => "Equalizer APO",
    };
    let mut bandas = a.bandas;
    for (i, b) in bandas.iter_mut().enumerate() {
        b.id = i as u32 + 1;
    }
    if bandas.len() > BANDAS_MAX {
        avisos.push(format!("El perfil tiene {} bandas; se cargaron las {BANDAS_MAX} primeras.", bandas.len()));
        bandas.truncate(BANDAS_MAX);
    }
    // La sintaxis `GraphicEQ: f g; …` de APO (también la de Wavelet y
    // AutoEq) interpola en línea recta sobre la frecuencia logarítmica; el
    // formato del editor declara una interpolación suave.
    let interpolacion = if a.editor_grafico { Interpolacion::Suave } else { Interpolacion::Lineal };
    let config = Config {
        activado: true,
        preamp_db: a.preamp.unwrap_or(0.0),
        // Sin preamp en el archivo, lo calcula el PEQ.
        preamp_auto: a.preamp.is_none(),
        bandas,
        grafica: grafica.map(|puntos| Grafica { nombre: nombre.to_string(), puntos, activa: true, interpolacion }),
        medida: None,
        filtros: Default::default(),
    };
    Ok(Importado { formato: formato.into(), config, avisos, elegir_filtros: false })
}

/// `ON PK Fc 100 Hz Gain -3 dB Q 1.41`, con las mismas reglas que
/// Equalizer APO (`BiQuadFilterFactory`):
///
/// - La pendiente de un shelf va justo detrás del tipo, con o sin espacio
///   (`LSC 12dB`, `LS 6 dB`), y se divide entre 12 para obtener S.
/// - `LS`/`HS` con pendiente o Q usan frecuencia de **esquina** (se pasa a
///   central como APO); `LSC`/`HSC`, central.
/// - Un shelf sin Q ni pendiente usa S = 0.9 y frecuencia central.
/// - En un shelf se ignora `BW`; una campana sin Q ni `BW` no es válida.
fn filtro(a: &mut Apo, valor: &str, linea: &str) {
    let t: Vec<&str> = valor.split_whitespace().collect();
    let mut i = 0;
    let mut activa = true;
    if let Some(e) = t.first() {
        match e.to_ascii_uppercase().as_str() {
            "ON" => i = 1,
            "OFF" => {
                activa = false;
                i = 1;
            }
            _ => {}
        }
    }
    let Some(tipo_txt) = t.get(i).map(|s| s.to_ascii_uppercase()) else { return };
    i += 1;
    let tipo = match tipo_txt.as_str() {
        "PK" | "PEQ" | "MODAL" => Tipo::Campana,
        "LS" | "LSC" | "LSQ" => Tipo::Graves,
        "HS" | "HSC" | "HSQ" => Tipo::Agudos,
        "NONE" => return,
        otro => {
            a.avisos.push(format!("Se omitió un filtro «{otro}» (este PEQ tiene campana y shelves): «{linea}»."));
            return;
        }
    };
    let es_shelf = tipo != Tipo::Campana;
    // Pendiente justo detrás del tipo: «12dB» o «12 dB».
    let mut pendiente = None;
    if let Some(&tok) = t.get(i) {
        let up = tok.to_ascii_uppercase();
        if let Some(v) = up.strip_suffix("DB").and_then(numero) {
            pendiente = Some(v);
            i += 1;
        } else if let (Some(v), Some(sig)) = (numero(tok), t.get(i + 1)) {
            if sig.eq_ignore_ascii_case("db") {
                pendiente = Some(v);
                i += 2;
            }
        }
    }
    let (mut fc, mut ganancia, mut q, mut bw) = (None, None, None, None);
    while i < t.len() {
        let clave = t[i].to_ascii_uppercase();
        let v = t.get(i + 1).and_then(|s| numero(s));
        match clave.as_str() {
            "FC" => fc = v,
            "GAIN" => ganancia = v,
            "Q" => q = v,
            "BW" => {
                // «BW Oct 1.5»
                if t.get(i + 1).is_some_and(|s| s.eq_ignore_ascii_case("oct")) {
                    bw = t.get(i + 2).and_then(|s| numero(s));
                    i += 1;
                }
            }
            _ => {
                i += 1;
                continue;
            }
        }
        i += 2;
    }
    let Some(mut fc) = fc.filter(|f| *f > 0.0) else {
        a.avisos.push(format!("Filtro sin frecuencia, omitido: «{linea}»."));
        return;
    };
    let Some(mut ganancia) = ganancia else {
        a.avisos.push(format!("Filtro sin ganancia, omitido (APO tampoco lo aplica): «{linea}»."));
        return;
    };
    if pendiente.is_some() && !es_shelf {
        pendiente = None;
    }
    // Un filtro a 0 dB no cambia nada, pero se conserva (squig.link los
    // exporta así y en su editor se ven): el perfil vuelve a salir igual al
    // exportarlo.
    if ganancia.abs() > GANANCIA_MAX {
        a.avisos.push(format!(
            "Ganancia de {ganancia:+.1} dB fuera del rango del PEQ (±{GANANCIA_MAX:.0} dB); se cargó a {:+.0} dB: «{linea}».",
            ganancia.signum() * GANANCIA_MAX
        ));
        ganancia = ganancia.clamp(-GANANCIA_MAX, GANANCIA_MAX);
    }
    let q = match (tipo, q, bw, pendiente) {
        (Tipo::Campana, Some(q), _, _) => q,
        (Tipo::Campana, None, Some(bw), _) => q_de_octavas(bw),
        (Tipo::Campana, None, None, _) => {
            a.avisos.push(format!("Campana sin Q ni ancho de banda, omitida (APO tampoco la aplica): «{linea}»."));
            return;
        }
        // Shelf: la pendiente manda sobre el Q, como en APO.
        (_, _, _, Some(p)) => {
            let s = p / DB_OCTAVA_POR_PENDIENTE;
            if !tipo_txt.ends_with('C') {
                fc = de_esquina_a_central(tipo, fc, ganancia, s);
            }
            q_de_pendiente(ganancia, s)
        }
        (_, Some(q), _, None) => {
            if !tipo_txt.ends_with('C') && q > 0.0 {
                fc = de_esquina_a_central(tipo, fc, ganancia, pendiente_de_q(ganancia, q));
            }
            q
        }
        // LS/HS/LSC/HSC sin más datos: S = 0.9 y frecuencia central (APO).
        (_, None, _, None) => q_de_pendiente(ganancia, PENDIENTE_POR_DEFECTO),
    };
    if !(Q_MIN..=Q_MAX).contains(&q) {
        a.avisos.push(format!("Q = {q:.3} fuera del rango del PEQ ({Q_MIN}–{Q_MAX}); se ajustó al límite: «{linea}»."));
    }
    if !(FRECUENCIA_MIN..=FRECUENCIA_MAX).contains(&fc) {
        a.avisos.push(format!(
            "Frecuencia de {fc:.0} Hz fuera del rango del PEQ ({FRECUENCIA_MIN:.0} Hz – {:.0} kHz); se ajustó al límite: «{linea}».",
            FRECUENCIA_MAX / HZ_POR_KHZ
        ));
    }
    a.bandas.push(Banda { id: 0, tipo, frecuencia: fc, ganancia_db: ganancia, q, activa });
}

/// Frecuencia central de un shelf dado por su frecuencia de esquina, con la
/// misma conversión que Equalizer APO: `fc·10^(|g|/(80·S))` en uno de
/// graves y `fc/10^(…)` en uno de agudos.
fn de_esquina_a_central(tipo: Tipo, fc: f64, ganancia_db: f64, s: f64) -> f64 {
    if !(s.is_finite() && s > 0.0) {
        return fc;
    }
    let factor = 10f64.powf(ganancia_db.abs() / DB_RAIZ_A / s);
    if tipo == Tipo::Graves {
        fc * factor
    } else {
        fc / factor
    }
}

/// `20 13.83; 21 13.40; …`
fn grafica_lista(valor: &str) -> Result<Vec<[f64; 2]>, String> {
    let mut puntos = Vec::new();
    for par in valor.split(';') {
        let par = par.trim();
        if par.is_empty() {
            continue;
        }
        let mut t = par.split_whitespace();
        match (t.next().and_then(numero), t.next().and_then(numero)) {
            (Some(f), Some(g)) => puntos.push([f, g]),
            _ => return Err(format!("Punto de GraphicEQ no válido: «{par}»")),
        }
    }
    if puntos.is_empty() {
        return Err("La curva GraphicEQ no tiene puntos".into());
    }
    Ok(puntos)
}

/// `f0="10" f1="11.7" … v0="15.5" …` (atributos en cualquier orden).
fn grafica_editor(valor: &str) -> Result<Vec<[f64; 2]>, String> {
    let mut f = std::collections::BTreeMap::<u32, f64>::new();
    let mut v = std::collections::BTreeMap::<u32, f64>::new();
    let mut resto = valor;
    while let Some(igual) = resto.find('=') {
        let clave = resto[..igual].trim();
        let tras = resto[igual + 1..].trim_start();
        let (dato, siguiente) = if let Some(s) = tras.strip_prefix('"') {
            match s.find('"') {
                Some(fin) => (&s[..fin], &s[fin + 1..]),
                None => (s, ""),
            }
        } else {
            match tras.find(char::is_whitespace) {
                Some(fin) => (&tras[..fin], &tras[fin..]),
                None => (tras, ""),
            }
        };
        let (letra, indice) = clave.split_at(clave.len().min(1));
        if let Ok(n) = indice.parse::<u32>() {
            match letra {
                "f" | "F" => {
                    f.insert(n, numero(dato).ok_or_else(|| format!("Frecuencia no válida: {clave}=\"{dato}\""))?);
                }
                "v" | "V" => {
                    v.insert(n, numero(dato).ok_or_else(|| format!("Ganancia no válida: {clave}=\"{dato}\""))?);
                }
                _ => {}
            }
        }
        resto = siguiente;
    }
    let puntos: Vec<[f64; 2]> = f.iter().filter_map(|(n, &fr)| v.get(n).map(|&g| [fr, g])).collect();
    if puntos.is_empty() {
        return Err("La curva GraphicEq no tiene puntos (faltan fN/vN)".into());
    }
    Ok(puntos)
}

fn sumar_graficas(graficas: &[Vec<[f64; 2]>], lineal: bool) -> Vec<[f64; 2]> {
    let interpolacion = if lineal { Interpolacion::Lineal } else { Interpolacion::Suave };
    let curvas: Vec<Curva> = graficas
        .iter()
        .map(|p| Grafica { nombre: String::new(), puntos: p.clone(), activa: true, interpolacion }.saneada().curva())
        .collect();
    let mut f: Vec<f64> = graficas.iter().flatten().map(|p| p[0]).filter(|f| *f > 0.0).collect();
    f.sort_by(f64::total_cmp);
    f.dedup();
    f.iter().map(|&fr| [fr, curvas.iter().map(|c| c.db(fr)).sum()]).collect()
}

fn poweramp(texto: &str) -> Result<Importado, String> {
    let json: Value = serde_json::from_str(texto).map_err(|e| format!("JSON no válido: {e}"))?;
    let mut avisos = Vec::new();
    let preset = match &json {
        Value::Array(lista) => {
            if lista.len() > 1 {
                avisos.push(format!("El archivo tiene {} presets; se cargó el primero.", lista.len()));
            }
            lista.first().ok_or("El archivo no tiene ningún preset")?
        }
        v => v,
    };
    let bandas_json = preset
        .get("bands")
        .and_then(Value::as_array)
        .ok_or("No se reconoce el formato: el JSON no tiene «bands» (se esperaba un preset de Poweramp)")?;
    let preamp = preset.get("preamp").and_then(Value::as_f64);
    let parametrico = preset.get("parametric").and_then(Value::as_bool).unwrap_or(true);
    // Bandas de cada canal: `channels` 0 = los dos (y 3, por si es una
    // máscara); 1 = izquierdo; 2 = derecho.
    let mut izquierdo = Vec::new();
    let mut derecho = Vec::new();
    for b in bandas_json {
        let num = |k: &str| b.get(k).and_then(Value::as_f64);
        let (Some(frecuencia), Some(mut ganancia)) = (num("frequency"), num("gain")) else { continue };
        if ganancia == 0.0 {
            continue;
        }
        let tipo = match (parametrico, b.get("type").and_then(Value::as_i64)) {
            (false, _) => Tipo::Campana,
            (true, Some(POWERAMP_GRAVES)) => Tipo::Graves,
            (true, Some(POWERAMP_AGUDOS)) => Tipo::Agudos,
            (true, Some(POWERAMP_CAMPANA) | None) => Tipo::Campana,
            (true, Some(t)) => {
                avisos.push(format!("Se omitió una banda de tipo {t} a {frecuencia} Hz (este PEQ tiene campana y shelves)."));
                continue;
            }
        };
        if ganancia.abs() > GANANCIA_MAX {
            avisos.push(format!(
                "Banda a {frecuencia} Hz: ganancia de {ganancia:+.1} dB fuera del rango del PEQ (±{GANANCIA_MAX:.0} dB); se cargó a {:+.0} dB.",
                ganancia.signum() * GANANCIA_MAX
            ));
            ganancia = ganancia.clamp(-GANANCIA_MAX, GANANCIA_MAX);
        }
        let q = num("q").filter(|q| *q > 0.0).unwrap_or(if tipo == Tipo::Campana { Q_CAMPANA_POR_DEFECTO } else { Q_SHELF_POR_DEFECTO });
        let banda = Banda { id: 0, tipo, frecuencia, ganancia_db: ganancia, q, activa: true };
        match b.get("channels").and_then(Value::as_i64).unwrap_or(CANALES_AMBOS) {
            CANAL_IZQUIERDO => izquierdo.push(banda),
            CANAL_DERECHO => derecho.push(banda),
            c => {
                if c != CANALES_AMBOS && c != CANALES_MASCARA {
                    avisos.push(format!("Banda a {frecuencia} Hz con canales = {c} (desconocido); se aplicó a los dos canales."));
                }
                izquierdo.push(banda.clone());
                derecho.push(banda);
            }
        }
    }
    let clave = |b: &Banda| (b.tipo, b.frecuencia, b.ganancia_db, b.q);
    let iguales = izquierdo.len() == derecho.len() && izquierdo.iter().zip(&derecho).all(|(a, b)| clave(a) == clave(b));
    let mut bandas = if iguales {
        izquierdo
    } else {
        let (elegido, n_d, nombre_e, nombre_d) = if izquierdo.is_empty() {
            (derecho, 0, "derecho", "izquierdo")
        } else {
            let n = derecho.len();
            (izquierdo, n, "izquierdo", "derecho")
        };
        avisos.push(format!(
            "El preset trae bandas distintas para cada canal. Aquí van las mismas a los dos: se cargaron las del canal {nombre_e} ({}) y se descartaron las del {nombre_d} ({n_d}).",
            elegido.len()
        ));
        elegido
    };
    for (i, b) in bandas.iter_mut().enumerate() {
        b.id = i as u32 + 1;
    }
    if bandas.len() > BANDAS_MAX {
        avisos.push(format!("El preset tiene {} bandas; se cargaron las {BANDAS_MAX} primeras.", bandas.len()));
        bandas.truncate(BANDAS_MAX);
    }
    let config = Config {
        activado: true,
        preamp_db: preamp.unwrap_or(0.0),
        preamp_auto: preamp.is_none(),
        bandas,
        grafica: None,
        medida: None,
        filtros: Default::default(),
    };
    let formato = if parametrico { "Poweramp (paramétrico)" } else { "Poweramp (gráfico)" };
    let elegir_filtros = !config.bandas.is_empty();
    Ok(Importado { formato: formato.into(), config, avisos, elegir_filtros })
}

/// Lee una medida de respuesta en frecuencia: dos columnas frecuencia/dB
/// (CSV de AutoEq, exportación de REW, squig.link, Crinacle…). Con
/// cabecera, usa la columna `raw` si existe (AutoEq) y si no la segunda.
/// Admite coma, punto y coma, tabulador o espacios como separador.
pub fn leer_medida(texto: &str, nombre: &str) -> Result<Medida, String> {
    let texto = texto.trim_start_matches('\u{feff}');
    let mut columna = 1;
    let mut puntos = Vec::new();
    let mut cabecera_vista = false;
    for linea in texto.lines() {
        let linea = linea.trim();
        if linea.is_empty() || linea.starts_with(['#', '*', ';']) || linea.starts_with("//") {
            continue;
        }
        let campos: Vec<String> = if linea.contains(';') {
            // Punto y coma: la coma es el separador decimal.
            linea.split(';').map(|c| c.trim().replace(',', ".")).collect()
        } else {
            linea.split([',', '\t', ' ']).filter(|c| !c.is_empty()).map(|c| c.trim().to_string()).collect()
        };
        let numeros: Vec<Option<f64>> = campos.iter().map(|c| c.trim_matches('"').parse::<f64>().ok().filter(|v| v.is_finite())).collect();
        if numeros.first().copied().flatten().is_none() {
            // Cabecera (solo la primera cuenta) o texto suelto.
            if !cabecera_vista && puntos.is_empty() {
                cabecera_vista = true;
                let nombres: Vec<String> = campos.iter().map(|c| c.trim_matches('"').to_ascii_lowercase()).collect();
                if let Some(i) = nombres.iter().position(|n| n == "raw") {
                    columna = i;
                } else if let Some(i) = nombres.iter().skip(1).position(|n| n.contains("spl") || n.contains("db") || n.contains("magnitude")) {
                    columna = i + 1;
                }
            }
            continue;
        }
        if let (Some(Some(f)), Some(Some(db))) = (numeros.first(), numeros.get(columna)) {
            if *f > 0.0 {
                puntos.push([*f, *db]);
            }
        }
    }
    if puntos.len() < PUNTOS_MEDIDA_MIN {
        return Err(format!("No parece una medida de respuesta en frecuencia: hacen falta al menos {PUNTOS_MEDIDA_MIN} filas «frecuencia, dB»."));
    }
    let medida = Medida { nombre: nombre.to_string(), puntos, visible: true }.saneada();
    let (desde, hasta) = (medida.puntos[0][0], medida.puntos[medida.puntos.len() - 1][0]);
    if hasta / desde < RANGO_MEDIDA_MIN {
        return Err(format!("La medida solo cubre de {desde:.0} a {hasta:.0} Hz; se esperaba el rango de audio."));
    }
    Ok(medida)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    const APO_EDITOR: &str = r#"GraphicEq:f0="10" f1="11.7" f2="13.6" f3="15.9" FilterLength="8191" InterpolateLin="0" InterpolationMethod="B-spline" v0="15.514" v1="15.499" v2="15.317" v3="14.8" "#;
    const WAVELET: &str = "GraphicEQ: 20 13.83; 21 13.40; 22 12.97; 19871 -0.69";
    const APO_PARAMETRICO: &str = "# AutoEq\nPreamp: -6.2 dB\nFilter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\nFilter 2: ON PK Fc 2800 Hz Gain -4 dB Q 1.4\nFilter 3: OFF PK Fc 5000 Hz Gain 2 dB Q 2\nFilter 4: ON HSC Fc 10000 Hz Gain -3 dB Q 0.7\nFilter 5: ON PK Fc 300 Hz Gain 1 dB BW Oct 1\nFilter 6: ON LP Fc 20000 Hz\nFilter: ON HS Fc 8000 Hz Gain 2 dB\n";
    const POWERAMP: &str = r#"[{"name":"__NAME__","preamp":-12.0,"parametric":true,"bands":[
        {"type":0,"channels":0,"frequency":90,"q":0.8,"gain":0.0,"color":0},
        {"type":1,"channels":0,"frequency":10000,"q":0.6,"gain":0.0,"color":0},
        {"type":0,"channels":0,"frequency":27,"q":0.7989561,"gain":15,"color":0},
        {"type":3,"channels":0,"frequency":38,"q":0.90083522,"gain":3.6674619,"color":0},
        {"type":1,"channels":0,"frequency":12343,"q":0.93655008,"gain":-2.3817711,"color":0}]}]"#;

    #[test]
    fn detecta_el_editor_grafico_de_apo() {
        let r = importar(APO_EDITOR, "EQ APO.txt").unwrap();
        assert_eq!(r.formato, "Equalizer APO (GraphicEQ del editor)");
        let g = r.config.grafica.unwrap();
        assert_eq!(g.puntos, vec![[10.0, 15.514], [11.7, 15.499], [13.6, 15.317], [15.9, 14.8]]);
        assert_eq!(g.nombre, "EQ APO.txt");
        assert!(r.config.preamp_auto && r.config.bandas.is_empty());
    }

    #[test]
    fn detecta_wavelet() {
        let r = importar(WAVELET, "Wavelet.txt").unwrap();
        assert_eq!(r.formato, "Wavelet / AutoEq (GraphicEQ)");
        assert_eq!(r.config.grafica.as_ref().unwrap().puntos.len(), 4);
        assert!(!r.config.plana());
    }

    #[test]
    fn lee_el_parametrico_de_apo() {
        let r = importar(APO_PARAMETRICO, "autoeq.txt").unwrap();
        assert_eq!(r.formato, "Equalizer APO (paramétrico)");
        assert!(!r.elegir_filtros);
        let c = &r.config;
        assert_eq!(c.preamp_db, -6.2);
        assert!(!c.preamp_auto);
        let b = &c.bandas;
        assert_eq!(b.len(), 6);
        assert_eq!((b[0].tipo, b[0].frecuencia, b[0].ganancia_db, b[0].q), (Tipo::Graves, 105.0, 5.5, 0.7));
        assert_eq!((b[1].tipo, b[1].ganancia_db, b[1].q), (Tipo::Campana, -4.0, 1.4));
        assert!(!b[2].activa);
        assert_eq!(b[3].tipo, Tipo::Agudos);
        assert!((b[4].q - std::f64::consts::SQRT_2).abs() < 1e-9, "1 octava = Q √2");
        assert_eq!(b[5].tipo, Tipo::Agudos);
        // HS sin Q ni pendiente: S = 0.9 y frecuencia central, como APO.
        assert_eq!(b[5].frecuencia, 8000.0);
        assert!((b[5].q - q_de_pendiente(2.0, 0.9)).abs() < 1e-12);
        assert!(r.avisos.iter().any(|a| a.contains("«LP»")), "{:?}", r.avisos);
    }

    fn apo_bandas(texto: &str) -> Importado {
        importar(texto, "x.txt").unwrap()
    }

    /// Hallazgo 2: secciones por canal. Las mismas bandas en L y en R se
    /// cargan una vez (no se apilan); distintas, se carga un canal y se
    /// avisa.
    #[test]
    fn secciones_por_canal_no_se_apilan() {
        let mismo = "Preamp: -4 dB\nChannel: L\nFilter: ON PK Fc 1000 Hz Gain 4 dB Q 1\nChannel: R\nFilter: ON PK Fc 1000 Hz Gain 4 dB Q 1\nChannel: all\nFilter: ON LSC Fc 100 Hz Gain 3 dB Q 0.7";
        let r = apo_bandas(mismo);
        assert_eq!(r.config.bandas.len(), 2, "{:?}", r.config.bandas);
        assert_eq!(r.config.preamp_db, -4.0);
        assert!(r.avisos.is_empty(), "{:?}", r.avisos);
        let resp = r.config.respuesta_db(48_000.0, &[1000.0])[0];
        assert!((resp - 4.0).abs() < 0.2, "+4 dB a 1 kHz, no +8: {resp}");

        let distinto = "Channel: 1\nPreamp: -2 dB\nFilter: ON PK Fc 1000 Hz Gain 4 dB Q 1\nChannel: 2\nPreamp: -3 dB\nFilter: ON PK Fc 2000 Hz Gain 5 dB Q 1\nFilter: ON PK Fc 3000 Hz Gain 1 dB Q 1";
        let r = apo_bandas(distinto);
        assert_eq!(r.config.bandas.len(), 1);
        assert_eq!(r.config.bandas[0].frecuencia, 1000.0);
        assert_eq!(r.config.preamp_db, -2.0);
        assert!(r.avisos.iter().any(|a| a.contains("distinta para cada canal") && a.contains("izquierdo")), "{:?}", r.avisos);

        // Solo el derecho tiene EQ: se usa esa.
        let r = apo_bandas("Channel: R\nFilter: ON PK Fc 500 Hz Gain -3 dB Q 2");
        assert_eq!(r.config.bandas.len(), 1);
        assert!(r.avisos.iter().any(|a| a.contains("canal derecho")), "{:?}", r.avisos);
        // Canales que no son L ni R (centro, surround) no se cargan.
        let r = apo_bandas("Filter: ON PK Fc 500 Hz Gain -3 dB Q 2\nChannel: C LFE\nFilter: ON PK Fc 60 Hz Gain 6 dB Q 1");
        assert_eq!(r.config.bandas.len(), 1);
    }

    /// Hallazgo 7: de un bloque If/ElseIf/Else se carga solo la primera
    /// rama, con aviso.
    #[test]
    fn bloques_condicionales() {
        let t = "If: sampleRate == 44100\nFilter: ON PK Fc 1000 Hz Gain 9 dB Q 1\nElseIf: sampleRate == 48000\nFilter: ON PK Fc 1000 Hz Gain 5 dB Q 1\nElse:\nFilter: ON PK Fc 1000 Hz Gain 3 dB Q 1\nEndIf:\nFilter: ON PK Fc 100 Hz Gain -2 dB Q 1";
        let r = apo_bandas(t);
        let g: Vec<f64> = r.config.bandas.iter().map(|b| b.ganancia_db).collect();
        assert_eq!(g, vec![9.0, -2.0]);
        assert!(r.avisos.iter().any(|a| a.contains("If: sampleRate == 44100")), "{:?}", r.avisos);
        // Anidados: lo de dentro de una rama descartada no cuenta.
        let t = "If: a\nFilter: ON PK Fc 1000 Hz Gain 1 dB Q 1\nElse:\nIf: b\nFilter: ON PK Fc 1000 Hz Gain 2 dB Q 1\nEndIf:\nEndIf:";
        assert_eq!(apo_bandas(t).config.bandas.len(), 1);
    }

    #[test]
    fn dispositivos_y_etapas() {
        let t = "Device: Auriculares USB\nFilter: ON PK Fc 1000 Hz Gain 2 dB Q 1\nDevice: Altavoces\nFilter: ON PK Fc 1000 Hz Gain 6 dB Q 1\nDevice: all\nFilter: ON PK Fc 50 Hz Gain 1 dB Q 1\nStage: capture\nFilter: ON PK Fc 300 Hz Gain -9 dB Q 1";
        let r = apo_bandas(t);
        let g: Vec<f64> = r.config.bandas.iter().map(|b| b.ganancia_db).collect();
        assert_eq!(g, vec![2.0, 1.0]);
        assert!(r.avisos.iter().any(|a| a.contains("Auriculares USB")), "{:?}", r.avisos);
        assert!(r.avisos.iter().any(|a| a.contains("captura")), "{:?}", r.avisos);
    }

    /// Hallazgos 8 y 9: pendiente con o sin espacio, y LS/HS con frecuencia
    /// de esquina convertida a central como en APO.
    #[test]
    fn pendiente_y_frecuencia_de_esquina_como_apo() {
        let r = apo_bandas("Filter: ON LSC 10.8 dB Fc 100 Hz Gain 6 dB\nFilter: ON LSC 10.8dB Fc 100 Hz Gain 6 dB");
        let b = &r.config.bandas;
        assert_eq!(b.len(), 2);
        assert!((b[0].q - b[1].q).abs() < 1e-12);
        assert!((b[0].q - q_de_pendiente(6.0, 0.9)).abs() < 1e-12);
        assert_eq!(b[0].frecuencia, 100.0, "LSC: frecuencia central");
        // LS 6dB: S = 0.5 y esquina → central: ×10^(|g|/80/S).
        let r = apo_bandas("Filter: ON LS 6dB Fc 100 Hz Gain 8 dB\nFilter: ON HS 12 dB Fc 8000 Hz Gain -6 dB\nFilter: ON LS Fc 200 Hz Gain 4 dB Q 0.7");
        let b = &r.config.bandas;
        assert!((b[0].frecuencia - 100.0 * 10f64.powf(8.0 / 80.0 / 0.5)).abs() < 1e-9, "{}", b[0].frecuencia);
        assert!((b[0].q - q_de_pendiente(8.0, 0.5)).abs() < 1e-12);
        assert!((b[1].frecuencia - 8000.0 / 10f64.powf(6.0 / 80.0)).abs() < 1e-9, "{}", b[1].frecuencia);
        let s = pendiente_de_q(4.0, 0.7);
        assert!((b[2].frecuencia - 200.0 * 10f64.powf(4.0 / 80.0 / s)).abs() < 1e-9);
        assert_eq!(b[2].q, 0.7);
        // Con Q y pendiente manda la pendiente; el BW de un shelf se ignora.
        let r = apo_bandas("Filter: ON LSC 12dB Fc 100 Hz Gain 5 dB Q 3\nFilter: ON HSC Fc 5000 Hz Gain 5 dB BW Oct 2");
        assert!((r.config.bandas[0].q - q_de_pendiente(5.0, 1.0)).abs() < 1e-12);
        assert!((r.config.bandas[1].q - q_de_pendiente(5.0, 0.9)).abs() < 1e-12);
    }

    /// Hallazgo 4: un shelf de agudos con Q alto se avisa; uno normal, no.
    #[test]
    fn avisa_de_shelves_que_no_se_pueden_seguir() {
        let r = apo_bandas("Filter: ON HSC Fc 12000 Hz Gain 8 dB Q 8\nFilter: ON LSC Fc 100 Hz Gain 6 dB Q 8\nFilter: ON HSC Fc 8000 Hz Gain 4 dB Q 0.7");
        let avisos: Vec<&String> = r.avisos.iter().filter(|a| a.contains("se desvía")).collect();
        assert_eq!(avisos.len(), 1, "{:?}", r.avisos);
        assert!(avisos[0].starts_with("Banda 1 (shelf de agudos"), "{avisos:?}");
    }

    /// Hallazgo 13 y reglas de APO: lo que se recorta o se descarta se dice.
    #[test]
    fn avisa_de_lo_que_no_carga_tal_cual() {
        let r = apo_bandas("Filter: ON PK Fc 1000 Hz Gain 36 dB Q 1\nFilter: ON PK Fc 2000 Hz Gain 3 dB\nFilter: ON PK Fc 3000 Hz Q 2\nFilter: ON PK Fc 30000 Hz Gain 2 dB Q 1");
        let b = &r.config.bandas;
        assert_eq!(b.len(), 2, "{b:?}");
        assert_eq!(b[0].ganancia_db, 30.0);
        assert!(r.avisos.iter().any(|a| a.contains("+36.0 dB")), "{:?}", r.avisos);
        assert!(r.avisos.iter().any(|a| a.contains("sin Q ni ancho")), "{:?}", r.avisos);
        assert!(r.avisos.iter().any(|a| a.contains("sin ganancia")), "{:?}", r.avisos);
        assert!(r.avisos.iter().any(|a| a.contains("30000 Hz")), "{:?}", r.avisos);
    }

    #[test]
    fn poweramp_por_canal() {
        let banda = |c: i32, f: f64, g: f64| format!(r#"{{"type":3,"channels":{c},"frequency":{f},"q":1,"gain":{g}}}"#);
        let json = |b: Vec<String>| format!(r#"{{"preamp":-3,"bands":[{}]}}"#, b.join(","));
        let r = importar(&json(vec![banda(1, 1000.0, 4.0), banda(2, 1000.0, 4.0), banda(0, 60.0, 2.0)]), "p.json").unwrap();
        assert_eq!(r.config.bandas.len(), 2, "{:?}", r.config.bandas);
        assert!(!r.avisos.iter().any(|a| a.contains("canal")), "{:?}", r.avisos);
        let r = importar(&json(vec![banda(1, 1000.0, 4.0), banda(2, 2000.0, 4.0)]), "p.json").unwrap();
        assert_eq!(r.config.bandas.len(), 1);
        assert!(r.avisos.iter().any(|a| a.contains("distintas para cada canal")), "{:?}", r.avisos);
    }

    /// Hallazgo 11: `GraphicEQ:` se interpola en rectas (como APO); el
    /// formato del editor, suave.
    #[test]
    fn interpolacion_de_graphiceq() {
        let r = importar("GraphicEQ: 100 0; 1000 10", "x.txt").unwrap();
        let g = r.config.grafica.unwrap();
        assert_eq!(g.interpolacion, Interpolacion::Lineal);
        assert!((g.curva().db(316.227766) - 5.0).abs() < 1e-6);
        assert_eq!(importar(APO_EDITOR, "x.txt").unwrap().config.grafica.unwrap().interpolacion, Interpolacion::Suave);
    }

    #[test]
    fn lee_poweramp() {
        let r = importar(POWERAMP, "Poweramp.json").unwrap();
        assert_eq!(r.formato, "Poweramp (paramétrico)");
        // Se ofrece sonar como en Poweramp, pero por defecto va la curva
        // analógica del perfil.
        assert!(r.elegir_filtros);
        assert_eq!(r.config.filtros, crate::audio::peq::Filtros::Analogicos);
        let c = &r.config;
        assert_eq!(c.preamp_db, -12.0);
        assert!(!c.preamp_auto);
        // Las bandas a 0 dB (tono de graves/agudos de Poweramp) no se cargan.
        assert_eq!(c.bandas.len(), 3);
        assert_eq!((c.bandas[0].tipo, c.bandas[0].frecuencia, c.bandas[0].ganancia_db), (Tipo::Graves, 27.0, 15.0));
        assert_eq!(c.bandas[1].tipo, Tipo::Campana);
        assert_eq!(c.bandas[2].tipo, Tipo::Agudos);
        // +15 dB de shelf con −12 dB de preamp: avisa del posible recorte.
        assert!(r.avisos.iter().any(|a| a.contains("recortar")), "{:?}", r.avisos);
    }

    #[test]
    fn utf16_del_bloc_de_notas() {
        let mut b = vec![0xFF, 0xFE];
        for u in "Preamp: -3 dB\r\nFilter 1: ON PK Fc 1000 Hz Gain 2 dB Q 1\r\n".encode_utf16() {
            b.extend_from_slice(&u.to_le_bytes());
        }
        let r = importar(&leer_texto(&b).unwrap(), "x.txt").unwrap();
        assert_eq!(r.config.bandas.len(), 1);
        assert_eq!(r.config.preamp_db, -3.0);
    }

    #[test]
    fn rechaza_lo_que_no_es_un_perfil() {
        assert!(importar("hola\nmundo", "x.txt").is_err());
        assert!(importar("{\"a\": 1}", "x.json").is_err());
        assert!(importar("", "x.txt").is_err());
    }

    #[test]
    fn varias_curvas_se_suman() {
        let r = importar("GraphicEQ: 100 3; 1000 3\nGraphicEQ: 100 -1; 1000 2", "x.txt").unwrap();
        assert_eq!(r.config.grafica.unwrap().puntos, vec![[100.0, 2.0], [1000.0, 5.0]]);
    }

    #[test]
    fn lee_medidas_de_varios_programas() {
        let filas: String = (0..40).map(|i| format!("{},{}\n", 20.0 * 1.2f64.powi(i), i as f64 * 0.1)).collect();
        let m = leer_medida(&filas, "a.txt").unwrap();
        assert_eq!(m.puntos.len(), 40);
        assert_eq!(m.puntos[1], [24.0, 0.1]);
        // AutoEq: cabecera con varias columnas; se usa «raw».
        let autoeq: String = std::iter::once("frequency,target,raw,error\n".to_string())
            .chain((0..40).map(|i| format!("{},0,{},9\n", 20.0 * 1.2f64.powi(i), -(i as f64))))
            .collect();
        assert_eq!(leer_medida(&autoeq, "b.csv").unwrap().puntos[2][1], -2.0);
        // REW: comentarios con «*», tabuladores y una tercera columna de fase.
        let rew: String = std::iter::once("* Measurement data\n* Freq(Hz)\tSPL(dB)\tPhase(degrees)\n".to_string())
            .chain((0..40).map(|i| format!("{}\t{}\t-12\n", 20.0 * 1.2f64.powi(i), 80.0 + i as f64)))
            .collect();
        assert_eq!(leer_medida(&rew, "c.txt").unwrap().puntos[0], [20.0, 80.0]);
        // Punto y coma con coma decimal.
        let europeo: String = (0..40).map(|i| format!("{};{}\n", (20.0 * 1.2f64.powi(i)).to_string().replace('.', ","), "1,5")).collect();
        assert_eq!(leer_medida(&europeo, "d.csv").unwrap().puntos[0], [20.0, 1.5]);
        assert!(leer_medida("hola", "x").is_err());
        assert!(leer_medida(WAVELET, "x").is_err());
    }

    /// La medida con la EQ es la medida más la respuesta de la EQ, las dos
    /// con 0 dB a 1 kHz.
    #[test]
    fn medida_con_eq() {
        let filas: String = (0..200).map(|i| { let f = 20.0 * 1.035f64.powi(i); format!("{f},{}\n", (f / 1000.0).log2()) }).collect();
        let mut c = importar("Filter 1: ON PK Fc 100 Hz Gain -6 dB Q 1\nFilter 2: ON PK Fc 1000 Hz Gain 3 dB Q 1", "x").unwrap().config;
        c.medida = Some(leer_medida(&filas, "m.txt").unwrap());
        let f: Vec<f64> = (0..360).map(|i| 20.0 * (22_000.0f64 / 20.0).powf(i as f64 / 359.0)).collect();
        let eq = c.respuesta_db(48_000.0, &f);
        let (orig, con) = c.medida.as_ref().unwrap().curvas(&f, &eq);
        let i1k = f.partition_point(|&v| v < 1000.0);
        assert!(orig[i1k].unwrap().abs() < 0.02 && con[i1k].unwrap().abs() < 0.02);
        let i100 = f.partition_point(|&v| v < 100.0);
        let delta = con[i100].unwrap() - orig[i100].unwrap();
        assert!((delta - (eq[i100] - eq[i1k])).abs() < 1e-9);
        // Por encima de lo medido (~20·1.035^199 ≈ 19.7 kHz) no se dibuja.
        assert!(orig.last().unwrap().is_none());
    }

    /// Los tres ejemplos reales, si están a mano (`PERFILES_EJEMPLO=<dir>`).
    #[test]
    fn ejemplos_reales() {
        let Ok(dir) = std::env::var("PERFILES_EJEMPLO") else { return };
        for (archivo, formato) in [
            ("EQ APO.txt", "Equalizer APO (GraphicEQ del editor)"),
            ("Wavelet.txt", "Wavelet / AutoEq (GraphicEQ)"),
            ("Poweramp.json", "Poweramp (paramétrico)"),
        ] {
            let b = std::fs::read(std::path::Path::new(&dir).join(archivo)).unwrap();
            let r = importar(&leer_texto(&b).unwrap(), archivo).unwrap();
            assert_eq!(r.formato, formato);
            eprintln!(
                "{archivo}: {} · {} bandas · {} puntos · preamp {} {:.2} dB · realce {:.2} dB · avisos {:?}",
                r.formato,
                r.config.bandas.len(),
                r.config.grafica.as_ref().map_or(0, |g| g.puntos.len()),
                if r.config.preamp_auto { "auto" } else { "manual" },
                r.config.preamp_efectivo(44_100.0),
                r.config.realce_maximo(44_100.0),
                r.avisos
            );
        }
    }
}
