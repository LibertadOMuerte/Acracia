//! Los álbumes de la biblioteca para el motor (`audio::album::Albumes`): el
//! preamp por álbum y la limpieza de los picos guardados.

use std::collections::HashMap;
use std::path::PathBuf;

use super::etiquetas::llano;
use super::Biblioteca;
use crate::audio::album::Albumes;

/// Nombres de las subcarpetas de un disco de varios: «CD1», «Disco 2»,
/// «disc_3», «Disk-4»… (de más largo a más corto: «disco» antes que «disc»).
const PREFIJOS_DISCO: [&str; 5] = ["disco", "disko", "disc", "disk", "cd"];

impl Biblioteca {
    /// Pistas y álbumes. Un álbum: el mismo nombre (sin mayúsculas, acentos
    /// ni signos) en la misma carpeta, y las subcarpetas de cada disco
    /// cuentan como la del álbum (como los agrupa la interfaz). Entran todas
    /// las pistas, también las repetidas: cualquiera puede sonar.
    pub fn albumes(&self) -> Result<Albumes, String> {
        let mut st = self.db.prepare("SELECT ruta, album, mtime FROM pistas").map_err(|e| e.to_string())?;
        let filas = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))
            .map_err(|e| e.to_string())?;
        let mut grupos: HashMap<String, Vec<(String, i64)>> = HashMap::new();
        for fila in filas {
            let (ruta, album, mtime) = fila.map_err(|e| e.to_string())?;
            let clave = format!("{}\u{0}{}", llano(&album), carpeta_del_disco(&ruta));
            grupos.entry(clave).or_default().push((ruta, mtime));
        }
        Ok(Albumes::nuevo(grupos).con_escuchas(self.escuchas()?))
    }

    /// Veces que está cada pista en el historial.
    fn escuchas(&self) -> Result<Vec<(PathBuf, u32)>, String> {
        let mut st = self.db.prepare("SELECT ruta, COUNT(*) FROM historial GROUP BY ruta").map_err(|e| e.to_string())?;
        let filas = st.query_map([], |r| Ok((PathBuf::from(r.get::<_, String>(0)?), r.get(1)?))).map_err(|e| e.to_string())?;
        filas.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
    }
}

/// Carpeta del álbum de una pista: la suya o, si es la de un disco (CD1…),
/// la de encima. Sin mayúsculas y con «/».
fn carpeta_del_disco(ruta: &str) -> String {
    let r = ruta.replace('\\', "/").to_lowercase();
    let mut partes: Vec<&str> = r.split('/').collect();
    partes.pop();
    if partes.len() > 1 && partes.last().is_some_and(|c| es_carpeta_de_disco(c)) {
        partes.pop();
    }
    partes.join("/")
}

pub(super) fn es_carpeta_de_disco(nombre: &str) -> bool {
    PREFIJOS_DISCO.iter().find_map(|p| nombre.strip_prefix(p)).is_some_and(|resto| {
        let cifras = resto.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '.' | '_' | '-'));
        !cifras.is_empty() && cifras.chars().all(|c| c.is_ascii_digit())
    })
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn las_carpetas_de_cada_disco_son_la_del_album() {
        assert_eq!(carpeta_del_disco("C:\\Música\\Disco\\CD1\\01.flac"), "c:/música/disco");
        assert_eq!(carpeta_del_disco("/m/Disco/Disc 2/01.flac"), "/m/disco");
        assert_eq!(carpeta_del_disco("/m/Disco/disco_3/01.flac"), "/m/disco");
        assert_eq!(carpeta_del_disco("/m/Disco/01.flac"), "/m/disco");
        // Una carpeta que solo empieza como «disc» no es la de un disco.
        assert_eq!(carpeta_del_disco("/m/Discography/01.flac"), "/m/discography");
        assert_eq!(carpeta_del_disco("/m/CD/01.flac"), "/m/cd");
    }
}
