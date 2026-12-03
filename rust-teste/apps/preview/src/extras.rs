use super::*;
use comum::windows::Win32::UI::Controls::Dialogs::{
    ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW,
};

const FILTERS: &[(&str, &str)] = &[(
    "Image",
    "*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp;*.tiff;*.heic",
)];
const PROJECT_FILTER: &[(&str, &str)] = &[("WacOS Image", "*.wacimg")];

#[derive(Default)]
pub struct Editor {
    pub project: Option<String>,
    pub selected: Option<usize>,
    pub moving: Option<Ponto>,
    custom: COLORREF,
    favorites: [COLORREF; 16],
    background: Option<(u32, u32, u32, u32)>,
}

impl Editor {
    pub fn load() -> Self {
        let config = settings_path()
            .and_then(|path| ajustes::ler(&path).ok())
            .unwrap_or_default();
        let number = |name| config.get(name).and_then(|value| value.parse::<u32>().ok());
        let custom = COLORREF(number("color").unwrap_or(0x995521).min(0xFFFFFF));
        let mut favorites = [COLORREF(0xFFFFFF); 16];
        if let Some(value) = config.get("favorites") {
            for (slot, word) in favorites.iter_mut().zip(value.split(',')) {
                if let Ok(value) = word.parse::<u32>() {
                    *slot = COLORREF(value.min(0xFFFFFF));
                }
            }
        }
        let background = match (
            number("padding"),
            number("ratio_width"),
            number("ratio_height"),
            number("fill"),
        ) {
            (Some(padding), Some(w), Some(h), Some(fill))
                if padding <= 512 && w <= 32 && h <= 32 =>
            {
                Some((padding, w, h, fill.min(0xFFFFFF)))
            }
            _ => None,
        };
        Self {
            custom,
            favorites,
            background,
            ..Default::default()
        }
    }

    fn save(&self) {
        let Some(path) = settings_path() else { return };
        let mut config = std::collections::BTreeMap::new();
        config.insert("color".into(), self.custom.0.to_string());
        config.insert(
            "favorites".into(),
            self.favorites
                .iter()
                .map(|c| c.0.to_string())
                .collect::<Vec<_>>()
                .join(","),
        );
        if let Some((padding, w, h, fill)) = self.background {
            for (key, value) in [
                ("padding", padding),
                ("ratio_width", w),
                ("ratio_height", h),
                ("fill", fill),
            ] {
                config.insert(key.into(), value.to_string());
            }
        }
        if std::fs::create_dir_all(path.parent().unwrap()).is_ok() {
            let _ = ajustes::gravar(&path, &config);
        }
    }
}

fn settings_path() -> Option<std::path::PathBuf> {
    ajustes::caminho_padrao().map(|path| path.with_file_name("preview-image-tools.txt"))
}

fn painted(c: COLORREF) -> Cor {
    rgb(
        (c.0 & 255) as i32,
        ((c.0 >> 8) & 255) as i32,
        ((c.0 >> 16) & 255) as i32,
        1.0,
    )
}

pub fn custom_color() -> Cor {
    painted(a().editor.custom)
}

pub fn selected_color() -> Cor {
    COLORS.get(a().color).copied().unwrap_or_else(custom_color)
}

fn pick_color(initial: COLORREF) -> Option<COLORREF> {
    let owner = a().hwnd;
    let mut favorites = a().editor.favorites;
    let mut choose = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: owner,
        rgbResult: initial,
        lpCustColors: favorites.as_mut_ptr(),
        Flags: CC_FULLOPEN | CC_RGBINIT,
        ..Default::default()
    };
    let ok = unsafe { ChooseColorW(&mut choose).as_bool() };
    a().editor.favorites = favorites;
    a().editor.save();
    ok.then_some(choose.rgbResult)
}

pub fn choose_palette() {
    if let Some(color) = pick_color(a().editor.custom) {
        a().editor.custom = color;
        a().editor.save();
        color_selected(COLORS.len());
    }
}

pub fn color_selected(index: usize) {
    a().color = index;
    let fill = selected_color();
    if let Some(annotation) = a()
        .editor
        .selected
        .and_then(|selected| a().anns.get_mut(selected))
    {
        annotation.col = fill;
        a().dirty = true;
    }
}

fn error(message: String) {
    message_box(&message, &tr("Pré-Visualização"), MB_OK | MB_ICONERROR);
}

fn canvas_error() {
    error(capture_text(
        "A imagem resultante é grande demais.",
        "The resulting image is too large.",
        "L’image obtenue dépasse la taille maximale.",
    ));
}

fn update_canvas(canvas: canvas::Canvas) {
    let (x, y) = canvas.offset;
    let app = a();
    app.img_px = canvas.pixels;
    app.img_w = canvas.width;
    app.img_h = canvas.height;
    for annotation in &mut app.anns {
        for p in &mut annotation.pts {
            p.x += x as f32;
            p.y += y as f32;
        }
    }
    updated_dimensions();
}

fn updated_dimensions() {
    reset_image_page();
    let app = a();
    app.fit = true;
    app.sx = 0.0;
    app.sy = 0.0;
    app.dirty = true;
    invalidate();
}

pub fn combine_file(path: Option<&str>, vertical: bool) {
    if a().pdf || a().img_px.is_empty() {
        return;
    }
    let file;
    let path = match path {
        Some(path) => path,
        None => {
            file = pick_file(false, FILTERS, None, None);
            let Some(chosen) = file.as_deref() else {
                return;
            };
            chosen
        }
    };
    let wide = wz(path);
    let st = unsafe {
        SHCreateStreamOnFileEx(
            pc(&wide),
            (STGM_READ | STGM_SHARE_DENY_NONE).0,
            0,
            FALSE,
            None,
        )
    };
    let Some(other) = st.ok().and_then(|st| decode_stream(&a().wic, &st)) else {
        error(capture_text(
            "Não foi possível adicionar a imagem.",
            "Could not add the image.",
            "Impossible d’ajouter l’image.",
        ));
        return;
    };
    bake_rotation();
    let state = a();
    if let Some(canvas) = canvas::combine(
        (&state.img_px, state.img_w, state.img_h),
        (&other.pixels, other.width, other.height),
        vertical,
    ) {
        update_canvas(canvas);
    } else {
        canvas_error();
    }
}

fn flip(vertical: bool) {
    bake_rotation();
    let state = a();
    canvas::flip(&mut state.img_px, state.img_w, state.img_h, vertical);
    for annotation in &mut state.anns {
        for p in &mut annotation.pts {
            if vertical {
                p.y = state.img_h as f32 - p.y;
            } else {
                p.x = state.img_w as f32 - p.x;
            }
        }
    }
    updated_dimensions();
}

fn resize(percent: u32) {
    bake_rotation();
    let state = a();
    let scale = |v| (v * percent + 50) / 100;
    let (width, height) = (scale(state.img_w).max(1), scale(state.img_h).max(1));
    let Some(bytes) = project::byte_count(width, height) else {
        canvas_error();
        return;
    };
    let resize_wic = (|| unsafe {
        let bitmap = state.wic.CreateBitmapFromMemory(
            state.img_w,
            state.img_h,
            &GUID_WICPixelFormat32bppPBGRA,
            state.img_w * 4,
            &state.img_px,
        )?;
        let scaler = state.wic.CreateBitmapScaler()?;
        scaler.Initialize(
            &bitmap,
            width,
            height,
            WICBitmapInterpolationModeHighQualityCubic,
        )?;
        let mut pixels = vec![0; bytes];
        scaler.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
        Ok::<_, Error>(pixels)
    })();
    let Ok(pixels) = resize_wic else {
        error(capture_text(
            "Não foi possível redimensionar.",
            "Could not resize the image.",
            "Impossible de redimensionner l’image.",
        ));
        return;
    };
    for annotation in &mut state.anns {
        for point in &mut annotation.pts {
            point.x *= width as f32 / state.img_w as f32;
            point.y *= height as f32 / state.img_h as f32;
        }
    }
    update_canvas(canvas::Canvas {
        width,
        height,
        pixels,
        offset: (0, 0),
    });
}

pub fn save_project(force_dialog: bool) {
    commit_text();
    if a().pdf || a().img_px.is_empty() {
        return;
    }
    let path = if !force_dialog {
        a().editor.project.clone()
    } else {
        None
    };
    let path = match path {
        Some(path) => path,
        None => {
            let prompt = capture_text(
                "O projeto mantém a imagem original, incluindo as áreas mascaradas. Exporte em PNG para compartilhar a imagem final.",
                "The project retains the original image, including masked areas. Export as PNG to share the finished image.",
                "Le projet conserve l’image d’origine, y compris les zones masquées. Exportez en PNG pour partager l’image finale.",
            );
            if message_box(
                &prompt,
                &tr("Pré-Visualização"),
                MB_OKCANCEL | MB_ICONINFORMATION,
            ) != IDOK
            {
                return;
            }
            let name = std::path::Path::new(&a().path)
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let Some(path) = pick_file(true, PROJECT_FILTER, Some("wacimg"), Some(&name)) else {
                return;
            };
            if ext_of(&path) == "wacimg" {
                path
            } else {
                format!("{path}.wacimg")
            }
        }
    };
    bake_rotation();
    let state = a();
    if project::write(
        Path::new(&path),
        state.img_w,
        state.img_h,
        state.img_dpi,
        &state.img_px,
        &state.anns,
    )
    .is_ok()
    {
        state.editor.project = Some(path);
        if !capture_edit() {
            a().dirty = false;
        }
    } else {
        error(capture_text(
            "Não foi possível salvar o projeto.",
            "Could not save the project.",
            "Impossible d’enregistrer le projet.",
        ));
    }
}

fn background(config: (u32, u32, u32, u32)) {
    bake_rotation();
    let (padding, width, height, color) = config;
    let color = [
        ((color >> 16) & 255) as u8,
        ((color >> 8) & 255) as u8,
        (color & 255) as u8,
        255,
    ];
    let state = a();
    if let Some(canvas) = canvas::background(
        &state.img_px,
        state.img_w,
        state.img_h,
        padding,
        (width, height),
        color,
    ) {
        state.editor.background = Some(config);
        state.editor.save();
        update_canvas(canvas);
    } else {
        canvas_error();
    }
}

pub const PALETTE: i32 = 3;
pub const PICK_COLOR: i32 = 4;
pub const SAVE_PROJECT: i32 = 5;
pub const TRANSLATE: i32 = 17;
pub const SAMPLE: i32 = 18;

const FLIP_H: i32 = 20;
const FLIP_V: i32 = 21;
const ADD_H: i32 = 22;
const ADD_V: i32 = 23;
const BG_LAST: i32 = 30;
const BG_LIGHT: i32 = 31;
const BG_DARK: i32 = 32;
const BG_SQUARE: i32 = 33;
const BG_WIDE: i32 = 34;
const BG_TALL: i32 = 35;
const RESIZE: i32 = 40;

pub unsafe fn append_image_commands(menu: HMENU) {
    let group = |name: String, commands: &[(i32, String)]| {
        let Ok(submenu) = CreatePopupMenu() else {
            return;
        };
        for (command, label) in commands {
            let flags = if *command == BG_LAST && a().editor.background.is_none() {
                MF_GRAYED
            } else {
                MF_STRING
            };
            app2d::append_menu(submenu, flags, *command as usize, label);
        }
        app2d::append_menu(menu, MF_POPUP, submenu.0 as usize, &name);
    };
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    app2d::append_menu(
        menu,
        MF_STRING,
        SAVE_PROJECT as usize,
        &capture_text(
            "Salvar projeto editável…",
            "Save editable project…",
            "Enregistrer un projet modifiable…",
        ),
    );
    group(
        capture_text("Imagem", "Image", "Image"),
        &[
            (
                FLIP_H,
                capture_text(
                    "Espelhar horizontalmente",
                    "Flip horizontally",
                    "Retourner horizontalement",
                ),
            ),
            (
                FLIP_V,
                capture_text(
                    "Espelhar verticalmente",
                    "Flip vertically",
                    "Retourner verticalement",
                ),
            ),
            (
                ADD_H,
                capture_text(
                    "Adicionar imagem à direita…",
                    "Add image on the right…",
                    "Ajouter une image à droite…",
                ),
            ),
            (
                ADD_V,
                capture_text(
                    "Adicionar imagem abaixo…",
                    "Add image below…",
                    "Ajouter une image en dessous…",
                ),
            ),
        ],
    );
    group(
        capture_text("Redimensionar", "Resize", "Redimensionner"),
        &[
            (RESIZE, "25 %".into()),
            (RESIZE + 1, "50 %".into()),
            (RESIZE + 2, "75 %".into()),
            (RESIZE + 3, "150 %".into()),
            (RESIZE + 4, "200 %".into()),
        ],
    );
    group(
        capture_text(
            "Fundo e margens",
            "Background and padding",
            "Arrière-plan et marges",
        ),
        &[
            (
                BG_LAST,
                capture_text(
                    "Reutilizar o último fundo",
                    "Reuse last background",
                    "Réutiliser le dernier arrière-plan",
                ),
            ),
            (
                BG_LIGHT,
                capture_text(
                    "Fundo claro · 32 px",
                    "Light background · 32 px",
                    "Fond clair · 32 px",
                ),
            ),
            (
                BG_DARK,
                capture_text(
                    "Fundo escuro · 64 px",
                    "Dark background · 64 px",
                    "Fond sombre · 64 px",
                ),
            ),
            (
                BG_SQUARE,
                capture_text(
                    "Quadrado · 48 px · cor…",
                    "Square · 48 px · color…",
                    "Carré · 48 px · couleur…",
                ),
            ),
            (
                BG_WIDE,
                capture_text(
                    "Paisagem 16:9 · 48 px · cor…",
                    "Landscape 16:9 · 48 px · color…",
                    "Paysage 16:9 · 48 px · couleur…",
                ),
            ),
            (
                BG_TALL,
                capture_text(
                    "Retrato 9:16 · 48 px · cor…",
                    "Portrait 9:16 · 48 px · color…",
                    "Portrait 9:16 · 48 px · couleur…",
                ),
            ),
        ],
    );
}

pub fn image_command(command: i32) {
    match command {
        SAVE_PROJECT => save_project(true),
        FLIP_H | FLIP_V => flip(command == FLIP_V),
        ADD_H | ADD_V => combine_file(None, command == ADD_V),
        BG_LAST => {
            if let Some(config) = a().editor.background {
                background(config);
            }
        }
        BG_LIGHT => background((32, 0, 0, 0xF5F5F2)),
        BG_DARK => background((64, 0, 0, 0x282424)),
        BG_SQUARE | BG_WIDE | BG_TALL => {
            let (w, h) = [(1, 1), (16, 9), (9, 16)][(command - BG_SQUARE) as usize];
            if let Some(color) = pick_color(a().editor.custom) {
                background((48, w, h, color.0));
            }
        }
        RESIZE..=44 => resize([25, 50, 75, 150, 200][(command - RESIZE) as usize]),
        _ => {}
    }
}

pub fn sample(at: Ponto) {
    let Some(color) = (|| unsafe {
        let bitmap = render_export(0, false).ok()?;
        let (width, height) = (a().img_w, a().img_h);
        let x = (at.x as i32).clamp(0, width as i32 - 1);
        let y = (at.y as i32).clamp(0, height as i32 - 1);
        let mut pixel = [0; 4];
        bitmap
            .CopyPixels(
                &WICRect {
                    X: x,
                    Y: y,
                    Width: 1,
                    Height: 1,
                },
                4,
                &mut pixel,
            )
            .ok()?;
        let channel = |value: u8| {
            u32::from(value)
                .saturating_mul(255)
                .checked_div(u32::from(pixel[3]))
                .unwrap_or(0)
                .min(255)
        };
        Some(COLORREF(
            channel(pixel[2]) | (channel(pixel[1]) << 8) | (channel(pixel[0]) << 16),
        ))
    })() else {
        return;
    };
    a().editor.custom = color;
    a().editor.save();
    color_selected(COLORS.len());
}
