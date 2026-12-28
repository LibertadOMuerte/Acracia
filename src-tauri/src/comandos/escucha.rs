//! Perfiles de escucha: cada salida recuerda su EQ y la recupera sola al
//! elegirla (`crate::escucha`). Aquí, el cambio de salida con su EQ y los
//! comandos de la lista de Opciones › Ecualizador.

use tauri::{Emitter, Manager, State};

use crate::audio::peq;
use crate::escucha::{self, Escucha, Salida};
use crate::{bib, bloquear, sistema, App, R};

/// Extensión de archivo que se quita del nombre de una medida (como mucho
/// tantas letras: «.txt», «.csv», «.json»).
const EXTENSION_MAX_LETRAS: usize = 4;
/// Letras como máximo del nombre de los auriculares de una salida.
const AURICULARES_MAX_LETRAS: usize = 80;

/// Lo que la interfaz muestra del perfil de la salida en uso.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PerfilActivo {
    pub nombre: String,
    pub salida: String,
}

pub(crate) fn activo(app: &App) -> Option<PerfilActivo> {
    bloquear(&app.escucha).activo().map(|p| PerfilActivo { nombre: p.nombre.clone(), salida: p.salida.clone() })
}

/// Tras cambiar la lista: las EQ de las otras salidas van a Equalizer APO.
fn a_windows(app: &App, e: &Escucha) {
    if sistema::interfaz::fijar_otras(e.para_windows()) {
        sistema::interfaz::al_cambiar_peq(&bloquear(&app.peq).clone());
    }
}

/// Cambio de salida (lo llama `elegir_dispositivo`): la salida nueva trae
/// su EQ, que el motor recibe en la misma orden que la salida, y se avisa a
/// la interfaz para que el PEQ la muestre.
pub(crate) fn elegir_salida(app: &App, handle: Option<&tauri::AppHandle>, id: &str, nombre: Option<String>, api: Option<String>) -> R<()> {
    let enlace = bib(app).enlace_asio(id);
    let clave = escucha::clave(id, enlace.as_deref());
    let mut nombre = nombre.map(|n| limpiar_nombre(&n)).unwrap_or_default();
    // «Salida del sistema»: se guarda con el nombre de la salida de Windows
    // que es ahora la predeterminada (la EQ va con esa salida).
    if es_generico(&nombre) {
        if let Some(n) = nombre_de_windows(&clave, &crate::audio::dispositivos::listar()) {
            nombre = n;
        }
    }
    let salida = Salida { clave, nombre, api: api.unwrap_or_default() };
    let actual = app.peq_actual();
    let nueva = {
        let mut e = bloquear(&app.escucha);
        let nueva = e.cambiar(&salida, &actual);
        e.guardar(&bib(app))?;
        sistema::interfaz::fijar_otras(e.para_windows());
        nueva
    };
    let config = nueva.as_ref().map(|p| p.config.clone().saneada());
    if let Some(c) = &config {
        *bloquear(&app.peq) = c.clone();
        crate::poner_ajuste_json(&bib(app), "peq", c)?;
    }
    // El motor: salida y EQ juntas (en modo sistema, la salida en compartido
    // y la EQ a APO).
    sistema::interfaz::elegir_dispositivo(app, id, config);
    if let (Some(p), Some(h)) = (nueva, handle) {
        let _ = h.emit("peq-salida", PerfilActivo { nombre: p.nombre, salida: p.salida });
    }
    Ok(())
}

/// Nombre de la salida sin lo que añade la lista («(WASAPI exclusivo)»…).
fn limpiar_nombre(n: &str) -> String {
    let n = n.trim();
    for sufijo in [" (WASAPI exclusivo)", " (ASIO, pasa por el mezclador de Windows)", " (ASIO)"] {
        if let Some(base) = n.strip_suffix(sufijo) {
            return base.trim().to_string();
        }
    }
    n.to_string()
}

/// El nombre de la entrada «Salida del sistema» de la lista de salidas, que
/// no dice qué salida de Windows es.
fn es_generico(nombre: &str) -> bool {
    nombre.is_empty() || nombre.starts_with("Salida del sistema")
}

/// El nombre en Windows de la salida `clave` (`wasapi:<endpoint>`), entre
/// las de la lista de salidas.
fn nombre_de_windows(clave: &str, dispositivos: &[crate::audio::dispositivos::Dispositivo]) -> Option<String> {
    clave.strip_prefix("wasapi:")?;
    dispositivos.iter().find(|d| d.id == clave).map(|d| limpiar_nombre(&d.nombre)).filter(|n| !n.is_empty())
}

/// El nombre del perfil de EQ (preset o archivo) de la salida en uso.
#[tauri::command]
pub fn peq_nombre(app: State<'_, App>, nombre: String) -> R<()> {
    let mut e = bloquear(&app.escucha);
    if e.nombrar(nombre.trim()) {
        e.guardar(&bib(&app))?;
    }
    Ok(())
}

/// Una fila de la lista de perfiles de escucha.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Fila {
    clave: String,
    salida: String,
    api: String,
    nombre: String,
    /// Escrito por el usuario, o el nombre de la medida si no.
    auriculares: String,
    auriculares_propio: bool,
    activado: bool,
    bandas: usize,
    actual: bool,
    conectada: bool,
    /// Salida de Windows: ¿tiene Equalizer APO? (`None`: no es de Windows,
    /// no está conectada o APO no está instalado).
    con_apo: Option<bool>,
    /// Es la salida predeterminada de Windows ahora.
    predeterminada: bool,
    /// Tiene su EQ guardada. Las salidas con Equalizer APO salen en la lista
    /// aunque no la tengan aún, para poder ponerles un perfil.
    guardada: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Lista {
    activado: bool,
    /// La EQ está puesta en Equalizer APO para Windows (cada salida con la suya).
    en_windows: bool,
    filas: Vec<Fila>,
}

/// Nombre de una medida sin extensión ni sufijos de AutoEq.
fn nombre_medida(m: &peq::Medida) -> String {
    let n = m.nombre.trim();
    let n = n.rsplit_once('.').filter(|(_, ext)| ext.len() <= EXTENSION_MAX_LETRAS).map(|(b, _)| b).unwrap_or(n);
    n.trim().to_string()
}

/// Las salidas conectadas ahora: (clave, nombre, API).
fn conectadas(app: &App, dispositivos: &[crate::audio::dispositivos::Dispositivo]) -> Vec<(String, String, String)> {
    let enlaces = bib(app).enlaces_asio();
    dispositivos
        .iter()
        .map(|d| {
            let enlace = d.id.strip_prefix("asio:").and_then(|drv| enlaces.get(drv)).cloned();
            (escucha::clave(&d.id, enlace.as_deref()), limpiar_nombre(&d.nombre), d.api.clone())
        })
        .collect()
}

/// Las salidas a las que se puede vincular un perfil aunque aún no tengan su
/// EQ (desde el menú Perfil):
/// las conectadas, una por clave y con su nombre (no «Salida del sistema»,
/// que es otra de la lista), y las de Windows con Equalizer APO.
fn vinculables(conectadas: &[(String, String, String)], apo: &sistema::apo::Apo) -> Vec<Salida> {
    let mut v: Vec<Salida> = Vec::new();
    let de_apo = apo.extremos.iter().filter(|x| x.con_apo && apo.instalado).map(|x| (format!("wasapi:{}", x.id), x.nombre.clone(), "WASAPI".to_string()));
    for (clave, nombre, api) in conectadas.iter().filter(|(_, n, _)| !es_generico(n)).cloned().chain(de_apo) {
        if !v.iter().any(|s| s.clave == clave) {
            v.push(Salida { clave, nombre, api });
        }
    }
    v
}

fn lista(app: &App) -> Lista {
    // Las salidas conectadas ahora, por clave (y su nombre, para las que no
    // lo tengan aún).
    let dispositivos = crate::audio::dispositivos::listar();
    let conectadas = conectadas(app, &dispositivos);
    let apo = sistema::apo::detectar();
    let con_apo = |clave: &str| {
        clave.strip_prefix("wasapi:").filter(|_| apo.aplica && apo.instalado).and_then(|id| apo.extremo(id))
    };
    let mut e = bloquear(&app.escucha);
    let mut cambia = false;
    for p in &mut e.guardado.perfiles {
        // Sin nombre, o guardada como «Salida del sistema»: el nombre de la
        // salida de Windows, que es lo que se reconoce (y lo que muestra el
        // Device Selector de APO).
        if es_generico(&p.salida) {
            if let Some(n) = nombre_de_windows(&p.clave, &dispositivos) {
                p.salida = n;
                cambia = true;
            } else if p.salida.is_empty() {
                if let Some((_, n, _)) = conectadas.iter().find(|(c, ..)| *c == p.clave) {
                    p.salida = n.clone();
                    cambia = true;
                }
            }
        }
        if p.api.is_empty() {
            if let Some((_, _, a)) = conectadas.iter().find(|(c, ..)| *c == p.clave) {
                p.api = a.clone();
                cambia = true;
            }
        }
    }
    if cambia {
        let _ = e.guardar(&bib(app));
    }
    let mut filas: Vec<(u64, Fila)> = e
        .guardado
        .perfiles
        .iter()
        .map(|p| {
            let propio = !p.auriculares.trim().is_empty();
            let auriculares = if propio { p.auriculares.clone() } else { p.config.medida.as_ref().map(nombre_medida).unwrap_or_default() };
            let x = con_apo(&p.clave);
            (
                p.usado,
                Fila {
                    clave: p.clave.clone(),
                    salida: if p.salida.is_empty() { p.clave.clone() } else { p.salida.clone() },
                    api: p.api.clone(),
                    nombre: p.nombre.clone(),
                    auriculares,
                    auriculares_propio: propio,
                    activado: p.config.activado && !p.config.plana(),
                    bandas: p.config.bandas_activas(),
                    actual: p.clave == e.actual,
                    conectada: conectadas.iter().any(|(c, ..)| *c == p.clave),
                    con_apo: x.map(|x| x.con_apo),
                    predeterminada: x.is_some_and(|x| x.predeterminado),
                    guardada: true,
                },
            )
        })
        .collect();
    // Las salidas que aún no tienen su EQ, para poder vincularles un perfil
    // (las de Equalizer APO no aplican nada de Acracia hasta entonces).
    if e.guardado.activado {
        for s in vinculables(&conectadas, &apo) {
            if e.perfil(&s.clave).is_some() {
                continue;
            }
            let x = con_apo(&s.clave);
            filas.push((
                0,
                Fila {
                    salida: s.nombre,
                    api: s.api,
                    nombre: String::new(),
                    auriculares: String::new(),
                    auriculares_propio: false,
                    activado: false,
                    bandas: 0,
                    actual: s.clave == e.actual,
                    conectada: true,
                    con_apo: x.map(|x| x.con_apo),
                    predeterminada: x.is_some_and(|x| x.predeterminado),
                    guardada: false,
                    clave: s.clave,
                },
            ));
        }
    }
    // La salida en uso primero; después, la usada más recientemente; al
    // final, las que no tienen su EQ.
    filas.sort_by(|a, b| b.1.actual.cmp(&a.1.actual).then(b.1.guardada.cmp(&a.1.guardada)).then(b.0.cmp(&a.0)));
    Lista { activado: e.guardado.activado, en_windows: sistema::interfaz::eq_en_windows(), filas: filas.into_iter().map(|f| f.1).collect() }
}

#[tauri::command]
pub async fn escucha_obtener(handle: tauri::AppHandle) -> R<Lista> {
    tauri::async_runtime::spawn_blocking(move || lista(&handle.state::<App>())).await.map_err(|e| e.to_string())
}

/// Encender o apagar los perfiles de escucha. Al encenderlos, la EQ que
/// suena pasa a ser la de la salida en uso.
#[tauri::command]
pub async fn escucha_definir(handle: tauri::AppHandle, activado: bool) -> R<Lista> {
    tauri::async_runtime::spawn_blocking(move || {
        let app = handle.state::<App>();
        let config = app.peq_actual();
        {
            let mut e = bloquear(&app.escucha);
            e.encender(activado, &config);
            e.guardar(&bib(&app))?;
            a_windows(&app, &e);
        }
        Ok(lista(&app))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Pone a una salida que no está en uso un preset guardado. (La salida en
/// uso carga el preset desde el PEQ, con el aviso de salto de volumen.)
#[tauri::command]
pub async fn escucha_asignar(handle: tauri::AppHandle, clave: String, preset: String) -> R<Lista> {
    tauri::async_runtime::spawn_blocking(move || {
        let app = handle.state::<App>();
        let presets: Vec<super::peq::Preset> = crate::ajuste_json(&bib(&app), "peq_presets");
        let p = presets.into_iter().find(|p| p.nombre == preset).ok_or("Ese perfil ya no existe.")?;
        // Una salida conectada (o con Equalizer APO) que aún no tenía su EQ: se guarda ahora.
        let nueva = {
            let e = bloquear(&app.escucha);
            if e.perfil(&clave).is_some() {
                None
            } else {
                drop(e);
                let conectadas = conectadas(&app, &crate::audio::dispositivos::listar());
                let s = vinculables(&conectadas, &sistema::apo::detectar()).into_iter().find(|s| s.clave == clave);
                Some(s.ok_or("Esa salida ya no está en la lista.")?)
            }
        };
        {
            let mut e = bloquear(&app.escucha);
            if clave == e.actual {
                return Err("Es la salida en uso: carga el perfil desde el ecualizador.".into());
            }
            match &nueva {
                Some(s) if e.perfil(&clave).is_none() => e.agregar(s, p.config.saneada(), &p.nombre)?,
                _ => e.asignar(&clave, p.config.saneada(), &p.nombre)?,
            }
            e.guardar(&bib(&app))?;
            a_windows(&app, &e);
        }
        Ok(lista(&app))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Los auriculares o altavoces de una salida (vacío: el nombre de la medida).
#[tauri::command]
pub async fn escucha_auriculares(handle: tauri::AppHandle, clave: String, texto: String) -> R<Lista> {
    tauri::async_runtime::spawn_blocking(move || {
        let app = handle.state::<App>();
        {
            let mut e = bloquear(&app.escucha);
            e.auriculares(&clave, texto.trim().chars().take(AURICULARES_MAX_LETRAS).collect::<String>().as_str())?;
            e.guardar(&bib(&app))?;
        }
        Ok(lista(&app))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Olvida la EQ de una salida (no la que está en uso).
#[tauri::command]
pub async fn escucha_olvidar(handle: tauri::AppHandle, clave: String) -> R<Lista> {
    tauri::async_runtime::spawn_blocking(move || {
        let app = handle.state::<App>();
        {
            let mut e = bloquear(&app.escucha);
            e.olvidar(&clave)?;
            e.guardar(&bib(&app))?;
            a_windows(&app, &e);
        }
        Ok(lista(&app))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::motor::{Comando, Motor, Reproduccion};
    use crate::audio::peq::{Banda, Config, Tipo};
    use crate::biblioteca::Biblioteca;
    use std::path::Path;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    #[test]
    fn salida_del_sistema_con_su_nombre_de_windows() {
        use crate::audio::dispositivos::Dispositivo;
        let d = |id: &str, nombre: &str| Dispositivo { id: id.into(), nombre: nombre.into(), api: "WASAPI".into(), exclusivo: true };
        let lista = vec![
            d("wasapi:{0.0.0.00000000}.{tele}", "1 - WXGA TV (AMD High Definition Audio Device) (WASAPI exclusivo)"),
            d("wasapi:{0.0.0.00000000}.{dac}", "Altavoces (5- TOPPING USB DAC) (WASAPI exclusivo)"),
            d("wasapi-compartido:predeterminado", "Salida del sistema (Windows, compartida)"),
        ];
        assert!(es_generico("Salida del sistema (Windows, compartida)"));
        assert!(es_generico(""));
        assert!(!es_generico("Altavoces (5- TOPPING USB DAC)"));
        assert_eq!(
            nombre_de_windows("wasapi:{0.0.0.00000000}.{tele}", &lista).as_deref(),
            Some("1 - WXGA TV (AMD High Definition Audio Device)")
        );
        assert_eq!(nombre_de_windows("wasapi:{0.0.0.00000000}.{otra}", &lista), None);
        assert_eq!(nombre_de_windows("asio:TOPPING", &lista), None);
    }

    /// Con el motor de verdad (DAC simulados que escriben a archivo): cada salida suena con su
    /// propia EQ, también al cambiar de salida a mitad de una pista (desde
    /// la primera muestra de la salida nueva). Necesita `ffmpeg`:
    /// `cargo test --lib escucha_de_punta_a_punta -- --ignored`.
    #[test]
    #[ignore]
    fn escucha_de_punta_a_punta() {
        let base = std::env::temp_dir().join(format!("escucha-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let pista = base.join("p.flac");
        let ok = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "sine=frequency=1000:duration=3,volume=0.3", "-ar", "44100", "-ac", "2", "-sample_fmt", "s16"])
            .arg(&pista)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("sin ffmpeg: no se prueba");
            return;
        }
        let eq = |db: f64| Config {
            bandas: vec![Banda { id: 1, tipo: Tipo::Campana, frecuencia: 1000.0, ganancia_db: db, q: 1.0, activa: true }],
            preamp_auto: false,
            ..Default::default()
        };
        let (dac, monitor) = (eq(-6.0), eq(-2.0));
        // DAC simulado que tira de los datos en tiempo real, como WASAPI.
        let disp = |p: &Path| format!("simulado-tr:{}", p.display());
        let (s1, s2) = (base.join("dac.raw"), base.join("monitor.raw"));
        let b = Biblioteca::abrir(&base.join("b.sqlite3")).unwrap();
        let mut esc = Escucha::leer(&b);
        let inicial = esc.arrancar(&Salida { clave: escucha::clave(&disp(&s1), None), ..Default::default() }, &dac);
        assert_eq!(inicial, dac);
        let app = App {
            motor: Motor::iniciar_con(disp(&s1), dac.clone(), Default::default()),
            biblioteca: std::sync::Arc::new(Mutex::new(b)),
            peq: Mutex::new(dac.clone()),
            perfil_b: Mutex::new(None),
            salida: Mutex::new(Default::default()),
            objetivo: Mutex::new(None),
            dir_objetivos: base.join("objetivos"),
            dir_miniaturas: base.join("miniaturas"),
            cache: Default::default(),
            escucha: Mutex::new(esc),
            calidad: Default::default(),
            vigia: crate::biblioteca::vigia::Vigia::parado(),
        };
        let esperar = |hasta: &dyn Fn(&crate::audio::motor::Estado) -> bool| {
            let t = Instant::now();
            loop {
                let e = app.motor.estado();
                assert!(e.error.is_none(), "{:?}", e.error);
                if hasta(&e) {
                    break;
                }
                assert!(t.elapsed().as_secs() < 30, "se agotó la espera: {:?} {} {}", e.reproduccion, e.posicion, e.dispositivo);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        // Nivel de la fuente (muestras enteras a escala de 32 bits).
        let fuente = {
            let mut d = crate::audio::decodificador::Decodificador::abrir(&pista).unwrap();
            let mut v = Vec::new();
            while let Some(crate::audio::formato::Bloque::Entero(b)) = d.siguiente().unwrap() {
                v.extend(b.iter().map(|&m| m as f64 / 2f64.powi(31)));
            }
            (v.iter().map(|x| x * x).sum::<f64>() / v.len() as f64).sqrt()
        };
        // Nivel (dB respecto a la fuente) en una ventana del archivo.
        let nivel = |ruta: &Path, desde: f64, hasta: f64| -> f64 {
            let b = std::fs::read(ruta).unwrap();
            let v: Vec<f64> = b.chunks_exact(4).map(|c| i32::from_le_bytes(c.try_into().unwrap()) as f64 / 2f64.powi(31)).collect();
            let (a, z) = ((desde * 88_200.0) as usize, ((hasta * 88_200.0) as usize).min(v.len()));
            assert!(z > a + 4410, "pocas muestras en {}: {}", ruta.display(), v.len());
            let rms = (v[a..z].iter().map(|x| x * x).sum::<f64>() / (z - a) as f64).sqrt();
            20.0 * (rms / fuente).log10()
        };
        let tocar = |indice| {
            app.motor.enviar(Comando::Reproducir { cola: vec![pista.clone()], indice });
            esperar(&|e| e.reproduccion == Reproduccion::Reproduciendo);
        };

        // 1. El DAC con su EQ.
        tocar(0);
        esperar(&|e| e.reproduccion == Reproduccion::Detenido);
        let n = nivel(&s1, 0.2, 2.8);
        assert!((n + 6.0).abs() < 0.3, "DAC: {n} dB");
        // (La salida simulada añade al archivo: se empieza de cero.)
        std::fs::remove_file(&s1).unwrap();

        // 2. El monitor, la primera vez: empieza con la EQ que había (nada
        // sube de golpe) y se le pone la suya.
        elegir_salida(&app, None, &disp(&s2), Some("Monitor (WASAPI exclusivo)".into()), Some("WASAPI".into())).unwrap();
        assert_eq!(app.peq_actual(), dac);
        super::super::peq::aplicar_peq(&app, monitor.clone(), true).unwrap();
        assert_eq!(bloquear(&app.escucha).activo().unwrap().salida, "Monitor");

        // 3. Sonando en el monitor, se vuelve al DAC a mitad de pista: el DAC
        // suena con su EQ desde la primera muestra y el monitor tenía la suya.
        tocar(0);
        esperar(&|e| e.posicion > 1.0);
        elegir_salida(&app, None, &disp(&s1), None, None).unwrap();
        assert_eq!(app.peq_actual(), dac, "vuelve la EQ del DAC");
        esperar(&|e| e.reproduccion == Reproduccion::Reproduciendo && e.dispositivo == disp(&s1));
        esperar(&|e| e.reproduccion == Reproduccion::Detenido);
        let m = nivel(&s2, 0.2, 0.9);
        assert!((m + 2.0).abs() < 0.3, "monitor: {m} dB");
        let d = nivel(&s1, 0.0, 0.3);
        assert!((d + 6.0).abs() < 0.4, "DAC tras el cambio: {d} dB");
        let d = nivel(&s1, 0.0, 0.06);
        assert!((d + 6.0).abs() < 0.6, "DAC tras el cambio, primeros 60 ms: {d} dB");

        // 4. Lo guardado sobrevive a reiniciar: cada salida con su EQ.
        let b = Biblioteca::abrir(&base.join("b.sqlite3")).unwrap();
        let mut otra = Escucha::leer(&b);
        let al_monitor = otra.arrancar(&Salida { clave: escucha::clave(&disp(&s2), None), ..Default::default() }, &dac);
        assert_eq!(al_monitor, monitor);
        drop(app);
        let _ = std::fs::remove_dir_all(&base);
    }
}
