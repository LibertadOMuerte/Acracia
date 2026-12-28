//! Historial de reproducción y la sesión que se retoma al abrir el
//! programa (la cola y el punto en que iba).
//!
//! Como las listas, guarda la RUTA del archivo y no el id: sobrevive a
//! quitar y volver a añadir una carpeta. Lo que ya no está en la biblioteca
//! no se muestra.

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::State;

use super::{error_sql, limpiar::Raices, Biblioteca, Pista};
use crate::{bib, App, R};

pub(super) const TABLAS: &str = "
    CREATE TABLE IF NOT EXISTS historial (
        id INTEGER PRIMARY KEY,
        ruta TEXT NOT NULL,
        fecha INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS historial_fecha ON historial(fecha);";

/// Cuántas escuchas se muestran como mucho (las más recientes).
const MOSTRAR: i64 = 2000;
/// Cuántas se guardan como mucho: las más viejas se borran.
const GUARDAR: i64 = 20_000;
/// Cada tantas escuchas se borran las que pasan de `GUARDAR`.
const PODAR_CADA: i64 = 500;

/// Una escucha: `entrada` la identifica (para quitarla) y `fecha` es
/// cuándo se apuntó (segundos desde 1970).
#[derive(Debug, Clone, Serialize)]
pub struct Escucha {
    pub entrada: i64,
    pub fecha: i64,
    #[serde(flatten)]
    pub pista: Pista,
}

/// La cola que sonaba y el punto en que iba, para retomarla al abrir el
/// programa. `indice` es `None` si se detuvo: entonces no se retoma nada.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Sesion {
    pub rutas: Vec<String>,
    pub indice: Option<usize>,
    pub segundos: f64,
}

const CLAVE_SESION: &str = "sesion";
const CLAVE_POSICION: &str = "sesion_posicion";
const BUSCAR_RUTA: &str = "SELECT id FROM pistas WHERE ruta = ?1";

/// Mientras la cola no cambia solo escribimos este punto de reanudación.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Posicion {
    pub indice: Option<usize>,
    pub segundos: f64,
}

impl Biblioteca {
    /// Apunta que `ruta` se escuchó en `fecha`.
    pub fn historial_apuntar(&self, ruta: &str, fecha: i64) -> R<()> {
        self.db.execute("INSERT INTO historial (ruta, fecha) VALUES (?1, ?2)", params![ruta, fecha]).map_err(error_sql)?;
        let id = self.db.last_insert_rowid();
        if id % PODAR_CADA == 0 {
            self.db.execute("DELETE FROM historial WHERE id <= ?1", [id - GUARDAR]).map_err(error_sql)?;
        }
        Ok(())
    }

    /// Las escuchas más recientes primero, solo las de pistas que están en
    /// la biblioteca.
    pub fn historial(&self) -> R<Vec<Escucha>> {
        let mut st = self
            .db
            .prepare(&format!(
                "SELECT h.id, h.fecha, {}
                 FROM historial h JOIN pistas p ON p.ruta = h.ruta
                 ORDER BY h.id DESC LIMIT ?1", Pista::COLUMNAS
            ))
            .map_err(error_sql)?;
        let raices = Raices::nuevas(&self.carpetas()?);
        let filas = st
            .query_map([MOSTRAR], |r| {
                Ok(Escucha {
                    entrada: r.get(0)?,
                    fecha: r.get(1)?,
                    pista: Pista::desde_entrada(r, 2, &raices)?,
                })
            })
            .map_err(error_sql)?;
        filas.collect::<rusqlite::Result<_>>().map_err(error_sql)
    }

    pub fn historial_quitar(&self, entrada: i64) -> R<()> {
        self.historial_quitar_entradas(&[entrada])
    }

    fn historial_quitar_entradas(&self, entradas: &[i64]) -> R<()> {
        let tx = self.db.unchecked_transaction().map_err(error_sql)?;
        {
            let mut quitar = tx.prepare("DELETE FROM historial WHERE id = ?1").map_err(error_sql)?;
            for entrada in entradas {
                quitar.execute([entrada]).map_err(error_sql)?;
            }
        }
        tx.commit().map_err(error_sql)
    }

    /// Segundos escuchados según el historial: la duración entera de cada pista apuntada que sigue en la
    /// biblioteca. Es una estimación: las estadísticas de escucha empiezan con ella (estadisticas.rs).
    pub fn historial_segundos(&self) -> R<f64> {
        self.db
            .query_row("SELECT COALESCE(SUM(p.duracion), 0) FROM historial h JOIN pistas p ON p.ruta = h.ruta", [], |r| r.get(0))
            .map_err(error_sql)
    }

    /// Cuándo se creó el archivo de la biblioteca (el primer arranque), si el sistema lo sabe.
    pub fn creada(&self) -> Option<i64> {
        let creada = std::fs::metadata(self.db.path()?).ok()?.created().ok()?;
        Some(creada.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
    }

    /// Una pista de `duracion` segundos, para las pruebas de fuera de la biblioteca.
    #[cfg(test)]
    pub(crate) fn prueba_pista(&self, ruta: &str, duracion: f64) {
        self.db
            .execute(
                "INSERT INTO pistas (ruta, titulo, artista, album, artista_album, duracion, formato, mtime)
                 VALUES (?1, ?1, '', '', '', ?2, 'FLAC', 0)",
                params![ruta, duracion],
            )
            .unwrap();
    }

    /// Fecha de la escucha más antigua que queda en el historial.
    pub fn historial_primera(&self) -> R<Option<i64>> {
        self.db.query_row("SELECT MIN(fecha) FROM historial", [], |r| r.get(0)).map_err(error_sql)
    }

    pub fn historial_vaciar(&self) -> R<()> {
        self.db.execute("DELETE FROM historial", []).map_err(error_sql)?;
        Ok(())
    }

    /// Id de la pista de `ruta`, si está en la biblioteca.
    pub fn id_de_ruta(&self, ruta: &str) -> Option<i64> {
        self.db.prepare_cached(BUSCAR_RUTA).ok()?.query_row([ruta], |r| r.get(0)).optional().ok().flatten()
    }

    /// Una sola lectura para toda la cola, sin mantener la transacción
    /// abierta mientras Windows comprueba los archivos en disco.
    pub(crate) fn rutas_registradas(&self, rutas: &[String]) -> R<Vec<bool>> {
        let tx = self.db.unchecked_transaction().map_err(error_sql)?;
        let mut registradas = Vec::with_capacity(rutas.len());
        {
            let mut consulta = tx.prepare_cached(BUSCAR_RUTA).map_err(error_sql)?;
            for ruta in rutas {
                registradas.push(consulta.exists([ruta]).map_err(error_sql)?);
            }
        }
        tx.commit().map_err(error_sql)?;
        Ok(registradas)
    }

    pub fn sesion(&self) -> Sesion {
        let Some(mut sesion) = self.ajuste(CLAVE_SESION).and_then(|t| serde_json::from_str::<Sesion>(&t).ok()) else {
            return Sesion::default();
        };
        if let Some(p) = self.ajuste(CLAVE_POSICION).and_then(|t| serde_json::from_str::<Posicion>(&t).ok()) {
            if p.indice.is_none_or(|i| i < sesion.rutas.len()) && p.segundos >= 0.0 {
                sesion.indice = p.indice;
                sesion.segundos = p.segundos;
            }
        }
        sesion
    }

    pub(crate) fn poner_posicion(&self, punto: &Posicion) -> R<()> {
        self.poner_ajuste(CLAVE_POSICION, &serde_json::to_string(punto).map_err(|e| e.to_string())?)
    }

    pub fn poner_sesion(&self, s: &Sesion) -> R<()> {
        let datos = serde_json::to_string(s).map_err(|e| e.to_string())?;
        // Conservar el formato de las sesiones antiguas. El punto de la cola anterior
        // debe desaparecer en la misma transacción, incluso si se corta la escritura.
        let tx = self.db.unchecked_transaction().map_err(error_sql)?;
        self.poner_ajuste(CLAVE_SESION, &datos)?;
        tx.execute("DELETE FROM ajustes WHERE clave = ?1", [CLAVE_POSICION]).map_err(error_sql)?;
        tx.commit().map_err(error_sql)
    }
}

// ---------- Comandos para la interfaz ----------

#[tauri::command]
pub fn historial(app: State<'_, App>) -> R<Vec<Escucha>> {
    bib(&app).historial()
}

#[tauri::command]
pub fn historial_quitar(app: State<'_, App>, entradas: Vec<i64>) -> R<()> {
    bib(&app).historial_quitar_entradas(&entradas)
}

#[tauri::command]
pub fn historial_vaciar(app: State<'_, App>) -> R<()> {
    bib(&app).historial_vaciar()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    use super::super::tests::pista;

    #[test]
    fn al_fallar_el_borrado_se_conserva_el_lote_entero() {
        let b = Biblioteca::abrir(std::path::Path::new(":memory:")).unwrap();
        pista(&b, "a.flac");
        b.historial_apuntar("a.flac", 1).unwrap();
        b.historial_apuntar("a.flac", 2).unwrap();
        let h = b.historial().unwrap();
        let entradas = [h[0].entrada, h[1].entrada];
        b.db.execute_batch(
            "CREATE TRIGGER fallo BEFORE DELETE ON historial WHEN OLD.fecha = 1
             BEGIN SELECT RAISE(ABORT, 'simulado'); END;",
        ).unwrap();
        assert!(b.historial_quitar_entradas(&entradas).is_err());
        assert_eq!(b.historial().unwrap().len(), entradas.len());
        b.db.execute_batch("DROP TRIGGER fallo").unwrap();
        b.historial_quitar_entradas(&entradas).unwrap();
        assert!(b.historial().unwrap().is_empty());
    }

    #[test]
    fn avanzar_no_reescribe_la_cola_ni_mezcla_dos_sesiones() {
        let b = Biblioteca::abrir(std::path::Path::new(":memory:")).unwrap();
        let cola = Sesion { rutas: vec!["a".into(), "b".into()], indice: Some(0), segundos: 0.0 };
        b.poner_sesion(&cola).unwrap();
        let guardada = b.ajuste(CLAVE_SESION).unwrap();
        b.poner_posicion(&Posicion { indice: Some(1), segundos: 15.5 }).unwrap();
        assert_eq!(b.ajuste(CLAVE_SESION).unwrap(), guardada);
        let actual = Sesion { indice: Some(1), segundos: 15.5, ..cola.clone() };
        assert_eq!(b.sesion(), actual);
        b.db.execute_batch(
            "CREATE TRIGGER fallo BEFORE DELETE ON ajustes WHEN OLD.clave='sesion_posicion'
             BEGIN SELECT RAISE(ABORT, 'simulado'); END;",
        ).unwrap();
        assert!(b.poner_sesion(&Sesion::default()).is_err());
        assert_eq!(b.sesion(), actual);
        b.db.execute_batch("DROP TRIGGER fallo").unwrap();
        b.poner_sesion(&cola).unwrap();
        assert_eq!(b.sesion(), cola);
        b.poner_posicion(&Posicion { indice: None, segundos: 0.0 }).unwrap();
        assert_eq!(b.sesion().indice, None);
    }

    #[test]
    fn historial_y_sesion() {
        let b = Biblioteca::abrir(std::path::Path::new(":memory:")).unwrap();
        let x = pista(&b, "/m/x.flac");
        let y = pista(&b, "/m/y.flac");
        b.historial_apuntar("/m/x.flac", 100).unwrap();
        b.historial_apuntar("/m/y.flac", 200).unwrap();
        b.historial_apuntar("/m/fuera.flac", 300).unwrap();
        b.historial_apuntar("/m/x.flac", 400).unwrap();
        // Lo más reciente primero; lo que no está en la biblioteca no sale.
        let h = b.historial().unwrap();
        assert_eq!(h.iter().map(|e| (e.pista.id, e.fecha)).collect::<Vec<_>>(), vec![(x, 400), (y, 200), (x, 100)]);
        b.historial_quitar(h[1].entrada).unwrap();
        assert_eq!(b.historial().unwrap().len(), 2);
        b.historial_vaciar().unwrap();
        assert!(b.historial().unwrap().is_empty());

        assert_eq!(b.sesion(), Sesion::default());
        let s = Sesion { rutas: vec!["/m/x.flac".into(), "/m/y.flac".into()], indice: Some(1), segundos: 12.5 };
        b.poner_sesion(&s).unwrap();
        assert_eq!(b.sesion(), s);
        assert_eq!(b.id_de_ruta("/m/y.flac"), Some(y));
        assert_eq!(b.id_de_ruta("/m/z.flac"), None);
    }
}
