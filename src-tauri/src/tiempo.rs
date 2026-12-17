//! Unidades de tiempo y fecha y hora UTC del reloj del sistema, sin
//! dependencias. La fecha la usa el comentario de los archivos que se
//! escriben para Equalizer APO.

pub const MS_POR_SEGUNDO: f64 = 1000.0;
pub const SEGUNDOS_POR_MINUTO: i64 = 60;
pub const MINUTOS_POR_HORA: i64 = 60;
pub const SEGUNDOS_POR_HORA: i64 = MINUTOS_POR_HORA * SEGUNDOS_POR_MINUTO;
pub const HORAS_POR_DIA: i64 = 24;
pub const SEGUNDOS_POR_DIA: i64 = HORAS_POR_DIA * SEGUNDOS_POR_HORA;
const MESES_POR_ANIO: i64 = 12;

// Algoritmo de días civiles de Howard Hinnant («civil_from_days»): cuenta
// en eras de 400 años gregorianos que empiezan el 1 de marzo, para que el
// 29 de febrero caiga al final del año.
/// Días del 0000-03-01 al 1970-01-01.
const DIAS_HASTA_1970: i64 = 719_468;
const ANIOS_POR_ERA: i64 = 400;
const DIAS_POR_ERA: i64 = 146_097;
const DIAS_POR_ANIO: i64 = 365;
/// Bisiesto cada 4 años, salvo los múltiplos de 100.
const ANIOS_BISIESTO: i64 = 4;
const ANIOS_POR_SIGLO: i64 = 100;
/// Último día de los ciclos de 4 años, de 100 años y de la era, que es
/// donde caen los días que sobran de los bisiestos.
const FIN_CICLO_4_ANIOS: i64 = ANIOS_BISIESTO * DIAS_POR_ANIO;
const FIN_SIGLO: i64 = ANIOS_POR_SIGLO * DIAS_POR_ANIO + ANIOS_POR_SIGLO / ANIOS_BISIESTO - 1;
const FIN_ERA: i64 = DIAS_POR_ERA - 1;
/// De marzo a julio (y de agosto a diciembre) hay 153 días en 5 meses: el
/// mes sale de una recta con esa pendiente.
const DIAS_CADA_5_MESES: i64 = 153;
const MESES_POR_TRAMO: i64 = 5;
/// Corrección de la recta para que cada mes empiece en su día.
const AJUSTE_MES: i64 = 2;
/// Marzo es el primer mes del año del algoritmo.
const MARZO: i64 = 3;

/// Fecha y hora en UTC.
pub struct Fecha {
    pub anio: i64,
    /// 1 (enero) a 12.
    pub mes: i64,
    pub dia: i64,
    pub hora: i64,
    pub minuto: i64,
    pub segundo: i64,
}

/// Fecha y hora UTC de ahora.
pub fn ahora_utc() -> Fecha {
    desde_1970(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0))
}

/// Fecha y hora UTC de `s` segundos desde el 1970-01-01.
fn desde_1970(s: i64) -> Fecha {
    let (dias, resto) = (s.div_euclid(SEGUNDOS_POR_DIA), s.rem_euclid(SEGUNDOS_POR_DIA));
    let z = dias + DIAS_HASTA_1970;
    let era = z.div_euclid(DIAS_POR_ERA);
    let doe = z - era * DIAS_POR_ERA;
    let yoe = (doe - doe / FIN_CICLO_4_ANIOS + doe / FIN_SIGLO - doe / FIN_ERA) / DIAS_POR_ANIO;
    let doy = doe - (DIAS_POR_ANIO * yoe + yoe / ANIOS_BISIESTO - yoe / ANIOS_POR_SIGLO);
    let mp = (MESES_POR_TRAMO * doy + AJUSTE_MES) / DIAS_CADA_5_MESES;
    let dia = doy - (DIAS_CADA_5_MESES * mp + AJUSTE_MES) / MESES_POR_TRAMO + 1;
    let mes = (mp + MARZO - 1) % MESES_POR_ANIO + 1;
    let anio = yoe + era * ANIOS_POR_ERA + i64::from(mes < MARZO);
    Fecha {
        anio,
        mes,
        dia,
        hora: resto / SEGUNDOS_POR_HORA,
        minuto: resto % SEGUNDOS_POR_HORA / SEGUNDOS_POR_MINUTO,
        segundo: resto % SEGUNDOS_POR_MINUTO,
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn constantes_del_algoritmo() {
        assert_eq!(FIN_CICLO_4_ANIOS, 1460);
        assert_eq!(FIN_SIGLO, 36_524);
        assert_eq!(FIN_ERA, 146_096);
        assert_eq!(SEGUNDOS_POR_DIA, 86_400);
    }

    #[test]
    fn fechas_conocidas() {
        let f = |s| {
            let x = desde_1970(s);
            (x.anio, x.mes, x.dia, x.hora, x.minuto, x.segundo)
        };
        assert_eq!(f(0), (1970, 1, 1, 0, 0, 0));
        // 2000-02-29 (bisiesto de siglo) 12:34:56.
        assert_eq!(f(951_827_696), (2000, 2, 29, 12, 34, 56));
        // 2100-03-01 00:00:00 (2100 no es bisiesto).
        assert_eq!(f(4_107_542_400), (2100, 3, 1, 0, 0, 0));
        // 1969-12-31 23:59:59.
        assert_eq!(f(-1), (1969, 12, 31, 23, 59, 59));
    }

    #[test]
    fn mes_desde_marzo() {
        // El algoritmo original: si mp < 10 { mp + 3 } else { mp - 9 }.
        for mp in 0..MESES_POR_ANIO {
            let original = if mp < 10 { mp + 3 } else { mp - 9 };
            assert_eq!((mp + MARZO - 1) % MESES_POR_ANIO + 1, original);
        }
    }
}
