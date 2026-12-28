//! Cuánta caché puede usar el programa (Opciones › Sistema › Caché) y cómo se
//! reparte: las miniaturas de las portadas y los picos medidos del preamp
//! automático (de álbum y de pista). Todo lo que hay en ella se rehace solo si
//! se borra.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::biblioteca::miniaturas::Podadora;

const BYTES_POR_MIB: u64 = 1024 * 1024;
const MIB_MIN: u32 = 64;
const MIB_MAX: u32 = 8192;
const MIB_POR_DEFECTO: u32 = 512;
/// Parte de la caché de cada archivo de picos. Las portadas pesan mucho más
/// (~25 KB por álbum, frente a los 32 bytes por álbum y EQ de su pico): con
/// una de cada 64, a los dos les caben los álbumes que caben en miniaturas.
const PARTE_PICOS: u64 = 64;
/// Los picos de pista están enteros en memoria: no pasan de aquí.
const PICOS_PISTA_MAX: u64 = 16 * BYTES_POR_MIB;

/// Clave del ajuste guardado.
pub const CLAVE: &str = "cache";

/// Lo que se elige.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ajustes {
    /// Caché para todo el programa.
    pub mib: u32,
    /// Qué hacer si los picos de álbum de la biblioteca no caben en su parte:
    /// guardarlos todos (`true`), solo los que caben, primero los más
    /// escuchados (`false`), o preguntar (`None`).
    pub preamp_entero: Option<bool>,
}

impl Default for Ajustes {
    fn default() -> Self {
        Ajustes { mib: MIB_POR_DEFECTO, preamp_entero: None }
    }
}

/// Bytes de cada parte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reparto {
    pub miniaturas: u64,
    pub picos_album: u64,
    pub picos_pista: u64,
}

impl Ajustes {
    pub fn saneados(self) -> Self {
        Ajustes { mib: self.mib.clamp(MIB_MIN, MIB_MAX), ..self }
    }

    pub fn reparto(&self) -> Reparto {
        let total = u64::from(self.mib) * BYTES_POR_MIB;
        let picos_album = total / PARTE_PICOS;
        let picos_pista = picos_album.min(PICOS_PISTA_MAX);
        Reparto { miniaturas: total - picos_album - picos_pista, picos_album, picos_pista }
    }
}

/// La caché del programa abierto.
#[derive(Default)]
pub struct Cache {
    pub ajustes: Mutex<Ajustes>,
    /// Los archivos y carpetas que la forman.
    pub rutas: Vec<PathBuf>,
    /// Quien borra las miniaturas de más.
    pub poda: Option<Podadora>,
}

/// Bytes que ocupa un archivo, o los archivos de una carpeta.
pub fn ocupa(ruta: &Path) -> u64 {
    let Ok(datos) = std::fs::metadata(ruta) else { return 0 };
    if !datos.is_dir() {
        return datos.len();
    }
    let Ok(lista) = std::fs::read_dir(ruta) else { return 0 };
    lista.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn el_reparto_no_pasa_de_lo_elegido() {
        for mib in [MIB_MIN, MIB_POR_DEFECTO, MIB_MAX] {
            let r = Ajustes { mib, preamp_entero: None }.reparto();
            assert_eq!(r.miniaturas + r.picos_album + r.picos_pista, u64::from(mib) * BYTES_POR_MIB);
        }
        assert_eq!(Ajustes::default().reparto().picos_album, 8 * BYTES_POR_MIB);
        assert_eq!(Ajustes { mib: 0, preamp_entero: None }.saneados().mib, MIB_MIN);
    }

    #[test]
    fn un_ajuste_guardado_a_medias_se_completa() {
        assert_eq!(serde_json::from_str::<Ajustes>("{}").unwrap(), Ajustes::default());
    }
}
