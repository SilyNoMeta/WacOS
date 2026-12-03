//! Relógio (src\relogio\main.cpp): Relógio Mundial, Alarmes, Cronômetro e Timer.
//! Dados em %APPDATA%\Shell\relogio.txt (o mesmo arquivo; quem toca os alarmes é o Shell).
#![windows_subsystem = "windows"]

use std::f64::consts::PI;

use comum::app2d::{self, *};
use comum::windows::core::*;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Direct2D::Common::*;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::DirectWrite::*;
use comum::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use comum::windows::Win32::Media::Audio::*;
use comum::windows::Win32::System::LibraryLoader::*;
use comum::windows::Win32::System::SystemInformation::*;
use comum::windows::Win32::System::Time::*;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::*;

static MAPA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/mapa.bin"));
const MAPA_W: u32 = 768;
const MAPA_H: u32 = 375;
const MAPA_LAT_BAIXO: f64 = -85.957;

const WM_FIELDLOST: u32 = WM_APP + 77;
const WM_CITYFOUND: u32 = WM_APP + 8;
const WIDGET_WORLD: i32 = 4;
const LOCAL_CLOCK: i32 = 5;

const CITIES: [(&str, &str); 34] = [
    ("São Paulo", "E. South America Standard Time"),
    ("Rio de Janeiro", "E. South America Standard Time"),
    ("Manaus", "SA Western Standard Time"),
    ("Fortaleza", "SA Eastern Standard Time"),
    ("Lisboa", "GMT Standard Time"),
    ("Londres", "GMT Standard Time"),
    ("Paris", "Romance Standard Time"),
    ("Berlim", "W. Europe Standard Time"),
    ("Madri", "Romance Standard Time"),
    ("Roma", "W. Europe Standard Time"),
    ("Atenas", "GTB Standard Time"),
    ("Istambul", "Turkey Standard Time"),
    ("Moscou", "Russian Standard Time"),
    ("Dubai", "Arabian Standard Time"),
    ("Mumbai", "India Standard Time"),
    ("Singapura", "Singapore Standard Time"),
    ("Pequim", "China Standard Time"),
    ("Tóquio", "Tokyo Standard Time"),
    ("Seul", "Korea Standard Time"),
    ("Sydney", "AUS Eastern Standard Time"),
    ("Auckland", "New Zealand Standard Time"),
    ("Honolulu", "Hawaiian Standard Time"),
    ("Los Angeles", "Pacific Standard Time"),
    ("Denver", "Mountain Standard Time"),
    ("Chicago", "Central Standard Time"),
    ("Nova York", "Eastern Standard Time"),
    ("Cidade do México", "Central Standard Time (Mexico)"),
    ("Bogotá", "SA Pacific Standard Time"),
    ("Buenos Aires", "Argentina Standard Time"),
    ("Santiago", "Pacific SA Standard Time"),
    ("Joanesburgo", "South Africa Standard Time"),
    ("Cairo", "Egypt Standard Time"),
    ("Nairóbi", "E. Africa Standard Time"),
    ("UTC", "UTC"),
];
const COORDS: [(f64, f64); 34] = [
    (-23.55, -46.63), (-22.91, -43.17), (-3.12, -60.02), (-3.73, -38.53), (38.72, -9.14), (51.51, -0.13), (48.86, 2.35),
    (52.52, 13.40), (40.42, -3.70), (41.90, 12.50), (37.98, 23.73), (41.01, 28.98), (55.76, 37.62), (25.20, 55.27), (19.08, 72.88),
    (1.35, 103.82), (39.90, 116.41), (35.68, 139.69), (37.57, 126.98), (-33.87, 151.21), (-36.85, 174.76), (21.31, -157.86),
    (34.05, -118.24), (39.74, -104.99), (41.88, -87.63), (40.71, -74.01), (19.43, -99.13), (4.71, -74.07), (-34.60, -58.38),
    (-33.45, -70.67), (-26.20, 28.05), (30.04, 31.24), (-1.29, 36.82), (51.48, 0.0),
];
const CUSTOM0: i32 = 1000;

#[derive(Clone)]
struct Custom {
    name: String,
    tz: String,
}
#[derive(Clone)]
struct Alarm {
    id: i32,
    hh: i32,
    mm: i32,
    on: bool,
    label: String,
    days: i32,
}

#[derive(Clone, Copy, PartialEq)]
enum H {
    Tab,
    Add,
    World,
    Alarm,
    AlarmTime,
    AlarmLabel,
    AlarmOptions,
    Switch,
    SwA,
    SwB,
    TmPreset,
    TmMinus,
    TmPlus,
    TmA,
    TmB,
    WidgetCity,
    WidgetZone,
    WidgetRemove,
}
#[derive(Clone, Copy)]
struct Hit {
    kind: H,
    arg: i32,
    r: RectF,
}

#[derive(Clone, Copy)]
struct ScrollTrack {
    frame: RectF,
    thumb: RectF,
}

#[derive(Default)]
struct App {
    tb: f32,
    tab: i32,
    custom: Vec<Custom>,
    world: Vec<i32>,
    widget_cities: Option<Vec<widget_clock::City>>,
    tz_cache: Vec<(String, DYNAMIC_TIME_ZONE_INFORMATION)>,
    tz_missing: Vec<String>,
    alarms: Vec<Alarm>,
    clock_scroll: [f32; 3],
    clock_scroll_max: [f32; 3],
    scroll_track: Option<ScrollTrack>,
    scroll_grab: Option<f32>,
    next_id: i32,
    file: std::path::PathBuf,
    sw_run: bool,
    sw_start: u64,
    sw_acc: u64,
    laps: Vec<u64>,
    tm_min: i32,
    tm_run: bool,
    tm_paused: bool,
    tm_end: u64,
    tm_left: u64,
    hits: Vec<Hit>,
    map: Option<(usize, bool, i64, ID2D1Bitmap)>,
    scroll_world: f32,
    world_scroll_limit: f32,
    tf: Vec<IDWriteTextFormat>,
    clock_tf: Vec<IDWriteTextFormat>,
    last_alarm_min: i32,
    tick_n: u32,
}
static A: Global<Option<App>> = Global::new(None);
fn a() -> &'static mut App {
    A.get().as_mut().unwrap()
}
// índices em a().tf
const SEG: usize = 0;
const BIGR: usize = 2;
const HUGE: usize = 3;
const ROW: usize = 4;
const SUB: usize = 5;
const BTN: usize = 6;
const ICON: usize = 7;
const MONO: usize = 8;
const WORLD_CITY: usize = 9;
const WORLD_TIME: usize = 10;
const DIAL: usize = 11;
const CARD: usize = 12;
const CARDSUB: usize = 13;
const GOLDEN_SEG: usize = CARDSUB + 1;
const GOLDEN_SEG_COMPACT: usize = GOLDEN_SEG + 1;
const ALARM_TIME: usize = 0;
const CLOCK_NUM: usize = 1;
const CLOCK_NUM_MED: usize = 2;
const CLOCK_NUM_SMALL: usize = 3;
fn clock_tf(i: usize) -> &'static IDWriteTextFormat {
    &a().clock_tf[i]
}

fn tf(i: usize) -> &'static IDWriteTextFormat {
    &a().tf[i]
}

fn city_tz(i: i32) -> String {
    if i >= CUSTOM0 {
        a().custom[(i - CUSTOM0) as usize].tz.clone()
    } else {
        CITIES[i as usize].1.into()
    }
}
fn city_name(i: i32) -> String {
    if i >= CUSTOM0 {
        a().custom[(i - CUSTOM0) as usize].name.clone()
    } else {
        tr(CITIES[i as usize].0)
    }
}
fn tz_info(nome: &str) -> Option<DYNAMIC_TIME_ZONE_INFORMATION> {
    if let Some((_, d)) = a().tz_cache.iter().find(|c| c.0 == nome) {
        return Some(*d);
    }
    if a().tz_missing.iter().any(|m| m == nome) {
        return None;
    }
    let mut k = 0;
    loop {
        let mut d = DYNAMIC_TIME_ZONE_INFORMATION::default();
        if unsafe { EnumDynamicTimeZoneInformation(k, &mut d) } != 0 {
            break;
        }
        if from_w(&d.TimeZoneKeyName).eq_ignore_ascii_case(nome) {
            a().tz_cache.push((nome.into(), d));
            return Some(d);
        }
        k += 1;
    }
    a().tz_missing.push(nome.into());
    None
}
fn city_time(i: i32) -> Option<SYSTEMTIME> {
    time_in(&city_tz(i))
}
fn time_in(zone: &str) -> Option<SYSTEMTIME> {
    time_in_at(zone, &unsafe { GetSystemTime() })
}
fn time_in_at(zone: &str, utc: &SYSTEMTIME) -> Option<SYSTEMTIME> {
    let d = tz_info(zone)?;
    unsafe {
        let mut out = SYSTEMTIME::default();
        SystemTimeToTzSpecificLocalTimeEx(Some(&d), utc, &mut out).ok()?;
        Some(out)
    }
}
fn set_view(view: i32) {
    if view == WIDGET_WORLD && a().widget_cities.is_none() {
        let value = ajustes::setting(widget_clock::KEY, widget_clock::DEFAULT);
        a().widget_cities = Some(widget_clock::parse(&value));
    }
    a().tab = view;
}

fn save_widget_cities() {
    let value = widget_clock::serialize(a().widget_cities.as_deref().unwrap_or_default());
    set_app_setting(widget_clock::KEY, &value);
    unsafe { let _ = comum::windows::Win32::Graphics::Gdi::InvalidateRect(wnd(), None, false); }
}
fn ft(st: &SYSTEMTIME) -> i64 {
    let mut f = FILETIME::default();
    unsafe {
        let _ = SystemTimeToFileTime(st, &mut f);
    }
    ((f.dwHighDateTime as i64) << 32) | f.dwLowDateTime as i64
}

fn save() {
    let a = a();
    let mut out = vec!["# Relógio do WacOS: W = cidade do Relógio Mundial, C = cidade própria (nome, fuso do Windows), A = alarme (id, hora, minuto, ligado, nome, dias)".to_string()];
    for c in &a.custom {
        out.push(format!("C\t{}\t{}", esc(&c.name), c.tz));
    }
    for i in &a.world {
        out.push(format!("W\t{i}"));
    }
    for x in &a.alarms {
        out.push(format!("A\t{}\t{}\t{}\t{}\t{}\t{}", x.id, x.hh, x.mm, if x.on { 1 } else { 0 }, esc(&x.label), x.days));
    }
    write_lines(&a.file, &out);
}
fn load() {
    let a = a();
    a.world.clear();
    a.alarms.clear();
    a.custom.clear();
    let mut any = false;
    let lines = read_lines(&a.file);
    for l in &lines {
        let f = split(l);
        if f.len() >= 3 && f[0] == "C" {
            a.custom.push(Custom { name: unesc(&f[1]), tz: f[2].clone() });
        }
    }
    for l in &lines {
        let f = split(l);
        let n = |i: usize| f[i].parse::<i32>().unwrap_or(0);
        if f.len() >= 2 && f[0] == "W" {
            let i = n(1);
            if (0..CITIES.len() as i32).contains(&i) || (i >= CUSTOM0 && ((i - CUSTOM0) as usize) < a.custom.len()) {
                a.world.push(i);
            }
            any = true;
        } else if f.len() >= 7 && f[0] == "A" {
            a.alarms.push(Alarm { id: n(1), hh: n(2), mm: n(3), on: f[4] == "1", label: unesc(&f[5]), days: n(6) });
        }
    }
    if !any && a.world.is_empty() {
        a.world = vec![0, 5, 25, 17];
    }
    for x in &a.alarms {
        a.next_id = a.next_id.max(x.id + 1);
    }
}

fn tick64() -> u64 {
    unsafe { GetTickCount64() }
}
fn sw_now() -> u64 {
    a().sw_acc + if a().sw_run { tick64() - a().sw_start } else { 0 }
}
fn fmt_time(ms: u64, cs: bool) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else if cs {
        format!("{:02}:{:02},{:02}", s / 60, s % 60, ms / 10 % 100)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}
fn tm_left() -> u64 {
    let a = a();
    if !a.tm_run {
        return a.tm_min as u64 * 60000;
    }
    if a.tm_paused {
        return a.tm_left;
    }
    a.tm_end.saturating_sub(tick64())
}

fn hit(kind: H, arg: i32, r: RectF) {
    a().hits.push(Hit { kind, arg, r });
}
fn button(r: RectF, t: &str, bg: Cor, fg: Cor, kind: H, arg: i32) {
    fill(r, bg, (r.bottom - r.top) / 2.0);
    text(t, tf(BTN), r, fg);
    hit(kind, arg, r);
}

fn dia_do_ano(u: &SYSTEMTIME) -> f64 {
    let j = SYSTEMTIME { wYear: u.wYear, wMonth: 1, wDay: 1, ..Default::default() };
    (ft(u) - ft(&j)) as f64 / 864e9
}

fn sun_position(day: f64) -> (f64, f64) {
    let decl = (23.44_f64).to_radians() * (2.0 * PI * (284.0 + day) / 365.0).sin();
    let b = 2.0 * PI * (day - 81.0) / 364.0;
    (decl, 9.87 * (2.0 * b).sin() - 7.53 * b.cos() - 1.5 * b.sin())
}

fn map_bitmap(dark: bool, utc: &SYSTEMTIME) -> Option<ID2D1Bitmap> {
    let rt_id = app2d::rt().as_raw() as usize;
    let minute = ft(utc) / 600_000_000;
    if let Some((id, theme, stamp, bitmap)) = &a().map {
        if (*id, *theme, *stamp) == (rt_id, dark, minute) {
            return Some(bitmap.clone());
        }
    }

    // Luz solar em cada ponto pela projeção do mapa, com uma transição curta no horizonte.
    let day = dia_do_ano(utc) + 1.0;
    let (decl, eot) = sun_position(day);
    let minutes = utc.wHour as f64 * 60.0 + utc.wMinute as f64;
    let sub_lon = ((720.0 - minutes - eot) / 4.0).to_radians();
    let sun_lon: Vec<_> = (0..MAPA_W).map(|x| {
        let lon = (360.0 * (x as f64 + 0.5) / MAPA_W as f64 - 180.0).to_radians();
        (lon - sub_lon).cos() * decl.cos()
    }).collect();
    let (sea_day, sea_night, land_day, land_night) = if dark {
        ([32, 34, 39], [21, 23, 28], [80, 83, 91], [43, 46, 54])
    } else {
        ([239, 234, 227], [191, 186, 183], [181, 174, 166], [143, 138, 139])
    };
    let mut px = vec![0u8; (MAPA_W * MAPA_H * 4) as usize];
    for y in 0..MAPA_H {
        let lat = (90.0 - (90.0 - MAPA_LAT_BAIXO) * (y as f64 + 0.5) / MAPA_H as f64).to_radians();
        let base = lat.sin() * decl.sin();
        let lat_cos = lat.cos();
        let row = (y * (MAPA_W / 8)) as usize;
        for (x, lon) in sun_lon.iter().enumerate() {
            let altitude = base + lat_cos * lon;
            let sun = ((altitude + 0.075) / 0.15).clamp(0.0, 1.0);
            let weight = sun * sun * (3.0 - 2.0 * sun);
            let land = MAPA[row + x / 8] & (0x80 >> (x % 8)) != 0;
            let (light, night) = if land { (land_day, land_night) } else { (sea_day, sea_night) };
            let mix = |c: usize| (night[c] as f64 + (light[c] - night[c]) as f64 * weight).round() as u8;
            let p = (y as usize * MAPA_W as usize + x) * 4;
            px[p..p + 4].copy_from_slice(&[mix(2), mix(1), mix(0), 255]);
        }
    }
    let bp = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 0.0, dpiY: 0.0 };
    let bitmap = unsafe { app2d::rt().CreateBitmap(D2D_SIZE_U { width: MAPA_W, height: MAPA_H }, Some(px.as_ptr() as *const _), MAPA_W * 4, &bp).ok()? };
    a().map = Some((rt_id, dark, minute, bitmap.clone()));
    Some(bitmap)
}

fn sun_times(lat: f64, lon: f64, off_h: f64, date: &SYSTEMTIME) -> Option<(f64, f64)> {
    let (decl, eot) = sun_position(dia_do_ano(date).floor() + 1.0);
    let lat = lat.to_radians();
    let c = ((-0.83_f64).to_radians().sin() - lat.sin() * decl.sin()) / (lat.cos() * decl.cos());
    if !(-1.0..=1.0).contains(&c) {
        return None;
    }
    let h0 = c.acos().to_degrees() / 15.0;
    let noon = 12.0 - lon / 15.0 - eot / 60.0 + off_h;
    Some(((noon - h0).rem_euclid(24.0), (noon + h0).rem_euclid(24.0)))
}

fn diff_texto(t: &SYSTEMTIME, here: &SYSTEMTIME) -> (String, String) {
    let diff = ((ft(t) - ft(here)) as f64 / 600_000_000.0).round() as i64;
    let day = if t.wDay == here.wDay {
        tr("Hoje")
    } else if diff > 0 {
        tr("Amanhã")
    } else {
        tr("Ontem")
    };
    let sign = if diff < 0 { "−" } else { "+" };
    let minutes = diff.abs();
    let off = match (minutes / 60, minutes % 60) {
        (0, 0) => String::new(),
        (0, m) => format!(", {sign}{m} min"),
        (h, 0) => format!(", {sign}{h} h"),
        (h, m) => format!(", {sign}{h} h {m:02}"),
    };
    (day, off)
}

fn world_viewport(r: RectF, rows_height: f32) -> f32 {
    let app = a();
    app.world_scroll_limit = (rows_height - (r.bottom - r.top)).max(0.0);
    app.scroll_world = app.scroll_world.min(app.world_scroll_limit);
    app.scroll_world
}

fn world_scroll_indicator(r: RectF, ink: Cor) {
    paint_scroll_track(rf(r.right - 13.0, r.top + 5.0, r.right, r.bottom - 5.0), ink);
}

fn paint_world_dial(center: Ponto, radius: f32, time: Option<&SYSTEMTIME>, dark: bool, ink: Cor, accent: Cor) {
    let face = if dark { rgb(41, 42, 44, 1.0) } else { rgb(245, 240, 233, 1.0) };
    let ring = if dark { rgb(130, 132, 135, 0.52) } else { rgb(118, 109, 101, 0.49) };
    let ticks = if dark { rgb(219, 218, 215, 0.33) } else { rgb(120, 110, 99, 0.33) };
    circle(center, radius, face, true, 0.0);
    circle(center, radius, ring, false, 1.0);
    let tip = |angle: f32, d: f32| pt(center.x + angle.sin() * d, center.y - angle.cos() * d);
    let unit = std::f32::consts::TAU / 60.0;
    for n in 0..60 {
        let angle = n as f32 * unit;
        let hour = n % 5 == 0;
        line(tip(angle, radius - 4.0), tip(angle, radius - if hour { 9.0 } else { 6.0 }), ticks, if hour { 1.1 } else { 0.65 });
        if hour {
            let p = tip(angle, radius * 0.79);
            text(&if n == 0 { 12 } else { n / 5 }.to_string(), tf(DIAL), rf(p.x - 12.0, p.y - 9.0, p.x + 12.0, p.y + 9.0), ink);
        }
    }
    if let Some(t) = time {
        let hour = (t.wHour as f32 + t.wMinute as f32 / 60.0) * 5.0 * unit;
        let minute = (t.wMinute as f32 + t.wSecond as f32 / 60.0) * unit;
        let second = t.wSecond as f32 * unit;
        line(center, tip(hour, radius * 0.55), ink, radius * 0.051);
        line(center, tip(minute, radius * 0.79), ink, radius * 0.029);
        line(tip(second, -radius * 0.12), tip(second, radius * 0.87), accent, 1.15);
        circle(center, 3.8, accent, true, 0.0);
    }
}

const WORLD_MIN_RADIUS: f32 = 30.0;
const WORLD_ROW_CHROME: f32 = 143.0;

fn world_row_metrics(column: f32, available: f32) -> (f32, f32) {
    let diameter = (column - 32.0).min(available - WORLD_ROW_CHROME).floor();
    let radius = (diameter / 2.0).clamp(WORLD_MIN_RADIUS, 96.0);
    (radius, radius * 2.0 + WORLD_ROW_CHROME)
}

fn paint_world_golden(sz: D2D_SIZE_F, dark: bool) {
    let tb = a().tb;
    let height = (sz.height - tb).max(0.0);
    let minimum_row = WORLD_MIN_RADIUS * 2.0 + WORLD_ROW_CHROME;
    let map_h = (sz.width * 0.435).min(height * 0.53).min((height - minimum_row).max(36.0));
    let map = rf(0.0, tb, sz.width, tb + map_h);
    let cards = rf(0.0, map.bottom, sz.width, sz.height);
    let ocean = if dark { rgb(32, 34, 39, 1.0) } else { rgb(239, 234, 227, 1.0) };
    let paper = if dark { rgb(34, 34, 35, 1.0) } else { rgb(242, 236, 228, 1.0) };
    let ink = if dark { rgb(243, 240, 235, 1.0) } else { rgb(42, 39, 36, 1.0) };
    let muted = if dark { rgb(172, 170, 167, 1.0) } else { rgb(102, 95, 88, 1.0) };
    let rule = if dark { rgb(221, 216, 207, 0.20) } else { rgb(110, 96, 83, 0.23) };
    let accent = rgb(245, 145, 34, 1.0);
    let utc = unsafe { GetSystemTime() };
    fill(map, ocean, 0.0);
    fill(cards, paper, 0.0);
    if let Some(bitmap) = map_bitmap(dark, &utc) {
        unsafe { app2d::rt().DrawBitmap(&bitmap, Some(&map), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) };
    }
    let world = a().world.clone();
    push_clip(map);
    for &(lat, lon) in world.iter().filter_map(|&id| COORDS.get(id as usize)) {
        let x = ((lon + 180.0) / 360.0) as f32 * sz.width;
        let y = tb + ((90.0 - lat) / (90.0 - MAPA_LAT_BAIXO)) as f32 * map_h;
        circle(pt(x, y), 4.1, accent, true, 0.0);
        circle(pt(x, y), 4.1, if dark { rgb(60, 42, 22, 0.82) } else { paper }, false, 0.9);
    }
    pop_clip();
    fill(rf(0.0, cards.top, cards.right, cards.top + 1.0), rule, 0.0);

    let cols = ((sz.width / 168.0).floor() as usize).max(1).min(world.len().max(1));
    let col_w = sz.width / cols as f32;
    let (radius, row_h) = world_row_metrics(col_w, cards.bottom - cards.top);
    let rows = world.len().div_ceil(cols);
    let scroll = world_viewport(cards, rows as f32 * row_h);
    let here = local_now();
    push_clip(cards);
    for (index, id) in world.into_iter().enumerate() {
        let (row, col) = (index / cols, index % cols);
        let top = cards.top + row as f32 * row_h - scroll;
        let bottom = top + row_h;
        if bottom <= cards.top || top >= cards.bottom {
            continue;
        }
        let left = col as f32 * col_w;
        let tile = rf(left, top, left + col_w, bottom);
        if col > 0 {
            fill(rf(left, top + 18.0, left + 1.0, bottom - 15.0), rule, 0.0);
        }
        if row > 0 && col == 0 {
            fill(rf(18.0, top, sz.width - 18.0, top + 1.0), rule, 0.0);
        }
        let center = pt(left + col_w / 2.0, top + 17.0 + radius);
        let time = time_in_at(&city_tz(id), &utc);
        paint_world_dial(center, radius, time.as_ref(), dark, ink, accent);
        let base = center.y + radius;
        let line = |y0: f32, y1: f32| rf(tile.left + 8.0, base + y0, tile.right - 8.0, base + y1);
        text(&city_name(id), tf(WORLD_CITY), line(8.0, 36.0), ink);
        if let Some(t) = time {
            text(&format!("{:02}:{:02}", t.wHour, t.wMinute), tf(WORLD_TIME), line(35.0, 81.0), ink);
            let (day, off) = diff_texto(&t, &here);
            text(&(day + &off), tf(CARDSUB), line(82.0, 100.0), muted);

            let offset = ((ft(&t) - ft(&utc)) as f64 / 600_000_000.0).round() / 60.0;
            if let Some((rise, set)) = COORDS.get(id as usize).and_then(|&(lat, lon)| sun_times(lat, lon, offset, &t)) {
                let hhmm = |h: f64| {
                    let mins = ((h * 60.0).round() as i64).rem_euclid(1440);
                    format!("{:02}:{:02}", mins / 60, mins % 60)
                };
                text(&format!("↑ {}    ↓ {}", hhmm(rise), hhmm(set)), tf(CARDSUB), line(99.0, 115.0), muted);
            }
        } else {
            text("—", tf(WORLD_TIME), line(35.0, 81.0), muted);
        }
        hit(H::World, index as i32, rf(tile.left, top.max(cards.top), tile.right, bottom.min(cards.bottom)));
    }
    pop_clip();
    world_scroll_indicator(cards, rule);
}

#[cfg(test)]
mod world_tests {
    use super::{diff_texto, sun_times, world_row_metrics, SYSTEMTIME, WORLD_ROW_CHROME};

    fn time(day: u16, hour: u16, minute: u16) -> SYSTEMTIME {
        SYSTEMTIME { wYear: 2026, wMonth: 3, wDay: day, wHour: hour, wMinute: minute, ..Default::default() }
    }

    #[test]
    fn timezone_offsets_keep_quarter_hours_and_negative_minutes() {
        let local = time(20, 23, 45);
        assert_eq!(diff_texto(&time(21, 5, 30), &local).1, ", +5 h 45");
        assert_eq!(diff_texto(&time(20, 23, 15), &local).1, ", −30 min");
        assert_eq!(diff_texto(&time(20, 22, 30), &local).1, ", −1 h 15");
    }

    #[test]
    fn solar_times_use_city_offset_and_wrap_around_midnight() {
        let date = time(20, 12, 0);
        let (rise, set) = sun_times(0.0, 0.0, 0.0, &date).unwrap();
        assert!((5.75..6.25).contains(&rise));
        assert!((17.75..18.25).contains(&set));
        let (shifted_rise, shifted_set) = sun_times(0.0, 0.0, 5.75, &date).unwrap();
        assert!((shifted_rise - (rise + 5.75).rem_euclid(24.0)).abs() < 0.0001);
        assert!((shifted_set - (set + 5.75).rem_euclid(24.0)).abs() < 0.0001);
        let (_, wrapped_set) = sun_times(0.0, 0.0, 7.0, &date).unwrap();
        assert!((0.75..1.25).contains(&wrapped_set));
    }

    #[test]
    fn a_world_row_fits_its_viewport_when_the_dial_can_shrink() {
        let viewport = 276.4;
        let (radius, row) = world_row_metrics(240.0, viewport);
        assert!(radius < 96.0);
        assert!(row <= viewport);
        assert!(row - 2.0 * radius >= WORLD_ROW_CHROME);

        let (wide_radius, wide_row) = world_row_metrics(240.0, 360.0);
        assert_eq!(wide_radius, 96.0);
        assert!(wide_row <= 360.0);
    }
}

const TABS: [&str; 4] = ["Relógio Mundial", "Alarmes", "Cronômetro", "Timer"];

fn paint_tabs_golden(sz: D2D_SIZE_F, dark: bool) {
    let (toolbar, track, border, selected, ink) = if dark {
        (
            rgb(42, 42, 44, 1.0), rgb(38, 38, 40, 1.0), rgb(255, 255, 255, 0.12),
            rgb(71, 71, 74, 1.0), rgb(245, 244, 245, 1.0),
        )
    } else {
        (
            rgb(244, 237, 230, 1.0), rgb(233, 226, 218, 1.0), rgb(56, 48, 41, 0.14),
            rgb(248, 242, 235, 1.0), rgb(36, 34, 33, 1.0),
        )
    };
    let mid_y = bar() / 2.0;
    fill(rf(0.0, 0.0, sz.width, bar()), toolbar, 0.0);

    let language = idioma::current();
    let mut labels = if language == idioma::FR {
        ["Monde", "Alarmes", "Chronomètre", "Minuteurs"].map(str::to_owned)
    } else {
        TABS.map(tr)
    };
    // Reserve identical margins on both sides so the track stays centered across all four views.
    let available = (sz.width - 180.0 - 4.0).max(0.0);
    let mut font = tf(GOLDEN_SEG);
    let mut measured = labels.each_ref().map(|name| text_w(font, name).ceil());
    if measured.iter().sum::<f32>() + 16.0 > available {
        labels[0] = match language {
            idioma::PT | idioma::ES => "Mundo",
            idioma::EN => "World",
            idioma::IT => "Mondo",
            idioma::RU => "Мир",
            idioma::PL => "Świat",
            idioma::TR => "Dünya",
            idioma::VI => "Thế giới",
            _ => &labels[0],
        }.to_owned();
        font = tf(GOLDEN_SEG_COMPACT);
        measured = labels.each_ref().map(|name| text_w(font, name).ceil());
    }
    let text_total: f32 = measured.iter().sum();
    let padding = ((available - text_total) / labels.len() as f32).clamp(0.0, 34.0);
    let scale = (available / text_total.max(1.0)).min(1.0);
    let widths = measured.map(|width| width * scale + padding);
    let total = widths.iter().sum::<f32>() + 4.0;
    let active = a().tab;
    let seg = rf((sz.width - total) / 2.0, mid_y - 17.0, (sz.width + total) / 2.0, mid_y + 17.0);
    if available > 0.0 {
        fill(seg, track, 10.0);
        stroke_rect(seg, border, 10.0, 1.0);
        bar_button(seg);
        let mut x = seg.left + 2.0;
        for (i, label) in labels.iter().enumerate() {
            let r = rf(x, seg.top + 2.0, x + widths[i], seg.bottom - 2.0);
            let i = i as i32;
            if active == i {
                let shadow = rf(r.left, r.top + 1.0, r.right, r.bottom + 1.0);
                fill(shadow, rgb(0, 0, 0, if dark { 0.40 } else { 0.14 }), 7.0);
                fill(r, selected, 7.0);
                stroke_rect(r, border, 7.0, 1.0);
            } else if i > 0 && active != i - 1 {
                line(pt(x, mid_y - 8.0), pt(x, mid_y + 8.0), border, 1.0);
            }
            text(label, font, r, ink);
            hit(H::Tab, i, r);
            x = r.right;
        }
    }

    if matches!(active, 0 | 1) {
        let c = pt(sz.width - 29.0, mid_y);
        let add = rf(c.x - 15.0, c.y - 15.0, c.x + 15.0, c.y + 15.0);
        circle(c, 15.0, if dark { rgb(49, 49, 51, 1.0) } else { toolbar }, true, 0.0);
        circle(c, 15.0, border, false, 1.0);
        icon_plus(c, ink, 6.0);
        hit(H::Add, 0, add);
        bar_button(add);
    }
}

fn widget_choice(r: RectF, label: &str, kind: H, index: i32, foreground: Cor, border: Cor) {
    stroke_rect(r, border, 7.0, 1.0);
    text(label, tf(ROW), rf(r.left + 10.0, r.top, r.right - 23.0, r.bottom), foreground);
    let mid = (r.top + r.bottom) / 2.0;
    let x = r.right - 13.0;
    line(pt(x - 3.0, mid - 1.0), pt(x, mid + 2.0), foreground, 1.0);
    line(pt(x, mid + 2.0), pt(x + 3.0, mid - 1.0), foreground, 1.0);
    hit(kind, index, r);
}

struct ClockInk {
    text: Cor,
    quiet: Cor,
    rule: Cor,
    panel: Cor,
    control: Cor,
    accent: Cor,
    accent_text: Cor,
    accent_fill: Cor,
}

fn clock_ink(dark: bool) -> ClockInk {
    if dark {
        ClockInk {
            text: rgb(246, 244, 241, 1.0), quiet: rgb(169, 169, 174, 1.0),
            rule: rgb(255, 255, 255, 0.13), panel: rgb(255, 255, 255, 0.05), control: rgb(255, 255, 255, 0.09),
            accent: rgb(255, 158, 53, 1.0), accent_text: rgb(255, 178, 90, 1.0), accent_fill: rgb(255, 149, 38, 0.16),
        }
    } else {
        ClockInk {
            text: rgb(37, 34, 32, 1.0), quiet: rgb(104, 100, 96, 1.0),
            rule: rgb(50, 41, 34, 0.17), panel: rgb(255, 255, 255, 0.58), control: rgb(53, 40, 30, 0.08),
            accent: rgb(218, 112, 23, 1.0), accent_text: rgb(153, 71, 5, 1.0), accent_fill: rgb(221, 110, 17, 0.13),
        }
    }
}

fn clock_viewport(sz: D2D_SIZE_F) -> RectF {
    let margin = (sz.width * 0.036).clamp(10.0, 28.0);
    let width = (sz.width - margin * 2.0).clamp(1.0, 640.0);
    rf((sz.width - width) / 2.0, a().tb, (sz.width + width) / 2.0, sz.height.max(a().tb))
}

fn clock_scroll_start(tab: usize, viewport: RectF, content_height: f32) -> (f32, usize) {
    let max = (content_height - (viewport.bottom - viewport.top)).max(0.0);
    a().clock_scroll_max[tab] = max;
    a().clock_scroll[tab] = a().clock_scroll[tab].clamp(0.0, max);
    push_clip(viewport);
    (viewport.top - a().clock_scroll[tab], a().hits.len())
}

fn clock_scroll_end(viewport: RectF, first_hit: usize, colors: &ClockInk) {
    pop_clip();
    let hits = &mut a().hits;
    for hit in &mut hits[first_hit..] {
        hit.r.top = hit.r.top.max(viewport.top);
        hit.r.bottom = hit.r.bottom.min(viewport.bottom);
    }
    let mut index = 0;
    hits.retain(|hit| {
        let keep = index < first_hit || hit.r.bottom > hit.r.top;
        index += 1;
        keep
    });
    paint_scroll_track(rf(viewport.right, viewport.top + 10.0, viewport.right + 10.0, viewport.bottom - 10.0), colors.quiet);
}

fn scroll_position(app: &mut App) -> Option<(&mut f32, f32)> {
    match app.tab {
        0 => Some((&mut app.scroll_world, app.world_scroll_limit)),
        tab @ 1..=3 => {
            let i = (tab - 1) as usize;
            Some((&mut app.clock_scroll[i], app.clock_scroll_max[i]))
        }
        _ => None,
    }
}

fn paint_scroll_track(frame: RectF, ink: Cor) {
    let Some((current, limit)) = scroll_position(a()) else { return };
    let height = frame.bottom - frame.top;
    if limit <= 0.0 || height <= 24.0 { return; }
    let thumb_height = (height * height / (height + limit)).max(22.0);
    let y = frame.top + (height - thumb_height) * *current / limit;
    let x = (frame.left + frame.right) / 2.0;
    let thumb = rf(frame.left, y, frame.right, y + thumb_height);
    let track_ink = D2D1_COLOR_F { a: ink.a * 0.35, ..ink };
    fill(rf(x - 1.5, frame.top, x + 1.5, frame.bottom), track_ink, 1.5);
    fill(rf(x - 2.0, thumb.top, x + 2.0, thumb.bottom), ink, 2.0);
    a().scroll_track = Some(ScrollTrack { frame, thumb });
}

fn drag_scroll_thumb(y: f32) {
    let app = a();
    let (Some(grab), Some(track)) = (app.scroll_grab, app.scroll_track) else { return };
    let travel = (track.frame.bottom - track.frame.top) - (track.thumb.bottom - track.thumb.top);
    let Some((current, limit)) = scroll_position(app) else { return };
    if travel > 0.0 {
        *current = ((y - grab - track.frame.top) / travel).clamp(0.0, 1.0) * limit;
        invalidate();
    }
}

fn alarm_height(viewport: RectF) -> f32 {
    if viewport.right - viewport.left < 390.0 { 98.0 } else { 77.0 }
}

fn alarm_label_rect(row: RectF) -> RectF {
    let compact = row.bottom - row.top > 88.0;
    let (left, top, right) = if compact {
        (row.left + 20.0, row.top + 59.0, row.right - 20.0)
    } else {
        (row.left + 158.0, row.top + 14.0, row.right - 112.0)
    };
    rf(left, top, right, top + 23.0)
}

fn paint_alarms(sz: D2D_SIZE_F, dark: bool) {
    let colors = clock_ink(dark);
    let v = clock_viewport(sz);
    let alarms = a().alarms.clone();
    let height = alarm_height(v);
    let (start, first) = clock_scroll_start(0, v, 40.0 + height * alarms.len() as f32);
    if alarms.is_empty() {
        let cy = v.top + (v.bottom - v.top) * 0.42;
        let center = pt(sz.width / 2.0, cy - 25.0);
        circle(center, 27.0, colors.accent_fill, true, 1.0);
        text("\u{E7ED}", tf(ICON), rf(center.x - 26.0, center.y - 26.0, center.x + 26.0, center.y + 26.0), colors.accent_text);
        text(&tr("Nenhum Alarme"), tf(BTN), rf(v.left, cy + 14.0, v.right, cy + 42.0), colors.text);
        button(rf(center.x - 24.0, cy + 58.0, center.x + 24.0, cy + 98.0), "+", colors.accent_fill, colors.accent_text, H::Add, 0);
    } else {
        let list = rf(v.left, start + 20.0, v.right, start + 20.0 + height * alarms.len() as f32);
        fill(list, colors.panel, 14.0);
        stroke_rect(list, colors.rule, 14.0, 1.0);
        for (index, alarm) in alarms.iter().enumerate() {
            let y = list.top + index as f32 * height;
            if y + height <= v.top || y >= v.bottom { continue; }
            let key = index as i32;
            let row = rf(list.left, y, list.right, y + height);
            let compact = height > 88.0;
            let cy = y + if compact { 32.0 } else { height / 2.0 };
            let time = rf(row.left + 20.0, cy - 27.0, (row.left + 147.0).min(row.right - 100.0), cy + 27.0);
            text(&format!("{:02}:{:02}", alarm.hh, alarm.mm), clock_tf(ALARM_TIME), time, if alarm.on { colors.text } else { colors.quiet });
            let label = if alarm.label.is_empty() { tr("Alarme") } else { alarm.label.clone() };
            let repeat = tr(match alarm.days {
                0x7F => "Todos os Dias",
                0x3E => "Dias de Semana",
                0x41 => "Fins de Semana",
                _ => "Nunca",
            });
            let label_box = alarm_label_rect(row);
            if compact {
                text(&format!("{label} · {repeat}"), tf(SUB), label_box, colors.quiet);
            } else {
                text(&label, tf(ROW), label_box, colors.text);
                text(&repeat, tf(SUB), rf(label_box.left, label_box.bottom, label_box.right, label_box.bottom + 22.0), colors.quiet);
            }
            let sw = rf(row.right - 88.0, cy - 12.0, row.right - 46.0, cy + 12.0);
            let green = if dark { rgb(51, 185, 87, 1.0) } else { rgb(40, 141, 68, 1.0) };
            fill(sw, if alarm.on { green } else { colors.control }, 12.0);
            stroke_rect(sw, colors.rule, 12.0, 1.0);
            circle(pt(if alarm.on { sw.right - 12.0 } else { sw.left + 12.0 }, cy), 9.0, rgb(255, 255, 255, 1.0), true, 1.0);
            let opt = rf(row.right - 42.0, cy - 16.0, row.right - 10.0, cy + 16.0);
            text("···", tf(BTN), opt, colors.quiet);
            hit(H::AlarmTime, key, time);
            hit(H::Switch, key, rf(sw.left - 4.0, cy - 18.0, sw.right + 2.0, cy + 18.0));
            hit(H::AlarmOptions, key, opt);
            hit(H::AlarmLabel, key, label_box);
            hit(H::Alarm, key, row);
            if index + 1 < alarms.len() {
                line(pt(row.left + 20.0, row.bottom), pt(row.right - 20.0, row.bottom), colors.rule, 1.0);
            }
        }
    }
    clock_scroll_end(v, first, &colors);
}

fn clock_readout(v: RectF, y: f32, radius: f32, time: &str, status: &str, fraction: f32, active: bool, colors: &ClockInk) {
    let cx = (v.left + v.right) / 2.0;
    let c = pt(cx, y + radius);
    circle(c, radius, colors.panel, true, 1.0);
    circle(c, radius, colors.rule, false, 1.0);
    let pole = |turn: f32, r: f32| {
        let angle = turn * std::f32::consts::TAU;
        pt(cx + angle.sin() * r, c.y - angle.cos() * r)
    };
    for tick in 0..60 {
        let turn = tick as f32 / 60.0;
        let major = tick % 5 == 0;
        let lit = active && turn <= fraction;
        line(pole(turn, radius - if major { 15.0 } else { 10.0 }), pole(turn, radius - 5.0),
             if lit { colors.accent } else if major { colors.quiet } else { colors.rule }, if major { 1.35 } else { 0.8 });
    }
    if active {
        circle(pole(fraction, radius - 5.0), 3.2, colors.accent, true, 1.0);
    }
    let has_status = !status.is_empty();
    let ty = c.y - if has_status { 8.0 } else { 0.0 };
    let font = if radius >= 107.0 { CLOCK_NUM } else if radius >= 83.0 { CLOCK_NUM_MED } else { CLOCK_NUM_SMALL };
    let inset = if radius < 75.0 { 4.0 } else { 12.0 };
    text(time, clock_tf(font), rf(cx - radius + inset, ty - 37.0, cx + radius - inset, ty + 37.0), colors.text);
    if has_status {
        text(status, tf(CARDSUB), rf(cx - radius + 10.0, ty + 24.0, cx + radius - 10.0, ty + 47.0), colors.quiet);
    }
}

fn clock_actions(v: RectF, y: f32, left: (&str, H, bool), right: (&str, H, bool), colors: &ClockInk) {
    let center = (v.left + v.right) / 2.0;
    let half = ((v.right - v.left) / 2.0).min(178.0);
    let secondary = rf(center - half, y, center - 5.0, y + 40.0);
    let primary = rf(center + 5.0, y, center + half, y + 40.0);
    if left.2 {
        button(secondary, left.0, colors.control, colors.text, left.1, 0);
    } else {
        fill(secondary, colors.panel, 20.0);
        text(left.0, tf(BTN), secondary, colors.quiet);
    }
    button(primary, right.0, if right.2 { colors.accent_fill } else { colors.accent },
        if right.2 { colors.accent_text } else { rgb(36, 22, 10, 1.0) }, right.1, 0);
}

fn paint_stopwatch(sz: D2D_SIZE_F, dark: bool) {
    let colors = clock_ink(dark);
    let v = clock_viewport(sz);
    let radius = ((v.bottom - v.top) * 0.23).min((v.right - v.left) / 2.0 - 4.0).clamp(50.0, 124.0);
    let now = sw_now();
    let running = a().sw_run;
    let mut laps = a().laps.clone();
    let completed = laps.len();
    if now > 0 || running || completed > 0 {
        laps.push(now.saturating_sub(laps.iter().sum()));
    }
    let lap_height = 39.0;
    let list_y = 20.0 + radius * 2.0 + 74.0;
    let (y, first) = clock_scroll_start(1, v, list_y + laps.len() as f32 * lap_height + 18.0);
    let status = if !running && now > 0 { tr("Pausado") } else { String::new() };
    clock_readout(v, y + 20.0, radius, &fmt_time(now, true), &status, (now % 60_000) as f32 / 60_000.0, running || now > 0, &colors);
    clock_actions(v, y + 20.0 + radius * 2.0 + 13.0,
        (&tr(if running { "Volta" } else { "Zerar" }), H::SwA, running || now > 0 || completed > 0),
        (&tr(if running { "Parar" } else { "Iniciar" }), H::SwB, running), &colors);
    if !laps.is_empty() {
        let best = laps[..completed].iter().enumerate().min_by_key(|(_, duration)| *duration);
        let worst = laps[..completed].iter().enumerate().max_by_key(|(_, duration)| *duration);
        let extremes = best.zip(worst).filter(|((_, best), (_, worst))| best != worst);
        let (best, worst) = extremes.map_or((usize::MAX, usize::MAX), |((best, _), (worst, _))| (best, worst));
        let inner = rf(v.left, y + list_y, v.right, y + list_y + laps.len() as f32 * lap_height);
        fill(inner, colors.panel, 13.0);
        stroke_rect(inner, colors.rule, 13.0, 1.0);
        let green = if dark { rgb(110, 215, 136, 1.0) } else { rgb(26, 113, 48, 1.0) };
        let red = if dark { rgb(255, 135, 125, 1.0) } else { rgb(169, 47, 42, 1.0) };
        for (row, (i, &duration)) in laps.iter().enumerate().rev().enumerate() {
            let yy = inner.top + row as f32 * lap_height;
            if yy + lap_height <= v.top || yy >= v.bottom { continue; }
            let col = if i == best { green } else if i == worst { red } else { colors.text };
            text(&cf!(tr("Volta %d"), i as i32 + 1), tf(ROW), rf(inner.left + 18.0, yy, inner.right - 132.0, yy + lap_height), col);
            text(&fmt_time(duration, true), tf(MONO), rf(inner.right - 127.0, yy, inner.right - 18.0, yy + lap_height), col);
            if row + 1 < laps.len() {
                line(pt(inner.left + 18.0, yy + lap_height), pt(inner.right - 18.0, yy + lap_height), colors.rule, 1.0);
            }
        }
    }
    clock_scroll_end(v, first, &colors);
}

fn paint_timer(sz: D2D_SIZE_F, dark: bool) {
    let colors = clock_ink(dark);
    let v = clock_viewport(sz);
    let radius = ((v.bottom - v.top) * 0.23).min((v.right - v.left) / 2.0 - 4.0).clamp(50.0, 124.0);
    let (running, paused, minutes) = (a().tm_run, a().tm_paused, a().tm_min);
    let left = tm_left();
    let presets = [1, 3, 5, 10, 15, 30, 60];
    let columns = if v.right - v.left >= 462.0 { 7 } else { 4 };
    let grid_height = presets.len().div_ceil(columns) as f32 * 42.0;
    let action_top = 20.0 + radius * 2.0 + if running { 15.0 } else { 64.0 + grid_height };
    let content_height = action_top + 60.0;
    let (top, first) = clock_scroll_start(2, v, content_height);
    let y = top + (v.bottom - v.top - content_height).max(0.0) / 2.0;
    let status = tr(if paused { "Pausado" } else if running { "Timer" } else { "Duração" });
    let fraction = (left as f32 / (minutes as f32 * 60_000.0)).clamp(0.0, 1.0);
    clock_readout(v, y + 20.0, radius, &fmt_time(left + 999, false), &status, fraction, running, &colors);
    if !running {
        let cx = (v.left + v.right) / 2.0;
        let stepper_y = y + 20.0 + radius * 2.0 + 10.0;
        button(rf(cx - 82.0, stepper_y, cx - 46.0, stepper_y + 34.0), "−", colors.control, colors.text, H::TmMinus, 0);
        button(rf(cx + 46.0, stepper_y, cx + 82.0, stepper_y + 34.0), "+", colors.control, colors.text, H::TmPlus, 0);
        text(&format!("{minutes} min"), tf(BTN), rf(cx - 45.0, stepper_y, cx + 45.0, stepper_y + 34.0), colors.text);
        let center_width = (v.right - v.left).min(482.0);
        let start = cx - center_width / 2.0;
        let width = (center_width - (columns - 1) as f32 * 7.0) / columns as f32;
        for (i, &p) in presets.iter().enumerate() {
            let row = i / columns;
            let count = (presets.len() - row * columns).min(columns);
            let offset = (columns - count) as f32 * (width + 7.0) / 2.0;
            let x = start + offset + (i % columns) as f32 * (width + 7.0);
            let yy = stepper_y + 46.0 + row as f32 * 42.0;
            let r = rf(x, yy, x + width, yy + 34.0);
            let selected = minutes == p;
            fill(r, if selected { colors.accent_fill } else { colors.control }, 9.0);
            if selected { stroke_rect(r, colors.accent, 9.0, 1.0); }
            let label = if p == 60 { "1 h".to_string() } else { format!("{p} min") };
            text(&label, tf(CARD), r, if selected { colors.accent_text } else { colors.text });
            hit(H::TmPreset, p, r);
        }
    }
    clock_actions(v, y + action_top, (&tr("Cancelar"), H::TmA, running),
        (&tr(if !running { "Iniciar" } else if paused { "Retomar" } else { "Pausar" }), H::TmB, running && !paused), &colors);
    clock_scroll_end(v, first, &colors);
}

fn paint() {
    if !begin_paint() {
        return;
    }
    a().hits.clear();
    a().scroll_track = None;
    let dark = dark();
    let sz = size();
    let txt = if dark { rgb(245, 245, 247, 1.0) } else { rgb(29, 29, 31, 1.0) };
    let gray = if dark { rgb(152, 152, 157, 1.0) } else { rgb(134, 134, 139, 1.0) };
    let linha = if dark { rgb(255, 255, 255, 0.10) } else { rgb(0, 0, 0, 0.10) };
    let neutro = if dark { rgb(58, 58, 60, 1.0) } else { rgb(229, 229, 234, 1.0) };
    clear(if dark { rgb(30, 30, 30, 1.0) } else { rgb(255, 255, 255, 1.0) });
    let gg = bar() > 0.0;
    let tb = a().tb;
    if gg {
        paint_tabs_golden(sz, dark);
    } else {
        let labels = TABS.map(tr);
        let widths = labels.each_ref().map(|name| (text_w(tf(SEG), name) + 32.0).max(89.0));
        let total: f32 = widths.iter().sum();
        let scale = ((sz.width - 100.0) / total).clamp(0.35, 1.0);
        let mut x = (sz.width - total * scale) / 2.0;
        fill(rf(x, 14.0, x + total * scale, 40.0), if dark { rgb(58, 58, 60, 1.0) } else { rgb(232, 232, 237, 1.0) }, 7.0);
        for (i, label) in labels.iter().enumerate() {
            let right = x + widths[i] * scale;
            let r = rf(x + 2.0, 16.0, right - 2.0, 38.0);
            if a().tab == i as i32 {
                fill(r, if dark { rgb(99, 99, 102, 1.0) } else { rgb(255, 255, 255, 1.0) }, 6.0);
            }
            text(label, tf(SEG), r, txt);
            hit(H::Tab, i as i32, r);
            x = right;
        }
        if a().tab <= 1 {
            let add = rf(sz.width - 46.0, 12.0, sz.width - 14.0, 42.0);
            text("\u{E710}", tf(ICON), add, txt);
            hit(H::Add, 0, add);
        }
    }
    if matches!(a().tab, 1..=3) && tb < sz.height {
        let surface = if dark { rgb(36, 36, 38, 1.0) } else { rgb(244, 238, 231, 1.0) };
        fill(rf(0.0, tb, sz.width, sz.height), surface, 0.0);
    }
    fill(rf(0.0, tb - 1.0, sz.width, tb), linha, 0.0);
    let (x, w_) = (28.0, sz.width - 28.0);
    match a().tab {
        WIDGET_WORLD => {
            text(&tr("Cidades do Widget"), tf(ROW), rf(x, tb + 14.0, w_, tb + 44.0), txt);
            let cities = a().widget_cities.clone().unwrap_or_default();
            let cities_right = x + ((w_ - x) * 0.30).clamp(95.0, 170.0);
            let zones_left = cities_right + 10.0;
            let zones_right = w_ - 153.0;
            text(&tr("Cidade do Widget"), tf(SUB), rf(x + 10.0, tb + 52.0, cities_right, tb + 78.0), gray);
            text(&tr("Fuso horário"), tf(SUB), rf(zones_left + 10.0, tb + 52.0, zones_right, tb + 78.0), gray);
            let mut y = tb + 82.0;
            for (i, city) in cities.iter().enumerate() {
                let i = i as i32;
                let display_name = tr(&city.name);
                widget_choice(rf(x, y, cities_right, y + 32.0), &display_name, H::WidgetCity, i, txt, neutro);
                let zone_name = tz_info(&city.tz).map(|d| from_w(&d.StandardName)).filter(|n| !n.is_empty()).unwrap_or_else(|| city.tz.clone());
                widget_choice(rf(zones_left, y, zones_right, y + 32.0), &zone_name, H::WidgetZone, i, txt, neutro);
                let time = time_in(&city.tz).map(|t| format!("{:02}:{:02}", t.wHour, t.wMinute)).unwrap_or_else(|| "—".into());
                text(&time, tf(CARD), rf(zones_right + 4.0, y, w_ - 86.0, y + 32.0), gray);
                let remove = rf(w_ - 84.0, y, w_, y + 32.0);
                text(&tr("Apagar"), tf(CARD), remove, txt);
                hit(H::WidgetRemove, i, remove);
                y += 46.0;
            }
            if cities.len() < widget_clock::MAX_CITIES {
                button(rf(x, y + 4.0, x + 150.0, y + 36.0), &tr("Adicionar Cidade"), neutro, txt, H::WidgetCity, cities.len() as i32);
            }
        }
        LOCAL_CLOCK => {
            let t = local_now();
            let mut date = [0u16; 128];
            unsafe {
                use comum::windows::Win32::Globalization::{GetDateFormatEx, DATE_LONGDATE};
                let locale = wz(idioma::locale());
                GetDateFormatEx(pc(&locale), DATE_LONGDATE, Some(&t), PCWSTR::null(), Some(&mut date), None);
            }
            let y = tb + (sz.height - tb - 185.0).max(0.0) / 2.0;
            text(&tr("Hora Local"), tf(CARD), rf(x, y, w_, y + 30.0), gray);
            text(&format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond), tf(HUGE), rf(x, y + 30.0, w_, y + 140.0), txt);
            text(&from_w(&date), tf(CARD), rf(x, y + 140.0, w_, y + 170.0), gray);
        }
        0 if gg => paint_world_golden(sz, dark),
        0 => {
            let here = local_now();
            let view = rf(0.0, tb, sz.width, sz.height);
            let world = a().world.clone();
            let scroll = world_viewport(view, 8.0 + world.len() as f32 * 75.0);
            push_clip(view);
            for (k, i) in world.into_iter().enumerate() {
                let y = tb + 8.0 + k as f32 * 75.0 - scroll;
                if y + 75.0 <= view.top || y >= view.bottom {
                    continue;
                }
                let time = city_time(i);
                if let Some(t) = time {
                    let (day, off) = diff_texto(&t, &here);
                    text(&(day + &off), tf(SUB), rf(x, y + 10.0, w_ - 200.0, y + 30.0), gray);
                }
                text(&city_name(i), tf(ROW), rf(x, y + 30.0, w_ - 200.0, y + 60.0), txt);
                let display = time.map_or_else(|| "—".into(), |t| format!("{}:{:02}", t.wHour, t.wMinute));
                text(&display, tf(BIGR), rf(w_ - 220.0, y, w_, y + 74.0), txt);
                fill(rf(x, y + 74.0, w_, y + 75.0), linha, 0.0);
                hit(H::World, k as i32, rf(x, y.max(view.top), w_, (y + 74.0).min(view.bottom)));
            }
            pop_clip();
            world_scroll_indicator(view, linha);
        }
        1 => paint_alarms(sz, dark),
        2 => paint_stopwatch(sz, dark),
        _ => paint_timer(sz, dark),
    }
    end_paint();
}

fn flash() {
    unsafe {
        let fw = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32, hwnd: wnd(), dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG, uCount: 6, dwTimeout: 0 };
        let _ = FlashWindowEx(&fw);
        let _ = PlaySoundW(w!("SystemExclamation"), None, SND_ALIAS | SND_ASYNC);
    }
}

fn check_alarms() {
    let t = local_now();
    let now = t.wHour as i32 * 60 + t.wMinute as i32;
    if now == a().last_alarm_min {
        return;
    }
    let first = a().last_alarm_min < 0;
    a().last_alarm_min = now;
    if first {
        return;
    }
    if find_window("ShellMensagens").is_some() {
        return; // o Shell toca
    }
    let mut changed = false;
    for k in 0..a().alarms.len() {
        let al = a().alarms[k].clone();
        if !al.on || al.hh != t.wHour as i32 || al.mm != t.wMinute as i32 {
            continue;
        }
        if al.days != 0 && al.days & (1 << t.wDayOfWeek) == 0 {
            continue;
        }
        if al.days == 0 {
            a().alarms[k].on = false;
            changed = true;
        }
        flash();
        if changed {
            save();
        }
        let msg = format!("{}\n{}:{:02}", if al.label.is_empty() { tr("Alarme") } else { al.label.clone() }, al.hh, al.mm);
        message_box(&msg, &tr("Relógio"), MB_OK | MB_ICONINFORMATION | MB_TOPMOST);
    }
    if changed {
        save();
        invalidate();
    }
}

fn tick() {
    check_alarms();
    if a().tm_run && !a().tm_paused && tm_left() == 0 {
        a().tm_run = false;
        flash();
        unsafe {
            let _ = ShowWindow(wnd(), SW_RESTORE);
            let _ = SetForegroundWindow(wnd());
        }
        message_box(&tr("O timer terminou."), &tr("Relógio"), MB_OK | MB_ICONINFORMATION | MB_TOPMOST);
    }
    a().tick_n += 1;
    if a().sw_run || (a().tm_run && !a().tm_paused) || a().tick_n % 20 == 0 {
        invalidate();
    }
}

/// Fuso IANA -> nome do fuso do Windows, pelo ICU do Windows (icu.dll)
fn windows_tz(iana: &str) -> String {
    unsafe {
        let Ok(icu) = LoadLibraryExW(w!("icu.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return String::new() };
        let Some(f) = GetProcAddress(icu, s!("ucal_getWindowsTimeZoneID")) else { return String::new() };
        let f: unsafe extern "C" fn(*const u16, i32, *mut u16, i32, *mut i32) -> i32 = std::mem::transmute(f);
        let w_ = w(iana);
        let mut out = [0u16; 128];
        let mut st = 0i32;
        let n = f(w_.as_ptr(), w_.len() as i32, out.as_mut_ptr(), 127, &mut st);
        if st > 0 || n <= 0 {
            String::new()
        } else {
            String::from_utf16_lossy(&out[..n as usize])
        }
    }
}

fn find_city(q: String) {
    if q.is_empty() {
        return;
    }
    let h = wnd().0 as usize;
    std::thread::spawn(move || {
        let path = format!("/v1/search?count=1&language={}&name={}", idioma::code(), rede::url_encode(&q));
        let body = rede::get("geocoding-api.open-meteo.com", &path, "WacOS-Clock/1.0", 64 * 1024).unwrap_or_default();
        let body = String::from_utf8_lossy(&body).into_owned();
        let c = if body.contains("\"results\"") {
            Custom { name: rede::json_field(&body, "name"), tz: rede::json_field(&body, "timezone") }
        } else {
            Custom { name: String::new(), tz: String::new() }
        };
        let p = Box::into_raw(Box::new(c));
        unsafe {
            if PostMessageW(HWND(h as *mut _), WM_CITYFOUND, WPARAM(0), LPARAM(p as isize)).is_err() {
                drop(Box::from_raw(p));
            }
        }
    });
}
fn city_found(c: Box<Custom>) {
    let tz = if c.tz.is_empty() { String::new() } else { windows_tz(&c.tz) };
    if c.name.is_empty() || tz.is_empty() {
        message_box(&tr("Cidade não encontrada."), &tr("Relógio"), MB_OK | MB_ICONINFORMATION);
    } else {
        let a = a();
        let idx = match a.custom.iter().position(|x| x.name == c.name && x.tz == tz) {
            Some(i) => i,
            None => {
                a.custom.push(Custom { name: c.name.clone(), tz });
                a.custom.len() - 1
            }
        };
        let id = CUSTOM0 + idx as i32;
        if !a.world.contains(&id) {
            a.world.push(id);
        }
        save();
    }
    invalidate();
}
fn add_city(scr: POINT) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        append_menu(m, MF_STRING, 9999, &tr("Outra Cidade…"));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        for (i, c) in CITIES.iter().enumerate() {
            append_menu(m, MF_STRING | if a().world.contains(&(i as i32)) { MF_CHECKED } else { MF_UNCHECKED }, i + 1, &tr(c.0));
        }
        let c = TrackPopupMenu(m, TPM_RETURNCMD, scr.x, scr.y, 0, wnd(), None).0;
        let _ = DestroyMenu(m);
        if c == 9999 {
            let sz = size();
            let tb = a().tb;
            field_open(rf(sz.width - 300.0, tb + 12.0, sz.width - 24.0, tb + 36.0), "", 14.0, false, |t, key| {
                if key == VK_RETURN.0 as i32 {
                    find_city(t);
                }
            });
            return;
        }
        if c > 0 && (c as usize) <= CITIES.len() && !a().world.contains(&(c - 1)) {
            a().world.push(c - 1);
            save();
        }
    }
}

fn set_widget_city(index: usize, city: widget_clock::City) {
    let cities = a().widget_cities.as_mut().unwrap();
    if let Some(slot) = cities.get_mut(index) {
        *slot = city;
    } else if index == cities.len() && index < widget_clock::MAX_CITIES {
        cities.push(city);
    }
    save_widget_cities();
}

fn choose_widget_city(index: usize, r: RectF, scr: POINT) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let current = a().widget_cities.as_ref().and_then(|cities| cities.get(index)).cloned();
        let custom = CITIES.len() + 1;
        append_menu(menu, MF_STRING, custom, &tr("Nome Personalizado…"));
        append_menu(menu, MF_SEPARATOR, 0, "");
        for (i, (name, tz)) in CITIES.iter().enumerate() {
            let selected = current.as_ref().is_some_and(|c| c.name == *name && c.tz == *tz);
            append_menu(menu, MF_STRING | if selected { MF_CHECKED } else { MF_UNCHECKED }, i + 1, &tr(name));
        }
        let choice = TrackPopupMenu(menu, TPM_RETURNCMD, scr.x, scr.y, 0, wnd(), None).0 as usize;
        let _ = DestroyMenu(menu);
        if choice == custom {
            let name = current.as_ref().map(|c| tr(&c.name)).unwrap_or_default();
            let tz = current.map(|c| c.tz).unwrap_or_else(|| "UTC".into());
            field_open(r, &name, 14.0, false, move |name, key| {
                if key != VK_RETURN.0 as i32 { return }
                let name = name.trim();
                if widget_clock::valid_name(name) {
                    set_widget_city(index, widget_clock::City { name: name.into(), tz: tz.clone() });
                } else {
                    MessageBoxW(wnd(), pc(&wz(&tr("Nome de Cidade Inválido."))), pc(&wz(&tr("Relógio"))), MB_OK | MB_ICONINFORMATION);
                }
            });
        } else if let Some(&(name, tz)) = choice.checked_sub(1).and_then(|i| CITIES.get(i)) {
            set_widget_city(index, widget_clock::City { name: name.into(), tz: tz.into() });
        }
    }
}

fn choose_widget_zone(index: usize, scr: POINT) {
    unsafe {
        let mut zones = Vec::new();
        for i in 0.. {
            let mut zone = DYNAMIC_TIME_ZONE_INFORMATION::default();
            if EnumDynamicTimeZoneInformation(i, &mut zone) != 0 { break }
            zones.push((-zone.Bias, from_w(&zone.StandardName), from_w(&zone.TimeZoneKeyName)));
        }
        zones.sort();
        let Ok(menu) = CreatePopupMenu() else { return };
        let city = &a().widget_cities.as_ref().unwrap()[index];
        for (start, end, label) in [
            (-24 * 60, -8 * 60, "UTC−12 … UTC−09"),
            (-8 * 60, 0, "UTC−08 … UTC−01"),
            (0, 4 * 60, "UTC±00 … UTC+03"),
            (4 * 60, 9 * 60, "UTC+04 … UTC+08"),
            (9 * 60, 24 * 60, "UTC+09 … UTC+14"),
        ] {
            let Ok(group) = CreatePopupMenu() else { continue };
            for (i, (offset, name, key)) in zones.iter().enumerate().filter(|(_, zone)| (start..end).contains(&zone.0)) {
                let sign = if *offset < 0 { '−' } else { '+' };
                let abs = offset.abs();
                let label = format!("(UTC{sign}{:02}:{:02}) {}", abs / 60, abs % 60, if name.is_empty() { key } else { name });
                let flag = if city.tz.eq_ignore_ascii_case(key) { MF_CHECKED } else { MF_UNCHECKED };
                append_menu(group, MF_STRING | flag, i + 1, &label);
            }
            append_menu(menu, MF_POPUP, group.0 as usize, label);
        }
        let choice = TrackPopupMenu(menu, TPM_RETURNCMD, scr.x, scr.y, 0, wnd(), None).0 as usize;
        let _ = DestroyMenu(menu);
        if let Some((_, _, key)) = choice.checked_sub(1).and_then(|i| zones.get(i)) {
            a().widget_cities.as_mut().unwrap()[index].tz = key.clone();
            save_widget_cities();
        }
    }
}
fn parse_time(s: &str) -> Option<(i32, i32)> {
    let d: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    if d.is_empty() {
        return None;
    }
    let (hh, mm) = if d.len() <= 2 { (d.parse().ok()?, 0) } else { (d[..d.len() - 2].parse().ok()?, d[d.len() - 2..].parse().ok()?) };
    ((0..24).contains(&hh) && (0..60).contains(&mm)).then_some((hh, mm))
}
fn reveal_alarm(k: i32) {
    let view = clock_viewport(size());
    let height = alarm_height(view);
    let top = 20.0 + k as f32 * height;
    let bottom = top + height - (view.bottom - view.top);
    let scroll = a().clock_scroll[0];
    let next = scroll.max(bottom).min(top).max(0.0);
    if next != scroll {
        a().clock_scroll[0] = next;
        paint();
    }
}

fn edit_alarm_time(k: i32) {
    reveal_alarm(k);
    let Some(h) = a().hits.iter().find(|h| h.kind == H::AlarmTime && h.arg == k).copied() else { return };
    let al = a().alarms[k as usize].clone();
    let id = al.id;
    if h.r.bottom - h.r.top < 28.0 { return; }
    field_open(rf(h.r.left, h.r.top + 3.0, h.r.right, h.r.bottom - 3.0), &format!("{:02}:{:02}", al.hh, al.mm), 26.0, false, move |t, key| {
        if key == VK_ESCAPE.0 as i32 {
            return;
        }
        if let Some((hh, mm)) = parse_time(&t) {
            for x in a().alarms.iter_mut().filter(|x| x.id == id) {
                x.hh = hh;
                x.mm = mm;
                x.on = true;
            }
            save();
        }
    });
}
fn add_alarm() {
    let t = local_now();
    let id = a().next_id;
    a().next_id += 1;
    a().alarms.push(Alarm { id, hh: (t.wHour as i32 + 1) % 24, mm: 0, on: true, label: String::new(), days: 0 });
    save();
    paint();
    edit_alarm_time(a().alarms.len() as i32 - 1);
}
fn alarm_menu(k: i32, scr: POINT) {
    unsafe {
        let (Ok(m), Ok(rep)) = (CreatePopupMenu(), CreatePopupMenu()) else { return };
        let d = a().alarms[k as usize].days;
        let ck = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
        append_menu(rep, MF_STRING | ck(d == 0), 10, &tr("Nunca"));
        append_menu(rep, MF_STRING | ck(d == 0x7F), 11, &tr("Todos os Dias"));
        append_menu(rep, MF_STRING | ck(d == 0x3E), 12, &tr("Dias de Semana"));
        append_menu(rep, MF_STRING | ck(d == 0x41), 13, &tr("Fins de Semana"));
        append_menu(m, MF_STRING, 1, &tr("Editar Hora"));
        append_menu(m, MF_STRING, 2, &tr("Renomear"));
        append_menu(m, MF_POPUP, rep.0 as usize, &tr("Repetir"));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        append_menu(m, MF_STRING, 3, &tr("Apagar"));
        let c = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, scr.x, scr.y, 0, wnd(), None).0;
        let _ = DestroyMenu(m);
        match c {
            1 => edit_alarm_time(k),
            2 => {
                reveal_alarm(k);
                if let Some(h) = a().hits.iter().find(|h| h.kind == H::AlarmLabel && h.arg == k).copied() {
                    let al = a().alarms[k as usize].clone();
                    let id = al.id;
                    field_open(h.r, &al.label, 13.0, false, move |t, key| {
                        if key == VK_ESCAPE.0 as i32 {
                            return;
                        }
                        for x in a().alarms.iter_mut().filter(|x| x.id == id) {
                            x.label = t.clone();
                        }
                        save();
                    });
                }
            }
            3 => {
                a().alarms.remove(k as usize);
                save();
            }
            10..=13 => {
                a().alarms[k as usize].days = [0, 0x7F, 0x3E, 0x41][(c - 10) as usize];
                save();
            }
            _ => {}
        }
        invalidate();
    }
}
fn sw_toggle() {
    let a = a();
    if a.sw_run {
        a.sw_acc = sw_now();
        a.sw_run = false;
    } else {
        a.sw_start = tick64();
        a.sw_run = true;
    }
}

/// outra instância pedindo uma aba (a Central de Controle abre o Relógio na aba do controle, issue #99)
static MSG_ABA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
extern "system" fn proc_(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let ma = MSG_ABA.load(std::sync::atomic::Ordering::Relaxed);
        if ma != 0 && m == ma {
            if w_.0 <= LOCAL_CLOCK as usize {
                field_close();
                set_view(w_.0 as i32);
                let _ = comum::windows::Win32::Graphics::Gdi::InvalidateRect(h, None, false);
            }
            return LRESULT(0);
        }
        match m {
            WM_PAINT => return wm_paint(h, paint),
            WM_ERASEBKGND => return LRESULT(1),
            WM_GETMINMAXINFO if bar() > 0.0 => {
                let limits = &mut *(l.0 as *mut MINMAXINFO);
                limits.ptMinTrackSize.x = limits.ptMinTrackSize.x.max((440.0 * sc()).ceil() as i32);
                return LRESULT(0);
            }
            WM_SIZE => {
                on_size(l);
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                on_dpi(w_, l);
                return LRESULT(0);
            }
            WM_SETTINGCHANGE => {
                invalidate();
                return LRESULT(0);
            }
            WM_TIMECHANGE => {
                a().tz_cache.clear();
                a().tz_missing.clear();
                invalidate();
                return LRESULT(0);
            }
            WM_CTLCOLOREDIT => return field_colors(comum::windows::Win32::Graphics::Gdi::HDC(w_.0 as *mut _), if dark() { colorref(30, 30, 30) } else { colorref(255, 255, 255) }),
            WM_FIELDLOST => {
                let fh = app2d::s().field.h;
                if !fh.0.is_null() && GetFocus() != fh {
                    field_close();
                }
                return LRESULT(0);
            }
            WM_TIMER => {
                tick();
                return LRESULT(0);
            }
            WM_CITYFOUND => {
                city_found(Box::from_raw(l.0 as *mut Custom));
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let wheel = ((w_.0 >> 16) as i16) as f32;
                let delta = -wheel / 120.0 * 74.0;
                if a().tab == 1 {
                    field_close();
                }
                let Some((current, limit)) = scroll_position(a()) else { return DefWindowProcW(h, m, w_, l) };
                *current = (*current + delta).clamp(0.0, limit);
                invalidate();
                return LRESULT(0);
            }
            WM_MOUSEMOVE if a().scroll_grab.is_some() => {
                drag_scroll_thumb(get_y_lparam(l) as f32 / sc());
                return LRESULT(0);
            }
            WM_LBUTTONUP if a().scroll_grab.take().is_some() => {
                let _ = ReleaseCapture();
                return LRESULT(0);
            }
            WM_CAPTURECHANGED | WM_CANCELMODE if a().scroll_grab.take().is_some() => {
                if GetCapture() == h {
                    let _ = ReleaseCapture();
                }
                return LRESULT(0);
            }
            WM_LBUTTONDOWN | WM_RBUTTONUP => {
                if !app2d::s().field.h.0.is_null() {
                    field_close();
                }
                let s_ = sc();
                let (x, y) = (get_x_lparam(l) as f32 / s_, get_y_lparam(l) as f32 / s_);
                let scr = to_screen(h, get_x_lparam(l), get_y_lparam(l));
                let right = m == WM_RBUTTONUP;
                if let Some(track) = a().scroll_track.filter(|t| !right && in_rect(&t.frame, x, y)) {
                    let height = track.thumb.bottom - track.thumb.top;
                    a().scroll_grab = Some(if in_rect(&track.thumb, x, y) { y - track.thumb.top } else { height / 2.0 });
                    SetCapture(h);
                    drag_scroll_thumb(y);
                    return LRESULT(0);
                }
                for ht in a().hits.clone() {
                    if !in_rect(&ht.r, x, y) {
                        continue;
                    }
                    let a = a();
                    match ht.kind {
                        H::Tab => a.tab = ht.arg,
                        H::WidgetCity if !right => choose_widget_city(ht.arg as usize, ht.r, scr),
                        H::WidgetZone if !right => choose_widget_zone(ht.arg as usize, scr),
                        H::WidgetRemove if !right => {
                            a.widget_cities.as_mut().unwrap().remove(ht.arg as usize);
                            save_widget_cities();
                        }
                        H::WidgetCity | H::WidgetZone | H::WidgetRemove => {}
                        H::Add => {
                            if a.tab == 0 {
                                add_city(scr)
                            } else {
                                add_alarm()
                            }
                        }
                        H::World => {
                            if right {
                                if let Ok(mm) = CreatePopupMenu() {
                                    append_menu(mm, MF_STRING, 1, &tr("Apagar"));
                                    if TrackPopupMenu(mm, TPM_RETURNCMD | TPM_RIGHTBUTTON, scr.x, scr.y, 0, h, None).0 == 1 {
                                        a.world.remove(ht.arg as usize);
                                        save();
                                    }
                                    let _ = DestroyMenu(mm);
                                }
                            }
                        }
                        H::Switch if right => alarm_menu(ht.arg, scr),
                        H::Switch => {
                            let al = &mut a.alarms[ht.arg as usize];
                            al.on = !al.on;
                            save();
                        }
                        H::AlarmTime => {
                            if right {
                                alarm_menu(ht.arg, scr)
                            } else {
                                edit_alarm_time(ht.arg)
                            }
                        }
                        H::AlarmOptions => alarm_menu(ht.arg, scr),
                        H::Alarm | H::AlarmLabel => {
                            if right {
                                alarm_menu(ht.arg, scr)
                            } else {
                                continue;
                            }
                        }
                        H::SwA => {
                            if a.sw_run {
                                let done: u64 = a.laps.iter().sum();
                                let n = sw_now();
                                a.laps.push(n - done);
                            } else {
                                a.sw_acc = 0;
                                a.laps.clear();
                                a.clock_scroll[1] = 0.0;
                            }
                        }
                        H::SwB => sw_toggle(),
                        H::TmPreset => a.tm_min = ht.arg,
                        H::TmMinus => a.tm_min = (a.tm_min - 1).max(1),
                        H::TmPlus => a.tm_min = (a.tm_min + 1).min(24 * 60),
                        H::TmA => {
                            a.tm_run = false;
                            a.tm_paused = false;
                            a.clock_scroll[2] = 0.0;
                        }
                        H::TmB => {
                            if !a.tm_run {
                                a.tm_run = true;
                                a.clock_scroll[2] = 0.0;
                                a.tm_paused = false;
                                a.tm_end = tick64() + a.tm_min as u64 * 60000;
                            } else if a.tm_paused {
                                a.tm_paused = false;
                                a.tm_end = tick64() + a.tm_left;
                            } else {
                                a.tm_left = tm_left();
                                a.tm_paused = true;
                            }
                        }
                    }
                    invalidate();
                    return LRESULT(0);
                }
                return LRESULT(0);
            }
            WM_KEYDOWN => {
                let ctrl = key_down(VK_CONTROL.0);
                let k = w_.0 as u32;
                if ctrl && ('1' as u32..='4' as u32).contains(&k) {
                    a().tab = (k - '1' as u32) as i32;
                    invalidate();
                } else if ctrl && k == 'W' as u32 {
                    let _ = DestroyWindow(h);
                } else if k == VK_SPACE.0 as u32 && a().tab == 2 {
                    sw_toggle();
                    invalidate();
                }
                return LRESULT(0);
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(h, m, w_, l)
    }
}

fn main() {
    if !app2d::init() {
        std::process::exit(1);
    }
    *A.get() = Some(App { tb: 56.0, next_id: 1, tm_min: 5, file: data_path("relogio.txt"), last_alarm_min: -1, ..Default::default() });
    if let Some(p) = arg_valor("--dados") {
        a().file = p.into();
    }
    if let Some(t) = arg_valor("--aba") {
        a().tab = t.parse().unwrap_or(0);
    }
    // a aba pode vir na linha de comando, por nome: alarme, cronometro ou temporizador (issue #99)
    let cmd: String = std::env::args().skip(1).collect::<Vec<_>>().join(" ").to_lowercase();
    let aba = if tem_arg("--widget-world") {
        WIDGET_WORLD
    } else if tem_arg("--local-clock") {
        LOCAL_CLOCK
    } else if cmd.contains("alarme") {
        1
    } else if cmd.contains("cronometro") || cmd.contains("cronômetro") {
        2
    } else if cmd.contains("temporizador") || cmd.contains("timer") {
        3
    } else {
        -1
    };
    if aba >= 0 {
        set_view(aba);
    } else if a().tab == WIDGET_WORLD {
        set_view(WIDGET_WORLD);
    }
    MSG_ABA.store(reg_msg("WacOSRelogioAba"), std::sync::atomic::Ordering::Relaxed);
    if !tem_arg("--foto") {
        // uma janela só, como no Mac (e na Calculadora): já aberto, troca para a aba pedida e traz para a frente
        unsafe {
            let _one = comum::windows::Win32::System::Threading::CreateMutexW(None, true, w!("WacOSRelogioUmaJanela"));
            if GetLastError() == ERROR_ALREADY_EXISTS {
                if let Ok(w) = FindWindowW(w!("RelogioJanela"), PCWSTR::null()) {
                    let _ = PostMessageW(w, reg_msg("WacOSRelogioAba"), WPARAM(aba.max(0) as usize), LPARAM(0));
                    if IsIconic(w).as_bool() {
                        let _ = ShowWindow(w, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(w);
                }
                std::process::exit(0);
            }
            std::mem::forget(_one);
        }
    }
    load();
    let disp = if has_font("SF Pro Display") { "SF Pro Display".to_string() } else { family() };
    let ic = icon_family();
    use DWRITE_TEXT_ALIGNMENT_CENTER as C;
    use DWRITE_TEXT_ALIGNMENT_LEADING as L;
    use DWRITE_TEXT_ALIGNMENT_TRAILING as T;
    let f = |s: f32, w_: DWRITE_FONT_WEIGHT, al: DWRITE_TEXT_ALIGNMENT, fam: Option<&str>| fmt_full(s, w_, al, false, fam);
    a().clock_tf = vec![
        f(38.0, DWRITE_FONT_WEIGHT_LIGHT, L, Some(&disp)),
        f(41.0, DWRITE_FONT_WEIGHT_LIGHT, C, Some("Consolas")),
        f(30.0, DWRITE_FONT_WEIGHT_LIGHT, C, Some("Consolas")),
        f(20.0, DWRITE_FONT_WEIGHT_LIGHT, C, Some("Consolas")),
    ];
    a().tf = vec![
        f(12.5, DWRITE_FONT_WEIGHT_MEDIUM, C, None),     // SEG
        f(44.0, DWRITE_FONT_WEIGHT_LIGHT, L, Some(&disp)), // espaço reservado na sequência de fontes
        f(44.0, DWRITE_FONT_WEIGHT_LIGHT, T, Some(&disp)), // BIGR
        f(84.0, DWRITE_FONT_WEIGHT_LIGHT, C, Some(&disp)), // HUGE
        f(16.0, DWRITE_FONT_WEIGHT_NORMAL, L, None),     // ROW
        f(13.0, DWRITE_FONT_WEIGHT_NORMAL, L, None),     // SUB
        f(15.0, DWRITE_FONT_WEIGHT_MEDIUM, C, None),     // BTN
        f(16.0, DWRITE_FONT_WEIGHT_NORMAL, C, Some(&ic)), // ICON
        f(16.0, DWRITE_FONT_WEIGHT_NORMAL, T, None),     // MONO
        f(20.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, C, Some(&disp)), // WORLD_CITY
        f(42.0, DWRITE_FONT_WEIGHT_MEDIUM, C, Some(&disp)), // WORLD_TIME
        f(14.0, DWRITE_FONT_WEIGHT_NORMAL, C, None),     // DIAL
        f(12.5, DWRITE_FONT_WEIGHT_MEDIUM, C, None),     // CARD
        f(12.0, DWRITE_FONT_WEIGHT_NORMAL, C, None),     // CARDSUB
        f(13.5, DWRITE_FONT_WEIGHT_MEDIUM, C, None),     // GOLDEN_SEG
        f(12.0, DWRITE_FONT_WEIGHT_MEDIUM, C, None),     // GOLDEN_SEG_COMPACT
    ];
    set_bar_wanted(52.0);
    let aq = semaforo::aqua();
    let Some(h) = create_main("RelogioJanela", &tr("Relógio"), proc_, if aq { 1046 } else { 720 }, if aq { 768 } else { 640 }) else { std::process::exit(1) };
    if bar() > 0.0 {
        a().tb = 52.0;
    }
    unsafe {
        SetTimer(h, 1, 50, None);
    }
    show(h, SW_SHOWNORMAL);
    std::process::exit(run());
}
