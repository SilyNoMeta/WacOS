use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use comum::app2d::colorref;
use comum::capture_paint::{self, Paint, CENTER, LEFT, RIGHT};
use comum::monitor::MonitorTab;
use comum::windows::core::{w, PCWSTR};
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_BOLD as BOLD, DWRITE_FONT_WEIGHT_MEDIUM as MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL as NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD as SEMIBOLD,
};
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::UI::Controls::*;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::{pc, rf, wz};

use super::LayoutIndicador;
use crate::medidores_amostras::Detalhes;
use crate::{shell, ui};

const CLASS: PCWSTR = w!("WacOSPerformancePopover");
const NOTCH: f32 = 18.0;
const CORNER_RADIUS: f32 = 14.0;
const OPEN_MONITOR: usize = 1;
const CONFIG: usize = 2;
const SELECT_DISK: usize = 3;
const CLICK_BEHAVIOR: usize = 4;
const REORDER: usize = 5;
const TOP_ROW: usize = 6;
const BOTTOM_ROW: usize = 7;
const LAYOUT: usize = 8;
const FIRST_METRIC: usize = 10;
const HISTORY: Duration = Duration::from_secs(60);

thread_local! {
    static SHADOW: RefCell<crate::sombras::PanelShadow> = const { RefCell::new(crate::sombras::PanelShadow::new()) };
    static WINDOW: Cell<HWND> = Cell::new(HWND::default());
    static SAMPLES: RefCell<VecDeque<(Instant, Detalhes)>> = RefCell::default();
}

struct Panel {
    owner: HWND,
    tab: MonitorTab,
    scale: f32,
    width: f32,
    height: f32,
    above: bool,
    notch_x: f32,
    dark: bool,
    font: String,
    display_font: Option<(&'static str, f32)>,
    config: Cell<bool>,
    config_row: Cell<usize>,
    in_menu: Cell<bool>,
    disk: RefCell<Option<String>>,
    material: Option<Vec<u8>>,
}

fn label(pt: &str, en: &str, fr: &str) -> String {
    if comum::idioma::current() == comum::idioma::FR {
        fr.to_owned()
    } else {
        comum::idioma::tr_pick(pt, en)
    }
}

fn name(tab: MonitorTab) -> String {
    match tab {
        MonitorTab::Cpu => "CPU".into(),
        MonitorTab::Gpu => "GPU".into(),
        MonitorTab::Memory => "RAM".into(),
        MonitorTab::Disk => label("Disco", "Disk", "Disque"),
        MonitorTab::Network => label("Rede", "Network", "Réseau"),
        MonitorTab::Energy => label("Energia", "Energy", "Énergie"),
    }
}

fn fmt_num(n: f64, places: usize) -> String {
    let value = format!("{n:.places$}");
    if comum::idioma::decimal_comma() {
        value.replace('.', ",")
    } else {
        value
    }
}

fn reading(value: Option<f64>, places: usize, suffix: &str) -> String {
    match value.filter(|v| v.is_finite()) {
        Some(n) => format!("{}{}", fmt_num(n, places), suffix),
        None => "—".into(),
    }
}

fn bytes(value: Option<f64>, rate: bool) -> String {
    let Some(n) = value.filter(|v| v.is_finite()) else {
        return "—".into();
    };
    let units = if comum::idioma::current() == comum::idioma::FR {
        ["o", "Ko", "Mo", "Go", "To"]
    } else {
        ["B", "KB", "MB", "GB", "TB"]
    };
    let mut index = 0;
    let mut amount = n;
    while amount >= 1000.0 && index < units.len() - 1 {
        amount /= 1000.0;
        index += 1;
    }
    format!(
        "{} {}{}",
        fmt_num(amount, usize::from(index > 0 && amount < 10.0)),
        units[index],
        if rate { "/s" } else { "" }
    )
}

fn ratio(used: Option<u64>, total: Option<u64>) -> String {
    if let (Some(used), Some(total)) = (used, total) {
        if total >= 1_000_000_000 {
            let unit = if comum::idioma::current() == comum::idioma::FR {
                "Go"
            } else {
                "GB"
            };
            let gigabytes = |bytes| {
                let value = bytes as f64 / 1e9;
                fmt_num(value, usize::from(value.fract().abs() >= 0.05))
            };
            return format!("{} / {} {unit}", gigabytes(used), gigabytes(total));
        }
    }
    format!(
        "{} / {}",
        bytes(used.map(|n| n as f64), false),
        bytes(total.map(|n| n as f64), false)
    )
}

fn clock(value: Option<f64>) -> String {
    value.filter(|n| n.is_finite()).map_or_else(
        || "—".into(),
        |n| {
            let gigahertz = n / 1000.0;
            let tenths = gigahertz * 10.0;
            reading(
                Some(gigahertz),
                if (tenths - tenths.round()).abs() < 0.05 {
                    1
                } else {
                    2
                },
                " GHz",
            )
        },
    )
}

fn row_name(index: usize) -> String {
    if index == 0 {
        label("Primeira linha", "Top row", "Première ligne")
    } else {
        label("Segunda linha", "Bottom row", "Deuxième ligne")
    }
}

fn layout_name(layout: LayoutIndicador) -> String {
    match layout {
        LayoutIndicador::Livre => {
            label("Duas linhas livres", "Two free rows", "Deux lignes libres")
        }
        LayoutIndicador::Rotulo => label("Nome à esquerda", "Name on the left", "Nom à gauche"),
        LayoutIndicador::Icone => label("Ícone à esquerda", "Icon on the left", "Icône à gauche"),
    }
}

fn dimensions(tab: MonitorTab) -> (f32, f32) {
    match tab {
        MonitorTab::Gpu => (403.0, 507.0),
        MonitorTab::Disk => (430.0, 479.0),
        MonitorTab::Network => (430.0, 505.0),
        MonitorTab::Cpu => (403.0, 475.0),
        MonitorTab::Memory => (403.0, 544.0),
        MonitorTab::Energy => (403.0, 475.0),
    }
}

fn stroke(paint: &Paint<'_>, x: f32, y: f32, points: &[(f32, f32)], color: COLORREF, width: f32) {
    for pair in points.windows(2) {
        let [(ax, ay), (bx, by)] = [pair[0], pair[1]];
        paint.line((x + ax, y + ay), (x + bx, y + by), color, width);
    }
}

impl Panel {
    fn menu_layout(&self) -> LayoutIndicador {
        LayoutIndicador::ler(super::chave_indicador(self.tab))
    }

    fn row_full(&self) -> bool {
        self.menu_layout().grade() && self.selected_row().len() >= 2
    }

    fn row_help(&self) -> String {
        if self.row_full() {
            label(
                "Linha cheia. Desative uma métrica para adicionar outra.",
                "Row full. Turn off a metric to add another.",
                "Ligne pleine. Désactivez une mesure pour en ajouter une.",
            )
        } else if self.menu_layout().grade() {
            label(
                "Escolha até duas métricas em cada linha.",
                "Choose up to two metrics per row.",
                "Choisissez jusqu’à deux mesures par ligne.",
            )
        } else {
            label(
                "Escolha uma linha e ative as métricas desejadas.",
                "Choose a row and turn on the metrics you want.",
                "Choisissez une ligne, puis activez les mesures voulues.",
            )
        }
    }

    fn px(&self, n: f32) -> i32 {
        (n * self.scale).round() as i32
    }
    fn top(&self) -> f32 {
        if self.above {
            0.0
        } else {
            NOTCH
        }
    }

    fn color(&self, light: [u8; 3], dark: [u8; 3]) -> COLORREF {
        let [r, g, b] = if self.dark { dark } else { light };
        colorref(r, g, b)
    }

    fn background(&self) -> COLORREF {
        {
            let [r, g, b] = background(self.dark);
            colorref(r, g, b)
        }
    }
    fn ink(&self) -> COLORREF {
        self.color([24, 24, 27], [239, 241, 247])
    }
    fn muted(&self) -> COLORREF {
        self.color([91, 87, 86], [196, 203, 217])
    }
    fn edge(&self) -> COLORREF {
        self.color([201, 195, 188], [85, 97, 112])
    }
    fn fill(&self) -> COLORREF {
        self.color([230, 226, 221], [51, 65, 82])
    }
    fn blue(&self) -> COLORREF {
        self.color([5, 107, 192], [76, 171, 254])
    }
    fn green(&self) -> COLORREF {
        self.color([16, 149, 77], [67, 218, 132])
    }
    fn red(&self) -> COLORREF {
        self.color([188, 63, 54], [254, 114, 105])
    }

    fn sep(&self, paint: &Paint<'_>, y: f32) {
        paint.line(
            (21.0, y + self.top()),
            (self.width - 18.0, y + self.top()),
            self.edge(),
            0.75,
        );
    }

    fn text(
        &self,
        paint: &mut Paint<'_>,
        text: &str,
        rect: [f32; 4],
        size: f32,
        bold: bool,
        muted: bool,
    ) {
        let [x, y, right, bottom] = rect;
        paint.label(
            text,
            rf(x, y + self.top(), right, bottom + self.top()),
            size,
            if bold { SEMIBOLD } else { NORMAL },
            if muted { self.muted() } else { self.ink() },
            LEFT,
        );
    }

    fn pair(&self, paint: &mut Paint<'_>, key: &str, value: &str, y: f32) {
        self.detail_row(paint, key, value, y, 21.0, false);
    }

    fn detail_row(
        &self,
        paint: &mut Paint<'_>,
        key: &str,
        value: &str,
        y: f32,
        left: f32,
        emphasized: bool,
    ) {
        let right = self.width - 18.0;
        let size = if emphasized { 21.0 } else { 16.5 };
        let value_size = if emphasized { 21.0 } else { 18.5 };
        let weight = if emphasized { BOLD } else { SEMIBOLD };
        let value_width = (paint.label_width_with_weight(value, value_size, weight) + 10.0)
            .clamp(120.0, right * 0.5);
        let top = self.top() + y - 15.0;
        paint.label(
            key,
            rf(left, top, right - value_width, top + 30.0),
            size,
            if emphasized { BOLD } else { NORMAL },
            self.ink(),
            LEFT,
        );
        paint.label(
            value,
            rf(right - value_width, top, right, top + 30.0),
            value_size,
            weight,
            self.ink(),
            RIGHT,
        );
    }

    fn disk_name(&self) -> String {
        self.disk
            .borrow()
            .clone()
            .unwrap_or_else(|| label("Todos os discos", "All disks", "Tous les disques"))
    }

    fn chart_values(&self, d: &Detalhes, selected: Option<&str>) -> (Option<f64>, Option<f64>) {
        match self.tab {
            MonitorTab::Cpu => (d.cpu, None),
            MonitorTab::Memory => (d.memoria, None),
            MonitorTab::Gpu => (d.gpu, None),
            MonitorTab::Energy => (d.energia, None),
            MonitorTab::Disk if selected.is_some() => d
                .discos
                .iter()
                .find(|disk| Some(disk.nome.as_str()) == selected)
                .map_or((None, None), |disk| (disk.leitura, disk.escrita)),
            MonitorTab::Disk => (d.disco_leitura, d.disco_escrita),
            MonitorTab::Network => (d.rede.map(|r| r.download), d.rede.map(|r| r.upload)),
        }
    }

    fn chart(&self, paint: &mut Paint<'_>, history: &VecDeque<(Instant, Detalhes)>) {
        let throughput = matches!(self.tab, MonitorTab::Disk | MonitorTab::Network);
        let y = self.top() + if throughput { 170.0 } else { 164.0 };
        let height = if throughput { 123.0 } else { 111.0 };
        let x = if throughput { 85.0 } else { 67.0 };
        let right = self.width - 18.0;
        let bottom = y + height;
        let time = history
            .back()
            .map(|(time, _)| *time)
            .unwrap_or_else(Instant::now);
        let selection = self.disk.borrow();
        let data: Vec<_> = history
            .iter()
            .filter_map(|(at, d)| {
                let age = time.saturating_duration_since(*at);
                (age <= HISTORY).then(|| {
                    (
                        age.as_secs_f32(),
                        self.chart_values(d, selection.as_deref()),
                    )
                })
            })
            .collect();
        let intervals = if throughput { 5 } else { 4 };
        let peak = data
            .iter()
            .flat_map(|(_, (a, b))| [*a, *b])
            .flatten()
            .filter(|value| value.is_finite())
            .fold(0.0, f64::max);
        let max = if throughput {
            let ideal_step = peak.max(1000.0) / f64::from(intervals);
            let magnitude = 10_f64.powf(ideal_step.log10().floor());
            let step = [1.0, 2.0, 2.5, 5.0, 10.0]
                .into_iter()
                .find(|step| step * magnitude >= ideal_step)
                .unwrap_or(10.0);
            step * magnitude * f64::from(intervals)
        } else if self.tab == MonitorTab::Energy {
            (peak.max(8.0) / f64::from(intervals)).ceil() * f64::from(intervals)
        } else {
            100.0
        };
        let tick_unit = (0..=4).rfind(|i| max >= 1000_f64.powi(*i)).unwrap_or(0);
        let tick_scale = 1000_f64.powi(tick_unit);
        let units = if comum::idioma::current() == comum::idioma::FR {
            ["o/s", "Ko/s", "Mo/s", "Go/s", "To/s"]
        } else {
            ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"]
        };
        let grid = self.color([215, 210, 204], [63, 74, 88]);
        let axis = self.color([192, 188, 182], [103, 113, 127]);
        for line in 0..=intervals {
            let yy = y + line as f32 * height / intervals as f32;
            let tick = max * f64::from(intervals - line) / f64::from(intervals);
            let label = if throughput {
                let value = tick / tick_scale;
                let places = if value.fract().abs() < 1e-8 {
                    0
                } else if (value * 10.0).fract().abs() < 1e-8 {
                    1
                } else {
                    2
                };
                format!("{} {}", fmt_num(value, places), units[tick_unit as usize])
            } else {
                reading(
                    Some(tick),
                    0,
                    if self.tab == MonitorTab::Energy {
                        ""
                    } else {
                        " %"
                    },
                )
            };
            paint.line((x, yy), (right, yy), grid, 0.75);
            paint.label(
                &label,
                rf(12.0, yy - 10.0, x - 8.0, yy + 10.0),
                13.0,
                NORMAL,
                if throughput && self.dark {
                    self.ink()
                } else {
                    self.muted()
                },
                RIGHT,
            );
        }
        let count = if throughput { 2 } else { 1 };
        let mut lines = Vec::new();
        for series in 0..count {
            let ink = if series > 0 {
                self.color([222, 77, 65], [255, 108, 94])
            } else if self.tab == MonitorTab::Gpu {
                self.color([0, 193, 81], [57, 224, 120])
            } else {
                self.color([5, 125, 219], [34, 151, 247])
            };
            let mut last_age: Option<f32> = None;
            let mut points = Vec::new();
            for (age, values) in &data {
                let value = if series == 0 { values.0 } else { values.1 };
                let usable = value.filter(|n| n.is_finite());
                if (usable.is_none() || last_age.is_some_and(|older| older - *age > 4.0))
                    && !points.is_empty()
                {
                    lines.push((ink, std::mem::take(&mut points)));
                }
                if let Some(value) = usable {
                    let px = right - *age * (right - x) / HISTORY.as_secs_f32();
                    let py = bottom - height * (value / max).clamp(0.0, 1.0) as f32;
                    points.push((px, py));
                }
                last_age = Some(*age);
            }
            if !points.is_empty() {
                lines.push((ink, points));
            }
        }
        for (ink, points) in &lines {
            if let ([first, .., last], true) = (points.as_slice(), points.len() > 1) {
                let mut area = points.clone();
                area.extend([(last.0, bottom), (first.0, bottom)]);
                let opacity = if self.tab == MonitorTab::Gpu {
                    (0.50, 0.10)
                } else {
                    (0.30, 0.05)
                };
                paint.area_gradient(&area, (y, bottom), *ink, opacity);
            }
        }
        paint.line((x, y), (x, bottom), axis, 0.75);
        paint.line((x, bottom), (right, bottom), axis, 0.75);
        for (ink, points) in lines {
            if let [(x, y)] = points.as_slice() {
                paint.ellipse(*x, *y, 1.5, ink, None);
            } else {
                paint.outline(&points, false, ink, 1.0, 1.8);
            }
        }
        paint.label(
            "−60 s",
            rf(x, bottom + 4.0, x + 80.0, bottom + 25.0),
            13.0,
            NORMAL,
            if throughput && self.dark {
                self.ink()
            } else {
                self.muted()
            },
            LEFT,
        );
        paint.label(
            &label("Agora", "Now", "Maintenant"),
            rf(right - 115.0, bottom + 4.0, right, bottom + 25.0),
            13.0,
            NORMAL,
            if throughput && self.dark {
                self.ink()
            } else {
                self.muted()
            },
            RIGHT,
        );
    }

    fn outline(&self) -> impl Iterator<Item = (f32, f32)> + '_ {
        let arc = |cx: f32, cy: f32, start: f32| {
            (0..=12).map(move |step| {
                let angle = (start + 90.0 * step as f32 / 12.0).to_radians();
                (
                    cx + CORNER_RADIUS * angle.cos(),
                    cy + CORNER_RADIUS * angle.sin(),
                )
            })
        };
        let right = self.width - CORNER_RADIUS;
        let bottom = self.height + NOTCH;
        let x = self.notch_x;
        let left_slope = ((x - CORNER_RADIUS) / 23.0).min(1.0);
        let right_slope = ((right - x) / 23.0).min(1.0);
        arc(CORNER_RADIUS, NOTCH + CORNER_RADIUS, 180.0)
            .chain([
                (x - 23.0 * left_slope, NOTCH),
                (x - 19.0 * left_slope, NOTCH - 0.4),
                (x - 16.0 * left_slope, NOTCH - 1.8),
                (x - 2.0, 1.7),
                (x - 0.7, 0.8),
                (x, 0.6),
                (x + 0.7, 0.8),
                (x + 2.0, 1.7),
                (x + 16.0 * right_slope, NOTCH - 1.8),
                (x + 19.0 * right_slope, NOTCH - 0.4),
                (x + 23.0 * right_slope, NOTCH),
            ])
            .chain(arc(right, NOTCH + CORNER_RADIUS, 270.0))
            .chain(arc(right, bottom - CORNER_RADIUS, 0.0))
            .chain(arc(CORNER_RADIUS, bottom - CORNER_RADIUS, 90.0))
            .map(move |(x, y)| (x, if self.above { bottom - y } else { y }))
    }

    fn frame(&self, paint: &mut Paint<'_>) {
        let h = self.height + NOTCH;
        let inset = (0.75 / self.scale).max(0.55);
        let rim: Vec<_> = self
            .outline()
            .map(|(x, y)| {
                (
                    inset + x * (1.0 - 2.0 * inset / self.width),
                    inset + y * (1.0 - 2.0 * inset / h),
                )
            })
            .collect();
        let ink = self.color([255, 253, 250], [138, 155, 176]);
        paint.outline(&rim, true, ink, if self.dark { 0.66 } else { 0.94 }, 1.0);
    }

    fn symbol(&self, paint: &mut Paint<'_>) {
        let top = self.top();
        let ink = self.ink();
        match self.tab {
            MonitorTab::Gpu | MonitorTab::Cpu => {
                paint.frame(rf(32.0, top + 31.0, 55.0, top + 54.0), 3.0, ink, 2.0);
                for (x, y) in [(36.5, 36.0), (43.5, 42.5), (50.5, 49.0)] {
                    paint.line((x, top + 25.0), (x, top + 31.0), ink, 1.8);
                    paint.line((x, top + 54.0), (x, top + 60.0), ink, 1.8);
                    paint.line((26.0, top + y), (32.0, top + y), ink, 1.8);
                    paint.line((55.0, top + y), (61.0, top + y), ink, 1.8);
                }
            }
            MonitorTab::Disk => {
                paint.frame(rf(25.0, top + 43.0, 59.0, top + 53.0), 4.0, ink, 1.8);
                stroke(
                    paint,
                    25.0,
                    top + 30.0,
                    &[
                        (0.0, 17.0),
                        (5.0, 2.0),
                        (7.0, 0.0),
                        (26.0, 0.0),
                        (28.0, 2.0),
                        (34.0, 17.0),
                    ],
                    ink,
                    1.8,
                );
                paint.ellipse(52.0, top + 48.0, 1.3, ink, None);
            }
            MonitorTab::Memory => {
                paint.frame(rf(25.0, top + 33.0, 61.0, top + 50.0), 2.5, ink, 1.8);
                for x in [30.5, 37.0, 43.5, 50.0, 56.5] {
                    paint.line((x, top + 38.0), (x, top + 42.0), ink, 2.2);
                    paint.line((x, top + 46.0), (x, top + 50.0), ink, 1.5);
                }
            }
            MonitorTab::Network => {
                paint.line((35.0, top + 55.0), (35.0, top + 30.0), ink, 1.8);
                stroke(
                    paint,
                    35.0,
                    top + 30.0,
                    &[(-7.0, 7.0), (0.0, 0.0), (7.0, 7.0)],
                    ink,
                    1.8,
                );
                paint.line((52.0, top + 30.0), (52.0, top + 55.0), ink, 1.8);
                stroke(
                    paint,
                    52.0,
                    top + 55.0,
                    &[(-7.0, -7.0), (0.0, 0.0), (7.0, -7.0)],
                    ink,
                    1.8,
                );
            }
            MonitorTab::Energy => stroke(
                paint,
                43.0,
                top + 42.0,
                &[
                    (3.0, -16.0),
                    (-10.0, 2.0),
                    (-1.0, 2.0),
                    (-3.0, 16.0),
                    (10.0, -2.0),
                    (1.0, -2.0),
                    (3.0, -16.0),
                ],
                ink,
                1.8,
            ),
        }
    }

    fn throughput(
        &self,
        paint: &mut Paint<'_>,
        title: &str,
        value: Option<f64>,
        x: f32,
        right: f32,
        color: COLORREF,
    ) {
        let top = self.top();
        paint.ellipse(x + 6.0, top + 103.0, 5.5, color, None);
        self.text(
            paint,
            title,
            [x + 18.0, 89.0, right, 115.0],
            16.5,
            false,
            false,
        );
        let value = bytes(value, true);
        let (amount, unit) = value.split_once(' ').unwrap_or((&value, ""));
        let available = right - x;
        let width = paint.label_width_with_weight(amount, 33.0, SEMIBOLD)
            + paint.label_width_with_weight(unit, 27.5, MEDIUM)
            + 10.0;
        let scale = (available / width).min(1.0);
        let amount_width = paint.label_width_with_weight(amount, 33.0 * scale, SEMIBOLD);
        let unit_left = (x + amount_width + 8.0).min(right);
        paint.label(
            amount,
            rf(x, top + 107.0, unit_left, top + 150.0),
            33.0 * scale,
            SEMIBOLD,
            self.ink(),
            LEFT,
        );
        if unit_left < right {
            paint.label(
                unit,
                rf(unit_left, top + 112.0, right, top + 149.0),
                27.5 * scale,
                MEDIUM,
                self.muted(),
                LEFT,
            );
        }
    }

    fn draw(&self, dc: HDC, area: RECT) {
        SAMPLES.with_borrow(|history| {
            let empty = Detalhes::default();
            let d = history.back().map(|(_, d)| d).unwrap_or(&empty);
            capture_paint::draw_with_fonts(dc, area, self.scale, &self.font, self.display_font, |paint| {
                self.paint_material(paint, 0.0, 0.0);
                let top = self.top();
                self.frame(paint);
                self.symbol(paint);
                let throughput = matches!(self.tab, MonitorTab::Disk | MonitorTab::Network);
                let gpu = self.tab == MonitorTab::Gpu;
                let title = if gpu {
                    rf(80.0, top + 12.0, 235.0, top + 48.0)
                } else {
                    rf(75.0, top + 20.0, 238.0, top + 57.0)
                };
                paint.label(
                    &name(self.tab),
                    title,
                    if gpu { 23.0 } else { 25.0 },
                    SEMIBOLD,
                    self.ink(),
                    LEFT,
                );
                if self.tab == MonitorTab::Gpu && !self.config.get() {
                    if let Some(model) = &d.gpu_nome {
                        self.text(
                            paint,
                            model,
                            [80.0, 43.0, self.width - 56.0, 65.0],
                            16.0,
                            false,
                            true,
                        );
                    }
                }
                self.sep(paint, 80.0);
                if self.config.get() {
                    self.text(
                        paint,
                        &label(
                            "Layout na barra",
                            "Menu bar layout",
                            "Disposition dans la barre",
                        ),
                        [21.0, 90.0, self.width * 0.53, 121.0],
                        15.0,
                        true,
                        false,
                    );
                    self.text(
                        paint,
                        &self.row_help(),
                        [21.0, 119.0, self.width - 18.0, 142.0],
                        12.0,
                        false,
                        true,
                    );
                    self.sep(paint, self.height - 91.0);
                    return;
                }
                let selected = self.disk.borrow();
                let (a, b) = self.chart_values(d, selected.as_deref());
                if throughput {
                    let disk = self.tab == MonitorTab::Disk;
                    let first = if disk {
                        label("Leitura", "Read", "Lecture")
                    } else {
                        label("Recepção", "Download", "Réception")
                    };
                    let second = if disk {
                        label("Escrita", "Write", "Écriture")
                    } else {
                        label("Envio", "Upload", "Envoi")
                    };
                    let middle = self.width / 2.0 + 1.0;
                    self.throughput(
                        paint,
                        &first,
                        a,
                        27.0,
                        middle - 15.0,
                        self.color([5, 107, 192], [38, 156, 241]),
                    );
                    self.throughput(
                        paint,
                        &second,
                        b,
                        middle + 25.0,
                        self.width - 18.0,
                        self.color([188, 63, 54], [251, 118, 110]),
                    );
                    paint.line(
                        (middle, top + 94.0),
                        (middle, top + 146.0),
                        self.edge(),
                        0.85,
                    );
                } else {
                    let energy = self.tab == MonitorTab::Energy;
                    paint.label(
                        &reading(a, usize::from(energy), if energy { " pts" } else { " %" }),
                        rf(25.0, top + 87.0, self.width - 18.0, top + 132.0),
                        34.0,
                        BOLD,
                        self.ink(),
                        LEFT,
                    );
                    self.text(
                        paint,
                        &if energy {
                            label(
                                "Impacto energético estimado",
                                "Estimated energy impact",
                                "Impact énergétique estimé",
                            )
                        } else {
                            label("Utilização", "Usage", "Utilisation")
                        },
                        [25.0, 125.0, self.width - 18.0, 149.0],
                        17.0,
                        true,
                        true,
                    );
                }
                drop(selected);
                self.chart(paint, history);
                self.sep(paint, if throughput { 333.0 } else { 315.0 });
                self.details(paint, d);
                self.sep(paint, self.height - if throughput { 53.0 } else { 46.0 });
            });
        });
    }

    fn details(&self, paint: &mut Paint<'_>, d: &Detalhes) {
        let top = self.top();
        match self.tab {
            MonitorTab::Gpu | MonitorTab::Memory => {
                let gpu = self.tab == MonitorTab::Gpu;
                let (used, total, key, ink) = if gpu {
                    (
                        d.vram_usada,
                        d.vram_total,
                        label("Memória de vídeo", "Video memory", "Mémoire vidéo"),
                        self.color([51, 202, 109], [56, 205, 113]),
                    )
                } else {
                    (
                        d.memoria_usada,
                        d.memoria_total,
                        label("Memória utilizada", "Memory used", "Mémoire utilisée"),
                        self.blue(),
                    )
                };
                self.detail_row(paint, &key, &ratio(used, total), 340.0, 21.0, true);
                let width = self.width - 39.0;
                let bar = top + 360.0;
                paint.box_fill(
                    rf(21.0, bar, 21.0 + width, bar + 15.0),
                    7.5,
                    self.color([211, 207, 204], [62, 72, 86]),
                );
                if let Some((used, total)) = used.zip(total).filter(|(_, t)| *t > 0) {
                    let progress = (used as f32 / total as f32).clamp(0.0, 1.0);
                    if progress > 0.0 {
                        let filled = progress * width;
                        let area = rf(21.0, bar, 21.0 + filled, bar + 15.0);
                        let radius = (filled * 0.5).min(7.5);
                        if gpu {
                            paint.box_fill_gradient(
                                area,
                                radius,
                                ink,
                                self.color([45, 209, 113], [48, 219, 121]),
                            );
                        } else {
                            paint.box_fill(area, radius, ink);
                        }
                    }
                }
                self.sep(paint, 387.0);
                if gpu {
                    let fahrenheit =
                        comum::temperatura::fahrenheit(&shell::setting("temperatura", "auto"));
                    let temperature = d
                        .temperatura
                        .map(|t| comum::temperatura::mostra(t as f32, fahrenheit) as f64);
                    let ink = self.ink();
                    let bulb = top + 410.0;
                    paint.frame(rf(31.3, bulb - 15.0, 37.5, bulb + 0.6), 3.1, ink, 1.4);
                    paint.ellipse(34.4, bulb, 4.5, self.background(), None);
                    paint.ellipse(34.4, bulb, 4.5, ink, Some(1.4));
                    paint.ellipse(34.4, bulb, 1.9, ink, None);
                    paint.line((34.4, bulb - 10.0), (34.4, bulb - 0.5), ink, 1.2);
                    self.detail_row(
                        paint,
                        &label("Temperatura", "Temperature", "Température"),
                        &reading(temperature, 0, if fahrenheit { " °F" } else { " °C" }),
                        404.0,
                        60.0,
                        false,
                    );
                    self.sep(paint, 422.0);
                    stroke(
                        paint,
                        24.0,
                        top + 439.0,
                        &[
                            (0.0, 1.0),
                            (5.0, 1.0),
                            (8.5, -8.0),
                            (12.0, 7.0),
                            (15.0, -1.0),
                            (17.0, 1.0),
                            (20.0, 1.0),
                        ],
                        ink,
                        1.45,
                    );
                    self.detail_row(
                        paint,
                        &label("Frequência", "Frequency", "Fréquence"),
                        &clock(d.gpu_clock),
                        439.0,
                        60.0,
                        false,
                    );
                } else {
                    for (i, (name, value)) in [
                        (
                            label(
                                "Memória disponível",
                                "Available memory",
                                "Mémoire disponible",
                            ),
                            d.memoria_disponivel,
                        ),
                        (
                            label("Cache de memória", "Memory cache", "Mémoire cache"),
                            d.memoria_cache,
                        ),
                        (
                            label(
                                "Memória comprometida",
                                "Committed memory",
                                "Mémoire engagée",
                            ),
                            d.memoria_comprometida,
                        ),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let y = 404.0 + 34.0 * i as f32;
                        self.pair(paint, &name, &bytes(value.map(|n| n as f64), false), y);
                        if i < 2 {
                            self.sep(paint, y + 17.0);
                        }
                    }
                }
            }
            MonitorTab::Disk => {
                let selected = self.disk.borrow();
                let disk = d
                    .discos
                    .iter()
                    .find(|disk| Some(disk.nome.as_str()) == selected.as_deref());
                let active = if selected.is_some() {
                    disk.and_then(|disk| disk.atividade)
                } else {
                    d.disco_atividade
                };
                let caption = label("Tempo ativo", "Active time", "Temps actif");
                let ink = self.ink();
                for offset in [10.0, 5.0, 0.0] {
                    let outline: &[(f32, f32)] = if offset == 0.0 {
                        &[
                            (0.0, 6.0),
                            (10.0, 1.0),
                            (20.0, 6.0),
                            (20.0, 7.0),
                            (10.0, 12.0),
                            (0.0, 7.0),
                            (0.0, 6.0),
                        ]
                    } else {
                        &[
                            (2.0, 5.0),
                            (0.0, 6.0),
                            (0.0, 7.0),
                            (10.0, 12.0),
                            (20.0, 7.0),
                            (20.0, 6.0),
                            (18.0, 5.0),
                        ]
                    };
                    stroke(paint, 27.0, top + 346.0 + offset, outline, ink, 1.4);
                }
                self.detail_row(
                    paint,
                    &caption,
                    &reading(active, 0, " %"),
                    356.0,
                    67.0,
                    false,
                );
                self.sep(paint, 377.0);
                let latency = if selected.is_none() {
                    d.disco_latencia
                } else {
                    disk.and_then(|disk| disk.latencia)
                };
                let cy = top + 398.0;
                paint.ellipse(37.0, cy, 10.0, ink, Some(1.45));
                stroke(
                    paint,
                    37.0,
                    cy,
                    &[(0.0, -5.0), (0.0, 0.0), (4.0, 0.0)],
                    ink,
                    1.35,
                );
                self.detail_row(
                    paint,
                    &label("Latência média", "Average latency", "Latence moyenne"),
                    &reading(latency, 1, " ms"),
                    396.0,
                    67.0,
                    false,
                );
            }
            MonitorTab::Network => {
                let interfaces = if d.rede_interfaces.is_empty() {
                    "—".into()
                } else {
                    d.rede_interfaces.join(", ")
                };
                self.pair(
                    paint,
                    &label(
                        "Interfaces ativas",
                        "Active interfaces",
                        "Interfaces actives",
                    ),
                    &interfaces,
                    355.0,
                );
                self.sep(paint, 374.0);
                self.text(
                    paint,
                    &label(
                        "Desde o início dos contadores da interface",
                        "Since the interface counters started",
                        "Depuis le démarrage des compteurs",
                    ),
                    [21.0, 378.0, self.width - 18.0, 396.0],
                    11.0,
                    false,
                    true,
                );
                self.pair(
                    paint,
                    &label("Total recebido", "Total received", "Total reçu"),
                    &bytes(d.rede_total_recebido.map(|n| n as f64), false),
                    409.0,
                );
                self.sep(paint, 423.0);
                self.pair(
                    paint,
                    &label("Total enviado", "Total sent", "Total envoyé"),
                    &bytes(d.rede_total_enviado.map(|n| n as f64), false),
                    437.0,
                );
            }
            MonitorTab::Cpu => {
                self.pair(
                    paint,
                    &label("Frequência", "Frequency", "Fréquence"),
                    &clock(d.clock),
                    336.0,
                );
                self.sep(paint, 352.0);
                let cores = (!d.nucleos.is_empty())
                    .then(|| d.nucleos.len().to_string())
                    .unwrap_or_else(|| "—".into());
                self.pair(
                    paint,
                    &label(
                        "Processadores lógicos",
                        "Logical processors",
                        "Processeurs logiques",
                    ),
                    &cores,
                    369.0,
                );
                if !d.nucleos.is_empty() {
                    let width = (self.width - 39.0) / d.nucleos.len() as f32;
                    for (i, (_, value)) in d.nucleos.iter().enumerate() {
                        let x = 21.0 + i as f32 * width;
                        let right = x + (width - 2.0).max(width * 0.7);
                        paint.box_fill(rf(x, top + 388.0, right, top + 416.0), 1.4, self.fill());
                        let bar = 28.0 * (*value / 100.0).clamp(0.0, 1.0) as f32;
                        paint.box_fill(
                            rf(x, top + 416.0 - bar, right, top + 416.0),
                            1.4,
                            self.blue(),
                        );
                    }
                }
            }
            MonitorTab::Energy => {
                self.text(
                    paint,
                    &label(
                        "Principais processos",
                        "Top processes",
                        "Principaux processus",
                    ),
                    [21.0, 316.0, self.width - 18.0, 343.0],
                    13.0,
                    true,
                    false,
                );
                if d.processos_energia.is_empty() {
                    self.text(
                        paint,
                        "—",
                        [21.0, 343.0, self.width - 18.0, 369.0],
                        13.0,
                        false,
                        true,
                    );
                }
                for (i, process) in d.processos_energia.iter().take(3).enumerate() {
                    self.pair(
                        paint,
                        &process.nome,
                        &reading(Some(process.valor), 1, ""),
                        354.0 + i as f32 * 25.0,
                    );
                }
            }
        }
    }
}
const MATERIAL_WIDTH: i32 = 24;
const MATERIAL_HEIGHT: i32 = 30;

fn background(dark: bool) -> [u8; 3] {
    if dark {
        [36, 46, 61]
    } else {
        [248, 243, 236]
    }
}

fn tint_material(pixels: &mut [u8], dark: bool) {
    let source = pixels.to_vec();
    let tint = background(dark);
    let stride = MATERIAL_WIDTH as usize * 4;
    for (y, row) in pixels.chunks_exact_mut(stride).enumerate() {
        let top = y.saturating_sub(2);
        let bottom = (y + 2).min(MATERIAL_HEIGHT as usize - 1);
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            let left = x.saturating_sub(2);
            let right = (x + 2).min(MATERIAL_WIDTH as usize - 1);
            let count = ((right - left + 1) * (bottom - top + 1)) as f32;
            for (channel, (value, tint)) in pixel.iter_mut().zip(tint.into_iter().rev()).enumerate()
            {
                let mut sum = 0u32;
                for sy in top..=bottom {
                    for sx in left..=right {
                        sum += u32::from(source[sy * stride + sx * 4 + channel]);
                    }
                }
                let average = sum as f32 / count;
                let tint = f32::from(tint);
                let mixed = if dark {
                    tint * 0.82 + average * 0.18
                } else {
                    tint * 0.79 + average.max(172.0) * 0.21
                };
                *value = mixed.round() as u8;
            }
            pixel[3] = 255;
        }
    }
}

// Capture once, before showing the popover. Downsampling removes text and window
// detail, and the theme tint retains the contrast of the foreground throughout.
unsafe fn material(x: i32, y: i32, width: i32, height: i32, dark: bool) -> Option<Vec<u8>> {
    if crate::backdrop::current().reduce || crate::backdrop::sem_transparencia() {
        return None;
    }
    #[cfg(test)]
    if let Some(pixels) = tests::fixture_material(dark) {
        return Some(pixels);
    }
    let screen = GetDC(None);
    let dc = CreateCompatibleDC(screen);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: MATERIAL_WIDTH,
            biHeight: -MATERIAL_HEIGHT,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let result =
        if let Ok(bmp) = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            let saved = SelectObject(dc, bmp);
            SetStretchBltMode(dc, HALFTONE);
            let copied = StretchBlt(
                dc,
                0,
                0,
                MATERIAL_WIDTH,
                MATERIAL_HEIGHT,
                screen,
                x,
                y,
                width,
                height,
                SRCCOPY,
            )
            .as_bool();
            let _ = GdiFlush();
            let pixels = (copied && !bits.is_null()).then(|| {
                let source = std::slice::from_raw_parts(
                    bits.cast::<u8>(),
                    (MATERIAL_WIDTH * MATERIAL_HEIGHT * 4) as usize,
                );
                let mut pixels = source.to_vec();
                tint_material(&mut pixels, dark);
                pixels
            });
            SelectObject(dc, saved);
            let _ = DeleteObject(bmp);
            pixels
        } else {
            None
        };
    let _ = DeleteDC(dc);
    ReleaseDC(None, screen);
    result
}

fn current() -> Option<std::rc::Rc<Panel>> {
    STATE.with_borrow(Clone::clone)
}

thread_local! {
    static STATE: RefCell<Option<std::rc::Rc<Panel>>> = RefCell::default();
}

impl Panel {
    fn selected(&self) -> [Vec<&'static str>; 2] {
        let key = super::chave_indicador(self.tab);
        [
            super::linhas_indicador(key, self.tab, true),
            super::linhas_indicador(key, self.tab, false),
        ]
    }

    fn selected_row(&self) -> Vec<&'static str> {
        super::linhas_indicador(
            super::chave_indicador(self.tab),
            self.tab,
            self.config_row.get() == 0,
        )
    }

    fn checked(&self, id: usize) -> bool {
        match id {
            TOP_ROW | BOTTOM_ROW => id == TOP_ROW + self.config_row.get(),
            FIRST_METRIC.. => self
                .metrics()
                .nth(id - FIRST_METRIC)
                .is_some_and(|(metric, _)| self.selected_row().contains(&metric)),
            _ => false,
        }
    }

    fn checkable(id: usize) -> bool {
        matches!(id, TOP_ROW | BOTTOM_ROW | FIRST_METRIC..)
    }

    fn metrics(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        let grouped = self.menu_layout().grade();
        super::opcoes_linha(self.tab)
            .iter()
            .copied()
            .filter(move |(id, _)| *id != "nenhum" && (!grouped || *id != "nome"))
    }

    fn control_ids(&self) -> impl Iterator<Item = usize> {
        let max_metrics = super::opcoes_linha(self.tab).len();
        (OPEN_MONITOR..=LAYOUT).chain(FIRST_METRIC..FIRST_METRIC + max_metrics)
    }

    fn click_key(&self) -> String {
        format!("{}_clique", super::chave_indicador(self.tab))
    }

    fn launch_direct(&self) -> bool {
        shell::setting(&self.click_key(), "painel") == "monitor"
    }

    fn control_name(&self, id: usize) -> String {
        match id {
            OPEN_MONITOR => label(
                "Abrir o Monitor de Atividade",
                "Open Activity Monitor",
                "Ouvrir le Moniteur d’activité",
            ),
            CONFIG => {
                if self.config.get() {
                    label("Voltar", "Back", "Retour")
                } else {
                    label("Personalizar", "Customize", "Personnaliser")
                }
            }
            SELECT_DISK => self.disk_name(),
            LAYOUT => format!(
                "{}, {}",
                label(
                    "Layout na barra",
                    "Menu bar layout",
                    "Disposition dans la barre"
                ),
                layout_name(self.menu_layout())
            ),
            CLICK_BEHAVIOR => {
                if self.launch_direct() {
                    label(
                        "Clique: abrir o Monitor",
                        "Click: open Activity Monitor",
                        "Clic : ouvrir le Moniteur",
                    )
                } else {
                    label(
                        "Clique: mostrar detalhes",
                        "Click: show details",
                        "Clic : afficher les détails",
                    )
                }
            }
            REORDER => label("Inverter as linhas", "Swap rows", "Inverser les lignes"),
            TOP_ROW | BOTTOM_ROW => {
                let index = id - TOP_ROW;
                let name = row_name(index);
                if self.menu_layout().grade() {
                    format!("{name} ({}/2)", self.selected()[index].len())
                } else {
                    name
                }
            }
            _ => self
                .metrics()
                .nth(id.saturating_sub(FIRST_METRIC))
                .map_or_else(String::new, |(metric, key)| {
                    let key = metric_name(self.tab, metric, key);
                    let row = row_name(self.config_row.get()).to_lowercase();
                    if let Some(position) = self
                        .selected_row()
                        .iter()
                        .position(|choice| *choice == metric)
                    {
                        format!(
                            "{key}, {row}, {} {}",
                            label("posição", "position", "position"),
                            position + 1
                        )
                    } else if self.row_full() {
                        format!(
                            "{key}, {row}, {}",
                            label("linha cheia", "row full", "ligne pleine")
                        )
                    } else {
                        format!("{key}, {row}")
                    }
                }),
        }
    }

    fn paint_material(&self, paint: &mut Paint<'_>, left: f32, top: f32) {
        paint.clear(self.background());
        if let Some(texture) = self.material.as_ref() {
            let sx = MATERIAL_WIDTH as f32 / self.width;
            let sy = MATERIAL_HEIGHT as f32 / (self.height + NOTCH);
            paint.bitmap(
                MATERIAL_WIDTH as u32,
                MATERIAL_HEIGHT as u32,
                texture,
                rf(
                    left * sx,
                    top * sy,
                    (left + paint.width) * sx,
                    (top + paint.height) * sy,
                ),
            );
        }
    }

    fn visual_control(&self, id: usize) -> [f32; 4] {
        let left = 21.0;
        let width = self.width - left - 18.0;
        let is_multiseries = matches!(self.tab, MonitorTab::Disk | MonitorTab::Network);
        match id {
            CONFIG if self.tab == MonitorTab::Disk && !self.config.get() => {
                [self.width - 191.0, 25.0, 26.0, 30.0]
            }
            CONFIG => [self.width - 48.0, 25.0, 30.0, 30.0],
            OPEN_MONITOR => {
                let footer = if is_multiseries { 53.0 } else { 46.0 };
                [left, self.height - footer + 2.0, width, footer - 6.0]
            }
            SELECT_DISK => [self.width - 160.0, 23.0, 142.0, 34.0],
            LAYOUT => [left + width * 0.52, 91.0, width * 0.48, 30.0],
            TOP_ROW | BOTTOM_ROW => {
                let half = (width - 4.0) / 2.0;
                [
                    left + (id - TOP_ROW) as f32 * (half + 4.0),
                    148.0,
                    half,
                    31.0,
                ]
            }
            REORDER => [left, self.height - 78.0, width, 27.0],
            CLICK_BEHAVIOR => [left, self.height - 41.0, width, 28.0],
            _ => [
                left,
                186.0 + id.saturating_sub(FIRST_METRIC) as f32 * 33.0,
                width,
                33.0,
            ],
        }
    }

    fn control(&self, item: &DRAWITEMSTRUCT) {
        let id = item.CtlID as usize;
        let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
        let focused = item.itemState.0 & ODS_FOCUS.0 != 0;
        capture_paint::draw_with_fonts(item.hDC, item.rcItem, self.scale, &self.font, self.display_font, |paint| {
            let (w, h) = (paint.width, paint.height);
            let [x, y, _, _] = self.visual_control(id);
            self.paint_material(paint, x, y + self.top());
            let bounds = rf(0.0, 0.0, w, h);
            if pressed || matches!(id, CLICK_BEHAVIOR | REORDER | LAYOUT) {
                paint.box_fill(bounds, 8.0, self.fill());
            }
            if id == SELECT_DISK {
                let pill = rf(0.7, 0.7, w - 0.7, h - 0.7);
                paint.box_fill(pill, 10.0, self.color([235, 231, 225], [56, 65, 80]));
                paint.frame(pill, 10.0, self.edge(), 1.0);
            }
            if id == CONFIG {
                paint.icon(
                    if self.config.get() {
                        "\u{E72B}"
                    } else {
                        "\u{E713}"
                    },
                    bounds,
                    15.0,
                    self.ink(),
                );
            } else if matches!(id, TOP_ROW | BOTTOM_ROW) {
                let active = self.checked(id);
                let pill = rf(0.7, 0.7, w - 0.7, h - 0.7);
                paint.box_fill(
                    pill,
                    8.0,
                    if active {
                        self.color([223, 236, 251], [45, 70, 99])
                    } else {
                        self.fill()
                    },
                );
                if active {
                    paint.frame(pill, 8.0, self.blue(), 1.0);
                }
                paint.label(
                    &self.control_name(id),
                    rf(6.0, 0.0, w - 6.0, h),
                    13.0,
                    if active { SEMIBOLD } else { NORMAL },
                    self.ink(),
                    CENTER,
                );
            } else if id >= FIRST_METRIC {
                if let Some((metric, key)) = self.metrics().nth(id - FIRST_METRIC) {
                    let order = self
                        .selected_row()
                        .iter()
                        .position(|value| *value == metric);
                    let unavailable = order.is_none() && self.row_full();
                    let x = w - 39.0;
                    let cy = h / 2.0;
                    paint.box_fill(
                        rf(x, cy - 8.0, w - 4.0, cy + 8.0),
                        8.0,
                        if order.is_some() {
                            self.blue()
                        } else {
                            self.edge()
                        },
                    );
                    paint.ellipse(
                        if order.is_some() { w - 12.0 } else { x + 8.0 },
                        cy,
                        6.0,
                        colorref(255, 255, 255),
                        None,
                    );
                    paint.label(
                        &metric_name(self.tab, metric, key),
                        rf(3.0, 0.0, x - 27.0, h),
                        13.0,
                        NORMAL,
                        if unavailable {
                            self.muted()
                        } else {
                            self.ink()
                        },
                        LEFT,
                    );
                    if let Some(order) = order {
                        paint.label(
                            &(order + 1).to_string(),
                            rf(x - 24.0, 0.0, x - 9.0, h),
                            11.0,
                            SEMIBOLD,
                            self.muted(),
                            CENTER,
                        );
                    }
                }
            } else {
                let text = self.control_name(id);
                match id {
                    OPEN_MONITOR => {
                        let cy = h / 2.0;
                        let ink = self.ink();
                        paint.frame(rf(4.0, cy - 8.5, 27.0, cy + 8.5), 3.4, ink, 1.45);
                        stroke(
                            paint,
                            7.0,
                            cy,
                            &[
                                (0.0, 1.0),
                                (4.0, 1.0),
                                (6.0, -5.0),
                                (8.5, 5.0),
                                (11.0, -1.0),
                                (13.0, 1.0),
                                (16.5, 1.0),
                            ],
                            ink,
                            1.25,
                        );
                        let text_left = if self.tab == MonitorTab::Disk {
                            49.0
                        } else {
                            44.0
                        };
                        paint.label(
                            &text,
                            rf(text_left, 0.0, w - 19.0, h),
                            16.5,
                            NORMAL,
                            ink,
                            LEFT,
                        );
                        stroke(
                            paint,
                            w - 11.0,
                            cy,
                            &[(0.0, -6.0), (6.0, 0.0), (0.0, 6.0)],
                            ink,
                            1.4,
                        );
                    }
                    SELECT_DISK => {
                        paint.label(
                            &text,
                            rf(8.0, 0.0, w - 19.0, h),
                            14.0,
                            MEDIUM,
                            self.ink(),
                            LEFT,
                        );
                        stroke(
                            paint,
                            w - 18.0,
                            h / 2.0,
                            &[(0.0, -2.0), (4.5, 2.5), (9.0, -2.0)],
                            self.ink(),
                            1.5,
                        );
                    }
                    CLICK_BEHAVIOR | LAYOUT => {
                        let text = if id == LAYOUT {
                            layout_name(self.menu_layout())
                        } else {
                            text
                        };
                        paint.label(
                            &text,
                            rf(7.0, 0.0, w - 25.0, h),
                            13.0,
                            NORMAL,
                            self.ink(),
                            LEFT,
                        );
                        paint.icon("\u{E70D}", rf(w - 22.0, 0.0, w - 3.0, h), 10.0, self.ink());
                    }
                    _ => paint.label(
                        &text,
                        rf(5.0, 0.0, w - 5.0, h),
                        12.0,
                        NORMAL,
                        self.ink(),
                        CENTER,
                    ),
                }
            }
            if focused {
                paint.frame(rf(0.8, 0.8, w - 0.8, h - 0.8), 7.0, self.blue(), 1.15);
            }
        });
    }

    unsafe fn add_control(&self, hwnd: HWND, id: usize) {
        let [x, y, w, h] = self.visual_control(id);
        let style = match id {
            TOP_ROW | BOTTOM_ROW => BS_RADIOBUTTON,
            FIRST_METRIC.. => BS_CHECKBOX,
            _ => BS_OWNERDRAW,
        };
        if let Ok(button) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            pc(&wz(&self.control_name(id))),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(style as u32),
            self.px(x),
            self.px(y + self.top()),
            self.px(w),
            self.px(h),
            hwnd,
            HMENU(id as *mut c_void),
            shell::inst(),
            None,
        ) {
            let _ = SetWindowSubclass(button, Some(control_proc), 1, id);
            if Self::checkable(id) {
                let check = if self.checked(id) {
                    BST_CHECKED
                } else {
                    BST_UNCHECKED
                };
                SendMessageW(button, BM_SETCHECK, WPARAM(check.0 as usize), LPARAM(0));
            }
        }
    }

    unsafe fn layout(&self, hwnd: HWND) {
        self.add_control(hwnd, CONFIG);
        if self.config.get() {
            self.add_control(hwnd, LAYOUT);
            self.add_control(hwnd, TOP_ROW);
            self.add_control(hwnd, BOTTOM_ROW);
            for (i, _) in self.metrics().enumerate() {
                self.add_control(hwnd, FIRST_METRIC + i);
            }
            if self.selected().iter().any(|row| !row.is_empty()) {
                self.add_control(hwnd, REORDER);
            }
            self.add_control(hwnd, CLICK_BEHAVIOR);
        } else {
            if self.tab == MonitorTab::Disk {
                self.add_control(hwnd, SELECT_DISK);
            }
            self.add_control(hwnd, OPEN_MONITOR);
        }
    }

    unsafe fn rebuild(&self, hwnd: HWND, focus: usize) {
        for id in self.control_ids() {
            if let Ok(control) = GetDlgItem(hwnd, id as i32) {
                let _ = DestroyWindow(control);
            }
        }
        self.layout(hwnd);
        if let Ok(control) =
            GetDlgItem(hwnd, focus as i32).or_else(|_| GetDlgItem(hwnd, CONFIG as i32))
        {
            let _ = SetFocus(control);
        }
        let _ = InvalidateRect(hwnd, None, false);
    }

    unsafe fn choose(&self, hwnd: HWND, id: usize, options: &[(String, bool)]) -> Option<usize> {
        let owner = GetDlgItem(hwnd, id as i32).ok()?;
        let menu = CreatePopupMenu().ok()?;
        for (i, (name, checked)) in options.iter().enumerate() {
            let flags = MF_STRING | if *checked { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, flags, i + 1, pc(&wz(name)));
        }
        let mut rect = RECT::default();
        let _ = GetWindowRect(owner, &mut rect);
        self.in_menu.set(true);
        let result = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY,
            rect.left,
            rect.bottom,
            0,
            hwnd,
            None,
        );
        self.in_menu.set(false);
        let _ = DestroyMenu(menu);
        (result.0 as usize)
            .checked_sub(1)
            .filter(|i| *i < options.len())
    }

    unsafe fn on_command(&self, hwnd: HWND, id: usize) {
        match id {
            OPEN_MONITOR => {
                fechar();
                shell::open_monitor_tab(self.tab);
            }
            CONFIG => {
                self.config.set(!self.config.get());
                self.rebuild(hwnd, CONFIG);
            }
            SELECT_DISK => {
                let names: Vec<_> = SAMPLES.with_borrow(|history| {
                    history
                        .back()
                        .map(|(_, d)| d.discos.iter().map(|disk| disk.nome.clone()).collect())
                        .unwrap_or_default()
                });
                let selected = self.disk.borrow().clone();
                let mut options = vec![(
                    label("Todos os discos", "All disks", "Tous les disques"),
                    selected.is_none(),
                )];
                options.extend(
                    names
                        .iter()
                        .map(|name| (name.clone(), selected.as_ref() == Some(name))),
                );
                if let Some(index) = self.choose(hwnd, id, &options) {
                    *self.disk.borrow_mut() =
                        index.checked_sub(1).and_then(|i| names.get(i).cloned());
                    if let Ok(button) = GetDlgItem(hwnd, id as i32) {
                        let _ = SetWindowTextW(button, pc(&wz(&self.control_name(id))));
                        let _ = InvalidateRect(button, None, false);
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            CLICK_BEHAVIOR => {
                let options = [
                    (
                        label("Mostrar detalhes", "Show details", "Afficher les détails"),
                        !self.launch_direct(),
                    ),
                    (
                        label(
                            "Abrir o Monitor de Atividade",
                            "Open Activity Monitor",
                            "Ouvrir le Moniteur d’activité",
                        ),
                        self.launch_direct(),
                    ),
                ];
                if let Some(index) = self.choose(hwnd, id, &options) {
                    shell::set_setting(&self.click_key(), ["painel", "monitor"][index]);
                    self.rebuild(hwnd, id);
                }
            }
            LAYOUT => {
                let current = self.menu_layout();
                let options = LayoutIndicador::OPCOES
                    .map(|(layout, _, _)| (layout_name(layout), layout == current));
                if let Some(index) = self.choose(hwnd, id, &options) {
                    super::set_layout_indicador(self.tab, LayoutIndicador::OPCOES[index].0);
                    self.rebuild(hwnd, id);
                }
            }
            TOP_ROW | BOTTOM_ROW => {
                self.config_row.set(id - TOP_ROW);
                self.rebuild(hwnd, id);
            }
            REORDER => {
                let [first, second] = self.selected();
                super::set_linhas_indicador(self.tab, &[(true, &second), (false, &first)]);
                self.rebuild(hwnd, id);
            }
            FIRST_METRIC.. => {
                if let Some((metric, _)) = self.metrics().nth(id - FIRST_METRIC) {
                    if !self.row_full() || self.checked(id) {
                        super::toggle_linha_indicador(self.tab, self.config_row.get() == 0, metric);
                        self.rebuild(hwnd, id);
                    }
                }
            }
            _ => {}
        }
    }
}

fn metric_name(tab: MonitorTab, id: &str, fallback: &str) -> String {
    match id {
        "nome" => label("Nome", "Name", "Nom"),
        "uso" if tab == MonitorTab::Disk => {
            label("Espaço ocupado", "Disk space used", "Espace occupé")
        }
        "uso" => label("Utilização", "Usage", "Utilisation"),
        "vram" => label("Memória de vídeo", "Video memory", "Mémoire vidéo"),
        "temperatura" => label("Temperatura", "Temperature", "Température"),
        "clock" => label("Frequência", "Frequency", "Fréquence"),
        "leitura" => label("Leitura", "Read", "Lecture"),
        "escrita" => label("Escrita", "Write", "Écriture"),
        "usada" => label("Memória utilizada", "Memory used", "Mémoire utilisée"),
        "disponivel" => label(
            "Memória disponível",
            "Available memory",
            "Mémoire disponible",
        ),
        "atividade" => label("Atividade do disco", "Active time", "Temps actif"),
        "total" => label("Memória total", "Total memory", "Mémoire totale"),
        "download" => label("Recepção", "Download", "Réception"),
        "upload" => label("Envio", "Upload", "Envoi"),
        "energia" => label("Impacto energético", "Energy impact", "Impact énergétique"),
        _ => comum::tr(fallback),
    }
}

unsafe extern "system" fn control_proc(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    id: usize,
) -> LRESULT {
    if message == WM_PAINT && Panel::checkable(id) {
        if let Some(state) = current() {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut paint);
            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            let flags = SendMessageW(hwnd, BM_GETSTATE, WPARAM(0), LPARAM(0)).0 as u32;
            state.control(&DRAWITEMSTRUCT {
                hDC: dc,
                CtlID: id as u32,
                rcItem: rect,
                itemState: ODS_FLAGS(
                    (if flags & BST_PUSHED != 0 {
                        ODS_SELECTED.0
                    } else {
                        0
                    }) | (if flags & BST_FOCUS != 0 {
                        ODS_FOCUS.0
                    } else {
                        0
                    }),
                ),
                ..Default::default()
            });
            let _ = EndPaint(hwnd, &paint);
            return LRESULT(0);
        }
    }
    if message == WM_GETDLGCODE {
        return LRESULT((DLGC_WANTTAB | DLGC_WANTALLKEYS) as isize);
    }
    if message == WM_KEYDOWN {
        if wp.0 == VK_ESCAPE.0 as usize {
            fechar();
            return LRESULT(0);
        }
        if wp.0 == VK_TAB.0 as usize {
            let parent = GetParent(hwnd).unwrap_or_default();
            if let Ok(next) = GetNextDlgTabItem(parent, hwnd, GetKeyState(VK_SHIFT.0 as i32) < 0) {
                let _ = SetFocus(next);
            }
            return LRESULT(0);
        }
        if matches!(id, TOP_ROW | BOTTOM_ROW)
            && matches!(VIRTUAL_KEY(wp.0 as u16), VK_LEFT | VK_RIGHT)
        {
            let other = if id == TOP_ROW { BOTTOM_ROW } else { TOP_ROW };
            if let Ok(parent) = GetParent(hwnd) {
                if let Ok(next) = GetDlgItem(parent, other as i32) {
                    SendMessageW(next, BM_CLICK, WPARAM(0), LPARAM(0));
                }
            }
            return LRESULT(0);
        }
        if wp.0 == VK_RETURN.0 as usize {
            SendMessageW(hwnd, BM_CLICK, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
    }
    DefSubclassProc(hwnd, message, wp, lp)
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(state) = current() else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT | WM_PRINT | WM_PRINTCLIENT => {
            let mut paint = PAINTSTRUCT::default();
            let printing = msg != WM_PAINT;
            let dc = if printing {
                HDC(wp.0 as *mut _)
            } else {
                BeginPaint(hwnd, &mut paint)
            };
            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            state.draw(dc, rect);
            if !printing {
                let _ = EndPaint(hwnd, &paint);
            } else if msg == WM_PRINT {
                for id in state.control_ids() {
                    if GetDlgItem(hwnd, id as i32).is_ok() {
                        let [x, y, w, h] = state.visual_control(id);
                        let (x, y) = (state.px(x), state.px(y + state.top()));
                        state.control(&DRAWITEMSTRUCT {
                            hDC: dc,
                            CtlID: id as u32,
                            rcItem: RECT {
                                left: x,
                                top: y,
                                right: x + state.px(w),
                                bottom: y + state.px(h),
                            },
                            ..Default::default()
                        });
                    }
                }
                return LRESULT(1);
            }
        }
        WM_DRAWITEM => {
            if let Some(item) = (lp.0 as *const DRAWITEMSTRUCT).as_ref() {
                state.control(item);
            }
            return LRESULT(1);
        }
        WM_COMMAND => state.on_command(hwnd, wp.0 & 0xffff),
        WM_ACTIVATE if wp.0 & 0xffff == WA_INACTIVE as usize && !state.in_menu.get() => {
            // The bar itself owns the widget click and can toggle the particular panel.
            if HWND(lp.0 as *mut _) != state.owner {
                fechar();
            }
        }
        WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize => fechar(),
        WM_KEYDOWN if wp.0 == VK_TAB.0 as usize => {
            if let Ok(button) = GetDlgItem(hwnd, CONFIG as i32) {
                let _ = SetFocus(button);
            }
        }
        WM_CLOSE => fechar(),
        WM_NCDESTROY => {
            if WINDOW.get() == hwnd {
                SHADOW.with_borrow_mut(crate::sombras::PanelShadow::hide);
                WINDOW.set(HWND::default());
                STATE.with_borrow_mut(|state| *state = None);
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

pub(super) fn aberto() -> bool {
    WINDOW.get() != HWND::default()
}

pub(super) fn aberto_em(owner: HWND, tab: MonitorTab) -> bool {
    aberto() && current().is_some_and(|p| p.owner == owner && p.tab == tab)
}

pub(super) fn fechar() {
    let hwnd = WINDOW.replace(HWND::default());
    if hwnd != HWND::default() {
        SHADOW.with_borrow_mut(crate::sombras::PanelShadow::hide);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        STATE.with_borrow_mut(|state| *state = None);
    }
}

pub(super) fn atualizar(sample: &Detalhes) {
    let now = Instant::now();
    SAMPLES.with_borrow_mut(|samples| {
        samples.push_back((now, sample.clone()));
        while samples
            .front()
            .is_some_and(|(t, _)| now.duration_since(*t) > HISTORY)
        {
            samples.pop_front();
        }
    });
    let hwnd = WINDOW.get();
    if hwnd != HWND::default() {
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

pub(super) fn abrir(owner: HWND, anchor: RECT, tab: MonitorTab, above: bool, sample: &Detalhes) {
    if aberto_em(owner, tab) {
        fechar();
        return;
    }
    fechar();
    atualizar(sample);
    unsafe {
        let instance = shell::inst();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        });
        let point = POINT {
            x: (anchor.left + anchor.right) / 2,
            y: if above { anchor.top } else { anchor.bottom },
        };
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        let (width, height) = dimensions(tab);
        let area = info.rcMonitor;
        let room = if above {
            point.y - area.top
        } else {
            area.bottom - point.y
        };
        let scale = ui::scale(owner)
            .min(((room - 5) as f32 / (height + NOTCH)).max(0.5))
            .min(((area.right - area.left - 10) as f32 / width).max(0.5));
        let px = |n: f32| (n * scale).round() as i32;
        let (w, h) = (px(width), px(height + NOTCH));
        let anchor_offset = match tab {
            MonitorTab::Gpu => px(179.0),
            MonitorTab::Disk => px(281.0),
            _ => w / 2,
        };
        let x =
            (point.x - anchor_offset).clamp(area.left + 5, (area.right - w - 5).max(area.left + 5));
        let y = if above { point.y - h - 3 } else { point.y + 3 };
        let state = std::rc::Rc::new(Panel {
            owner,
            tab,
            scale,
            width,
            height,
            above,
            dark: ui::dark(),
            font: ui::family(),
            display_font: (!comum::semaforo::leopard() && comum::app2d::has_font("SF Pro Display"))
                .then_some(("SF Pro Display", 20.0)),
            notch_x: ((point.x - x) as f32 / scale).clamp(23.0, width - 23.0),
            config: Cell::new(false),
            config_row: Cell::new(0),
            in_menu: Cell::new(false),
            disk: RefCell::new(None),
            material: material(x, y, w, h, ui::dark()),
        });
        STATE.with_borrow_mut(|slot| *slot = Some(state.clone()));
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_CONTROLPARENT,
            CLASS,
            pc(&wz(&name(tab))),
            WS_POPUP | WS_CLIPCHILDREN,
            x,
            y,
            w,
            h,
            owner,
            None,
            instance,
            None,
        );
        let Ok(hwnd) = window else {
            STATE.with_borrow_mut(|slot| *slot = None);
            return;
        };
        WINDOW.set(hwnd);
        let outline: Vec<_> = state
            .outline()
            .map(|(x, y)| POINT { x: px(x), y: px(y) })
            .collect();
        let region = CreatePolygonRgn(&outline, WINDING);
        if SetWindowRgn(hwnd, region, true) == 0 {
            let _ = DeleteObject(region);
        }
        state.layout(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        SHADOW.with_borrow_mut(|shadow| {
            let top = state.top() * scale;
            let body = rf(0.0, top, w as f32, top + height * scale);
            shadow.show(
                hwnd,
                &[(body, CORNER_RADIUS * scale)],
                scale,
                if state.dark { 0.78 } else { 0.68 },
            );
        });
        let _ = SetForegroundWindow(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::medidores_amostras::Disco;
    use comum::windows::Win32::System::Com::CoUninitialize;

    const FIXTURE_SCALE: f32 = 1.5;
    const DEVICE: &str = "EVO 970 (E:)";
    thread_local! {
        static USE_FIXTURE_MATERIAL: Cell<bool> = const { Cell::new(false) };
    }

    fn wallpaper(x: f32, y: f32, dark: bool) -> [u8; 4] {
        // Curved folds give the material broad color variation and narrow highlights.
        let curve = y + 0.78 * x + 0.16 * (x * 3.1 - y).sin();
        let fold = (curve * 12.0).sin().max(0.0).powi(3);
        let rim = (curve * 12.0 - 0.49).sin().max(0.0).powi(32);
        let wash = (2.1 * x - 1.8 * y).cos() * 0.5 + 0.5;
        let channels = if dark {
            [14.0 + 7.0 * wash, 22.0 + 9.0 * wash, 37.0 + 12.0 * wash]
        } else {
            [
                203.0 + 26.0 * wash,
                160.0 + 46.0 * wash,
                106.0 + 60.0 * wash,
            ]
        };
        let highlight = if dark {
            [15.0, 29.0, 45.0]
        } else {
            [25.0, 42.0, 73.0]
        };
        let rgb = std::array::from_fn::<_, 3, _>(|i| {
            (channels[i] + highlight[i] * (0.66 * fold + 0.34 * rim)).clamp(0.0, 255.0) as u8
        });
        [rgb[2], rgb[1], rgb[0], 255]
    }

    pub(super) fn fixture_material(dark: bool) -> Option<Vec<u8>> {
        if !USE_FIXTURE_MATERIAL.get() {
            return None;
        }
        let mut pixels = Vec::new();
        for y in 0..MATERIAL_HEIGHT {
            for x in 0..MATERIAL_WIDTH {
                let mut filtered = [0_u32; 4];
                for dy in [0.125, 0.375, 0.625, 0.875] {
                    for dx in [0.125, 0.375, 0.625, 0.875] {
                        let source = wallpaper(
                            (x as f32 + dx) / MATERIAL_WIDTH as f32,
                            (y as f32 + dy) / MATERIAL_HEIGHT as f32,
                            dark,
                        );
                        for (sum, value) in filtered.iter_mut().zip(source) {
                            *sum += u32::from(value);
                        }
                    }
                }
                pixels.extend(filtered.map(|sum| (sum / 16) as u8));
            }
        }
        tint_material(&mut pixels, dark);
        Some(pixels)
    }

    fn save_fixture(out: &std::path::Path, width: usize, height: usize, panel: &[u8], dark: bool) {
        const MARGIN: usize = 32;
        let (outer_w, outer_h) = (width + MARGIN * 2, height + MARGIN * 2);
        let mut pixels = Vec::with_capacity(outer_w * outer_h * 4);
        for y in 0..outer_h {
            for x in 0..outer_w {
                let inner_x = x as isize - MARGIN as isize;
                let inner_y = y as isize - MARGIN as isize;
                if (0..width as isize).contains(&inner_x) && (0..height as isize).contains(&inner_y)
                {
                    let offset = (inner_y as usize * width + inner_x as usize) * 4;
                    if panel[offset + 3] == 255 {
                        pixels.extend_from_slice(&panel[offset..offset + 4]);
                        continue;
                    }
                }
                pixels.extend_from_slice(&wallpaper(
                    (inner_x as f32 + 0.5) / width as f32,
                    (inner_y as f32 + 0.5) / height as f32,
                    dark,
                ));
            }
        }
        assert!(crate::apps::save_png(
            &out.to_string_lossy(),
            outer_w as u32,
            outer_h as u32,
            &pixels
        ));
    }

    fn disk(read: f64, write: f64) -> Disco {
        Disco {
            nome: DEVICE.into(),
            leitura: Some(read * 1e6),
            escrita: Some(write * 1e6),
            atividade: Some(37.0),
            latencia: Some(1.8),
            ..Default::default()
        }
    }

    fn reading_at(profile: &[f64], second: usize, jitter: f64) -> f64 {
        let at = second as f64 * (profile.len() - 1) as f64 / 60.0;
        let start = at.floor() as usize;
        let wobble = ((second * 17 % 29) as f64 / 28.0 * 2.0 - 1.0) * jitter;
        profile[start] + (profile[start + 1] - profile[start]) * at.fract() + wobble
    }

    fn history(sample: &Detalhes) {
        let now = Instant::now();
        SAMPLES.with_borrow_mut(|history| {
            history.clear();
            for second in 0..60 {
                let mut sample = sample.clone();
                sample.gpu = Some(reading_at(
                    &[
                        48.0, 49.0, 44.0, 57.0, 60.0, 70.0, 57.0, 54.0, 63.0, 83.0, 71.0, 50.0,
                        62.0, 64.0, 64.0,
                    ],
                    second,
                    6.0,
                ));
                let read = reading_at(
                    &[
                        82.0, 126.0, 102.0, 151.0, 163.0, 144.0, 168.0, 145.0, 137.0, 160.0, 228.0,
                        192.0, 135.0, 171.0, 192.0, 186.0,
                    ],
                    second,
                    12.0,
                );
                let write = reading_at(
                    &[
                        43.0, 48.0, 44.0, 53.0, 60.0, 51.0, 48.0, 65.0, 53.0, 72.0, 59.0, 72.0,
                        69.0, 78.0, 82.0,
                    ],
                    second,
                    9.0,
                );
                sample.disco_leitura = Some(read * 1e6);
                sample.disco_escrita = Some(write * 1e6);
                sample.discos = vec![disk(read, write)];
                // Leave room for the fresh reading appended by abrir().
                let age = Duration::from_millis(59_900 - second as u64 * 1_000);
                history.push_back((now - age, sample));
            }
        });
    }

    unsafe fn click(id: usize) {
        let hwnd = WINDOW.get();
        let button = GetDlgItem(hwnd, id as i32).unwrap();
        SendMessageW(hwnd, WM_COMMAND, WPARAM(id), LPARAM(button.0 as isize));
    }

    fn metric(which: &str) -> usize {
        FIRST_METRIC
            + current()
                .unwrap()
                .metrics()
                .position(|(id, _)| id == which)
                .unwrap_or_else(|| panic!("missing metric {which}"))
    }

    unsafe fn assert_checked(which: &str, checked: bool) {
        let button = GetDlgItem(WINDOW.get(), metric(which) as i32).unwrap();
        let expected = if checked { BST_CHECKED } else { BST_UNCHECKED };
        assert_eq!(
            SendMessageW(button, BM_GETCHECK, WPARAM(0), LPARAM(0)).0,
            expected.0 as isize,
            "{which} checkbox"
        );
    }

    unsafe fn assert_metric_name(which: &str, expected_suffix: &str) {
        let button = GetDlgItem(WINDOW.get(), metric(which) as i32).unwrap();
        let mut title = [0; 128];
        let count = GetWindowTextW(button, &mut title) as usize;
        let name = String::from_utf16_lossy(&title[..count]);
        assert!(name.ends_with(expected_suffix), "{name:?}");
    }

    fn assert_rows(top: &[&str], bottom: &[&str]) {
        let selected = current().unwrap().selected();
        assert_eq!(selected[0], top);
        assert_eq!(selected[1], bottom);
    }

    unsafe fn render(out: &std::path::Path) -> Vec<u8> {
        let hwnd = WINDOW.get();
        let mut rect = RECT::default();
        GetClientRect(hwnd, &mut rect).unwrap();
        let (width, height) = (rect.right, rect.bottom);
        let state = current().unwrap();
        assert_eq!(state.scale, FIXTURE_SCALE);
        assert!(state.material.is_some());
        assert_eq!(width, (state.width * FIXTURE_SCALE).round() as i32);
        assert_eq!(
            height,
            ((state.height + NOTCH) * FIXTURE_SCALE).round() as i32
        );
        let memory = CreateCompatibleDC(None);
        let mut bits = std::ptr::null_mut();
        let image = CreateDIBSection(
            memory,
            &BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            },
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )
        .unwrap();
        let old = SelectObject(memory, image);
        assert_eq!(
            SendMessageW(hwnd, WM_PRINT, WPARAM(memory.0 as usize), LPARAM(0)).0,
            1
        );
        let _ = GdiFlush();
        let region = CreateRectRgn(0, 0, 0, 0);
        GetWindowRgn(hwnd, region);
        let px =
            std::slice::from_raw_parts_mut(bits.cast::<u8>(), width as usize * height as usize * 4);
        for (i, pixel) in px.chunks_exact_mut(4).enumerate() {
            if PtInRegion(region, i as i32 % width, i as i32 / width).as_bool() {
                pixel[3] = 255;
            } else {
                pixel.fill(0);
            }
        }
        let result = px.to_vec();
        assert!(px
            .chunks_exact(4)
            .any(|p| p[3] == 255 && p[..3] != [0, 0, 0]));
        if !out.as_os_str().is_empty() {
            save_fixture(out, width as usize, height as usize, px, state.dark);
        }
        let _ = DeleteObject(region);
        SelectObject(memory, old);
        let _ = DeleteObject(image);
        let _ = DeleteDC(memory);
        result
    }

    #[test]
    fn native_gpu_switches_persist_and_keep_detailed_readings() {
        let isolation = "WACOS_PERF_PANEL_TEST_PROCESS";
        if std::env::var_os(isolation).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "menubar::medidores_painel::tests::native_gpu_switches_persist_and_keep_detailed_readings", "--nocapture"])
                .env(isolation, "1")
                .status().unwrap();
            assert!(status.success());
            return;
        }
        let output = std::env::var_os("WACOS_PERF_PANEL_FIXTURES").map(std::path::PathBuf::from);
        if let Some(dir) = &output {
            std::fs::create_dir_all(dir).unwrap();
        }
        let path = |name| {
            output
                .as_ref()
                .map_or_else(std::path::PathBuf::new, |dir| dir.join(name))
        };
        unsafe {
            shell::set_foto();
            assert!(ui::init());
            ui::foto_begin(1, 1, FIXTURE_SCALE).unwrap();
            USE_FIXTURE_MATERIAL.set(true);
            shell::settings_foto(&[
                ("tema", "claro"),
                ("barra_gpu_layout", "livre"),
                ("barra_gpu_linha_superior", "nome"),
                ("barra_gpu_linha_inferior", "uso"),
                ("barra_memoria_layout", "livre"),
                ("barra_memoria_linha_superior", "nome"),
                ("barra_memoria_linha_inferior", "uso"),
                ("liquid_glass", "1"),
                ("golden_gate", "1"),
                ("temperatura", "celsius"),
            ]);
            comum::idioma::set(comum::idioma::FR);
            let owner = HWND::default();
            let anchor = RECT {
                left: 570,
                top: 0,
                right: 620,
                bottom: 26,
            };
            let mut sample = Detalhes {
                gpu: Some(64.0),
                gpu_nome: Some("NVIDIA GeForce RTX".into()),
                temperatura: Some(68.0),
                gpu_clock: Some(2400.0),
                vram_usada: Some(7_200_000_000),
                vram_total: Some(12_000_000_000),
                memoria: Some(42.0),
                memoria_usada: Some(13_440_000_000),
                memoria_total: Some(32_000_000_000),
                memoria_disponivel: Some(18_560_000_000),
                ..Default::default()
            };
            history(&sample);
            abrir(owner, anchor, MonitorTab::Gpu, false, &sample);
            assert!(aberto_em(owner, MonitorTab::Gpu));
            let original = render(&path("performance-gpu-light.png"));
            click(CONFIG);
            click(metric("temperatura"));
            assert_checked("nome", true);
            assert_checked("temperatura", true);
            click(BOTTOM_ROW);
            assert_checked("nome", false);
            click(metric("uso"));
            click(metric("vram"));
            assert_rows(&["nome", "temperatura"], &["vram"]);
            click(REORDER);
            assert_rows(&["vram"], &["nome", "temperatura"]);
            click(REORDER);
            assert_rows(&["nome", "temperatura"], &["vram"]);
            assert_eq!(
                shell::setting("barra_gpu_linha_superior", ""),
                "nome|temperatura"
            );
            assert_eq!(shell::setting("barra_gpu_linha_inferior", ""), "vram");
            click(TOP_ROW);
            let _ = render(&path("performance-gpu-switches.png"));
            click(CONFIG);
            let refreshed = render(&path("performance-gpu-light-after.png"));
            assert!(
                original == refreshed,
                "bar settings changed the GPU details render"
            );
            fechar();
            abrir(owner, anchor, MonitorTab::Gpu, false, &sample);
            click(CONFIG);
            assert_rows(&["nome", "temperatura"], &["vram"]);
            click(TOP_ROW);
            assert_checked("nome", true);
            assert_checked("temperatura", true);
            assert_checked("vram", false);
            assert_metric_name("nome", "première ligne, position 1");
            assert_metric_name("temperatura", "première ligne, position 2");
            click(BOTTOM_ROW);
            assert_checked("nome", false);
            assert_checked("vram", true);
            assert_metric_name("vram", "deuxième ligne, position 1");
            fechar();

            history(&sample);
            abrir(owner, anchor, MonitorTab::Memory, false, &sample);
            let original = render(std::path::Path::new(""));
            click(CONFIG);
            click(TOP_ROW);
            click(metric("uso"));
            click(BOTTOM_ROW);
            click(metric("uso"));
            click(metric("usada"));
            click(metric("disponivel"));
            assert_rows(&["nome", "uso"], &["usada", "disponivel"]);
            assert_eq!(
                shell::setting("barra_memoria_linha_superior", ""),
                "nome|uso"
            );
            assert_eq!(
                shell::setting("barra_memoria_linha_inferior", ""),
                "usada|disponivel"
            );
            click(CONFIG);
            assert!(
                original == render(std::path::Path::new("")),
                "bar settings changed the RAM details render"
            );
            fechar();
            abrir(owner, anchor, MonitorTab::Memory, false, &sample);
            click(CONFIG);
            assert_rows(&["nome", "uso"], &["usada", "disponivel"]);
            click(TOP_ROW);
            assert_checked("nome", true);
            assert_checked("uso", true);
            assert_checked("usada", false);
            click(BOTTOM_ROW);
            assert_checked("usada", true);
            assert_checked("disponivel", true);
            assert_checked("uso", false);
            fechar();

            use super::super::{set_layout_indicador, set_linhas_indicador, LayoutIndicador};
            shell::set_setting("barra_memoria_modo", "curva");
            set_layout_indicador(MonitorTab::Memory, LayoutIndicador::Rotulo);
            assert_eq!(shell::setting("barra_memoria_modo", ""), "ambos");
            set_linhas_indicador(MonitorTab::Memory, &[(true, &[]), (false, &[])]);
            abrir(owner, anchor, MonitorTab::Memory, false, &sample);
            click(CONFIG);
            assert!(GetDlgItem(WINDOW.get(), LAYOUT as i32).is_ok());
            click(TOP_ROW);
            click(metric("usada"));
            click(BOTTOM_ROW);
            click(metric("total"));
            assert_rows(&["usada"], &["total"]);
            let _ = render(&path("performance-ram-label-config.png"));
            fechar();
            abrir(owner, anchor, MonitorTab::Memory, false, &sample);
            assert!(LayoutIndicador::ler("barra_memoria") == LayoutIndicador::Rotulo);
            assert_rows(&["usada"], &["total"]);
            fechar();

            set_layout_indicador(MonitorTab::Memory, LayoutIndicador::Icone);
            set_linhas_indicador(MonitorTab::Memory, &[(true, &[]), (false, &[])]);
            abrir(owner, anchor, MonitorTab::Memory, false, &sample);
            click(CONFIG);
            click(TOP_ROW);
            click(metric("usada"));
            click(metric("disponivel"));
            click(metric("uso"));
            click(BOTTOM_ROW);
            click(metric("total"));
            click(metric("uso"));
            assert_rows(&["usada", "disponivel"], &["total", "uso"]);
            let _ = render(&path("performance-ram-icon-config.png"));
            fechar();
            abrir(owner, anchor, MonitorTab::Memory, false, &sample);
            assert!(LayoutIndicador::ler("barra_memoria") == LayoutIndicador::Icone);
            assert_rows(&["usada", "disponivel"], &["total", "uso"]);
            fechar();

            set_layout_indicador(MonitorTab::Memory, LayoutIndicador::Livre);
            abrir(owner, anchor, MonitorTab::Memory, false, &sample);
            assert_rows(&["nome", "uso"], &["usada", "disponivel"]);
            fechar();
            assert!(!aberto());
            shell::set_setting("tema", "escuro");
            sample.disco_leitura = Some(186e6);
            sample.disco_escrita = Some(82e6);
            sample.disco_atividade = Some(37.0);
            sample.disco_latencia = Some(1.8);
            sample.discos = vec![disk(186.0, 82.0)];
            history(&sample);
            abrir(owner, anchor, MonitorTab::Disk, false, &sample);
            let state = current().unwrap();
            let hwnd = WINDOW.get();
            if output.is_some() {
                let _ = render(&path("performance-disk-all-dark.png"));
            }
            state.disk.replace(Some(DEVICE.into()));
            let selector = GetDlgItem(hwnd, SELECT_DISK as i32).unwrap();
            SetWindowTextW(selector, pc(&wz(&state.control_name(SELECT_DISK)))).unwrap();
            assert!(state.control_name(SELECT_DISK).contains(DEVICE));
            let _ = render(&path("performance-disk-dark.png"));
            fechar();
            capture_paint::release_resources();
            CoUninitialize();
        }
        std::process::exit(0);
    }
}
