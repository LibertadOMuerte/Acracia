//! Hilo del motor: cola, transporte, gapless y reserva de la tarjeta durante
//! la sesión. Se comunica por un canal de `Comando` y un `Estado`
//! compartido; el motor nunca llama a la interfaz.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::cadena::{Ajustes, Cadena, Plan};
use super::decodificador::Decodificador;
use super::formato::{Bloque, OpcionesSalida, Origen, TipoFuente};
use super::grafica::longitud as longitud_fir;
use super::peq::{self as modpeq, Config as ConfigPeq, Igualacion, Lado, Peq};
use super::pico::{self, Analizador, Prioridad, Sonoridad};
use super::replaygain;
use super::remuestreo::InfoRemuestreo;
use super::salida::{self, ErrorApertura, Salida};
use super::senal::{self, InfoPeq, RutaSenal};
use super::verificacion;
use super::volumen::{self, Cambio};

#[derive(Debug)]
pub enum Comando {
    Reproducir { cola: Vec<PathBuf>, indice: usize },
    Pausar,
    Continuar,
    Detener,
    Siguiente,
    Anterior,
    Buscar(f64),
    ElegirDispositivo(String),
    Peq(ConfigPeq),
    /// Resolución real del DAC y conformado de ruido.
    Salida(OpcionesSalida),
    /// Archivo donde se guardan los picos reales medidos (preamp automático).
    CachePicos(PathBuf),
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
    /// cortarla (renderer UPnP: `SetNextAVTransportURI`, lista de
    /// OpenHome). Si la cola está parada, no hace nada.
    CambiarSiguientes(Vec<PathBuf>),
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
/// Mientras suena se lee el volumen por hardware del DAC cada tanto, para
/// saber a qué nivel devolverlo si se desconecta y vuelve más alto (también
/// lo cambia el usuario desde Windows o el propio DAC).
const LECTURA_VOLUMEN: Duration = Duration::from_secs(2);
/// Tras un cambio del PEQ, se vuelve a medir cuando lleva este tiempo quieto.
const REPOSO_PEQ: Duration = Duration::from_millis(400);
/// Tras un cambio del PEQ que pide otra cadena (sobremuestreo), se rehace
/// cuando lleva este tiempo quieto (no a cada paso de un arrastre).
const REPOSO_CADENA: Duration = Duration::from_millis(600);
/// Pistas de la cola que se miden por adelantado, detrás de la que suena:
/// la siguiente para el paso gapless y unas cuantas más para que «Siguiente»
/// tampoco espere.
const POR_ADELANTADO: usize = 3;

/// Preamp automático de lo que suena.
#[derive(Debug, Clone, Serialize, Default)]
pub struct PreampAuto {
    /// Firma de la configuración a la que corresponde (`pico::firma`, en
    /// hexadecimal: un u64 no cabe en un número de JavaScript).
    pub firma: String,
    pub db: f64,
    /// Pico real de la pista con la EQ, sin preamp, si ya se midió.
    pub pico_db: Option<f64>,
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
    /// Preamp automático de la pista que suena (o de la última).
    pub preamp_auto: Option<PreampAuto>,
    /// Comparación A/B en curso.
    pub comparacion: Option<InfoComparacion>,
    /// La salida elegida no es exclusiva: el atenuador se aplica.
    pub salida_compartida: bool,
    /// Atenuador pedido (dB, ≤ 0), se aplique o no.
    pub atenuador_db: f64,
    pub replaygain: InfoReplayGain,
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
    tx: Sender<Comando>,
    estado: Arc<Mutex<Estado>>,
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
        Motor { tx, estado, hilo: Mutex::new(Some(hilo)) }
    }

    pub fn enviar(&self, c: Comando) {
        let _ = self.tx.send(c);
    }

    pub fn estado(&self) -> Estado {
        self.estado.lock().map(|e| e.clone()).unwrap_or_default()
    }

    /// Otro acceso al mismo motor, para hilos que no tienen el `Motor`
    /// (el renderer UPnP).
    pub fn manejador(&self) -> Manejador {
        Manejador { tx: self.tx.clone(), estado: self.estado.clone() }
    }
}

/// Envía comandos y lee el estado de un motor desde otro hilo.
#[derive(Clone)]
pub struct Manejador {
    tx: Sender<Comando>,
    estado: Arc<Mutex<Estado>>,
}

impl Manejador {
    pub fn enviar(&self, c: Comando) {
        let _ = self.tx.send(c);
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
        let _ = self.tx.send(Comando::Salir);
        let Some(h) = self.hilo.lock().ok().and_then(|mut g| g.take()) else { return true };
        let inicio = std::time::Instant::now();
        while !h.is_finished() {
            if inicio.elapsed() > espera {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = h.join();
        true
    }
}

impl Drop for Motor {
    fn drop(&mut self) {
        self.cerrar(Duration::from_secs(5));
    }
}

struct Interno {
    rx: Receiver<Comando>,
    estado: Arc<Mutex<Estado>>,
    dispositivo: String,
    cola: Vec<PathBuf>,
    /// Pista que se está decodificando (puede ir por delante de la que suena).
    indice: usize,
    decodificador: Option<Decodificador>,
    salida: Option<Box<dyn Salida>>,
    activo: bool,
    pausado: bool,
    total_escrito: i64,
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
    /// Pico real medido de esa pista con la configuración actual.
    pico_actual: Option<f64>,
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

/// Cada cuánto se mira si el DAC sigue ahí (en pausa) o si volvió.
const VIGILANCIA: Duration = Duration::from_secs(1);
/// Cada cuánto se intenta abrir un DAC del que no se sabe si está.
const SONDEO: Duration = Duration::from_secs(3);

/// Cómo ve la salida una pista que pasa por el PEQ: coma flotante de 64
/// bits, para que se abra a la máxima resolución del DAC y con dither.
fn origen_dsp(origen: &Origen) -> Origen {
    Origen { tipo: TipoFuente::Flotante { con_perdida: origen.con_perdida() }, ..origen.clone() }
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
            cola: Vec::new(),
            indice: 0,
            decodificador: None,
            salida: None,
            activo: false,
            pausado: false,
            total_escrito: 0,
            limites: VecDeque::new(),
            ultima_actualizacion: Instant::now(),
            fallos_seguidos: 0,
            peq: Peq::new(peq),
            salida_dsp: false,
            tampon: Vec::new(),
            cadena: None,
            replanear_en: None,
            fin_de_pista: None,
            opciones: opciones.saneadas(),
            tramo: 0,
            pista_integra: false,
            anterior: None,
            analizador: Analizador::new(),
            auto_de: None,
            pico_actual: None,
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
        }
    }

    fn bucle(mut self) {
        // Decodificación y DSP por encima de las tareas de fondo.
        super::tiempo_real::plataforma::prioridad_motor();
        // Sin denormales: tras un silencio largo los filtros costarían
        // decenas de veces más y la salida se quedaría sin búfer.
        modpeq::sin_denormales();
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
            let comando = if self.activo && !self.pausado {
                match self.rx.try_recv() {
                    Ok(c) => Some(c),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => break,
                }
            } else {
                match self.rx.recv_timeout(Duration::from_millis(250)) {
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
                self.atender(c);
                continue;
            }
            if self.activo && !self.pausado {
                self.paso();
            }
        }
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
                self.cola = cola;
                self.anterior = None;
                self.con_estado(|s| {
                    s.cola = self.cola.len();
                    s.error = None;
                    s.verificacion_anterior = None;
                });
                self.empezar_en(indice, 0.0);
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
                    if p.segundos <= 3.0 && p.indice > 0 {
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
                let destino = if pos > 3.0 || actual == 0 { actual } else { actual - 1 };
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
            Comando::ElegirDispositivo(id) => {
                // Si el DAC se había ido, se sigue (en pausa) en la salida nueva.
                let perdido = self.perdido.take().map(|p| (p.indice, p.segundos));
                self.con_estado(|s| s.dac = EstadoDac::Conectado);
                let reanudar = perdido.or_else(|| self.activo.then(|| self.posicion_actual()));
                let pausado = self.pausado || perdido.is_some();
                self.detener();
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
                if self.activo && !self.peq.config().plana() && !self.salida_dsp && !self.preparar_salida_dsp(true) {
                    // La salida abierta no sirve para la señal procesada (p. ej.
                    // 16 bits sin dither): se reabre a la máxima resolución.
                    let (indice, pos) = self.posicion_actual();
                    let pausado = self.pausado;
                    if let Some(mut s) = self.salida.take() {
                        let _ = s.vaciar();
                        s.detener();
                    }
                    self.limites.clear();
                    self.empezar_en(indice, pos);
                    if pausado {
                        self.atender(Comando::Pausar);
                    }
                }
                self.igualar(self.activo);
                self.actualizar(true);
            }
            Comando::Atenuar(db) => {
                self.fijar_atenuador(db, self.activo);
                let dsp = self.ganancia != 1.0 || self.ganancia_destino != 1.0;
                if self.activo && dsp && !self.salida_dsp && !self.preparar_salida_dsp(true) {
                    // La salida abierta no admite la señal procesada: se
                    // reabre donde iba (como al encender el PEQ).
                    let (indice, pos) = self.posicion_actual();
                    let pausado = self.pausado;
                    if let Some(mut s) = self.salida.take() {
                        let _ = s.vaciar();
                        s.detener();
                    }
                    self.limites.clear();
                    self.empezar_en(indice, pos);
                    if pausado {
                        self.atender(Comando::Pausar);
                    }
                }
            }
            Comando::Comparar(lado) => {
                self.comparacion = lado;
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
            Comando::CachePicos(archivo) => self.analizador.abrir_almacen(archivo),
            Comando::CambiarSiguientes(rutas) if self.activo => {
                let corte = (self.indice + 1).min(self.cola.len());
                self.cola.truncate(corte);
                self.cola.extend(rutas);
                let n = self.cola.len();
                self.con_estado(|s| s.cola = n);
                self.medir_siguiente();
            }
            Comando::Preanalizar(rutas) => {
                self.analizador.olvidar_elegidas();
                for r in &rutas {
                    self.pedir_adelantado(r, Prioridad::Elegida);
                }
            }
            Comando::Salida(opciones) => {
                let opciones = opciones.saneadas();
                let cambia_frecuencia = opciones.frecuencia_fija != self.opciones.frecuencia_fija;
                let cambia_fase = opciones.fase_remuestreo != self.opciones.fase_remuestreo;
                let cambia_sobremuestreo = opciones.sobremuestreo != self.opciones.sobremuestreo;
                self.opciones = opciones;
                let remuestrea = self.cadena.as_ref().is_some_and(|c| c.remuestrea());
                let cambia_cadena = cambia_sobremuestreo && self.decodificador.as_ref().is_some_and(|d| Some(self.plan_para(d.origen())) != self.plan());
                if ((cambia_fase && remuestrea) || cambia_cadena) && !cambia_frecuencia && self.activo {
                    // Otro filtro de remuestreo: la salida sirve tal cual; se
                    // sigue en el mismo punto con el filtro nuevo (como una
                    // búsqueda).
                    if let Some(s) = &mut self.salida {
                        s.opciones(self.opciones);
                    }
                    let (indice, pos) = self.posicion_actual();
                    let pausado = self.pausado;
                    self.vaciar_salida();
                    self.empezar_en(indice, pos);
                    if pausado {
                        self.atender(Comando::Pausar);
                    }
                    return;
                }
                if cambia_frecuencia && self.activo {
                    // Cambia la frecuencia a la que se abre el dispositivo:
                    // se reabre y se sigue en el mismo punto.
                    let (indice, pos) = self.posicion_actual();
                    let pausado = self.pausado;
                    self.detener();
                    self.con_estado(|s| s.error = None);
                    self.empezar_en(indice, pos);
                    if pausado {
                        self.atender(Comando::Pausar);
                    }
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
    fn nuevo_tramo(&mut self, desde_inicio: bool, md5: Option<[u8; 16]>) {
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

    /// Prepara la salida abierta para la señal procesada (`dsp`) o para los
    /// enteros de la fuente. Devuelve `false` si haría falta reabrirla.
    fn preparar_salida_dsp(&mut self, dsp: bool) -> bool {
        let Some(origen) = self.limites.back().map(|l| l.origen.clone()) else { return true };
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
    fn frecuencia_salida(&self, origen: &Origen) -> u32 {
        self.opciones.frecuencia_fija.unwrap_or(origen.frecuencia)
    }

    /// Cadena de esta pista con el PEQ de ahora (`cadena.rs`).
    fn plan_para(&self, origen: &Origen) -> Plan {
        self.ajustes().planificar(origen.frecuencia, self.peq.config())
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
        if nuevo != actual && (nuevo.peq > actual.peq || quitar) {
            self.replanear_en = Some(Instant::now() + REPOSO_CADENA);
        } else {
            self.replanear_en = None;
        }
    }

    /// Rehace la cadena de la pista en curso y sigue en el mismo punto (como
    /// una búsqueda), si de verdad cambia.
    fn rehacer_cadena(&mut self) {
        let Some(origen) = self.decodificador.as_ref().map(|d| d.origen().clone()) else { return };
        if !self.activo || Some(self.plan_para(&origen)) == self.plan() {
            return;
        }
        let (indice, pos) = self.posicion_actual();
        let pausado = self.pausado;
        self.vaciar_salida();
        self.empezar_en(indice, pos);
        if pausado {
            self.atender(Comando::Pausar);
        }
    }

    /// Cómo ve la salida esta pista: tal cual, o como señal procesada en
    /// coma flotante (PEQ o remuestreo) a la frecuencia de salida.
    fn origen_para_salida(&self, origen: &Origen, dsp: bool) -> Origen {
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
    fn cerrar_remuestreo(&mut self) {
        let Some(mut cadena) = self.cadena.take() else { return };
        if !cadena.remuestrea() {
            return;
        }
        let canales = self.limites.back().map(|l| l.origen.canales).unwrap_or(2);
        // Lo que retenía la subida pasa aún por el PEQ y la bajada.
        let mut cola = Vec::new();
        let peq = &mut self.peq;
        cadena.terminar(&mut cola, |v| {
            if !peq.plano() {
                peq.procesar(v);
            }
        });
        self.atenuar(&mut cola, canales);
        if cola.is_empty() {
            return;
        }
        let bloque = Bloque::Flotante(cola);
        let frames = bloque.frames(canales) as i64;
        if let Some(s) = &mut self.salida {
            if s.escribir(&bloque).is_ok() {
                self.total_escrito += frames;
            }
        }
    }

    /// Cierra lo que quedó pendiente de la pista anterior. `continua`: la
    /// pista siguiente sigue por el mismo remuestreador (gapless).
    fn cerrar_pista_anterior(&mut self, continua: bool) {
        if !continua {
            self.cerrar_remuestreo();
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
        let continua = remuestrear && self.cadena.as_ref().is_some_and(|c| c.sirve(plan, origen.canales, fase));
        self.cerrar_pista_anterior(continua);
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
        let dsp = remuestrear || !self.peq.config().plana() || !self.peq.plano();
        let para_salida = self.origen_para_salida(&origen, dsp);
        if let Err(e) = self.asegurar_salida(&para_salida) {
            return if e.del_dispositivo {
                self.poner_error(e.mensaje);
                self.fallo_dispositivo = true;
                Apertura::SinDispositivo
            } else {
                self.poner_error(format!("{}: {}", nombre_de(&ruta), e.mensaje));
                Apertura::PistaNoValida
            };
        }
        let (subida, bajada) = self.cadena.as_ref().map(|c| c.info()).unwrap_or((None, None));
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
    /// Lo normal es que ya esté medida por adelantado.
    fn preparar_preamp(&mut self, ruta: &std::path::Path, gapless: bool) {
        self.medir_en = None;
        if !self.necesita_auto() {
            self.auto_de = None;
            self.pico_actual = None;
            if self.necesita_medida() {
                // Comparación con preamp manual: se mide sin esperar.
                let config = self.peq.config().clone();
                self.analizador.pedir_en(ruta, &config, self.cadena(), true);
            }
            return;
        }
        let config = self.peq.config().clone();
        let firma = self.firma_peq(&config);
        let pico = self.analizador.consultar(ruta, firma);
        // Si falta algo (la pista no se ha medido, o se midió antes de que
        // existiera la sonoridad) se pide; si está todo, no hace nada.
        self.analizador.pedir_en(ruta, &config, self.cadena(), true);
        let db = pico.map_or_else(|| self.preamp_provisional(&config, firma), pico::preamp_de_pico);
        self.peq.fijar_preamp_auto(Some(db), gapless);
        self.auto_de = Some(ruta.to_path_buf());
        self.pico_actual = pico;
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
    }

    /// Pide medir una pista antes de que suene, con lo que necesitará al
    /// empezar con la configuración de ahora: con el PEQ en «Auto» (o
    /// comparando), su pico real y sonoridad después del PEQ; sin PEQ, el
    /// pico de la fuente si es de coma flotante (MP3, AAC, Vorbis) o se va a
    /// remuestrear. Una pista entera sin PEQ no necesita nada.
    fn pedir_adelantado(&mut self, ruta: &std::path::Path, prioridad: Prioridad) {
        if self.necesita_medida() {
            let config = self.peq.config().clone();
            self.analizador.pedir_cadena(ruta, &config, self.cadena(), prioridad);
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
        if !self.necesita_medida() {
            self.pico_actual = None;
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
            if self.analizador.sonoridad(&ruta, firma).is_none_or(|s| s == Sonoridad::SinMedir) {
                self.medir_en = Some(Instant::now() + REPOSO_PEQ);
            }
            return;
        }
        if let Some(p) = self.analizador.consultar(&ruta, firma) {
            self.analizador.pedir_en(&ruta, &config, self.cadena(), true);
            self.peq.fijar_preamp_auto(Some(pico::preamp_de_pico(p)), self.activo);
            self.auto_de = Some(ruta);
            self.pico_actual = Some(p);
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
        self.medir_en = Some(Instant::now() + REPOSO_PEQ);
    }

    /// Medidas que terminaron y mediciones pendientes de lanzar.
    fn revisar_preamp(&mut self) {
        let medidos = self.analizador.recibir();
        self.pedir_b();
        if self.medir_en.is_some_and(|t| Instant::now() >= t) {
            self.medir_en = None;
            if let (true, Some(ruta)) = (self.necesita_medida(), self.ruta_en_curso()) {
                let config = self.peq.config().clone();
                self.analizador.pedir_en(&ruta, &config, self.cadena(), true);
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
                self.peq.fijar_preamp_auto(Some(pico::preamp_de_pico(m.pico_db)), self.activo);
                self.auto_de = Some(ruta.clone());
                self.pico_actual = Some(m.pico_db);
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
                if self.estimado_curva.len() >= 8 {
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
        if intentos >= 3 {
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
                (0.0, pico_fuente.map_or(0.0, |p| if p < -150.0 { 0.0 } else { pico::OBJETIVO_FUENTE_DBTP - p }))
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
        match leido {
            Ok(Some(bloque)) => {
                // Con el PEQ plano y sin remuestreo no se ejecuta ningún DSP:
                // los enteros de la fuente llegan intactos a la salida
                // (bit-perfect).
                let ecualizar = !self.peq.plano();
                let remuestrear = self.cadena.as_ref().is_some_and(|c| c.remuestrea());
                let atenuar = self.ganancia != 1.0 || self.ganancia_destino != 1.0;
                let procesar = ecualizar || remuestrear || atenuar;
                if procesar != self.salida_dsp {
                    self.preparar_salida_dsp(procesar);
                }
                let bloque = if procesar { self.procesar(bloque, ecualizar, canales) } else { bloque };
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
                v.extend(e.iter().map(|&m| m as f64 / 2147483648.0));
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
        Bloque::Flotante(v)
    }

    /// Fija el atenuador: se aplica solo si la salida no es exclusiva. Con
    /// `suave`, el cambio va en rampa (está sonando); si no, es inmediato.
    fn fijar_atenuador(&mut self, db: f64, suave: bool) {
        let db = if db.is_finite() { db.clamp(ATENUADOR_MIN_DB, 0.0) } else { 0.0 };
        let compartida = super::dispositivos::compartido(&self.dispositivo);
        self.atenuador_db = db;
        self.salida_compartida = compartida;
        self.ganancia_destino = if compartida && db < 0.0 { 10f64.powf(db / 20.0) } else { 1.0 };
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
            if (g - g1).abs() < 1e-7 {
                g = g1;
            }
            frame.iter_mut().for_each(|x| *x *= g);
        }
        self.ganancia = g;
    }

    /// Fin de la cola: dejar sonar lo pendiente y soltar todo.
    fn terminar(&mut self) {
        self.cerrar_pista_anterior(false);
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
        self.con_estado(|s| {
            s.reproduccion = Reproduccion::Pausado;
            s.indice = Some(p.indice);
            s.posicion = p.segundos;
            if ruta.is_some() && s.ruta != ruta {
                s.ruta = ruta;
                s.duracion = None;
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
        for _ in 0..8 {
            let v = volumen::estado(&d, enlace.as_deref());
            if v.hardware {
                if v.nivel > nivel + 1e-6 {
                    match volumen::cambiar(&d, enlace.as_deref(), Cambio::Nivel(nivel)) {
                        Ok(_) => eprintln!("volumen: el DAC volvió a {:.2}; restaurado a {nivel:.2}", v.nivel),
                        Err(e) => eprintln!("volumen: no se pudo restaurar tras reconectar: {e}"),
                    }
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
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
            self.mover_replaygain(objetivo);
        }
        self.publicar_replaygain();
    }

    /// Mueve el volumen del DAC de lo aplicado a `objetivo` (dB).
    fn mover_replaygain(&mut self, objetivo: f64) {
        let aplicado = self.rg.aplicado;
        if (objetivo - aplicado).abs() < 0.05 {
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
        if !forzar && self.ultima_actualizacion.elapsed() < Duration::from_millis(100) {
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
                    (Some(p), _) if p < -150.0 => "pista en silencio".to_string(),
                    (Some(p), _) => format!("pico real con EQ {p:+.1} dBTP → {:+.1} dBTP", (p + self.peq.preamp_db()).min(p)),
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
                Some(senal::construir(
                    &l.origen,
                    &s.negociado(),
                    s.verificar().as_deref(),
                    peq.as_ref(),
                    fuente.as_ref(),
                    l.subida.as_ref(),
                    l.bajada.as_ref(),
                    bitperfect.as_ref(),
                    tiempo_real.as_ref(),
                ))
            }
            _ => None,
        };
        let pausado = self.pausado;
        let frecuencia_peq = self.peq.frecuencia() as u32;
        let preamp_auto = self.necesita_auto().then(|| PreampAuto {
            firma: format!("{:x}", self.firma_peq(self.peq.config())),
            db: self.peq.preamp_db(),
            pico_db: self.pico_actual,
            analizando: self.analizador_pendiente(),
        });
        let factor = limite.as_ref().map_or(1, |l| l.sobremuestreo);
        self.con_estado(|s| {
            s.frecuencia_peq = Some(frecuencia_peq);
            s.sobremuestreo = factor;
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
            b.chunks_exact(4).map(|c| i32::from_le_bytes(c.try_into().unwrap()) as f64 / 2147483648.0).collect()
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
