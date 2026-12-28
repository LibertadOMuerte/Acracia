//! Biblioteca: escaneo de carpetas, etiquetas con lofty y SQLite. La portada
//! de cada pista está en `biblioteca/portada.rs`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::{Accessor, ItemKey};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

#[cfg(test)]
mod regresion;

pub mod albumes;
pub mod bajas;
pub mod calidad;
pub mod carpeta;
pub mod duplicados;
pub mod etiquetas;
pub mod ficha;
pub mod historial;
pub mod limpiar;
pub mod listas;
pub mod metadatos;
pub mod miniaturas;
mod movidas;
pub mod portada;
pub mod vigia;

pub const EXTENSIONES: &[&str] = &["flac", "wav", "wave", "rf64", "bwf", "aif", "aiff", "aifc", "mp3", "m4a", "mp4", "aac", "alac", "ogg", "oga", "opus", "ape", "wv", "caf", "mka", "dsf", "dff", "iso"];

/// Fecha que se guarda de un archivo que habrá que releer aunque no cambie.
const PENDIENTE: i64 = -1;
/// Las fechas se comparan en segundos: un archivo tocado hace menos de esto
/// puede volver a cambiar sin que se note, así que queda `PENDIENTE`.
const FECHA_RECIENTE_S: i64 = 2;

#[derive(Debug, Clone, Serialize)]
pub struct Pista {
    pub id: i64,
    pub ruta: String,
    pub titulo: String,
    pub artista: String,
    pub album: String,
    pub artista_album: String,
    pub numero: Option<u32>,
    pub disco: Option<u32>,
    pub duracion: f64,
    pub frecuencia: Option<u32>,
    pub bits: Option<u8>,
    pub canales: Option<u8>,
    pub formato: String,
    /// Géneros de las etiquetas, separados por «; » (vacío si no hay).
    pub genero: String,
}

fn error_sql(e: rusqlite::Error) -> String {
    e.to_string()
}

impl Pista {
    /// Las listas y el historial conservan el orden de las entradas, incluso con repeticiones.
    fn desde_entrada(r: &rusqlite::Row<'_>, base: usize, raices: &limpiar::Raices) -> rusqlite::Result<Self> {
        let mut pista = Self::desde_fila(r, base)?;
        limpiar::limpiar_pista(&mut pista, raices);
        Ok(pista)
    }

    // Los JOIN añaden sus columnas antes de esta proyección común.
    const COLUMNAS: &'static str = "p.id, p.ruta, p.titulo, p.artista, p.album, p.artista_album,
        p.numero, p.disco, p.duracion, p.frecuencia, p.bits, p.canales, p.formato, p.genero";

    fn desde_fila(r: &rusqlite::Row<'_>, base: usize) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(base)?,
            ruta: r.get(base + 1)?,
            titulo: r.get(base + 2)?,
            artista: r.get(base + 3)?,
            album: r.get(base + 4)?,
            artista_album: r.get(base + 5)?,
            numero: r.get(base + 6)?,
            disco: r.get(base + 7)?,
            duracion: r.get(base + 8)?,
            frecuencia: r.get(base + 9)?,
            bits: r.get(base + 10)?,
            canales: r.get(base + 11)?,
            formato: r.get(base + 12)?,
            genero: r.get(base + 13)?,
        })
    }
}

#[derive(Debug, Default, Serialize)]
pub struct ResumenEscaneo {
    pub nuevas: usize,
    pub actualizadas: usize,
    pub eliminadas: usize,
    /// Movidas o renombradas (no cuentan como nuevas ni eliminadas).
    pub movidas: usize,
    /// Pistas ocultas por estar repetidas (ver `duplicados`).
    pub duplicadas: usize,
    pub errores: Vec<String>,
}

impl ResumenEscaneo {
    pub fn hay_cambios(&self) -> bool {
        self.nuevas + self.actualizadas + self.eliminadas + self.movidas > 0
    }
}

pub struct Biblioteca {
    db: Connection,
}

fn mtime(p: &Path) -> i64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// La fecha de `p`, o `PENDIENTE` si es de ahora mismo (se está copiando).
fn mtime_asentado(p: &Path) -> i64 {
    let m = mtime(p);
    let ahora = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    if (0..FECHA_RECIENTE_S).contains(&(ahora - m)) { PENDIENTE } else { m }
}

/// Para comparar rutas: en Windows da igual la caja y la barra.
fn clave_ruta(s: &str) -> String {
    let s = s.trim_end_matches(['/', '\\']);
    if cfg!(windows) {
        s.replace('/', "\\").to_lowercase()
    } else {
        s.to_string()
    }
}

/// ¿`hija` es `madre` o está dentro de ella?
fn dentro_de(hija: &str, madre: &str) -> bool {
    Path::new(&clave_ruta(hija)).starts_with(Path::new(&clave_ruta(madre)))
}

/// ¿`ruta` es una de `raices` (claves de `clave_ruta`) o está dentro de alguna?
fn en_alguna(ruta: &Path, raices: &HashSet<String>) -> bool {
    Path::new(&clave_ruta(&ruta.to_string_lossy())).ancestors().any(|a| raices.contains(a.to_string_lossy().as_ref()))
}

fn es_audio(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| EXTENSIONES.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

impl Biblioteca {
    pub fn abrir(ruta: &Path) -> Result<Self, String> {
        if let Some(d) = ruta.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let db = Connection::open(ruta).map_err(|e| e.to_string())?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS pistas (
                id INTEGER PRIMARY KEY,
                ruta TEXT NOT NULL UNIQUE,
                titulo TEXT NOT NULL,
                artista TEXT NOT NULL,
                album TEXT NOT NULL,
                artista_album TEXT NOT NULL,
                numero INTEGER,
                disco INTEGER,
                duracion REAL NOT NULL,
                frecuencia INTEGER,
                bits INTEGER,
                canales INTEGER,
                formato TEXT NOT NULL,
                mtime INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS carpetas (ruta TEXT PRIMARY KEY);
             CREATE TABLE IF NOT EXISTS ajustes (clave TEXT PRIMARY KEY, valor TEXT NOT NULL);",
        )
        .map_err(|e| e.to_string())?;
        db.execute_batch(listas::TABLAS).map_err(|e| e.to_string())?;
        db.execute_batch(historial::TABLAS).map_err(|e| e.to_string())?;
        db.execute_batch(calidad::TABLAS).map_err(|e| e.to_string())?;
        db.execute_batch(movidas::TABLAS).map_err(|e| e.to_string())?;
        db.execute_batch(bajas::TABLAS).map_err(|e| e.to_string())?;
        // duplicado_de: id de la copia que se queda (NULL = se ve). Bibliotecas de antes: se añade y se marca ya.
        let mut b = Biblioteca { db };
        if !b.tiene_columna("duplicado_de")? {
            b.db.execute_batch("ALTER TABLE pistas ADD COLUMN duplicado_de INTEGER").map_err(|e| e.to_string())?;
            b.marcar_duplicados().map_err(|e| e.to_string())?;
        }
        // genero: bibliotecas de antes la añaden y releen todo una vez en el próximo escaneo.
        if !b.tiene_columna("genero")? {
            b.db.execute_batch("ALTER TABLE pistas ADD COLUMN genero TEXT NOT NULL DEFAULT ''; UPDATE pistas SET mtime = 0;")
                .map_err(|e| e.to_string())?;
        }
        Ok(b)
    }

    // Un error de lectura del esquema debe interrumpir la apertura antes de intentar alterarlo.
    fn tiene_columna(&self, nombre: &str) -> Result<bool, String> {
        self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('pistas') WHERE name = ?1)",
            [nombre],
            |fila| fila.get(0),
        ).map_err(error_sql)
    }

    pub fn ajuste(&self, clave: &str) -> Option<String> {
        self.db
            .query_row("SELECT valor FROM ajustes WHERE clave = ?1", [clave], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn poner_ajuste(&self, clave: &str, valor: &str) -> Result<(), String> {
        self.db
            .execute("INSERT OR REPLACE INTO ajustes (clave, valor) VALUES (?1, ?2)", [clave, valor])
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Con una salida ASIO (`asio:<driver>`): la salida de Windows que lleva
    /// el volumen de ese DAC, según la eligió el usuario (vacío = automático,
    /// `"ninguno"` = ninguna). `None` con otras salidas o sin elección.
    pub fn enlace_asio(&self, dispositivo: &str) -> Option<String> {
        let driver = dispositivo.strip_prefix("asio:")?;
        self.ajuste(&format!("volumen_asio:{driver}"))
    }

    /// Todos los enlaces guardados: driver ASIO → salida de Windows.
    pub fn enlaces_asio(&self) -> std::collections::HashMap<String, String> {
        let mut st = match self.db.prepare("SELECT clave, valor FROM ajustes WHERE clave LIKE 'volumen_asio:%'") {
            Ok(s) => s,
            Err(_) => return Default::default(),
        };
        st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map(|it| it.flatten().filter_map(|(k, v)| Some((k.strip_prefix("volumen_asio:")?.to_string(), v))).collect())
            .unwrap_or_default()
    }

    pub fn poner_enlace_asio(&self, driver: &str, id: &str) -> Result<(), String> {
        self.poner_ajuste(&format!("volumen_asio:{driver}"), id)
    }

    pub fn carpetas(&self) -> Result<Vec<String>, String> {
        let mut st = self.db.prepare("SELECT ruta FROM carpetas ORDER BY ruta").map_err(|e| e.to_string())?;
        let filas = st.query_map([], |r| r.get(0)).map_err(|e| e.to_string())?;
        filas.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
    }

    pub fn agregar_carpeta(&self, ruta: &str) -> Result<(), String> {
        if !Path::new(ruta).is_dir() {
            return Err(format!("{ruta} no es una carpeta"));
        }
        // Carpetas solapadas: si ya está (o está dentro de otra) no se añade; si contiene
        // a otras, las sustituye. Así ningún archivo se lee dos veces.
        let previas = self.carpetas()?;
        if previas.iter().any(|m| dentro_de(ruta, m)) {
            return Err("Esa carpeta ya está en la biblioteca.".into());
        }
        let tx = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
        for h in previas.iter().filter(|h| dentro_de(h, ruta)) {
            tx.execute("DELETE FROM carpetas WHERE ruta = ?1", [h]).map_err(|e| e.to_string())?;
        }
        tx.execute("INSERT INTO carpetas (ruta) VALUES (?1)", [ruta]).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    /// Las ediciones sucesivas pueden compartir el mismo segundo de modificación.
    /// Si la lectura falla, el siguiente escaneo volverá a intentarla.
    fn invalidar_etiquetas(&mut self, rutas: &[String]) -> rusqlite::Result<Vec<String>> {
        let tx = self.db.transaction()?;
        let mut indexadas = Vec::with_capacity(rutas.len());
        {
            let mut st = tx.prepare("UPDATE pistas SET mtime = ?1 WHERE ruta = ?2")?;
            for ruta in rutas {
                if st.execute(params![PENDIENTE, ruta])? > 0 {
                    indexadas.push(ruta.clone());
                }
            }
        }
        tx.commit()?;
        Ok(indexadas)
    }

    pub fn quitar_carpeta(&self, ruta: &str) -> Result<(), String> {
        self.db.execute("DELETE FROM carpetas WHERE ruta = ?1", [ruta]).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Escanea todas las carpetas; solo relee los archivos que cambiaron.
    /// Escanea las carpetas con la biblioteca en las manos todo el rato. Para
    /// la interfaz, mejor `escanear_sin_bloquear`.
    pub fn escanear(&mut self) -> ResumenEscaneo {
        match self.preparar_escaneo() {
            Ok(plan) => self.aplicar_escaneo(leer_cambios(plan)),
            Err(e) => ResumenEscaneo { errores: vec![e], ..Default::default() },
        }
    }

    /// Una consulta fallida nunca equivale a una colección vacía autorizada para borrar.
    pub fn preparar_escaneo(&self) -> Result<PlanEscaneo, String> {
        let carpetas = self.carpetas()?;
        let mut st = self.db.prepare("SELECT ruta, mtime FROM pistas").map_err(|e| e.to_string())?;
        let filas = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?;
        let conocidos = filas.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())?;
        let quitadas = bajas::claves(&self.db).map_err(error_sql)?;
        Ok(PlanEscaneo { raices: carpetas.clone(), carpetas, conocidos, quitadas })
    }

    /// Como `preparar_escaneo`, pero solo de `rutas` (archivos o carpetas, que
    /// pueden haber desaparecido) que estén dentro de la biblioteca.
    fn preparar_parcial(&self, rutas: &[PathBuf]) -> Result<PlanEscaneo, String> {
        let mut plan = self.preparar_escaneo()?;
        let claves: HashSet<String> = rutas.iter().map(|r| clave_ruta(&r.to_string_lossy())).collect();
        let mut vistas = HashSet::new();
        plan.raices = rutas
            .iter()
            // Lo que ya está dentro de otra raíz se recorre con ella.
            .filter(|r| !r.parent().is_some_and(|madre| en_alguna(madre, &claves)))
            .map(|r| r.to_string_lossy().into_owned())
            .filter(|r| plan.carpetas.iter().any(|c| dentro_de(r, c)) && vistas.insert(clave_ruta(r)))
            .collect();
        plan.conocidos.retain(|r, _| en_alguna(&crate::audio::sacd::archivo_real(Path::new(r)), &claves));
        Ok(plan)
    }

    /// 3.ª parte (rápida): escribe en la base lo leído, borra lo que ya no
    /// está y marca los duplicados. Las pistas de una carpeta que no se pudo
    /// abrir (disco desconectado, unidad de red caída) NO se borran.
    pub fn aplicar_escaneo(&mut self, l: Lecturas) -> ResumenEscaneo {
        let mut resumen = ResumenEscaneo { errores: l.errores, ..Default::default() };
        match self.carpetas() {
            Ok(actuales) if actuales == l.carpetas => {}
            Ok(_) => {
                resumen.errores.push("Cambiaron las carpetas durante el escaneo. Vuelve a escanear.".into());
                return resumen;
            }
            Err(e) => {
                resumen.errores.push(e);
                return resumen;
            }
        }
        let tx = match self.db.transaction() {
            Ok(t) => t,
            Err(e) => {
                resumen.errores.push(e.to_string());
                return resumen;
            }
        };
        // Lo que se quitó mientras se leían los archivos tampoco vuelve.
        let quitadas = match bajas::claves(&tx) {
            Ok(q) => q,
            Err(e) => {
                resumen.errores.push(e.to_string());
                return resumen;
            }
        };
        let (mut nuevas, mut idas) = (HashSet::new(), HashSet::new());
        for (ruta, m, previo, leida) in l.leidas {
            if quitadas.contains(&clave_ruta(&ruta)) {
                continue;
            }
            match leida {
                Ok(pista) => {
                    let r = tx.prepare_cached(
                        "INSERT INTO pistas (ruta, titulo, artista, album, artista_album, numero, disco, duracion,
                                             frecuencia, bits, canales, formato, mtime, genero)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                         ON CONFLICT(ruta) DO UPDATE SET titulo=excluded.titulo, artista=excluded.artista,
                            album=excluded.album, artista_album=excluded.artista_album, numero=excluded.numero,
                            disco=excluded.disco, duracion=excluded.duracion, frecuencia=excluded.frecuencia,
                            bits=excluded.bits, canales=excluded.canales, formato=excluded.formato, mtime=excluded.mtime,
                            genero=excluded.genero",
                    ).and_then(|mut st| st.execute(params![
                            ruta, pista.titulo, pista.artista, pista.album, pista.artista_album, pista.numero,
                            pista.disco, pista.duracion, pista.frecuencia, pista.bits, pista.canales,
                            pista.formato, m, pista.genero
                    ]));
                    match r {
                        Ok(_) if previo => resumen.actualizadas += 1,
                        Ok(_) => {
                            resumen.nuevas += 1;
                            nuevas.insert(ruta);
                        }
                        Err(e) => resumen.errores.push(format!("{ruta}: {e}")),
                    }
                }
                Err(e) => resumen.errores.push(format!("{ruta}: {e}")),
            }
        }
        for ruta in l.conocidos.keys() {
            if l.vistos.contains(ruta) {
                continue;
            }
            if !l.ausentes.is_empty() {
                let real = crate::audio::sacd::archivo_real(Path::new(ruta));
                if l.ausentes.iter().any(|c| dentro_de(&real.to_string_lossy(), c)) {
                    continue;
                }
            }
            if let Err(e) = movidas::apuntar(&tx, ruta) {
                resumen.errores.push(format!("{ruta}: {e}"));
            }
            match tx.prepare_cached("DELETE FROM pistas WHERE ruta = ?1").and_then(|mut st| st.execute([ruta])) {
                Ok(n) => resumen.eliminadas += n,
                Err(e) => resumen.errores.push(format!("{ruta}: {e}")),
            }
            idas.insert(ruta.clone());
        }
        if !(nuevas.is_empty() && idas.is_empty()) {
            match movidas::seguir(&tx, &idas, &nuevas) {
                Ok(n) => {
                    resumen.movidas = n;
                    resumen.nuevas -= n;
                    resumen.eliminadas -= n;
                }
                Err(e) => resumen.errores.push(format!("No se pudieron seguir las pistas movidas: {e}")),
            }
            // Después de seguirlas: su informe se fue con ellas.
            for ruta in &idas {
                if let Err(e) = calidad::olvidar(&tx, ruta) {
                    resumen.errores.push(format!("{ruta}: {e}"));
                }
            }
            if let Err(e) = movidas::podar(&tx) {
                resumen.errores.push(e.to_string());
            }
        }
        if let Err(e) = tx.commit() {
            resumen.errores.push(e.to_string());
            return ResumenEscaneo { errores: resumen.errores, ..Default::default() };
        }
        match self.marcar_duplicados() {
            Ok(n) => resumen.duplicadas = n,
            Err(e) => resumen.errores.push(format!("No se pudieron actualizar los duplicados: {e}")),
        }
        resumen
    }

    pub fn marcar_duplicados(&mut self) -> rusqlite::Result<usize> {
        let candidatas: Vec<(duplicados::Candidata, String)> = {
            let mut st = self.db.prepare(
                "SELECT id, titulo, artista, album, artista_album, numero, disco, duracion, frecuencia, bits, formato, ruta FROM pistas",
            )?;
            let filas = st.query_map([], |r| {
                Ok((
                    duplicados::Candidata {
                        id: r.get(0)?,
                        titulo: r.get(1)?,
                        artista: r.get(2)?,
                        album: r.get(3)?,
                        artista_album: r.get(4)?,
                        numero: r.get(5)?,
                        disco: r.get(6)?,
                        duracion: r.get(7)?,
                        frecuencia: r.get(8)?,
                        bits: r.get(9)?,
                        formato: r.get(10)?,
                        tamano: None,
                    },
                    r.get::<_, String>(11)?,
                ))
            })?;
            filas.collect::<rusqlite::Result<_>>()?
        };
        let candidatas: Vec<duplicados::Candidata> = candidatas
            .into_iter()
            .map(|(mut c, ruta)| {
                if duplicados::sin_etiquetas(&c.artista) {
                    c.tamano = std::fs::metadata(&ruta).ok().map(|m| m.len());
                }
                c
            })
            .collect();
        let fuera = duplicados::buscar(&candidatas);
        let tx = self.db.transaction()?;
        tx.execute("UPDATE pistas SET duplicado_de = NULL WHERE duplicado_de IS NOT NULL", [])?;
        {
            let mut marcar = tx.prepare("UPDATE pistas SET duplicado_de = ?1 WHERE id = ?2")?;
            for (oculta, queda) in &fuera {
                marcar.execute(params![queda, oculta])?;
            }
        }
        tx.commit()?;
        Ok(fuera.len())
    }

    /// Atajo para los ejemplos de consola. La interfaz propaga los errores de lectura.
    pub fn pistas(&self) -> Vec<Pista> {
        self.leer_pistas().unwrap_or_else(|e| {
            eprintln!("No se pudo leer la biblioteca: {e}");
            Vec::new()
        })
    }

    pub fn leer_pistas(&self) -> Result<Vec<Pista>, String> {
        Ok(self.leer_catalogo()?.para_mostrar())
    }

    pub(crate) fn leer_catalogo(&self) -> Result<Catalogo, String> {
        let mut st = self.db.prepare(&format!(
            "SELECT {} FROM pistas p WHERE duplicado_de IS NULL
             ORDER BY artista_album COLLATE NOCASE, album COLLATE NOCASE, disco, numero, titulo COLLATE NOCASE",
            Pista::COLUMNAS
        )).map_err(|e| e.to_string())?;
        let filas = st.query_map([], |r| Pista::desde_fila(r, 0)).map_err(|e| e.to_string())?;
        let pistas = filas.collect::<rusqlite::Result<Vec<_>>>().map_err(error_sql)?;
        Ok(Catalogo { pistas, carpetas: self.carpetas()? })
    }

    /// La pista de `ruta`, con los nombres limpios que enseña la interfaz
    /// (controles multimedia de Windows). `None` si no está o está repetida.
    pub fn pista_de_ruta(&self, ruta: &str) -> Option<Pista> {
        let mut pista = self.db.query_row(
            &format!("SELECT {} FROM pistas p WHERE ruta = ?1", Pista::COLUMNAS),
            [ruta],
            |r| Pista::desde_fila(r, 0),
        ).ok()?;
        limpiar::pista(&mut pista, &self.carpetas().unwrap_or_default());
        Some(pista)
    }

    /// Resuelve toda la cola antes de enviarla. Descartar una fila desplazaría el índice elegido.
    pub fn rutas_de(&self, ids: &[i64]) -> Result<Vec<PathBuf>, String> {
        // Una sola instantánea de lectura evita abrir una transacción por canción.
        let tx = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
        let mut st = tx.prepare_cached("SELECT ruta FROM pistas WHERE id = ?1").map_err(|e| e.to_string())?;
        let mut rutas = Vec::with_capacity(ids.len());
        for id in ids {
            let ruta = st.query_row([id], |r| r.get::<_, String>(0))
                .optional()
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("La pista {id} ya no está en la biblioteca. Actualiza la lista."))?;
            rutas.push(PathBuf::from(ruta));
        }
        drop(st);
        tx.commit().map_err(|e| e.to_string())?;
        Ok(rutas)
    }

    pub fn ruta_de(&self, id: i64) -> Option<PathBuf> {
        self.db
            .query_row("SELECT ruta FROM pistas WHERE id = ?1", [id], |r| r.get::<_, String>(0))
            .optional()
            .ok()
            .flatten()
            .map(PathBuf::from)
    }
}

/// Instantánea de una lectura. Limpiar y ordenar los nombres no requiere
/// retener la conexión que usan también la cola y las portadas.
pub(crate) struct Catalogo {
    pistas: Vec<Pista>,
    carpetas: Vec<String>,
}

impl Catalogo {
    pub(crate) fn para_mostrar(mut self) -> Vec<Pista> {
        limpiar::todas(&mut self.pistas, &self.carpetas);
        self.pistas
    }
}

/// Lo que necesita la 2.ª parte del escaneo (sacado de la base).
pub struct PlanEscaneo {
    /// Todas las carpetas de la biblioteca.
    carpetas: Vec<String>,
    /// Lo que se recorre: esas carpetas o, en un escaneo parcial, los
    /// archivos y subcarpetas que cambiaron.
    raices: Vec<String>,
    /// Pistas que ya se conocen dentro de las raíces.
    conocidos: HashMap<String, i64>,
    /// Las que la persona quitó (claves de `clave_ruta`): no se leen.
    quitadas: HashSet<String>,
}

/// Lo leído de disco en la 2.ª parte, para escribirlo en la 3.ª.
#[derive(Default)]
pub struct Lecturas {
    carpetas: Vec<String>,
    raices: Vec<String>,
    conocidos: HashMap<String, i64>,
    /// (ruta, mtime, ya estaba, etiquetas leídas)
    leidas: Vec<(String, i64, bool, Result<Pista, String>)>,
    vistos: HashSet<String>,
    /// Carpetas que no se pudieron abrir: sus pistas se conservan.
    ausentes: Vec<String>,
    errores: Vec<String>,
}

impl Lecturas {
    /// Nada que escribir en la base.
    fn sin_cambios(&self) -> bool {
        self.leidas.is_empty() && self.conocidos.keys().all(|r| self.vistos.contains(r))
    }

    /// Una carpeta de la biblioteca que se abre pero ya no tiene ni una de sus
    /// pistas suele ser un disco o una unidad de red sin montar: sin que lo
    /// pida la persona (Escanear), no se borran.
    fn conservar_vaciadas(&mut self) {
        for c in &self.carpetas {
            let mut suyas = self.conocidos.keys().filter(|r| dentro_de(r, c)).peekable();
            if self.raices.contains(c) && suyas.peek().is_some() && !self.vistos.iter().any(|r| dentro_de(r, c)) {
                self.ausentes.push(c.clone());
            }
        }
    }

    /// Archivos que no se pudieron leer (abiertos por otro programa, a medio
    /// copiar) o cuya fecha es de ahora mismo: hay que volver a mirarlos.
    fn por_repetir(&self) -> Vec<PathBuf> {
        self.leidas
            .iter()
            .filter(|(_, m, _, leida)| *m == PENDIENTE || leida.is_err())
            .map(|(ruta, ..)| crate::audio::sacd::archivo_real(Path::new(ruta)))
            .collect()
    }
}

/// 2.ª parte del escaneo (la lenta): recorre las carpetas y lee las
/// etiquetas de lo nuevo o cambiado. No toca la base, así que se hace sin
/// tener la biblioteca bloqueada y la interfaz sigue respondiendo.
pub fn leer_cambios(plan: PlanEscaneo) -> Lecturas {
    let PlanEscaneo { carpetas, raices, conocidos, quitadas } = plan;
    // Un mismo archivo puede llegar por dos caminos (carpetas solapadas o escritas con otra
    // caja en Windows): se lee una vez y con la ruta que ya tenía la base de datos.
    let conocidos_clave: HashMap<String, String> = conocidos.keys().map(|r| (clave_ruta(r), r.clone())).collect();
    // Agrupar una sola vez las pistas virtuales, en vez de recorrer la biblioteca por cada ISO.
    let mut por_iso: HashMap<&str, Vec<&String>> = HashMap::new();
    for r in conocidos.keys() {
        if let Some((iso, _)) = r.rsplit_once('#').filter(|(iso, _)| es_iso(Path::new(iso))) {
            por_iso.entry(iso).or_default().push(r);
        }
    }
    let mut l = Lecturas::default();
    let mut leidos = HashSet::new();
    let mut cerradas = HashSet::new();
    for carpeta in &carpetas {
        if raices.iter().any(|r| dentro_de(r, carpeta)) && std::fs::read_dir(carpeta).is_err() {
            l.errores.push(format!("{carpeta}: no se pudo abrir (se conservan sus pistas)"));
            l.ausentes.push(carpeta.clone());
            cerradas.insert(clave_ruta(carpeta));
        }
    }
    for raiz in &raices {
        // Con su carpeta abierta, una raíz que ya no existe es que se borró: sus pistas no se ven.
        let borrada = std::fs::metadata(raiz).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if borrada || en_alguna(Path::new(raiz), &cerradas) {
            continue;
        }
        for entrada in walkdir::WalkDir::new(raiz).follow_links(true) {
            let entrada = match entrada {
                Ok(e) => e,
                Err(e) => {
                    // Un fallo puede afectar a todo el subárbol, incluso sin una ruta precisa.
                    let ruta = e.path().unwrap_or_else(|| Path::new(raiz));
                    l.ausentes.push(ruta.to_string_lossy().into_owned());
                    l.errores.push(e.to_string());
                    continue;
                }
            };
            let p = entrada.path();
            if !entrada.file_type().is_file() || !es_audio(p) {
                continue;
            }
            let ruta = p.to_string_lossy().into_owned();
            let clave = clave_ruta(&ruta);
            if quitadas.contains(&clave) || !leidos.insert(clave.clone()) {
                continue;
            }
            let ruta = conocidos_clave.get(&clave).cloned().unwrap_or(ruta);
            let m = mtime_asentado(p);
            if es_iso(p) {
                let previas = por_iso.get(ruta.as_str()).map(Vec::as_slice).unwrap_or_default();
                leer_iso(&mut l, &conocidos, &quitadas, &ruta, m, previas);
                continue;
            }
            l.vistos.insert(ruta.clone());
            let previo = conocidos.get(&ruta).copied();
            if m != PENDIENTE && previo == Some(m) {
                continue;
            }
            l.leidas.push((ruta, m, previo.is_some(), leer(p)));
        }
    }
    l.carpetas = carpetas;
    l.raices = raices;
    l.conocidos = conocidos;
    l
}

fn es_iso(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("iso"))
}

/// Un ISO de SACD da una pista por cada pista del disco (`disco.iso#N`),
/// todas con la fecha del ISO. Un ISO que no es de SACD no se toca.
fn leer_iso(l: &mut Lecturas, conocidos: &HashMap<String, i64>, quitadas: &HashSet<String>, ruta: &str, m: i64, previas: &[&String]) {
    use crate::audio::sacd;
    if m != PENDIENTE && !previas.is_empty() && previas.iter().all(|r| conocidos.get(*r) == Some(&m)) {
        l.vistos.extend(previas.iter().copied().cloned());
        return;
    }
    let iso = Path::new(ruta);
    let d = match sacd::disco(iso) {
        Ok(d) => d,
        Err(e) => {
            // Los ISO ajenos a SACD se ignoran. Si era un álbum, conservar hasta poder releerlo.
            if !previas.is_empty() {
                l.vistos.extend(previas.iter().copied().cloned());
                l.errores.push(format!("{ruta}: {e}"));
            }
            return;
        }
    };
    for p in &d.pistas {
        let virtual_ = sacd::ruta_virtual(iso, p.numero).to_string_lossy().into_owned();
        if quitadas.contains(&clave_ruta(&virtual_)) {
            continue;
        }
        l.vistos.insert(virtual_.clone());
        let previo = conocidos.contains_key(&virtual_);
        let texto = |a: &str, b: &str| if a.trim().is_empty() { b.trim().to_string() } else { a.trim().to_string() };
        let titulo = texto(&p.titulo, &format!("Pista {}", p.numero));
        let artista = texto(&p.interprete, &d.artista);
        let artista = if artista.is_empty() { "Artista desconocido".to_string() } else { artista };
        let album = texto(&d.album, &iso.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
        let artista_album = texto(&d.artista, &artista);
        let pista = Pista {
            id: 0,
            ruta: virtual_.clone(),
            titulo,
            artista,
            album,
            artista_album,
            numero: Some(p.numero as u32),
            disco: None,
            duracion: p.duracion(),
            frecuencia: Some(sacd::FRECUENCIA),
            bits: Some(1),
            canales: Some(if d.canales > 2 { 2 } else { d.canales as u8 }),
            formato: "SACD".into(),
            genero: String::new(),
        };
        l.leidas.push((virtual_, m, previo, Ok(pista)));
    }
}

/// Etiqueta ID3v2 de un DSF (o un DFF que la lleve). lofty no abre DSF ni
/// DFF: se le da dentro de un WAV mínimo, en su bloque «ID3 ».
fn etiqueta_dsd(p: &Path) -> Option<lofty::tag::Tag> {
    use lofty::file::TaggedFile;
    let id3 = crate::audio::dsd::leer_id3(p)?;
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&1u16.to_le_bytes());
    fmt.extend_from_slice(&2u16.to_le_bytes());
    fmt.extend_from_slice(&44_100u32.to_le_bytes());
    fmt.extend_from_slice(&176_400u32.to_le_bytes());
    fmt.extend_from_slice(&4u16.to_le_bytes());
    fmt.extend_from_slice(&16u16.to_le_bytes());
    let mut cuerpo = b"WAVE".to_vec();
    for (id, datos) in [(b"fmt ", &fmt[..]), (b"data", &[][..]), (b"ID3 ", &id3[..])] {
        cuerpo.extend_from_slice(id);
        cuerpo.extend_from_slice(&(datos.len() as u32).to_le_bytes());
        cuerpo.extend_from_slice(datos);
        if datos.len() % 2 == 1 {
            cuerpo.push(0);
        }
    }
    let mut wav = b"RIFF".to_vec();
    wav.extend_from_slice(&(cuerpo.len() as u32).to_le_bytes());
    wav.extend_from_slice(&cuerpo);
    let archivo: TaggedFile = lofty::probe::Probe::new(std::io::Cursor::new(wav)).guess_file_type().ok()?.read().ok()?;
    archivo.tag(lofty::tag::TagType::Id3v2).or_else(|| archivo.first_tag()).cloned()
}

// Una lectura parcial y un escaneo general no deben sobrescribirse entre sí.
static ESCANEO: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Tras editar o deshacer, solo releer archivos que siguen en la biblioteca.
/// Sin el inventario de un escaneo completo no se pueden proponer bajas.
pub(crate) fn releer_etiquetas(b: &std::sync::Mutex<Biblioteca>, rutas: &[String]) -> Result<ResumenEscaneo, String> {
    let _turno = ESCANEO.lock().unwrap_or_else(|e| e.into_inner());
    let (carpetas, indexadas) = {
        let mut bib = crate::bloquear(b);
        let carpetas = bib.carpetas()?;
        let indexadas = bib.invalidar_etiquetas(rutas).map_err(|e| e.to_string())?;
        (carpetas, indexadas)
    };
    if indexadas.is_empty() {
        return Ok(ResumenEscaneo::default());
    }
    let mut lecturas = Lecturas { carpetas, ..Default::default() };
    for ruta in indexadas {
        let p = Path::new(&ruta);
        let modificado = mtime(p);
        let pista = leer(p);
        lecturas.leidas.push((ruta, modificado, true, pista));
    }
    Ok(crate::bloquear(b).aplicar_escaneo(lecturas))
}

/// Escanea sin tener la biblioteca bloqueada mientras se leen los archivos
/// (pueden ser minutos): solo se bloquea al principio y al escribir. Antes,
/// durante un escaneo largo, todo lo que pedía la biblioteca (reproducir,
/// cambiar la EQ, la lista de pistas…) esperaba y la ventana se congelaba.
pub fn escanear_sin_bloquear(b: &std::sync::Mutex<Biblioteca>) -> Result<ResumenEscaneo, String> {
    let _turno = ESCANEO.lock().unwrap_or_else(|e| e.into_inner());
    let bloqueada = || "Biblioteca bloqueada".to_string();
    let plan = b.lock().map_err(|_| bloqueada())?.preparar_escaneo()?;
    let lecturas = leer_cambios(plan);
    Ok(b.lock().map_err(|_| bloqueada())?.aplicar_escaneo(lecturas))
}

/// Lo que hay que mirar en una actualización automática.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Alcance {
    Todo,
    Rutas(Vec<PathBuf>),
}

/// Pone la biblioteca al día sin que nadie lo pida (`vigia`): como
/// `escanear_sin_bloquear`, pero puede mirar solo lo que cambió, lee con
/// prioridad de fondo y ante la duda conserva. Devuelve también los archivos
/// que hay que volver a mirar.
fn actualizar(b: &std::sync::Mutex<Biblioteca>, alcance: &Alcance) -> Result<(ResumenEscaneo, Vec<PathBuf>), String> {
    let _turno = ESCANEO.lock().unwrap_or_else(|e| e.into_inner());
    let plan = match alcance {
        Alcance::Todo => crate::bloquear(b).preparar_escaneo()?,
        Alcance::Rutas(rutas) => crate::bloquear(b).preparar_parcial(rutas)?,
    };
    // En un hilo propio: la prioridad de fondo se va con él y no frena la
    // escritura, que tiene la biblioteca bloqueada.
    let leer = || {
        crate::audio::carga::prioridad(true);
        leer_cambios(plan)
    };
    let mut lecturas = std::thread::scope(|s| s.spawn(leer).join()).map_err(|_| "Falló la lectura de la biblioteca")?;
    lecturas.conservar_vaciadas();
    let repetir = lecturas.por_repetir();
    if lecturas.sin_cambios() {
        return Ok((ResumenEscaneo { errores: lecturas.errores, ..Default::default() }, repetir));
    }
    Ok((crate::bloquear(b).aplicar_escaneo(lecturas), repetir))
}

/// Lee etiquetas y propiedades de un archivo.
pub fn leer(p: &Path) -> Result<Pista, String> {
    if crate::audio::dsd::es_dsd(p) {
        return leer_dsd(p);
    }
    // WAV: el formato y la duración salen de la cabecera leída como la lee
    // el reproductor (`audio::wav`): lofty no abre RF64/BW64 ni WAV con la
    // cabecera sin terminar, y en los escritos «en flujo» da horas.
    let wav = crate::audio::wav::info_de(p);
    let archivo = match lofty::read_from_path(p) {
        Ok(a) => Some(a),
        Err(_) if wav.is_some() => None,
        Err(e) => return Err(e.to_string()),
    };
    let tag = archivo.as_ref().and_then(|a| a.primary_tag().or_else(|| a.first_tag()));
    let formato = p.extension().map(|e| e.to_string_lossy().to_ascii_uppercase()).unwrap_or_default();
    let (duracion, frecuencia, bits, canales) = match (&wav, &archivo) {
        (Some(w), _) => {
            let bits = match w.muestra {
                crate::audio::wav::Muestra::Entero { validos, .. } => validos,
                crate::audio::wav::Muestra::Flotante { bytes } => bytes * 8,
            };
            let duracion = w.frames().map(|f| f as f64 / w.frecuencia as f64).unwrap_or(0.0);
            (duracion, Some(w.frecuencia), Some(bits), Some(w.canales.min(255) as u8))
        }
        (None, Some(a)) => {
            let prop = a.properties();
            (prop.duration().as_secs_f64(), prop.sample_rate(), prop.bit_depth(), prop.channels())
        }
        (None, None) => unreachable!(),
    };
    Ok(con_etiqueta(p, tag, formato, duracion, frecuencia, bits, canales))
}

/// DSF o DFF: formato y duración del lector de DSD, etiquetas del ID3.
fn leer_dsd(p: &Path) -> Result<Pista, String> {
    let info = crate::audio::dsd::info_de(p).ok_or_else(|| "no es un DSD válido".to_string())?;
    let tag = etiqueta_dsd(p);
    let formato = p.extension().map(|e| e.to_string_lossy().to_ascii_uppercase()).unwrap_or_default();
    let canales = Some(info.canales.min(2) as u8);
    Ok(con_etiqueta(p, tag.as_ref(), formato, info.duracion(), Some(info.frecuencia), Some(1), canales))
}

/// La pista con lo que digan las etiquetas (o lo que se deduce del nombre
/// y la carpeta).
fn con_etiqueta(
    p: &Path,
    tag: Option<&lofty::tag::Tag>,
    formato: String,
    duracion: f64,
    frecuencia: Option<u32>,
    bits: Option<u8>,
    canales: Option<u8>,
) -> Pista {
    let nombre = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let texto = |f: Option<std::borrow::Cow<'_, str>>| f.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let titulo = tag.and_then(|t| texto(t.title())).unwrap_or(nombre);
    let artista = tag.and_then(|t| texto(t.artist())).unwrap_or_else(|| "Artista desconocido".into());
    let album = tag.and_then(|t| texto(t.album())).unwrap_or_else(|| {
        p.parent().and_then(|d| d.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    });
    let artista_album = tag
        .and_then(|t| t.get_string(&ItemKey::AlbumArtist).map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| artista.clone());
    // todos los géneros (Vorbis/FLAC pueden traer varios campos GENRE), sin repetir
    let mut generos: Vec<String> = Vec::new();
    if let Some(t) = tag {
        for g in t.get_strings(&ItemKey::Genre) {
            let g = g.trim();
            if !g.is_empty() && !generos.iter().any(|x| x.eq_ignore_ascii_case(g)) {
                generos.push(g.to_string());
            }
        }
    }
    let genero = generos.join("; ");
    Pista {
        id: 0,
        ruta: p.to_string_lossy().into_owned(),
        titulo,
        artista,
        album,
        artista_album,
        numero: tag.and_then(|t| t.track()),
        disco: tag.and_then(|t| t.disk()),
        duracion,
        frecuencia,
        bits,
        canales,
        formato,
        genero,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(super) fn temporal(nombre: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hifi-bib-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    pub(super) fn pista(b: &Biblioteca, ruta: &str) -> i64 {
        b.db.execute(
            "INSERT INTO pistas (ruta, titulo, artista, album, artista_album, duracion, formato, mtime)
             VALUES (?1, ?1, 'a', 'b', 'a', 1.0, 'FLAC', 0)",
            [ruta],
        )
        .unwrap();
        b.db.last_insert_rowid()
    }

    /// Disco desconectado: escanear no borra sus pistas (ni, con ellas, las listas). Una carpeta que sí se
    /// abre y ya no tiene el archivo, sí lo borra.
    #[test]
    fn conserva_las_pistas_de_una_carpeta_que_no_se_puede_abrir() {
        let d = temporal("ausente");
        let b = Biblioteca::abrir(&d.join("b.sqlite3")).unwrap();
        let fuera = d.join("disco_desconectado");
        let vacia = d.join("vacia");
        std::fs::create_dir_all(&vacia).unwrap();
        for c in [&fuera, &vacia] {
            b.db.execute("INSERT INTO carpetas (ruta) VALUES (?1)", [c.to_string_lossy()]).unwrap();
        }
        for r in [fuera.join("01.flac"), vacia.join("02.flac")] {
            b.db.execute(
                "INSERT INTO pistas (ruta, titulo, artista, album, artista_album, numero, disco, duracion, frecuencia, bits, canales, formato, mtime)
                 VALUES (?1, 't', 'a', 'b', 'a', 1, 1, 1.0, 44100, 16, 2, 'FLAC', 0)",
                [r.to_string_lossy()],
            )
            .unwrap();
        }
        let m = std::sync::Mutex::new(b);
        let r = escanear_sin_bloquear(&m).unwrap();
        assert_eq!(r.eliminadas, 1);
        assert_eq!(r.errores.len(), 1);
        let quedan: Vec<String> = m.lock().unwrap().pistas().into_iter().map(|p| p.ruta).collect();
        assert_eq!(quedan, vec![fuera.join("01.flac").to_string_lossy().into_owned()]);
    }

    #[test]
    fn oculta_la_copia_repetida_y_la_vuelve_a_mostrar_si_desaparece() {
        let d = temporal("dup");
        let mut b = Biblioteca::abrir(&d.join("b.sqlite3")).unwrap();
        let fila = |ruta: &str, formato: &str, bits: Option<u8>| {
            b.db.execute(
                "INSERT INTO pistas (ruta, titulo, artista, album, artista_album, numero, disco, duracion, frecuencia, bits, canales, formato, mtime)
                 VALUES (?1, 'Nude', 'Radiohead', 'In Rainbows', 'Radiohead', 3, 1, 255.0, 44100, ?2, 2, ?3, 0)",
                params![ruta, bits, formato],
            )
            .unwrap();
        };
        fila("/a/03.mp3", "MP3", None);
        fila("/b/03.flac", "FLAC", Some(16));
        assert_eq!(b.marcar_duplicados().unwrap(), 1);
        let v = b.pistas();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].ruta, "/b/03.flac");
        b.db.execute("DELETE FROM pistas WHERE ruta = '/b/03.flac'", []).unwrap();
        assert_eq!(b.marcar_duplicados().unwrap(), 0);
        assert_eq!(b.pistas()[0].ruta, "/a/03.mp3");
    }

    #[test]
    fn carpetas_solapadas() {
        let d = temporal("carpetas");
        let musica = d.join("musica");
        let sub = musica.join("radiohead");
        std::fs::create_dir_all(&sub).unwrap();
        let b = Biblioteca::abrir(&d.join("b.sqlite3")).unwrap();
        let (m, s) = (musica.to_string_lossy().into_owned(), sub.to_string_lossy().into_owned());
        b.agregar_carpeta(&s).unwrap();
        // la de fuera sustituye a la de dentro
        b.agregar_carpeta(&m).unwrap();
        assert_eq!(b.carpetas().unwrap(), vec![m.clone()]);
        // la de dentro, o la misma otra vez, ya no entra
        assert!(b.agregar_carpeta(&s).is_err());
        assert!(b.agregar_carpeta(&format!("{m}/")).is_err());
        assert_eq!(b.carpetas().unwrap(), vec![m]);
        assert!(dentro_de("/x/musica/a", "/x/musica"));
        assert!(!dentro_de("/x/musica2", "/x/musica"));
    }
}
