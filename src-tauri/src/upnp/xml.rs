//! XML mínimo para UPnP: un lector tolerante (sobres SOAP, DIDL-Lite,
//! listas de OpenHome) y el escape para escribir respuestas.

/// Elemento leído. Los nombres van sin prefijo de espacio de nombres
/// (`dc:title` → `title`), que es como los buscan los servicios.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Nodo {
    pub nombre: String,
    pub atributos: Vec<(String, String)>,
    pub hijos: Vec<Nodo>,
    /// Texto directo del elemento (sin el de los hijos).
    pub texto: String,
}

impl Nodo {
    pub fn hijo(&self, nombre: &str) -> Option<&Nodo> {
        self.hijos.iter().find(|h| h.nombre.eq_ignore_ascii_case(nombre))
    }

    pub fn hijos_llamados<'a>(&'a self, nombre: &'a str) -> impl Iterator<Item = &'a Nodo> + 'a {
        self.hijos.iter().filter(move |h| h.nombre.eq_ignore_ascii_case(nombre))
    }

    pub fn texto_de(&self, nombre: &str) -> Option<&str> {
        self.hijo(nombre).map(|h| h.texto.trim()).filter(|t| !t.is_empty())
    }

    pub fn atributo(&self, nombre: &str) -> Option<&str> {
        self.atributos.iter().find(|(n, _)| n.eq_ignore_ascii_case(nombre)).map(|(_, v)| v.as_str())
    }

    /// Primer descendiente (en profundidad) con ese nombre.
    pub fn buscar(&self, nombre: &str) -> Option<&Nodo> {
        for h in &self.hijos {
            if h.nombre.eq_ignore_ascii_case(nombre) {
                return Some(h);
            }
            if let Some(n) = h.buscar(nombre) {
                return Some(n);
            }
        }
        None
    }
}

fn sin_prefijo(n: &str) -> String {
    n.rsplit(':').next().unwrap_or(n).to_string()
}

/// Sustituye las entidades XML (las cinco predefinidas y las numéricas).
pub fn desescapar(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut r = String::with_capacity(s.len());
    let mut resto = s;
    while let Some(i) = resto.find('&') {
        r.push_str(&resto[..i]);
        resto = &resto[i..];
        let Some(fin) = resto.find(';').filter(|&f| f <= 12) else {
            r.push('&');
            resto = &resto[1..];
            continue;
        };
        let ent = &resto[1..fin];
        let c = match ent {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match c {
            Some(c) => {
                r.push(c);
                resto = &resto[fin + 1..];
            }
            None => {
                r.push('&');
                resto = &resto[1..];
            }
        }
    }
    r.push_str(resto);
    r
}

/// Escapa texto para meterlo en un elemento o un atributo.
pub fn escapar(s: &str) -> String {
    let mut r = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '<' => r.push_str("&lt;"),
            '>' => r.push_str("&gt;"),
            '&' => r.push_str("&amp;"),
            '"' => r.push_str("&quot;"),
            '\'' => r.push_str("&apos;"),
            c => r.push(c),
        }
    }
    r
}

/// Lee un documento y devuelve una raíz sintética cuyos hijos son los
/// elementos de primer nivel. Tolera XML algo roto (etiquetas sin cerrar).
pub fn leer(texto: &str) -> Nodo {
    let mut pila: Vec<Nodo> = vec![Nodo::default()];
    let b = texto;
    let mut i = 0;
    while i < b.len() {
        let resto = &b[i..];
        if let Some(rel) = resto.find('<') {
            if rel > 0 {
                let t = &resto[..rel];
                if let Some(top) = pila.last_mut() {
                    top.texto.push_str(&desescapar(t));
                }
            }
            i += rel;
        } else {
            if let Some(top) = pila.last_mut() {
                top.texto.push_str(&desescapar(resto));
            }
            break;
        }
        let resto = &b[i..];
        if resto.starts_with("<!--") {
            i += resto.find("-->").map_or(resto.len(), |f| f + 3);
            continue;
        }
        if resto.starts_with("<![CDATA[") {
            let fin = resto.find("]]>").unwrap_or(resto.len());
            if let Some(top) = pila.last_mut() {
                top.texto.push_str(&resto[9..fin.max(9)]);
            }
            i += (fin + 3).min(resto.len());
            continue;
        }
        if resto.starts_with("<?") || resto.starts_with("<!") {
            i += resto.find('>').map_or(resto.len(), |f| f + 1);
            continue;
        }
        // Fin de la etiqueta, sin contar '>' dentro de comillas.
        let mut fin = None;
        let mut comilla: Option<char> = None;
        for (j, c) in resto.char_indices().skip(1) {
            match comilla {
                Some(q) if c == q => comilla = None,
                Some(_) => {}
                None if c == '"' || c == '\'' => comilla = Some(c),
                None if c == '>' => {
                    fin = Some(j);
                    break;
                }
                None => {}
            }
        }
        let Some(fin) = fin else { break };
        let etiqueta = &resto[1..fin];
        i += fin + 1;
        if let Some(nombre) = etiqueta.strip_prefix('/') {
            let nombre = sin_prefijo(nombre.trim());
            // Cierra hasta el elemento con ese nombre (si no está, se ignora).
            if let Some(pos) = pila.iter().rposition(|n| n.nombre.eq_ignore_ascii_case(&nombre)) {
                if pos == 0 {
                    continue;
                }
                while pila.len() > pos {
                    let n = pila.pop().unwrap();
                    pila.last_mut().unwrap().hijos.push(n);
                }
            }
            continue;
        }
        let vacio = etiqueta.ends_with('/');
        let etiqueta = etiqueta.trim_end_matches('/');
        let (nombre, attrs) = match etiqueta.find(|c: char| c.is_whitespace()) {
            Some(p) => (&etiqueta[..p], &etiqueta[p..]),
            None => (etiqueta, ""),
        };
        let nodo = Nodo { nombre: sin_prefijo(nombre), atributos: leer_atributos(attrs), ..Default::default() };
        if vacio {
            pila.last_mut().unwrap().hijos.push(nodo);
        } else {
            pila.push(nodo);
        }
    }
    while pila.len() > 1 {
        let n = pila.pop().unwrap();
        pila.last_mut().unwrap().hijos.push(n);
    }
    pila.pop().unwrap_or_default()
}

fn leer_atributos(s: &str) -> Vec<(String, String)> {
    let mut v = Vec::new();
    let mut resto = s.trim_start();
    while let Some(igual) = resto.find('=') {
        let nombre = resto[..igual].trim();
        let tras = resto[igual + 1..].trim_start();
        let Some(q) = tras.chars().next() else { break };
        if q != '"' && q != '\'' {
            break;
        }
        let Some(cierre) = tras[1..].find(q) else { break };
        let valor = &tras[1..1 + cierre];
        if !nombre.starts_with("xmlns") {
            v.push((sin_prefijo(nombre), desescapar(valor)));
        }
        resto = tras[cierre + 2..].trim_start();
    }
    v
}

/// Acción SOAP leída de una petición de control.
#[derive(Debug, Clone, Default)]
pub struct Accion {
    pub nombre: String,
    pub argumentos: Vec<(String, String)>,
}

impl Accion {
    pub fn arg(&self, nombre: &str) -> Option<&str> {
        self.argumentos.iter().find(|(n, _)| n.eq_ignore_ascii_case(nombre)).map(|(_, v)| v.as_str())
    }
}

pub fn leer_soap(cuerpo: &str) -> Option<Accion> {
    let raiz = leer(cuerpo);
    let body = raiz.buscar("Body")?;
    let accion = body.hijos.first()?;
    Some(Accion {
        nombre: accion.nombre.clone(),
        argumentos: accion.hijos.iter().map(|h| (h.nombre.clone(), h.texto.clone())).collect(),
    })
}

/// Respuesta SOAP correcta.
pub fn respuesta_soap(servicio: &str, accion: &str, salidas: &[(&str, String)]) -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>",
    );
    s.push_str(&format!("<u:{accion}Response xmlns:u=\"{servicio}\">"));
    for (n, v) in salidas {
        s.push_str(&format!("<{n}>{}</{n}>", escapar(v)));
    }
    s.push_str(&format!("</u:{accion}Response></s:Body></s:Envelope>"));
    s
}

/// Error UPnP (se devuelve con el código HTTP 500).
pub fn error_soap(codigo: u16, descripcion: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail><UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\"><errorCode>{codigo}</errorCode><errorDescription>{}</errorDescription></UPnPError></detail></s:Fault></s:Body></s:Envelope>",
        escapar(descripcion)
    )
}

/// Lo que interesa de un DIDL-Lite.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct Didl {
    pub titulo: Option<String>,
    pub artista: Option<String>,
    pub album: Option<String>,
    pub portada: Option<String>,
    pub duracion: Option<f64>,
    /// `protocolInfo` del recurso (`http-get:*:audio/flac:*`).
    pub protocolo: Option<String>,
    pub frecuencia: Option<u32>,
    pub bits: Option<u32>,
}

impl Didl {
    pub fn mime(&self) -> Option<&str> {
        self.protocolo.as_deref().and_then(|p| p.split(':').nth(2)).filter(|m| !m.is_empty() && *m != "*")
    }
}

pub fn leer_didl(texto: &str) -> Didl {
    let raiz = leer(texto);
    let Some(item) = raiz.buscar("item").or_else(|| raiz.buscar("container")) else { return Didl::default() };
    let res = item.hijo("res");
    let artista = item
        .hijos_llamados("artist")
        .find(|a| a.atributo("role").is_none_or(|r| r.eq_ignore_ascii_case("performer") || r.eq_ignore_ascii_case("AlbumArtist")))
        .or_else(|| item.hijo("artist"))
        .map(|a| a.texto.trim().to_string())
        .or_else(|| item.texto_de("creator").map(str::to_string))
        .filter(|s| !s.is_empty());
    Didl {
        titulo: item.texto_de("title").map(str::to_string),
        artista,
        album: item.texto_de("album").map(str::to_string),
        portada: item.texto_de("albumArtURI").map(str::to_string),
        duracion: res.and_then(|r| r.atributo("duration")).and_then(leer_tiempo),
        protocolo: res.and_then(|r| r.atributo("protocolInfo")).map(str::to_string),
        frecuencia: res.and_then(|r| r.atributo("sampleFrequency")).and_then(|v| v.parse().ok()),
        bits: res.and_then(|r| r.atributo("bitsPerSample")).and_then(|v| v.parse().ok()),
    }
}

/// `H+:MM:SS[.F+]` o `H+:MM:SS.F0/F1` a segundos.
pub fn leer_tiempo(t: &str) -> Option<f64> {
    let t = t.trim();
    let t = t.strip_prefix('+').unwrap_or(t);
    let (t, signo) = match t.strip_prefix('-') {
        Some(r) => (r, -1.0),
        None => (t, 1.0),
    };
    let partes: Vec<&str> = t.split(':').collect();
    if partes.is_empty() || partes.len() > 3 {
        return None;
    }
    let mut seg = 0.0;
    for (i, p) in partes.iter().enumerate() {
        let v: f64 = if i + 1 == partes.len() {
            match p.split_once('/') {
                Some((a, b)) => {
                    // «SS.F0/F1»: fracción explícita.
                    let (ent, f0) = a.split_once('.').unwrap_or((a, "0"));
                    let f1: f64 = b.parse().ok()?;
                    ent.parse::<f64>().ok()? + if f1 > 0.0 { f0.parse::<f64>().ok()? / f1 } else { 0.0 }
                }
                None => p.parse().ok()?,
            }
        } else {
            p.parse().ok()?
        };
        seg = seg * 60.0 + v;
    }
    Some(signo * seg)
}

/// Segundos a `H:MM:SS` (como lo esperan los puntos de control).
pub fn escribir_tiempo(s: f64) -> String {
    let s = if s.is_finite() && s > 0.0 { s.round() as u64 } else { 0 };
    format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn soap() {
        let a = leer_soap(
            r#"<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body><u:SetAVTransportURI xmlns:u="urn:schemas-upnp-org:service:AVTransport:1"><InstanceID>0</InstanceID><CurrentURI>http://h/a.flac?x=1&amp;y=2</CurrentURI><CurrentURIMetaData>&lt;DIDL-Lite&gt;&lt;/DIDL-Lite&gt;</CurrentURIMetaData></u:SetAVTransportURI></s:Body></s:Envelope>"#,
        )
        .unwrap();
        assert_eq!(a.nombre, "SetAVTransportURI");
        assert_eq!(a.arg("CurrentURI"), Some("http://h/a.flac?x=1&y=2"));
        assert_eq!(a.arg("CurrentURIMetaData"), Some("<DIDL-Lite></DIDL-Lite>"));
        assert_eq!(a.arg("instanceid"), Some("0"));
    }

    #[test]
    fn didl() {
        let d = leer_didl(
            r#"<DIDL-Lite xmlns="urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:upnp="urn:schemas-upnp-org:metadata-1-0/upnp/"><item id="1" parentID="0" restricted="1"><dc:title>So What</dc:title><dc:creator>Miles Davis</dc:creator><upnp:artist role="Composer">Someone</upnp:artist><upnp:artist>Miles Davis</upnp:artist><upnp:album>Kind of Blue</upnp:album><upnp:albumArtURI>http://img/x.jpg</upnp:albumArtURI><res protocolInfo="http-get:*:audio/flac:*" duration="0:09:22.000" sampleFrequency="96000" bitsPerSample="24">http://h/a.flac</res><upnp:class>object.item.audioItem.musicTrack</upnp:class></item></DIDL-Lite>"#,
        );
        assert_eq!(d.titulo.as_deref(), Some("So What"));
        assert_eq!(d.artista.as_deref(), Some("Miles Davis"));
        assert_eq!(d.album.as_deref(), Some("Kind of Blue"));
        assert_eq!(d.duracion, Some(562.0));
        assert_eq!(d.mime(), Some("audio/flac"));
        assert_eq!(d.frecuencia, Some(96000));
    }

    #[test]
    fn tiempos() {
        assert_eq!(leer_tiempo("0:01:05"), Some(65.0));
        assert_eq!(leer_tiempo("1:00:00.5"), Some(3600.5));
        assert_eq!(leer_tiempo("00:00:10.1/2"), Some(10.5));
        assert_eq!(escribir_tiempo(3725.4), "1:02:05");
    }
}
