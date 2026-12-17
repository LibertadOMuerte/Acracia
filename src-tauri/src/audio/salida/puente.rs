//! Puente de muestras entre el motor (empuja) y la función de tiempo real de
//! la tarjeta (tira), §4b. Búfer circular de un productor y un consumidor,
//! sin bloqueos ni asignaciones en el lado de tiempo real. Solo transporta
//! bytes ya convertidos al formato del dispositivo.
//!
//! Junto a los bytes viajan, por colas igual de ligeras, las **marcas** de
//! comienzo de tramo (motor → tiempo real) y los **sellos** CRC de lo
//! entregado (tiempo real → motor) de `verificacion.rs`.
//!
//! En un flujo **DoP** el lado de tiempo real es además el dueño de los
//! marcadores DSD (ver `FlujoDop`): el DAC no debe ver nunca un frame sin
//! marcador ni una alternancia rota, o deja el modo DSD (cambio de modo,
//! relé) y vuelve a entrar al seguir.
//!
//! En un flujo **PCM** el lado de tiempo real es el dueño de la
//! **continuidad del cable** (ver `Continuidad`): la señal nunca salta de
//! golpe entre música y silencio en un corte (saltar de pista, buscar,
//! pausar, cerrar la salida, hueco), que en los auriculares sería un
//! chasquido a plena amplitud.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::audio::dsd::{palabra_dop, DOP_MARCADORES, SILENCIO as SILENCIO_DSD};
use crate::audio::formato::FormatoMuestra;
use crate::audio::tiempo_real::Estadisticas;
use crate::audio::verificacion::{Auditor, ColaMarcas, Marca, Modo, Sello};
use std::ops::Range;

/// Capacidad de las colas de marcas (motor → tiempo real) y de sellos
/// (tiempo real → motor).
const MARCAS_MAX: usize = 64;
const SELLOS_MAX: usize = 1024;
/// Cada cuánto se mira, al drenar, si ya sonó todo.
const SONDEO_DRENAR: Duration = Duration::from_millis(5);
/// Cada cuánto se mira, al escribir con el puente lleno, si ya hay sitio.
const SONDEO_HUECO: Duration = Duration::from_millis(2);
/// Lo que se espera a que el lado de tiempo real descarte lo pendiente al
/// vaciar, y cada cuánto se mira.
const PLAZO_VACIAR: Duration = Duration::from_secs(2);
const SONDEO_VACIAR: Duration = Duration::from_millis(1);
/// Duración de los fundidos del cable en un corte: la salida de la señal
/// que se corta y la entrada de la que sigue a medias. Basta para que el
/// salto no tenga energía en agudos (no suena a chasquido) y es demasiado
/// corto para oírse como fundido.
const DURACION_FUNDIDO: Duration = Duration::from_millis(5);
/// Búferes del dispositivo de silencio, tras el fundido de salida, para dar
/// el cable por callado: lo que aún guardaba el dispositivo ya sonó.
const BUFERES_CALLADO: usize = 2;

/// Estado compartido entre los dos lados.
#[derive(Default)]
pub struct Compartido {
    pub estadisticas: Estadisticas,
    /// Frames que realmente sonaron (los publica el lado de tiempo real a
    /// partir del reloj del dispositivo).
    pub reproducidos: AtomicU64,
    /// El motor pide descartar todo lo pendiente; el lado de tiempo real lo
    /// pone a `false` cuando terminó.
    pub vaciar: AtomicBool,
    pub pausado: AtomicBool,
    pub detener: AtomicBool,
    /// Mientras se drena, el búfer vacío no cuenta como underrun.
    pub drenando: AtomicBool,
    /// El motor ya mandó datos desde la apertura o el último vaciado: a partir
    /// de ahí, un búfer vacío es un underrun.
    pub con_datos: AtomicBool,
    /// El cable lleva señal (o le queda por sonar un fundido o lo que
    /// guarda el dispositivo): cerrar o tocar el volumen del DAC ahora se
    /// oiría. Lo publica el lado de tiempo real.
    pub sonando: AtomicBool,
    pub error: Mutex<Option<String>>,
    /// El error es que el dispositivo se fue (desconectado o colgado): el
    /// motor pausa y espera a que vuelva en lugar de detenerse.
    pub perdido: AtomicBool,
}

impl Compartido {
    pub fn poner_error(&self, e: String) {
        if let Ok(mut g) = self.error.lock() {
            g.get_or_insert(e);
        }
    }

    /// El dispositivo desapareció: error y marca de pérdida.
    pub fn perder(&self, e: String) {
        self.perdido.store(true, Ordering::Release);
        self.poner_error(e);
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|g| g.clone())
    }
}

pub struct Productor {
    cola: Producer<u8>,
    marcas: Producer<Marca>,
    sellos: Consumer<Sello>,
    pub compartido: Arc<Compartido>,
    bytes_frame: usize,
    /// Frames escritos desde la apertura o el último vaciado.
    pub escritos: u64,
}

pub struct Consumidor {
    cola: Consumer<u8>,
    marcas: Consumer<Marca>,
    sellos: Producer<Sello>,
    auditor: Auditor,
    pub compartido: Arc<Compartido>,
    bytes_frame: usize,
    /// Solo en un flujo DoP.
    dop: Option<FlujoDop>,
    /// Solo en un flujo PCM.
    continuidad: Option<Continuidad>,
}

/// Lo que entregó `llenar` o `silencio`.
pub struct Entrega {
    /// Frames de audio de la pista que salieron (cuentan como sonados).
    pub reales: usize,
    /// Bytes de `destino` con lo que llegó del motor por el camino normal
    /// (el DAC simulado los graba).
    pub datos: Range<usize>,
}

/// Estado del cable en un flujo PCM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cable {
    /// Lo último que salió fue silencio digital.
    Callado,
    /// Lo último que salió fue señal.
    Sonando,
    /// Sale el fundido de salida de un corte (`cola`); después, silencio.
    Apagando,
}

/// Por qué se corta la señal: de dónde sale su fundido de salida.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Corte {
    /// Pausa (o cierre): lo que sigue en el búfer circular es audio de la
    /// pista que sale de verdad; pasa por el auditor y cuenta como sonado.
    Pausa,
    /// Vaciado (salto, búsqueda): lo que sigue en el búfer se iba a
    /// descartar; sirve de continuación y no cuenta.
    Vaciado,
    /// Se acabaron los datos: se sostiene el último frame mientras baja
    /// (lo que llegue después es de después del hueco, no se toca).
    Hueco,
}

/// Continuidad del cable en un flujo PCM.
///
/// Un corte (vaciar al saltar o buscar, pausar, cerrar la salida, quedarse
/// sin datos) dejaba caer la señal de golpe a cero, y lo siguiente entraba
/// de golpe: un escalón de hasta toda la escala que los auriculares
/// reproducen como chasquido. Solo este lado sabe qué frame acaba de salir
/// por el cable, así que es quien lo evita:
/// - **salida**: en el corte se toma la continuación exacta de lo que acaba
///   de salir (lo siguiente del búfer circular, que se iba a descartar o a
///   sonar) y se lleva a cero con un fundido de `DURACION_FUNDIDO`; si no
///   hay bastante (hueco), se sostiene el último frame mientras baja;
/// - **entrada**: si lo que llega tras el silencio empieza a medias (una
///   búsqueda, seguir tras la pausa o tras un hueco), entra con el fundido
///   contrario. Si es el primer frame de una pista entra tal cual: el
///   comienzo del archivo es el que es y sigue siendo bit-perfect.
///
/// Fuera de un corte la señal pasa intacta (el nivel es 1 y no se toca ni
/// un byte). La verificación bit-perfect mira lo que mandó el motor, antes
/// de los fundidos, igual que con el sellado DoP.
struct Continuidad {
    formato: FormatoMuestra,
    bytes_frame: usize,
    /// Lo que avanza el nivel por frame: 1 / frames de un fundido.
    paso: f64,
    /// Nivel del fundido de entrada (0..=1); con 1 la señal pasa intacta.
    nivel: f64,
    cable: Cable,
    /// Último frame de señal que salió, antes de su fundido.
    ultimo: Vec<u8>,
    /// Fundido de salida preparado en el corte.
    cola: Vec<u8>,
    /// Bytes de `cola` ya entregados y bytes que tiene.
    cola_pos: usize,
    cola_len: usize,
    /// Frames del principio de `cola` que son audio de la pista (pausa):
    /// cuentan como sonados al salir.
    cola_reales: usize,
    /// Frames de silencio entregados desde que se calló, y los que hacen
    /// falta para darlo por callado.
    silencio: usize,
    silencio_callado: usize,
}

impl Continuidad {
    fn new(formato: FormatoMuestra, canales: usize, frecuencia: u32, frames_dispositivo: usize) -> Continuidad {
        let bytes_frame = formato.bytes() * canales;
        let frames_fundido = ((frecuencia as f64 * DURACION_FUNDIDO.as_secs_f64()).round() as usize).max(1);
        let silencio_callado = frames_dispositivo * BUFERES_CALLADO;
        Continuidad {
            formato,
            bytes_frame,
            paso: 1.0 / frames_fundido as f64,
            nivel: 0.0,
            cable: Cable::Callado,
            ultimo: vec![0; bytes_frame],
            cola: vec![0; frames_fundido * bytes_frame],
            cola_pos: 0,
            cola_len: 0,
            cola_reales: 0,
            // Recién abierto, el dispositivo solo tiene silencio.
            silencio: silencio_callado,
            silencio_callado,
        }
    }

    /// Ganancia del fundido para un nivel: coseno alzado (sin esquinas en
    /// los extremos, que también se oirían).
    fn ganancia(nivel: f64) -> f64 {
        if nivel >= 1.0 {
            1.0
        } else if nivel <= 0.0 {
            0.0
        } else {
            0.5 - 0.5 * (std::f64::consts::PI * nivel).cos()
        }
    }

    fn escalar(formato: FormatoMuestra, frame: &mut [u8], ganancia: f64) {
        for muestra in frame.chunks_exact_mut(formato.bytes()) {
            formato.escalar(muestra, ganancia);
        }
    }

    /// Frames que tarda el fundido de salida desde el nivel actual.
    fn frames_salida(&self) -> usize {
        ((self.nivel / self.paso).ceil() as usize).min(self.cola.len() / self.bytes_frame)
    }

    /// Completa la cola (sus primeros `tomados` frames ya vienen del búfer
    /// circular) sosteniendo el último frame y le aplica el fundido de salida.
    fn preparar_cola(&mut self, tomados: usize, frames: usize, reales: bool) {
        let bf = self.bytes_frame;
        if tomados > 0 {
            self.ultimo.copy_from_slice(&self.cola[(tomados - 1) * bf..tomados * bf]);
        }
        for frame in self.cola[tomados * bf..frames * bf].chunks_exact_mut(bf) {
            frame.copy_from_slice(&self.ultimo);
        }
        let (inicio, paso, formato) = (self.nivel, self.paso, self.formato);
        for (k, frame) in self.cola[..frames * bf].chunks_exact_mut(bf).enumerate() {
            Self::escalar(formato, frame, Self::ganancia(inicio - paso * (k + 1) as f64));
        }
        self.cola_pos = 0;
        self.cola_len = frames * bf;
        self.cola_reales = if reales { tomados } else { 0 };
        self.nivel = 0.0;
        self.cable = Cable::Apagando;
    }

    /// Entrega lo que quede de la cola; devuelve (bytes, frames reales).
    fn entregar_cola(&mut self, destino: &mut [u8]) -> (usize, usize) {
        if self.cable != Cable::Apagando {
            return (0, 0);
        }
        let bf = self.bytes_frame;
        let n = (self.cola_len - self.cola_pos).min(destino.len() / bf * bf);
        destino[..n].copy_from_slice(&self.cola[self.cola_pos..self.cola_pos + n]);
        let desde = self.cola_pos / bf;
        self.cola_pos += n;
        let reales = self.cola_reales.min(self.cola_pos / bf).saturating_sub(desde);
        if self.cola_pos >= self.cola_len {
            self.cable = Cable::Callado;
            self.silencio = 0;
            self.cola_reales = 0;
        }
        (n, reales)
    }

    /// Señal nueva en `datos` (ya auditada). `a_medias`: tras silencio, no
    /// empieza una pista (entra con fundido).
    fn entrar(&mut self, datos: &mut [u8], a_medias: bool) {
        let bf = self.bytes_frame;
        if datos.len() < bf {
            return;
        }
        if self.cable == Cable::Callado {
            self.nivel = if a_medias { 0.0 } else { 1.0 };
        }
        self.ultimo.copy_from_slice(&datos[datos.len() - bf..]);
        for frame in datos.chunks_exact_mut(bf) {
            if self.nivel >= 1.0 {
                break;
            }
            self.nivel = (self.nivel + self.paso).min(1.0);
            Self::escalar(self.formato, frame, Self::ganancia(self.nivel));
        }
        self.cable = Cable::Sonando;
        self.silencio = 0;
    }

    fn callado(&self) -> bool {
        self.cable == Cable::Callado && self.silencio >= self.silencio_callado
    }
}

/// Marcadores y silencio de un flujo DoP en el lado de tiempo real.
///
/// Un DAC sigue en modo DSD mientras cada frame trae el marcador que toca
/// (0x05 y 0xFA alternos). Solo este lado sabe qué frame sale de verdad por
/// el cable, así que:
/// - vuelve a sellar cada frame entregado siguiendo la alternancia del
///   cable: tras una pausa, una búsqueda o un hueco, el motor no puede saber
///   qué marcador toca (lo descartado ya no salió);
/// - rellena pausas y huecos con silencio DSD marcado, nunca con ceros: sin
///   marcador el DAC saldría de DSD, y si siguiera dentro, ceros de DSD son
///   continua a fondo de escala.
///
/// Solo cambia el byte del marcador: el DSD llega intacto. La verificación
/// bit-perfect mira lo que mandó el motor, antes de este sellado.
struct FlujoDop {
    /// Un frame de silencio DSD en bytes del dispositivo (el marcador se
    /// pone al entregarlo).
    silencio: Vec<u8>,
    bytes_muestra: usize,
    /// Posición del byte del marcador dentro de cada muestra.
    byte_marcador: usize,
    /// Índice en `DOP_MARCADORES` del marcador del próximo frame que sale.
    siguiente: usize,
}

impl FlujoDop {
    fn new(formato: FormatoMuestra, canales: usize) -> FlujoDop {
        let muestra = |marcador: u8| {
            let mut bytes = Vec::with_capacity(formato.bytes());
            formato.escribir_entero(palabra_dop(marcador, [SILENCIO_DSD; 2]), &mut bytes);
            bytes
        };
        let (a, b) = (muestra(DOP_MARCADORES[0]), muestra(DOP_MARCADORES[1]));
        // El único byte que cambia con el marcador es el suyo, esté donde
        // esté según el formato del dispositivo.
        let byte_marcador = a.iter().zip(&b).position(|(x, y)| x != y).expect("el marcador DoP cabe en el formato");
        FlujoDop { silencio: a.repeat(canales), bytes_muestra: formato.bytes(), byte_marcador, siguiente: 0 }
    }

    /// Pone a cada frame de `frames` el marcador que le toca en el cable.
    fn sellar(&mut self, frames: &mut [u8]) {
        for frame in frames.chunks_exact_mut(self.silencio.len()) {
            let marcador = DOP_MARCADORES[self.siguiente];
            for muestra in frame.chunks_exact_mut(self.bytes_muestra) {
                muestra[self.byte_marcador] = marcador;
            }
            self.siguiente = (self.siguiente + 1) % DOP_MARCADORES.len();
        }
    }

    /// Llena `destino` de silencio DSD marcado.
    fn rellenar(&mut self, destino: &mut [u8]) {
        for frame in destino.chunks_exact_mut(self.silencio.len()) {
            frame.copy_from_slice(&self.silencio);
        }
        self.sellar(destino);
    }
}

impl ColaMarcas for Consumer<Marca> {
    fn mirar(&self) -> Option<Marca> {
        self.peek().ok().copied()
    }
    fn sacar(&mut self) {
        let _ = self.pop();
    }
}

/// Crea un puente con capacidad para `frames` frames del formato dado.
/// `dop`: el flujo lleva palabras DoP (ver `FlujoDop`); si no, PCM (ver
/// `Continuidad`). `frames_dispositivo`: lo que guarda el búfer del
/// dispositivo.
pub fn crear(
    frames: usize,
    formato: FormatoMuestra,
    canales: u16,
    frecuencia: u32,
    dop: bool,
    frames_dispositivo: usize,
) -> (Productor, Consumidor) {
    let bytes_frame = formato.bytes() * canales.max(1) as usize;
    let (p, c) = RingBuffer::new(frames * bytes_frame);
    let (pm, cm) = RingBuffer::new(MARCAS_MAX);
    let (ps, cs) = RingBuffer::new(SELLOS_MAX);
    let compartido = Arc::new(Compartido::default());
    (
        Productor { cola: p, marcas: pm, sellos: cs, compartido: compartido.clone(), bytes_frame, escritos: 0 },
        Consumidor {
            cola: c,
            marcas: cm,
            sellos: ps,
            auditor: Auditor::new(formato, canales, frecuencia),
            compartido,
            bytes_frame,
            dop: (dop && formato.lleva_dop()).then(|| FlujoDop::new(formato, canales.max(1) as usize)),
            continuidad: (!dop).then(|| Continuidad::new(formato, canales.max(1) as usize, frecuencia, frames_dispositivo)),
        },
    )
}

impl Productor {
    /// Escribe todos los bytes; espera mientras el búfer esté lleno.
    pub fn escribir(&mut self, mut bytes: &[u8]) -> Result<(), String> {
        debug_assert_eq!(bytes.len() % self.bytes_frame, 0);
        self.escritos += (bytes.len() / self.bytes_frame) as u64;
        while !bytes.is_empty() {
            if let Some(e) = self.compartido.error() {
                return Err(e);
            }
            if self.compartido.detener.load(Ordering::Acquire) {
                return Err("Salida detenida".into());
            }
            let n = self.cola.slots().min(bytes.len());
            if n == 0 {
                std::thread::sleep(SONDEO_HUECO);
                continue;
            }
            let mut trozo = self.cola.write_chunk(n).map_err(|e| e.to_string())?;
            let (a, b) = trozo.as_mut_slices();
            let na = a.len();
            a.copy_from_slice(&bytes[..na]);
            b.copy_from_slice(&bytes[na..n]);
            trozo.commit_all();
            self.compartido.con_datos.store(true, Ordering::Release);
            bytes = &bytes[n..];
        }
        Ok(())
    }

    /// Frames que faltan para que quepan `frames` sin esperar. Nunca más que
    /// la capacidad del puente: un bloque mayor se escribe a trozos.
    pub fn falta_hueco(&self, frames: usize) -> usize {
        let capacidad = self.cola.buffer().capacity() / self.bytes_frame;
        let libres = self.cola.slots() / self.bytes_frame;
        frames.min(capacidad).saturating_sub(libres)
    }

    /// El próximo bloque que se escriba empieza el tramo `id` (0 = ninguno).
    /// `inicio_pista`: es el primer frame de la pista.
    pub fn marcar(&mut self, id: u32, modo: Modo, inicio_pista: bool) {
        let _ = self.marcas.push(Marca { frame: self.escritos, id, modo, inicio_pista });
    }

    /// Recoge los sellos que haya emitido el lado de tiempo real.
    pub fn sellos(&mut self, mut f: impl FnMut(Sello)) {
        while let Ok(s) = self.sellos.pop() {
            f(s);
        }
    }

    /// Memoria del búfer circular (para fijarla en RAM). Solo es válida
    /// mientras no se haya escrito nada.
    pub fn memoria(&mut self) -> (*const u8, usize) {
        let capacidad = self.cola.buffer().capacity();
        match self.cola.write_chunk_uninit(capacidad) {
            Ok(mut trozo) => {
                let (a, _) = trozo.as_mut_slices();
                (a.as_ptr() as *const u8, a.len())
            }
            Err(_) => (std::ptr::null(), 0),
        }
    }

    pub fn retraso(&self) -> i64 {
        self.escritos as i64 - self.compartido.reproducidos.load(Ordering::Acquire) as i64
    }

    /// Pide al lado de tiempo real que descarte todo y espera a que lo haga.
    pub fn vaciar(&mut self) -> Result<(), String> {
        self.compartido.con_datos.store(false, Ordering::Release);
        self.compartido.vaciar.store(true, Ordering::Release);
        let inicio = Instant::now();
        while self.compartido.vaciar.load(Ordering::Acquire) {
            if let Some(e) = self.compartido.error() {
                return Err(e);
            }
            if inicio.elapsed() > PLAZO_VACIAR {
                return Err("La salida no respondió al vaciar".into());
            }
            std::thread::sleep(SONDEO_VACIAR);
        }
        self.escritos = 0;
        // Los sellos de lo descartado ya no sirven.
        while self.sellos.pop().is_ok() {}
        Ok(())
    }

    /// Espera a que suene todo lo escrito.
    pub fn drenar(&mut self, tiempo_max: Duration) -> Result<(), String> {
        self.compartido.drenando.store(true, Ordering::Release);
        let inicio = Instant::now();
        let r = loop {
            if let Some(e) = self.compartido.error() {
                break Err(e);
            }
            if self.retraso() <= 0 || inicio.elapsed() > tiempo_max {
                break Ok(());
            }
            std::thread::sleep(SONDEO_DRENAR);
        };
        self.compartido.drenando.store(false, Ordering::Release);
        r
    }
}

impl Consumidor {
    /// El flujo lleva DSD por DoP: en pausa no se para, se le entrega
    /// silencio (`silencio`) para que el DAC no cambie de modo.
    pub fn es_dop(&self) -> bool {
        self.dop.is_some()
    }

    /// El cable está en silencio desde hace al menos `BUFERES_CALLADO`
    /// búferes del dispositivo: se puede parar el flujo, cerrarlo o tocar el
    /// volumen del DAC sin que se oiga. (DoP: siempre; sus pausas y cierres
    /// ya van con silencio DSD.)
    pub fn callado(&self) -> bool {
        self.continuidad.as_ref().is_none_or(Continuidad::callado)
    }

    fn publicar(&self) {
        self.compartido.sonando.store(!self.callado(), Ordering::Release);
    }

    /// Pausa: llena `destino` de silencio sin tocar lo pendiente. Si sonaba,
    /// antes sale el fundido con lo que seguía (audio de la pista: cuenta
    /// como sonado, y al seguir se entra con el fundido contrario).
    pub fn silencio(&mut self, destino: &mut [u8]) -> Entrega {
        self.cortar(Corte::Pausa);
        let (n, reales) = self.entregar_cola(destino);
        self.rellenar(&mut destino[n..]);
        self.publicar();
        Entrega { reales, datos: n..n }
    }

    /// Llena `destino` (bytes del dispositivo). Si no hay datos bastantes,
    /// completa con silencio (tras el fundido de salida) y lo cuenta como
    /// underrun. Tiempo real: sin asignaciones ni bloqueos.
    pub fn llenar(&mut self, destino: &mut [u8]) -> Entrega {
        // Primero, lo que quede del fundido de un corte.
        let (inicio, mut reales) = self.entregar_cola(destino);
        let libre = destino.len() - inicio;
        let disponibles = self.cola.slots() / self.bytes_frame * self.bytes_frame;
        let n = disponibles.min(libre);
        let datos = inicio..inicio + n;
        // Tras silencio, lo que entra empieza a medias salvo que sea el
        // primer frame de una pista.
        let tras_silencio = self.continuidad.as_ref().is_some_and(|c| c.cable == Cable::Callado);
        let a_medias = n > 0 && tras_silencio && !self.empieza_pista();
        if n > 0 {
            if let Ok(trozo) = self.cola.read_chunk(n) {
                let (a, b) = trozo.as_slices();
                destino[inicio..inicio + a.len()].copy_from_slice(a);
                destino[inicio + a.len()..datos.end].copy_from_slice(b);
                trozo.commit_all();
            }
        }
        // Huella de lo que se entrega al driver (y fin de tramo, aunque no
        // haya datos nuevos).
        let sellos = &mut self.sellos;
        self.auditor.procesar(&destino[datos.clone()], &mut self.marcas, |s| {
            let _ = sellos.push(s);
        });
        if let Some(dop) = &mut self.dop {
            dop.sellar(&mut destino[datos.clone()]);
        }
        if let Some(c) = &mut self.continuidad {
            c.entrar(&mut destino[datos.clone()], a_medias);
        }
        reales += n / self.bytes_frame;
        if datos.end < destino.len() {
            // Hueco: la señal baja con su fundido antes del silencio.
            self.cortar(Corte::Hueco);
            let (cola, _) = self.entregar_cola(&mut destino[datos.end..]);
            self.rellenar(&mut destino[datos.end + cola..]);
            let drenando = self.compartido.drenando.load(Ordering::Relaxed);
            let con_datos = self.compartido.con_datos.load(Ordering::Relaxed);
            // Antes de recibir datos (al arrancar) o al drenar no es un underrun.
            if con_datos && !drenando {
                self.compartido.estadisticas.underruns.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.publicar();
        Entrega { reales, datos }
    }

    /// Descarta todo lo pendiente (para `vaciar`). Si sonaba, lo primero de
    /// lo pendiente se queda como fundido de salida, que sale antes que lo
    /// que llegue después.
    pub fn descartar(&mut self) {
        self.cortar(Corte::Vaciado);
        if let Some(c) = &mut self.continuidad {
            // Ya no es audio de lo que se va a contar como sonado.
            c.cola_reales = 0;
        }
        let n = self.cola.slots();
        if let Ok(t) = self.cola.read_chunk(n) {
            t.commit_all();
        }
        while self.marcas.pop().is_ok() {}
        self.auditor.reiniciar();
        self.publicar();
    }

    /// ¿Lo próximo que sale es el primer frame de una pista? (una marca en
    /// este frame lo dice). Mira las marcas sin sacarlas.
    fn empieza_pista(&mut self) -> bool {
        let frame = self.auditor.consumidos();
        let n = self.marcas.slots();
        let Ok(trozo) = self.marcas.read_chunk(n) else { return false };
        let (a, b) = trozo.as_slices();
        // Sin `commit`, las marcas siguen en la cola.
        a.iter().chain(b).take_while(|m| m.frame <= frame).any(|m| m.frame == frame && m.id != 0 && m.inicio_pista)
    }

    /// Si el cable lleva señal, prepara su fundido de salida (ver `Corte`).
    fn cortar(&mut self, corte: Corte) {
        let Some(c) = &mut self.continuidad else { return };
        if c.cable != Cable::Sonando {
            return;
        }
        let bf = self.bytes_frame;
        let frames = c.frames_salida();
        let tomados = if corte == Corte::Hueco { 0 } else { (self.cola.slots() / bf).min(frames) };
        if tomados > 0 {
            if let Ok(trozo) = self.cola.read_chunk(tomados * bf) {
                let (a, b) = trozo.as_slices();
                c.cola[..a.len()].copy_from_slice(a);
                c.cola[a.len()..tomados * bf].copy_from_slice(b);
                trozo.commit_all();
            }
            if corte == Corte::Pausa {
                let sellos = &mut self.sellos;
                self.auditor.procesar(&c.cola[..tomados * bf], &mut self.marcas, |s| {
                    let _ = sellos.push(s);
                });
            }
        }
        c.preparar_cola(tomados, frames, corte == Corte::Pausa);
    }

    fn entregar_cola(&mut self, destino: &mut [u8]) -> (usize, usize) {
        self.continuidad.as_mut().map_or((0, 0), |c| c.entregar_cola(destino))
    }

    /// Silencio digital (DSD marcado en DoP).
    fn rellenar(&mut self, destino: &mut [u8]) {
        match &mut self.dop {
            Some(dop) => dop.rellenar(destino),
            None => destino.fill(0),
        }
        if let Some(c) = &mut self.continuidad {
            c.silencio += destino.len() / self.bytes_frame;
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use crate::audio::tiempo_real::{asignaciones_de_este_hilo, Zona};

    /// Frames del búfer del dispositivo en las pruebas (10 ms a 44,1 kHz).
    const FRAMES_DISPOSITIVO: usize = 441;

    #[test]
    fn transporta_bytes_en_orden_y_rellena_silencio() {
        let (mut p, mut c) = crear(8, FormatoMuestra::S16, 2, 44100, false, FRAMES_DISPOSITIVO);
        let datos: Vec<u8> = (0..24).collect();
        // Primer frame de una pista: entra tal cual.
        p.marcar(1, Modo::Transporte, true);
        p.escribir(&datos).unwrap();
        let mut d = [0xFFu8; 32];
        let e = c.llenar(&mut d);
        assert_eq!((e.reales, e.datos), (6, 0..24));
        assert_eq!(&d[..24], &datos[..]);
        // El hueco no es un escalón: el último frame baja con su fundido.
        let ultimo: Vec<i16> = d[20..24].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        for (k, b) in d[24..].chunks_exact(2).enumerate() {
            let m = i16::from_le_bytes([b[0], b[1]]);
            let antes = ultimo[k % 2];
            assert!(m.signum() == antes.signum() && m.abs() <= antes.abs(), "{m} tras {antes}");
        }
        assert_eq!(c.compartido.estadisticas.underruns.load(Ordering::Relaxed), 1);
        assert!(c.compartido.sonando.load(Ordering::Relaxed), "aún queda fundido");
    }

    /// Seno estéreo a casi toda la escala en S32: (bytes, salto natural
    /// máximo entre dos muestras seguidas, a escala 1).
    fn seno(frames: usize, desde: usize) -> (Vec<u8>, f64) {
        const HZ: f64 = 440.0;
        const AMPLITUD: f64 = 0.9;
        const FS: f64 = 44_100.0;
        let w = std::f64::consts::TAU * HZ / FS;
        let mut bytes = Vec::with_capacity(frames * 8);
        for i in desde..desde + frames {
            let v = ((AMPLITUD * (w * i as f64).sin()) * ESCALA_I32) as i32;
            for _ in 0..2 {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
        }
        (bytes, AMPLITUD * w)
    }

    const ESCALA_I32: f64 = 2_147_483_648.0;

    /// Mayor salto entre muestras seguidas del cable (S32 estéreo, a escala 1).
    fn mayor_salto(cable: &[u8]) -> f64 {
        let m: Vec<f64> = cable.chunks_exact(4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64 / ESCALA_I32).collect();
        m.chunks_exact(2).collect::<Vec<_>>().windows(2).map(|w| (w[1][0] - w[0][0]).abs().max((w[1][1] - w[0][1]).abs())).fold(0.0, f64::max)
    }

    /// Vaciar a media onda, seguir a medias (búsqueda), pausar, seguir,
    /// quedarse sin datos, empezar una pista: el cable nunca salta más de lo
    /// que salta la propia señal (sin fundidos, los cortes serían saltos de
    /// casi toda la escala).
    #[test]
    fn los_cortes_no_dejan_escalones_en_el_cable() {
        // Lo que un fundido de 5 ms añade a la pendiente del seno.
        const MARGEN_FUNDIDO: f64 = 1.25;
        const PERIODO: usize = 441;
        let formato = FormatoMuestra::S32 { validos: 32 };
        let (mut p, mut c) = crear(44_100, formato, 2, 44_100, false, PERIODO);
        let mut cable = Vec::new();
        fn entregar(c: &mut Consumidor, cable: &mut Vec<u8>, pausa: bool, veces: usize) -> usize {
            let mut reales = 0;
            for _ in 0..veces {
                let mut d = vec![0u8; PERIODO * 8];
                reales += if pausa { c.silencio(&mut d) } else { c.llenar(&mut d) }.reales;
                cable.extend_from_slice(&d);
            }
            reales
        }
        let (a, salto) = seno(20_000, 0);
        p.marcar(1, Modo::Transporte, true);
        p.escribir(&a).unwrap();
        assert_eq!(entregar(&mut c, &mut cable, false, 5), 5 * PERIODO);
        // Búsqueda: se vacía con medio puente lleno (los dos lados vuelven a
        // contar desde cero, como en `vaciar`) y lo nuevo empieza a medias.
        c.descartar();
        p.escritos = 0;
        let (b, _) = seno(20_000, 7_777);
        p.marcar(2, Modo::Transporte, false);
        p.escribir(&b).unwrap();
        entregar(&mut c, &mut cable, false, 5);
        // Pausa a media onda: el fundido es audio de la pista y cuenta.
        let en_pausa = entregar(&mut c, &mut cable, true, 4);
        assert!(en_pausa > 0 && en_pausa < PERIODO, "{en_pausa}");
        assert!(c.callado());
        entregar(&mut c, &mut cable, false, 3);
        // Hueco: se acaban los datos a media onda.
        entregar(&mut c, &mut cable, false, 60);
        assert!(c.callado());
        // Otra pista desde su primer frame: entra intacta.
        let (d, _) = seno(2_000, 0);
        p.marcar(3, Modo::Transporte, true);
        p.escribir(&d).unwrap();
        let antes = cable.len();
        entregar(&mut c, &mut cable, false, 1);
        assert_eq!(&cable[antes..antes + PERIODO * 8], &d[..PERIODO * 8], "el comienzo de una pista es bit-perfect");
        let maximo = mayor_salto(&cable);
        assert!(maximo <= salto * MARGEN_FUNDIDO, "salto de {maximo:.4} (la señal salta {salto:.4})");
        assert!(cable.chunks_exact(4).any(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]).unsigned_abs() as f64 > 0.8 * ESCALA_I32));
    }

    /// Fuera de un corte la señal pasa intacta, byte a byte, aunque llegue
    /// en trozos de cualquier tamaño.
    #[test]
    fn sin_cortes_la_senal_pasa_intacta() {
        let (mut p, mut c) = crear(44_100, FormatoMuestra::S32 { validos: 32 }, 2, 44_100, false, FRAMES_DISPOSITIVO);
        let (a, _) = seno(10_000, 0);
        p.marcar(1, Modo::Transporte, true);
        p.escribir(&a).unwrap();
        let mut cable = Vec::new();
        for trozo in [1usize, 7, 441, 2_000, 3_333] {
            let mut d = vec![0u8; trozo * 8];
            c.llenar(&mut d);
            cable.extend_from_slice(&d);
        }
        assert_eq!(&cable[..], &a[..cable.len()]);
    }

    /// El fundido escala bien todos los formatos del dispositivo.
    #[test]
    fn escalar_respeta_cada_formato() {
        const MITAD: f64 = 0.5;
        for formato in [
            FormatoMuestra::S16,
            FormatoMuestra::S24Empaquetado,
            FormatoMuestra::S24En32Bajo,
            FormatoMuestra::S32 { validos: 32 },
            FormatoMuestra::S32 { validos: 24 },
        ] {
            let valor = -0x4000_0000i32;
            let mut b = Vec::new();
            formato.escribir_entero(valor, &mut b);
            formato.escalar(&mut b, MITAD);
            assert_eq!(formato.leer_entero(&b), valor / 2, "{formato:?}");
        }
        let mut f = (-0.75f32).to_le_bytes();
        FormatoMuestra::F32.escalar(&mut f, MITAD);
        assert_eq!(f32::from_le_bytes(f), -0.375);
    }

    /// Palabras DoP de `frames` frames estéreo con DSD distinto en cada
    /// muestra y el marcador mal puesto (siempre el mismo), en bytes de
    /// `formato`.
    fn dop_del_motor(formato: FormatoMuestra, frames: usize, semilla: u8) -> Vec<u8> {
        let mut bytes = Vec::new();
        for i in 0..frames * CANALES_PRUEBA {
            let dsd = [semilla.wrapping_add(i as u8), semilla.wrapping_mul(3).wrapping_add(i as u8)];
            formato.escribir_entero(palabra_dop(DOP_MARCADORES[0], dsd), &mut bytes);
        }
        bytes
    }

    const CANALES_PRUEBA: usize = 2;

    #[test]
    fn dop_el_cable_nunca_pierde_el_marcador() {
        for formato in [FormatoMuestra::S32 { validos: 32 }, FormatoMuestra::S24Empaquetado, FormatoMuestra::S24En32Bajo] {
            let frame = formato.bytes() * CANALES_PRUEBA;
            let (mut p, mut c) = crear(4096, formato, CANALES_PRUEBA as u16, 176_400, true, FRAMES_DISPOSITIVO);
            assert!(c.es_dop());
            let periodo = 64;
            let mut cable = Vec::new();
            let mut entregar = |c: &mut Consumidor, pausa: bool| {
                let mut d = vec![0u8; periodo * frame];
                if pausa {
                    c.silencio(&mut d);
                } else {
                    c.llenar(&mut d);
                }
                cable.extend_from_slice(&d);
            };
            // Arranque sin datos, música, pausa, hueco (underrun), búsqueda
            // (lo pendiente se descarta) y música otra vez.
            entregar(&mut c, false);
            let primera = dop_del_motor(formato, 100, 1);
            p.escribir(&primera).unwrap();
            entregar(&mut c, false);
            entregar(&mut c, false);
            entregar(&mut c, true);
            entregar(&mut c, false);
            p.escribir(&dop_del_motor(formato, 300, 2)).unwrap();
            c.descartar();
            let segunda = dop_del_motor(formato, 63, 3);
            p.escribir(&segunda).unwrap();
            entregar(&mut c, false);

            let byte = FlujoDop::new(formato, CANALES_PRUEBA).byte_marcador;
            let muestras: Vec<&[u8]> = cable.chunks(formato.bytes()).collect();
            for (k, f) in muestras.chunks(CANALES_PRUEBA).enumerate() {
                for m in f {
                    assert_eq!(m[byte], DOP_MARCADORES[k % 2], "{formato:?}: frame {k}");
                }
            }
            // El DSD llega intacto; el resto es silencio DSD, no ceros.
            let sin_marcador = |b: &[u8]| -> Vec<u8> {
                b.chunks(formato.bytes()).flat_map(|m| m.iter().enumerate().filter(|&(i, _)| i != byte).map(|(_, &x)| x)).collect()
            };
            let silencio = sin_marcador(&FlujoDop::new(formato, CANALES_PRUEBA).silencio);
            let inicio_primera = periodo * frame;
            assert_eq!(sin_marcador(&cable[inicio_primera..inicio_primera + primera.len()]), sin_marcador(&primera), "{formato:?}");
            let inicio_segunda = cable.len() - periodo * frame;
            assert_eq!(sin_marcador(&cable[inicio_segunda..inicio_segunda + segunda.len()]), sin_marcador(&segunda), "{formato:?}");
            for (k, f) in cable.chunks(frame).enumerate() {
                let dentro_primera = (inicio_primera..inicio_primera + primera.len()).contains(&(k * frame));
                let dentro_segunda = (inicio_segunda..inicio_segunda + segunda.len()).contains(&(k * frame));
                if !dentro_primera && !dentro_segunda {
                    assert_eq!(sin_marcador(f), silencio, "{formato:?}: frame {k}");
                }
            }
        }
    }

    #[test]
    fn el_lado_de_tiempo_real_no_asigna_memoria() {
        let (mut p, mut c) = crear(44100, FormatoMuestra::S32 { validos: 32 }, 2, 44100, false, FRAMES_DISPOSITIVO);
        let datos: Vec<u8> = (0..8 * 30_000u32).map(|i| if i % 4 < 2 { 0 } else { (i * 31) as u8 }).collect();
        // A medias: entra con fundido, y al final hay un hueco y un vaciado.
        p.marcar(1, Modo::Exacta { bits: 16 }, false);
        p.escribir(&datos).unwrap();
        p.marcar(0, Modo::Transporte, false);
        let mut destino = vec![0u8; 8 * 441];
        let antes = asignaciones_de_este_hilo();
        {
            let _z = Zona::entrar();
            for _ in 0..40 {
                c.llenar(&mut destino);
            }
            c.silencio(&mut destino);
            for _ in 0..40 {
                c.llenar(&mut destino);
            }
            c.descartar();
            c.llenar(&mut destino);
        }
        assert_eq!(asignaciones_de_este_hilo(), antes);
        // Tampoco en DoP: sellado, pausa y huecos.
        let formato = FormatoMuestra::S24Empaquetado;
        let (mut p_dop, mut c_dop) = crear(4096, formato, 2, 176_400, true, FRAMES_DISPOSITIVO);
        p_dop.escribir(&dop_del_motor(formato, 1000, 7)).unwrap();
        let mut destino = vec![0u8; formato.bytes() * 2 * 441];
        let antes = asignaciones_de_este_hilo();
        {
            let _z = Zona::entrar();
            for _ in 0..4 {
                c_dop.llenar(&mut destino);
                c_dop.silencio(&mut destino);
            }
        }
        assert_eq!(asignaciones_de_este_hilo(), antes);
        // Y el tramo quedó sellado entero.
        let mut ultimo = None;
        p.sellos(|s| ultimo = Some(s));
        let s = ultimo.unwrap();
        assert!(s.fin && !s.sucio);
        assert_eq!(s.frames, 30_000);
    }
}
