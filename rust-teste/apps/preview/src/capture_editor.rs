use super::*;

pub const FOOTER: f32 = 58.0;
pub const STROKE_WIDTHS: [u32; 5] = [2, 4, 6, 8, 12];
pub const B_ZOOM_MENU: i32 = 20;
pub const B_UNDO: i32 = 21;
pub const B_REDO: i32 = 22;
pub const B_MORE: i32 = 23;

const TOOLS: [(i32, u16); 6] = [
    (extras::TRANSLATE, 0),
    (T_PEN, 0xE70F),
    (T_ARROW, 0xE72A),
    (T_RECT, 0xE739),
    (T_OVAL, 0xEA3A),
    (T_TEXT, 0xE8D2),
];

pub fn title() -> String {
    capture_text("Editor de imagens", "Image Editor", "Éditeur d’images")
}

fn surface(dark: bool) -> Cor {
    c2(dark, col(0.17, 0.18, 0.20, 1.0), col(0.95, 0.95, 0.97, 1.0))
}

fn foreground(dark: bool, opacity: f32) -> Cor {
    c2(
        dark,
        col(1.0, 1.0, 1.0, opacity),
        col(0.04, 0.06, 0.09, opacity),
    )
}

pub unsafe fn paint_header(
    rt: &ID2D1RenderTarget,
    brush: &ID2D1SolidColorBrush,
    dark: bool,
    width: f32,
    subtitle: &str,
) {
    brush.SetColor(&surface(dark));
    rt.FillRectangle(&rf(0.0, 0.0, width, TOOLH), brush);
    brush.SetColor(&foreground(dark, 0.14));
    rt.DrawLine(
        pt(0.0, TOOLH - 0.5),
        pt(width, TOOLH - 0.5),
        brush,
        1.0,
        None,
    );
    let left = if a().unified { 98.0 } else { 14.0 };
    let zoom_rect = rf(width - 286.0, 10.0, width - 196.0, 42.0);
    brush.SetColor(&foreground(dark, 0.08));
    rt.DrawRoundedRectangle(&rr(zoom_rect, 7.0, 7.0), brush, 1.0, None);
    a().btns.clear();
    a().btns.push(Btn {
        id: B_ZOOM_MENU,
        glyph: 0,
        r: zoom_rect,
    });
    brush.SetColor(&foreground(dark, 0.92));
    txt(
        rt,
        brush,
        &format!("{} %  ▾", (zoom() * 100.0).round() as i32),
        &a().tf_empty,
        zoom_rect,
        true,
    );
    for (index, (id, icon)) in [
        (B_MARK, 0xE70F),
        (B_CROP, 0xE7A8),
        (B_UNDO, 0xE7A7),
        (B_REDO, 0xE7A6),
        (B_MORE, 0xE712),
    ]
    .into_iter()
    .enumerate()
    {
        let x = width - 190.0 + index as f32 * 36.0;
        let bounds = rf(x, 10.0, x + 34.0, 42.0);
        let selected = a().hover_btn == a().btns.len() as i32 || (id == B_MARK && a().markup);
        if selected {
            brush.SetColor(&foreground(dark, 0.10));
            rt.FillRoundedRectangle(&rr(bounds, 6.0, 6.0), brush);
        }
        let enabled = match id {
            B_UNDO => revision::available(a(), false),
            B_REDO => revision::available(a(), true),
            _ => true,
        };
        brush.SetColor(&foreground(dark, if enabled { 0.9 } else { 0.32 }));
        glyph(rt, brush, icon, bounds);
        a().btns.push(Btn {
            id,
            glyph: icon,
            r: bounds,
        });
    }
    brush.SetColor(&foreground(dark, 0.94));
    glyph(rt, brush, 0xEB9F, rf(left, 9.0, left + 27.0, 36.0));
    txt(
        rt,
        brush,
        &title(),
        &a().tf_title,
        rf(left + 32.0, 5.0, zoom_rect.left - 10.0, 28.0),
        true,
    );
    brush.SetColor(&foreground(dark, 0.57));
    txt(
        rt,
        brush,
        subtitle,
        &a().tf_sub,
        rf(left + 32.0, 26.0, zoom_rect.left - 10.0, 47.0),
        true,
    );
}

const B_CROP: i32 = 24;

pub fn action(id: i32) -> bool {
    match id {
        B_CROP => {
            set_markup(true);
            choose_tool(T_CROP);
        }
        B_UNDO | B_REDO => {
            commit_text();
            revision::change(id == B_REDO);
        }
        B_MORE => {
            commit_text();
            let anchor = a()
                .btns
                .iter()
                .find(|button| button.id == id)
                .map(|button| button.r)
                .unwrap_or(rf(18.0, TOOLH, 54.0, TOOLH));
            markup_tools(anchor, true);
        }
        B_ZOOM_MENU => zoom_menu(),
        _ => return false,
    }
    invalidate();
    true
}

pub fn choose_tool(tool: i32) {
    commit_text();
    if a().tool == T_SIGN && tool != T_SIGN {
        end_sign_capture();
    }
    a().tool = tool;
    a().editor.selected = None;
    a().editor.selected_layer = None;
}

unsafe fn menu_at(menu: HMENU, anchor: RectF) -> i32 {
    let owner = a().hwnd;
    let mut point = POINT {
        x: (anchor.left * sc()).round() as i32,
        y: (anchor.bottom * sc()).round() as i32,
    };
    let _ = ClientToScreen(owner, &mut point);
    let choice = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_NONOTIFY,
        point.x,
        point.y,
        0,
        owner,
        None,
    )
    .0;
    let _ = DestroyMenu(menu);
    choice
}

fn zoom_menu() {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        app2d::append_menu(
            menu,
            if a().fit { MF_CHECKED } else { MF_STRING },
            1,
            &capture_text("Ajustar à janela", "Fit to window", "Adapter à la fenêtre"),
        );
        for percent in [25, 50, 100, 150, 200, 400] {
            let checked = !a().fit && (zoom() * 100.0).round() as usize == percent;
            app2d::append_menu(
                menu,
                if checked { MF_CHECKED } else { MF_STRING },
                percent,
                &format!("{percent} %"),
            );
        }
        let Some(anchor) = a()
            .btns
            .iter()
            .find(|button| button.id == B_ZOOM_MENU)
            .map(|button| button.r)
        else {
            let _ = DestroyMenu(menu);
            return;
        };
        match menu_at(menu, anchor) {
            1 => super::action(B_FIT),
            choice if choice >= 25 => set_zoom(choice as f32 / 100.0, None),
            _ => {}
        }
    }
}

pub fn color_menu(anchor: RectF) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        for (index, label) in [
            capture_text("Preto", "Black", "Noir"),
            capture_text("Vermelho", "Red", "Rouge"),
            capture_text("Laranja", "Orange", "Orange"),
            capture_text("Amarelo", "Yellow", "Jaune"),
            capture_text("Verde", "Green", "Vert"),
            capture_text("Azul", "Blue", "Bleu"),
            capture_text("Branco", "White", "Blanc"),
        ]
        .into_iter()
        .enumerate()
        {
            app2d::append_menu(
                menu,
                if a().color == index {
                    MF_CHECKED
                } else {
                    MF_STRING
                },
                index + 1,
                &label,
            );
        }
        app2d::append_menu(
            menu,
            MF_STRING,
            20,
            &capture_text(
                "Paleta personalizada…",
                "Custom colors…",
                "Couleurs personnalisées…",
            ),
        );
        match menu_at(menu, anchor) {
            choice @ 1..=7 => extras::color_selected(choice as usize - 1),
            20 => extras::choose_palette(),
            _ => {}
        }
    }
}

pub fn stroke_menu(anchor: RectF) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        for width in STROKE_WIDTHS {
            let item = if a().capture_stroke == width {
                MF_CHECKED
            } else {
                MF_STRING
            };
            app2d::append_menu(menu, item, width as usize, &format!("{width} pt"));
        }
        let choice = menu_at(menu, anchor) as u32;
        if STROKE_WIDTHS.contains(&choice) {
            a().capture_stroke = choice;
        }
    }
}

unsafe fn paint_pointer(rt: &ID2D1RenderTarget, brush: &ID2D1SolidColorBrush, bounds: RectF) {
    let cx = (bounds.left + bounds.right) / 2.0;
    let cy = (bounds.top + bounds.bottom) / 2.0;
    let points = [
        (cx - 5.0, cy - 8.0),
        (cx - 5.0, cy + 6.0),
        (cx - 1.0, cy + 2.0),
        (cx + 2.0, cy + 8.0),
        (cx + 4.0, cy + 7.0),
        (cx + 1.0, cy + 1.0),
        (cx + 7.0, cy + 1.0),
        (cx - 5.0, cy - 8.0),
    ];
    for line in points.windows(2) {
        rt.DrawLine(
            pt(line[0].0, line[0].1),
            pt(line[1].0, line[1].1),
            brush,
            1.25,
            a().round.as_ref(),
        );
    }
}

pub unsafe fn paint_controls(
    rt: &ID2D1RenderTarget,
    brush: &ID2D1SolidColorBrush,
    dark: bool,
    width: f32,
    bottom: f32,
) {
    a().mbtns.clear();
    if a().markup && !a().pages.is_empty() {
        let row = ((bottom - TOOLH - 22.0) / 9.0).clamp(20.0, 39.0);
        let total = row * 9.0 + 12.0;
        let canvas_top = page_rect(0).map(|canvas| canvas.top).unwrap_or(TOOLH);
        let top = (canvas_top + 23.0).clamp(TOOLH + 4.0, (bottom - total - 4.0).max(TOOLH + 4.0));
        let panel = rf(28.0, top, 83.0, top + total);
        brush.SetColor(&col(0.0, 0.0, 0.0, 0.16));
        rt.FillRoundedRectangle(
            &rr(
                rf(
                    panel.left + 1.0,
                    panel.top + 3.0,
                    panel.right + 2.0,
                    panel.bottom + 5.0,
                ),
                13.0,
                13.0,
            ),
            brush,
        );
        brush.SetColor(&c2(
            dark,
            col(0.16, 0.17, 0.20, 0.95),
            col(0.96, 0.97, 0.99, 0.95),
        ));
        rt.FillRoundedRectangle(&rr(panel, 13.0, 13.0), brush);
        brush.SetColor(&foreground(dark, 0.18));
        rt.DrawRoundedRectangle(&rr(panel, 13.0, 13.0), brush, 1.0, None);
        a().mbtns.push(MBtn {
            kind: 8,
            arg: 0,
            r: panel,
        });
        for (index, (tool, icon)) in TOOLS
            .into_iter()
            .chain([(0, 0), (0, 0), (0, 0xE712)])
            .enumerate()
        {
            let y = top + 6.0 + index as f32 * row;
            let bounds = rf(34.0, y, 77.0, y + row - 1.0);
            let kind = match index {
                6 => 7,
                7 => 9,
                8 => 4,
                _ => 0,
            };
            if kind == 0 && (a().tool == tool || a().hover_tool == Some(tool)) {
                brush.SetColor(&c2(
                    dark,
                    col(0.12, 0.43, 0.78, 0.78),
                    col(0.19, 0.52, 1.0, 0.30),
                ));
                rt.FillRoundedRectangle(&rr(bounds, 7.0, 7.0), brush);
            }
            if kind == 7 {
                let swatch = ell(
                    pt((bounds.left + bounds.right) / 2.0, y + row / 2.0),
                    10.0,
                    10.0,
                );
                brush.SetColor(
                    &COLORS
                        .get(a().color)
                        .copied()
                        .unwrap_or_else(extras::custom_color),
                );
                rt.FillEllipse(&swatch, brush);
                brush.SetColor(&foreground(dark, 0.35));
                rt.DrawEllipse(&swatch, brush, 1.0, None);
            } else if kind == 9 {
                brush.SetColor(&foreground(dark, 0.92));
                txt(
                    rt,
                    brush,
                    &format!("{} pt ▾", a().capture_stroke),
                    &a().tf_empty,
                    bounds,
                    true,
                );
            } else {
                brush.SetColor(&foreground(dark, 0.92));
                if tool == extras::TRANSLATE {
                    paint_pointer(rt, brush, bounds);
                } else {
                    glyph(rt, brush, icon, bounds);
                }
            }
            a().mbtns.push(MBtn {
                kind,
                arg: tool,
                r: bounds,
            });
        }
    }
    let footer = rf(0.0, bottom, width, bottom + FOOTER);
    brush.SetColor(&surface(dark));
    rt.FillRectangle(&footer, brush);
    brush.SetColor(&foreground(dark, 0.13));
    rt.DrawLine(
        pt(0.0, bottom + 0.5),
        pt(width, bottom + 0.5),
        brush,
        1.0,
        None,
    );
    let available = !a().pages.is_empty();
    for (kind, icon, label, left, right) in [
        (
            6,
            0xE8C8,
            capture_text("Copiar", "Copy", "Copier"),
            width - 254.0,
            width - 151.0,
        ),
        (
            3,
            0xE74E,
            capture_text("Salvar", "Save", "Enregistrer"),
            width - 139.0,
            width - 15.0,
        ),
    ] {
        let bounds = rf(left, bottom + 12.0, right, bottom + 46.0);
        let accent = kind == 3 && available;
        brush.SetColor(&if accent {
            col(0.03, 0.39, 0.94, 1.0)
        } else {
            c2(dark, col(0.23, 0.24, 0.27, 1.0), col(0.98, 0.98, 0.99, 1.0))
        });
        rt.FillRoundedRectangle(&rr(bounds, 8.0, 8.0), brush);
        brush.SetColor(&foreground(dark, 0.16));
        rt.DrawRoundedRectangle(&rr(bounds, 8.0, 8.0), brush, 1.0, None);
        brush.SetColor(&if accent {
            col(1.0, 1.0, 1.0, 1.0)
        } else {
            foreground(dark, if available { 0.9 } else { 0.4 })
        });
        glyph(
            rt,
            brush,
            icon,
            rf(left + 9.0, bounds.top, left + 33.0, bounds.bottom),
        );
        txt(
            rt,
            brush,
            &label,
            &a().tf_empty,
            rf(left + 31.0, bounds.top, right - 7.0, bounds.bottom),
            true,
        );
        if available {
            a().mbtns.push(MBtn {
                kind,
                arg: 0,
                r: bounds,
            });
        }
    }
}
