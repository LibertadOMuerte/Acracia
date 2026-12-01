//! Equalizer APO instalado en Windows: dónde está su configuración y en qué
//! salidas está activo.
//!
//! Se lee del registro igual que lo hace el propio APO (`DeviceAPOInfo.cpp`
//! y `FilterEngine.cpp` de Equalizer APO 1.4):
//!
//! - `HKLM\SOFTWARE\EqualizerAPO`: `InstallPath` y `ConfigPath` (la carpeta
//!   con `config.txt`).
//! - `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\
//!   {GUID}\FxProperties`: APO está instalado en esa salida si alguno de los
//!   efectos (LFX/GFX/SFX/MFX/EFX, `{d04e05a6-…},1/2/5/6/7`) es su CLSID
//!   `{EACD2258-…}` (antes del mezclador) o `{EC1CC9CE-…}` (después). Con
//!   «Deshabilitar todas las mejoras» (`{1da5d803-…},5` ≠ 0) Windows no lo
//!   carga aunque esté instalado.
//!
//! Para probar sin Windows: `REPRODUCTOR_APO_SIMULADO=<carpeta>` simula un
//! APO instalado con esa carpeta de configuración y una salida «simulado».

use serde::Serialize;

pub const CLSID_ANTES: &str = "{EACD2258-FCAC-4FF4-B36D-419E924A6D79}";
pub const CLSID_DESPUES: &str = "{EC1CC9CE-FAED-4822-828A-82A81A6F018F}";
pub const DESCARGA: &str = "https://sourceforge.net/projects/equalizerapo/";

/// El instalador oficial de Equalizer APO (x64), en su página de SourceForge.
/// No se incluye en Acracia: se descarga al pedirlo y se comprueba que es
/// exactamente el oficial (mismo SHA-1 que publica SourceForge, f599c3a1…).
pub const INSTALADOR_URL: &str = "https://downloads.sourceforge.net/project/equalizerapo/1.4.2/EqualizerAPO-x64-1.4.2.exe";
pub const INSTALADOR_BYTES: usize = 11_980_366;
pub const INSTALADOR_SHA256: &str = "7403BE7427BBE1936A40DDED082829B6E217FC4F5990FEE5CBA501F0AE055AFA";

/// Una salida de Windows y si APO está en ella.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Extremo {
    /// Id de endpoint (`{0.0.0.00000000}.{guid}`), el de `wasapi:<id>`.
    pub id: String,
    /// `{guid}`: lo que se pone en `Device:` de APO.
    pub guid: String,
    pub nombre: String,
    pub con_apo: bool,
    /// «Deshabilitar todas las mejoras» marcado: APO no se carga.
    pub mejoras_desactivadas: bool,
    /// Frecuencia del formato compartido (la que verá APO), si se pudo leer.
    pub frecuencia: Option<u32>,
    pub predeterminado: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Apo {
    /// Solo Windows (o la simulación).
    pub aplica: bool,
    pub instalado: bool,
    pub version: Option<String>,
    pub ruta_instalacion: Option<String>,
    pub ruta_config: Option<String>,
    /// Salidas activas, con APO o sin él.
    pub extremos: Vec<Extremo>,
    /// Qué falló al leerlo, si algo.
    pub detalle: Option<String>,
    pub simulado: bool,
}

impl Apo {
    pub fn extremo(&self, id: &str) -> Option<&Extremo> {
        self.extremos.iter().find(|e| e.id == id)
    }
}

/// El `{guid}` de un id de endpoint de Windows.
pub fn guid_de(id: &str) -> Option<String> {
    let g = id.rsplit('.').next()?;
    (g.starts_with('{') && g.ends_with('}') && g.len() == 38).then(|| g.to_ascii_lowercase())
}

/// ¿Un valor de `FxProperties` es Equalizer APO?
pub fn es_apo(valor: &str) -> bool {
    let v = valor.to_ascii_uppercase();
    v.contains(CLSID_ANTES) || v.contains(CLSID_DESPUES)
}

fn simulado() -> Option<Apo> {
    let dir = std::env::var_os("REPRODUCTOR_APO_SIMULADO")?;
    let dir = std::path::PathBuf::from(dir);
    let _ = std::fs::create_dir_all(&dir);
    Some(Apo {
        aplica: true,
        instalado: true,
        version: Some("simulado".into()),
        ruta_instalacion: None,
        ruta_config: Some(dir.to_string_lossy().into_owned()),
        extremos: vec![Extremo {
            id: "simulado".into(),
            guid: "{00000000-0000-0000-0000-000000000000}".into(),
            nombre: "DAC simulado (pruebas)".into(),
            con_apo: true,
            mejoras_desactivadas: false,
            frecuencia: Some(48_000),
            predeterminado: true,
        }],
        detalle: None,
        simulado: true,
    })
}

/// Lee el estado de Equalizer APO.
pub fn detectar() -> Apo {
    if let Some(a) = simulado() {
        return a;
    }
    imp::detectar()
}

/// Abre el Device Selector de APO (pide administrador) para instalarlo en
/// una salida.
pub fn abrir_selector(apo: &Apo) -> Result<(), String> {
    imp::abrir_selector(apo)
}

/// Descarga el instalador oficial a la carpeta temporal y devuelve su ruta.
/// Comprueba el tamaño y que es un ejecutable; el SHA-256 lo comprueba
/// `instalar` antes de abrirlo.
pub fn descargar_instalador() -> Result<std::path::PathBuf, String> {
    use std::io::Read as _;
    let respuesta = crate::autoeq::agente()
        .get(INSTALADOR_URL)
        .timeout(std::time::Duration::from_secs(900))
        .call()
        .map_err(|e| format!("No se pudo descargar Equalizer APO: {e}"))?;
    let mut datos = Vec::with_capacity(INSTALADOR_BYTES);
    respuesta
        .into_reader()
        .take(INSTALADOR_BYTES as u64 + 1)
        .read_to_end(&mut datos)
        .map_err(|e| format!("La descarga de Equalizer APO se cortó: {e}"))?;
    if datos.len() != INSTALADOR_BYTES || !datos.starts_with(b"MZ") {
        return Err("La descarga no es el instalador oficial de Equalizer APO. Prueba otra vez más tarde.".into());
    }
    let ruta = std::env::temp_dir().join("Acracia-EqualizerAPO-x64-1.4.2.exe");
    std::fs::write(&ruta, &datos).map_err(|e| format!("No se pudo guardar el instalador: {e}"))?;
    Ok(ruta)
}

/// Descarga el instalador oficial y lo abre (pide administrador). Vuelve
/// cuando el instalador se cierra. El propio instalador muestra su licencia
/// (GPL) y, al final, el Device Selector para elegir las salidas.
pub fn instalar() -> Result<(), String> {
    imp::instalar()
}

/// Abre la carpeta de configuración en el Explorador.
pub fn abrir_carpeta(ruta: &str) -> Result<(), String> {
    imp::abrir_carpeta(ruta)
}

/// Da permiso de escritura a los usuarios en la carpeta de configuración
/// (lo que hace el instalador de APO), con el aviso de UAC.
pub fn dar_permiso(ruta: &str) -> Result<(), String> {
    imp::dar_permiso(ruta)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    use windows::core::PCWSTR;
    use windows::Win32::Media::Audio::IAudioClient;
    use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL};
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS, RRF_RT_REG_DWORD, RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ,
        RRF_SUBKEY_WOW6464KEY,
    };

    use crate::audio::salida::wasapi;

    const SIN_VENTANA: u32 = 0x0800_0000;
    const APP: &str = r"SOFTWARE\EqualizerAPO";
    const DESINSTALAR: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\EqualizerAPO";
    const RENDER: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render";
    const EFECTOS: [&str; 8] = [
        "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},1",
        "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},2",
        "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5",
        "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},6",
        "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7",
        "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},13",
        "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},14",
        "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},15",
    ];
    const SIN_MEJORAS: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";

    fn ancho(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn leer(clave: &str, valor: &str, tipos: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
        let k = ancho(clave);
        let v = ancho(valor);
        let flags = tipos | RRF_SUBKEY_WOW6464KEY;
        unsafe {
            let mut tam: u32 = 0;
            RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), flags, None, None, Some(&mut tam))
                .ok()
                .ok()?;
            let mut buf = vec![0u8; tam as usize + 4];
            let mut tam = buf.len() as u32;
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(k.as_ptr()),
                PCWSTR(v.as_ptr()),
                flags,
                None,
                Some(buf.as_mut_ptr() as *mut c_void),
                Some(&mut tam),
            )
            .ok()
            .ok()?;
            buf.truncate(tam as usize);
            Some(buf)
        }
    }

    fn texto(clave: &str, valor: &str) -> Option<String> {
        let b = leer(clave, valor, RRF_RT_REG_SZ | RRF_RT_REG_MULTI_SZ)?;
        let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        // Cadena múltiple: los nulos intermedios pasan a espacios.
        let s = String::from_utf16_lossy(&u).replace('\0', " ").trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    fn dword(clave: &str, valor: &str) -> Option<u32> {
        let b = leer(clave, valor, RRF_RT_REG_DWORD)?;
        Some(u32::from_le_bytes(b.get(..4)?.try_into().ok()?))
    }

    fn frecuencia_compartida(id: &str) -> Option<u32> {
        let d = wasapi::dispositivo(id).ok()?;
        unsafe {
            let cliente: IAudioClient = d.Activate(CLSCTX_ALL, None).ok()?;
            let p = cliente.GetMixFormat().ok()?;
            if p.is_null() {
                return None;
            }
            let hz = (*p).nSamplesPerSec;
            CoTaskMemFree(Some(p as *const _));
            Some(hz)
        }
    }

    pub fn detectar() -> Apo {
        wasapi::iniciar_com();
        let mut a = Apo { aplica: true, ..Default::default() };
        a.ruta_instalacion = texto(APP, "InstallPath");
        a.ruta_config = texto(APP, "ConfigPath")
            .or_else(|| a.ruta_instalacion.as_ref().map(|r| format!(r"{}\config", r.trim_end_matches('\\'))));
        a.version = texto(DESINSTALAR, "DisplayVersion");
        a.instalado = a.ruta_config.is_some();
        let predeterminado = wasapi::dispositivo("predeterminado").ok().and_then(|d| wasapi::id_de(&d));
        match wasapi::listar() {
            Ok(lista) => {
                for (id, nombre) in lista {
                    let Some(guid) = guid_de(&id) else { continue };
                    let fx = format!(r"{RENDER}\{guid}\FxProperties");
                    let con_apo = EFECTOS.iter().any(|v| texto(&fx, v).is_some_and(|t| es_apo(&t)));
                    let mejoras_desactivadas = dword(&fx, SIN_MEJORAS).is_some_and(|d| d != 0);
                    a.extremos.push(Extremo {
                        frecuencia: frecuencia_compartida(&id),
                        predeterminado: predeterminado.as_deref() == Some(id.as_str()),
                        id,
                        guid,
                        nombre,
                        con_apo,
                        mejoras_desactivadas,
                    });
                }
            }
            Err(e) => a.detalle = Some(format!("No se pudieron leer las salidas de Windows: {e}")),
        }
        a
    }

    fn comillas(s: &str) -> String {
        format!("'{}'", s.replace('\'', "''"))
    }

    fn powershell(script: &str) -> Result<std::process::Output, String> {
        use base64::Engine as _;
        let utf16: Vec<u8> = script.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        let codificado = base64::engine::general_purpose::STANDARD.encode(utf16);
        Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &codificado])
            .creation_flags(SIN_VENTANA)
            .output()
            .map_err(|e| format!("No se pudo ejecutar PowerShell: {e}"))
    }

    fn resultado(salida: std::process::Output, que: &str) -> Result<(), String> {
        if salida.status.success() {
            Ok(())
        } else {
            let e = String::from_utf8_lossy(&salida.stderr);
            let e = e.trim();
            if e.contains("canceled") || e.contains("cancelado") || e.contains("1223") {
                Err(format!("Se canceló el aviso de Windows: no se pudo {que}."))
            } else {
                Err(format!("No se pudo {que}: {e}"))
            }
        }
    }

    pub fn abrir_selector(apo: &Apo) -> Result<(), String> {
        let dir = apo.ruta_instalacion.as_deref().ok_or("Equalizer APO no está instalado.")?;
        let dir = std::path::Path::new(dir);
        let exe = ["DeviceSelector.exe", "Configurator.exe"]
            .iter()
            .map(|n| dir.join(n))
            .find(|p| p.exists())
            .ok_or_else(|| format!("No se encontró el Device Selector en {}", dir.display()))?;
        let script = format!(
            "$ErrorActionPreference='Stop'\nStart-Process -FilePath {} -Verb RunAs",
            comillas(&exe.to_string_lossy())
        );
        resultado(powershell(&script)?, "abrir el Device Selector")
    }

    pub fn instalar() -> Result<(), String> {
        if !cfg!(target_arch = "x86_64") {
            return Err(format!("Para este Windows, instala Equalizer APO a mano desde {DESCARGA}"));
        }
        let ruta = descargar_instalador()?;
        // Se comprueba que es el instalador oficial (SHA-256) y se abre con el
        // aviso de administrador; se espera a que se cierre.
        let script = format!(
            "$ErrorActionPreference='Stop'\n$f = {}\nif ((Get-FileHash -Algorithm SHA256 -LiteralPath $f).Hash -ne '{INSTALADOR_SHA256}') {{ exit 90 }}\n$p = Start-Process -FilePath $f -Verb RunAs -Wait -PassThru\nexit $p.ExitCode",
            comillas(&ruta.to_string_lossy())
        );
        let salida = powershell(&script);
        let _ = std::fs::remove_file(&ruta);
        let salida = salida?;
        match salida.status.code() {
            Some(0) => Ok(()),
            Some(90) => Err("La descarga no coincide con el instalador oficial. No se abrió.".into()),
            // NSIS: 1 = cancelado por el usuario, 2 = cancelado por el instalador
            Some(1) | Some(2) => Err("Se canceló la instalación.".into()),
            _ => resultado(salida, "instalar Equalizer APO"),
        }
    }

    pub fn abrir_carpeta(ruta: &str) -> Result<(), String> {
        Command::new("explorer.exe").arg(ruta).spawn().map(|_| ()).map_err(|e| e.to_string())
    }

    pub fn dar_permiso(ruta: &str) -> Result<(), String> {
        // Usuarios (S-1-5-32-545), modificar, heredado por archivos y
        // carpetas: lo mismo que concede el instalador de APO.
        let argumentos = format!("\"{}\" /grant *S-1-5-32-545:(OI)(CI)M", ruta.trim_end_matches('\\'));
        let script = format!(
            "$ErrorActionPreference='Stop'\n$p = Start-Process -FilePath 'icacls.exe' -ArgumentList {} -Verb RunAs -Wait -PassThru -WindowStyle Hidden\nexit $p.ExitCode",
            comillas(&argumentos)
        );
        resultado(powershell(&script)?, "dar permiso en la carpeta de Equalizer APO")
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn detectar() -> Apo {
        Apo {
            aplica: false,
            detalle: Some(
                "Equalizer APO solo existe en Windows. En Linux, el modo sistema irá con el filter-chain de PipeWire (pendiente, §8.2)."
                    .into(),
            ),
            ..Default::default()
        }
    }

    pub fn abrir_selector(_: &Apo) -> Result<(), String> {
        Err("Equalizer APO solo existe en Windows.".into())
    }

    pub fn instalar() -> Result<(), String> {
        Err("Equalizer APO solo existe en Windows.".into())
    }

    pub fn abrir_carpeta(ruta: &str) -> Result<(), String> {
        std::process::Command::new("xdg-open").arg(ruta).spawn().map(|_| ()).map_err(|e| e.to_string())
    }

    pub fn dar_permiso(_: &str) -> Result<(), String> {
        Err("Solo en Windows.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guid_de_un_endpoint() {
        assert_eq!(
            guid_de("{0.0.0.00000000}.{E6327CAD-DCEC-4949-AE8A-991E976A79D2}").as_deref(),
            Some("{e6327cad-dcec-4949-ae8a-991e976a79d2}")
        );
        assert_eq!(guid_de("predeterminado"), None);
        assert_eq!(guid_de("{0.0.0.00000000}.{corto}"), None);
    }

    /// Descarga de verdad el instalador (necesita red): `cargo test --lib descarga_el_instalador -- --ignored`.
    #[test]
    #[ignore]
    fn descarga_el_instalador_oficial() {
        let ruta = descargar_instalador().expect("descarga");
        let datos = std::fs::read(&ruta).unwrap();
        assert_eq!(datos.len(), INSTALADOR_BYTES);
        let _ = std::fs::remove_file(ruta);
    }

    #[test]
    fn reconoce_los_clsid_de_apo() {
        assert!(es_apo("{eacd2258-fcac-4ff4-b36d-419e924a6d79}"));
        assert!(es_apo("{EC1CC9CE-FAED-4822-828A-82A81A6F018F}"));
        assert!(es_apo("{62dc1a93-ae24-464c-a43e-452f824c4250} {EC1CC9CE-FAED-4822-828A-82A81A6F018F}"));
        assert!(!es_apo("{62dc1a93-ae24-464c-a43e-452f824c4250}"));
    }
}
