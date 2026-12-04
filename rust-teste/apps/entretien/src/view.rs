use std::collections::HashMap;
use std::path::Path;

use comum::app2d::{self, circle, fill, line, stroke_rect, text};
use comum::windows::core::Interface;
use comum::windows::Win32::Graphics::{Direct2D::*, DirectWrite::*, Imaging::*};
use comum::windows::Win32::System::Com::*;
use comum::{col, in_rect, linear, pt, rf, rr, Cor, Global, Ponto, RectF};

use crate::{state, Action, Category, Page, Scrollbar, State, Volume};

const HEADER: f32 = 60.0;
const FOOTER: f32 = 76.0;
const RIBBON: &[u8] = include_bytes!("ribbon.jpg");

fn color(hex: u32) -> Cor {
    col(
        (hex >> 16) as f32 / 255.0,
        ((hex >> 8) & 255) as f32 / 255.0,
        (hex & 255) as f32 / 255.0,
        1.0,
    )
}

fn opacity(c: Cor, a: f32) -> Cor {
    col(c.r, c.g, c.b, a)
}

fn mix(a: Cor, b: Cor, amount: f32) -> Cor {
    col(
        a.r + (b.r - a.r) * amount,
        a.g + (b.g - a.g) * amount,
        a.b + (b.b - a.b) * amount,
        1.0,
    )
}

struct Palette {
    dark: bool,
    base: Cor,
    header: Cor,
    panel: Cor,
    ink: Cor,
    muted: Cor,
    border: Cor,
    accent: Cor,
    button: Cor,
    selection: Cor,
}

impl Palette {
    fn new(accent: &str, dark: bool) -> Self {
        let base = color(if dark { 0x191B25 } else { 0xFAF5F7 });
        let accent = color(match accent {
            "azul" => {
                if dark {
                    0x4B9DFF
                } else {
                    0x006EDD
                }
            }
            "roxo" => {
                if dark {
                    0xC278CF
                } else {
                    0x953D96
                }
            }
            "rosa" => 0xD72D7C,
            "vermelho" => 0xD43B44,
            "laranja" => 0xC55616,
            "amarelo" => 0xB07508,
            "verde" => 0x448832,
            "grafite" => {
                if dark {
                    0xA6A7B0
                } else {
                    0x696B74
                }
            }
            "lavanda" => {
                if dark {
                    0xA9A5FF
                } else {
                    0x5844D8
                }
            }
            _ => {
                if dark {
                    0x7061FA
                } else {
                    0x5C47DC
                }
            }
        });
        Self {
            dark,
            base,
            header: color(if dark { 0x1C1D2A } else { 0xF9F1F8 }),
            panel: color(if dark { 0x1D1F2A } else { 0xFCF8FA }),
            ink: color(if dark { 0xFAF9FF } else { 0x211C35 }),
            muted: color(if dark { 0xB4B3C5 } else { 0x665E75 }),
            border: color(if dark { 0x414150 } else { 0xDFD6E4 }),
            accent,
            button: mix(accent, color(0x191059), if dark { 0.25 } else { 0.18 }),
            selection: mix(base, accent, if dark { 0.27 } else { 0.18 }),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Font {
    Text,
    Medium,
    Head,
    Display,
    Hero,
    Glyph,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Align {
    Left,
    Center,
    Right,
}

#[derive(Default)]
struct Assets {
    fonts: HashMap<(Font, u16, Align), IDWriteTextFormat>,
    display: Option<String>,
    ribbon: Option<(ID2D1RenderTarget, Option<ID2D1Bitmap>)>,
}

static ASSETS: Global<Option<Assets>> = Global::new(None);

fn assets() -> &'static mut Assets {
    ASSETS.get().get_or_insert_with(Assets::default)
}

fn format(font: Font, size: u16, align: Align) -> IDWriteTextFormat {
    let a = assets();
    let display = a.display.get_or_insert_with(|| {
        if app2d::has_font("SF Pro Display") {
            "SF Pro Display".into()
        } else {
            app2d::family()
        }
    });
    let glyph = app2d::icon_family();
    a.fonts
        .entry((font, size, align))
        .or_insert_with(|| {
            let (weight, family) = match font {
                Font::Text => (DWRITE_FONT_WEIGHT_NORMAL, None),
                Font::Medium => (DWRITE_FONT_WEIGHT_SEMI_BOLD, None),
                Font::Head => (DWRITE_FONT_WEIGHT_BOLD, Some(display.as_str())),
                Font::Display => (DWRITE_FONT_WEIGHT_MEDIUM, Some(display.as_str())),
                Font::Hero => (DWRITE_FONT_WEIGHT_HEAVY, Some(display.as_str())),
                Font::Glyph => (DWRITE_FONT_WEIGHT_NORMAL, Some(glyph.as_str())),
            };
            let align = match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            };
            app2d::fmt_full(size as f32, weight, align, false, family)
        })
        .clone()
}

fn label(value: &str, font: Font, size: u16, align: Align, rect: RectF, color: Cor) {
    if rect.right > rect.left && rect.bottom > rect.top {
        text(value, &format(font, size, align), rect, color);
    }
}

fn left(value: &str, font: Font, size: u16, rect: RectF, color: Cor) {
    label(value, font, size, Align::Left, rect, color);
}

fn right(value: &str, font: Font, size: u16, rect: RectF, color: Cor) {
    label(value, font, size, Align::Right, rect, color);
}

fn glyph(value: &str, size: u16, rect: RectF, color: Cor) {
    label(value, Font::Glyph, size, Align::Center, rect, color);
}

fn gradient(rect: RectF, radius: f32, start: Ponto, end: Ponto, stops: &[(f32, Cor)]) {
    unsafe {
        if let Some(brush) = linear(app2d::rt(), stops, start, end) {
            app2d::rt().FillRoundedRectangle(&rr(rect, radius, radius), &brush);
        }
    }
}

fn ribbon() -> Option<ID2D1Bitmap> {
    let a = assets();
    let target = app2d::rt();
    if let Some((previous, bitmap)) = &a.ribbon {
        if previous.as_raw() == target.as_raw() {
            return bitmap.clone();
        }
    }
    let bitmap = (|| unsafe {
        if RIBBON.is_empty() {
            return None;
        }
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(RIBBON).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        target.CreateBitmapFromWicBitmap(&converter, None).ok()
    })();
    a.ribbon = Some((target.clone(), bitmap.clone()));
    bitmap
}

pub fn bytes(value: u64) -> String {
    const UNITS: [&str; 5] = ["o", "Ko", "Mo", "Go", "To"];
    let mut size = value as f64;
    let mut unit = 0;
    while size >= 1000.0 && unit < UNITS.len() - 1 {
        unit += 1;
        size /= 1000.0;
    }
    if unit == 0 || size >= 100.0 || (size - size.round()).abs() < 0.05 {
        format!("{size:.0} {}", UNITS[unit])
    } else {
        format!("{} {}", format!("{size:.1}").replace('.', ","), UNITS[unit])
    }
}

fn count(value: u64, singular: &str, plural: &str) -> String {
    format!("{value} {}", if value == 1 { singular } else { plural })
}

pub fn volume_name(volume: &Volume) -> String {
    let root = volume.root.to_string_lossy();
    let drive = root.trim_end_matches(['\\', '/']);
    if volume.label.is_empty() || volume.label.eq_ignore_ascii_case(drive) {
        drive.to_string()
    } else {
        format!("{} ({drive})", volume.label)
    }
}

fn clipped(rect: RectF, clip: RectF) -> RectF {
    rf(
        rect.left.max(clip.left),
        rect.top.max(clip.top),
        rect.right.min(clip.right),
        rect.bottom.min(clip.bottom),
    )
}

fn chevron(rect: RectF, p: &Palette, down: bool) {
    let x = (rect.left + rect.right) * 0.5;
    let y = (rect.top + rect.bottom) * 0.5;
    let points = if down {
        [pt(x - 4.0, y - 2.0), pt(x, y + 2.0), pt(x + 4.0, y - 2.0)]
    } else {
        [pt(x - 2.0, y - 4.0), pt(x + 2.0, y), pt(x - 2.0, y + 4.0)]
    };
    line(points[0], points[1], p.muted, 1.5);
    line(points[1], points[2], p.muted, 1.5);
}

fn meter(rect: RectF, used: u64, total: u64, p: &Palette) {
    let track = color(if p.dark { 0x353544 } else { 0xE6DFEA });
    let radius = (rect.bottom - rect.top) * 0.5;
    fill(rect, track, radius);
    if total > 0 && used > 0 {
        let fraction = used.min(total) as f32 / total as f32;
        let edge = (rect.left + fraction * (rect.right - rect.left)).max(rect.left + 1.0);
        let value = rf(rect.left, rect.top, edge, rect.bottom);
        gradient(
            value,
            radius,
            pt(rect.left, rect.top),
            pt(rect.right, rect.bottom),
            &[(0.0, p.accent), (1.0, mix(p.accent, p.button, 0.65))],
        );
    }
}

struct View<'a> {
    app: &'a mut State,
    p: Palette,
    width: f32,
    height: f32,
    side: f32,
    clip: RectF,
}

impl View<'_> {
    fn interactive(&mut self, r: RectF, action: Action) -> (bool, bool) {
        let hit = clipped(r, self.clip);
        if hit.right <= hit.left || hit.bottom <= hit.top {
            return (false, false);
        }
        let enabled = !self.app.recycle_busy
            && (!self.app.confirmation
                || matches!(
                    action,
                    Action::CancelConfirmation | Action::Clean | Action::EmptyRecycle
                ));
        let hot = enabled && in_rect(&hit, self.app.pointer.x, self.app.pointer.y);
        let focused = self.app.focus.as_ref() == Some(&action);
        if enabled {
            self.app.hits.push((hit, action));
        }
        (hot, focused)
    }

    fn highlight(&self, rect: RectF, hot: bool, focused: bool, radius: f32) {
        if hot {
            fill(rect, opacity(self.p.accent, 0.10), radius);
        }
        if focused {
            stroke_rect(rect, self.p.accent, radius, 1.8);
        }
    }

    fn button(
        &mut self,
        r: RectF,
        title: &str,
        icon: Option<&str>,
        action: Option<Action>,
        primary: bool,
    ) {
        let enabled = action.is_some();
        let (hot, focused) = action
            .map(|action| self.interactive(r, action))
            .unwrap_or_default();
        let p = &self.p;
        let background = if primary {
            if enabled {
                p.button
            } else {
                p.selection
            }
        } else {
            mix(p.panel, p.ink, 0.035)
        };
        let foreground = if primary && enabled {
            color(0xFFFFFF)
        } else if enabled {
            p.ink
        } else {
            p.muted
        };
        fill(
            r,
            if hot {
                mix(background, p.accent, 0.20)
            } else {
                background
            },
            11.0,
        );
        if !primary || focused {
            stroke_rect(
                r,
                if focused { p.accent } else { p.border },
                11.0,
                if focused { 1.8 } else { 1.0 },
            );
        }
        let mut text_rect = rf(r.left + 10.0, r.top, r.right - 10.0, r.bottom);
        if let Some(icon) = icon {
            glyph(
                icon,
                14,
                rf(r.left + 7.0, r.top, r.left + 32.0, r.bottom),
                if enabled { p.accent } else { p.muted },
            );
            text_rect.left = r.left + 28.0;
        }
        label(
            title,
            Font::Medium,
            if primary { 16 } else { 14 },
            Align::Center,
            text_rect,
            foreground,
        );
    }

    fn sidebar(&mut self) {
        let r = rf(0.0, 0.0, self.side, self.height);
        let shades = if self.p.dark {
            [color(0x3E3251), color(0x2F2949), color(0x292835)]
        } else {
            [color(0xE7DDF2), color(0xE6D8F1), color(0xE6D1E6)]
        };
        gradient(
            r,
            0.0,
            pt(0.0, 0.0),
            pt(self.side, self.height),
            &[(0.0, shades[0]), (0.58, shades[1]), (1.0, shades[2])],
        );
        let glow = if self.p.dark {
            color(0x685391)
        } else {
            color(0xF4DAE4)
        };
        unsafe {
            if let Some(brush) = comum::radial(
                app2d::rt(),
                &[(0.0, opacity(glow, 0.46)), (1.0, opacity(glow, 0.0))],
                pt(self.side * 0.16, self.height * 0.60),
                pt(0.0, 0.0),
                self.side * 0.9,
                self.height * 0.38,
            ) {
                app2d::rt().FillRectangle(&r, &brush);
            }
        }
        line(
            pt(self.side - 0.5, 0.0),
            pt(self.side - 0.5, self.height),
            opacity(self.p.border, 0.72),
            1.0,
        );
        self.traffic_lights();
        left(
            "Entretien",
            Font::Head,
            18,
            rf(94.0, 12.0, self.side - 10.0, 43.0),
            self.p.ink,
        );
        for (index, (page, icon, title)) in [
            (Page::Overview, "\u{E80F}", "Vue d’ensemble"),
            (Page::Cleanup, "\u{E74D}", "Nettoyage"),
            (Page::Storage, "\u{EDA2}", "Stockage"),
            (Page::History, "\u{E81C}", "Historique"),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 72.0 + index as f32 * 46.0;
            let row = rf(10.0, y, self.side - 10.0, y + 42.0);
            let (hot, focused) = self.interactive(row, Action::Navigate(page));
            let selected = page == self.app.page;
            if selected {
                fill(
                    row,
                    mix(
                        shades[0],
                        self.p.accent,
                        if self.p.dark { 0.42 } else { 0.22 },
                    ),
                    10.0,
                );
            }
            self.highlight(row, hot, focused, 10.0);
            let ink = if selected && !self.p.dark {
                mix(self.p.accent, color(0x201552), 0.70)
            } else {
                self.p.ink
            };
            if page == Page::Cleanup {
                broom(pt(36.0, y + 21.0), ink);
            } else {
                glyph(icon, 20, rf(20.0, y, 52.0, y + 42.0), ink);
            }
            left(
                title,
                Font::Medium,
                17,
                rf(58.0, y, self.side - 13.0, y + 42.0),
                ink,
            );
        }
    }

    fn traffic_lights(&mut self) {
        let dots = [
            (Action::Close, color(0xFF5F57), "\u{E711}"),
            (Action::Minimize, color(0xFFBD2E), "\u{E921}"),
            (Action::Zoom, color(0x28C840), "\u{E922}"),
        ];
        let base = dots.each_ref().map(|(_, c, _)| *c);
        let fills = comum::semaforo::pick(base, comum::semaforo::Kind::Fill);
        let hovering = !self.app.confirmation
            && in_rect(
                &rf(10.0, 14.0, 83.0, 42.0),
                self.app.pointer.x,
                self.app.pointer.y,
            );
        for (i, (action, _, symbol)) in dots.into_iter().enumerate() {
            let x = 25.0 + i as f32 * 22.0;
            let center = pt(x, 28.0);
            let r = rf(x - 10.0, 18.0, x + 10.0, 38.0);
            let (hot, focused) = self.interactive(r, action);
            circle(center, 7.0, fills[i], true, 1.0);
            circle(center, 6.75, opacity(color(0x241322), 0.22), false, 0.6);
            if hovering || focused {
                glyph(symbol, 8, r, color(0x40252B));
            }
            if hot || focused {
                circle(center, 8.6, opacity(self.p.ink, 0.75), false, 1.0);
            }
        }
    }

    fn header(&mut self) {
        let p = &self.p;
        let header = rf(self.side, 0.0, self.width, HEADER);
        fill(header, p.header, 0.0);
        line(
            pt(self.side, HEADER - 0.5),
            pt(self.width, HEADER - 0.5),
            p.border,
            1.0,
        );
        let title = match self.app.page {
            Page::Overview => "Vue d’ensemble",
            Page::Cleanup => "Nettoyage",
            Page::Storage => "Stockage",
            Page::History => "Historique",
        };
        let button_left = self.width - 210.0;
        left(
            title,
            Font::Head,
            29,
            rf(self.side + 24.0, 0.0, button_left - 12.0, HEADER),
            p.ink,
        );
        let control = rf(button_left, 13.0, self.width - 22.0, 47.0);
        if self.app.page == Page::Overview {
            let title = if self.app.refreshing || self.app.cleaning {
                "Analyse en cours…"
            } else {
                "Relancer l’analyse"
            };
            let action = (!self.app.refreshing && !self.app.cleaning).then_some(Action::Refresh);
            self.button(control, title, Some("\u{E72C}"), action, false);
            return;
        }
        let (hot, focused) = if self.app.volumes.is_empty() {
            (false, false)
        } else {
            self.interactive(control, Action::VolumeMenu)
        };
        let p = &self.p;
        fill(control, if hot { p.selection } else { p.panel }, 9.0);
        stroke_rect(
            control,
            if focused { p.accent } else { p.border },
            9.0,
            if focused { 1.8 } else { 1.0 },
        );
        let name = match self.app.page {
            Page::Cleanup => self
                .app
                .volume()
                .map(volume_name)
                .unwrap_or_else(|| "Tous les disques".to_string()),
            _ => self
                .app
                .storage_volume()
                .map(volume_name)
                .unwrap_or_else(|| "Aucun disque".to_string()),
        };
        left(
            &name,
            Font::Medium,
            15,
            rf(
                control.left + 12.0,
                control.top,
                control.right - 29.0,
                control.bottom,
            ),
            p.ink,
        );
        chevron(
            rf(
                control.right - 28.0,
                control.top,
                control.right - 7.0,
                control.bottom,
            ),
            p,
            true,
        );
    }

    fn scroll_area(&mut self, top: f32, bottom: f32, content: f32, detail: bool) -> f32 {
        let max = (content - (bottom - top)).max(0.0);
        let (position, limit) = if detail {
            (&mut self.app.detail_scroll, &mut self.app.detail_scroll_max)
        } else {
            (&mut self.app.scroll, &mut self.app.scroll_max)
        };
        *limit = max;
        *position = position.clamp(0.0, max);
        *position
    }

    fn scrollbar(&mut self, rect: RectF, offset: f32, max: f32, detail: bool) {
        if max <= 0.0 {
            return;
        }
        let h = rect.bottom - rect.top;
        let visible = (h * h / (h + max)).max(25.0);
        let y = rect.top + (h - visible) * offset / max;
        let track = rf(rect.right - 10.0, rect.top, rect.right, rect.bottom);
        let thumb = rf(rect.right - 7.0, y, rect.right - 2.0, y + visible);
        let active = self
            .app
            .drag
            .as_ref()
            .is_some_and(|drag| drag.detail == detail)
            || in_rect(&track, self.app.pointer.x, self.app.pointer.y);
        if active {
            fill(
                rf(rect.right - 8.0, rect.top, rect.right - 1.0, rect.bottom),
                opacity(self.p.muted, 0.12),
                3.5,
            );
        }
        fill(
            thumb,
            opacity(self.p.muted, if active { 0.85 } else { 0.52 }),
            2.5,
        );
        let bar = Some(Scrollbar {
            track,
            thumb,
            detail,
        });
        if detail {
            self.app.detail_scrollbar = bar;
        } else {
            self.app.scrollbar = bar;
        }
    }

    fn overview(&mut self) {
        let hero_height = (self.height * 0.45).clamp(222.0, 380.0);
        let left_edge = self.side + 22.0;
        let right_edge = self.width - 22.0;
        let ids: Vec<_> = self
            .app
            .volumes
            .iter()
            .filter(|v| v.connected)
            .map(|v| v.id.clone())
            .collect();
        let row_count = ids.len().max(1);
        let content = hero_height + 58.0 + row_count as f32 * 69.0 + 22.0;
        let offset = self.scroll_area(HEADER, self.height, content, false);
        let body = rf(self.side, HEADER, self.width, self.height);
        self.clip = body;
        app2d::push_clip(body);
        let y = HEADER - offset;
        let hero = rf(self.side, y, self.width, y + hero_height);
        let p = &self.p;
        fill(hero, color(if p.dark { 0x2B213E } else { 0xECDCF8 }), 0.0);
        if let Some(image) = ribbon() {
            unsafe {
                app2d::rt().DrawBitmap(
                    &image,
                    Some(&hero),
                    if p.dark { 0.69 } else { 1.0 },
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        }
        let veil = color(if p.dark { 0x20172F } else { 0xFCF2FE });
        gradient(
            hero,
            0.0,
            pt(hero.left, hero.top),
            pt(hero.right, hero.top),
            &[
                (0.0, opacity(veil, if p.dark { 0.98 } else { 0.87 })),
                (0.32, opacity(veil, if p.dark { 0.72 } else { 0.48 })),
                (0.63, opacity(veil, 0.05)),
                (1.0, opacity(veil, 0.0)),
            ],
        );
        let data = self.app.report.as_ref();
        let sum = data.map(|scan| {
            scan.groups
                .iter()
                .map(|group| group.bytes)
                .chain(scan.recycle_bins.iter().map(|bin| bin.bytes))
                .fold(0u64, u64::saturating_add)
        });
        let headline = sum.map(bytes).unwrap_or_else(|| "—".into());
        let subtitle = if sum.is_some() {
            "récupérables"
        } else if self.app.cleaning {
            "Nettoyage en cours…"
        } else {
            "Analyse en cours…"
        };
        let x = self.side + 30.0;
        let hero_font = ((self.width - self.side) * 0.11).clamp(54.0, 97.0) as u16;
        let title_y = y + hero_height * 0.16;
        let title_h = hero_height * 0.30;
        left(
            &headline,
            Font::Hero,
            hero_font,
            rf(x, title_y, self.width - 18.0, title_y + title_h),
            if p.dark {
                color(0xFAF3FF)
            } else {
                color(0x2C1C67)
            },
        );
        let subtitle_y = title_y + title_h - 5.0;
        left(
            subtitle,
            Font::Display,
            if hero_height < 265.0 { 30 } else { 39 },
            rf(x + 2.0, subtitle_y, self.width - 18.0, subtitle_y + 52.0),
            if p.dark {
                color(0xE0D3EF)
            } else {
                color(0x665477)
            },
        );
        let button_y = y + hero_height * 0.72;
        self.button(
            rf(x + 2.0, button_y, x + 148.0, button_y + 41.0),
            "Examiner",
            None,
            Some(Action::Examine),
            true,
        );
        let list = y + hero_height + 58.0;
        let p = &self.p;
        left(
            "Vos disques",
            Font::Head,
            24,
            rf(left_edge, y + hero_height + 6.0, right_edge, list - 6.0),
            p.ink,
        );
        let frame = rf(left_edge, list, right_edge, list + row_count as f32 * 69.0);
        fill(frame, p.panel, 11.0);
        stroke_rect(frame, p.border, 11.0, 1.0);
        if ids.is_empty() {
            left(
                if self.app.refreshing {
                    "Recherche des disques…"
                } else {
                    "Aucun disque détecté."
                },
                Font::Text,
                15,
                rf(left_edge + 16.0, list, right_edge - 16.0, list + 69.0),
                p.muted,
            );
        }
        for (i, id) in ids.into_iter().enumerate() {
            let (name, total, free) = {
                let v = self
                    .app
                    .volumes
                    .iter()
                    .find(|volume| volume.id == id)
                    .unwrap();
                (volume_name(v), v.total_bytes, v.free_bytes)
            };
            let y = list + i as f32 * 69.0;
            let row = rf(left_edge + 2.0, y + 1.0, right_edge - 2.0, y + 68.0);
            if row.bottom < body.top || row.top >= body.bottom {
                continue;
            }
            let (hot, focused) = self.interactive(row, Action::Volume(id));
            self.highlight(row, hot, focused, 9.0);
            let p = &self.p;
            if i != 0 {
                line(
                    pt(left_edge + 10.0, y),
                    pt(right_edge - 10.0, y),
                    p.border,
                    1.0,
                );
            }
            drive_icon(
                rf(left_edge + 18.0, y + 14.0, left_edge + 69.0, y + 55.0),
                p,
            );
            let label_x = left_edge + 85.0;
            let stats_x = right_edge - 155.0;
            let meter_x = label_x + if self.width > 920.0 { 192.0 } else { 127.0 };
            let used = total.saturating_sub(free);
            left(
                &name,
                Font::Head,
                18,
                rf(label_x, y + 9.0, meter_x - 8.0, y + 37.0),
                p.ink,
            );
            left(
                &format!("{} au total", bytes(total)),
                Font::Text,
                14,
                rf(label_x, y + 36.0, meter_x - 8.0, y + 57.0),
                p.muted,
            );
            if stats_x - meter_x > 45.0 {
                meter(
                    rf(meter_x, y + 29.0, stats_x - 24.0, y + 42.0),
                    used,
                    total,
                    p,
                );
            }
            left(
                &format!("{} utilisés", bytes(used)),
                Font::Medium,
                15,
                rf(stats_x, y + 9.0, right_edge - 24.0, y + 36.0),
                p.ink,
            );
            left(
                &format!("{} libres", bytes(free)),
                Font::Text,
                14,
                rf(stats_x, y + 36.0, right_edge - 24.0, y + 57.0),
                p.muted,
            );
            chevron(
                rf(right_edge - 28.0, y, right_edge - 8.0, y + 69.0),
                p,
                false,
            );
        }
        app2d::pop_clip();
        self.scrollbar(body, offset, self.app.scroll_max, false);
    }

    fn cleanup(&mut self) {
        let x = self.side + 20.0;
        let edge = self.width - 22.0;
        let available = edge - x;
        let frame_top = 164.0;
        let frame_bottom = self.height - FOOTER - 18.0;
        let left_panel = rf(x, frame_top, x + available * 0.51 - 6.0, frame_bottom);
        let right_panel = rf(left_panel.right + 12.0, frame_top, edge, frame_bottom);
        let categories = [Category::Caches, Category::Temporary, Category::RecycleBin];
        let groups: Vec<_> = self
            .app
            .groups()
            .map(|g| (g.id.clone(), g.label.clone(), g.kind, g.bytes, g.files))
            .collect();
        let recycle = self
            .app
            .recycle_bins()
            .map(|bin| bin.bytes)
            .fold(0u64, u64::saturating_add);
        let sum = groups
            .iter()
            .map(|group| group.3)
            .fold(recycle, u64::saturating_add);
        let p = &self.p;
        if self.app.report.is_some() {
            let number = bytes(sum);
            let font_size = if available < 590.0 { 44 } else { 51 };
            let advance = app2d::text_w(&format(Font::Hero, font_size, Align::Left), &number);
            left(
                &number,
                Font::Hero,
                font_size,
                rf(x + 4.0, HEADER + 8.0, edge, 145.0),
                p.ink,
            );
            left(
                "récupérables",
                Font::Display,
                if available < 590.0 { 27 } else { 39 },
                rf(x + advance + 18.0, HEADER + 16.0, edge, 148.0),
                p.ink,
            );
        } else {
            left(
                if self.app.cleaning {
                    "Nettoyage en cours…"
                } else {
                    "Analyse en cours…"
                },
                Font::Display,
                34,
                rf(x + 4.0, HEADER + 13.0, edge, 145.0),
                p.muted,
            );
        }
        for r in [left_panel, right_panel] {
            fill(r, p.panel, 13.0);
            stroke_rect(r, p.border, 13.0, 1.0);
        }
        for (index, category) in categories.into_iter().enumerate() {
            let y = frame_top + 15.0 + index as f32 * 54.0;
            let row = rf(x + 7.0, y, left_panel.right - 7.0, y + 51.0);
            let (hot, focused) = self.interactive(row, Action::Category(category));
            let (files, bytes_total, selected) = self
                .app
                .groups()
                .filter(|group| category.includes(group) && group.files != 0)
                .fold((0, 0u64, 0), |(groups, bytes, selected), group| {
                    (
                        groups + 1,
                        bytes.saturating_add(group.bytes),
                        selected + usize::from(self.app.selected.contains(&group.id)),
                    )
                });
            if category == self.app.category {
                fill(row, self.p.selection, 10.0);
            }
            self.highlight(row, hot, focused, 10.0);
            let check_hit = rf(row.left + 5.0, y + 9.0, row.left + 35.0, y + 42.0);
            let (check_hot, check_focus) =
                if files > 0 && !self.app.cleaning && !self.app.refreshing {
                    self.interactive(check_hit, Action::ToggleCategory(category))
                } else {
                    (false, false)
                };
            let p = &self.p;
            if category == Category::RecycleBin {
                glyph(
                    "\u{E74D}",
                    19,
                    rf(row.left + 7.0, y, row.left + 38.0, y + 51.0),
                    p.muted,
                );
            } else {
                checkbox(
                    rf(row.left + 13.0, y + 16.0, row.left + 32.0, y + 35.0),
                    files > 0,
                    selected == files && files > 0,
                    selected > 0 && selected < files,
                    check_hot || check_focus,
                    p,
                );
            }
            let compact = available < 725.0;
            if !compact && category != Category::RecycleBin {
                glyph(
                    if category == Category::Caches {
                        "\u{E81E}"
                    } else {
                        "\u{E8A5}"
                    },
                    20,
                    rf(row.left + 42.0, y, row.left + 69.0, y + 51.0),
                    p.ink,
                );
            }
            let total = if self.app.report.is_none() {
                "—".into()
            } else if category == Category::RecycleBin {
                bytes(recycle)
            } else {
                bytes(bytes_total)
            };
            let x = row.left
                + if compact || category == Category::RecycleBin {
                    40.0
                } else {
                    74.0
                };
            left(
                category.title(),
                Font::Medium,
                if compact { 14 } else { 17 },
                rf(x, y, row.right - 67.0, y + 51.0),
                p.ink,
            );
            right(
                &total,
                Font::Text,
                if compact { 14 } else { 17 },
                rf(row.right - 68.0, y, row.right - 10.0, y + 51.0),
                p.muted,
            );
            line(
                pt(row.left + 9.0, y + 52.0),
                pt(row.right - 9.0, y + 52.0),
                p.border,
                1.0,
            );
        }
        self.cleanup_detail(right_panel, groups);
        self.cleanup_footer();
    }

    fn cleanup_detail(
        &mut self,
        frame: RectF,
        groups: Vec<(String, String, crate::GroupKind, u64, u64)>,
    ) {
        let left_edge = frame.left + 15.0;
        let right_edge = frame.right - 15.0;
        let y = frame.top;
        let detail = self.app.detail.as_ref().and_then(|id| {
            self.app
                .groups()
                .find(|group| &group.id == id)
                .map(|group| (group.label.clone(), group.paths.clone(), group.bytes))
        });
        if let Some((name, _, _)) = &detail {
            self.button(
                rf(left_edge, y + 11.0, left_edge + 75.0, y + 40.0),
                "Retour",
                None,
                Some(Action::BackToGroups),
                false,
            );
            left_label(
                name,
                rf(left_edge + 86.0, y + 6.0, right_edge, y + 44.0),
                self.p.ink,
            );
        } else {
            folder_icon(
                rf(left_edge + 1.0, y + 19.0, left_edge + 39.0, y + 48.0),
                &self.p,
            );
            left_label(
                self.app.category.title(),
                rf(left_edge + 51.0, y + 12.0, right_edge, y + 55.0),
                self.p.ink,
            );
        }

        let top = y + 66.0;
        let bottom = frame.bottom - 8.0;
        line(
            pt(left_edge, top - 1.0),
            pt(right_edge, top - 1.0),
            self.p.border,
            1.0,
        );
        if self.app.category == Category::RecycleBin {
            self.recycle_list(rf(left_edge, top, right_edge, bottom));
            return;
        }
        if self.app.report.is_none() {
            return;
        }

        let rows: Vec<_> = groups
            .into_iter()
            .filter(|group| {
                use crate::GroupKind::*;
                matches!(
                    (self.app.category, group.2),
                    (Category::Caches, Browser | App) | (Category::Temporary, Temporary)
                )
            })
            .collect();
        let clip = rf(frame.left + 4.0, top, frame.right - 4.0, bottom);
        self.app.detail_bounds = clip;
        let content = match &detail {
            Some((_, paths, _)) => 32.0 + paths.len() as f32 * 52.0,
            None => rows.len() as f32 * 51.0,
        };
        let offset = self.scroll_area(top, bottom, content, true);
        let old_clip = self.clip;
        self.clip = clip;
        app2d::push_clip(clip);
        if let Some((_, paths, size)) = detail {
            left(
                &format!("{} · Dossiers analysés", bytes(size)),
                Font::Medium,
                13,
                rf(left_edge, top - offset, right_edge, top - offset + 32.0),
                self.p.muted,
            );
            for (index, path) in paths.into_iter().enumerate() {
                let y = top + 32.0 - offset + index as f32 * 52.0;
                let row = rf(left_edge, y, right_edge, y + 51.0);
                if row.bottom >= top && row.top < bottom {
                    self.path_row(row, &path, None);
                }
            }
        } else if rows.is_empty() {
            left(
                "Aucun fichier récupérable.",
                Font::Text,
                14,
                rf(left_edge, top + 6.0, right_edge, top + 38.0),
                self.p.muted,
            );
        } else {
            for (index, (id, name, _, size, files)) in rows.into_iter().enumerate() {
                let y = top - offset + index as f32 * 51.0;
                let row = rf(left_edge, y, right_edge, y + 50.0);
                if row.bottom < top || row.top >= bottom {
                    continue;
                }
                let (hot, focus) = self.interactive(row, Action::Detail(id.clone()));
                self.highlight(row, hot, focus, 7.0);
                let check = rf(left_edge + 2.0, y + 6.0, left_edge + 30.0, y + 44.0);
                let (hot, focus) = if files > 0 && !self.app.cleaning && !self.app.refreshing {
                    self.interactive(check, Action::ToggleGroup(id.clone()))
                } else {
                    (false, false)
                };
                checkbox(
                    rf(left_edge + 5.0, y + 16.0, left_edge + 23.0, y + 34.0),
                    files > 0,
                    self.app.selected.contains(&id),
                    false,
                    hot || focus,
                    &self.p,
                );
                left_label(
                    &name,
                    rf(left_edge + 35.0, y, right_edge - 77.0, y + 50.0),
                    self.p.ink,
                );
                right_label(
                    &bytes(size),
                    rf(right_edge - 83.0, y, right_edge - 18.0, y + 50.0),
                    self.p.muted,
                );
                chevron(
                    rf(right_edge - 17.0, y, right_edge, y + 50.0),
                    &self.p,
                    false,
                );
                line(
                    pt(left_edge, y + 50.0),
                    pt(right_edge, y + 50.0),
                    self.p.border,
                    1.0,
                );
            }
        }
        app2d::pop_clip();
        self.clip = old_clip;
        self.scrollbar(clip, offset, self.app.detail_scroll_max, true);
    }

    fn recycle_list(&mut self, frame: RectF) {
        let bins: Vec<_> = self.app.recycle_bins().cloned().collect();
        let top = frame.top;
        let x = frame.left;
        let end = frame.right;
        let status = if self.app.recycle_busy {
            Some("Vidage de la corbeille en cours…")
        } else {
            self.app.recycle_status.as_deref()
        };
        if let Some(status) = status {
            left(
                status,
                Font::Text,
                13,
                rf(x, top + 2.0, end, top + 28.0),
                self.p.muted,
            );
        }
        let button_top = top + if status.is_some() { 30.0 } else { 12.0 };
        self.button(
            rf(x, button_top, (x + 174.0).min(end), button_top + 32.0),
            "Ouvrir la corbeille",
            None,
            (!self.app.recycle_busy).then_some(Action::RecycleBin),
            false,
        );
        let rows_top = button_top + 41.0;
        if bins.is_empty() {
            if self.app.report.is_some() {
                left(
                    "Corbeille indisponible.",
                    Font::Text,
                    14,
                    rf(x, rows_top, end, rows_top + 32.0),
                    self.p.muted,
                );
            }
            return;
        }
        let clip = rf(x, rows_top, end, frame.bottom);
        if clip.bottom <= clip.top {
            return;
        }
        self.app.detail_bounds = clip;
        let offset = self.scroll_area(clip.top, clip.bottom, bins.len() as f32 * 51.0, true);
        let old_clip = self.clip;
        self.clip = clip;
        app2d::push_clip(clip);
        for (index, bin) in bins.into_iter().enumerate() {
            let y = rows_top + index as f32 * 51.0 - offset;
            if y + 51.0 < clip.top || y >= clip.bottom {
                continue;
            }
            let name = self
                .app
                .volumes
                .iter()
                .find(|volume| volume.root.to_string_lossy().starts_with(&bin.drive))
                .map(volume_name)
                .unwrap_or_else(|| bin.drive.clone());
            left(
                &name,
                Font::Medium,
                15,
                rf(x, y, end - 87.0, y + 24.0),
                self.p.ink,
            );
            let summary = format!(
                "{} · {}",
                count(bin.files, "élément", "éléments"),
                bytes(bin.bytes)
            );
            left(
                &summary,
                Font::Text,
                13,
                rf(x, y + 24.0, end - 87.0, y + 45.0),
                self.p.muted,
            );
            let action = (bin.files > 0
                && !self.app.refreshing
                && !self.app.cleaning
                && !self.app.recycle_busy)
                .then_some(Action::ConfirmRecycle(bin));
            self.button(
                rf(end - 77.0, y + 9.0, end - 8.0, y + 41.0),
                "Vider…",
                None,
                action,
                false,
            );
            line(pt(x, y + 50.0), pt(end - 7.0, y + 50.0), self.p.border, 1.0);
        }
        app2d::pop_clip();
        self.clip = old_clip;
        self.scrollbar(clip, offset, self.app.detail_scroll_max, true);
    }
    fn cleanup_footer(&mut self) {
        let y = self.height - FOOTER;
        let left_edge = self.side + 23.0;
        let right_edge = self.width - 22.0;
        let button = rf(right_edge - 144.0, y + 17.0, right_edge, y + 59.0);
        let (size, files) = self.app.selected_summary();
        let p = &self.p;
        fill(rf(self.side, y, self.width, self.height), p.header, 0.0);
        line(pt(self.side, y), pt(self.width, y), p.border, 1.0);
        if let Some(result) = &self.app.cleaned {
            left(
                &format!("{} supprimés", bytes(result.deleted_bytes)),
                Font::Head,
                22,
                rf(left_edge, y + 7.0, button.left - 10.0, y + 41.0),
                p.ink,
            );
            let mut summary = count(
                result.deleted_files,
                "fichier supprimé",
                "fichiers supprimés",
            );
            if result.skipped_files > 0 {
                summary.push_str(&format!(
                    " · {}",
                    count(result.skipped_files, "fichier ignoré", "fichiers ignorés")
                ));
            }
            left(
                &summary,
                Font::Text,
                13,
                rf(left_edge, y + 40.0, button.left - 10.0, y + 62.0),
                p.muted,
            );
        } else {
            let summary = if self.app.cleaning {
                "Nettoyage en cours…".into()
            } else {
                format!("{} sélectionnés", bytes(size))
            };
            left(
                &summary,
                Font::Head,
                24,
                rf(left_edge, y, button.left - 10.0, y + FOOTER),
                p.ink,
            );
        }
        let action =
            (!self.app.cleaning && !self.app.refreshing && !self.app.recycle_busy && files > 0)
                .then_some(Action::Confirm);
        self.button(button, "Nettoyer", None, action, true);
    }

    fn confirmation(&mut self) {
        self.app.hits.clear();
        let (size, files) = self.app.selected_summary();
        let p = &self.p;
        fill(
            rf(0.0, 0.0, self.width, self.height),
            col(0.04, 0.025, 0.10, if p.dark { 0.73 } else { 0.49 }),
            0.0,
        );
        let x = self.width / 2.0 - 220.0;
        let y = self.height / 2.0 - 102.0;
        let dialog = rf(x, y, x + 440.0, y + 204.0);
        fill(dialog, p.panel, 18.0);
        stroke_rect(dialog, p.border, 18.0, 1.0);
        let (title, first_line, second_line, confirm, action) =
            if let Some(bin) = &self.app.recycle_confirmation {
                (
                    format!("Vider la corbeille de {} ?", bin.drive),
                    format!(
                        "{} · {} sur ce disque.",
                        count(bin.files, "élément", "éléments"),
                        bytes(bin.bytes)
                    ),
                    "Les éléments seront supprimés définitivement.".to_string(),
                    "Vider",
                    Action::EmptyRecycle,
                )
            } else {
                (
                    "Supprimer les fichiers sélectionnés ?".to_string(),
                    if files == 1 {
                        "1 fichier sera supprimé définitivement.".into()
                    } else {
                        format!("{files} fichiers seront supprimés définitivement.")
                    },
                    format!("Taille des fichiers sélectionnés · {}", bytes(size)),
                    "Nettoyer",
                    Action::Clean,
                )
            };
        left(
            &title,
            Font::Head,
            23,
            rf(x + 23.0, y + 18.0, x + 417.0, y + 59.0),
            p.ink,
        );
        left(
            &first_line,
            Font::Text,
            15,
            rf(x + 23.0, y + 63.0, x + 417.0, y + 92.0),
            p.ink,
        );
        left(
            &second_line,
            Font::Text,
            14,
            rf(x + 23.0, y + 92.0, x + 417.0, y + 119.0),
            p.muted,
        );
        self.button(
            rf(x + 176.0, y + 142.0, x + 289.0, y + 181.0),
            "Annuler",
            None,
            Some(Action::CancelConfirmation),
            false,
        );
        self.button(
            rf(x + 299.0, y + 142.0, x + 418.0, y + 181.0),
            confirm,
            None,
            Some(action),
            true,
        );
    }
    fn storage(&mut self) {
        let Some(volume) = self.app.storage_volume().cloned() else {
            let message = match &self.app.unavailable_drive {
                Some(drive) => format!("Le disque {drive} est indisponible."),
                None if self.app.refreshing => "Recherche des disques…".into(),
                None => "Aucun disque détecté.".into(),
            };
            self.empty(&message);
            return;
        };
        let x = self.side + 23.0;
        let edge = self.width - 23.0;
        let connected = volume.connected;
        let active = self
            .app
            .scan
            .as_ref()
            .is_some_and(|(id, _)| id == &volume.id);
        let cancelling = self
            .app
            .scan
            .as_ref()
            .is_some_and(|(_, cancel)| cancel.load(std::sync::atomic::Ordering::Relaxed));
        let progress = self.app.progress.as_ref().filter(|_| active);
        let saved = self.app.saved_storage.get(&volume.id);
        let status = if let Some(other) = self.app.scan.as_ref().filter(|_| !active) {
            let label = self
                .app
                .volumes
                .iter()
                .find(|v| v.id == other.0)
                .map(volume_name);
            label
                .map(|name| format!("Analyse en cours sur {name}."))
                .unwrap_or_else(|| "Analyse en cours sur un autre disque.".into())
        } else if let Some(error) = self.app.storage_error.get(&volume.id) {
            error.clone()
        } else if !connected {
            "Ce disque est indisponible.".into()
        } else if cancelling && active {
            "Annulation en cours…".into()
        } else if let Some(progress) = progress {
            let mode = if progress.incremental {
                "Actualisation NTFS"
            } else {
                "Analyse complète"
            };
            format!(
                "{mode} · {} examinés · {} ignorés",
                count(progress.visited, "élément", "éléments"),
                count(progress.skipped, "élément", "éléments")
            )
        } else if active {
            "Analyse du disque en cours…".into()
        } else if let Some(saved) = saved {
            format!(
                "Dernière analyse le {} · {} ignorés",
                date(saved.snapshot.scanned_at),
                count(saved.snapshot.skipped, "élément", "éléments")
            )
        } else {
            "Lancez une analyse pour afficher les dossiers les plus volumineux.".into()
        };
        let folders: Vec<_> = if let Some(progress) = progress {
            progress
                .folders
                .iter()
                .map(|folder| (folder.path.clone(), folder.bytes))
                .collect()
        } else {
            saved
                .into_iter()
                .flat_map(|scan| &scan.snapshot.folders)
                .map(|folder| (folder.path.clone(), folder.bytes))
                .collect()
        };
        let card = rf(x, HEADER + 20.0, edge, 214.0);
        let p = &self.p;
        fill(card, p.panel, 12.0);
        stroke_rect(card, p.border, 12.0, 1.0);
        drive_icon(rf(x + 15.0, card.top + 17.0, x + 62.0, card.top + 55.0), p);
        left(
            &volume_name(&volume),
            Font::Head,
            24,
            rf(x + 77.0, card.top + 10.0, edge - 170.0, card.top + 44.0),
            p.ink,
        );
        let used = volume.total_bytes.saturating_sub(volume.free_bytes);
        let capacity = if connected {
            format!(
                "{} utilisés sur {} · {} libres",
                bytes(used),
                bytes(volume.total_bytes),
                bytes(volume.free_bytes)
            )
        } else {
            "Capacité indisponible".into()
        };
        left(
            &capacity,
            Font::Text,
            14,
            rf(x + 77.0, card.top + 45.0, edge - 16.0, card.top + 68.0),
            p.muted,
        );
        meter(
            rf(x + 17.0, card.top + 78.0, edge - 17.0, card.top + 89.0),
            used,
            volume.total_bytes,
            p,
        );
        left(
            &status,
            Font::Text,
            13,
            rf(x + 17.0, card.top + 95.0, edge - 14.0, card.bottom - 6.0),
            p.muted,
        );
        let button = rf(edge - 159.0, card.top + 12.0, edge - 15.0, card.top + 46.0);
        if active {
            self.button(
                button,
                "Annuler l’analyse",
                None,
                (!cancelling).then_some(Action::CancelScan),
                false,
            );
        } else {
            self.button(
                button,
                if saved.is_some() {
                    "Relancer l’analyse"
                } else {
                    "Analyser"
                },
                None,
                (connected && self.app.scan.is_none()).then_some(Action::ScanStorage),
                true,
            );
        }

        let top = 273.0;
        left(
            "Dossiers volumineux",
            Font::Head,
            21,
            rf(x, 227.0, edge - 105.0, top - 2.0),
            self.p.ink,
        );
        right(
            "Taille logique",
            Font::Text,
            13,
            rf(edge - 103.0, 227.0, edge, top - 2.0),
            self.p.muted,
        );
        self.folder_list(top, folders, connected, active);
    }

    fn history(&mut self) {
        let Some(volume) = self.app.storage_volume() else {
            self.empty("Aucun disque détecté.");
            return;
        };
        let x = self.side + 23.0;
        let edge = self.width - 23.0;
        let result = self.app.saved_storage.get(&volume.id);
        let previous = result.and_then(|result| result.previous_scan_at);
        let summary = match (previous, result) {
            (Some(previous), Some(result)) => format!(
                "Comparaison du {} et du {}",
                date(previous),
                date(result.snapshot.scanned_at)
            ),
            (None, Some(_)) => {
                "Une deuxième analyse de ce disque permettra d’afficher les écarts.".into()
            }
            _ => "Lancez une première analyse depuis Stockage.".into(),
        };
        left(
            "Depuis la dernière analyse",
            Font::Head,
            25,
            rf(x, 76.0, edge, 116.0),
            self.p.ink,
        );
        left(
            &summary,
            Font::Text,
            15,
            rf(x, 116.0, edge, 150.0),
            self.p.muted,
        );
        let connected = volume.connected;
        let changes: Vec<_> = result
            .into_iter()
            .flat_map(|result| &result.changes)
            .map(|change| {
                let grew = change.current_bytes >= change.previous_bytes;
                let size = change.current_bytes.abs_diff(change.previous_bytes);
                let amount = format!("{}{}", if grew { "+" } else { "−" }, bytes(size));
                let label = format!(
                    "{} → {}    {amount}",
                    bytes(change.previous_bytes),
                    bytes(change.current_bytes)
                );
                (change.path.clone(), label, change.current_bytes != 0)
            })
            .collect();
        let top = 168.0;
        if changes.is_empty() {
            if previous.is_some() {
                left(
                    "Aucun changement mesuré.",
                    Font::Text,
                    15,
                    rf(x, top, edge, top + 48.0),
                    self.p.muted,
                );
            } else {
                self.button(
                    rf(x, top, x + 155.0, top + 36.0),
                    "Ouvrir Stockage",
                    None,
                    Some(Action::Navigate(Page::Storage)),
                    false,
                );
            }
            return;
        }
        let body = rf(x, top, edge, self.height - 18.0);
        let offset = self.scroll_area(body.top, body.bottom, changes.len() as f32 * 53.0, false);
        self.clip = body;
        app2d::push_clip(body);
        for (i, (path, label, present)) in changes.into_iter().enumerate() {
            let y = top + i as f32 * 53.0 - offset;
            if y + 53.0 >= body.top && y < body.bottom {
                self.path_row(
                    rf(x, y, edge, y + 52.0),
                    &path,
                    Some((&label, connected && present)),
                );
            }
        }
        app2d::pop_clip();
        self.scrollbar(body, offset, self.app.scroll_max, false);
    }

    fn folder_list(
        &mut self,
        top: f32,
        folders: Vec<(std::path::PathBuf, u64)>,
        connected: bool,
        active: bool,
    ) {
        let body = rf(self.side + 23.0, top, self.width - 23.0, self.height - 18.0);
        if folders.is_empty() {
            left(
                if active {
                    "Recherche des dossiers…"
                } else {
                    "Aucun dossier à afficher."
                },
                Font::Text,
                15,
                rf(body.left, top, body.right, top + 43.0),
                self.p.muted,
            );
            return;
        }
        let offset = self.scroll_area(body.top, body.bottom, folders.len() as f32 * 53.0, false);
        self.clip = body;
        app2d::push_clip(body);
        for (i, (path, size)) in folders.into_iter().enumerate() {
            let y = top + i as f32 * 53.0 - offset;
            if y + 53.0 >= body.top && y < body.bottom {
                self.path_row(
                    rf(body.left, y, body.right, y + 52.0),
                    &path,
                    Some((&bytes(size), connected)),
                );
            }
        }
        app2d::pop_clip();
        self.scrollbar(body, offset, self.app.scroll_max, false);
    }

    fn path_row(&mut self, row: RectF, path: &Path, size: Option<(&str, bool)>) {
        let label_end = row.right - if size.is_some() { 185.0 } else { 21.0 };
        let can_open = size.is_none_or(|(_, can_open)| can_open);
        if can_open {
            let (hot, focus) = self.interactive(row, Action::Open(path.to_path_buf()));
            self.highlight(row, hot, focus, 8.0);
        }
        let p = &self.p;
        let display = path.display().to_string();
        let name = path
            .file_name()
            .map(|value| value.to_string_lossy())
            .unwrap_or_else(|| display.as_str().into());
        folder_icon(
            rf(
                row.left + 5.0,
                row.top + 15.0,
                row.left + 27.0,
                row.top + 34.0,
            ),
            p,
        );
        left(
            &name,
            Font::Medium,
            15,
            rf(row.left + 37.0, row.top + 3.0, label_end, row.top + 27.0),
            p.ink,
        );
        left(
            &display,
            Font::Text,
            12,
            rf(row.left + 37.0, row.top + 25.0, label_end, row.bottom - 3.0),
            p.muted,
        );
        if let Some((size, _)) = size {
            right(
                size,
                Font::Medium,
                14,
                rf(label_end + 5.0, row.top, row.right - 21.0, row.bottom),
                p.ink,
            );
        }
        if can_open {
            chevron(
                rf(row.right - 20.0, row.top, row.right - 4.0, row.bottom),
                p,
                false,
            );
        }
        line(
            pt(row.left, row.bottom),
            pt(row.right, row.bottom),
            p.border,
            1.0,
        );
    }

    fn empty(&self, message: &str) {
        label(
            message,
            Font::Text,
            17,
            Align::Center,
            rf(self.side + 15.0, HEADER, self.width - 15.0, self.height),
            self.p.muted,
        );
    }
}

fn date(ts: u64) -> String {
    use comum::windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use comum::windows::Win32::System::Time::{
        FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime,
    };
    let units = ts.saturating_add(11_644_473_600).saturating_mul(10_000_000);
    let stamp = FILETIME {
        dwLowDateTime: units as u32,
        dwHighDateTime: (units >> 32) as u32,
    };
    let mut time = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        if FileTimeToSystemTime(&stamp, &mut time).is_err() {
            return "—".into();
        }
        if SystemTimeToTzSpecificLocalTime(None, &time, &mut local).is_err() {
            local = time;
        }
    }
    format!(
        "{:02}/{:02}/{} à {:02}:{:02}",
        local.wDay, local.wMonth, local.wYear, local.wHour, local.wMinute
    )
}

fn left_label(value: &str, rect: RectF, color: Cor) {
    left(value, Font::Medium, 16, rect, color);
}

fn right_label(value: &str, rect: RectF, color: Cor) {
    right(value, Font::Text, 15, rect, color);
}

fn folder_icon(rect: RectF, p: &Palette) {
    let h = rect.bottom - rect.top;
    let w = rect.right - rect.left;
    fill(
        rf(
            rect.left,
            rect.top,
            rect.left + w * 0.45,
            rect.top + h * 0.45,
        ),
        color(if p.dark { 0x4AB3E7 } else { 0x43A8EA }),
        3.0,
    );
    let body = rf(rect.left, rect.top + h * 0.18, rect.right, rect.bottom);
    gradient(
        body,
        3.5,
        pt(body.left, body.top),
        pt(body.left, body.bottom),
        &[
            (0.0, color(if p.dark { 0x70D4FC } else { 0x67C9FA })),
            (1.0, color(if p.dark { 0x42AFEA } else { 0x319FDF })),
        ],
    );
}

fn drive_icon(rect: RectF, p: &Palette) {
    let center = (rect.left + rect.right) * 0.5;
    let case = rf(rect.left, rect.top + 7.0, rect.right, rect.bottom);
    gradient(
        case,
        7.0,
        pt(rect.left, rect.top),
        pt(rect.left, rect.bottom),
        &[
            (0.0, color(if p.dark { 0x656773 } else { 0xA8AAB9 })),
            (1.0, color(if p.dark { 0x343542 } else { 0x858897 })),
        ],
    );
    let face = rf(
        rect.left + 2.0,
        rect.top,
        rect.right - 2.0,
        rect.bottom - 11.0,
    );
    gradient(
        face,
        5.0,
        pt(rect.left, rect.top),
        pt(rect.right, rect.bottom - 9.0),
        &[
            (0.0, color(if p.dark { 0xA8ABBA } else { 0xF5F5FB })),
            (1.0, color(if p.dark { 0x777A8A } else { 0xCFD0DF })),
        ],
    );
    let pips = color(if p.dark { 0x424556 } else { 0xAEB1BE });
    line(
        pt(center - 8.0, rect.top + 11.0),
        pt(center + 8.0, rect.top + 11.0),
        pips,
        1.0,
    );
    line(
        pt(center - 8.0, rect.top + 15.0),
        pt(center + 8.0, rect.top + 15.0),
        pips,
        1.0,
    );
    circle(
        pt(rect.right - 8.0, rect.bottom - 5.0),
        1.7,
        color(0x71E5CE),
        true,
        1.0,
    );
}

fn broom(c: Ponto, ink: Cor) {
    let points = [
        pt(c.x + 8.0, c.y - 11.0),
        pt(c.x + 1.0, c.y + 1.0),
        pt(c.x + 4.0, c.y + 3.0),
        pt(c.x - 1.0, c.y + 10.0),
        pt(c.x - 10.0, c.y + 5.0),
        pt(c.x - 4.0, c.y - 2.0),
        pt(c.x + 1.0, c.y + 1.0),
    ];
    for ends in points.windows(2) {
        line(ends[0], ends[1], ink, 1.6);
    }
    line(pt(c.x - 7.0, c.y + 6.0), pt(c.x - 4.0, c.y + 2.0), ink, 1.2);
}

fn checkbox(rect: RectF, enabled: bool, checked: bool, partial: bool, focused: bool, p: &Palette) {
    let active = checked || partial;
    if active {
        fill(rect, p.button, 4.0);
    }
    let muted = opacity(p.muted, if enabled { 0.70 } else { 0.36 });
    stroke_rect(
        rect,
        if focused || active { p.accent } else { muted },
        4.0,
        if focused { 1.8 } else { 1.0 },
    );
    let x = rect.left + 4.0;
    let y = (rect.top + rect.bottom) / 2.0;
    let white = color(0xFFFFFF);
    if checked {
        line(pt(x, y), pt(x + 3.0, y + 3.0), white, 2.0);
        line(
            pt(x + 3.0, y + 3.0),
            pt(rect.right - 4.0, y - 4.0),
            white,
            2.0,
        );
    } else if partial {
        line(pt(x, y), pt(rect.right - 4.0, y), white, 2.0);
    }
}

pub(crate) fn paint() {
    if !app2d::begin_paint() {
        return;
    }
    let bounds = app2d::size();
    let app = state();
    app.hits.clear();
    app.scroll_max = 0.0;
    app.detail_scroll_max = 0.0;
    app.detail_bounds = rf(0.0, 0.0, 0.0, 0.0);
    app.scrollbar = None;
    app.detail_scrollbar = None;
    let p = Palette::new(&app.accent, app.dark);
    app2d::clear(p.base);
    let mut view = View {
        app,
        p,
        width: bounds.width,
        height: bounds.height,
        side: (bounds.width * 0.204).clamp(182.0, 230.0),
        clip: rf(0.0, 0.0, bounds.width, bounds.height),
    };
    view.sidebar();
    view.header();
    match view.app.page {
        Page::Overview => view.overview(),
        Page::Cleanup => view.cleanup(),
        Page::Storage => view.storage(),
        Page::History => view.history(),
    }
    if view.app.confirmation {
        view.clip = rf(0.0, 0.0, bounds.width, bounds.height);
        view.confirmation();
    }
    app2d::end_paint();
}
