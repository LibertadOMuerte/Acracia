//! Curvas objetivo de auriculares: las que vienen dentro del programa
//! (Harman over-ear 2018 y Diffuse Field, de AutoEq, licencia MIT; PEQdB
//! Diamond β, de PEQdB, CC BY; ver `objetivos/LEEME.md`) y las que importa el usuario, guardadas como CSV
//! en su carpeta de datos. Se dibujan en la gráfica del PEQ junto a la
//! medida de los auriculares, las dos con 0 dB a 1 kHz.
//!
//! El formato es el mismo para todas (pares frecuencia/dB y `db(f)`
//! interpolado), pensado para poder ajustar una EQ contra la curva más
//! adelante.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::grafica::Curva;
use super::peq::{Banda, Config, Filtros, Medida, Tipo};
use super::perfiles::leer_medida;
use super::{rejilla_audible, AUDIBLE_DESDE_HZ, AUDIBLE_HASTA_HZ, DB_POTENCIA, HZ_POR_KHZ};

/// Frecuencia a la que se alinean curva objetivo y medida.
pub const REFERENCIA_HZ: f64 = 1000.0;
/// Lo que tiene que abarcar como mínimo una curva objetivo importada, y la
/// medida con la que se crea una.
const CUBRIR_DESDE_HZ: f64 = 200.0;
const IMPORTAR_HASTA_HZ: f64 = 5000.0;
const CREAR_HASTA_HZ: f64 = 10_000.0;
/// Letras como mucho del nombre de una curva guardada.
const NOMBRE_MAX_LETRAS: usize = 80;
/// Crear una curva: suavizado (1/n de octava) y corte de los agudos por
/// defecto, límites del corte, frecuencias mínimas de la rejilla y puntos
/// mínimos por encima del corte.
const SUAVIZADO_POR_DEFECTO: u32 = 6;
const CORTE_POR_DEFECTO_HZ: f64 = 6000.0;
const CORTE_MIN_HZ: f64 = 1000.0;
const CORTE_MAX_HZ: f64 = 16_000.0;
const FRECUENCIAS_MIN: usize = 16;
const AGUDOS_PUNTOS_MIN: usize = 3;
/// Rejilla de la curva creada: pasos por octava.
const PASOS_POR_OCTAVA: f64 = 48.0;
/// Medio fundido entre la curva y la recta de los agudos (1/6 de octava a
/// cada lado del corte).
const MEDIO_FUNDIDO_OCTAVAS: f64 = 1.0 / 6.0;
/// Frecuencia a la que se calcula la respuesta de los filtros al ecualizar
/// una curva (matched, a menos de 0.05 dB del prototipo).
const FS_ECUALIZAR: f64 = 96_000.0;

const PREFIJO_INTEGRADA: &str = "integrada:";
const PREFIJO_PROPIA: &str = "propia:";

const FUENTE_AUTOEQ: &str = "AutoEq (Jaakko Pasanen), licencia MIT";

const INTEGRADAS: &[Integrada] = &[
    Integrada {
        clave: "harman-over-ear-2018",
        nombre: "Harman over-ear 2018",
        equipo: "GRAS 43AG / 45CA",
        fuente: FUENTE_AUTOEQ,
        datos: include_str!("../../objetivos/harman-over-ear-2018.csv"),
    },
    Integrada {
        clave: "diffuse-field-gras-kemar",
        nombre: "Diffuse Field (GRAS / KEMAR)",
        equipo: "GRAS 43AG / KEMAR",
        fuente: FUENTE_AUTOEQ,
        datos: include_str!("../../objetivos/diffuse-field-gras-kemar.csv"),
    },
    Integrada {
        clave: "diffuse-field-5128",
        nombre: "Diffuse Field (B&K 5128)",
        equipo: "B&K 5128",
        fuente: FUENTE_AUTOEQ,
        datos: include_str!("../../objetivos/diffuse-field-5128.csv"),
    },
    Integrada {
        clave: "peqdb-diamond-beta",
        nombre: "PEQdB Diamond β",
        equipo: "GRAS 43AG",
        fuente: "PEQdB (peqdb.com), licencia CC BY",
        datos: include_str!("../../objetivos/peqdb-diamond-beta.txt"),
    },
    Integrada {
        clave: "mr-coil-preferences",
        nombre: "Mr. Coil Preferences",
        equipo: "GRAS 43AG",
        fuente: "PEQdB Diamond β (PEQdB, CC BY) + los filtros de Mr. Coil",
        datos: include_str!("../../objetivos/mr-coil-preferences.csv"),
    },
];

#[derive(Debug, Clone, Serialize)]
pub struct Objetivo {
    /// `integrada:<clave>` o `propia:<archivo>`.
    pub id: String,
    pub nombre: String,
    /// Equipo de medida para el que está definida la curva: solo tiene
    /// sentido compararla con medidas hechas en un equipo parecido.
    pub equipo: String,
    /// De dónde sale y con qué licencia.
    pub fuente: String,
    pub integrada: bool,
    /// Pares (frecuencia en Hz, dB), ordenados por frecuencia.
    #[serde(skip)]
    pub puntos: Vec<[f64; 2]>,
}

struct Integrada {
    clave: &'static str,
    nombre: &'static str,
    equipo: &'static str,
    fuente: &'static str,
    datos: &'static str,
}

impl Objetivo {
    /// Nivel de la curva en `f` (interpolación monótona en escala
    /// logarítmica; fuera del rango, el valor del extremo).
    pub fn db(&self, f: f64) -> f64 {
        Curva::new(&self.puntos).db(f)
    }

    /// Para recorrer muchas frecuencias sin rehacer la interpolación.
    pub fn curva(&self) -> Curva {
        Curva::new(&self.puntos)
    }

    /// Rango de frecuencias que cubre.
    pub fn rango(&self) -> (f64, f64) {
        (self.puntos.first().map_or(0.0, |p| p[0]), self.puntos.last().map_or(0.0, |p| p[0]))
    }

    /// La curva en las frecuencias pedidas con 0 dB a 1 kHz, como se
    /// dibuja la medida de los auriculares. Fuera del rango, `None`.
    pub fn relativa(&self, frecuencias: &[f64]) -> Vec<Option<f64>> {
        let medida = Medida { nombre: String::new(), puntos: self.puntos.clone(), visible: true };
        medida.curvas(frecuencias, &vec![0.0; frecuencias.len()]).0
    }
}

/// Las curvas que vienen con el programa.
pub fn integradas() -> Vec<Objetivo> {
    INTEGRADAS
        .iter()
        .map(|i| Objetivo {
            id: format!("{PREFIJO_INTEGRADA}{}", i.clave),
            nombre: i.nombre.to_string(),
            equipo: i.equipo.to_string(),
            fuente: i.fuente.to_string(),
            integrada: true,
            puntos: leer_medida(i.datos, i.clave).expect("curva objetivo integrada válida").puntos,
        })
        .collect()
}

/// Todas: primero las integradas y luego las del usuario (por nombre).
pub fn todas(dir: &Path) -> Vec<Objetivo> {
    let mut lista = integradas();
    lista.extend(propias(dir));
    lista
}

pub fn buscar(dir: &Path, id: &str) -> Option<Objetivo> {
    if id.starts_with(PREFIJO_INTEGRADA) {
        integradas().into_iter().find(|o| o.id == id)
    } else {
        let archivo = id.strip_prefix(PREFIJO_PROPIA)?;
        leer_propia(&dir.join(nombre_seguro(archivo)?))
    }
}

/// Las curvas que importó el usuario (`<dir>/*.csv`).
pub fn propias(dir: &Path) -> Vec<Objetivo> {
    let Ok(entradas) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut lista: Vec<Objetivo> = entradas
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("csv")))
        .filter_map(|p| leer_propia(&p))
        .collect();
    lista.sort_by_key(|o| o.nombre.to_lowercase());
    lista
}

fn leer_propia(ruta: &Path) -> Option<Objetivo> {
    let texto = std::fs::read_to_string(ruta).ok()?;
    let archivo = ruta.file_name()?.to_string_lossy().into_owned();
    let nombre = ruta.file_stem()?.to_string_lossy().into_owned();
    let puntos = leer_medida(&texto, &archivo).ok()?.puntos;
    // La primera línea guarda de dónde se importó.
    let fuente = texto
        .lines()
        .next()
        .and_then(|l| l.strip_prefix("# "))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Importada por ti".into());
    Some(Objetivo { id: format!("{PREFIJO_PROPIA}{archivo}"), nombre, equipo: String::new(), fuente, integrada: false, puntos })
}

/// Un nombre de archivo sin rutas ni caracteres que Windows no admite.
fn nombre_seguro(nombre: &str) -> Option<String> {
    let limpio: String = nombre
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .collect::<String>()
        .trim()
        .trim_matches('.')
        .to_string();
    (!limpio.is_empty() && limpio != "..").then_some(limpio)
}

/// Lee una curva objetivo (dos columnas frecuencia/dB: squig.link, AutoEq,
/// REW…) y la guarda en `dir` como `<nombre>.csv`, en el formato de AutoEq.
/// Si ya había una con ese nombre, la sustituye.
pub fn importar(dir: &Path, texto: &str, archivo: &str) -> Result<Objetivo, String> {
    let medida = leer_medida(texto, archivo).map_err(|e| e.replace("una medida de respuesta en frecuencia", "una curva objetivo"))?;
    let (desde, hasta) = (medida.puntos[0][0], medida.puntos[medida.puntos.len() - 1][0]);
    if desde > CUBRIR_DESDE_HZ || hasta < IMPORTAR_HASTA_HZ {
        return Err(format!(
            "La curva solo cubre de {desde:.0} a {hasta:.0} Hz; una curva objetivo debe abarcar al menos de {CUBRIR_DESDE_HZ} Hz a {} kHz.",
            IMPORTAR_HASTA_HZ / HZ_POR_KHZ
        ));
    }
    let base = Path::new(archivo).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    // squig.link exporta «<nombre> Target.txt»; el nombre ya dice que lo es.
    let base = base.strip_suffix(" Target").unwrap_or(&base).to_string();
    guardar(dir, &base, &medida.puntos, &format!("Importada de {archivo}"))
}

/// Guarda una curva en `dir` como `<nombre>.csv` (formato de AutoEq, con
/// una primera línea que dice de dónde sale). Sustituye a la del mismo nombre.
pub fn guardar(dir: &Path, nombre: &str, puntos: &[[f64; 2]], origen: &str) -> Result<Objetivo, String> {
    let base = nombre_seguro(nombre).unwrap_or_else(|| "Curva objetivo".into());
    let base: String = base.chars().take(NOMBRE_MAX_LETRAS).collect();
    std::fs::create_dir_all(dir).map_err(|e| format!("No se pudo crear {}: {e}", dir.display()))?;
    let destino: PathBuf = dir.join(format!("{base}.csv"));
    let origen = origen.replace(['\r', '\n'], " ");
    let mut csv = format!("# {origen}\nfrequency,raw\n");
    for p in puntos {
        csv.push_str(&format!("{:.2},{:.3}\n", p[0], p[1]));
    }
    std::fs::write(&destino, csv).map_err(|e| format!("No se pudo guardar {}: {e}", destino.display()))?;
    leer_propia(&destino).ok_or_else(|| "La curva guardada no se pudo volver a leer".into())
}

// ---------- Crear una curva objetivo desde la medida y la EQ ----------

/// Cómo se fija el nivel de la recta de los agudos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NivelAgudos {
    /// Promedio de energía de la respuesta (sin suavizar) desde el corte:
    /// pesa más los picos que la media en dB, como los oye el oído.
    #[default]
    Energia,
    /// Media de los picos (máximos locales) de la respuesta desde el corte.
    Picos,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpcionesCrear {
    /// Suavizado en fracción de octava: 3 = 1/3 de octava, 6, 12…
    /// (0: sin suavizar).
    pub suavizado: u32,
    /// Desde aquí, la curva es una recta horizontal.
    pub corte_hz: f64,
    #[serde(default)]
    pub nivel: NivelAgudos,
}

impl Default for OpcionesCrear {
    fn default() -> Self {
        OpcionesCrear { suavizado: SUAVIZADO_POR_DEFECTO, corte_hz: CORTE_POR_DEFECTO_HZ, nivel: NivelAgudos::Energia }
    }
}

/// Resultado: los puntos de la curva (0 dB a 1 kHz) y el nivel de la recta.
#[derive(Debug, Clone)]
pub struct Creada {
    pub puntos: Vec<[f64; 2]>,
    pub nivel_agudos_db: f64,
}

/// Rejilla de la curva creada: 1/48 de octava de 20 Hz a 20 kHz.
pub fn rejilla() -> Vec<f64> {
    let n = (PASOS_POR_OCTAVA * (AUDIBLE_HASTA_HZ / AUDIBLE_DESDE_HZ).log2()).round() as usize;
    rejilla_audible(AUDIBLE_HASTA_HZ, n)
}

/// Curva objetivo = respuesta de los auriculares con la EQ (`medida` +
/// `eq_db` en `frecuencias`), alineada a 0 dB en 1 kHz, suavizada a
/// 1/`suavizado` de octava; desde `corte_hz` una recta al nivel promedio de
/// los agudos (enlazada con un fundido de 1/3 de octava centrado en el corte,
/// para que no quede un escalón).
pub fn crear(medida: &Medida, frecuencias: &[f64], eq_db: &[f64], opciones: &OpcionesCrear) -> Result<Creada, String> {
    if medida.puntos.len() < 2 || frecuencias.len() != eq_db.len() || frecuencias.len() < FRECUENCIAS_MIN {
        return Err("Hace falta la respuesta de los auriculares cargada para crear la curva".into());
    }
    let (desde, hasta) = (medida.puntos[0][0], medida.puntos[medida.puntos.len() - 1][0]);
    if desde > CUBRIR_DESDE_HZ || hasta < CREAR_HASTA_HZ {
        return Err(format!(
            "La medida cubre de {desde:.0} a {hasta:.0} Hz; para crear una curva objetivo debe ir al menos de {CUBRIR_DESDE_HZ} Hz a {} kHz.",
            CREAR_HASTA_HZ / HZ_POR_KHZ
        ));
    }
    let corte = opciones.corte_hz;
    if !(CORTE_MIN_HZ..=CORTE_MAX_HZ).contains(&corte) {
        return Err(format!("El corte de los agudos debe estar entre {} y {} kHz", CORTE_MIN_HZ / HZ_POR_KHZ, CORTE_MAX_HZ / HZ_POR_KHZ));
    }
    let curva = Curva::new(&medida.puntos);
    // Con la EQ, en dB. Fuera de lo medido se mantiene el extremo.
    let bruta: Vec<f64> = frecuencias.iter().zip(eq_db).map(|(&f, e)| curva.db(f) + e).collect();
    let suave = suavizar(frecuencias, &bruta, opciones.suavizado);

    // Nivel de los agudos sobre la respuesta sin suavizar (los picos son
    // justo lo que se quiere promediar).
    let agudos: Vec<f64> = frecuencias.iter().zip(&bruta).filter(|(f, _)| **f >= corte && **f <= hasta.min(AUDIBLE_HASTA_HZ)).map(|(_, d)| *d).collect();
    if agudos.len() < AGUDOS_PUNTOS_MIN {
        return Err("No hay datos de la medida por encima del corte".into());
    }
    let nivel = match opciones.nivel {
        NivelAgudos::Energia => DB_POTENCIA * (agudos.iter().map(|d| 10f64.powf(d / DB_POTENCIA)).sum::<f64>() / agudos.len() as f64).log10(),
        NivelAgudos::Picos => {
            let picos: Vec<f64> = (1..agudos.len() - 1).filter(|&i| agudos[i] >= agudos[i - 1] && agudos[i] > agudos[i + 1]).map(|i| agudos[i]).collect();
            if picos.is_empty() { agudos.iter().cloned().fold(f64::MIN, f64::max) } else { picos.iter().sum::<f64>() / picos.len() as f64 }
        }
    };
    // Fundido de 1/3 de octava (coseno alzado en escala logarítmica).
    let (a, b) = (corte * 2f64.powf(-MEDIO_FUNDIDO_OCTAVAS), corte * 2f64.powf(MEDIO_FUNDIDO_OCTAVAS));
    let mezclada: Vec<f64> = frecuencias
        .iter()
        .zip(&suave)
        .map(|(&f, &d)| {
            if f <= a {
                d
            } else if f >= b {
                nivel
            } else {
                let t = (f / a).ln() / (b / a).ln();
                let w = 0.5 - 0.5 * (std::f64::consts::PI * t).cos();
                d * (1.0 - w) + nivel * w
            }
        })
        .collect();
    let referencia = Curva::new(&frecuencias.iter().zip(&mezclada).map(|(&f, &d)| [f, d]).collect::<Vec<_>>()).db(REFERENCIA_HZ);
    Ok(Creada {
        puntos: frecuencias.iter().zip(&mezclada).map(|(&f, &d)| [f, d - referencia]).collect(),
        nivel_agudos_db: nivel - referencia,
    })
}

/// Suavizado de 1/`n` de octava: media en dB de los puntos dentro de
/// ±1/(2n) de octava. `n == 0` no suaviza.
pub fn suavizar(frecuencias: &[f64], db: &[f64], n: u32) -> Vec<f64> {
    if n == 0 {
        return db.to_vec();
    }
    let medio = 2f64.powf(1.0 / (2.0 * n as f64));
    let (mut i0, mut i1) = (0usize, 0usize);
    let mut suma = 0.0;
    frecuencias
        .iter()
        .map(|&f| {
            while i1 < frecuencias.len() && frecuencias[i1] <= f * medio {
                suma += db[i1];
                i1 += 1;
            }
            while frecuencias[i0] < f / medio {
                suma -= db[i0];
                i0 += 1;
            }
            suma / (i1 - i0) as f64
        })
        .collect()
}

// ---------- Ecualizar una curva ----------

/// Una curva (objetivo o medida) con filtros encima: el editor «Ecualizar
/// curva…». Respuesta analógica de los filtros (matched a 96 kHz, a menos de
/// 0.05 dB del prototipo), sin preamp, en la rejilla de 1/48 de octava
/// dentro del rango de la curva. El nivel absoluto de la curva se conserva.
/// Devuelve los puntos y cuántos filtros cuentan.
pub fn ecualizar(puntos: &[[f64; 2]], bandas: &[Banda]) -> Result<(Vec<[f64; 2]>, Vec<Banda>), String> {
    let (Some(primero), Some(ultimo)) = (puntos.first(), puntos.last()) else {
        return Err("La curva base no tiene puntos".into());
    };
    let frecuencias: Vec<f64> = rejilla().into_iter().filter(|&f| f >= primero[0] && f <= ultimo[0]).collect();
    if frecuencias.len() < FRECUENCIAS_MIN {
        return Err("La curva base cubre muy pocas frecuencias para ecualizarla".into());
    }
    let config = Config {
        activado: true,
        preamp_db: 0.0,
        preamp_auto: false,
        bandas: bandas.to_vec(),
        grafica: None,
        medida: None,
        filtros: Filtros::Analogicos,
    }
    .saneada();
    let eq = config.respuesta_db(FS_ECUALIZAR, &frecuencias);
    let curva = Curva::new(puntos);
    let salida = frecuencias.iter().zip(&eq).map(|(&f, g)| [f, curva.db(f) + g]).collect();
    let usadas = config.bandas.into_iter().filter(|b| b.activa && b.ganancia_db != 0.0).collect();
    Ok((salida, usadas))
}

/// Los filtros en una línea, para el comentario de la curva guardada.
pub fn describir_filtros(bandas: &[Banda]) -> String {
    bandas
        .iter()
        .map(|b| {
            let t = match b.tipo {
                Tipo::Campana => "PK",
                Tipo::Graves => "LSQ",
                Tipo::Agudos => "HSQ",
            };
            format!("{t} {:.0} Hz {:+.1} dB Q {:.2}", b.frecuencia, b.ganancia_db, b.q)
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Texto de una curva para exportar: CSV de AutoEq (`frequency,raw`) o
/// texto con tabuladores sin cabecera (squig.link, REW). Los dos se
/// vuelven a importar aquí tal cual.
pub fn texto_curva(puntos: &[[f64; 2]], csv: bool, comentario: &str) -> String {
    let mut t = String::new();
    if csv {
        let comentario = comentario.replace(['\r', '\n'], " ");
        if !comentario.is_empty() {
            t.push_str(&format!("# {comentario}\n"));
        }
        t.push_str("frequency,raw\n");
    }
    for p in puntos {
        if csv {
            t.push_str(&format!("{:.2},{:.3}\n", p[0], p[1]));
        } else {
            t.push_str(&format!("{:.2}\t{:.3}\n", p[0], p[1]));
        }
    }
    t
}

/// Nombre de archivo seguro (sin `<>:"/\|?*`), o `None` si no queda nada.
pub fn nombre_archivo(nombre: &str) -> Option<String> {
    nombre_seguro(nombre).map(|n| n.chars().take(NOMBRE_MAX_LETRAS).collect())
}

/// Borra una curva importada (las integradas no se pueden borrar).
pub fn borrar(dir: &Path, id: &str) -> Result<(), String> {
    let archivo = id.strip_prefix(PREFIJO_PROPIA).and_then(nombre_seguro).ok_or("Las curvas incluidas no se pueden borrar")?;
    let ruta = dir.join(archivo);
    match std::fs::remove_file(&ruta) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("No se pudo borrar {}: {e}", ruta.display())),
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn banda(tipo: Tipo, frecuencia: f64, ganancia_db: f64, q: f64) -> Banda {
        Banda { id: 1, tipo, frecuencia, ganancia_db, q, activa: true }
    }

    #[test]
    fn ecualizar_una_curva() {
        let base = integradas().into_iter().find(|o| o.id.ends_with("harman-over-ear-2018")).unwrap();
        // Sin filtros: la misma curva en la rejilla.
        let (igual, usadas) = ecualizar(&base.puntos, &[]).unwrap();
        assert!(usadas.is_empty());
        for p in &igual {
            assert!((p[1] - base.db(p[0])).abs() < 1e-9);
        }
        // Una campana de +6 dB en 1 kHz sube 6 dB ahí y casi nada lejos.
        let mut b = vec![banda(Tipo::Campana, 1000.0, 6.0, 1.0), banda(Tipo::Graves, 100.0, 0.0, 0.7)];
        b[1].id = 2;
        let (eq, usadas) = ecualizar(&base.puntos, &b).unwrap();
        assert_eq!(usadas.len(), 1, "la banda de 0 dB no cuenta");
        let en = |f: f64| eq.iter().min_by(|a, b| (a[0] - f).abs().total_cmp(&(b[0] - f).abs())).unwrap();
        let p = en(1000.0);
        assert!((p[1] - base.db(p[0]) - 6.0).abs() < 0.05, "{:?}", p);
        let p = en(50.0);
        assert!((p[1] - base.db(p[0])).abs() < 0.1);
        // Una banda apagada no cuenta.
        b[0].activa = false;
        let (eq, usadas) = ecualizar(&base.puntos, &b).unwrap();
        assert!(usadas.is_empty());
        assert!(eq.iter().all(|p| (p[1] - base.db(p[0])).abs() < 1e-9));
        assert!(ecualizar(&[[1000.0, 0.0]], &[]).is_err());
        assert_eq!(describir_filtros(&[banda(Tipo::Agudos, 8000.0, -2.5, 0.7)]), "HSQ 8000 Hz -2.5 dB Q 0.70");
    }

    #[test]
    fn exportar_y_volver_a_leer() {
        let base = integradas().into_iter().find(|o| o.id.ends_with("diamond-beta")).unwrap();
        let (puntos, _) = ecualizar(&base.puntos, &[banda(Tipo::Campana, 3000.0, -3.0, 2.0)]).unwrap();
        for csv in [true, false] {
            let t = texto_curva(&puntos, csv, "Editada de\nPEQdB");
            assert_eq!(t.starts_with("# Editada de PEQdB\nfrequency,raw\n"), csv);
            let leida = leer_medida(&t, "x").unwrap();
            assert_eq!(leida.puntos.len(), puntos.len());
            for (a, b) in leida.puntos.iter().zip(&puntos) {
                assert!((a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.001);
            }
        }
        assert_eq!(nombre_archivo(" a/b: c? ").as_deref(), Some("a_b_ c_"));
    }

    fn dir_temporal(nombre: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("objetivos-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// Las curvas integradas se leen enteras y con los valores de AutoEq.
    #[test]
    fn integradas_completas() {
        let lista = integradas();
        assert_eq!(lista.len(), 5);
        for o in &lista[..3] {
            assert_eq!(o.puntos.len(), 695, "{}", o.nombre);
            assert_eq!(o.rango().0, 20.0);
            assert!((o.rango().1 - 19955.54).abs() < 0.01, "{}", o.nombre);
        }
        // PEQdB Diamond β: el archivo de PEQdB (SPL absoluto, 384 puntos).
        let diamante = &lista[3];
        assert_eq!(diamante.puntos.len(), 384);
        assert_eq!(diamante.puntos[0], [20.0, 82.981]);
        assert_eq!(diamante.rango(), (20.0, 20000.0));
        assert!(diamante.fuente.contains("CC BY"));
        // Mr. Coil Preferences = Diamond β + sus 12 filtros activos, en las
        // mismas frecuencias.
        let coil = &lista[4];
        assert_eq!(coil.puntos.len(), 384);
        let preset = "Filter 1: ON LSC Fc 150 Hz Gain -3.2 dB Q 0.500\nFilter 2: ON PK Fc 270 Hz Gain 2.8 dB Q 0.600\nFilter 3: ON PK Fc 1313 Hz Gain 2.3 dB Q 1.400\nFilter 4: ON PK Fc 1680 Hz Gain -0.5 dB Q 5.500\nFilter 5: ON PK Fc 2900 Hz Gain 1.5 dB Q 2.100\nFilter 6: ON PK Fc 2150 Hz Gain -0.5 dB Q 5.400\nFilter 7: ON PK Fc 4600 Hz Gain -1.3 dB Q 5.600\nFilter 8: ON PK Fc 5900 Hz Gain 2.1 dB Q 5.300\nFilter 9: ON PK Fc 3600 Hz Gain -0.7 dB Q 7.300\nFilter 10: ON PK Fc 6704 Hz Gain -4.4 dB Q 5.100\nFilter 11: ON PK Fc 8240 Hz Gain -1.5 dB Q 1.700\nFilter 12: ON PK Fc 5270 Hz Gain 0.5 dB Q 6.100\nFilter 13: OFF HSC Fc 6000 Hz Gain 7.0 dB Q 1.000\n";
        let mut c = super::super::perfiles::importar(preset, "p.txt").unwrap().config;
        c.activado = true;
        let f: Vec<f64> = diamante.puntos.iter().map(|p| p[0]).collect();
        let eq = c.respuesta_db(48_000.0, &f);
        for ((d, k), e) in diamante.puntos.iter().zip(&coil.puntos).zip(&eq) {
            assert_eq!(d[0], k[0]);
            assert!((k[1] - (d[1] + e)).abs() < 0.0006, "{d:?} {k:?} {e}");
        }
        let harman = &lista[0];
        // Valores del CSV de AutoEq.
        assert_eq!(harman.puntos[0], [20.0, 3.86]);
        assert_eq!(harman.puntos[1], [20.2, 3.89]);
        // Forma conocida: Harman over-ear 2018 realza los graves ~6 dB
        // (30 Hz frente a 200 Hz) y sube ~8 dB hacia 3 kHz; el Diffuse
        // Field tiene los graves planos y más ganancia del oído.
        let r = |o: &Objetivo, f: f64| o.db(f) - o.db(REFERENCIA_HZ);
        let graves = |o: &Objetivo| r(o, 30.0) - r(o, 200.0);
        assert!((5.0..7.5).contains(&graves(harman)), "{}", graves(harman));
        assert!((7.0..9.5).contains(&r(harman, 3000.0)), "{}", r(harman, 3000.0));
        for df in &lista[1..3] {
            assert!(graves(df).abs() < 1.0, "{}: {}", df.nombre, graves(df));
            assert!(r(df, 3000.0) > 10.0, "{}: {}", df.nombre, r(df, 3000.0));
        }
    }

    #[test]
    fn relativa_a_1_khz_y_huecos_fuera_de_rango() {
        let o = integradas().remove(0);
        let f = [10.0, 100.0, 1000.0, 10_000.0, 22_000.0];
        let r = o.relativa(&f);
        assert_eq!(r[0], None);
        assert_eq!(r[4], None);
        assert!(r[2].unwrap().abs() < 1e-9);
        assert!((r[1].unwrap() - (o.db(100.0) - o.db(1000.0))).abs() < 1e-9);
    }

    /// Una curva exportada de squig.link se importa, se guarda y se vuelve
    /// a encontrar con los mismos puntos; borrarla la quita de la lista.
    #[test]
    fn importar_buscar_borrar() {
        let dir = dir_temporal("importar");
        let mut texto = String::from("* squig.link target\n");
        for i in 0..200 {
            let f = 20.0 * 1000f64.powf(i as f64 / 199.0);
            texto.push_str(&format!("{f:.3}\t{:.2}\n", (f / 1000.0).log10() * 3.0));
        }
        let o = importar(&dir, &texto, "PEQdB Diamond B Target.txt").unwrap();
        assert_eq!(o.nombre, "PEQdB Diamond B");
        assert_eq!(o.id, "propia:PEQdB Diamond B.csv");
        assert!(!o.integrada);
        assert_eq!(o.fuente, "Importada de PEQdB Diamond B Target.txt");
        let otra = buscar(&dir, &o.id).unwrap();
        assert_eq!(otra.puntos.len(), 200);
        for (a, b) in otra.puntos.iter().zip(&o.puntos) {
            assert_eq!(a, b);
        }
        let ids: Vec<String> = todas(&dir).into_iter().map(|o| o.id).collect();
        assert_eq!(ids.len(), 6);
        assert_eq!(ids[5], o.id);
        // Rutas en el id: nada fuera de la carpeta.
        assert!(buscar(&dir, "propia:../../etc/passwd").is_none());
        assert!(borrar(&dir, "integrada:harman-over-ear-2018").is_err());
        borrar(&dir, &o.id).unwrap();
        assert!(buscar(&dir, &o.id).is_none());
        assert_eq!(todas(&dir).len(), 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Medida + EQ que la deja exactamente en Harman: la curva creada sin
    /// suavizar y con el corte en 16 kHz vuelve a ser Harman hasta el corte.
    #[test]
    fn crear_reproduce_la_respuesta_con_eq() {
        let harman = integradas().remove(0);
        let f = rejilla();
        assert_eq!(f.len(), 479);
        assert!((f[f.len() - 1] - 20_000.0).abs() < 1e-6);
        // Medida = Harman + un pico de 8 dB en 6 kHz; la EQ lo quita.
        let pico = |x: f64| 8.0 * (-((x / 6000.0).log2() * 4.0).powi(2)).exp();
        let medida = Medida { nombre: "m".into(), puntos: f.iter().map(|&x| [x, harman.db(x) + pico(x) + 3.0]).collect(), visible: true };
        let eq: Vec<f64> = f.iter().map(|&x| -pico(x)).collect();
        let c = crear(&medida, &f, &eq, &OpcionesCrear { suavizado: 0, corte_hz: 16_000.0, nivel: NivelAgudos::Energia }).unwrap();
        let base = harman.db(1000.0);
        for p in c.puntos.iter().filter(|p| p[0] < 14_000.0) {
            assert!((p[1] - (harman.db(p[0]) - base)).abs() < 0.02, "{p:?} {}", harman.db(p[0]) - base);
        }
        // Con el corte, los agudos son una recta, sin escalón en el corte.
        let c = crear(&medida, &f, &eq, &OpcionesCrear::default()).unwrap();
        let recta: Vec<f64> = c.puntos.iter().filter(|p| p[0] >= 6000.0 * 2f64.powf(1.0 / 6.0)).map(|p| p[1]).collect();
        assert!(recta.iter().all(|d| (d - c.nivel_agudos_db).abs() < 1e-9));
        for w in c.puntos.windows(2) {
            assert!((w[1][1] - w[0][1]).abs() < 0.6, "salto en {:?}", w);
        }
        // 0 dB a 1 kHz.
        assert!(Curva::new(&c.puntos).db(1000.0).abs() < 1e-9);
    }

    /// El nivel de la recta: con energía queda entre la media en dB y los
    /// picos; con picos, en la media de los máximos.
    #[test]
    fn nivel_de_los_agudos() {
        let f = rejilla();
        // Plano a 0 dB hasta 5 kHz; por encima, picos y valles de ±6 dB.
        let r = |x: f64| if x < 5000.0 { 0.0 } else { 6.0 * ((x / 5000.0).log2() * 24.0 * std::f64::consts::PI).sin() };
        let medida = Medida { nombre: "m".into(), puntos: f.iter().map(|&x| [x, r(x)]).collect(), visible: true };
        let cero = vec![0.0; f.len()];
        let energia = crear(&medida, &f, &cero, &OpcionesCrear { suavizado: 6, corte_hz: 6000.0, nivel: NivelAgudos::Energia }).unwrap().nivel_agudos_db;
        let picos = crear(&medida, &f, &cero, &OpcionesCrear { suavizado: 6, corte_hz: 6000.0, nivel: NivelAgudos::Picos }).unwrap().nivel_agudos_db;
        assert!(energia > 1.0 && energia < 5.0, "{energia}");
        assert!((picos - 6.0).abs() < 0.3, "{picos}");
    }

    #[test]
    fn suavizado_de_octava() {
        let f = rejilla();
        let escalon: Vec<f64> = f.iter().map(|&x| if x < 1000.0 { 0.0 } else { 6.0 }).collect();
        let s = suavizar(&f, &escalon, 3);
        // Lejos del escalón no cambia; en él queda a medio camino.
        assert_eq!(s[0], 0.0);
        assert_eq!(s[f.len() - 1], 6.0);
        let i = f.partition_point(|&x| x < 1000.0);
        assert!((s[i] - 3.0).abs() < 0.5, "{}", s[i]);
        assert_eq!(suavizar(&f, &escalon, 0), escalon);
    }

    /// Con una medida y un preset reales: `OBJETIVO_MEDIDA=<medida>
    /// OBJETIVO_EQ=<preset APO> [OBJETIVO_SALIDA=<dir>] cargo test --lib
    /// curva_desde_archivos -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn curva_desde_archivos() {
        let leer = |v: &str| std::fs::read_to_string(std::env::var(v).unwrap()).unwrap();
        let medida = leer_medida(&leer("OBJETIVO_MEDIDA"), "medida").unwrap();
        let mut config = super::super::perfiles::importar(&leer("OBJETIVO_EQ"), "eq").unwrap().config;
        config.activado = true;
        let f = rejilla();
        let eq = config.respuesta_db(48_000.0, &f);
        for opciones in [
            OpcionesCrear::default(),
            OpcionesCrear { nivel: NivelAgudos::Picos, ..Default::default() },
            OpcionesCrear { suavizado: 3, corte_hz: 8000.0, ..Default::default() },
        ] {
            let c = crear(&medida, &f, &eq, &opciones).unwrap();
            let o = Objetivo { id: String::new(), nombre: String::new(), equipo: String::new(), fuente: String::new(), integrada: false, puntos: c.puntos.clone() };
            let fila: Vec<String> = [20.0, 50.0, 100.0, 200.0, 500.0, 2000.0, 3000.0, 4000.0, 5000.0, 6000.0, 10000.0]
                .iter()
                .map(|&x| format!("{x}:{:+.1}", o.db(x)))
                .collect();
            println!("{opciones:?} → agudos {:+.2} dB | {}", c.nivel_agudos_db, fila.join(" "));
            if let Ok(ruta) = std::env::var("OBJETIVO_VOLCADO") {
                // Datos reales para la prueba de la interfaz (Playwright).
                let n = 360;
                let fr: Vec<f64> = (0..n).map(|i| 20.0 * (22_000.0f64 / 20.0).powf(i as f64 / (n - 1) as f64)).collect();
                let total = config.respuesta_db(44_100.0, &fr);
                let (m, meq) = medida.curvas(&fr, &total);
                let clave = format!("{}-{}-{:?}", opciones.suavizado, opciones.corte_hz, opciones.nivel);
                let mut v: serde_json::Value = std::fs::read_to_string(&ruta).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(serde_json::json!({}));
                v["frecuencias"] = serde_json::json!(fr);
                v["total_db"] = serde_json::json!(total);
                v["medida_db"] = serde_json::json!(m);
                v["medida_eq_db"] = serde_json::json!(meq);
                v["config"] = serde_json::json!({ "activado": true, "preamp_db": 0.0, "preamp_auto": true, "bandas": config.bandas, "grafica": null, "filtros": "analogicos",
                    "medida": { "nombre": "Sennheiser HD660S 1.txt", "puntos": medida.puntos, "visible": true } });
                v["bandas_db"] = serde_json::json!(config.curvas(44_100.0, &fr).0);
                v["previas"][clave] = serde_json::json!({ "objetivo_db": o.relativa(&fr), "nivel": c.nivel_agudos_db });
                std::fs::write(&ruta, v.to_string()).unwrap();
            }
            if let Ok(dir) = std::env::var("OBJETIVO_SALIDA") {
                let nombre = format!("HD 660S propia 1-{} {} {:?}", opciones.suavizado, opciones.corte_hz, opciones.nivel);
                guardar(Path::new(&dir), &nombre, &c.puntos, "prueba").unwrap();
            }
        }
    }

    /// Curva base + filtros (preset APO / squig.link) → curva nueva, en las
    /// frecuencias de la base: `OBJETIVO_BASE=<curva> OBJETIVO_EQ=<preset>
    /// OBJETIVO_CSV=<salida> [OBJETIVO_ORIGEN=<texto>] cargo test --lib
    /// curva_base_con_filtros -- --ignored --nocapture`. Así se generó
    /// `objetivos/mr-coil-preferences.csv` (Diamond β + sus filtros).
    #[test]
    #[ignore]
    fn curva_base_con_filtros() {
        let leer = |v: &str| std::fs::read_to_string(std::env::var(v).unwrap()).unwrap();
        let base = leer_medida(&leer("OBJETIVO_BASE"), "base").unwrap();
        let mut config = super::super::perfiles::importar(&leer("OBJETIVO_EQ"), "eq").unwrap().config;
        config.activado = true;
        let f: Vec<f64> = base.puntos.iter().map(|p| p[0]).collect();
        let eq = config.respuesta_db(48_000.0, &f);
        // Diferencia con los biquads del Cookbook (los de squig.link / APO).
        let mut cookbook = config.clone();
        cookbook.filtros = super::super::peq::Filtros::Cookbook;
        let eq_cb = cookbook.respuesta_db(48_000.0, &f);
        let dif = f.iter().zip(eq.iter().zip(&eq_cb)).map(|(&x, (a, b))| ((a - b).abs(), x)).fold((0.0f64, 0.0), |m, d| if d.0 > m.0 { d } else { m });
        println!("bandas activas: {}, máx. diferencia analógica vs Cookbook a 48 kHz: {:.3} dB en {:.0} Hz", config.bandas.iter().filter(|b| b.activa).count(), dif.0, dif.1);
        let puntos: Vec<[f64; 2]> = base.puntos.iter().zip(&eq).map(|(p, e)| [p[0], p[1] + e]).collect();
        let o = Objetivo { id: String::new(), nombre: String::new(), equipo: String::new(), fuente: String::new(), integrada: false, puntos: puntos.clone() };
        let r = |x: f64| o.db(x) - o.db(1000.0);
        let fila: Vec<String> = [20.0, 50.0, 100.0, 150.0, 270.0, 500.0, 1300.0, 2000.0, 3000.0, 4000.0, 5000.0, 6700.0, 8000.0, 10000.0, 16000.0]
            .iter()
            .map(|&x| format!("{x}:{:+.1}", r(x)))
            .collect();
        println!("{}", fila.join(" "));
        let origen = std::env::var("OBJETIVO_ORIGEN").unwrap_or_else(|_| "curva base + filtros".into());
        let mut csv = format!("# {origen}\nfrequency,raw\n");
        for p in &puntos {
            csv.push_str(&format!("{:.2},{:.3}\n", p[0], p[1]));
        }
        std::fs::write(std::env::var("OBJETIVO_CSV").unwrap(), csv).unwrap();
    }

    #[test]
    fn rechaza_lo_que_no_es_una_curva() {
        let dir = dir_temporal("rechaza");
        assert!(importar(&dir, "hola", "x.txt").is_err());
        let corta: String = (0..20).map(|i| format!("{} 0\n", 2000 + i * 100)).collect();
        assert!(importar(&dir, &corta, "x.txt").is_err());
        assert!(propias(&dir).is_empty());
    }
}
