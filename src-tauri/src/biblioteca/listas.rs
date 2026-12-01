//! Listas de reproducción: lo mínimo (crear, renombrar, borrar, añadir y
//! quitar pistas). Esqueleto pensado para ampliarlo después.
//!
//! Cada entrada guarda la RUTA del archivo, no el id de la pista: así la
//! lista sobrevive a quitar y volver a añadir una carpeta. Si el archivo ya
//! no está en la biblioteca, la entrada no se muestra, pero se conserva por
//! si vuelve.

use rusqlite::params;
use serde::Serialize;
use tauri::State;

use super::{Biblioteca, Pista};
use crate::{bib, App, R};

pub(super) const TABLAS: &str = "
    CREATE TABLE IF NOT EXISTS listas (
        id INTEGER PRIMARY KEY,
        nombre TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS lista_pistas (
        id INTEGER PRIMARY KEY,
        lista INTEGER NOT NULL REFERENCES listas(id) ON DELETE CASCADE,
        ruta TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS lista_pistas_lista ON lista_pistas(lista);";

#[derive(Debug, Clone, Serialize)]
pub struct Lista {
    pub id: i64,
    pub nombre: String,
    /// Pistas que hay ahora en la biblioteca.
    pub pistas: i64,
}

/// Pista dentro de una lista: `entrada` identifica esta aparición (una
/// misma pista puede estar dos veces) y sirve para quitarla.
#[derive(Debug, Clone, Serialize)]
pub struct PistaEnLista {
    pub entrada: i64,
    #[serde(flatten)]
    pub pista: Pista,
}

fn error(e: rusqlite::Error) -> String {
    e.to_string()
}

impl Biblioteca {
    pub fn listas(&self) -> R<Vec<Lista>> {
        let mut st = self
            .db
            .prepare(
                "SELECT l.id, l.nombre,
                        (SELECT COUNT(*) FROM lista_pistas e JOIN pistas p ON p.ruta = e.ruta WHERE e.lista = l.id)
                 FROM listas l ORDER BY l.nombre COLLATE NOCASE",
            )
            .map_err(error)?;
        let filas = st
            .query_map([], |r| Ok(Lista { id: r.get(0)?, nombre: r.get(1)?, pistas: r.get(2)? }))
            .map_err(error)?;
        Ok(filas.flatten().collect())
    }

    pub fn lista_crear(&self, nombre: &str) -> R<i64> {
        let nombre = nombre.trim();
        if nombre.is_empty() {
            return Err("La lista necesita un nombre".into());
        }
        self.db.execute("INSERT INTO listas (nombre) VALUES (?1)", [nombre]).map_err(error)?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn lista_renombrar(&self, id: i64, nombre: &str) -> R<()> {
        let nombre = nombre.trim();
        if nombre.is_empty() {
            return Err("La lista necesita un nombre".into());
        }
        self.db.execute("UPDATE listas SET nombre = ?2 WHERE id = ?1", params![id, nombre]).map_err(error)?;
        Ok(())
    }

    pub fn lista_borrar(&self, id: i64) -> R<()> {
        self.db.execute("DELETE FROM lista_pistas WHERE lista = ?1", [id]).map_err(error)?;
        self.db.execute("DELETE FROM listas WHERE id = ?1", [id]).map_err(error)?;
        Ok(())
    }

    /// Añade las pistas (ids de la biblioteca) al final de la lista.
    pub fn lista_agregar(&self, id: i64, pistas: &[i64]) -> R<()> {
        for p in pistas {
            self.db
                .execute("INSERT INTO lista_pistas (lista, ruta) SELECT ?1, ruta FROM pistas WHERE id = ?2", params![id, p])
                .map_err(error)?;
        }
        Ok(())
    }

    pub fn lista_quitar(&self, entrada: i64) -> R<()> {
        self.db.execute("DELETE FROM lista_pistas WHERE id = ?1", [entrada]).map_err(error)?;
        Ok(())
    }

    /// Pistas de la lista en el orden en que se añadieron.
    pub fn lista_pistas(&self, id: i64) -> R<Vec<PistaEnLista>> {
        let mut st = self
            .db
            .prepare(
                "SELECT e.id, p.id, p.ruta, p.titulo, p.artista, p.album, p.artista_album, p.numero, p.disco,
                        p.duracion, p.frecuencia, p.bits, p.canales, p.formato, p.genero
                 FROM lista_pistas e JOIN pistas p ON p.ruta = e.ruta
                 WHERE e.lista = ?1 ORDER BY e.id",
            )
            .map_err(error)?;
        let filas = st
            .query_map([id], |r| {
                Ok(PistaEnLista {
                    entrada: r.get(0)?,
                    pista: Pista {
                        id: r.get(1)?,
                        ruta: r.get(2)?,
                        titulo: r.get(3)?,
                        artista: r.get(4)?,
                        album: r.get(5)?,
                        artista_album: r.get(6)?,
                        numero: r.get(7)?,
                        disco: r.get(8)?,
                        duracion: r.get(9)?,
                        frecuencia: r.get(10)?,
                        bits: r.get(11)?,
                        canales: r.get(12)?,
                        formato: r.get(13)?,
                        genero: r.get(14)?,
                    },
                })
            })
            .map_err(error)?;
        let raices = self.carpetas();
        Ok(filas
            .flatten()
            .map(|mut e| {
                super::limpiar::pista(&mut e.pista, &raices);
                e
            })
            .collect())
    }
}

// ---------- Comandos para la interfaz ----------

#[tauri::command]
pub fn listas(app: State<'_, App>) -> R<Vec<Lista>> {
    bib(&app).listas()
}

#[tauri::command]
pub fn lista_crear(app: State<'_, App>, nombre: String) -> R<i64> {
    bib(&app).lista_crear(&nombre)
}

#[tauri::command]
pub fn lista_renombrar(app: State<'_, App>, id: i64, nombre: String) -> R<()> {
    bib(&app).lista_renombrar(id, &nombre)
}

#[tauri::command]
pub fn lista_borrar(app: State<'_, App>, id: i64) -> R<()> {
    bib(&app).lista_borrar(id)
}

#[tauri::command]
pub fn lista_agregar(app: State<'_, App>, id: i64, pistas: Vec<i64>) -> R<()> {
    bib(&app).lista_agregar(id, &pistas)
}

#[tauri::command]
pub fn lista_quitar(app: State<'_, App>, entrada: i64) -> R<()> {
    bib(&app).lista_quitar(entrada)
}

#[tauri::command]
pub fn lista_pistas(app: State<'_, App>, id: i64) -> R<Vec<PistaEnLista>> {
    bib(&app).lista_pistas(id)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn pista(b: &Biblioteca, ruta: &str) -> i64 {
        b.db.execute(
            "INSERT INTO pistas (ruta, titulo, artista, album, artista_album, duracion, formato, mtime)
             VALUES (?1, ?1, 'a', 'b', 'a', 1.0, 'FLAC', 0)",
            [ruta],
        )
        .unwrap();
        b.db.last_insert_rowid()
    }

    #[test]
    fn crear_agregar_quitar_y_sobrevivir_al_reescaneo() {
        let dir = std::env::temp_dir().join(format!("listas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let b = Biblioteca::abrir(&dir.join("b.sqlite3")).unwrap();
        let x = pista(&b, "/m/x.flac");
        let y = pista(&b, "/m/y.flac");
        assert!(b.lista_crear("  ").is_err());
        let l = b.lista_crear("Favoritas").unwrap();
        b.lista_agregar(l, &[y, x, y]).unwrap();
        let v = b.lista_pistas(l).unwrap();
        assert_eq!(v.iter().map(|p| p.pista.id).collect::<Vec<_>>(), vec![y, x, y]);
        b.lista_quitar(v[0].entrada).unwrap();
        assert_eq!(b.lista_pistas(l).unwrap().iter().map(|p| p.pista.id).collect::<Vec<_>>(), vec![x, y]);
        // El archivo desaparece de la biblioteca: no se muestra, pero vuelve
        // con el mismo sitio en la lista si se reescanea.
        b.db.execute("DELETE FROM pistas WHERE id = ?1", [x]).unwrap();
        assert_eq!(b.listas().unwrap()[0].pistas, 1);
        let x2 = pista(&b, "/m/x.flac");
        assert_eq!(b.lista_pistas(l).unwrap()[0].pista.id, x2);
        b.lista_renombrar(l, "Otra").unwrap();
        assert_eq!(b.listas().unwrap()[0].nombre, "Otra");
        b.lista_borrar(l).unwrap();
        assert!(b.listas().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
