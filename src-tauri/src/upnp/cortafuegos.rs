//! Firewall de Windows: los puntos de control tienen que poder llegar al
//! renderer (UDP 1900 para el descubrimiento y el puerto HTTP). Se comprueba
//! si hay una regla de entrada para este programa y, si el usuario lo pide,
//! se crea (con el aviso de UAC de Windows).

use serde::Serialize;

pub const NOMBRE_REGLA: &str = "Reproductor HiFi (UPnP)";

#[derive(Debug, Clone, Default, Serialize)]
pub struct Red {
    pub nombre: String,
    /// «Private», «Public» o «DomainAuthenticated».
    pub categoria: String,
    pub interfaz: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Cortafuegos {
    /// Solo en Windows.
    pub aplica: bool,
    /// Perfiles («Private», «Public», «Domain», «Any») con una regla de
    /// entrada activa que permite este programa.
    pub permitidos: Vec<String>,
    /// Perfiles con una regla de entrada activa que lo bloquea (la que crea
    /// Windows si se pulsó «Cancelar» en su aviso).
    pub bloqueados: Vec<String>,
    /// Redes conectadas ahora.
    pub redes: Vec<Red>,
    /// Las redes conectadas tienen el paso libre (resumen de lo anterior).
    pub ok: bool,
    pub detalle: Option<String>,
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const SIN_VENTANA: u32 = 0x0800_0000;

    fn exe() -> Result<String, String> {
        std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).map_err(|e| e.to_string())
    }

    fn comillas(s: &str) -> String {
        format!("'{}'", s.replace('\'', "''"))
    }

    fn codificar(script: &str) -> String {
        use base64::Engine as _;
        let utf16: Vec<u8> = script.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        base64::engine::general_purpose::STANDARD.encode(utf16)
    }

    fn powershell(script: &str) -> Result<std::process::Output, String> {
        Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &codificar(script)])
            .creation_flags(SIN_VENTANA)
            .output()
            .map_err(|e| format!("No se pudo ejecutar PowerShell: {e}"))
    }

    fn perfiles(texto: &str) -> Vec<String> {
        texto.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
    }

    pub fn comprobar() -> Cortafuegos {
        let exe = match exe() {
            Ok(e) => e,
            Err(e) => return Cortafuegos { aplica: true, detalle: Some(e), ..Default::default() },
        };
        let script = format!(
            "$ErrorActionPreference='SilentlyContinue'\n\
             $r = @(Get-NetFirewallApplicationFilter -Program {} | Get-NetFirewallRule | Where-Object {{ \"$($_.Direction)\" -eq 'Inbound' }} | ForEach-Object {{ [pscustomobject]@{{ n=$_.DisplayName; e=\"$($_.Enabled)\"; a=\"$($_.Action)\"; p=\"$($_.Profile)\" }} }})\n\
             $n = @(Get-NetConnectionProfile | ForEach-Object {{ [pscustomobject]@{{ n=$_.Name; c=\"$($_.NetworkCategory)\"; i=$_.InterfaceAlias }} }})\n\
             [pscustomobject]@{{ reglas=$r; redes=$n }} | ConvertTo-Json -Depth 4 -Compress",
            comillas(&exe)
        );
        let salida = match powershell(&script) {
            Ok(s) => s,
            Err(e) => return Cortafuegos { aplica: true, detalle: Some(e), ..Default::default() },
        };
        let texto = String::from_utf8_lossy(&salida.stdout);
        let v: serde_json::Value = match serde_json::from_str(texto.trim()) {
            Ok(v) => v,
            Err(_) => {
                return Cortafuegos {
                    aplica: true,
                    detalle: Some(format!("No se pudo leer la configuración del firewall: {}", String::from_utf8_lossy(&salida.stderr).trim())),
                    ..Default::default()
                }
            }
        };
        let lista = |x: &serde_json::Value| -> Vec<serde_json::Value> {
            match x {
                serde_json::Value::Array(a) => a.clone(),
                serde_json::Value::Null => Vec::new(),
                o => vec![o.clone()],
            }
        };
        let txt = |x: &serde_json::Value, k: &str| x.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let mut c = Cortafuegos { aplica: true, ..Default::default() };
        for r in lista(&v["reglas"]) {
            if txt(&r, "e") != "True" {
                continue;
            }
            let destino = if txt(&r, "a") == "Allow" { &mut c.permitidos } else { &mut c.bloqueados };
            for p in perfiles(&txt(&r, "p")) {
                if !destino.contains(&p) {
                    destino.push(p);
                }
            }
        }
        for r in lista(&v["redes"]) {
            c.redes.push(Red { nombre: txt(&r, "n"), categoria: txt(&r, "c"), interfaz: txt(&r, "i") });
        }
        let cubre = |lista: &[String], cat: &str| {
            let perfil = if cat == "DomainAuthenticated" { "Domain" } else { cat };
            lista.iter().any(|p| p == "Any" || p == perfil)
        };
        c.ok = !c.redes.is_empty() && c.redes.iter().all(|r| cubre(&c.permitidos, &r.categoria) && !cubre(&c.bloqueados, &r.categoria));
        c
    }

    pub fn permitir(publicas: bool) -> Result<Cortafuegos, String> {
        let exe = exe()?;
        let perfiles = if publicas { "Domain,Private,Public" } else { "Domain,Private" };
        let interior = format!(
            "$ErrorActionPreference='Stop'\n\
             $p = {exe}\n\
             Get-NetFirewallApplicationFilter -Program $p -ErrorAction SilentlyContinue | Get-NetFirewallRule | Where-Object {{ \"$($_.Direction)\" -eq 'Inbound' -and \"$($_.Action)\" -eq 'Block' }} | Remove-NetFirewallRule\n\
             Remove-NetFirewallRule -DisplayName {nombre} -ErrorAction SilentlyContinue\n\
             New-NetFirewallRule -DisplayName {nombre} -Description 'Renderer UPnP/OpenHome: descubrimiento (SSDP) y control desde apps como BubbleUPnP o mConnect.' -Direction Inbound -Action Allow -Program $p -Profile {perfiles} | Out-Null\n\
             exit 0",
            exe = comillas(&exe),
            nombre = comillas(NOMBRE_REGLA),
        );
        let exterior = format!(
            "$ErrorActionPreference='Stop'\n\
             try {{ $x = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-EncodedCommand','{}'; exit $x.ExitCode }} catch {{ exit 1223 }}",
            codificar(&interior)
        );
        let salida = powershell(&exterior)?;
        match salida.status.code() {
            Some(0) => Ok(comprobar()),
            Some(1223) => Err("Windows no dio permiso (se canceló el aviso de administrador).".into()),
            c => Err(format!("No se pudo crear la regla del firewall (código {}).", c.map_or("?".into(), |c| c.to_string()))),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn comprobar() -> Cortafuegos {
        Cortafuegos { aplica: false, ok: true, ..Default::default() }
    }

    pub fn permitir(_publicas: bool) -> Result<Cortafuegos, String> {
        Ok(comprobar())
    }
}

/// Estado del firewall para este programa (en Windows tarda uno o dos
/// segundos: PowerShell).
pub fn comprobar() -> Cortafuegos {
    imp::comprobar()
}

/// Crea la regla de entrada para este programa en las redes privadas y de
/// dominio (y públicas si `publicas`), quitando los bloqueos que Windows
/// creó si se canceló su aviso. Pide permiso de administrador.
pub fn permitir(publicas: bool) -> Result<Cortafuegos, String> {
    imp::permitir(publicas)
}
