//! Controles multimedia de Windows (SMTC, System Media Transport Controls):
//! las teclas multimedia del teclado y de los auriculares, y el panel de
//! Windows (el del volumen, la pantalla de bloqueo, la configuración rápida)
//! con el título, el artista, el álbum, la carátula y la posición de lo que
//! suena.
//!
//! - Lo que se enseña sale del estado que publica el motor (la pista que
//!   **suena**, no la que se decodifica por delante) y de la biblioteca.
//! - Los botones van directos al motor (pausa, seguir, siguiente, anterior,
//!   parar, mover la posición), sin pasar por la ventana: funcionan con ella
//!   oculta en la bandeja. Solo «Reproducir» con todo detenido se le pide a
//!   la interfaz (evento `multimedia-reproducir`), porque qué empezar (el
//!   álbum que se ve, la pista elegida) lo decide ella, como con su botón.
//! - Windows lleva el reloj del panel a partir de la posición que se le da;
//!   se le corrige cada segundo mientras suena y al instante al buscar.
//!
//! Fuera de Windows no hace nada.

/// Identificador de la aplicación para Windows (AppUserModelID). Es el
/// `identifier` de tauri.conf.json, el mismo que pone el instalador en el
/// acceso directo, para que Windows vea una sola aplicación.
pub const ID_APLICACION: &str = "com.rabid.reproductorhifi";
/// Nombre que enseña Windows en el panel multimedia.
pub const NOMBRE_APLICACION: &str = "ACRACIA";
/// La posición que se le dio a Windows se considera desfasada (se buscó, o
/// la salida se atascó) si se aparta más que esto de la esperada (s).
pub const DESFASE_S: f64 = 1.5;

#[cfg(windows)]
pub use windows_smtc::{identidad, iniciar};

#[cfg(not(windows))]
pub fn iniciar(_app: &tauri::AppHandle) {}

#[cfg(not(windows))]
pub fn identidad() {}

/// Lo que se enseña de una pista.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ficha {
    pub titulo: String,
    pub artista: String,
    pub album: String,
    pub artista_album: String,
    pub numero: Option<u32>,
}

/// La ficha y la carátula (bytes de la imagen) de `ruta`: si está en la
/// biblioteca, sus etiquetas (con los nombres limpios que enseña la
/// interfaz); si no, las del archivo.
pub fn ficha_de(app: &tauri::AppHandle, ruta: &str) -> (Ficha, Option<Vec<u8>>) {
    use tauri::Manager;
    let p = std::path::Path::new(ruta);
    let pista = {
        let a = app.state::<crate::App>();
        let b = crate::bib(&a);
        b.pista_de_ruta(ruta)
    };
    let pista = pista.or_else(|| crate::biblioteca::leer(p).ok());
    let ficha = match pista {
        Some(t) => Ficha { titulo: t.titulo, artista: t.artista, album: t.album, artista_album: t.artista_album, numero: t.numero },
        None => Ficha {
            titulo: p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            ..Default::default()
        },
    };
    let caratula = crate::biblioteca::portada::leer(p).map(|(_, datos)| datos);
    (ficha, caratula)
}

/// Qué hacer con un botón de Windows según cómo está la reproducción.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orden {
    Pausar,
    Continuar,
    Detener,
    Siguiente,
    Anterior,
    /// Con todo detenido: que la interfaz empiece lo que tiene elegido.
    PedirALaInterfaz,
    Nada,
}

/// Los botones que manda Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boton {
    Reproducir,
    Pausa,
    Parar,
    Siguiente,
    Anterior,
}

pub fn orden_para(boton: Boton, r: crate::audio::motor::Reproduccion) -> Orden {
    use crate::audio::motor::Reproduccion as E;
    match (boton, r) {
        (Boton::Reproducir, E::Pausado) => Orden::Continuar,
        (Boton::Reproducir, E::Detenido) => Orden::PedirALaInterfaz,
        (Boton::Reproducir, E::Reproduciendo) => Orden::Nada,
        (Boton::Pausa, E::Reproduciendo) => Orden::Pausar,
        (Boton::Pausa, _) => Orden::Nada,
        (Boton::Parar, E::Detenido) => Orden::Nada,
        (Boton::Parar, _) => Orden::Detener,
        (Boton::Siguiente, E::Detenido) | (Boton::Anterior, E::Detenido) => Orden::Nada,
        (Boton::Siguiente, _) => Orden::Siguiente,
        (Boton::Anterior, _) => Orden::Anterior,
    }
}

#[cfg(windows)]
mod windows_smtc {
    use std::time::{Duration, Instant};

    use tauri::{AppHandle, Emitter, Manager};
    use windows::core::{Interface, HSTRING};
    use windows::Foundation::{TimeSpan, TypedEventHandler};
    use windows::Media::{
        MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs, SystemMediaTransportControls,
        SystemMediaTransportControlsButton, SystemMediaTransportControlsButtonPressedEventArgs,
        SystemMediaTransportControlsTimelineProperties,
    };
    use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;

    use super::{orden_para, Boton, Ficha, Orden, DESFASE_S};
    use crate::audio::motor::{Comando, Estado, Manejador, Reproduccion};

    /// Cada cuánto se mira el estado del motor mientras suena y parado.
    const PASO_SONANDO: Duration = Duration::from_millis(250);
    const PASO_PARADO: Duration = Duration::from_millis(500);
    /// Cada cuánto se le recuerda la posición a Windows mientras suena.
    const RELOJ: Duration = Duration::from_secs(1);
    /// `TimeSpan` de Windows: unidades de 100 ns.
    const UNIDADES_TIMESPAN_POR_SEGUNDO: f64 = 10_000_000.0;

    /// Se llama al empezar `run`, antes de crear ninguna ventana: da al
    /// proceso su identificador de aplicación y lo registra (en el usuario,
    /// sin permisos de administrador) con el nombre «ACRACIA» y el icono.
    /// Sin esto el panel multimedia de Windows dice «Aplicación desconocida»,
    /// porque un .exe suelto no trae nombre que Windows sepa leer.
    pub fn identidad() {
        use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
        use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

        let ancho = |t: &str| -> Vec<u16> { t.encode_utf16().chain(Some(0)).collect() };
        let clave = ancho(&format!("Software\\Classes\\AppUserModelId\\{}", super::ID_APLICACION));
        let poner = |nombre: &str, valor: &str| {
            let n = ancho(nombre);
            let v = ancho(valor);
            // SAFETY: cadenas terminadas en 0 que viven durante la llamada; el tamaño es el de `v` en bytes.
            let r = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    windows::core::PCWSTR(clave.as_ptr()),
                    windows::core::PCWSTR(n.as_ptr()),
                    REG_SZ.0,
                    Some(v.as_ptr().cast()),
                    (v.len() * 2) as u32,
                )
            };
            if r.is_err() {
                eprintln!("controles multimedia: no se pudo registrar {nombre}: {r:?}");
            }
        };
        poner("DisplayName", super::NOMBRE_APLICACION);
        if let Some(icono) = guardar_icono() {
            poner("IconUri", &icono.to_string_lossy());
        }
        let id = ancho(super::ID_APLICACION);
        // SAFETY: cadena terminada en 0 que vive durante la llamada.
        if let Err(e) = unsafe { SetCurrentProcessExplicitAppUserModelID(windows::core::PCWSTR(id.as_ptr())) } {
            eprintln!("controles multimedia: no se pudo poner el identificador de la aplicación: {e}");
        }
    }

    /// El icono de Acracia en un archivo (el registro pide una ruta), en la
    /// carpeta de datos del programa. Solo se escribe si cambió.
    fn guardar_icono() -> Option<std::path::PathBuf> {
        const ICONO: &[u8] = include_bytes!("../icons/128x128@2x.png");
        let dir = std::path::PathBuf::from(std::env::var_os("APPDATA")?).join(super::ID_APLICACION);
        let ruta = dir.join("acracia-icono.png");
        if std::fs::read(&ruta).ok().as_deref() != Some(ICONO) {
            std::fs::create_dir_all(&dir).ok()?;
            std::fs::write(&ruta, ICONO).ok()?;
        }
        Some(ruta)
    }

    /// Registra los controles para la ventana principal y arranca el hilo
    /// que los mantiene al día. Se llama desde `preparar`, en el hilo
    /// principal, con la ventana ya creada (aunque esté oculta).
    pub fn iniciar(app: &AppHandle) {
        match crear(app) {
            Ok(smtc) => {
                let app = app.clone();
                let motor = app.state::<crate::App>().motor.manejador();
                let r = std::thread::Builder::new().name("multimedia".into()).spawn(move || {
                    // SAFETY: inicializa COM (apartamento multihilo) para este hilo; SMTC es ágil.
                    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                    Vigia::new(app, motor, smtc).bucle();
                });
                if let Err(e) = r {
                    eprintln!("controles multimedia: no se pudo crear el hilo: {e}");
                }
            }
            Err(e) => eprintln!("controles multimedia de Windows no disponibles: {e}"),
        }
    }

    fn crear(app: &AppHandle) -> windows::core::Result<SystemMediaTransportControls> {
        let w = app.get_webview_window("main").ok_or_else(|| windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL))?;
        let hwnd = w.hwnd().map_err(|_| windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL))?;
        let hwnd = HWND(hwnd.0 as _);
        let interop = windows::core::factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        // SAFETY: `hwnd` es la ventana principal de este proceso, viva mientras dura el programa.
        let smtc: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd)? };
        smtc.SetIsPlayEnabled(true)?;
        smtc.SetIsPauseEnabled(true)?;
        smtc.SetIsStopEnabled(true)?;
        smtc.SetIsNextEnabled(true)?;
        smtc.SetIsPreviousEnabled(true)?;
        // Hasta que suene algo no se ofrece nada (Windows no enseña el panel).
        smtc.SetIsEnabled(false)?;
        smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed)?;

        let motor = app.state::<crate::App>().motor.manejador();
        let a = app.clone();
        smtc.ButtonPressed(&TypedEventHandler::<SystemMediaTransportControls, SystemMediaTransportControlsButtonPressedEventArgs>::new(
            move |_, args| {
                let Some(args) = args.as_ref() else { return Ok(()) };
                let boton = match args.Button()? {
                    SystemMediaTransportControlsButton::Play => Boton::Reproducir,
                    SystemMediaTransportControlsButton::Pause => Boton::Pausa,
                    SystemMediaTransportControlsButton::Stop => Boton::Parar,
                    SystemMediaTransportControlsButton::Next => Boton::Siguiente,
                    SystemMediaTransportControlsButton::Previous => Boton::Anterior,
                    _ => return Ok(()),
                };
                match orden_para(boton, motor.estado().reproduccion) {
                    Orden::Pausar => motor.enviar(Comando::Pausar),
                    Orden::Continuar => motor.enviar(Comando::Continuar),
                    Orden::Detener => motor.enviar(Comando::Detener),
                    Orden::Siguiente => motor.enviar(Comando::Siguiente),
                    Orden::Anterior => motor.enviar(Comando::Anterior),
                    Orden::PedirALaInterfaz => {
                        let _ = a.emit_to("main", "multimedia-reproducir", ());
                    }
                    Orden::Nada => {}
                }
                Ok(())
            },
        ))?;
        let motor = app.state::<crate::App>().motor.manejador();
        smtc.PlaybackPositionChangeRequested(&TypedEventHandler::<SystemMediaTransportControls, PlaybackPositionChangeRequestedEventArgs>::new(
            move |_, args| {
                let Some(args) = args.as_ref() else { return Ok(()) };
                let e = motor.estado();
                if e.reproduccion == Reproduccion::Detenido {
                    return Ok(());
                }
                let mut s = segundos(args.RequestedPlaybackPosition()?).max(0.0);
                if let Some(d) = e.duracion {
                    s = s.min((d - 0.5).max(0.0));
                }
                motor.enviar(Comando::Buscar(s));
                Ok(())
            },
        ))?;
        Ok(smtc)
    }

    fn tiempo(s: f64) -> TimeSpan {
        TimeSpan { Duration: (s.max(0.0) * UNIDADES_TIMESPAN_POR_SEGUNDO) as i64 }
    }

    fn segundos(t: TimeSpan) -> f64 {
        t.Duration as f64 / UNIDADES_TIMESPAN_POR_SEGUNDO
    }

    /// Lo último que se le dijo a Windows.
    struct Vigia {
        app: AppHandle,
        motor: Manejador,
        smtc: SystemMediaTransportControls,
        /// Ruta de la pista enseñada.
        pista: Option<String>,
        reproduccion: Option<Reproduccion>,
        duracion: Option<f64>,
        /// Posición dada a Windows y cuándo.
        reloj: Option<(f64, Instant)>,
        activo: bool,
    }

    impl Vigia {
        fn new(app: AppHandle, motor: Manejador, smtc: SystemMediaTransportControls) -> Self {
            Vigia { app, motor, smtc, pista: None, reproduccion: None, duracion: None, reloj: None, activo: false }
        }

        fn bucle(mut self) {
            loop {
                let e = self.motor.estado();
                if let Err(err) = self.al_dia(&e) {
                    eprintln!("controles multimedia: {err}");
                }
                std::thread::sleep(if e.reproduccion == Reproduccion::Reproduciendo { PASO_SONANDO } else { PASO_PARADO });
            }
        }

        fn al_dia(&mut self, e: &Estado) -> windows::core::Result<()> {
            // Hasta que suene algo por primera vez, Windows no enseña nada; luego
            // queda la última pista (parada), para poder darle a Reproducir.
            if !self.activo {
                if e.ruta.is_none() || e.reproduccion == Reproduccion::Detenido {
                    return Ok(());
                }
                self.smtc.SetIsEnabled(true)?;
                self.activo = true;
            }
            if let Some(ruta) = &e.ruta {
                self.al_dia_pista(ruta)?;
            }
            // Estado de la reproducción.
            if self.reproduccion != Some(e.reproduccion) {
                self.smtc.SetPlaybackStatus(match e.reproduccion {
                    Reproduccion::Reproduciendo => MediaPlaybackStatus::Playing,
                    Reproduccion::Pausado => MediaPlaybackStatus::Paused,
                    Reproduccion::Detenido => MediaPlaybackStatus::Stopped,
                })?;
                self.reproduccion = Some(e.reproduccion);
                self.reloj = None;
            }
            // Posición: al cambiar algo, si se apartó (se buscó) y cada segundo mientras suena.
            let pos = if e.reproduccion == Reproduccion::Detenido { 0.0 } else { e.posicion };
            let renovar = match self.reloj {
                None => true,
                Some((p, cuando)) => {
                    let esperada = if e.reproduccion == Reproduccion::Reproduciendo { p + cuando.elapsed().as_secs_f64() } else { p };
                    (pos - esperada).abs() > DESFASE_S || (e.reproduccion == Reproduccion::Reproduciendo && cuando.elapsed() >= RELOJ)
                }
            };
            if renovar || self.duracion != e.duracion {
                self.poner_reloj(pos, e.duracion)?;
            }
            Ok(())
        }

        /// Pista nueva: ficha y carátula.
        fn al_dia_pista(&mut self, ruta: &str) -> windows::core::Result<()> {
            if self.pista.as_deref() == Some(ruta) {
                return Ok(());
            }
            let (ficha, caratula) = super::ficha_de(&self.app, ruta);
            self.poner_ficha(&ficha, caratula)?;
            self.pista = Some(ruta.to_string());
            self.reloj = None;
            Ok(())
        }

        fn poner_ficha(&self, f: &Ficha, caratula: Option<Vec<u8>>) -> windows::core::Result<()> {
            let d = self.smtc.DisplayUpdater()?;
            d.ClearAll()?;
            d.SetType(MediaPlaybackType::Music)?;
            let m = d.MusicProperties()?;
            m.SetTitle(&HSTRING::from(f.titulo.as_str()))?;
            m.SetArtist(&HSTRING::from(f.artista.as_str()))?;
            m.SetAlbumTitle(&HSTRING::from(f.album.as_str()))?;
            m.SetAlbumArtist(&HSTRING::from(f.artista_album.as_str()))?;
            if let Some(n) = f.numero {
                m.SetTrackNumber(n)?;
            }
            match caratula.map(|c| miniatura(&c)) {
                Some(Ok(r)) => d.SetThumbnail(&r)?,
                Some(Err(err)) => eprintln!("controles multimedia: carátula: {err}"),
                None => {}
            }
            d.Update()
        }

        fn poner_reloj(&mut self, pos: f64, duracion: Option<f64>) -> windows::core::Result<()> {
            let fin = duracion.unwrap_or(0.0).max(0.0);
            let t = SystemMediaTransportControlsTimelineProperties::new()?;
            t.SetStartTime(tiempo(0.0))?;
            t.SetEndTime(tiempo(fin))?;
            t.SetMinSeekTime(tiempo(0.0))?;
            t.SetMaxSeekTime(tiempo(fin))?;
            t.SetPosition(tiempo(pos.min(if fin > 0.0 { fin } else { pos })))?;
            self.smtc.UpdateTimelineProperties(&t)?;
            self.reloj = Some((pos, Instant::now()));
            self.duracion = duracion;
            Ok(())
        }
    }

    /// La carátula como la quiere Windows.
    fn miniatura(datos: &[u8]) -> windows::core::Result<RandomAccessStreamReference> {
        let flujo = InMemoryRandomAccessStream::new()?;
        let escritor = DataWriter::CreateDataWriter(&flujo)?;
        escritor.WriteBytes(datos)?;
        escritor.StoreAsync()?.get()?;
        escritor.FlushAsync()?.get()?;
        // Sin soltarlo, al destruirse el escritor cerraría el flujo.
        escritor.DetachStream()?;
        flujo.Seek(0)?;
        RandomAccessStreamReference::CreateFromStream(&flujo.cast::<windows::Storage::Streams::IRandomAccessStream>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::motor::Reproduccion as E;

    #[test]
    fn botones_segun_el_estado() {
        assert_eq!(orden_para(Boton::Reproducir, E::Pausado), Orden::Continuar);
        assert_eq!(orden_para(Boton::Reproducir, E::Detenido), Orden::PedirALaInterfaz);
        assert_eq!(orden_para(Boton::Reproducir, E::Reproduciendo), Orden::Nada);
        assert_eq!(orden_para(Boton::Pausa, E::Reproduciendo), Orden::Pausar);
        assert_eq!(orden_para(Boton::Pausa, E::Pausado), Orden::Nada);
        assert_eq!(orden_para(Boton::Parar, E::Pausado), Orden::Detener);
        assert_eq!(orden_para(Boton::Siguiente, E::Pausado), Orden::Siguiente);
        assert_eq!(orden_para(Boton::Anterior, E::Reproduciendo), Orden::Anterior);
        assert_eq!(orden_para(Boton::Siguiente, E::Detenido), Orden::Nada);
    }
}
