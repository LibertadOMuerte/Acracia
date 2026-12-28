//! Calidad real de las pistas de la biblioteca (`audio/autenticidad.rs`).
//!
//! Cada informe se guarda en la tabla `calidad` con la fecha del archivo que
//! tenía la pista al analizarla (`pistas.mtime`): mientras no cambie, no se
//! vuelve a analizar (ni si cambia la versión del análisis). El análisis de varias pistas corre en segundo plano,
//! en unos pocos hilos, y la interfaz pregunta por el progreso.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rusqlite::{params, OptionalExtension};
use serde::Serialize;

use super::{error_sql, Biblioteca};
use crate::audio::autenticidad::{self, Espectro, Informe};

/// Esquema: informe y espectro en JSON (o el error, si no se pudo analizar).
pub(super) const TABLAS: &str = "CREATE TABLE IF NOT EXISTS calidad (
    ruta TEXT PRIMARY KEY,
    mtime INTEGER NOT NULL,
    version INTEGER NOT NULL,
    informe TEXT,
    espectro TEXT,
    error TEXT
);";

/// Formatos que no se analizan al recorrer la biblioteca: con pérdida (ya
/// dicen lo que son) y DSD (no se analiza). Se pueden analizar a mano.
const FORMATOS_SIN_ANALIZAR: &[&str] = &["MP3", "AAC", "OGG", "OGA", "OPUS", "DSF", "DFF", "ISO"];
/// Hilos de análisis: la mitad de los núcleos, sin pasar de aquí (que la
/// reproducción y la interfaz sigan holgadas).
const HILOS_MAX: usize = 4;
const DIVISOR_NUCLEOS: usize = 2;

/// Un informe guardado vale si es de la fecha actual del archivo y de esta versión del análisis.
const AL_DIA: &str = "c.ruta = p.ruta AND c.mtime = p.mtime AND c.version = ?1";

/// Resultado guardado de una pista.
#[derive(Debug, Clone, Serialize)]
pub struct Fila {
    pub id: i64,
    pub informe: Option<Informe>,
    pub error: Option<String>,
}

/// Una pista por analizar: su ruta y la fecha con que se guardará.
struct Encargo {
    ruta: String,
    mtime: i64,
}

impl Biblioteca {
    /// Informes guardados de estas pistas (todas las que tengan uno, si `ids` está vacío).
    pub fn informes_calidad(&self, ids: &[i64]) -> Result<Vec<Fila>, String> {
        let sql = format!("SELECT p.id, c.informe, c.error FROM pistas p JOIN calidad c ON {AL_DIA} WHERE p.duplicado_de IS NULL");
        let mut st = self.db.prepare(&sql).map_err(error_sql)?;
        let elegidas: std::collections::HashSet<i64> = ids.iter().copied().collect();
        let filas = st
            .query_map([autenticidad::VERSION], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)))
            .map_err(error_sql)?
            .filter_map(Result::ok)
            .filter(|(id, _, _)| elegidas.is_empty() || elegidas.contains(id))
            .map(|(id, informe, error)| Fila { id, informe: informe.and_then(|t| serde_json::from_str(&t).ok()), error })
            .collect();
        Ok(filas)
    }

    /// Espectro guardado de una pista, para la gráfica.
    pub fn espectro_calidad(&self, id: i64) -> Result<Option<Espectro>, String> {
        let texto: Option<String> = self
            .db
            .query_row(&format!("SELECT c.espectro FROM pistas p JOIN calidad c ON {AL_DIA} WHERE p.id = ?2"), params![autenticidad::VERSION, id], |r| r.get(0))
            .optional()
            .map_err(error_sql)?
            .flatten();
        Ok(texto.and_then(|t| serde_json::from_str(&t).ok()))
    }

    /// Pistas que hay que analizar: las pedidas (o toda la biblioteca sin
    /// pérdida ni DSD) que no tienen informe al día, o todas con `rehacer`.
    fn encargos_calidad(&self, ids: &[i64], rehacer: bool) -> Result<Vec<Encargo>, String> {
        let sql = format!("SELECT p.id, p.ruta, p.mtime, p.formato, c.ruta IS NOT NULL FROM pistas p LEFT JOIN calidad c ON {AL_DIA}
                   WHERE p.duplicado_de IS NULL");
        let mut st = self.db.prepare(&sql).map_err(error_sql)?;
        let elegidas: std::collections::HashSet<i64> = ids.iter().copied().collect();
        let encargos = st
            .query_map([autenticidad::VERSION], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, bool>(4)?))
            })
            .map_err(error_sql)?
            .filter_map(Result::ok)
            .filter(|(id, _, _, formato, _)| {
                if elegidas.is_empty() {
                    !FORMATOS_SIN_ANALIZAR.contains(&formato.as_str())
                } else {
                    elegidas.contains(id)
                }
            })
            .filter(|(_, _, _, _, al_dia)| rehacer || !al_dia)
            .map(|(_, ruta, mtime, _, _)| Encargo { ruta, mtime })
            .collect();
        Ok(encargos)
    }

    fn guardar_calidad(&self, e: &Encargo, resultado: &Result<(Informe, Espectro), String>) -> Result<(), String> {
        let (informe, espectro, error) = match resultado {
            Ok((i, s)) => (Some(json(i)), Some(json(s)), None),
            Err(e) => (None, None, Some(e.clone())),
        };
        self.db
            .execute(
                "INSERT INTO calidad (ruta, mtime, version, informe, espectro, error) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(ruta) DO UPDATE SET mtime = ?2, version = ?3, informe = ?4, espectro = ?5, error = ?6",
                params![e.ruta, e.mtime, autenticidad::VERSION, informe, espectro, error],
            )
            .map(|_| ())
            .map_err(error_sql)
    }
}

/// La pista ya no está en la biblioteca: su informe tampoco.
pub(super) fn olvidar(tx: &rusqlite::Transaction<'_>, ruta: &str) -> rusqlite::Result<()> {
    tx.prepare_cached("DELETE FROM calidad WHERE ruta = ?1")?.execute([ruta]).map(|_| ())
}

fn json<T: Serialize>(valor: &T) -> String {
    serde_json::to_string(valor).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Análisis en segundo plano
// ---------------------------------------------------------------------------

/// Progreso del análisis, para la interfaz.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Estado {
    pub hechas: usize,
    pub total: usize,
    pub activo: bool,
}

/// El análisis en curso. Uno nuevo releva al anterior (`generacion`).
#[derive(Default)]
pub struct Trabajo {
    hechas: AtomicUsize,
    total: AtomicUsize,
    /// Hilos que siguen trabajando.
    vivos: AtomicUsize,
    generacion: AtomicU64,
    parar: AtomicBool,
}

impl Trabajo {
    pub fn estado(&self) -> Estado {
        Estado {
            hechas: self.hechas.load(Ordering::Relaxed),
            total: self.total.load(Ordering::Relaxed),
            activo: self.vivos.load(Ordering::Relaxed) > 0,
        }
    }

    pub fn parar(&self) {
        self.parar.store(true, Ordering::Relaxed);
    }

    /// Analiza estas pistas (toda la biblioteca si `ids` está vacío) en
    /// segundo plano. Las que ya tienen informe al día no cuentan.
    pub fn empezar(self: &Arc<Self>, biblioteca: &Arc<Mutex<Biblioteca>>, ids: &[i64], rehacer: bool) -> Result<Estado, String> {
        let encargos = Arc::new(crate::bloquear(biblioteca).encargos_calidad(ids, rehacer)?);
        let generacion = self.generacion.fetch_add(1, Ordering::SeqCst) + 1;
        self.parar.store(false, Ordering::Relaxed);
        self.hechas.store(0, Ordering::Relaxed);
        self.total.store(encargos.len(), Ordering::Relaxed);
        let nucleos = std::thread::available_parallelism().map_or(1, |n| n.get());
        let hilos = (nucleos / DIVISOR_NUCLEOS).clamp(1, HILOS_MAX).min(encargos.len());
        let siguiente = Arc::new(AtomicUsize::new(0));
        for _ in 0..hilos {
            let (yo, biblioteca, encargos, siguiente) = (self.clone(), biblioteca.clone(), encargos.clone(), siguiente.clone());
            yo.vivos.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                yo.trabajar(generacion, &biblioteca, &encargos, &siguiente);
                yo.vivos.fetch_sub(1, Ordering::SeqCst);
            });
        }
        Ok(self.estado())
    }

    fn sigue(&self, generacion: u64) -> bool {
        !self.parar.load(Ordering::Relaxed) && self.generacion.load(Ordering::SeqCst) == generacion
    }

    fn trabajar(&self, generacion: u64, biblioteca: &Mutex<Biblioteca>, encargos: &[Encargo], siguiente: &AtomicUsize) {
        while self.sigue(generacion) {
            let Some(e) = encargos.get(siguiente.fetch_add(1, Ordering::Relaxed)) else { break };
            let resultado = autenticidad::analizar(std::path::Path::new(&e.ruta));
            if !self.sigue(generacion) {
                break;
            }
            // La biblioteca se toma solo para guardar: el análisis va fuera.
            if let Err(error) = crate::bloquear(biblioteca).guardar_calidad(e, &resultado) {
                eprintln!("No se pudo guardar la calidad de {}: {error}", e.ruta);
            }
            self.hechas.fetch_add(1, Ordering::Relaxed);
        }
    }
}
