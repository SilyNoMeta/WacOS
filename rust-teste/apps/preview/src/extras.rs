use super::*;
use comum::windows::Win32::UI::Controls::Dialogs::{
    ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW,
};

const FILTERS: &[(&str, &str)] = &[(
    "Image",
    "*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp;*.tiff;*.heic",
)];
const PROJECT_FILTER: &[(&str, &str)] = &[("WacOS Image", "*.wacimg")];
type Preferences = std::collections::BTreeMap<String, String>;

#[derive(Clone)]
struct Background {
    padding: u32,
    aspect: (u32, u32),
    color: u32,
    image: Option<String>,
    balance: bool,
}

impl Background {
    fn new(padding: u32, aspect: (u32, u32), color: u32) -> Self {
        Self {
            padding,
            aspect,
            color,
            image: None,
            balance: false,
        }
    }

    fn read(config: &Preferences, prefix: &str) -> Option<Self> {
        let value = |key| config.get(&format!("{prefix}{key}"));
        let number = |key| value(key)?.parse::<u32>().ok();
        let padding = number("padding")?;
        let (w, h) = (number("ratio_width")?, number("ratio_height")?);
        if padding > 512 || w > 32 || h > 32 {
            return None;
        }
        let mut preset = Self::new(padding, (w, h), number("fill")?.min(0xFFFFFF));
        preset.image = value("image").filter(|path| !path.is_empty()).cloned();
        preset.balance = value("balance").is_some_and(|setting| setting == "1");
        Some(preset)
    }

    fn write(&self, config: &mut Preferences, prefix: &str) {
        for (key, value) in [
            ("padding", self.padding),
            ("ratio_width", self.aspect.0),
            ("ratio_height", self.aspect.1),
            ("fill", self.color),
            ("balance", u32::from(self.balance)),
        ] {
            config.insert(format!("{prefix}{key}"), value.to_string());
        }
        if let Some(image) = &self.image {
            config.insert(format!("{prefix}image"), image.clone());
        }
    }
}

#[derive(Default)]
pub struct Editor {
    pub project: Option<String>,
    pub selected: Option<usize>,
    pub moving: Option<Ponto>,
    pub layers: Vec<project::Layer>,
    pub selected_layer: Option<usize>,
    pub crop_aspect: (u32, u32),
    pub history: revision::History,
    pub move_recorded: bool,
    pub sampling_screen: bool,
    custom: COLORREF,
    favorites: [COLORREF; 16],
    background: Option<Background>,
    presets: [Option<Background>; 3],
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
        let background = Background::read(&config, "");
        let presets =
            std::array::from_fn(|index| Background::read(&config, &format!("preset{index}_")));
        Self {
            custom,
            favorites,
            background,
            presets,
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
        if let Some(background) = &self.background {
            background.write(&mut config, "");
        }
        for (index, preset) in self.presets.iter().enumerate() {
            if let Some(preset) = preset {
                preset.write(&mut config, &format!("preset{index}_"));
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

pub fn apply_sample(color: COLORREF) {
    if color.0 == u32::MAX {
        return;
    }
    a().editor.custom = color;
    a().editor.save();
    color_selected(COLORS.len());
}

pub fn color_selected(index: usize) {
    a().color = index;
    let fill = selected_color();
    if let Some(selected) = a()
        .editor
        .selected
        .filter(|&selected| selected < a().anns.len())
    {
        revision::checkpoint(a());
        a().anns[selected].col = fill;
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
    app.img_px = canvas.pixels.into();
    app.img_w = canvas.width;
    app.img_h = canvas.height;
    for annotation in &mut app.anns {
        for p in &mut annotation.pts {
            p.x += x as f32;
            p.y += y as f32;
        }
    }
    for layer in &mut app.editor.layers {
        layer.move_by(x as f32, y as f32);
    }
    updated_dimensions();
}

fn updated_dimensions() {
    reset_image_page();
    let app = a();
    app.fit = true;
    app.sx = 0.0;
    app.sy = 0.0;
    invalidate();
}

fn import_image(path: Option<&str>) -> Option<DecodedImage> {
    let file;
    let path = match path {
        Some(path) => path,
        None => {
            file = pick_file(false, FILTERS, None, None);
            file.as_deref()?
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
    let image = st.ok().and_then(|st| decode_stream(&a().wic, &st));
    if image.is_none() {
        error(capture_text(
            "Não foi possível adicionar a imagem.",
            "Could not add the image.",
            "Impossible d’ajouter l’image.",
        ));
    }
    image
}

pub fn insert_layer(path: Option<&str>) {
    if a().pdf || a().img_px.is_empty() {
        return;
    }
    let Some(image) = import_image(path) else {
        return;
    };
    bake_rotation();
    let state = a();
    if state.editor.layers.len() >= project::MAX_LAYERS
        || state
            .editor
            .layers
            .iter()
            .map(|layer| layer.pixels.len() as u64)
            .sum::<u64>()
            + (state.img_px.len() + image.pixels.len()) as u64
            > project::MAX_PIXELS * 4
    {
        canvas_error();
        return;
    }
    let (w, h) = (state.img_w as f32, state.img_h as f32);
    let scale = (0.8 * w / image.width as f32)
        .min(0.8 * h / image.height as f32)
        .min(1.0);
    let (half_w, half_h) = (
        image.width as f32 * scale / 2.0,
        image.height as f32 * scale / 2.0,
    );
    let bounds = rf(
        w / 2.0 - half_w,
        h / 2.0 - half_h,
        w / 2.0 + half_w,
        h / 2.0 + half_h,
    );
    revision::checkpoint(state);
    state.editor.selected = None;
    state.editor.selected_layer = Some(state.editor.layers.len());
    state.editor.layers.push(project::Layer {
        width: image.width,
        height: image.height,
        bounds,
        pixels: image.pixels.into(),
        screen_bitmap: None,
    });
    state.tool = TRANSLATE;
    invalidate();
}

pub fn draw_layers(rt: &ID2D1RenderTarget, base: RectF, zoom: f32, preview: bool) {
    for layer in &mut a().editor.layers {
        let bmp = if preview {
            if layer.screen_bitmap.is_none() {
                layer.screen_bitmap = make_bitmap(rt, layer.width, layer.height, &layer.pixels);
            }
            layer.screen_bitmap.clone()
        } else {
            make_bitmap(rt, layer.width, layer.height, &layer.pixels)
        };
        if let Some(bitmap) = bmp {
            let b = layer.bounds;
            let dest = rf(
                base.left + b.left * zoom,
                base.top + b.top * zoom,
                base.left + b.right * zoom,
                base.top + b.bottom * zoom,
            );
            unsafe {
                rt.DrawBitmap(
                    &bitmap,
                    Some(&dest),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        }
    }
}

pub fn combine_file(path: Option<&str>, vertical: bool) {
    if a().pdf || a().img_px.is_empty() {
        return;
    }
    let Some(other) = import_image(path) else {
        return;
    };
    bake_rotation();
    let state = a();
    if let Some(canvas) = canvas::combine(
        (&state.img_px, state.img_w, state.img_h),
        (&other.pixels, other.width, other.height),
        vertical,
    ) {
        revision::checkpoint(state);
        update_canvas(canvas);
    } else {
        canvas_error();
    }
}

fn flip(vertical: bool) {
    bake_rotation();
    let state = a();
    revision::checkpoint(state);
    canvas::flip(
        Arc::make_mut(&mut state.img_px).as_mut_slice(),
        state.img_w,
        state.img_h,
        vertical,
    );
    for annotation in &mut state.anns {
        for p in &mut annotation.pts {
            if vertical {
                p.y = state.img_h as f32 - p.y;
            } else {
                p.x = state.img_w as f32 - p.x;
            }
        }
    }
    for layer in &mut state.editor.layers {
        canvas::flip(
            Arc::make_mut(&mut layer.pixels).as_mut_slice(),
            layer.width,
            layer.height,
            vertical,
        );
        layer.screen_bitmap = None;
        let b = layer.bounds;
        layer.bounds = if vertical {
            rf(
                b.left,
                state.img_h as f32 - b.bottom,
                b.right,
                state.img_h as f32 - b.top,
            )
        } else {
            rf(
                state.img_w as f32 - b.right,
                b.top,
                state.img_w as f32 - b.left,
                b.bottom,
            )
        };
    }
    updated_dimensions();
}

fn resize(width: u32, height: u32) {
    bake_rotation();
    let state = a();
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
    revision::checkpoint(state);
    for annotation in &mut state.anns {
        for point in &mut annotation.pts {
            point.x *= width as f32 / state.img_w as f32;
            point.y *= height as f32 / state.img_h as f32;
        }
    }
    for layer in &mut state.editor.layers {
        let (sx, sy) = (
            width as f32 / state.img_w as f32,
            height as f32 / state.img_h as f32,
        );
        let b = layer.bounds;
        layer.bounds = rf(b.left * sx, b.top * sy, b.right * sx, b.bottom * sy);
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
        &state.editor.layers,
    )
    .is_ok()
    {
        state.editor.project = Some(path);
        if !capture_edit() {
            revision::mark_saved(a());
        }
    } else {
        error(capture_text(
            "Não foi possível salvar o projeto.",
            "Could not save the project.",
            "Impossible d’enregistrer le projet.",
        ));
    }
}

fn background(config: Background) {
    bake_rotation();
    let backdrop = match config.image.as_deref() {
        Some(path) => {
            let Some(image) = import_image(Some(path)) else {
                return;
            };
            Some(image)
        }
        None => None,
    };
    let source_width = a().img_w;
    let source_height = a().img_h;
    let crop = if config.balance {
        (|| unsafe {
            let render = render_export(0, false).ok()?;
            let mut premultiplied = vec![0; project::byte_count(source_width, source_height)?];
            render
                .CopyPixels(std::ptr::null(), source_width * 4, &mut premultiplied)
                .ok()?;
            canvas::alpha_bounds(&premultiplied, source_width, source_height)
        })()
        .filter(|&bounds| bounds != (0, 0, source_width, source_height))
    } else {
        None
    };
    let cropped;
    let (input, width, height) = if let Some((x0, y0, x1, y1)) = crop {
        cropped = canvas::crop_pixels(&a().img_px, source_width, (x0, y0, x1, y1));
        (cropped.as_slice(), x1 - x0, y1 - y0)
    } else {
        (a().img_px.as_slice(), source_width, source_height)
    };
    let color = config.color;
    let color = [
        ((color >> 16) & 255) as u8,
        ((color >> 8) & 255) as u8,
        (color & 255) as u8,
        255,
    ];
    if let Some(canvas) = canvas::background(
        input,
        width,
        height,
        config.padding,
        config.aspect,
        color,
        backdrop
            .as_ref()
            .map(|image| (image.pixels.as_slice(), image.width, image.height)),
    ) {
        let state = a();
        revision::checkpoint(state);
        if let Some((x0, y0, _, _)) = crop {
            for annotation in &mut state.anns {
                for point in &mut annotation.pts {
                    point.x -= x0 as f32;
                    point.y -= y0 as f32;
                }
            }
            for layer in &mut state.editor.layers {
                layer.move_by(-(x0 as f32), -(y0 as f32));
            }
        }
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
const ADD_LAYER: i32 = 24;
const BG_LAST: i32 = 30;
const BG_LIGHT: i32 = 31;
const BG_DARK: i32 = 32;
const BG_SQUARE: i32 = 33;
const BG_WIDE: i32 = 34;
const BG_TALL: i32 = 35;
const RESIZE: i32 = 40;
const RESIZE_EXACT: i32 = 45;
const BG_CUSTOM: i32 = 36;
const BG_IMAGE: i32 = 37;
const BG_AUTO: i32 = 38;
const LOAD_PRESET: i32 = 50;
const SAVE_PRESET: i32 = 53;
const CROP_RATIO: i32 = 60;
const FACTORY_BACKGROUND: i32 = 200;
const RATIOS: [(u32, u32); 5] = [(0, 0), (1, 1), (4, 3), (16, 9), (9, 16)];
const FACTORY: [(&str, &str, &str, u32); 20] = [
    ("Papel", "Paper", "Papier", 0xF5F5F4),
    ("Noite", "Night", "Nuit", 0x26221F),
    ("Areia", "Sand", "Sable", 0xBCD7E8),
    ("Argila", "Clay", "Argile", 0x93B5D9),
    ("Blush", "Blush", "Blush", 0xD6D5F6),
    ("Orquídea", "Orchid", "Orchidée", 0xDEB2DF),
    ("Lavanda", "Lavender", "Lavande", 0xF1DEF3),
    ("Íris", "Iris", "Iris", 0xA57680),
    ("Gelo", "Ice", "Glace", 0xF3E6D0),
    ("Céu", "Sky", "Ciel", 0xF6DBAB),
    ("Oceano", "Ocean", "Océan", 0x8B6319),
    ("Mar profundo", "Deep sea", "Abysses", 0x4F3122),
    ("Menta", "Mint", "Menthe", 0xD4EFE2),
    ("Sálvia", "Sage", "Sauge", 0xAECAAF),
    ("Floresta", "Forest", "Forêt", 0x3D5A36),
    ("Lima", "Lime", "Citron vert", 0xBFE99A),
    ("Sol", "Sun", "Soleil", 0xA6E5F8),
    ("Pêssego", "Peach", "Pêche", 0xB2D3F9),
    ("Pôr do sol", "Sunset", "Coucher de soleil", 0x689CE8),
    ("Borgonha", "Burgundy", "Bordeaux", 0x42347D),
];

pub unsafe fn append_image_commands(menu: HMENU) {
    let group = |name: String, commands: &[(i32, String)]| {
        let Ok(submenu) = CreatePopupMenu() else {
            return;
        };
        for (command, label) in commands {
            let missing = match *command {
                LOAD_PRESET..=52 => a().editor.presets[(*command - LOAD_PRESET) as usize].is_none(),
                BG_LAST | SAVE_PRESET..=55 => a().editor.background.is_none(),
                _ => false,
            };
            let flags = if missing {
                MF_GRAYED
            } else if (CROP_RATIO..=64).contains(command)
                && a().editor.crop_aspect == RATIOS[(*command - CROP_RATIO) as usize]
            {
                MF_CHECKED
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
            (
                ADD_LAYER,
                capture_text(
                    "Inserir camada de imagem…",
                    "Insert image layer…",
                    "Insérer un calque image…",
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
            (
                RESIZE_EXACT,
                capture_text(
                    "Dimensões exatas…",
                    "Exact dimensions…",
                    "Dimensions exactes…",
                ),
            ),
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
            (
                BG_CUSTOM,
                capture_text(
                    "Margens e proporção…",
                    "Padding and aspect ratio…",
                    "Marges et proportions…",
                ),
            ),
            (
                BG_IMAGE,
                capture_text(
                    "Imagem de fundo…",
                    "Background image…",
                    "Image d’arrière-plan…",
                ),
            ),
            (
                BG_AUTO,
                capture_text(
                    "Cor automática da imagem",
                    "Automatic color from image",
                    "Couleur automatique d’après l’image",
                ),
            ),
        ],
    );
    let mut presets = Vec::new();
    for index in 0..3 {
        let apply = capture_text(
            "Aplicar predefinição",
            "Apply preset",
            "Appliquer le préréglage",
        );
        presets.push((LOAD_PRESET + index, format!("{apply} {}", index + 1)));
    }
    for index in 0..3 {
        let save = capture_text(
            "Salvar último fundo no espaço",
            "Save last background to slot",
            "Mémoriser le dernier fond dans l’emplacement",
        );
        presets.push((SAVE_PRESET + index, format!("{save} {}", index + 1)));
    }
    group(
        capture_text(
            "Predefinições de fundo",
            "Background presets",
            "Préréglages d’arrière-plan",
        ),
        &presets,
    );
    group(
        capture_text(
            "Proporção do corte",
            "Crop aspect ratio",
            "Proportions du recadrage",
        ),
        &[
            (CROP_RATIO, capture_text("Livre", "Freeform", "Libre")),
            (CROP_RATIO + 1, "1:1".into()),
            (CROP_RATIO + 2, "4:3".into()),
            (CROP_RATIO + 3, "16:9".into()),
            (CROP_RATIO + 4, "9:16".into()),
        ],
    );
    let factory = FACTORY
        .iter()
        .enumerate()
        .map(|(index, (pt, en, fr, _))| {
            (FACTORY_BACKGROUND + index as i32, capture_text(pt, en, fr))
        })
        .collect::<Vec<_>>();
    group(
        capture_text(
            "Cores de fundo integradas",
            "Built-in backgrounds",
            "Fonds intégrés",
        ),
        &factory,
    );
}

pub fn image_command(command: i32) {
    match command {
        SAVE_PROJECT => save_project(true),
        FLIP_H | FLIP_V => flip(command == FLIP_V),
        ADD_H | ADD_V => combine_file(None, command == ADD_V),
        ADD_LAYER => insert_layer(None),
        BG_LAST => {
            if let Some(config) = a().editor.background.clone() {
                background(config);
            }
        }
        BG_LIGHT => background(Background::new(32, (0, 0), 0xF5F5F2)),
        BG_DARK => background(Background::new(64, (0, 0), 0x282424)),
        BG_AUTO => {
            let mut config = Background::new(48, (0, 0), canvas::auto_color(&a().img_px));
            config.balance = true;
            background(config);
        }
        BG_SQUARE | BG_WIDE | BG_TALL => {
            let (w, h) = [(1, 1), (16, 9), (9, 16)][(command - BG_SQUARE) as usize];
            if let Some(color) = pick_color(a().editor.custom) {
                background(Background::new(48, (w, h), color.0));
            }
        }
        BG_CUSTOM | BG_IMAGE => {
            let title = capture_text(
                "Fundo e margens",
                "Background and padding",
                "Arrière-plan et marges",
            );
            let padding = capture_text("Margem (px)", "Padding (px)", "Marge (px)");
            let ratio_width = capture_text(
                "Proporção · largura",
                "Aspect ratio · width",
                "Proportions · largeur",
            );
            let ratio_height = capture_text(
                "Proporção · altura",
                "Aspect ratio · height",
                "Proportions · hauteur",
            );
            let balance = capture_text(
                "Centralizar o conteúdo visível",
                "Center visible content",
                "Centrer le contenu visible",
            );
            let owner = a().hwnd;
            if let Some((values, center)) = form::numeric_form(
                &title,
                &[(&padding, 48), (&ratio_width, 16), (&ratio_height, 9)],
                Some((&balance, true)),
                owner,
            ) {
                if values[0] > 512 || values[1] > 32 || values[2] > 32 {
                    canvas_error();
                    return;
                }
                let mut config = Background::new(values[0], (values[1], values[2]), 0xFFFFFF);
                config.balance = center;
                if command == BG_IMAGE {
                    let Some(path) = pick_file(false, FILTERS, None, None) else {
                        return;
                    };
                    config.image = Some(path);
                } else {
                    let Some(color) = pick_color(a().editor.custom) else {
                        return;
                    };
                    config.color = color.0;
                }
                background(config);
            }
        }
        RESIZE..=44 => {
            bake_rotation();
            let percent = [25, 50, 75, 150, 200][(command - RESIZE) as usize];
            let scale = |v: u32| ((v * percent + 50) / 100).max(1);
            resize(scale(a().img_w), scale(a().img_h));
        }
        RESIZE_EXACT => {
            bake_rotation();
            let title = capture_text("Redimensionar", "Resize", "Redimensionner");
            let width = capture_text("Largura (px)", "Width (px)", "Largeur (px)");
            let height = capture_text("Altura (px)", "Height (px)", "Hauteur (px)");
            let (w, h, owner) = (a().img_w, a().img_h, a().hwnd);
            if let Some(values) = form::numbers(&title, &[(&width, w), (&height, h)], owner) {
                resize(values[0], values[1]);
            }
        }
        LOAD_PRESET..=52 => {
            if let Some(preset) = a().editor.presets[(command - LOAD_PRESET) as usize].clone() {
                background(preset);
            }
        }
        SAVE_PRESET..=55 => {
            if let Some(last) = a().editor.background.clone() {
                a().editor.presets[(command - SAVE_PRESET) as usize] = Some(last);
                a().editor.save();
            }
        }
        CROP_RATIO..=64 => {
            a().editor.crop_aspect = RATIOS[(command - CROP_RATIO) as usize];
            a().tool = T_CROP;
            a().editor.selected = None;
            a().editor.selected_layer = None;
        }
        FACTORY_BACKGROUND..=219 => {
            background(Background::new(
                48,
                (0, 0),
                FACTORY[(command - FACTORY_BACKGROUND) as usize].3,
            ));
        }
        _ => {}
    }
}

pub fn crop_point(anchor: Ponto, current: Ponto, width: f32, height: f32, zoom: f32) -> Ponto {
    let threshold = (6.0 / zoom.max(0.01)).min(24.0);
    let snap = |value: f32, limit: f32| {
        if value < threshold {
            0.0
        } else if limit - value < threshold {
            limit
        } else {
            value
        }
    };
    let (width_ratio, height_ratio) = if app2d::key_down(VK_SHIFT.0) {
        (1, 1)
    } else {
        a().editor.crop_aspect
    };
    let current = pt(snap(current.x, width), snap(current.y, height));
    if width_ratio == 0 || height_ratio == 0 {
        return current;
    }
    let (dx, dy) = (current.x - anchor.x, current.y - anchor.y);
    let (sx, sy) = (dx.signum(), dy.signum());
    let scale = (dx.abs() / width_ratio as f32)
        .max(dy.abs() / height_ratio as f32)
        .min(if sx < 0.0 { anchor.x } else { width - anchor.x } / width_ratio as f32)
        .min(
            if sy < 0.0 {
                anchor.y
            } else {
                height - anchor.y
            } / height_ratio as f32,
        );
    pt(
        anchor.x + sx * width_ratio as f32 * scale,
        anchor.y + sy * height_ratio as f32 * scale,
    )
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
    apply_sample(color);
}
