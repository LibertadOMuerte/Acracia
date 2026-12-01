//! Interfaz común de salida (§4b) e implementaciones intercambiables en
//! tiempo de ejecución:
//!
//! - `hw:CARD=...` → ALSA directo, exclusivo (Linux)
//! - `alsa-compartido:default` → ALSA a través de PipeWire (Linux)
//! - `wasapi:<id de endpoint>` → WASAPI exclusivo (Windows)
//! - `wasapi-compartido:<id>` → WASAPI compartido, con remuestreo de Windows
//! - `asio:<driver>` → ASIO con el driver del fabricante (Windows de 64 bits)
//! - `archivo:<ruta>` → escribe los bytes negociados a un archivo (pruebas)
//! - `simulado:` → DAC simulado a ritmo de tiempo real, sin sonido (pruebas)
//! - `simulado-tr:[ruta]` → DAC simulado que **tira** de los datos desde un
//!   hilo propio, como WASAPI por eventos: ejercita el búfer circular, el
//!   auditor y las estadísticas de tiempo real sin hardware (pruebas)

use std::fmt;

use serde::Serialize;

use super::formato::{necesita_dither, Bloque, Conversor, FormatoMuestra, InfoDither, OpcionesSalida, Origen};
use super::tiempo_real::InfoTiempoReal;
use super::verificacion::{self, AuditorLocal, Referencia};

pub mod archivo;
pub mod por_eventos;
pub mod puente;
pub mod simulada;

#[cfg(target_os = "linux")]
pub mod alsa;
#[cfg(windows)]
pub mod wasapi;
#[cfg(all(windows, target_pointer_width = "64"))]
pub mod asio;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Modo {
    /// El reproductor tiene el dispositivo para él solo: sin mezclador ni
    /// remuestreo del sistema.
    Exclusivo,
    /// Pasa por el mezclador del sistema (PipeWire / motor de audio de Windows).
    Compartido,
}

/// Por qué no se pudo abrir una salida.
#[derive(Debug, Clone, PartialEq)]
pub struct ErrorApertura {
    pub mensaje: String,
    /// El problema es del dispositivo (ocupado, desconectado, sin permiso) y
    /// no de la pista: probar con la pista siguiente no arreglaría nada.
    pub del_dispositivo: bool,
}

impl ErrorApertura {
    /// El dispositivo no acepta el formato de esta pista.
    pub fn formato(mensaje: impl Into<String>) -> Self {
        ErrorApertura { mensaje: mensaje.into(), del_dispositivo: false }
    }

    /// El dispositivo no está disponible.
    pub fn dispositivo(mensaje: impl Into<String>) -> Self {
        ErrorApertura { mensaje: mensaje.into(), del_dispositivo: true }
    }
}

impl fmt::Display for ErrorApertura {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.mensaje)
    }
}

/// Lo que se negoció realmente con el dispositivo.
#[derive(Debug, Clone, Serialize)]
pub struct Negociado {
    pub api: String,
    pub modo: Modo,
    pub dispositivo: String,
    pub formato: FormatoMuestra,
    pub nombre_formato: String,
    pub frecuencia: u32,
    pub canales: u16,
    pub dither: bool,
    /// Resolución y conformado del dither, si lo hay.
    pub info_dither: Option<InfoDither>,
    pub recortadas: u64,
    pub underruns: u64,
}

pub trait Salida: Send {
    fn comun(&self) -> &Comun;
    fn comun_mut(&mut self) -> &mut Comun;

    /// ¿Sirve la salida abierta para la pista siguiente sin cerrarla (gapless)?
    fn compatible(&self, origen: &Origen) -> bool {
        compatible_comun(&self.comun().origen, self.comun().conversor.formato(), origen)
    }
    /// Ajusta el dither a la pista nueva.
    fn preparar_pista(&mut self, origen: &Origen) {
        self.comun_mut().preparar(origen);
    }
    /// Cambia los ajustes de dither en marcha.
    fn opciones(&mut self, opciones: OpcionesSalida) {
        self.comun_mut().conversor.opciones(opciones);
    }
    /// Bloquea hasta que hay espacio.
    fn escribir(&mut self, bloque: &Bloque) -> Result<(), String>;
    /// Frames enviados que aún no han sonado.
    fn retraso(&mut self) -> i64;
    fn pausar(&mut self) -> Result<(), String>;
    fn continuar(&mut self) -> Result<(), String>;
    /// Descarta lo que haya pendiente (búsqueda).
    fn vaciar(&mut self) -> Result<(), String>;
    /// Espera a que suene todo lo enviado.
    fn drenar(&mut self) -> Result<(), String>;
    fn detener(&mut self);
    /// Formato efectivo reportado por el sistema o el driver.
    fn verificar(&self) -> Option<String>;
    fn negociado(&self) -> Negociado;

    /// El próximo bloque empieza el tramo de verificación `id`.
    /// `desde_inicio`: es el primer frame de la pista. `md5`: el MD5 del
    /// audio que guarda el archivo (FLAC), si lo tiene.
    fn marcar(&mut self, id: u32, desde_inicio: bool, md5: Option<[u8; 16]>) {
        self.comun_mut().marcar(id, desde_inicio, md5);
    }
    /// Cierra el tramo abierto. `pista_completa`: se llegó al final del
    /// archivo sin saltos (da por bueno el MD5).
    fn fin_tramo(&mut self, pista_completa: bool) {
        self.comun_mut().fin_tramo(pista_completa);
    }
    /// Resultado de comparar lo entregado al driver con la referencia.
    fn verificacion(&mut self, id: u32) -> Option<verificacion::Estado> {
        self.comun().referencia.estado(id)
    }
    /// Estadísticas del hilo de tiempo real, si la salida tiene uno.
    fn tiempo_real(&self) -> Option<InfoTiempoReal> {
        None
    }
    /// El último error fue que el dispositivo desapareció (desconexión en
    /// caliente o driver que dejó de responder).
    fn dispositivo_perdido(&self) -> bool {
        false
    }
}

/// Regla de compatibilidad común: misma frecuencia y canales, y que el
/// formato abierto no obligue a reducir bits de la pista nueva cuando la
/// anterior no los reducía.
pub fn compatible_comun(actual: &Origen, formato: FormatoMuestra, nuevo: &Origen) -> bool {
    actual.frecuencia == nuevo.frecuencia
        && actual.canales == nuevo.canales
        && (!necesita_dither(nuevo, formato) || necesita_dither(actual, formato))
}

/// Estado compartido por todas las implementaciones.
pub struct Comun {
    pub origen: Origen,
    pub conversor: Conversor,
    pub bytes: Vec<u8>,
    /// Huellas de referencia de la verificación bit-perfect.
    pub referencia: Referencia,
    /// Auditor de las salidas que empujan (ALSA, archivo); las que tiran
    /// llevan el suyo en el hilo de tiempo real.
    local: Option<AuditorLocal>,
}

impl Comun {
    /// `auditor_local`: la salida entrega los bytes al driver desde el hilo
    /// del motor y avisa con `entregado`.
    pub fn new(origen: &Origen, formato: FormatoMuestra, opciones: OpcionesSalida, auditor_local: bool) -> Self {
        Comun {
            origen: origen.clone(),
            conversor: Conversor::con_opciones(formato, origen, opciones),
            bytes: Vec::new(),
            referencia: Referencia::new(origen.canales, origen.frecuencia),
            local: auditor_local.then(|| AuditorLocal::new(formato, origen.canales, origen.frecuencia)),
        }
    }

    pub fn preparar(&mut self, origen: &Origen) {
        self.origen = origen.clone();
        self.conversor.preparar(origen);
    }

    /// Modo en que se puede verificar lo que se manda ahora mismo.
    pub fn modo_verificacion(&self) -> verificacion::Modo {
        let exacta = self.origen.es_entera() && !self.conversor.dither() && self.conversor.formato() != FormatoMuestra::F32;
        if exacta {
            verificacion::Modo::Exacta { bits: self.origen.bits_efectivos() as u8 }
        } else {
            verificacion::Modo::Transporte
        }
    }

    pub fn marcar(&mut self, id: u32, desde_inicio: bool, md5: Option<[u8; 16]>) -> verificacion::Modo {
        let modo = self.modo_verificacion();
        self.referencia.marcar(id, modo, desde_inicio, md5);
        if let Some(l) = &mut self.local {
            l.marcar(id, modo);
        }
        modo
    }

    pub fn fin_tramo(&mut self, pista_completa: bool) {
        self.referencia.cerrar(pista_completa);
        if let Some(l) = &mut self.local {
            l.marcar(0, verificacion::Modo::Transporte);
            l.entregado(&[], &mut self.referencia);
        }
    }

    /// Convierte el bloque a `self.bytes` y actualiza la referencia.
    pub fn convertir(&mut self, bloque: &Bloque) {
        self.referencia.fuente(bloque);
        self.bytes.clear();
        self.conversor.convertir(bloque, &mut self.bytes);
        let bytes_frame = self.bytes_frame();
        self.referencia.convertido(&self.bytes, bytes_frame);
    }

    /// El driver acaba de aceptar `bytes` (salidas con auditor local).
    pub fn entregado(&mut self, bytes: &[u8]) {
        if let Some(l) = &mut self.local {
            l.entregado(bytes, &mut self.referencia);
        }
    }

    /// Tras descartar lo pendiente en la salida.
    pub fn vaciar(&mut self) {
        self.referencia.vaciar();
        self.conversor.reiniciar();
        if let Some(l) = &mut self.local {
            l.vaciar();
        }
    }

    pub fn bytes_frame(&self) -> usize {
        self.conversor.formato().bytes() * self.origen.canales as usize
    }

    pub fn negociado(&self, api: &str, modo: Modo, dispositivo: &str, underruns: u64) -> Negociado {
        let f = self.conversor.formato();
        Negociado {
            api: api.into(),
            modo,
            dispositivo: dispositivo.into(),
            formato: f,
            nombre_formato: f.nombre(),
            frecuencia: self.origen.frecuencia,
            canales: self.origen.canales,
            dither: self.conversor.dither(),
            info_dither: self.conversor.info_dither(),
            recortadas: self.conversor.recortadas,
            underruns,
        }
    }
}

/// ¿Está conectado el dispositivo? `Some(false)`: seguro que no está (se
/// desconectó); `None`: no se puede saber sin abrirlo.
pub fn presente(dispositivo: &str) -> Option<bool> {
    if dispositivo.starts_with("simulado-tr:") {
        return Some(!simulada::desconectado());
    }
    #[cfg(target_os = "linux")]
    if let Some(resto) = dispositivo.strip_prefix("hw:") {
        // hw:CARD=Nombre,DEV=0 o hw:1,0
        let tarjeta = resto.strip_prefix("CARD=").unwrap_or(resto);
        let tarjeta = tarjeta.split(',').next().unwrap_or("");
        let ruta = if tarjeta.chars().all(|c| c.is_ascii_digit()) {
            format!("/proc/asound/card{tarjeta}")
        } else {
            format!("/proc/asound/{tarjeta}")
        };
        return Some(std::path::Path::new(&ruta).exists());
    }
    #[cfg(windows)]
    {
        if let Some(id) = dispositivo.strip_prefix("wasapi:").or_else(|| dispositivo.strip_prefix("wasapi-compartido:")) {
            return wasapi::presente(id);
        }
        #[cfg(target_pointer_width = "64")]
        if let Some(nombre) = dispositivo.strip_prefix("asio:") {
            // ASIO no dice si el aparato está enchufado: se mira la salida de
            // Windows del mismo DAC (la que lleva su volumen).
            let visible = asio::listar()
                .into_iter()
                .find(|d| d.nombre == nombre)
                .map(|d| d.visible().to_string())
                .unwrap_or_else(|| nombre.to_string());
            return wasapi::presente_por_nombre(&visible);
        }
    }
    None
}

/// Abre la salida que corresponde al identificador del dispositivo.
pub fn abrir(dispositivo: &str, origen: &Origen, opciones: OpcionesSalida) -> Result<Box<dyn Salida>, ErrorApertura> {
    if dispositivo == "simulado:" {
        return Ok(Box::new(archivo::SalidaArchivo::simulado(origen, opciones)));
    }
    // Pruebas: el archivo como si fuera una salida compartida (atenuador).
    #[cfg(test)]
    if let Some(ruta) = dispositivo.strip_prefix("archivo-compartido:") {
        return Ok(Box::new(archivo::SalidaArchivo::abrir(ruta, origen, None, opciones)?));
    }
    if let Some(ruta) = dispositivo.strip_prefix("archivo:") {
        return Ok(Box::new(archivo::SalidaArchivo::abrir(ruta, origen, None, opciones)?));
    }
    if let Some(ruta) = dispositivo.strip_prefix("simulado-tr:") {
        if simulada::desconectado() {
            return Err(ErrorApertura::dispositivo("El DAC simulado está desconectado."));
        }
        return Ok(Box::new(simulada::abrir(ruta, origen, opciones)?));
    }
    #[cfg(target_os = "linux")]
    {
        if dispositivo.starts_with("hw:") {
            return Ok(Box::new(alsa::SalidaAlsa::abrir(dispositivo, origen, Modo::Exclusivo, opciones)?));
        }
        if let Some(nombre) = dispositivo.strip_prefix("alsa-compartido:") {
            return Ok(Box::new(alsa::SalidaAlsa::abrir(nombre, origen, Modo::Compartido, opciones)?));
        }
    }
    #[cfg(windows)]
    {
        if let Some(id) = dispositivo.strip_prefix("wasapi:") {
            return Ok(Box::new(wasapi::abrir(id, origen, Modo::Exclusivo, opciones)?));
        }
        if let Some(id) = dispositivo.strip_prefix("wasapi-compartido:") {
            return Ok(Box::new(wasapi::abrir(id, origen, Modo::Compartido, opciones)?));
        }
        if let Some(nombre) = dispositivo.strip_prefix("asio:") {
            #[cfg(target_pointer_width = "64")]
            return Ok(Box::new(asio::abrir(nombre, origen, opciones)?));
            #[cfg(not(target_pointer_width = "64"))]
            return Err(ErrorApertura::dispositivo(format!("La salida ASIO ({nombre}) solo existe en la versión de 64 bits.")));
        }
    }
    Err(ErrorApertura::dispositivo(format!("Dispositivo no reconocido en este sistema: {dispositivo}")))
}
