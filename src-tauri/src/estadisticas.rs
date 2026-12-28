//! Estadísticas de escucha para la ventana secreta del logo («acrstat»): cuánto ha sonado música en
//! Acracia, desde cuándo se usa y un número de serie inventado, fijo para cada instalación.
//!
//! No pueden perderse: viven en su propio archivo, fuera de la biblioteca y de la carpeta del programa
//! (`<datos del usuario>/Acracia/escucha.json`), así que sobreviven a las actualizaciones, a un cambio
//! de identificador de la aplicación y a borrar o rehacer la biblioteca. Se escribe entero en un
//! temporal que luego sustituye al bueno, y el bueno anterior queda como copia (`.bak`). Si los dos
//! se estropean, se apartan con otro nombre en vez de borrarlos.
//!
//! El tiempo lo suma el vigía de la sesión (sesion.rs) con el mismo criterio que el historial: solo
//! lo que suena de verdad, sin pausas ni saltos.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::biblioteca::Biblioteca;
use crate::bloquear;

/// Carpeta fija en los datos del usuario, que no depende del identificador de la aplicación.
pub const CARPETA: &str = "Acracia";
const ARCHIVO: &str = "escucha.json";
const EXT_TEMPORAL: &str = "tmp";
const EXT_COPIA: &str = "bak";
const EXT_DANADO: &str = "danado";

/// Número de serie: «ACR-XXXX-XXXX-XXXX», sin 0/O ni 1/I/L, que se confunden.
const PREFIJO_SERIE: &str = "ACR";
const ALFABETO_SERIE: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
const BLOQUES_SERIE: usize = 3;
const LETRAS_POR_BLOQUE: usize = 4;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Estadisticas {
    /// Segundos que ha sonado música.
    pub segundos: f64,
    /// Primer uso, en segundos desde 1970.
    pub primer_uso: i64,
    pub serie: String,
}

fn ahora() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Un número de serie al azar (la semilla de `RandomState` cambia en cada proceso).
fn serie_nueva() -> String {
    let mut h = RandomState::new().build_hasher();
    h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    serie_de(h.finish())
}

fn serie_de(mut semilla: u64) -> String {
    let base = ALFABETO_SERIE.len() as u64;
    let bloques: Vec<String> = (0..BLOQUES_SERIE)
        .map(|_| {
            (0..LETRAS_POR_BLOQUE)
                .map(|_| {
                    let letra = ALFABETO_SERIE[(semilla % base) as usize] as char;
                    semilla /= base;
                    letra
                })
                .collect()
        })
        .collect();
    format!("{PREFIJO_SERIE}-{}", bloques.join("-"))
}

/// La primera vez: lo que ya dice la biblioteca (lo escuchado según el historial, y desde cuándo).
fn desde_biblioteca(b: &Biblioteca) -> Estadisticas {
    let segundos = b.historial_segundos().unwrap_or_else(|e| {
        eprintln!("No se pudo estimar lo escuchado: {e}");
        0.0
    });
    let primera = b.historial_primera().unwrap_or(None);
    let primer_uso = [primera, b.creada(), Some(ahora())].into_iter().flatten().min().unwrap_or_default();
    Estadisticas { segundos, primer_uso, serie: serie_nueva() }
}

fn con_extension(ruta: &Path, ext: &str) -> PathBuf {
    let mut nombre = ruta.as_os_str().to_owned();
    nombre.push(".");
    nombre.push(ext);
    PathBuf::from(nombre)
}

fn leer(ruta: &Path) -> Option<Estadisticas> {
    serde_json::from_str(&std::fs::read_to_string(ruta).ok()?).ok()
}

pub struct Registro {
    ruta: PathBuf,
    datos: Mutex<Estadisticas>,
    /// Lo sumado desde la última vez que se guardó.
    pendiente: Mutex<bool>,
}

impl Registro {
    /// Lee el registro de `carpeta`; si no hay, lo crea con lo que diga la biblioteca.
    pub fn abrir(carpeta: &Path, b: &Biblioteca) -> Self {
        let ruta = carpeta.join(ARCHIVO);
        let copia = con_extension(&ruta, EXT_COPIA);
        let datos = match leer(&ruta).or_else(|| leer(&copia)) {
            Some(datos) => datos,
            None => {
                for estropeado in [&ruta, &copia] {
                    if estropeado.exists() {
                        let apartado = con_extension(estropeado, &format!("{EXT_DANADO}-{}", ahora()));
                        if let Err(e) = std::fs::rename(estropeado, &apartado) {
                            eprintln!("No se pudo apartar {}: {e}", estropeado.display());
                        }
                    }
                }
                let nuevas = desde_biblioteca(b);
                if let Err(e) = escribir(&ruta, &nuevas) {
                    eprintln!("No se pudieron guardar las estadísticas de escucha: {e}");
                }
                nuevas
            }
        };
        Self { ruta, datos: Mutex::new(datos), pendiente: Mutex::new(false) }
    }

    pub fn datos(&self) -> Estadisticas {
        bloquear(&self.datos).clone()
    }

    /// Suma `segundos` de música que ha sonado (en memoria: la ventana lo ve al momento).
    pub fn sumar(&self, segundos: f64) {
        if segundos > 0.0 {
            bloquear(&self.datos).segundos += segundos;
            *bloquear(&self.pendiente) = true;
        }
    }

    /// Guarda lo sumado, si hay algo. Si falla, sigue pendiente para la próxima vez.
    pub fn guardar(&self) -> std::io::Result<()> {
        let mut pendiente = bloquear(&self.pendiente);
        if *pendiente {
            escribir(&self.ruta, &self.datos())?;
            *pendiente = false;
        }
        Ok(())
    }
}

/// Escribe en un temporal y lo pone en su sitio; el archivo bueno anterior queda como copia.
fn escribir(ruta: &Path, datos: &Estadisticas) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(carpeta) = ruta.parent() {
        std::fs::create_dir_all(carpeta)?;
    }
    let temporal = con_extension(ruta, EXT_TEMPORAL);
    {
        let mut f = std::fs::File::create(&temporal)?;
        f.write_all(serde_json::to_string_pretty(datos).map_err(std::io::Error::other)?.as_bytes())?;
        f.sync_all()?;
    }
    if leer(ruta).is_some() {
        std::fs::copy(ruta, con_extension(ruta, EXT_COPIA))?;
    }
    std::fs::rename(&temporal, ruta)
}

#[tauri::command]
pub fn estadisticas_escucha(registro: State<'_, Arc<Registro>>) -> Estadisticas {
    registro.datos()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn carpeta(nombre: &str) -> PathBuf {
        let c = std::env::temp_dir().join(format!("acracia-estadisticas-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&c);
        c
    }

    fn biblioteca_con_historial() -> Biblioteca {
        let b = Biblioteca::abrir(Path::new(":memory:")).unwrap();
        b.prueba_pista("/m/a.flac", 200.0);
        b.historial_apuntar("/m/a.flac", 1_000).unwrap();
        b.historial_apuntar("/m/a.flac", 2_000).unwrap();
        b.historial_apuntar("/m/fuera.flac", 500).unwrap();
        b
    }

    #[test]
    fn la_serie_tiene_su_forma_y_no_cambia() {
        let s = serie_de(0x1234_5678_9abc_def0);
        assert_eq!(s.len(), PREFIJO_SERIE.len() + BLOQUES_SERIE * (LETRAS_POR_BLOQUE + 1));
        assert!(s.starts_with("ACR-"));
        assert!(s[PREFIJO_SERIE.len() + 1..]
            .split('-')
            .all(|b| b.len() == LETRAS_POR_BLOQUE && b.bytes().all(|c| ALFABETO_SERIE.contains(&c))));
        assert_eq!(s, serie_de(0x1234_5678_9abc_def0));
        assert_ne!(s, serie_de(1));
    }

    #[test]
    fn empieza_con_el_historial_y_sobrevive_a_otra_biblioteca() {
        let c = carpeta("sobrevive");
        let r = Registro::abrir(&c, &biblioteca_con_historial());
        let e = r.datos();
        assert_eq!(e.segundos, 400.0);
        assert_eq!(e.primer_uso, 500);
        r.sumar(30.5);
        r.sumar(-3.0);
        r.guardar().unwrap();
        // Biblioteca nueva y vacía (rehecha, otro identificador…): lo guardado no cambia.
        let otra = Registro::abrir(&c, &Biblioteca::abrir(Path::new(":memory:")).unwrap());
        assert_eq!(otra.datos(), Estadisticas { segundos: 430.5, ..e });
        let _ = std::fs::remove_dir_all(&c);
    }

    #[test]
    fn si_el_bueno_se_estropea_sirve_la_copia_y_nada_se_borra() {
        let c = carpeta("copia");
        let r = Registro::abrir(&c, &biblioteca_con_historial());
        r.sumar(10.0);
        r.guardar().unwrap();
        r.sumar(10.0);
        r.guardar().unwrap();
        let ruta = c.join(ARCHIVO);
        std::fs::write(&ruta, "{ roto").unwrap();
        let e = Registro::abrir(&c, &Biblioteca::abrir(Path::new(":memory:")).unwrap()).datos();
        assert_eq!(e.segundos, 410.0, "la copia va un paso por detrás");
        // Los dos rotos: se apartan con otro nombre y se empieza de nuevo.
        std::fs::write(&ruta, "{ roto").unwrap();
        std::fs::write(con_extension(&ruta, EXT_COPIA), "{ roto").unwrap();
        let nueva = Registro::abrir(&c, &Biblioteca::abrir(Path::new(":memory:")).unwrap()).datos();
        assert_eq!(nueva.segundos, 0.0);
        let apartados = std::fs::read_dir(&c).unwrap().flatten().filter(|f| f.file_name().to_string_lossy().contains(EXT_DANADO)).count();
        assert_eq!(apartados, 2);
        let _ = std::fs::remove_dir_all(&c);
    }
}
