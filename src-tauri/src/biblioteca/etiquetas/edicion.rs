//! Edición local. El registro se confirma antes de reemplazar los originales.
use super::R;
use lofty::config::WriteOptions;
use lofty::file::TaggedFileExt;
use lofty::tag::{Accessor, ItemKey, Tag, TagExt};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Seek;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static EDICION: Mutex<()> = Mutex::new(());
const MAX_LOTES_DESHACER: usize = 20;
/// Final de una imagen completa: el bloque IEND del PNG y el marcador EOI del JPEG.
const FIN_PNG: &[u8] = b"IEND\xaeB\x60\x82";
const FIN_JPEG: &[u8] = &[0xff, 0xd9];

/// Un archivo y las etiquetas que hay que ponerle (None = no se toca).
#[derive(Deserialize, Serialize, Clone, Debug, Default, PartialEq)]
pub struct Cambio {
    pub ruta: String,
    #[serde(default)]
    pub titulo: Option<String>,
    #[serde(default)]
    pub artista: Option<String>,
    pub album: Option<String>,
    pub artista_album: Option<String>,
    pub numero: Option<u32>,
    pub disco: Option<u32>,
    /// fecha del lanzamiento («2019-03-29» o «2019»)
    #[serde(default)]
    pub fecha: Option<String>,
}

/// Una imagen incrustada: tipo MIME y bytes en base64 (así cabe en el registro para deshacer).
#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
pub struct Imagen {
    pub mime: String,
    pub datos: String,
}

impl Imagen {
    pub fn de_bytes(mime: &str, bytes: &[u8]) -> Self {
        use base64::Engine;
        Imagen { mime: mime.to_string(), datos: base64::engine::general_purpose::STANDARD.encode(bytes) }
    }
    fn bytes(&self) -> Option<Vec<u8>> {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.decode(&self.datos).ok()
    }
}

/// Conserva las claves del JSON anterior. La firma detecta cambios externos en los campos editados.
#[derive(Deserialize, Serialize)]
struct Anterior {
    #[serde(flatten)]
    datos: Cambio,
    #[serde(default)]
    caratula: Option<Imagen>,
    campos: Vec<String>,
    #[serde(default)]
    firma: Option<u32>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Resultado {
    pub escritos: usize,
    /// Rutas confirmadas para el índice y el indicador de progreso de la interfaz.
    pub(crate) actualizadas: Vec<String>,
    pub errores: Vec<String>,
}

fn nombre(ruta: &str) -> String {
    Path::new(ruta).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| ruta.to_string())
}

/// Se crea junto al original para que el reemplazo se haga en el mismo volumen.
struct Temporal(PathBuf);

impl Drop for Temporal {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn temporal(destino: &Path) -> R<(Temporal, File)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SIGUIENTE: AtomicU64 = AtomicU64::new(0);
    let id = SIGUIENTE.fetch_add(1, Ordering::Relaxed);
    let ruta = destino.with_file_name(format!(".acracia-{}-{id}.tmp", std::process::id()));
    let archivo = File::options().create_new(true).read(true).write(true).open(&ruta).map_err(|e| e.to_string())?;
    Ok((Temporal(ruta), archivo))
}

fn etiqueta(f: &mut File) -> R<Tag> {
    f.rewind().map_err(|e| e.to_string())?;
    let mut archivo = lofty::read_from(f).map_err(|e| e.to_string())?;
    let tipo = archivo.primary_tag_type();
    let mut tag = archivo.remove(tipo).or_else(|| archivo.first_tag().cloned()).unwrap_or_else(|| Tag::new(tipo));
    if tag.tag_type() != tipo {
        tag.re_map(tipo);
    }
    Ok(tag)
}

fn portada_de(tag: &Tag) -> Option<Imagen> {
    use lofty::picture::PictureType;
    tag.pictures().iter().find(|p| p.pic_type() == PictureType::CoverFront).map(|p| {
        let mime = p.mime_type().map(|m| m.as_str().to_string()).unwrap_or_else(|| "image/jpeg".into());
        Imagen::de_bytes(&mime, p.data())
    })
}

fn validar_imagen(img: &Imagen) -> R<(lofty::picture::MimeType, Vec<u8>)> {
    use lofty::picture::MimeType;
    let bytes = img.bytes().ok_or("Portada ilegible")?;
    let mime = match img.mime.as_str() {
        "image/png" if bytes.ends_with(FIN_PNG) => MimeType::Png,
        "image/jpeg" if bytes.ends_with(FIN_JPEG) => MimeType::Jpeg,
        _ => return Err("Formato de portada no admitido o imagen incompleta".into()),
    };
    if super::super::portada::mime_de(&bytes) != Some(img.mime.as_str()) {
        return Err("La portada no coincide con el tipo de imagen".into());
    }
    Ok((mime, bytes))
}

fn poner_portada(tag: &mut Tag, img: Option<&Imagen>) -> R<()> {
    use lofty::picture::{Picture, PictureType};
    tag.remove_picture_type(PictureType::CoverFront);
    if let Some(img) = img {
        let (mime, bytes) = validar_imagen(img)?;
        tag.push_picture(Picture::new_unchecked(PictureType::CoverFront, Some(mime), None, bytes));
    }
    Ok(())
}

fn aplicar(tag: &mut Tag, v: &Cambio, imagen: Option<&Imagen>, campos: &[String]) -> R<()> {
    for c in campos {
        match c.as_str() {
            "titulo" => match v.titulo.as_deref() {
                Some(a) => tag.set_title(a.to_string()),
                None => tag.remove_title(),
            },
            "artista" => match v.artista.as_deref() {
                Some(a) => tag.set_artist(a.to_string()),
                None => tag.remove_artist(),
            },
            "album" => match v.album.as_deref() {
                Some(a) => tag.set_album(a.to_string()),
                None => tag.remove_album(),
            },
            "artista_album" => match v.artista_album.as_deref() {
                Some(a) => {
                    if !tag.insert_text(ItemKey::AlbumArtist, a.to_string()) {
                        return Err(format!("El formato no admite el campo {c}"));
                    }
                }
                None => tag.remove_key(&ItemKey::AlbumArtist),
            },
            "numero" => match v.numero {
                Some(n) => tag.set_track(n),
                None => tag.remove_track(),
            },
            "disco" => match v.disco {
                Some(n) => tag.set_disk(n),
                None => tag.remove_disk(),
            },
            "fecha" => match v.fecha.as_deref() {
                Some(f) => {
                    if !tag.insert_text(ItemKey::RecordingDate, f.to_string()) {
                        return Err(format!("El formato no admite el campo {c}"));
                    }
                }
                None => tag.remove_key(&ItemKey::RecordingDate),
            },
            "caratula" => poner_portada(tag, imagen)?,
            _ => return Err(format!("Campo de etiqueta desconocido: {c}")),
        }
    }
    Ok(())
}

fn campos(c: &Cambio, portada: bool) -> Vec<String> {
    [
        ("titulo", c.titulo.is_some()),
        ("artista", c.artista.is_some()),
        ("album", c.album.is_some()),
        ("artista_album", c.artista_album.is_some()),
        ("numero", c.numero.is_some()),
        ("disco", c.disco.is_some()),
        ("fecha", c.fecha.is_some()),
        ("caratula", portada),
    ]
    .into_iter()
    .filter(|(_, hay)| *hay)
    .map(|(k, _)| k.to_owned())
    .collect()
}

fn leer_campos(t: &Tag, ruta: &str, campos: &[String]) -> R<(Cambio, Option<Imagen>)> {
    let mut datos = Cambio { ruta: ruta.to_owned(), ..Default::default() };
    let mut imagen = None;
    for k in campos {
        match k.as_str() {
            "titulo" => datos.titulo = t.title().map(|s| s.into_owned()),
            "artista" => datos.artista = t.artist().map(|s| s.into_owned()),
            "album" => datos.album = t.album().map(|s| s.into_owned()),
            "artista_album" => datos.artista_album = t.get_string(&ItemKey::AlbumArtist).map(str::to_owned),
            "numero" => datos.numero = t.track(),
            "disco" => datos.disco = t.disk(),
            "fecha" => datos.fecha = t.get_string(&ItemKey::RecordingDate).map(str::to_owned),
            "caratula" => {
                if t.pictures().iter().filter(|p| p.pic_type() == lofty::picture::PictureType::CoverFront).count() > 1 {
                    return Err("Este archivo contiene varias portadas frontales".into());
                }
                imagen = portada_de(t);
            }
            _ => return Err(format!("Campo desconocido: {k}")),
        }
    }
    Ok((datos, imagen))
}

fn firma(datos: &Cambio, imagen: Option<&Imagen>) -> R<u32> {
    let mut crc = crc32fast::Hasher::new();
    crc.update(&serde_json::to_vec(datos).map_err(|e| e.to_string())?);
    if let Some(i) = imagen {
        crc.update(i.mime.as_bytes());
        crc.update(i.datos.as_bytes());
    }
    Ok(crc.finalize())
}

struct Preparado {
    temporal: Temporal,
    original: fs::Metadata,
}

impl Preparado {
    fn confirmar(self, destino: &Path) -> R<()> {
        let actual = fs::symlink_metadata(destino).map_err(|e| e.to_string())?;
        if !actual.is_file() || actual.len() != self.original.len() || actual.modified().ok() != self.original.modified().ok() {
            return Err("El archivo cambió durante la edición".into());
        }
        sustituir(&self.temporal.0, destino).map_err(|e| e.to_string())
    }
}

#[cfg(not(windows))]
fn sustituir(temporal: &Path, destino: &Path) -> std::io::Result<()> {
    fs::rename(temporal, destino)
}

#[cfg(windows)]
fn sustituir(temporal: &Path, destino: &Path) -> windows::core::Result<()> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Storage::FileSystem::{ReplaceFileW, REPLACE_FILE_FLAGS};
    // Conservar los permisos del archivo de destino y los flujos alternativos de NTFS.
    // Los dos nombres UTF-16 viven hasta el retorno de la llamada síncrona.
    unsafe {
        ReplaceFileW(
            &HSTRING::from(destino.as_os_str()),
            &HSTRING::from(temporal.as_os_str()),
            PCWSTR::null(),
            REPLACE_FILE_FLAGS(0),
            None,
            None,
        )
    }
}

#[cfg(windows)]
fn varios_enlaces(archivo: &File) -> R<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // El descriptor pertenece a archivo y sigue abierto durante la consulta.
    unsafe { GetFileInformationByHandle(HANDLE(archivo.as_raw_handle()), &mut info) }.map_err(|e| e.to_string())?;
    Ok(info.nNumberOfLinks > 1)
}

/// Valida en una copia. Ningún error de Lofty ni de disco debe dejar una canción a medio escribir.
fn preparar(c: &Cambio, imagen: Option<&Imagen>, campos: Vec<String>, esperada: Option<u32>) -> R<(Preparado, Anterior)> {
    let ruta = Path::new(&c.ruta);
    if crate::audio::sacd::pista_de(ruta).is_some() || crate::audio::dsd::es_dsd(ruta) {
        return Err("Este formato no admite cambiar etiquetas".into());
    }
    let original = fs::symlink_metadata(ruta).map_err(|e| e.to_string())?;
    if !original.is_file() || original.permissions().readonly() {
        return Err("Se necesita un archivo normal con permiso de escritura".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if original.nlink() > 1 {
            return Err("El archivo tiene varios enlaces físicos".into());
        }
    }
    let mut entrada = File::options().read(true).write(true).open(ruta).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    if varios_enlaces(&entrada)? {
        return Err("El archivo tiene varios enlaces físicos".into());
    }
    let mut tag = etiqueta(&mut entrada)?;
    let (datos, caratula) = leer_campos(&tag, &c.ruta, &campos)?;
    if let Some(anterior) = &caratula {
        // No reemplazar una portada que después no podríamos restaurar.
        validar_imagen(anterior)?;
    }
    if let Some(esperada) = esperada {
        if firma(&datos, caratula.as_ref())? != esperada {
            return Err("Las etiquetas cambiaron desde la edición. Se conserva el cambio externo.".into());
        }
    }
    aplicar(&mut tag, c, imagen, &campos)?;
    let objetivo = leer_campos(&tag, &c.ruta, &campos)?;
    let (temporal, mut copia) = temporal(ruta)?;
    entrada.rewind().map_err(|e| e.to_string())?;
    std::io::copy(&mut entrada, &mut copia).map_err(|e| e.to_string())?;
    copia.rewind().map_err(|e| e.to_string())?;
    tag.save_to(&mut copia, WriteOptions::default()).map_err(|e| e.to_string())?;
    copia.set_permissions(original.permissions()).map_err(|e| e.to_string())?;
    copia.sync_all().map_err(|e| e.to_string())?;
    let guardado = leer_campos(&etiqueta(&mut copia)?, &c.ruta, &campos)?;
    if guardado != objetivo {
        return Err("El formato no conservó las etiquetas solicitadas".into());
    }
    let firma = Some(firma(&guardado.0, guardado.1.as_ref())?);
    Ok((Preparado { temporal, original }, Anterior { datos, caratula, campos, firma }))
}

fn leer_registro(registro: &Path) -> R<Vec<Vec<Anterior>>> {
    match File::open(registro) {
        Ok(f) => serde_json::from_reader(std::io::BufReader::new(f)).map_err(|e| format!("Registro de deshacer dañado: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("No se pudo abrir el registro de deshacer: {e}")),
    }
}

fn guardar_registro(registro: &Path, lotes: &[Vec<Anterior>]) -> R<()> {
    let (temporal, mut f) = temporal(registro)?;
    let desde = lotes.len().saturating_sub(MAX_LOTES_DESHACER);
    {
        use std::io::Write;
        let mut writer = std::io::BufWriter::new(&mut f);
        serde_json::to_writer(&mut writer, &lotes[desde..]).map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())?;
    }
    f.sync_all().map_err(|e| e.to_string())?;
    drop(f);
    fs::rename(&temporal.0, registro).map_err(|e| format!("No se pudo guardar el registro de deshacer: {e}"))
}

pub fn escribir(cambios: &[Cambio], registro: &Path) -> Resultado {
    escribir_con(cambios, None, registro)
}

pub fn escribir_con(cambios: &[Cambio], imagen: Option<&Imagen>, registro: &Path) -> Resultado {
    let _turno = EDICION.lock().unwrap_or_else(|e| e.into_inner());
    let mut res = Resultado::default();
    let mut lotes = match leer_registro(registro) {
        Ok(lotes) => lotes,
        Err(e) => {
            res.errores.push(e);
            return res;
        }
    };
    let mut lote = Vec::new();
    let mut listos = Vec::new();
    let mut vistos = std::collections::HashSet::new();
    for c in cambios {
        let campos = campos(c, imagen.is_some());
        if campos.is_empty() {
            continue;
        }
        if !vistos.insert(super::super::clave_ruta(&c.ruta)) {
            res.errores.push(format!("{}: cambio duplicado en el lote", nombre(&c.ruta)));
            continue;
        }
        match preparar(c, imagen, campos, None) {
            Ok((listo, antes)) => {
                lote.push(antes);
                listos.push(listo);
            }
            Err(e) => res.errores.push(format!("{}: {e}", nombre(&c.ruta))),
        }
    }
    if lote.is_empty() {
        return res;
    }
    lotes.push(lote);
    if let Err(e) = guardar_registro(registro, &lotes) {
        res.errores.push(e);
        return res;
    }
    let mut confirmados = Vec::new();
    let lote = lotes.pop().unwrap();
    let n = lote.len();
    for (listo, antes) in listos.into_iter().zip(lote) {
        let ruta = &antes.datos.ruta;
        match listo.confirmar(Path::new(ruta)) {
            Ok(()) => {
                res.actualizadas.push(ruta.clone());
                confirmados.push(antes);
            }
            Err(e) => res.errores.push(format!("{}: {e}", nombre(ruta))),
        }
    }
    res.escritos = confirmados.len();
    if res.escritos != n {
        if !confirmados.is_empty() {
            lotes.push(confirmados);
        }
        if let Err(e) = guardar_registro(registro, &lotes) {
            res.errores.push(e);
        }
    }
    res
}

pub fn hay_deshacer(registro: &Path) -> R<usize> {
    Ok(leer_registro(registro)?.last().map_or(0, Vec::len))
}

pub fn deshacer(registro: &Path) -> Resultado {
    let _turno = EDICION.lock().unwrap_or_else(|e| e.into_inner());
    let mut res = Resultado::default();
    let mut lotes = match leer_registro(registro) {
        Ok(lotes) => lotes,
        Err(e) => {
            res.errores.push(e);
            return res;
        }
    };
    let Some(lote) = lotes.pop() else { return res };
    let mut pendientes = Vec::new();
    for a in lote {
        let r = preparar(&a.datos, a.caratula.as_ref(), a.campos.clone(), a.firma)
            .and_then(|(listo, _)| listo.confirmar(Path::new(&a.datos.ruta)));
        match r {
            Ok(()) => {
                res.actualizadas.push(a.datos.ruta);
                res.escritos += 1;
            }
            Err(e) => {
                res.errores.push(format!("{}: {e}", nombre(&a.datos.ruta)));
                pendientes.push(a);
            }
        }
    }
    if res.escritos > 0 {
        if !pendientes.is_empty() {
            lotes.push(pendientes);
        }
        if let Err(e) = guardar_registro(registro, &lotes) {
            res.errores.push(e);
        }
    }
    res
}
