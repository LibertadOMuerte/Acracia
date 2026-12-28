//! Enumeración de salidas. Los identificadores indican el tipo de salida:
//! `hw:CARD=<id>,DEV=<n>` (ALSA exclusivo, estable entre arranques),
//! `alsa-compartido:default`, `wasapi:<id de endpoint>`,
//! `wasapi-compartido:<id>`, `asio:<nombre del driver en el registro>`.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Dispositivo {
    pub id: String,
    pub nombre: String,
    pub api: String,
    pub exclusivo: bool,
}

/// ¿La salida pasa por el mezclador del sistema (no exclusiva)? Ahí se
/// puede aplicar el atenuador del reproductor sin perder nada que no se
/// perdiera ya.
pub fn compartido(id: &str) -> bool {
    if id.starts_with("wasapi-compartido:") || id.starts_with("alsa-compartido:") {
        return true;
    }
    #[cfg(test)]
    if id.starts_with("archivo-compartido:") {
        return true;
    }
    #[cfg(all(windows, target_pointer_width = "64"))]
    if let Some(nombre) = id.strip_prefix("asio:") {
        return super::salida::asio::listar().iter().any(|d| d.nombre == nombre && d.compartido());
    }
    false
}

/// El DAC simulado (sin sonido, a ritmo de tiempo real) para probar sin hardware.
pub const ID_SIMULADO: &str = "simulado:";
/// Solo sale en la lista de salidas con esta variable de entorno: al usuario no le sirve. El motor lo sigue aceptando
/// (`simulado:`) para las pruebas.
const VAR_DAC_SIMULADO: &str = "ACRACIA_DAC_SIMULADO";

pub fn simulado_visible() -> bool {
    std::env::var_os(VAR_DAC_SIMULADO).is_some()
}

/// Se añade al final de la lista, si está visible (`simulado_visible`).
fn simulado() -> Dispositivo {
    Dispositivo { id: ID_SIMULADO.into(), nombre: "DAC simulado (sin sonido, pruebas)".into(), api: "Prueba".into(), exclusivo: true }
}

#[cfg(target_os = "linux")]
pub fn listar() -> Vec<Dispositivo> {
    use alsa::device_name::HintIter;
    use alsa::Direction;
    let mut v = Vec::new();
    if let Ok(pistas) = HintIter::new_str(None, "pcm") {
        for h in pistas {
            let Some(nombre) = h.name else { continue };
            if !nombre.starts_with("hw:CARD=") || h.direction == Some(Direction::Capture) {
                continue;
            }
            let desc = h.desc.unwrap_or_default().replace('\n', " · ");
            v.push(Dispositivo { id: nombre.clone(), nombre: desc, api: "ALSA".into(), exclusivo: true });
        }
    }
    v.push(Dispositivo {
        id: "alsa-compartido:default".into(),
        nombre: "Salida del sistema (PipeWire, compartida)".into(),
        api: "ALSA".into(),
        exclusivo: false,
    });
    if simulado_visible() {
        v.push(simulado());
    }
    v
}

#[cfg(windows)]
pub fn listar() -> Vec<Dispositivo> {
    use super::salida::wasapi;
    let mut v = Vec::new();
    match wasapi::listar() {
        Ok(lista) => {
            for (id, nombre) in lista {
                v.push(Dispositivo {
                    id: format!("wasapi:{id}"),
                    nombre: format!("{nombre} (WASAPI exclusivo)"),
                    api: "WASAPI".into(),
                    exclusivo: true,
                });
            }
        }
        Err(e) => eprintln!("No se pudieron enumerar las salidas WASAPI: {e}"),
    }
    #[cfg(target_pointer_width = "64")]
    for d in super::salida::asio::listar() {
        let compartido = d.compartido();
        v.push(Dispositivo {
            id: format!("asio:{}", d.nombre),
            nombre: if compartido {
                format!("{} (ASIO, pasa por el mezclador de Windows)", d.visible())
            } else {
                format!("{} (ASIO)", d.visible())
            },
            api: "ASIO".into(),
            exclusivo: !compartido,
        });
    }
    v.push(Dispositivo {
        id: "wasapi-compartido:predeterminado".into(),
        nombre: "Salida del sistema (Windows, compartida)".into(),
        api: "WASAPI".into(),
        exclusivo: false,
    });
    if simulado_visible() {
        v.push(simulado());
    }
    v
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn listar() -> Vec<Dispositivo> {
    vec![simulado()]
}
