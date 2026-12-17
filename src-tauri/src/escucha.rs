//! Perfiles de escucha: cada salida (DAC, monitor, altavoces…) recuerda su
//! propia EQ. Al elegir otra salida, el motor cambia de salida y de EQ en
//! la misma orden (`Comando::ElegirDispositivo { peq }`), y en Equalizer APO
//! cada salida de Windows lleva su propia EQ bajo su `Device:`, así que
//! cambiar la salida en Windows también cambia la EQ sin abrir Acracia.
//!
//! Una salida se identifica por su salida de Windows siempre que se pueda:
//! WASAPI exclusivo, WASAPI compartido y el driver ASIO del mismo DAC (por
//! su enlace de volumen) comparten perfil. «Salida del sistema» es la
//! salida predeterminada de Windows en el momento de elegirla.

use serde::{Deserialize, Serialize};

use crate::audio::peq::Config;
use crate::biblioteca::Biblioteca;

pub const CLAVE_AJUSTE: &str = "perfiles_escucha";

fn verdadero() -> bool {
    true
}

/// La EQ guardada de una salida.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Perfil {
    /// `wasapi:<id de endpoint>`, `asio:<driver>`, `hw:CARD=…`, `simulado:`.
    pub clave: String,
    /// Nombre de la salida como la mostró la lista de salidas.
    #[serde(default)]
    pub salida: String,
    /// API con la que se usó por última vez (WASAPI, ASIO, ALSA…).
    #[serde(default)]
    pub api: String,
    /// Nombre del perfil de EQ (el del preset o archivo del que salió).
    #[serde(default)]
    pub nombre: String,
    /// Auriculares o altavoces que se escuchan por esa salida (lo escribe el
    /// usuario; si está vacío se muestra el nombre de la medida).
    #[serde(default)]
    pub auriculares: String,
    pub config: Config,
    /// Última vez que se usó (segundos Unix): ordena la lista.
    #[serde(default)]
    pub usado: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Guardado {
    #[serde(default = "verdadero")]
    pub activado: bool,
    #[serde(default)]
    pub perfiles: Vec<Perfil>,
}

impl Default for Guardado {
    fn default() -> Self {
        Guardado { activado: true, perfiles: Vec::new() }
    }
}

/// La salida a la que se cambia.
#[derive(Debug, Clone, Default)]
pub struct Salida {
    pub clave: String,
    pub nombre: String,
    pub api: String,
}

/// Estado en memoria: lo guardado y la salida en uso.
#[derive(Debug, Clone, Default)]
pub struct Escucha {
    pub guardado: Guardado,
    /// Clave de la salida en uso.
    pub actual: String,
}

fn ahora() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Escucha {
    pub fn leer(b: &Biblioteca) -> Self {
        let guardado = b.ajuste(CLAVE_AJUSTE).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Escucha { guardado, actual: String::new() }
    }

    pub fn guardar(&self, b: &Biblioteca) -> Result<(), String> {
        crate::poner_ajuste_json(b, CLAVE_AJUSTE, &self.guardado)
    }

    pub fn perfil(&self, clave: &str) -> Option<&Perfil> {
        self.guardado.perfiles.iter().find(|p| p.clave == clave)
    }

    fn perfil_mut(&mut self, clave: &str) -> Option<&mut Perfil> {
        self.guardado.perfiles.iter_mut().find(|p| p.clave == clave)
    }

    /// El perfil de la salida en uso, si se recuerdan.
    pub fn activo(&self) -> Option<&Perfil> {
        self.guardado.activado.then(|| self.perfil(&self.actual)).flatten()
    }

    /// Al arrancar: la salida en uso es `salida`. Devuelve la EQ con la que
    /// debe empezar: la suya si la tiene; si no (primera vez), se queda la
    /// de siempre y pasa a ser la suya.
    pub fn arrancar(&mut self, salida: &Salida, config: &Config) -> Config {
        self.actual = salida.clave.clone();
        if !self.guardado.activado || salida.clave.is_empty() {
            return config.clone();
        }
        match self.perfil(&salida.clave) {
            Some(p) => p.config.clone().saneada(),
            None => {
                self.insertar(salida, config.clone(), String::new());
                config.clone()
            }
        }
    }

    /// Guarda la EQ de una salida que aún no la tenía (sin cambiar la que
    /// está en uso). Error si ya la tenía.
    pub fn agregar(&mut self, salida: &Salida, config: Config, nombre: &str) -> Result<(), String> {
        if salida.clave.is_empty() || self.perfil(&salida.clave).is_some() {
            return Err("Esa salida ya tiene su EQ.".into());
        }
        self.insertar(salida, config, nombre.to_string());
        Ok(())
    }

    fn insertar(&mut self, salida: &Salida, config: Config, nombre: String) {
        self.guardado.perfiles.push(Perfil {
            clave: salida.clave.clone(),
            salida: salida.nombre.clone(),
            api: salida.api.clone(),
            nombre,
            auriculares: String::new(),
            config,
            usado: ahora(),
        });
    }

    /// Se guardó la EQ: queda como la de la salida en uso.
    pub fn recordar(&mut self, config: &Config) -> bool {
        if !self.guardado.activado {
            return false;
        }
        match self.perfil_mut(&self.actual.clone()) {
            Some(p) if p.config != *config => {
                p.config = config.clone();
                true
            }
            _ => false,
        }
    }

    /// Nombre del perfil de EQ de la salida en uso.
    pub fn nombrar(&mut self, nombre: &str) -> bool {
        if !self.guardado.activado {
            return false;
        }
        match self.perfil_mut(&self.actual.clone()) {
            Some(p) if p.nombre != nombre => {
                p.nombre = nombre.to_string();
                true
            }
            _ => false,
        }
    }

    /// Cambio de salida. `config` es la EQ en uso (la de la salida de
    /// antes). Devuelve la EQ de la salida nueva si es otra: `None` si se
    /// queda la misma (misma salida, perfiles apagados o salida nueva, que
    /// empieza con la EQ que había y la hace suya).
    pub fn cambiar(&mut self, salida: &Salida, config: &Config) -> Option<Perfil> {
        let antes = std::mem::replace(&mut self.actual, salida.clave.clone());
        if !self.guardado.activado || salida.clave.is_empty() {
            return None;
        }
        let nombre_antes = self.perfil(&antes).map(|p| p.nombre.clone()).unwrap_or_default();
        if let Some(p) = self.perfil_mut(&antes) {
            p.config = config.clone();
        }
        match self.perfil_mut(&salida.clave) {
            Some(p) => {
                if !salida.nombre.is_empty() {
                    p.salida = salida.nombre.clone();
                }
                if !salida.api.is_empty() {
                    p.api = salida.api.clone();
                }
                p.usado = ahora();
                let p = p.clone();
                (antes != salida.clave && p.config != *config).then_some(p)
            }
            None => {
                self.insertar(salida, config.clone(), nombre_antes);
                None
            }
        }
    }

    /// Enciende o apaga los perfiles. Al encenderlos, la EQ en uso pasa a
    /// ser la de la salida en uso (es la que suena).
    pub fn encender(&mut self, activado: bool, config: &Config) {
        self.guardado.activado = activado;
        if !activado || self.actual.is_empty() {
            return;
        }
        if self.perfil(&self.actual).is_some() {
            self.recordar(config);
        } else {
            let salida = Salida { clave: self.actual.clone(), ..Default::default() };
            self.insertar(&salida, config.clone(), String::new());
        }
    }

    /// Auriculares o altavoces de una salida (vacío: el nombre de la medida).
    pub fn auriculares(&mut self, clave: &str, texto: &str) -> Result<(), String> {
        let p = self.perfil_mut(clave).ok_or("Esa salida ya no está en la lista.")?;
        p.auriculares = texto.to_string();
        Ok(())
    }

    /// Pone a la salida `clave` la EQ `config` con el nombre `nombre`.
    pub fn asignar(&mut self, clave: &str, config: Config, nombre: &str) -> Result<(), String> {
        let p = self.perfil_mut(clave).ok_or("Esa salida ya no está en la lista.")?;
        // Un preset sin medida conserva la de los auriculares de esa salida.
        let medida = p.config.medida.clone();
        p.config = Config { medida: config.medida.clone().or(medida), ..config };
        p.nombre = nombre.to_string();
        Ok(())
    }

    pub fn olvidar(&mut self, clave: &str) -> Result<(), String> {
        if clave == self.actual {
            return Err("Es la salida en uso: elige otra antes de olvidarla.".into());
        }
        self.guardado.perfiles.retain(|p| p.clave != clave);
        Ok(())
    }

    /// Las EQ que van a Equalizer APO para las salidas de Windows, menos la
    /// de la salida en uso (esa la manda el PEQ, al día): (id de endpoint,
    /// EQ).
    pub fn para_windows(&self) -> Vec<(String, Config)> {
        if !self.guardado.activado {
            return Vec::new();
        }
        self.guardado
            .perfiles
            .iter()
            .filter(|p| p.clave != self.actual)
            .filter_map(|p| Some((p.clave.strip_prefix("wasapi:")?.to_string(), p.config.clone())))
            .collect()
    }
}

/// La clave de una salida, con lo que se sabe de Windows: la salida
/// predeterminada ahora y las salidas activas (id, nombre).
pub fn clave_con(id: &str, enlace_asio: Option<&str>, predeterminada: Option<&str>, salidas: &[(String, String)]) -> String {
    if let Some(e) = id.strip_prefix("wasapi:").or_else(|| id.strip_prefix("wasapi-compartido:")) {
        if e.is_empty() || e == "predeterminado" {
            return predeterminada.map(|p| format!("wasapi:{p}")).unwrap_or_else(|| "wasapi:predeterminado".into());
        }
        return format!("wasapi:{e}");
    }
    if let Some(driver) = id.strip_prefix("asio:") {
        match enlace_asio.filter(|e| !e.is_empty()) {
            Some(crate::audio::volumen::SIN_ENLACE) => {}
            Some(e) => return format!("wasapi:{e}"),
            None => {
                let parecidas: Vec<&(String, String)> =
                    salidas.iter().filter(|(_, n)| crate::audio::volumen::parecido(driver, n)).collect();
                if let [(e, _)] = parecidas.as_slice() {
                    return format!("wasapi:{e}");
                }
            }
        }
    }
    id.to_string()
}

/// La clave de la salida `id` (consulta Windows si hace falta).
pub fn clave(id: &str, enlace_asio: Option<&str>) -> String {
    #[cfg(windows)]
    {
        use crate::audio::salida::wasapi;
        let pide_predeterminada = id == "wasapi-compartido:predeterminado" || id == "wasapi:predeterminado";
        let pide_lista = id.starts_with("asio:") && enlace_asio.is_none_or(str::is_empty);
        if pide_predeterminada || pide_lista {
            wasapi::iniciar_com();
            let predeterminada = pide_predeterminada
                .then(|| wasapi::dispositivo("predeterminado").ok().and_then(|d| wasapi::id_de(&d)))
                .flatten();
            let salidas = if pide_lista { wasapi::listar().unwrap_or_default() } else { Vec::new() };
            return clave_con(id, enlace_asio, predeterminada.as_deref(), &salidas);
        }
    }
    clave_con(id, enlace_asio, None, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::peq::{Banda, Tipo};

    fn eq(db: f64) -> Config {
        Config { bandas: vec![Banda { id: 1, tipo: Tipo::Campana, frecuencia: 1000.0, ganancia_db: db, q: 1.0, activa: true }], ..Default::default() }
    }

    fn salida(clave: &str) -> Salida {
        Salida { clave: clave.into(), nombre: format!("Salida {clave}"), api: "WASAPI".into() }
    }

    #[test]
    fn claves() {
        let ventanas = vec![("{0.0.0.00000000}.{aaa}".to_string(), "Altavoces (FiiO K7)".to_string()), ("{0.0.0.00000000}.{bbb}".to_string(), "DELL U2723QE (NVIDIA High Definition Audio)".to_string())];
        assert_eq!(clave_con("wasapi:X", None, None, &[]), "wasapi:X");
        assert_eq!(clave_con("wasapi-compartido:X", None, None, &[]), "wasapi:X");
        assert_eq!(clave_con("wasapi-compartido:predeterminado", None, Some("Y"), &[]), "wasapi:Y");
        // ASIO: por su enlace de volumen, o por el nombre si solo hay una parecida.
        assert_eq!(clave_con("asio:FiiO ASIO Driver", Some("Z"), None, &ventanas), "wasapi:Z");
        assert_eq!(clave_con("asio:FiiO ASIO Driver", None, None, &ventanas), "wasapi:{0.0.0.00000000}.{aaa}");
        assert_eq!(clave_con("asio:FiiO ASIO Driver", Some("ninguno"), None, &ventanas), "asio:FiiO ASIO Driver");
        assert_eq!(clave_con("asio:Otro", None, None, &ventanas), "asio:Otro");
        assert_eq!(clave_con("hw:CARD=K7,DEV=0", None, None, &[]), "hw:CARD=K7,DEV=0");
    }

    #[test]
    fn cada_salida_su_eq() {
        let mut e = Escucha::default();
        let dac = eq(-3.0);
        // Primera vez: la EQ de siempre pasa a ser la del DAC.
        assert_eq!(e.arrancar(&salida("wasapi:dac"), &dac), dac);
        assert_eq!(e.activo().unwrap().config, dac);
        e.nombrar("HD 600");
        // Salida nueva: empieza con la EQ que había (no cambia el volumen).
        assert!(e.cambiar(&salida("wasapi:monitor"), &dac).is_none());
        assert_eq!(e.activo().unwrap().nombre, "HD 600");
        let monitor = eq(2.0);
        assert!(e.recordar(&monitor));
        e.nombrar("Monitor");
        // Volver al DAC devuelve su EQ y su nombre; el monitor guarda la suya.
        let p = e.cambiar(&salida("wasapi:dac"), &monitor).expect("la EQ del DAC");
        assert_eq!((p.config, p.nombre.as_str()), (dac.clone(), "HD 600"));
        assert_eq!(e.perfil("wasapi:monitor").unwrap().config, monitor);
        // A Windows va la del monitor (la del DAC la manda el PEQ).
        assert_eq!(e.para_windows(), vec![("monitor".to_string(), monitor.clone())]);
        // La misma salida otra vez: nada que cambiar.
        assert!(e.cambiar(&salida("wasapi:dac"), &dac).is_none());
        // La salida en uso no se puede olvidar; otra sí.
        assert!(e.olvidar("wasapi:dac").is_err());
        e.olvidar("wasapi:monitor").unwrap();
        assert!(e.para_windows().is_empty());
    }

    #[test]
    fn apagado_no_toca_nada() {
        let mut e = Escucha::default();
        e.guardado.activado = false;
        let dac = eq(-3.0);
        assert_eq!(e.arrancar(&salida("wasapi:dac"), &dac), dac);
        assert!(e.guardado.perfiles.is_empty());
        assert!(e.cambiar(&salida("wasapi:monitor"), &eq(1.0)).is_none());
        assert!(!e.recordar(&dac));
        assert!(e.para_windows().is_empty());
    }

    #[test]
    fn agregar_una_salida_con_apo() {
        let mut e = Escucha::default();
        e.arrancar(&salida("wasapi:dac"), &eq(-3.0));
        e.agregar(&salida("wasapi:tele"), eq(2.0), "Harman").unwrap();
        // La salida en uso no cambia; la nueva va a Windows con su EQ.
        assert_eq!(e.actual, "wasapi:dac");
        assert_eq!(e.para_windows(), vec![("tele".to_string(), eq(2.0))]);
        assert_eq!(e.perfil("wasapi:tele").unwrap().nombre, "Harman");
        assert!(e.agregar(&salida("wasapi:tele"), eq(1.0), "x").is_err());
    }

    #[test]
    fn asignar_conserva_la_medida() {
        let mut e = Escucha::default();
        let mut dac = eq(-3.0);
        dac.medida = Some(crate::audio::peq::Medida { nombre: "HD 600.csv".into(), puntos: vec![[20.0, 0.0], [20000.0, 0.0]], visible: true });
        e.arrancar(&salida("wasapi:dac"), &dac);
        e.asignar("wasapi:dac", eq(4.0), "Harman").unwrap();
        let p = e.activo().unwrap();
        assert_eq!(p.nombre, "Harman");
        assert_eq!(p.config.medida.as_ref().unwrap().nombre, "HD 600.csv");
        assert!(e.asignar("wasapi:nada", eq(1.0), "x").is_err());
    }
}
