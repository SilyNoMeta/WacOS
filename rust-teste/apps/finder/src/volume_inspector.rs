use comum::windows::Win32::Graphics::Direct2D::Common::*;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::DirectWrite::DWRITE_WORD_WRAPPING_CHARACTER;
use comum::*;

use crate::base::{client_dip, content_rect, ensure_visible, inr, set_scroll, single_selected, top_h, View, VIEW_COMPUTER};
use crate::desenho::{br, line, text, Palette};
use crate::estado::s;
use crate::volumes::{bytes, label, volume, Space, VolumeKind};

const CLOSED: f32 = 34.0;
const BAR_H: f32 = 34.0;

pub fn width() -> f32 {
    if s().tag_view != VIEW_COMPUTER || s().view != View::List || s().searching {
        return 0.0;
    }
    let available = (client_dip().0 - s().lay.sidebar_w).max(0.0);
    if s().volume_inspector_collapsed || available < 400.0 {
        CLOSED.min(available)
    } else {
        (available - 244.0).clamp(156.0, 248.0)
    }
}

fn rect() -> RectF {
    let c = content_rect();
    rf(c.right, top_h(), client_dip().0, c.bottom)
}

pub fn contains(p: Ponto) -> bool {
    width() > 0.0 && inr(&rect(), p)
}

pub fn toggle() {
    s().volume_inspector_collapsed = !s().volume_inspector_collapsed;
    set_scroll(s().scroll);
    if (0..s().items.len() as i32).contains(&s().focus) {
        ensure_visible(s().focus);
    }
    crate::invalidate();
}

pub fn click(p: Ponto) -> bool {
    if !contains(p) {
        return false;
    }
    if p.y < rect().top + BAR_H {
        toggle();
    }
    true
}

pub fn hovering_toggle(p: Ponto) -> bool {
    contains(p) && p.y < rect().top + BAR_H
}

pub fn usage_color(pal: &Palette, space: Space) -> Cor {
    if space.low() {
        if s().dark { col(0.98, 0.67, 0.40, 1.0) } else { col(0.72, 0.37, 0.12, 1.0) }
    } else {
        pal.accent
    }
}

unsafe fn draw_ring(rt: &ID2D1RenderTarget, pal: &Palette, b: &ID2D1SolidColorBrush, center: Ponto, space: Space) {
    let radius = 30.0;
    let bounds = ell(center, radius, radius);
    b.SetColor(&pal.line);
    rt.DrawEllipse(&bounds, b, 5.0, None);
    let fraction = space.fraction();
    if fraction <= 0.0 {
        return;
    }
    b.SetColor(&usage_color(pal, space));
    if fraction >= 1.0 {
        rt.DrawEllipse(&bounds, b, 5.0, None);
        return;
    }
    let Ok(factory) = rt.GetFactory() else { return };
    let Ok(path) = factory.CreatePathGeometry() else { return };
    let Ok(sink) = path.Open() else { return };
    let angle = fraction * std::f32::consts::TAU;
    sink.BeginFigure(pt(center.x, center.y - radius), D2D1_FIGURE_BEGIN_HOLLOW);
    sink.AddArc(&D2D1_ARC_SEGMENT {
        point: pt(center.x + radius * angle.sin(), center.y - radius * angle.cos()),
        size: D2D_SIZE_F { width: radius, height: radius },
        rotationAngle: 0.0,
        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
        arcSize: if fraction > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
    });
    sink.EndFigure(D2D1_FIGURE_END_OPEN);
    if sink.Close().is_ok() {
        rt.DrawGeometry(&path, b, 5.0, None);
    }
}

pub unsafe fn draw(rt: &ID2D1RenderTarget, pal: &Palette, b: &ID2D1SolidColorBrush) {
    let width = width();
    if width == 0.0 {
        return;
    }
    let area = rect();
    let expanded = width > CLOSED;
    rt.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED);
    b.SetColor(&pal.content);
    rt.FillRectangle(&area, b);
    let bb = br(b);
    b.SetColor(&pal.line);
    line(rt, &bb, area.left + 0.5, area.top, area.left + 0.5, area.bottom, 1.0);
    line(rt, &bb, area.left, area.top + BAR_H, area.right, area.top + BAR_H, 1.0);
    let x = area.right - CLOSED / 2.0;
    let y = area.top + BAR_H / 2.0;
    let dir = if expanded { 1.0 } else { -1.0 };
    b.SetColor(&pal.text2);
    line(rt, &bb, x - 2.0 * dir, y - 4.0, x + 2.0 * dir, y, 1.5);
    line(rt, &bb, x + 2.0 * dir, y, x - 2.0 * dir, y + 4.0, 1.5);
    if expanded {
        draw_details(rt, pal, b, area);
    }
    rt.PopAxisAlignedClip();
}

unsafe fn draw_details(rt: &ID2D1RenderTarget, pal: &Palette, b: &ID2D1SolidColorBrush, area: RectF) {
    let left = area.left + 12.0;
    let right = area.right - 12.0;
    let (tf, tf_header, tf_value, tf_pct, tf_available) = {
        let f = &s().f;
        (f.row.clone(), f.header_l.clone(), f.row_r.clone(), f.label.clone(), f.preview_name.clone())
    };
    let bb = br(b);
    b.SetColor(&pal.text);
    text(rt, &label("Detalhes (Alt+I)"), &tf_header, rf(left, area.top, area.right - CLOSED, area.top + BAR_H), &bb);
    let index = single_selected();
    if index < 0 {
        b.SetColor(&pal.text2);
        text(rt, &label("Selecione uma unidade"), &tf, rf(left, area.top + 52.0, right, area.top + 88.0), &bb);
        return;
    }
    let e = s().items[index as usize].clone();
    let volume = volume(&e.path);
    let title_y = area.top + BAR_H + 12.0;
    crate::volumegrid::draw_volume_icon(rt, pal, b, &e, rf(left, title_y, left + 24.0, title_y + 24.0));
    b.SetColor(&pal.text);
    text(rt, &e.label, &tf_header, rf(left + 30.0, title_y, right, title_y + 24.0), &bb);

    if volume.as_ref().is_some_and(|v| v.kind == VolumeKind::Cloud) {
        let y = title_y + 30.0;
        b.SetColor(&pal.text2);
        text(rt, &label("Armazenamento na Nuvem"), &tf, rf(left, y, right, y + 22.0), &bb);
        b.SetColor(&pal.line);
        line(rt, &bb, left, y + 30.0, right, y + 30.0, 1.0);
        b.SetColor(&pal.text2);
        text(rt, &label("Localização"), &tf_header, rf(left, y + 36.0, right, y + 56.0), &bb);
        if let Ok(path) = app2d::dw().CreateTextLayout(&w(&e.path), &tf, right - left, (area.bottom - y - 56.0).max(0.0)) {
            let _ = path.SetWordWrapping(DWRITE_WORD_WRAPPING_CHARACTER);
            b.SetColor(&pal.text);
            rt.DrawTextLayout(pt(left, y + 56.0), &path, b, D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
        return;
    }

    let space = volume.as_ref().and_then(|v| v.space);
    let meter_y = title_y + 65.0;
    let unavailable = label("Espaço indisponível");
    if let Some(space) = space {
        let center = pt((left + right) / 2.0, meter_y);
        draw_ring(rt, pal, b, center, space);
        b.SetColor(&pal.text);
        text(rt, &format!("{} %", space.percent()), &tf_pct, rf(center.x - 26.0, meter_y - 10.0, center.x + 26.0, meter_y + 13.0), &bb);
        text(rt, &cf!(tr("%ls disponíveis"), bytes(space.free)), &tf_available, rf(left, meter_y + 34.0, right, meter_y + 65.0), &bb);
    } else {
        b.SetColor(&pal.text2);
        text(rt, &unavailable, &tf, rf(left, meter_y - 12.0, right, meter_y + 12.0), &bb);
    }
    let display = |value: Option<u64>| value.map(bytes).unwrap_or_else(|| "—".into());
    let kind = match volume.as_ref().map(|v| v.kind) {
        Some(VolumeKind::Fixed) => label("Disco interno"),
        Some(VolumeKind::Removable) => label("Disco externo"),
        Some(VolumeKind::Network) => label("Disco de rede"),
        Some(VolumeKind::Optical) => label("Unidade óptica"),
        Some(VolumeKind::Cloud) | None => "—".into(),
    };
    let rows = [
        ("Capacidade", display(space.map(|v| v.total))),
        ("Utilizado", display(space.map(Space::used))),
        ("Espaço livre", display(space.map(|v| v.free))),
        ("Formato", volume.as_ref().and_then(|v| v.format.as_deref()).unwrap_or("—").into()),
        ("Tipo", kind),
    ];
    let mut y = meter_y + 66.0;
    for (name, value) in rows {
        b.SetColor(&pal.line);
        line(rt, &bb, left, y, right, y, 1.0);
        let value_w = (crate::desenho::text_width(&value, &tf_value) + 2.0).min((right - left) * 0.55);
        b.SetColor(&pal.text2);
        text(rt, &label(name), &tf, rf(left, y, right - value_w - 4.0, y + 22.0), &bb);
        b.SetColor(&pal.text);
        text(rt, &value, &tf_value, rf(right - value_w, y, right, y + 22.0), &bb);
        y += 22.0;
    }
    if volume.as_ref().is_some_and(|v| v.read_only) {
        b.SetColor(&pal.text2);
        text(rt, &label("Somente leitura"), &tf, rf(left, y + 4.0, right, y + 26.0), &bb);
    }
}
