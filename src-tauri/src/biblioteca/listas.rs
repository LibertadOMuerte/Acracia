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

use super::{error_sql, limpiar::Raices, Biblioteca, Pista};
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

fn validar_nombre(nombre: &str) -> R<&str> {
    let nombre = nombre.trim();
    if nombre.is_empty() {
        return Err("La lista necesita un nombre".into());
    }
    Ok(nombre)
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
            .map_err(error_sql)?;
        let filas = st
            .query_map([], |r| Ok(Lista { id: r.get(0)?, nombre: r.get(1)?, pistas: r.get(2)? }))
            .map_err(error_sql)?;
        filas.collect::<rusqlite::Result<_>>().map_err(error_sql)
    }

    pub fn lista_crear(&self, nombre: &str) -> R<i64> {
        self.lista_crear_con_pistas(nombre, &[])
    }

    pub fn lista_crear_con_pistas(&self, nombre: &str, pistas: &[i64]) -> R<i64> {
        let nombre = validar_nombre(nombre)?;
        let tx = self.db.unchecked_transaction().map_err(error_sql)?;
        tx.execute("INSERT INTO listas (nombre) VALUES (?1)", [nombre]).map_err(error_sql)?;
        let id = tx.last_insert_rowid();
        Self::insertar_entradas(&tx, id, pistas)?;
        tx.commit().map_err(error_sql)?;
        Ok(id)
    }

    pub fn lista_renombrar(&self, id: i64, nombre: &str) -> R<()> {
        let nombre = validar_nombre(nombre)?;
        self.db.execute("UPDATE listas SET nombre = ?2 WHERE id = ?1", params![id, nombre]).map_err(error_sql)?;
        Ok(())
    }

    pub fn lista_borrar(&self, id: i64) -> R<()> {
        let tx = self.db.unchecked_transaction().map_err(error_sql)?;
        tx.execute("DELETE FROM lista_pistas WHERE lista = ?1", [id]).map_err(error_sql)?;
        tx.execute("DELETE FROM listas WHERE id = ?1", [id]).map_err(error_sql)?;
        tx.commit().map_err(error_sql)
    }

    /// El lote conserva el orden y las repeticiones. Si falta una pista se revierte entero.
    pub fn lista_agregar(&self, id: i64, pistas: &[i64]) -> R<()> {
        let tx = self.db.unchecked_transaction().map_err(error_sql)?;
        let existe: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM listas WHERE id = ?1)", [id], |r| r.get(0)).map_err(error_sql)?;
        if !existe {
            return Err("La lista ya no existe.".into());
        }
        Self::insertar_entradas(&tx, id, pistas)?;
        tx.commit().map_err(error_sql)
    }

    fn insertar_entradas(tx: &rusqlite::Transaction<'_>, id: i64, pistas: &[i64]) -> R<()> {
        let mut insertar = tx.prepare("INSERT INTO lista_pistas (lista, ruta) SELECT ?1, ruta FROM pistas WHERE id = ?2").map_err(error_sql)?;
        for p in pistas {
            if insertar.execute(params![id, p]).map_err(error_sql)? != 1 {
                return Err(format!("La pista {p} ya no está en la biblioteca. No se añadió el lote."));
            }
        }
        Ok(())
    }

    pub fn lista_quitar(&self, entrada: i64) -> R<()> {
        self.db.execute("DELETE FROM lista_pistas WHERE id = ?1", [entrada]).map_err(error_sql)?;
        Ok(())
    }

    /// Cada id corresponde a una aparición de la pista en esta lista.
    /// Una selección obsoleta no debe dejar la lista a medio editar.
    fn quitar_entradas(&self, lista: i64, entradas: &[i64]) -> R<()> {
        let tx = self.db.unchecked_transaction().map_err(error_sql)?;
        {
            let mut quitar = tx
                .prepare("DELETE FROM lista_pistas WHERE lista = ?1 AND id = ?2")
                .map_err(error_sql)?;
            for entrada in entradas {
                if quitar.execute(params![lista, entrada]).map_err(error_sql)? != 1 {
                    return Err("La selección ya no coincide con la lista. No se quitó ninguna pista.".into());
                }
            }
        }
        tx.commit().map_err(error_sql)
    }

    /// Pistas de la lista en el orden en que se añadieron.
    pub fn lista_pistas(&self, id: i64) -> R<Vec<PistaEnLista>> {
        let mut st = self
            .db
            .prepare(&format!(
                "SELECT e.id, {}
                 FROM lista_pistas e JOIN pistas p ON p.ruta = e.ruta
                 WHERE e.lista = ?1 ORDER BY e.id", Pista::COLUMNAS
            ))
            .map_err(error_sql)?;
        let raices = Raices::nuevas(&self.carpetas()?);
        let filas = st
            .query_map([id], |r| {
                Ok(PistaEnLista {
                    entrada: r.get(0)?,
                    pista: Pista::desde_entrada(r, 1, &raices)?,
                })
            })
            .map_err(error_sql)?;
        filas.collect::<rusqlite::Result<_>>().map_err(error_sql)
    }
}

// ---------- Comandos para la interfaz ----------

#[tauri::command]
pub fn listas(app: State<'_, App>) -> R<Vec<Lista>> {
    bib(&app).listas()
}

#[tauri::command]
pub fn lista_crear(app: State<'_, App>, nombre: String, pistas: Option<Vec<i64>>) -> R<i64> {
    bib(&app).lista_crear_con_pistas(&nombre, pistas.as_deref().unwrap_or_default())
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
pub fn lista_quitar(app: State<'_, App>, id: i64, entradas: Vec<i64>) -> R<()> {
    bib(&app).quitar_entradas(id, &entradas)
}

#[tauri::command]
pub fn lista_pistas(app: State<'_, App>, id: i64) -> R<Vec<PistaEnLista>> {
    bib(&app).lista_pistas(id)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    use super::super::tests::pista;

    #[test]
    fn quitar_un_lote_respeta_la_lista_y_las_repeticiones() {
        let b = Biblioteca::abrir(std::path::Path::new(":memory:")).unwrap();
        let x = pista(&b, "x.flac");
        let lista = b.lista_crear_con_pistas("A", &[x, x, x]).unwrap();
        let otra = b.lista_crear_con_pistas("B", &[x]).unwrap();
        let entradas = b.lista_pistas(lista).unwrap();
        let ajena = b.lista_pistas(otra).unwrap()[0].entrada;
        assert!(b.quitar_entradas(lista, &[entradas[0].entrada, ajena]).is_err());
        assert_eq!(b.lista_pistas(lista).unwrap().len(), entradas.len());
        assert_eq!(b.lista_pistas(otra).unwrap()[0].entrada, ajena);
        b.quitar_entradas(lista, &[entradas[0].entrada, entradas[2].entrada]).unwrap();
        let restantes = b.lista_pistas(lista).unwrap();
        assert_eq!(restantes.len(), 1);
        assert_eq!(restantes[0].entrada, entradas[1].entrada);
    }

    #[test]
    fn crear_agregar_quitar_y_sobrevivir_al_reescaneo() {
        let b = Biblioteca::abrir(std::path::Path::new(":memory:")).unwrap();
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
        assert!(b.lista_renombrar(l, "  ").is_err());
        assert_eq!(b.listas().unwrap()[0].nombre, "Favoritas");
        b.lista_renombrar(l, "  Otra  ").unwrap();
        assert_eq!(b.listas().unwrap()[0].nombre, "Otra");
        b.lista_borrar(l).unwrap();
        assert!(b.listas().unwrap().is_empty());
    }
}
