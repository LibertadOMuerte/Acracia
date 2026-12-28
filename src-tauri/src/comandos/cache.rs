//! Opciones › Sistema › Caché: cuánto disco puede usar el programa
//! (`cache.rs`).

use serde::Serialize;
use tauri::State;

use crate::cache::{self, Ajustes};
use crate::{bib, bloquear, poner_ajuste_json, App, R};

#[derive(Serialize)]
pub struct Resumen {
    #[serde(flatten)]
    ajustes: Ajustes,
    /// Lo que ocupa ahora (bytes).
    usado: u64,
}

#[tauri::command]
pub async fn cache_obtener(app: State<'_, App>) -> R<Resumen> {
    let ajustes = *bloquear(&app.cache.ajustes);
    let rutas = app.cache.rutas.clone();
    let usado = tauri::async_runtime::spawn_blocking(move || rutas.iter().map(|r| cache::ocupa(r)).sum()).await.map_err(|e| e.to_string())?;
    Ok(Resumen { ajustes, usado })
}

/// Cambia el tamaño. Con otro tamaño, lo contestado sobre la biblioteca que
/// no cabía ya no vale: se vuelve a preguntar si hace falta.
#[tauri::command]
pub fn cache_definir(app: State<'_, App>, mib: u32) -> R<()> {
    let actuales = *bloquear(&app.cache.ajustes);
    let nuevos = Ajustes { mib, preamp_entero: None }.saneados();
    if nuevos.mib == actuales.mib {
        return Ok(());
    }
    aplicar(&app, nuevos)
}

/// La respuesta al aviso: guardar los picos de toda la biblioteca aunque
/// pasen de su parte, o solo los que caben.
#[tauri::command]
pub fn cache_preamp_entero(app: State<'_, App>, entero: bool) -> R<()> {
    let ajustes = Ajustes { preamp_entero: Some(entero), ..*bloquear(&app.cache.ajustes) };
    aplicar(&app, ajustes)
}

fn aplicar(app: &App, ajustes: Ajustes) -> R<()> {
    poner_ajuste_json(&bib(app), cache::CLAVE, &ajustes)?;
    *bloquear(&app.cache.ajustes) = ajustes;
    app.motor.enviar(crate::audio::motor::Comando::Cache(ajustes));
    if let Some(p) = &app.cache.poda {
        p.tope(ajustes.reparto().miniaturas);
    }
    Ok(())
}
