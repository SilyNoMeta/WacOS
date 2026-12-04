use std::time::Duration as Interval;

use comum::ctxmenu::Item;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::System::Threading::GetCurrentProcessId;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::*;

use crate::keepawake::{self, Duration, Options, StartError, Status};
use crate::{alertas, apps, shell};

const DURATIONS: [(i32, &str, u64); 4] = [
    (1, "Ativar por 15 minutos", 15),
    (2, "Ativar por 30 minutos", 30),
    (3, "Ativar por 1 hora", 60),
    (4, "Ativar por 2 horas", 120),
];
const UNLIMITED: i32 = 5;
const STOP: i32 = 6;
const DISPLAY: i32 = 7;
const BATTERY: i32 = 8;
const PROCESS_START: i32 = 100;
const DISPLAY_SETTING: &str = "cafeina_tela";
const BATTERY_SETTING: &str = "cafeina_bateria";

fn options() -> Options {
    Options {
        keep_display_on: shell::setting(DISPLAY_SETTING, "0") == "1",
        stop_on_low_battery: shell::setting(BATTERY_SETTING, "1") != "0",
    }
}

fn activated(result: Result<(), StartError>) {
    if let Err(err) = result {
        let message = match err {
            StartError::LowBattery => "Bateria fraca: a Cafeína não foi ativada.",
            StartError::ApplicationUnavailable(_) => "Este processo não está mais disponível.",
            _ => "Não foi possível ativar a Cafeína.",
        };
        alertas::informar(&tr("Cafeína"), &tr(message), "");
    }
    super::render_if_changed();
}

pub(super) fn toggle() {
    if keepawake::status().is_some() {
        keepawake::stop();
        super::render_if_changed();
    } else {
        activated(keepawake::start(Duration::Unlimited, options()));
    }
}

fn remaining_text(time: Interval) -> String {
    let seconds = time.as_secs() + u64::from(time.subsec_nanos() > 0);
    if seconds >= 3600 {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

fn summary(status: Option<Status>) -> String {
    match status {
        Some(status) if status.application.is_some() => tr("Ativa até o processo fechar"),
        Some(Status { remaining: Some(time), .. }) => tr("Tempo restante: {tempo}").replace("{tempo}", &remaining_text(time)),
        Some(_) => tr("Ativa sem limite"),
        None => tr("Cafeína inativa"),
    }
}

pub(super) fn tooltip() -> String {
    tr(if keepawake::status().is_some() {
        "Cafeína ativa • clique para parar, clique direito para opções"
    } else {
        "Cafeína desligada • clique para ativar, clique direito para opções"
    })
}

struct Target {
    window: HWND,
    pid: u32,
    label: String,
}

fn process_window(window: HWND) -> Option<(HWND, u32)> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if pid == 0 || pid == GetCurrentProcessId() {
            return None;
        }
        if shell::class_name(window) != "ApplicationFrameWindow" {
            return Some((window, pid));
        }
        // Aplicativos empacotados podem ter uma janela de fachada em outro processo.
        struct Content { host_pid: u32, target: Option<(HWND, u32)> }
        unsafe extern "system" fn child(hwnd: HWND, data: LPARAM) -> BOOL {
            let content = &mut *(data.0 as *mut Content);
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != 0 && pid != content.host_pid && shell::class_name(hwnd) == "Windows.UI.Core.CoreWindow" {
                content.target = Some((hwnd, pid));
                return FALSE;
            }
            TRUE
        }
        let mut content = Content { host_pid: pid, target: None };
        let _ = EnumChildWindows(window, Some(child), LPARAM(&mut content as *mut _ as isize));
        content.target
    }
}

fn targets() -> Vec<Target> {
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for app in apps::list().iter() {
        for win in &app.wins {
            let Some((window, pid)) = process_window(win.hwnd) else { continue };
            if !seen.insert(pid) {
                continue;
            }
            let name = apps::nome_visivel(&app.name, if app.exe.is_empty() { &app.id } else { &app.exe });
            let title: String = win.title.chars().take(55).collect();
            let label = if title.is_empty() || title == name { format!("{name} · {pid}") } else { format!("{name} — {title} · {pid}") };
            result.push(Target { window, pid, label });
        }
    }
    result.sort_by_key(|target| target.label.to_lowercase());
    result
}

pub(super) fn menu(hit: i32) {
    let status = keepawake::status();
    let options = status.map_or_else(options, |s| s.options);
    let targets = targets();
    let mut title = summary(status);
    if let Some(pid) = status.and_then(|s| s.application) {
        if let Some(target) = targets.iter().find(|t| t.pid == pid) {
            title.push_str(&format!(" — {}", target.label));
        }
    }
    let mut items = vec![Item::new(&title, 0).disabled(true), Item::sep()];
    items.extend(DURATIONS.iter().map(|(id, title, _)| Item::new(&tr(title), *id)));
    items.push(Item::new(&tr("Ativar sem limite"), UNLIMITED));

    let mut process = Item::new(&tr("Até o processo fechar…"), 0);
    process.sub = targets.iter().enumerate().map(|(i, target)| Item::new(&target.label, PROCESS_START + i as i32)).collect();
    if process.sub.is_empty() {
        process.sub.push(Item::new(&tr("Nenhuma janela de aplicativo disponível"), 0).disabled(true));
    }
    items.push(process);
    if status.is_some() {
        items.push(Item::new(&tr("Parar a Cafeína"), STOP));
    }
    let battery = tr("Parar com bateria fraca (≤ {limite}%)").replace("{limite}", &keepawake::LOW_BATTERY_PERCENT.to_string());
    items.extend([
        Item::sep(),
        Item::new(&tr("Manter a tela ligada"), DISPLAY).checked(options.keep_display_on),
        Item::new(&battery, BATTERY).checked(options.stop_on_low_battery),
    ]);
    let choice = super::show_at(hit, &items);
    match choice {
        UNLIMITED => activated(keepawake::start(Duration::Unlimited, options)),
        STOP => {
            keepawake::stop();
            super::render_if_changed();
        }
        DISPLAY | BATTERY => {
            let mut new = options;
            let (key, value) = if choice == DISPLAY {
                new.keep_display_on = !new.keep_display_on;
                (DISPLAY_SETTING, new.keep_display_on)
            } else {
                new.stop_on_low_battery = !new.stop_on_low_battery;
                (BATTERY_SETTING, new.stop_on_low_battery)
            };
            let result = keepawake::set_options(new);
            if result.is_ok() {
                shell::set_setting(key, if value { "1" } else { "0" });
            }
            activated(result);
        }
        id if id >= PROCESS_START => {
            if let Some(target) = targets.get((id - PROCESS_START) as usize) {
                activated(keepawake::start_for_window(target.window, target.pid, options));
            }
        }
        id => {
            if let Some((_, _, minutes)) = DURATIONS.iter().find(|(cmd, _, _)| *cmd == id) {
                activated(keepawake::start(Duration::Timed(Interval::from_secs(*minutes * 60)), options));
            }
        }
    }
}

pub(super) unsafe fn draw(rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, x: f32, y: f32, active: bool) {
    let cup = rr(rf(x - 6.5, y - 2.7, x + 3.6, y + 5.7), 2.0, 2.0);
    let handle = rr(rf(x + 2.9, y - 1.7, x + 7.1, y + 2.6), 1.8, 1.8);
    rt.PushAxisAlignedClip(&rf(x + 3.6, y - 4.0, x + 9.0, y + 5.0), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    rt.DrawRoundedRectangle(&handle, br, 1.35, None);
    rt.PopAxisAlignedClip();
    if active {
        rt.FillRoundedRectangle(&cup, br);
        for offset in [-3.6, 0.1] {
            rt.DrawLine(pt(x + offset, y - 4.5), pt(x + offset + 0.9, y - 7.1), br, 1.1, None);
        }
    } else {
        rt.DrawRoundedRectangle(&cup, br, 1.35, None);
    }
    rt.DrawLine(pt(x - 7.0, y + 7.3), pt(x + 4.7, y + 7.3), br, 1.15, None);
}

#[cfg(test)]
mod tests {
    use super::{remaining_text, Interval};

    #[test]
    fn countdown_rounds_up_and_formats_hours() {
        assert_eq!(remaining_text(Interval::from_millis(100)), "0:01");
        assert_eq!(remaining_text(Interval::from_secs(30 * 60)), "30:00");
        assert_eq!(remaining_text(Interval::from_secs(2 * 3600)), "2:00:00");
    }
}
