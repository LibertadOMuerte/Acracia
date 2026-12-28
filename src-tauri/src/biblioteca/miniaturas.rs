//! Miniaturas de las portadas para la rejilla, «Otros discos» y la tabla,
//! guardadas en disco. La primera vez se lee la portada entera (que puede
//! pesar megas), se reduce y se guarda; las siguientes, la rejilla recibe unos
//! pocos KB ya reducidos.
//!
//! Cada miniatura se guarda con el nombre de una huella de la pista: su ruta,
//! su tamaño y su fecha, y la fecha de su carpeta (cambia al añadir o quitar
//! una `cover.jpg`). Si algo de eso cambia, la huella es otra y la miniatura
//! se rehace sola. Un archivo vacío quiere decir «no tiene portada».
//!
//! Poda: la fecha de cada miniatura dice cuándo se usó por última vez (se pone
//! al día al leerla, como mucho una vez al día). Al poco de arrancar, y luego
//! una vez al día, se borran las que llevan SIN_USO sin usarse (las de pistas
//! que ya no están, que cambiaron o de una VERSION anterior), los temporales
//! que dejó un cierre a medias y, si aun así la carpeta pasa de su tope (su
//! parte de la caché elegida en Opciones, `cache.rs`; al bajarla se poda ya),
//! las usadas hace más tiempo. Borrar de más no rompe nada: se rehace al pedirla.

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use image::codecs::jpeg::JpegEncoder;

use crate::tiempo::{SEGUNDOS_POR_DIA, SEGUNDOS_POR_HORA};

/// Lado de la miniatura, el mismo con el que la dibuja la interfaz (portadas.js).
pub const LADO_PX: u32 = 224;
/// Calidad JPEG de la miniatura: a este tamaño no se notan los artefactos.
const CALIDAD_JPEG: u8 = 88;
/// Cambia si cambia cómo se hacen las miniaturas, para no usar las viejas.
const VERSION: u64 = 1;
const EXTENSION: &str = "jpg";
const EXTENSION_TEMPORAL: &str = "tmp";
static SIGUIENTE_TEMPORAL: AtomicU64 = AtomicU64::new(0);
/// FNV-1a de 64 bits: una huella estable entre versiones de Rust (la de la
/// biblioteca estándar puede cambiar).
const FNV_BASE: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIMO: u64 = 0x0000_0100_0000_01b3;

const UN_DIA: Duration = Duration::from_secs(SEGUNDOS_POR_DIA as u64);
const UNA_HORA: Duration = Duration::from_secs(SEGUNDOS_POR_HORA as u64);
/// Días sin usarse tras los que una miniatura se borra.
const SIN_USO_DIAS: u32 = 90;
/// Límites de la poda de la aplicación (las pruebas usan otros).
fn limites(tope_bytes: u64) -> Limites {
    Limites { sin_uso: UN_DIA.saturating_mul(SIN_USO_DIAS), tope_bytes, temporal_huerfano: UNA_HORA }
}
/// La fecha de uso se pone al día como mucho una vez en este tiempo, para no
/// escribir en el disco en cada lectura.
const MARCAR_USO_CADA: Duration = UN_DIA;
/// La primera poda espera a que el arranque (biblioteca, rejilla) acabe de leer el disco.
const PODA_TRAS_ARRANCAR: Duration = Duration::from_secs(60);
const PODA_CADA: Duration = UN_DIA;

/// Miniatura de la portada de `pista`: JPEG de LADO_PX × LADO_PX, vacía si no
/// tiene portada. Si la portada no se puede reducir (un formato raro), la
/// devuelve tal cual, sin guardarla, y la interfaz la reduce como antes.
pub fn miniatura(dir: &Path, pista: &Path) -> Vec<u8> {
    let guardada = huella(pista).map(|h| dir.join(format!("{h:016x}.{EXTENSION}")));
    if let Some((ruta, datos)) = guardada.as_deref().and_then(|ruta| Some((ruta, std::fs::read(ruta).ok()?))) {
        marcar_uso(ruta, SystemTime::now());
        return datos;
    }
    let Some((_, original)) = super::portada::leer(pista) else {
        if let Some(ruta) = &guardada {
            guardar(ruta, &[]);
        }
        return Vec::new();
    };
    match reducir(&original) {
        Some(reducida) => {
            if let Some(ruta) = &guardada {
                guardar(ruta, &reducida);
            }
            reducida
        }
        None => original,
    }
}

/// Huella de la pista, o None si no se puede leer su fecha (entonces no se guarda).
fn huella(pista: &Path) -> Option<u64> {
    // Las pistas disco.iso#1, disco.iso#2, etc. comparten archivo y portada.
    let pista = crate::audio::sacd::archivo_real(pista);
    let datos = std::fs::metadata(&pista).ok()?;
    let fecha = |m: &std::fs::Metadata| m.modified().ok()?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_nanos());
    let carpeta = pista.parent().and_then(|c| std::fs::metadata(c).ok()).and_then(|m| fecha(&m)).unwrap_or(0);
    let mut h = FNV_BASE;
    let mut mezclar = |bytes: &[u8]| {
        for b in bytes {
            h = (h ^ u64::from(*b)).wrapping_mul(FNV_PRIMO);
        }
    };
    mezclar(&VERSION.to_le_bytes());
    mezclar(pista.to_string_lossy().as_bytes());
    mezclar(&datos.len().to_le_bytes());
    mezclar(&fecha(&datos)?.to_le_bytes());
    mezclar(&carpeta.to_le_bytes());
    Some(h)
}

/// La portada reducida a un cuadrado de LADO_PX (como la reduce la interfaz:
/// sin recortar), en JPEG.
fn reducir(original: &[u8]) -> Option<Vec<u8>> {
    let imagen = image::load_from_memory(original).ok()?;
    let reducida = imagen.thumbnail_exact(LADO_PX, LADO_PX).to_rgb8();
    let mut salida = Cursor::new(Vec::new());
    JpegEncoder::new_with_quality(&mut salida, CALIDAD_JPEG).encode_image(&reducida).ok()?;
    Some(salida.into_inner())
}

/// Escribe en un temporal y lo renombra: nunca queda una miniatura a medias.
/// Si falla (disco lleno, sin permisos), no pasa nada: se hará la próxima vez.
fn guardar(ruta: &Path, datos: &[u8]) {
    let Some(dir) = ruta.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    // El mapa y la rejilla pueden pedir la misma imagen al mismo tiempo.
    // Cada escritura se hace dueña de su temporal, incluso dentro del mismo proceso.
    let turno = SIGUIENTE_TEMPORAL.fetch_add(1, Ordering::Relaxed);
    let temporal = ruta.with_extension(format!("{}.{turno}.{EXTENSION_TEMPORAL}", std::process::id()));
    let Ok(mut archivo) = std::fs::File::create_new(&temporal) else { return };
    let escrito = archivo.write_all(datos);
    drop(archivo);
    if escrito.is_err() || std::fs::rename(&temporal, ruta).is_err() {
        let _ = std::fs::remove_file(&temporal);
    }
}

/// Pone la fecha de `ahora` a una miniatura que se acaba de usar, si la que
/// tiene es de hace más de MARCAR_USO_CADA. Si falla, la poda la borrará antes
/// de tiempo y se rehará: no pasa nada.
fn marcar_uso(ruta: &Path, ahora: SystemTime) {
    let fecha = std::fs::metadata(ruta).and_then(|m| m.modified());
    // Una fecha en el futuro (reloj cambiado) cuenta como vieja y se corrige.
    let reciente = fecha.is_ok_and(|f| ahora.duration_since(f).is_ok_and(|edad| edad < MARCAR_USO_CADA));
    if !reciente {
        let _ = std::fs::File::options().write(true).open(ruta).and_then(|f| f.set_modified(ahora));
    }
}

/// Hasta dónde puede crecer la carpeta de miniaturas.
struct Limites {
    /// Sin usarse este tiempo, una miniatura se borra.
    sin_uso: Duration,
    /// Por encima de esto se borran las usadas hace más tiempo.
    tope_bytes: u64,
    /// Un temporal más viejo que esto es de un cierre a medias.
    temporal_huerfano: Duration,
}

/// Lo que borró una poda.
#[derive(Debug, Default, PartialEq)]
struct Poda {
    borradas: usize,
    bytes: u64,
}

impl Poda {
    fn borrar(&mut self, ruta: &Path, bytes: u64) -> bool {
        let borrada = std::fs::remove_file(ruta).is_ok();
        if borrada {
            self.borradas += 1;
            self.bytes += bytes;
        }
        borrada
    }
}

/// Poda la carpeta de miniaturas en un hilo aparte: al poco de arrancar y
/// luego una vez al día, mientras el programa siga abierto (también en la
/// bandeja), y cada vez que cambia el tope.
pub fn podar_en_segundo_plano(dir: PathBuf, mut tope_bytes: u64) -> Podadora {
    let (tx, rx) = mpsc::channel();
    let hilo = std::thread::Builder::new().name("poda-miniaturas".into()).spawn(move || {
        let mut espera = PODA_TRAS_ARRANCAR;
        loop {
            match rx.recv_timeout(espera) {
                Ok(nuevo) => tope_bytes = rx.try_iter().last().unwrap_or(nuevo),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            espera = PODA_CADA;
            let poda = podar(&dir, SystemTime::now(), &limites(tope_bytes));
            if poda.borradas > 0 {
                eprintln!("Miniaturas: {} borradas ({} KB).", poda.borradas, poda.bytes / 1024);
            }
        }
    });
    if let Err(e) = hilo {
        eprintln!("No se pudo iniciar la poda de miniaturas: {e}");
    }
    Podadora(tx)
}

/// El hilo de la poda, para cambiarle el tope.
pub struct Podadora(mpsc::Sender<u64>);

impl Podadora {
    pub fn tope(&self, bytes: u64) {
        let _ = self.0.send(bytes);
    }
}

/// Borra de `dir` lo que ya no sirve (ver el comentario del principio).
/// Solo toca sus miniaturas y temporales, nunca otros archivos.
fn podar(dir: &Path, ahora: SystemTime, limites: &Limites) -> Poda {
    let mut poda = Poda::default();
    let Ok(lista) = std::fs::read_dir(dir) else { return poda };
    // (tiempo sin usarse, bytes, ruta) de las que se quedan.
    let mut quedan: Vec<(Duration, u64, PathBuf)> = Vec::new();
    for entrada in lista.flatten() {
        let Ok(datos) = entrada.metadata() else { continue };
        if !datos.is_file() {
            continue;
        }
        let ruta = entrada.path();
        let es_miniatura = match ruta.extension().and_then(|e| e.to_str()) {
            Some(EXTENSION) => true,
            Some(EXTENSION_TEMPORAL) => false,
            _ => continue,
        };
        // Sin fecha legible o con fecha futura, cuenta como recién usada.
        let edad = datos.modified().ok().and_then(|f| ahora.duration_since(f).ok()).unwrap_or_default();
        let limite = if es_miniatura { limites.sin_uso } else { limites.temporal_huerfano };
        if edad > limite {
            poda.borrar(&ruta, datos.len());
        } else if es_miniatura {
            quedan.push((edad, datos.len(), ruta));
        }
    }
    let mut total: u64 = quedan.iter().map(|(_, bytes, _)| bytes).sum();
    if total > limites.tope_bytes {
        // Las usadas hace más tiempo, primero.
        quedan.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, bytes, ruta) in quedan {
            if total <= limites.tope_bytes {
                break;
            }
            if poda.borrar(&ruta, bytes) {
                total -= bytes;
            }
        }
    }
    poda
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use image::{ImageFormat, Rgb, RgbImage};

    fn carpeta(nombre: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("miniaturas-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png(ancho: u32, alto: u32) -> Vec<u8> {
        let img = RgbImage::from_pixel(ancho, alto, Rgb([200, 40, 10]));
        let mut salida = Cursor::new(Vec::new());
        img.write_to(&mut salida, ImageFormat::Png).unwrap();
        salida.into_inner()
    }

    fn archivos(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir).map(|l| l.flatten().map(|e| e.path()).collect()).unwrap_or_default()
    }

    #[test]
    fn reduce_guarda_y_reutiliza() {
        let musica = carpeta("musica");
        let cache = carpeta("cache");
        let pista = musica.join("01.flac");
        std::fs::write(&pista, b"no es audio").unwrap();
        std::fs::write(musica.join("cover.png"), png(900, 600)).unwrap();

        let primera = miniatura(&cache, &pista);
        let img = image::load_from_memory(&primera).unwrap();
        assert_eq!((img.width(), img.height()), (LADO_PX, LADO_PX));
        assert_eq!(image::guess_format(&primera).unwrap(), ImageFormat::Jpeg);
        let guardadas = archivos(&cache);
        assert_eq!(guardadas.len(), 1, "una miniatura y ningún temporal");

        // La segunda vez sale de disco, sin volver a leer la portada.
        std::fs::write(&guardadas[0], b"marca").unwrap();
        assert_eq!(miniatura(&cache, &pista), b"marca");
        std::fs::remove_dir_all(&musica).unwrap();
        std::fs::remove_dir_all(&cache).unwrap();
    }

    #[test]
    fn las_pistas_de_un_iso_comparten_una_miniatura() {
        let musica = carpeta("sacd");
        let cache = carpeta("cache-sacd");
        let iso = musica.join("disco.iso");
        std::fs::write(&iso, b"iso").unwrap();
        std::fs::write(musica.join("folder.png"), png(400, 300)).unwrap();
        let pistas = [1, 2].map(|n| crate::audio::sacd::ruta_virtual(&iso, n));
        let imagenes = std::thread::scope(|s| {
            let trabajos = pistas.each_ref().map(|p| s.spawn(|| miniatura(&cache, p)));
            trabajos.map(|t| t.join().unwrap())
        });
        assert!(!imagenes[0].is_empty());
        assert_eq!(imagenes[0], imagenes[1]);
        let guardadas = archivos(&cache);
        assert_eq!(guardadas.len(), 1);
        assert_eq!(std::fs::read(&guardadas[0]).unwrap(), imagenes[0]);
        std::fs::remove_dir_all(musica).unwrap();
        std::fs::remove_dir_all(cache).unwrap();
    }

    #[test]
    fn sin_portada_se_recuerda_vacia() {
        let musica = carpeta("sin");
        let cache = carpeta("cache-sin");
        let pista = musica.join("01.flac");
        std::fs::write(&pista, b"no es audio").unwrap();
        assert!(miniatura(&cache, &pista).is_empty());
        let guardadas = archivos(&cache);
        assert_eq!(guardadas.len(), 1);
        assert_eq!(std::fs::metadata(&guardadas[0]).unwrap().len(), 0);
        std::fs::remove_dir_all(&musica).unwrap();
        std::fs::remove_dir_all(&cache).unwrap();
    }

    #[test]
    fn la_huella_cambia_si_cambia_la_pista() {
        let musica = carpeta("huella");
        let pista = musica.join("01.flac");
        std::fs::write(&pista, b"uno").unwrap();
        let antes = huella(&pista).unwrap();
        std::fs::write(&pista, b"otro contenido").unwrap();
        assert_ne!(huella(&pista).unwrap(), antes);
        assert_eq!(huella(&musica.join("no-existe.flac")), None);
        std::fs::remove_dir_all(&musica).unwrap();
    }

    /// Archivo de `bytes` bytes usado por última vez hace `edad`.
    fn usado_hace(dir: &Path, nombre: &str, bytes: usize, edad: Duration, ahora: SystemTime) -> PathBuf {
        let ruta = dir.join(nombre);
        std::fs::write(&ruta, vec![0u8; bytes]).unwrap();
        std::fs::File::options().write(true).open(&ruta).unwrap().set_modified(ahora - edad).unwrap();
        ruta
    }

    const PRUEBA: Limites = Limites { sin_uso: UN_DIA, tope_bytes: 1000, temporal_huerfano: UNA_HORA };

    #[test]
    fn la_poda_borra_lo_viejo_y_los_temporales_huerfanos() {
        let cache = carpeta("poda");
        let ahora = SystemTime::now();
        let minuto = Duration::from_secs(60);
        let usada = usado_hace(&cache, "a.jpg", 10, minuto, ahora);
        let vacia_usada = usado_hace(&cache, "b.jpg", 0, minuto, ahora);
        let vieja = usado_hace(&cache, "c.jpg", 10, UN_DIA * 2, ahora);
        let temporal_vivo = usado_hace(&cache, "d.1.0.tmp", 10, minuto, ahora);
        let temporal_huerfano = usado_hace(&cache, "e.1.0.tmp", 10, UNA_HORA * 2, ahora);
        let ajeno = usado_hace(&cache, "leeme.txt", 10, UN_DIA * 400, ahora);

        assert_eq!(podar(&cache, ahora, &PRUEBA), Poda { borradas: 2, bytes: 20 });
        for queda in [&usada, &vacia_usada, &temporal_vivo, &ajeno] {
            assert!(queda.exists(), "{queda:?} debía quedarse");
        }
        assert!(!vieja.exists() && !temporal_huerfano.exists());
        std::fs::remove_dir_all(&cache).unwrap();
    }

    #[test]
    fn por_encima_del_tope_se_van_las_usadas_hace_mas_tiempo() {
        let cache = carpeta("tope");
        let ahora = SystemTime::now();
        let hora = |n: u32| UNA_HORA * n;
        let rutas: Vec<PathBuf> =
            (1..=4).map(|n| usado_hace(&cache, &format!("{n}.jpg"), 400, hora(n), ahora)).collect();

        // 1600 bytes y tope 1000: se van las dos más viejas (4 y 3).
        assert_eq!(podar(&cache, ahora, &PRUEBA), Poda { borradas: 2, bytes: 800 });
        assert!(rutas[0].exists() && rutas[1].exists());
        assert!(!rutas[2].exists() && !rutas[3].exists());
        std::fs::remove_dir_all(&cache).unwrap();
    }

    #[test]
    fn usar_una_miniatura_la_salva_de_la_poda() {
        let musica = carpeta("uso");
        let cache = carpeta("cache-uso");
        let pista = musica.join("01.flac");
        std::fs::write(&pista, b"no es audio").unwrap();
        std::fs::write(musica.join("cover.png"), png(300, 300)).unwrap();
        miniatura(&cache, &pista);
        let guardada = archivos(&cache).remove(0);
        // Hace dos días que nadie la usa: la poda la borraría.
        let ahora = SystemTime::now();
        std::fs::File::options().write(true).open(&guardada).unwrap().set_modified(ahora - UN_DIA * 2).unwrap();

        miniatura(&cache, &pista);
        let sin_tope = Limites { tope_bytes: u64::MAX, ..PRUEBA };
        assert_eq!(podar(&cache, ahora, &sin_tope), Poda::default());
        assert!(guardada.exists());
        std::fs::remove_dir_all(&musica).unwrap();
        std::fs::remove_dir_all(&cache).unwrap();
    }

    #[test]
    fn la_marca_de_uso_no_escribe_en_cada_lectura() {
        let cache = carpeta("marca");
        let ahora = SystemTime::now();
        let hora = Duration::from_secs(SEGUNDOS_POR_HORA as u64);
        let reciente = usado_hace(&cache, "r.jpg", 1, hora, ahora);
        let antes = std::fs::metadata(&reciente).unwrap().modified().unwrap();
        marcar_uso(&reciente, ahora);
        assert_eq!(std::fs::metadata(&reciente).unwrap().modified().unwrap(), antes);
        std::fs::remove_dir_all(&cache).unwrap();
    }

    #[test]
    fn podar_una_carpeta_que_no_existe_no_hace_nada() {
        assert_eq!(podar(Path::new("/no/existe/miniaturas"), SystemTime::now(), &limites(u64::MAX)), Poda::default());
    }

    #[test]
    fn un_formato_que_no_se_reduce_sale_tal_cual() {
        assert_eq!(reducir(b"GIF89a..."), None);
    }
}
