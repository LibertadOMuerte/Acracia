//! Con archivos WAV de verdad en carpetas temporales y una papelera que es otra carpeta.
use super::super::escanear_sin_bloquear;
use super::super::tests::temporal;
use super::super::vigia::pruebas::wav_de;
use super::*;

struct Banco {
    dir: PathBuf,
    musica: PathBuf,
    b: Mutex<Biblioteca>,
}

/// Cada archivo, con una duración distinta (si no, serían copias).
fn banco(nombre: &str, archivos: &[&str]) -> Banco {
    const FRAMES: usize = 2205;
    let dir = temporal(&format!("bajas-{nombre}"));
    let musica = dir.join("musica");
    for (i, a) in archivos.iter().enumerate() {
        let ruta = musica.join(a);
        if es_audio(&ruta) {
            wav_de(&ruta, FRAMES * (i + 1));
        } else {
            std::fs::create_dir_all(ruta.parent().unwrap()).unwrap();
            std::fs::write(ruta, b"x").unwrap();
        }
    }
    let mut b = Biblioteca::abrir(&dir.join("b.sqlite3")).unwrap();
    b.agregar_carpeta(musica.to_str().unwrap()).unwrap();
    b.escanear();
    Banco { dir, musica, b: Mutex::new(b) }
}

impl Banco {
    fn ruta(&self, a: &str) -> String {
        a.split('/').fold(self.musica.clone(), |r, parte| r.join(parte)).to_string_lossy().into_owned()
    }

    fn id(&self, a: &str) -> i64 {
        bloquear(&self.b).id_de_ruta(&self.ruta(a)).unwrap_or_else(|| panic!("{a} no está"))
    }

    fn ids(&self, a: &[&str]) -> Vec<i64> {
        a.iter().map(|a| self.id(a)).collect()
    }

    fn ve(&self, quiero: &[&str]) {
        let mut hay: Vec<String> = bloquear(&self.b).pistas().into_iter().map(|p| p.ruta).collect();
        hay.sort();
        let mut quiero: Vec<String> = quiero.iter().map(|a| self.ruta(a)).collect();
        quiero.sort();
        assert_eq!(hay, quiero);
    }

    fn escanear(&self) -> ResumenEscaneo {
        let r = escanear_sin_bloquear(&self.b).unwrap();
        assert!(r.errores.is_empty(), "{:?}", r.errores);
        r
    }

    fn existe(&self, a: &str) -> bool {
        Path::new(&self.ruta(a)).exists()
    }

    /// Lo elimina con una papelera que mueve a otra carpeta; devuelve también lo que se le mandó.
    fn eliminar(&self, a: &[&str]) -> (Previa, Eliminadas, Vec<String>) {
        let previa = preparar(&self.b, &self.ids(a)).unwrap();
        let mandado = std::cell::RefCell::new(Vec::new());
        let papelera = |ruta: &Path| {
            let destino = self.dir.join(format!("papelera-{}", mandado.borrow().len()));
            mandado.borrow_mut().push(ruta.strip_prefix(&self.musica).unwrap().to_string_lossy().replace('\\', "/"));
            std::fs::rename(ruta, destino).map_err(|e| Fallo::Otro(e.to_string()))
        };
        let r = eliminar(&self.b, &previa.rutas, |_| {}, Some(&papelera)).unwrap();
        (previa, r, mandado.into_inner())
    }
}

#[test]
fn lo_quitado_no_vuelve_al_escanear_y_se_recupera_con_sus_listas() {
    let c = banco("quitar", &["A/1.wav", "A/2.wav", "B/3.wav"]);
    let (uno, tres) = (c.id("A/1.wav"), c.id("B/3.wav"));
    let lista = bloquear(&c.b).lista_crear_con_pistas("Lista", &[uno, tres, uno]).unwrap();
    bloquear(&c.b).historial_apuntar(&c.ruta("A/1.wav"), 1).unwrap();
    let en_lista = || bloquear(&c.b).lista_pistas(lista).unwrap().len();

    // Repetida, como puede llegar desde una lista.
    assert_eq!(bloquear(&c.b).quitar(&[uno, uno]).unwrap(), vec![c.ruta("A/1.wav")]);
    c.ve(&["A/2.wav", "B/3.wav"]);
    assert!(c.existe("A/1.wav"));
    assert_eq!(en_lista(), 1);
    assert!(bloquear(&c.b).historial().unwrap().is_empty());
    assert!(!c.escanear().hay_cambios());
    assert!(actualizar(&c.b, &Alcance::Rutas(vec![c.ruta("A").into()])).unwrap().1.is_empty());
    c.ve(&["A/2.wav", "B/3.wav"]);

    let resto = c.ids(&["A/2.wav", "B/3.wav"]);
    bloquear(&c.b).quitar(&resto).unwrap();
    let quitadas = bloquear(&c.b).quitadas().unwrap();
    assert_eq!(quitadas.len(), 2);
    let de_a = quitadas.iter().find(|q| q.canciones == 2).unwrap();
    assert_eq!(de_a.titulo, None);
    assert_eq!(quitadas.iter().find(|q| q.canciones == 1).unwrap().titulo.as_deref(), Some("3"));

    assert_eq!(recuperar(&c.b, &de_a.artista, &de_a.album).unwrap().nuevas, 2);
    c.ve(&["A/1.wav", "A/2.wav"]);
    assert_eq!(en_lista(), 2);
    assert_eq!(bloquear(&c.b).historial().unwrap().len(), 1);
    assert_eq!(bloquear(&c.b).quitadas().unwrap().len(), 1);
}

/// Un escaneo que ya había leído la pista cuando se quitó no la devuelve.
#[test]
fn lo_quitado_durante_un_escaneo_tampoco_vuelve() {
    let c = banco("carrera", &["A/1.wav", "A/2.wav"]);
    bloquear(&c.b).db.execute("UPDATE pistas SET mtime = 0", []).unwrap();
    let lecturas = super::super::leer_cambios(bloquear(&c.b).preparar_escaneo().unwrap());
    let id = c.id("A/1.wav");
    bloquear(&c.b).quitar(&[id]).unwrap();
    bloquear(&c.b).aplicar_escaneo(lecturas);
    c.ve(&["A/2.wav"]);
}

#[test]
fn con_la_que_se_quita_se_va_su_copia_oculta() {
    let c = banco("copia", &["A/1.wav"]);
    let id = c.id("A/1.wav");
    let copia = "INSERT INTO pistas (ruta, titulo, artista, album, artista_album, duracion, formato, mtime, duplicado_de)
                 VALUES ('/x/1.mp3', '1', 'a', 'A', 'a', 1.0, 'MP3', 0, ?1)";
    bloquear(&c.b).db.execute(copia, [id]).unwrap();
    assert!(preparar(&c.b, &[id]).unwrap().otra_copia);
    assert_eq!(bloquear(&c.b).quitar(&[id]).unwrap().len(), 2);
    c.ve(&[]);
    assert_eq!(bloquear(&c.b).quitadas().unwrap()[0].canciones, 1);
}

#[test]
fn un_album_entero_se_va_con_su_carpeta() {
    let c = banco("album", &["Artista/Disco/CD1/1.wav", "Artista/Disco/CD2/2.wav", "Artista/Disco/cover.jpg", "Artista/Disco/CD1/rip.log", "Artista/Otro/3.wav"]);
    let (previa, r, mandado) = c.eliminar(&["Artista/Disco/CD1/1.wav", "Artista/Disco/CD2/2.wav"]);
    assert_eq!((previa.rutas.len(), previa.carpetas, previa.disco_entero, previa.otra_copia), (2, 1, false, false));
    assert_eq!(mandado, vec!["Artista/Disco"]);
    assert_eq!(r, Eliminadas { canciones: 2, ..Default::default() });
    c.ve(&["Artista/Otro/3.wav"]);
    assert!(!c.escanear().hay_cambios());
}

#[test]
fn una_carpeta_con_algo_mas_se_queda() {
    for (n, otro) in ["A/2.wav", "A/vacaciones.jpg", "A/apuntes.txt", "A/video.mp4", "A/sub/tesis.docx"].iter().enumerate() {
        let c = banco(&format!("resto{n}"), &["A/1.wav", "A/cover.jpg", otro]);
        let (previa, r, mandado) = c.eliminar(&["A/1.wav"]);
        assert_eq!((previa.carpetas, r.canciones, mandado), (0, 1, vec!["A/1.wav".to_string()]), "{otro}");
        assert!(c.existe(otro) && c.existe("A/cover.jpg"), "{otro}");
    }
    // Ni la carpeta de música, aunque no quede nada más.
    let c = banco("raiz", &["1.wav", "cover.jpg"]);
    let (previa, _, mandado) = c.eliminar(&["1.wav"]);
    assert_eq!((previa.carpetas, mandado), (0, vec!["1.wav".to_string()]));
    assert!(c.existe("cover.jpg"));
}

#[cfg(unix)]
#[test]
fn una_carpeta_con_un_enlace_se_queda() {
    let c = banco("enlace", &["A/1.wav"]);
    let ajena = c.dir.join("ajena");
    std::fs::create_dir_all(&ajena).unwrap();
    std::os::unix::fs::symlink(&ajena, c.musica.join("A/enlace")).unwrap();
    let (previa, ..) = c.eliminar(&["A/1.wav"]);
    assert_eq!(previa.carpetas, 0);
    assert!(ajena.is_dir());
}

#[test]
fn si_la_carpeta_no_se_deja_van_los_archivos_uno_a_uno() {
    let c = banco("en-uso", &["A/1.wav", "A/2.wav", "A/cover.jpg"]);
    let previa = preparar(&c.b, &c.ids(&["A/1.wav", "A/2.wav"])).unwrap();
    assert_eq!(previa.carpetas, 1);
    let papelera = |ruta: &Path| {
        if ruta.is_dir() || ruta.ends_with("2.wav") {
            return Err(Fallo::Otro("en uso".into()));
        }
        std::fs::remove_file(ruta).map_err(|e| Fallo::Otro(e.to_string()))
    };
    let r = eliminar(&c.b, &previa.rutas, |_| {}, Some(&papelera)).unwrap();
    assert_eq!((r.canciones, r.errores.len()), (1, 1));
    c.ve(&["A/2.wav"]);
    // Con una canción sin borrar, su portada tampoco se va.
    assert!(c.existe("A/2.wav") && c.existe("A/cover.jpg"));
}

#[test]
fn sin_papelera_no_se_borra_nada_hasta_pedirlo_para_siempre() {
    let c = banco("sin-papelera", &["A/1.wav", "A/CD1/2.wav", "A/cover.jpg", "B/3.wav"]);
    let previa = preparar(&c.b, &c.ids(&["A/1.wav", "A/CD1/2.wav"])).unwrap();
    let soltadas = std::cell::Cell::new(0);
    let r = eliminar(&c.b, &previa.rutas, |r| soltadas.set(r.len()), Some(&|_: &Path| Err(Fallo::SinPapelera))).unwrap();
    assert_eq!((r.canciones, &r.sin_papelera, r.errores.len(), soltadas.get()), (0, &previa.rutas, 0, 2));
    c.ve(&["A/1.wav", "A/CD1/2.wav", "B/3.wav"]);

    let r = eliminar(&c.b, &r.sin_papelera, |_| {}, None).unwrap();
    assert_eq!(r, Eliminadas { canciones: 2, ..Default::default() });
    assert!(!c.existe("A") && c.existe("B/3.wav"));
    c.ve(&["B/3.wav"]);
}

/// Un SACD es un archivo con muchas pistas.
#[test]
fn de_un_sacd_se_va_el_disco_entero_y_se_dice() {
    let c = banco("sacd", &["A/1.wav"]);
    let iso = c.ruta("S/disco.iso");
    std::fs::create_dir_all(c.ruta("S")).unwrap();
    std::fs::write(&iso, b"x").unwrap();
    let pista = |n: usize| crate::audio::sacd::ruta_virtual(Path::new(&iso), n).to_string_lossy().into_owned();
    let ids: Vec<i64> = (1..=3).map(|n| super::super::tests::pista(&bloquear(&c.b), &pista(n))).collect();
    // Quitar una no toca a las demás, y borrar el archivo la olvida.
    bloquear(&c.b).quitar(&ids[..1]).unwrap();
    let previa = preparar(&c.b, &ids[1..2]).unwrap();
    assert_eq!((previa.rutas.clone(), previa.disco_entero, previa.carpetas), (vec![pista(2), pista(3)], true, 1));
    assert!(!preparar(&c.b, &ids[1..]).unwrap().disco_entero);
    let r = eliminar(&c.b, &previa.rutas, |_| {}, None).unwrap();
    assert_eq!((r.canciones, r.errores.len()), (2, 0));
    assert!(!c.existe("S"));
    c.ve(&["A/1.wav"]);
}

#[test]
fn no_se_borra_lo_que_no_esta_en_la_biblioteca() {
    let c = banco("ajeno", &["A/1.wav", "A/2.wav"]);
    let ajeno = c.dir.join("documento.wav");
    std::fs::write(&ajeno, b"x").unwrap();
    let rutas = [c.ruta("A/1.wav"), ajeno.to_string_lossy().into_owned()];
    assert!(eliminar(&c.b, &rutas, |_| panic!("no debe tocar la cola"), None).is_err());
    assert!(ajeno.exists() && c.existe("A/1.wav"));
}

/// Si se restaura desde la Papelera, vuelve a sus listas.
#[test]
fn lo_restaurado_de_la_papelera_vuelve_a_sus_listas() {
    let c = banco("restaurar", &["A/1.wav", "A/2.wav"]);
    let ids = c.ids(&["A/1.wav"]);
    let lista = bloquear(&c.b).lista_crear_con_pistas("Lista", &ids).unwrap();
    let (_, r, _) = c.eliminar(&["A/1.wav"]);
    assert_eq!(r.canciones, 1);
    assert!(bloquear(&c.b).lista_pistas(lista).unwrap().is_empty());
    std::fs::rename(c.dir.join("papelera-0"), c.ruta("A/1.wav")).unwrap();
    assert_eq!(c.escanear().nuevas, 1);
    assert_eq!(bloquear(&c.b).lista_pistas(lista).unwrap().len(), 1);
}
