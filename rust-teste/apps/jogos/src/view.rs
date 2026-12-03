use super::*;
use comum::app2d::{self, circle, fill, fmt_full, line, stroke_rect, text};
use comum::windows::Win32::Graphics::Direct2D::Common::D2D1_GRADIENT_STOP;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::DirectWrite::*;
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::path::Path;

const BAR: f32 = 48.0;
const NAV_BOTTOM: f32 = 59.0;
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
    hero_title: IDWriteTextFormat,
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
            hero_title: single(42.0, DWRITE_FONT_WEIGHT_BOLD, left),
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
    hover: Cor,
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
            hover: c(0x314579, 0xd1e1ff),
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
    Folder,
    More,
    Back,
    Next,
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
        Icon::More => {
            for x in [-4.0, 0.0, 4.0] {
                circle(pt(at.x + x * scale, at.y), scale, c, true, 0.0);
            }
        }
        Icon::Back => path(&[(3.0, -5.0), (-2.6, 0.0), (3.0, 5.0)]),
        Icon::Next => path(&[(-3.0, -5.0), (2.6, 0.0), (-3.0, 5.0)]),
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
        p.hover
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

fn traffic() {
    if app2d::modo_foto() {
        let colors = semaforo::pick(
            [rgb(0xff5d57), rgb(0xffbd2e), rgb(0x28c840)],
            semaforo::Kind::Fill,
        );
        for (i, c) in colors.into_iter().enumerate() {
            circle(pt(23.0 + 21.0 * i as f32, BAR / 2.0), 5.7, c, true, 0.0);
        }
    }
}

fn navigation_layout(w: f32) -> (RectF, [f32; 2], RectF) {
    let nav_w = (w - 188.0).clamp(270.0, 420.0);
    let nav = rf((w - nav_w) / 2.0, 8.0, (w + nav_w) / 2.0, BAR);
    let tabs = [96.0, 136.0];
    let search = rf(
        nav.left + 8.0 + tabs.iter().sum::<f32>(),
        nav.top + 4.0,
        nav.right - 4.0,
        nav.bottom - 4.0,
    );
    (nav, tabs, search)
}

pub(super) fn search_bounds(w: f32) -> RectF {
    navigation_layout(w).2
}

fn navigation(w: f32, over_art: bool, p: Palette) {
    let (nav, tabs, search) = navigation_layout(w);
    let dark_glass = over_art || p.dark;
    let glass = if dark_glass {
        rgb(0x20232b)
    } else {
        rgb(0xffffff)
    };
    let fg = if dark_glass { rgb(0xffffff) } else { p.text };
    let muted = if dark_glass { rgb(0xd7dbe6) } else { p.dim };
    fill(
        rf(
            nav.left - 2.0,
            nav.top + 2.0,
            nav.right + 2.0,
            nav.bottom + 5.0,
        ),
        opacity(rgb(0x000000), if dark_glass { 0.22 } else { 0.08 }),
        23.0,
    );
    fill(nav, opacity(glass, 0.83), 20.0);
    stroke_rect(nav, opacity(fg, 0.18), 20.0, 1.0);
    app2d::bar_button(nav);

    for (index, (page, symbol, name)) in [
        (Page::Home, Icon::Controller, t("Início", "Home", "Accueil")),
        (
            Page::Library,
            Icon::Library,
            t("Biblioteca", "Library", "Bibliothèque"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let left = nav.left + 4.0 + if index == 0 { 0.0 } else { tabs[0] };
        let tab = rf(left, nav.top + 4.0, left + tabs[index], nav.bottom - 4.0);
        let action = Action::Page(page);
        let active = (state().page == Page::Home) == (page == Page::Home);
        if active || hovered(&action) {
            fill(tab, opacity(fg, if active { 0.16 } else { 0.08 }), 16.0);
        }
        icon(
            symbol,
            pt(left + 15.0, (tab.top + tab.bottom) / 2.0),
            fg,
            0.83,
        );
        label(
            &name,
            rf(left + 28.0, tab.top, tab.right - 4.0, tab.bottom),
            fg,
        );
        point(tab, action, p);
    }
    let search_open = !app2d::s().field.h.is_invalid();
    fill(
        search,
        if search_open {
            p.field
        } else {
            opacity(fg, 0.09)
        },
        16.0,
    );
    icon(
        Icon::Search,
        pt(search.left + 16.0, (search.top + search.bottom) / 2.0),
        if search_open { p.dim } else { muted },
        0.83,
    );
    if !search_open {
        let query = state().search.clone();
        let value = if query.is_empty() {
            t("Buscar", "Search", "Rechercher")
        } else {
            query
        };
        body(
            &value,
            rf(
                search.left + 30.0,
                search.top,
                search.right - 7.0,
                search.bottom,
            ),
            muted,
        );
    }
    point(search, Action::Search, p);
    traffic();
}

fn split_at(w: f32) -> Option<f32> {
    (w >= SPLIT).then(|| w - (w * 0.31).clamp(345.0, 470.0))
}

pub fn detail_at(x: f32) -> bool {
    if !state().details || state().page == Page::Sources {
        return false;
    }
    state().page == Page::Home || split_at(app2d::size().width).is_none_or(|split| x >= split)
}

fn library_toolbar(r: RectF, p: Palette) -> f32 {
    let page = state().page;
    let title = match page {
        Page::Favorites => t("Favoritos", "Favorites", "Favoris"),
        Page::Sources => t("Fontes", "Sources", "Sources"),
        _ => t("Biblioteca", "Library", "Bibliothèque"),
    };
    let top = r.top + 15.0;
    let right = r.right - INSET;
    text(
        &title,
        &state().view.section,
        rf(r.left + INSET, top - 4.0, right - 372.0, top + 39.0),
        p.text,
    );
    let plus = rf(right - 35.0, top, right, top + 34.0);
    button(plus, "", Some(Icon::Plus), Action::AddFolder, false, p);
    if page == Page::Sources {
        let refresh = rf(plus.left - 44.0, plus.top, plus.left - 8.0, plus.bottom);
        button(refresh, "", Some(Icon::Refresh), Action::Refresh, false, p);
        return plus.bottom + 18.0;
    }
    let sources = rf(plus.left - 94.0, top, plus.left - 8.0, plus.bottom);
    button(
        sources,
        &t("Fontes", "Sources", "Sources"),
        None,
        Action::Page(Page::Sources),
        false,
        p,
    );
    let mut filter_right = sources.left - 8.0;
    if page != Page::Favorites {
        let favorites = rf(filter_right - 93.0, top, filter_right, plus.bottom);
        button(
            favorites,
            &t("Favoritos", "Favorites", "Favoris"),
            None,
            Action::Page(Page::Favorites),
            false,
            p,
        );
        filter_right = favorites.left - 8.0;
    }
    let source = rf(filter_right - 122.0, top, filter_right, plus.bottom);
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
    top + 52.0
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

fn hero_button(r: RectF, value: &str, action: Action, over_art: bool, p: Palette) {
    let hot = hovered(&action);
    let dark_glass = over_art || p.dark;
    let fg = if dark_glass { rgb(0xffffff) } else { p.text };
    let tint = if dark_glass {
        rgb(0xf1f4ff)
    } else {
        rgb(0x243b62)
    };
    let alpha = if dark_glass {
        if hot {
            0.29
        } else {
            0.17
        }
    } else if hot {
        0.18
    } else {
        0.09
    };
    fill(r, opacity(tint, alpha), 19.0);
    stroke_rect(r, opacity(tint, if hot { 0.66 } else { 0.40 }), 19.0, 1.0);
    icon(
        Icon::Play,
        pt(r.left + 21.0, (r.top + r.bottom) / 2.0),
        fg,
        1.04,
    );
    label(
        value,
        rf(r.left + 37.0, r.top, r.right - 12.0, r.bottom),
        fg,
    );
    point(r, action, p);
}

fn home(w: f32, h: f32, p: Palette) -> bool {
    let history = recent_games();
    let featured = history.first().cloned().or_else(|| {
        state()
            .games
            .iter()
            .rev()
            .max_by_key(|game| {
                (
                    !matches!(game.launch, library::Launch::Unavailable),
                    game.hero.is_some(),
                    game.art.is_some(),
                )
            })
            .cloned()
    });
    let row = if history.is_empty() {
        state().games.clone()
    } else {
        history.clone()
    };
    let tile = (w / 8.0).clamp(76.0, 110.0);
    let row_h = if row.is_empty() { 106.0 } else { tile + 96.0 };
    let hero_h = if featured.is_some() {
        (h * 0.58).min(h - row_h).clamp(195.0, 495.0)
    } else {
        210.0
    };
    let tile_gap = 15.0;
    let visible_count = (((w - 2.0 * INSET + tile_gap) / (tile + tile_gap)) as usize).max(1);
    let max_offset = row.len().saturating_sub(visible_count);
    let offset = state().recent_offset.min(max_offset);
    state().recent_offset = offset;
    let content_h = hero_h + row_h;
    let scroll = state().scroll.min((content_h - h).max(0.0));
    state().scroll = scroll;
    let hero = rf(0.0, -scroll, w, hero_h - scroll);
    let mut over_art = false;

    if let Some(game) = featured {
        request_art(&game);
        let bitmap = game
            .hero
            .as_ref()
            .and_then(|path| state().view.image(path))
            .or_else(|| game.art.as_ref().and_then(|path| state().view.image(path)));
        over_art = bitmap.is_some();
        let fg = if over_art { rgb(0xffffff) } else { p.text };
        if let Some(bitmap) = bitmap {
            picture(&bitmap, hero, 0.0, false);
            gradient(
                rf(hero.left, hero.top, hero.right, hero.top + 122.0),
                opacity(rgb(0x000000), 0.55),
                opacity(rgb(0x000000), 0.0),
            );
            gradient(
                rf(hero.left, hero.top + hero_h * 0.20, hero.right, hero.bottom),
                opacity(rgb(0x0b0d13), 0.0),
                opacity(rgb(0x0b0d13), 0.97),
            );
            gradient(
                rf(hero.left, hero.bottom - 31.0, hero.right, hero.bottom),
                opacity(p.back, 0.0),
                p.back,
            );
        } else {
            gradient(hero, p.card, p.back);
        }
        let x = INSET + 4.0;
        text(
            &game.name,
            &state().view.hero_title,
            rf(x, hero.bottom - 136.0, w - x, hero.bottom - 76.0),
            fg,
        );
        let resume = rf(x, hero.bottom - 69.0, x + 145.0, hero.bottom - 31.0);
        if app2d::modo_foto() || !matches!(game.launch, library::Launch::Unavailable) {
            let value = if history.is_empty() {
                t("Jogar", "Play", "Jouer")
            } else {
                t("Retomar", "Resume", "Reprendre")
            };
            hero_button(resume, &value, Action::Resume(game.id), over_art, p);
        } else {
            label(
                &t("Indisponível", "Unavailable", "Indisponible"),
                resume,
                fg,
            );
        }
    } else {
        let status = if state().busy {
            t(
                "Buscando jogos instalados…",
                "Looking for installed games…",
                "Recherche des jeux installés…",
            )
        } else {
            t(
                "Nenhum jogo instalado encontrado",
                "No installed games found",
                "Aucun jeu installé détecté",
            )
        };
        text(
            &status,
            &state().view.section,
            rf(INSET, hero.bottom - 120.0, w - INSET, hero.bottom - 74.0),
            p.text,
        );
        if !state().busy {
            button(
                rf(INSET, hero.bottom - 65.0, INSET + 172.0, hero.bottom - 28.0),
                &t("Adicionar pasta", "Add folder", "Ajouter un dossier"),
                Some(Icon::Folder),
                Action::AddFirstFolder,
                false,
                p,
            );
        }
    }

    let x = INSET + 4.0;
    let right = w - x;
    let y = hero.bottom + 14.0;
    let heading = if history.is_empty() && !row.is_empty() {
        t(
            "Na sua biblioteca",
            "In Your Library",
            "Dans votre bibliothèque",
        )
    } else {
        t("Continuar jogando", "Continue Playing", "Continuer à jouer")
    };
    text(
        &heading,
        &state().view.section,
        rf(x, y, right - 77.0, y + 39.0),
        p.text,
    );
    if row.is_empty() {
        let message = t(
            "Nenhum jogo iniciado ainda.",
            "No games played yet.",
            "Aucun jeu lancé pour le moment.",
        );
        body(&message, rf(x, y + 41.0, right, y + 70.0), p.dim);
    }
    if offset > 0 {
        button(
            rf(right - 73.0, y + 5.0, right - 41.0, y + 37.0),
            "",
            Some(Icon::Back),
            Action::RecentPrevious,
            false,
            p,
        );
    }
    if offset < max_offset {
        button(
            rf(right - 32.0, y + 5.0, right, y + 37.0),
            "",
            Some(Icon::Next),
            Action::RecentNext,
            false,
            p,
        );
    }
    let top = y + 48.0;
    for (index, game) in row.iter().skip(offset).take(visible_count).enumerate() {
        let left = x + index as f32 * (tile + tile_gap);
        let art = rf(left, top, left + tile, top + tile);
        let bounds = rf(left, top, art.right, art.bottom + 25.0);
        request_art(game);
        fill(art, p.card, 21.0);
        let cover = game.art.as_ref().and_then(|path| state().view.image(path));
        let has_cover = cover.is_some();
        if let Some(bitmap) = cover {
            picture(&bitmap, art, 21.0, false);
        } else if let Some(bitmap) = game
            .executable
            .as_ref()
            .and_then(|path| app2d::icon_bitmap(&path.to_string_lossy(), true))
        {
            picture(&bitmap, inset(art, tile * 0.21), 9.0, true);
        } else {
            icon(
                Icon::Controller,
                pt(left + tile / 2.0, top + tile / 2.0),
                p.weak,
                2.2,
            );
        }
        let action = Action::Select(game.id.clone());
        stroke_rect(
            art,
            if hovered(&action) {
                p.accent
            } else {
                opacity(p.weak, 0.23)
            },
            21.0,
            if hovered(&action) { 2.0 } else { 1.0 },
        );
        if !has_cover || hovered(&action) || state().focused.as_ref() == Some(&action) {
            center(
                &game.name,
                rf(left, art.bottom + 3.0, art.right, bounds.bottom),
                p.text,
            );
        }
        if top < h && bounds.bottom > 0.0 {
            point(
                rf(left, top.max(0.0), art.right, bounds.bottom.min(h)),
                action,
                p,
            );
        }
    }
    scrollbar(
        rf(0.0, 0.0, w, h),
        NAV_BOTTOM,
        (content_h - h).max(0.0),
        scroll,
        p,
    );
    over_art
}

fn gallery(r: RectF, top: f32, p: Palette) {
    let all = visible();
    let a = state();
    let free = (width(r) - 2.0 * INSET).min(752.0);
    let left = r.left + (width(r) - free) / 2.0;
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
        let x = left + (index % cols) as f32 * (card_w + GAP);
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
    let content = hero_h + 251.0 + desc_height;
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
    app2d::pop_clip();
    if split {
        button(
            rf(r.right - 45.0, r.top + 10.0, r.right - 12.0, r.top + 43.0),
            "",
            Some(Icon::Close),
            Action::Back,
            false,
            p,
        );
    }
    scrollbar(r, top, max_scroll, scroll, p);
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
    let current = selected().filter(|_| state().details);
    let page = state().page;
    let mut over_art = false;
    if page == Page::Home && current.is_none() {
        over_art = home(w, h, p);
    } else {
        let split = current
            .as_ref()
            .and_then(|_| (page != Page::Home).then(|| split_at(w)).flatten());
        let content = rf(0.0, NAV_BOTTOM, split.unwrap_or(w), h);
        if let (None, Some(game)) = (split, current.as_ref()) {
            details(content, game, false, p);
        } else {
            let top = library_toolbar(content, p);
            if page == Page::Sources {
                sources(content, top, p);
            } else {
                gallery(content, top, p);
            }
            if let (Some(split), Some(game)) = (split, current.as_ref()) {
                details(rf(split, NAV_BOTTOM, w, h), game, true, p);
            }
        }
    }
    let content_points = state().points.len();
    navigation(w, over_art, p);
    state().points.rotate_left(content_points);
    app2d::end_paint();
}
