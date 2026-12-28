//! Archivos WAV de verdad (sin etiquetas) y pistas apuntadas a mano (con ellas).
use std::path::PathBuf;
use std::time::Duration;

use super::super::tests::temporal;
use super::super::vigia::pruebas::wav_de;
use super::super::{Biblioteca, ResumenEscaneo};
use super::*;

struct Banco {
    musica: PathBuf,
    b: Biblioteca,
    lista: i64,
}

fn banco(nombre: &str, archivos: &[(&str, usize)]) -> Banco {
    let dir = temporal(&format!("movidas-{nombre}"));
    let musica = dir.join("musica");
    std::fs::create_dir_all(&musica).unwrap();
    let mut b = Biblioteca::abrir(&dir.join("b.sqlite3")).unwrap();
    for (a, frames) in archivos {
        wav_de(&musica.join(a), *frames);
    }
    b.agregar_carpeta(musica.to_str().unwrap()).unwrap();
    assert_eq!(b.escanear().nuevas, archivos.len());
    let lista = b.lista_crear("Lista").unwrap();
    Banco { musica, b, lista }
}

impl Banco {
    fn ruta(&self, a: &str) -> String {
        a.split('/').fold(self.musica.clone(), |r, parte| r.join(parte)).to_string_lossy().into_owned()
    }

    /// La mete en la lista, el historial y los informes de calidad.
    fn usar(&self, a: &str) {
        let ruta = self.ruta(a);
        let id = self.b.id_de_ruta(&ruta).unwrap();
        self.b.lista_agregar(self.lista, &[id]).unwrap();
        self.b.historial_apuntar(&ruta, 1).unwrap();
        self.b.db.execute("INSERT INTO calidad (ruta, mtime, version) SELECT ruta, mtime, 1 FROM pistas WHERE ruta = ?1", [&ruta]).unwrap();
    }

    fn mover(&self, de: &str, a: &str) {
        let a = PathBuf::from(self.ruta(a));
        std::fs::create_dir_all(a.parent().unwrap()).unwrap();
        std::fs::rename(self.ruta(de), a).unwrap();
    }

    /// Comprueba lo que se ve en la lista y en el historial (al revés: lo último, primero).
    fn ve(&self, quiero: &[&str]) {
        let quiero: Vec<String> = quiero.iter().map(|a| self.ruta(a)).collect();
        let lista: Vec<String> = self.b.lista_pistas(self.lista).unwrap().into_iter().map(|p| p.pista.ruta).collect();
        assert_eq!(lista, quiero);
        let mut historial: Vec<String> = self.b.historial().unwrap().into_iter().map(|p| p.pista.ruta).collect();
        historial.reverse();
        assert_eq!(historial, quiero);
    }

    fn pendientes(&self) -> usize {
        self.b.db.query_row("SELECT COUNT(*) FROM desaparecidas", [], |r| r.get(0)).unwrap()
    }

    /// Una pista con etiquetas, sin archivo.
    fn etiquetada(&self, ruta: &str, titulo: &str, artista: &str, numero: u32, mtime: i64) {
        self.b.db.execute(
            "INSERT INTO pistas (ruta, titulo, artista, album, artista_album, numero, duracion, frecuencia, bits, canales, formato, mtime)
             VALUES (?1, ?2, ?3, 'Disco', ?3, ?4, 200.123, 44100, 16, 2, 'FLAC', ?5)",
            params![ruta, titulo, artista, numero, mtime],
        ).unwrap();
    }

    /// Como el final de un escaneo: `idas` ya no están y `nuevas` acaban de llegar.
    fn pasar(&mut self, idas: &[&str], nuevas: &[&str]) -> usize {
        let juego = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<HashSet<_>>();
        let tx = self.b.db.transaction().unwrap();
        for r in idas {
            apuntar(&tx, r).unwrap();
            tx.execute("DELETE FROM pistas WHERE ruta = ?1", [r]).unwrap();
        }
        let n = seguir(&tx, &juego(idas), &juego(nuevas)).unwrap();
        podar(&tx).unwrap();
        tx.commit().unwrap();
        n
    }

    fn en_lista(&self) -> Vec<String> {
        self.b.lista_pistas(self.lista).unwrap().into_iter().map(|p| p.pista.ruta).collect()
    }
}

fn cuenta(r: &ResumenEscaneo) -> (usize, usize, usize, usize) {
    assert!(r.errores.is_empty(), "{:?}", r.errores);
    (r.nuevas, r.actualizadas, r.eliminadas, r.movidas)
}

#[test]
fn mover_y_renombrar_conserva_lista_historial_y_calidad() {
    let mut x = banco("mover", &[("a/1.wav", 3000), ("a/2.wav", 4000), ("a/3.wav", 5000)]);
    x.usar("a/1.wav");
    x.usar("a/2.wav");
    // Carpeta renombrada, y un archivo que además cambia de nombre (sin etiquetas: también de título).
    x.mover("a", "b");
    x.mover("b/2.wav", "c/Otra canción.wav");
    assert_eq!(cuenta(&x.b.escanear()), (0, 0, 0, 3));
    x.ve(&["b/1.wav", "c/Otra canción.wav"]);
    let informes: i64 = x.b.db.query_row("SELECT COUNT(*) FROM calidad c JOIN pistas p ON p.ruta = c.ruta AND p.mtime = c.mtime", [], |r| r.get(0)).unwrap();
    assert_eq!(informes, 2);
    assert_eq!(x.pendientes(), 0);
}

#[test]
fn la_que_vuelve_mas_tarde_en_otro_sitio_recupera_su_lugar() {
    let mut x = banco("tarde", &[("a/1.wav", 3000), ("a/2.wav", 4000)]);
    x.usar("a/1.wav");
    let fuera = x.musica.with_extension("fuera");
    std::fs::rename(x.ruta("a"), &fuera).unwrap();
    assert_eq!(cuenta(&x.b.escanear()), (0, 0, 2, 0));
    x.ve(&[]);
    // Solo se guardan las señas de la que alguien nombra.
    assert_eq!(x.pendientes(), 1);
    std::fs::rename(&fuera, x.ruta("z")).unwrap();
    assert_eq!(cuenta(&x.b.escanear()), (2, 0, 0, 0));
    x.ve(&["z/1.wav"]);
    assert_eq!(x.pendientes(), 0);
}

#[test]
fn copiada_primero_y_borrada_despues() {
    // Entre discos distintos, Windows copia y luego borra: puede caer en dos escaneos.
    let mut x = banco("copiar", &[("a/1.wav", 3000)]);
    x.usar("a/1.wav");
    std::fs::create_dir(x.ruta("b")).unwrap();
    std::fs::copy(x.ruta("a/1.wav"), x.ruta("b/1.wav")).unwrap();
    assert_eq!(x.b.escanear().nuevas, 1);
    std::fs::remove_file(x.ruta("a/1.wav")).unwrap();
    x.b.escanear();
    x.ve(&["b/1.wav"]);
}

#[test]
fn sin_etiquetas_y_con_dudas_no_se_adivina() {
    // Dos iguales en duración y fecha, renombradas a la vez: no se sabe cuál es cuál.
    let mut x = banco("dudas", &[("1.wav", 3000), ("2.wav", 3000), ("3.wav", 7000)]);
    let ayer = std::time::SystemTime::now() - Duration::from_secs(86_400);
    for a in ["1.wav", "2.wav"] {
        std::fs::File::options().write(true).open(x.ruta(a)).unwrap().set_modified(ayer).unwrap();
    }
    x.b.escanear();
    x.usar("1.wav");
    x.mover("1.wav", "x.wav");
    x.mover("2.wav", "y.wav");
    assert_eq!(cuenta(&x.b.escanear()), (2, 0, 2, 0));
    x.ve(&[]);
    // Y borrar una no la cambia por otra que ya estaba.
    x.usar("3.wav");
    std::fs::remove_file(x.ruta("3.wav")).unwrap();
    wav_de(&x.musica.join("w.wav"), 9000);
    assert_eq!(cuenta(&x.b.escanear()), (1, 0, 1, 0));
    x.ve(&[]);
}

#[test]
fn con_etiquetas_se_reconoce_aunque_cambien_la_fecha_y_el_artista() {
    let mut x = banco("etiquetas", &[]);
    x.etiquetada("/v/1.flac", "Nude", "Radiohead", 3, 10);
    x.b.lista_agregar(x.lista, &[x.b.id_de_ruta("/v/1.flac").unwrap()]).unwrap();
    // Reetiquetada y movida por otro programa.
    x.etiquetada("/n/03 Nude.flac", "NUDE", "Radio Head", 3, 99);
    assert_eq!(x.pasar(&["/v/1.flac"], &["/n/03 Nude.flac"]), 1);
    assert_eq!(x.en_lista(), ["/n/03 Nude.flac"]);
    // Se borra y queda una de otro artista con el mismo título y duración, que ya estaba: no es ella.
    x.etiquetada("/o/1.flac", "Nude", "Otra", 3, 99);
    assert_eq!(x.pasar(&["/n/03 Nude.flac"], &[]), 0);
    assert!(x.en_lista().is_empty());
}

#[test]
fn entre_varias_iguales_gana_la_mas_parecida() {
    let mut x = banco("parecida", &[]);
    for (r, n) in [("/v/5.flac", 5), ("/v/9.flac", 9)] {
        x.etiquetada(r, "Silencio", "A", n, 10);
        x.b.lista_agregar(x.lista, &[x.b.id_de_ruta(r).unwrap()]).unwrap();
    }
    x.etiquetada("/n/9.flac", "Silencio", "A", 9, 10);
    x.etiquetada("/n/5.flac", "Silencio", "A", 5, 10);
    assert_eq!(x.pasar(&["/v/5.flac", "/v/9.flac"], &["/n/9.flac", "/n/5.flac"]), 2);
    assert_eq!(x.en_lista(), ["/n/5.flac", "/n/9.flac"]);
}

#[test]
#[ignore = "Banco de carga, se ejecuta a mano"]
fn mover_una_biblioteca_grande() {
    const PISTAS: usize = 20_000;
    let mut x = banco("carga", &[]);
    let (mut idas, mut nuevas) = (Vec::new(), Vec::new());
    for i in 0..PISTAS {
        for (dir, v) in [("v", &mut idas), ("n", &mut nuevas)] {
            v.push(format!("/{dir}/{i}.flac"));
            x.b.db.execute(
                "INSERT INTO pistas (ruta, titulo, artista, album, artista_album, duracion, formato, mtime) VALUES (?1, ?2, 'a', 'b', 'a', ?3, 'FLAC', 5)",
                params![v[i], format!("t{i}"), 100.0 + (i % 3000) as f64 / 10.0],
            ).unwrap();
        }
        x.b.db.execute("INSERT INTO historial (ruta, fecha) VALUES (?1, 1)", [&idas[i]]).unwrap();
    }
    fn refs(v: &[String]) -> Vec<&str> {
        v.iter().map(String::as_str).collect()
    }
    let inicio = std::time::Instant::now();
    assert_eq!(x.pasar(&refs(&idas), &refs(&nuevas)), PISTAS);
    eprintln!("{PISTAS} movidas: {:?}", inicio.elapsed());
}
