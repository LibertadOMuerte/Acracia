//! Archivos movidos o renombrados: las listas, el historial y el informe de
//! calidad guardan la ruta, así que hay que pasarlos a la nueva.
//!
//! De cada pista que desaparece se apuntan sus señas en `desaparecidas`, y se
//! busca entre las que hay la que suena igual (mismo formato y misma duración
//! al milisegundo) y además:
//! - se titula igual (y es del mismo artista, si ya estaba en la biblioteca:
//!   entonces es otra copia de la misma canción), o
//! - acaba de aparecer con la misma fecha y artista, y no hay otra candidata:
//!   sin etiquetas, el título es el nombre del archivo y cambia con él.
//!
//! Si no aparece, las señas se guardan mientras alguna lista o el historial
//! la nombren, por si llega después (se está copiando, no se dejaba leer).

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{params, Row, Transaction};

use super::etiquetas::llano;
use super::PENDIENTE;
use crate::tiempo::MS_POR_SEGUNDO;

pub(super) const TABLAS: &str = "
    CREATE TABLE IF NOT EXISTS desaparecidas (
        ruta TEXT PRIMARY KEY,
        titulo TEXT NOT NULL,
        artista TEXT NOT NULL,
        album TEXT NOT NULL,
        numero INTEGER,
        disco INTEGER,
        duracion REAL NOT NULL,
        frecuencia INTEGER,
        bits INTEGER,
        canales INTEGER,
        formato TEXT NOT NULL,
        mtime INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS lista_pistas_ruta ON lista_pistas(ruta);
    CREATE INDEX IF NOT EXISTS historial_ruta ON historial(ruta);";

const COLUMNAS: &str = "ruta, titulo, artista, album, numero, disco, duracion, frecuencia, bits, canales, formato, mtime";

/// Lo que no cambia al mover, renombrar o corregir las etiquetas.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Audio {
    milisegundos: i64,
    frecuencia: Option<u32>,
    bits: Option<u8>,
    canales: Option<u8>,
    formato: String,
}

struct Senas {
    ruta: String,
    titulo: String,
    artista: String,
    album: String,
    numero: Option<u32>,
    disco: Option<u32>,
    mtime: i64,
    audio: Audio,
}

impl Senas {
    fn desde_fila(r: &Row<'_>) -> rusqlite::Result<Self> {
        let texto = |i| r.get::<_, String>(i).map(|s| llano(&s));
        Ok(Self {
            ruta: r.get(0)?,
            titulo: texto(1)?,
            artista: texto(2)?,
            album: texto(3)?,
            numero: r.get(4)?,
            disco: r.get(5)?,
            mtime: r.get(11)?,
            audio: Audio {
                milisegundos: (r.get::<_, f64>(6)? * MS_POR_SEGUNDO).round() as i64,
                frecuencia: r.get(7)?,
                bits: r.get(8)?,
                canales: r.get(9)?,
                formato: r.get(10)?,
            },
        })
    }

    fn misma_fecha(&self, otra: &Self) -> bool {
        self.mtime != PENDIENTE && self.mtime == otra.mtime
    }

    /// Cuánto se parecen dos con el mismo título (mayor, más).
    fn parecido(&self, otra: &Self) -> impl Ord {
        let nombre = |s: &Self| Path::new(&s.ruta).file_name().map(std::ffi::OsStr::to_os_string);
        (
            self.artista == otra.artista,
            self.album == otra.album,
            (self.disco, self.numero) == (otra.disco, otra.numero),
            self.misma_fecha(otra),
            nombre(self) == nombre(otra),
        )
    }
}

/// La pista de `candidatas` (con el mismo audio) que es `ida` en otro sitio.
/// El segundo valor dice si se titula igual; si no, solo vale si nadie más la reclama.
fn buscar<'a>(ida: &Senas, candidatas: &'a [Senas], nuevas: &HashSet<String>) -> Option<(&'a Senas, bool)> {
    let nueva = |c: &Senas| nuevas.contains(&c.ruta);
    let igual = candidatas
        .iter()
        .filter(|c| c.titulo == ida.titulo && (nueva(c) || c.artista == ida.artista))
        .max_by_key(|c| (ida.parecido(c), nueva(c), Reverse(&c.ruta)));
    if let Some(c) = igual {
        return Some((c, true));
    }
    let mut renombradas = candidatas.iter().filter(|c| nueva(c) && c.misma_fecha(ida) && c.artista == ida.artista);
    let unica = renombradas.next()?;
    renombradas.next().is_none().then_some((unica, false))
}

/// Apunta las señas de `ruta` antes de borrarla de la biblioteca.
pub(super) fn apuntar(tx: &Transaction<'_>, ruta: &str) -> rusqlite::Result<()> {
    tx.prepare_cached(&format!("INSERT OR REPLACE INTO desaparecidas ({COLUMNAS}) SELECT {COLUMNAS} FROM pistas WHERE ruta = ?1"))?
        .execute([ruta])
        .map(|_| ())
}

/// Con las altas y bajas ya escritas: lleva las listas, el historial y la
/// calidad de las desaparecidas a donde están ahora. Devuelve cuántas de las
/// `nuevas` son en realidad una de las `idas` en este escaneo.
pub(super) fn seguir(tx: &Transaction<'_>, idas: &HashSet<String>, nuevas: &HashSet<String>) -> rusqlite::Result<usize> {
    // Las que han vuelto a su sitio no hay que buscarlas.
    tx.execute("DELETE FROM desaparecidas WHERE ruta IN (SELECT ruta FROM pistas)", [])?;
    let buscadas = leer(tx, "desaparecidas", |s| s.audio.milisegundos > 0)?;
    if buscadas.is_empty() {
        return Ok(0);
    }
    let audios: HashSet<&Audio> = buscadas.iter().map(|s| &s.audio).collect();
    let mut presentes: HashMap<Audio, Vec<Senas>> = HashMap::new();
    for s in leer(tx, "pistas", |s| audios.contains(&s.audio))? {
        presentes.entry(s.audio.clone()).or_default().push(s);
    }
    let halladas: Vec<(&Senas, &Senas, bool)> = buscadas
        .iter()
        .filter_map(|ida| buscar(ida, presentes.get(&ida.audio)?, nuevas).map(|(c, titulo)| (ida, c, titulo)))
        .collect();
    let mut reclamos: HashMap<&str, usize> = HashMap::new();
    for (_, c, _) in &halladas {
        *reclamos.entry(&c.ruta).or_default() += 1;
    }
    let mut movidas = HashSet::new();
    for (ida, ahora, mismo_titulo) in halladas {
        if !mismo_titulo && reclamos[ahora.ruta.as_str()] > 1 {
            continue;
        }
        for sql in [
            "UPDATE lista_pistas SET ruta = ?2 WHERE ruta = ?1",
            "UPDATE historial SET ruta = ?2 WHERE ruta = ?1",
            // Si la nueva ya tiene su informe, se queda el suyo.
            "UPDATE OR IGNORE calidad SET ruta = ?2 WHERE ruta = ?1",
        ] {
            tx.prepare_cached(sql)?.execute(params![ida.ruta, ahora.ruta])?;
        }
        tx.prepare_cached("DELETE FROM desaparecidas WHERE ruta = ?1")?.execute([&ida.ruta])?;
        if idas.contains(&ida.ruta) && nuevas.contains(&ahora.ruta) {
            movidas.insert(&ahora.ruta);
        }
    }
    Ok(movidas.len())
}

/// Olvida las que ya no nombra ninguna lista ni el historial.
pub(super) fn podar(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM desaparecidas WHERE ruta NOT IN (SELECT ruta FROM lista_pistas) AND ruta NOT IN (SELECT ruta FROM historial)",
        [],
    )
    .map(|_| ())
}

fn leer(tx: &Transaction<'_>, tabla: &str, vale: impl Fn(&Senas) -> bool) -> rusqlite::Result<Vec<Senas>> {
    let mut st = tx.prepare(&format!("SELECT {COLUMNAS} FROM {tabla}"))?;
    let filas = st.query_map([], Senas::desde_fila)?;
    filas.filter(|s| s.as_ref().map_or(true, &vale)).collect()
}

#[cfg(test)]
mod pruebas;
