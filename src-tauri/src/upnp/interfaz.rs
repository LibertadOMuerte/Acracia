//! Comandos de Tauri del renderer UPnP y su arranque con la aplicación.

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use super::control::{Entorno, Resumen};
use super::cortafuegos::{self, Cortafuegos};
use super::Renderer;
use crate::audio::volumen::{self, Cambio, Volumen};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Ajustes {
    pub activo: bool,
    /// Nombre con el que aparece en las apps (vacío: el predeterminado).
    #[serde(default)]
    pub nombre: String,
}

#[derive(Default)]
pub struct EstadoUpnp {
    renderer: Mutex<Option<Renderer>>,
    error: Mutex<Option<String>>,
    /// Se está encendiendo o apagando.
    ocupado: Mutex<bool>,
    portada: Mutex<Option<(String, String)>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Vista {
    pub activo: bool,
    pub encendido: bool,
    pub ocupado: bool,
    pub nombre: String,
    pub nombre_predeterminado: String,
    pub puerto: Option<u16>,
    pub direcciones: Vec<String>,
    pub error: Option<String>,
    pub renderer: Option<Resumen>,
}

struct EntornoApp(AppHandle);

impl EntornoApp {
    fn salida(&self) -> (String, Option<String>) {
        let app = self.0.state::<crate::App>();
        app.salida_y_enlace()
    }
}

impl Entorno for EntornoApp {
    fn volumen(&self) -> Volumen {
        let (d, enlace) = self.salida();
        volumen::estado(&d, enlace.as_deref())
    }

    fn cambiar_volumen(&self, cambio: Cambio) -> Result<Volumen, String> {
        let (d, enlace) = self.salida();
        volumen::cambiar(&d, enlace.as_deref(), cambio)
    }
}

pub fn nombre_predeterminado() -> String {
    let equipo = std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    match equipo {
        Some(e) => format!("Acracia ({e})"),
        None => "Acracia".into(),
    }
}

fn leer_ajustes(app: &AppHandle) -> Ajustes {
    let a = app.state::<crate::App>();
    let b = crate::bib(&a);
    crate::ajuste_json(&b, "upnp")
}

fn guardar_ajustes(app: &AppHandle, aj: &Ajustes) -> Result<(), String> {
    let a = app.state::<crate::App>();
    let b = crate::bib(&a);
    crate::poner_ajuste_json(&b, "upnp", aj)
}

/// UUID del renderer: se guarda para que las apps lo reconozcan como el
/// mismo aparato de una vez para otra.
fn uuid(app: &AppHandle) -> String {
    let a = app.state::<crate::App>();
    let b = crate::bib(&a);
    if let Some(u) = b.ajuste("upnp_uuid").filter(|u| u.len() == 36) {
        return u;
    }
    let u = super::uuid_aleatorio();
    let _ = b.poner_ajuste("upnp_uuid", &u);
    u
}

fn encender(app: &AppHandle, aj: &Ajustes) {
    let estado = app.state::<EstadoUpnp>();
    let nombre = if aj.nombre.trim().is_empty() { nombre_predeterminado() } else { aj.nombre.trim().to_string() };
    let motor = app.state::<crate::App>().motor.manejador();
    let entorno: Arc<dyn Entorno> = Arc::new(EntornoApp(app.clone()));
    let r = Renderer::iniciar(nombre, uuid(app), super::PUERTO_PREFERIDO, motor, entorno);
    match r {
        Ok(r) => {
            if let Ok(mut g) = estado.renderer.lock() {
                *g = Some(r);
            }
            if let Ok(mut e) = estado.error.lock() {
                *e = None;
            }
        }
        Err(e) => {
            eprintln!("renderer UPnP: {e}");
            if let Ok(mut g) = estado.error.lock() {
                *g = Some(e);
            }
        }
    }
}

fn apagar(app: &AppHandle) {
    let estado = app.state::<EstadoUpnp>();
    let r = estado.renderer.lock().ok().and_then(|mut g| g.take());
    if let Some(r) = r {
        r.detener();
    }
}

/// Al arrancar la aplicación: se registra el estado y, si estaba
/// encendido, se enciende (en otro hilo: no retrasa la ventana).
pub fn iniciar(app: &AppHandle) {
    app.manage(EstadoUpnp::default());
    let aj = leer_ajustes(app);
    if aj.activo {
        let app = app.clone();
        let _ = std::thread::Builder::new().name("upnp-arranque".into()).spawn(move || encender(&app, &aj));
    }
}

/// Al salir de la aplicación: se despide de la red y borra los temporales.
pub fn al_salir(app: &AppHandle) {
    if app.try_state::<EstadoUpnp>().is_some() {
        apagar(app);
    }
}

fn vista(app: &AppHandle) -> Vista {
    let aj = leer_ajustes(app);
    let estado = app.state::<EstadoUpnp>();
    let g = estado.renderer.lock().ok();
    let r = g.as_ref().and_then(|g| g.as_ref());
    Vista {
        activo: aj.activo,
        encendido: r.is_some(),
        ocupado: estado.ocupado.lock().map(|o| *o).unwrap_or(false),
        nombre: r.map(|r| r.nombre.clone()).unwrap_or_else(|| if aj.nombre.trim().is_empty() { nombre_predeterminado() } else { aj.nombre.clone() }),
        nombre_predeterminado: nombre_predeterminado(),
        puerto: r.map(|r| r.puerto),
        direcciones: r.map(|r| super::direcciones(r.puerto)).unwrap_or_default(),
        error: estado.error.lock().ok().and_then(|e| e.clone()),
        renderer: r.map(|r| r.resumen()),
    }
}

#[tauri::command]
pub async fn upnp_estado(app: AppHandle) -> Vista {
    tauri::async_runtime::spawn_blocking(move || vista(&app)).await.unwrap_or_else(|_| Vista {
        activo: false,
        encendido: false,
        ocupado: false,
        nombre: String::new(),
        nombre_predeterminado: String::new(),
        puerto: None,
        direcciones: Vec::new(),
        error: Some("Error interno".into()),
        renderer: None,
    })
}

/// Enciende o apaga el renderer y cambia su nombre (con el nombre nuevo se
/// reinicia, para que las apps lo vean).
#[tauri::command]
pub async fn upnp_definir(app: AppHandle, activo: bool, nombre: Option<String>) -> Result<Vista, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let estado = app.state::<EstadoUpnp>();
        {
            let mut o = estado.ocupado.lock().map_err(|_| "bloqueado")?;
            if *o {
                return Err("El renderer se está encendiendo o apagando; espera un momento.".to_string());
            }
            *o = true;
        }
        let mut aj = leer_ajustes(&app);
        aj.activo = activo;
        if let Some(n) = nombre {
            aj.nombre = n.trim().chars().take(60).collect();
        }
        let r = guardar_ajustes(&app, &aj);
        apagar(&app);
        if let Ok(mut e) = estado.error.lock() {
            *e = None;
        }
        if activo {
            encender(&app, &aj);
        }
        if let Ok(mut o) = estado.ocupado.lock() {
            *o = false;
        }
        r.map(|_| vista(&app))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Portada de lo que suena por el renderer, como `data:` (la ventana no
/// carga imágenes de fuera). Solo la de la pista actual.
#[tauri::command]
pub async fn upnp_portada(app: AppHandle, url: String) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let estado = app.state::<EstadoUpnp>();
        if let Some((u, d)) = estado.portada.lock().ok().and_then(|g| g.clone()) {
            if u == url {
                return Some(d);
            }
        }
        let actual = estado.renderer.lock().ok().and_then(|g| g.as_ref().map(|r| r.resumen())).and_then(|r| r.portada);
        if actual.as_deref() != Some(url.as_str()) || !(url.starts_with("http://") || url.starts_with("https://")) {
            return None;
        }
        let (bytes, tipo) = crate::audio::flujo::bajar_pequeno(&url, 8 << 20).ok()?;
        use base64::Engine as _;
        let tipo = if tipo.starts_with("image/") { tipo } else { "image/jpeg".into() };
        let d = format!("data:{tipo};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
        if let Ok(mut g) = estado.portada.lock() {
            *g = Some((url, d.clone()));
        }
        Some(d)
    })
    .await
    .ok()
    .flatten()
}

#[tauri::command]
pub async fn upnp_cortafuegos() -> Cortafuegos {
    tauri::async_runtime::spawn_blocking(cortafuegos::comprobar).await.unwrap_or_default()
}

#[tauri::command]
pub async fn upnp_permitir_cortafuegos(publicas: bool) -> Result<Cortafuegos, String> {
    tauri::async_runtime::spawn_blocking(move || cortafuegos::permitir(publicas)).await.map_err(|e| e.to_string())?
}
