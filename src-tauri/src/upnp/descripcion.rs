//! Descripción del dispositivo y de sus servicios (SCPD) para los puntos de
//! control: un MediaRenderer UPnP AV (AVTransport, RenderingControl,
//! ConnectionManager) con los servicios de OpenHome en el mismo dispositivo
//! (Product, Playlist, Time, Info, Volume), como hacen otros renderers.

use super::xml::escapar;

pub struct Var {
    pub nombre: &'static str,
    pub tipo: &'static str,
    pub evento: bool,
    pub valores: &'static [&'static str],
    pub rango: Option<(i64, i64, i64)>,
}

/// Argumento: (nombre, es de salida, variable relacionada).
pub type Arg = (&'static str, bool, &'static str);

pub struct Acc {
    pub nombre: &'static str,
    pub args: &'static [Arg],
}

pub struct Servicio {
    /// Nombre corto: rutas `/scpd/<n>.xml`, `/control/<n>`, `/evento/<n>`.
    pub nombre: &'static str,
    pub tipo: &'static str,
    pub id: &'static str,
    pub vars: &'static [Var],
    pub acciones: &'static [Acc],
}

const fn v(nombre: &'static str, tipo: &'static str) -> Var {
    Var { nombre, tipo, evento: false, valores: &[], rango: None }
}
const fn e(nombre: &'static str, tipo: &'static str) -> Var {
    Var { nombre, tipo, evento: true, valores: &[], rango: None }
}
const fn lista(nombre: &'static str, valores: &'static [&'static str]) -> Var {
    Var { nombre, tipo: "string", evento: false, valores, rango: None }
}

const ID: Arg = ("InstanceID", false, "A_ARG_TYPE_InstanceID");
const CANAL: Arg = ("Channel", false, "A_ARG_TYPE_Channel");

pub const AV_TRANSPORT: Servicio = Servicio {
    nombre: "AVTransport",
    tipo: "urn:schemas-upnp-org:service:AVTransport:1",
    id: "urn:upnp-org:serviceId:AVTransport",
    vars: &[
        lista("TransportState", &["STOPPED", "PLAYING", "TRANSITIONING", "PAUSED_PLAYBACK", "NO_MEDIA_PRESENT"]),
        lista("TransportStatus", &["OK", "ERROR_OCCURRED"]),
        lista("PlaybackStorageMedium", &["NONE", "NETWORK"]),
        lista("RecordStorageMedium", &["NOT_IMPLEMENTED"]),
        v("PossiblePlaybackStorageMedia", "string"),
        v("PossibleRecordStorageMedia", "string"),
        lista("CurrentPlayMode", &["NORMAL"]),
        lista("TransportPlaySpeed", &["1"]),
        lista("RecordMediumWriteStatus", &["NOT_IMPLEMENTED"]),
        lista("CurrentRecordQualityMode", &["NOT_IMPLEMENTED"]),
        v("PossibleRecordQualityModes", "string"),
        v("NumberOfTracks", "ui4"),
        v("CurrentTrack", "ui4"),
        v("CurrentTrackDuration", "string"),
        v("CurrentMediaDuration", "string"),
        v("CurrentTrackMetaData", "string"),
        v("CurrentTrackURI", "string"),
        v("AVTransportURI", "string"),
        v("AVTransportURIMetaData", "string"),
        v("NextAVTransportURI", "string"),
        v("NextAVTransportURIMetaData", "string"),
        v("RelativeTimePosition", "string"),
        v("AbsoluteTimePosition", "string"),
        v("RelativeCounterPosition", "i4"),
        v("AbsoluteCounterPosition", "i4"),
        v("CurrentTransportActions", "string"),
        e("LastChange", "string"),
        lista("A_ARG_TYPE_SeekMode", &["ABS_TIME", "REL_TIME", "TRACK_NR"]),
        v("A_ARG_TYPE_SeekTarget", "string"),
        v("A_ARG_TYPE_InstanceID", "ui4"),
    ],
    acciones: &[
        Acc { nombre: "SetAVTransportURI", args: &[ID, ("CurrentURI", false, "AVTransportURI"), ("CurrentURIMetaData", false, "AVTransportURIMetaData")] },
        Acc {
            nombre: "SetNextAVTransportURI",
            args: &[ID, ("NextURI", false, "NextAVTransportURI"), ("NextURIMetaData", false, "NextAVTransportURIMetaData")],
        },
        Acc {
            nombre: "GetMediaInfo",
            args: &[
                ID,
                ("NrTracks", true, "NumberOfTracks"),
                ("MediaDuration", true, "CurrentMediaDuration"),
                ("CurrentURI", true, "AVTransportURI"),
                ("CurrentURIMetaData", true, "AVTransportURIMetaData"),
                ("NextURI", true, "NextAVTransportURI"),
                ("NextURIMetaData", true, "NextAVTransportURIMetaData"),
                ("PlayMedium", true, "PlaybackStorageMedium"),
                ("RecordMedium", true, "RecordStorageMedium"),
                ("WriteStatus", true, "RecordMediumWriteStatus"),
            ],
        },
        Acc {
            nombre: "GetTransportInfo",
            args: &[
                ID,
                ("CurrentTransportState", true, "TransportState"),
                ("CurrentTransportStatus", true, "TransportStatus"),
                ("CurrentSpeed", true, "TransportPlaySpeed"),
            ],
        },
        Acc {
            nombre: "GetPositionInfo",
            args: &[
                ID,
                ("Track", true, "CurrentTrack"),
                ("TrackDuration", true, "CurrentTrackDuration"),
                ("TrackMetaData", true, "CurrentTrackMetaData"),
                ("TrackURI", true, "CurrentTrackURI"),
                ("RelTime", true, "RelativeTimePosition"),
                ("AbsTime", true, "AbsoluteTimePosition"),
                ("RelCount", true, "RelativeCounterPosition"),
                ("AbsCount", true, "AbsoluteCounterPosition"),
            ],
        },
        Acc {
            nombre: "GetDeviceCapabilities",
            args: &[
                ID,
                ("PlayMedia", true, "PossiblePlaybackStorageMedia"),
                ("RecMedia", true, "PossibleRecordStorageMedia"),
                ("RecQualityModes", true, "PossibleRecordQualityModes"),
            ],
        },
        Acc { nombre: "GetTransportSettings", args: &[ID, ("PlayMode", true, "CurrentPlayMode"), ("RecQualityMode", true, "CurrentRecordQualityMode")] },
        Acc { nombre: "Stop", args: &[ID] },
        Acc { nombre: "Play", args: &[ID, ("Speed", false, "TransportPlaySpeed")] },
        Acc { nombre: "Pause", args: &[ID] },
        Acc { nombre: "Seek", args: &[ID, ("Unit", false, "A_ARG_TYPE_SeekMode"), ("Target", false, "A_ARG_TYPE_SeekTarget")] },
        Acc { nombre: "Next", args: &[ID] },
        Acc { nombre: "Previous", args: &[ID] },
        Acc { nombre: "GetCurrentTransportActions", args: &[ID, ("Actions", true, "CurrentTransportActions")] },
    ],
};

pub const RENDERING_CONTROL: Servicio = Servicio {
    nombre: "RenderingControl",
    tipo: "urn:schemas-upnp-org:service:RenderingControl:1",
    id: "urn:upnp-org:serviceId:RenderingControl",
    vars: &[
        v("PresetNameList", "string"),
        e("LastChange", "string"),
        v("Mute", "boolean"),
        Var { nombre: "Volume", tipo: "ui2", evento: false, valores: &[], rango: Some((0, 100, 1)) },
        Var { nombre: "VolumeDB", tipo: "i2", evento: false, valores: &[], rango: Some((-32767, 0, 1)) },
        lista("A_ARG_TYPE_Channel", &["Master"]),
        v("A_ARG_TYPE_InstanceID", "ui4"),
        lista("A_ARG_TYPE_PresetName", &["FactoryDefaults"]),
    ],
    acciones: &[
        Acc { nombre: "ListPresets", args: &[ID, ("CurrentPresetNameList", true, "PresetNameList")] },
        Acc { nombre: "SelectPreset", args: &[ID, ("PresetName", false, "A_ARG_TYPE_PresetName")] },
        Acc { nombre: "GetMute", args: &[ID, CANAL, ("CurrentMute", true, "Mute")] },
        Acc { nombre: "SetMute", args: &[ID, CANAL, ("DesiredMute", false, "Mute")] },
        Acc { nombre: "GetVolume", args: &[ID, CANAL, ("CurrentVolume", true, "Volume")] },
        Acc { nombre: "SetVolume", args: &[ID, CANAL, ("DesiredVolume", false, "Volume")] },
        Acc { nombre: "GetVolumeDB", args: &[ID, CANAL, ("CurrentVolume", true, "VolumeDB")] },
        Acc { nombre: "SetVolumeDB", args: &[ID, CANAL, ("DesiredVolume", false, "VolumeDB")] },
        Acc { nombre: "GetVolumeDBRange", args: &[ID, CANAL, ("MinValue", true, "VolumeDB"), ("MaxValue", true, "VolumeDB")] },
    ],
};

pub const CONNECTION_MANAGER: Servicio = Servicio {
    nombre: "ConnectionManager",
    tipo: "urn:schemas-upnp-org:service:ConnectionManager:1",
    id: "urn:upnp-org:serviceId:ConnectionManager",
    vars: &[
        e("SourceProtocolInfo", "string"),
        e("SinkProtocolInfo", "string"),
        e("CurrentConnectionIDs", "string"),
        lista("A_ARG_TYPE_ConnectionStatus", &["OK", "ContentFormatMismatch", "InsufficientBandwidth", "UnreliableChannel", "Unknown"]),
        v("A_ARG_TYPE_ConnectionManager", "string"),
        lista("A_ARG_TYPE_Direction", &["Input", "Output"]),
        v("A_ARG_TYPE_ProtocolInfo", "string"),
        v("A_ARG_TYPE_ConnectionID", "i4"),
        v("A_ARG_TYPE_AVTransportID", "i4"),
        v("A_ARG_TYPE_RcsID", "i4"),
    ],
    acciones: &[
        Acc { nombre: "GetProtocolInfo", args: &[("Source", true, "SourceProtocolInfo"), ("Sink", true, "SinkProtocolInfo")] },
        Acc { nombre: "GetCurrentConnectionIDs", args: &[("ConnectionIDs", true, "CurrentConnectionIDs")] },
        Acc {
            nombre: "GetCurrentConnectionInfo",
            args: &[
                ("ConnectionID", false, "A_ARG_TYPE_ConnectionID"),
                ("RcsID", true, "A_ARG_TYPE_RcsID"),
                ("AVTransportID", true, "A_ARG_TYPE_AVTransportID"),
                ("ProtocolInfo", true, "A_ARG_TYPE_ProtocolInfo"),
                ("PeerConnectionManager", true, "A_ARG_TYPE_ConnectionManager"),
                ("PeerConnectionID", true, "A_ARG_TYPE_ConnectionID"),
                ("Direction", true, "A_ARG_TYPE_Direction"),
                ("Status", true, "A_ARG_TYPE_ConnectionStatus"),
            ],
        },
    ],
};

const S: &str = "A_ARG_TYPE_String";
const B: &str = "A_ARG_TYPE_Bool";
const U: &str = "A_ARG_TYPE_Ui4";

pub const OH_PRODUCT: Servicio = Servicio {
    nombre: "Product",
    tipo: "urn:av-openhome-org:service:Product:1",
    id: "urn:av-openhome-org:serviceId:Product",
    vars: &[
        e("ManufacturerName", "string"),
        e("ManufacturerInfo", "string"),
        e("ManufacturerUrl", "string"),
        e("ManufacturerImageUri", "string"),
        e("ModelName", "string"),
        e("ModelInfo", "string"),
        e("ModelUrl", "string"),
        e("ModelImageUri", "string"),
        e("ProductRoom", "string"),
        e("ProductName", "string"),
        e("ProductInfo", "string"),
        e("ProductUrl", "string"),
        e("ProductImageUri", "string"),
        e("Standby", "boolean"),
        e("SourceIndex", "ui4"),
        e("SourceCount", "ui4"),
        e("SourceXml", "string"),
        e("Attributes", "string"),
        v(S, "string"),
        v(B, "boolean"),
        v(U, "ui4"),
    ],
    acciones: &[
        Acc { nombre: "Manufacturer", args: &[("Name", true, "ManufacturerName"), ("Info", true, "ManufacturerInfo"), ("Url", true, "ManufacturerUrl"), ("ImageUri", true, "ManufacturerImageUri")] },
        Acc { nombre: "Model", args: &[("Name", true, "ModelName"), ("Info", true, "ModelInfo"), ("Url", true, "ModelUrl"), ("ImageUri", true, "ModelImageUri")] },
        Acc {
            nombre: "Product",
            args: &[("Room", true, "ProductRoom"), ("Name", true, "ProductName"), ("Info", true, "ProductInfo"), ("Url", true, "ProductUrl"), ("ImageUri", true, "ProductImageUri")],
        },
        Acc { nombre: "Standby", args: &[("Value", true, "Standby")] },
        Acc { nombre: "SetStandby", args: &[("Value", false, "Standby")] },
        Acc { nombre: "SourceCount", args: &[("Value", true, "SourceCount")] },
        Acc { nombre: "SourceXml", args: &[("Value", true, "SourceXml")] },
        Acc { nombre: "SourceIndex", args: &[("Value", true, "SourceIndex")] },
        Acc { nombre: "SetSourceIndex", args: &[("Value", false, "SourceIndex")] },
        Acc { nombre: "SetSourceIndexByName", args: &[("Value", false, S)] },
        Acc { nombre: "Source", args: &[("Index", false, U), ("SystemName", true, S), ("Type", true, S), ("Name", true, S), ("Visible", true, B)] },
        Acc { nombre: "Attributes", args: &[("Value", true, "Attributes")] },
        Acc { nombre: "SourceXmlChangeCount", args: &[("Value", true, U)] },
    ],
};

pub const OH_PLAYLIST: Servicio = Servicio {
    nombre: "Playlist",
    tipo: "urn:av-openhome-org:service:Playlist:1",
    id: "urn:av-openhome-org:serviceId:Playlist",
    vars: &[
        Var { nombre: "TransportState", tipo: "string", evento: true, valores: &["Playing", "Paused", "Stopped", "Buffering"], rango: None },
        e("Repeat", "boolean"),
        e("Shuffle", "boolean"),
        e("Id", "ui4"),
        e("TracksMax", "ui4"),
        e("ProtocolInfo", "string"),
        e("IdArray", "bin.base64"),
        v("Index", "ui4"),
        v("Relative", "i4"),
        v("Uri", "string"),
        v("Metadata", "string"),
        v("TrackList", "string"),
        v("IdList", "string"),
        v("IdArrayToken", "ui4"),
        v("IdArrayChanged", "boolean"),
    ],
    acciones: &[
        Acc { nombre: "Play", args: &[] },
        Acc { nombre: "Pause", args: &[] },
        Acc { nombre: "Stop", args: &[] },
        Acc { nombre: "Next", args: &[] },
        Acc { nombre: "Previous", args: &[] },
        Acc { nombre: "SetRepeat", args: &[("Value", false, "Repeat")] },
        Acc { nombre: "Repeat", args: &[("Value", true, "Repeat")] },
        Acc { nombre: "SetShuffle", args: &[("Value", false, "Shuffle")] },
        Acc { nombre: "Shuffle", args: &[("Value", true, "Shuffle")] },
        Acc { nombre: "SeekSecondAbsolute", args: &[("Value", false, "Index")] },
        Acc { nombre: "SeekSecondRelative", args: &[("Value", false, "Relative")] },
        Acc { nombre: "SeekId", args: &[("Value", false, "Id")] },
        Acc { nombre: "SeekIndex", args: &[("Value", false, "Index")] },
        Acc { nombre: "TransportState", args: &[("Value", true, "TransportState")] },
        Acc { nombre: "Id", args: &[("Value", true, "Id")] },
        Acc { nombre: "Read", args: &[("Id", false, "Id"), ("Uri", true, "Uri"), ("Metadata", true, "Metadata")] },
        Acc { nombre: "ReadList", args: &[("IdList", false, "IdList"), ("TrackList", true, "TrackList")] },
        Acc { nombre: "Insert", args: &[("AfterId", false, "Id"), ("Uri", false, "Uri"), ("Metadata", false, "Metadata"), ("NewId", true, "Id")] },
        Acc { nombre: "DeleteId", args: &[("Value", false, "Id")] },
        Acc { nombre: "DeleteAll", args: &[] },
        Acc { nombre: "TracksMax", args: &[("Value", true, "TracksMax")] },
        Acc { nombre: "IdArray", args: &[("Token", true, "IdArrayToken"), ("Array", true, "IdArray")] },
        Acc { nombre: "IdArrayChanged", args: &[("Token", false, "IdArrayToken"), ("Value", true, "IdArrayChanged")] },
        Acc { nombre: "ProtocolInfo", args: &[("Value", true, "ProtocolInfo")] },
    ],
};

pub const OH_TIME: Servicio = Servicio {
    nombre: "Time",
    tipo: "urn:av-openhome-org:service:Time:1",
    id: "urn:av-openhome-org:serviceId:Time",
    vars: &[e("TrackCount", "ui4"), e("Duration", "ui4"), e("Seconds", "ui4")],
    acciones: &[Acc { nombre: "Time", args: &[("TrackCount", true, "TrackCount"), ("Duration", true, "Duration"), ("Seconds", true, "Seconds")] }],
};

pub const OH_INFO: Servicio = Servicio {
    nombre: "Info",
    tipo: "urn:av-openhome-org:service:Info:1",
    id: "urn:av-openhome-org:serviceId:Info",
    vars: &[
        e("TrackCount", "ui4"),
        e("DetailsCount", "ui4"),
        e("MetatextCount", "ui4"),
        e("Uri", "string"),
        e("Metadata", "string"),
        e("Duration", "ui4"),
        e("BitRate", "ui4"),
        e("BitDepth", "ui4"),
        e("SampleRate", "ui4"),
        e("Lossless", "boolean"),
        e("CodecName", "string"),
        e("Metatext", "string"),
    ],
    acciones: &[
        Acc { nombre: "Counters", args: &[("TrackCount", true, "TrackCount"), ("DetailsCount", true, "DetailsCount"), ("MetatextCount", true, "MetatextCount")] },
        Acc { nombre: "Track", args: &[("Uri", true, "Uri"), ("Metadata", true, "Metadata")] },
        Acc {
            nombre: "Details",
            args: &[
                ("Duration", true, "Duration"),
                ("BitRate", true, "BitRate"),
                ("BitDepth", true, "BitDepth"),
                ("SampleRate", true, "SampleRate"),
                ("Lossless", true, "Lossless"),
                ("CodecName", true, "CodecName"),
            ],
        },
        Acc { nombre: "Metatext", args: &[("Value", true, "Metatext")] },
    ],
};

pub const OH_VOLUME: Servicio = Servicio {
    nombre: "Volume",
    tipo: "urn:av-openhome-org:service:Volume:1",
    id: "urn:av-openhome-org:serviceId:Volume",
    vars: &[
        e("Volume", "ui4"),
        e("Mute", "boolean"),
        e("Balance", "i4"),
        e("Fade", "i4"),
        e("VolumeLimit", "ui4"),
        e("VolumeMax", "ui4"),
        e("VolumeUnity", "ui4"),
        e("VolumeSteps", "ui4"),
        e("VolumeMilliDbPerStep", "ui4"),
        e("BalanceMax", "ui4"),
        e("FadeMax", "ui4"),
    ],
    acciones: &[
        Acc {
            nombre: "Characteristics",
            args: &[
                ("VolumeMax", true, "VolumeMax"),
                ("VolumeUnity", true, "VolumeUnity"),
                ("VolumeSteps", true, "VolumeSteps"),
                ("VolumeMilliDbPerStep", true, "VolumeMilliDbPerStep"),
                ("BalanceMax", true, "BalanceMax"),
                ("FadeMax", true, "FadeMax"),
            ],
        },
        Acc { nombre: "SetVolume", args: &[("Value", false, "Volume")] },
        Acc { nombre: "VolumeInc", args: &[] },
        Acc { nombre: "VolumeDec", args: &[] },
        Acc { nombre: "Volume", args: &[("Value", true, "Volume")] },
        Acc { nombre: "SetBalance", args: &[("Value", false, "Balance")] },
        Acc { nombre: "BalanceInc", args: &[] },
        Acc { nombre: "BalanceDec", args: &[] },
        Acc { nombre: "Balance", args: &[("Value", true, "Balance")] },
        Acc { nombre: "SetFade", args: &[("Value", false, "Fade")] },
        Acc { nombre: "FadeInc", args: &[] },
        Acc { nombre: "FadeDec", args: &[] },
        Acc { nombre: "Fade", args: &[("Value", true, "Fade")] },
        Acc { nombre: "SetMute", args: &[("Value", false, "Mute")] },
        Acc { nombre: "Mute", args: &[("Value", true, "Mute")] },
        Acc { nombre: "VolumeLimit", args: &[("Value", true, "VolumeLimit")] },
    ],
};

pub const SERVICIOS: [&Servicio; 8] =
    [&AV_TRANSPORT, &RENDERING_CONTROL, &CONNECTION_MANAGER, &OH_PRODUCT, &OH_PLAYLIST, &OH_TIME, &OH_INFO, &OH_VOLUME];

pub fn servicio(nombre: &str) -> Option<&'static Servicio> {
    SERVICIOS.iter().copied().find(|s| s.nombre.eq_ignore_ascii_case(nombre))
}

pub const TIPO_DISPOSITIVO: &str = "urn:schemas-upnp-org:device:MediaRenderer:1";

pub fn dispositivo(nombre: &str, uuid: &str) -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<root xmlns=\"urn:schemas-upnp-org:device-1-0\" xmlns:dlna=\"urn:schemas-dlna-org:device-1-0\"><specVersion><major>1</major><minor>0</minor></specVersion><device>",
    );
    s.push_str(&format!("<deviceType>{TIPO_DISPOSITIVO}</deviceType>"));
    s.push_str(&format!("<friendlyName>{}</friendlyName>", escapar(nombre)));
    s.push_str("<manufacturer>Acracia</manufacturer><modelDescription>Renderer bit-perfect con PEQ</modelDescription>");
    s.push_str(&format!("<modelName>Acracia</modelName><modelNumber>{}</modelNumber>", env!("CARGO_PKG_VERSION")));
    s.push_str(&format!("<UDN>uuid:{uuid}</UDN><dlna:X_DLNADOC>DMR-1.50</dlna:X_DLNADOC>"));
    s.push_str("<iconList><icon><mimetype>image/png</mimetype><width>128</width><height>128</height><depth>32</depth><url>/icono.png</url></icon></iconList>");
    s.push_str("<serviceList>");
    for sv in SERVICIOS {
        s.push_str(&format!(
            "<service><serviceType>{}</serviceType><serviceId>{}</serviceId><SCPDURL>/scpd/{n}.xml</SCPDURL><controlURL>/control/{n}</controlURL><eventSubURL>/evento/{n}</eventSubURL></service>",
            sv.tipo,
            sv.id,
            n = sv.nombre
        ));
    }
    s.push_str("</serviceList></device></root>");
    s
}

pub fn scpd(sv: &Servicio) -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<scpd xmlns=\"urn:schemas-upnp-org:service-1-0\"><specVersion><major>1</major><minor>0</minor></specVersion><actionList>",
    );
    for a in sv.acciones {
        s.push_str(&format!("<action><name>{}</name>", a.nombre));
        if !a.args.is_empty() {
            s.push_str("<argumentList>");
            for (n, salida, var) in a.args {
                s.push_str(&format!(
                    "<argument><name>{n}</name><direction>{}</direction><relatedStateVariable>{var}</relatedStateVariable></argument>",
                    if *salida { "out" } else { "in" }
                ));
            }
            s.push_str("</argumentList>");
        }
        s.push_str("</action>");
    }
    s.push_str("</actionList><serviceStateTable>");
    for var in sv.vars {
        s.push_str(&format!(
            "<stateVariable sendEvents=\"{}\"><name>{}</name><dataType>{}</dataType>",
            if var.evento { "yes" } else { "no" },
            var.nombre,
            var.tipo
        ));
        if !var.valores.is_empty() {
            s.push_str("<allowedValueList>");
            for val in var.valores {
                s.push_str(&format!("<allowedValue>{val}</allowedValue>"));
            }
            s.push_str("</allowedValueList>");
        }
        if let Some((min, max, paso)) = var.rango {
            s.push_str(&format!("<allowedValueRange><minimum>{min}</minimum><maximum>{max}</maximum><step>{paso}</step></allowedValueRange>"));
        }
        s.push_str("</stateVariable>");
    }
    s.push_str("</serviceStateTable></scpd>");
    s
}

#[cfg(test)]
mod pruebas {
    use super::*;

    /// Cada argumento apunta a una variable que existe en su servicio.
    #[test]
    fn argumentos_con_variable() {
        for sv in SERVICIOS {
            for a in sv.acciones {
                for (n, _, var) in a.args {
                    assert!(sv.vars.iter().any(|v| v.nombre == *var), "{}::{} {n} → {var}", sv.nombre, a.nombre);
                }
            }
            let x = super::super::xml::leer(&scpd(sv));
            assert!(x.buscar("actionList").is_some());
        }
    }
}
