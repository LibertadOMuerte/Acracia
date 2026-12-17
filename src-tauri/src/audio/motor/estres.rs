//! Carga de transporte y ecualización con reloj de salida simulado, sin DAC.
use super::{Comando, Estado, Motor, Reproduccion};
use crate::audio::peq::{Banda, Config, Tipo, BANDAS_MAX};
use crate::audio::senal::Resultado;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const PLAZO: Duration = Duration::from_secs(8);
const SONDEO: Duration = Duration::from_millis(5);
const RAFAGA: usize = 4_096;
const BUSQUEDAS: usize = 512;
const POSICIONES_S: usize = 17;
const DESTINO_S: f64 = 7.25;
const MARGEN_REANUDACION_S: f64 = 1.0;
const NIVELES_EQ: usize = 13;
const RUTAS_AUSENTES: usize = 128;
const BUSQUEDAS_POR_FORMATO: usize = 100;
// Recorrer puntos distintos de los primeros 2,5 segundos sin llegar al final de la pista.
const INTERVALO_MS: usize = 2500;
const SALTO_MS: usize = 470;

fn esperar(motor: &Motor, condicion: impl Fn(&Estado) -> bool) -> Estado {
    let inicio = Instant::now();
    loop {
        let estado = motor.estado();
        if condicion(&estado) {
            return estado;
        }
        assert!(
            inicio.elapsed() < PLAZO,
            "No llegó al estado esperado. {estado:?}"
        );
        std::thread::sleep(SONDEO);
    }
}

fn pista() -> PathBuf {
    let ruta = std::env::temp_dir().join(format!("acracia-filtros-{}.flac", std::process::id()));
    let creado = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=731:sample_rate=96000:duration=20",
            "-ac",
            "2",
        ])
        .arg(&ruta)
        .status()
        .unwrap();
    assert!(creado.success());
    ruta
}

fn filtros() -> Config {
    let bandas = (0..BANDAS_MAX)
        .map(|i| Banda {
            id: i as u32,
            tipo: Tipo::Campana,
            frecuencia: 30.0 * 2.0_f64.powf(i as f64 / 3.5),
            q: 2.0,
            ganancia_db: -2.0,
            activa: true,
        })
        .collect();
    Config {
        activado: true,
        preamp_auto: false,
        bandas,
        ..Config::default()
    }
}

#[test]
#[ignore = "Carga intensiva del motor con FFmpeg y reloj simulado"]
fn filtros_y_transporte() {
    let ruta = pista();
    let mut config = filtros();
    let motor = Motor::iniciar_con_peq("simulado-tr:".into(), config.clone());
    motor.enviar(Comando::Reproducir {
        cola: vec![ruta.clone()],
        indice: 0,
    });
    let antes = esperar(&motor, |e| e.posicion > 0.5);
    let inicio = Instant::now();
    for i in 0..RAFAGA {
        config.bandas[i % BANDAS_MAX].ganancia_db = -((i % NIVELES_EQ) as f64);
        motor.intentar_enviar(Comando::Peq(config.clone())).unwrap();
    }
    let despues = esperar(&motor, |e| e.posicion >= antes.posicion + 1.0);
    let transcurrido = inicio.elapsed();
    let senal = despues.ruta_senal.as_ref().unwrap();
    let informe = senal
        .comprobaciones
        .iter()
        .find(|c| c.titulo == "Tiempo real")
        .unwrap();
    eprintln!(
        "{RAFAGA} cambios con {BANDAS_MAX} bandas, avance de 1 s en {transcurrido:?}. {}",
        informe.detalle
    );
    assert_ne!(informe.resultado, Resultado::Mal, "{}", informe.detalle);
    assert!(despues.error.is_none());
    motor.enviar(Comando::Pausar);
    esperar(&motor, |e| e.reproduccion == Reproduccion::Pausado);
    let inicio = Instant::now();
    for i in 0..BUSQUEDAS {
        motor.enviar(Comando::Buscar((i % POSICIONES_S) as f64));
    }
    motor.enviar(Comando::Buscar(DESTINO_S));
    motor.enviar(Comando::Continuar);
    let e = esperar(&motor, |e| {
        e.reproduccion == Reproduccion::Reproduciendo && e.posicion >= DESTINO_S
    });
    assert!(e.posicion < DESTINO_S + MARGEN_REANUDACION_S && e.error.is_none(), "{e:?}");
    eprintln!(
        "{BUSQUEDAS} búsquedas y reanudación en {:?}",
        inicio.elapsed()
    );
    motor.enviar(Comando::Detener);
    esperar(&motor, |e| e.reproduccion == Reproduccion::Detenido);
    assert!(motor.cerrar(PLAZO));
    std::fs::remove_file(ruta).unwrap();
}

#[test]
fn ajustes_no_saltan_pausas_ni_cambios_de_control() {
    let (tx, rx) = std::sync::mpsc::channel();
    for cmd in [
        Comando::Buscar(2.0),
        Comando::Pausar,
        Comando::Buscar(3.0),
        Comando::Peq(filtros()),
    ] {
        tx.send(cmd).unwrap();
    }
    let mut pendiente = None;
    let (orden, _) = super::agrupar_ajustes(Comando::Buscar(1.0), &rx, &mut pendiente);
    assert!(matches!(orden, Comando::Buscar(2.0)));
    assert!(matches!(pendiente.take(), Some(Comando::Pausar)));
    let (orden, _) = super::agrupar_ajustes(rx.recv().unwrap(), &rx, &mut pendiente);
    assert!(matches!(orden, Comando::Buscar(3.0)));
    assert!(matches!(pendiente, Some(Comando::Peq(_))));
}

#[test]
#[ignore = "Genera audio multiformato, prueba búsquedas y recuperación de archivos incompletos"]
fn lectura_y_recuperacion() {
    use crate::audio::decodificador::Decodificador;
    use std::fs;
    let dir = std::env::temp_dir().join(format!("acracia-lectura-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let parcial = dir.join("corte.flac");
    let mut total = 0;
    let mut busquedas = 0;
    for (extension, codec) in [
        ("wav", "pcm_s24le"),
        ("wav", "pcm_f32le"),
        ("flac", "flac"),
        ("mp3", "libmp3lame"),
        ("m4a", "aac"),
        ("opus", "libopus"),
    ] {
        let ruta = dir.join(format!("{codec}.{extension}"));
        let creado = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=441:sample_rate=48000:duration=3",
                "-ac",
                "2",
                "-c:a",
                codec,
            ])
            .arg(&ruta)
            .status()
            .unwrap();
        assert!(creado.success(), "No se pudo generar {codec}");
        let mut dec = Decodificador::abrir(&ruta).unwrap();
        assert!(dec.buscar(f64::NAN).is_err());
        for n in 0..BUSQUEDAS_POR_FORMATO {
            let punto = ((n * SALTO_MS) % INTERVALO_MS) as f64 / crate::tiempo::MS_POR_SEGUNDO;
            dec.buscar(punto)
                .unwrap_or_else(|e| panic!("{codec} {punto} s: {e}"));
            busquedas += 1;
            assert!(dec.siguiente().unwrap().is_some(), "{codec}: {punto}");
        }
        drop(dec);
        let datos = fs::read(&ruta).unwrap();
        let truncada = parcial.with_extension(extension);
        for fin in [0, 1, 12, 64, datos.len() / 2, datos.len() - 1] {
            fs::write(&truncada, &datos[..fin]).unwrap();
            // Un archivo incompleto puede rechazarse o entregar su prefijo válido.
            if let Ok(mut d) = Decodificador::abrir(&truncada) {
                let limite = Instant::now() + PLAZO;
                while let Ok(Some(b)) = d.siguiente() {
                    assert!(
                        b.muestras() > 0 && Instant::now() < limite,
                        "{codec}: {fin}"
                    );
                }
            }
            total += 1;
        }
        if codec == "pcm_f32le" {
            let inicio = datos.windows(4).position(|w| w == b"data").unwrap() + 8;
            let mut corrupta = datos;
            corrupta[inicio..inicio + 4].copy_from_slice(&f32::NAN.to_le_bytes());
            fs::write(dir.join("invalida.wav"), corrupta).unwrap();
            let mut d = Decodificador::abrir(&dir.join("invalida.wav")).unwrap();
            assert!(d.siguiente().is_err());
        }
    }
    eprintln!("{busquedas} búsquedas y {total} lecturas de ficheros truncados");
    let motor = Motor::iniciar("simulado-tr:".into());
    let mut cola = vec![dir.join("ausente.flac"); RUTAS_AUSENTES];
    cola.push(dir.join("invalida.wav"));
    cola.push(dir.join("flac.flac"));
    let destino = cola.len() - 1;
    motor.enviar(Comando::Reproducir { cola, indice: 0 });
    esperar(&motor, |e| e.indice == Some(destino) && e.posicion > 0.2);
    assert!(motor.cerrar(PLAZO));
    fs::remove_dir_all(dir).unwrap();
}
