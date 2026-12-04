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
    DWRITE_FONT_WEIGHT_NORMAL as NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD as SEMIBOLD,
};
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::UI::Controls::*;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::{pc, rf, wz};

use crate::medidores_amostras::Detalhes;
use crate::{shell, ui};

const CLASS: PCWSTR = w!("WacOSPerformancePopover");
const WIDTH: f32 = 360.0;
const NOTCH: f32 = 12.0;
const OPEN_MONITOR: usize = 1;
const CONFIG: usize = 2;
const SELECT_DISK: usize = 3;
const CLICK_BEHAVIOR: usize = 4;
const REORDER: usize = 5;
const FIRST_METRIC: usize = 10;
const HISTORY: Duration = Duration::from_secs(60);

thread_local! {
    static WINDOW: Cell<HWND> = Cell::new(HWND::default());
    static SAMPLES: RefCell<VecDeque<(Instant, Detalhes)>> = RefCell::default();
}

struct Panel {
    owner: HWND,
    tab: MonitorTab,
    scale: f32,
    height: f32,
    above: bool,
    notch_x: f32,
    dark: bool,
    config: Cell<bool>,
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

fn chrome(tab: MonitorTab) -> &'static str {
    match tab {
        MonitorTab::Cpu | MonitorTab::Gpu => "\u{E950}",
        MonitorTab::Memory => "\u{E7FC}",
        MonitorTab::Disk => "\u{EDA2}",
        MonitorTab::Network => "\u{E701}",
        MonitorTab::Energy => "\u{E945}",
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
    reading(value.map(|n| n / 1000.0), 2, " GHz")
}

fn height(tab: MonitorTab) -> f32 {
    match tab {
        MonitorTab::Gpu => 453.0,
        MonitorTab::Disk => 407.0,
        MonitorTab::Network => 440.0,
        MonitorTab::Cpu => 431.0,
        MonitorTab::Memory => 467.0,
        MonitorTab::Energy => 429.0,
    }
}

impl Panel {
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
            (18.0, y + self.top()),
            (WIDTH - 18.0, y + self.top()),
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
        self.text(paint, key, [19.0, y, 184.0, y + 28.0], 13.0, false, false);
        paint.label(
            value,
            rf(186.0, y + self.top(), WIDTH - 19.0, y + self.top() + 28.0),
            13.0,
            SEMIBOLD,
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
        let y = self.top() + 140.0;
        let height = 96.0;
        let x = 68.0;
        let right = WIDTH - 18.0;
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
        let throughput = matches!(self.tab, MonitorTab::Disk | MonitorTab::Network);
        let max = if throughput {
            let peak = data
                .iter()
                .flat_map(|(_, (a, b))| [*a, *b])
                .flatten()
                .fold(0.0, f64::max);
            let scale = 10_f64.powf(peak.max(1000.0).log10().floor());
            ((peak / scale / 4.0).ceil().max(1.0)) * scale * 4.0
        } else if self.tab == MonitorTab::Energy {
            data.iter()
                .filter_map(|(_, (a, _))| *a)
                .fold(10.0, f64::max)
                .ceil()
        } else {
            100.0
        };
        paint.box_fill(
            rf(x, y, right, y + height),
            3.0,
            self.color([242, 238, 233], [31, 42, 57]),
        );
        for line in 0..=4 {
            let yy = y + line as f32 * height / 4.0;
            let tick = max * (4 - line) as f64 / 4.0;
            let label = if throughput {
                bytes(Some(tick), true)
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
            paint.line((x, yy), (right, yy), self.edge(), 0.65);
            paint.label(
                &label,
                rf(15.0, yy - 8.0, x - 5.0, yy + 8.0),
                10.0,
                NORMAL,
                self.muted(),
                RIGHT,
            );
        }
        let count = if throughput { 2 } else { 1 };
        for series in 0..count {
            let ink = if series > 0 {
                self.red()
            } else if self.tab == MonitorTab::Gpu {
                self.green()
            } else {
                self.blue()
            };
            let mut last: Option<(f32, (f32, f32))> = None;
            for (age, values) in &data {
                let value = if series == 0 { values.0 } else { values.1 };
                let point = value.filter(|n| n.is_finite()).map(|n| {
                    let px = right - *age * (right - x) / HISTORY.as_secs_f32();
                    let py = y + height * (1.0 - (n / max).clamp(0.0, 1.0) as f32);
                    (px, py)
                });
                if let Some((px, py)) = point {
                    let shade = if series > 0 {
                        self.color([242, 220, 216], [54, 46, 61])
                    } else if self.tab == MonitorTab::Gpu {
                        self.color([209, 235, 214], [37, 61, 58])
                    } else {
                        self.color([213, 230, 244], [32, 54, 77])
                    };
                    if let Some((older, at)) = last {
                        if *age + 4.0 >= older {
                            paint.line(
                                (px, py),
                                (px, y + height - 0.6),
                                shade,
                                (px - at.0).max(0.6),
                            );
                            paint.line(at, (px, py), ink, 1.5);
                        }
                    } else {
                        paint.ellipse(px, py, 1.8, ink, None);
                    }
                }
                last = point.map(|p| (*age, p));
            }
        }
        paint.label(
            "−60 s",
            rf(x, y + height + 3.0, x + 80.0, y + height + 19.0),
            10.5,
            NORMAL,
            self.muted(),
            LEFT,
        );
        paint.label(
            &label("Agora", "Now", "Maintenant"),
            rf(right - 115.0, y + height + 3.0, right, y + height + 19.0),
            10.5,
            NORMAL,
            self.muted(),
            RIGHT,
        );
    }

    fn frame(&self, paint: &mut Paint<'_>) {
        let top = self.top();
        let bottom = top + self.height;
        let edge = self.edge();
        let x = self.notch_x;
        let y = if self.above { bottom - 0.6 } else { top + 0.6 };
        let tip = if self.above {
            bottom + NOTCH - 1.0
        } else {
            0.9
        };
        paint.frame(
            rf(0.6, top + 0.6, WIDTH - 0.6, bottom - 0.6),
            13.0,
            edge,
            1.1,
        );
        // Hide the horizontal rim under the notch and draw its sloping sides.
        paint.line((x - 10.4, y), (x + 10.4, y), self.background(), 1.5);
        paint.line((x - 11.1, y), (x, tip), edge, 1.05);
        paint.line((x, tip), (x + 11.1, y), edge, 1.05);
    }

    fn symbol(&self, paint: &mut Paint<'_>) {
        let top = self.top();
        let icon = self.ink();
        match self.tab {
            MonitorTab::Gpu | MonitorTab::Cpu => {
                paint.frame(rf(24.0, top + 24.0, 46.0, top + 46.0), 3.0, icon, 1.6);
                for i in [28.0, 35.0, 42.0] {
                    paint.line((i, top + 20.0), (i, top + 24.0), icon, 1.3);
                    paint.line((i, top + 46.0), (i, top + 50.0), icon, 1.3);
                    paint.line((20.0, top + i), (24.0, top + i), icon, 1.3);
                    paint.line((46.0, top + i), (50.0, top + i), icon, 1.3);
                }
            }
            MonitorTab::Disk => {
                paint.frame(rf(20.0, top + 36.0, 50.0, top + 46.0), 3.0, icon, 1.6);
                paint.line((20.9, top + 37.5), (24.5, top + 25.0), icon, 1.6);
                paint.line((24.5, top + 25.0), (45.5, top + 25.0), icon, 1.6);
                paint.line((45.5, top + 25.0), (49.1, top + 37.5), icon, 1.6);
                paint.ellipse(44.0, top + 41.0, 1.15, icon, None);
            }
            _ => paint.icon(
                chrome(self.tab),
                rf(17.0, top + 15.0, 54.0, top + 59.0),
                25.0,
                icon,
            ),
        }
    }

    fn draw(&self, dc: HDC, area: RECT) {
        SAMPLES.with_borrow(|history| {
            let empty = Detalhes::default();
            let d = history.back().map(|(_, d)| d).unwrap_or(&empty);
            capture_paint::draw(dc, area, self.scale, |paint| {
                self.paint_material(paint, 0.0, 0.0);
                let top = self.top();
                self.frame(paint);
                self.symbol(paint);
                self.text(
                    paint,
                    &name(self.tab),
                    [59.0, 15.0, 184.0, 46.0],
                    22.0,
                    true,
                    false,
                );
                if self.tab == MonitorTab::Gpu && !self.config.get() {
                    if let Some(model) = &d.gpu_nome {
                        self.text(paint, model, [60.0, 43.0, 303.0, 62.0], 13.0, false, true);
                    }
                }
                self.sep(paint, 69.0);
                if self.config.get() {
                    self.text(
                        paint,
                        &label(
                            "Mostrar na barra",
                            "Show in menu bar",
                            "Afficher dans la barre",
                        ),
                        [19.0, 80.0, 341.0, 111.0],
                        17.0,
                        true,
                        false,
                    );
                    self.text(
                        paint,
                        &label(
                            "Ativar uma terceira troca a segunda linha",
                            "A third switch replaces the second line",
                            "Un troisième choix remplace la deuxième ligne",
                        ),
                        [19.0, 110.0, 341.0, 133.0],
                        12.0,
                        false,
                        true,
                    );
                    self.sep(paint, self.height - 91.0);
                    return;
                }
                let selected = self.disk.borrow();
                let (a, b) = self.chart_values(d, selected.as_deref());
                if matches!(self.tab, MonitorTab::Disk | MonitorTab::Network) {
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
                    for (left, ink, title, value) in [
                        (20.0, self.blue(), first, a),
                        (190.0, self.red(), second, b),
                    ] {
                        paint.ellipse(left + 4.0, top + 90.0, 4.0, ink, None);
                        self.text(
                            paint,
                            &title,
                            [left + 14.0, 78.0, left + 150.0, 102.0],
                            13.0,
                            false,
                            false,
                        );
                        self.text(
                            paint,
                            &bytes(value, true),
                            [left, 98.0, left + 153.0, 127.0],
                            25.0,
                            true,
                            false,
                        );
                    }
                    paint.line((178.0, top + 81.0), (178.0, top + 125.0), self.edge(), 0.8);
                } else {
                    let energy = self.tab == MonitorTab::Energy;
                    self.text(
                        paint,
                        &reading(a, usize::from(energy), if energy { " pts" } else { " %" }),
                        [19.0, 78.0, 341.0, 111.0],
                        32.0,
                        true,
                        false,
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
                        [19.0, 109.0, 341.0, 131.0],
                        13.0,
                        false,
                        true,
                    );
                }
                drop(selected);
                self.chart(paint, history);
                self.sep(paint, 269.0);
                self.details(paint, d);
                self.sep(paint, self.height - 43.0);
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
                        self.green(),
                    )
                } else {
                    (
                        d.memoria_usada,
                        d.memoria_total,
                        label("Memória utilizada", "Memory used", "Mémoire utilisée"),
                        self.blue(),
                    )
                };
                self.pair(paint, &key, &ratio(used, total), 276.0);
                let width = WIDTH - 38.0;
                let bar = top + 307.0;
                paint.box_fill(rf(19.0, bar, 19.0 + width, bar + 11.0), 5.5, self.fill());
                if let Some((used, total)) = used.zip(total).filter(|(_, t)| *t > 0) {
                    let progress = (used as f32 / total as f32).clamp(0.0, 1.0);
                    if progress > 0.0 {
                        paint.box_fill(
                            rf(19.0, bar, 19.0 + progress * width, bar + 11.0),
                            5.5,
                            ink,
                        );
                    }
                }
                self.sep(paint, 328.0);
                if gpu {
                    let fahrenheit =
                        comum::temperatura::fahrenheit(&shell::setting("temperatura", "auto"));
                    let temperature = d
                        .temperatura
                        .map(|t| comum::temperatura::mostra(t as f32, fahrenheit) as f64);
                    self.pair(
                        paint,
                        &label("Temperatura", "Temperature", "Température"),
                        &reading(temperature, 0, if fahrenheit { " °F" } else { " °C" }),
                        330.0,
                    );
                    self.sep(paint, 360.0);
                    self.pair(
                        paint,
                        &label("Frequência", "Frequency", "Fréquence"),
                        &clock(d.gpu_clock),
                        363.0,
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
                        let y = 330.0 + 29.0 * i as f32;
                        self.pair(paint, &name, &bytes(value.map(|n| n as f64), false), y);
                        if i < 2 {
                            self.sep(paint, y + 28.0);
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
                self.pair(paint, &caption, &reading(active, 0, " %"), 276.0);
                self.sep(paint, 307.0);
                let latency = if selected.is_none() {
                    d.disco_latencia
                } else {
                    disk.and_then(|disk| disk.latencia)
                };
                self.pair(
                    paint,
                    &label("Latência média", "Average latency", "Latence moyenne"),
                    &reading(latency, 1, " ms"),
                    310.0,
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
                    274.0,
                );
                self.sep(paint, 304.0);
                self.text(
                    paint,
                    &label(
                        "Desde o início dos contadores da interface",
                        "Since the interface counters started",
                        "Depuis le démarrage des compteurs",
                    ),
                    [19.0, 307.0, 341.0, 326.0],
                    11.0,
                    false,
                    true,
                );
                self.pair(
                    paint,
                    &label("Total recebido", "Total received", "Total reçu"),
                    &bytes(d.rede_total_recebido.map(|n| n as f64), false),
                    326.0,
                );
                self.sep(paint, 354.0);
                self.pair(
                    paint,
                    &label("Total enviado", "Total sent", "Total envoyé"),
                    &bytes(d.rede_total_enviado.map(|n| n as f64), false),
                    355.0,
                );
            }
            MonitorTab::Cpu => {
                self.pair(
                    paint,
                    &label("Frequência", "Frequency", "Fréquence"),
                    &clock(d.clock),
                    276.0,
                );
                self.sep(paint, 307.0);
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
                    310.0,
                );
                if !d.nucleos.is_empty() {
                    let width = (WIDTH - 38.0) / d.nucleos.len() as f32;
                    for (i, (_, value)) in d.nucleos.iter().enumerate() {
                        let x = 19.0 + i as f32 * width;
                        let right = x + (width - 2.0).max(width * 0.7);
                        paint.box_fill(rf(x, top + 344.0, right, top + 372.0), 1.4, self.fill());
                        let bar = 28.0 * (*value / 100.0).clamp(0.0, 1.0) as f32;
                        paint.box_fill(
                            rf(x, top + 372.0 - bar, right, top + 372.0),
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
                    [19.0, 272.0, 341.0, 299.0],
                    13.0,
                    true,
                    false,
                );
                if d.processos_energia.is_empty() {
                    self.text(paint, "—", [19.0, 299.0, 341.0, 327.0], 13.0, false, true);
                }
                for (i, process) in d.processos_energia.iter().take(3).enumerate() {
                    self.pair(
                        paint,
                        &process.nome,
                        &reading(Some(process.valor), 1, ""),
                        299.0 + i as f32 * 25.0,
                    );
                }
            }
        }
    }
}
const MATERIAL_WIDTH: i32 = 12;
const MATERIAL_HEIGHT: i32 = 15;

fn background(dark: bool) -> [u8; 3] {
    if dark {
        [34, 45, 62]
    } else {
        [246, 243, 238]
    }
}

// Capture once, before showing the popover. Downsampling removes text and window
// detail, and the theme tint retains the contrast of the foreground throughout.
unsafe fn material(x: i32, y: i32, width: i32, height: i32, dark: bool) -> Option<Vec<u8>> {
    if crate::backdrop::current().reduce || crate::backdrop::sem_transparencia() {
        return None;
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
    let tint = background(dark);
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
                for pixel in pixels.chunks_exact_mut(4) {
                    for (value, tint) in pixel.iter_mut().zip(tint.into_iter().rev()) {
                        *value = ((u16::from(*value) * 9 + u16::from(tint) * 91) / 100) as u8;
                    }
                    pixel[3] = 255;
                }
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
    fn selected(&self) -> [&'static str; 2] {
        let key = super::chave_indicador(self.tab);
        [
            super::linha_indicador(key, self.tab, true),
            super::linha_indicador(key, self.tab, false),
        ]
    }

    fn metrics(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        super::opcoes_linha(self.tab)
            .iter()
            .copied()
            .filter(|(id, _)| *id != "nenhum")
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
            SELECT_DISK => self
                .disk
                .borrow()
                .clone()
                .unwrap_or_else(|| label("Todos os discos", "All disks", "Tous les disques")),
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
            REORDER => label(
                "Inverter a ordem das duas linhas",
                "Swap order of the two lines",
                "Inverser l’ordre des deux lignes",
            ),
            _ => self
                .metrics()
                .nth(id.saturating_sub(FIRST_METRIC))
                .map_or_else(String::new, |(metric, key)| {
                    let key = metric_name(self.tab, metric, key);
                    match self.selected().iter().position(|choice| *choice == metric) {
                        Some(0) => format!(
                            "{key}, {}",
                            label("primeira linha", "first line", "première ligne")
                        ),
                        Some(_) => format!(
                            "{key}, {}",
                            label("segunda linha", "second line", "deuxième ligne")
                        ),
                        None => format!("{key}, {}", label("desativado", "off", "désactivé")),
                    }
                }),
        }
    }

    fn paint_material(&self, paint: &mut Paint<'_>, left: f32, top: f32) {
        paint.clear(self.background());
        if let Some(texture) = self.material.as_ref() {
            let sx = MATERIAL_WIDTH as f32 / WIDTH;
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
        match id {
            CONFIG => [309.0, 20.0, 31.0, 29.0],
            OPEN_MONITOR => [18.0, self.height - 39.0, WIDTH - 36.0, 31.0],
            SELECT_DISK => [174.0, 20.0, 127.0, 29.0],
            REORDER => [18.0, self.height - 78.0, WIDTH - 36.0, 27.0],
            CLICK_BEHAVIOR => [18.0, self.height - 41.0, WIDTH - 36.0, 28.0],
            _ => [
                18.0,
                138.0 + id.saturating_sub(FIRST_METRIC) as f32 * 33.0,
                WIDTH - 36.0,
                33.0,
            ],
        }
    }

    fn control(&self, item: &DRAWITEMSTRUCT) {
        let id = item.CtlID as usize;
        let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
        let focused = item.itemState.0 & ODS_FOCUS.0 != 0;
        capture_paint::draw(item.hDC, item.rcItem, self.scale, |paint| {
            let (w, h) = (paint.width, paint.height);
            let [x, y, _, _] = self.visual_control(id);
            self.paint_material(paint, x, y + self.top());
            let bounds = rf(0.0, 0.0, w, h);
            if pressed || matches!(id, CONFIG | SELECT_DISK | CLICK_BEHAVIOR | REORDER) {
                paint.box_fill(bounds, 8.0, self.fill());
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
            } else if id >= FIRST_METRIC {
                if let Some((metric, key)) = self.metrics().nth(id - FIRST_METRIC) {
                    let order = self.selected().iter().position(|value| *value == metric);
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
                        self.ink(),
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
                        paint.icon("\u{E9D9}", rf(0.0, 0.0, 27.0, h), 16.0, self.ink());
                        paint.label(
                            &text,
                            rf(33.0, 0.0, w - 21.0, h),
                            14.0,
                            NORMAL,
                            self.ink(),
                            LEFT,
                        );
                        paint.icon("\u{E76C}", rf(w - 18.0, 0.0, w, h), 12.0, self.ink());
                    }
                    SELECT_DISK => {
                        paint.label(
                            &text,
                            rf(7.0, 0.0, w - 23.0, h),
                            12.0,
                            NORMAL,
                            self.ink(),
                            CENTER,
                        );
                        paint.icon("\u{E70D}", rf(w - 22.0, 0.0, w - 3.0, h), 10.0, self.ink());
                    }
                    CLICK_BEHAVIOR => {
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
        let style = if id >= FIRST_METRIC {
            BS_CHECKBOX
        } else {
            BS_OWNERDRAW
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
            if let Some((metric, _)) = id
                .checked_sub(FIRST_METRIC)
                .and_then(|i| self.metrics().nth(i))
            {
                let check = if self.selected().contains(&metric) {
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
            for (i, _) in self.metrics().enumerate() {
                self.add_control(hwnd, FIRST_METRIC + i);
            }
            if self.selected().iter().all(|metric| *metric != "nenhum") {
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
        for id in
            (OPEN_MONITOR..=REORDER).chain(FIRST_METRIC..FIRST_METRIC + self.metrics().count())
        {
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
            REORDER => {
                let [first, second] = self.selected();
                super::set_linhas_indicador(self.tab, &[(true, second), (false, first)]);
                self.rebuild(hwnd, id);
            }
            FIRST_METRIC.. => {
                if let Some((metric, _)) = self.metrics().nth(id - FIRST_METRIC) {
                    let mut selected = self.selected();
                    if selected[0] == metric {
                        selected[0] = selected[1];
                        selected[1] = "nenhum";
                    } else if selected[1] == metric {
                        selected[1] = "nenhum";
                    } else if selected[0] == "nenhum" {
                        selected[0] = metric;
                    } else {
                        selected[1] = metric;
                    }
                    super::set_linhas_indicador(
                        self.tab,
                        &[(true, selected[0]), (false, selected[1])],
                    );
                    self.rebuild(hwnd, id);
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
    if message == WM_PAINT && id >= FIRST_METRIC {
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
                for id in (OPEN_MONITOR..=REORDER)
                    .chain(FIRST_METRIC..FIRST_METRIC + state.metrics().count())
                {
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
            style: CS_DROPSHADOW,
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
        let height = height(tab);
        let area = info.rcMonitor;
        let room = if above {
            point.y - area.top
        } else {
            area.bottom - point.y
        };
        let scale = ui::scale(owner)
            .min(((room - 5) as f32 / (height + NOTCH)).max(0.5))
            .min(((area.right - area.left - 10) as f32 / WIDTH).max(0.5));
        let px = |n: f32| (n * scale).round() as i32;
        let (w, h) = (px(WIDTH), px(height + NOTCH));
        let x = (point.x - w / 2).clamp(area.left + 5, (area.right - w - 5).max(area.left + 5));
        let y = if above { point.y - h - 3 } else { point.y + 3 };
        let state = std::rc::Rc::new(Panel {
            owner,
            tab,
            scale,
            height,
            above,
            dark: ui::dark(),
            notch_x: ((point.x - x) as f32 / scale).clamp(23.0, WIDTH - 23.0),
            config: Cell::new(false),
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
        let (top, bottom, base, tip) = if above {
            (0, h - px(NOTCH), h - px(NOTCH) - 1, h)
        } else {
            (px(NOTCH), h, px(NOTCH) + 1, 0)
        };
        let region = CreateRoundRectRgn(0, top, w, bottom, px(26.0), px(26.0));
        let notch = px(state.notch_x);
        let triangle = CreatePolygonRgn(
            &[
                POINT {
                    x: notch - px(12.0),
                    y: base,
                },
                POINT { x: notch, y: tip },
                POINT {
                    x: notch + px(12.0),
                    y: base,
                },
            ],
            WINDING,
        );
        CombineRgn(region, region, triangle, RGN_OR);
        let _ = DeleteObject(triangle);
        if SetWindowRgn(hwnd, region, true) == 0 {
            let _ = DeleteObject(region);
        }
        state.layout(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use comum::windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

    unsafe fn click(id: usize) {
        let hwnd = WINDOW.get();
        let _ = SetActiveWindow(hwnd);
        let button = GetDlgItem(hwnd, id as i32).unwrap();
        SendMessageW(button, BM_CLICK, WPARAM(0), LPARAM(0));
    }

    fn metric(which: &str) -> usize {
        FIRST_METRIC
            + current()
                .unwrap()
                .metrics()
                .position(|(id, _)| id == which)
                .unwrap()
    }

    unsafe fn render(out: &std::path::Path) -> Vec<u8> {
        let hwnd = WINDOW.get();
        let mut rect = RECT::default();
        GetClientRect(hwnd, &mut rect).unwrap();
        let (width, height) = (rect.right, rect.bottom);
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
            assert!(crate::apps::save_png(
                &out.to_string_lossy(),
                width as u32,
                height as u32,
                px
            ));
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
        let path = |name| {
            output
                .as_ref()
                .map_or_else(std::path::PathBuf::new, |dir| dir.join(name))
        };
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            shell::set_foto();
            shell::settings_foto(&[
                ("tema", "claro"),
                ("barra_gpu_linha_superior", "nome"),
                ("barra_gpu_linha_inferior", "uso"),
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
            let now = Instant::now();
            let mut sample = Detalhes {
                gpu: Some(64.0),
                gpu_nome: Some("NVIDIA GeForce RTX".into()),
                temperatura: Some(68.0),
                gpu_clock: Some(2400.0),
                vram_usada: Some(7_200_000_000),
                vram_total: Some(12_000_000_000),
                ..Default::default()
            };
            SAMPLES.with_borrow_mut(|history| {
                for i in 1..60 {
                    let mut sample = sample.clone();
                    sample.gpu =
                        Some(52.0 + 13.0 * (i as f64 / 6.0).sin() + 6.0 * (i as f64 / 1.2).sin());
                    sample.disco_leitura =
                        Some(132e6 + 30e6 * (i as f64 / 9.0).sin() + 17e6 * (i as f64 / 1.5).sin());
                    sample.disco_escrita =
                        Some(65e6 + 10e6 * (i as f64 / 6.0).sin() + 7e6 * (i as f64 / 1.3).sin());
                    history.push_back((now - Duration::from_secs(60 - i), sample));
                }
            });
            abrir(owner, anchor, MonitorTab::Gpu, false, &sample);
            assert!(aberto_em(owner, MonitorTab::Gpu));
            let original = render(&path("performance-gpu-light.png"));
            click(CONFIG);
            click(metric("nome"));
            click(metric("uso"));
            click(metric("vram"));
            click(metric("temperatura"));
            assert_eq!(current().unwrap().selected(), ["vram", "temperatura"]);
            click(REORDER);
            assert_eq!(
                shell::setting("barra_gpu_linha_superior", ""),
                "temperatura"
            );
            assert_eq!(shell::setting("barra_gpu_linha_inferior", ""), "vram");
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
            assert_eq!(current().unwrap().selected(), ["temperatura", "vram"]);
            assert!(current()
                .unwrap()
                .control_name(metric("temperatura"))
                .contains("première ligne"));
            assert!(current()
                .unwrap()
                .control_name(metric("vram"))
                .contains("deuxième ligne"));
            for name in ["vram", "temperatura"] {
                let button = GetDlgItem(WINDOW.get(), metric(name) as i32).unwrap();
                assert_eq!(
                    SendMessageW(button, BM_GETCHECK, WPARAM(0), LPARAM(0)).0,
                    BST_CHECKED.0 as isize
                );
            }
            fechar();
            assert!(!aberto());
            shell::set_setting("tema", "escuro");
            sample.disco_leitura = Some(186e6);
            sample.disco_escrita = Some(82e6);
            sample.disco_atividade = Some(37.0);
            sample.disco_latencia = Some(1.8);
            abrir(owner, anchor, MonitorTab::Disk, false, &sample);
            let _ = render(&path("performance-disk-dark.png"));
            fechar();
            capture_paint::release_resources();
            CoUninitialize();
        }
        std::process::exit(0);
    }
}
