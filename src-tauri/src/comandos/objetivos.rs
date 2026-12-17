//! Curvas objetivo de la gráfica del PEQ (elegir, importar, crear desde la
//! EQ, editar, exportar) y exportar la medida de los auriculares. Nada de
//! esto toca el sonido.

use tauri::State;

use super::archivos;
use super::peq::{vista_peq, VistaPeq};
use crate::audio::{self, objetivos::Objetivo, peq};
use crate::{bib, bloquear, App, R};

/// Tamaño máximo de una curva objetivo importada.
const CURVA_MAX_BYTES: u64 = 16 << 20;
/// Filtros para guardar una curva; el primero da la extensión si no se escribe.
const CSV: (&str, &str) = ("CSV (AutoEq, squig.link)", "csv");
const TXT: (&str, &str) = ("Texto con tabuladores (squig.link, REW)", "txt");

/// Las curvas objetivo disponibles y la elegida.
#[derive(serde::Serialize)]
pub struct ListaObjetivos {
    elegida: Option<String>,
    curvas: Vec<Objetivo>,
}

fn lista_objetivos(app: &App) -> ListaObjetivos {
    ListaObjetivos {
        elegida: bloquear(&app.objetivo).as_ref().map(|o| o.id.clone()),
        curvas: audio::objetivos::todas(&app.dir_objetivos),
    }
}

/// Deja elegida esta curva (o ninguna), lo recuerda y devuelve la vista.
fn poner_objetivo(app: &App, objetivo: Option<Objetivo>) -> R<VistaPeq> {
    bib(app).poner_ajuste("curva_objetivo", objetivo.as_ref().map_or("", |o| o.id.as_str()))?;
    *bloquear(&app.objetivo) = objetivo;
    Ok(vista_peq(app, app.peq_actual()))
}

/// La vista del PEQ con `puntos` dibujados como curva objetivo, sin
/// elegirlos ni guardarlos (vista previa).
fn vista_con_previa(app: &App, puntos: Vec<[f64; 2]>) -> VistaPeq {
    let mut vista = vista_peq(app, app.peq_actual());
    let previa = Objetivo {
        id: String::new(),
        nombre: String::new(),
        equipo: String::new(),
        fuente: String::new(),
        integrada: false,
        puntos,
    };
    vista.objetivo_db = Some(previa.relativa(&vista.frecuencias));
    vista
}

/// Nombre escrito por el usuario, sin espacios de sobra; `None` si vacío.
fn nombre_dado(nombre: Option<String>) -> Option<String> {
    nombre.map(|n| n.trim().to_string()).filter(|n| !n.is_empty())
}

/// Guarda una curva entre las importadas, la deja elegida y devuelve la
/// lista nueva y la vista.
fn guardar_y_elegir(app: &App, nombre: &str, puntos: &[[f64; 2]], origen: &str) -> R<(ListaObjetivos, VistaPeq)> {
    let objetivo = audio::objetivos::guardar(&app.dir_objetivos, nombre, puntos, origen)?;
    let vista = poner_objetivo(app, Some(objetivo))?;
    Ok((lista_objetivos(app), vista))
}

#[tauri::command]
pub fn objetivos_lista(app: State<'_, App>) -> ListaObjetivos {
    lista_objetivos(&app)
}

/// Elige la curva objetivo que se dibuja (`null`: ninguna). Se recuerda.
#[tauri::command]
pub fn objetivo_elegir(app: State<'_, App>, id: Option<String>) -> R<VistaPeq> {
    let objetivo = match id.filter(|i| !i.is_empty()) {
        Some(id) => Some(audio::objetivos::buscar(&app.dir_objetivos, &id).ok_or("Esa curva objetivo ya no existe")?),
        None => None,
    };
    poner_objetivo(&app, objetivo)
}

/// Importa una curva objetivo de un archivo (dos columnas frecuencia/dB,
/// p. ej. exportada de squig.link), la guarda y la deja elegida. `ruta`
/// vacía abre el selector de archivos.
#[tauri::command]
pub async fn objetivo_importar(ventana: tauri::Window, app: State<'_, App>, ruta: Option<String>) -> R<Option<(ListaObjetivos, VistaPeq)>> {
    let abrir = archivos::Abrir {
        titulo: "Curva objetivo (frecuencia y dB)",
        filtro: ("Curvas (txt, csv)", &["txt", "csv", "frd", "dat"]),
        max_bytes: CURVA_MAX_BYTES,
        que: "una curva objetivo",
    };
    let Some((archivo, texto)) = archivos::leer(&ventana, ruta, &abrir)? else { return Ok(None) };
    let objetivo = audio::objetivos::importar(&app.dir_objetivos, &texto, &archivo)?;
    let vista = poner_objetivo(&app, Some(objetivo))?;
    Ok(Some((lista_objetivos(&app), vista)))
}

/// Resultado de crear una curva objetivo desde la medida y la EQ.
#[derive(serde::Serialize)]
pub struct CreacionObjetivo {
    /// Nivel de la recta de los agudos (dB respecto a 1 kHz).
    nivel_agudos_db: f64,
    /// Al guardar: la lista nueva (con la curva ya elegida).
    lista: Option<ListaObjetivos>,
    /// La vista del PEQ con la curva creada como objetivo.
    vista: VistaPeq,
}

/// Crea una curva objetivo con la respuesta de los auriculares (la medida
/// de `config`) con su EQ aplicada, suavizada y con los agudos en recta.
/// Sin `nombre` solo la previsualiza (se dibuja, no se guarda ni se elige);
/// con `nombre` la guarda entre las importadas y la deja elegida.
#[tauri::command]
pub fn objetivo_desde_eq(
    app: State<'_, App>,
    config: peq::Config,
    opciones: audio::objetivos::OpcionesCrear,
    nombre: Option<String>,
) -> R<CreacionObjetivo> {
    let config = config.saneada();
    let medida = config.medida.clone().ok_or("Carga primero la respuesta de los auriculares (la medida sin EQ)")?;
    let fs = f64::from(app.frecuencia_peq());
    let rejilla = audio::objetivos::rejilla();
    // Con el PEQ apagado, la curva se crea igualmente con sus filtros.
    let eq = peq::Config { activado: true, ..config }.respuesta_db(fs, &rejilla);
    let creada = audio::objetivos::crear(&medida, &rejilla, &eq, &opciones)?;
    let nivel_agudos_db = creada.nivel_agudos_db;
    let Some(n) = nombre_dado(nombre) else {
        let vista = vista_con_previa(&app, creada.puntos);
        return Ok(CreacionObjetivo { nivel_agudos_db, lista: None, vista });
    };
    let suavizado = if opciones.suavizado == 0 { "sin suavizar".to_string() } else { format!("suavizado 1/{} oct", opciones.suavizado) };
    let origen = format!(
        "Creada de {} con su EQ, {suavizado}, agudos desde {:.1} kHz a {nivel_agudos_db:+.1} dB",
        medida.nombre,
        opciones.corte_hz / audio::HZ_POR_KHZ,
    );
    let (lista, vista) = guardar_y_elegir(&app, &n, &creada.puntos, &origen)?;
    Ok(CreacionObjetivo { nivel_agudos_db, lista: Some(lista), vista })
}

/// El editor «Ecualizar curva…»: una curva base (objetivo o la medida
/// cargada) con filtros propios, que no tocan el sonido.
#[derive(serde::Deserialize)]
pub struct EdicionCurva {
    /// Id de una curva objetivo, o `"medida"` para la medida cargada.
    base: String,
    bandas: Vec<peq::Banda>,
}

/// La curva editada y el comentario que dice de dónde sale.
fn curva_editada(app: &App, e: &EdicionCurva) -> R<(Vec<[f64; 2]>, String)> {
    let (nombre, puntos) = if e.base == "medida" {
        let m = bloquear(&app.peq).medida.clone().ok_or("No hay medida de auriculares cargada")?;
        (m.nombre, m.puntos)
    } else {
        let o = audio::objetivos::buscar(&app.dir_objetivos, &e.base).ok_or("Esa curva objetivo ya no existe")?;
        (o.nombre, o.puntos)
    };
    let (puntos, usadas) = audio::objetivos::ecualizar(&puntos, &e.bandas)?;
    let origen = if usadas.is_empty() {
        format!("Copia de {nombre}")
    } else {
        format!("{nombre} ecualizada con {} filtros: {}", usadas.len(), audio::objetivos::describir_filtros(&usadas))
    };
    Ok((puntos, origen))
}

/// Resultado del editor de curvas.
#[derive(serde::Serialize)]
pub struct EdicionObjetivo {
    /// Al guardar: la lista nueva (con la curva ya elegida).
    lista: Option<ListaObjetivos>,
    vista: VistaPeq,
}

/// Sin `nombre`, previsualiza la curva editada en la gráfica (en verde, en
/// lugar de la curva objetivo elegida); con `nombre`, la guarda entre las
/// importadas y la deja elegida.
#[tauri::command]
pub fn objetivo_editar(app: State<'_, App>, edicion: EdicionCurva, nombre: Option<String>) -> R<EdicionObjetivo> {
    let (puntos, origen) = curva_editada(&app, &edicion)?;
    Ok(match nombre_dado(nombre) {
        Some(n) => {
            let (lista, vista) = guardar_y_elegir(&app, &n, &puntos, &origen)?;
            EdicionObjetivo { lista: Some(lista), vista }
        }
        None => EdicionObjetivo { lista: None, vista: vista_con_previa(&app, puntos) },
    })
}

/// Exporta la curva editada a un archivo: CSV de AutoEq (`frequency,raw`)
/// o TXT con tabuladores (squig.link, REW), según la extensión elegida.
/// Devuelve la ruta, o `None` si se cancela.
#[tauri::command]
pub async fn objetivo_exportar(ventana: tauri::Window, app: State<'_, App>, edicion: EdicionCurva, nombre: String) -> R<Option<String>> {
    let (puntos, origen) = curva_editada(&app, &edicion)?;
    let base = audio::objetivos::nombre_archivo(&nombre).unwrap_or_else(|| "Curva".into());
    let Some(ruta) = archivos::elegir_destino(&ventana, "Exportar la curva", &format!("{base}.csv"), &[CSV, TXT]) else {
        return Ok(None);
    };
    let csv = !archivos::con_extension(&ruta, "txt");
    archivos::escribir(&ruta, &audio::objetivos::texto_curva(&puntos, csv, &origen))?;
    Ok(Some(ruta.display().to_string()))
}

/// Guarda la medida de auriculares cargada (de AutoEQ o de un archivo) tal
/// cual llegó, sin remuestrear ni normalizar, para abrirla en squig.link o
/// REW: TXT con tabuladores o CSV `frequency,raw`, según la extensión.
/// Opción de depuración. Devuelve la ruta, o `None` si se cancela.
#[tauri::command]
pub async fn medida_exportar(ventana: tauri::Window, app: State<'_, App>) -> R<Option<String>> {
    let m = bloquear(&app.peq).medida.clone().ok_or("No hay medida de auriculares cargada")?;
    // Sin la extensión del archivo de origen (solo las de medidas: un
    // modelo como «HD 6.5» lleva puntos) ni la marca « (AutoEQ)».
    let mut base = m.nombre.trim();
    if let Some((nombre, ext)) = base.rsplit_once('.') {
        if ["txt", "csv", "frd", "dat"].iter().any(|e| ext.eq_ignore_ascii_case(e)) {
            base = nombre;
        }
    }
    let base = audio::objetivos::nombre_archivo(base.trim_end_matches(" (AutoEQ)")).unwrap_or_else(|| "Medida".into());
    let Some(ruta) = archivos::elegir_destino(&ventana, "Exportar la medida", &format!("{base}.txt"), &[TXT, CSV]) else {
        return Ok(None);
    };
    let csv = archivos::con_extension(&ruta, "csv");
    archivos::escribir(&ruta, &audio::objetivos::texto_curva(&m.puntos, csv, &format!("Medida: {}", m.nombre)))?;
    Ok(Some(ruta.display().to_string()))
}

/// Borra una curva objetivo importada; si era la elegida, no queda ninguna.
#[tauri::command]
pub fn objetivo_borrar(app: State<'_, App>, id: String) -> R<(ListaObjetivos, VistaPeq)> {
    audio::objetivos::borrar(&app.dir_objetivos, &id)?;
    let era_la_elegida = bloquear(&app.objetivo).as_ref().is_some_and(|o| o.id == id);
    let vista = if era_la_elegida { poner_objetivo(&app, None)? } else { vista_peq(&app, app.peq_actual()) };
    Ok((lista_objetivos(&app), vista))
}
