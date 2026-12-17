//! Plan de la cadena de cada pista: a qué frecuencia trabaja el PEQ y a cuál
//! llega la señal a la salida (§5.1h).
//!
//! ```text
//! decodificador (entrada) → [subida] → PEQ (peq) → [bajada] → salida
//! ```
//!
//! Cada tramo entre corchetes es el mismo remuestreador del motor
//! (`remuestreo.rs`: sinc de Kaiser de 64 bits, 180 dB, con la fase elegida)
//! y solo existe si las dos frecuencias son distintas. Sin sobremuestreo el
//! PEQ trabaja a la mayor de entrada y salida, así que como mucho hay uno
//! (el de la frecuencia de salida fija, §4d).
//!
//! **Sobremuestreo automático.** Un filtro de segundo orden no puede seguir
//! del todo a su curva analógica cerca de Nyquist: a 44.1 kHz una banda de
//! agudos se desvía hasta 1–3 dB (§5.1b). Con la opción encendida, si la EQ
//! que suena se desvía más de `OBJETIVO_DB`, el PEQ pasa a trabajar al menor
//! múltiplo ×2ⁿ de la frecuencia de salida que lo consigue (hasta 192 kHz): la
//! subida y la bajada son un solo filtro cada una, sin etapas intermedias, y
//! todo sigue en 64 bits con una única cuantización al final. Si la curva ya
//! es exacta a la frecuencia de la pista (p. ej. solo graves) no se añade
//! nada. Con la EQ apagada o plana el plan no cambia: bit-perfect.

use super::peq::Config;
use super::remuestreo::{Fase, InfoRemuestreo, Remuestreador};

/// Desviación máxima que se acepta frente a la curva analógica, en dB.
pub const OBJETIVO_DB: f64 = 0.01;

/// Frecuencia más alta a la que se sobremuestrea.
pub const MAXIMA: u32 = 192_000;

/// Frames de margen sobre lo que retienen los filtros al decodificar de más.
const MARGEN_RETENCION: i64 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// Frecuencia de la pista.
    pub entrada: u32,
    /// Frecuencia a la que trabaja el PEQ.
    pub peq: u32,
    /// Frecuencia que recibe la salida.
    pub salida: u32,
}

impl Plan {
    /// Sin PEQ que lo pida: el PEQ (si suena) va a la mayor de las dos.
    pub fn directo(entrada: u32, salida: u32) -> Plan {
        Plan { entrada, peq: entrada.max(salida), salida }
    }

    /// El PEQ trabaja por encima de la entrada y de la salida.
    pub fn sobremuestreado(&self) -> bool {
        self.peq > self.entrada.max(self.salida)
    }

    /// Remuestreo antes del PEQ (entrada → peq), si lo hay.
    pub fn subida(&self) -> Option<(u32, u32)> {
        (self.entrada != self.peq).then_some((self.entrada, self.peq))
    }

    /// Remuestreo después del PEQ (peq → salida), si lo hay.
    pub fn bajada(&self) -> Option<(u32, u32)> {
        (self.peq != self.salida).then_some((self.peq, self.salida))
    }

    /// Factor del sobremuestreo (1 si no lo hay).
    pub fn factor(&self) -> u32 {
        if self.sobremuestreado() { self.peq / self.entrada.max(self.salida).max(1) } else { 1 }
    }
}

/// Plan para una pista de `entrada` Hz que sale a `salida` Hz con la EQ
/// `config`. `sobremuestrear`: la opción del usuario.
pub fn planificar(entrada: u32, salida: u32, config: &Config, sobremuestrear: bool) -> Plan {
    let directo = Plan::directo(entrada, salida);
    if !sobremuestrear || !config.admite_sobremuestreo() || entrada == 0 || salida == 0 {
        return directo;
    }
    if config.desviacion_db(directo.peq as f64) <= OBJETIVO_DB {
        return directo;
    }
    // Múltiplos ×2ⁿ de la salida por encima de la frecuencia de trabajo: la
    // bajada es siempre una división exacta.
    let mut mejor = directo;
    let mut p = salida;
    while p <= MAXIMA / 2 {
        p *= 2;
        if p <= directo.peq {
            continue;
        }
        mejor = Plan { peq: p, ..directo };
        if config.desviacion_db(p as f64) <= OBJETIVO_DB {
            break;
        }
    }
    mejor
}

/// Lo que la salida decide de la cadena, igual para todas las pistas:
/// frecuencia de salida fija (`None`: la de cada pista), fase de los
/// remuestreos y sobremuestreo automático del PEQ. Con el PEQ de ahora y la
/// frecuencia de la pista da su `Plan`. El analizador lo usa también, para
/// medir el pico y la sonoridad por la misma cadena que suena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Ajustes {
    pub fija: Option<u32>,
    pub fase: Fase,
    pub sobremuestreo: bool,
}

impl Ajustes {
    /// La que no cambia nada: el PEQ a la frecuencia de la pista.
    pub fn directa(&self) -> bool {
        self.fija.is_none() && !self.sobremuestreo
    }

    pub fn planificar(&self, entrada: u32, config: &Config) -> Plan {
        planificar(entrada, self.fija.unwrap_or(entrada), config, self.sobremuestreo)
    }
}

/// La cadena de una pista, ya construida: los remuestreos del plan con su
/// estado. Es la misma pieza en la reproducción (`motor.rs`) y en el
/// análisis del pico real y la sonoridad (`pico.rs`), así que lo que se mide
/// es exactamente lo que suena. Lo del centro (PEQ, comparación A/B, medidas)
/// lo pone quien la usa, a la frecuencia del PEQ.
///
/// Todo en 64 bits y en el sitio: la entrada y la salida comparten búfer y
/// la cadena guarda uno de trabajo, que se reutiliza (sin asignar memoria
/// en cada bloque).
pub struct Cadena {
    plan: Plan,
    canales: u16,
    fase: Fase,
    subida: Option<Remuestreador>,
    bajada: Option<Remuestreador>,
    trabajo: Vec<f64>,
}

impl Cadena {
    pub fn new(plan: Plan, canales: u16, fase: Fase) -> Self {
        Cadena {
            plan,
            canales,
            fase,
            subida: plan.subida().map(|(e, s)| Remuestreador::con_fase(e, s, canales, fase)),
            bajada: plan.bajada().map(|(e, s)| Remuestreador::con_fase(e, s, canales, fase)),
            trabajo: Vec::new(),
        }
    }

    /// Sin nada que hacer (antes de abrir una pista).
    pub fn vacia() -> Self {
        Self::new(Plan::directo(0, 0), 2, Fase::default())
    }

    pub fn plan(&self) -> Plan {
        self.plan
    }

    /// ¿Remuestrea en algún punto? (si no, la señal no cambia de frecuencia
    /// y, sin PEQ, puede salir bit-perfect)
    pub fn remuestrea(&self) -> bool {
        self.subida.is_some() || self.bajada.is_some()
    }

    /// ¿Puede seguir la pista siguiente por esta misma cadena, con su estado
    /// (gapless sin costura)?
    pub fn sirve(&self, plan: Plan, canales: u16, fase: Fase) -> bool {
        self.plan == plan && self.canales == canales && self.fase == fase
    }

    /// Los remuestreos, para la ruta de señal.
    pub fn info(&self) -> (Option<InfoRemuestreo>, Option<InfoRemuestreo>) {
        (self.subida.as_ref().map(|r| r.info()), self.bajada.as_ref().map(|r| r.info()))
    }

    /// Frames de entrada que hay que decodificar de más para que salga todo
    /// lo de un tramo (lo que retienen los filtros), con margen.
    pub fn retencion(&self) -> i64 {
        let c: usize = [&self.subida, &self.bajada].iter().filter_map(|r| r.as_ref()).map(|r| r.info().coeficientes).sum();
        if c > 0 { c as i64 + MARGEN_RETENCION } else { 0 }
    }

    /// Pasa `v` (intercalado, a la frecuencia de la pista) por la cadena y lo
    /// deja en `v` a la frecuencia de salida. `centro` recibe la señal a la
    /// frecuencia del PEQ (puede cambiarla en el sitio).
    pub fn procesar(&mut self, v: &mut Vec<f64>, centro: impl FnOnce(&mut Vec<f64>)) {
        if let Some(r) = &mut self.subida {
            self.trabajo.clear();
            r.procesar(v, &mut self.trabajo);
            std::mem::swap(v, &mut self.trabajo);
        }
        centro(v);
        if let Some(r) = &mut self.bajada {
            self.trabajo.clear();
            r.procesar(v, &mut self.trabajo);
            std::mem::swap(v, &mut self.trabajo);
        }
    }

    /// Deja en `v` (que se vacía) lo que los filtros aún retenían: la cola
    /// de la subida pasa por el centro y por la bajada, y luego la de la
    /// bajada. La cadena queda lista para una señal nueva.
    pub fn terminar(&mut self, v: &mut Vec<f64>, centro: impl FnOnce(&mut Vec<f64>)) {
        v.clear();
        if let Some(r) = &mut self.subida {
            r.terminar(v);
        }
        centro(v);
        if let Some(r) = &mut self.bajada {
            self.trabajo.clear();
            r.procesar(v, &mut self.trabajo);
            r.terminar(&mut self.trabajo);
            std::mem::swap(v, &mut self.trabajo);
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use crate::audio::peq::{Banda, Tipo};

    fn config(bandas: &[(Tipo, f64, f64, f64)]) -> Config {
        Config {
            activado: true,
            preamp_auto: false,
            bandas: bandas
                .iter()
                .enumerate()
                .map(|(i, &(tipo, frecuencia, ganancia_db, q))| Banda { id: i as u32, tipo, frecuencia, ganancia_db, q, activa: true })
                .collect(),
            ..Config::default()
        }
    }

    #[test]
    fn solo_cuando_hace_falta() {
        let graves = config(&[(Tipo::Graves, 100.0, 4.0, 0.7), (Tipo::Campana, 300.0, -3.0, 1.0)]);
        // Unos graves ya son exactos a 44.1 kHz: no se añade nada.
        assert_eq!(planificar(44_100, 44_100, &graves, true), Plan::directo(44_100, 44_100));
        let agudos = config(&[(Tipo::Agudos, 8000.0, 6.0, 0.7), (Tipo::Campana, 12_000.0, -4.0, 2.0)]);
        assert!(agudos.desviacion_db(44_100.0) > 0.1);
        let p = planificar(44_100, 44_100, &agudos, true);
        assert!(p.sobremuestreado() && p.peq % 44_100 == 0 && p.peq <= MAXIMA, "{p:?}");
        assert!(agudos.desviacion_db(p.peq as f64) <= OBJETIVO_DB, "{p:?}: {}", agudos.desviacion_db(p.peq as f64));
        // Sin la opción, con la EQ apagada o en modo Cookbook, nunca.
        assert_eq!(planificar(44_100, 44_100, &agudos, false), Plan::directo(44_100, 44_100));
        let apagada = Config { activado: false, ..agudos.clone() };
        assert_eq!(planificar(44_100, 44_100, &apagada, true), Plan::directo(44_100, 44_100));
        let cookbook = Config { filtros: crate::audio::peq::Filtros::Cookbook, ..agudos.clone() };
        assert_eq!(planificar(48_000, 48_000, &cookbook, true), Plan::directo(48_000, 48_000));
        // Una pista de 192 kHz ya es exacta.
        assert_eq!(planificar(192_000, 192_000, &agudos, true), Plan::directo(192_000, 192_000));
    }

    #[test]
    fn la_bajada_es_una_division_exacta() {
        let agudos = config(&[(Tipo::Agudos, 9000.0, 8.0, 1.0)]);
        assert!(planificar(44_100, 44_100, &agudos, true).sobremuestreado());
        // A 96 kHz esta banda ya es exacta: se queda en 96 y baja a 44.1.
        assert_eq!(planificar(96_000, 44_100, &agudos, true), Plan::directo(96_000, 44_100));
        for (e, s) in [(44_100, 44_100), (48_000, 48_000), (48_000, 44_100), (44_100, 48_000), (96_000, 44_100), (22_050, 22_050)] {
            let p = planificar(e, s, &agudos, true);
            assert!(p.peq >= e.max(s), "{e}→{s}: {p:?}");
            // Si hace falta subir, la vuelta a la salida es una división exacta.
            if p.sobremuestreado() {
                assert!(p.peq % s == 0 && (p.peq / s).is_power_of_two(), "{e}→{s}: {p:?}");
            }
        }
    }

    fn pasar(cadena: &mut Cadena, peq: &mut crate::audio::peq::Peq, x: &[f64], cortes: &[usize]) -> Vec<f64> {
        let mut salida = Vec::new();
        let mut v = Vec::new();
        let mut desde = 0;
        for &h in cortes.iter().chain(std::iter::once(&x.len())) {
            v.clear();
            v.extend_from_slice(&x[desde..h]);
            cadena.procesar(&mut v, |y| peq.procesar(y));
            salida.extend_from_slice(&v);
            desde = h;
        }
        cadena.terminar(&mut v, |y| peq.procesar(y));
        salida.extend_from_slice(&v);
        salida
    }

    fn senal(frames: usize) -> Vec<f64> {
        let mut x = Vec::with_capacity(frames * 2);
        let mut semilla = 12345u64;
        for n in 0..frames {
            let t = n as f64 / 44_100.0;
            let ruido = crate::audio::ruido_prueba::muestra(&mut semilla) * 0.05;
            x.push(0.2 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin() + ruido);
            x.push(0.2 * (2.0 * std::f64::consts::PI * 15_000.0 * t).sin() - ruido);
        }
        x
    }

    /// Gapless: dos pistas seguidas por la misma cadena, en bloques de
    /// cualquier tamaño, dan exactamente lo mismo que la señal de una pieza,
    /// y salen tantos frames como entran (la bajada deshace la subida).
    #[test]
    fn sin_costuras_y_sin_frames_de_mas() {
        const CANALES: u16 = 2;
        const FRAMES: usize = 30_000;
        const CAMBIO_PISTA: usize = 17_001;
        const TOLERANCIA: f64 = 1e-15;
        let agudos = config(&[(Tipo::Agudos, 8000.0, 6.0, 0.7), (Tipo::Campana, 12_000.0, -4.0, 2.0)]);
        let plan = planificar(44_100, 44_100, &agudos, true);
        assert!(plan.sobremuestreado());
        let x = senal(FRAMES);
        let hacer = |cortes: &[usize]| {
            let mut c = Cadena::new(plan, CANALES, Fase::default());
            let mut peq = crate::audio::peq::Peq::new(agudos.clone());
            peq.formato(plan.peq, CANALES);
            pasar(&mut c, &mut peq, &x, cortes)
        };
        let entera = hacer(&[]);
        assert_eq!(entera.len(), x.len());
        // Bloques raros y un cambio de pista en el frame 17 001.
        let cortes = [1, 333, 4096, CAMBIO_PISTA, CAMBIO_PISTA + 1, FRAMES - 1];
        let troceada = hacer(&cortes.map(|frame| frame * usize::from(CANALES)));
        assert_eq!(entera.len(), troceada.len());
        let peor = entera.iter().zip(&troceada).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        assert!(peor < TOLERANCIA, "diferencia {peor:e}");
    }

    /// Con el sobremuestreo, la cadena entera (subida, PEQ, bajada) sigue la
    /// curva analógica cerca de Nyquist; sin él, el PEQ a 44.1 kHz se aparta.
    #[test]
    fn la_cadena_sigue_la_curva_analogica() {
        let bandas = [(Tipo::Agudos, 8000.0, 6.0, 0.7), (Tipo::Campana, 12_000.0, -4.0, 2.0)];
        let agudos = config(&bandas);
        let analogica = |f: f64| -> f64 {
            bandas.iter().map(|&(t, f0, g, q)| 10.0 * crate::audio::peq::magnitud2_analogica(t, f0, g, q, f).log10()).sum()
        };
        let medir = |plan: Plan, f: f64| -> f64 {
            let frames = 44_100;
            let x: Vec<f64> = (0..frames).flat_map(|n| {
                let s = 0.1 * (2.0 * std::f64::consts::PI * f * n as f64 / 44_100.0).sin();
                [s, s]
            }).collect();
            let mut c = Cadena::new(plan, 2, Fase::default());
            let mut peq = crate::audio::peq::Peq::new(agudos.clone());
            peq.formato(plan.peq, 2);
            let y = pasar(&mut c, &mut peq, &x, &[]);
            let rms = |v: &[f64]| (v.iter().step_by(2).map(|a| a * a).sum::<f64>() / (v.len() / 2) as f64).sqrt();
            // Régimen estable: el medio segundo central.
            let (a, b) = (2 * 11_025, 2 * 33_075);
            20.0 * (rms(&y[a..b]) / rms(&x[a..b])).log10()
        };
        let sobre = planificar(44_100, 44_100, &agudos, true);
        let directo = Plan::directo(44_100, 44_100);
        let (mut peor_sobre, mut peor_directo) = (0.0f64, 0.0f64);
        for f in [1000.0, 6000.0, 10_000.0, 12_000.0, 15_000.0, 18_000.0, 19_500.0] {
            peor_sobre = peor_sobre.max((medir(sobre, f) - analogica(f)).abs());
            peor_directo = peor_directo.max((medir(directo, f) - analogica(f)).abs());
        }
        assert!(peor_sobre < 0.02, "con sobremuestreo {peor_sobre} dB");
        assert!(peor_sobre * 4.0 < peor_directo, "con {peor_sobre} dB, sin {peor_directo} dB");
        eprintln!("cadena frente a la curva analógica: con sobremuestreo ×{} {peor_sobre:.4} dB, sin él {peor_directo:.4} dB", sobre.factor());
    }

    /// Sin plan de remuestreo la cadena no toca la señal (bit-perfect con
    /// el PEQ apagado, aunque la opción esté encendida).
    #[test]
    fn directa_no_toca_nada() {
        let apagada = Config { activado: false, ..config(&[(Tipo::Agudos, 8000.0, 6.0, 0.7)]) };
        let plan = planificar(44_100, 44_100, &apagada, true);
        let mut c = Cadena::new(plan, 2, Fase::default());
        assert!(!c.remuestrea());
        let x = senal(5000);
        let mut v = x.clone();
        c.procesar(&mut v, |_| {});
        assert_eq!(v, x);
        c.terminar(&mut v, |_| {});
        assert!(v.is_empty());
    }
}
