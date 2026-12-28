//! El vigía con archivos de verdad en carpetas temporales y plazos cortos.
use std::sync::mpsc::Receiver;

use super::*;
use crate::biblioteca::tests::temporal;

const RAPIDO: Plazos = Plazos {
    arranque: Duration::ZERO,
    reposo: Duration::from_millis(150),
    tope: Duration::from_millis(600),
    revision: Duration::from_millis(800),
};
const PACIENCIA: Duration = Duration::from_secs(10);
/// De sobra para que, con los plazos de `RAPIDO`, un cambio se hubiera notado.
const SILENCIO: Duration = Duration::from_millis(1500);

struct Banco {
    musica: PathBuf,
    biblioteca: Arc<Mutex<Biblioteca>>,
    cambios: Receiver<Cambio>,
    vigia: Vigia,
}

/// Un WAV corto con la fecha de ayer, como uno copiado.
fn wav(ruta: &Path) {
    wav_de(ruta, 2205);
}

pub(crate) fn wav_de(ruta: &Path, frames: usize) {
    let datos = vec![0u8; frames * 4];
    let mut b = b"RIFF".to_vec();
    b.extend_from_slice(&(36 + datos.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    for (v, n) in [(1u32, 2), (2, 2), (44_100, 4), (176_400, 4), (4, 2), (16, 2)] {
        b.extend_from_slice(&v.to_le_bytes()[..n]);
    }
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(datos.len() as u32).to_le_bytes());
    b.extend_from_slice(&datos);
    std::fs::create_dir_all(ruta.parent().unwrap()).unwrap();
    std::fs::write(ruta, b).unwrap();
    let ayer = std::time::SystemTime::now() - Duration::from_secs(86_400);
    std::fs::File::options().write(true).open(ruta).unwrap().set_modified(ayer).unwrap();
}

fn banco(nombre: &str, antes: &[&str]) -> Banco {
    let dir = temporal(&format!("vigia-{nombre}"));
    let musica = dir.join("musica");
    std::fs::create_dir_all(&musica).unwrap();
    for a in antes {
        wav(&musica.join(a));
    }
    let mut b = Biblioteca::abrir(&dir.join("b.sqlite3")).unwrap();
    b.agregar_carpeta(musica.to_str().unwrap()).unwrap();
    assert_eq!(b.escanear().nuevas, antes.len());
    let biblioteca = Arc::new(Mutex::new(b));
    let (tx, cambios) = mpsc::channel();
    let vigia = iniciar_con(biblioteca.clone(), move |c| tx.send(c).unwrap(), RAPIDO);
    Banco { musica, biblioteca, cambios, vigia }
}

impl Banco {
    fn rutas(&self) -> Vec<String> {
        let quitar = format!("{}{}", self.musica.display(), std::path::MAIN_SEPARATOR);
        let mut v: Vec<String> = bloquear(&self.biblioteca).pistas().into_iter().map(|p| p.ruta.replace(&quitar, "").replace('\\', "/")).collect();
        v.sort();
        v
    }

    /// Espera a que la biblioteca tenga justo estas pistas.
    fn hasta(&self, quiero: &[&str]) {
        let inicio = Instant::now();
        while self.rutas() != quiero {
            assert!(inicio.elapsed() < PACIENCIA, "hay {:?}, se esperaba {quiero:?}", self.rutas());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn callado(&self) {
        assert_eq!(self.cambios.recv_timeout(SILENCIO).ok(), None);
    }

    fn asentar(&self) {
        std::thread::sleep(SILENCIO);
        while self.cambios.try_recv().is_ok() {}
    }
}

#[test]
fn anadir_borrar_y_renombrar_se_notan_solos() {
    let b = banco("todo", &["viejo/1.wav"]);
    b.asentar();
    wav(&b.musica.join("nuevo/1.wav"));
    wav(&b.musica.join("nuevo/2.wav"));
    b.hasta(&["nuevo/1.wav", "nuevo/2.wav", "viejo/1.wav"]);
    std::fs::remove_file(b.musica.join("nuevo/2.wav")).unwrap();
    b.hasta(&["nuevo/1.wav", "viejo/1.wav"]);
    // Renombrar una carpeta, meter una ya llena y borrar otra entera.
    std::fs::rename(b.musica.join("nuevo"), b.musica.join("otro")).unwrap();
    b.hasta(&["otro/1.wav", "viejo/1.wav"]);
    b.asentar();
    std::fs::rename(b.musica.join("otro"), b.musica.join("nuevo")).unwrap();
    assert_eq!(b.cambios.recv_timeout(PACIENCIA).unwrap(), Cambio { movidas: 1, ..Default::default() });
    std::fs::rename(b.musica.join("nuevo"), b.musica.join("otro")).unwrap();
    b.hasta(&["otro/1.wav", "viejo/1.wav"]);
    let fuera = b.musica.parent().unwrap().join("fuera");
    wav(&fuera.join("cd1/1.wav"));
    std::fs::rename(&fuera, b.musica.join("movido")).unwrap();
    b.hasta(&["movido/cd1/1.wav", "otro/1.wav", "viejo/1.wav"]);
    std::fs::remove_dir_all(b.musica.join("viejo")).unwrap();
    b.hasta(&["movido/cd1/1.wav", "otro/1.wav"]);
}

#[test]
fn al_abrir_se_nota_lo_que_cambio_con_el_programa_cerrado() {
    let b = banco("abrir", &["1.wav", "2.wav"]);
    // Entre el escaneo del banco y la primera mirada.
    wav(&b.musica.join("3.wav"));
    std::fs::remove_file(b.musica.join("1.wav")).unwrap();
    b.hasta(&["2.wav", "3.wav"]);
}

#[test]
fn lo_que_no_es_musica_no_avisa_y_la_portada_si() {
    let b = banco("portada", &["a/1.wav"]);
    b.asentar();
    std::fs::write(b.musica.join("a/notas.txt"), b"x").unwrap();
    std::fs::remove_file(b.musica.join("a/notas.txt")).unwrap();
    b.callado();
    std::fs::write(b.musica.join("a/Cover.JPG"), b"x").unwrap();
    assert_eq!(b.cambios.recv_timeout(PACIENCIA).unwrap(), Cambio { portadas: true, ..Default::default() });
}

#[test]
fn un_disco_desconectado_conserva_sus_pistas_y_al_volver_se_pone_al_dia() {
    let b = banco("disco", &["1.wav", "2.wav"]);
    b.asentar();
    let fuera = b.musica.with_extension("fuera");
    std::fs::rename(&b.musica, &fuera).unwrap();
    b.callado();
    assert_eq!(b.rutas().len(), 2);
    // El punto de montaje queda, pero vacío.
    std::fs::create_dir(&b.musica).unwrap();
    b.callado();
    assert_eq!(b.rutas().len(), 2);
    std::fs::rename(&b.musica, b.musica.with_extension("vacia")).unwrap();
    std::fs::remove_file(fuera.join("1.wav")).unwrap();
    wav(&fuera.join("3.wav"));
    std::fs::rename(&fuera, &b.musica).unwrap();
    b.hasta(&["2.wav", "3.wav"]);
    // Y sigue vigilada.
    wav(&b.musica.join("4.wav"));
    b.hasta(&["2.wav", "3.wav", "4.wav"]);
}

#[test]
fn un_archivo_a_medias_acaba_entrando() {
    let b = banco("medias", &[]);
    b.asentar();
    let (ruta, modelo) = (b.musica.join("1.wav"), b.musica.parent().unwrap().join("modelo.wav"));
    wav(&modelo);
    let datos = std::fs::read(&modelo).unwrap();
    std::fs::write(&ruta, &datos[..10]).unwrap();
    std::thread::sleep(SILENCIO);
    assert!(b.rutas().is_empty());
    std::fs::write(&ruta, &datos).unwrap();
    b.hasta(&["1.wav"]);
    // Tocado hace un instante: queda pendiente y la revisión termina guardando su fecha.
    let inicio = Instant::now();
    while bloquear(&b.biblioteca).preparar_escaneo().unwrap().conocidos.values().any(|m| *m < 0) {
        assert!(inicio.elapsed() < PACIENCIA);
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn apagada_no_mira_y_al_encenderla_se_pone_al_dia() {
    let b = banco("apagar", &["1.wav"]);
    b.asentar();
    guardar(&bloquear(&b.biblioteca), false).unwrap();
    assert!(!activa(&bloquear(&b.biblioteca)));
    b.vigia.activar(false);
    std::thread::sleep(Duration::from_millis(100));
    wav(&b.musica.join("2.wav"));
    b.callado();
    b.vigia.activar(true);
    b.hasta(&["1.wav", "2.wav"]);
}

#[test]
fn una_carpeta_nueva_de_la_biblioteca_se_vigila() {
    let b = banco("carpeta", &["1.wav"]);
    b.asentar();
    let otra = b.musica.parent().unwrap().join("otra");
    std::fs::create_dir(&otra).unwrap();
    bloquear(&b.biblioteca).agregar_carpeta(otra.to_str().unwrap()).unwrap();
    b.vigia.carpetas();
    std::thread::sleep(Duration::from_millis(100));
    wav(&otra.join("2.wav"));
    assert_eq!(b.cambios.recv_timeout(PACIENCIA).unwrap().nuevas, 1);
}

#[test]
fn una_copia_larga_se_mira_cada_tope() {
    let t = Instant::now();
    let mut p = Pendiente::default();
    assert_eq!(p.cuando(&RAPIDO), None);
    p.anotar(t);
    assert_eq!(p.cuando(&RAPIDO), Some(t + RAPIDO.reposo));
    p.anotar(t + RAPIDO.tope);
    assert_eq!(p.cuando(&RAPIDO), Some(t + RAPIDO.tope));
}

#[test]
fn con_nombre_corto_se_mira_la_carpeta_de_encima() {
    let raices = HashMap::from([("/m~1/musica".to_string(), None)]);
    let corto = |r: &str| sin_nombre_corto(PathBuf::from(r), &raices);
    assert_eq!(corto("/m~1/musica/a/ALBUM~1/1.flac"), Path::new("/m~1/musica/a"));
    assert_eq!(corto("/m~1/musica/a/1.flac"), Path::new("/m~1/musica/a/1.flac"));
}
