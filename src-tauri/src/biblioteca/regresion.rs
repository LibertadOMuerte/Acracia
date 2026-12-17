//! Todas las pruebas usan bases temporales y archivos sintéticos.
use super::*;
use crate::audio::{motor::Motor, sacd};
use std::time::{Duration, Instant};

fn preparar(nombre: &str, n: i64) -> (Biblioteca, PathBuf) {
    let dir = super::tests::temporal(nombre);
    let b = Biblioteca::abrir(&dir.join("prueba.sqlite3")).unwrap();
    b.db.execute(
        "WITH RECURSIVE ids(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM ids WHERE i < ?1)
         INSERT INTO pistas(id,ruta,titulo,artista,album,artista_album,duracion,formato,mtime)
         SELECT i, 'ruta-'||i, 'pista-'||i, 'a','b','a',1,'FLAC',1 FROM ids WHERE ?1 > 0",
        [n],
    )
    .unwrap();
    (b, dir)
}

#[test]
fn consultar_la_cola_conserva_huecos_y_repeticiones() {
    let (b, _) = preparar("rutas-cola", 2);
    let rutas = ["ruta-2", "ausente", "ruta-1", "ruta-2"].map(String::from);
    assert_eq!(b.rutas_registradas(&rutas).unwrap(), [true, false, true, true]);
    assert!(b.rutas_registradas(&[]).unwrap().is_empty());
    b.db.execute_batch("ALTER TABLE pistas RENAME TO fuera").unwrap();
    assert!(b.rutas_registradas(&rutas).is_err());
}

#[test]
fn la_lectura_independiente_conserva_las_pistas_de_su_instantanea() {
    let (b, _) = preparar("instantanea", 2);
    let catalogo = b.leer_catalogo().unwrap();
    b.db.execute("DELETE FROM pistas WHERE id=1", []).unwrap();
    let originales = catalogo.para_mostrar();
    assert_eq!(originales.iter().map(|p| p.id).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(b.leer_pistas().unwrap()[0].id, 2);
}

#[test]
fn un_fallo_de_consulta_no_autoriza_bajas() {
    let (mut b, _) = preparar("consulta", 4);
    b.db.execute_batch("ALTER TABLE carpetas RENAME TO fuera")
        .unwrap();
    let resumen = b.escanear();
    assert!(!resumen.errores.is_empty());
    assert_eq!(resumen.eliminadas, 0);
    assert_eq!(b.rutas_de(&[1, 2, 3, 4]).unwrap().len(), 4);
}

#[test]
fn plan_obsoleto_y_subcarpeta_inaccesible() {
    let (mut b, dir) = preparar("obsoleto", 1);
    let lecturas = leer_cambios(b.preparar_escaneo().unwrap());
    b.agregar_carpeta(dir.to_str().unwrap()).unwrap();
    assert!(!b.aplicar_escaneo(lecturas).errores.is_empty());
    assert!(b.ruta_de(1).is_some());
    let sub = dir.join("sub");
    b.db.execute(
        "UPDATE pistas SET ruta=?1",
        [sub.join("a.flac").to_str().unwrap()],
    )
    .unwrap();
    let mut lecturas = leer_cambios(b.preparar_escaneo().unwrap());
    lecturas.ausentes.push(sub.to_string_lossy().into_owned());
    assert_eq!(b.aplicar_escaneo(lecturas).eliminadas, 0);
    assert!(b.ruta_de(1).is_some());
    assert_eq!(b.escanear().eliminadas, 1);
}

#[test]
fn una_fila_invalida_no_se_oculta_ni_autoriza_bajas() {
    let (mut b, _) = preparar("fila-invalida", 2);
    b.db.execute(
        "UPDATE pistas SET mtime='invalido', canales=-1 WHERE id=2",
        [],
    )
    .unwrap();
    assert!(b.leer_pistas().is_err());
    assert!(!b.escanear().errores.is_empty());
    assert_eq!(b.rutas_de(&[1, 2]).unwrap().len(), 2);
}

#[test]
fn lista_y_cola_no_aceptan_lotes_incompletos() {
    let (b, _) = preparar("lotes", 3);
    assert!(b.lista_crear_con_pistas("incompleta", &[1, 99, 3]).is_err());
    assert!(b.listas().unwrap().is_empty());
    assert!(b.rutas_de(&[99, 2, 3]).is_err());
    let id = b.lista_crear_con_pistas("válida", &[3, 1, 3]).unwrap();
    b.db.execute_batch(
        "CREATE TRIGGER fallo BEFORE INSERT ON lista_pistas
                       WHEN NEW.ruta='ruta-2' BEGIN SELECT RAISE(ABORT,'simulado'); END;",
    )
    .unwrap();
    assert!(b.lista_agregar(id, &[1, 2, 3]).is_err());
    assert!(b.lista_agregar(id, &[1, 99]).is_err());
    assert!(b.lista_agregar(id + 1, &[1]).is_err());
    let ids: Vec<_> = b
        .lista_pistas(id)
        .unwrap()
        .iter()
        .map(|x| x.pista.id)
        .collect();
    assert_eq!(ids, [3, 1, 3]);
    assert_eq!(
        b.rutas_de(&ids).unwrap(),
        ["ruta-3", "ruta-1", "ruta-3"].map(PathBuf::from)
    );
}

#[test]
fn restaurar_sacd_y_conservarlo_si_falla_la_relectura() {
    let (mut b, dir) = preparar("iso-sesion", 0);
    let iso = dir.join("disco.iso");
    let datos = sacd::pruebas::iso(&sacd::pruebas::tramas_prueba(5, 2), 2, &[2, 3], false);
    std::fs::write(&iso, datos).unwrap();
    b.agregar_carpeta(dir.to_str().unwrap()).unwrap();
    assert_eq!(b.escanear().nuevas, 2);
    assert_eq!(b.escanear().eliminadas, 0);
    let pista = sacd::ruta_virtual(&iso, 2);
    let s = historial::Sesion {
        rutas: vec![pista.to_string_lossy().into_owned()],
        indice: Some(0),
        segundos: 0.01,
    };
    b.poner_sesion(&s).unwrap();
    let m = Motor::iniciar("archivo:sin-abrir".into());
    crate::sesion::retomar(&b, &m);
    let inicio = Instant::now();
    while m.estado().ruta.is_none() {
        assert!(inicio.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(m.estado().ruta.as_ref(), s.rutas.first());
    assert_eq!(m.estado().posicion, s.segundos);
    assert!(m.cerrar(Duration::from_secs(3)));
    b.db.execute("UPDATE pistas SET mtime=-1", []).unwrap();
    std::fs::write(iso, b"lectura incompleta").unwrap();
    let resumen = b.escanear();
    assert!(!resumen.errores.is_empty());
    assert_eq!(resumen.eliminadas, 0);
    assert_eq!(b.pistas().len(), 2);
}

#[test]
#[ignore = "Banco local de carga, se ejecuta explícitamente en release"]
fn carga_masiva() {
    const PISTAS: i64 = 100_000;
    const RONDAS: usize = 5;
    let (b, dir) = preparar("carga", PISTAS);
    let ids: Vec<i64> = (1..=PISTAS).collect();
    let sesion = historial::Sesion {
        rutas: ids.iter().map(|id| format!("ruta-{id}")).collect(),
        indice: Some(0),
        segundos: 0.0,
    };
    let inicio = Instant::now();
    for _ in 0..RONDAS {
        b.poner_sesion(&sesion).unwrap();
    }
    let completa = inicio.elapsed();
    let inicio = Instant::now();
    for paso in 1..=RONDAS {
        b.poner_posicion(&historial::Posicion { indice: Some(0), segundos: paso as f64 }).unwrap();
    }
    let parcial = inicio.elapsed();
    let retomada = b.sesion();
    assert_eq!(retomada.segundos, RONDAS as f64);
    assert_eq!(retomada.rutas, sesion.rutas);
    eprintln!("{RONDAS} guardados de {PISTAS} pistas: cola completa {completa:?}, solo posición {parcial:?}");
    let inicio = Instant::now();
    let por_pista: Vec<_> = sesion.rutas.iter().map(|ruta| b.id_de_ruta(ruta).is_some()).collect();
    let separadas = inicio.elapsed();
    let inicio = Instant::now();
    let registradas = b.rutas_registradas(&sesion.rutas).unwrap();
    let juntas = inicio.elapsed();
    assert_eq!(por_pista, registradas);
    assert!(registradas.iter().all(|&presente| presente));
    eprintln!("Validar {PISTAS} rutas en SQLite: por separado {separadas:?}, en una lectura {juntas:?}");
    // Comparación con el camino anterior, misma conexión, índice y conjunto de pistas.
    let mut individual = Vec::new();
    let mut agrupado = Vec::new();
    for _ in 0..RONDAS {
        let lista = b.lista_crear("Comparación").unwrap();
        let inicio = Instant::now();
        for id in &ids[..500] {
            b.db.execute(
                "INSERT INTO lista_pistas (lista, ruta) SELECT ?1, ruta FROM pistas WHERE id = ?2",
                params![lista, id],
            )
            .unwrap();
        }
        individual.push(inicio.elapsed());
        let inicio = Instant::now();
        b.lista_agregar(lista, &ids[..500]).unwrap();
        agrupado.push(inicio.elapsed());
        assert_eq!(b.listas().unwrap()[0].pistas, 1000);
        b.lista_borrar(lista).unwrap();
    }
    individual.sort();
    agrupado.sort();
    eprintln!(
        "500 pistas, mediana individual {:?}, agrupada {:?}",
        individual[RONDAS / 2], agrupado[RONDAS / 2]
    );
    let lista = b.lista_crear("Carga").unwrap();
    let inicio = Instant::now();
    for _ in 0..10 {
        b.lista_agregar(lista, &ids).unwrap();
    }
    eprintln!("Un millón de entradas en 10 lotes: {:?}", inicio.elapsed());
    assert_eq!(b.listas().unwrap()[0].pistas, 1_000_000);
    let inicio = Instant::now();
    let rutas = b.rutas_de(&ids).unwrap();
    assert_eq!(rutas.len(), ids.len());
    assert_eq!(rutas.last().unwrap(), Path::new("ruta-100000"));
    eprintln!("Resolver 100 000 pistas: {:?}", inicio.elapsed());
    let mut lote = ids.clone();
    lote.push(-1);
    assert!(b.lista_agregar(lista, &lote).is_err());
    assert_eq!(b.listas().unwrap()[0].pistas, 1_000_000);
    assert_eq!(
        b.db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    drop(b);
    std::fs::remove_file(dir.join("prueba.sqlite3")).unwrap();
}
