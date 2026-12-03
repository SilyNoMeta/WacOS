use super::*;
use comum::app2d::{self, circle, fill, fmt_full, line, stroke_rect, text};
use comum::windows::Win32::Graphics::Direct2D::Common::D2D1_GRADIENT_STOP;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::DirectWrite::*;
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::path::Path;

const BAR: f32 = 42.0;
const SIDE: f32 = 172.0;
const INSET: f32 = 22.0;
const GAP: f32 = 18.0;
const SPLIT: f32 = 1020.0;

pub struct Resources {
    target: Option<ID2D1RenderTarget>,
    images: HashMap<PathBuf, Option<ID2D1Bitmap>>,
    body: IDWriteTextFormat,
    label: IDWriteTextFormat,
    small: IDWriteTextFormat,
    section: IDWriteTextFormat,
    title: IDWriteTextFormat,
    detail: IDWriteTextFormat,
    center: IDWriteTextFormat,
    wrap: IDWriteTextFormat,
}

impl Resources {
    pub fn new() -> Self {
        let fmt = |size, weight, alignment, wrap| fmt_full(size, weight, alignment, wrap, None);
        let normal = DWRITE_FONT_WEIGHT_NORMAL;
        let semibold = DWRITE_FONT_WEIGHT_SEMI_BOLD;
        let left = DWRITE_TEXT_ALIGNMENT_LEADING;
        let center = DWRITE_TEXT_ALIGNMENT_CENTER;
        let wrap = fmt(14.0, normal, left, true);
        unsafe {
            let _ = wrap.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        }
        let ellipsis = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        let single = |size, weight, alignment| {
            let f = fmt(size, weight, alignment, false);
            unsafe {
                if let Ok(sign) = app2d::dw().CreateEllipsisTrimmingSign(&f) {
                    let _ = f.SetTrimming(&mut ellipsis.clone(), &sign);
                }
            }
            f
        };
        Self {
            target: None,
            images: HashMap::new(),
            body: single(14.0, normal, left),
            label: single(14.0, semibold, left),
            small: single(12.0, normal, left),
            section: single(26.0, DWRITE_FONT_WEIGHT_BOLD, left),
            title: single(17.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, left),
            detail: single(30.0, DWRITE_FONT_WEIGHT_BOLD, left),
            center: single(14.0, semibold, center),
            wrap,
        }
    }

    fn image(&mut self, file: &Path) -> Option<ID2D1Bitmap> {
        if self.target.as_ref() != Some(app2d::rt()) {
            self.images.clear();
            self.target = Some(app2d::rt().clone());
        }
        if self.images.len() >= 48 && !self.images.contains_key(file) {
            self.images.clear();
        }
        self.images
            .entry(file.to_path_buf())
            .or_insert_with(|| app2d::load_bitmap(file))
            .clone()
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    dark: bool,
    back: Cor,
    title: Cor,
    side: Cor,
    side_selected: Cor,
    card: Cor,
    text: Cor,
    dim: Cor,
    weak: Cor,
    rule: Cor,
    outline: Cor,
    pub field: Cor,
    accent: Cor,
}

fn rgb(hex: u32) -> Cor {
    col(
        (hex >> 16) as f32 / 255.0,
        ((hex >> 8) & 255) as f32 / 255.0,
        (hex & 255) as f32 / 255.0,
        1.0,
    )
}

impl Palette {
    pub fn current() -> Self {
        let dark = app2d::dark();
        let c = |d, l| rgb(if dark { d } else { l });
        Self {
            dark,
            back: c(0x1e1f26, 0xf6f6f9),
            title: c(0x292a34, 0xefeff4),
            side: c(0x141a2e, 0xe9ebf5),
            side_selected: c(0x314579, 0xd1e1ff),
            card: c(0x2a2d37, 0xf0f0f5),
            text: c(0xf7f8ff, 0x141824),
            dim: c(0xc5c8d6, 0x4f566b),
            weak: c(0x9ca3bb, 0x606a83),
            rule: c(0x393e50, 0xd9dce6),
            outline: c(0x44495c, 0xd0d5e4),
            field: c(0x303343, 0xffffff),
            accent: c(0x4895ff, 0x0071f2),
        }
    }
}

fn opacity(color: Cor, alpha: f32) -> Cor {
    Cor { a: alpha, ..color }
}

fn width(r: RectF) -> f32 {
    r.right - r.left
}
fn height(r: RectF) -> f32 {
    r.bottom - r.top
}

fn inset(r: RectF, n: f32) -> RectF {
    rf(r.left + n, r.top + n, r.right - n, r.bottom - n)
}

fn point(bounds: RectF, command: Action, p: Palette) {
    if state().focused.as_ref() == Some(&command) {
        stroke_rect(bounds, p.accent, 6.0, 1.5);
    }
    state().points.push((bounds, command));
}

fn hovered(action: &Action) -> bool {
    state().hover.as_ref() == Some(action)
}

fn gradient(r: RectF, from: Cor, to: Cor) {
    let rt = app2d::rt();
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: from,
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: to,
        },
    ];
    unsafe {
        if let Ok(collection) =
            rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: pt(r.left, r.top),
                endPoint: pt(r.left, r.bottom),
            };
            if let Ok(brush) = rt.CreateLinearGradientBrush(&props, None, &collection) {
                rt.FillRectangle(&r, &brush);
            }
        }
    }
}

fn picture(bitmap: &ID2D1Bitmap, r: RectF, radius: f32, contain: bool) {
    if width(r) <= 0.0 || height(r) <= 0.0 {
        return;
    }
    let rt = app2d::rt();
    unsafe {
        let size = bitmap.GetSize();
        let (sc_x, sc_y) = (width(r) / size.width, height(r) / size.height);
        let (src, dest) = if contain {
            let scale = sc_x.min(sc_y);
            let (w, h) = (size.width * scale, size.height * scale);
            let (x, y) = (r.left + (width(r) - w) / 2.0, r.top + (height(r) - h) / 2.0);
            (
                rf(0.0, 0.0, size.width, size.height),
                rf(x, y, x + w, y + h),
            )
        } else {
            let scale = sc_x.max(sc_y);
            let source_w = width(r) / scale;
            let source_h = height(r) / scale;
            let (x, y) = (
                (size.width - source_w) * 0.55,
                (size.height - source_h) / 2.0,
            );
            (rf(x, y, x + source_w, y + source_h), r)
        };
        let clip = if let Ok(shape) =
            app2d::d2d().CreateRoundedRectangleGeometry(&rr(r, radius, radius))
        {
            let mut params = D2D1_LAYER_PARAMETERS {
                contentBounds: r,
                geometricMask: ManuallyDrop::new(Some(shape.into())),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: mat::ident(),
                opacity: 1.0,
                opacityBrush: ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS_NONE,
            };
            rt.PushLayer(&params, None);
            ManuallyDrop::drop(&mut params.geometricMask);
            true
        } else {
            false
        };
        rt.DrawBitmap(
            bitmap,
            Some(&dest),
            1.0,
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            Some(&src),
        );
        if clip {
            rt.PopLayer();
        }
    }
}

pub fn store_label(store: Store) -> String {
    if store == Store::Local {
        t("Pasta", "Folder", "Dossier")
    } else {
        store.label().to_owned()
    }
}

fn label(value: &str, r: RectF, c: Cor) {
    text(value, &state().view.label, r, c);
}
fn small(value: &str, r: RectF, c: Cor) {
    text(value, &state().view.small, r, c);
}
fn body(value: &str, r: RectF, c: Cor) {
    text(value, &state().view.body, r, c);
}
fn center(value: &str, r: RectF, c: Cor) {
    text(value, &state().view.center, r, c);
}

#[derive(Clone, Copy)]
enum Icon {
    Controller,
    Library,
    Star,
    Stack,
    Folder,
    Gear,
    More,
    Back,
    Play,
    Close,
    Refresh,
    Search,
    Plus,
}

fn segments(center: Ponto, points: &[(f32, f32)], mult: f32, c: Cor, stroke: f32) {
    for pair in points.windows(2) {
        let p = |v: (f32, f32)| pt(center.x + v.0 * mult, center.y + v.1 * mult);
        line(p(pair[0]), p(pair[1]), c, stroke);
    }
}

fn icon(kind: Icon, at: Ponto, c: Cor, scale: f32) {
    let box_at = |x, y, w, h| {
        rf(
            at.x + x * scale,
            at.y + y * scale,
            at.x + (x + w) * scale,
            at.y + (y + h) * scale,
        )
    };
    let st = 1.35 * scale;
    let path = |items: &[(f32, f32)]| segments(at, items, scale, c, st);
    match kind {
        Icon::Search => app2d::icon_search(at, c, scale),
        Icon::Plus => app2d::icon_plus(at, c, 6.0 * scale),
        Icon::Library => {
            stroke_rect(box_at(-7.0, -7.0, 14.0, 14.0), c, 2.0, st);
            path(&[(-3.0, -4.5), (-3.0, 4.5)]);
            path(&[(1.0, -4.5), (1.0, 4.5)]);
            path(&[(3.7, -4.0), (5.0, 4.0)]);
        }
        Icon::Controller => {
            path(&[
                (-1.0, -4.5),
                (-5.3, -5.7),
                (-8.1, -3.6),
                (-10.0, 2.4),
                (-9.0, 6.0),
                (-6.3, 5.5),
                (-3.0, 2.8),
                (3.0, 2.8),
                (6.3, 5.5),
                (9.0, 6.0),
                (10.0, 2.4),
                (8.1, -3.6),
                (5.3, -5.7),
                (1.0, -4.5),
                (-1.0, -4.5),
            ]);
            path(&[(-6.6, -0.6), (-2.2, -0.6)]);
            path(&[(-4.4, -2.8), (-4.4, 1.6)]);
            circle(
                pt(at.x + 3.2 * scale, at.y + 0.1 * scale),
                scale,
                c,
                true,
                0.0,
            );
            circle(
                pt(at.x + 6.4 * scale, at.y - 1.4 * scale),
                scale,
                c,
                true,
                0.0,
            );
        }
        Icon::Star => {
            path(&[
                (0.0, -8.0),
                (2.3, -2.5),
                (8.0, -2.0),
                (3.7, 1.8),
                (5.0, 7.5),
                (0.0, 4.4),
                (-5.0, 7.5),
                (-3.7, 1.8),
                (-8.0, -2.0),
                (-2.3, -2.5),
                (0.0, -8.0),
            ]);
        }
        Icon::Stack => {
            path(&[
                (0.0, -7.5),
                (7.5, -3.3),
                (0.0, 0.8),
                (-7.5, -3.3),
                (0.0, -7.5),
            ]);
            path(&[(-7.5, 0.3), (0.0, 4.4), (7.5, 0.3)]);
            path(&[(-7.5, 4.0), (0.0, 8.0), (7.5, 4.0)]);
        }
        Icon::Folder => {
            path(&[
                (-8.0, 5.5),
                (-8.0, -5.5),
                (-2.3, -5.5),
                (-0.4, -3.2),
                (8.0, -3.2),
                (8.0, 5.5),
                (-8.0, 5.5),
            ]);
        }
        Icon::Gear => {
            circle(at, 5.2 * scale, c, false, st);
            circle(at, 2.0 * scale, c, false, st);
            for k in 0..8 {
                let angle = k as f32 * std::f32::consts::FRAC_PI_4;
                path(&[
                    (angle.cos() * 5.5, angle.sin() * 5.5),
                    (angle.cos() * 7.7, angle.sin() * 7.7),
                ]);
            }
        }
        Icon::More => {
            for x in [-4.0, 0.0, 4.0] {
                circle(pt(at.x + x * scale, at.y), scale, c, true, 0.0);
            }
        }
        Icon::Back => path(&[(3.0, -5.0), (-2.6, 0.0), (3.0, 5.0)]),
        Icon::Play => path(&[(-4.0, -5.3), (5.0, 0.0), (-4.0, 5.3), (-4.0, -5.3)]),
        Icon::Close => {
            path(&[(-4.0, -4.0), (4.0, 4.0)]);
            path(&[(-4.0, 4.0), (4.0, -4.0)]);
        }
        Icon::Refresh => {
            path(&[
                (5.5, -1.5),
                (3.4, -5.6),
                (-1.3, -6.8),
                (-5.4, -4.6),
                (-6.8, 0.1),
                (-4.7, 4.7),
                (0.0, 6.8),
                (5.0, 4.9),
            ]);
            path(&[(0.8, -1.3), (5.8, -1.1), (6.2, -6.2)]);
        }
    }
}

fn button(
    r: RectF,
    text_value: &str,
    kind: Option<Icon>,
    action: Action,
    primary: bool,
    p: Palette,
) {
    let hot = hovered(&action);
    let surface = if primary {
        if hot {
            rgb(0x358af8)
        } else {
            rgb(0x086ef1)
        }
    } else if hot {
        p.side_selected
    } else {
        p.field
    };
    let fg = if primary { rgb(0xffffff) } else { p.text };
    fill(r, surface, 8.0);
    if !primary {
        stroke_rect(r, p.outline, 8.0, 0.8);
    }
    if let Some(kind) = kind {
        let x = if text_value.is_empty() {
            (r.left + r.right) / 2.0
        } else {
            r.left + 18.0
        };
        icon(kind, pt(x, (r.top + r.bottom) / 2.0), fg, 1.0);
        if !text_value.is_empty() {
            label(
                text_value,
                rf(r.left + 33.0, r.top, r.right - 8.0, r.bottom),
                fg,
            );
        }
    } else {
        center(text_value, r, fg);
    }
    point(r, action, p);
}

fn traffic(p: Palette) {
    if app2d::modo_foto() {
        let colors = semaforo::pick(
            [rgb(0xff5d57), rgb(0xffbd2e), rgb(0x28c840)],
            semaforo::Kind::Fill,
        );
        for (i, c) in colors.into_iter().enumerate() {
            circle(pt(23.0 + 21.0 * i as f32, BAR / 2.0), 5.7, c, true, 0.0);
        }
    }
    let _ = p;
}

fn header(w: f32, p: Palette) {
    let r = rf(0.0, 0.0, w, BAR);
    fill(r, p.title, 0.0);
    line(
        pt(r.left, r.bottom - 0.5),
        pt(r.right, r.bottom - 0.5),
        p.rule,
        1.0,
    );
    center(
        &title(),
        rf(w / 2.0 - 65.0, 0.0, w / 2.0 + 65.0, BAR),
        p.text,
    );
    traffic(p);
    let encore = state()
        .encore
        .as_ref()
        .is_some_and(|available| available.rtx);
    if encore {
        let r = rf(w - 43.0, 6.0, w - 12.0, BAR - 6.0);
        app2d::bar_button(r);
        button(r, "", Some(Icon::Gear), Action::Settings, false, p);
    }
}

fn sidebar(h: f32, p: Palette) {
    let r = rf(0.0, BAR, SIDE, h);
    fill(r, p.side, 0.0);
    gradient(
        r,
        opacity(p.side_selected, if p.dark { 0.15 } else { 0.25 }),
        opacity(p.side, 0.0),
    );
    line(pt(SIDE - 0.5, BAR), pt(SIDE - 0.5, h), p.rule, 1.0);
    icon(Icon::Controller, pt(35.0, 84.0), p.text, 1.45);
    text(
        &title(),
        &state().view.title,
        rf(57.0, 65.0, 166.0, 103.0),
        p.text,
    );
    for (i, (page, icon_kind, value)) in [
        (
            Page::Library,
            Icon::Library,
            t("Biblioteca", "Library", "Bibliothèque"),
        ),
        (
            Page::Favorites,
            Icon::Star,
            t("Favoritos", "Favorites", "Favoris"),
        ),
        (
            Page::Sources,
            Icon::Stack,
            t("Fontes", "Sources", "Sources"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let y = 124.0 + i as f32 * 39.0;
        let r = rf(8.0, y, SIDE - 8.0, y + 34.0);
        let action = Action::Page(page);
        let active = state().page == page;
        if active || hovered(&action) {
            fill(
                r,
                if active {
                    p.side_selected
                } else {
                    opacity(p.side_selected, 0.62)
                },
                8.0,
            );
        }
        icon(
            icon_kind,
            pt(28.0, y + 17.0),
            if active && !p.dark { p.accent } else { p.dim },
            1.0,
        );
        body(&value, rf(49.0, y, SIDE - 13.0, y + 34.0), p.text);
        point(r, action, p);
    }
}

fn split_at(w: f32) -> Option<f32> {
    (w >= SPLIT).then(|| w - (w * 0.31).clamp(345.0, 470.0))
}

pub fn detail_at(x: f32) -> bool {
    if let Some(split) = split_at(app2d::size().width) {
        x >= split
    } else {
        state().details && x >= SIDE
    }
}

fn search_toolbar(r: RectF, p: Palette) -> f32 {
    let compact = width(r) < 585.0;
    let title = match state().page {
        Page::Library => t("Biblioteca", "Library", "Bibliothèque"),
        Page::Favorites => t("Favoritos", "Favorites", "Favoris"),
        Page::Sources => t("Fontes", "Sources", "Sources"),
    };
    let top = r.top + 17.0;
    let title_right = if compact {
        r.right - 80.0
    } else {
        r.left + 208.0
    };
    text(
        &title,
        &state().view.section,
        rf(r.left + INSET, top - 4.0, title_right, top + 39.0),
        p.text,
    );
    let controls_top = if compact { top + 45.0 } else { top + 2.0 };
    let plus_y = if compact && state().page == Page::Sources {
        top + 2.0
    } else {
        controls_top
    };
    let plus = rf(
        r.right - INSET - 35.0,
        plus_y,
        r.right - INSET,
        plus_y + 34.0,
    );
    button(plus, "", Some(Icon::Plus), Action::AddFolder, false, p);
    if state().page == Page::Sources {
        let refresh = rf(plus.left - 44.0, plus.top, plus.left - 8.0, plus.bottom);
        button(refresh, "", Some(Icon::Refresh), Action::Refresh, false, p);
        return plus.bottom + 18.0;
    }
    let source = rf(
        plus.left - 130.0,
        controls_top,
        plus.left - 9.0,
        controls_top + 34.0,
    );
    let value = state()
        .filter
        .map(store_label)
        .unwrap_or_else(|| t("Neste PC", "On this PC", "Sur ce PC"));
    button(source, "", None, Action::SourceFilter, false, p);
    label(
        &value,
        rf(
            source.left + 12.0,
            source.top,
            source.right - 24.0,
            source.bottom,
        ),
        p.text,
    );
    segments(
        pt(source.right - 15.0, source.top + 17.0),
        &[(-4.0, -2.0), (0.0, 2.0), (4.0, -2.0)],
        1.0,
        p.dim,
        1.3,
    );
    let search = rf(
        if compact {
            r.left + INSET
        } else {
            (source.left - 225.0).max(title_right)
        },
        controls_top,
        source.left - 8.0,
        controls_top + 34.0,
    );
    fill(search, p.field, 8.0);
    stroke_rect(search, p.outline, 8.0, 0.8);
    icon(
        Icon::Search,
        pt(search.left + 17.0, search.top + 17.0),
        p.weak,
        0.9,
    );
    if app2d::s().field.h.is_invalid() {
        let query = state().search.clone();
        let (value, color) = if query.is_empty() {
            (t("Buscar", "Search", "Rechercher"), p.weak)
        } else {
            (query, p.text)
        };
        body(
            &value,
            rf(
                search.left + 34.0,
                search.top,
                search.right - 7.0,
                search.bottom,
            ),
            color,
        );
    }
    point(search, Action::Search, p);
    controls_top + 51.0
}

fn placeholder(r: RectF, game: &Game, p: Palette) {
    fill(r, p.card, 10.0);
    if let Some(bitmap) = game
        .executable
        .as_ref()
        .and_then(|path| app2d::icon_bitmap(&path.to_string_lossy(), true))
    {
        let x = (r.left + r.right) / 2.0;
        let y = r.top + height(r) * 0.45;
        picture(
            &bitmap,
            rf(x - 24.0, y - 24.0, x + 24.0, y + 24.0),
            6.0,
            true,
        );
    } else {
        icon(
            Icon::Controller,
            pt((r.left + r.right) / 2.0, r.top + height(r) * 0.44),
            p.weak,
            2.6,
        );
    }
    center(
        &game.name,
        rf(
            r.left + 12.0,
            r.top + height(r) * 0.64,
            r.right - 12.0,
            r.top + height(r) * 0.82,
        ),
        p.dim,
    );
}

fn installation(game: &Game) -> Option<encore::InstallKind> {
    let a = state();
    a.prefs
        .encore_enabled
        .then(|| a.installed.get(&game.id).copied())
        .flatten()
}

fn encore_chip(r: RectF, label: &str, p: Palette) {
    let bg = if p.dark { rgb(0x183827) } else { rgb(0xd5f3df) };
    let text_color = if p.dark { rgb(0xa3efb2) } else { rgb(0x126334) };
    fill(r, bg, 6.0);
    small(
        label,
        rf(r.left + 8.0, r.top, r.right - 6.0, r.bottom),
        text_color,
    );
}

fn gallery(r: RectF, top: f32, p: Palette) {
    let all = visible();
    let a = state();
    let free = (width(r) - 2.0 * INSET).min(752.0);
    let cols = if free >= 558.0 {
        3
    } else if free >= 311.0 {
        2
    } else {
        1
    };
    let card_w = (free - GAP * (cols - 1) as f32) / cols as f32;
    let cover_h = card_w * 1.5;
    let step = cover_h + 54.0;
    let rows = all.len().div_ceil(cols);
    let max_scroll = (rows as f32 * step - (r.bottom - top) - 9.0).max(0.0);
    a.scroll = a.scroll.min(max_scroll);
    let scroll = a.scroll;
    let highlight = a.selected.clone();
    let clip = rf(r.left, top - 5.0, r.right, r.bottom);
    app2d::push_clip(clip);
    for (index, game) in all.iter().enumerate() {
        let y = top + (index / cols) as f32 * step - scroll;
        if y >= r.bottom || y + step <= clip.top {
            continue;
        }
        let x = r.left + INSET + (index % cols) as f32 * (card_w + GAP);
        let art = rf(x, y, x + card_w, y + cover_h);
        let selected = Some(&game.id) == highlight.as_ref();
        request_art(game);
        if let Some(bitmap) = game.art.as_ref().and_then(|path| state().view.image(path)) {
            fill(art, p.card, 10.0);
            picture(&bitmap, art, 10.0, true);
        } else {
            placeholder(art, game, p);
        }
        let action = Action::Select(game.id.clone());
        if selected || hovered(&action) {
            stroke_rect(
                inset(art, -2.0),
                if selected { p.accent } else { p.weak },
                11.0,
                if selected { 2.5 } else { 1.0 },
            );
        }
        let action_rect = rf(
            art.left,
            art.top.max(clip.top),
            art.right,
            (art.bottom + 41.0).min(clip.bottom),
        );
        if height(action_rect) > 0.0 {
            point(action_rect, action, p);
        }
        let y = art.bottom;
        label(
            &game.name,
            rf(x + 2.0, y + 2.0, art.right - 34.0, y + 24.0),
            p.text,
        );
        small(
            &store_label(game.store),
            rf(x + 2.0, y + 23.0, art.right - 3.0, y + 40.0),
            p.weak,
        );
        if state().prefs.encore_chips && installation(game).is_some() {
            encore_chip(
                rf(art.right - 99.0, y + 23.0, art.right - 3.0, y + 41.0),
                "RTX Encore",
                p,
            );
        }
        let menu = rf(art.right - 28.0, y + 5.0, art.right, y + 24.0);
        if menu.top >= clip.top && menu.bottom < clip.bottom {
            button(
                menu,
                "",
                Some(Icon::More),
                Action::GameMenu(game.id.clone()),
                false,
                p,
            );
        }
    }
    app2d::pop_clip();
    if all.is_empty() {
        let x = (r.left + r.right) / 2.0;
        let y = (top + (r.bottom - top) * 0.36)
            .min(r.bottom - 125.0)
            .max(top + 20.0);
        icon(Icon::Controller, pt(x, y), p.weak, 2.6);
        let message = if state().busy {
            t(
                "Buscando jogos instalados…",
                "Looking for installed games…",
                "Recherche des jeux installés…",
            )
        } else if !state().search.trim().is_empty() || state().filter.is_some() {
            t(
                "Nenhum jogo encontrado",
                "No matching games",
                "Aucun résultat",
            )
        } else if state().page == Page::Favorites {
            t("Nenhum favorito", "No favorites yet", "Aucun favori")
        } else {
            t(
                "Nenhum jogo instalado encontrado",
                "No installed games found",
                "Aucun jeu installé détecté",
            )
        };
        center(
            &message,
            rf(r.left + 8.0, y + 28.0, r.right - 8.0, y + 55.0),
            p.text,
        );
        if !state().busy
            && state().page == Page::Library
            && state().search.is_empty()
            && state().filter.is_none()
        {
            button(
                rf(x - 88.0, y + 65.0, x + 88.0, y + 100.0),
                &t("Adicionar pasta", "Add folder", "Ajouter un dossier"),
                Some(Icon::Folder),
                Action::AddFirstFolder,
                false,
                p,
            );
        }
    }
    scrollbar(r, top, max_scroll, scroll, p);
}

fn scrollbar(r: RectF, top: f32, max_scroll: f32, scroll: f32, p: Palette) {
    if max_scroll > 0.0 {
        let full = (r.bottom - top - 9.0).max(1.0);
        let thumb = (full * full / (full + max_scroll)).max(25.0).min(full);
        let y = top + (full - thumb) * scroll / max_scroll;
        fill(
            rf(r.right - 7.0, y, r.right - 4.0, y + thumb),
            opacity(p.weak, 0.4),
            2.0,
        );
    }
}

fn sources(r: RectF, top: f32, p: Palette) {
    let folders = state().prefs.manual_folders.clone();
    let total = 355.0 + 51.0 * folders.len() as f32;
    let max_scroll = (top + total - r.bottom).max(0.0);
    let scroll = state().scroll.min(max_scroll);
    state().scroll = scroll;
    let clip = rf(r.left, top - 1.0, r.right, r.bottom);
    app2d::push_clip(clip);
    let x = r.left + INSET;
    let right = r.right - INSET;
    let mut y = top - scroll;
    let description = t(
        "Jogos instalados são descobertos no Steam, no GOG, no Epic Games e em outras lojas.",
        "Installed games are discovered across Steam, GOG, Epic Games, and other stores.",
        "Jeux détecte les installations Steam, GOG, Epic Games et d’autres boutiques.",
    );
    body(&description, rf(x, y, right, y + 28.0), p.dim);
    y += 38.0;
    for store in [
        Store::Steam,
        Store::Gog,
        Store::Epic,
        Store::Ubisoft,
        Store::Xbox,
        Store::Ea,
    ] {
        let count = state().games.iter().filter(|g| g.store == store).count();
        let row = rf(x, y, right, y + 36.0);
        fill(row, p.card, 7.0);
        label(
            &store_label(store),
            rf(x + 12.0, y, right - 100.0, row.bottom),
            p.text,
        );
        let status = if state().busy {
            "…".into()
        } else {
            format!("{count}")
        };
        center(
            &status,
            rf(right - 58.0, row.top, right - 12.0, row.bottom),
            p.dim,
        );
        y += 43.0;
    }
    y += 9.0;
    label(
        &t("Pastas adicionadas", "Added folders", "Dossiers ajoutés"),
        rf(x, y, right, y + 28.0),
        p.text,
    );
    y += 30.0;
    if folders.is_empty() {
        body(
            &t(
                "Adicione uma pasta que contenha um jogo.",
                "Add a folder containing a game.",
                "Ajoutez un dossier qui contient un jeu.",
            ),
            rf(x, y, right, y + 22.0),
            p.weak,
        );
    }
    for (index, folder) in folders.iter().enumerate() {
        let row = rf(x, y, right, y + 41.0);
        fill(row, p.card, 7.0);
        icon(Icon::Folder, pt(x + 19.0, y + 21.0), p.dim, 1.0);
        body(
            &folder.to_string_lossy(),
            rf(x + 34.0, y, right - 50.0, row.bottom),
            p.text,
        );
        if row.top >= clip.top && row.bottom < clip.bottom {
            button(
                rf(right - 36.0, y + 6.0, right - 7.0, row.bottom - 6.0),
                "",
                Some(Icon::Close),
                Action::RemoveFolder(index),
                false,
                p,
            );
        }
        y += 51.0;
    }
    app2d::pop_clip();
    scrollbar(r, top, max_scroll, scroll, p);
}

fn section(label_value: &str, x: f32, y: f32, right: f32, p: Palette) {
    text(
        label_value,
        &state().view.title,
        rf(x, y, right, y + 30.0),
        p.text,
    );
}

fn details(r: RectF, game: &Game, split: bool, p: Palette) {
    request_art(game);
    fill(r, p.back, 0.0);
    if split {
        let line_x = r.left + 0.5;
        line(pt(line_x, r.top), pt(line_x, r.bottom), p.rule, 1.0);
    }
    let top = if split { r.top } else { r.top + 43.0 };
    let hero_h = if split {
        (width(r) * 0.64).clamp(165.0, 300.0)
    } else {
        (height(r) * 0.35).clamp(128.0, 310.0)
    };
    let desc = game
        .description
        .clone()
        .filter(|value| !value.trim().is_empty());
    let card_x = r.left + INSET;
    let card_right = r.right - INSET;
    let desc_height = desc
        .as_ref()
        .map(|value| {
            let span = (width(r) - 2.0 * INSET) / 7.0;
            ((value.chars().count() as f32 / span).ceil() * 20.0 + 10.0).clamp(43.0, 150.0)
        })
        .unwrap_or(0.0);
    let capabilities = state()
        .encore
        .as_ref()
        .map(|engine| (engine.rtx, engine.cli.is_some(), engine.gui.is_some()));
    let has_cli = capabilities.is_some_and(|(rtx, cli, _)| rtx && cli);
    let engine_action = state().prefs.encore_enabled
        && capabilities.is_some_and(|(rtx, cli, gui)| rtx && (cli || gui));
    let content = hero_h + 251.0 + desc_height + if engine_action { 77.0 } else { 0.0 };
    let max_scroll = (top + content - r.bottom).max(0.0);
    state().detail_scroll = state().detail_scroll.min(max_scroll);
    let scroll = state().detail_scroll;
    if !split {
        button(
            rf(card_x, r.top + 7.0, card_x + 112.0, r.top + 38.0),
            &t("Voltar", "Back", "Retour"),
            Some(Icon::Back),
            Action::Back,
            false,
            p,
        );
    }
    app2d::push_clip(rf(r.left, top, r.right, r.bottom));
    let y = top - scroll;
    let art = rf(r.left + 1.0, y, r.right, y + hero_h);
    if let Some(bitmap) = game
        .hero
        .as_ref()
        .or(game.art.as_ref())
        .and_then(|path| state().view.image(path))
    {
        picture(&bitmap, art, 0.0, false);
        gradient(
            rf(
                art.left,
                art.bottom - hero_h * 0.43,
                art.right,
                art.bottom + 1.0,
            ),
            opacity(p.back, 0.0),
            p.back,
        );
    } else {
        placeholder(art, game, p);
        gradient(
            rf(
                art.left,
                art.bottom - hero_h * 0.36,
                art.right,
                art.bottom + 1.0,
            ),
            opacity(p.back, 0.0),
            p.back,
        );
    }
    let name_y = art.bottom - 3.0;
    let title_rect = rf(card_x, name_y, card_right, name_y + 43.0);
    text(&game.name, &state().view.detail, title_rect, p.text);
    let action_y = title_rect.bottom + 1.0;
    let favorite = state().prefs.favorites.contains(&game.id);
    let favorite_label = if favorite {
        t("Favorito", "Favorite", "Favori")
    } else {
        t("Favoritar", "Favorite", "Favori")
    };
    let star = rf(card_x, action_y, card_x + 112.0, action_y + 35.0);
    let play = rf(card_right - 113.0, action_y, card_right, action_y + 35.0);
    if action_y >= top && play.bottom <= r.bottom {
        button(
            star,
            &favorite_label,
            Some(Icon::Star),
            Action::Favorite,
            false,
            p,
        );
        if favorite {
            icon(
                Icon::Star,
                pt(star.left + 18.0, star.top + height(star) / 2.0),
                rgb(0xe4ab14),
                1.0,
            );
        }
        if app2d::modo_foto() || !matches!(game.launch, library::Launch::Unavailable) {
            button(
                play,
                &t("Jogar", "Play", "Jouer"),
                Some(Icon::Play),
                Action::Play,
                true,
                p,
            );
        } else {
            fill(play, p.card, 8.0);
            center(
                &t("Indisponível", "Unavailable", "Indisponible"),
                play,
                p.weak,
            );
        }
    }
    let desc_y = action_y + 47.0;
    if let Some(value) = desc {
        text(
            &value,
            &state().view.wrap,
            rf(card_x, desc_y, card_right, desc_y + desc_height),
            p.dim,
        );
    }
    let card_y = desc_y + desc_height + 10.0;
    let card = rf(card_x, card_y, card_right, card_y + 137.0);
    fill(card, p.card, 10.0);
    stroke_rect(card, p.outline, 10.0, 0.8);
    section(
        &t("Instalação", "Installation", "Installation"),
        card.left + 14.0,
        card.top + 7.0,
        card.right - 12.0,
        p,
    );
    let data_x = card.left + 90.0;
    for (i, (key, value)) in [
        (t("Fonte", "Source", "Source"), store_label(game.store)),
        (
            t("Pasta", "Folder", "Dossier"),
            game.install_dir.to_string_lossy().to_string(),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let row = card_y + 40.0 + i as f32 * 28.0;
        line(
            pt(card.left + 13.0, row),
            pt(card.right - 12.0, row),
            p.rule,
            1.0,
        );
        small(
            &key,
            rf(card.left + 14.0, row + 2.0, data_x - 8.0, row + 26.0),
            p.dim,
        );
        small(
            &value,
            rf(data_x, row + 2.0, card.right - 14.0, row + 26.0),
            p.text,
        );
    }
    let open = rf(
        card.left + 13.0,
        card.bottom - 37.0,
        (card.left + 170.0).min(card.right - 13.0),
        card.bottom - 9.0,
    );
    if open.top >= top && open.bottom <= r.bottom {
        button(
            open,
            &t("Abrir pasta", "Open folder", "Ouvrir le dossier"),
            Some(Icon::Folder),
            Action::Folder,
            false,
            p,
        );
    }
    if let Some(kind) = installation(game) {
        let (label, chip_width) = match kind {
            encore::InstallKind::Hub => (
                t(
                    "RTX Encore instalado",
                    "RTX Encore installed",
                    "RTX Encore installé",
                ),
                152.0,
            ),
            encore::InstallKind::Manual => (
                t(
                    "RTX Encore instalado manualmente",
                    "RTX Encore installed manually",
                    "RTX Encore installé manuellement",
                ),
                219.0,
            ),
        };
        encore_chip(
            rf(
                card_x,
                card.bottom + 13.0,
                (card_x + chip_width).min(card_right),
                card.bottom + 35.0,
            ),
            &label,
            p,
        );
    } else if engine_action {
        let busy = state().encore_busy;
        let button_y = card.bottom + 13.0;
        let bounds = rf(card_x, button_y, card_right, button_y + 32.0);
        let action = if busy {
            t(
                "Aguardando RTX Encore…",
                "Waiting for RTX Encore…",
                "Attente du Hub RTX Encore…",
            )
        } else if has_cli {
            t(
                "Preparar com RTX Encore…",
                "Prepare with RTX Encore…",
                "Préparer avec RTX Encore…",
            )
        } else {
            t("Abrir o Hub…", "Open the Hub…", "Ouvrir le Hub…")
        };
        if bounds.top >= top && bounds.bottom <= r.bottom {
            button(bounds, &action, None, Action::PrepareEncore, false, p);
        }
        if !has_cli {
            let instruction = t(
                "Selecione no Hub",
                "In the Hub, select",
                "Dans le Hub, sélectionnez",
            );
            small(
                &format!("{instruction} « {} ».", game.name),
                rf(
                    card_x,
                    bounds.bottom + 1.0,
                    card_right,
                    bounds.bottom + 24.0,
                ),
                p.dim,
            );
        }
    }
    app2d::pop_clip();
    scrollbar(r, top, max_scroll, scroll, p);
}

fn settings(w: f32, h: f32, p: Palette) {
    state().points.clear();
    fill(rf(0.0, 0.0, w, h), col(0.02, 0.03, 0.05, 0.43), 0.0);
    let (x, y) = ((w - 446.0) / 2.0, (h - 264.0) / 2.0);
    let sheet = rf(x, y, x + 446.0, y + 264.0);
    fill(inset(sheet, -5.0), col(0.0, 0.0, 0.0, 0.13), 17.0);
    fill(sheet, p.back, 13.0);
    stroke_rect(sheet, p.outline, 13.0, 1.0);
    center(
        &t("Ajustes de Jogos", "Games Settings", "Réglages de Jeux"),
        rf(x + 45.0, y, sheet.right - 45.0, y + 47.0),
        p.text,
    );
    button(
        rf(sheet.right - 39.0, y + 8.0, sheet.right - 10.0, y + 37.0),
        "",
        Some(Icon::Close),
        Action::CloseOverlay,
        false,
        p,
    );
    line(
        pt(x + 1.0, y + 47.0),
        pt(sheet.right - 1.0, y + 47.0),
        p.rule,
        1.0,
    );
    let rows = rf(x + 15.0, y + 61.0, sheet.right - 15.0, y + 187.0);
    fill(rows, p.card, 10.0);
    stroke_rect(rows, p.outline, 10.0, 0.8);
    line(
        pt(rows.left + 1.0, y + 126.0),
        pt(rows.right - 1.0, y + 126.0),
        p.rule,
        1.0,
    );
    label(
        &t(
            "Integração RTX Encore",
            "RTX Encore integration",
            "Intégration RTX Encore",
        ),
        rf(x + 29.0, y + 69.0, sheet.right - 86.0, y + 97.0),
        p.text,
    );
    small(
        &t(
            "GPU NVIDIA RTX detectada",
            "NVIDIA RTX GPU detected",
            "GPU NVIDIA RTX détecté",
        ),
        rf(x + 29.0, y + 96.0, sheet.right - 86.0, y + 116.0),
        p.dim,
    );
    label(
        &t(
            "Mostrar selos na biblioteca",
            "Show badges in the library",
            "Afficher les puces dans la bibliothèque",
        ),
        rf(x + 29.0, y + 127.0, sheet.right - 74.0, y + 184.0),
        p.text,
    );
    for (i, (enabled, action)) in [
        (state().prefs.encore_enabled, Action::ToggleEncore),
        (state().prefs.encore_chips, Action::ToggleChips),
    ]
    .into_iter()
    .enumerate()
    {
        let row_y = y + 80.0 + i as f32 * 64.0;
        let slider = rf(sheet.right - 67.0, row_y, sheet.right - 25.0, row_y + 23.0);
        fill(
            slider,
            if enabled { rgb(0x0874f7) } else { p.outline },
            12.0,
        );
        circle(
            pt(
                if enabled {
                    slider.right - 11.5
                } else {
                    slider.left + 11.5
                },
                row_y + 11.5,
            ),
            9.0,
            rgb(0xffffff),
            true,
            0.0,
        );
        point(
            rf(rows.left, row_y - 15.0, rows.right, row_y + 35.0),
            action,
            p,
        );
    }
    let hub = state()
        .encore
        .as_ref()
        .is_some_and(|engine| engine.gui.is_some());
    let action = if hub {
        t(
            "Abrir RTX Encore Hub",
            "Open RTX Encore Hub",
            "Ouvrir RTX Encore Hub",
        )
    } else {
        t("Obter o Hub…", "Get the Hub…", "Obtenir le Hub…")
    };
    button(
        rf(x + 16.0, y + 208.0, x + 224.0, y + 244.0),
        &action,
        None,
        Action::OpenEncore,
        false,
        p,
    );
    button(
        rf(x + 234.0, y + 208.0, sheet.right - 16.0, y + 244.0),
        &t("Localizar o Hub…", "Locate the Hub…", "Localiser le Hub…"),
        None,
        Action::ChooseEncore,
        false,
        p,
    );
}

pub fn paint() {
    if !app2d::begin_paint() {
        return;
    }
    let p = Palette::current();
    app2d::clear(p.back);
    state().points.clear();
    let size = app2d::size();
    let (w, h) = (size.width, size.height);
    sidebar(h, p);
    let split = if state().page == Page::Sources {
        None
    } else {
        split_at(w)
    };
    let right = split.unwrap_or(w);
    let gallery_rect = rf(SIDE, BAR, right, h);
    let current = selected();
    if split.is_none() && state().details && state().page != Page::Sources && current.is_some() {
        details(gallery_rect, &current.unwrap(), false, p);
    } else {
        let top = search_toolbar(gallery_rect, p);
        if state().page == Page::Sources {
            sources(gallery_rect, top, p);
        } else {
            gallery(gallery_rect, top, p);
        }
        if let (Some(split), Some(game)) = (split, current.as_ref()) {
            details(rf(split, BAR, w, h), game, true, p);
        }
    }
    header(w, p);
    if state().settings {
        settings(w, h, p);
    }
    app2d::end_paint();
}
