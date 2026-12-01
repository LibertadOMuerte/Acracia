//! Arranque con el sistema y bandeja (§6.2).
//!
//! - «Iniciar con Windows»: un valor en `HKCU\...\CurrentVersion\Run` que
//!   lanza este mismo .exe con `--bandeja`. El valor del registro es la
//!   verdad (si se quita desde el Administrador de tareas, aquí sale
//!   apagado). En Linux, un `.desktop` en `~/.config/autostart`.
//! - Con `--bandeja` la ventana no se muestra: el programa queda en la
//!   bandeja del sistema, listo para mover la EQ (sobre todo en modo
//!   SISTEMA, donde la aplica Equalizer APO a todo Windows).
//! - «Al cerrar, seguir en la bandeja»: la X oculta la ventana en vez de
//!   salir. Para salir de verdad, «Salir» en el menú del icono.
//! - Una sola instancia: abrir el programa otra vez muestra la ventana de
//!   la que ya está en marcha (dos motores pelearían por el DAC, el puerto
//!   del renderer y los archivos de APO).

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};

use crate::{bib, App, R};

/// Argumento con el que se lanza al iniciar la sesión.
pub const ARGUMENTO: &str = "--bandeja";
/// Nombre del valor en el registro (o del `.desktop`). Se queda con el nombre
/// antiguo a propósito: cambiarlo dejaría huérfana la entrada de quien ya lo
/// tenga activado. Lo que se ve en Windows es el nombre del programa (Acracia).
const NOMBRE: &str = "Reproductor HiFi";
/// Clave de los ajustes en la biblioteca.
const CLAVE: &str = "arranque";

static CERRAR_A_BANDEJA: AtomicBool = AtomicBool::new(false);
static ARRANCO_EN_BANDEJA: AtomicBool = AtomicBool::new(false);

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Ajustes {
    pub cerrar_a_bandeja: bool,
}

#[derive(Serialize, Debug)]
pub struct Estado {
    /// El sistema permite el arranque automático (Windows o Linux).
    disponible: bool,
    iniciar_con_sistema: bool,
    /// Está en la lista de inicio pero desactivado desde el Administrador
    /// de tareas (Windows lo marca aparte, en `StartupApproved`).
    desactivado_por_windows: bool,
    /// El registro apunta a otro .exe (otra compilación u otra carpeta).
    otra_ruta: Option<String>,
    cerrar_a_bandeja: bool,
    /// Este arranque fue con `--bandeja`.
    arranco_en_bandeja: bool,
    /// Error al leer o escribir el arranque automático.
    error: Option<String>,
}

pub fn arranca_en_bandeja() -> bool {
    std::env::args().skip(1).any(|a| a == ARGUMENTO)
}

pub fn cerrar_a_bandeja() -> bool {
    CERRAR_A_BANDEJA.load(Ordering::Relaxed)
}

/// Lee los ajustes guardados. Se llama en `setup`.
pub fn al_arrancar(b: &crate::biblioteca::Biblioteca) {
    let a: Ajustes = b.ajuste(CLAVE).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    CERRAR_A_BANDEJA.store(a.cerrar_a_bandeja, Ordering::Relaxed);
    ARRANCO_EN_BANDEJA.store(arranca_en_bandeja(), Ordering::Relaxed);
}

/// Muestra la ventana principal (desde la bandeja o desde otra instancia).
pub fn mostrar(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Casillas del menú de la bandeja que reflejan el estado de la interfaz
/// (ecualizador encendido y modo EXCLUSIVO/SISTEMA). La interfaz es la que
/// manda: el menú solo le pide el cambio (evento `bandeja`) y ella lo hace por
/// el mismo camino que sus botones, con los avisos de volumen; luego informa
/// del estado con `bandeja_estado`.
pub struct Bandeja {
    eq: tauri::menu::CheckMenuItem<tauri::Wry>,
    exclusivo: tauri::menu::CheckMenuItem<tauri::Wry>,
    sistema: tauri::menu::CheckMenuItem<tauri::Wry>,
    /// Último estado que informó la interfaz: (EQ encendida, modo sistema).
    visto: std::sync::Mutex<(bool, bool)>,
}

impl Bandeja {
    fn pintar(&self) {
        let (eq, sistema) = self.visto.lock().map(|v| *v).unwrap_or_default();
        let _ = self.eq.set_checked(eq);
        let _ = self.exclusivo.set_checked(!sistema);
        let _ = self.sistema.set_checked(sistema);
    }
}

/// Icono de la bandeja: clic izquierdo abre la ventana; menú con «Abrir»,
/// el ecualizador, el modo EXCLUSIVO/SISTEMA y «Salir».
pub fn crear_bandeja(app: &AppHandle) -> tauri::Result<()> {
    use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use tauri::Emitter;

    let abrir = MenuItem::with_id(app, "abrir", "Abrir Acracia", true, None::<&str>)?;
    let eq = CheckMenuItem::with_id(app, "eq", "Ecualizador", true, false, None::<&str>)?;
    let exclusivo = CheckMenuItem::with_id(app, "exclusivo", "Modo exclusivo", true, true, None::<&str>)?;
    let sistema = CheckMenuItem::with_id(app, "sistema", "Modo sistema", true, false, None::<&str>)?;
    let salir = MenuItem::with_id(app, "salir", "Salir", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &abrir,
            &PredefinedMenuItem::separator(app)?,
            &eq,
            &PredefinedMenuItem::separator(app)?,
            &exclusivo,
            &sistema,
            &PredefinedMenuItem::separator(app)?,
            &salir,
        ],
    )?;
    app.manage(Bandeja { eq, exclusivo, sistema, visto: std::sync::Mutex::new((false, false)) });
    let mut b = TrayIconBuilder::with_id("principal")
        .tooltip("Acracia")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id.as_ref() {
            "abrir" => mostrar(app),
            "salir" => app.exit(0),
            id @ ("eq" | "exclusivo" | "sistema") => {
                // Windows marca/desmarca la casilla al pulsarla: se deja como
                // estaba hasta que la interfaz diga cómo ha quedado (si pide
                // confirmación y se cancela, no cambia nada).
                if let Some(b) = app.try_state::<Bandeja>() {
                    b.pintar();
                }
                if app.emit_to("main", "bandeja", id).is_err() {
                    mostrar(app);
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|icono, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                mostrar(icono.app_handle());
            }
        });
    if let Some(i) = app.default_window_icon() {
        b = b.icon(i.clone());
    }
    b.build(app)?;
    Ok(())
}

/// La interfaz informa del estado para las casillas del menú de la bandeja.
#[tauri::command]
pub fn bandeja_estado(app: AppHandle, eq: bool, sistema: bool) {
    if let Some(b) = app.try_state::<Bandeja>() {
        if let Ok(mut v) = b.visto.lock() {
            *v = (eq, sistema);
        }
        b.pintar();
    }
}

/// Muestra la ventana (la interfaz la pide cuando una orden de la bandeja
/// necesita confirmación, p. ej. el aviso de volumen).
#[tauri::command]
pub fn bandeja_mostrar(app: AppHandle) {
    mostrar(&app);
}

fn estado_actual() -> Estado {
    let mut e = Estado {
        disponible: sistema::DISPONIBLE,
        iniciar_con_sistema: false,
        desactivado_por_windows: false,
        otra_ruta: None,
        cerrar_a_bandeja: cerrar_a_bandeja(),
        arranco_en_bandeja: ARRANCO_EN_BANDEJA.load(Ordering::Relaxed),
        error: None,
    };
    if !e.disponible {
        return e;
    }
    match sistema::leer() {
        Ok(Some(r)) => {
            e.desactivado_por_windows = r.desactivado;
            e.iniciar_con_sistema = !r.desactivado;
            let propia = std::env::current_exe().ok();
            if !propia.as_deref().is_some_and(|p| misma_ruta(p, &r.programa)) {
                e.otra_ruta = Some(r.programa);
            }
        }
        Ok(None) => {}
        Err(err) => e.error = Some(err),
    }
    e
}

/// Compara la ruta del registro con la del .exe en marcha (en Windows sin
/// distinguir mayúsculas).
fn misma_ruta(propia: &std::path::Path, registrada: &str) -> bool {
    let a = propia.to_string_lossy();
    if cfg!(windows) {
        a.to_lowercase() == registrada.to_lowercase()
    } else {
        a == registrada
    }
}

/// Saca la ruta del programa de una línea de órdenes (`"C:\..\x.exe" --bandeja`).
fn programa_de(linea: &str) -> String {
    let l = linea.trim();
    if let Some(r) = l.strip_prefix('"') {
        r.split('"').next().unwrap_or("").to_string()
    } else {
        l.split_whitespace().next().unwrap_or("").to_string()
    }
}

fn linea_de_ordenes() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("No se sabe dónde está el programa: {e}"))?;
    Ok(format!("\"{}\" {ARGUMENTO}", exe.display()))
}

#[tauri::command]
pub fn arranque_estado() -> Estado {
    estado_actual()
}

#[tauri::command]
pub fn arranque_definir(
    app: State<'_, App>,
    iniciar_con_sistema: Option<bool>,
    cerrar_a_bandeja: Option<bool>,
) -> R<Estado> {
    if let Some(si) = iniciar_con_sistema {
        if !sistema::DISPONIBLE {
            return Err("El arranque automático no está disponible en este sistema".into());
        }
        if si {
            sistema::activar(&linea_de_ordenes()?)?;
        } else {
            sistema::desactivar()?;
        }
    }
    if let Some(c) = cerrar_a_bandeja {
        CERRAR_A_BANDEJA.store(c, Ordering::Relaxed);
        let a = Ajustes { cerrar_a_bandeja: c };
        bib(&app).poner_ajuste(CLAVE, &serde_json::to_string(&a).map_err(|e| e.to_string())?)?;
    }
    Ok(estado_actual())
}

/// Lo que hay registrado para el arranque.
#[allow(dead_code)]
struct Registrado {
    programa: String,
    desactivado: bool,
}

#[cfg(windows)]
mod sistema {
    use super::{programa_de, Registrado, NOMBRE};
    use std::ffi::c_void;

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_BINARY, REG_OPTION_NON_VOLATILE, REG_ROUTINE_FLAGS, REG_SZ, REG_VALUE_TYPE, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
    };

    pub const DISPONIBLE: bool = true;
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Donde el Administrador de tareas guarda «Deshabilitado» (primer byte
    /// impar = deshabilitado). Si no hay valor, cuenta como habilitado.
    const APROBADO: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

    fn ancho(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn texto_error(que: &str, e: WIN32_ERROR) -> String {
        format!("{que}: {}", windows::core::Error::from(e.to_hresult()).message())
    }

    fn leer_valor(clave: &str, tipos: REG_ROUTINE_FLAGS) -> Result<Option<Vec<u8>>, String> {
        let k = ancho(clave);
        let v = ancho(NOMBRE);
        unsafe {
            let mut tam: u32 = 0;
            let r = RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), tipos, None, None, Some(&mut tam));
            if r == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            if r.is_err() {
                return Err(texto_error("No se pudo leer el registro", r));
            }
            let mut buf = vec![0u8; tam as usize + 4];
            let mut tam = buf.len() as u32;
            let r = RegGetValueW(
                HKEY_CURRENT_USER,
                PCWSTR(k.as_ptr()),
                PCWSTR(v.as_ptr()),
                tipos,
                None,
                Some(buf.as_mut_ptr() as *mut c_void),
                Some(&mut tam),
            );
            if r.is_err() {
                return Err(texto_error("No se pudo leer el registro", r));
            }
            buf.truncate(tam as usize);
            Ok(Some(buf))
        }
    }

    pub fn leer() -> Result<Option<Registrado>, String> {
        let Some(b) = leer_valor(RUN, RRF_RT_REG_SZ)? else {
            return Ok(None);
        };
        let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let linea = String::from_utf16_lossy(&u).trim_end_matches('\0').to_string();
        let desactivado = leer_valor(APROBADO, RRF_RT_REG_BINARY)
            .ok()
            .flatten()
            .and_then(|b| b.first().copied())
            .is_some_and(|x| x & 1 == 1);
        Ok(Some(Registrado { programa: programa_de(&linea), desactivado }))
    }

    /// Clave del registro abierta; se cierra sola al soltarla (también si
    /// algo sale antes con `?`). Así el `unsafe` de cerrar está en un sitio.
    struct Clave(HKEY);

    impl Drop for Clave {
        fn drop(&mut self) {
            // SAFETY: la abrió `abrir` con RegCreateKeyExW y solo se cierra aquí, una vez.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    impl Clave {
        fn borrar_valor(&self, nombre: &[u16]) -> WIN32_ERROR {
            // SAFETY: clave abierta y nombre terminado en 0 (`ancho`) que vive durante la llamada.
            unsafe { RegDeleteValueW(self.0, PCWSTR(nombre.as_ptr())) }
        }

        fn poner_valor(&self, nombre: &[u16], tipo: REG_VALUE_TYPE, datos: &[u8]) -> WIN32_ERROR {
            // SAFETY: como arriba; los datos son un slice que vive durante la llamada.
            unsafe { RegSetValueExW(self.0, PCWSTR(nombre.as_ptr()), None, tipo, Some(datos)) }
        }
    }

    fn abrir(clave: &str) -> Result<Clave, String> {
        let k = ancho(clave);
        let mut h = HKEY::default();
        let r = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(k.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut h,
                None,
            )
        };
        if r.is_err() {
            return Err(texto_error("No se pudo abrir la lista de inicio de Windows", r));
        }
        Ok(Clave(h))
    }

    fn borrar(clave: &str) -> Result<(), String> {
        let r = abrir(clave)?.borrar_valor(&ancho(NOMBRE));
        if r.is_err() && r != ERROR_FILE_NOT_FOUND {
            return Err(texto_error("No se pudo quitar el programa del inicio de Windows", r));
        }
        Ok(())
    }

    pub fn activar(linea: &str) -> Result<(), String> {
        let v = ancho(NOMBRE);
        let datos: Vec<u8> = ancho(linea).iter().flat_map(|c| c.to_le_bytes()).collect();
        let r = abrir(RUN)?.poner_valor(&v, REG_SZ, &datos);
        if r.is_err() {
            return Err(texto_error("No se pudo añadir el programa al inicio de Windows", r));
        }
        // Si se había deshabilitado en el Administrador de tareas, se marca
        // como habilitado (sin valor = habilitado).
        let h = abrir(APROBADO)?;
        let r = h.borrar_valor(&v);
        if r.is_err() && r != ERROR_FILE_NOT_FOUND {
            // Último recurso: escribir «habilitado» a mano.
            let habilitado = [2u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            let _ = h.poner_valor(&v, REG_BINARY, &habilitado);
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn marcar_para_prueba(primer_byte: u8) {
        let d = [primer_byte, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let _ = abrir(APROBADO).unwrap().poner_valor(&ancho(NOMBRE), REG_BINARY, &d);
    }

    pub fn desactivar() -> Result<(), String> {
        borrar(RUN)?;
        let _ = borrar(APROBADO);
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod sistema {
    //! Linux: `~/.config/autostart/reproductor-hifi.desktop` (XDG).
    use super::{programa_de, Registrado, NOMBRE};
    use std::path::PathBuf;

    pub const DISPONIBLE: bool = true;

    fn ruta() -> Result<PathBuf, String> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .ok_or("No se encuentra la carpeta de configuración")?;
        Ok(base.join("autostart").join("reproductor-hifi.desktop"))
    }

    pub fn leer() -> Result<Option<Registrado>, String> {
        let r = ruta()?;
        let Ok(t) = std::fs::read_to_string(&r) else { return Ok(None) };
        let linea = t.lines().find_map(|l| l.strip_prefix("Exec=")).unwrap_or("");
        let desactivado = t.lines().any(|l| l.trim() == "Hidden=true" || l.trim() == "X-GNOME-Autostart-enabled=false");
        Ok(Some(Registrado { programa: programa_de(linea), desactivado }))
    }

    pub fn activar(linea: &str) -> Result<(), String> {
        let r = ruta()?;
        if let Some(d) = r.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let t = format!("[Desktop Entry]\nType=Application\nName={NOMBRE}\nExec={linea}\nTerminal=false\n");
        std::fs::write(&r, t).map_err(|e| format!("No se pudo escribir {}: {e}", r.display()))
    }

    pub fn desactivar() -> Result<(), String> {
        match std::fs::remove_file(ruta()?) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod sistema {
    use super::Registrado;
    pub const DISPONIBLE: bool = false;
    pub fn leer() -> Result<Option<Registrado>, String> {
        Ok(None)
    }
    pub fn activar(_: &str) -> Result<(), String> {
        Err("No disponible".into())
    }
    pub fn desactivar() -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn programa_de_linea() {
        assert_eq!(programa_de(r#""C:\Program Files\Rep HiFi\r.exe" --bandeja"#), r"C:\Program Files\Rep HiFi\r.exe");
        assert_eq!(programa_de(r"C:\r.exe --bandeja"), r"C:\r.exe");
        assert_eq!(programa_de(""), "");
    }

    /// Escribe de verdad en la lista de inicio del usuario: solo a mano
    /// (`--ignored`), en Wine o en una máquina de pruebas.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn registro_ida_y_vuelta() {
        let linea = linea_de_ordenes().unwrap();
        sistema::desactivar().unwrap();
        assert!(sistema::leer().unwrap().is_none());
        sistema::activar(&linea).unwrap();
        let r = sistema::leer().unwrap().expect("registrado");
        assert!(!r.desactivado);
        let e = estado_actual();
        assert!(e.iniciar_con_sistema && e.otra_ruta.is_none(), "{e:?}");
        // Deshabilitado desde el Administrador de tareas.
        sistema::marcar_para_prueba(3);
        let e = estado_actual();
        assert!(!e.iniciar_con_sistema && e.desactivado_por_windows, "{e:?}");
        // Activarlo aquí lo vuelve a habilitar.
        sistema::activar(&linea).unwrap();
        assert!(estado_actual().iniciar_con_sistema);
        sistema::desactivar().unwrap();
        assert!(sistema::leer().unwrap().is_none());
        assert!(!estado_actual().iniciar_con_sistema);
    }

    #[test]
    fn ajustes_por_defecto() {
        let a: Ajustes = serde_json::from_str("{}").unwrap();
        assert!(!a.cerrar_a_bandeja);
    }
}
