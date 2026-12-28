//! Enviar un archivo o una carpeta a la Papelera de reciclaje.
//!
//! Nunca borra para siempre: si la unidad no tiene Papelera (de red, muchas
//! memorias USB, o apagada en sus propiedades) no toca nada y lo dice.

use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fallo {
    SinPapelera,
    Otro(String),
}

/// `ventana`: la dueña de los avisos que pueda abrir Windows (su `HWND`).
#[cfg(windows)]
pub fn enviar(ruta: &Path, ventana: isize) -> Result<(), Fallo> {
    let ruta = ruta.to_path_buf();
    // El explorador pide un hilo de apartamento único: uno propio, que nadie haya preparado de otra forma.
    std::thread::spawn(move || explorador::enviar(&ruta, ventana)).join().unwrap_or_else(|_| Err(Fallo::Otro("Falló el envío a la Papelera".into())))
}

/// La Papelera del escritorio, con la orden de GLib.
#[cfg(not(windows))]
pub fn enviar(ruta: &Path, _ventana: isize) -> Result<(), Fallo> {
    let salida = std::process::Command::new("gio").args(["trash", "--"]).arg(ruta).output().map_err(|e| Fallo::Otro(e.to_string()))?;
    if salida.status.success() {
        return Ok(());
    }
    Err(Fallo::Otro(String::from_utf8_lossy(&salida.stderr).trim().to_string()))
}

#[cfg(windows)]
mod explorador {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use windows::core::{implement, Ref, Result, HRESULT, PCWSTR};
    use windows::Win32::Foundation::{E_ABORT, HWND};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{
        FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName,
        FILEOPERATION_FLAGS, FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
        TSF_DELETE_RECYCLE_IF_POSSIBLE,
    };

    use super::Fallo;

    /// A la Papelera, sin preguntas ni ventanas de progreso, y se puede
    /// deshacer desde el Explorador. Si Windows fuera a borrar para siempre
    /// algo que no cabe en la Papelera, pregunta él.
    const OPCIONES: FILEOPERATION_FLAGS = FILEOPERATION_FLAGS(
        FOFX_RECYCLEONDELETE.0 | FOFX_ADDUNDORECORD.0 | FOF_NOCONFIRMATION.0 | FOF_SILENT.0 | FOF_NOERRORUI.0 | FOF_WANTNUKEWARNING.0,
    );

    pub fn enviar(ruta: &Path, ventana: isize) -> std::result::Result<(), Fallo> {
        let otro = |e: windows::core::Error| Fallo::Otro(e.message());
        // SAFETY: COM se abre y se cierra en este mismo hilo, y `enviar_con` suelta sus objetos antes.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().map_err(otro)?;
            let sin_papelera = Arc::new(AtomicBool::new(false));
            let hecho = enviar_con(ruta, ventana, &sin_papelera);
            CoUninitialize();
            if sin_papelera.load(Ordering::Relaxed) {
                return Err(Fallo::SinPapelera);
            }
            hecho.map_err(otro)?;
        }
        if ruta.exists() {
            return Err(Fallo::Otro("Windows no lo ha borrado (¿está en uso?)".into()));
        }
        Ok(())
    }

    unsafe fn enviar_con(ruta: &Path, ventana: isize, sin_papelera: &Arc<AtomicBool>) -> Result<()> {
        let texto: Vec<u16> = ruta.as_os_str().encode_wide().chain([0]).collect();
        let operacion: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        operacion.SetOperationFlags(OPCIONES)?;
        operacion.SetOwnerWindow(HWND(ventana as *mut _))?;
        let elemento: IShellItem = SHCreateItemFromParsingName(PCWSTR(texto.as_ptr()), None)?;
        let vigilante: IFileOperationProgressSink = Vigilante { sin_papelera: sin_papelera.clone() }.into();
        operacion.DeleteItem(&elemento, &vigilante)?;
        operacion.PerformOperations()
    }

    /// Windows avisa de cada elemento justo antes de borrarlo y dice si irá a
    /// la Papelera: si no, se cancela.
    #[implement(IFileOperationProgressSink)]
    struct Vigilante {
        sin_papelera: Arc<AtomicBool>,
    }

    impl IFileOperationProgressSink_Impl for Vigilante_Impl {
        fn PreDeleteItem(&self, opciones: u32, _: Ref<'_, IShellItem>) -> Result<()> {
            if opciones & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
                self.sin_papelera.store(true, Ordering::Relaxed);
                return Err(E_ABORT.into());
            }
            Ok(())
        }

        fn PostDeleteItem(&self, _: u32, _: Ref<'_, IShellItem>, _: HRESULT, _: Ref<'_, IShellItem>) -> Result<()> {
            Ok(())
        }

        // Lo demás no ocurre al borrar.
        fn StartOperations(&self) -> Result<()> {
            Ok(())
        }
        fn FinishOperations(&self, _: HRESULT) -> Result<()> {
            Ok(())
        }
        fn PreRenameItem(&self, _: u32, _: Ref<'_, IShellItem>, _: &PCWSTR) -> Result<()> {
            Ok(())
        }
        fn PostRenameItem(&self, _: u32, _: Ref<'_, IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<'_, IShellItem>) -> Result<()> {
            Ok(())
        }
        fn PreMoveItem(&self, _: u32, _: Ref<'_, IShellItem>, _: Ref<'_, IShellItem>, _: &PCWSTR) -> Result<()> {
            Ok(())
        }
        fn PostMoveItem(&self, _: u32, _: Ref<'_, IShellItem>, _: Ref<'_, IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<'_, IShellItem>) -> Result<()> {
            Ok(())
        }
        fn PreCopyItem(&self, _: u32, _: Ref<'_, IShellItem>, _: Ref<'_, IShellItem>, _: &PCWSTR) -> Result<()> {
            Ok(())
        }
        fn PostCopyItem(&self, _: u32, _: Ref<'_, IShellItem>, _: Ref<'_, IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<'_, IShellItem>) -> Result<()> {
            Ok(())
        }
        fn PreNewItem(&self, _: u32, _: Ref<'_, IShellItem>, _: &PCWSTR) -> Result<()> {
            Ok(())
        }
        fn PostNewItem(&self, _: u32, _: Ref<'_, IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<'_, IShellItem>) -> Result<()> {
            Ok(())
        }
        fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> {
            Ok(())
        }
        fn ResetTimer(&self) -> Result<()> {
            Ok(())
        }
        fn PauseTimer(&self) -> Result<()> {
            Ok(())
        }
        fn ResumeTimer(&self) -> Result<()> {
            Ok(())
        }
    }
}

#[cfg(all(test, windows))]
mod pruebas {
    use super::*;

    /// Con la Papelera de verdad y archivos temporales.
    #[test]
    fn envia_un_archivo_y_una_carpeta() {
        let dir = std::env::temp_dir().join(format!("acracia-papelera-{}", std::process::id()));
        let album = dir.join("Álbum de prueba");
        std::fs::create_dir_all(&album).unwrap();
        let (suelto, dentro) = (dir.join("canción.wav"), album.join("01.wav"));
        for a in [&suelto, &dentro] {
            std::fs::write(a, b"prueba").unwrap();
        }
        assert_eq!(enviar(&suelto, 0), Ok(()));
        assert!(!suelto.exists());
        assert_eq!(enviar(&album, 0), Ok(()));
        assert!(!album.exists());
        assert!(matches!(enviar(&suelto, 0), Err(Fallo::Otro(_))));
        std::fs::remove_dir(&dir).unwrap();
    }
}
