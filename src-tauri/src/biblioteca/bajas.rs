//! Quitar canciones de la biblioteca sin tocar los archivos, y borrarlas del
//! disco.
//!
//! - Quitar: la pista sale de `pistas` y su ruta se apunta en `quitadas`, que
//!   los escaneos se saltan. Las listas y el historial guardan la ruta, así
//!   que al recuperarla vuelve también a ellos.
//! - Borrar: primero se prepara (`preparar`), para decir qué se irá, y luego
//!   se borran justo esos archivos. Una carpeta en la que no hay más que lo
//!   elegido y sus acompañantes (portada, log, cue…) se va entera, de una
//!   pieza: así se recupera de una vez desde la Papelera.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{params, Connection};
use serde::Serialize;

use super::limpiar::Raices;
use super::{actualizar, albumes, clave_ruta, dentro_de, error_sql, es_audio, es_iso, Alcance, Biblioteca, Lecturas, Pista, ResumenEscaneo, PENDIENTE};
use crate::audio::sacd::archivo_real;
use crate::sistema::papelera::Fallo;
use crate::{bloquear, R};

/// `repetida`: copia oculta (`duplicados`) que se fue con la que se quitó.
pub(super) const TABLAS: &str = "
    CREATE TABLE IF NOT EXISTS quitadas (
        ruta TEXT PRIMARY KEY,
        titulo TEXT NOT NULL,
        artista TEXT NOT NULL,
        album TEXT NOT NULL,
        repetida INTEGER NOT NULL
    );";

/// Archivos que acompañan a un disco y no son de nada más.
const EXTENSIONES_ACOMPANANTES: [&str; 11] = ["cue", "log", "m3u", "m3u8", "pls", "md5", "sfv", "ffp", "accurip", "nfo", "lrc"];
/// Los que dejan Windows y macOS en las carpetas.
const ARCHIVOS_DEL_SISTEMA: [&str; 3] = ["thumbs.db", "desktop.ini", ".ds_store"];
/// Una imagen acompaña al disco si se llama así; cualquier otra puede ser una foto de la persona.
const EXTENSIONES_IMAGEN: [&str; 7] = ["jpg", "jpeg", "png", "gif", "bmp", "webp", "tif"];
const COMIENZOS_IMAGEN: [&str; 15] =
    ["cover", "folder", "front", "back", "cd", "disc", "disk", "inlay", "inside", "booklet", "artwork", "albumart", "scan", "portada", "contraportada"];

/// Rutas quitadas, como claves de `clave_ruta`.
pub(super) fn claves(db: &Connection) -> rusqlite::Result<HashSet<String>> {
    let mut st = db.prepare_cached("SELECT ruta FROM quitadas")?;
    let filas = st.query_map([], |r| r.get::<_, String>(0).map(|ruta| clave_ruta(&ruta)))?;
    filas.collect()
}

/// Las canciones quitadas de un álbum.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Quitadas {
    pub artista: String,
    pub album: String,
    pub canciones: usize,
    /// Título, si es una sola.
    pub titulo: Option<String>,
}

/// Lo que se irá del disco, para confirmarlo antes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Previa {
    /// Todas las pistas que se irán, también las que no se eligieron.
    pub rutas: Vec<String>,
    /// Carpetas que se irán enteras.
    pub carpetas: usize,
    /// Hay un SACD (un archivo con todo el disco) con pistas que no se eligieron.
    pub disco_entero: bool,
    /// Queda en la biblioteca otra copia de alguna.
    pub otra_copia: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Eliminadas {
    pub canciones: usize,
    /// Pistas que siguen ahí: su unidad no tiene Papelera.
    pub sin_papelera: Vec<String>,
    pub errores: Vec<String>,
}

/// Lo que se borra de una vez.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Unidad {
    Archivo(PathBuf),
    Carpeta { ruta: PathBuf, audios: Vec<PathBuf>, acompanantes: Vec<PathBuf> },
}

impl Unidad {
    fn audios(&self) -> &[PathBuf] {
        match self {
            Self::Archivo(ruta) => std::slice::from_ref(ruta),
            Self::Carpeta { audios, .. } => audios,
        }
    }
}

impl Biblioteca {
    /// Quita estas pistas (y sus copias ocultas, que si no saldrían en su
    /// lugar). Devuelve sus rutas.
    pub fn quitar(&mut self, ids: &[i64]) -> R<Vec<String>> {
        let raices = Raices::nuevas(&self.carpetas()?);
        let tx = self.db.transaction().map_err(error_sql)?;
        let mut rutas = Vec::with_capacity(ids.len());
        {
            let mut leer = tx
                .prepare(&format!("SELECT {} FROM pistas p WHERE p.id = ?1 OR p.duplicado_de = ?1", Pista::COLUMNAS))
                .map_err(error_sql)?;
            let mut apuntar = tx
                .prepare("INSERT OR REPLACE INTO quitadas (ruta, titulo, artista, album, repetida) VALUES (?1, ?2, ?3, ?4, ?5)")
                .map_err(error_sql)?;
            let mut borrar = tx.prepare("DELETE FROM pistas WHERE id = ?1").map_err(error_sql)?;
            // Una lista puede tener la misma pista dos veces.
            for id in ids.iter().collect::<HashSet<_>>() {
                let filas = leer.query_map([id], |r| Pista::desde_entrada(r, 0, &raices)).map_err(error_sql)?;
                for pista in filas.collect::<rusqlite::Result<Vec<_>>>().map_err(error_sql)? {
                    apuntar.execute(params![pista.ruta, pista.titulo, pista.artista_album, pista.album, pista.id != *id]).map_err(error_sql)?;
                    borrar.execute([pista.id]).map_err(error_sql)?;
                    rutas.push(pista.ruta);
                }
            }
        }
        tx.commit().map_err(error_sql)?;
        self.marcar_duplicados().map_err(error_sql)?;
        Ok(rutas)
    }

    /// Lo quitado, por álbumes; lo último, primero.
    pub fn quitadas(&self) -> R<Vec<Quitadas>> {
        let mut st = self
            .db
            .prepare(
                "SELECT artista, album, COUNT(*), MIN(titulo) FROM quitadas WHERE NOT repetida
                 GROUP BY artista, album ORDER BY MAX(rowid) DESC",
            )
            .map_err(error_sql)?;
        let filas = st
            .query_map([], |r| {
                let canciones = r.get::<_, i64>(2)? as usize;
                let titulo = r.get::<_, Option<String>>(3)?.filter(|_| canciones == 1);
                Ok(Quitadas { artista: r.get(0)?, album: r.get(1)?, canciones, titulo })
            })
            .map_err(error_sql)?;
        filas.collect::<rusqlite::Result<_>>().map_err(error_sql)
    }

    /// Deja que los escaneos vuelvan a ver las quitadas de un álbum. Devuelve sus archivos, por leer.
    fn readmitir(&mut self, artista: &str, album: &str) -> R<Vec<PathBuf>> {
        let tx = self.db.transaction().map_err(error_sql)?;
        let rutas: Vec<String> = {
            let mut st = tx.prepare("DELETE FROM quitadas WHERE artista = ?1 AND album = ?2 RETURNING ruta").map_err(error_sql)?;
            let filas = st.query_map([artista, album], |r| r.get(0)).map_err(error_sql)?;
            filas.collect::<rusqlite::Result<_>>().map_err(error_sql)?
        };
        let archivos: HashSet<PathBuf> = rutas.iter().map(|r| archivo_real(Path::new(r))).collect();
        // Un ISO que no cambió no se relee si se conoce alguna de sus pistas: hay que pedirlo.
        for hermana in pistas_de_iso(&tx, &archivos).map_err(error_sql)? {
            tx.execute("UPDATE pistas SET mtime = ?1 WHERE ruta = ?2", params![PENDIENTE, hermana]).map_err(error_sql)?;
        }
        tx.commit().map_err(error_sql)?;
        Ok(archivos.into_iter().collect())
    }

    fn rutas_en_biblioteca(&self) -> R<HashSet<String>> {
        let mut st = self.db.prepare("SELECT ruta FROM pistas").map_err(error_sql)?;
        let filas = st.query_map([], |r| r.get(0)).map_err(error_sql)?;
        filas.collect::<rusqlite::Result<_>>().map_err(error_sql)
    }

    /// ¿Queda otra copia de alguna de `rutas` cuando se vayan todas ellas?
    fn hay_otra_copia(&self, rutas: &[String]) -> R<bool> {
        let se_van: HashSet<&str> = rutas.iter().map(String::as_str).collect();
        // Las copias comparten la que se ve: ella misma o la que dice `duplicado_de`.
        let mut st = self
            .db
            .prepare(
                "SELECT copia.ruta FROM pistas p JOIN pistas copia
                 ON COALESCE(copia.duplicado_de, copia.id) = COALESCE(p.duplicado_de, p.id) WHERE p.ruta = ?1",
            )
            .map_err(error_sql)?;
        for ruta in rutas {
            let filas = st.query_map([ruta], |r| r.get::<_, String>(0)).map_err(error_sql)?;
            for copia in filas {
                if !se_van.contains(copia.map_err(error_sql)?.as_str()) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Los archivos de estas pistas ya no están: fuera de la biblioteca.
    fn dar_de_baja(&mut self, rutas: Vec<String>) -> R<ResumenEscaneo> {
        for ruta in &rutas {
            self.db.execute("DELETE FROM quitadas WHERE ruta = ?1", [ruta]).map_err(error_sql)?;
        }
        // Como un escaneo que conocía justo esas y no las ha visto.
        let conocidos = rutas.into_iter().map(|r| (r, PENDIENTE)).collect();
        Ok(self.aplicar_escaneo(Lecturas { carpetas: self.carpetas()?, conocidos, ..Default::default() }))
    }
}

/// Todas las pistas de la biblioteca que están en alguno de los ISO de `archivos`.
fn pistas_de_iso(db: &Connection, archivos: &HashSet<PathBuf>) -> rusqlite::Result<Vec<String>> {
    if !archivos.iter().any(|a| es_iso(a)) {
        return Ok(Vec::new());
    }
    let mut st = db.prepare("SELECT ruta FROM pistas")?;
    let filas = st.query_map([], |r| r.get::<_, String>(0))?;
    filas
        .filter(|r| {
            r.as_ref().map_or(true, |r| {
                let real = archivo_real(Path::new(r));
                real != Path::new(r) && archivos.contains(&real)
            })
        })
        .collect()
}

/// Devuelve a la biblioteca lo quitado de un álbum.
pub fn recuperar(b: &Mutex<Biblioteca>, artista: &str, album: &str) -> R<ResumenEscaneo> {
    let archivos = bloquear(b).readmitir(artista, album)?;
    actualizar(b, &Alcance::Rutas(archivos)).map(|(resumen, _)| resumen)
}

/// Qué se irá del disco al borrar estas pistas.
pub fn preparar(b: &Mutex<Biblioteca>, ids: &[i64]) -> R<Previa> {
    let (rutas, elegidas, carpetas, otra_copia) = {
        let bib = bloquear(b);
        let elegidas: HashSet<String> = bib.rutas_de(ids)?.iter().map(|r| r.to_string_lossy().into_owned()).collect();
        let rutas = con_su_disco(&bib, &elegidas)?;
        let otra_copia = bib.hay_otra_copia(&rutas)?;
        (rutas, elegidas.len(), bib.carpetas()?, otra_copia)
    };
    let enteras = unidades(&rutas, &carpetas).iter().filter(|u| matches!(u, Unidad::Carpeta { .. })).count();
    Ok(Previa { disco_entero: rutas.len() > elegidas, carpetas: enteras, rutas, otra_copia })
}

/// Un SACD es un solo archivo: con una de sus pistas se van las demás.
fn con_su_disco(bib: &Biblioteca, elegidas: &HashSet<String>) -> R<Vec<String>> {
    let archivos: HashSet<PathBuf> = elegidas.iter().map(|r| archivo_real(Path::new(r))).collect();
    let mut rutas: HashSet<String> = pistas_de_iso(&bib.db, &archivos).map_err(error_sql)?.into_iter().collect();
    rutas.extend(elegidas.iter().cloned());
    let mut rutas: Vec<String> = rutas.into_iter().collect();
    rutas.sort();
    Ok(rutas)
}

/// Borra del disco las pistas de `rutas` (las de `preparar`) y las saca de la
/// biblioteca. `soltar` se llama antes de tocar nada: que el motor cierre los
/// archivos. `papelera` manda uno a la Papelera; `None`: se borran para siempre.
pub fn eliminar(
    b: &Mutex<Biblioteca>,
    rutas: &[String],
    soltar: impl FnOnce(&HashSet<PathBuf>),
    papelera: Option<&dyn Fn(&Path) -> Result<(), Fallo>>,
) -> R<Eliminadas> {
    let (rutas, carpetas) = {
        let bib = bloquear(b);
        let conocidas = bib.rutas_en_biblioteca()?;
        if !rutas.iter().all(|r| conocidas.contains(r)) {
            return Err("La biblioteca ha cambiado. Vuelve a intentarlo.".into());
        }
        (con_su_disco(&bib, &rutas.iter().cloned().collect())?, bib.carpetas()?)
    };
    soltar(&rutas.iter().map(PathBuf::from).collect());
    let mut resultado = Eliminadas::default();
    let (mut idos, mut sin_papelera) = (HashSet::new(), HashSet::new());
    for unidad in unidades(&rutas, &carpetas) {
        for (archivo, r) in borrar(&unidad, papelera) {
            match r {
                Ok(()) => drop(idos.insert(archivo)),
                Err(Fallo::SinPapelera) => drop(sin_papelera.insert(archivo)),
                Err(Fallo::Otro(e)) => resultado.errores.push(format!("{}: {e}", archivo.display())),
            }
        }
    }
    let de = |archivos: &HashSet<PathBuf>| -> Vec<String> { rutas.iter().filter(|r| archivos.contains(&archivo_real(Path::new(r)))).cloned().collect() };
    resultado.sin_papelera = de(&sin_papelera);
    let bajas = de(&idos);
    resultado.canciones = bajas.len();
    if !bajas.is_empty() {
        resultado.errores.extend(bloquear(b).dar_de_baja(bajas)?.errores);
    }
    Ok(resultado)
}

/// Borra la unidad y dice cómo fue cada uno de sus archivos de música.
fn borrar(unidad: &Unidad, papelera: Option<&dyn Fn(&Path) -> Result<(), Fallo>>) -> Vec<(PathBuf, Result<(), Fallo>)> {
    let uno = |ruta: &Path| match papelera {
        Some(enviar) => enviar(ruta),
        None => std::fs::remove_file(ruta).map_err(|e| Fallo::Otro(e.to_string())),
    };
    if let (Unidad::Carpeta { ruta, audios, .. }, Some(enviar)) = (unidad, papelera) {
        match enviar(ruta) {
            // Con un archivo abierto (se está analizando) la carpeta no se mueve; los demás, uno a uno, sí.
            Err(Fallo::Otro(_)) => {}
            r => return audios.iter().map(|a| (a.clone(), r.clone())).collect(),
        }
    }
    // Si la carpeta se quedó a medias, lo que ya no está en ella se fue con el primer intento.
    let ya_se_fue = |a: &Path| matches!(unidad, Unidad::Carpeta { ruta, .. } if ruta.exists()) && !a.exists();
    let hechos: Vec<_> = unidad.audios().iter().map(|a| (a.clone(), if ya_se_fue(a) { Ok(()) } else { uno(a) })).collect();
    if let (Unidad::Carpeta { ruta, acompanantes, .. }, true) = (unidad, hechos.iter().all(|(_, r)| r.is_ok())) {
        // Solo lo que se vio al prepararlo: `remove_dir` no quita una carpeta con algo dentro.
        for a in acompanantes {
            let _ = uno(a);
        }
        let dentro = walkdir::WalkDir::new(ruta).contents_first(true).into_iter().flatten().filter(|e| e.file_type().is_dir());
        for carpeta in dentro {
            let _ = std::fs::remove_dir(carpeta.path());
        }
    }
    hechos
}

/// Reparte los archivos de estas pistas en lo que se borra de una vez.
fn unidades(rutas: &[String], carpetas: &[String]) -> Vec<Unidad> {
    let mut archivos: Vec<PathBuf> = rutas.iter().map(|r| archivo_real(Path::new(r))).collect();
    archivos.sort();
    archivos.dedup();
    let elegidos: HashSet<String> = archivos.iter().map(|a| clave_ruta(&a.to_string_lossy())).collect();
    let madres: Vec<&Path> = {
        let mut m: Vec<&Path> = archivos.iter().filter_map(|a| a.parent()).collect();
        m.dedup();
        m
    };
    let mut enteras: Vec<Unidad> = Vec::new();
    for madre in madres {
        if enteras.iter().any(|u| matches!(u, Unidad::Carpeta { ruta, .. } if madre.starts_with(ruta))) {
            continue;
        }
        // «Álbum/CD1»: si todo el álbum es así, la del álbum.
        let del_album = madre
            .file_name()
            .filter(|n| albumes::es_carpeta_de_disco(&n.to_string_lossy().to_lowercase()))
            .and_then(|_| madre.parent())
            .and_then(|album| carpeta_entera(album, &elegidos, carpetas));
        enteras.extend(del_album.or_else(|| carpeta_entera(madre, &elegidos, carpetas)));
    }
    // Una subcarpeta va con la que la contiene.
    let rutas_enteras: Vec<PathBuf> = enteras.iter().filter_map(|u| if let Unidad::Carpeta { ruta, .. } = u { Some(ruta.clone()) } else { None }).collect();
    enteras.retain(|u| !matches!(u, Unidad::Carpeta { ruta, .. } if rutas_enteras.iter().any(|r| r != ruta && ruta.starts_with(r))));
    let en_enteras: HashSet<&PathBuf> = enteras.iter().flat_map(|u| u.audios()).collect();
    let sueltos: Vec<Unidad> = archivos.iter().filter(|a| !en_enteras.contains(a)).cloned().map(Unidad::Archivo).collect();
    enteras.into_iter().chain(sueltos).collect()
}

/// `carpeta`, si dentro no hay más que archivos `elegidos` y sus acompañantes.
/// Nunca una de las de la biblioteca ni una que la contenga.
fn carpeta_entera(carpeta: &Path, elegidos: &HashSet<String>, carpetas: &[String]) -> Option<Unidad> {
    let texto = carpeta.to_string_lossy();
    if !carpetas.iter().any(|c| dentro_de(&texto, c)) || carpetas.iter().any(|c| dentro_de(c, &texto)) {
        return None;
    }
    let (mut audios, mut acompanantes) = (Vec::new(), Vec::new());
    for entrada in walkdir::WalkDir::new(carpeta) {
        // Ante la duda (no se deja leer, un enlace a otro sitio), los archivos sueltos.
        let entrada = entrada.ok()?;
        let ruta = entrada.path();
        if entrada.file_type().is_dir() {
            continue;
        }
        if !entrada.file_type().is_file() {
            return None;
        }
        if elegidos.contains(&clave_ruta(&ruta.to_string_lossy())) {
            audios.push(ruta.to_path_buf());
        } else if !es_audio(ruta) && acompana(ruta) {
            acompanantes.push(ruta.to_path_buf());
        } else {
            return None;
        }
    }
    Some(Unidad::Carpeta { ruta: carpeta.to_path_buf(), audios, acompanantes })
}

fn acompana(ruta: &Path) -> bool {
    let minusculas = |parte: Option<&std::ffi::OsStr>| parte.map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let (nombre, extension) = (minusculas(ruta.file_name()), minusculas(ruta.extension()));
    ARCHIVOS_DEL_SISTEMA.contains(&nombre.as_str())
        || EXTENSIONES_ACOMPANANTES.contains(&extension.as_str())
        || (EXTENSIONES_IMAGEN.contains(&extension.as_str()) && COMIENZOS_IMAGEN.iter().any(|c| nombre.starts_with(c)))
}

#[cfg(test)]
mod pruebas;
