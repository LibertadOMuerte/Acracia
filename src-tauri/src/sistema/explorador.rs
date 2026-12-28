//! Abrir una carpeta en el explorador de archivos con unos elementos
//! señalados.

use std::path::{Path, PathBuf};

/// `elementos` están directamente en `carpeta`. Si ya hay una ventana con
/// ella, Windows usa esa.
#[cfg(windows)]
pub fn mostrar(carpeta: &Path, elementos: &[PathBuf]) -> Result<(), String> {
    let (carpeta, elementos) = (carpeta.to_path_buf(), elementos.to_vec());
    // Como la Papelera: el explorador pide un hilo de apartamento único.
    std::thread::spawn(move || ventana::mostrar(&carpeta, &elementos))
        .join()
        .unwrap_or_else(|_| Err("No se pudo abrir la carpeta".into()))
}

/// En Linux no hay una forma común de señalar: solo se abre.
#[cfg(not(windows))]
pub fn mostrar(carpeta: &Path, _elementos: &[PathBuf]) -> Result<(), String> {
    std::process::Command::new("xdg-open").arg(carpeta).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(windows)]
mod ventana {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use windows::core::{Error, Result, PCWSTR};
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFindLastID, ILFree, SHOpenFolderAndSelectItems};

    /// Una ruta como la nombra el explorador.
    struct Lugar(*mut ITEMIDLIST);

    impl Lugar {
        fn de(ruta: &Path) -> Result<Self> {
            let texto: Vec<u16> = ruta.as_os_str().encode_wide().chain([0]).collect();
            // SAFETY: `texto` acaba en cero y vive hasta que vuelve la llamada.
            let lugar = unsafe { ILCreateFromPathW(PCWSTR(texto.as_ptr())) };
            if lugar.is_null() { Err(Error::from_win32()) } else { Ok(Self(lugar)) }
        }

        /// Su nombre dentro de la carpeta que lo contiene; vale mientras viva `self`.
        fn en_su_carpeta(&self) -> *const ITEMIDLIST {
            // SAFETY: `self.0` lo creó `ILCreateFromPathW` y no es nulo.
            unsafe { ILFindLastID(self.0) }
        }
    }

    impl Drop for Lugar {
        fn drop(&mut self) {
            // SAFETY: es suyo y se libera una sola vez.
            unsafe { ILFree(Some(self.0)) }
        }
    }

    pub fn mostrar(carpeta: &Path, elementos: &[PathBuf]) -> std::result::Result<(), String> {
        // SAFETY: COM se abre y se cierra en este mismo hilo.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().map_err(|e| e.message())?;
            let r = abrir(carpeta, elementos);
            CoUninitialize();
            r.map_err(|e| e.message())
        }
    }

    unsafe fn abrir(carpeta: &Path, elementos: &[PathBuf]) -> Result<()> {
        let carpeta = Lugar::de(carpeta)?;
        // Uno que acaba de desaparecer no impide señalar los demás.
        let lugares: Vec<Lugar> = elementos.iter().filter_map(|e| Lugar::de(e).ok()).collect();
        let nombres: Vec<*const ITEMIDLIST> = lugares.iter().map(Lugar::en_su_carpeta).collect();
        SHOpenFolderAndSelectItems(carpeta.0, Some(&nombres), 0)
    }
}

#[cfg(all(test, windows))]
mod pruebas {
    use super::*;

    #[test]
    #[ignore = "abre una ventana del Explorador"]
    fn senala_un_archivo_y_falla_sin_la_carpeta() {
        let dir = std::env::temp_dir().join(format!("acracia-explorador-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let archivo = dir.join("canción, con coma.wav");
        std::fs::write(&archivo, b"prueba").unwrap();
        assert_eq!(mostrar(&dir, &[archivo]), Ok(()));
        assert!(mostrar(&dir.join("no existe"), &[]).is_err());
    }
}
