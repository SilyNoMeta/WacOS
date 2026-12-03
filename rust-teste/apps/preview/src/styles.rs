use super::*;

pub const ARROW_FILLED: i32 = 19;
pub const ARROW_DOUBLE: i32 = 20;
pub const ARROW_CURVE: i32 = 21;
pub const TEXT_BOLD: i32 = 22;
pub const TEXT_TITLE: i32 = 23;
pub const TEXT_CODE: i32 = 24;
pub const TEXT_LIGHT: i32 = 25;
pub const TEXT_DARK: i32 = 26;
pub const TEXT_OUTLINE: i32 = 27;

pub fn is_text(tool: i32) -> bool {
    tool == T_TEXT || (TEXT_BOLD..=TEXT_OUTLINE).contains(&tool)
}

pub fn is_arrow(tool: i32) -> bool {
    tool == T_ARROW || (ARROW_FILLED..=ARROW_CURVE).contains(&tool)
}

pub fn labels(tool: i32) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match tool {
        ARROW_FILLED => ("Seta cheia", "Filled arrow", "Flèche pleine"),
        ARROW_DOUBLE => ("Seta dupla", "Double-headed arrow", "Flèche à deux pointes"),
        ARROW_CURVE => ("Seta curva", "Curved arrow", "Flèche courbe"),
        TEXT_BOLD => ("Negrito", "Bold", "Gras"),
        TEXT_TITLE => ("Título", "Title", "Titre"),
        TEXT_CODE => ("Monoespaçado", "Monospace", "Chasse fixe"),
        TEXT_LIGHT => ("Etiqueta clara", "Light label", "Étiquette claire"),
        TEXT_DARK => ("Etiqueta escura", "Dark label", "Étiquette sombre"),
        TEXT_OUTLINE => ("Contorno", "Outline", "Contour"),
        _ => return None,
    })
}

pub fn text_size(tool: i32) -> f32 {
    if tool == TEXT_TITLE {
        31.0
    } else {
        18.0
    }
}

pub unsafe fn draw_arrow(
    target: &ID2D1RenderTarget,
    brush: &ID2D1SolidColorBrush,
    start: Ponto,
    end: Ponto,
    style: i32,
    width: f32,
    scale: f32,
    round: Option<&ID2D1StrokeStyle>,
) {
    let (dx, dy) = (end.x - start.x, end.y - start.y);
    let extent = dx.hypot(dy);
    if extent < 0.1 {
        return;
    }
    let previous = if style == ARROW_CURVE {
        let control = (extent * 0.24).min(65.0 * scale);
        let shift = pt(-dy / extent * control, dx / extent * control);
        let c1 = pt(start.x + dx / 3.0 + shift.x, start.y + dy / 3.0 + shift.y);
        let c2 = pt(
            start.x + dx * (2.0 / 3.0) + shift.x,
            start.y + dy * (2.0 / 3.0) + shift.y,
        );
        if let Ok(path) = d2d().CreatePathGeometry() {
            if let Ok(sink) = path.Open() {
                sink.BeginFigure(start, D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: c1,
                    point2: c2,
                    point3: end,
                });
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                let _ = sink.Close();
                target.DrawGeometry(&path, brush, width, round);
            }
        }
        c2
    } else {
        target.DrawLine(
            start,
            end,
            brush,
            if style == ARROW_FILLED {
                width * 1.65
            } else {
                width
            },
            round,
        );
        start
    };
    let head = |from: Ponto, to: Ponto| {
        let angle = (to.y - from.y).atan2(to.x - from.x);
        let size = (15.0 * scale).min(extent * 0.65);
        let point = |angle: f32| pt(to.x - size * angle.cos(), to.y - size * angle.sin());
        let points = [point(angle - 0.52), point(angle + 0.52)];
        if style == ARROW_FILLED {
            if let Ok(path) = d2d().CreatePathGeometry() {
                if let Ok(sink) = path.Open() {
                    sink.BeginFigure(to, D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddLines(&points);
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    let _ = sink.Close();
                    target.FillGeometry(&path, brush, None);
                }
            }
        } else {
            for p in points {
                target.DrawLine(to, p, brush, width, round);
            }
        }
    };
    head(previous, end);
    if style == ARROW_DOUBLE {
        head(end, start);
    }
}

pub unsafe fn draw_text(
    target: &ID2D1RenderTarget,
    brush: &ID2D1SolidColorBrush,
    annotation: &Ann,
    anchor: Ponto,
    scale: f32,
) {
    let style = annotation.tool;
    let size = (text_size(style) * scale).max(1.0);
    let family = if style == TEXT_CODE {
        "Consolas"
    } else {
        "Segoe UI"
    };
    let weight = if matches!(style, TEXT_TITLE | TEXT_BOLD) {
        DWRITE_FONT_WEIGHT_BOLD
    } else {
        DWRITE_FONT_WEIGHT_NORMAL
    };
    let format = fmt(
        family,
        size,
        weight,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    );
    let wide = w(&annotation.text);
    if let Ok(layout) = dw().CreateTextLayout(&wide, &format, 16_384.0, size * 2.0) {
        if matches!(style, TEXT_LIGHT | TEXT_DARK | TEXT_CODE) {
            let dark = style == TEXT_DARK;
            let mut metric = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut metric);
            let tray = rf(
                anchor.x - 4.0 * scale,
                anchor.y - 2.0 * scale,
                anchor.x + metric.width + 4.0 * scale,
                anchor.y + metric.height + 2.0 * scale,
            );
            brush.SetColor(&if dark {
                col(0.06, 0.07, 0.09, 0.94)
            } else {
                col(0.97, 0.98, 1.0, 0.94)
            });
            target.FillRoundedRectangle(&rr(tray, 4.0 * scale, 4.0 * scale), brush);
            brush.SetColor(&if dark {
                col(1.0, 1.0, 1.0, 1.0)
            } else {
                col(0.08, 0.08, 0.10, 1.0)
            });
        } else if style == TEXT_OUTLINE {
            brush.SetColor(&col(0.0, 0.0, 0.0, 1.0));
            let out = scale.max(1.0);
            for (dx, dy) in [(-out, 0.0), (out, 0.0), (0.0, -out), (0.0, out)] {
                target.DrawTextLayout(
                    pt(anchor.x + dx, anchor.y + dy),
                    &layout,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
            brush.SetColor(&col(1.0, 1.0, 1.0, 1.0));
        }
        target.DrawTextLayout(anchor, &layout, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
    }
}

pub unsafe fn append_tool_choices(menu: HMENU) {
    for (name, tools) in [
        (
            capture_text("Estilos de seta", "Arrow styles", "Styles de flèche"),
            vec![T_ARROW, ARROW_FILLED, ARROW_DOUBLE, ARROW_CURVE],
        ),
        (
            capture_text("Estilos de texto", "Text styles", "Styles de texte"),
            vec![
                T_TEXT,
                TEXT_BOLD,
                TEXT_TITLE,
                TEXT_CODE,
                TEXT_LIGHT,
                TEXT_DARK,
                TEXT_OUTLINE,
            ],
        ),
    ] {
        if let Ok(submenu) = CreatePopupMenu() {
            for tool in tools {
                let flags = if a().tool == tool {
                    MF_CHECKED
                } else {
                    MF_STRING
                };
                app2d::append_menu(submenu, flags, (100 + tool) as usize, &tool_name(tool));
            }
            app2d::append_menu(menu, MF_POPUP, submenu.0 as usize, &name);
        }
    }
}
