//! Agendamento da aparência compartilhado pelo Shell e pelos Ajustes.
use crate::windows::{
    core::w,
    Devices::Geolocation::{Geolocator, PositionStatus},
    Foundation::TimeSpan,
    Win32::{
        Foundation::{E_ACCESSDENIED, LPARAM, WPARAM},
        System::{Registry::*, SystemInformation::{GetLocalTime, GetSystemTime}},
        UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE},
    },
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const HORA_ESCURA: (&str, &str) = ("aparencia_hora_escura", "19:00");
pub const HORA_CLARA: (&str, &str) = ("aparencia_hora_clara", "07:00");
pub const MODO: &str = "aparencia_auto";
pub const ORIGEM: &str = "aparencia_local";
pub const PERMISSAO: &str = "aparencia_local_permitida";
pub const COORDENADAS: &str = "aparencia_coordenadas";
pub const IDADE_MAXIMA: Duration = Duration::from_secs(24 * 60 * 60);
const MINUTOS_DIA: f64 = 1440.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coordenadas {
    pub latitude: f64,
    pub longitude: f64,
}

impl Coordenadas {
    fn novas(latitude: f64, longitude: f64) -> Option<Self> {
        (latitude.abs() <= 90.0 && longitude.abs() <= 180.0).then_some(Self { latitude, longitude })
    }

    pub fn ler(texto: &str) -> Option<Self> {
        let mut partes = texto.split_whitespace();
        let latitude = partes.next()?.replace(',', ".").parse().ok()?;
        let longitude = partes.next()?.replace(',', ".").parse().ok()?;
        if partes.next().is_some() {
            return None;
        }
        Self::novas(latitude, longitude)
    }
}

pub fn ler_hora(texto: &str) -> Option<u16> {
    let b = texto.as_bytes();
    if b.len() != 5 || b[2] != b':' || ![0, 1, 3, 4].iter().all(|&i| b[i].is_ascii_digit()) {
        return None;
    }
    let hora = texto[..2].parse::<u16>().ok()?;
    let minuto = texto[3..].parse::<u16>().ok()?;
    (hora < 24 && minuto < 60).then_some(hora * 60 + minuto)
}

fn escuro_no_horario(agora: u16, mut escuro: u16, mut claro: u16) -> bool {
    if escuro == claro {
        (escuro, claro) = (19 * 60, 7 * 60);
    }
    if escuro < claro {
        (escuro..claro).contains(&agora)
    } else {
        agora >= escuro || agora < claro
    }
}

fn escuro_no_sol(c: Coordenadas, ano: u16, mes: u16, dia: u16, minuto: f64) -> bool {
    let bissexto = ano % 4 == 0 && (ano % 100 != 0 || ano % 400 == 0);
    let dias_ate_mes = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let dias = dias_ate_mes[(mes - 1) as usize] + dia - 1 + u16::from(bissexto && mes > 2);
    // NOAA, General Solar Position Calculations. Em UTC, sem ajustes de fuso ou horário de verão.
    // https://gml.noaa.gov/grad/solcalc/solareqns.PDF
    let g = std::f64::consts::TAU * (f64::from(dias) + minuto / MINUTOS_DIA - 0.5)
        / if bissexto { 366.0 } else { 365.0 };
    let equacao = 229.18
        * (0.000075 + 0.001868 * g.cos() - 0.032077 * g.sin()
            - 0.014615 * (2.0 * g).cos() - 0.040849 * (2.0 * g).sin());
    let declinacao = 0.006918 - 0.399912 * g.cos() + 0.070257 * g.sin()
        - 0.006758 * (2.0 * g).cos() + 0.000907 * (2.0 * g).sin()
        - 0.002697 * (3.0 * g).cos() + 0.00148 * (3.0 * g).sin();
    let angulo = ((minuto + equacao + 4.0 * c.longitude) / 4.0 - 180.0).to_radians();
    let latitude = c.latitude.to_radians();
    let zenite = latitude.sin() * declinacao.sin() + latitude.cos() * declinacao.cos() * angulo.cos();
    // O limiar inclui refração e o raio aparente do Sol, inclusive nos polos.
    zenite < 90.833_f64.to_radians().cos()
}

pub fn usa_localizacao_do_windows(ler: impl Fn(&str, &str) -> String) -> bool {
    ler(MODO, "0") == "sol" && ler(ORIGEM, "auto") == "auto"
}

pub fn escuro_agora(ler: impl Fn(&str, &str) -> String) -> Option<bool> {
    match ler(MODO, "0").as_str() {
        "1" => {}
        "sol" => {
            let c = if ler(ORIGEM, "auto") == "auto" {
                posicao_recente(IDADE_MAXIMA)
            } else {
                Coordenadas::ler(&ler(COORDENADAS, ""))
            };
            if let Some(c) = c {
                let utc = unsafe { GetSystemTime() };
                let minuto = f64::from(utc.wHour * 60 + utc.wMinute) + f64::from(utc.wSecond) / 60.0;
                return Some(escuro_no_sol(c, utc.wYear, utc.wMonth, utc.wDay, minuto));
            }
        }
        _ => return None,
    }
    let t = unsafe { GetLocalTime() };
    let escuro = ler_hora(&ler(HORA_ESCURA.0, HORA_ESCURA.1)).unwrap_or(19 * 60);
    let claro = ler_hora(&ler(HORA_CLARA.0, HORA_CLARA.1)).unwrap_or(7 * 60);
    Some(escuro_no_horario(t.wHour * 60 + t.wMinute, escuro, claro))
}

pub fn aplicar(escuro: bool) -> bool {
    let mut mudou = false;
    let claro = u32::from(!escuro);
    let chave = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    unsafe {
        for nome in [w!("AppsUseLightTheme"), w!("SystemUsesLightTheme")] {
            let mut atual = 1u32;
            let mut bytes = 4;
            let _ = RegGetValueW(HKEY_CURRENT_USER, chave, nome, RRF_RT_REG_DWORD, None, Some((&mut atual as *mut u32).cast()), Some(&mut bytes));
            if atual != claro {
                mudou |= RegSetKeyValueW(HKEY_CURRENT_USER, chave, nome, REG_DWORD.0, Some((&claro as *const u32).cast()), 4).is_ok();
            }
        }
    }
    if mudou {
        std::thread::spawn(|| unsafe {
            let _ = SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(w!("ImmersiveColorSet").as_ptr() as isize), SMTO_ABORTIFHUNG, 200, None);
        });
    }
    mudou
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ErroLocalizacao { Negada, Indisponivel }

impl From<crate::windows::core::Error> for ErroLocalizacao {
    fn from(erro: crate::windows::core::Error) -> Self {
        if erro.code() == E_ACCESSDENIED { Self::Negada } else { Self::Indisponivel }
    }
}

pub fn buscar_localizacao() -> Result<Coordenadas, ErroLocalizacao> {
    let localizador = Geolocator::new()?;
    if localizador.LocationStatus()? == PositionStatus::Disabled {
        return Err(ErroLocalizacao::Negada);
    }
    let p = localizador.GetGeopositionAsyncWithAgeAndTimeout(
        TimeSpan { Duration: 5 * 60 * 10_000_000 },
        TimeSpan { Duration: 12 * 10_000_000 },
    )?.get()?.Coordinate()?.Point()?.Position()?;
    Coordenadas::novas(p.Latitude, p.Longitude).ok_or(ErroLocalizacao::Indisponivel)
}

fn agora_unix() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() }

pub fn posicao_recente(idade_maxima: Duration) -> Option<Coordenadas> {
    let mut dados = [0u64; 3];
    let mut bytes = std::mem::size_of_val(&dados) as u32;
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, w!("Software\\WacOS\\Aparencia"), w!("UltimaPosicao"), RRF_RT_REG_BINARY,
            None, Some(dados.as_mut_ptr().cast()), Some(&mut bytes)).ok().ok()?;
    }
    if bytes as usize != std::mem::size_of_val(&dados) || agora_unix().checked_sub(dados[0])? > idade_maxima.as_secs() {
        return None;
    }
    Coordenadas::novas(f64::from_bits(dados[1]), f64::from_bits(dados[2]))
}

pub fn gravar_posicao(c: Coordenadas) {
    // Arredonda para cerca de 1 km. Os cálculos solares são locais.
    let arredondar = |p: f64| ((p * 100.0).round() / 100.0).to_bits();
    let dados = [agora_unix(), arredondar(c.latitude), arredondar(c.longitude)];
    unsafe {
        let _ = RegSetKeyValueW(HKEY_CURRENT_USER, w!("Software\\WacOS\\Aparencia"), w!("UltimaPosicao"), REG_BINARY.0,
            Some(dados.as_ptr().cast()), std::mem::size_of_val(&dados) as u32);
    }
}

pub fn limpar_posicao() {
    unsafe { let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, w!("Software\\WacOS\\Aparencia"), w!("UltimaPosicao")); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horario_local_com_e_sem_meia_noite() {
        assert!(escuro_no_horario(0, 1140, 420));
        assert!(!escuro_no_horario(419, 420, 1140));
        assert!(escuro_no_horario(420, 420, 1140));
        assert!(!escuro_no_horario(420, 1140, 420));
        assert!(escuro_no_horario(1140, 1140, 420));
        assert!(!escuro_no_horario(1140, 420, 1140));
    }

    #[test]
    fn valida_dados_de_entrada() {
        assert_eq!(ler_hora("00:00"), Some(0));
        assert_eq!(ler_hora("23:59"), Some(1439));
        for hora in ["24:00", "12:60", "1:30", "1é:15", "01:15 "] { assert_eq!(ler_hora(hora), None); }
        assert_eq!(Coordenadas::ler("48,86 2,35"), Coordenadas::novas(48.86, 2.35));
        for c in ["NaN 2", "0 180.01", "-90.01 0", "1 2 3", "1,2.1 2"] {
            assert_eq!(Coordenadas::ler(c), None);
        }
    }

    #[test]
    fn nascer_e_por_do_sol_em_paris_e_dia_polar_em_tromso() {
        let paris = Coordenadas::novas(48.86, 2.35).unwrap();
        assert!(escuro_no_sol(paris, 2024, 6, 21, 3.0 * 60.0));
        assert!(!escuro_no_sol(paris, 2024, 6, 21, 4.0 * 60.0));
        assert!(!escuro_no_sol(paris, 2024, 6, 21, 19.75 * 60.0));
        assert!(escuro_no_sol(paris, 2024, 6, 21, 20.25 * 60.0));
        let tromso = Coordenadas::novas(69.65, 18.96).unwrap();
        assert!(!escuro_no_sol(tromso, 2026, 6, 21, 0.0));
        assert!(escuro_no_sol(tromso, 2026, 12, 21, 12.0 * 60.0));
    }
}
