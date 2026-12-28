//! Hilo del motor: cola, transporte, gapless y reserva de la tarjeta durante
//! la sesión. Se comunica por un canal de `Comando` y un `Estado`
//! compartido; el motor nunca llama a la interfaz.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::album::{self, Albumes, Objetivo, Repaso};
use super::cadena::{Ajustes, Cadena, Plan};
use super::decodificador::Decodificador;
use super::dsd;
use super::dsd::{BITS_DSD_POR_PALABRA, DSD64_44K1, DSD64_48K, FAMILIA_44K1};
use super::DB_AMPLITUD;
use super::formato::{Bloque, OpcionesSalida, Origen, SalidaDsd, TipoFuente, BITS_DOP, ESCALA_PCM_I32};
use super::grafica::longitud as longitud_fir;
use super::modulador::Remodulador;
use super::peq::{self as modpeq, Config as ConfigPeq, Igualacion, Lado, Peq};
use super::pico::{self, Analizador, Prioridad, Sonoridad};
use super::replaygain;
use super::remuestreo::InfoRemuestreo;
use super::salida::{self, ErrorApertura, Salida};
use super::senal::{self, InfoPeq, RutaSenal};
use super::verificacion;
use super::volumen::{self, Cambio};

/// Lo más que baja el atenuador (dB).
pub const ATENUADOR_MIN_DB: f64 = -60.0;
/// Paso por frame de la rampa del atenuador (≈ 15 ms a 44,1–48 kHz).
const RAMPA_ATENUADOR: f64 = 0.0015;

/// Margen (dB) por debajo de la cota mientras se mide una pista que
/// empieza sin medir (no se espera a la medida). El pico real puede pasar de
/// la cota: picos entre muestras, sobreoscilación de los filtros, fuentes
/// con pérdida que pasan de 0 dBFS. Así el primer momento nunca suena más
/// fuerte que con la medida; al llegar, el preamp sube con rampa.
const MARGEN_PROVISIONAL_DB: f64 = 3.0;
/// Con el preamp por álbum no se empieza con el provisional: si no hay pico
/// medido, se espera a la medida de la pista antes de que suene (una pista
/// de 4 min en 4 núcleos: ~0,25 s; con el sobremuestreo, ~2 s), como mucho
/// esto. Si no llega (una pista muy larga), se empieza con el provisional.
const ESPERA_PICO_MAX: Duration = Duration::from_secs(3);
/// Mientras suena se lee el volumen por hardware del DAC cada tanto, para
/// saber a qué nivel devolverlo si se desconecta y vuelve más alto (también
/// lo cambia el usuario desde Windows o el propio DAC).
const LECTURA_VOLUMEN: Duration = Duration::from_secs(2);
/// Tras un cambio del PEQ, se vuelve a medir cuando lleva este tiempo quieto.
const REPOSO_PEQ: Duration = Duration::from_millis(400);
/// Lo que espera el repaso de fondo de los picos de álbum al abrir el
/// programa, al cambiar la biblioteca o una opción, y al volver a la EQ con
/// la que ya iba.
const REPOSO_REPASO: Duration = Duration::from_secs(30);
/// Lo que tiene que llevar quieta otra EQ para que el repaso empiece con
/// ella: no se mide la biblioteca entera con una EQ que se está ajustando.
const REPOSO_REPASO_OTRA_EQ: Duration = Duration::from_secs(10 * 60);
/// Tras un cambio del PEQ que pide otra cadena (sobremuestreo), se rehace
/// cuando lleva este tiempo quieto (no a cada paso de un arrastre).
const REPOSO_CADENA: Duration = Duration::from_millis(600);
/// Lo que se espera a que el hilo del motor termine al cerrar.
pub(crate) const PLAZO_CIERRE: Duration = Duration::from_secs(5);
/// Cada cuánto se mira si ya terminó.
const SONDEO_CIERRE: Duration = Duration::from_millis(10);
/// «Anterior» con más de estos segundos sonados vuelve al principio de la
/// pista; con menos, va a la anterior.
const UMBRAL_ANTERIOR_S: f64 = 3.0;
/// Pico por debajo del cual una pista se da por silencio (dBTP).
pub(crate) const SILENCIO_DB: f64 = -150.0;
/// Ajustes seguidos del mismo control que se agrupan en un turno.
const MAX_AJUSTES_POR_TURNO: usize = 256;
/// Espera de órdenes en pausa.
const ESPERA_EN_PAUSA: Duration = Duration::from_millis(250);
/// Con la salida llena, lo menos que se espera a que quepa otro bloque
/// (el dispositivo libera sitio de periodo en periodo: no tiene sentido
/// volver a mirar antes).
const ESPERA_HUECO_MIN: Duration = Duration::from_millis(1);
/// Lo más a menudo que se publica el estado.
const INTERVALO_ESTADO: Duration = Duration::from_millis(100);
/// Pausa entre intentos de leer el volumen del DAC tras reconectarlo.
const REINTENTO_VOLUMEN: Duration = Duration::from_millis(250);
/// Pistas de la cola que se miden por adelantado, detrás de la que suena:
/// la siguiente para el paso gapless y unas cuantas más para que «Siguiente»
/// tampoco espere.
const POR_ADELANTADO: usize = 3;
/// DSD más rápido que se intenta por DoP: DSD512 (8 × DSD64).
const MULTIPLO_DSD_MAX: u32 = 8;
/// Sonoridades estimadas de curvas que se recuerdan.
const ESTIMADOS_MAX: usize = 8;
/// Veces que se pide medir una pista con el perfil B antes de rendirse.
const INTENTOS_B_MAX: u8 = 3;
/// La rampa del atenuador se da por llegada a esta distancia.
const GANANCIA_EPSILON: f64 = 1e-7;
/// Intentos de leer el volumen del DAC tras reconectarlo (Windows tarda en
/// dar el control), y lo que tiene que pasarse para restaurarlo.
const INTENTOS_RESTAURAR: usize = 8;
const NIVEL_EPSILON: f64 = 1e-6;
/// Cambios de ReplayGain menores que esto no mueven el volumen del DAC.
const REPLAYGAIN_UMBRAL_DB: f64 = 0.05;
/// Cada cuánto se mira si el DAC sigue ahí (en pausa) o si volvió.
const VIGILANCIA: Duration = Duration::from_secs(1);
/// Cada cuánto se intenta abrir un DAC del que no se sabe si está.
const SONDEO: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub enum Comando {
    /// Empieza `cola` en `indice`. La cola se publica en el estado
    /// (`rutas_cola`) para guardar la sesión.
    Reproducir { cola: Vec<PathBuf>, indice: usize },
    /// Deja `cola` en pausa en `indice`/`segundos` sin abrir la salida (la
    /// sesión anterior, al abrir el programa): ▶ sigue desde ahí. Es la
    /// misma espera que tras desconectar el DAC, con el DAC ya presente.
    Retomar { cola: Vec<PathBuf>, indice: usize, segundos: f64 },
    Pausar,
    Continuar,
    Detener,
    Siguiente,
    Anterior,
    Buscar(f64),
    /// Cambia de salida. `peq`: la EQ de la salida nueva (perfiles de
    /// escucha), que se pone con la reproducción parada, antes de abrir la
    /// salida nueva: nunca suena una salida con la EQ de la otra.
    ElegirDispositivo { id: String, peq: Option<ConfigPeq> },
    Peq(ConfigPeq),
    /// Resolución real del DAC y conformado de ruido.
    Salida(OpcionesSalida),
    /// Archivo donde se guardan los picos reales medidos (preamp automático).
    /// Los picos de álbum van al lado (`album::ARCHIVO`).
    CachePicos(PathBuf),
    /// Las pistas de la biblioteca y sus álbumes (al abrir y cada vez que
    /// cambia): el preamp por álbum y la limpieza de los picos guardados.
    Albumes(Arc<Albumes>),
    /// Una pista que se acaba de apuntar en el historial: su álbum cuenta más
    /// al elegir qué picos de álbum se guardan.
    Escuchada(PathBuf),
    /// Cuánto pueden ocupar los picos guardados.
    Cache(crate::cache::Ajustes),
    /// Comparación A/B del PEQ con el volumen igualado: qué lado suena, o
    /// `None` para terminarla.
    Comparar(Option<Lado>),
    /// Perfil del lado B de la comparación (`None`: la fuente sin EQ).
    PerfilB(Option<ConfigPeq>),
    /// Intercambia los perfiles A (el PEQ) y B sin cortar lo que suena: el
    /// B pasa a ser el PEQ. La interfaz ya guardó la configuración nueva.
    Intercambiar,
    /// Pistas que el usuario acaba de elegir en la biblioteca (la elegida y
    /// la de detrás): se miden ya por si las pone, para que empiecen sin
    /// esperar al análisis del preamp.
    Preanalizar(Vec<PathBuf>),
    /// Cambia lo que viene detrás de la pista que se está decodificando sin
    /// cortarla (aleatorio encendido o apagado a mitad de la cola). Si la
    /// cola está parada, no hace nada.
    CambiarSiguientes(Vec<PathBuf>),
    /// Saca estas pistas de la cola (se quitaron de la biblioteca o se van a
    /// borrar) y suelta sus archivos. Si suena una de ellas, sigue la primera
    /// que quede detrás, en pausa si lo estaba; sin ninguna, se detiene.
    Olvidar(HashSet<PathBuf>),
    /// Atenuador del reproductor (dB, ≤ 0). Solo se aplica cuando la
    /// salida no es exclusiva (WASAPI compartido, PipeWire, ASIO que pasa
    /// por el mezclador): en exclusivo las muestras no se tocan.
    Atenuar(f64),
    /// ReplayGain con el volumen por hardware del DAC (lo mueve el motor
    /// antes de que suene cada pista).
    ReplayGain(replaygain::Ajustes),
    /// Salidas de Windows que llevan el volumen de cada driver ASIO
    /// (driver → extremo), como las guardó el usuario.
    EnlacesAsio(HashMap<String, String>),
    /// La interfaz leyó o cambió el volumen por hardware de `dispositivo`:
    /// es el nivel que se restaura si el DAC vuelve más alto.
    VolumenVisto { dispositivo: String, nivel: f64 },
    Salir,
}

/// Un arrastre puede producir muchos destinos antes de que se consuma el siguiente bloque.
/// Solo se descartan valores intermedios consecutivos del mismo control. Una pausa, un cambio
/// de pista o cualquier otro comando conserva su posición en la cola.
fn agrupar_ajustes(mut actual: Comando, rx: &Receiver<Comando>, pendiente: &mut Option<Comando>) -> (Comando, bool) {
    if !matches!(actual, Comando::Peq(_) | Comando::Buscar(_)) {
        return (actual, false);
    }
    for _ in 1..MAX_AJUSTES_POR_TURNO {
        let Ok(siguiente) = rx.try_recv() else { return (actual, false) };
        match (&actual, &siguiente) {
            (Comando::Peq(_), Comando::Peq(_)) | (Comando::Buscar(_), Comando::Buscar(_)) => actual = siguiente,
            _ => {
                *pendiente = Some(siguiente);
                return (actual, false);
            }
        }
    }
    (actual, true)
}

/// Preamp automático de lo que suena.
#[derive(Debug, Clone, Serialize, Default)]
pub struct PreampAuto {
    /// Firma de la configuración a la que corresponde (`pico::firma`, en
    /// hexadecimal: un u64 no cabe en un número de JavaScript).
    pub firma: String,
    pub db: f64,
    /// Pico real de la pista con la EQ, sin preamp, si ya se midió (con
    /// `album`, el del álbum entero).
    pub pico_db: Option<f64>,
    /// El preamp es el del álbum (Opciones › Ecualizador).
    pub album: bool,
    /// Se está midiendo: el valor es provisional.
    pub analizando: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Reproduccion {
    #[default]
    Detenido,
    Reproduciendo,
    Pausado,
}

/// Si el DAC sigue ahí (desconexión en caliente).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EstadoDac {
    #[default]
    Conectado,
    /// Se desconectó mientras sonaba (o al ir a sonar): la reproducción
    /// queda en pausa en `indice`/`posicion` y se vigila si vuelve.
    Perdido,
    /// Volvió: sigue en pausa hasta que el usuario pulse reproducir.
    Reconectado,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Estado {
    pub reproduccion: Reproduccion,
    /// Desconexión en caliente del DAC.
    pub dac: EstadoDac,
    pub indice: Option<usize>,
    pub ruta: Option<String>,
    pub posicion: f64,
    pub duracion: Option<f64>,
    pub ruta_senal: Option<RutaSenal>,
    pub error: Option<String>,
    pub dispositivo: String,
    pub cola: usize,
    /// Las rutas de la cola, la misma versión que usa el motor, para guardar
    /// la sesión (`None` hasta la primera cola). No se serializa: serían
    /// miles de rutas en cada sondeo.
    #[serde(skip)]
    pub rutas_cola: Option<Arc<Vec<PathBuf>>>,
    /// Frecuencia de muestreo de la pista que suena.
    pub frecuencia: Option<u32>,
    /// Resultado final de la verificación bit-perfect de la última pista
    /// que terminó de sonar.
    pub verificacion_anterior: Option<String>,
    /// Frecuencia a la que trabaja el PEQ (la de salida si se remuestrea
    /// hacia arriba).
    pub frecuencia_peq: Option<u32>,
    /// Factor del sobremuestreo automático de la pista que suena (1: sin él).
    pub sobremuestreo: u32,
    /// Factor que tendría el sobremuestreo automático en la pista que suena
    /// si estuviera encendido (1: su EQ no lo necesita). La ruta de señal lo
    /// enseña apagado para poder encenderlo desde allí.
    pub sobremuestreo_posible: u32,
    /// Preamp automático de la pista que suena (o de la última).
    pub preamp_auto: Option<PreampAuto>,
    /// Comparación A/B en curso.
    pub comparacion: Option<InfoComparacion>,
    /// La salida elegida no es exclusiva: el atenuador se aplica.
    pub salida_compartida: bool,
    /// Atenuador pedido (dB, ≤ 0), se aplique o no.
    pub atenuador_db: f64,
    pub replaygain: InfoReplayGain,
    /// Los picos de álbum de toda la biblioteca no caben en su parte de la
    /// caché y no se ha dicho qué hacer.
    pub preamp_no_cabe: Option<album::NoCabe>,
}

/// ReplayGain por el volumen del DAC, para la interfaz.
#[derive(Debug, Clone, Serialize, Default)]
pub struct InfoReplayGain {
    pub activo: bool,
    pub modo: replaygain::Modo,
    /// Cuánto lleva movido el volumen del DAC (dB).
    pub aplicado: f64,
    /// Ganancia de lo que suena según sus etiquetas (dB), si se leyó.
    pub objetivo: Option<f64>,
    /// Por qué no se pudo aplicar (sin volumen por hardware…).
    pub motivo: Option<String>,
}

/// Comparación A/B con la sonoridad igualada (EBU R128): A es el PEQ; B,
/// otro perfil o la fuente sin EQ.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct InfoComparacion {
    pub lado: Lado,
    /// B es un perfil de EQ (si no, la fuente sin EQ).
    pub perfil_b: bool,
    /// Ganancia de igualación de A sobre la salida normal del PEQ (dB, ≤ 0).
    pub a_db: f64,
    /// Ganancia de igualación de B (dB): sobre la salida de su perfil (≤ 0)
    /// o, sin perfil, sobre la fuente (puede subir hasta 0 dBTP).
    pub b_db: f64,
    /// Sonoridad de cada lado respecto a la fuente, con su preamp (dB).
    pub sonoridad_a_db: f64,
    pub sonoridad_b_db: f64,
    /// Diferencia que se compensa: cuánto más fuerte sonaría A que B.
    pub diferencia_db: f64,
    /// De dónde sale (la peor de los dos lados): `medida` (esta pista),
    /// `otra_pista` (última medida con el mismo perfil) o `curva`
    /// (estimación con ruido rosa).
    pub base: String,
    /// Sonoridad a la que quedan los dos lados (LUFS), si se midió.
    pub lufs: Option<f64>,
    /// Se está midiendo la pista: el valor es provisional.
    pub midiendo: bool,
}

/// Sonoridad de un lado de la comparación.
struct SonoridadLado {
    /// Lo que la EQ (sin preamp) sube la sonoridad de la pista (dB).
    diferencia: f64,
    base: &'static str,
    /// LUFS de la fuente, si se midió.
    seco: Option<f64>,
}

/// Comienzo de una pista en la línea de tiempo de frames enviados a la salida.
#[derive(Debug, Clone)]
struct Limite {
    inicio: i64,
    indice: usize,
    ruta: PathBuf,
    duracion: Option<f64>,
    origen: Origen,
    /// Frecuencia a la que se entrega a la salida (distinta de la de la
    /// pista cuando hay una frecuencia de salida fija).
    frecuencia_salida: u32,
    /// Remuestreo antes del PEQ (frecuencia fija más alta o sobremuestreo)
    /// y después (frecuencia fija más baja o vuelta del sobremuestreo).
    subida: Option<InfoRemuestreo>,
    bajada: Option<InfoRemuestreo>,
    /// El PEQ trabaja sobremuestreado (factor) para seguir su curva.
    sobremuestreo: u32,
    /// Tramo de verificación (el último, si la pista tiene varios).
    tramo: u32,
    /// Pista DSD: cómo llega al DAC.
    dsd: Option<senal::InfoDsd>,
}

/// Verificación de la última pista que terminó de sonar.
struct Anterior {
    nombre: String,
    tramo: u32,
    estado: Option<verificacion::Estado>,
}

/// Pico real de la fuente que se decodifica, cuando pasa por la cadena en
/// coma flotante sin PEQ (§3.2).
#[derive(Debug, Clone)]
struct Fuente {
    ruta: PathBuf,
    /// Con qué se midió: `pico::firma_fuente` o, si la pista se remuestrea,
    /// `pico::firma_fuente_remuestreada` (el pico después del filtro).
    firma: u64,
    /// `None`: se está midiendo (la atenuación es provisional).
    pico_db: Option<f64>,
}

/// Resultado de intentar abrir una pista.
enum Apertura {
    Lista,
    /// Esta pista no se puede reproducir; la siguiente quizá sí.
    PistaNoValida,
    /// El dispositivo no está disponible: no tiene sentido seguir con la cola.
    SinDispositivo,
}

/// Paso de la ruta de señal para la comparación A/B.
fn texto_comparacion(c: &InfoComparacion) -> String {
    let base = match (c.base.as_str(), c.midiendo) {
        ("medida", _) => match c.lufs {
            Some(l) => format!("los dos lados a {l:.1} LUFS (EBU R128, medido en esta pista)"),
            None => "sonoridad medida en esta pista (EBU R128)".to_string(),
        },
        (_, true) => "provisional, midiendo la sonoridad de la pista".to_string(),
        ("otra_pista", _) => "estimado con la última pista medida con estos perfiles".to_string(),
        _ => "estimado con la curva".to_string(),
    };
    let ganancia = |db: f64| if db == 0.0 { "tal cual".to_string() } else { format!("{db:+.1} dB para igualar la sonoridad") };
    match (c.lado, c.perfil_b) {
        (Lado::B, false) => format!(
            "B (SIN EQ) · fuente {:+.1} dB para igualar el volumen · {base} · 64 bits con dither, no bit-perfect",
            c.b_db
        ),
        (Lado::A, false) if c.a_db < 0.0 => {
            format!("A (CON EQ) · {:+.1} dB para igualar la sonoridad (la fuente no tiene margen para subir) · {base}", c.a_db)
        }
        (Lado::A, false) => format!("A (CON EQ) · tal cual; el lado sin EQ va a {:+.1} dB · {base}", c.b_db),
        (Lado::A, true) => format!("A (PERFIL ACTUAL) · {} · {base}", ganancia(c.a_db)),
        (Lado::B, true) => format!("B (OTRO PERFIL) · {} · {base}", ganancia(c.b_db)),
    }
}

fn nombre_de(ruta: &std::path::Path) -> String {
    ruta.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

pub struct Motor {
    acceso: Manejador,
    hilo: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Motor {
    pub fn iniciar(dispositivo: String) -> Self {
        Self::iniciar_con_peq(dispositivo, ConfigPeq::default())
    }

    pub fn iniciar_con_peq(dispositivo: String, peq: ConfigPeq) -> Self {
        Self::iniciar_con(dispositivo, peq, OpcionesSalida::default())
    }

    pub fn iniciar_con(dispositivo: String, peq: ConfigPeq, opciones: OpcionesSalida) -> Self {
        let (tx, rx) = mpsc::channel();
        let estado = Arc::new(Mutex::new(Estado { dispositivo: dispositivo.clone(), ..Default::default() }));
        let e = estado.clone();
        let hilo = std::thread::Builder::new()
            .name("motor".into())
            .spawn(move || Interno::new(rx, e, dispositivo, peq, opciones).bucle())
            .expect("no se pudo crear el hilo del motor");
        Motor { acceso: Manejador { tx, estado }, hilo: Mutex::new(Some(hilo)) }
    }

    pub fn intentar_enviar(&self, c: Comando) -> Result<(), String> {
        self.acceso.intentar_enviar(c)
    }

    pub fn enviar(&self, c: Comando) {
        self.acceso.enviar(c);
    }

    pub fn estado(&self) -> Estado {
        self.acceso.estado()
    }

    /// Otro acceso al mismo motor, para hilos que no tienen el `Motor`
    /// (el vigía de la sesión, los controles multimedia).
    pub fn manejador(&self) -> Manejador {
        self.acceso.clone()
    }
}

/// Envía comandos y lee el estado de un motor desde otro hilo.
#[derive(Clone)]
pub struct Manejador {
    tx: Sender<Comando>,
    estado: Arc<Mutex<Estado>>,
}

impl Manejador {
    pub fn intentar_enviar(&self, c: Comando) -> Result<(), String> {
        self.tx.send(c).map_err(|_| "El motor de audio se ha desconectado.".to_owned())
    }

    pub fn enviar(&self, c: Comando) {
        if let Err(e) = self.intentar_enviar(c) {
            eprintln!("{e}");
        }
    }

    pub fn estado(&self) -> Estado {
        self.estado.lock().map(|e| e.clone()).unwrap_or_default()
    }
}

impl Motor {
    /// Para la reproducción, cierra la salida (suelta el DAC: WASAPI
    /// exclusivo o el driver ASIO) y termina el hilo del motor. Espera como
    /// mucho `espera`; devuelve `false` si el motor no terminó a tiempo.
    ///
    /// Hay que llamarla antes de que el proceso termine: Tauri sale con
    /// `std::process::exit` sin soltar el estado de la app, y un driver ASIO
    /// que se descarga con su hilo en marcha puede dejar el proceso colgado
    /// (y el DAC ocupado para todos los demás programas).
    pub fn cerrar(&self, espera: Duration) -> bool {
        let _ = self.intentar_enviar(Comando::Salir);
        let Some(h) = self.hilo.lock().ok().and_then(|mut g| g.take()) else { return true };
        let inicio = std::time::Instant::now();
        while !h.is_finished() {
            if inicio.elapsed() > espera {
                return false;
            }
            std::thread::sleep(SONDEO_CIERRE);
        }
        let _ = h.join();
        true
    }
}

impl Drop for Motor {
    fn drop(&mut self) {
        self.cerrar(PLAZO_CIERRE);
    }
}

/// Lo que decide el sobremuestreo posible: firma del PEQ, frecuencia de la
/// pista y frecuencia de salida.
type ClavePosible = (u64, u32, u32);

struct Interno {
    rx: Receiver<Comando>,
    estado: Arc<Mutex<Estado>>,
    dispositivo: String,
    cola: Arc<Vec<PathBuf>>,
    /// Pista que se está decodificando (puede ir por delante de la que suena).
    indice: usize,
    decodificador: Option<Decodificador>,
    salida: Option<Box<dyn Salida>>,
    activo: bool,
    pausado: bool,
    total_escrito: i64,
    /// Frames del último bloque escrito: lo que tiene que caber en la salida
    /// antes de decodificar el siguiente.
    ultimo_bloque: usize,
    limites: VecDeque<Limite>,
    ultima_actualizacion: Instant,
    fallos_seguidos: usize,
    peq: Peq,
    /// La salida está preparada para recibir la señal procesada (coma
    /// flotante, con dither) y no los enteros de la fuente.
    salida_dsp: bool,
    /// Búfer de trabajo del PEQ (se reutiliza entre bloques).
    tampon: Vec<f64>,
    /// Cadena de la pista que se decodifica (`cadena.rs`): remuestreo
    /// antes del PEQ (entrada → frecuencia del PEQ) y después (→ frecuencia
    /// de salida), con su estado. La pista siguiente sigue por ella si le
    /// sirve (gapless); si no, se vacía su cola (`cerrar_remuestreo`).
    cadena: Option<Cadena>,
    /// Rehacer la cadena de la pista en curso en este momento (el PEQ pide
    /// otro sobremuestreo).
    replanear_en: Option<Instant>,
    /// Último factor posible del sobremuestreo (`Estado::sobremuestreo_posible`)
    /// con lo que lo decide: la firma del PEQ y las frecuencias de entrada y
    /// de salida. La desviación de la curva solo se recalcula si cambia algo.
    sobremuestreo_posible: Option<(ClavePosible, u32)>,
    /// La pista anterior llegó a su fin y falta cerrar su tramo de
    /// verificación (`true` = se reprodujo entera). Se cierra al saber si la
    /// pista siguiente continúa el mismo remuestreo o hay que vaciar su cola.
    fin_de_pista: Option<bool>,
    opciones: OpcionesSalida,
    /// Último identificador de tramo de verificación repartido.
    tramo: u32,
    /// La pista que se decodifica empezó en su primer frame y no ha habido
    /// saltos: al llegar al final se puede comparar el MD5 del archivo.
    pista_integra: bool,
    anterior: Option<Anterior>,
    /// Medida del pico real para el preamp automático.
    analizador: Analizador,
    /// Pista para la que vale el preamp automático que tiene el PEQ.
    auto_de: Option<PathBuf>,
    /// Pico real medido de esa pista con la configuración actual (o el de
    /// su álbum, con `pico_de_album`).
    pico_actual: Option<f64>,
    pico_de_album: bool,
    /// Picos de álbum: tabla, medida del álbum que suena y repaso de fondo
    /// de la biblioteca (`album.rs`).
    repaso: Repaso,
    /// Última versión de la tabla de álbumes que se miró.
    version_album: u64,
    /// Cuándo sigue el repaso de fondo con la EQ de ahora.
    repasar_en: Option<Instant>,
    /// Firma de la EQ con la que se lanzó el último repaso de fondo
    /// (`None`: ninguno desde que se abrió el programa).
    firma_repaso: Option<u64>,
    /// La biblioteca cambió: limpiar los picos de pista guardados en cuanto
    /// el motor esté parado o en pausa.
    limpiar_pistas: bool,
    /// Volver a medir la pista cuando el PEQ lleve un rato sin cambiar.
    medir_en: Option<Instant>,
    /// Atenuador pedido (dB) y si la salida actual lo admite (no exclusiva).
    atenuador_db: f64,
    salida_compartida: bool,
    /// Ganancia del atenuador que se aplica ahora y la que se busca (lineal);
    /// los cambios van en rampa para que no chasquen.
    ganancia: f64,
    ganancia_destino: f64,
    /// Lado elegido de la comparación A/B (`None`: sin comparación).
    comparacion: Option<Lado>,
    /// Perfil del lado B de la comparación (`None`: la fuente sin EQ).
    perfil_b: Option<ConfigPeq>,
    /// Veces que se pidió medir la pista que suena con el perfil B (si una
    /// medida falla no se repite sin fin).
    intentos_b: Option<(PathBuf, u64, u8)>,
    /// Estimación por la curva de la sonoridad que añade la EQ: (firma,
    /// frecuencia, dB).
    estimado_curva: Vec<(u64, u32, f64)>,
    /// Pico real de la pista en curso sin PEQ, si su señal se vigila para
    /// que no recorte (coma flotante con el PEQ apagado o plano).
    fuente: Option<Fuente>,
    /// Último pico real de fuente medido: estimación mientras se mide una
    /// pista nueva en una transición gapless.
    ultimo_pico_fuente: Option<f64>,
    #[cfg(target_os = "linux")]
    reserva: Option<super::reserva::Reserva>,
    /// El DAC se fue: dónde se quedó la reproducción y si ya volvió.
    perdido: Option<Perdido>,
    /// Última comprobación de si el DAC sigue (o volvió).
    vigilado: Instant,
    /// El último fallo al abrir una pista fue del dispositivo.
    fallo_dispositivo: bool,
    /// ReplayGain: ajustes, cuánto se ha movido el volumen del DAC y la
    /// caché de etiquetas.
    rg: replaygain::Estado,
    /// Subida de ReplayGain que espera a que suene la pista (gapless):
    /// (primer frame de salida de la pista, ganancia).
    rg_subida: Option<(i64, f64)>,
    /// Driver ASIO → salida de Windows que lleva su volumen.
    enlaces_asio: HashMap<String, String>,
    /// Último volumen por hardware visto (dispositivo, nivel): si el DAC
    /// vuelve tras desconectarse más alto, se devuelve a este.
    ultimo_volumen: Option<(String, f64)>,
    /// Próxima lectura del volumen del DAC mientras suena.
    leer_volumen_en: Instant,
    /// Remodulador de la pista DSD que se decodifica, si sale remodulada
    /// (`ViaDsd::Remodulado`). Sigue de una pista a la siguiente (gapless)
    /// si las dos van igual.
    remodulador: Option<Remodulador>,
    /// El último marcador DoP enviado fue 0xFA: alternan de pista en pista.
    dop_fa: bool,
    /// Frecuencias de palabra DoP que acepta cada DAC: se preguntan la
    /// primera vez que suena DSD por él y se guardan (`archivo_dac`).
    dac_dop: HashMap<String, Vec<u32>>,
    archivo_dac: Option<PathBuf>,
    /// DAC a los que ya se preguntó en esta sesión sin respuesta clara.
    sondeados: Vec<String>,
}

/// Reproducción en pausa porque el DAC desapareció.
#[derive(Debug, Clone)]
struct Perdido {
    indice: usize,
    segundos: f64,
    /// Ya volvió (y se restauró su volumen): espera a que el usuario siga.
    vuelto: bool,
    /// Último intento de abrirlo cuando no se puede saber si está (ASIO sin
    /// salida de Windows reconocible).
    sondeo: Option<Instant>,
}

/// Cómo ve la salida una pista que pasa por el PEQ: coma flotante de 64
/// bits, para que se abra a la máxima resolución del DAC y con dither.
fn origen_dsp(origen: &Origen) -> Origen {
    Origen { tipo: TipoFuente::Flotante { con_perdida: origen.con_perdida() }, ..origen.clone() }
}

/// Cómo sale una pista DSD.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViaDsd {
    /// Convertida a PCM: DAC sin DoP, salida compartida u opción «PCM» (o
    /// «DoP o PCM» con la EQ puesta).
    Pcm,
    /// El DSD del archivo intacto por DoP (bit-perfect).
    Directo,
    /// PCM de 64 bits → [PEQ] → remodulado a DSD de esta frecuencia → DoP.
    Remodulado(u32),
}

/// Cómo ve la salida el DSD de `frecuencia` Hz en palabras DoP.
fn origen_dop(origen: &Origen, frecuencia: u32) -> Origen {
    Origen {
        frecuencia: frecuencia / BITS_DSD_POR_PALABRA,
        tipo: TipoFuente::Entera { bits: BITS_DOP },
        codec: format!("{} DoP", dsd::nombre(frecuencia)),
        dsd: Some(frecuencia),
        dop: true,
        ..origen.clone()
    }
}

impl Interno {
    fn new(
        rx: Receiver<Comando>,
        estado: Arc<Mutex<Estado>>,
        dispositivo: String,
        peq: ConfigPeq,
        opciones: OpcionesSalida,
    ) -> Self {
        #[cfg(windows)]
        super::salida::wasapi::iniciar_com();
        Interno {
            rx,
            estado,
            dispositivo,
            cola: Arc::default(),
            indice: 0,
            decodificador: None,
            salida: None,
            activo: false,
            pausado: false,
            total_escrito: 0,
            ultimo_bloque: 0,
            limites: VecDeque::new(),
            ultima_actualizacion: Instant::now(),
            fallos_seguidos: 0,
            peq: Peq::new(peq),
            salida_dsp: false,
            tampon: Vec::new(),
            cadena: None,
            replanear_en: None,
            sobremuestreo_posible: None,
            fin_de_pista: None,
            opciones: opciones.saneadas(),
            tramo: 0,
            pista_integra: false,
            anterior: None,
            analizador: Analizador::new(),
            auto_de: None,
            pico_actual: None,
            pico_de_album: false,
            repaso: Repaso::new(),
            version_album: 0,
            repasar_en: None,
            firma_repaso: None,
            limpiar_pistas: false,
            medir_en: None,
            atenuador_db: 0.0,
            salida_compartida: false,
            ganancia: 1.0,
            ganancia_destino: 1.0,
            comparacion: None,
            perfil_b: None,
            intentos_b: None,
            estimado_curva: Vec::new(),
            fuente: None,
            ultimo_pico_fuente: None,
            #[cfg(target_os = "linux")]
            reserva: None,
            perdido: None,
            vigilado: Instant::now(),
            fallo_dispositivo: false,
            rg: replaygain::Estado::default(),
            rg_subida: None,
            enlaces_asio: HashMap::new(),
            ultimo_volumen: None,
            leer_volumen_en: Instant::now(),
            remodulador: None,
            dop_fa: false,
            dac_dop: HashMap::new(),
            archivo_dac: None,
            sondeados: Vec::new(),
        }
    }

    fn bucle(mut self) {
        // Decodificación y DSP por encima de las tareas de fondo.
        super::tiempo_real::plataforma::prioridad_motor();
        // Sin denormales: tras un silencio largo los filtros costarían
        // decenas de veces más y la salida se quedaría sin búfer.
        modpeq::sin_denormales();
        let mut pendiente = None;
        loop {
            self.revisar_preamp();
            if self.replanear_en.is_some_and(|t| Instant::now() >= t) {
                self.replanear_en = None;
                self.rehacer_cadena();
            }
            if !self.activo || self.pausado {
                self.vigilar_dispositivo();
            } else if Instant::now() >= self.leer_volumen_en {
                self.leer_volumen_en = Instant::now() + LECTURA_VOLUMEN;
                self.leer_volumen();
            }
            let comando = if pendiente.is_some() {
                pendiente.take()
            } else if self.activo && !self.pausado {
                // Con la salida llena, la espera a que quepa otro bloque se
                // hace aquí, atenta a las órdenes, y no dentro de `escribir`:
                // una pista nueva o una búsqueda no aguardan a que suene un
                // bloque entero.
                match self.espera_salida() {
                    None => match self.rx.try_recv() {
                        Ok(c) => Some(c),
                        Err(mpsc::TryRecvError::Empty) => None,
                        Err(mpsc::TryRecvError::Disconnected) => break,
                    },
                    Some(espera) => match self.rx.recv_timeout(espera) {
                        Ok(c) => Some(c),
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    },
                }
            } else {
                match self.rx.recv_timeout(ESPERA_EN_PAUSA) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => {
                        self.actualizar(true);
                        None
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            };
            if let Some(c) = comando {
                if matches!(c, Comando::Salir) {
                    self.detener();
                    break;
                }
                let (ultimo, lote_lleno) = agrupar_ajustes(c, &self.rx, &mut pendiente);
                self.atender(ultimo);
                if !lote_lleno {
                    continue;
                }
            }
            if self.activo && !self.pausado {
                self.paso();
            }
        }
    }

    /// Lo que falta para que quepa en la salida un bloque como el último
    /// (`None`: cabe ya, o la salida no lo sabe).
    fn espera_salida(&mut self) -> Option<Duration> {
        let espera = self.salida.as_mut()?.espera_hueco(self.ultimo_bloque);
        (!espera.is_zero()).then(|| espera.max(ESPERA_HUECO_MIN))
    }

    fn con_estado(&self, f: impl FnOnce(&mut Estado)) {
        if let Ok(mut e) = self.estado.lock() {
            f(&mut e);
        }
    }

    fn con_estado_leer<T>(&self, f: impl FnOnce(&Estado) -> T) -> Option<T> {
        self.estado.lock().ok().map(|e| f(&e))
    }

    fn poner_error(&self, e: String) {
        eprintln!("motor: {e}");
        self.con_estado(|s| s.error = Some(e));
    }

    fn atender(&mut self, c: Comando) {
        match c {
            Comando::Reproducir { cola, indice } => {
                self.olvidar_perdido();
                self.vaciar_salida();
                self.cola = Arc::new(cola);
                self.anterior = None;
                self.con_estado(|s| {
                    s.cola = self.cola.len();
                    // Nunca asociar la posición anterior con la nueva lista.
                    s.rutas_cola = Some(self.cola.clone());
                    s.indice = None;
                    s.ruta = None;
                    s.error = None;
                    s.verificacion_anterior = None;
                });
                self.empezar_en(indice, 0.0);
            }
            Comando::Retomar { cola, indice, segundos } => {
                self.olvidar_perdido();
                self.detener();
                if indice < cola.len() {
                    self.cola = Arc::new(cola);
                    self.anterior = None;
                    self.perdido = Some(Perdido { indice, segundos: segundos.max(0.0), vuelto: true, sondeo: None });
                    let n = self.cola.len();
                    self.con_estado(|s| {
                        s.cola = n;
                        s.rutas_cola = Some(self.cola.clone());
                        s.error = None;
                        s.verificacion_anterior = None;
                        s.ruta = None;
                    });
                    self.publicar_perdido();
                }
            }
            Comando::Pausar if self.activo => {
                if let Some(s) = &mut self.salida {
                    if let Err(e) = s.pausar() {
                        self.poner_error(e);
                    }
                }
                self.pausado = true;
                self.actualizar(true);
            }
            Comando::Continuar if self.perdido.is_some() => self.reanudar_perdido(),
            // Sin DAC no suena nada, pero se puede elegir dónde seguir.
            Comando::Siguiente if self.perdido.is_some() => {
                let n = self.cola.len();
                if let Some(p) = &mut self.perdido {
                    if p.indice + 1 < n {
                        p.indice += 1;
                    }
                    p.segundos = 0.0;
                }
                self.publicar_perdido();
            }
            Comando::Anterior if self.perdido.is_some() => {
                if let Some(p) = &mut self.perdido {
                    if p.segundos <= UMBRAL_ANTERIOR_S && p.indice > 0 {
                        p.indice -= 1;
                    }
                    p.segundos = 0.0;
                }
                self.publicar_perdido();
            }
            Comando::Buscar(seg) if self.perdido.is_some() => {
                if let Some(p) = &mut self.perdido {
                    p.segundos = seg.max(0.0);
                }
                self.publicar_perdido();
            }
            Comando::Continuar if self.activo => {
                if let Some(s) = &mut self.salida {
                    if let Err(e) = s.continuar() {
                        self.poner_error(e);
                    }
                }
                self.pausado = false;
                self.actualizar(true);
            }
            Comando::Detener => {
                self.olvidar_perdido();
                self.detener();
            }
            Comando::Siguiente if self.activo => {
                let actual = self.sonando().map(|l| l.indice).unwrap_or(self.indice);
                if actual + 1 < self.cola.len() {
                    self.vaciar_salida();
                    self.empezar_en(actual + 1, 0.0);
                }
            }
            Comando::Anterior if self.activo => {
                let (actual, pos) = self.posicion_actual();
                let destino = if pos > UMBRAL_ANTERIOR_S || actual == 0 { actual } else { actual - 1 };
                self.vaciar_salida();
                self.empezar_en(destino, 0.0);
            }
            Comando::Buscar(seg) if self.activo => {
                let (actual, _) = self.posicion_actual();
                self.vaciar_salida();
                self.empezar_en(actual, seg);
            }
            Comando::ReplayGain(a) => self.ajustar_replaygain(a),
            Comando::EnlacesAsio(e) => self.enlaces_asio = e,
            Comando::VolumenVisto { dispositivo, nivel } => self.ultimo_volumen = Some((dispositivo, nivel)),
            Comando::ElegirDispositivo { id, peq } => {
                // Si el DAC se había ido, se sigue (en pausa) en la salida nueva.
                let perdido = self.perdido.take().map(|p| (p.indice, p.segundos));
                self.con_estado(|s| s.dac = EstadoDac::Conectado);
                let reanudar = perdido.or_else(|| self.activo.then(|| self.posicion_actual()));
                let pausado = self.pausado || perdido.is_some();
                self.detener();
                if let Some(config) = peq {
                    // Parado: solo cambia la EQ (se mide al volver a abrir).
                    self.atender(Comando::Peq(config));
                }
                self.dispositivo = id.clone();
                self.con_estado(|s| s.dispositivo = id);
                self.fijar_atenuador(self.atenuador_db, false);
                if let Some((indice, pos)) = reanudar {
                    self.empezar_en(indice, pos);
                    if pausado {
                        self.atender(Comando::Pausar);
                    }
                }
            }
            Comando::Peq(config) => {
                let auto_antes = self.peq.config().preamp_auto && !self.peq.config().plana();
                self.peq.configurar(config, self.activo);
                self.revisar_plan();
                self.tras_cambio_peq(auto_antes);
                self.asegurar_salida_dsp(!self.peq.config().plana());
                self.igualar(self.activo);
                self.actualizar(true);
            }
            Comando::Atenuar(db) => {
                self.fijar_atenuador(db, self.activo);
                let dsp = self.ganancia != 1.0 || self.ganancia_destino != 1.0;
                self.asegurar_salida_dsp(dsp);
            }
            Comando::Comparar(lado) => {
                self.comparacion = lado;
                self.revisar_plan();
                if lado.is_some() {
                    // Con preamp manual no se estaba midiendo nada.
                    if let Some(ruta) = self.ruta_en_curso() {
                        let config = self.peq.config().clone();
                        self.analizador.pedir_en(&ruta, &config, self.cadena(), true);
                    }
                    self.medir_siguiente();
                }
                self.igualar(self.activo);
                self.actualizar(true);
            }
            Comando::PerfilB(config) => {
                self.perfil_b = config.map(ConfigPeq::saneada).filter(|c| !c.plana());
                self.intentos_b = None;
                if self.comparacion.is_some() {
                    self.medir_siguiente();
                }
                self.igualar(self.activo);
                self.actualizar(true);
            }
            Comando::Intercambiar => {
                if let (Some(lado), Some(_)) = (self.comparacion, &self.perfil_b) {
                    let antes = self.peq.config().clone();
                    if self.peq.intercambiar() {
                        self.perfil_b = Some(antes);
                        self.intentos_b = None;
                        // Sigue sonando lo mismo, que ahora es el otro lado.
                        self.comparacion = Some(if lado == Lado::A { Lado::B } else { Lado::A });
                        // El preamp automático del PEQ es el que traía el
                        // perfil B (medido o estimado para esta pista).
                        self.auto_de = self.ruta_en_curso();
                        self.revisar_plan();
                        self.tras_cambio_peq(true);
                        self.medir_siguiente();
                        self.igualar(self.activo);
                        self.actualizar(true);
                    }
                }
            }
            Comando::CachePicos(archivo) => {
                self.cargar_dac_dop(archivo.with_file_name("dac_dop.json"));
                self.repaso.abrir(archivo.with_file_name(album::ARCHIVO));
                self.analizador.abrir_almacen(archivo);
            }
            Comando::Albumes(albumes) => {
                self.repaso.albumes(albumes);
                self.limpiar_pistas = true;
                self.programar_repaso();
                self.revisar_album();
                // Si ya sonaba (la biblioteca llega poco después de abrir), su
                // álbum no se pudo pedir al empezar.
                if let (true, Some(ruta)) = (self.activo, self.ruta_en_curso()) {
                    self.medir_album(&ruta, true);
                }
            }
            Comando::Escuchada(ruta) => self.repaso.escuchada(&ruta),
            Comando::Cache(ajustes) => {
                let r = ajustes.reparto();
                self.repaso.limitar(album::Limite { bytes: r.picos_album, entero: ajustes.preamp_entero });
                self.analizador.limitar_almacen(r.picos_pista);
            }
            Comando::CambiarSiguientes(rutas) if self.activo || self.perdido.is_some() => {
                // En pausa sin salida, lo de detrás de la pista en la que se espera.
                let actual = self.perdido.as_ref().map_or(self.indice, |p| p.indice);
                let corte = (actual + 1).min(self.cola.len());
                // Al publicar, las lecturas anteriores siguen viendo su versión completa.
                let mut nueva = Vec::with_capacity(corte + rutas.len());
                nueva.extend_from_slice(&self.cola[..corte]);
                nueva.extend(rutas);
                self.poner_cola(Arc::new(nueva));
                self.medir_siguiente();
            }
            Comando::Olvidar(rutas) => self.olvidar(&rutas),
            Comando::Preanalizar(rutas) => {
                self.analizador.olvidar_elegidas();
                for r in &rutas {
                    self.pedir_adelantado(r, Prioridad::Elegida);
                }
                // Y su álbum, para que al ponerla suene ya con el preamp del disco.
                if let Some(r) = rutas.first() {
                    self.medir_album(r, false);
                }
            }
            Comando::Salida(opciones) => {
                let opciones = opciones.saneadas();
                let cambia_frecuencia = opciones.frecuencia_fija != self.opciones.frecuencia_fija;
                // Otra forma de mandar el DSD: se vuelve a preguntar al DAC
                // (pudo cambiar de firmware o de driver) y, si suena DSD, se
                // reabre (puede cambiar el formato de la salida).
                let cambia_dsd = opciones.dsd != self.opciones.dsd;
                if cambia_dsd {
                    self.olvidar_dac_dop();
                }
                let cambia_frecuencia = cambia_frecuencia
                    || (cambia_dsd && self.decodificador.as_ref().is_some_and(|d| d.origen().dsd.is_some()));
                let cambia_fase = opciones.fase_remuestreo != self.opciones.fase_remuestreo;
                let cambia_sobremuestreo = opciones.sobremuestreo != self.opciones.sobremuestreo;
                let cambia_album = opciones.preamp_album != self.opciones.preamp_album;
                self.opciones = opciones;
                self.programar_repaso();
                if cambia_album {
                    self.tras_cambio_album();
                }
                let remuestrea = self.cadena.as_ref().is_some_and(|c| c.remuestrea());
                let cambia_cadena = cambia_sobremuestreo && self.decodificador.as_ref().is_some_and(|d| Some(self.plan_para(d.origen())) != self.plan());
                if ((cambia_fase && remuestrea) || cambia_cadena) && !cambia_frecuencia && self.activo {
                    // Otro filtro de remuestreo: la salida sirve tal cual; se
                    // sigue en el mismo punto con el filtro nuevo (como una
                    // búsqueda).
                    if let Some(s) = &mut self.salida {
                        s.opciones(self.opciones);
                    }
                    self.reconfigurar_salida(Self::vaciar_salida);
                    return;
                }
                if cambia_frecuencia && self.activo {
                    // Cambia la frecuencia a la que se abre el dispositivo:
                    // se reabre y se sigue en el mismo punto.
                    self.reconfigurar_salida(|motor| {
                        motor.detener();
                        motor.con_estado(|s| s.error = None);
                    });
                    return;
                }
                if let Some(s) = &mut self.salida {
                    s.opciones(self.opciones);
                }
                // Puede cambiar entre copia exacta y dither: la verificación
                // sigue en un tramo nuevo.
                if self.activo {
                    self.nuevo_tramo(false, None);
                }
                self.actualizar(true);
            }
            _ => {}
        }
    }

    /// Empieza un tramo de verificación con el próximo bloque que se escriba
    /// y lo asocia a la pista que se está decodificando.
    fn nuevo_tramo(&mut self, desde_inicio: bool, md5: Option<[u8; crate::audio::verificacion::BYTES_MD5]>) {
        let Some(s) = &mut self.salida else { return };
        self.tramo += 1;
        s.marcar(self.tramo, desde_inicio, md5);
        if !desde_inicio {
            self.pista_integra = false;
        }
        if let Some(l) = self.limites.back_mut() {
            l.tramo = self.tramo;
        }
    }

    /// La EQ y el atenuador pueden necesitar una salida de mayor resolución.
    /// Al reabrirla se conserva la posición y, si corresponde, la pausa.
    fn asegurar_salida_dsp(&mut self, necesaria: bool) {
        if !self.activo || !necesaria || self.salida_dsp || self.preparar_salida_dsp(true) {
            return;
        }
        self.reconfigurar_salida(|motor| {
            if let Some(mut salida) = motor.salida.take() {
                let _ = salida.vaciar();
                salida.detener();
            }
            motor.limites.clear();
        });
    }

    /// Captura la posición audible antes de que el cambio descarte los búferes.
    /// El filtro, la frecuencia y el formato requieren distintos grados de cierre.
    fn reconfigurar_salida(&mut self, preparar: impl FnOnce(&mut Self)) {
        let (indice, pos) = self.posicion_actual();
        let pausado = self.pausado;
        preparar(self);
        self.empezar_en(indice, pos);
        if pausado {
            self.atender(Comando::Pausar);
        }
    }

    /// Prepara la salida abierta para la señal procesada (`dsp`) o para los
    /// enteros de la fuente. Devuelve `false` si haría falta reabrirla.
    fn preparar_salida_dsp(&mut self, dsp: bool) -> bool {
        let Some(origen) = self.limites.back().map(|l| l.origen.clone()) else { return true };
        if origen.dop || self.remodulador.is_some() {
            // DoP: la salida recibe siempre palabras DoP (intactas o
            // remoduladas), nunca la señal procesada.
            self.salida_dsp = dsp;
            return true;
        }
        let destino = self.origen_para_salida(&origen, dsp);
        match &mut self.salida {
            Some(s) if s.compatible(&destino) => {
                s.preparar_pista(&destino);
                self.salida_dsp = dsp;
                self.nuevo_tramo(false, None);
                true
            }
            Some(_) => false,
            None => true,
        }
    }

    /// Frecuencia a la que se entrega esta pista a la salida.
    /// Una pista DSD que sale por DoP vuelve a su frecuencia (la del
    /// remodulador) aunque haya frecuencia fija.
    fn frecuencia_salida(&self, origen: &Origen) -> u32 {
        if origen.dsd.is_some_and(|fs| origen.dop || self.via_dsd(fs, false) != ViaDsd::Pcm) {
            return origen.frecuencia;
        }
        self.opciones.frecuencia_fija.unwrap_or(origen.frecuencia)
    }

    /// Cadena de esta pista con el PEQ de ahora (`cadena.rs`).
    fn plan_para(&self, origen: &Origen) -> Plan {
        super::cadena::planificar(origen.frecuencia, self.frecuencia_salida(origen), self.peq.config(), self.opciones.sobremuestreo)
    }

    /// Factor del sobremuestreo automático para esta pista con el PEQ de
    /// ahora si la opción estuviera encendida: el mismo plan de
    /// `cadena::planificar`, solo para enseñarlo (no cambia la cadena).
    fn sobremuestreo_posible(&mut self, origen: &Origen) -> u32 {
        let config = self.peq.config();
        if config.plana() {
            return 1;
        }
        let salida = self.frecuencia_salida(origen);
        let clave = (pico::firma(config), origen.frecuencia, salida);
        if let Some((c, factor)) = self.sobremuestreo_posible {
            if c == clave {
                return factor;
            }
        }
        let factor = super::cadena::planificar(origen.frecuencia, salida, config, true).factor();
        self.sobremuestreo_posible = Some((clave, factor));
        factor
    }

    /// Cómo debería salir ahora una pista DSD de `fs` Hz. `directo_posible`:
    /// el archivo se puede mandar intacto (mono o estéreo).
    fn via_dsd(&self, fs: u32, directo_posible: bool) -> ViaDsd {
        if self.opciones.dsd == SalidaDsd::Pcm || super::dispositivos::compartido(&self.dispositivo) {
            return ViaDsd::Pcm;
        }
        let Some(destino) = self.dop_admitido(fs) else { return ViaDsd::Pcm };
        // Lo que obliga a procesar: la EQ (con su preamp) o la comparación
        // A/B (el lado sin EQ va con la ganancia que iguala el volumen).
        let procesa = !self.peq.config().plana() || self.comparacion.is_some();
        if procesa && self.opciones.dsd == SalidaDsd::DopOPcm {
            return ViaDsd::Pcm;
        }
        if !procesa && directo_posible && destino == fs {
            ViaDsd::Directo
        } else {
            ViaDsd::Remodulado(destino)
        }
    }

    /// Cómo sale la pista DSD que se decodifica ahora (`None`: no es DSD).
    fn via_actual(&self) -> Option<ViaDsd> {
        let o = self.decodificador.as_ref()?.origen();
        o.dsd?;
        Some(if o.dop {
            ViaDsd::Directo
        } else if let Some(r) = &self.remodulador {
            ViaDsd::Remodulado(r.frecuencia_dsd)
        } else {
            ViaDsd::Pcm
        })
    }

    /// ¿La pista DSD en curso tendría que salir de otra forma? (se puso o
    /// se quitó la EQ, la comparación…)
    fn via_dsd_cambia(&self) -> bool {
        let (Some(actual), Some(d)) = (self.via_actual(), &self.decodificador) else { return false };
        let fs = d.origen().dsd.unwrap_or(0);
        actual != self.via_dsd(fs, d.admite_dop())
    }

    /// El DSD más rápido, hasta `fs`, que el DAC acepta por DoP (la misma
    /// familia, de DSD64 para arriba). Si no se sabe qué acepta, se supone
    /// que todo: al abrir se comprueba y lo que rechace se apunta.
    fn dop_admitido(&self, fs: u32) -> Option<u32> {
        let aceptadas = self.dac_dop.get(&self.dispositivo);
        let base = if fs % FAMILIA_44K1 == 0 { DSD64_44K1 } else { DSD64_48K };
        let mut r = fs.min(base * MULTIPLO_DSD_MAX);
        while r >= base {
            if aceptadas.is_none_or(|a| a.contains(&(r / BITS_DSD_POR_PALABRA))) {
                return Some(r);
            }
            r /= 2;
        }
        None
    }

    /// Pregunta al DAC qué frecuencias admite por DoP, la primera vez que
    /// suena DSD por él (luego queda guardado). Si el driver no admite a
    /// dos a la vez, se suelta antes la salida (dejando sonar lo pendiente).
    fn sondear_dop(&mut self) {
        let d = self.dispositivo.clone();
        if self.opciones.dsd == SalidaDsd::Pcm || self.dac_dop.contains_key(&d) || self.sondeados.contains(&d) {
            return;
        }
        self.sondeados.push(d.clone());
        if salida::sondeo_sin_salida(&d) && self.salida.is_some() {
            // Lo que retenía la pista anterior sale antes de soltarla.
            self.cerrar_pista_anterior(false, false);
            if let Some(s) = &mut self.salida {
                let _ = s.drenar();
            }
            self.capturar_ultima();
            if let Some(mut s) = self.salida.take() {
                s.detener();
            }
        }
        if let Some(v) = salida::frecuencias_dop(&d) {
            eprintln!("motor: DoP en {d}: {v:?} Hz");
            self.dac_dop.insert(d, v);
            self.guardar_dac_dop();
        }
    }

    /// El DAC rechazó palabras DoP a `frecuencia`: no se vuelve a pedir.
    fn rechazar_dop(&mut self, frecuencia: u32) {
        let lista = self.dac_dop.entry(self.dispositivo.clone()).or_insert_with(|| salida::FRECUENCIAS_DOP.to_vec());
        lista.retain(|&f| f != frecuencia);
        self.guardar_dac_dop();
    }

    fn cargar_dac_dop(&mut self, archivo: PathBuf) {
        if let Ok(t) = std::fs::read_to_string(&archivo) {
            if let Ok(m) = serde_json::from_str::<HashMap<String, Vec<u32>>>(&t) {
                self.dac_dop = m;
            }
        }
        self.archivo_dac = Some(archivo);
    }

    fn guardar_dac_dop(&self) {
        let Some(a) = &self.archivo_dac else { return };
        if let Ok(t) = serde_json::to_string_pretty(&self.dac_dop) {
            if let Err(e) = std::fs::write(a, t) {
                eprintln!("motor: no se pudo guardar {}: {e}", a.display());
            }
        }
    }

    /// Se vuelve a preguntar al DAC elegido la próxima vez que suene DSD.
    fn olvidar_dac_dop(&mut self) {
        let d = self.dispositivo.clone();
        self.sondeados.retain(|x| *x != d);
        if self.dac_dop.remove(&d).is_some() {
            self.guardar_dac_dop();
        }
    }

    /// Cómo mide el analizador las pistas con el PEQ: por la misma cadena
    /// que la salida.
    fn cadena(&self) -> Option<Ajustes> {
        Some(self.ajustes())
    }

    fn ajustes(&self) -> Ajustes {
        Ajustes { fija: self.opciones.frecuencia_fija, fase: self.opciones.fase_remuestreo, sobremuestreo: self.opciones.sobremuestreo }
    }

    /// Firma de la medida de una pista con el PEQ `config` por la cadena de
    /// la salida.
    fn firma_peq(&self, config: &ConfigPeq) -> u64 {
        pico::firma_cadena(config, self.cadena())
    }

    /// Plan de la pista que se decodifica.
    fn plan(&self) -> Option<Plan> {
        self.cadena.as_ref().map(|c| c.plan())
    }

    /// Tras cambiar el PEQ: si la pista en curso necesita otra cadena, se
    /// rehace cuando el PEQ se quede quieto. Para no cortar a cada ajuste,
    /// en mitad de una pista el sobremuestreo solo sube; baja (o se quita)
    /// en cuanto deja de hacer falta del todo: EQ apagada o plana, modo
    /// Cookbook u opción apagada (así vuelve el bit-perfect).
    fn revisar_plan(&mut self) {
        let Some(origen) = self.decodificador.as_ref().map(|d| d.origen().clone()) else { return };
        let (Some(actual), nuevo) = (self.plan(), self.plan_para(&origen)) else { return };
        let quitar = !nuevo.sobremuestreado() && actual.sobremuestreado() && !(self.opciones.sobremuestreo && self.peq.config().admite_sobremuestreo());
        if (nuevo != actual && (nuevo.peq > actual.peq || quitar)) || self.via_dsd_cambia() {
            self.replanear_en = Some(Instant::now() + REPOSO_CADENA);
        } else {
            self.replanear_en = None;
        }
    }

    /// Rehace la cadena de la pista en curso y sigue en el mismo punto (como
    /// una búsqueda), si de verdad cambia.
    fn rehacer_cadena(&mut self) {
        let Some(origen) = self.decodificador.as_ref().map(|d| d.origen().clone()) else { return };
        if !self.activo || (Some(self.plan_para(&origen)) == self.plan() && !self.via_dsd_cambia()) {
            return;
        }
        self.reconfigurar_salida(Self::vaciar_salida);
    }

    /// Cómo ve la salida esta pista: tal cual, o como señal procesada en
    /// coma flotante (PEQ o remuestreo) a la frecuencia de salida.
    fn origen_para_salida(&self, origen: &Origen, dsp: bool) -> Origen {
        if origen.dop {
            return origen.clone();
        }
        let frecuencia = self.frecuencia_salida(origen);
        if frecuencia != origen.frecuencia {
            Origen { frecuencia, ..origen_dsp(origen) }
        } else if dsp {
            origen_dsp(origen)
        } else {
            origen.clone()
        }
    }

    /// Escribe en la salida la cola que el remuestreador aún retenía y lo
    /// suelta. Se llama cuando la señal no continúa (fin de la cola o pista
    /// siguiente con otro formato).
    /// `sigue_remodulador`: la pista siguiente sigue por el mismo
    /// remodulador de DSD (no se vacía).
    fn cerrar_remuestreo(&mut self, sigue_remodulador: bool) {
        let canales = self.limites.back().map(|l| l.origen.canales).unwrap_or(2);
        let mut cola = Vec::new();
        if let Some(mut cadena) = self.cadena.take().filter(|c| c.remuestrea()) {
            // Lo que retenía la subida pasa aún por el PEQ y la bajada.
            let peq = &mut self.peq;
            cadena.terminar(&mut cola, |v| {
                if !peq.plano() {
                    peq.procesar(v);
                }
            });
            self.atenuar(&mut cola, canales);
        }
        let bloque = match &mut self.remodulador {
            Some(r) => {
                // DSD remodulado: lo retenido pasa al modulador y, si la
                // pista siguiente no sigue por él, sale también su cola.
                let mut palabras = Vec::new();
                r.procesar(&cola, &mut palabras);
                if !sigue_remodulador {
                    r.terminar(&mut palabras);
                }
                dsd::sellar_dop(&mut palabras, r.canales(), &mut self.dop_fa);
                if !sigue_remodulador {
                    self.remodulador = None;
                }
                Bloque::Entero(palabras)
            }
            None => Bloque::Flotante(cola),
        };
        if bloque.frames(canales) == 0 {
            return;
        }
        let frames = bloque.frames(canales) as i64;
        if let Some(s) = &mut self.salida {
            if s.escribir(&bloque).is_ok() {
                self.total_escrito += frames;
            }
        }
    }

    /// Cierra lo que quedó pendiente de la pista anterior. `continua`: la
    /// pista siguiente sigue por el mismo remuestreador (gapless).
    fn cerrar_pista_anterior(&mut self, continua: bool, sigue_remodulador: bool) {
        if !continua || (self.remodulador.is_some() && !sigue_remodulador) {
            self.cerrar_remuestreo(sigue_remodulador);
        }
        if let Some(completa) = self.fin_de_pista.take() {
            if let Some(s) = &mut self.salida {
                s.fin_tramo(completa);
            }
        }
    }

    /// Pista que está sonando y posición en segundos.
    fn posicion_actual(&mut self) -> (usize, f64) {
        let reproducidos = self.reproducidos();
        match self.sonando() {
            Some(l) => (l.indice, ((reproducidos - l.inicio).max(0)) as f64 / l.frecuencia_salida as f64),
            None => (self.indice, 0.0),
        }
    }

    fn reproducidos(&mut self) -> i64 {
        let retraso = self.salida.as_mut().map(|s| s.retraso()).unwrap_or(0);
        self.total_escrito - retraso
    }

    fn sonando(&mut self) -> Option<&Limite> {
        let r = self.reproducidos();
        while self.limites.len() > 1 && self.limites[1].inicio <= r {
            if let Some(l) = self.limites.pop_front() {
                self.recordar_anterior(&l);
            }
        }
        if let Some((_, objetivo)) = self.rg_subida.filter(|&(inicio, _)| inicio <= r) {
            self.rg_subida = None;
            self.mover_replaygain(objetivo);
            self.publicar_replaygain();
        }
        self.limites.front()
    }

    /// La pista `l` terminó de sonar: su verificación pasa a ser "la anterior".
    fn recordar_anterior(&mut self, l: &Limite) {
        if self.anterior.as_ref().map(|a| a.tramo) != Some(l.tramo) {
            self.anterior = Some(Anterior { nombre: nombre_de(&l.ruta), tramo: l.tramo, estado: None });
        }
        self.refrescar_anterior();
    }

    /// Pide a la salida el resultado (quizá ya completo) de la pista anterior.
    fn refrescar_anterior(&mut self) {
        if let (Some(a), Some(s)) = (&mut self.anterior, &mut self.salida) {
            if let Some(e) = s.verificacion(a.tramo) {
                a.estado = Some(e);
            }
        }
    }

    fn texto_anterior(&self) -> Option<String> {
        let a = self.anterior.as_ref()?;
        let e = a.estado.as_ref()?;
        (e.frames_verificados > 0 || !e.coincide).then(|| senal::resumen_verificacion(&a.nombre, e))
    }

    /// `Comando::Olvidar`.
    fn olvidar(&mut self, rutas: &HashSet<PathBuf>) {
        let cola = self.cola.clone();
        if !cola.iter().any(|r| rutas.contains(r)) {
            return;
        }
        let se_va = |i: usize| cola.get(i).is_some_and(|r| rutas.contains(r));
        // Lugar en la cola nueva de la pista `i` o, si se va, de la primera que queda detrás.
        let lugar = |i: usize| cola.iter().take(i).filter(|r| !rutas.contains(*r)).count();
        let nueva = Arc::new(cola.iter().filter(|r| !rutas.contains(*r)).cloned().collect::<Vec<_>>());
        if let Some(p) = &mut self.perdido {
            if se_va(p.indice) {
                p.segundos = 0.0;
            }
            p.indice = lugar(p.indice);
            let queda = p.indice < nueva.len();
            self.poner_cola(nueva);
            if queda {
                self.publicar_perdido();
            } else {
                self.olvidar_perdido();
                self.detener();
            }
            return;
        }
        if !self.activo {
            self.indice = lugar(self.indice);
            self.poner_cola(nueva);
            return;
        }
        let (actual, segundos) = self.posicion_actual();
        // La que suena, o una de detrás que ya está de camino a la salida: hay que cortar.
        let cortar = se_va(actual) || se_va(self.indice) || self.limites.iter().any(|l| se_va(l.indice));
        if !cortar {
            self.indice = lugar(self.indice);
            for l in &mut self.limites {
                l.indice = lugar(l.indice);
            }
            self.poner_cola(nueva);
            self.medir_siguiente();
            self.actualizar(true);
            return;
        }
        let pausado = self.pausado;
        self.vaciar_salida();
        // Soltar el archivo antes de publicar la cola: quien lo va a borrar espera a verla.
        self.decodificador = None;
        self.poner_cola(nueva);
        self.empezar_en(lugar(actual), if se_va(actual) { 0.0 } else { segundos });
        if pausado && self.activo {
            self.atender(Comando::Pausar);
        }
    }

    fn poner_cola(&mut self, cola: Arc<Vec<PathBuf>>) {
        self.cola = cola;
        self.con_estado(|s| {
            s.cola = self.cola.len();
            s.rutas_cola = Some(self.cola.clone());
        });
    }

    /// Descarta lo pendiente en la salida sin cerrarla (búsqueda, saltos).
    fn vaciar_salida(&mut self) {
        if let Some(s) = &mut self.salida {
            if let Err(e) = s.vaciar() {
                self.poner_error(e);
            }
        }
        self.limites.clear();
    }

    /// Abre la pista `indice` en `segundos` y empieza a reproducir.
    fn empezar_en(&mut self, indice: usize, segundos: f64) {
        self.decodificador = None;
        self.fallos_seguidos = 0;
        self.peq.reiniciar();
        // Salto o cola nueva: lo que retenían los remuestreos ya no sirve.
        self.cadena = None;
        self.remodulador = None;
        self.replanear_en = None;
        self.fin_de_pista = None;
        if indice >= self.cola.len() {
            self.detener();
            return;
        }
        self.activo = true;
        self.pausado = false;
        if let Some(s) = &mut self.salida {
            let _ = s.continuar();
        }
        match self.abrir_pista(indice, segundos) {
            Apertura::Lista => {}
            Apertura::PistaNoValida => self.siguiente_valida(indice + 1),
            Apertura::SinDispositivo => {
                if !self.esperar_si_ausente(indice, segundos) {
                    self.detener();
                }
            }
        }
        self.actualizar(true);
    }

    /// Intenta las pistas desde `desde` hasta encontrar una que se pueda
    /// abrir. Si lo que falla es el dispositivo, se detiene en lugar de
    /// repetir el mismo error con toda la cola.
    fn siguiente_valida(&mut self, mut desde: usize) {
        while desde < self.cola.len() {
            match self.abrir_pista(desde, 0.0) {
                Apertura::Lista => return,
                Apertura::PistaNoValida => desde += 1,
                Apertura::SinDispositivo => {
                    self.capturar_ultima();
                    if !self.esperar_si_ausente(desde, 0.0) {
                        self.detener();
                    }
                    return;
                }
            }
        }
        self.terminar();
    }

    /// Abre decodificador y salida para la pista; registra su límite.
    fn abrir_pista(&mut self, indice: usize, segundos: f64) -> Apertura {
        let ruta = self.cola[indice].clone();
        self.fallo_dispositivo = false;
        let mut dec = match Decodificador::abrir(&ruta) {
            Ok(d) => d,
            Err(e) => {
                self.poner_error(e);
                return Apertura::PistaNoValida;
            }
        };
        // DSD: intacto por DoP, remodulado (PEQ → DSD → DoP) o en PCM. La
        // primera vez que suena DSD por este DAC se le pregunta qué admite.
        let mut remodular = None;
        if let Some(fs) = dec.origen().dsd {
            self.sondear_dop();
            match self.via_dsd(fs, dec.admite_dop()) {
                ViaDsd::Directo => {
                    dec.a_dop();
                }
                ViaDsd::Remodulado(destino) => remodular = Some(destino),
                ViaDsd::Pcm => {}
            }
        }
        let mut inicio_frames = 0i64;
        if segundos > 0.0 {
            match dec.buscar(segundos) {
                Ok(s) => inicio_frames = (s * dec.origen().frecuencia as f64).round() as i64,
                Err(e) => self.poner_error(e),
            }
        }
        let origen = dec.origen().clone();
        // Frecuencia de salida fija: las pistas de otra frecuencia se
        // remuestrean; si la anterior usaba la misma conversión, se sigue
        // con el mismo remuestreador (gapless).
        let frecuencia_salida = self.frecuencia_salida(&origen);
        // El PEQ trabaja a la mayor de las dos frecuencias (con más
        // frecuencia de muestreo los filtros siguen mejor a la curva) o, con
        // el sobremuestreo, más arriba si su curva lo necesita.
        let plan = self.plan_para(&origen);
        let remuestrear = plan.subida().is_some() || plan.bajada().is_some();
        let fase = self.opciones.fase_remuestreo;
        let sigue_remodulador = remodular.is_some_and(|destino| {
            self.remodulador.as_ref().is_some_and(|r| r.sirve(origen.frecuencia, destino, origen.canales as usize))
        });
        let continua = remuestrear
            && self.cadena.as_ref().is_some_and(|c| c.sirve(plan, origen.canales, fase))
            && (self.remodulador.is_none() || sigue_remodulador);
        self.cerrar_pista_anterior(continua, sigue_remodulador);
        if !continua {
            self.cadena = Some(Cadena::new(plan, origen.canales, fase));
        }
        self.replanear_en = None;
        self.peq.formato(plan.peq, origen.canales);
        // Gapless: el preamp nuevo entra con una rampa corta justo en el
        // primer frame de esta pista.
        let gapless = self.activo && self.decodificador.is_none() && self.salida.is_some() && segundos <= 0.0 && !self.limites.is_empty();
        self.preparar_preamp(&ruta, gapless);
        self.preparar_proteccion(&ruta, &origen, gapless);
        let dsp = remuestrear || !self.peq.config().plana() || !self.peq.plano() || remodular.is_some();
        let para_salida = match remodular {
            Some(destino) => origen_dop(&origen, destino),
            None => self.origen_para_salida(&origen, dsp),
        };
        if let Err(e) = self.asegurar_salida(&para_salida) {
            if para_salida.dop && !e.del_dispositivo {
                // El DAC no admite DoP a esta frecuencia: se apunta y se
                // vuelve a abrir (más despacio, o en PCM).
                eprintln!("motor: {} ({} Hz): {}", nombre_de(&ruta), para_salida.frecuencia, e.mensaje);
                self.rechazar_dop(para_salida.frecuencia);
                self.remodulador = None;
                return self.abrir_pista(indice, segundos);
            }
            return if e.del_dispositivo {
                self.poner_error(e.mensaje);
                self.fallo_dispositivo = true;
                Apertura::SinDispositivo
            } else {
                self.poner_error(format!("{}: {}", nombre_de(&ruta), e.mensaje));
                Apertura::PistaNoValida
            };
        }
        if let (Some(destino), false) = (remodular, sigue_remodulador) {
            match Remodulador::new(origen.frecuencia, destino, origen.canales as usize) {
                Ok(r) => self.remodulador = Some(r),
                Err(e) => {
                    self.poner_error(format!("{}: {e}", nombre_de(&ruta)));
                    return Apertura::PistaNoValida;
                }
            }
        }
        let (subida, bajada) = self.cadena.as_ref().map(|c| c.info()).unwrap_or((None, None));
        // DSD remodulado: lo que llega a la salida son palabras DoP.
        let frecuencia_salida = remodular.map_or(frecuencia_salida, |destino| destino / BITS_DSD_POR_PALABRA);
        let dsd = origen.dsd.map(|fuente| senal::InfoDsd {
            fuente,
            salida: if origen.dop { Some(fuente) } else { remodular },
            directo: origen.dop,
            banda_hz: dec.banda_dsd(),
        });
        // El comienzo de la pista, en frames de salida.
        let inicio_salida =
            (inicio_frames as i128 * frecuencia_salida as i128 / origen.frecuencia.max(1) as i128) as i64;
        let inicio = self.total_escrito - inicio_salida;
        self.preparar_replaygain(&ruta, inicio, gapless);
        self.limites.push_back(Limite {
            inicio,
            indice,
            ruta: ruta.clone(),
            duracion: dec.duracion(),
            frecuencia_salida,
            subida,
            bajada,
            sobremuestreo: plan.factor(),
            origen,
            tramo: 0,
            dsd,
        });
        self.salida_dsp = dsp;
        self.indice = indice;
        // Verificación: un tramo nuevo por pista. El MD5 del archivo solo se
        // puede comprobar si se reproduce entera desde el primer frame.
        let desde_inicio = inicio_frames == 0 && segundos <= 0.0;
        self.pista_integra = desde_inicio;
        self.nuevo_tramo(desde_inicio, dec.md5_audio());
        self.pista_integra = desde_inicio;
        self.decodificador = Some(dec);
        // Con la pista ya en curso: la igualación usa su sonoridad medida.
        self.igualar(gapless);
        self.medir_siguiente();
        Apertura::Lista
    }

    /// ¿El PEQ necesita el preamp automático medido? (activo, «Auto» y no
    /// plano)
    fn necesita_auto(&self) -> bool {
        let c = self.peq.config();
        c.activado && c.preamp_auto && !c.plana()
    }

    /// ¿Hay que medir las pistas con el PEQ (pico real y sonoridad)? Con
    /// «Auto» para el preamp; con la comparación A/B, para igualar.
    fn necesita_medida(&self) -> bool {
        let c = self.peq.config();
        c.activado && !c.plana() && (c.preamp_auto || self.comparacion.is_some())
    }

    /// Pista que se está decodificando (la que recibe el PEQ ahora).
    fn ruta_en_curso(&self) -> Option<PathBuf> {
        self.decodificador.as_ref().map(|d| d.ruta().to_path_buf())
    }

    /// Fija el preamp automático para la pista que empieza: de la caché o,
    /// si no está medida, se pide la medida con urgencia y se empieza ya con
    /// un preamp provisional más bajo que el que dará la medida
    /// (`preamp_provisional`); al terminar sube con rampa (`revisar_preamp`).
    /// Con el preamp por álbum no hay provisional: se espera a la medida
    /// (`esperar_pico`), salvo en el paso gapless, que no puede esperar. Lo
    /// normal es que ya esté medido por adelantado.
    fn preparar_preamp(&mut self, ruta: &std::path::Path, gapless: bool) {
        self.medir_en = None;
        if !self.necesita_auto() {
            self.auto_de = None;
            self.pico_actual = None;
            self.pico_de_album = false;
            if self.necesita_medida() {
                // Comparación con preamp manual: se mide sin esperar.
                let config = self.peq.config().clone();
                self.analizador.pedir_en(ruta, &config, self.cadena(), true);
            }
            return;
        }
        let config = self.peq.config().clone();
        let firma = self.firma_peq(&config);
        let mut medido = self.pico_preamp(ruta, firma);
        if medido.is_none() && self.por_album() && !gapless {
            medido = self.esperar_pico(ruta, &config, firma);
        }
        let de_album = medido.is_some_and(|m| m.1);
        // Si falta algo de la pista (no se ha medido, o se midió antes de que
        // existiera la sonoridad) se pide; si está todo, no hace nada. Con el
        // pico de su álbum ya medido no hace falta, salvo para la sonoridad
        // de la comparación A/B.
        if !de_album || self.comparacion.is_some() {
            self.analizador.pedir_en(ruta, &config, self.cadena(), true);
        }
        if !de_album {
            self.medir_album(ruta, true);
        }
        match medido {
            Some(m) => self.aplicar_pico(ruta.to_path_buf(), m, gapless),
            None => {
                let db = self.preamp_provisional(&config, firma);
                self.peq.fijar_preamp_auto(Some(db), gapless);
                self.auto_de = Some(ruta.to_path_buf());
                self.pico_actual = None;
                self.pico_de_album = false;
            }
        }
    }

    /// Antes de que suene una pista sin nada medido: espera a la medida de
    /// la pista (con todos los núcleos), como mucho `ESPERA_PICO_MAX`. Al
    /// disco entero no se espera (con el sobremuestreo son segundos): si
    /// está ya, va el suyo; si no, el de la pista, que basta para no
    /// recortar, y el del disco entra desde la siguiente.
    fn esperar_pico(&mut self, ruta: &Path, config: &ConfigPeq, firma: u64) -> Option<(f64, bool)> {
        self.analizador.pedir_en(ruta, config, self.cadena(), true);
        self.analizador.esperar(ruta, firma, ESPERA_PICO_MAX);
        self.pico_preamp(ruta, firma)
    }

    /// Preamp por álbum: con «Automático» y la opción encendida.
    fn por_album(&self) -> bool {
        self.opciones.preamp_album && self.necesita_auto()
    }

    /// Con qué se miden ahora los picos: la EQ y la cadena de la salida.
    fn objetivo(&self) -> Objetivo {
        let config = self.peq.config().clone();
        Objetivo { firma: self.firma_peq(&config), cadena: self.cadena(), config }
    }

    /// Pico con el que va el preamp automático de `ruta` con la EQ de
    /// `firma`: el de su álbum si ya se midió entero (nunca por debajo del
    /// de la pista, si se conoce) o el de la pista. `true`: el del álbum.
    fn pico_preamp(&mut self, ruta: &Path, firma: u64) -> Option<(f64, bool)> {
        let pista = self.analizador.consultar(ruta, firma);
        let album = if self.por_album() { self.repaso.pico(ruta, firma) } else { None };
        match album {
            Some(a) => Some((pista.map_or(a, |p| p.max(a)), true)),
            None => pista.map(|p| (p, false)),
        }
    }

    /// Fija el preamp automático de `ruta` con un pico de `pico_preamp`.
    fn aplicar_pico(&mut self, ruta: PathBuf, (pico_db, de_album): (f64, bool), suave: bool) {
        self.peq.fijar_preamp_auto(Some(pico::preamp_de_pico(pico_db)), suave);
        self.auto_de = Some(ruta);
        self.pico_actual = Some(pico_db);
        self.pico_de_album = de_album;
    }

    /// Pide medir el álbum de `ruta` si se mide por álbum y falta.
    /// `urgente`: el de la pista que suena.
    fn medir_album(&mut self, ruta: &Path, urgente: bool) {
        if !self.por_album() {
            return;
        }
        let objetivo = self.objetivo();
        let analizador = &mut self.analizador;
        self.repaso.medir(ruta, &objetivo, |r| analizador.consultar(r, objetivo.firma), urgente);
    }

    /// Hay picos de álbum nuevos (o cambió la biblioteca): si la pista en
    /// curso iba con el provisional y ya está el de su álbum, pasa a ese. Si
    /// ya sonaba con un pico medido (el suyo, que basta para no recortar), no
    /// se toca a mitad de canción: el del álbum entra desde la siguiente.
    fn revisar_album(&mut self) {
        self.version_album = self.repaso.version();
        let no_cabe = self.repaso.no_cabe();
        self.con_estado(|s| s.preamp_no_cabe = no_cabe);
        if !self.por_album() {
            return;
        }
        let Some(ruta) = self.ruta_en_curso() else { return };
        let firma = self.firma_peq(self.peq.config());
        let Some(m) = self.pico_preamp(&ruta, firma).filter(|m| m.1) else { return };
        if self.pico_actual.is_none() || self.auto_de.as_ref() != Some(&ruta) {
            self.aplicar_pico(ruta, m, self.activo);
            self.actualizar(true);
        }
    }

    /// Se encendió o apagó el preamp por álbum: la pista en curso pasa al
    /// pico de su álbum o al suyo. Si el suyo no se había medido (bastaba el
    /// del álbum), se mide y mientras sigue el que había, que es menor.
    fn tras_cambio_album(&mut self) {
        if !self.necesita_auto() {
            return;
        }
        let Some(ruta) = self.ruta_en_curso() else { return };
        let config = self.peq.config().clone();
        let firma = self.firma_peq(&config);
        match self.pico_preamp(&ruta, firma) {
            Some(m) => self.aplicar_pico(ruta.clone(), m, self.activo),
            None => {
                self.pico_actual = None;
                self.pico_de_album = false;
            }
        }
        self.analizador.pedir_en(&ruta, &config, self.cadena(), true);
        self.medir_album(&ruta, true);
        self.medir_siguiente();
        self.actualizar(true);
    }

    /// Cambió la EQ, la cadena, la biblioteca o las opciones: la tabla de
    /// picos de álbum pasa a la EQ de ahora y el repaso de fondo de la
    /// biblioteca sigue con lo de ahora (y con el procesador elegido) cuando
    /// diga `hora_del_repaso`. Si la EQ es otra, el repaso con la anterior se
    /// para ya.
    fn programar_repaso(&mut self) {
        let firma = self.por_album().then(|| self.firma_peq(self.peq.config()));
        let anterior = self.repaso.firma_eq();
        self.repaso.eq(firma);
        self.repaso.uso(self.opciones.nucleos_analisis);
        if self.repaso.repasando().is_some() && self.repaso.repasando() != firma {
            self.repaso.repasar(None);
        }
        self.repasar_en = firma.map(|f| hora_del_repaso(f, anterior, self.firma_repaso, self.repasar_en, Instant::now()));
    }

    /// Preamp automático mientras se mide la pista que suena: lo más bajo
    /// entre la cota del mayor realce de la curva (una pista que llega a
    /// 0 dBFS) y la última medida con este PEQ, menos `MARGEN_PROVISIONAL_DB`.
    fn preamp_provisional(&self, config: &ConfigPeq, firma: u64) -> f64 {
        let cota = pico::OBJETIVO_DBTP - config.realce_maximo(self.peq.frecuencia());
        let db = self.analizador.estimado(firma).map_or(cota, |e| e.min(cota));
        db - MARGEN_PROVISIONAL_DB
    }

    /// Mide por adelantado las pistas siguientes de la cola
    /// (`POR_ADELANTADO`, por orden). Con frecuencia de salida fija, además,
    /// diseña ya el filtro de remuestreo de la siguiente en otro hilo (hasta
    /// ~0,15 s la primera vez) para que el paso gapless no tenga que esperar.
    fn medir_siguiente(&mut self) {
        let siguientes: Vec<PathBuf> = self.cola.iter().skip(self.indice + 1).take(POR_ADELANTADO).cloned().collect();
        let Some(r) = siguientes.first() else { return };
        if self.opciones.frecuencia_fija.is_some() || self.opciones.sobremuestreo {
            if let Ok(d) = Decodificador::abrir(r) {
                let plan = self.plan_para(d.origen());
                let fase = self.opciones.fase_remuestreo;
                let etapas: Vec<(u32, u32)> = plan.subida().into_iter().chain(plan.bajada()).collect();
                if !etapas.is_empty() {
                    let _ = std::thread::Builder::new().name("diseno-remuestreo".into()).spawn(move || {
                        for (e, s) in etapas {
                            super::remuestreo::preparar(e, s, fase);
                        }
                    });
                }
            }
        }
        for r in &siguientes {
            self.pedir_adelantado(r, Prioridad::Fondo);
        }
        // El álbum de la siguiente, si es otro: medido antes de que empiece.
        if let (Some(actual), Some(siguiente)) = (self.ruta_en_curso(), siguientes.first()) {
            if !self.repaso.mismo_album(&actual, siguiente) {
                self.medir_album(siguiente, false);
            }
        }
    }

    /// Pide medir una pista antes de que suene, con lo que necesitará al
    /// empezar con la configuración de ahora: con el PEQ en «Auto» (o
    /// comparando), su pico real y sonoridad después del PEQ; sin PEQ, el
    /// pico de la fuente si es de coma flotante (MP3, AAC, Vorbis) o se va a
    /// remuestrear. Una pista entera sin PEQ no necesita nada.
    fn pedir_adelantado(&mut self, ruta: &std::path::Path, prioridad: Prioridad) {
        if self.necesita_medida() {
            let config = self.peq.config().clone();
            // Con el pico de su álbum ya medido, la pista no hace falta (salvo
            // para comparar: su sonoridad).
            let basta_album = self.comparacion.is_none() && self.por_album() && self.repaso.pico(ruta, self.firma_peq(&config)).is_some();
            if !basta_album {
                self.analizador.pedir_cadena(ruta, &config, self.cadena(), prioridad);
            }
            if let (Some(_), Some(b)) = (self.comparacion, self.perfil_b.clone()) {
                self.analizador.pedir_cadena(ruta, &b, self.cadena(), prioridad);
            }
        } else if self.peq.config().plana() {
            let origen = Decodificador::abrir(ruta).ok().map(|d| d.origen().clone());
            if let Some(o) = origen.filter(|o| self.necesita_proteccion(o)) {
                self.pedir_fuente(ruta, &o, prioridad);
            }
        }
    }

    /// Cómo se mide el pico de la fuente de esta pista para no recortar: tal
    /// cual sale del decodificador o, si se remuestrea, después del filtro
    /// de remuestreo (los picos cambian). Devuelve la firma de la caché.
    fn medida_fuente(&self, origen: &Origen) -> (u64, Option<pico::Remuestreo>) {
        let salida = self.frecuencia_salida(origen);
        if salida != origen.frecuencia {
            let r = pico::Remuestreo { salida, fase: self.opciones.fase_remuestreo };
            (pico::firma_fuente_remuestreada(r), Some(r))
        } else {
            (pico::firma_fuente(), None)
        }
    }

    fn pedir_fuente(&mut self, ruta: &std::path::Path, origen: &Origen, prioridad: Prioridad) {
        let remuestreo = self.medida_fuente(origen).1;
        self.analizador.pedir_con(ruta, &pico::config_fuente(), remuestreo, prioridad);
    }

    /// ¿Hay que vigilar los picos de esta pista? Las fuentes en coma
    /// flotante (MP3, AAC, Vorbis, PCM flotante) pueden pasar de 0 dBFS al
    /// decodificar (§3.2), y una pista grabada al límite puede pasar al
    /// remuestrearla (los picos entre muestras pasan a ser muestras, §4d).
    /// Con el PEQ encendido ya lo evita su preamp automático. Una pista
    /// entera que sale a su frecuencia no se toca nunca (bit-perfect).
    fn necesita_proteccion(&self, origen: &Origen) -> bool {
        // El DSD intacto por DoP no se toca. (Un DSD multicanal sale
        // remodulado aunque aquí parezca directo, pero su mezcla a estéreo
        // ya deja más de 7 dB de margen: tampoco puede recortar.)
        if origen.dop || origen.dsd.is_some_and(|fs| self.via_dsd(fs, true) == ViaDsd::Directo) {
            return false;
        }
        self.peq.config().plana() && (!origen.es_entera() || self.frecuencia_salida(origen) != origen.frecuencia)
    }

    /// Atenuación mínima de la pista que empieza para que no recorte: de la
    /// caché o, si no está medida, provisional mientras se mide (como el
    /// preamp automático, sin esperar).
    fn preparar_proteccion(&mut self, ruta: &std::path::Path, origen: &Origen, gapless: bool) {
        if !self.necesita_proteccion(origen) {
            // Inmediato: una pista sin pérdida que sigue suena bit-perfect
            // desde su primer frame.
            self.fuente = None;
            self.peq.fijar_atenuacion(0.0, false);
            return;
        }
        let firma = self.medida_fuente(origen).0;
        let pico = self.analizador.consultar(ruta, firma);
        if pico.is_none() {
            self.pedir_fuente(ruta, origen, Prioridad::Urgente);
        }
        self.aplicar_pico_fuente(ruta, firma, pico, gapless);
    }

    /// Fija la atenuación a partir del pico real de la fuente o, mientras se
    /// mide, provisional: lo más bajo entre ninguna y la del último pico
    /// medido, menos `MARGEN_PROVISIONAL_DB`.
    fn aplicar_pico_fuente(&mut self, ruta: &std::path::Path, firma: u64, pico: Option<f64>, suave: bool) {
        if pico.is_some() {
            self.ultimo_pico_fuente = pico;
        }
        let db = match pico {
            Some(p) => pico::atenuacion_de_pico(p),
            None => self.ultimo_pico_fuente.map_or(0.0, pico::atenuacion_de_pico) - MARGEN_PROVISIONAL_DB,
        };
        self.peq.fijar_atenuacion(db, suave);
        self.fuente = Some(Fuente { ruta: ruta.to_path_buf(), firma, pico_db: pico });
    }

    /// Tras cambiar el PEQ: al apagarlo (o dejarlo plano) con una pista en
    /// coma flotante sonando entra la atenuación de la fuente; al
    /// encenderlo se quita y manda el preamp del PEQ.
    fn actualizar_proteccion(&mut self) {
        let (Some(ruta), Some(origen)) = (self.ruta_en_curso(), self.decodificador.as_ref().map(|d| d.origen().clone())) else {
            return;
        };
        if !self.necesita_proteccion(&origen) {
            if self.fuente.take().is_some() {
                self.peq.fijar_atenuacion(0.0, self.activo);
            }
            return;
        }
        let firma = self.medida_fuente(&origen).0;
        if self.fuente.as_ref().is_some_and(|f| f.ruta == ruta && f.firma == firma) {
            return;
        }
        let pico = self.analizador.consultar(&ruta, firma);
        if pico.is_none() {
            self.pedir_fuente(&ruta, &origen, Prioridad::Urgente);
        }
        self.aplicar_pico_fuente(&ruta, firma, pico, self.activo);
    }

    /// Tras cambiar el PEQ: el preamp automático de la configuración nueva.
    /// Si ya está medido se aplica; si no, se mantiene el que sonaba (para
    /// no bajar y subir el volumen a cada paso de un arrastre) y se mide
    /// la pista cuando el PEQ se queda quieto.
    fn tras_cambio_peq(&mut self, auto_antes: bool) {
        self.medir_en = None;
        self.actualizar_proteccion();
        self.programar_repaso();
        if !self.necesita_medida() {
            self.pico_actual = None;
            self.pico_de_album = false;
            return;
        }
        let Some(ruta) = self.ruta_en_curso() else {
            return;
        };
        let config = self.peq.config().clone();
        let firma = self.firma_peq(&config);
        if !self.necesita_auto() {
            // Comparación con preamp manual: solo hace falta la sonoridad.
            self.pico_actual = None;
            self.pico_de_album = false;
            if self.analizador.sonoridad(&ruta, firma).is_none_or(|s| s == Sonoridad::SinMedir) {
                self.medir_en = Some(Instant::now() + REPOSO_PEQ);
            }
            return;
        }
        if let Some(m) = self.pico_preamp(&ruta, firma) {
            if !m.1 || self.comparacion.is_some() {
                self.analizador.pedir_en(&ruta, &config, self.cadena(), true);
            }
            if !m.1 {
                self.medir_album(&ruta, true);
            }
            self.aplicar_pico(ruta, m, self.activo);
            self.medir_siguiente();
            return;
        }
        if !(auto_antes && self.auto_de.as_ref() == Some(&ruta)) {
            // No había preamp automático de esta pista: el estimado (o la
            // cota conservadora) hasta tener la medida.
            let estimado = self.analizador.estimado(firma);
            self.peq.fijar_preamp_auto(estimado, self.activo);
            self.auto_de = Some(ruta);
        }
        self.pico_actual = None;
        self.pico_de_album = false;
        self.medir_en = Some(Instant::now() + REPOSO_PEQ);
    }

    /// Medidas que terminaron y mediciones pendientes de lanzar.
    fn revisar_preamp(&mut self) {
        let medidos = self.analizador.recibir();
        self.pedir_b();
        if self.repaso.version() != self.version_album {
            self.revisar_album();
        }
        if self.repasar_en.is_some_and(|t| Instant::now() >= t) {
            self.repasar_en = None;
            let objetivo = self.por_album().then(|| self.objetivo());
            if let Some(o) = &objetivo {
                self.firma_repaso = Some(o.firma);
            }
            self.repaso.repasar(objetivo);
        }
        if self.limpiar_pistas && (!self.activo || self.pausado) && self.analizador.pendientes() == 0 {
            self.limpiar_pistas = false;
            self.analizador.limpiar_almacen(self.repaso.biblioteca());
        }
        if self.medir_en.is_some_and(|t| Instant::now() >= t) {
            self.medir_en = None;
            if let (true, Some(ruta)) = (self.necesita_medida(), self.ruta_en_curso()) {
                let config = self.peq.config().clone();
                self.analizador.pedir_en(&ruta, &config, self.cadena(), true);
                self.medir_album(&ruta, true);
                self.medir_siguiente();
            }
        }
        if medidos.is_empty() {
            return;
        }
        let Some(ruta) = self.ruta_en_curso() else { return };
        let firma = self.firma_peq(self.peq.config());
        for m in medidos {
            if m.ruta != ruta {
                continue;
            }
            if self.necesita_auto() && m.firma == firma {
                let album = if self.por_album() { self.repaso.pico(&ruta, firma) } else { None };
                let medido = album.map_or((m.pico_db, false), |a| (a.max(m.pico_db), true));
                self.aplicar_pico(ruta.clone(), medido, self.activo);
                self.actualizar(true);
            } else if self.fuente.as_ref().is_some_and(|f| f.ruta == ruta && f.firma == m.firma) {
                self.aplicar_pico_fuente(&ruta, m.firma, Some(m.pico_db), self.activo);
                self.actualizar(true);
            }
            // La comparación A/B, con el preamp que acaba de quedar.
            let firma_b = self.perfil_b.as_ref().map(|b| self.firma_peq(b));
            if self.comparacion.is_some() && (m.firma == firma || m.firma == pico::firma_fuente() || Some(m.firma) == firma_b) {
                self.igualar(self.activo);
                self.actualizar(true);
            }
        }
    }

    /// Sonoridad que añade un perfil a la pista que suena: medida, o
    /// estimada (última pista medida con el mismo perfil, o la curva).
    fn sonoridad_lado(&mut self, config: &ConfigPeq, ruta: Option<&std::path::Path>) -> SonoridadLado {
        let firma = self.firma_peq(config);
        if let Some(Sonoridad::Lufs { seco, eq }) = ruta.and_then(|r| self.analizador.sonoridad(r, firma)) {
            return SonoridadLado { diferencia: eq - seco, base: "medida", seco: Some(seco) };
        }
        if let Some(d) = self.analizador.diferencia_estimada(firma) {
            return SonoridadLado { diferencia: d, base: "otra_pista", seco: None };
        }
        let fs = self.peq.frecuencia();
        let clave = (firma, fs as u32);
        let d = match self.estimado_curva.iter().find(|e| (e.0, e.1) == clave) {
            Some(e) => e.2,
            None => {
                let d = config.sonoridad_estimada_db(fs);
                if self.estimado_curva.len() >= ESTIMADOS_MAX {
                    self.estimado_curva.remove(0);
                }
                self.estimado_curva.push((clave.0, clave.1, d));
                d
            }
        };
        SonoridadLado { diferencia: d, base: "curva", seco: None }
    }

    /// Pide medir la pista que suena con el perfil B si hace falta (sin
    /// cancelar nada: lo urgente es el PEQ). Se llama a menudo: si una
    /// medida urgente del PEQ la quitó de la cola, se vuelve a pedir.
    fn pedir_b(&mut self) {
        let (Some(_), Some(b), Some(ruta)) = (self.comparacion, &self.perfil_b, self.ruta_en_curso()) else {
            return;
        };
        let firma = self.firma_peq(b);
        if matches!(self.analizador.sonoridad(&ruta, firma), Some(Sonoridad::Lufs { .. } | Sonoridad::Silencio))
            || self.analizador.pendiente(&ruta, firma)
        {
            return;
        }
        let intentos = match &self.intentos_b {
            Some((r, f, n)) if *r == ruta && *f == firma => *n,
            _ => 0,
        };
        if intentos >= INTENTOS_B_MAX {
            return;
        }
        self.intentos_b = Some((ruta.clone(), firma, intentos + 1));
        let b = b.clone();
        self.analizador.pedir_cadena(&ruta, &b, self.cadena(), Prioridad::Elegida);
    }

    /// ¿Falta alguna medida de la comparación que está en marcha?
    fn midiendo_comparacion(&self) -> bool {
        let Some(ruta) = self.ruta_en_curso() else { return false };
        let pendiente = |c: &ConfigPeq| self.analizador.pendiente(&ruta, self.firma_peq(c));
        self.medir_en.is_some() || pendiente(self.peq.config()) || self.perfil_b.as_ref().is_some_and(pendiente)
    }

    /// Lleva al PEQ la comparación A/B con las ganancias que igualan la
    /// sonoridad de los dos lados (EBU R128). Nunca sube nada que pueda
    /// recortar: un perfil no sube nunca (su preamp ya lo deja por debajo
    /// de 0 dBTP) y la fuente sin EQ solo hasta su pico real; si haría falta
    /// más, se baja el otro lado.
    fn igualar(&mut self, suave: bool) {
        let config = self.peq.config().clone();
        if self.comparacion.is_some() && (!config.activado || config.plana()) {
            // Sin EQ no hay nada que comparar.
            self.comparacion = None;
        }
        let Some(lado) = self.comparacion else {
            self.peq.comparar(None, suave);
            self.con_estado(|s| s.comparacion = None);
            return;
        };
        let ruta = self.ruta_en_curso();
        let a = self.sonoridad_lado(&config, ruta.as_deref());
        // Perfil B con su preamp automático (medido, o estimado).
        let perfil_b = self.perfil_b.clone();
        let b = match &perfil_b {
            Some(cb) => {
                let firma = self.firma_peq(cb);
                let auto = cb.preamp_auto.then(|| {
                    ruta.as_ref()
                        .and_then(|r| self.analizador.consultar(r, firma))
                        .map(pico::preamp_de_pico)
                        .or_else(|| self.analizador.estimado(firma))
                });
                self.peq.fijar_b(Some(cb.clone()), auto.flatten(), suave);
                Some(self.sonoridad_lado(cb, ruta.as_deref()))
            }
            None => {
                self.peq.fijar_b(None, None, suave);
                None
            }
        };
        self.pedir_b();
        // Sonoridad de cada lado respecto a la fuente, con su preamp, y lo
        // que puede subir cada uno.
        let d_a = a.diferencia + self.peq.preamp_db();
        let (d_b, techo_b) = match &b {
            Some(b) => (b.diferencia + self.peq.preamp_db_b().unwrap_or(0.0), 0.0),
            None => {
                // Cuánto se puede subir la fuente sin pasar de 0 dBTP. Sin
                // medir su pico, nada (se pide la medida).
                let pico_fuente = ruta.as_ref().and_then(|r| self.analizador.consultar(r, pico::firma_fuente()));
                if let (None, Some(r)) = (pico_fuente, &ruta) {
                    if d_a > 0.0 {
                        self.analizador.pedir(r, &pico::config_fuente(), false);
                    }
                }
                (0.0, pico_fuente.map_or(0.0, |p| if p < SILENCIO_DB { 0.0 } else { pico::OBJETIVO_FUENTE_DBTP - p }))
            }
        };
        let nivel = d_a.min(d_b + techo_b);
        let a_db = (nivel - d_a) + 0.0;
        let b_db = (nivel - d_b) + 0.0;
        self.peq.comparar(Some(Igualacion { lado, a_db, b_db }), suave);
        let orden = |base: &str| ["medida", "otra_pista", "curva"].iter().position(|b| *b == base).unwrap_or(2);
        let base = match &b {
            Some(b) if orden(b.base) > orden(a.base) => b.base,
            _ => a.base,
        };
        let seco = a.seco.or(b.as_ref().and_then(|b| b.seco));
        let info = InfoComparacion {
            lado,
            perfil_b: b.is_some(),
            a_db,
            b_db,
            sonoridad_a_db: d_a,
            sonoridad_b_db: d_b,
            diferencia_db: d_a - d_b,
            base: base.to_string(),
            lufs: (base == "medida").then_some(seco).flatten().map(|l| l + nivel),
            midiendo: base != "medida" && self.midiendo_comparacion(),
        };
        self.con_estado(|s| s.comparacion = Some(info));
    }

    /// Reutiliza la salida abierta si sirve (gapless); si no, la reabre.
    fn asegurar_salida(&mut self, origen: &Origen) -> Result<(), ErrorApertura> {
        if let Some(s) = &mut self.salida {
            if s.compatible(origen) {
                s.preparar_pista(origen);
                return Ok(());
            }
            let _ = s.drenar();
            // La salida se cierra: se guarda antes el resultado de la
            // verificación de lo último que sonó por ella.
            self.capturar_ultima();
            if let Some(mut s) = self.salida.take() {
                s.detener();
            }
        }
        #[cfg(target_os = "linux")]
        if self.dispositivo.starts_with("hw:") {
            let tarjeta = super::reserva::indice_tarjeta(&self.dispositivo);
            if self.reserva.as_ref().map(|r| Some(r.tarjeta)) != Some(tarjeta) {
                self.reserva = None;
                if let Some(t) = tarjeta {
                    match super::reserva::Reserva::pedir(t, &self.dispositivo) {
                        Ok(r) => self.reserva = Some(r),
                        // Sin bus de sesión (p. ej. sin PipeWire) se puede abrir igual.
                        Err(e) => eprintln!("motor: {e}"),
                    }
                }
            }
        }
        self.salida = Some(salida::abrir(&self.dispositivo, origen, self.opciones)?);
        Ok(())
    }

    /// Guarda como "anterior" la verificación de la última pista escrita en
    /// la salida (se llama cuando ya terminó de sonar).
    fn capturar_ultima(&mut self) {
        if let Some(l) = self.limites.back().cloned() {
            self.recordar_anterior(&l);
        }
    }

    fn paso(&mut self) {
        let Some(dec) = &mut self.decodificador else {
            self.terminar();
            return;
        };
        let leido = dec.siguiente();
        let canales = dec.origen().canales;
        // DSD intacto por DoP: nunca pasa por ningún DSP (si hace falta,
        // `revisar_plan` lo reabre remodulado).
        let dop = dec.origen().dop;
        match leido {
            Ok(Some(bloque)) => {
                // Con el PEQ plano y sin remuestreo no se ejecuta ningún DSP:
                // los enteros de la fuente llegan intactos a la salida
                // (bit-perfect).
                let ecualizar = !self.peq.plano();
                let remuestrear = self.cadena.as_ref().is_some_and(|c| c.remuestrea());
                let atenuar = self.ganancia != 1.0 || self.ganancia_destino != 1.0;
                let procesar = !dop && (ecualizar || remuestrear || atenuar || self.remodulador.is_some());
                if procesar != self.salida_dsp {
                    self.preparar_salida_dsp(procesar);
                }
                let mut bloque = if procesar { self.procesar(bloque, ecualizar, canales) } else { bloque };
                if dop || self.remodulador.is_some() {
                    if let Bloque::Entero(v) = &mut bloque {
                        dsd::sellar_dop(v, canales as usize, &mut self.dop_fa);
                    }
                }
                let frames = bloque.frames(canales) as i64;
                // El remuestreador puede no tener aún nada que entregar.
                let escrito = if frames > 0 {
                    self.salida.as_mut().expect("salida abierta").escribir(&bloque)
                } else {
                    Ok(())
                };
                if let Bloque::Flotante(v) = bloque {
                    self.tampon = v;
                }
                if let Err(e) = escrito {
                    if self.dispositivo_ausente() {
                        // Desconexión en caliente: pausa donde iba.
                        let (indice, segundos) = self.posicion_actual();
                        self.entrar_perdido(indice, segundos, e);
                    } else {
                        self.poner_error(e);
                        self.detener();
                    }
                    return;
                }
                self.total_escrito += frames;
                if frames > 0 {
                    self.ultimo_bloque = frames as usize;
                }
                self.actualizar(false);
            }
            Ok(None) => {
                // Fin de pista: seguir con la siguiente en la misma salida si es
                // compatible (gapless).
                // El tramo de verificación se cierra al abrir la siguiente (o
                // al terminar la cola), cuando se sabe si hay que vaciar antes
                // la cola del remuestreador.
                self.fin_de_pista = Some(self.pista_integra);
                let siguiente = self.indice + 1;
                self.decodificador = None;
                self.siguiente_valida(siguiente);
            }
            Err(e) => {
                self.poner_error(e);
                self.fin_de_pista = Some(false);
                let siguiente = self.indice + 1;
                self.decodificador = None;
                self.siguiente_valida(siguiente);
            }
        }
    }

    /// Pasa el bloque a `f64`, aplica preamp y PEQ (`ecualizar`) y lo lleva
    /// a la frecuencia de salida fija si hace falta.
    fn procesar(&mut self, bloque: Bloque, ecualizar: bool, canales: u16) -> Bloque {
        let mut v = match bloque {
            Bloque::Flotante(v) => v,
            Bloque::Entero(e) => {
                let mut v = std::mem::take(&mut self.tampon);
                v.clear();
                v.extend(e.iter().map(|&m| m as f64 / ESCALA_PCM_I32));
                v
            }
        };
        // Cadena de la pista: [subida] → PEQ → [bajada], todo en 64 bits.
        let peq = &mut self.peq;
        let mut centro = |v: &mut Vec<f64>| {
            if ecualizar {
                peq.procesar(v);
            }
        };
        match &mut self.cadena {
            Some(c) => c.procesar(&mut v, centro),
            None => centro(&mut v),
        }
        self.atenuar(&mut v, canales);
        // DSD remodulado: de vuelta a DSD, en palabras DoP.
        if let Some(r) = &mut self.remodulador {
            let mut palabras = Vec::new();
            r.procesar(&v, &mut palabras);
            self.tampon = v;
            return Bloque::Entero(palabras);
        }
        Bloque::Flotante(v)
    }

    /// Fija el atenuador: se aplica solo si la salida no es exclusiva. Con
    /// `suave`, el cambio va en rampa (está sonando); si no, es inmediato.
    fn fijar_atenuador(&mut self, db: f64, suave: bool) {
        let db = if db.is_finite() { db.clamp(ATENUADOR_MIN_DB, 0.0) } else { 0.0 };
        let compartida = super::dispositivos::compartido(&self.dispositivo);
        self.atenuador_db = db;
        self.salida_compartida = compartida;
        self.ganancia_destino = if compartida && db < 0.0 { 10f64.powf(db / DB_AMPLITUD) } else { 1.0 };
        if !suave {
            self.ganancia = self.ganancia_destino;
        }
        self.con_estado(|s| {
            s.salida_compartida = compartida;
            s.atenuador_db = db;
        });
    }

    /// Aplica el atenuador al bloque procesado (muestras intercaladas). La
    /// ganancia sigue a la pedida con una constante de unos 15 ms, igual en
    /// todos los canales de cada frame.
    fn atenuar(&mut self, v: &mut [f64], canales: u16) {
        let g1 = self.ganancia_destino;
        if self.ganancia == 1.0 && g1 == 1.0 {
            return;
        }
        let canales = usize::from(canales.max(1));
        if self.ganancia == g1 {
            v.iter_mut().for_each(|x| *x *= g1);
            return;
        }
        let mut g = self.ganancia;
        for frame in v.chunks_mut(canales) {
            g += (g1 - g) * RAMPA_ATENUADOR;
            if (g - g1).abs() < GANANCIA_EPSILON {
                g = g1;
            }
            frame.iter_mut().for_each(|x| *x *= g);
        }
        self.ganancia = g;
    }

    /// Fin de la cola: dejar sonar lo pendiente y soltar todo.
    fn terminar(&mut self) {
        self.cerrar_pista_anterior(false, false);
        if let Some(s) = &mut self.salida {
            let _ = s.drenar();
        }
        self.capturar_ultima();
        self.detener();
    }

    /// ¿El DAC se fue? Lo dice la propia salida (su hilo vio el error del
    /// driver) o el sistema (ya no aparece).
    fn dispositivo_ausente(&self) -> bool {
        self.salida.as_ref().is_some_and(|s| s.dispositivo_perdido())
            || salida::presente(&self.dispositivo) == Some(false)
    }

    /// Una pista no se pudo abrir por el dispositivo: si es porque no está
    /// conectado, se queda en pausa esperándolo en vez de detenerse.
    fn esperar_si_ausente(&mut self, indice: usize, segundos: f64) -> bool {
        if !self.fallo_dispositivo || salida::presente(&self.dispositivo) != Some(false) {
            return false;
        }
        let e = self.con_estado_leer(|s| s.error.clone()).flatten().unwrap_or_default();
        self.entrar_perdido(indice, segundos, e);
        true
    }

    /// El DAC desapareció: suelta la salida sin esperar a que suene lo
    /// pendiente, deja la reproducción en pausa en `indice`/`segundos` y
    /// avisa. El resto (cola, PEQ, comparación A/B) se conserva.
    fn entrar_perdido(&mut self, indice: usize, segundos: f64, motivo: String) {
        eprintln!("motor: el DAC se desconectó ({motivo})");
        if let Some(mut s) = self.salida.take() {
            // Sin `vaciar`: el hilo de audio ya no responde.
            s.detener();
        }
        self.detener();
        self.perdido = Some(Perdido { indice, segundos, vuelto: false, sondeo: None });
        self.vigilado = Instant::now();
        let duracion = self.cola.get(indice).and_then(|r| Decodificador::abrir(r).ok()).and_then(|d| d.duracion());
        let ruta = self.cola.get(indice).map(|r| r.to_string_lossy().into_owned());
        self.con_estado(|s| {
            s.dac = EstadoDac::Perdido;
            s.error = Some(format!("El DAC se desconectó. La reproducción queda en pausa y seguirá donde estaba al reconectarlo. ({motivo})"));
            if ruta.is_some() {
                s.ruta = ruta;
                s.duracion = duracion;
            }
        });
        self.publicar_perdido();
    }

    /// Refleja en el estado la pista y posición en las que se espera al DAC.
    fn publicar_perdido(&self) {
        let Some(p) = self.perdido.clone() else { return };
        let ruta = self.cola.get(p.indice).map(|r| r.to_string_lossy().into_owned());
        // Duración de la pista nueva (solo si cambia: abrirla lee su cabecera).
        let cambia = ruta.is_some() && self.con_estado_leer(|s| s.ruta != ruta).unwrap_or(false);
        let duracion = if cambia { self.cola.get(p.indice).and_then(|r| Decodificador::abrir(r).ok()).and_then(|d| d.duracion()) } else { None };
        self.con_estado(|s| {
            s.reproduccion = Reproduccion::Pausado;
            s.indice = Some(p.indice);
            s.posicion = p.segundos;
            if ruta.is_some() && s.ruta != ruta {
                s.ruta = ruta;
                s.duracion = duracion;
            }
        });
    }

    fn olvidar_perdido(&mut self) {
        if self.perdido.take().is_some() {
            self.con_estado(|s| {
                s.dac = EstadoDac::Conectado;
                s.error = None;
            });
        }
    }

    /// El usuario pulsa reproducir con el DAC perdido: se intenta seguir
    /// donde estaba. Si aún no está, se sigue esperando.
    fn reanudar_perdido(&mut self) {
        let Some(p) = self.perdido.clone() else { return };
        if !p.vuelto {
            // Aún no se vio volver: se comprueba ahora mismo.
            let esta = match salida::presente(&self.dispositivo) {
                Some(v) => v,
                None => self.sondear(p.indice),
            };
            if !esta {
                // Sigue sin estar: se sigue esperando, sin intentar sonar.
                return;
            }
            self.restaurar_volumen();
        }
        self.perdido = None;
        self.con_estado(|s| {
            s.dac = EstadoDac::Conectado;
            s.error = None;
        });
        self.empezar_en(p.indice, p.segundos);
        if !self.activo && self.fallo_dispositivo && self.perdido.is_none() {
            let e = self.con_estado_leer(|s| s.error.clone()).flatten().unwrap_or_default();
            self.entrar_perdido(p.indice, p.segundos, e);
        }
    }

    /// El DAC volvió tras desconectarse: si su volumen por hardware vuelve
    /// más alto que antes (muchos DAC arrancan al máximo), se baja al de
    /// antes, antes de que pueda sonar. Si vuelve más bajo, se deja: nunca
    /// sube nada sin que lo pida el usuario.
    fn restaurar_volumen(&mut self) {
        let Some((d, nivel)) = self.ultimo_volumen.clone() else { return };
        if d != self.dispositivo {
            return;
        }
        let enlace = self.enlace_asio();
        // Windows tarda un poco en dar el control de volumen del aparato.
        for _ in 0..INTENTOS_RESTAURAR {
            let v = volumen::estado(&d, enlace.as_deref());
            if v.hardware {
                if v.nivel > nivel + NIVEL_EPSILON {
                    match volumen::cambiar(&d, enlace.as_deref(), Cambio::Nivel(nivel)) {
                        Ok(_) => eprintln!("volumen: el DAC volvió a {:.2}; restaurado a {nivel:.2}", v.nivel),
                        Err(e) => eprintln!("volumen: no se pudo restaurar tras reconectar: {e}"),
                    }
                }
                return;
            }
            std::thread::sleep(REINTENTO_VOLUMEN);
        }
    }

    /// Salida de Windows que lleva el volumen del driver ASIO elegido.
    fn enlace_asio(&self) -> Option<String> {
        self.enlaces_asio.get(self.dispositivo.strip_prefix("asio:")?).cloned()
    }

    /// Apunta el volumen del DAC (solo si es por hardware).
    fn recordar_volumen(&mut self, v: &volumen::Volumen) {
        if v.hardware {
            self.ultimo_volumen = Some((self.dispositivo.clone(), v.nivel));
        }
    }

    /// Lee el volumen del DAC mientras suena (ver `LECTURA_VOLUMEN`).
    fn leer_volumen(&mut self) {
        if self.perdido.is_some() {
            return;
        }
        let v = volumen::estado(&self.dispositivo, self.enlace_asio().as_deref());
        self.recordar_volumen(&v);
    }

    /// ReplayGain de la pista que se abre (su primer frame de salida es
    /// `inicio`). Bajar el volumen del DAC se hace ya, antes de que suene
    /// nada de ella (en gapless aún suena el final de la anterior: más bajo,
    /// nunca más fuerte); subirlo, en gapless, espera a que empiece a sonar
    /// (`sonando`).
    fn preparar_replaygain(&mut self, ruta: &std::path::Path, inicio: i64, gapless: bool) {
        self.rg_subida = None;
        if !self.rg.ajustes.activo {
            return;
        }
        if self.rg.dispositivo != self.dispositivo {
            // otra salida, otro volumen: se empieza de su nivel
            self.rg.dispositivo = self.dispositivo.clone();
            self.rg.aplicado = 0.0;
        }
        let ruta = ruta.to_string_lossy().into_owned();
        let objetivo = self.rg.ganancias(&ruta).para(self.rg.ajustes.modo);
        self.rg.objetivo = Some(objetivo);
        self.rg.ruta = Some(ruta);
        if gapless && objetivo > self.rg.aplicado {
            self.rg_subida = Some((inicio, objetivo));
        } else {
            if !gapless && (objetivo - self.rg.aplicado).abs() >= REPLAYGAIN_UMBRAL_DB {
                // Tras un corte el volumen del DAC se mueve con el cable ya
                // en silencio: ni el fundido de lo anterior suena más fuerte
                // ni el DAC cambia de nivel con señal.
                if let Some(s) = &mut self.salida {
                    s.esperar_silencio();
                }
            }
            self.mover_replaygain(objetivo);
        }
        self.publicar_replaygain();
    }

    /// Mueve el volumen del DAC de lo aplicado a `objetivo` (dB).
    fn mover_replaygain(&mut self, objetivo: f64) {
        let aplicado = self.rg.aplicado;
        if (objetivo - aplicado).abs() < REPLAYGAIN_UMBRAL_DB {
            return;
        }
        let enlace = self.enlace_asio();
        let v = volumen::estado(&self.dispositivo, enlace.as_deref());
        let resultado = if !v.hardware {
            Err(v.motivo.clone().unwrap_or_else(|| "Sin volumen por hardware.".into()))
        } else if !v.en_db {
            Err("El volumen del DAC no va en dB.".into())
        } else {
            let nuevo = volumen::ajustar(&v, replaygain::nivel_nuevo(v.nivel, aplicado, objetivo));
            volumen::cambiar(&self.dispositivo, enlace.as_deref(), Cambio::Nivel(nuevo)).map(|v2| {
                self.recordar_volumen(&v2);
                v2.nivel - v.nivel
            })
        };
        match resultado {
            Ok(movido) => {
                self.rg.aplicado = aplicado + movido;
                self.rg.motivo = None;
            }
            Err(motivo) => self.rg.motivo = Some(motivo),
        }
    }

    fn publicar_replaygain(&self) {
        let r = &self.rg;
        let info = InfoReplayGain {
            activo: r.ajustes.activo,
            modo: r.ajustes.modo,
            aplicado: r.aplicado,
            objetivo: r.objetivo,
            motivo: r.motivo.clone(),
        };
        self.con_estado(|s| s.replaygain = info);
    }

    /// Encender, apagar o cambiar el modo de ReplayGain. Encender toma el
    /// volumen de ahora como el del usuario; apagar lo deja como esté (nunca
    /// sube de golpe por apagarlo). Con algo sonando se aplica ya.
    fn ajustar_replaygain(&mut self, ajustes: replaygain::Ajustes) {
        if ajustes.activo != self.rg.ajustes.activo {
            self.rg.aplicado = 0.0;
            self.rg.objetivo = None;
            self.rg.motivo = None;
        }
        self.rg.ajustes = ajustes;
        self.rg_subida = None;
        let sonando = if self.activo { self.sonando().map(|l| l.ruta.clone()) } else { None };
        match sonando {
            Some(ruta) => self.preparar_replaygain(&ruta, 0, false),
            None => self.publicar_replaygain(),
        }
    }

    /// En pausa o parado: ¿se fue el DAC? Y si se había ido, ¿volvió?
    fn vigilar_dispositivo(&mut self) {
        if self.vigilado.elapsed() < VIGILANCIA {
            return;
        }
        self.vigilado = Instant::now();
        if let Some(p) = self.perdido.clone() {
            if p.vuelto {
                return;
            }
            let vuelto = match salida::presente(&self.dispositivo) {
                Some(v) => v,
                None => {
                    // No se sabe sin abrirlo: se prueba de vez en cuando.
                    if p.sondeo.is_some_and(|t| t.elapsed() < SONDEO) {
                        return;
                    }
                    if let Some(x) = &mut self.perdido {
                        x.sondeo = Some(Instant::now());
                    }
                    self.sondear(p.indice)
                }
            };
            if vuelto {
                eprintln!("motor: el DAC volvió");
                // Antes de poder sonar: el volumen vuelve a donde estaba.
                self.restaurar_volumen();
                if let Some(x) = &mut self.perdido {
                    x.vuelto = true;
                }
                self.con_estado(|s| {
                    s.dac = EstadoDac::Reconectado;
                    s.error = None;
                });
            }
            return;
        }
        // En pausa con la salida abierta: si el DAC se desenchufa ahora, el
        // hilo de audio no siempre se entera (WASAPI parado no pide datos).
        if self.activo && self.pausado && self.dispositivo_ausente() {
            let (indice, segundos) = self.posicion_actual();
            self.entrar_perdido(indice, segundos, "desconectado durante la pausa".into());
        }
    }

    /// Abre y cierra la salida para ver si el DAC responde.
    fn sondear(&mut self, indice: usize) -> bool {
        let Some(ruta) = self.cola.get(indice) else { return false };
        let Ok(dec) = Decodificador::abrir(ruta) else { return false };
        let origen = dec.origen().clone();
        let dsp = self.frecuencia_salida(&origen) != origen.frecuencia || !self.peq.config().plana();
        let para_salida = self.origen_para_salida(&origen, dsp);
        match salida::abrir(&self.dispositivo, &para_salida, self.opciones) {
            Ok(mut s) => {
                s.detener();
                true
            }
            Err(_) => false,
        }
    }

    fn detener(&mut self) {
        if let Some(mut s) = self.salida.take() {
            let _ = s.vaciar();
            s.detener();
        }
        #[cfg(target_os = "linux")]
        {
            self.reserva = None;
        }
        self.decodificador = None;
        self.cadena = None;
        self.remodulador = None;
        self.replanear_en = None;
        self.fin_de_pista = None;
        self.analizador.cancelar_todo();
        self.medir_en = None;
        self.activo = false;
        self.pausado = false;
        self.limites.clear();
        let anterior = self.texto_anterior();
        self.con_estado(|s| {
            s.reproduccion = Reproduccion::Detenido;
            s.posicion = 0.0;
            s.ruta_senal = None;
            s.verificacion_anterior = anterior;
        });
    }

    /// ¿Se está midiendo (o se va a medir) la pista en curso?
    fn analizador_pendiente(&self) -> bool {
        let Some(ruta) = self.ruta_en_curso() else { return false };
        self.medir_en.is_some() || self.analizador.pendiente(&ruta, self.firma_peq(self.peq.config()))
    }

    fn actualizar(&mut self, forzar: bool) {
        if !forzar && self.ultima_actualizacion.elapsed() < INTERVALO_ESTADO {
            return;
        }
        self.ultima_actualizacion = Instant::now();
        if !self.activo {
            return;
        }
        let (indice, posicion) = self.posicion_actual();
        let limite = self.sonando().cloned();
        self.refrescar_anterior();
        let anterior = self.texto_anterior();
        let pendiente = self.analizador_pendiente();
        let pico_actual = self.pico_actual;
        let de_album = if self.pico_de_album { "del álbum " } else { "" };
        let mut comparacion = self.con_estado_leer(|s| s.comparacion.clone()).flatten();
        if let Some(c) = comparacion.as_mut().filter(|c| c.midiendo) {
            // La medida pedida sigue en marcha (si no, ya llegó o se canceló).
            c.midiendo = self.midiendo_comparacion();
        }
        let ruta_senal = match (&limite, &mut self.salida) {
            (Some(l), Some(s)) => {
                let config = self.peq.config();
                let fs_peq = self.peq.frecuencia();
                let auto = (config.preamp_auto && !config.plana()).then(|| match (pico_actual, pendiente) {
                    (Some(p), _) if p < SILENCIO_DB => "pista en silencio".to_string(),
                    (Some(p), _) => format!("pico real {de_album}con EQ {p:+.1} dBTP → {:+.1} dBTP", (p + self.peq.preamp_db()).min(p)),
                    (None, true) => "provisional, midiendo el pico real".to_string(),
                    (None, false) => "estimado".to_string(),
                });
                let peq = (self.salida_dsp && !config.plana()).then(|| InfoPeq {
                    bandas: config.bandas_activas(),
                    preamp_db: self.peq.preamp_db(),
                    preamp_auto: auto,
                    fir: config.grafica_efectiva().map(|_| longitud_fir(fs_peq)),
                    cookbook: config.filtros == modpeq::Filtros::Cookbook,
                    frecuencia: fs_peq as u32,
                    sobremuestreo: l.sobremuestreo,
                    comparacion: comparacion.as_ref().map(texto_comparacion),
                });
                let fuente = self.fuente.as_ref().filter(|f| f.ruta == l.ruta).map(|f| senal::InfoFuente {
                    remuestreada: f.firma != pico::firma_fuente(),
                    pico_db: f.pico_db,
                    atenuacion_db: self.peq.atenuacion(),
                });
                let bitperfect = s.verificacion(l.tramo);
                let tiempo_real = s.tiempo_real();
                let negociado = s.negociado();
                let verificacion_dac = s.verificar();
                let etapas = senal::Etapas {
                    verificacion_dac: verificacion_dac.as_deref(),
                    peq: peq.as_ref(),
                    fuente_info: fuente.as_ref(),
                    subida: l.subida.as_ref(),
                    bajada: l.bajada.as_ref(),
                    bitperfect: bitperfect.as_ref(),
                    tiempo_real: tiempo_real.as_ref(),
                    dsd: l.dsd.as_ref(),
                };
                Some(senal::ruta_con_etapas(&l.origen, &negociado, etapas))
            }
            _ => None,
        };
        let pausado = self.pausado;
        let frecuencia_peq = self.peq.frecuencia() as u32;
        let preamp_auto = self.necesita_auto().then(|| PreampAuto {
            firma: format!("{:x}", self.firma_peq(self.peq.config())),
            db: self.peq.preamp_db(),
            pico_db: self.pico_actual,
            album: self.pico_de_album,
            analizando: self.analizador_pendiente(),
        });
        let factor = limite.as_ref().map_or(1, |l| l.sobremuestreo);
        let posible = limite.as_ref().map_or(1, |l| self.sobremuestreo_posible(&l.origen));
        self.con_estado(|s| {
            s.frecuencia_peq = Some(frecuencia_peq);
            s.sobremuestreo = factor;
            s.sobremuestreo_posible = posible;
            if preamp_auto.is_some() {
                s.preamp_auto = preamp_auto;
            }
            s.verificacion_anterior = anterior;
            s.reproduccion = if pausado { Reproduccion::Pausado } else { Reproduccion::Reproduciendo };
            s.indice = Some(indice);
            s.posicion = posicion;
            if let Some(l) = &limite {
                s.ruta = Some(l.ruta.to_string_lossy().into_owned());
                s.duracion = l.duracion;
                s.frecuencia = Some(l.origen.frecuencia);
            }
            if ruta_senal.is_some() {
                s.ruta_senal = ruta_senal;
            }
            if let (Some(a), Some(b)) = (s.comparacion.as_mut(), &comparacion) {
                a.midiendo = b.midiendo;
            }
        });
    }
}

/// Cuándo empieza (o sigue) el repaso de fondo con la EQ `firma`.
/// `anterior`: la EQ que había; `lanzada`: la del último repaso (`None`: aún
/// ninguno); `pendiente`: la hora que ya estaba puesta.
fn hora_del_repaso(firma: u64, anterior: Option<u64>, lanzada: Option<u64>, pendiente: Option<Instant>, ahora: Instant) -> Instant {
    match pendiente {
        // La misma EQ (p. ej., con las bandas en otro orden): la espera no
        // empieza de nuevo.
        Some(hora) if anterior == Some(firma) => hora,
        _ if lanzada.is_none_or(|l| l == firma) => ahora + REPOSO_REPASO,
        _ => ahora + REPOSO_REPASO_OTRA_EQ,
    }
}

#[cfg(test)]
mod pruebas_hora_del_repaso {
    use super::*;

    const A: u64 = 1;
    const B: u64 = 2;

    #[test]
    fn al_abrir_espera_poco_aunque_cambie_la_eq() {
        let t = Instant::now();
        assert_eq!(hora_del_repaso(A, None, None, None, t), t + REPOSO_REPASO);
        assert_eq!(hora_del_repaso(B, Some(A), None, Some(t), t), t + REPOSO_REPASO);
    }

    #[test]
    fn otra_eq_espera_mucho_y_volver_a_la_de_antes_poco() {
        let t = Instant::now();
        let hora_b = hora_del_repaso(B, Some(A), Some(A), None, t);
        assert_eq!(hora_b, t + REPOSO_REPASO_OTRA_EQ);
        let luego = t + Duration::from_secs(5);
        assert_eq!(hora_del_repaso(A, Some(B), Some(A), Some(hora_b), luego), luego + REPOSO_REPASO);
    }

    #[test]
    fn la_misma_eq_conserva_la_hora_pendiente() {
        let t = Instant::now();
        let hora = t + REPOSO_REPASO_OTRA_EQ;
        let luego = t + Duration::from_secs(60);
        assert_eq!(hora_del_repaso(B, Some(B), Some(A), Some(hora), luego), hora);
        // Sin nada pendiente (cambió la biblioteca o una opción): poco.
        assert_eq!(hora_del_repaso(A, Some(A), Some(A), None, luego), luego + REPOSO_REPASO);
    }
}

#[cfg(test)]
mod pruebas_atenuador {
    use super::*;

    fn tocar(dispositivo: &str, pista: &std::path::Path, db: f64) {
        let m = Motor::iniciar_con(dispositivo.into(), ConfigPeq::default(), OpcionesSalida::default());
        m.enviar(Comando::Atenuar(db));
        m.enviar(Comando::Reproducir { cola: vec![pista.to_path_buf()], indice: 0 });
        let t = Instant::now();
        loop {
            let e = m.estado();
            assert!(e.error.is_none(), "{:?}", e.error);
            if e.indice.is_some() && e.reproduccion == Reproduccion::Detenido && t.elapsed().as_millis() > 200 {
                break;
            }
            assert!(t.elapsed().as_secs() < 30);
            std::thread::sleep(Duration::from_millis(5));
        }
        let e = m.estado();
        assert_eq!(e.salida_compartida, dispositivo.starts_with("archivo-compartido:"));
        assert_eq!(e.atenuador_db, db);
    }

    fn rms(v: &[f64]) -> f64 {
        (v.iter().map(|x| x * x).sum::<f64>() / v.len() as f64).sqrt()
    }

    #[test]
    fn atenua_solo_en_compartido() {
        let base = std::env::temp_dir().join(format!("atenuador-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let pista = base.join("p.flac");
        let ok = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "sine=frequency=1000:duration=1,volume=0.3", "-ar", "44100", "-ac", "2", "-sample_fmt", "s16"])
            .arg(&pista)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("sin ffmpeg: no se prueba");
            return;
        }
        let mut fuente = Vec::new();
        let mut d = super::super::decodificador::Decodificador::abrir(&pista).unwrap();
        while let Some(Bloque::Entero(b)) = d.siguiente().unwrap() {
            fuente.extend(b.iter().map(|&m| (m >> 16) as i16));
        }

        // Exclusivo: el atenuador no toca nada (bit-perfect).
        let excl = base.join("excl.raw");
        tocar(&format!("archivo:{}", excl.display()), &pista, -12.0);
        let bytes: Vec<u8> = fuente.iter().flat_map(|m| m.to_le_bytes()).collect();
        assert_eq!(std::fs::read(&excl).unwrap(), bytes, "en exclusivo no se atenúa");

        // Compartido: −12 dB (salida de 32 bits; o de 16 con dither).
        let comp = base.join("comp.raw");
        tocar(&format!("archivo-compartido:{}", comp.display()), &pista, -12.0);
        let b = std::fs::read(&comp).unwrap();
        let salida: Vec<f64> = if b.len() == bytes.len() * 2 {
            b.chunks_exact(4).map(|c| i32::from_le_bytes(c.try_into().unwrap()) as f64 / ESCALA_PCM_I32).collect()
        } else {
            assert_eq!(b.len(), bytes.len());
            b.chunks_exact(2).map(|c| i16::from_le_bytes(c.try_into().unwrap()) as f64 / 32768.0).collect()
        };
        let original: Vec<f64> = fuente.iter().map(|&m| m as f64 / 32768.0).collect();
        let db = 20.0 * (rms(&salida) / rms(&original)).log10();
        assert!((db + 12.0).abs() < 0.05, "{db:.3} dB");
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod pruebas_dsd {
    use super::super::dsd::{self, pruebas as p};
    use super::super::peq::{Banda, Tipo};
    use super::*;

    pub(super) const FS: u32 = 2_822_400;

    pub(super) fn seno_dsd(fs: u32, segundos: f64, hz: f64, amplitud: f64) -> Vec<u8> {
        let n = (segundos * fs as f64) as usize;
        let x: Vec<f64> = (0..n).map(|i| amplitud * (2.0 * std::f64::consts::PI * hz * i as f64 / fs as f64).sin()).collect();
        p::modular(&x)
    }

    pub(super) fn carpeta(nombre: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dsd-motor-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn tocar(dispositivo: &str, cola: Vec<PathBuf>, config: ConfigPeq) {
        let m = Motor::iniciar_con(dispositivo.into(), config, OpcionesSalida::default());
        m.enviar(Comando::Reproducir { cola, indice: 0 });
        let t = Instant::now();
        loop {
            let e = m.estado();
            assert!(e.error.is_none(), "{:?}", e.error);
            if e.indice.is_some() && e.reproduccion == Reproduccion::Detenido && t.elapsed().as_millis() > 200 {
                break;
            }
            assert!(t.elapsed().as_secs() < 60);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Palabras DoP (32 bits) de la salida y, por canal, los bytes de DSD
    /// que llevan. Comprueba los marcadores: alternan en cada frame.
    pub(super) fn leer_dop(archivo: &std::path::Path, canales: usize) -> Vec<Vec<u8>> {
        let b = std::fs::read(archivo).unwrap();
        assert_eq!(b.len() % (4 * canales), 0);
        let mut dsd = vec![Vec::new(); canales];
        let mut anterior = None;
        for (k, frame) in b.chunks_exact(4 * canales).enumerate() {
            let mut marcador = None;
            for (c, w) in frame.chunks_exact(4).enumerate() {
                assert_eq!(w[0], 0, "frame {k}: el byte bajo va a cero");
                assert!(w[3] == 0x05 || w[3] == 0xFA, "frame {k}: marcador {:02x}", w[3]);
                assert!(marcador.is_none_or(|m| m == w[3]), "frame {k}: marcadores distintos entre canales");
                marcador = Some(w[3]);
                dsd[c].push(w[2]);
                dsd[c].push(w[1]);
            }
            assert_ne!(anterior, marcador, "frame {k}: el marcador no alterna");
            anterior = marcador;
        }
        dsd
    }

    /// Bytes DSD de un frame DoP por canal.
    pub(super) const BYTES_DSD_POR_FRAME: usize = 2;

    /// ¿Es silencio DSD el frame `k`?
    pub(super) fn frame_en_silencio(dsd: &[Vec<u8>], k: usize) -> bool {
        dsd.iter().all(|c| c[k * BYTES_DSD_POR_FRAME..(k + 1) * BYTES_DSD_POR_FRAME].iter().all(|&b| b == dsd::SILENCIO))
    }

    /// Amplitud de la componente a `hz` (proyección) en PCM intercalado.
    fn amplitud(pcm: &[f64], canales: usize, canal: usize, fs: f64, hz: f64) -> f64 {
        let x: Vec<f64> = pcm.iter().skip(canal).step_by(canales).copied().collect();
        // Un número entero de periodos, lejos de los bordes.
        let periodo = fs / hz;
        let desde = (0.1 * fs) as usize;
        let n = (((x.len() - 2 * desde) as f64 / periodo).floor() * periodo) as usize;
        let (mut s, mut c) = (0.0, 0.0);
        for (i, v) in x[desde..desde + n].iter().enumerate() {
            let a = 2.0 * std::f64::consts::PI * hz * i as f64 / fs;
            s += v * a.sin();
            c += v * a.cos();
        }
        2.0 * (s * s + c * c).sqrt() / n as f64
    }

    #[test]
    fn sin_eq_el_dsd_llega_intacto_y_sin_huecos() {
        let d = carpeta("intacto");
        let pistas: Vec<(PathBuf, Vec<Vec<u8>>)> = [(1000.0, 0.4), (440.0, 0.3)]
            .iter()
            .enumerate()
            .map(|(i, &(hz, amp))| {
                let l = seno_dsd(FS, 0.3, hz, amp);
                let r = seno_dsd(FS, 0.3, hz * 1.5, amp / 2.0);
                let ruta = d.join(format!("{i}.dsf"));
                std::fs::write(&ruta, p::dsf(FS, &[l.clone(), r.clone()], true)).unwrap();
                (ruta, vec![l, r])
            })
            .collect();
        let salida = d.join("salida.raw");
        tocar(&format!("archivo:{}", salida.display()), pistas.iter().map(|p| p.0.clone()).collect(), ConfigPeq::default());
        let canales = pistas[0].1.len();
        let recibido = leer_dop(&salida, canales);
        assert_eq!(recibido.len(), canales);
        for (c, datos) in recibido.iter().enumerate() {
            let esperado = pistas.iter().flat_map(|p| p.1[c].iter());
            assert!(datos.iter().eq(esperado), "canal {c}: el DSD no llega intacto");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn con_eq_se_remodula_a_dsd() {
        let d = carpeta("eq");
        let l = seno_dsd(FS, 0.6, 1000.0, 0.25);
        let ruta = d.join("a.dsf");
        std::fs::write(&ruta, p::dsf(FS, &[l.clone(), l], true)).unwrap();
        // +3 dB a 1 kHz y −3 dB de preamp: el seno sale al mismo nivel.
        let config = ConfigPeq {
            activado: true,
            preamp_db: -3.0,
            preamp_auto: false,
            bandas: vec![Banda { id: 1, tipo: Tipo::Campana, frecuencia: 1000.0, ganancia_db: 3.0, q: 0.7, activa: true }],
            ..ConfigPeq::default()
        };
        let salida = d.join("salida.raw");
        tocar(&format!("archivo:{}", salida.display()), vec![ruta.clone()], config);
        let recibido = leer_dop(&salida, 2);
        // Lo mismo, de vuelta a PCM con el conversor del reproductor.
        let fs_pcm = dsd::frecuencia_pcm(FS);
        let mut c = dsd::Conversor::new(dsd::diseno(FS, fs_pcm), 2);
        let mut pcm = Vec::new();
        c.procesar(&recibido, recibido[0].len(), &mut pcm);
        let mut original = Vec::new();
        let mut c = dsd::Conversor::new(dsd::diseno(FS, fs_pcm), 2);
        let fuente = vec![seno_dsd(FS, 0.6, 1000.0, 0.25); 2];
        c.procesar(&fuente, fuente[0].len(), &mut original);
        let a = amplitud(&original, 2, 0, fs_pcm as f64, 1000.0);
        for canal in 0..2 {
            let b = amplitud(&pcm, 2, canal, fs_pcm as f64, 1000.0);
            let db = 20.0 * (b / a).log10();
            assert!(db.abs() < 0.1, "canal {canal}: {db:+.3} dB");
        }
        // Dura lo mismo que el original (más la cola de los filtros).
        let frames = recibido[0].len() / 2;
        let esperados = (0.6 * FS as f64 / 16.0) as usize;
        assert!(frames >= esperados && frames < esperados + fs_pcm as usize / 10, "{frames} frames, {esperados} esperados");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dac_que_no_admite_dsd128_recibe_dsd64() {
        let d = carpeta("limite");
        let fs = 2 * FS;
        let l = seno_dsd(fs, 0.3, 1000.0, 0.25);
        let ruta = d.join("a.dsf");
        std::fs::write(&ruta, p::dsf(fs, &[l.clone(), l], true)).unwrap();
        let salida = d.join("salida.raw");
        super::super::salida::simulada::limitar_dop(176_400);
        tocar(&format!("simulado-tr:{}", salida.display()), vec![ruta], ConfigPeq::default());
        super::super::salida::simulada::limitar_dop(0);
        // El DAC simulado graba también el silencio DSD que recibe (antes,
        // después y en los huecos): solo cuentan los frames con señal.
        let recibido = leer_dop(&salida, 2);
        let frames = (0..recibido[0].len() / BYTES_DSD_POR_FRAME).filter(|&k| !frame_en_silencio(&recibido, k)).count();
        // DSD64: 176 400 palabras por segundo, no 352 800.
        let esperados = (0.3 * FS as f64 / 16.0) as usize;
        assert!(frames >= esperados && frames < esperados + 20_000, "{frames} frames, {esperados} esperados");
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod pruebas_dsd_sin_cambios_de_modo {
    use super::pruebas_dsd::{carpeta, frame_en_silencio, leer_dop, seno_dsd, BYTES_DSD_POR_FRAME, FS};
    use super::super::dsd::pruebas as p;
    use super::*;

    /// Lo que se deja sonar entre un toque y el siguiente.
    const ENTRE_TOQUES: Duration = Duration::from_millis(120);

    /// Pausar, seguir y buscar con un DSD por DoP: el DAC (simulado) recibe
    /// siempre frames con su marcador alterno, nunca ceros ni un corte del
    /// flujo, que en un DAC real son un cambio de modo y un golpe de relé.
    #[test]
    fn pausa_y_busqueda_no_sacan_al_dac_de_dsd() {
        let d = carpeta("toques");
        let segundos = 1.5;
        let l = seno_dsd(FS, segundos, 1000.0, 0.25);
        let ruta = d.join("a.dsf");
        std::fs::write(&ruta, p::dsf(FS, &[l.clone(), l], true)).unwrap();
        let cable = d.join("cable.raw");
        let m = Motor::iniciar_con(format!("simulado-tr:{}", cable.display()), ConfigPeq::default(), OpcionesSalida::default());
        m.enviar(Comando::Reproducir { cola: vec![ruta], indice: 0 });
        for toque in [Comando::Pausar, Comando::Continuar, Comando::Buscar(0.2), Comando::Pausar, Comando::Buscar(0.9), Comando::Continuar] {
            std::thread::sleep(ENTRE_TOQUES);
            m.enviar(toque);
        }
        let t = Instant::now();
        while m.estado().reproduccion != Reproduccion::Detenido {
            assert!(m.estado().error.is_none(), "{:?}", m.estado().error);
            assert!(t.elapsed().as_secs_f64() < segundos * 4.0, "no terminó");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(m);
        // `leer_dop` comprueba que cada frame trae su marcador y que alternan.
        let recibido = leer_dop(&cable, 2);
        let frames = recibido[0].len() / BYTES_DSD_POR_FRAME;
        let silencio = (0..frames).filter(|&k| frame_en_silencio(&recibido, k)).count();
        // En pausa sonó silencio DSD marcado (no un flujo parado).
        let en_pausa = (ENTRE_TOQUES.as_secs_f64() * (FS / 16) as f64) as usize;
        assert!(silencio >= en_pausa, "{silencio} frames de silencio, al menos {en_pausa} esperados");
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod pruebas_saltos_rapidos {
    use super::*;

    /// Seno de las pistas de prueba: casi a toda la escala, para que un corte
    /// en seco se vea como un salto enorme.
    const HZ: f64 = 440.0;
    const AMPLITUD: f64 = 0.9;
    const SEGUNDOS_PISTA: f64 = 3.0;
    /// Pistas alternas a 44,1 y 48 kHz: cada salto cambia de frecuencia y
    /// cierra y reabre el DAC.
    const FRECUENCIAS: [u32; 5] = [44_100, 48_000, 44_100, 48_000, 44_100];
    const BYTES_MUESTRA_S16: usize = 2;
    const CANALES: usize = 2;
    const ESCALA_S16: f64 = 32_768.0;
    /// Lo que añade un fundido de 5 ms a la pendiente del seno.
    const MARGEN_FUNDIDO: f64 = 1.25;
    const PLAZO: Duration = Duration::from_secs(30);
    const INTERVALO: Duration = Duration::from_millis(2);

    fn pista(ruta: &std::path::Path, frecuencia: u32) -> bool {
        // Un seno por canal (con `-ac 2` ffmpeg bajaría 3 dB al duplicarlo).
        let canal = format!("{AMPLITUD}*sin(2*PI*{HZ}*t)");
        let seno = format!("aevalsrc={canal}|{canal}:s={frecuencia}:d={SEGUNDOS_PISTA}");
        std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &seno, "-sample_fmt", "s16"])
            .arg(ruta)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    /// Saltar muy rápido entre pistas de distinta frecuencia, buscar, pausar
    /// y detener: el cable del DAC (simulado, grabado entero, silencios
    /// incluidos) nunca salta más de lo que salta la propia señal. Antes,
    /// cada corte era un escalón de hasta toda la escala: un chasquido fuerte
    /// en los auriculares.
    #[test]
    fn saltar_rapido_no_deja_escalones_en_el_cable() {
        let base = std::env::temp_dir().join(format!("saltos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mut cola = Vec::new();
        for (i, &f) in FRECUENCIAS.iter().enumerate() {
            let ruta = base.join(format!("p{i}.flac"));
            if !pista(&ruta, f) {
                eprintln!("sin ffmpeg: no se prueba");
                return;
            }
            cola.push(ruta);
        }
        let cable = base.join("cable.raw");
        let m = Motor::iniciar_con(
            format!("{}{}", salida::simulada::PREFIJO_CABLE, cable.display()),
            ConfigPeq::default(),
            OpcionesSalida::default(),
        );
        let esperar = |f: &dyn Fn(&Estado) -> bool| {
            let t = Instant::now();
            loop {
                let e = m.estado();
                assert!(e.error.is_none(), "{:?}", e.error);
                if f(&e) {
                    return;
                }
                assert!(t.elapsed() < PLAZO, "{e:?}");
                std::thread::sleep(INTERVALO);
            }
        };
        let ms = Duration::from_millis;
        m.enviar(Comando::Reproducir { cola, indice: 0 });
        esperar(&|e| e.reproduccion == Reproduccion::Reproduciendo && e.posicion > 0.3);
        // Ráfaga de «Siguiente» y «Anterior», una búsqueda, una pausa a
        // media onda y un «Detener» sonando.
        let toques = [
            (Comando::Siguiente, ms(60)),
            (Comando::Siguiente, ms(25)),
            (Comando::Siguiente, ms(90)),
            (Comando::Anterior, ms(40)),
            (Comando::Buscar(1.234), ms(70)),
            (Comando::Pausar, ms(80)),
            (Comando::Continuar, ms(110)),
            (Comando::Siguiente, ms(15)),
            (Comando::Siguiente, ms(150)),
        ];
        for (toque, espera) in toques {
            m.enviar(toque);
            std::thread::sleep(espera);
        }
        m.enviar(Comando::Detener);
        esperar(&|e| e.reproduccion == Reproduccion::Detenido);
        drop(m);
        let bytes = std::fs::read(&cable).unwrap();
        let muestras: Vec<f64> =
            bytes.chunks_exact(BYTES_MUESTRA_S16).map(|b| i16::from_le_bytes([b[0], b[1]]) as f64 / ESCALA_S16).collect();
        let frames: Vec<&[f64]> = muestras.chunks_exact(CANALES).collect();
        let (mut mayor, mut donde) = (0.0f64, 0);
        for (k, w) in frames.windows(2).enumerate() {
            let salto = (0..CANALES).map(|c| (w[1][c] - w[0][c]).abs()).fold(0.0, f64::max);
            if salto > mayor {
                (mayor, donde) = (salto, k);
            }
        }
        let fs_min = *FRECUENCIAS.iter().min().unwrap() as f64;
        let natural = AMPLITUD * std::f64::consts::TAU * HZ / fs_min;
        let pico = muestras.iter().fold(0.0f64, |m, x| m.max(x.abs()));
        assert!(pico > AMPLITUD * 0.95, "el cable debía llevar la señal ({pico:.3})");
        assert!(
            mayor <= natural * MARGEN_FUNDIDO,
            "salto de {mayor:.4} en el frame {donde} de {} (la señal salta {natural:.4})",
            frames.len()
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod pruebas_retomar {
    use super::*;

    #[test]
    fn cambios_de_cola_publican_versiones_completas() {
        let motor = Motor::iniciar("archivo:sin-abrir".into());
        motor.intentar_enviar(Comando::Retomar {
            cola: vec!["a".into(), "b".into(), "c".into()], indice: 1, segundos: 0.5,
        }).unwrap();
        let esperar = |n: usize| {
            let inicio = Instant::now();
            loop {
                let e = motor.estado();
                if e.cola == n && e.reproduccion == Reproduccion::Pausado { return e; }
                assert!(inicio.elapsed() < Duration::from_secs(10));
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let inicial = esperar(3);
        for i in 0..10_000 {
            motor.intentar_enviar(Comando::CambiarSiguientes(vec![format!("p{i}").into()])).unwrap();
        }
        motor.enviar(Comando::CambiarSiguientes(vec!["x".into(), "y".into()]));
        let e = esperar(4);
        assert_eq!(e.indice, Some(1));
        assert_eq!(e.rutas_cola.as_deref().unwrap().as_slice(), &["a", "b", "x", "y"].map(PathBuf::from));
        assert_eq!(inicial.rutas_cola.unwrap()[2], PathBuf::from("c"));
        assert!(serde_json::to_value(&e).unwrap().get("rutas_cola").is_none());
        assert!(motor.cerrar(Duration::from_secs(3)));
        assert!(motor.intentar_enviar(Comando::Pausar).is_err());
    }

    /// La cola de la sesión anterior vuelve en pausa sin abrir la salida;
    /// los mandos mueven el punto y ▶ sigue desde ahí.
    #[test]
    fn retoma_en_pausa_sin_abrir_la_salida() {
        let base = std::env::temp_dir().join(format!("retomar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let pistas: Vec<PathBuf> = (0..2).map(|i| base.join(format!("p{i}.flac"))).collect();
        for p in &pistas {
            let ok = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i", "sine=frequency=500:duration=2", "-ar", "44100", "-ac", "2", "-sample_fmt", "s16"])
                .arg(p)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                eprintln!("sin ffmpeg: no se prueba");
                return;
            }
        }
        let salida = base.join("s.raw");
        let m = Motor::iniciar_con(format!("archivo:{}", salida.display()), ConfigPeq::default(), OpcionesSalida::default());
        const PLAZO: Duration = Duration::from_secs(30);
        const INTERVALO: Duration = Duration::from_millis(5);
        let esperar = |f: &dyn Fn(&Estado) -> bool| {
            let t = Instant::now();
            while !f(&m.estado()) {
                assert!(t.elapsed() < PLAZO, "{:?}", m.estado());
                std::thread::sleep(INTERVALO);
            }
        };
        m.enviar(Comando::Retomar { cola: pistas.clone(), indice: 1, segundos: 0.5 });
        esperar(&|e| e.reproduccion == Reproduccion::Pausado);
        let e = m.estado();
        assert_eq!((e.indice, e.posicion, e.cola, e.dac), (Some(1), 0.5, 2, EstadoDac::Conectado));
        assert_eq!(e.ruta.as_deref(), Some(pistas[1].to_string_lossy().as_ref()));
        assert!(e.duracion.is_some_and(|d| (d - 2.0).abs() < 0.01), "{:?}", e.duracion);
        std::thread::sleep(Duration::from_millis(600));
        assert!(!salida.exists(), "no debe abrir la salida");
        // Anterior (a menos de 3 s): la pista de antes, desde el principio.
        m.enviar(Comando::Anterior);
        esperar(&|e| e.indice == Some(0));
        m.enviar(Comando::Buscar(1.0));
        esperar(&|e| e.posicion == 1.0);
        assert_eq!(m.estado().reproduccion, Reproduccion::Pausado);
        // ▶: suena desde la pista 0 en el segundo 1 hasta el final de la cola.
        m.enviar(Comando::Continuar);
        // La salida a archivo puede terminar entre dos consultas de estado.
        // Exigimos el final verificado y la cantidad de audio, sin depender de ver el estado transitorio.
        esperar(&|e| e.reproduccion == Reproduccion::Detenido && e.verificacion_anterior.is_some());
        assert!(m.estado().error.is_none());
        const BYTES_FRAME_ESTEREO_I16: usize = 2 * std::mem::size_of::<i16>();
        const FRAMES_ESPERADOS: i64 = 3 * 44_100;
        const TOLERANCIA_BUSQUEDA: i64 = 2_000;
        let frames = std::fs::metadata(&salida).unwrap().len() as i64 / BYTES_FRAME_ESTEREO_I16 as i64;
        assert!((frames - FRAMES_ESPERADOS).abs() < TOLERANCIA_BUSQUEDA, "{frames} frames");
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod pruebas_olvidar {
    use super::*;

    const PLAZO: Duration = Duration::from_secs(30);

    fn esperar(m: &Motor, que: &str, f: impl Fn(&Estado) -> bool) -> Estado {
        let t = Instant::now();
        loop {
            let e = m.estado();
            if f(&e) {
                return e;
            }
            assert!(t.elapsed() < PLAZO, "{que}: {e:?}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn rutas(nombres: &[&str]) -> Vec<PathBuf> {
        nombres.iter().map(PathBuf::from).collect()
    }

    /// En pausa sin salida (la sesión retomada).
    #[test]
    fn en_pausa_sigue_la_primera_que_queda() {
        let m = Motor::iniciar("archivo:sin-abrir".into());
        m.enviar(Comando::Retomar { cola: rutas(&["a", "b", "c", "d"]), indice: 2, segundos: 5.0 });
        esperar(&m, "retomar", |e| e.cola == 4 && e.indice == Some(2));
        // Una de antes: la pista y el punto son los mismos.
        m.enviar(Comando::Olvidar(rutas(&["a", "no-esta"]).into_iter().collect()));
        let e = esperar(&m, "quitar una de antes", |e| e.cola == 3 && e.indice == Some(1));
        assert_eq!((e.ruta.as_deref(), e.posicion), (Some("c"), 5.0));
        // La propia: la de detrás, desde el principio.
        m.enviar(Comando::Olvidar(rutas(&["c"]).into_iter().collect()));
        let e = esperar(&m, "quitar la propia", |e| e.cola == 2 && e.ruta.as_deref() == Some("d"));
        assert_eq!((e.indice, e.posicion, e.reproduccion), (Some(1), 0.0, Reproduccion::Pausado));
        // Sin ninguna detrás, se detiene.
        m.enviar(Comando::Olvidar(rutas(&["d"]).into_iter().collect()));
        let e = esperar(&m, "quitar la última", |e| e.reproduccion == Reproduccion::Detenido);
        assert_eq!(e.rutas_cola.unwrap().as_slice(), rutas(&["b"]));
    }

    /// Sonando en tiempo real por el DAC simulado.
    #[test]
    fn sonando_salta_a_la_siguiente_y_suelta_el_archivo() {
        let base = std::env::temp_dir().join(format!("olvidar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let pistas: Vec<PathBuf> = (0..4).map(|i| base.join(format!("p{i}.wav"))).collect();
        for p in &pistas {
            crate::biblioteca::vigia::pruebas::wav_de(p, 44_100 * 20);
        }
        let ruta = |i: usize| pistas[i].to_string_lossy().into_owned();
        let olvidar = |i: usize| Comando::Olvidar([pistas[i].clone()].into_iter().collect());
        let m = Motor::iniciar("simulado-tr:".into());
        m.enviar(Comando::Reproducir { cola: pistas.clone(), indice: 1 });
        esperar(&m, "empezar", |e| e.reproduccion == Reproduccion::Reproduciendo && e.posicion > 0.3);
        // Una de antes y una de detrás: no se corta.
        m.enviar(olvidar(0));
        m.enviar(olvidar(2));
        let e = esperar(&m, "quitar las de alrededor", |e| e.cola == 2 && e.indice == Some(0));
        assert_eq!(e.ruta, Some(ruta(1)));
        assert!(e.posicion > 0.3, "{}", e.posicion);
        // La que suena, en pausa: la siguiente espera en pausa.
        m.enviar(Comando::Pausar);
        esperar(&m, "pausa", |e| e.reproduccion == Reproduccion::Pausado);
        m.enviar(olvidar(1));
        let e = esperar(&m, "quitar la que suena", |e| e.ruta == Some(ruta(3)) && e.reproduccion == Reproduccion::Pausado);
        assert_eq!((e.indice, e.cola), (Some(0), 1));
        #[cfg(target_os = "linux")]
        {
            let abiertos: Vec<PathBuf> = std::fs::read_dir("/proc/self/fd").unwrap().flatten().filter_map(|f| std::fs::read_link(f.path()).ok()).collect();
            assert!(!abiertos.contains(&pistas[1]), "sigue abierto");
        }
        m.enviar(Comando::Continuar);
        esperar(&m, "seguir", |e| e.reproduccion == Reproduccion::Reproduciendo && e.posicion > 0.1);
        m.enviar(olvidar(3));
        let e = esperar(&m, "quitar la última", |e| e.reproduccion == Reproduccion::Detenido);
        assert_eq!(e.cola, 0);
        assert!(e.error.is_none(), "{:?}", e.error);
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod estres;
