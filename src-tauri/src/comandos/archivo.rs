//! El archivo de una pista: verlo en su carpeta, sus datos
//! (`biblioteca/ficha.rs`) y la medida de su sonoridad (`audio/pico.rs`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tauri::State;

use crate::audio::pico::{self, Volumen};
use crate::audio::sacd::archivo_real;
use crate::biblioteca::carpeta;
use crate::biblioteca::ficha::{self, Ficha};
use crate::sistema::explorador;
use crate::{bib, bloquear, App, R};

/// Para interrumpir la medida en curso: solo interesa la del archivo que se ve.
static MIDIENDO: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

/// Abre en el explorador la carpeta de estas pistas, con ellas señaladas.
#[tauri::command]
pub async fn ver_en_carpeta(app: State<'_, App>, ids: Vec<i64>) -> R<()> {
    let rutas = bib(&app).rutas_de(&ids)?;
    // Mirar un disco dormido o de red puede tardar.
    tauri::async_runtime::spawn_blocking(move || {
        let archivos: Vec<_> = rutas.iter().map(|r| archivo_real(r)).filter(|a| a.exists()).collect();
        let lugar = carpeta::donde_estan(&archivos).ok_or("El archivo no está en su sitio")?;
        explorador::mostrar(&lugar.carpeta, &lugar.elementos)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn archivo_ficha(app: State<'_, App>, id: i64) -> R<Ficha> {
    let ruta = bib(&app).rutas_de(&[id])?.remove(0);
    tauri::async_runtime::spawn_blocking(move || ficha::leer(&ruta)).await.map_err(|e| e.to_string())?
}

/// Mide la pista entera. Interrumpe la medida anterior.
#[tauri::command]
pub async fn archivo_medir(app: State<'_, App>, id: i64) -> R<Volumen> {
    let ruta = bib(&app).rutas_de(&[id])?.remove(0);
    let cancelar = Arc::new(AtomicBool::new(false));
    if let Some(anterior) = bloquear(&MIDIENDO).replace(cancelar.clone()) {
        anterior.store(true, Ordering::Relaxed);
    }
    tauri::async_runtime::spawn_blocking(move || pico::medir_volumen(&ruta, &cancelar)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn archivo_dejar_de_medir() {
    if let Some(anterior) = bloquear(&MIDIENDO).take() {
        anterior.store(true, Ordering::Relaxed);
    }
}
