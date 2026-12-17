//! Ruta de señal y clasificación de calidad (estilo Roon, §4).

use serde::Serialize;

use super::formato::{Origen, TipoFuente, BITS_S24};
use super::motor::SILENCIO_DB;
use super::remuestreo::{Fase, InfoRemuestreo};
use super::salida::{Modo, Negociado};
use super::tiempo_real::{InfoTiempoReal, PERIODOS_RETRASO};
use super::verificacion::{self, Modo as ModoVerificacion};
use super::{HZ_POR_KHZ, HZ_POR_MHZ};
use crate::tiempo::SEGUNDOS_POR_MINUTO;

/// Distancia a un entero por debajo de la que una frecuencia en kHz se
/// escribe sin decimales.
const TOLERANCIA_KHZ_ENTEROS: f64 = 1e-9;
/// Separador de miles (espacio fino) y cifras de cada grupo.
const SEPARADOR_MILES: char = '\u{202F}';
const CIFRAS_POR_GRUPO: usize = 3;
/// Bits de salida desde los que una fuente en coma flotante sale «directa»
/// (sin perder nada que se oiga).
const BITS_DIRECTA_MIN: u32 = BITS_S24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Calidad {
    /// Morado: exclusiva, sin pérdida, frecuencia nativa, sin dither, sin DSP.
    BitPerfect,
    /// Azul: fuente con pérdida entregada sin modificar tras decodificar.
    Directa,
    /// Verde: frecuencia nativa con DSP de 64 bits (PEQ) y dither a la
    /// máxima resolución del DAC.
    AltaCalidad,
    /// Amarillo: salida compartida, frecuencia distinta o reducción de bits.
    Procesada,
}

#[derive(Debug, Clone, Serialize)]
pub struct Paso {
    pub etapa: String,
    pub detalle: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Resultado {
    /// Comprobado y correcto.
    Bien,
    /// Aún no hay datos suficientes.
    Espera,
    /// Funciona, pero con algo que conviene saber.
    Aviso,
    /// Comprobado y falló.
    Mal,
}

/// Algo que el reproductor mide en lugar de suponer.
#[derive(Debug, Clone, Serialize)]
pub struct Comprobacion {
    pub titulo: String,
    /// Todo en una línea (diagnóstico y versiones viejas de la interfaz).
    pub detalle: String,
    pub resultado: Resultado,
    /// El veredicto en dos o tres palabras («Sin cortes», «Íntegra»…).
    pub resumen: String,
    /// Las lecturas una a una, con qué significa cada una.
    pub lecturas: Vec<Lectura>,
}

/// Una lectura de una comprobación: qué se mide, cuánto da y qué quiere decir.
#[derive(Debug, Clone, Serialize)]
pub struct Lectura {
    pub nombre: String,
    pub valor: String,
    pub nota: String,
    pub resultado: Resultado,
}

fn lectura(nombre: &str, valor: impl Into<String>, nota: impl Into<String>, resultado: Resultado) -> Lectura {
    Lectura { nombre: nombre.into(), valor: valor.into(), nota: nota.into(), resultado }
}

/// Milisegundos con coma decimal, como el resto de la interfaz.
fn ms(x: f64) -> String {
    format!("{x:.1} ms").replace('.', ",")
}

#[derive(Debug, Clone, Serialize)]
pub struct RutaSenal {
    pub calidad: Calidad,
    pub pasos: Vec<Paso>,
    /// Verificación bit-perfect y estado del hilo de tiempo real.
    pub comprobaciones: Vec<Comprobacion>,
    pub notas: Vec<String>,
}

/// Resumen del PEQ cuando está procesando la señal.
#[derive(Debug, Clone)]
pub struct InfoPeq {
    pub bandas: usize,
    pub preamp_db: f64,
    /// Cómo se decidió el preamp automático («pico real medido»…), si lo es.
    pub preamp_auto: Option<String>,
    /// Coeficientes del FIR de la curva gráfica, si hay una.
    pub fir: Option<usize>,
    /// Bandas con biquads del *Cookbook* (como Poweramp) en vez de *matched*.
    pub cookbook: bool,
    /// Frecuencia a la que trabaja (la de salida si se remuestrea hacia
    /// arriba: el PEQ va después del remuestreo).
    pub frecuencia: u32,
    /// Factor del sobremuestreo automático (1: sin él).
    pub sobremuestreo: u32,
    /// Comparación A/B con el volumen igualado, si hay una: qué suena y
    /// con qué ganancia.
    pub comparacion: Option<String>,
}

/// Pico real de una fuente que suena en coma flotante sin PEQ y la
/// atenuación que evita el recorte (§3.2).
#[derive(Debug, Clone)]
pub struct InfoFuente {
    /// El pico se midió después del remuestreo (lo que llega al DAC).
    pub remuestreada: bool,
    /// `None` mientras se mide.
    pub pico_db: Option<f64>,
    /// ≤ 0 dB.
    pub atenuacion_db: f64,
}

/// Pista DSD: cómo llega al DAC.
#[derive(Debug, Clone)]
pub struct InfoDsd {
    /// Frecuencia del DSD del archivo.
    pub fuente: u32,
    /// DSD que llega al DAC en palabras DoP (`None`: sale en PCM).
    pub salida: Option<u32>,
    /// El DSD del archivo, intacto.
    pub directo: bool,
    /// Banda de paso de la conversión a PCM, si la hay.
    pub banda_hz: Option<f64>,
}

/// 2,8224 MHz
fn mhz(hz: u32) -> String {
    format!("{} MHz", hz as f64 / HZ_POR_MHZ).replace('.', ",")
}

fn paso(etapa: &str, detalle: impl Into<String>) -> Paso {
    Paso { etapa: etapa.into(), detalle: detalle.into() }
}

pub fn canales(n: u16) -> String {
    match n {
        1 => "mono".into(),
        2 => "estéreo".into(),
        n => format!("{n} canales"),
    }
}

fn khz(hz: u32) -> String {
    let k = hz as f64 / HZ_POR_KHZ;
    if (k - k.round()).abs() < TOLERANCIA_KHZ_ENTEROS {
        format!("{k:.0} kHz")
    } else {
        format!("{k:.1} kHz")
    }
}

/// Número con separador de miles.
fn miles(n: u64) -> String {
    let t = n.to_string();
    let mut s = String::new();
    for (i, c) in t.chars().enumerate() {
        if i > 0 && (t.len() - i) % CIFRAS_POR_GRUPO == 0 {
            s.push(SEPARADOR_MILES);
        }
        s.push(c);
    }
    s
}

fn duracion(frames: u64, frecuencia: u32) -> String {
    let s = frames / frecuencia.max(1) as u64;
    let minuto = SEGUNDOS_POR_MINUTO as u64;
    format!("{}:{:02}", s / minuto, s % minuto)
}

fn comprobacion_bitperfect(v: &verificacion::Estado, frecuencia: u32) -> Comprobacion {
    let exacta = matches!(v.modo, ModoVerificacion::Exacta { .. });
    let (titulo, que) = if exacta {
        ("Bit-perfect", "lo entregado al driver es idéntico al PCM del archivo")
    } else {
        ("Entrega al driver", "lo que sale del procesado llega íntegro al driver")
    };
    let mut lecturas = Vec::new();
    let (detalle, resultado, resumen) = if !v.coincide {
        let donde = v.diferencia_en.map(|f| format!(" (después de {})", duracion(f, frecuencia))).unwrap_or_default();
        if let Some(f) = v.diferencia_en {
            lecturas.push(lectura("Diferencia en", duracion(f, frecuencia), "Desde ahí no coincide", Resultado::Mal));
        }
        lecturas.push(lectura("Huella", format!("CRC32 {:08X}", v.crc), "No coincide con la esperada", Resultado::Mal));
        (format!("¡Diferencia{donde}! Lo entregado al driver no coincide con lo esperado"), Resultado::Mal, "¡No coincide!")
    } else if v.frames_verificados == 0 {
        ("Comprobando…".to_string(), Resultado::Espera, "Comprobando…")
    } else {
        let md5 = match v.md5 {
            Some(true) => " · MD5 del FLAC coincide",
            Some(false) => " · ¡el MD5 del FLAC no coincide!",
            None => "",
        };
        lecturas.push(lectura(
            "Comprobado",
            duracion(v.frames_verificados, frecuencia),
            "Lo sonado, muestra a muestra",
            Resultado::Bien,
        ));
        lecturas.push(lectura(
            "Huella",
            format!("CRC32 {:08X}", v.crc),
            if exacta { "Lo entregado coincide con el archivo" } else { "Lo entregado coincide con lo procesado" },
            Resultado::Bien,
        ));
        match v.md5 {
            Some(true) => lecturas.push(lectura("MD5 del FLAC", "Coincide", "La firma que guarda el archivo", Resultado::Bien)),
            Some(false) => lecturas.push(lectura("MD5 del FLAC", "No coincide", "El archivo está dañado o mal decodificado", Resultado::Mal)),
            None => {}
        }
        let resultado = if v.md5 == Some(false) { Resultado::Mal } else { Resultado::Bien };
        (
            format!("CRC32 {:08X} · {} verificados: {que}{md5}", v.crc, duracion(v.frames_verificados, frecuencia)),
            resultado,
            if v.md5 == Some(false) { "MD5 distinto" } else if exacta { "Idéntico al archivo" } else { "Íntegra" },
        )
    };
    Comprobacion { titulo: titulo.into(), detalle, resultado, resumen: resumen.into(), lecturas }
}

fn comprobacion_tiempo_real(t: &InfoTiempoReal) -> Comprobacion {
    let memoria = match (t.bufer_fijado, t.pila_fijada) {
        (true, true) => "memoria fijada",
        (true, false) => "búfer fijado en memoria",
        (false, true) => "pila fijada en memoria",
        (false, false) => "memoria sin fijar",
    };
    let plural = |n: u64, uno: &str, varios: &str| format!("{} {}", miles(n), if n == 1 { uno } else { varios });
    let detalle = format!(
        "{} · {memoria} · {} · {} · {} · peor intervalo {:.1} ms de {:.1}",
        t.prioridad,
        plural(t.asignaciones, "asignación", "asignaciones"),
        plural(t.underruns, "underrun", "underruns"),
        plural(t.retrasos, "despertar tardío", "despertares tardíos"),
        t.max_intervalo_ms,
        t.periodo_ms,
    );
    // Un underrun (el motor no llegó a tiempo y sonó silencio) o una
    // asignación de memoria en el hilo de tiempo real son fallos. Un
    // despertar tardío es un aviso: el hilo llegó casi un periodo tarde y
    // pudo oírse un clic, pero los datos se entregaron completos.
    let resultado = if t.underruns > 0 || t.asignaciones > 0 {
        Resultado::Mal
    } else if t.retrasos > 0 || !t.mmcss || !t.bufer_fijado {
        Resultado::Aviso
    } else {
        Resultado::Bien
    };
    let resumen = if t.underruns > 0 {
        "Hubo cortes"
    } else if t.asignaciones > 0 {
        "Con pausas"
    } else if t.retrasos > 0 {
        "Con retrasos"
    } else {
        "Sin cortes"
    };

    // Lo mismo, lectura a lectura y explicado.
    let asio = t.prioridad.contains("ASIO");
    let (prioridad, nota_prioridad) = if asio {
        ("Driver ASIO", "La pone el driver del DAC")
    } else if t.prioridad.contains("crítica") {
        ("Pro Audio crítica", "Windows atiende al audio antes que a nada")
    } else if t.mmcss {
        ("Pro Audio", "Windows atiende al audio antes que al resto")
    } else {
        ("Normal", "Sin prioridad: más riesgo de cortes")
    };
    let (mem, nota_mem) = match (t.bufer_fijado, t.pila_fijada) {
        (true, true) => ("Fijada", "No puede irse al disco a mitad de la pista"),
        (true, false) => ("Búfer fijado", "El audio no puede irse al disco"),
        (false, true) => ("Solo la pila", "El audio podría irse al disco: riesgo de clic"),
        (false, false) => ("Sin fijar", "El audio podría irse al disco: riesgo de clic"),
    };
    let cuenta = |n: u64, mal: Resultado| if n == 0 { Resultado::Bien } else { mal };
    let limite = t.periodo_ms * PERIODOS_RETRASO;
    let lecturas = vec![
        lectura("Prioridad", prioridad, nota_prioridad, if asio || t.mmcss { Resultado::Bien } else { Resultado::Aviso }),
        lectura("Memoria", mem, nota_mem, if t.bufer_fijado { Resultado::Bien } else { Resultado::Aviso }),
        lectura("Cortes", miles(t.underruns), "Veces que el DAC se quedó sin audio", cuenta(t.underruns, Resultado::Mal)),
        lectura("Retrasos", miles(t.retrasos), "Envíos que llegaron tarde (posible clic)", cuenta(t.retrasos, Resultado::Aviso)),
        lectura("Asignaciones", miles(t.asignaciones), "Pausas para pedir memoria. Deben ser 0", cuenta(t.asignaciones, Resultado::Mal)),
        lectura(
            "Peor espera",
            ms(t.max_intervalo_ms),
            format!("Entre dos envíos. Normal: {}; corte: {}", ms(t.periodo_ms), ms(limite)),
            if t.max_intervalo_ms < limite { Resultado::Bien } else { Resultado::Mal },
        ),
    ];
    Comprobacion { titulo: "Tiempo real".into(), detalle, resultado, resumen: resumen.into(), lecturas }
}

/// Una línea con el resultado final de la verificación de una pista.
pub fn resumen_verificacion(nombre: &str, v: &verificacion::Estado) -> String {
    let frames = miles(v.frames_verificados);
    match v.modo {
        _ if !v.coincide => format!("«{nombre}»: ¡lo entregado al driver NO coincidió con lo esperado!"),
        ModoVerificacion::Exacta { .. } => {
            let alcance = match (v.completo, v.desde_inicio) {
                (true, true) => "bit-perfect verificado de principio a fin",
                (true, false) => "bit-perfect verificado desde el último salto",
                (false, _) => "bit-perfect verificado hasta donde sonó",
            };
            let md5 = match v.md5 {
                Some(true) => " · MD5 del FLAC coincide",
                Some(false) => " · ¡el MD5 del FLAC NO coincide!",
                None => "",
            };
            format!("«{nombre}»: {alcance} · CRC32 {:08X} · {frames} frames{md5}", v.crc)
        }
        ModoVerificacion::Transporte => {
            format!("«{nombre}»: entrega al driver verificada (señal procesada) · CRC32 {:08X} · {frames} frames", v.crc)
        }
    }
}

/// Etapas opcionales de la ruta. Solo se pasan las que están activas.
#[derive(Default)]
pub struct Etapas<'a> {
    pub verificacion_dac: Option<&'a str>,
    pub peq: Option<&'a InfoPeq>,
    pub fuente_info: Option<&'a InfoFuente>,
    pub subida: Option<&'a InfoRemuestreo>,
    pub bajada: Option<&'a InfoRemuestreo>,
    pub bitperfect: Option<&'a verificacion::Estado>,
    pub tiempo_real: Option<&'a InfoTiempoReal>,
    pub dsd: Option<&'a InfoDsd>,
}

/// Entrada compatible con las herramientas que usan la firma original.
/// Para código nuevo, usar `ruta_con_etapas` con campos nombrados.
pub fn construir(
    origen: &Origen,
    n: &Negociado,
    verificacion_dac: Option<&str>,
    peq: Option<&InfoPeq>,
    fuente_info: Option<&InfoFuente>,
    subida: Option<&InfoRemuestreo>,
    bajada: Option<&InfoRemuestreo>,
    bitperfect: Option<&verificacion::Estado>,
    tiempo_real: Option<&InfoTiempoReal>,
    dsd: Option<&InfoDsd>,
) -> RutaSenal {
    ruta_con_etapas(origen, n, Etapas {
        verificacion_dac, peq, fuente_info, subida, bajada, bitperfect, tiempo_real, dsd,
    })
}

pub fn ruta_con_etapas(origen: &Origen, n: &Negociado, etapas: Etapas<'_>) -> RutaSenal {
    let Etapas {
        verificacion_dac, peq, fuente_info, subida, bajada, bitperfect, tiempo_real, dsd,
    } = etapas;
    let mut notas = Vec::new();
    let fuente = match (dsd, origen.tipo) {
        (Some(d), _) => format!(
            "{} · {} · 1 bit · {}",
            super::dsd::nombre(d.fuente),
            mhz(d.fuente),
            canales(origen.canales)
        ),
        (None, TipoFuente::Entera { bits }) => format!("{} · {bits} bits · {} · {}", origen.codec, khz(origen.frecuencia), canales(origen.canales)),
        (None, TipoFuente::Flotante { .. }) => format!("{} · {} · {}", origen.codec, khz(origen.frecuencia), canales(origen.canales)),
    };
    let decodificador = match (dsd, origen.tipo) {
        (Some(d), _) if d.directo => "DSD intacto, sin convertir: va al DAC en palabras DoP".to_string(),
        (Some(d), _) => format!(
            "DSD → PCM de 64 bits a {} · FIR de fase lineal{}",
            khz(origen.frecuencia),
            d.banda_hz.map(|b| format!(", plano hasta {} kHz", b / HZ_POR_KHZ).replace('.', ",")).unwrap_or_default()
        ),
        (None, TipoFuente::Entera { .. }) => "Enteros sin conversión (Symphonia)".to_string(),
        (None, TipoFuente::Flotante { .. }) => "Coma flotante de 64 bits, sin recortar picos (Symphonia)".to_string(),
    };
    let mut pasos = vec![paso("ORIGEN", fuente), paso("DECODIFICADOR", decodificador)];
    // Sin PEQ, una fuente en coma flotante (o una pista que se remuestrea)
    // se baja lo justo para que su pico real no pase de 0 dBFS: nunca
    // recorta.
    let atenuada = fuente_info.is_some_and(|f| f.atenuacion_db < 0.0);
    if let Some(f) = fuente_info {
        let de = if f.remuestreada { "remuestreada" } else { "de la fuente" };
        let detalle = match (f.pico_db, atenuada) {
            (Some(p), _) if p < SILENCIO_DB => None,
            (Some(p), true) => Some(format!(
                "{:+.1} dB en 64 bits · pico real {de} {p:+.1} dBTP → {:+.1} dBTP, sin recorte",
                f.atenuacion_db,
                p + f.atenuacion_db
            )),
            (Some(_), false) => None,
            (None, true) => Some(format!("{:+.1} dB provisional, midiendo el pico real", f.atenuacion_db)),
            (None, false) => Some(format!("midiendo el pico real {de}")),
        };
        if let Some(d) = detalle {
            pasos.push(paso("ATENUACIÓN", d));
        }
        if let (Some(p), false) = (f.pico_db, atenuada) {
            if p >= SILENCIO_DB {
                let de = if f.remuestreada { "de la pista remuestreada" } else { "de la fuente" };
                notas.push(format!("Pico real {de}: {p:+.1} dBTP. No hace falta atenuar"));
            }
        }
    }

    let paso_peq = peq.map(|p| {
        let diseno = if p.cookbook { "biquads Cookbook como Poweramp (SVF de 64 bits)" } else { "SVF matched de 64 bits" };
        let bandas = match p.bandas {
            0 => None,
            1 => Some(format!("1 banda · {diseno}")),
            n => Some(format!("{n} bandas · {diseno}")),
        };
        let fir = p.fir.map(|n| format!("curva gráfica · FIR de fase mínima de {n} coeficientes"));
        let preamp = match (&p.preamp_auto, p.preamp_db == 0.0) {
            (Some(como), _) => Some(format!("preamp auto {:+.1} dB ({como})", p.preamp_db)),
            (None, true) => None,
            (None, false) => Some(format!("preamp {:+.1} dB", p.preamp_db)),
        };
        let mut partes: Vec<String> = [bandas, fir, preamp].into_iter().flatten().collect();
        if subida.is_some() || bajada.is_some() {
            partes.push(format!("a {}", khz(p.frecuencia)));
        }
        let mut v = vec![paso("PEQ", partes.join(" · "))];
        if let Some(c) = &p.comparacion {
            v.push(paso("COMPARACIÓN A/B", c.clone()));
        }
        v
    }).unwrap_or_default();
    let sobremuestreo = peq.map_or(1, |p| p.sobremuestreo);
    let filtro = |r: &InfoRemuestreo| {
        let preeco = match r.fase {
            Fase::Minima => "sin pre-eco".to_string(),
            _ => format!("pre-eco {:.0} dB", r.preeco_db),
        };
        format!(
            "{} → {} · sinc de {} en 64 bits ({preeco}) · {} coeficientes · rechazo {:.0} dB",
            khz(r.entrada),
            khz(r.salida),
            r.fase.nombre(),
            miles(r.coeficientes as u64),
            r.rechazo_db
        )
    };
    // Cadena: [subida] → PEQ → [bajada] (`cadena.rs`). Con frecuencia fija
    // es un solo remuestreo, antes o después del PEQ; con el sobremuestreo
    // automático, el PEQ va entre una subida y una bajada.
    if let Some(r) = subida {
        pasos.push(paso(if sobremuestreo > 1 { "SOBREMUESTREO" } else { "REMUESTREO" }, filtro(r)));
    }
    pasos.extend(paso_peq);
    if let Some(r) = bajada {
        pasos.push(paso(if sobremuestreo > 1 { "VUELTA" } else { "REMUESTREO" }, filtro(r)));
    }
    // DSD remodulado: de vuelta a DSD antes de la salida.
    let remodulado = dsd.filter(|d| !d.directo).and_then(|d| d.salida);
    if let (Some(fs), Some(d)) = (remodulado, dsd) {
        pasos.push(paso(
            "REMODULACIÓN",
            format!("PCM → {} ({}) · sigma-delta de 6.º orden, 1 bit · en palabras DoP", super::dsd::nombre(fs), mhz(fs)),
        ));
        if fs < d.fuente {
            notas.push(format!(
                "El DAC admite DoP hasta {}: el {} se remodula a esa frecuencia",
                super::dsd::nombre(fs),
                super::dsd::nombre(d.fuente)
            ));
        }
    }
    if sobremuestreo > 1 {
        notas.push(format!(
            "Sobremuestreo ×{sobremuestreo} para el PEQ ({}): reduce el error de la curva a menos de {} dB",
            khz(peq.map_or(0, |p| p.frecuencia)),
            super::cadena::OBJETIVO_DB.to_string().replace('.', ",")
        ));
    }
    if let (Some(r), true) = (subida.or(bajada), n.frecuencia != origen.frecuencia && remodulado.is_none()) {
        notas.push(format!(
            "Frecuencia fija: la pista pasa a {}. Plana hasta {} kHz, sin aliasing",
            khz(n.frecuencia),
            format!("{:.1}", r.banda_hz / HZ_POR_KHZ).replace('.', ",")
        ));
    }

    let modo = match n.modo {
        Modo::Exclusivo => "exclusivo",
        Modo::Compartido => "compartido",
    };
    let conformado = n.info_dither.and_then(|d| d.conformado);
    let dither = match n.info_dither {
        Some(d) if d.conformado.is_some() => format!(" · dither TPDF a {} bits con conformado de ruido", d.bits),
        Some(d) => format!(" · dither TPDF a {} bits", d.bits),
        None => String::new(),
    };
    let dop = match dsd.and_then(|d| d.salida) {
        Some(fs) => format!(" · DoP ({})", super::dsd::nombre(fs)),
        None => String::new(),
    };
    pasos.push(paso("SALIDA", format!("{} {modo} · {} · {}{dop}{dither}", n.api, n.nombre_formato, khz(n.frecuencia))));
    pasos.push(paso(
        "DAC",
        match verificacion_dac {
            Some(v) => format!("{} — {v}", n.dispositivo),
            None => n.dispositivo.clone(),
        },
    ));

    // Notas aclaratorias.
    let bits_fuente = origen.bits_efectivos();
    let contenedor = n.formato.bytes() as u32 * u8::BITS;
    if peq.is_none() && origen.es_entera() && bits_fuente < contenedor && !n.dither {
        notas.push(format!("{bits_fuente} bits dentro de {contenedor}: el resto son ceros"));
    }
    if let Some(d) = n.info_dither {
        if peq.is_some() || subida.is_some() || bajada.is_some() || atenuada {
            // §5.3: todo el procesado en 64 bits y una sola conversión a
            // entero, la última.
            let mut etapas = Vec::new();
            if atenuada {
                etapas.push("atenuación");
            }
            if let Some(p) = peq {
                etapas.push(if p.preamp_db != 0.0 { "PEQ con preamp" } else { "PEQ" });
                if p.comparacion.is_some() {
                    etapas.push("comparación A/B");
                }
            }
            if sobremuestreo > 1 {
                etapas.push("sobremuestreo");
            } else if subida.is_some() || bajada.is_some() {
                etapas.push("remuestreo");
            }
            let etapas = match etapas.split_last() {
                Some((u, [])) => u.to_string(),
                Some((u, resto)) => format!("{} y {u}", resto.join(", ")),
                None => String::new(),
            };
            let conformado = if d.conformado.is_some() { " con conformado de ruido" } else { "" };
            notas.push(format!("Cuantización: {etapas} en 64 bits. Al final, a {} bits con dither TPDF{conformado}", d.bits));
        } else {
            notas.push(format!(
                "De {} a {} bits con dither TPDF",
                if origen.es_entera() { bits_fuente.to_string() } else { "coma flotante".into() },
                d.bits
            ));
        }
    }
    if let Some(m) = conformado {
        notas.push(format!(
            "Conformado de ruido: {:.0} dB de ruido audible ({:+.0} dB en total), movido a los agudos",
            m.audible_db, m.total_db
        ));
    }
    if n.recortadas > 0 {
        if peq.is_some() {
            notas.push(format!("{} muestras recortadas: baja el preamp del PEQ", n.recortadas));
        } else if subida.is_some() || bajada.is_some() {
            notas.push(format!(
                "{} muestras recortadas al remuestrear: la pista llega al límite y aún no estaba medida",
                n.recortadas
            ));
        } else {
            notas.push(format!("{} muestras recortadas: la fuente pasa de 0 dBFS", n.recortadas));
        }
    }
    if n.underruns > 0 {
        notas.push(format!("{} cortes: el búfer se quedó vacío", n.underruns));
    }
    if n.modo == Modo::Compartido {
        notas.push("Compartido: Windows puede remuestrear y cambiar el volumen".into());
    } else {
        notas.push("Exclusivo: no se aplica el volumen de Windows".into());
    }

    let mut comprobaciones = Vec::new();
    if let Some(v) = bitperfect {
        comprobaciones.push(comprobacion_bitperfect(v, n.frecuencia));
    }
    if let Some(t) = tiempo_real {
        comprobaciones.push(comprobacion_tiempo_real(t));
    }
    // Una diferencia medida pesa más que cualquier suposición.
    let desmentido = bitperfect.is_some_and(|v| !v.coincide || v.md5 == Some(false));

    // La frecuencia de las palabras DoP no es la del PCM que se remodula.
    let otra_frecuencia = n.frecuencia != origen.frecuencia && remodulado.is_none();
    let calidad = if n.modo == Modo::Compartido || otra_frecuencia || desmentido {
        Calidad::Procesada
    } else if peq.is_some() || atenuada || dsd.is_some_and(|d| !d.directo) {
        Calidad::AltaCalidad
    } else if origen.es_entera() {
        if n.dither { Calidad::Procesada } else { Calidad::BitPerfect }
    } else if n.formato.bits_validos() >= BITS_DIRECTA_MIN && n.recortadas == 0 {
        Calidad::Directa
    } else {
        Calidad::Procesada
    };
    RutaSenal { calidad, pasos, comprobaciones, notas }
}
