//! Preamp automático por álbum (Opciones › Ecualizador › «Igual en todo el
//! álbum», encendida por defecto).
//!
//! Con «Automático», el preamp del PEQ deja el pico real de cada pista, ya
//! ecualizada, en −1 dBTP (`pico.rs`): cada pista lleva el suyo y el volumen
//! salta de una a otra. Por álbum, todas llevan el de la más fuerte (el pico
//! del álbum es el mayor de sus pistas, como el `ALBUM_PEAK` de ReplayGain en
//! foobar2000, loudgain o mpd): dentro de un disco el volumen no se mueve y
//! ninguna pista pasa de −1 dBTP.
//!
//! - **Qué es un álbum** (`Albumes`): lo dice la biblioteca (el mismo nombre
//!   de álbum en la misma carpeta; CD1, Disco 2… cuentan como la del disco).
//! - **Tabla** (`Tabla`): el pico depende de la EQ, así que se guarda por
//!   álbum y firma del PEQ (`pico::firma_cadena`), con un sello del contenido
//!   del álbum (rutas y fechas de sus pistas): si cambia una pista, el valor
//!   caduca. En memoria es un `HashMap`: consultarlo al empezar una pista no
//!   toca el disco. En memoria solo está la EQ de ahora: las otras se leen
//!   del archivo al volver a ellas (cuando la EQ lleva `REPOSO_EQ` quieta,
//!   para no leerlo a cada paso de un arrastre). En disco,
//!   `picos_albumes.bin`: registros fijos de `BYTES_REGISTRO` bytes que solo
//!   se añaden al final (un álbum medido, un registro) y que se reescriben
//!   solo para limpiar.
//! - **Medida** (`Repaso`, hilo propio): el álbum que suena, delante; el
//!   resto de la biblioteca, álbum a álbum, cuando la EQ lleva un rato
//!   quieta. Cuánto procesador usa cada cosa, con qué prioridad y cuándo se
//!   para lo dice `carga.rs` (Opciones › «Uso del procesador»). El motor
//!   solo pide y consulta: nunca espera a la medida de un álbum.
//! - **Limpieza**: al abrir la tabla y cada vez que cambia la biblioteca se
//!   olvidan los álbumes que ya no están o cambiaron, los registros repetidos
//!   y las EQ más antiguas (quedan las `FIRMAS_MAX` últimas y la de ahora); el
//!   archivo se reescribe solo si hay algo que quitar.
//! - **Límite** (`Limite`, la parte del archivo en la caché elegida en
//!   Opciones, `cache.rs`): si no cabe todo, se guardan antes los álbumes que
//!   más se escuchan (`Orden`). El repaso va en ese mismo orden y solo mide
//!   los que se van a quedar, así que nunca mide un álbum para olvidarlo
//!   luego. Lo que se escucha cada día cuenta en cuanto se apunta en el
//!   historial: el archivo va cambiando con los gustos. Si los de la EQ de
//!   ahora no caben, se avisa (`NoCabe`) para que se elija.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::cadena::Ajustes;
use super::carga::{self, Plan, Trabajo};
use super::peq::{self, Config};
use super::pico;

/// Archivo de la tabla, junto a los picos de pista.
pub const ARCHIVO: &str = "picos_albumes.bin";
/// Cabecera del archivo: formato y versión.
const CABECERA: &[u8; 8] = b"ACRALB01";
/// Un registro: álbum, firma del PEQ y sello (u64) y pico real (f64), en
/// little-endian.
const BYTES_CAMPO: usize = 8;
const CAMPOS_REGISTRO: usize = 4;
const BYTES_REGISTRO: usize = BYTES_CAMPO * CAMPOS_REGISTRO;
/// EQ distintas cuyos picos se guardan (las más recientes, y la de ahora).
const FIRMAS_MAX: usize = 16;
/// Al llegar al límite se quita de más esta parte (1/16), para no reescribir
/// el archivo con cada álbum.
const PARTE_HOLGURA: usize = 16;
/// Un álbum con más pistas (una caja entera, una carpeta de sueltas) va
/// pista a pista: medirlo entero no compensa.
const PISTAS_POR_ALBUM_MAX: usize = 100;
/// La EQ quieta este rato antes de leer del archivo los picos de la nueva.
const REPOSO_EQ: Duration = Duration::from_millis(400);
/// Cada cuánto se mira, en pausa (`carga::esperar`), si se puede seguir, y
/// trozos en que se duerme un descanso (para cortarlo enseguida).
const SONDEO_PAUSA: Duration = Duration::from_secs(2);
const TROZO_DESCANSO: Duration = Duration::from_millis(50);
/// Núcleos elegidos en Opciones guardados en `Compartido::nucleos`.
const NUCLEOS_AUTOMATICO: usize = 0;
/// Álbumes en espera con prioridad: el que suena y el siguiente de la cola.
const PEDIDOS_MAX: usize = 2;
/// FNV-1a de 64 bits: identificadores que no cambian entre versiones del
/// programa (el `Hasher` de la biblioteca estándar no lo garantiza).
const FNV_BASE: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIMO: u64 = 0x0000_0100_0000_01b3;
/// Álbum de una ruta que está en la biblioteca pero no se mide por álbum.
const SIN_ALBUM: u32 = u32::MAX;

fn fnv(h: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *h ^= *b as u64;
        *h = h.wrapping_mul(FNV_PRIMO);
    }
}

/// Un álbum de la biblioteca.
#[derive(Debug, Clone)]
pub struct Album {
    /// De su clave (nombre y carpeta): el mismo disco tiene el mismo en
    /// otra sesión.
    pub id: u64,
    /// De sus pistas (rutas y fechas): cambia si se añade, quita o
    /// modifica alguna.
    pub sello: u64,
    pistas: Vec<u32>,
}

/// Las pistas de la biblioteca y sus álbumes.
#[derive(Debug, Default)]
pub struct Albumes {
    /// Todas las rutas de la biblioteca, ordenadas por sus bytes (búsqueda
    /// binaria, una sola copia de cada ruta).
    rutas: Vec<PathBuf>,
    /// Fecha de modificación de cada ruta según la biblioteca (segundos).
    mtimes: Vec<i64>,
    /// Álbum de cada ruta (`SIN_ALBUM` si no se mide por álbum).
    album_de: Vec<u32>,
    albumes: Vec<Album>,
    /// Sello de cada álbum por su id.
    sellos: HashMap<u64, u64>,
    /// Escuchas de cada álbum (por su id) en el historial.
    escuchas: HashMap<u64, u32>,
}

impl Albumes {
    /// `grupos`: la clave de cada álbum y sus pistas (ruta y fecha de
    /// modificación en segundos).
    pub fn nuevo(grupos: impl IntoIterator<Item = (String, Vec<(String, i64)>)>) -> Self {
        let mut pistas: Vec<(PathBuf, i64, u32)> = Vec::new();
        let mut albumes = Vec::new();
        for (clave, mut miembros) in grupos {
            if miembros.is_empty() {
                continue;
            }
            let indice = if miembros.len() > PISTAS_POR_ALBUM_MAX {
                SIN_ALBUM
            } else {
                miembros.sort();
                let mut sello = FNV_BASE;
                for (ruta, mtime) in &miembros {
                    fnv(&mut sello, ruta.as_bytes());
                    fnv(&mut sello, &mtime.to_le_bytes());
                }
                let mut id = FNV_BASE;
                fnv(&mut id, clave.as_bytes());
                albumes.push(Album { id, sello, pistas: Vec::new() });
                (albumes.len() - 1) as u32
            };
            pistas.extend(miembros.into_iter().map(|(r, m)| (PathBuf::from(r), m, indice)));
        }
        pistas.sort_by(|a, b| a.0.as_os_str().cmp(b.0.as_os_str()));
        let mut a = Albumes { albumes, ..Default::default() };
        for (i, (ruta, mtime, album)) in pistas.into_iter().enumerate() {
            if let Some(al) = a.albumes.get_mut(album as usize) {
                al.pistas.push(i as u32);
            }
            a.rutas.push(ruta);
            a.mtimes.push(mtime);
            a.album_de.push(album);
        }
        a.sellos = a.albumes.iter().map(|al| (al.id, al.sello)).collect();
        a
    }

    /// Con las veces que se escuchó cada pista.
    pub fn con_escuchas(mut self, pistas: impl IntoIterator<Item = (PathBuf, u32)>) -> Self {
        for (ruta, veces) in pistas {
            if let Some(id) = self.album(&ruta).map(|a| a.id) {
                *self.escuchas.entry(id).or_default() += veces;
            }
        }
        self
    }

    fn posicion(&self, ruta: &Path) -> Option<usize> {
        self.rutas.binary_search_by(|r| r.as_os_str().cmp(ruta.as_os_str())).ok()
    }

    /// Álbum de la pista, si es de la biblioteca y se mide por álbum.
    pub fn album(&self, ruta: &Path) -> Option<&Album> {
        self.albumes.get(*self.album_de.get(self.posicion(ruta)?)? as usize)
    }

    /// Fecha de modificación (segundos) que tiene la biblioteca de la pista.
    pub fn mtime(&self, ruta: &Path) -> Option<i64> {
        self.mtimes.get(self.posicion(ruta)?).copied()
    }

    /// Las pistas de un álbum.
    pub fn rutas<'a>(&'a self, album: &'a Album) -> impl Iterator<Item = &'a Path> + 'a {
        album.pistas.iter().map(|&i| self.rutas[i as usize].as_path())
    }

    /// ¿Sigue en la biblioteca ese álbum, con las mismas pistas?
    fn vigente(&self, id: u64, sello: u64) -> bool {
        self.sellos.get(&id) == Some(&sello)
    }

    /// Sin pistas (biblioteca vacía o aún sin leer): no sirve para limpiar.
    pub fn is_empty(&self) -> bool {
        self.rutas.is_empty()
    }
}

/// Cuánto puede ocupar el archivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limite {
    pub bytes: u64,
    /// Qué hacer si los álbumes de la EQ de ahora no caben: guardarlos todos
    /// aun así, solo los que caben, o sin decidir (como «solo los que caben»,
    /// y se avisa).
    pub entero: Option<bool>,
}

impl Default for Limite {
    fn default() -> Self {
        Limite { bytes: u64::MAX, entero: None }
    }
}

impl Limite {
    fn registros(&self) -> usize {
        (self.bytes.saturating_sub(CABECERA.len() as u64) / BYTES_REGISTRO as u64) as usize
    }

    fn entero(&self) -> bool {
        self.entero == Some(true)
    }
}

/// Los álbumes de la biblioteca no caben en la parte del archivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct NoCabe {
    pub albumes: usize,
    /// Lo que ocuparía el archivo con todos, y lo que puede ocupar.
    pub bytes: u64,
    pub limite: u64,
}

/// Los álbumes de la biblioteca, del que antes se guarda al que menos: los
/// más escuchados y, entre los demás, los de archivos más nuevos.
#[derive(Debug, Default)]
struct Orden {
    /// Índices en `Albumes::albumes`.
    indices: Vec<usize>,
    /// Puesto de cada álbum por su id.
    puestos: HashMap<u64, usize>,
    /// Los primeros, que se han escuchado alguna vez.
    escuchados: usize,
}

impl Orden {
    fn nuevo(albumes: &Albumes, escuchas: &HashMap<u64, u32>) -> Self {
        let veces = |i: usize| escuchas.get(&albumes.albumes[i].id).copied().unwrap_or(0);
        let fecha = |i: usize| albumes.albumes[i].pistas.iter().map(|&p| albumes.mtimes[p as usize]).max();
        let mut indices: Vec<usize> = (0..albumes.albumes.len()).collect();
        indices.sort_by_cached_key(|&i| std::cmp::Reverse((veces(i), fecha(i), albumes.albumes[i].id)));
        Orden {
            puestos: indices.iter().enumerate().map(|(p, &i)| (albumes.albumes[i].id, p)).collect(),
            escuchados: indices.iter().take_while(|&&i| veces(i) > 0).count(),
            indices,
        }
    }

    /// Qué registro se guarda antes (el menor): lo escuchado con cualquier
    /// EQ y luego lo demás, de la EQ más reciente a la más antigua. Con
    /// `entero`, todos los de la EQ de ahora (`eq` 0) delante.
    fn clave(&self, puesto: usize, eq: usize, entero: bool) -> (bool, bool, usize, usize) {
        let escuchado = puesto < self.escuchados;
        (!(entero && eq == 0), !escuchado, if escuchado { puesto } else { eq }, if escuchado { eq } else { puesto })
    }

    /// Cuántos álbumes de la EQ de ahora (los primeros) se guardan, con los
    /// registros de otras EQ de `otros` (puesto y EQ) en el archivo.
    fn caben(&self, otros: impl Iterator<Item = (usize, usize)>, limite: Limite) -> usize {
        let todos = self.indices.len();
        let mut claves: Vec<_> = otros.map(|(p, eq)| self.clave(p, eq, false)).collect();
        if limite.entero() || todos + claves.len() < limite.registros() {
            return todos;
        }
        claves.sort_unstable();
        let max = sin_holgura(limite.registros());
        let mut delante = 0;
        for puesto in 0..todos {
            let clave = self.clave(puesto, 0, false);
            while claves.get(delante).is_some_and(|c| *c < clave) {
                delante += 1;
            }
            if puesto + delante >= max {
                return puesto;
            }
        }
        todos
    }
}

/// Los registros que quedan al recortar un archivo que llegó a `max`.
fn sin_holgura(max: usize) -> usize {
    max.saturating_sub((max / PARTE_HOLGURA).max(1))
}

/// Un pico guardado.
#[derive(Debug, Clone, Copy)]
struct Entrada {
    sello: u64,
    pico_db: f64,
}

/// Picos de álbum de una EQ, la de ahora (`firma`), por álbum.
#[derive(Debug, Default)]
struct Tabla {
    firma: Option<u64>,
    entradas: HashMap<u64, Entrada>,
}

impl Tabla {
    fn pico(&self, id: u64, firma: u64, sello: u64) -> Option<f64> {
        if self.firma != Some(firma) {
            return None;
        }
        self.entradas.get(&id).filter(|e| e.sello == sello).map(|e| e.pico_db)
    }

    /// Solo si es de su EQ (las demás van solo al archivo).
    fn poner(&mut self, r: Registro) {
        if self.firma == Some(r.firma) {
            self.entradas.insert(r.id, Entrada { sello: r.sello, pico_db: r.pico_db });
        }
    }

    /// Los picos de `firma` del archivo (de cada álbum, el último).
    fn leer(datos: &[u8], firma: Option<u64>) -> Self {
        let mut t = Tabla { firma, ..Default::default() };
        for r in registros(datos) {
            t.poner(r);
        }
        t
    }
}

/// Un registro del archivo.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Registro {
    id: u64,
    firma: u64,
    sello: u64,
    pico_db: f64,
}

impl Registro {
    fn de(bytes: &[u8]) -> Self {
        let campo = |i: usize| {
            let mut b = [0u8; BYTES_CAMPO];
            b.copy_from_slice(&bytes[i * BYTES_CAMPO..(i + 1) * BYTES_CAMPO]);
            u64::from_le_bytes(b)
        };
        Registro { id: campo(0), firma: campo(1), sello: campo(2), pico_db: f64::from_bits(campo(3)) }
    }

    fn bytes(&self) -> [u8; BYTES_REGISTRO] {
        let mut r = [0u8; BYTES_REGISTRO];
        for (i, v) in [self.id, self.firma, self.sello, self.pico_db.to_bits()].into_iter().enumerate() {
            r[i * BYTES_CAMPO..(i + 1) * BYTES_CAMPO].copy_from_slice(&v.to_le_bytes());
        }
        r
    }
}

/// Registros del archivo en el orden en que se guardaron (los que no
/// tienen un pico válido no cuentan). Sin la cabecera, ninguno.
fn registros(datos: &[u8]) -> impl Iterator<Item = Registro> + '_ {
    datos
        .strip_prefix(CABECERA.as_slice())
        .unwrap_or_default()
        .chunks_exact(BYTES_REGISTRO)
        .map(Registro::de)
        .filter(|r| r.pico_db.is_finite())
}

/// El archivo limpio: sin repetidos (vale el último), sin los álbumes que ya
/// no están en la biblioteca o cambiaron (si se sabe cuáles hay) y solo con
/// las `FIRMAS_MAX` EQ usadas más recientemente (la de ahora nunca sale).
/// Si aun así pasa de `limite`, se quedan los que van antes en `orden`.
/// `None`: no hay nada que quitar. Un archivo sin la cabecera de esta
/// versión o que acaba en un registro a medias se rehace.
fn limpio(datos: &[u8], albumes: Option<&Albumes>, firma_actual: Option<u64>, orden: &Orden, limite: Limite) -> Option<Vec<u8>> {
    if datos.is_empty() {
        return None;
    }
    let cuerpo = datos.strip_prefix(CABECERA.as_slice());
    let sano = cuerpo.is_some_and(|c| c.len() % BYTES_REGISTRO == 0);
    let todos: Vec<Registro> = registros(datos).collect();
    let mut eqs = eqs_recientes(&todos, firma_actual);
    eqs.retain(|_, eq| *eq < FIRMAS_MAX);
    let biblioteca = albumes.filter(|a| !a.is_empty());
    let mut vistos = HashSet::new();
    let mut limpios: Vec<Registro> = todos
        .iter()
        .rev()
        .filter(|r| eqs.contains_key(&r.firma) && biblioteca.is_none_or(|a| a.vigente(r.id, r.sello)) && vistos.insert((r.id, r.firma)))
        .copied()
        .collect();
    // Sin la biblioteca no se sabe qué se escucha: se espera a tenerla.
    let max = limite.registros();
    if biblioteca.is_some() && !limpios.is_empty() {
        let clave = |r: &Registro| {
            let puesto = orden.puestos.get(&r.id).copied().unwrap_or(usize::MAX);
            let eq = if Some(r.firma) == firma_actual { 0 } else { 1 + eqs[&r.firma] };
            orden.clave(puesto, eq, limite.entero())
        };
        // Los de la EQ de ahora que se guardan enteros no cuentan.
        let aparte = if limite.entero() { limpios.iter().filter(|r| Some(r.firma) == firma_actual).count() } else { 0 };
        if limpios.len() - aparte >= max {
            let mut claves: Vec<_> = limpios.iter().map(clave).collect();
            claves.sort_unstable();
            let corte = claves[aparte + sin_holgura(max)];
            limpios.retain(|r| clave(r) < corte);
        }
    }
    if sano && cuerpo.is_some_and(|c| c.len() == limpios.len() * BYTES_REGISTRO) {
        return None;
    }
    limpios.reverse();
    let mut nuevo = Vec::with_capacity(CABECERA.len() + limpios.len() * BYTES_REGISTRO);
    nuevo.extend_from_slice(CABECERA);
    for r in limpios {
        nuevo.extend_from_slice(&r.bytes());
    }
    Some(nuevo)
}

/// Las EQ de los registros, de la usada más recientemente (0) a la más
/// antigua. La de ahora va siempre la primera.
fn eqs_recientes(registros: &[Registro], firma_actual: Option<u64>) -> HashMap<u64, usize> {
    let mut ultima: HashMap<u64, usize> = HashMap::new();
    for (i, r) in registros.iter().enumerate() {
        ultima.insert(r.firma, i);
    }
    let mut firmas: Vec<(u64, usize)> = ultima.into_iter().collect();
    firmas.sort_by_key(|&(f, i)| std::cmp::Reverse(if Some(f) == firma_actual { usize::MAX } else { i }));
    firmas.into_iter().enumerate().map(|(eq, (f, _))| (f, eq)).collect()
}

/// Con qué se mide: la EQ de ahora (sin su preamp) y la cadena de la salida.
#[derive(Debug, Clone)]
pub struct Objetivo {
    /// `pico::firma_cadena` de los dos.
    pub firma: u64,
    pub config: Config,
    pub cadena: Option<Ajustes>,
}

/// Un álbum que medir ya.
struct Pedido {
    id: u64,
    sello: u64,
    /// Las pistas que faltan.
    rutas: Vec<PathBuf>,
    /// Mayor pico de las que ya estaban medidas (caché de pistas).
    piso_db: f64,
    objetivo: Objetivo,
}

enum Encargo {
    Abrir(PathBuf),
    Albumes(Arc<Albumes>),
    Eq(Option<u64>),
    Medir { pedido: Pedido, urgente: bool },
    Repasar(Option<Objetivo>),
    Limite(Limite),
    /// Se escuchó una pista de este álbum.
    Escuchado(u64),
}

/// Lo que comparten el motor y el hilo de las medidas.
#[derive(Default)]
struct Compartido {
    tabla: RwLock<Tabla>,
    /// Sube con cada pico de álbum nuevo: el motor solo vuelve a mirar la
    /// tabla cuando cambia.
    version: AtomicU64,
    /// Cortan lo que se esté midiendo: el álbum con prioridad (llega otro
    /// que suena) y el repaso de fondo (llega cualquier encargo).
    cortar_album: AtomicBool,
    cortar_fondo: AtomicBool,
    /// Núcleos elegidos en Opciones (`NUCLEOS_AUTOMATICO`: automático).
    nucleos: AtomicUsize,
    no_cabe: Mutex<Option<NoCabe>>,
}

impl Compartido {
    fn tabla(&self) -> std::sync::RwLockReadGuard<'_, Tabla> {
        self.tabla.read().unwrap_or_else(|e| e.into_inner())
    }

    fn tabla_mut(&self) -> std::sync::RwLockWriteGuard<'_, Tabla> {
        self.tabla.write().unwrap_or_else(|e| e.into_inner())
    }

    fn plan(&self, trabajo: Trabajo) -> Plan {
        let n = self.nucleos.load(Ordering::Relaxed);
        carga::plan((n != NUCLEOS_AUTOMATICO).then_some(n), trabajo, carga::nucleos())
    }
}

/// Lo que mide el preamp por álbum. Lo usa el hilo del motor.
pub struct Repaso {
    tx: Sender<Encargo>,
    compartido: Arc<Compartido>,
    albumes: Option<Arc<Albumes>>,
    /// Último álbum pedido (id, firma): no se corta su medida para volver a
    /// pedir lo mismo (lo pide la biblioteca al elegirlo y luego el motor al
    /// ponerlo).
    ultimo: Option<(u64, u64)>,
    /// Firma del repaso de fondo pedido (`None`: parado).
    repasando: Option<u64>,
    /// La EQ de ahora, la que está en memoria (`None`: ninguna).
    eq: Option<u64>,
}

impl Default for Repaso {
    fn default() -> Self {
        Self::new()
    }
}

impl Repaso {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let compartido = Arc::new(Compartido::default());
        let c = compartido.clone();
        let _ = std::thread::Builder::new().name("picos-album".into()).spawn(move || trabajar(rx, c));
        Repaso { tx, compartido, albumes: None, ultimo: None, repasando: None, eq: None }
    }

    /// Lee la tabla guardada (en su hilo: el motor no espera).
    pub fn abrir(&self, archivo: PathBuf) {
        let _ = self.tx.send(Encargo::Abrir(archivo));
    }

    /// La biblioteca cambió (o se acaba de leer).
    pub fn albumes(&mut self, albumes: Arc<Albumes>) {
        self.albumes = Some(albumes.clone());
        self.ultimo = None;
        let _ = self.tx.send(Encargo::Albumes(albumes));
        self.compartido.cortar_fondo.store(true, Ordering::Relaxed);
    }

    /// La EQ de ahora (`None`: sin preamp por álbum). La tabla en memoria
    /// pasa a ser la suya, leída del archivo en el hilo cuando se queda
    /// quieta.
    pub fn eq(&mut self, firma: Option<u64>) {
        if firma != self.eq {
            self.eq = firma;
            let _ = self.tx.send(Encargo::Eq(firma));
        }
    }

    /// Firma de la EQ de ahora (la última que se dio a `eq`).
    pub fn firma_eq(&self) -> Option<u64> {
        self.eq
    }

    /// Núcleos para medir elegidos en Opciones (`None`: automático). Vale
    /// desde el siguiente álbum.
    pub fn uso(&self, nucleos: Option<u16>) {
        let n = nucleos.map_or(NUCLEOS_AUTOMATICO, |n| usize::from(n).max(1));
        self.compartido.nucleos.store(n, Ordering::Relaxed);
    }

    /// Cuánto puede ocupar el archivo.
    pub fn limitar(&self, limite: Limite) {
        let _ = self.tx.send(Encargo::Limite(limite));
        self.compartido.cortar_fondo.store(true, Ordering::Relaxed);
    }

    /// Se escuchó `ruta` (ya está en el historial).
    pub fn escuchada(&self, ruta: &Path) {
        if let Some(a) = self.albumes.as_ref().and_then(|a| a.album(ruta)) {
            let _ = self.tx.send(Encargo::Escuchado(a.id));
        }
    }

    /// Los álbumes de la EQ de ahora no caben y no se ha dicho qué hacer.
    /// Cambia con `version`.
    pub fn no_cabe(&self) -> Option<NoCabe> {
        *self.compartido.no_cabe.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn biblioteca(&self) -> Option<&Albumes> {
        self.albumes.as_deref()
    }

    /// Cambia cada vez que se guarda un pico de álbum.
    pub fn version(&self) -> u64 {
        self.compartido.version.load(Ordering::Acquire)
    }

    /// Pico real del álbum de `ruta` con la EQ de `firma`, si ya se midió
    /// entero con estas mismas pistas.
    pub fn pico(&self, ruta: &Path, firma: u64) -> Option<f64> {
        let a = self.albumes.as_ref()?.album(ruta)?;
        self.compartido.tabla().pico(a.id, firma, a.sello)
    }

    /// ¿Las dos pistas son del mismo álbum?
    pub fn mismo_album(&self, a: &Path, b: &Path) -> bool {
        let Some(al) = &self.albumes else { return false };
        matches!((al.album(a), al.album(b)), (Some(x), Some(y)) if x.id == y.id)
    }

    /// Pide medir el álbum de `ruta` con `objetivo`. `conocido`: el pico ya
    /// medido de una pista (caché de pistas). `urgente`: el álbum que suena,
    /// que pasa delante y corta la medida de otro; si no, va detrás.
    pub fn medir(&mut self, ruta: &Path, objetivo: &Objetivo, mut conocido: impl FnMut(&Path) -> Option<f64>, urgente: bool) {
        let Some(albumes) = self.albumes.clone() else { return };
        let Some(album) = albumes.album(ruta) else { return };
        let clave = (album.id, objetivo.firma);
        let repetido = self.ultimo == Some(clave);
        if (repetido && !urgente) || self.compartido.tabla().pico(album.id, objetivo.firma, album.sello).is_some() {
            return;
        }
        self.ultimo = Some(clave);
        let mut piso_db = f64::NEG_INFINITY;
        let mut rutas = Vec::new();
        for r in albumes.rutas(album) {
            match conocido(r) {
                Some(p) => piso_db = piso_db.max(p),
                None => rutas.push(r.to_path_buf()),
            }
        }
        // El que suena pasa delante y corta lo que se esté midiendo, salvo
        // que sea él mismo.
        if urgente && !repetido {
            self.compartido.cortar_album.store(true, Ordering::Relaxed);
        }
        let pedido = Pedido { id: album.id, sello: album.sello, rutas, piso_db, objetivo: objetivo.clone() };
        let _ = self.tx.send(Encargo::Medir { pedido, urgente });
        self.compartido.cortar_fondo.store(true, Ordering::Relaxed);
    }

    /// Repaso de fondo de toda la biblioteca con `objetivo` (`None`: parar).
    pub fn repasar(&mut self, objetivo: Option<Objetivo>) {
        let firma = objetivo.as_ref().map(|o| o.firma);
        if firma == self.repasando {
            return;
        }
        self.repasando = firma;
        let _ = self.tx.send(Encargo::Repasar(objetivo));
        self.compartido.cortar_fondo.store(true, Ordering::Relaxed);
    }

    /// Firma del repaso de fondo en marcha.
    pub fn repasando(&self) -> Option<u64> {
        self.repasando
    }
}

/// Resultado de medir un álbum: su pico (`None` si no se pudo leer ninguna
/// pista) o `Err` si se cortó.
type Medida = Result<Option<f64>, ()>;

/// Una pista con el pico de lo ya medido del álbum de piso. Un error que
/// no es el corte (pista que no se puede leer: tampoco sonará) no cuenta.
fn medir_pista(ruta: &Path, o: &Objetivo, piso_db: f64, cortar: &AtomicBool) -> Result<Option<f64>, ()> {
    match pico::pico_para_album(ruta, &o.config, o.cadena, piso_db, cortar) {
        Ok(p) => Ok(Some(p)),
        Err(_) if cortar.load(Ordering::Relaxed) => Err(()),
        Err(e) => {
            eprintln!("pico del álbum: {}: {e}", ruta.display());
            Ok(None)
        }
    }
}

/// Duerme `d` a trozos. `false`: se cortó.
fn dormir(d: Duration, cortar: &AtomicBool) -> bool {
    let hasta = Instant::now() + d;
    while let Some(falta) = hasta.checked_duration_since(Instant::now()).filter(|f| !f.is_zero()) {
        if cortar.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(falta.min(TROZO_DESCANSO));
    }
    !cortar.load(Ordering::Relaxed)
}

/// Las pistas en los hilos de `plan`, con su prioridad, sus descansos y sus
/// pausas.
fn medir_en_paralelo(rutas: &[PathBuf], o: &Objetivo, piso_db: f64, cortar: &AtomicBool, plan: Plan) -> Medida {
    let siguiente = std::sync::atomic::AtomicUsize::new(0);
    let pico = Mutex::new(piso_db);
    let cortado = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..plan.hilos.min(rutas.len()) {
            s.spawn(|| {
                peq::sin_denormales();
                carga::prioridad(plan.fondo);
                loop {
                    while plan.pausas && carga::esperar() {
                        if !dormir(SONDEO_PAUSA, cortar) {
                            cortado.store(true, Ordering::Relaxed);
                            return;
                        }
                    }
                    let i = siguiente.fetch_add(1, Ordering::Relaxed);
                    let Some(r) = rutas.get(i) else { break };
                    let piso = *pico.lock().unwrap_or_else(|e| e.into_inner());
                    let inicio = Instant::now();
                    match medir_pista(r, o, piso, cortar) {
                        Ok(Some(p)) => {
                            let mut m = pico.lock().unwrap_or_else(|e| e.into_inner());
                            *m = m.max(p);
                        }
                        Ok(None) => {}
                        Err(()) => {
                            cortado.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                    if !dormir(carga::descanso(inicio.elapsed(), plan.ritmo), cortar) {
                        cortado.store(true, Ordering::Relaxed);
                        break;
                    }
                }
            });
        }
    });
    if cortado.load(Ordering::Relaxed) {
        return Err(());
    }
    let p = pico.into_inner().unwrap_or_else(|e| e.into_inner());
    Ok(p.is_finite().then_some(p))
}

fn tmp(archivo: &Path) -> PathBuf {
    archivo.with_extension("tmp")
}

/// Guarda un pico de álbum: en la tabla (el motor lo ve ya) y al final del
/// archivo. Devuelve lo que ocupa el archivo.
fn guardar(c: &Compartido, archivo: Option<&Path>, r: Registro) -> u64 {
    c.tabla_mut().poner(r);
    c.version.fetch_add(1, Ordering::Release);
    let Some(archivo) = archivo else { return 0 };
    if let Some(dir) = archivo.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(archivo) {
        let nuevo = f.metadata().map_or(true, |m| m.len() == 0);
        if nuevo {
            let _ = f.write_all(CABECERA);
        }
        let _ = f.write_all(&r.bytes());
        return f.metadata().map_or(0, |m| m.len());
    }
    0
}

fn leer_archivo(archivo: Option<&Path>) -> Vec<u8> {
    archivo.and_then(|a| std::fs::read(a).ok()).unwrap_or_default()
}

/// Pone en memoria los picos de `firma` de `datos` (el archivo).
fn cargar(c: &Compartido, datos: &[u8], firma: Option<u64>) {
    *c.tabla_mut() = Tabla::leer(datos, firma);
    c.version.fetch_add(1, Ordering::Release);
}

/// Deja en memoria los picos de `firma` del archivo.
fn leer(c: &Compartido, archivo: Option<&Path>, firma: Option<u64>) {
    cargar(c, &leer_archivo(archivo), firma);
}

/// Limpia el archivo (`limpio`: si quita algo, lo reescribe entero) y deja
/// en memoria los picos de `firma`. Devuelve lo que contiene.
fn limpiar(c: &Compartido, archivo: Option<&Path>, albumes: Option<&Albumes>, firma: Option<u64>, orden: &Orden, limite: Limite) -> Vec<u8> {
    let mut datos = leer_archivo(archivo);
    if let (Some(nuevo), Some(archivo)) = (limpio(&datos, albumes, firma, orden, limite), archivo) {
        let t = tmp(archivo);
        if std::fs::write(&t, &nuevo).is_err() || std::fs::rename(&t, archivo).is_err() {
            let _ = std::fs::remove_file(&t);
        }
        datos = nuevo;
    }
    cargar(c, &datos, firma);
    datos
}

/// Cuántos álbumes, en su orden, se guardan con la EQ de `firma` y el
/// archivo como está (`datos`). Si no son todos, se publica para avisar.
fn repartir(c: &Compartido, datos: &[u8], firma: Option<u64>, orden: &Orden, limite: Limite) -> usize {
    let todos: Vec<Registro> = registros(datos).collect();
    let eqs = eqs_recientes(&todos, firma);
    let otros: Vec<(usize, usize)> =
        todos.iter().filter(|r| Some(r.firma) != firma).filter_map(|r| Some((*orden.puestos.get(&r.id)?, 1 + eqs[&r.firma]))).collect();
    let caben = orden.caben(otros.iter().copied(), limite);
    let albumes = orden.indices.len();
    let bytes = (CABECERA.len() + (albumes + otros.len()) * BYTES_REGISTRO) as u64;
    let no_cabe = (firma.is_some() && caben < albumes && limite.entero.is_none()).then_some(NoCabe { albumes, bytes, limite: limite.bytes });
    let mut publicado = c.no_cabe.lock().unwrap_or_else(|e| e.into_inner());
    if *publicado != no_cabe {
        *publicado = no_cabe;
        drop(publicado);
        c.version.fetch_add(1, Ordering::Release);
    }
    caben
}

/// La tabla en memoria es la de `firma` (si no, se lee ya).
fn asegurar(c: &Compartido, archivo: Option<&Path>, firma: u64) {
    if c.tabla().firma != Some(firma) {
        leer(c, archivo, Some(firma));
    }
}

/// El hilo de las medidas.
fn trabajar(rx: Receiver<Encargo>, c: Arc<Compartido>) {
    peq::sin_denormales();
    carga::prioridad(true);
    let mut archivo: Option<PathBuf> = None;
    let mut albumes: Option<Arc<Albumes>> = None;
    let mut fondo: Option<Objetivo> = None;
    let mut pedidos: VecDeque<Pedido> = VecDeque::new();
    // La EQ de ahora y cuándo leer sus picos (cuando se queda quieta).
    let mut eq: Option<u64> = None;
    let mut leer_en: Option<Instant> = None;
    // Qué álbumes se guardan antes, cuántos caben y las escuchas de cada uno.
    let mut limite = Limite::default();
    let mut escuchas: HashMap<u64, u32> = HashMap::new();
    let mut orden = Orden::default();
    let mut caben = 0usize;
    let mut por_ordenar = false;
    // Siguiente álbum del repaso de fondo (puesto en `orden`), y los que no
    // se pudieron leer: no se reintentan hasta que cambie algo.
    let mut cursor = 0usize;
    let mut ilegibles: HashSet<u64> = HashSet::new();
    let mut por_limpiar = false;
    loop {
        let quedan = fondo.is_some() && cursor < caben;
        let plan_fondo = c.plan(Trabajo::Repaso);
        let en_pausa = quedan && pedidos.is_empty() && plan_fondo.pausas && carga::esperar();
        let ocioso = !por_limpiar && !por_ordenar && pedidos.is_empty() && (!quedan || en_pausa);
        // Lo que hay que esperar como mucho: a leer la EQ nueva o a mirar
        // si sigue la pausa.
        let hasta_leer = leer_en.map(|t| t.saturating_duration_since(Instant::now()));
        let espera = [hasta_leer, en_pausa.then_some(SONDEO_PAUSA)].into_iter().flatten().min();
        let mut encargos = Vec::new();
        if ocioso {
            let recibido = match espera {
                Some(d) => rx.recv_timeout(d),
                None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            };
            match recibido {
                Ok(e) => encargos.push(e),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
        encargos.extend(rx.try_iter());
        c.cortar_album.store(false, Ordering::Relaxed);
        c.cortar_fondo.store(false, Ordering::Relaxed);
        for e in encargos {
            match e {
                Encargo::Abrir(a) => {
                    // El temporal de una limpieza que no terminó.
                    let _ = std::fs::remove_file(tmp(&a));
                    archivo = Some(a);
                    por_limpiar = true;
                }
                Encargo::Albumes(a) => {
                    escuchas.clone_from(&a.escuchas);
                    albumes = Some(a);
                    ilegibles.clear();
                    por_ordenar = true;
                    por_limpiar = true;
                }
                Encargo::Eq(f) => {
                    eq = f;
                    leer_en = Some(Instant::now() + REPOSO_EQ);
                }
                Encargo::Limite(l) => {
                    limite = l;
                    por_limpiar = true;
                }
                Encargo::Escuchado(id) => {
                    *escuchas.entry(id).or_default() += 1;
                    por_ordenar = true;
                }
                Encargo::Medir { pedido, urgente } => {
                    // El que suena ya cuenta como escuchado: que no se olvide
                    // antes de llegar al historial.
                    if urgente && !escuchas.contains_key(&pedido.id) {
                        escuchas.insert(pedido.id, 1);
                        por_ordenar = true;
                    }
                    pedidos.retain(|p| (p.id, p.objetivo.firma) != (pedido.id, pedido.objetivo.firma));
                    if urgente {
                        pedidos.push_front(pedido);
                    } else {
                        pedidos.push_back(pedido);
                    }
                    pedidos.truncate(PEDIDOS_MAX);
                }
                Encargo::Repasar(o) => {
                    if o.as_ref().map(|o| o.firma) != fondo.as_ref().map(|o| o.firma) {
                        cursor = 0;
                        ilegibles.clear();
                    }
                    fondo = o;
                }
            }
        }
        if por_ordenar {
            por_ordenar = false;
            orden = albumes.as_deref().map(|a| Orden::nuevo(a, &escuchas)).unwrap_or_default();
            cursor = 0;
            // Cuáles caben cambia con el orden (si caben todos, da igual).
            if caben < orden.indices.len() && !por_limpiar {
                caben = repartir(&c, &leer_archivo(archivo.as_deref()), eq, &orden, limite);
            }
        }
        if por_limpiar {
            por_limpiar = false;
            leer_en = None;
            let datos = limpiar(&c, archivo.as_deref(), albumes.as_deref(), eq, &orden, limite);
            caben = repartir(&c, &datos, eq, &orden, limite);
            cursor = 0;
            continue;
        }
        if leer_en.is_some_and(|t| Instant::now() >= t) {
            leer_en = None;
            if c.tabla().firma != eq {
                let datos = leer_archivo(archivo.as_deref());
                cargar(&c, &datos, eq);
                caben = repartir(&c, &datos, eq, &orden, limite);
                cursor = 0;
            }
        }
        // ¿No cabe otro registro? Con la biblioteca entera guardada no hay
        // límite: solo se limpia cuando cambia algo.
        let lleno = |ocupa: u64| !limite.entero() && albumes.is_some() && ocupa.saturating_add(BYTES_REGISTRO as u64) > limite.bytes;
        if let Some(p) = pedidos.pop_front() {
            asegurar(&c, archivo.as_deref(), p.objetivo.firma);
            if c.tabla().pico(p.id, p.objetivo.firma, p.sello).is_none() {
                match medir_en_paralelo(&p.rutas, &p.objetivo, p.piso_db, &c.cortar_album, c.plan(Trabajo::Pedido)) {
                    Ok(Some(pico)) => {
                        let ocupa = guardar(&c, archivo.as_deref(), Registro { id: p.id, firma: p.objetivo.firma, sello: p.sello, pico_db: pico });
                        por_limpiar = lleno(ocupa);
                    }
                    Ok(None) => {}
                    // Otra vez en cuanto se vea qué llegó (si es otro álbum
                    // urgente, se pone delante).
                    Err(()) => pedidos.push_front(p),
                }
            }
            continue;
        }
        let (Some(o), Some(a)) = (&fondo, &albumes) else { continue };
        if en_pausa {
            continue;
        }
        asegurar(&c, archivo.as_deref(), o.firma);
        let album = {
            let t = c.tabla();
            let siguiente = orden.indices.iter().take(caben).enumerate().skip(cursor).find(|&(_, &i)| {
                let al = &a.albumes[i];
                t.pico(al.id, o.firma, al.sello).is_none() && !ilegibles.contains(&al.id)
            });
            cursor = siguiente.map_or(caben, |(puesto, _)| puesto);
            siguiente.map(|(_, &i)| a.albumes[i].clone())
        };
        let Some(album) = album else { continue };
        let rutas: Vec<PathBuf> = a.rutas(&album).map(Path::to_path_buf).collect();
        let r = medir_en_paralelo(&rutas, o, f64::NEG_INFINITY, &c.cortar_fondo, plan_fondo);
        // Cortado: el mismo álbum otra vez, si sigue tocando.
        if let Ok(pico) = r {
            if let Some(p) = pico {
                let ocupa = guardar(&c, archivo.as_deref(), Registro { id: album.id, firma: o.firma, sello: album.sello, pico_db: p });
                por_limpiar = lleno(ocupa);
            } else {
                ilegibles.insert(album.id);
            }
            cursor += 1;
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn grupos() -> Vec<(String, Vec<(String, i64)>)> {
        vec![
            ("disco a".into(), vec![("/m/a/2.flac".into(), 20), ("/m/a/1.flac".into(), 10)]),
            ("disco b".into(), vec![("/m/b/1.flac".into(), 5)]),
        ]
    }

    #[test]
    fn el_indice_encuentra_el_album_de_cada_pista() {
        let a = Albumes::nuevo(grupos());
        let x = a.album(Path::new("/m/a/1.flac")).unwrap();
        let y = a.album(Path::new("/m/a/2.flac")).unwrap();
        assert_eq!((x.id, x.sello), (y.id, y.sello));
        assert_eq!(a.rutas(x).count(), 2);
        assert_ne!(a.album(Path::new("/m/b/1.flac")).unwrap().id, x.id);
        assert!(a.album(Path::new("/m/c/1.flac")).is_none());
        assert_eq!(a.mtime(Path::new("/m/a/2.flac")), Some(20));
    }

    #[test]
    fn el_sello_cambia_si_cambia_una_pista_y_el_id_no() {
        let a = Albumes::nuevo(grupos());
        let mut g = grupos();
        g[0].1[0].1 = 21;
        let b = Albumes::nuevo(g);
        let (x, y) = (a.album(Path::new("/m/a/1.flac")).unwrap(), b.album(Path::new("/m/a/1.flac")).unwrap());
        assert_eq!(x.id, y.id);
        assert_ne!(x.sello, y.sello);
    }

    #[test]
    fn un_album_enorme_va_pista_a_pista_pero_sigue_en_la_biblioteca() {
        let pistas = (0..=PISTAS_POR_ALBUM_MAX).map(|i| (format!("/m/caja/{i:03}.flac"), 1)).collect();
        let a = Albumes::nuevo(vec![("caja".into(), pistas)]);
        assert!(a.album(Path::new("/m/caja/000.flac")).is_none());
        assert_eq!(a.mtime(Path::new("/m/caja/000.flac")), Some(1));
    }

    fn reg(id: u64, firma: u64, sello: u64, pico_db: f64) -> Registro {
        Registro { id, firma, sello, pico_db }
    }

    fn archivo(registros: &[Registro]) -> Vec<u8> {
        let mut datos = CABECERA.to_vec();
        for r in registros {
            datos.extend_from_slice(&r.bytes());
        }
        datos
    }

    #[test]
    fn en_memoria_solo_la_eq_de_ahora() {
        let datos = archivo(&[reg(1, 10, 100, -0.5), reg(2, 10, 200, 3.25), reg(1, 11, 100, 2.0), reg(1, 10, 100, -0.25)]);
        let t = Tabla::leer(&datos, Some(10));
        assert_eq!(t.entradas.len(), 2);
        // De cada álbum, el último.
        assert_eq!(t.pico(1, 10, 100), Some(-0.25));
        assert_eq!(t.pico(2, 10, 200), Some(3.25));
        // Otro sello (el álbum cambió) u otra EQ (sigue en el archivo): nada.
        assert_eq!(t.pico(1, 10, 101), None);
        assert_eq!(t.pico(1, 11, 100), None);
        assert_eq!(Tabla::leer(&datos, Some(11)).pico(1, 11, 100), Some(2.0));
        assert!(Tabla::leer(&datos, None).entradas.is_empty());
    }

    #[test]
    fn un_archivo_roto_se_rehace() {
        let mut datos = archivo(&[reg(1, 10, 100, 1.0)]);
        assert_eq!(limpio(&datos, None, None, &Orden::default(), Limite::default()), None, "sano y sin nada que quitar: no se toca");
        datos.extend_from_slice(&[0u8; BYTES_REGISTRO / 2]);
        assert_eq!(Tabla::leer(&datos, Some(10)).pico(1, 10, 100), Some(1.0));
        assert_eq!(limpio(&datos, None, None, &Orden::default(), Limite::default()), Some(archivo(&[reg(1, 10, 100, 1.0)])));
        // Un pico que no es un número tampoco vale.
        assert_eq!(limpio(&archivo(&[reg(1, 10, 100, f64::NAN)]), None, None, &Orden::default(), Limite::default()), Some(CABECERA.to_vec()));
        // Un archivo que no es de esta versión se descarta entero; uno vacío
        // se deja.
        assert_eq!(limpio(b"otra cosa", None, None, &Orden::default(), Limite::default()), Some(CABECERA.to_vec()));
        assert_eq!(limpio(b"", None, None, &Orden::default(), Limite::default()), None);
    }

    #[test]
    fn la_limpieza_quita_lo_que_ya_no_sirve() {
        let a = Albumes::nuevo(grupos());
        let (da, db) = (a.album(Path::new("/m/a/1.flac")).unwrap().clone(), a.album(Path::new("/m/b/1.flac")).unwrap().clone());
        // Repetido (vale el último); el disco b cambió desde que se midió;
        // el 12345 ya no está.
        let datos = archivo(&[reg(da.id, 1, da.sello, 0.0), reg(db.id, 1, db.sello ^ 1, 0.0), reg(12345, 1, 9, 0.0), reg(da.id, 1, da.sello, 0.5)]);
        let nuevo = limpio(&datos, Some(&a), None, &Orden::default(), Limite::default()).unwrap();
        assert_eq!(nuevo, archivo(&[reg(da.id, 1, da.sello, 0.5)]));
        assert_eq!(limpio(&nuevo, Some(&a), None, &Orden::default(), Limite::default()), None, "sin nada que quitar no se reescribe");
        // Con la biblioteca aún sin leer no se quita ningún álbum.
        let sin_repetir = archivo(&[reg(db.id, 1, db.sello ^ 1, 0.0), reg(12345, 1, 9, 0.0)]);
        assert_eq!(limpio(&sin_repetir, Some(&Albumes::default()), None, &Orden::default(), Limite::default()), None);
    }

    #[test]
    fn se_quedan_las_eq_mas_recientes_y_la_de_ahora() {
        let todos: Vec<Registro> = (0..(FIRMAS_MAX as u64 + 3)).map(|f| reg(1, f, 7, 0.0)).collect();
        let nuevo = limpio(&archivo(&todos), None, Some(0), &Orden::default(), Limite::default()).unwrap();
        let firmas: HashSet<u64> = registros(&nuevo).map(|r| r.firma).collect();
        assert_eq!(firmas.len(), FIRMAS_MAX);
        assert!(firmas.contains(&0), "la EQ de ahora no se olvida");
        assert!(firmas.contains(&(FIRMAS_MAX as u64 + 2)));
        assert!(!firmas.contains(&1));
    }

    #[test]
    fn el_archivo_crece_de_registro_en_registro_y_se_limpia() {
        let dir = std::env::temp_dir().join(format!("album-pruebas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ruta = dir.join("picos_albumes.bin");
        let c = Compartido::default();
        leer(&c, Some(&ruta), Some(10));
        guardar(&c, Some(&ruta), reg(1, 10, 100, -2.0));
        guardar(&c, Some(&ruta), reg(1, 10, 100, -1.0));
        // Otra EQ: al archivo, no a la memoria.
        guardar(&c, Some(&ruta), reg(1, 11, 100, 0.0));
        assert_eq!(c.tabla().pico(1, 10, 100), Some(-1.0));
        assert_eq!(c.tabla().entradas.len(), 1);
        assert_eq!(std::fs::metadata(&ruta).unwrap().len() as usize, CABECERA.len() + 3 * BYTES_REGISTRO);
        let d = Compartido::default();
        limpiar(&d, Some(&ruta), None, Some(11), &Orden::default(), Limite::default());
        assert_eq!(std::fs::metadata(&ruta).unwrap().len() as usize, CABECERA.len() + 2 * BYTES_REGISTRO);
        assert_eq!(d.tabla().pico(1, 11, 100), Some(0.0));
        asegurar(&d, Some(&ruta), 10);
        assert_eq!(d.tabla().pico(1, 10, 100), Some(-1.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Biblioteca de `n` álbumes de una pista; `escuchas[i]`, las del i.
    fn biblioteca(n: usize, escuchas: &[u32]) -> Albumes {
        let ruta = |i: usize| format!("/m/{i:05}/1.flac");
        Albumes::nuevo((0..n).map(|i| (format!("disco {i}"), vec![(ruta(i), i as i64)])))
            .con_escuchas(escuchas.iter().enumerate().filter(|e| *e.1 > 0).map(|(i, &v)| (PathBuf::from(ruta(i)), v)))
    }

    fn album(a: &Albumes, i: usize) -> Album {
        a.album(Path::new(&format!("/m/{i:05}/1.flac"))).unwrap().clone()
    }

    fn limite(registros: usize, entero: Option<bool>) -> Limite {
        Limite { bytes: (CABECERA.len() + registros * BYTES_REGISTRO) as u64, entero }
    }

    #[test]
    fn primero_los_mas_escuchados_y_luego_los_mas_nuevos() {
        let a = biblioteca(5, &[0, 2, 0, 9, 0]);
        let o = Orden::nuevo(&a, &a.escuchas);
        let esperado: Vec<u64> = [3, 1, 4, 2, 0].iter().map(|&i| album(&a, i).id).collect();
        assert_eq!(o.indices.iter().map(|&i| a.albumes[i].id).collect::<Vec<_>>(), esperado);
        assert_eq!(o.escuchados, 2);
    }

    #[test]
    fn si_no_cabe_todo_se_olvida_lo_que_menos_se_escucha() {
        let a = biblioteca(100, &[5, 4, 3]);
        let o = Orden::nuevo(&a, &a.escuchas);
        // La EQ 1 es la de ahora; la 2, de antes. Los tres escuchados están
        // los primeros del archivo: los más antiguos.
        let r = |i: usize, eq: u64| { let al = album(&a, i); reg(al.id, eq, al.sello, 0.0) };
        let datos = archivo(&(0..100).map(|i| r(i, 2)).chain((0..100).map(|i| r(i, 1))).collect::<Vec<_>>());
        let l = limite(32, None);
        let nuevo = limpio(&datos, Some(&a), Some(1), &o, l).unwrap();
        assert!(nuevo.len() as u64 <= l.bytes);
        let quedan: Vec<Registro> = registros(&nuevo).collect();
        assert_eq!(quedan.len(), sin_holgura(32));
        for i in 0..3 {
            assert!(quedan.contains(&r(i, 1)) && quedan.contains(&r(i, 2)), "el {i} se escucha: se queda con las dos EQ");
        }
        assert_eq!(quedan.iter().filter(|r| r.firma == 2).count(), 3, "de la EQ de antes, solo lo escuchado");
        assert!(quedan.contains(&r(99, 1)) && !quedan.contains(&r(3, 1)));
        // Lo que dice el reparto es lo que se queda: nada se mide para nada.
        let c = Compartido::default();
        let caben = repartir(&c, &nuevo, Some(1), &o, l);
        assert_eq!(caben, quedan.iter().filter(|r| r.firma == 1).count());
        assert_eq!(limpio(&nuevo, Some(&a), Some(1), &o, l), None);
        let aviso = c.no_cabe.lock().unwrap().unwrap();
        assert_eq!((aviso.albumes, aviso.limite), (100, l.bytes));
        assert!(aviso.bytes > aviso.limite);
        // Con la biblioteca sin leer no se recorta: no se sabe qué se escucha.
        assert_eq!(limpio(&datos, None, Some(1), &Orden::default(), l), None);
    }

    #[test]
    fn la_respuesta_al_aviso() {
        let a = biblioteca(100, &[1]);
        let o = Orden::nuevo(&a, &a.escuchas);
        let c = Compartido::default();
        // «Solo los que caben»: sin aviso y con límite.
        assert_eq!(repartir(&c, &[], Some(1), &o, limite(32, Some(false))), sin_holgura(32));
        assert!(c.no_cabe.lock().unwrap().is_none());
        // «Guardar todo»: los 100 de ahora; de las otras EQ, lo que cabe.
        let entero = limite(32, Some(true));
        assert_eq!(repartir(&c, &[], Some(1), &o, entero), 100);
        let todos: Vec<Registro> =
            (1..=2).flat_map(|eq| (0..100).map(move |i| (i, eq))).map(|(i, eq)| { let al = album(&a, i); reg(al.id, eq, al.sello, 0.0) }).collect();
        let nuevo = limpio(&archivo(&todos), Some(&a), Some(1), &o, entero).unwrap();
        assert_eq!(registros(&nuevo).filter(|r| r.firma == 1).count(), 100);
        assert_eq!(registros(&nuevo).filter(|r| r.firma == 2).count(), sin_holgura(32));
        assert_eq!(limpio(&nuevo, Some(&a), Some(1), &o, entero), None);
        // Si caben, ni aviso ni recorte.
        assert_eq!(repartir(&c, &[], Some(1), &o, limite(101, None)), 100);
        assert!(c.no_cabe.lock().unwrap().is_none());
    }

    #[test]
    fn una_biblioteca_gigante_se_ordena_y_recorta_enseguida() {
        const ALBUMES: usize = 100_000;
        let a = biblioteca(ALBUMES, &[7; 500]);
        let datos = archivo(&(0..ALBUMES).map(|i| { let al = album(&a, i); reg(al.id, 1, al.sello, 0.0) }).collect::<Vec<_>>());
        let l = limite(ALBUMES / 3, None);
        let inicio = Instant::now();
        let o = Orden::nuevo(&a, &a.escuchas);
        let nuevo = limpio(&datos, Some(&a), Some(1), &o, l).unwrap();
        repartir(&Compartido::default(), &nuevo, Some(1), &o, l);
        eprintln!("100 000 álbumes: {:?}, {} bytes de {}", inicio.elapsed(), nuevo.len(), datos.len());
        assert!(nuevo.len() as u64 <= l.bytes);
        let quedan: HashSet<u64> = registros(&nuevo).map(|r| r.id).collect();
        assert!((0..500).all(|i| quedan.contains(&album(&a, i).id)));
    }
}
