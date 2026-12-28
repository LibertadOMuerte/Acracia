//! Interruptor EXCLUSIVO / SISTEMA (§6) y sus comandos de Tauri.
//!
//! - **Exclusivo**: el reproductor tiene el DAC y aplica la EQ él mismo, a
//!   la frecuencia nativa. `sistema.txt` de APO queda sin órdenes y las
//!   órdenes propias de `config.txt` vuelven a estar como estaban.
//! - **Sistema**: la misma EQ va a Equalizer APO para todo Windows (FIR
//!   exacto por frecuencia, `fir.rs`), el reproductor suelta el modo
//!   exclusivo (sigue sonando por la misma salida en compartido, donde APO
//!   la ecualiza) y su propio PEQ se apaga: **nunca dos veces** (regla 1).
//!   Cada cambio de la EQ se vuelve a escribir para APO (agrupando los
//!   cambios seguidos de un arrastre).
//! - **Siempre en Windows** (`Ajustes::siempre`, activado por defecto): en modo exclusivo la EQ también se queda escrita para
//!   APO, para que lo que suene por Windows (si se olvida volver del
//!   exclusivo) no llegue al DAC sin la EQ y sin su preamp negativo, mucho
//!   más fuerte. El flujo exclusivo del reproductor no pasa por APO, así que
//!   no se aplica dos veces. Solo se quita si se apaga el ecualizador (la
//!   EQ apagada se escribe como «nada que aplicar») o esta opción.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use super::apo::{self, Apo, Extremo};
use super::archivos::{self, Plan, Propias};
use super::fir;
use crate::audio::motor::Comando;
use crate::audio::peq::Config;
use crate::biblioteca::Biblioteca;
use crate::bloquear;
use crate::tiempo::MS_POR_SEGUNDO;

/// Ajuste donde se guarda el modo y lo demás de esta sección.
const CLAVE: &str = "modo_eq";
/// Tiempo máximo esperando a que se escriba la EQ para APO (cambio de modo).
const PLAZO_ESCRITURA: Duration = Duration::from_secs(60);
/// Durante un arrastre se escribe el último cambio cuando paran tanto.
const PAUSA_ARRASTRE: Duration = Duration::from_millis(350);
/// Frecuencias de un dispositivo que se aceptan para preparar su FIR.
const FRECUENCIA_MIN: u32 = 8_000;
const FRECUENCIA_MAX: u32 = 768_000;
/// Frecuencias para las que se enseña la precisión (además de la de la salida).
const FRECUENCIAS_PRECISION: [u32; 2] = [44_100, 48_000];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Modo {
    #[default]
    Exclusivo,
    Sistema,
}

fn verdadero() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ajustes {
    #[serde(default)]
    pub modo: Modo,
    /// Apagar las demás órdenes de `config.txt` mientras dure el modo
    /// sistema (si no, se suman a la EQ).
    #[serde(default = "verdadero")]
    pub apagar_resto: bool,
    /// Salida de Windows elegida a mano para la EQ del sistema (vacío: la
    /// del DAC elegido en el reproductor).
    #[serde(default)]
    pub extremo: String,
    /// Dejar la EQ en APO también en modo exclusivo.
    #[serde(default = "verdadero")]
    pub siempre: bool,
}

impl Default for Ajustes {
    fn default() -> Self {
        Ajustes { modo: Modo::Exclusivo, apagar_resto: true, extremo: String::new(), siempre: true }
    }
}

/// A dónde va la EQ en modo sistema.
#[derive(Debug, Clone, Serialize)]
pub struct Destino {
    pub ruta_config: String,
    pub extremo: Extremo,
    pub simulado: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Archivo {
    pub frecuencia: u32,
    pub coeficientes: usize,
    pub ms: f64,
    /// Diferencia con el reproductor (dB) y dónde (Hz).
    pub error_db: f64,
    pub error_hz: f64,
}

/// Última escritura para APO.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Escritura {
    pub fecha: String,
    pub modo: Modo,
    pub firma: String,
    pub archivos: Vec<Archivo>,
    pub error: Option<String>,
    /// Ruta de `sistema.txt`.
    pub ruta: Option<String>,
}

struct Trabajo {
    config: Config,
    /// `None`: dejar APO en modo exclusivo.
    destino: Option<Destino>,
    ruta_config: Option<String>,
    apagar_resto: bool,
    respuesta: Option<mpsc::Sender<Escritura>>,
}

struct Global {
    activo: AtomicBool,
    ocupado: AtomicBool,
    ajustes: Mutex<Ajustes>,
    destino: Mutex<Option<Destino>>,
    /// En modo exclusivo con `siempre`: a dónde va la EQ que se deja en APO.
    fijo: Mutex<Option<Destino>>,
    ultima: Mutex<Option<Escritura>>,
    aviso: Mutex<Option<String>>,
    canal: Mutex<Option<mpsc::Sender<Trabajo>>>,
    /// Perfiles de escucha: la EQ de cada otra salida de Windows (id de
    /// endpoint, EQ). Van a APO cada una bajo su `Device:`, junto a la de la
    /// salida en uso.
    otras: Mutex<Vec<(String, Config)>>,
}

static G: OnceLock<Global> = OnceLock::new();

fn g() -> &'static Global {
    G.get_or_init(|| Global {
        activo: AtomicBool::new(false),
        ocupado: AtomicBool::new(false),
        ajustes: Mutex::new(Ajustes::default()),
        destino: Mutex::new(None),
        fijo: Mutex::new(None),
        ultima: Mutex::new(None),
        aviso: Mutex::new(None),
        canal: Mutex::new(None),
        otras: Mutex::new(Vec::new()),
    })
}

/// ¿Está en modo sistema (la EQ la aplica APO)?
pub fn activo() -> bool {
    g().activo.load(Ordering::Acquire)
}

/// ¿Está la EQ escrita para Windows ahora (modo sistema, o exclusivo con
/// «dejarla también en Windows»)?
pub fn eq_en_windows() -> bool {
    activo() || (bloquear(&g().ajustes).siempre && bloquear(&g().fijo).is_some())
}

/// La configuración que debe usar el motor: en modo sistema, la misma pero
/// apagada (la aplica APO; el reproductor no la suma).
pub fn para_motor(config: &Config) -> Config {
    if activo() {
        Config { activado: false, ..config.clone() }
    } else {
        config.clone()
    }
}

/// Perfiles de escucha: la EQ de cada otra salida de Windows. Devuelve si
/// cambió (entonces hay que volver a escribir con `al_cambiar_peq`).
pub fn fijar_otras(otras: Vec<(String, Config)>) -> bool {
    let mut o = bloquear(&g().otras);
    let cambia = *o != otras;
    *o = otras;
    cambia
}

/// Tras cambiar la EQ: en modo sistema, se reescribe para APO (agrupando
/// los cambios seguidos).
pub fn al_cambiar_peq(config: &Config) {
    let destino = if activo() {
        bloquear(&g().destino).clone()
    } else {
        // Exclusivo: solo si la EQ se deja también en Windows.
        let fijo = bloquear(&g().fijo).clone();
        if fijo.is_none() || !bloquear(&g().ajustes).siempre {
            return;
        }
        fijo
    };
    let apagar_resto = bloquear(&g().ajustes).apagar_resto;
    let ruta_config = destino.as_ref().map(|d| d.ruta_config.clone());
    enviar(Trabajo { config: config.clone(), destino, ruta_config, apagar_resto, respuesta: None });
}

fn enviar(t: Trabajo) {
    let canal = bloquear(&g().canal).clone();
    match canal {
        Some(c) => {
            let _ = c.send(t);
        }
        None => {
            // Sin hilo (pruebas): en el momento.
            let r = escribir(&t, &mut Cache::new());
            guardar_escritura(r, t.respuesta);
        }
    }
}

fn guardar_escritura(e: Escritura, respuesta: Option<mpsc::Sender<Escritura>>) {
    *bloquear(&g().ultima) = Some(e.clone());
    if let Some(r) = respuesta {
        let _ = r.send(e);
    }
}

/// Escribe y espera el resultado (cambio de modo).
fn escribir_ya(t: Trabajo) -> Escritura {
    let (tx, rx) = mpsc::channel();
    enviar(Trabajo { respuesta: Some(tx), ..t });
    rx.recv_timeout(PLAZO_ESCRITURA)
        .unwrap_or_else(|_| Escritura { error: Some("Se agotó el tiempo escribiendo la EQ para APO.".into()), ..Default::default() })
}

/// Respuestas al impulso ya calculadas, por firma de la EQ: con varias
/// salidas, cada cambio de la EQ en uso no recalcula las de las demás.
type Cache = HashMap<String, BTreeMap<u32, fir::Impulso>>;

fn hilo(rx: mpsc::Receiver<Trabajo>) {
    crate::audio::peq::sin_denormales();
    let mut cache = Cache::new();
    while let Ok(mut t) = rx.recv() {
        // Durante un arrastre llegan muchos cambios: se escribe el último
        // cuando paran `PAUSA_ARRASTRE` (los cambios de modo no esperan).
        while t.respuesta.is_none() {
            match rx.recv_timeout(PAUSA_ARRASTRE) {
                Ok(n) => t = n,
                Err(_) => break,
            }
        }
        g().ocupado.store(true, Ordering::Release);
        let e = escribir(&t, &mut cache);
        g().ocupado.store(false, Ordering::Release);
        guardar_escritura(e, t.respuesta);
    }
}

/// Fecha y hora UTC (los archivos de APO solo la llevan de comentario).
fn fecha() -> String {
    let f = crate::tiempo::ahora_utc();
    format!("{:04}-{:02}-{:02} {:02}:{:02} UTC", f.anio, f.mes, f.dia, f.hora, f.minuto)
}

/// Respuestas al impulso de `config` a las frecuencias de siempre y a la
/// de la salida (`propia`), del caché si ya se calcularon.
fn impulsos(config: &Config, propia: Option<u32>, cache: &mut Cache) -> BTreeMap<u32, fir::Impulso> {
    let mut frecuencias = fir::FRECUENCIAS.to_vec();
    if let Some(f) = propia.filter(|f| (FRECUENCIA_MIN..=FRECUENCIA_MAX).contains(f) && !frecuencias.contains(f)) {
        frecuencias.push(f);
        frecuencias.sort_unstable();
    }
    let firma = archivos::firma(config);
    let hechos = cache.entry(firma).or_default();
    let faltan: Vec<u32> = frecuencias.iter().copied().filter(|f| !hechos.contains_key(f)).collect();
    // Una frecuencia por hilo: ~0.1–0.5 s en total.
    let nuevos: Vec<(u32, fir::Impulso)> = std::thread::scope(|s| {
        let hilos: Vec<_> = faltan
            .iter()
            .map(|&fs| {
                s.spawn(move || {
                    crate::audio::peq::sin_denormales();
                    fir::impulso(config, fs).map(|i| (fs, i))
                })
            })
            .collect();
        hilos.into_iter().filter_map(|h| h.join().ok().flatten()).collect()
    });
    hechos.extend(nuevos);
    hechos.iter().filter(|(f, _)| frecuencias.contains(f)).map(|(f, i)| (*f, i.clone())).collect()
}

fn escribir(t: &Trabajo, cache: &mut Cache) -> Escritura {
    let fecha = fecha();
    let firma = archivos::firma(&t.config);
    let modo = if t.destino.is_some() { Modo::Sistema } else { Modo::Exclusivo };
    let mut e = Escritura { fecha: fecha.clone(), modo, firma: firma.clone(), ..Default::default() };
    let Some(ruta) = t.destino.as_ref().map(|d| d.ruta_config.clone()).or_else(|| t.ruta_config.clone()) else {
        return e;
    };
    let ruta = PathBuf::from(ruta);
    e.ruta = Some(archivos::carpeta(&ruta).join(archivos::ARCHIVO).to_string_lossy().into_owned());
    let resultado = match &t.destino {
        None => archivos::aplicar(&ruta, None, t.apagar_resto, &fecha),
        Some(d) => {
            // Las otras salidas con su propia EQ (perfiles de escucha), nunca
            // la que está en uso. También las desconectadas: al enchufarlas,
            // APO ya tiene su EQ. (Si APO no está en una salida, la ignora.)
            let otras = bloquear(&g().otras).clone();
            let extremos: Vec<(Extremo, Config)> = if otras.is_empty() {
                Vec::new()
            } else {
                let apo = apo::detectar();
                otras
                    .into_iter()
                    .filter_map(|(id, c)| {
                        let guid = apo::guid_de(&id).filter(|g| *g != d.extremo.guid.to_ascii_lowercase())?;
                        let x = apo.extremo(&id).cloned().unwrap_or(Extremo {
                            id,
                            guid,
                            nombre: "salida desconectada ahora".into(),
                            con_apo: false,
                            mejoras_desactivadas: false,
                            frecuencia: None,
                            predeterminado: false,
                        });
                        Some((x, c))
                    })
                    .collect()
            };
            let principal = impulsos(&t.config, d.extremo.frecuencia, cache);
            let mut secciones = vec![archivos::Seccion {
                config: &t.config,
                firma: firma.clone(),
                guid: Some(d.extremo.guid.clone()),
                nombre_dispositivo: Some(d.extremo.nombre.clone()),
                impulsos: principal,
            }];
            for (x, c) in &extremos {
                secciones.push(archivos::Seccion {
                    config: c,
                    firma: archivos::firma(c),
                    guid: Some(x.guid.clone()),
                    nombre_dispositivo: Some(x.nombre.clone()),
                    impulsos: if c.activado && !c.plana() { impulsos(c, x.frecuencia, cache) } else { BTreeMap::new() },
                });
            }
            // El caché guarda solo las EQ que siguen en uso.
            let vivas: Vec<String> = secciones.iter().map(|s| s.firma.clone()).collect();
            cache.retain(|f, _| vivas.contains(f));
            let plan = Plan { secciones, fecha: fecha.clone() };
            archivos::aplicar(&ruta, Some(&plan), t.apagar_resto, &fecha)
        }
    };
    match resultado {
        Ok(r) => {
            e.archivos = r
                .archivos
                .iter()
                .map(|&(fs, n, db, hz)| Archivo { frecuencia: fs, coeficientes: n, ms: n as f64 * MS_POR_SEGUNDO / fs as f64, error_db: db, error_hz: hz })
                .collect()
        }
        Err(m) => e.error = Some(m),
    }
    e
}

fn leer_ajustes(b: &Biblioteca) -> Ajustes {
    b.ajuste(CLAVE).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn guardar_ajustes(app: &crate::App, a: &Ajustes) {
    *bloquear(&g().ajustes) = a.clone();
    if let Err(e) = crate::poner_ajuste_json(&crate::bib(app), CLAVE, a) {
        eprintln!("modo sistema: no se pudieron guardar los ajustes: {e}");
    }
}

/// La salida de Windows que corresponde a la salida elegida en el
/// reproductor.
fn extremo_de(apo: &Apo, elegido: &str, enlace_asio: Option<&str>) -> Result<String, String> {
    let predeterminado = || apo.extremos.iter().find(|e| e.predeterminado).map(|e| e.id.clone());
    if apo.simulado {
        return Ok(apo.extremos[0].id.clone());
    }
    if let Some(id) = elegido.strip_prefix("wasapi:").or_else(|| elegido.strip_prefix("wasapi-compartido:")) {
        return if id == "predeterminado" || id.is_empty() {
            predeterminado().ok_or_else(|| "Windows no tiene una salida predeterminada.".into())
        } else {
            Ok(id.to_string())
        };
    }
    if let Some(driver) = elegido.strip_prefix("asio:") {
        if let Some(id) = enlace_asio.filter(|e| !e.is_empty() && *e != "ninguno" && apo.extremo(e).is_some()) {
            return Ok(id.to_string());
        }
        let parecidos: Vec<&Extremo> =
            apo.extremos.iter().filter(|e| crate::audio::volumen::parecido(driver, &e.nombre)).collect();
        return match parecidos.as_slice() {
            [uno] => Ok(uno.id.clone()),
            _ => Err(format!(
                "No sé qué salida de Windows es el DAC del driver ASIO «{driver}». Elígela en «Salida de Windows»."
            )),
        };
    }
    Err(format!(
        "La salida elegida ({elegido}) no es de Windows. Elige la del DAC en «Salida de Windows»."
    ))
}

/// Comprueba que se puede poner el modo sistema y a dónde iría la EQ.
fn resolver(apo: &Apo, ajustes: &Ajustes, elegido: &str, enlace_asio: Option<&str>) -> Result<Destino, String> {
    if !apo.aplica {
        return Err(apo.detalle.clone().unwrap_or_else(|| "El modo sistema solo existe en Windows (Equalizer APO).".into()));
    }
    let Some(ruta) = apo.ruta_config.clone().filter(|_| apo.instalado) else {
        return Err(format!(
            "Equalizer APO no está instalado. Instálalo desde {}, marca tu DAC en su Device Selector, reinicia Windows y vuelve a pulsar SISTEMA.",
            apo::DESCARGA
        ));
    };
    let id = if ajustes.extremo.is_empty() { extremo_de(apo, elegido, enlace_asio)? } else { ajustes.extremo.clone() };
    let Some(e) = apo.extremo(&id) else {
        return Err("La salida de Windows elegida no está activa ahora (¿desconectada?).".into());
    };
    if !e.con_apo {
        return Err(format!(
            "Equalizer APO está instalado, pero no en «{}». Pulsa «Device Selector…», marca esa salida, acepta y reinicia Windows.",
            e.nombre
        ));
    }
    Ok(Destino { ruta_config: ruta, extremo: e.clone(), simulado: apo.simulado })
}

/// Salida para el motor en modo sistema: la misma, en compartido.
fn dispositivo_motor(d: &Destino, elegido: &str) -> String {
    if d.simulado {
        elegido.to_string()
    } else {
        format!("wasapi-compartido:{}", d.extremo.id)
    }
}

/// Al arrancar: la salida y la EQ con las que empieza el motor. Si estaba
/// en modo sistema y APO ya no sirve, vuelve al exclusivo y lo avisa.
pub fn al_arrancar(b: &Biblioteca, elegido: &str, config: &Config) -> (String, Config) {
    let mut a = leer_ajustes(b);
    *bloquear(&g().ajustes) = a.clone();
    if a.modo != Modo::Sistema {
        // La EQ se queda también en Windows: se escribe al arrancar el hilo
        // (`iniciar`), sin retrasar el arranque.
        if a.siempre {
            let apo = apo::detectar();
            *bloquear(&g().fijo) = resolver(&apo, &a, elegido, b.enlace_asio(elegido).as_deref()).ok();
        }
        return (elegido.to_string(), config.clone());
    }
    let apo = apo::detectar();
    match resolver(&apo, &a, elegido, b.enlace_asio(elegido).as_deref()) {
        Ok(d) => {
            let motor = dispositivo_motor(&d, elegido);
            *bloquear(&g().destino) = Some(d);
            g().activo.store(true, Ordering::Release);
            (motor, para_motor(config))
        }
        Err(e) => {
            *bloquear(&g().aviso) = Some(format!("Se volvió al modo exclusivo al arrancar: {e}"));
            a.modo = Modo::Exclusivo;
            *bloquear(&g().ajustes) = a.clone();
            if let Ok(t) = serde_json::to_string(&a) {
                let _ = b.poner_ajuste(CLAVE, &t);
            }
            // La EQ de APO se queda como estaba; se deja en exclusivo si
            // APO sigue ahí.
            if apo.instalado {
                enviar(Trabajo {
                    config: config.clone(),
                    destino: None,
                    ruta_config: apo.ruta_config.clone(),
                    apagar_resto: a.apagar_resto,
                    respuesta: None,
                });
            }
            (elegido.to_string(), config.clone())
        }
    }
}

/// Arranca el hilo que escribe para APO y, en modo sistema, vuelve a
/// escribir la EQ (por si se cambió `config.txt` con el reproductor cerrado).
pub fn iniciar(app: &AppHandle) {
    let (tx, rx) = mpsc::channel::<Trabajo>();
    // Lo que se encoló antes de tener hilo se escribió en el momento.
    *bloquear(&g().canal) = Some(tx);
    std::thread::Builder::new().name("sistema-apo".into()).spawn(move || hilo(rx)).ok();
    if activo() || bloquear(&g().fijo).is_some() {
        if let Some(a) = app.try_state::<crate::App>() {
            let config = bloquear(&a.peq).clone();
            al_cambiar_peq(&config);
        }
    }
}

fn elegido(app: &crate::App) -> String {
    crate::bib(app).ajuste("dispositivo").unwrap_or_else(|| app.motor.estado().dispositivo)
}

/// El usuario elige otra salida en el reproductor. `peq`: la EQ de la
/// salida nueva (perfiles de escucha), ya puesta en `app.peq`: el motor la
/// recibe en la misma orden que la salida.
pub fn elegir_dispositivo(app: &crate::App, id: &str, peq: Option<Config>) {
    if !activo() {
        app.motor.enviar(Comando::ElegirDispositivo { id: id.to_string(), peq: peq.clone() });
        // La EQ que se deja en Windows sigue a la salida elegida.
        let a = bloquear(&g().ajustes).clone();
        if a.siempre {
            let apo = apo::detectar();
            let enlace = crate::bib(app).enlace_asio(id);
            let nuevo = resolver(&apo, &a, id, enlace.as_deref()).ok();
            let cambia = nuevo.as_ref().map(|d| &d.extremo.id) != bloquear(&g().fijo).as_ref().map(|d| &d.extremo.id);
            if cambia {
                if let Some(d) = nuevo {
                    *bloquear(&g().fijo) = Some(d);
                }
            }
            // Siempre: puede haber cambiado la EQ o las de las otras salidas.
            al_cambiar_peq(&bloquear(&app.peq).clone());
        }
        return;
    }
    let a = bloquear(&g().ajustes).clone();
    let apo = apo::detectar();
    let enlace = crate::bib(app).enlace_asio(id);
    match resolver(&apo, &a, id, enlace.as_deref()) {
        Ok(d) => {
            let motor = dispositivo_motor(&d, id);
            *bloquear(&g().destino) = Some(d);
            app.motor.enviar(Comando::ElegirDispositivo { id: motor, peq: peq.as_ref().map(para_motor) });
            al_cambiar_peq(&bloquear(&app.peq).clone());
        }
        Err(e) => {
            pasar_a_exclusivo(app, &apo, &a);
            *bloquear(&g().aviso) = Some(format!("Se volvió al modo exclusivo: {e}"));
            // Ya en exclusivo: el motor recibe la EQ entera con la salida.
            app.motor.enviar(Comando::ElegirDispositivo { id: id.to_string(), peq: Some(bloquear(&app.peq).clone()) });
        }
    }
}

/// Pone el modo en exclusivo (no toca el motor). Con `siempre`, la EQ se
/// queda en APO para el resto de Windows; si no, APO se queda sin ella.
fn pasar_a_exclusivo(app: &crate::App, apo: &Apo, a: &Ajustes) -> Escritura {
    let destino = bloquear(&g().destino).take().or_else(|| bloquear(&g().fijo).take());
    g().activo.store(false, Ordering::Release);
    let config = bloquear(&app.peq).clone();
    let fijo = if a.siempre {
        destino.clone().or_else(|| {
            let elegido = elegido(app);
            let enlace = crate::bib(app).enlace_asio(&elegido);
            resolver(apo, a, &elegido, enlace.as_deref()).ok()
        })
    } else {
        None
    };
    let ruta_config = destino.map(|d| d.ruta_config).or_else(|| apo.ruta_config.clone());
    let e = if let Some(d) = fijo {
        *bloquear(&g().fijo) = Some(d.clone());
        escribir_ya(Trabajo { config, destino: Some(d), ruta_config: None, apagar_resto: a.apagar_resto, respuesta: None })
    } else if ruta_config.is_some() {
        escribir_ya(Trabajo { config, destino: None, ruta_config, apagar_resto: a.apagar_resto, respuesta: None })
    } else {
        Escritura::default()
    };
    guardar_ajustes(app, &Ajustes { modo: Modo::Exclusivo, ..a.clone() });
    e
}

#[derive(Debug, Clone, Serialize)]
pub struct Precision {
    pub frecuencia: u32,
    /// Lo que se aparta el FIR que lee APO de la EQ del reproductor (dB).
    pub fir_db: Option<f64>,
    /// Lo que se apartarían los filtros de APO (`Filter:`, Cookbook).
    pub biquads_db: f64,
    pub biquads_hz: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Vista {
    pub modo: Modo,
    pub apagar_resto: bool,
    /// La EQ se deja también en Windows en modo exclusivo.
    pub siempre: bool,
    /// Ahora mismo (en exclusivo) la EQ está puesta en APO para Windows.
    pub en_windows: bool,
    /// Salida de Windows elegida a mano ("" = automática).
    pub extremo: String,
    pub apo: Apo,
    /// Salida de Windows a la que va (o iría) la EQ.
    pub destino: Option<Extremo>,
    /// Por qué no se puede poner el modo sistema ahora.
    pub motivo: Option<String>,
    pub propias: Option<Propias>,
    pub escritura: Option<Escritura>,
    pub ocupado: bool,
    pub aviso: Option<String>,
    pub precision: Vec<Precision>,
    /// Preamp que pone APO a la frecuencia del dispositivo (dB).
    pub preamp_db: f64,
    pub dispositivo_motor: String,
    pub carpeta: Option<String>,
}

fn vista(app: &crate::App) -> Vista {
    let a = bloquear(&g().ajustes).clone();
    let apo = apo::detectar();
    let elegido = elegido(app);
    let enlace = crate::bib(app).enlace_asio(&elegido);
    let resuelto = resolver(&apo, &a, &elegido, enlace.as_deref());
    let destino = match &resuelto {
        Ok(d) => Some(d.extremo.clone()),
        Err(_) => {
            let id = if a.extremo.is_empty() { extremo_de(&apo, &elegido, enlace.as_deref()).ok() } else { Some(a.extremo.clone()) };
            id.and_then(|id| apo.extremo(&id).cloned())
        }
    };
    let config = bloquear(&app.peq).clone();
    let escritura = bloquear(&g().ultima).clone();
    let firma = archivos::firma(&config);
    let mut frecuencias = FRECUENCIAS_PRECISION.to_vec();
    if let Some(f) = destino.as_ref().and_then(|d| d.frecuencia) {
        if !frecuencias.contains(&f) {
            frecuencias.push(f);
        }
    }
    let precision = frecuencias
        .iter()
        .map(|&fs| {
            let (biquads_db, biquads_hz) = fir::diferencia_biquads(&config, fs as f64);
            let fir_db = escritura
                .as_ref()
                .filter(|e| e.firma == firma && e.modo == Modo::Sistema)
                .and_then(|e| e.archivos.iter().find(|x| x.frecuencia == fs))
                .map(|x| x.error_db);
            Precision { frecuencia: fs, fir_db, biquads_db, biquads_hz }
        })
        .collect();
    let fs = destino.as_ref().and_then(|d| d.frecuencia).unwrap_or(fir::FRECUENCIA_WINDOWS);
    let carpeta = apo.ruta_config.clone();
    let propias = carpeta.as_ref().filter(|_| apo.instalado).map(|c| archivos::propias(&std::fs::read(PathBuf::from(c).join("config.txt")).unwrap_or_default()));
    Vista {
        modo: if activo() { Modo::Sistema } else { Modo::Exclusivo },
        apagar_resto: a.apagar_resto,
        siempre: a.siempre,
        en_windows: activo() || (a.siempre && bloquear(&g().fijo).is_some()),
        extremo: a.extremo.clone(),
        motivo: resuelto.err(),
        destino,
        propias,
        escritura,
        ocupado: g().ocupado.load(Ordering::Acquire),
        aviso: bloquear(&g().aviso).take(),
        precision,
        preamp_db: fir::preamp_sistema(&config, fs as f64),
        dispositivo_motor: app.motor.estado().dispositivo,
        carpeta,
        apo,
    }
}

fn definir(app: &crate::App, modo: Option<Modo>, apagar_resto: Option<bool>, extremo: Option<String>, siempre: Option<bool>) -> Result<Vista, String> {
    let antes = bloquear(&g().ajustes).clone();
    let mut a = antes.clone();
    if let Some(x) = siempre {
        a.siempre = x;
    }
    if let Some(x) = apagar_resto {
        a.apagar_resto = x;
    }
    if let Some(x) = extremo {
        a.extremo = x;
    }
    let objetivo = modo.unwrap_or(if activo() { Modo::Sistema } else { Modo::Exclusivo });
    let elegido = elegido(app);
    let config = bloquear(&app.peq).clone();
    let apo = apo::detectar();
    match objetivo {
        Modo::Sistema => {
            let enlace = crate::bib(app).enlace_asio(&elegido);
            let d = match resolver(&apo, &a, &elegido, enlace.as_deref()) {
                Ok(d) => d,
                Err(e) => {
                    // Los ajustes del diálogo se guardan aunque no se pueda.
                    if !activo() {
                        guardar_ajustes(app, &Ajustes { modo: Modo::Exclusivo, ..a });
                    }
                    return Err(e);
                }
            };
            let e = escribir_ya(Trabajo {
                config: config.clone(),
                destino: Some(d.clone()),
                ruta_config: None,
                apagar_resto: a.apagar_resto,
                respuesta: None,
            });
            if let Some(err) = e.error {
                return Err(err);
            }
            let motor = dispositivo_motor(&d, &elegido);
            *bloquear(&g().destino) = Some(d);
            let estaba = g().activo.swap(true, Ordering::AcqRel);
            guardar_ajustes(app, &Ajustes { modo: Modo::Sistema, ..a });
            // Primero se apaga el PEQ del reproductor y después se suelta el
            // exclusivo: en ningún momento suenan las dos EQ.
            if !estaba {
                // La comparación A/B no tiene sentido con la EQ en APO.
                app.motor.enviar(Comando::Comparar(None));
                app.motor.enviar(Comando::Peq(para_motor(&config)));
            }
            if app.motor.estado().dispositivo != motor {
                app.motor.enviar(Comando::ElegirDispositivo { id: motor, peq: None });
            }
        }
        Modo::Exclusivo => {
            let estaba = activo();
            let e = pasar_a_exclusivo(app, &apo, &a);
            if estaba {
                if app.motor.estado().dispositivo != elegido {
                    app.motor.enviar(Comando::ElegirDispositivo { id: elegido.clone(), peq: None });
                }
                app.motor.enviar(Comando::Peq(config));
            }
            if let Some(err) = e.error {
                *bloquear(&g().aviso) = Some(format!("Modo exclusivo puesto, pero no se pudo quitar la EQ de Equalizer APO: {err}"));
            }
        }
    }
    Ok(vista(app))
}

// ---------- Comandos de Tauri ----------

#[tauri::command]
pub async fn sistema_estado(app: AppHandle) -> Result<Vista, String> {
    tauri::async_runtime::spawn_blocking(move || vista(&app.state::<crate::App>())).await.map_err(|e| e.to_string())
}

/// Cambia el modo (`exclusivo` / `sistema`) y los ajustes del diálogo.
#[tauri::command]
pub async fn sistema_definir(
    app: AppHandle,
    modo: Option<Modo>,
    apagar_resto: Option<bool>,
    extremo: Option<String>,
    siempre: Option<bool>,
) -> Result<Vista, String> {
    tauri::async_runtime::spawn_blocking(move || definir(&app.state::<crate::App>(), modo, apagar_resto, extremo, siempre))
        .await
        .map_err(|e| e.to_string())?
}

/// `selector`: Device Selector de APO; `carpeta`: su configuración;
/// `permiso`: dar permiso de escritura (UAC).
#[tauri::command]
pub async fn sistema_abrir(que: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let apo = apo::detectar();
        match que.as_str() {
            "selector" => apo::abrir_selector(&apo),
            "carpeta" => apo::abrir_carpeta(apo.ruta_config.as_deref().ok_or("Equalizer APO no está instalado.")?),
            "permiso" => apo::dar_permiso(apo.ruta_config.as_deref().ok_or("Equalizer APO no está instalado.")?),
            _ => Err("Acción desconocida".into()),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Descarga el instalador oficial de Equalizer APO y lo abre (pide
/// administrador). Devuelve el estado de APO cuando el instalador se cierra.
#[tauri::command]
pub async fn apo_instalar() -> Result<apo::Apo, String> {
    // Una sola instalación a la vez (la Bienvenida y la ventana de APO
    // tienen cada una su botón).
    static INSTALANDO: AtomicBool = AtomicBool::new(false);
    if INSTALANDO.swap(true, Ordering::AcqRel) {
        return Err("Ya se está instalando Equalizer APO.".into());
    }
    let r = tauri::async_runtime::spawn_blocking(|| {
        apo::instalar()?;
        Ok(apo::detectar())
    })
    .await
    .map_err(|e| e.to_string());
    INSTALANDO.store(false, Ordering::Release);
    r?
}

/// Quita del todo lo del reproductor de la configuración de APO (vuelve
/// al modo exclusivo).
#[tauri::command]
pub async fn sistema_quitar(app: AppHandle) -> Result<Vista, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let a = app.state::<crate::App>();
        // Quitarlo del todo también apaga «dejar la EQ en Windows».
        definir(&a, Some(Modo::Exclusivo), None, None, Some(false))?;
        let apo = apo::detectar();
        if let Some(c) = &apo.ruta_config {
            archivos::desinstalar(&PathBuf::from(c))?;
        }
        *bloquear(&g().ultima) = None;
        Ok(vista(&a))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// La salida elegida por el usuario (en modo sistema el motor usa la misma
/// en compartido, pero el selector muestra la elegida).
#[tauri::command]
pub fn dispositivo_elegido(app: tauri::State<'_, crate::App>) -> String {
    elegido(&app)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apo_con(extremos: Vec<Extremo>) -> Apo {
        Apo { aplica: true, instalado: true, ruta_config: Some("C:\\apo\\config".into()), extremos, ..Default::default() }
    }

    fn ext(id: &str, nombre: &str, con_apo: bool, predeterminado: bool) -> Extremo {
        Extremo {
            id: id.into(),
            guid: apo::guid_de(id).unwrap_or_default(),
            nombre: nombre.into(),
            con_apo,
            mejoras_desactivadas: false,
            frecuencia: Some(48_000),
            predeterminado,
        }
    }

    const DAC: &str = "{0.0.0.00000000}.{11111111-2222-3333-4444-555555555555}";
    const ALTAVOCES: &str = "{0.0.0.00000000}.{aaaaaaaa-2222-3333-4444-555555555555}";

    #[test]
    fn a_que_salida_va_la_eq() {
        let apo = apo_con(vec![ext(DAC, "Altavoces (TempoTec Sonata BHD)", true, false), ext(ALTAVOCES, "Altavoces (Realtek)", false, true)]);
        let a = Ajustes::default();
        let d = resolver(&apo, &a, &format!("wasapi:{DAC}"), None).unwrap();
        assert_eq!(d.extremo.id, DAC);
        assert_eq!(dispositivo_motor(&d, "x"), format!("wasapi-compartido:{DAC}"));
        // ASIO: por el nombre del driver o por el enlace del volumen.
        assert_eq!(resolver(&apo, &a, "asio:TempoTec ASIO Driver", None).unwrap().extremo.id, DAC);
        assert_eq!(resolver(&apo, &a, "asio:Otro", Some(DAC)).unwrap().extremo.id, DAC);
        assert!(resolver(&apo, &a, "asio:Otro", None).unwrap_err().contains("ASIO"));
        // Sin APO en esa salida: explica qué hacer.
        let e = resolver(&apo, &a, "wasapi-compartido:predeterminado", None).unwrap_err();
        assert!(e.contains("Realtek") && e.contains("Device Selector"), "{e}");
        // Elegida a mano.
        let a2 = Ajustes { extremo: DAC.into(), ..Default::default() };
        assert_eq!(resolver(&apo, &a2, "simulado:", None).unwrap().extremo.id, DAC);
        assert!(resolver(&apo, &a, "simulado:", None).is_err());
        // APO no instalado.
        let nada = Apo { aplica: true, ..Default::default() };
        assert!(resolver(&nada, &a, &format!("wasapi:{DAC}"), None).unwrap_err().contains("no está instalado"));
    }

    #[test]
    fn fecha_utc() {
        let f = fecha();
        assert_eq!(f.len(), "2026-11-17 06:00 UTC".len(), "{f}");
        assert!(f.starts_with("20"));
    }

    /// De punta a punta con el motor de verdad (salida a archivo) y un APO
    /// simulado en una carpeta: en modo SISTEMA el reproductor saca la pista
    /// tal cual (la EQ la pone APO: nunca dos veces) y APO recibe la EQ; en
    /// EXCLUSIVO el reproductor aplica la EQ y APO no tiene nada.
    /// Necesita `ffmpeg`: `cargo test --lib sistema_de_punta_a_punta -- --ignored`.
    #[test]
    #[ignore]
    fn sistema_de_punta_a_punta() {
        use crate::audio::motor::{Motor, Reproduccion};
        use crate::audio::peq::{Banda, Tipo};
        use std::path::Path;

        let base = std::env::temp_dir().join(format!("sistema-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let apo_dir = base.join("apo");
        std::fs::create_dir_all(&apo_dir).unwrap();
        std::fs::write(apo_dir.join("config.txt"), "Preamp: -6 dB\r\nInclude: example.txt\r\n").unwrap();
        std::env::set_var("REPRODUCTOR_APO_SIMULADO", &apo_dir);
        let pista = base.join("p.flac");
        let ok = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "sine=frequency=1000:duration=1.5,volume=0.3", "-ar", "44100", "-ac", "2", "-sample_fmt", "s16"])
            .arg(&pista)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("sin ffmpeg: no se prueba");
            return;
        }
        let fuente = {
            let mut d = crate::audio::decodificador::Decodificador::abrir(&pista).unwrap();
            let mut v = Vec::new();
            while let Some(crate::audio::formato::Bloque::Entero(b)) = d.siguiente().unwrap() {
                v.extend(b.iter().flat_map(|m| ((m >> 16) as i16).to_le_bytes()));
            }
            v
        };
        let eq = Config {
            bandas: vec![Banda { id: 1, tipo: Tipo::Campana, frecuencia: 1000.0, ganancia_db: -6.0, q: 1.0, activa: true }],
            preamp_auto: false,
            ..Default::default()
        };
        let salida1 = base.join("s1.raw");
        let disp = |p: &Path| format!("archivo:{}", p.display());
        let b = Biblioteca::abrir(&base.join("b.sqlite3")).unwrap();
        b.poner_ajuste("dispositivo", &disp(&salida1)).unwrap();
        let app = crate::App {
            motor: Motor::iniciar_con(disp(&salida1), eq.clone(), Default::default()),
            biblioteca: std::sync::Arc::new(Mutex::new(b)),
            peq: Mutex::new(eq.clone()),
            perfil_b: Mutex::new(None),
            salida: Mutex::new(Default::default()),
            objetivo: Mutex::new(None),
            dir_objetivos: base.join("objetivos"),
            dir_miniaturas: base.join("miniaturas"),
            cache: Default::default(),
            escucha: Mutex::new(Default::default()),
            calidad: Default::default(),
            vigia: crate::biblioteca::vigia::Vigia::parado(),
        };
        let tocar = |app: &crate::App, salida: &Path| -> Vec<u8> {
            app.motor.enviar(Comando::Reproducir { cola: vec![pista.clone()], indice: 0 });
            let t = std::time::Instant::now();
            loop {
                let e = app.motor.estado();
                assert!(e.error.is_none(), "{:?}", e.error);
                if e.indice.is_some() && e.reproduccion == Reproduccion::Detenido && t.elapsed().as_millis() > 200 {
                    break;
                }
                assert!(t.elapsed().as_secs() < 30);
                std::thread::sleep(Duration::from_millis(5));
            }
            std::fs::read(salida).unwrap()
        };

        // SISTEMA: APO recibe la EQ y el reproductor no la aplica.
        let v = definir(&app, Some(Modo::Sistema), None, None, None).expect("modo sistema");
        assert_eq!(v.modo, Modo::Sistema);
        let txt = std::fs::read_to_string(apo_dir.join("ReproductorHiFi").join("sistema.txt")).unwrap();
        assert!(txt.contains(&format!("Convolution: eq-44100-{}.wav", archivos::firma(&eq))), "{txt}");
        assert!(archivos::propias(&std::fs::read(apo_dir.join("config.txt")).unwrap()).activas.is_empty());
        std::thread::sleep(Duration::from_millis(100));
        let s1 = tocar(&app, &salida1);
        assert_eq!(s1, fuente, "en modo sistema el reproductor no aplica la EQ (bit-perfect)");

        // Perfiles de escucha: otra salida de Windows (desconectada ahora)
        // con su EQ va también, bajo su propio Device.
        let monitor = Config { bandas: vec![Banda { id: 1, tipo: Tipo::Agudos, frecuencia: 8000.0, ganancia_db: -4.0, q: 0.7, activa: true }], ..eq.clone() };
        let id_monitor = "{0.0.0.00000000}.{11111111-2222-3333-4444-555555555555}";
        assert!(fijar_otras(vec![(id_monitor.to_string(), monitor.clone())]));
        al_cambiar_peq(&eq);
        std::thread::sleep(Duration::from_millis(1500));
        let txt = std::fs::read_to_string(apo_dir.join("ReproductorHiFi").join("sistema.txt")).unwrap();
        let devices: Vec<&str> = txt.lines().filter(|l| l.starts_with("Device:")).collect();
        assert_eq!(devices, ["Device: {00000000-0000-0000-0000-000000000000}", "Device: {11111111-2222-3333-4444-555555555555}"], "{txt}");
        assert!(txt.contains(&format!("Convolution: eq-44100-{}.wav", archivos::firma(&monitor))), "{txt}");
        assert!(apo_dir.join("ReproductorHiFi").join(archivos::nombre_wav(44_100, &archivos::firma(&monitor))).exists());
        assert!(fijar_otras(Vec::new()));

        // Un cambio de la EQ llega a APO solo.
        let mut eq2 = eq.clone();
        eq2.bandas[0].ganancia_db = -3.0;
        *bloquear(&app.peq) = eq2.clone();
        app.motor.enviar(Comando::Peq(para_motor(&eq2)));
        al_cambiar_peq(&eq2);
        std::thread::sleep(Duration::from_millis(1500));
        let txt = std::fs::read_to_string(apo_dir.join("ReproductorHiFi").join("sistema.txt")).unwrap();
        assert!(txt.contains(&archivos::firma(&eq2)), "{txt}");

        // EXCLUSIVO (con «siempre», lo predeterminado): el reproductor aplica
        // la EQ y APO se la queda para el resto de Windows.
        let salida2 = base.join("s2.raw");
        crate::bib(&app).poner_ajuste("dispositivo", &disp(&salida2)).unwrap();
        let v = definir(&app, Some(Modo::Exclusivo), None, None, None).unwrap();
        assert_eq!(v.modo, Modo::Exclusivo);
        assert!(v.siempre && v.en_windows);
        let txt = std::fs::read_to_string(apo_dir.join("ReproductorHiFi").join("sistema.txt")).unwrap();
        assert!(txt.contains(&format!("Convolution: eq-44100-{}.wav", archivos::firma(&eq2))), "{txt}");
        // Un cambio de la EQ en exclusivo también llega a APO.
        let mut eq3 = eq2.clone();
        eq3.activado = false;
        *bloquear(&app.peq) = eq3.clone();
        al_cambiar_peq(&eq3);
        std::thread::sleep(Duration::from_millis(1500));
        let txt = std::fs::read_to_string(apo_dir.join("ReproductorHiFi").join("sistema.txt")).unwrap();
        assert!(txt.lines().all(|l| l.trim().is_empty() || l.starts_with('#') || l.starts_with("Device:")), "EQ apagada: nada en APO\n{txt}");
        *bloquear(&app.peq) = eq2.clone();
        // Sin «siempre»: APO se queda sin nada y vuelven las órdenes propias.
        let v = definir(&app, None, None, None, Some(false)).unwrap();
        assert!(!v.siempre && !v.en_windows);
        let txt = std::fs::read_to_string(apo_dir.join("ReproductorHiFi").join("sistema.txt")).unwrap();
        assert!(txt.lines().all(|l| l.trim().is_empty() || l.starts_with('#')), "{txt}");
        assert_eq!(archivos::propias(&std::fs::read(apo_dir.join("config.txt")).unwrap()).activas.len(), 2);
        std::thread::sleep(Duration::from_millis(100));
        let s2 = tocar(&app, &salida2);
        assert_ne!(s2, fuente, "en exclusivo el reproductor aplica la EQ");
        // Nivel del seno de 1 kHz: unos 3 dB por debajo de la fuente.
        let rms = |b: &[u8]| -> f64 {
            let v: Vec<f64> = b.chunks_exact(4).map(|c| i32::from_le_bytes(c.try_into().unwrap()) as f64).collect();
            (v.iter().skip(v.len() / 4).take(v.len() / 2).map(|x| x * x).sum::<f64>() / (v.len() / 2) as f64).sqrt()
        };
        let rms16 = |b: &[u8]| -> f64 {
            let v: Vec<f64> = b.chunks_exact(2).map(|c| i16::from_le_bytes(c.try_into().unwrap()) as f64 * 65536.0).collect();
            (v.iter().skip(v.len() / 4).take(v.len() / 2).map(|x| x * x).sum::<f64>() / (v.len() / 2) as f64).sqrt()
        };
        let caida = 20.0 * (rms(&s2) / rms16(&fuente)).log10();
        assert!((caida + 3.0).abs() < 0.2, "{caida} dB");
        drop(app);
        std::env::remove_var("REPRODUCTOR_APO_SIMULADO");
        let _ = std::fs::remove_dir_all(&base);
    }
}
