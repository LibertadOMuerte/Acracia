//! «Ver en carpeta»: qué carpeta se abre y qué se señala dentro
//! (`sistema/explorador.rs` la abre).

use std::path::{Path, PathBuf};

use super::albumes::es_carpeta_de_disco;

#[derive(Debug, PartialEq, Eq)]
pub struct EnCarpeta {
    pub carpeta: PathBuf,
    /// Lo que se señala: las canciones o, si el álbum está en varias carpetas (CD1, CD2…), esas carpetas.
    pub elementos: Vec<PathBuf>,
}

/// Dónde están estos archivos. Si no están todos juntos, donde haya más.
pub fn donde_estan(archivos: &[PathBuf]) -> Option<EnCarpeta> {
    let madre = archivos.first()?.parent()?;
    let juntos = archivos.iter().all(|a| a.parent() == Some(madre));
    let carpetas: Vec<&Path> = if juntos { vec![madre; archivos.len()] } else { archivos.iter().filter_map(|a| carpeta_del_album(a)).collect() };
    let cuantos = |c: &Path| carpetas.iter().filter(|otra| **otra == c).count();
    // A igualdad, la primera (`max_by_key` da la última).
    let carpeta = carpetas.iter().rev().max_by_key(|c| cuantos(c))?.to_path_buf();
    let mut elementos: Vec<PathBuf> = archivos
        .iter()
        .filter_map(|a| a.strip_prefix(&carpeta).ok()?.components().next())
        .map(|dentro| carpeta.join(dentro))
        .collect();
    elementos.sort();
    elementos.dedup();
    Some(EnCarpeta { carpeta, elementos })
}

/// La carpeta de un archivo o, si es la de un disco (CD1…), la de encima.
fn carpeta_del_album(archivo: &Path) -> Option<&Path> {
    let madre = archivo.parent()?;
    let de_disco = madre.file_name().is_some_and(|n| es_carpeta_de_disco(&n.to_string_lossy().to_lowercase()));
    madre.parent().filter(|_| de_disco).or(Some(madre))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn ver(archivos: &[&str]) -> (String, Vec<String>) {
        let e = donde_estan(&archivos.iter().map(PathBuf::from).collect::<Vec<_>>()).unwrap();
        let texto = |r: &Path| r.to_string_lossy().replace('\\', "/");
        (texto(&e.carpeta), e.elementos.iter().map(|r| texto(r)).collect())
    }

    #[test]
    fn una_cancion_y_un_album_en_su_carpeta() {
        assert_eq!(ver(&["/m/Álbum/02.flac"]), ("/m/Álbum".into(), vec!["/m/Álbum/02.flac".into()]));
        assert_eq!(ver(&["/m/Álbum/02.flac", "/m/Álbum/01.flac"]), ("/m/Álbum".into(), vec!["/m/Álbum/01.flac".into(), "/m/Álbum/02.flac".into()]));
        // Las pistas de un SACD son el mismo archivo.
        assert_eq!(ver(&["/m/d.iso", "/m/d.iso"]), ("/m".into(), vec!["/m/d.iso".into()]));
    }

    #[test]
    fn un_album_de_varios_discos_en_la_del_album() {
        assert_eq!(ver(&["/m/A/CD1/01.flac", "/m/A/CD2/01.flac"]), ("/m/A".into(), vec!["/m/A/CD1".into(), "/m/A/CD2".into()]));
        assert_eq!(ver(&["/m/A/CD1/01.flac", "/m/A/extra.flac"]), ("/m/A".into(), vec!["/m/A/CD1".into(), "/m/A/extra.flac".into()]));
        // Una sola canción de uno de los discos, en la suya.
        assert_eq!(ver(&["/m/A/CD1/01.flac"]), ("/m/A/CD1".into(), vec!["/m/A/CD1/01.flac".into()]));
    }

    #[test]
    fn si_estan_repartidos_donde_hay_mas() {
        assert_eq!(ver(&["/x/1.flac", "/m/A/2.flac", "/m/A/3.flac"]), ("/m/A".into(), vec!["/m/A/2.flac".into(), "/m/A/3.flac".into()]));
        assert_eq!(ver(&["/x/1.flac", "/m/A/2.flac"]).0, "/x");
        assert_eq!(donde_estan(&[]), None);
    }
}
