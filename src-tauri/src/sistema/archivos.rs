//! Archivos de Equalizer APO que toca el reproductor (§6).
//!
//! - En `config.txt` (el archivo principal de APO), un bloque al principio
//!   con `Include: ReproductorHiFi\sistema.txt`. Nada más se cambia, salvo
//!   que se pida apagar las demás órdenes activas mientras dure el modo
//!   sistema: entonces se comentan con la marca `#[Reproductor HiFi] ` y se
//!   restauran tal cual al volver al modo exclusivo. Antes del primer cambio
//!   se guarda una copia (`ReproductorHiFi\config.txt.original`).
//! - `ReproductorHiFi\sistema.txt`: la EQ (o nada, en modo exclusivo).
//! - `ReproductorHiFi\eq-<fs>-<firma>.wav`: la respuesta al impulso de la
//!   EQ para cada frecuencia (`fir.rs`). Llevan la firma de la EQ en el
//!   nombre: APO nunca lee un WAV a medio escribir, porque `sistema.txt` solo
//!   apunta a él cuando ya está completo.
//!
//! APO vigila su carpeta de configuración y subcarpetas y recarga sola al
//! cambiar un archivo (`FilterEngine.cpp`, `FindFirstChangeNotification`
//! con subárbol): no hace falta reiniciar nada. Los archivos se escriben en
//! un temporal y se renombran, para que la recarga nunca vea uno a medias.
//!
//! La instalación de APO da permiso de escritura en `config` a todos los
//! usuarios (`Setup.nsi`: `AccessControl::GrantOnFile … (S-1-5-32-545)`), así
//! que no hace falta ser administrador.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::fir::{self, Impulso};
use crate::audio::peq::Config;

pub const CARPETA: &str = "ReproductorHiFi";
pub const ARCHIVO: &str = "sistema.txt";
pub const COPIA: &str = "config.txt.original";
const INICIO: &str = "# >>> Reproductor HiFi: bloque gestionado por el reproductor (no editar)";
const INCLUDE: &str = "Include: ReproductorHiFi\\sistema.txt";
const FIN: &str = "# <<< Reproductor HiFi";
/// Prefijo de las órdenes propias de `config.txt` apagadas en modo sistema.
pub const MARCA: &str = "#[Reproductor HiFi] ";
/// Marca de orden de bytes de UTF-8 (se conserva si `config.txt` la tenía).
const BOM_UTF8: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// Texto de `config.txt` conservando la codificación y los saltos de línea.
#[derive(Debug, Clone)]
struct Texto {
    lineas: Vec<String>,
    crlf: bool,
    bom: bool,
    /// No era UTF-8: se leyó byte a byte (Latin-1) para devolverlo idéntico.
    latin1: bool,
    salto_final: bool,
}

impl Texto {
    fn leer(bytes: &[u8]) -> Texto {
        let (bom, cuerpo) = match bytes.strip_prefix(&BOM_UTF8) {
            Some(r) => (true, r),
            None => (false, bytes),
        };
        let (texto, latin1) = match std::str::from_utf8(cuerpo) {
            Ok(s) => (s.to_string(), false),
            Err(_) => (cuerpo.iter().map(|&b| b as char).collect(), true),
        };
        let crlf = texto.contains("\r\n") || !texto.contains('\n');
        let salto_final = texto.ends_with('\n');
        let mut lineas: Vec<String> = texto.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect();
        if salto_final {
            lineas.pop();
        }
        if lineas.len() == 1 && lineas[0].is_empty() {
            lineas.clear();
        }
        Texto { lineas, crlf, bom, latin1, salto_final }
    }

    fn bytes(&self) -> Vec<u8> {
        let salto = if self.crlf { "\r\n" } else { "\n" };
        let mut s = self.lineas.join(salto);
        if self.salto_final && !self.lineas.is_empty() {
            s.push_str(salto);
        }
        let mut v = if self.bom { BOM_UTF8.to_vec() } else { Vec::new() };
        if self.latin1 {
            v.extend(s.chars().map(|c| u8::try_from(c).unwrap_or(b'?')));
        } else {
            v.extend_from_slice(s.as_bytes());
        }
        v
    }

    /// Retira el bloque anterior y aplica la misma regla al reinstalar y al desinstalar.
    /// Solo se restauran órdenes que llevan nuestra marca.
    fn ajustar_ordenes(&mut self, apagar: bool) {
        if let Some((inicio, fin)) = self.bloque() {
            self.lineas.drain(inicio..=fin);
        }
        for linea in &mut self.lineas {
            if let Some(resto) = linea.strip_prefix(MARCA) {
                if !apagar {
                    *linea = resto.to_owned();
                }
            } else if apagar && activa(linea) {
                linea.insert_str(0, MARCA);
            }
        }
    }

    /// Posición del bloque propio (inicio y fin, incluidos).
    fn bloque(&self) -> Option<(usize, usize)> {
        let i = self.lineas.iter().position(|l| l.trim() == INICIO)?;
        let f = self.lineas[i..].iter().position(|l| l.trim() == FIN)? + i;
        Some((i, f))
    }
}

/// Orden activa de APO (no vacía ni comentario).
fn activa(l: &str) -> bool {
    let t = l.trim();
    !t.is_empty() && !t.starts_with('#')
}

/// Qué hay en `config.txt` además del bloque del reproductor.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Propias {
    /// Órdenes activas fuera del bloque (se suman a la EQ en modo sistema).
    pub activas: Vec<String>,
    /// Órdenes apagadas por el reproductor (con la marca).
    pub apagadas: Vec<String>,
    /// El bloque con el `Include` está puesto.
    pub bloque: bool,
}

pub fn propias(bytes: &[u8]) -> Propias {
    let t = Texto::leer(bytes);
    let bloque = t.bloque();
    let mut p = Propias { bloque: bloque.is_some(), ..Default::default() };
    for (i, l) in t.lineas.iter().enumerate() {
        if bloque.is_some_and(|(a, b)| i >= a && i <= b) {
            continue;
        }
        if let Some(resto) = l.strip_prefix(MARCA) {
            p.apagadas.push(resto.trim().to_string());
        } else if activa(l) {
            p.activas.push(l.trim().to_string());
        }
    }
    p
}

/// `config.txt` con el bloque del reproductor al principio. Con
/// `apagar_resto`, las demás órdenes activas se comentan con la marca; sin
/// él, las que comentó el reproductor se restauran.
pub fn preparar_config(bytes: &[u8], apagar_resto: bool) -> Vec<u8> {
    let mut t = Texto::leer(bytes);
    t.ajustar_ordenes(apagar_resto);
    if t.lineas.is_empty() {
        t.salto_final = true;
    }
    let bloque = [INICIO, INCLUDE, FIN].map(String::from);
    t.lineas.splice(0..0, bloque);
    t.bytes()
}

/// `config.txt` sin nada del reproductor (bloque quitado y órdenes propias
/// restauradas): lo que había antes.
pub fn quitar_de_config(bytes: &[u8]) -> Vec<u8> {
    let mut t = Texto::leer(bytes);
    t.ajustar_ordenes(false);
    t.bytes()
}

/// Firma corta de la EQ (para los nombres de los WAV).
pub fn firma(config: &Config) -> String {
    format!("{:08x}", crc32fast::hash(serde_json::to_string(&Config { medida: None, ..config.clone() }).unwrap_or_default().as_bytes()))
}

pub fn nombre_wav(fs: u32, firma: &str) -> String {
    format!("eq-{fs}-{firma}.wav")
}

/// La EQ de una salida de Windows en `sistema.txt`.
pub struct Seccion<'a> {
    pub config: &'a Config,
    pub firma: String,
    /// GUID del extremo de Windows (`{…}`) al que se limita la EQ, si se sabe.
    pub guid: Option<String>,
    pub nombre_dispositivo: Option<String>,
    /// Respuestas al impulso por frecuencia.
    pub impulsos: BTreeMap<u32, Impulso>,
}

/// Datos para escribir `sistema.txt` en modo sistema: la primera sección es
/// la salida en uso; las demás, las otras salidas con su propia EQ
/// (perfiles de escucha), cada una bajo su `Device:`.
pub struct Plan<'a> {
    pub secciones: Vec<Seccion<'a>>,
    pub fecha: String,
}

/// Texto de `sistema.txt` en modo exclusivo: ninguna orden.
pub fn sistema_exclusivo(fecha: &str) -> String {
    format!(
        "# Reproductor HiFi: modo EXCLUSIVO ({fecha}).\r\n\
         # La EQ la aplica el propio reproductor, que tiene el DAC en exclusivo:\r\n\
         # Equalizer APO no anade nada desde aqui.\r\n"
    )
}

/// Texto de `sistema.txt` en modo sistema.
pub fn sistema_txt(p: &Plan) -> String {
    let mut s = String::new();
    let mut l = |x: String| {
        s.push_str(&x);
        s.push_str("\r\n");
    };
    l(format!("# Reproductor HiFi: modo SISTEMA ({}).", p.fecha));
    l("# La EQ del reproductor para todo Windows. Lo escribe el reproductor al cambiar".into());
    l("# la EQ: no lo edites (se sobrescribe). Para cambiar la EQ, usa el reproductor.".into());
    for (i, sec) in p.secciones.iter().enumerate() {
        if i > 0 {
            l(String::new());
            l("# Otra salida con su propia EQ (perfiles de escucha).".into());
        }
        seccion(&mut l, sec);
    }
    s
}

fn seccion(l: &mut impl FnMut(String), p: &Seccion) {
    let c = p.config;
    let bandas = c.bandas_activas();
    let grafica = c.grafica_efectiva().is_some();
    l(format!(
        "# {} banda{}{}; filtros {}.",
        bandas,
        if bandas == 1 { "" } else { "s" },
        if grafica { " + curva grafica" } else { "" },
        match c.filtros {
            crate::audio::peq::Filtros::Analogicos => "analogicos (matched)",
            crate::audio::peq::Filtros::Cookbook => "Cookbook (como Poweramp)",
        }
    ));
    match (&p.guid, &p.nombre_dispositivo) {
        (Some(g), nombre) => {
            if let Some(n) = nombre {
                l(format!("# Solo en: {}", n.replace(['\r', '\n'], " ")));
            }
            l(format!("Device: {g}"));
        }
        (None, _) => l("# En todos los dispositivos que tienen Equalizer APO.".into()),
    }
    if !c.activado || c.plana() {
        l("# EQ apagada o plana: nada que aplicar.".into());
        return;
    }
    let hay = fir::hay_filtros(c);
    // Por frecuencia: FIR exacto (la misma respuesta que el reproductor).
    let mut primera = true;
    for (fs, i) in &p.impulsos {
        l(format!("{}: sampleRate == {fs}", if primera { "If" } else { "ElseIf" }));
        primera = false;
        l(format!("  Preamp: {} dB", fir::corto(fir::preamp_sistema(c, *fs as f64), fir::DECIMALES_PREAMP)));
        l(format!("  Convolution: {}", nombre_wav(*fs, &p.firma)));
        l(format!("  # {} coeficientes ({:.2} s); se aparta {:.3} dB del reproductor", i.coeficientes.len(), i.duracion_s(), i.error_db));
    }
    // Otras frecuencias (o sin FIR): biquads de APO y la curva gráfica con
    // su `GraphicEQ`. Se parecen, pero no son idénticos (§6).
    if !primera {
        l("Else:".into());
        l("  # Otra frecuencia: filtros de APO (Cookbook), parecidos pero no identicos.".into());
    }
    let sangria = if primera { "" } else { "  " };
    l(format!("{sangria}Preamp: {} dB", fir::corto(fir::preamp_sistema(c, f64::from(fir::FRECUENCIA_WINDOWS)), fir::DECIMALES_PREAMP)));
    if hay {
        for b in c.bandas.iter().filter(|b| b.activa && b.ganancia_db != 0.0) {
            l(format!("{sangria}{}", fir::linea_filtro(b.tipo, b.frecuencia, b.ganancia_db, b.q)));
        }
        if let Some(g) = c.grafica_efectiva() {
            let puntos: Vec<String> = g.puntos.iter().map(|q| format!("{} {}", fir::corto(q[0], 2), fir::corto(q[1], 2))).collect();
            l(format!("{sangria}GraphicEQ: {}", puntos.join("; ")));
        }
    }
    if !primera {
        l("EndIf:".into());
    }
}

/// Escribe un archivo de forma atómica (temporal + renombrar).
pub fn escribir(ruta: &Path, datos: &[u8]) -> std::io::Result<()> {
    let tmp = ruta.with_extension("tmp-reproductor");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(datos)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, ruta).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Carpeta del reproductor dentro de la configuración de APO.
pub fn carpeta(config_apo: &Path) -> PathBuf {
    config_apo.join(CARPETA)
}

/// Explica un error de escritura en la carpeta de APO.
pub fn explicar_error(ruta: &Path, e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        format!(
            "Windows no deja escribir en {}. Pulsa «Dar permiso» (pide administrador una vez).",
            ruta.display()
        )
    } else {
        format!("No se pudo escribir {}: {e}", ruta.display())
    }
}

/// Lo que se escribió.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Escrito {
    pub sistema_txt: String,
    /// (frecuencia, coeficientes, error en dB, Hz del error)
    pub archivos: Vec<(u32, usize, f64, f64)>,
}

/// Pone APO en modo sistema con la EQ de `plan` (o en modo exclusivo si es
/// `None`): WAV nuevos, `sistema.txt`, el bloque de `config.txt` y borra los
/// WAV de EQ anteriores (menos los de la anterior, por si APO aún la carga).
pub fn aplicar(config_apo: &Path, plan: Option<&Plan>, apagar_resto: bool, fecha: &str) -> Result<Escrito, String> {
    let dir = carpeta(config_apo);
    fs::create_dir_all(&dir).map_err(|e| explicar_error(&dir, &e))?;
    let mut escrito = Escrito::default();
    let mut nuevos = Vec::new();
    for (n, sec) in plan.iter().flat_map(|p| p.secciones.iter()).enumerate() {
        for (fs_, i) in &sec.impulsos {
            let nombre = nombre_wav(*fs_, &sec.firma);
            let ruta = dir.join(&nombre);
            if !nuevos.contains(&nombre) {
                if !ruta.exists() {
                    escribir(&ruta, &fir::wav(&i.coeficientes, *fs_)).map_err(|e| explicar_error(&ruta, &e))?;
                }
                nuevos.push(nombre);
            }
            // La precisión que se muestra es la de la salida en uso.
            if n == 0 {
                escrito.archivos.push((*fs_, i.coeficientes.len(), i.error_db, i.error_hz));
            }
        }
    }
    let texto = match plan {
        Some(p) => sistema_txt(p),
        None => sistema_exclusivo(fecha),
    };
    let ruta_txt = dir.join(ARCHIVO);
    // Los WAV que usaba el sistema.txt anterior se conservan esta vez.
    let anteriores: Vec<String> = fs::read_to_string(&ruta_txt)
        .map(|t| {
            t.lines()
                .filter_map(|l| l.trim().strip_prefix("Convolution:"))
                .map(|n| n.trim().to_string())
                .collect()
        })
        .unwrap_or_default();
    escribir(&ruta_txt, texto.as_bytes()).map_err(|e| explicar_error(&ruta_txt, &e))?;
    escrito.sistema_txt = texto;

    // config.txt: copia la primera vez y bloque al principio.
    let ruta_config = config_apo.join("config.txt");
    let original = fs::read(&ruta_config).unwrap_or_default();
    let copia = dir.join(COPIA);
    if !copia.exists() {
        escribir(&copia, &original).map_err(|e| explicar_error(&copia, &e))?;
    }
    let nuevo = preparar_config(&original, apagar_resto && plan.is_some());
    if nuevo != original {
        escribir(&ruta_config, &nuevo).map_err(|e| explicar_error(&ruta_config, &e))?;
    }

    if let Ok(lista) = fs::read_dir(&dir) {
        for e in lista.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.starts_with("eq-") && n.ends_with(".wav") && !nuevos.contains(&n) && !anteriores.contains(&n) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
    Ok(escrito)
}

/// Quita todo lo del reproductor de la configuración de APO (bloque y
/// carpeta) y deja `config.txt` como estaba.
pub fn desinstalar(config_apo: &Path) -> Result<(), String> {
    let ruta_config = config_apo.join("config.txt");
    if let Ok(original) = fs::read(&ruta_config) {
        let limpio = quitar_de_config(&original);
        if limpio != original {
            escribir(&ruta_config, &limpio).map_err(|e| explicar_error(&ruta_config, &e))?;
        }
    }
    let dir = carpeta(config_apo);
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| explicar_error(&dir, &e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::peq::{Banda, Tipo};

    const APO_DE_FABRICA: &str = "Preamp: -6 dB\r\nInclude: example.txt\r\nGraphicEQ: 25 0; 40 0; 63 0\r\n";

    #[test]
    fn bloque_al_principio_sin_tocar_lo_demas() {
        let nuevo = preparar_config(APO_DE_FABRICA.as_bytes(), false);
        let s = String::from_utf8(nuevo.clone()).unwrap();
        assert_eq!(s, format!("{INICIO}\r\n{INCLUDE}\r\n{FIN}\r\n{APO_DE_FABRICA}"));
        // Idempotente.
        assert_eq!(preparar_config(&nuevo, false), nuevo);
        let p = propias(&nuevo);
        assert!(p.bloque);
        assert_eq!(p.activas, ["Preamp: -6 dB", "Include: example.txt", "GraphicEQ: 25 0; 40 0; 63 0"]);
        assert!(p.apagadas.is_empty());
        // Quitarlo deja el archivo original byte a byte.
        assert_eq!(quitar_de_config(&nuevo), APO_DE_FABRICA.as_bytes());
    }

    #[test]
    fn apagar_y_restaurar_las_ordenes_propias() {
        let con = "# mis cosas\nPreamp: -3 dB\n\n  Filter 1: ON PK Fc 100 Hz Gain 2 dB Q 1\n#Filter 2: OFF\n";
        let apagado = preparar_config(con.as_bytes(), true);
        assert_eq!(preparar_config(&apagado, true), apagado);
        let s = String::from_utf8(apagado.clone()).unwrap();
        assert!(s.contains(&format!("{MARCA}Preamp: -3 dB\n")));
        assert!(s.contains(&format!("{MARCA}  Filter 1: ON PK")));
        assert!(s.contains("\n#Filter 2: OFF\n"), "un comentario del usuario no se marca");
        assert!(!s.contains("\r\n"), "conserva los saltos LF");
        let p = propias(&apagado);
        assert!(p.activas.is_empty());
        assert_eq!(p.apagadas.len(), 2);
        // Volver a exclusivo: todo como estaba (más el bloque).
        let restaurado = preparar_config(&apagado, false);
        assert_eq!(quitar_de_config(&restaurado), con.as_bytes());
        assert_eq!(quitar_de_config(&apagado), con.as_bytes());
    }

    #[test]
    fn alternar_modo_conserva_comentarios_y_archivo_sin_salto_final() {
        let original = b"# conservo mis ajustes\n  Preamp: -4 dB";
        let apagado = preparar_config(original, true);
        let restaurado = preparar_config(&apagado, false);
        assert_eq!(quitar_de_config(&restaurado), original);
        assert_eq!(preparar_config(&restaurado, true), apagado);
    }

    #[test]
    fn conserva_bom_y_ansi() {
        let mut con_bom = vec![0xEF, 0xBB, 0xBF];
        con_bom.extend_from_slice("Preamp: -1 dB\r\n".as_bytes());
        let n = preparar_config(&con_bom, true);
        assert!(n.starts_with(&[0xEF, 0xBB, 0xBF, b'#']));
        assert_eq!(quitar_de_config(&n), con_bom);
        // ANSI (Windows-1252) con una «é» suelta: vuelve idéntico.
        let ansi = b"# Configuraci\xf3n\r\nPreamp: -2 dB\r\n".to_vec();
        let n = preparar_config(&ansi, true);
        assert_eq!(quitar_de_config(&n), ansi);
        // Vacío.
        let n = preparar_config(b"", true);
        assert_eq!(String::from_utf8(n.clone()).unwrap(), format!("{INICIO}\r\n{INCLUDE}\r\n{FIN}\r\n"));
        assert_eq!(quitar_de_config(&n), b"");
    }

    fn eq() -> Config {
        Config {
            bandas: vec![
                Banda { id: 1, tipo: Tipo::Graves, frecuencia: 105.0, ganancia_db: 5.5, q: 0.7, activa: true },
                Banda { id: 2, tipo: Tipo::Campana, frecuencia: 3000.0, ganancia_db: -2.0, q: 2.0, activa: true },
                Banda { id: 3, tipo: Tipo::Campana, frecuencia: 6000.0, ganancia_db: 3.0, q: 2.0, activa: false },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn sistema_txt_con_fir_por_frecuencia() {
        let c = eq();
        let impulsos = [44_100, 48_000].into_iter().map(|fs| (fs, fir::impulso(&c, fs).unwrap())).collect();
        let p = Plan {
            secciones: vec![Seccion {
                config: &c,
                firma: firma(&c),
                guid: Some("{e6327cad-dcec-4949-ae8a-991e976a79d2}".into()),
                nombre_dispositivo: Some("Altavoces (DAC)".into()),
                impulsos,
            }],
            fecha: "2026-11-17 06:00".into(),
        };
        let t = sistema_txt(&p);
        let ordenes: Vec<&str> = t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
        let f = firma(&c);
        let pre = fir::corto(fir::preamp_sistema(&c, 44_100.0), 1);
        assert_eq!(ordenes[0], "Device: {e6327cad-dcec-4949-ae8a-991e976a79d2}");
        assert_eq!(ordenes[1], "If: sampleRate == 44100");
        assert_eq!(ordenes[2], format!("Preamp: {pre} dB"));
        assert_eq!(ordenes[3], format!("Convolution: eq-44100-{f}.wav"));
        assert_eq!(ordenes[4], "ElseIf: sampleRate == 48000");
        assert_eq!(ordenes[7], "Else:");
        assert_eq!(ordenes[9], "Filter: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.7");
        assert_eq!(ordenes[10], "Filter: ON PK Fc 3000 Hz Gain -2 dB Q 2");
        assert_eq!(ordenes[11], "EndIf:");
        assert_eq!(ordenes.len(), 12, "la banda apagada no va");
        assert!(t.is_ascii(), "APO lee UTF-8 o ANSI: mejor solo ASCII");
    }

    #[test]
    fn cada_salida_con_su_eq() {
        // Perfiles de escucha: la salida en uso y otra (el monitor), cada
        // una bajo su Device; una tercera con la EQ apagada no aplica nada.
        let dac = eq();
        let mut monitor = eq();
        monitor.bandas[0].ganancia_db = -4.0;
        let apagada = Config { activado: false, ..eq() };
        fn sec<'a>(c: &'a Config, g: &str) -> Seccion<'a> {
            Seccion {
            config: c,
            firma: firma(c),
            guid: Some(g.into()),
            nombre_dispositivo: Some(format!("Salida {g}")),
            impulsos: if c.activado { [48_000].into_iter().map(|fs| (fs, fir::impulso(c, fs).unwrap())).collect() } else { BTreeMap::new() },
            }
        }
        let p = Plan { secciones: vec![sec(&dac, "{a}"), sec(&monitor, "{b}"), sec(&apagada, "{c}")], fecha: "hoy".into() };
        let t = sistema_txt(&p);
        let ordenes: Vec<&str> = t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
        let devices: Vec<usize> = ordenes.iter().enumerate().filter(|(_, l)| l.starts_with("Device:")).map(|(i, _)| i).collect();
        assert_eq!(devices.len(), 3);
        assert_eq!(ordenes[devices[0]], "Device: {a}");
        assert_eq!(ordenes[devices[0] + 2], format!("  Preamp: {} dB", fir::corto(fir::preamp_sistema(&dac, 48_000.0), 1)).trim());
        assert_eq!(ordenes[devices[0] + 3], format!("Convolution: eq-48000-{}.wav", firma(&dac)));
        assert_eq!(ordenes[devices[1]], "Device: {b}");
        assert_eq!(ordenes[devices[1] + 3], format!("Convolution: eq-48000-{}.wav", firma(&monitor)));
        assert!(ordenes[devices[1] + 4..].contains(&"Filter: ON LSC Fc 105 Hz Gain -4 dB Q 0.7"));
        // La apagada: su Device y ninguna orden después.
        assert_eq!(ordenes[devices[2]], "Device: {c}");
        assert_eq!(devices[2], ordenes.len() - 1);

        // Se escriben los WAV de las dos y la precisión es la de la primera.
        let dir = std::env::temp_dir().join(format!("apo-salidas-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.txt"), APO_DE_FABRICA).unwrap();
        let e = aplicar(&dir, Some(&p), true, "hoy").unwrap();
        assert_eq!(e.archivos.len(), 1);
        assert!(carpeta(&dir).join(nombre_wav(48_000, &firma(&dac))).exists());
        assert!(carpeta(&dir).join(nombre_wav(48_000, &firma(&monitor))).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn aplicar_y_volver() {
        let dir = std::env::temp_dir().join(format!("apo-prueba-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.txt"), APO_DE_FABRICA).unwrap();
        let c = eq();
        fn plan(c: &Config) -> Plan<'_> {
            Plan {
                secciones: vec![Seccion {
                    config: c,
                    firma: firma(c),
                    guid: None,
                    nombre_dispositivo: None,
                    impulsos: [48_000].into_iter().map(|fs| (fs, fir::impulso(c, fs).unwrap())).collect(),
                }],
                fecha: "hoy".into(),
            }
        }
        let e = aplicar(&dir, Some(&plan(&c)), true, "hoy").unwrap();
        assert_eq!(e.archivos.len(), 1);
        let wav1 = carpeta(&dir).join(nombre_wav(48_000, &firma(&c)));
        assert!(wav1.exists());
        let (fs_, coef) = fir::leer_wav(&fs::read(&wav1).unwrap()).unwrap();
        assert_eq!(fs_, 48_000);
        assert!(coef.len() >= 1024);
        assert_eq!(fs::read(carpeta(&dir).join(COPIA)).unwrap(), APO_DE_FABRICA.as_bytes());
        let p = propias(&fs::read(dir.join("config.txt")).unwrap());
        assert!(p.bloque && p.activas.is_empty() && p.apagadas.len() == 3);

        // Cambia la EQ dos veces: el WAV de hace dos versiones se borra.
        let mut c2 = c.clone();
        c2.bandas[0].ganancia_db = 4.0;
        aplicar(&dir, Some(&plan(&c2)), true, "hoy").unwrap();
        let mut c3 = c2.clone();
        c3.bandas[0].ganancia_db = 3.0;
        aplicar(&dir, Some(&plan(&c3)), true, "hoy").unwrap();
        assert!(!wav1.exists());
        assert!(carpeta(&dir).join(nombre_wav(48_000, &firma(&c2))).exists());
        assert!(carpeta(&dir).join(nombre_wav(48_000, &firma(&c3))).exists());

        // Modo exclusivo: sin órdenes y config.txt con lo del usuario activo.
        aplicar(&dir, None, true, "hoy").unwrap();
        let t = fs::read_to_string(carpeta(&dir).join(ARCHIVO)).unwrap();
        assert!(t.lines().all(|l| l.trim().is_empty() || l.starts_with('#')));
        let p = propias(&fs::read(dir.join("config.txt")).unwrap());
        assert_eq!(p.activas.len(), 3);
        assert!(p.apagadas.is_empty());

        desinstalar(&dir).unwrap();
        assert_eq!(fs::read(dir.join("config.txt")).unwrap(), APO_DE_FABRICA.as_bytes());
        assert!(!carpeta(&dir).exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
