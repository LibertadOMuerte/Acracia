//! La biblioteca se actualiza sola: el sistema avisa de lo que se añade,
//! cambia o borra en las carpetas de música (`ReadDirectoryChangesW` en
//! Windows, inotify en Linux) y se mira solo eso, no la biblioteca entera.
//!
//! - Los avisos se juntan hasta que pasa `REPOSO` sin ninguno (un disco que
//!   se está copiando avisa cientos de veces) o, si no paran, cada `TOPE`.
//! - Al abrir el programa se mira todo una vez, por lo que cambiara con él
//!   cerrado, y también si el sistema pierde avisos.
//! - Una carpeta que no está (disco desconectado) se busca cada `REVISION`;
//!   al volver se mira entera. Mientras tanto se conservan sus pistas.
//! - Sin cambios, el hilo duerme: solo despierta para esa revisión.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use notify::event::ModifyKind;
use notify::{Config, Event, EventKind, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;

use super::{actualizar, clave_ruta, es_audio, portada, Alcance, Biblioteca};
use crate::{bloquear, R};

/// Clave en los ajustes de la biblioteca y su valor apagada (encendida por defecto).
const CLAVE: &str = "vigilar_carpetas";
const ENCENDIDA: &str = "si";
const APAGADA: &str = "no";
const PLAZOS: Plazos = Plazos {
    arranque: Duration::from_secs(2),
    reposo: Duration::from_secs(3),
    tope: Duration::from_secs(30),
    revision: Duration::from_secs(30),
};
/// Veces que se vuelve a mirar un archivo que no se pudo leer.
const REINTENTOS: u32 = 3;
/// Los nombres cortos de Windows (`ALBUM~1`) llevan esta marca.
const MARCA_NOMBRE_CORTO: char = '~';

#[derive(Debug, Clone, Copy)]
struct Plazos {
    /// Tras abrir el programa, antes de mirar todo (se le suma `reposo`).
    arranque: Duration,
    /// Sin avisos nuevos, para dar por terminada una copia.
    reposo: Duration,
    /// Lo más que se espera si los avisos no paran.
    tope: Duration,
    /// Cada cuánto se comprueba que las carpetas siguen ahí.
    revision: Duration,
}

/// Lo que cambió, para la interfaz.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Cambio {
    pub nuevas: usize,
    pub actualizadas: usize,
    pub eliminadas: usize,
    pub movidas: usize,
    /// Cambió alguna portada de carpeta (`cover.jpg`…).
    pub portadas: bool,
}

impl Cambio {
    /// ¿Cambiaron las pistas (y no solo alguna portada)?
    pub fn pistas(&self) -> bool {
        self.nuevas + self.actualizadas + self.eliminadas + self.movidas > 0
    }
}

pub fn activa(b: &Biblioteca) -> bool {
    b.ajuste(CLAVE).as_deref() != Some(APAGADA)
}

pub fn guardar(b: &Biblioteca, activa: bool) -> R<()> {
    b.poner_ajuste(CLAVE, if activa { ENCENDIDA } else { APAGADA })
}

enum Orden {
    Aviso(notify::Result<Event>),
    /// Se añadió o quitó una carpeta de la biblioteca (la escanea la interfaz).
    Carpetas,
    Activar(bool),
    Terminar,
}

/// Mando del vigía. Al soltarlo, el hilo termina.
pub struct Vigia(Sender<Orden>);

impl Vigia {
    pub fn carpetas(&self) {
        let _ = self.0.send(Orden::Carpetas);
    }

    /// Sin hilo detrás, para las pruebas que montan una `App`.
    #[cfg(test)]
    pub(crate) fn parado() -> Self {
        Self(mpsc::channel().0)
    }

    pub fn activar(&self, activa: bool) {
        let _ = self.0.send(Orden::Activar(activa));
    }
}

impl Drop for Vigia {
    fn drop(&mut self) {
        let _ = self.0.send(Orden::Terminar);
    }
}

/// Arranca el vigía. `al_cambiar` se llama desde su hilo, con la biblioteca ya al día.
pub fn iniciar(biblioteca: Arc<Mutex<Biblioteca>>, al_cambiar: impl Fn(Cambio) + Send + 'static) -> Vigia {
    iniciar_con(biblioteca, al_cambiar, PLAZOS)
}

fn iniciar_con(biblioteca: Arc<Mutex<Biblioteca>>, al_cambiar: impl Fn(Cambio) + Send + 'static, plazos: Plazos) -> Vigia {
    let (tx, rx) = mpsc::channel();
    let encendida = activa(&bloquear(&biblioteca));
    let avisos = tx.clone();
    let _ = std::thread::Builder::new().name("vigia-carpetas".into()).spawn(move || {
        let mut ronda = Ronda { biblioteca, plazos, avisos, vigilante: None, pendiente: Pendiente::default(), repetir: HashMap::new(), revision: None };
        if encendida {
            ronda.encender(plazos.arranque);
        }
        ronda.seguir(&rx, al_cambiar);
    });
    Vigia(tx)
}

/// Qué puede haber cambiado en la biblioteca con un aviso.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Efecto {
    Pistas,
    Portada,
}

/// Lo que importa de un aviso sobre `ruta`; `None` si no toca a la biblioteca.
fn efecto(ruta: &Path, tipo: &EventKind) -> Option<Efecto> {
    if es_audio(ruta) {
        return Some(Efecto::Pistas);
    }
    if portada::es_de_carpeta(ruta) {
        return Some(Efecto::Portada);
    }
    // De una carpeta cuenta que aparezca, se vaya o cambie de nombre: lo de dentro avisa aparte.
    if matches!(tipo, EventKind::Modify(cambio) if !matches!(cambio, ModifyKind::Name(_))) {
        return None;
    }
    // Lo que ya no está pudo ser una carpeta con pistas.
    std::fs::metadata(ruta).map_or(true, |m| m.is_dir()).then_some(Efecto::Pistas)
}

/// Windows puede avisar con el nombre corto (`ALBUM~1`), que no es la ruta
/// que guarda la biblioteca: se mira la carpeta de encima, que sí lo es.
fn sin_nombre_corto(ruta: PathBuf, raices: &HashMap<String, Identidad>) -> PathBuf {
    let Some((raiz, resto)) = raices.keys().find_map(|r| Some((r, ruta.strip_prefix(r).ok()?))) else { return ruta };
    let largos = resto.components().take_while(|c| !c.as_os_str().to_string_lossy().contains(MARCA_NOMBRE_CORTO));
    Path::new(raiz).join(largos.collect::<PathBuf>())
}

/// Avisos juntados que aún no se han mirado.
#[derive(Default)]
struct Pendiente {
    todo: bool,
    rutas: HashSet<PathBuf>,
    portadas: bool,
    /// Primer y último aviso; `None` si no hay nada pendiente.
    desde: Option<(Instant, Instant)>,
}

impl Pendiente {
    fn anotar(&mut self, ahora: Instant) {
        self.desde = Some((self.desde.map_or(ahora, |(primero, _)| primero), ahora));
    }

    /// Cuándo toca mirarlo.
    fn cuando(&self, p: &Plazos) -> Option<Instant> {
        self.desde.map(|(primero, ultimo)| (ultimo + p.reposo).min(primero + p.tope))
    }
}

/// El sistema avisando de las carpetas que se han podido abrir.
struct Vigilante {
    sistema: RecommendedWatcher,
    puestas: HashMap<String, Identidad>,
}

/// Fecha de creación de una carpeta: si cambia, en esa ruta hay ahora otra
/// (otro disco, una copia) y el sistema sigue atento a la de antes.
type Identidad = Option<SystemTime>;

/// `None` si la carpeta no está o no se puede abrir.
fn identidad(carpeta: &str) -> Option<Identidad> {
    std::fs::metadata(carpeta).ok().filter(|m| m.is_dir()).map(|m| m.created().ok())
}

impl Vigilante {
    fn quitar(&mut self, carpeta: &str) {
        // Si la carpeta ya no está, el sistema la soltó antes: da igual el error.
        let _ = self.sistema.unwatch(Path::new(carpeta));
        self.puestas.remove(carpeta);
    }

    /// La carpeta vigilada que es exactamente `ruta`.
    fn puesta(&self, ruta: &Path) -> Option<String> {
        let clave = clave_ruta(&ruta.to_string_lossy());
        self.puestas.keys().find(|c| clave_ruta(c) == clave).cloned()
    }
}

struct Ronda {
    biblioteca: Arc<Mutex<Biblioteca>>,
    plazos: Plazos,
    /// Por donde llegan los avisos del sistema.
    avisos: Sender<Orden>,
    /// `None`: apagada.
    vigilante: Option<Vigilante>,
    pendiente: Pendiente,
    /// Archivos que no se pudieron leer y cuántas veces van.
    repetir: HashMap<PathBuf, u32>,
    /// Próxima comprobación de las carpetas (`None`: apagada).
    revision: Option<Instant>,
}

impl Ronda {
    fn seguir(&mut self, rx: &Receiver<Orden>, al_cambiar: impl Fn(Cambio)) {
        loop {
            let proximo = [self.pendiente.cuando(&self.plazos), self.revision].into_iter().flatten().min();
            let orden = match proximo {
                Some(t) => rx.recv_timeout(t.saturating_duration_since(Instant::now())),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match orden {
                Ok(Orden::Aviso(aviso)) => self.atender(aviso),
                Ok(Orden::Carpetas) => self.poner_carpetas(false),
                Ok(Orden::Activar(true)) if self.vigilante.is_none() => self.encender(Duration::ZERO),
                Ok(Orden::Activar(true)) => {}
                Ok(Orden::Activar(false)) => self.apagar(),
                Err(RecvTimeoutError::Timeout) => {}
                Ok(Orden::Terminar) | Err(RecvTimeoutError::Disconnected) => return,
            }
            let ahora = Instant::now();
            if self.revision.is_some_and(|t| t <= ahora) {
                self.revisar(ahora);
            }
            if self.pendiente.cuando(&self.plazos).is_some_and(|t| t <= ahora) {
                if let Some(cambio) = self.mirar() {
                    al_cambiar(cambio);
                }
            }
        }
    }

    /// Empieza a vigilar y, pasada `espera`, mira todo: lo que cambiara sin vigilar.
    fn encender(&mut self, espera: Duration) {
        let ahora = Instant::now();
        let avisos = self.avisos.clone();
        let enviar = move |aviso| {
            let _ = avisos.send(Orden::Aviso(aviso));
        };
        match RecommendedWatcher::new(enviar, Config::default().with_event_kinds(EventKindMask::CORE)) {
            Ok(sistema) => {
                self.vigilante = Some(Vigilante { sistema, puestas: HashMap::new() });
                self.poner_carpetas(false);
                self.revision = Some(ahora + self.plazos.revision);
            }
            Err(e) => eprintln!("No se pueden vigilar las carpetas de música: {e}"),
        }
        self.pendiente.todo = true;
        self.pendiente.anotar(ahora + espera);
    }

    fn apagar(&mut self) {
        self.vigilante = None;
        self.pendiente = Pendiente::default();
        self.repetir.clear();
        self.revision = None;
    }

    /// Vigila las carpetas de la biblioteca que se pueden abrir y suelta las
    /// que sobran. Con `mirar`, las que vuelven a estar se miran enteras.
    fn poner_carpetas(&mut self, mirar: bool) {
        let Some(v) = &mut self.vigilante else { return };
        let Ok(carpetas) = bloquear(&self.biblioteca).carpetas() else { return };
        let presentes: HashMap<String, Identidad> = carpetas.into_iter().filter_map(|c| identidad(&c).map(|i| (c, i))).collect();
        let sobran: Vec<String> = v.puestas.iter().filter(|(c, i)| presentes.get(*c) != Some(i)).map(|(c, _)| c.clone()).collect();
        for c in &sobran {
            v.quitar(c);
        }
        for (c, identidad) in presentes {
            if v.puestas.contains_key(&c) || v.sistema.watch(Path::new(&c), RecursiveMode::Recursive).is_err() {
                continue;
            }
            if mirar {
                self.pendiente.rutas.insert(PathBuf::from(&c));
                self.pendiente.anotar(Instant::now());
            }
            v.puestas.insert(c, identidad);
        }
    }

    /// De vez en cuando: ¿siguen ahí las carpetas?, ¿se deja leer ya lo que no se pudo?
    fn revisar(&mut self, ahora: Instant) {
        self.poner_carpetas(true);
        if !self.repetir.is_empty() {
            self.pendiente.rutas.extend(self.repetir.keys().cloned());
            self.pendiente.anotar(ahora);
        }
        self.revision = Some(ahora + self.plazos.revision);
    }

    fn atender(&mut self, aviso: notify::Result<Event>) {
        // Un aviso que llegó después de apagar.
        let Some(v) = &mut self.vigilante else { return };
        let ahora = Instant::now();
        let aviso = match aviso {
            Ok(a) if !a.need_rescan() => a,
            // Se perdieron avisos, o la carpeta dejó de responder: en ese caso se suelta y la revisión la recupera.
            otro => {
                let perdidas = otro.err().map(|e| e.paths).unwrap_or_default();
                let sueltas: Vec<String> = perdidas.iter().filter_map(|r| v.puesta(r)).collect();
                for c in &sueltas {
                    v.quitar(c);
                }
                if sueltas.is_empty() {
                    self.pendiente.todo = true;
                    self.pendiente.anotar(ahora);
                }
                return;
            }
        };
        for ruta in aviso.paths {
            // Se fue la carpeta entera (disco desconectado): la revisión la espera.
            if matches!(aviso.kind, EventKind::Remove(_)) {
                if let Some(c) = v.puesta(&ruta) {
                    v.quitar(&c);
                    continue;
                }
            }
            match efecto(&ruta, &aviso.kind) {
                Some(Efecto::Pistas) => {
                    let ruta = if cfg!(windows) { sin_nombre_corto(ruta, &v.puestas) } else { ruta };
                    // Cambió: vuelve a tener todos sus reintentos.
                    self.repetir.remove(&ruta);
                    self.pendiente.rutas.insert(ruta);
                }
                Some(Efecto::Portada) => self.pendiente.portadas = true,
                None => continue,
            }
            self.pendiente.anotar(ahora);
        }
    }

    /// Mira lo pendiente y pone la biblioteca al día. `None` si no cambió nada.
    fn mirar(&mut self) -> Option<Cambio> {
        let Pendiente { todo, rutas, portadas, .. } = std::mem::take(&mut self.pendiente);
        let mut cambio = Cambio { portadas, ..Default::default() };
        if todo || !rutas.is_empty() {
            let alcance = if todo { Alcance::Todo } else { Alcance::Rutas(rutas.into_iter().collect()) };
            match actualizar(&self.biblioteca, &alcance) {
                Ok((r, repetir)) => {
                    (cambio.nuevas, cambio.actualizadas) = (r.nuevas, r.actualizadas);
                    (cambio.eliminadas, cambio.movidas) = (r.eliminadas, r.movidas);
                    self.repetir = repetir
                        .into_iter()
                        .map(|ruta| (self.repetir.get(&ruta).map_or(1, |n| n + 1), ruta))
                        .filter_map(|(n, ruta)| (n <= REINTENTOS).then_some((ruta, n)))
                        .collect();
                }
                Err(e) => eprintln!("No se pudo actualizar la biblioteca: {e}"),
            }
        }
        (cambio.portadas || cambio.pistas()).then_some(cambio)
    }
}

#[cfg(test)]
pub(crate) mod pruebas;
