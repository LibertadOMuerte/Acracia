//! La sesión de escucha: la cola que suena se retoma al abrir el programa
//! (en pausa, donde iba, sin abrir el DAC) y lo que se escucha de verdad
//! se apunta en el historial y suma en las estadísticas de escucha.
//!
//! Un vigía lee el estado del motor cada segundo; el motor no sabe nada de
//! esto. La cola que se guarda es la que la biblioteca mandó al motor.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::audio::motor::{Comando, Estado, Manejador, Motor, Reproduccion};
use crate::biblioteca::historial::{Posicion, Sesion};
use crate::biblioteca::Biblioteca;
use crate::bloquear;
use crate::estadisticas::Registro;

/// Cada cuánto se mira el motor.
const PASO: Duration = Duration::from_secs(1);
/// Cada cuántos pasos se guarda el punto mientras suena (si cambió).
const GUARDAR_CADA: u32 = 5;
/// Una pista cuenta como escuchada al sonar la mitad de ella o 4 minutos
/// (lo que llegue antes), como hacen Last.fm y ListenBrainz.
const ESCUCHA_MAX: f64 = 240.0;
const ESCUCHA_SIN_DURACION_S: f64 = 30.0;
// Un salto de posición mayor ya no cuenta como tiempo escuchado.
const PASOS_HASTA_SALTO: f64 = 3.0;
/// Lo escuchado se guarda en las estadísticas cada tantos segundos de música, y en cuanto deja de sonar.
const GUARDAR_ESCUCHADO_S: f64 = 30.0;

fn ahora() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Al abrir el programa: la cola guardada vuelve al motor en pausa, en la
/// pista y el segundo en que iba. Se saltan los archivos que ya no están
/// (si era el que sonaba, se sigue en el de detrás, desde el principio).
pub fn retomar(b: &Biblioteca, motor: &Motor) {
    let s = b.sesion();
    let Some(indice) = s.indice else { return };
    let registradas = match b.rutas_registradas(&s.rutas) {
        Ok(registradas) => registradas,
        Err(error) => {
            eprintln!("No se pudo consultar la cola guardada: {error}");
            return;
        }
    };
    let mut rutas = Vec::with_capacity(s.rutas.len());
    let mut nuevo = None;
    let mut segundos = 0.0;
    for (i, (r, registrada)) in s.rutas.into_iter().zip(registradas).enumerate() {
        let vale = registrada && crate::audio::sacd::archivo_real(Path::new(&r)).is_file();
        if i == indice && vale {
            segundos = s.segundos;
        }
        if i >= indice && nuevo.is_none() && vale {
            nuevo = Some(rutas.len());
        }
        if vale {
            rutas.push(PathBuf::from(r));
        }
    }
    let Some(nuevo) = nuevo else { return };
    motor.enviar(Comando::Retomar { cola: rutas, indice: nuevo, segundos });
}

/// La cola y la posición proceden de la misma lectura del motor.
fn posicion_de(e: &Estado) -> Option<Posicion> {
    let cola = e.rutas_cola.as_ref()?;
    let (indice, segundos) = if e.reproduccion == Reproduccion::Detenido {
        (None, 0.0)
    } else {
        let i = e.indice?;
        if cola.get(i)?.to_str()? != e.ruta.as_deref()? {
            return None;
        }
        (Some(i), e.posicion.max(0.0))
    };
    Some(Posicion { indice, segundos })
}

fn sesion_de(e: &Estado) -> Option<Sesion> {
    let Posicion { indice, segundos } = posicion_de(e)?;
    let rutas = e.rutas_cola.as_ref()?.iter().map(|r| r.to_string_lossy().into_owned()).collect();
    Some(Sesion { rutas, indice, segundos })
}

pub fn guardar(b: &Biblioteca, e: &Estado) {
    if let Some(s) = sesion_de(e) {
        if let Err(error) = b.poner_sesion(&s) {
            eprintln!("No se pudo guardar la sesión: {error}");
        }
    }
}

/// La pista que suena, para el historial.
struct Oyendo {
    indice: Option<usize>,
    ruta: String,
    /// Segundos que han sonado de verdad (sin contar saltos).
    oido: f64,
    ultima: f64,
    apuntada: bool,
}

/// Cuánto tiene que sonar una pista de `duracion` para contar.
fn umbral(duracion: Option<f64>) -> f64 {
    match duracion {
        Some(d) if d > 0.0 => (d / 2.0).min(ESCUCHA_MAX),
        _ => ESCUCHA_SIN_DURACION_S,
    }
}

struct PuntoGuardado {
    cola: std::sync::Weak<Vec<PathBuf>>,
    reproduccion: Reproduccion,
    indice: Option<usize>,
    posicion: f64,
}

impl PuntoGuardado {
    fn de(cola: &Arc<Vec<PathBuf>>, e: &Estado) -> Self {
        Self { cola: Arc::downgrade(cola), reproduccion: e.reproduccion, indice: e.indice, posicion: e.posicion }
    }

    fn misma_cola(&self, cola: &Arc<Vec<PathBuf>>) -> bool {
        self.cola.as_ptr() == Arc::as_ptr(cola)
    }
}

/// El vigía: historial, estadísticas de escucha y punto de la sesión.
pub fn iniciar(motor: Manejador, biblioteca: Arc<Mutex<Biblioteca>>, estadisticas: Arc<Registro>) {
    let _ = std::thread::Builder::new().name("vigia-sesion".into()).spawn(move || {
        let mut oyendo: Option<Oyendo> = None;
        let mut sin_guardar = 0.0; // segundos sumados a las estadísticas que aún no se han guardado
        let mut guardada: Option<PuntoGuardado> = None;
        let mut pasos = 0u32;
        let mut antes = (Reproduccion::Detenido, None::<usize>);
        loop {
            std::thread::sleep(PASO);
            let e = motor.estado();
            // ---- historial ----
            match (&e.ruta, e.reproduccion) {
                (Some(ruta), r) if r != Reproduccion::Detenido => {
                    let otra = oyendo.as_ref().is_none_or(|o| &o.ruta != ruta || o.indice != e.indice);
                    if otra {
                        oyendo = Some(Oyendo { indice: e.indice, ruta: ruta.clone(), oido: 0.0, ultima: e.posicion, apuntada: false });
                    }
                    if let Some(o) = &mut oyendo {
                        let avance = e.posicion - o.ultima;
                        // Un salto (búsqueda, «Anterior») no cuenta como escuchado.
                        if r == Reproduccion::Reproduciendo && avance > 0.0 && avance < PASOS_HASTA_SALTO * PASO.as_secs_f64() {
                            o.oido += avance;
                            estadisticas.sumar(avance);
                            sin_guardar += avance;
                        }
                        o.ultima = e.posicion;
                        if !o.apuntada && o.oido >= umbral(e.duracion) {
                            match bloquear(&biblioteca).historial_apuntar(&o.ruta, ahora()) {
                                Ok(()) => {
                                    o.apuntada = true;
                                    motor.enviar(Comando::Escuchada(PathBuf::from(&o.ruta)));
                                }
                                Err(error) => eprintln!("No se pudo registrar la escucha: {error}"),
                            }
                        }
                    }
                }
                _ => oyendo = None,
            }
            // ---- estadísticas ----
            if sin_guardar >= GUARDAR_ESCUCHADO_S || (sin_guardar > 0.0 && e.reproduccion != Reproduccion::Reproduciendo) {
                match estadisticas.guardar() {
                    Ok(()) => sin_guardar = 0.0,
                    Err(error) => eprintln!("No se pudo guardar lo escuchado: {error}"),
                }
            }
            // ---- sesión ----
            pasos += 1;
            let ahora_es = (e.reproduccion, e.indice);
            let cambio_cola = e.rutas_cola.as_ref().is_some_and(|nueva| {
                guardada.as_ref().is_none_or(|p| !p.misma_cola(nueva))
            });
            if cambio_cola || pasos >= GUARDAR_CADA || ahora_es != antes {
                pasos = 0;
                antes = ahora_es;
                let Some(rutas) = &e.rutas_cola else { continue };
                if guardada.as_ref().is_some_and(|p| {
                    p.misma_cola(rutas) && p.reproduccion == e.reproduccion && p.indice == e.indice && p.posicion == e.posicion
                }) {
                    continue;
                }
                // El motor publica una Arc nueva al sustituir o reordenar la cola.
                // Si falla el guardado, la siguiente vuelta reintenta la misma operación.
                let resultado = if cambio_cola {
                    let Some(s) = sesion_de(&e) else { continue };
                    bloquear(&biblioteca).poner_sesion(&s)
                } else {
                    let Some(punto) = posicion_de(&e) else { continue };
                    bloquear(&biblioteca).poner_posicion(&punto)
                };
                match resultado {
                    Ok(()) => guardada = Some(PuntoGuardado::de(rutas, &e)),
                    Err(error) => eprintln!("No se pudo guardar la sesión: {error}"),
                }
            }
        }
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn umbral_de_escucha() {
        assert_eq!(umbral(Some(60.0)), 30.0);
        assert_eq!(umbral(Some(900.0)), ESCUCHA_MAX);
        assert_eq!(umbral(None), 30.0);
    }

    #[test]
    fn la_sesion_sigue_a_la_cola_de_la_biblioteca() {
        let mut e = Estado {
            reproduccion: Reproduccion::Pausado,
            indice: Some(1),
            ruta: Some("/b".into()),
            posicion: 7.0,
            rutas_cola: Some(Arc::new(vec!["/a".into(), "/b".into()])),
            ..Default::default()
        };
        assert_eq!(sesion_de(&e), Some(Sesion { rutas: vec!["/a".into(), "/b".into()], indice: Some(1), segundos: 7.0 }));
        e.ruta = Some("/otra".into());
        assert_eq!(sesion_de(&e), None);
        e.reproduccion = Reproduccion::Detenido;
        assert_eq!(sesion_de(&e).unwrap().indice, None);
        e.rutas_cola = None;
        assert_eq!(sesion_de(&e), None);
    }
}
