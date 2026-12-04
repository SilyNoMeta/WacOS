use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::DirectWrite::*;
use comum::*;

use crate::base::{content_rect, inr, items_scene, to_view, Entry, View, VIEW_COMPUTER};
use crate::desenho::{br, draw_glyph, fill_rr, gradient, text, Palette};
use crate::estado::s;
use crate::volumes::{self, VolumeKind};

const PAD: f32 = 20.0;
const GAP: f32 = 12.0;
const HEADER_H: f32 = 28.0;
const MAX_CARD_W: f32 = 340.0;

fn card_min_width(icon_size: f32) -> f32 {
    206.0 + (icon_size - 64.0)
}

fn card_height(icon_size: f32) -> f32 {
    98.0 + (icon_size - 64.0) * 0.25
}

pub fn active() -> bool {
    s().view == View::Icons && s().tag_view == VIEW_COMPUTER && !s().searching
}

struct Row {
    y: f32,
    items: Vec<usize>,
}

pub struct Grid {
    cards: Vec<RectF>,
    headings: Vec<(RectF, &'static str)>,
    rows: Vec<Row>,
    pub height: f32,
}

impl Grid {
    fn new(content: RectF, icon_size: f32, kinds: impl IntoIterator<Item = VolumeKind>) -> Self {
        let (mut internal, mut external, mut network) = (Vec::new(), Vec::new(), Vec::new());
        for (i, kind) in kinds.into_iter().enumerate() {
            match kind {
                VolumeKind::Fixed => internal.push(i),
                VolumeKind::Removable | VolumeKind::Optical => external.push(i),
                VolumeKind::Network | VolumeKind::Cloud => network.push(i),
            }
        }
        let mut grid = Self {
            cards: vec![rf(0.0, 0.0, 0.0, 0.0); internal.len() + external.len() + network.len()],
            headings: Vec::new(),
            rows: Vec::new(),
            height: 0.0,
        };
        let inset = PAD.min((content.right - content.left).max(0.0) / 4.0);
        let left = content.left + inset;
        let width = (content.right - left - inset).max(0.0);
        let cols = (((width + GAP) / (card_min_width(icon_size) + GAP)) as usize).max(1);
        let card_w = ((width - (cols - 1) as f32 * GAP) / cols as f32).min(MAX_CARD_W);
        let card_h = card_height(icon_size);
        let mut y = PAD;
        for (items, title) in [
            (internal, "Discos internos"),
            (external, "Discos externos"),
            (network, "Locais de Rede"),
        ] {
            if items.is_empty() {
                continue;
            }
            grid.headings
                .push((rf(left, y, left + width, y + HEADER_H), title));
            y += HEADER_H;
            for row in items.chunks(cols) {
                for (col, &i) in row.iter().enumerate() {
                    let x = left + col as f32 * (card_w + GAP);
                    grid.cards[i] = rf(x, y, x + card_w, y + card_h);
                }
                grid.rows.push(Row {
                    y,
                    items: row.to_vec(),
                });
                y += card_h + GAP;
            }
            y += GAP;
        }
        if !grid.rows.is_empty() {
            grid.height = y - 2.0 * GAP + PAD;
        }
        grid
    }

    pub fn card(&self, i: usize) -> RectF {
        self.cards[i]
    }

    pub fn hit(&self, p: Ponto) -> i32 {
        self.cards
            .iter()
            .position(|r| inr(r, p))
            .map_or(-1, |i| i as i32)
    }

    pub fn range(&self, a: i32, b: i32) -> Vec<usize> {
        let order: Vec<_> = self
            .rows
            .iter()
            .flat_map(|row| row.items.iter().copied())
            .collect();
        let a = order.iter().position(|&i| i as i32 == a);
        let b = order.iter().position(|&i| i as i32 == b);
        match (a, b) {
            (Some(a), Some(b)) => order[a.min(b)..=a.max(b)].to_vec(),
            _ => Vec::new(),
        }
    }

    pub fn focus(&self, vk: u16, current: i32, viewport_h: f32) -> i32 {
        let first = || self.rows.first().map_or(-1, |row| row.items[0] as i32);
        let last = || {
            self.rows
                .last()
                .map_or(-1, |row| *row.items.last().unwrap() as i32)
        };
        let Some((r, c)) = self.rows.iter().enumerate().find_map(|(r, row)| {
            row.items
                .iter()
                .position(|&i| i as i32 == current)
                .map(|c| (r, c))
        }) else {
            return first();
        };

        let row = &self.rows[r];
        let last_row = self.rows.len() - 1;
        let at_col = |r: usize| {
            let items = &self.rows[r].items;
            items[c.min(items.len() - 1)] as i32
        };

        match vk {
            0x25 if c > 0 => row.items[c - 1] as i32, // Left
            0x25 if r > 0 => self.rows[r - 1].items.last().copied().unwrap() as i32,
            0x27 if c + 1 < row.items.len() => row.items[c + 1] as i32, // Right
            0x27 if r < last_row => self.rows[r + 1].items[0] as i32,
            0x26 => at_col(r.saturating_sub(1)),   // Up
            0x28 => at_col((r + 1).min(last_row)), // Down
            0x24 => first(),                       // Home
            0x23 => last(),                        // End
            0x21 => {
                // Page Up
                let y = row.y - viewport_h;
                at_col(
                    self.rows
                        .partition_point(|row| row.y < y)
                        .min(r.saturating_sub(1)),
                )
            }
            0x22 => {
                // Page Down
                let y = row.y + viewport_h;
                let dst = self
                    .rows
                    .partition_point(|row| row.y <= y)
                    .saturating_sub(1);
                at_col(dst.max((r + 1).min(last_row)))
            }
            _ => current,
        }
    }
}

pub fn layout() -> Grid {
    Grid::new(
        content_rect(),
        s().icon,
        s().items
            .iter()
            .map(|e| volumes::volume(&e.path).map_or(VolumeKind::Fixed, |v| v.kind)),
    )
}

pub fn icon(r: RectF) -> RectF {
    let size = (32.0 + (s().icon - 64.0) / 6.0).min((r.right - r.left - 32.0).max(12.0));
    rf(
        r.left + 12.0,
        r.top + 8.0,
        r.left + 12.0 + size,
        r.top + 8.0 + size,
    )
}

pub fn name(r: RectF) -> RectF {
    let icon = icon(r);
    let left = icon.right + 8.0;
    rf(left, icon.top, (r.right - 12.0).max(left), icon.bottom)
}

pub unsafe fn draw_volume_icon(
    rt: &ID2D1RenderTarget,
    pal: &Palette,
    b: &ID2D1SolidColorBrush,
    e: &Entry,
    r: RectF,
) {
    let kind = volumes::volume(&e.path).map(|v| v.kind);
    let size = (r.right - r.left).min(r.bottom - r.top);
    let x = (r.left + r.right - size) / 2.0;
    let y = (r.top + r.bottom - size) / 2.0;
    let p = |dx: f32, dy: f32| pt(x + dx * size, y + dy * size);
    let bounds = |l, t, r, b| {
        let a = p(l, t);
        let z = p(r, b);
        rf(a.x, a.y, z.x, z.y)
    };
    let rim = rgb(100, 105, 117, 1.0);
    b.SetColor(&pal.text);
    match kind {
        Some(VolumeKind::Removable) => {
            fill_rr(rt, b, bounds(0.65, 0.35, 0.97, 0.65), size * 0.05, rim);
            fill_rr(
                rt,
                b,
                bounds(0.69, 0.40, 0.93, 0.60),
                size * 0.025,
                rgb(202, 205, 215, 1.0),
            );
            fill_rr(rt, b, bounds(0.81, 0.46, 0.87, 0.54), 0.0, rim);
            fill_rr(
                rt,
                b,
                bounds(0.04, 0.23, 0.70, 0.77),
                size * 0.11,
                rgb(67, 74, 88, 1.0),
            );
            fill_rr(
                rt,
                b,
                bounds(0.08, 0.27, 0.66, 0.60),
                size * 0.08,
                rgb(135, 146, 164, 1.0),
            );
            b.SetColor(&rgb(225, 228, 236, 1.0));
            rt.FillEllipse(&ell(p(0.22, 0.49), size * 0.047, size * 0.047), b);
        }
        Some(VolumeKind::Network) => draw_glyph(rt, 0xE968, r, &br(b), None), // Rede
        Some(VolumeKind::Cloud) => {
            b.SetColor(&pal.accent);
            draw_glyph(rt, 0xE753, r, &br(b), None);
        }
        Some(VolumeKind::Optical) => {
            let center = p(0.5, 0.5);
            let radius = size * 0.42;
            let disc = ell(center, radius, radius);
            let stops = [
                (0.0, rgb(224, 232, 241, 1.0)),
                (0.29, rgb(171, 183, 214, 1.0)),
                (0.58, rgb(228, 224, 208, 1.0)),
                (0.78, rgb(176, 200, 201, 1.0)),
                (1.0, rgb(225, 230, 239, 1.0)),
            ];
            if let Some(shade) = gradient(rt, &stops, p(0.08, 0.22), p(0.88, 0.78)) {
                rt.FillEllipse(&disc, &shade);
            }
            b.SetColor(&rim);
            rt.DrawEllipse(&disc, b, 0.9, None);
            b.SetColor(&pal.content);
            rt.FillEllipse(&ell(center, size * 0.115, size * 0.115), b);
            b.SetColor(&rim);
            rt.DrawEllipse(&ell(center, size * 0.115, size * 0.115), b, 0.8, None);
        }
        _ => {
            let body = bounds(0.08, 0.15, 0.92, 0.85);
            let radius = size * 0.1;
            fill_rr(rt, b, body, radius, rim);
            let metal = [
                (0.0, rgb(235, 239, 244, 1.0)),
                (0.65, rgb(179, 185, 196, 1.0)),
                (1.0, rgb(149, 156, 169, 1.0)),
            ];
            if let Some(shade) = gradient(rt, &metal, p(0.3, 0.17), p(0.64, 0.67)) {
                rt.FillRoundedRectangle(
                    &rr(bounds(0.12, 0.19, 0.88, 0.71), radius, radius),
                    &shade,
                );
            }
            b.SetColor(&rgb(224, 232, 240, 1.0));
            rt.DrawLine(p(0.23, 0.74), p(0.52, 0.74), b, 0.9, None);
            rt.FillEllipse(&ell(p(0.77, 0.74), size * 0.034, size * 0.034), b);
        }
    }
}

unsafe fn draw_warning(rt: &ID2D1RenderTarget, b: &ID2D1SolidColorBrush, x: f32, y: f32) {
    rt.DrawLine(pt(x, y + 11.0), pt(x + 6.0, y), b, 1.25, None);
    rt.DrawLine(pt(x + 6.0, y), pt(x + 12.0, y + 11.0), b, 1.25, None);
    rt.DrawLine(pt(x + 12.0, y + 11.0), pt(x, y + 11.0), b, 1.25, None);
    rt.DrawLine(pt(x + 6.0, y + 3.5), pt(x + 6.0, y + 6.5), b, 1.25, None);
    rt.FillEllipse(
        &D2D1_ELLIPSE {
            point: pt(x + 6.0, y + 8.6),
            radiusX: 0.65,
            radiusY: 0.65,
        },
        b,
    );
}

pub unsafe fn draw(rt: &ID2D1RenderTarget, pal: &Palette, b: &ID2D1SolidColorBrush) {
    let grid = layout();
    let content = content_rect();
    let clip_top = if items_scene() { 0.0 } else { content.top };
    let visible = |r: RectF| r.bottom > clip_top && r.top < content.bottom;
    let group = s().f.group.clone();
    let row = s().f.row.clone();
    let status = s().f.header_l.clone();
    let right = s().f.row_r.clone();
    let amber = if s().dark {
        rgb(255, 190, 84, 1.0)
    } else {
        rgb(157, 89, 0, 1.0)
    };

    for &(heading, title) in &grid.headings {
        let r = to_view(heading);
        if visible(r) {
            b.SetColor(&pal.text);
            text(rt, &volumes::label(title), &group, r, &br(b));
        }
    }

    for (i, doc) in grid.cards.iter().enumerate() {
        let card = to_view(*doc);
        if !visible(card) || card.right - card.left < 48.0 {
            continue;
        }
        let e = &s().items[i];
        let selected = e.sel || s().drop_hi == i as i32;
        let active = s().win_active || s().drop_hi == i as i32;
        let selection = if active { pal.accent } else { pal.inactive_sel };
        let tint = col(
            selection.r,
            selection.g,
            selection.b,
            if selected && active {
                0.10
            } else {
                selection.a
            },
        );
        fill_rr(rt, b, card, 10.0, if selected { tint } else { pal.field });
        b.SetColor(&if selected { selection } else { pal.line });
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: inflate(card, -0.75),
                radiusX: 10.0,
                radiusY: 10.0,
            },
            b,
            if selected { 1.5 } else { 1.0 },
            None,
        );
        draw_volume_icon(rt, pal, b, e, icon(card));
        if i as i32 != s().rename_idx {
            let r = name(card);
            if let Ok(tl) =
                app2d::dw().CreateTextLayout(&w(&e.label), &row, r.right - r.left, r.bottom - r.top)
            {
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                if let Ok(mark) = app2d::dw().CreateEllipsisTrimmingSign(&row) {
                    let _ = tl.SetTrimming(&trim, &mark);
                }
                let _ = tl.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                b.SetColor(&pal.text);
                rt.DrawTextLayout(pt(r.left, r.top), &tl, b, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            }
        }

        let left = card.left + 12.0;
        let right_edge = card.right - 12.0;
        let usage_y = card.bottom - 47.0;
        let summary_y = card.bottom - 32.0;
        let volume = volumes::volume(&e.path);
        let read_only = volume.as_ref().is_some_and(|v| v.read_only);
        let storage = volume.as_ref().and_then(|v| v.space);
        if let Some(space) = storage.filter(|_| !read_only) {
            let low = space.low();
            let pct = format!("{}%", space.percent());
            let pct_width = crate::desenho::text_width(&pct, &right) + 1.0;
            let pct_left = (right_edge - pct_width).max(left);
            let warning_space = if low { 16.0 } else { 0.0 };
            let gauge_right = pct_left - warning_space - 8.0;
            let usage = if low { amber } else { pal.text2 };
            if gauge_right > left {
                let gauge = rf(left, usage_y - 3.0, gauge_right, usage_y + 3.0);
                fill_rr(rt, b, gauge, 3.0, pal.line);
                if space.used() != 0 {
                    let end = left + (gauge_right - left) * space.fraction();
                    fill_rr(rt, b, rf(left, gauge.top, end, gauge.bottom), 3.0, usage);
                }
            }
            b.SetColor(&usage);
            if low && pct_left - warning_space >= left {
                draw_warning(rt, b, pct_left - warning_space, usage_y - 6.0);
            }
            text(
                rt,
                &pct,
                &right,
                rf(pct_left, usage_y - 9.0, right_edge, usage_y + 9.0),
                &br(b),
            );
            b.SetColor(&pal.text2);
            let summary = volumes::space_summary(space);
            text(
                rt,
                &summary,
                &status,
                rf(left, summary_y, right_edge, summary_y + 18.0),
                &br(b),
            );
        } else {
            let key = if volume.is_some_and(|v| v.kind == VolumeKind::Cloud) {
                "Armazenamento na Nuvem"
            } else if read_only {
                "Somente leitura"
            } else {
                "Espaço indisponível"
            };
            b.SetColor(&pal.text2);
            text(
                rt,
                &volumes::label(key),
                &status,
                rf(left, summary_y, right_edge, summary_y + 18.0),
                &br(b),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use VolumeKind::{Cloud, Fixed, Network, Removable};

    #[test]
    fn headings_and_gaps_are_outside_cards() {
        let wide = Grid::new(rf(150.0, 0.0, 860.0, 480.0), 64.0, [Removable, Fixed, Fixed]);
        let fixed = wide.card(1);
        let external = wide.card(0);
        assert!(external.top > wide.card(2).bottom);
        assert_eq!(wide.hit(pt(fixed.left + 2.0, fixed.top + 2.0)), 1);
        assert_eq!(wide.hit(pt(fixed.left + 2.0, fixed.top - 2.0)), -1);
        assert_eq!(wide.hit(pt(fixed.right + 2.0, fixed.top + 2.0)), -1);
        assert!(wide.height > external.bottom);
    }

    #[test]
    fn keyboard_and_ranges_follow_visual_order_at_both_widths() {
        let wide = Grid::new(
            rf(150.0, 0.0, 860.0, 480.0),
            64.0,
            [Removable, Fixed, Fixed, Fixed],
        );
        let narrow = Grid::new(
            rf(150.0, 0.0, 400.0, 480.0),
            64.0,
            [Removable, Fixed, Fixed, Fixed],
        );
        assert_eq!(wide.focus(0x24, 0, 480.0), 1);
        assert_eq!(wide.focus(0x25, 0, 480.0), 3);
        assert_eq!(wide.focus(0x27, 3, 480.0), 0);
        assert_eq!(wide.focus(0x28, 3, 480.0), 0);
        assert_eq!(wide.focus(0x21, 0, 480.0), 1);
        assert_eq!(wide.focus(0x22, 3, 480.0), 0);
        assert_eq!(wide.range(0, 2), vec![2, 3, 0]);
        assert_eq!(narrow.focus(0x28, 2, 480.0), 3);
        assert_eq!(narrow.focus(0x21, 3, 95.0), 2);
        assert_eq!(narrow.range(0, 3), vec![3, 0]);
        assert!(narrow.height > wide.height);
    }

    #[test]
    fn slider_changes_density_without_changing_card_indices() {
        let content = rf(150.0, 0.0, 830.0, 480.0);
        let compact = Grid::new(content, 32.0, [Fixed; 4]);
        let large = Grid::new(content, 160.0, [Fixed; 4]);
        assert_eq!(compact.card(0).top, compact.card(2).top);
        assert!(large.card(2).top > large.card(0).bottom);
        assert!(large.height > compact.height);
        let card = large.card(2);
        assert_eq!(large.hit(pt(card.left + 5.0, card.top + 5.0)), 2);
        assert_eq!(large.focus(0x28, 0, 480.0), 2);
    }

    #[test]
    fn network_locations_group_cloud_with_mapped_drives() {
        let content = rf(150.0, 0.0, 860.0, 480.0);
        let grid = Grid::new(content, 64.0, [Cloud, Removable, Network, Fixed]);
        assert_eq!(grid.headings.iter().map(|(_, title)| *title).collect::<Vec<_>>(),
            ["Discos internos", "Discos externos", "Locais de Rede"]);
        assert_eq!(grid.card(0).top, grid.card(2).top);
        assert!(grid.card(0).top > grid.card(1).bottom);
        assert_eq!(grid.range(3, 2), vec![3, 1, 0, 2]);
    }
}
