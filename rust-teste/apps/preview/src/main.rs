//! Pré-Visualização (src\preview\main.cpp): imagens (WIC) e PDF (Windows.Data.Pdf, páginas desenhadas numa thread),
//! zoom, girar, miniaturas do PDF, Marcar (caneta, marca-texto, retângulo, oval, seta, texto, assinatura, recortar)
//! e exportar em PNG/JPEG. Teste: --foto saida.png [arquivo] desenha fora da tela (a janela não aparece);
//! --marcar abre com a barra de marcação. --captura edita e salva o PNG da captura.
#![windows_subsystem = "windows"]

mod canvas;
mod capture_editor;
mod effects;
mod extras;
mod form;
mod project;
mod recognition;
mod revision;
mod sharing;
mod styles;

use std::collections::VecDeque;
use std::ffi::c_void;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use comum::app2d::{self, d2d, dw, message_box, pick_file, salvar_png, screen_to_client, wheel_delta};
use comum::windows::core::*;
use comum::windows::Data::Pdf::*;
use comum::windows::Storage::Streams::InMemoryRandomAccessStream;
use comum::windows::Storage::StorageFile;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Direct2D::Common::*;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::DirectWrite::*;
use comum::windows::Win32::Graphics::Dwm::*;
use comum::windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::Graphics::Imaging::*;
use comum::windows::Win32::Storage::FileSystem::{ReplaceFileW, REPLACE_FILE_FLAGS};
use comum::windows::Win32::System::Com::*;
use comum::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use comum::windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use comum::windows::Win32::System::WinRT::CreateStreamOverRandomAccessStream;
use comum::windows::Win32::UI::Controls::{EM_SETSEL, WM_MOUSELEAVE};
use comum::windows::Win32::UI::HiDpi::*;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::Shell::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::windows::UI::Color;
use comum::*;

const WM_PV_INFO: u32 = WM_APP + 1;
const WM_PV_PAGE: u32 = WM_APP + 2;
const WM_PV_ASK: u32 = WM_APP + 3;
const WM_PV_TEXTO: u32 = WM_APP + 9;
const WM_PV_RECOGNITION: u32 = WM_APP + 10;
const TOOLH: f32 = 52.0;
const MB: f32 = 42.0;
const GAP: f32 = 18.0;
const MARGIN: f32 = 24.0;

const B_ROT: i32 = 0;
const B_OUT: i32 = 1;
const B_IN: i32 = 2;
const B_FIT: i32 = 3;
const B_PRINT: i32 = 4;
const B_MARK: i32 = 5;
const B_EXPORT: i32 = 6;
const B_SIDE: i32 = 7;

const T_PEN: i32 = 0;
const T_HILITE: i32 = 1;
const T_RECT: i32 = 2;
const T_OVAL: i32 = 3;
const T_ARROW: i32 = 4;
const T_TEXT: i32 = 5;
const T_SIGN: i32 = 6;
const T_CROP: i32 = 7;
const T_LINE: i32 = 8;
const T_FILL: i32 = 9;
const T_MASK: i32 = 10;
const T_PIXELATE: i32 = 11;
const T_BLUR: i32 = 12;
const T_SPOTLIGHT: i32 = 13;
const T_COUNTER: i32 = 14;
const T_OCR_AREA: i32 = 15;
const T_QR_AREA: i32 = 16;
const T_DRAG_EXPORT: i32 = -2;

const COLORS: [Cor; 7] = [
    Cor { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
    Cor { r: 1.0, g: 0.23, b: 0.19, a: 1.0 },
    Cor { r: 1.0, g: 0.58, b: 0.0, a: 1.0 },
    Cor { r: 1.0, g: 0.8, b: 0.0, a: 1.0 },
    Cor { r: 0.2, g: 0.78, b: 0.35, a: 1.0 },
    Cor { r: 0.0, g: 0.48, b: 1.0, a: 1.0 },
    Cor { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
];

#[derive(Default)]
struct Page {
    w: f32,
    h: f32,
    bmp: Option<ID2D1Bitmap>,
    px: Vec<u8>,
    pw: u32,
    ph: u32,
    rendered_w: i32,
    pending: bool,
}
#[derive(Clone, Default)]
struct Ann {
    page: i32,
    tool: i32,
    col: Cor,
    pts: Vec<Ponto>,
    text: String,
}
struct Btn {
    glyph: u16,
    id: i32,
    r: RectF,
}
struct MBtn {
    kind: i32,
    arg: i32,
    r: RectF,
}

// ---- thread do PDF
#[derive(Clone, Copy)]
struct Job {
    gen: i32,
    page: i32,
    width: i32,
}
#[derive(Default)]
struct Fila {
    jobs: VecDeque<Job>,
    path: String,
    gen: i32,
    quit: bool,
}
struct PageResult {
    gen: i32,
    page: i32,
    width: i32,
    w: u32,
    h: u32,
    px: Vec<u8>,
}
struct InfoResult {
    gen: i32,
    sizes: Vec<(f32, f32)>,
    error: String,
}
static FILA: OnceLock<(Mutex<Fila>, Condvar)> = OnceLock::new();
static JANELA: AtomicIsize = AtomicIsize::new(0);
fn fila() -> &'static (Mutex<Fila>, Condvar) {
    FILA.get_or_init(|| (Mutex::new(Fila { gen: -1, ..Default::default() }), Condvar::new()))
}

struct App {
    hwnd: HWND,
    rt: Option<ID2D1RenderTarget>,
    hrt: Option<ID2D1HwndRenderTarget>,
    br: Option<ID2D1SolidColorBrush>,
    wic: IWICImagingFactory,
    foto: Option<String>,
    foto_bmp: Option<IWICBitmap>,
    foto_ticks: i32,
    tf_title: IDWriteTextFormat,
    tf_sub: IDWriteTextFormat,
    tf_icon: IDWriteTextFormat,
    tf_empty: IDWriteTextFormat,
    tf_thumb: IDWriteTextFormat,
    round: Option<ID2D1StrokeStyle>,
    unified: bool,
    tb: f32,
    pages: Vec<Page>,
    path: String,
    capture: Option<CaptureFile>,
    error: String,
    pdf: bool,
    gen: i32,
    fit: bool,
    zoom: f32,
    rot: i32,
    sx: f32,
    sy: f32,
    drag: bool,
    drag_at: POINT,
    drag_sx: f32,
    drag_sy: f32,
    hover_btn: i32,
    hover_tool: Option<i32>,
    capture_stroke: u32,
    btns: Vec<Btn>,
    side: bool,
    thumb_total: f32,
    thumb_scroll: f32,
    thumb_hits: Vec<(i32, RectF)>,
    anns: Vec<Ann>,
    markup: bool,
    drawing: bool,
    dirty: bool,
    recognition_pending: bool,
    editor: extras::Editor,
    tool: i32,
    color: usize,
    cur: Ann,
    img_px: Arc<Vec<u8>>,
    img_w: u32,
    img_h: u32,
    img_dpi: (f64, f64),
    sign: Vec<Vec<Ponto>>,
    sign_capture: bool,
    sign_from: usize,
    text: HWND,
    text_old: isize,
    text_at: Ponto,
    text_page: i32,
    text_style: i32,
    text_replace: Option<usize>,
    text_font: HFONT,
    mbtns: Vec<MBtn>,
    list: Vec<String>,
}
static A: Global<Option<App>> = Global::new(None);
fn a() -> &'static mut App {
    A.get().as_mut().unwrap()
}

fn dark() -> bool {
    app2d::dark()
}
fn sc() -> f32 {
    if a().foto.is_some() {
        2.0
    } else {
        unsafe { GetDpiForWindow(a().hwnd) as f32 / 96.0 }
    }
}
fn client_px() -> (i32, i32) {
    if a().foto.is_some() {
        return (2000, 1400);
    }
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(a().hwnd, &mut r);
    }
    (r.right, r.bottom)
}
fn invalidate() {
    unsafe {
        let _ = InvalidateRect(a().hwnd, None, FALSE);
    }
}
fn bitmap_props() -> D2D1_BITMAP_PROPERTIES {
    D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 }
}
fn make_bitmap(rt: &ID2D1RenderTarget, w_: u32, h: u32, px: &[u8]) -> Option<ID2D1Bitmap> {
    unsafe { rt.CreateBitmap(D2D_SIZE_U { width: w_, height: h }, Some(px.as_ptr() as *const c_void), w_ * 4, &bitmap_props()).ok() }
}

struct DecodedImage {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    dpi: (f64, f64),
}

fn decode_stream(wic: &IWICImagingFactory, st: &IStream) -> Option<DecodedImage> {
    unsafe {
        let dec = wic.CreateDecoderFromStream(st, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let fr = dec.GetFrame(0).ok()?;
        let cv = wic.CreateFormatConverter().ok()?;
        cv.Initialize(&fr, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        let (mut w_, mut h) = (0, 0);
        cv.GetSize(&mut w_, &mut h).ok()?;
        let mut px = vec![0u8; project::byte_count(w_, h)?];
        cv.CopyPixels(std::ptr::null(), w_ * 4, &mut px).ok()?;
        let (mut dx, mut dy) = (96.0, 96.0);
        if fr.GetResolution(&mut dx, &mut dy).is_err() || !dx.is_finite() || !dy.is_finite() || dx <= 0.0 || dy <= 0.0 {
            (dx, dy) = (96.0, 96.0);
        }
        Some(DecodedImage { width: w_, height: h, pixels: px, dpi: (dx, dy) })
    }
}

fn post_box<T>(m: u32, v: T) {
    let h = HWND(JANELA.load(Ordering::SeqCst) as *mut c_void);
    let p = Box::into_raw(Box::new(v));
    unsafe {
        if PostMessageW(h, m, WPARAM(0), LPARAM(p as isize)).is_err() {
            drop(Box::from_raw(p));
        }
    }
}
fn open_pdf(path: &str) -> Result<PdfDocument> {
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.get()?;
    PdfDocument::LoadFromFileAsync(&file)?.get()
}
fn render_page(wic: &IWICImagingFactory, doc: &PdfDocument, page: i32, width: i32) -> Result<Option<(u32, u32, Vec<u8>)>> {
    let pg = doc.GetPage(page as u32)?;
    let ms = InMemoryRandomAccessStream::new()?;
    let opt = PdfPageRenderOptions::new()?;
    opt.SetDestinationWidth(width as u32)?;
    opt.SetBackgroundColor(Color { A: 255, R: 255, G: 255, B: 255 })?;
    pg.RenderWithOptionsToStreamAsync(&ms, &opt)?.get()?;
    ms.Seek(0)?;
    let st: IStream = unsafe { CreateStreamOverRandomAccessStream(&ms.cast::<IUnknown>()?)? };
    Ok(decode_stream(wic, &st).map(|im| (im.width, im.height, im.pixels)))
}
fn pdf_thread() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let Ok(wic) = (unsafe { CoCreateInstance::<_, IWICImagingFactory>(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }) else { return };
    let mut doc: Option<PdfDocument> = None;
    let mut doc_gen = -1;
    loop {
        let (job, path, gen) = {
            let (m, cv) = fila();
            let mut f = m.lock().unwrap();
            while !(f.quit || !f.jobs.is_empty() || f.gen != doc_gen) {
                f = cv.wait(f).unwrap();
            }
            if f.quit {
                return;
            }
            let job = if f.gen == doc_gen { f.jobs.pop_front() } else { None };
            (job, f.path.clone(), f.gen)
        };
        if gen != doc_gen {
            doc_gen = gen;
            doc = None;
            let mut info = InfoResult { gen, sizes: Vec::new(), error: String::new() };
            match open_pdf(&path) {
                Ok(d) => {
                    let n = d.PageCount().unwrap_or(0);
                    for i in 0..n {
                        if let Ok(s) = d.GetPage(i).and_then(|p| p.Size()) {
                            info.sizes.push((s.Width, s.Height));
                        }
                    }
                    doc = Some(d);
                }
                Err(e) => {
                    let senha = e.code() == ERROR_INVALID_PASSWORD.to_hresult() || e.code().0 as u32 == 0x8007052B;
                    info.error = tr(if senha { "O PDF tem senha." } else { "Não foi possível abrir o PDF." });
                }
            }
            post_box(WM_PV_INFO, info);
            continue;
        }
        let (Some(d), Some(job)) = (&doc, job) else { continue };
        if job.gen != doc_gen || job.page < 0 || job.page >= d.PageCount().unwrap_or(0) as i32 {
            continue;
        }
        let (w_, h, px) = render_page(&wic, d, job.page, job.width).ok().flatten().unwrap_or_default();
        post_box(WM_PV_PAGE, PageResult { gen: job.gen, page: job.page, width: job.width, w: w_, h, px });
    }
}
fn request(page: i32, width: i32) {
    let (m, cv) = fila();
    let mut f = m.lock().unwrap();
    let g = a().gen;
    if let Some(j) = f.jobs.iter_mut().find(|j| j.page == page && j.gen == g) {
        j.width = width;
        return;
    }
    f.jobs.push_back(Job { gen: g, page, width });
    cv.notify_one();
}

// ---- documento
fn ext_of(p: &str) -> String {
    std::path::Path::new(p).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}
fn is_pdf(p: &str) -> bool {
    ext_of(p) == "pdf"
}
fn is_image(p: &str) -> bool {
    ["png", "jpg", "jpeg", "gif", "bmp", "tif", "tiff", "webp", "heic", "heif", "ico", "jfif", "avif", "dds", "jxr"].contains(&ext_of(p).as_str())
}
fn file_name(p: &str) -> String {
    p.rsplit(['\\', '/']).next().unwrap_or(p).to_string()
}
fn set_title() {
    let n = if capture_edit() { capture_editor::title() } else if a().path.is_empty() { tr("Pré-Visualização") } else { file_name(&a().path) };
    let t = wz(&n);
    unsafe {
        let _ = SetWindowTextW(a().hwnd, pc(&t));
    }
}
#[derive(Clone, PartialEq)]
struct FileVersion {
    modified: std::time::SystemTime,
    len: u64,
}

impl FileVersion {
    fn read(path: &Path) -> std::io::Result<Self> {
        let meta = std::fs::metadata(path)?;
        Ok(Self { modified: meta.modified()?, len: meta.len() })
    }
}

struct CaptureFile {
    path: String,
    version: Option<FileVersion>,
}

impl CaptureFile {
    fn is_current(&self) -> bool {
        self.version.as_ref().is_some_and(|version| FileVersion::read(Path::new(&self.path)).is_ok_and(|current| &current == version))
    }
}

fn capture_edit() -> bool {
    a().capture.as_ref().is_some_and(|capture| capture.path == a().path)
}
fn capture_text(pt: &str, en: &str, fr: &str) -> String {
    if idioma::current() == idioma::FR { fr.to_string() } else { tr_pick(pt, en) }
}
fn tool_name(tool: i32) -> String {
    if let Some((pt, en, fr)) = styles::labels(tool) {
        return capture_text(pt, en, fr);
    }
    let labels = match tool {
        T_PEN => ("Caneta", "Pen", "Stylo"),
        T_HILITE => ("Marca-texto", "Highlighter", "Surligneur"),
        T_RECT => ("Retângulo", "Rectangle", "Rectangle"),
        T_OVAL => ("Oval", "Oval", "Ellipse"),
        T_ARROW => ("Seta", "Arrow", "Flèche"),
        T_TEXT => ("Texto", "Text", "Texte"),
        T_SIGN => ("Assinatura", "Signature", "Signature"),
        T_LINE => ("Linha", "Line", "Ligne"),
        T_FILL => ("Retângulo preenchido", "Filled rectangle", "Rectangle plein"),
        T_MASK => ("Mascarar", "Opaque mask", "Masque opaque"),
        T_PIXELATE => ("Pixelar", "Pixelate", "Pixelliser"),
        T_BLUR => ("Desfocar", "Blur", "Flouter"),
        T_SPOTLIGHT => ("Destaque de área", "Spotlight", "Projecteur"),
        T_COUNTER => ("Contador", "Step marker", "Repère numéroté"),
        T_OCR_AREA => ("Copiar texto da área", "Copy text from an area", "Copier le texte d’une zone"),
        T_QR_AREA => ("Ler QR da área", "Scan QR in an area", "Lire un QR dans une zone"),
        T_DRAG_EXPORT => ("Arrastar imagem PNG", "Drag PNG image", "Glisser l’image PNG"),
        extras::TRANSLATE => ("Selecionar e mover", "Select and move", "Sélectionner et déplacer"),
        extras::SAMPLE => ("Conta-gotas", "Eyedropper", "Pipette"),
        _ => ("Recortar", "Crop", "Recadrer"),
    };
    capture_text(labels.0, labels.1, labels.2)
}
fn annotation_bounds(an: &Ann) -> Option<RectF> {
    let first = *an.pts.first()?;
    let bounds = an.pts.iter().fold(rf(first.x, first.y, first.x, first.y), |r, point|
        rf(r.left.min(point.x), r.top.min(point.y), r.right.max(point.x), r.bottom.max(point.y)));
    Some(match an.tool {
        style if styles::is_text(style) => {
            let size = styles::text_size(style);
            rf(bounds.left - 4.0, bounds.top - 4.0, bounds.left + (an.text.chars().count() as f32 * size * 0.62).max(16.0), bounds.top + size * 1.5)
        }
        T_COUNTER | T_HILITE => inflate(bounds, 14.0),
        _ => inflate(bounds, 6.0),
    })
}

fn open(path: &str) {
    if !confirm_edits() {
        return;
    }
    let a = a();
    a.pages.clear();
    a.path = path.to_string();
    if let Some(capture) = a.capture.as_mut().filter(|capture| capture.path == path) {
        capture.version = FileVersion::read(Path::new(path)).ok();
    }
    a.error.clear();
    a.gen += 1;
    a.fit = true;
    a.rot = 0;
    a.sx = 0.0;
    a.sy = 0.0;
    a.pdf = is_pdf(path);
    a.anns.clear();
    a.editor.project = None;
    a.editor.selected = None;
    a.editor.selected_layer = None;
    a.editor.layers.clear();
    a.editor.history = revision::History::default();
    a.editor.moving = None;
    a.dirty = false;
    a.tb = if a.markup && !capture_edit() { TOOLH + MB } else { TOOLH };
    set_title();
    a.img_px = Arc::default();
    a.img_w = 0;
    a.img_h = 0;
    if a.pdf {
        let (m, cv) = fila();
        let mut f = m.lock().unwrap();
        f.jobs.clear();
        f.path = path.to_string();
        f.gen = a.gen;
        cv.notify_one();
    } else if ext_of(path) == "wacimg" {
        match project::read(Path::new(path)) {
            Ok(project) => {
                a.pages.push(Page { w: project.width as f32, h: project.height as f32, ..Default::default() });
                a.img_px = project.source.into();
                a.img_w = project.width;
                a.img_h = project.height;
                a.img_dpi = project.dpi;
                a.anns = project.annotations;
                a.editor.layers = project.layers;
                a.editor.project = Some(path.to_owned());
                reset_image_page();
                set_markup(true);
            }
            Err(_) => a.error = capture_text("Projeto de imagem inválido.", "Invalid image project.", "Projet d’image invalide."),
        }
    } else {
        let p = wz(path);
        let dec = unsafe { SHCreateStreamOnFileEx(pc(&p), (STGM_READ | STGM_SHARE_DENY_NONE).0, 0, FALSE, None) }.ok().and_then(|st| decode_stream(&a.wic, &st));
        match (dec, a.rt.clone()) {
            (Some(im), Some(rt)) => {
                a.pages.push(Page { w: im.width as f32, h: im.height as f32, bmp: make_bitmap(&rt, im.width, im.height, &im.pixels), ..Default::default() });
                a.img_px = im.pixels.into();
                a.img_w = im.width;
                a.img_h = im.height;
                a.img_dpi = im.dpi;
            }
            _ => a.error = tr("Não foi possível abrir este arquivo."),
        }
    }
    if a.foto.is_none() {
        let p = wz(path);
        unsafe { SHAddToRecentDocs(SHARD_PATHW.0 as u32, Some(p.as_ptr() as *const c_void)) };
    }
    invalidate();
}
/// aberta pelo Fotos (--lista <arquivo>): ← / → andam pela biblioteca na ordem da galeria
fn load_list(file: &str) {
    a().list = app2d::read_lines(std::path::Path::new(file)).into_iter().map(|l| l.trim_start_matches('\u{FEFF}').to_string()).filter(|l| !l.is_empty()).collect();
}
fn neighbor(dir: i32) {
    if a().pdf || capture_edit() || a().path.is_empty() {
        return;
    }
    let cur = a().path.to_lowercase();
    if !a().list.is_empty() {
        if let Some(i) = a().list.iter().position(|x| x.to_lowercase() == cur) {
            let n = a().list.len() as i32;
            if n > 1 {
                let p = a().list[((i as i32 + dir + n) % n) as usize].clone();
                open(&p);
                return;
            }
        }
    }
    let Some(folder) = std::path::Path::new(&a().path).parent().map(|p| p.to_path_buf()) else { return };
    let Ok(rd) = std::fs::read_dir(&folder) else { return };
    let mut files: Vec<String> = rd.flatten().filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false)).map(|e| e.path().to_string_lossy().to_string()).filter(|p| is_image(p)).collect();
    files.sort_by(|x, y| {
        let (wx, wy) = (wz(x), wz(y));
        unsafe { StrCmpLogicalW(pc(&wx), pc(&wy)).cmp(&0) }
    });
    let Some(i) = files.iter().position(|x| x.to_lowercase() == cur) else { return };
    if files.len() < 2 {
        return;
    }
    let n = files.len() as i32;
    let p = files[((i as i32 + dir + n) % n) as usize].clone();
    open(&p);
}

fn markup_tools(anchor: RectF, full: bool) {
    let owner = a().hwnd;
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let primary = [T_PEN, T_ARROW, T_RECT, T_OVAL, T_TEXT, T_HILITE, T_SIGN, T_CROP];
        let advanced = [extras::TRANSLATE, T_LINE, T_FILL, T_COUNTER, T_SPOTLIGHT, T_MASK, T_PIXELATE, T_BLUR];
        for tool in primary.into_iter().filter(|_| full).chain(advanced) {
            let mut flags = if a().tool == tool { MF_CHECKED } else { MF_UNCHECKED };
            if a().pdf && matches!(tool, T_PIXELATE | T_BLUR) {
                flags |= MF_GRAYED;
            }
            app2d::append_menu(menu, flags, (100 + tool) as usize, &tool_name(tool));
        }
        styles::append_tool_choices(menu);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        if full {
            for (id, label) in [
                (8, capture_text("Girar", "Rotate", "Pivoter")),
                (9, capture_text("Exportar uma cópia…", "Export a copy…", "Exporter une copie…")),
                (10, capture_text("Imprimir…", "Print…", "Imprimer…")),
                (11, capture_text("Arrastar imagem", "Drag image", "Glisser l’image")),
                (12, capture_text("Cor do traço…", "Stroke color…", "Couleur du trait…")),
                (13, capture_text("Espessura do traço…", "Stroke width…", "Épaisseur du trait…")),
            ] {
                app2d::append_menu(menu, MF_STRING, id, &label);
            }
        }
        app2d::append_menu(menu, MF_STRING, extras::PALETTE as usize, &capture_text("Paleta personalizada…", "Custom colors…", "Couleurs personnalisées…"));
        app2d::append_menu(menu, MF_STRING, 6, &capture_text("Copiar imagem", "Copy image", "Copier l’image"));
        app2d::append_menu(menu, MF_STRING, 7, &capture_text("Capturar cor da tela…", "Pick a screen color…", "Prélever une couleur à l’écran…"));
        if !a().pdf && !a().img_px.is_empty() {
            app2d::append_menu(menu, MF_STRING, extras::PICK_COLOR as usize, &tool_name(extras::SAMPLE));
            extras::append_image_commands(menu);
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        for (command, label) in [
            (1, capture_text("Copiar texto (OCR)", "Copy text (OCR)", "Copier le texte (OCR)")),
            (2, capture_text("Ler códigos QR", "Scan QR codes", "Lire les codes QR")),
            ((100 + T_OCR_AREA) as usize, tool_name(T_OCR_AREA)),
            ((100 + T_QR_AREA) as usize, tool_name(T_QR_AREA)),
        ] {
            app2d::append_menu(menu, if a().recognition_pending { MF_GRAYED } else { MF_STRING }, command, &label);
        }
        let mut point = POINT { x: (anchor.left * sc()).round() as i32, y: (anchor.bottom * sc()).round() as i32 };
        let _ = ClientToScreen(owner, &mut point);
        let choice = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, point.x, point.y, 0, owner, None).0;
        let _ = DestroyMenu(menu);
        if matches!(choice, 1 | 2) {
            let kind = if choice == 1 { recognition::Kind::Text } else { recognition::Kind::Qr };
            recognize(kind, current_page(), None);
        } else if choice == extras::PALETTE {
            extras::choose_palette();
        } else if choice == 6 {
            sharing::copy_image();
        } else if choice == 7 {
            a().editor.sampling_screen = true;
            SetCapture(owner);
            SetCursor(LoadCursorW(None, IDC_CROSS).unwrap_or_default());
        } else if choice == 8 {
            action(B_ROT);
        } else if choice == 9 {
            action(B_EXPORT);
        } else if choice == 10 {
            action(B_PRINT);
        } else if choice == 11 {
            sharing::drag_image();
        } else if choice == 12 {
            capture_editor::color_menu(anchor);
        } else if choice == 13 {
            capture_editor::stroke_menu(anchor);
        } else if choice == extras::PICK_COLOR {
            a().editor.selected = None;
            a().tool = extras::SAMPLE;
        } else if (100..=150).contains(&choice) {
            if full { set_markup(true); }
            capture_editor::choose_tool(choice - 100);
        } else if choice != 0 {
            extras::image_command(choice);
        }
    }
}

// ---- geometria
fn side_w() -> f32 {
    if a().unified && a().side && a().pdf && a().pages.len() > 1 {
        206.0
    } else {
        0.0
    }
}
fn view_size() -> (f32, f32) {
    let (w_, h) = client_px();
    let s = sc();
    let footer = if capture_edit() { capture_editor::FOOTER } else { 0.0 };
    (w_ as f32 / s - side_w(), (h as f32 / s - a().tb - footer).max(0.0))
}
fn swapped() -> bool {
    !a().pdf && (a().rot & 1) == 1
}
fn fit_zoom() -> f32 {
    if a().pages.is_empty() {
        return 1.0;
    }
    let (vw, vh) = view_size();
    let sw = swapped();
    let max_w = a().pages.iter().map(|p| if sw { p.h } else { p.w }).fold(0.0, f32::max);
    let p0 = &a().pages[0];
    let first_h = if sw { p0.w } else { p0.h };
    let zw = (vw - 2.0 * MARGIN) / max_w;
    if a().pdf {
        return zw.max(0.05);
    }
    let zh = (vh - 2.0 * MARGIN) / first_h;
    zw.min(zh).max(0.01)
}
fn zoom() -> f32 {
    if a().fit {
        if a().pdf {
            fit_zoom()
        } else {
            fit_zoom().min(1.0)
        }
    } else {
        a().zoom
    }
}
/// as páginas uma embaixo da outra: (retângulo no documento, índice), largura e altura totais
fn layout() -> (Vec<(RectF, usize)>, f32, f32) {
    let z = zoom();
    let mut y = MARGIN;
    let mut tw = 0.0f32;
    let sw = swapped();
    let mut out = Vec::new();
    for (i, p) in a().pages.iter().enumerate() {
        let (w_, h) = (if sw { p.h } else { p.w } * z, if sw { p.w } else { p.h } * z);
        out.push((rf(0.0, y, w_, y + h), i));
        tw = tw.max(w_);
        y += h + GAP;
    }
    (out, tw + 2.0 * MARGIN, y - GAP + MARGIN)
}
fn clamp_scroll() {
    let (_, tw, th) = layout();
    let (vw, vh) = view_size();
    let a = a();
    a.sx = a.sx.clamp(0.0, (tw - vw).max(0.0));
    a.sy = a.sy.clamp(0.0, (th - vh).max(0.0));
}
fn current_page() -> usize {
    let (pl, _, _) = layout();
    let (_, vh) = view_size();
    let mid = a().sy + vh / 3.0;
    pl.iter().find(|p| p.0.bottom + GAP >= mid).map(|p| p.1).unwrap_or(pl.last().map(|p| p.1).unwrap_or(0))
}
fn set_zoom(z: f32, anchor: Option<POINT>) {
    let old = zoom();
    let z = z.clamp(0.05, 16.0);
    let (vw, vh) = view_size();
    let s = sc();
    let (ax, ay) = match anchor {
        Some(p) => (p.x as f32 / s - side_w(), p.y as f32 / s - a().tb),
        None => (vw / 2.0, vh / 2.0),
    };
    let (cx, cy) = ((a().sx + ax) / old, (a().sy + ay) / old);
    a().fit = false;
    a().zoom = z;
    a().sx = cx * z - ax;
    a().sy = cy * z - ay;
    clamp_scroll();
    invalidate();
}
fn page_rect_of(p: &(RectF, usize), tw: f32, vw: f32) -> RectF {
    let off_x = if tw < vw { (vw - tw) / 2.0 } else { -a().sx } + side_w();
    let centered = if capture_edit() { ((view_size().1 - p.0.bottom - MARGIN) / 2.0).max(0.0) } else { 0.0 };
    let off_y = a().tb - a().sy + centered;
    let pw = p.0.right - p.0.left;
    let l = off_x + MARGIN + (tw - 2.0 * MARGIN - pw) / 2.0;
    rf(l, off_y + p.0.top, l + pw, off_y + p.0.bottom)
}
fn page_rect(idx: i32) -> Option<RectF> {
    let (vw, _) = view_size();
    let (pl, tw, _) = layout();
    pl.iter().find(|p| p.1 as i32 == idx).map(|p| page_rect_of(p, tw, vw))
}
fn page_at(x: f32, y: f32) -> Option<(i32, Ponto)> {
    let z = zoom();
    (0..a().pages.len() as i32).find_map(|i| {
        let r = page_rect(i)?;
        in_rect(&r, x, y).then(|| (i, pt((x - r.left) / z, (y - r.top) / z)))
    })
}

// ---- recursos
fn create_res() {
    if a().rt.is_some() {
        return;
    }
    unsafe {
        let (w_, h) = client_px();
        if a().foto.is_some() {
            let (fw, fh) = (2000u32, 1400u32);
            let Ok(bmp) = a().wic.CreateBitmap(fw, fh, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad) else { return };
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 192.0,
                dpiY: 192.0,
                ..Default::default()
            };
            a().rt = d2d().CreateWicBitmapRenderTarget(&bmp, &props).ok();
            a().foto_bmp = Some(bmp);
        } else {
            let dpi = GetDpiForWindow(a().hwnd) as f32;
            let props = D2D1_RENDER_TARGET_PROPERTIES { dpiX: dpi, dpiY: dpi, ..Default::default() };
            let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd: a().hwnd, pixelSize: D2D_SIZE_U { width: w_ as u32, height: h as u32 }, presentOptions: D2D1_PRESENT_OPTIONS_NONE };
            if let Ok(r) = d2d().CreateHwndRenderTarget(&props, &hp) {
                a().rt = r.cast().ok();
                a().hrt = Some(r);
            }
        }
        if let Some(rt) = &a().rt {
            a().br = rt.CreateSolidColorBrush(&col(0.0, 0.0, 0.0, 1.0), None).ok();
        }
    }
}
fn drop_res() {
    for p in a().pages.iter_mut() {
        p.bmp = None;
        p.rendered_w = 0;
    }
    for layer in &mut a().editor.layers {
        layer.screen_bitmap = None;
    }
    a().br = None;
    a().rt = None;
    a().hrt = None;
    if !a().pdf && !a().img_px.is_empty() {
        create_res();
        reset_image_page();
    }
}

// ---- marcação
fn annotations_in_render_order(page: usize) -> impl Iterator<Item = (usize, &'static Ann)> {
    let annotations = a().anns.iter().enumerate().filter(move |(_, an)| an.page == page as i32);
    // Opaque redaction must cover every effect even if another tool is used later.
    annotations.clone().filter(|(_, an)| an.tool != T_MASK)
        .chain(annotations.filter(|(_, an)| an.tool == T_MASK))
}

fn draw_ann(rt: &ID2D1RenderTarget, an: &Ann, r: RectF, z: f32, draft: bool) {
    if an.pts.is_empty() {
        return;
    }
    let mut c = an.col;
    if an.tool == T_HILITE {
        c.a = 0.35;
    }
    unsafe {
        let Some(b) = brush(rt, c) else { return };
        let p = |q: Ponto| pt(r.left + q.x * z, r.top + q.y * z);
        let round = a().round.clone();
        let wd = (if an.tool == T_HILITE {
            an.text.parse::<f32>().ok().filter(|value| (8.0..=40.0).contains(value)).unwrap_or(16.0)
        } else if an.tool == T_SIGN {
            2.2
        } else {
            an.text.strip_prefix("stroke:")
                .and_then(|width| width.parse::<u32>().ok())
                .filter(|width| capture_editor::STROKE_WIDTHS.contains(width))
                .map(|width| width as f32 * (96.0 / 72.0))
                .unwrap_or(3.0)
        }) * z;
        if matches!(an.tool, T_PEN | T_HILITE | T_SIGN) {
            if let Ok(g) = d2d().CreatePathGeometry() {
                if let Ok(s) = g.Open() {
                    s.BeginFigure(p(an.pts[0]), D2D1_FIGURE_BEGIN_HOLLOW);
                    if an.tool == T_PEN && an.pts.len() > 2 {
                        for pair in an.pts[1..].windows(2) {
                            let at = p(pair[0]);
                            let next = p(pair[1]);
                            let curve = D2D1_QUADRATIC_BEZIER_SEGMENT {
                                point1: at, point2: pt((at.x + next.x) / 2.0, (at.y + next.y) / 2.0),
                            };
                            s.AddQuadraticBezier(&curve);
                        }
                        s.AddLine(p(*an.pts.last().unwrap()));
                    } else {
                        for q in &an.pts[1..] {
                            s.AddLine(p(*q));
                        }
                    }
                    if an.pts.len() == 1 {
                        s.AddLine(p(pt(an.pts[0].x + 0.1, an.pts[0].y)));
                    }
                    s.EndFigure(D2D1_FIGURE_END_OPEN);
                    let _ = s.Close();
                    rt.DrawGeometry(&g, &b, wd, round.as_ref());
                }
            }
        } else if an.pts.len() >= 2 {
            let (p0, p1) = (p(an.pts[0]), p(*an.pts.last().unwrap()));
            let q = rf(p0.x.min(p1.x), p0.y.min(p1.y), p0.x.max(p1.x), p0.y.max(p1.y));
            match an.tool {
                T_RECT => rt.DrawRectangle(&q, &b, wd, None),
                T_LINE => rt.DrawLine(p0, p1, &b, wd, round.as_ref()),
                T_FILL => rt.FillRectangle(&q, &b),
                T_MASK => {
                    b.SetColor(&col(0.0, 0.0, 0.0, 1.0));
                    let old = rt.GetAntialiasMode();
                    rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
                    rt.FillRectangle(&rf(
                        r.left + ((q.left - r.left) / z).floor() * z,
                        r.top + ((q.top - r.top) / z).floor() * z,
                        r.left + ((q.right - r.left) / z).ceil() * z,
                        r.top + ((q.bottom - r.top) / z).ceil() * z,
                    ), &b);
                    rt.SetAntialiasMode(old);
                }
                T_BLUR | T_PIXELATE if draft => rt.DrawRectangle(&q, &b, 1.5, None),
                T_BLUR | T_PIXELATE => {
                    let dims = rf((q.left - r.left) / z, (q.top - r.top) / z, (q.right - r.left) / z, (q.bottom - r.top) / z);
                    let state = a();
                    if let Some(patch) = effects::patch(&state.img_px, state.img_w, state.img_h, dims, an.tool == T_BLUR, &state.editor.layers) {
                        if let Some(bitmap) = make_bitmap(rt, patch.width, patch.height, &patch.bgra) {
                            let q = patch.bounds;
                            let bounds = rf(r.left + q.left * z, r.top + q.top * z, r.left + q.right * z, r.top + q.bottom * z);
                            let mode = if an.tool == T_BLUR { D2D1_BITMAP_INTERPOLATION_MODE_LINEAR } else { D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR };
                            rt.DrawBitmap(&bitmap, Some(&bounds), 1.0, mode, None);
                        }
                    }
                }
                T_OVAL => rt.DrawEllipse(&ell(pt((q.left + q.right) / 2.0, (q.top + q.bottom) / 2.0), (q.right - q.left) / 2.0, (q.bottom - q.top) / 2.0), &b, wd, None),
                style if styles::is_arrow(style) => styles::draw_arrow(rt, &b, p0, p1, style, wd, z, round.as_ref()),
                T_CROP | T_SPOTLIGHT | T_OCR_AREA | T_QR_AREA => {
                    if let Some(dim) = brush(rt, col(0.0, 0.0, 0.0, 0.45)) {
                        rt.FillRectangle(&rf(r.left, r.top, r.right, q.top), &dim);
                        rt.FillRectangle(&rf(r.left, q.bottom, r.right, r.bottom), &dim);
                        rt.FillRectangle(&rf(r.left, q.top, q.left, q.bottom), &dim);
                        rt.FillRectangle(&rf(q.right, q.top, r.right, q.bottom), &dim);
                    }
                    if an.tool == T_CROP || draft {
                        b.SetColor(&col(1.0, 1.0, 1.0, 1.0));
                        rt.DrawRectangle(&q, &b, 1.5, None);
                    }
                }
                _ => {}
            }
        }
        if an.tool == T_COUNTER && !an.text.is_empty() {
            let center = p(an.pts[0]);
            let radius = 14.0 * z;
            rt.FillEllipse(&ell(center, radius, radius), &b);
            b.SetColor(&if 0.299 * c.r + 0.587 * c.g + 0.114 * c.b > 0.58 {
                col(0.0, 0.0, 0.0, 1.0)
            } else {
                col(1.0, 1.0, 1.0, 1.0)
            });
            let format = fmt("Segoe UI", (14.0 * z).max(1.0), DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            txt(rt, &b, &an.text, &format, rf(center.x - radius, center.y - radius, center.x + radius, center.y + radius), true);
        }
        if styles::is_text(an.tool) && !an.text.is_empty() {
            styles::draw_text(rt, &b, an, p(an.pts[0]), z);
        }
    }
}
fn reset_image_page() {
    let a = a();
    let Some(rt) = a.rt.clone() else { return };
    let p = &mut a.pages[0];
    p.w = a.img_w as f32;
    p.h = a.img_h as f32;
    p.bmp = make_bitmap(&rt, a.img_w, a.img_h, &a.img_px);
}
/// gira os pixels da imagem (marcar sempre trabalha na imagem já girada)
fn bake_rotation() {
    let a = a();
    if a.pdf || a.rot == 0 || a.img_px.is_empty() {
        return;
    }
    for _ in 0..a.rot {
        let height = a.img_h as f32;
        let turned = canvas::rotate_clockwise(&a.img_px, a.img_w, a.img_h);
        for an in &mut a.anns {
            for p in &mut an.pts {
                *p = pt(height - p.y, p.x);
            }
        }
        for layer in &mut a.editor.layers {
            let b = layer.bounds;
            layer.bounds = rf(height - b.bottom, b.left, height - b.top, b.right);
            layer.pixels = canvas::rotate_clockwise(&layer.pixels, layer.width, layer.height).into();
            std::mem::swap(&mut layer.width, &mut layer.height);
            layer.screen_bitmap = None;
        }
        a.img_px = turned.into();
        std::mem::swap(&mut a.img_w, &mut a.img_h);
        a.img_dpi = (a.img_dpi.1, a.img_dpi.0);
    }
    a.rot = 0;
    reset_image_page();
}
fn rotate_image(turns: i32) {
    if a().pdf || a().img_px.is_empty() {
        return;
    }
    let editing = capture_edit() || a().markup;
    if editing {
        revision::checkpoint(a());
    }
    a().rot = (a().rot + turns) % 4;
    if editing {
        bake_rotation();
    }
    clamp_scroll();
    invalidate();
}
fn apply_crop(p: Ponto, q: Ponto) {
    let a = a();
    if a.pdf || a.img_px.is_empty() {
        return;
    }
    let (iw, ih) = (a.img_w as i32, a.img_h as i32);
    let x0 = (p.x.min(q.x) as i32).clamp(0, iw);
    let y0 = (p.y.min(q.y) as i32).clamp(0, ih);
    let x1 = (p.x.max(q.x) as i32).clamp(0, iw);
    let y1 = (p.y.max(q.y) as i32).clamp(0, ih);
    if x1 - x0 < 8 || y1 - y0 < 8 {
        return;
    }
    revision::checkpoint(a);
    let (wd, ht) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let mut o = vec![0u8; wd * ht * 4];
    for y in 0..ht {
        let s = ((y0 as usize + y) * a.img_w as usize + x0 as usize) * 4;
        o[y * wd * 4..(y + 1) * wd * 4].copy_from_slice(&a.img_px[s..s + wd * 4]);
    }
    a.img_px = o.into();
    a.img_w = wd as u32;
    a.img_h = ht as u32;
    for an in a.anns.iter_mut() {
        for p in an.pts.iter_mut() {
            p.x -= x0 as f32;
            p.y -= y0 as f32;
        }
    }
    for layer in &mut a.editor.layers {
        layer.move_by(-(x0 as f32), -(y0 as f32));
    }
    reset_image_page();
    a.fit = true;
    a.sx = 0.0;
    a.sy = 0.0;
}
// assinatura guardada: traços normalizados (0..1 na largura do conjunto)
fn load_sign() {
    a().sign = app2d::read_lines(&data_path("assinatura.txt"))
        .iter()
        .map(|l| {
            l.split_whitespace()
                .filter_map(|t| {
                    let (x, y) = t.split_once(',')?;
                    Some(pt(x.parse().ok()?, y.parse().ok()?))
                })
                .collect::<Vec<_>>()
        })
        .filter(|s| !s.is_empty())
        .collect();
}
fn save_sign(strokes: &[Vec<Ponto>]) {
    let (mut x0, mut y0, mut x1) = (1e9f32, 1e9f32, -1e9f32);
    for p in strokes.iter().flatten() {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
    }
    let wd = (x1 - x0).max(1.0);
    let norm: Vec<Vec<Ponto>> = strokes.iter().map(|s| s.iter().map(|p| pt((p.x - x0) / wd, (p.y - y0) / wd)).collect()).collect();
    let linhas: Vec<String> = norm.iter().map(|s| s.iter().map(|q| format!("{:.4},{:.4} ", q.x, q.y)).collect()).collect();
    app2d::write_lines(&data_path("assinatura.txt"), &linhas);
    a().sign = norm;
}
fn end_sign_capture() {
    if !a().sign_capture {
        return;
    }
    a().sign_capture = false;
    let strokes: Vec<Vec<Ponto>> = a().anns[a().sign_from..].iter().filter(|x| x.tool == T_SIGN).map(|x| x.pts.clone()).collect();
    if !strokes.is_empty() {
        save_sign(&strokes);
    }
}

extern "system" fn text_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if m == WM_KEYDOWN && w_.0 == 0x53 && app2d::key_down(VK_CONTROL.0)
            && (capture_edit() || a().editor.project.is_some()) {
            if app2d::key_down(VK_SHIFT.0) {
                export();
            } else if capture_edit() {
                save_capture();
            } else {
                extras::save_project(false);
            }
            return LRESULT(0);
        }
        if m == WM_KEYDOWN && (w_.0 as u16 == VK_RETURN.0 || w_.0 as u16 == VK_ESCAPE.0) {
            if w_.0 as u16 == VK_ESCAPE.0 {
                let _ = SetWindowTextW(h, w!(""));
            }
            commit_text();
            return LRESULT(0);
        }
        if m == WM_CHAR && (w_.0 == 13 || w_.0 == 27) {
            return LRESULT(0);
        }
        if m == WM_KILLFOCUS {
            let _ = PostMessageW(a().hwnd, WM_PV_TEXTO, WPARAM(0), LPARAM(0));
        }
        let old: WNDPROC = std::mem::transmute(a().text_old);
        CallWindowProcW(old, h, m, w_, l)
    }
}
fn commit_text() {
    let h = a().text;
    if h.0.is_null() {
        return;
    }
    let t = unsafe {
        let n = GetWindowTextLengthW(h);
        let mut b = vec![0u16; n as usize + 1];
        let k = GetWindowTextW(h, &mut b);
        from_w(&b[..k as usize])
    };
    a().text = HWND::default();
    unsafe {
        let _ = DestroyWindow(h);
    }
    let replaced = a().text_replace.take();
    if let Some(index) = replaced.filter(|&index| index < a().anns.len()) {
        if !t.is_empty() && t != a().anns[index].text {
            revision::checkpoint(a());
            a().anns[index].text = t;
        }
    } else if !t.is_empty() && a().text_page >= 0 {
        revision::checkpoint(a());
        let an = Ann { page: a().text_page, tool: a().text_style, col: extras::selected_color(), pts: vec![a().text_at], text: t };
        a().anns.push(an);
    }
    invalidate();
}
fn start_text(page: i32, at: Ponto, x: f32, y: f32, style: i32) {
    commit_text();
    a().text_page = page;
    a().text_at = at;
    a().text_style = style;
    let (s, z) = (sc(), zoom());
    unsafe {
        if !a().text_font.is_invalid() {
            let _ = DeleteObject(a().text_font);
        }
        let size = styles::text_size(style);
        a().text_font = CreateFontW(-((size * z * s).round() as i32), 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET.0 as u32, 0, 0, CLEARTYPE_QUALITY.0 as u32, 0, w!("Arial"));
        let hi: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let Ok(e) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            (x * s) as i32,
            (y * s) as i32,
            (320.0 * s) as i32,
            (size * z * s * 1.5 + 6.0) as i32,
            a().hwnd,
            None,
            hi,
            None,
        ) else {
            return;
        };
        SendMessageW(e, WM_SETFONT, WPARAM(a().text_font.0 as usize), LPARAM(1));
        a().text_old = SetWindowLongPtrW(e, GWLP_WNDPROC, text_proc as *const () as isize);
        a().text = e;
        let _ = SetFocus(e);
    }
}

/// grava um bitmap WIC em PNG (com alfa) ou JPEG
fn encode(src: &IWICBitmap, out: &str, jpg: bool, dpi: (f64, f64)) -> Result<()> {
    let quality = if jpg { comum::capture_destination::jpeg_quality() } else { comum::capture_destination::DEFAULT_JPEG_QUALITY };
    encode_at_quality(src, out, jpg, dpi, quality)
}

fn encode_at_quality(src: &IWICBitmap, out: &str, jpg: bool, dpi: (f64, f64), quality: u8) -> Result<()> {
    unsafe {
        let wic = &a().wic;
        let (mut wd, mut ht) = (0, 0);
        src.GetSize(&mut wd, &mut ht)?;
        let st = wic.CreateStream()?;
        let p = wz(out);
        st.InitializeFromFilename(pc(&p), GENERIC_WRITE.0)?;
        let enc = wic.CreateEncoder(if jpg { &GUID_ContainerFormatJpeg } else { &GUID_ContainerFormatPng }, std::ptr::null())?;
        enc.Initialize(&st, WICBitmapEncoderNoCache)?;
        let mut fe: Option<IWICBitmapFrameEncode> = None;
        let mut bag = None;
        enc.CreateNewFrame(&mut fe, &mut bag)?;
        let fe = fe.ok_or_else(|| Error::from(E_FAIL))?;
        if jpg {
            app2d::wic_jpeg_quality(bag.as_ref().ok_or_else(|| Error::from(E_FAIL))?, quality)?;
        }
        fe.Initialize(bag.as_ref())?;
        let fmt = if jpg { GUID_WICPixelFormat24bppBGR } else { GUID_WICPixelFormat32bppBGRA };
        fe.SetSize(wd, ht)?;
        fe.SetResolution(dpi.0, dpi.1)?;
        let mut f2 = fmt;
        fe.SetPixelFormat(&mut f2)?;
        let cv = wic.CreateFormatConverter()?;
        cv.Initialize(src, &fmt, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        fe.WriteSource(&cv, std::ptr::null())?;
        fe.Commit()?;
        enc.Commit()
    }
}
fn render_export(page: usize, jpg: bool) -> Result<IWICBitmap> {
    let (wd, ht, src): (u32, u32, &[u8]) = if a().pdf {
        let p = &a().pages[page];
        (p.pw, p.ph, &p.px)
    } else {
        (a().img_w, a().img_h, &a().img_px)
    };
    unsafe {
        let wb = a().wic.CreateBitmap(wd, ht, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let props = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: bitmap_props().pixelFormat, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
        let rt: ID2D1RenderTarget = d2d().CreateWicBitmapRenderTarget(&wb, &props)?.cast()?;
        let img = make_bitmap(&rt, wd, ht, src).ok_or_else(|| Error::from(E_FAIL))?;
        let bounds = rf(0.0, 0.0, wd as f32, ht as f32);
        rt.BeginDraw();
        rt.Clear(Some(&col(1.0, 1.0, 1.0, if jpg { 1.0 } else { 0.0 })));
        rt.DrawBitmap(&img, Some(&bounds), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
        let z = wd as f32 / a().pages[page].w;
        if !a().pdf {
            extras::draw_layers(&rt, bounds, z, false);
        }
        for (_, an) in annotations_in_render_order(page) {
            draw_ann(&rt, an, bounds, z, false);
        }
        rt.EndDraw(None, None)?;
        Ok(wb)
    }
}

struct RecognitionResult {
    gen: i32,
    kind: recognition::Kind,
    result: Result<String>,
}

fn recognize(kind: recognition::Kind, index: usize, bounds: Option<(Ponto, Ponto)>) {
    if a().recognition_pending || index >= a().pages.len() {
        return;
    }
    let image = (|| unsafe {
        let bitmap = render_export(index, true).ok()?;
        let (mut width, mut height) = (0, 0);
        bitmap.GetSize(&mut width, &mut height).ok()?;
        let region = bounds.map(|(p, q)| {
            let page = &a().pages[index];
            let sx = width as f32 / page.w;
            let sy = height as f32 / page.h;
            let x = (p.x.min(q.x) * sx).floor() as i32;
            let y = (p.y.min(q.y) * sy).floor() as i32;
            WICRect { X: x, Y: y, Width: (p.x.max(q.x) * sx).ceil() as i32 - x, Height: (p.y.max(q.y) * sy).ceil() as i32 - y }
        }).unwrap_or(WICRect { X: 0, Y: 0, Width: width as i32, Height: height as i32 });
        if region.Width < 2 || region.Height < 2 {
            return None;
        }
        let width = region.Width as u32;
        let height = region.Height as u32;
        let stride = width.checked_mul(4)?;
        let len = stride.checked_mul(height)?;
        let mut pixels = vec![0; len as usize];
        bitmap.CopyPixels(&region, stride, &mut pixels).ok()?;
        Some(recognition::Image { width, height, pixels })
    })();
    let Some(image) = image else { return };
    a().recognition_pending = true;
    let gen = a().gen;
    std::thread::spawn(move || {
        let result = recognition::evaluate(kind, image);
        post_box(WM_PV_RECOGNITION, RecognitionResult { gen, kind, result });
    });
}

fn recognition_result(recognized: RecognitionResult) {
    a().recognition_pending = false;
    if recognized.gen != a().gen {
        return;
    }
    let message = recognition_message(a().hwnd, recognized.kind, recognized.result);
    message_box(&message, &tr("Pré-Visualização"), MB_OK);
}

fn recognition_message(owner: HWND, kind: recognition::Kind, result: Result<String>) -> String {
    match result {
        Ok(text) if !text.trim().is_empty() && clipboard_set_text(owner, &text) => {
            capture_text("Copiado para a área de transferência.", "Copied to the clipboard.", "Copié dans le presse-papiers.")
        }
        Ok(text) if !text.trim().is_empty() => {
            capture_text("A área de transferência está indisponível.", "The clipboard is unavailable.", "Le presse-papiers est indisponible.")
        }
        Ok(_) if matches!(kind, recognition::Kind::Qr) => {
            capture_text("Nenhum código QR encontrado.", "No QR code found.", "Aucun code QR trouvé.")
        }
        Ok(_) => capture_text("Nenhum texto encontrado.", "No text found.", "Aucun texte trouvé."),
        Err(_) if matches!(kind, recognition::Kind::Qr) => {
            capture_text("Não foi possível ler a imagem.", "Could not read the image.", "Impossible de lire l’image.")
        }
        Err(_) => capture_text(
            "O OCR local do Windows está indisponível. Verifique os idiomas de reconhecimento instalados.",
            "Windows OCR is unavailable. Check which recognition languages are installed.",
            "L’OCR Windows est indisponible. Vérifiez les langues de reconnaissance installées.",
        ),
    }
}

fn analyze_capture(kind: recognition::Kind) {
    let result = recognition::read_capture(std::io::stdin().lock())
        .map_err(Error::from)
        .and_then(|image| recognition::evaluate(kind, image));
    unsafe {
        let owner = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""),
            WINDOW_STYLE(0), 0, 0, 0, 0, HWND_MESSAGE, None, None, None).unwrap_or_default();
        let message = wz(&recognition_message(owner, kind, result));
        let title = wz(&capture_text("Captura de Tela", "Screenshot", "Capture d’écran"));
        MessageBoxW(None, pc(&message), pc(&title), MB_OK | MB_SETFOREGROUND);
        if !owner.is_invalid() {
            let _ = DestroyWindow(owner);
        }
    }
}

fn write_capture(path: &Path) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let jpg = path.extension().and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg"));
    let image = render_export(0, jpg)?;
    let parent = path.parent().ok_or("Missing screenshot directory")?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
    let tmp = parent.join(format!(".wacos-preview-{}-{stamp}.tmp", std::process::id()));
    std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let result = (|| {
        encode(&image, &tmp.to_string_lossy(), jpg, a().img_dpi)?;
        let destination = wz(&path.to_string_lossy());
        let replacement = wz(&tmp.to_string_lossy());
        unsafe {
            ReplaceFileW(pc(&destination), pc(&replacement), PCWSTR::null(), REPLACE_FILE_FLAGS(0), None, None)?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

struct CaptureSaveLock(HANDLE);

impl CaptureSaveLock {
    fn acquire(path: &Path) -> Result<Self> {
        let canonical = std::fs::canonicalize(path)?;
        let mut hash = DefaultHasher::new();
        canonical.to_string_lossy().to_lowercase().hash(&mut hash);
        let name = wz(&format!("Local\\WacOSPreviewSave-{:016x}", hash.finish()));
        unsafe {
            let mutex = CreateMutexW(None, false, pc(&name))?;
            match WaitForSingleObject(mutex, 1000) {
                WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(mutex)),
                _ => {
                    let _ = CloseHandle(mutex);
                    Err(ERROR_BUSY.into())
                }
            }
        }
    }
}

impl Drop for CaptureSaveLock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

fn save_capture() {
    commit_text();
    if !a().dirty || a().pages.is_empty() {
        return;
    }
    let path = a().path.clone();
    let _lock = match CaptureSaveLock::acquire(Path::new(&path)) {
        Ok(lock) => lock,
        Err(_) => {
            let message = capture_text("Não foi possível acessar a captura para salvar.", "Couldn’t access the screenshot to save it.", "Impossible d’accéder à la capture d’écran pour l’enregistrer.");
            message_box(&message, &tr("Pré-Visualização"), MB_OK | MB_ICONERROR);
            return;
        }
    };
    if !a().capture.as_ref().is_some_and(CaptureFile::is_current) {
        let message = capture_text(
            "A captura mudou desde que foi aberta. Use Exportar para guardar suas alterações em outro arquivo.",
            "The screenshot changed after you opened it. Use Export to save your edits to another file.",
            "La capture d’écran a changé après son ouverture. Utilisez Exporter pour enregistrer vos modifications dans un autre fichier.",
        );
        drop(_lock);
        message_box(&message, &tr("Pré-Visualização"), MB_OK | MB_ICONWARNING);
        return;
    }
    let saved = write_capture(Path::new(&path));
    if saved.is_ok() {
        if let Some(capture) = a().capture.as_mut() {
            capture.version = FileVersion::read(Path::new(&path)).ok();
        }
    }
    drop(_lock);
    match saved {
        Ok(()) => {
            revision::mark_saved(a());
            let p = wz(&path);
            unsafe { SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW | SHCNF_FLUSHNOWAIT, Some(p.as_ptr().cast()), None) };
            invalidate();
        }
        Err(error) => {
            let message = capture_text("Não foi possível salvar a captura.", "Couldn’t save the screenshot.", "Impossible d’enregistrer la capture d’écran.");
            message_box(&format!("{message}\n\n{error}"), &tr("Pré-Visualização"), MB_OK | MB_ICONERROR);
        }
    }
}

fn confirm_edits() -> bool {
    commit_text();
    if !a().dirty {
        return true;
    }
    let prompt = if capture_edit() {
        capture_text("Salvar as alterações na captura?", "Save changes to the screenshot?", "Enregistrer les modifications de la capture d’écran ?")
    } else if a().editor.project.is_some() {
        capture_text("Salvar as alterações no projeto?", "Save changes to the project?", "Enregistrer les modifications du projet ?")
    } else {
        tr("Exportar a marcação antes de fechar?")
    };
    match message_box(&prompt, &tr("Pré-Visualização"), MB_YESNOCANCEL | MB_ICONWARNING) {
        IDCANCEL => false,
        IDYES => {
            if capture_edit() {
                save_capture();
            } else if a().editor.project.is_some() {
                extras::save_project(false);
            } else {
                export();
            }
            !a().dirty
        }
        _ => true,
    }
}

/// exporta (imagem: a imagem toda; PDF: a página atual) com a marcação, em PNG ou JPEG
fn export() {
    commit_text();
    if a().pages.is_empty() {
        return;
    }
    let page = if a().pdf { current_page() } else { 0 };
    let (wd, ht) = if a().pdf { (a().pages[page].pw, a().pages[page].ph) } else { (a().img_w, a().img_h) };
    let vazio = if a().pdf { a().pages[page].px.is_empty() } else { a().img_px.is_empty() };
    if vazio || wd == 0 || ht == 0 {
        message_box(&tr("A página ainda está carregando."), &tr("Pré-Visualização"), MB_OK);
        return;
    }
    if !a().pdf && a().rot != 0 {
        bake_rotation();
    }
    let path = a().path.clone();
    let mut base = file_name(&path);
    if let Some(i) = base.rfind('.') {
        base.truncate(i);
    }
    if a().pdf {
        base += &format!(" - {}", page + 1);
    }
    base += &tr(" (editado)");
    let Some(out) = pick_file(true, &[("PNG", "*.png"), ("JPEG", "*.jpg")], Some("png"), Some(&base)) else { return };
    if capture_edit() && std::fs::canonicalize(&out).ok().zip(std::fs::canonicalize(&path).ok()).is_some_and(|(out, original)| out.to_string_lossy().eq_ignore_ascii_case(&original.to_string_lossy())) {
        save_capture();
        return;
    }
    let jpg = matches!(ext_of(&out).as_str(), "jpg" | "jpeg");
    let dpi = if a().pdf { (96.0, 96.0) } else { a().img_dpi };
    let ok = render_export(page, jpg).and_then(|image| encode(&image, &out, jpg, dpi));
    if ok.is_ok() && !capture_edit() {
        revision::mark_saved(a());
    } else if ok.is_err() {
        message_box(&tr("Não foi possível exportar."), &tr("Pré-Visualização"), MB_OK | MB_ICONERROR);
    }
}
fn set_markup(on: bool) {
    if on == a().markup {
        return;
    }
    commit_text();
    end_sign_capture();
    a().markup = on;
    if !on {
        a().editor.selected = None;
    }
    a().tb = if on && !capture_edit() { TOOLH + MB } else { TOOLH };
    if on {
        bake_rotation();
        load_sign();
    }
    clamp_scroll();
    invalidate();
}

// ---- desenho
fn txt(rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, s: &str, tf: &IDWriteTextFormat, r: RectF, clip: bool) {
    unsafe { rt.DrawText(&w(s), tf, &r, br, if clip { D2D1_DRAW_TEXT_OPTIONS_CLIP } else { D2D1_DRAW_TEXT_OPTIONS_NONE }, DWRITE_MEASURING_MODE_NATURAL) }
}
fn glyph(rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, g: u16, r: RectF) {
    unsafe { rt.DrawText(&[g], &a().tf_icon, &r, br, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL) }
}
fn c2(dark: bool, d: Cor, l: Cor) -> Cor {
    if dark {
        d
    } else {
        l
    }
}
unsafe fn paint_markup_bar(rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, dark: bool, wd: f32) {
    a().mbtns.clear();
    if !a().markup {
        return;
    }
    br.SetColor(&c2(dark, col(0.21, 0.21, 0.22, 1.0), col(0.93, 0.93, 0.94, 1.0)));
    rt.FillRectangle(&rf(0.0, TOOLH, wd, TOOLH + MB), br);
    br.SetColor(&c2(dark, col(0.0, 0.0, 0.0, 0.6), col(0.0, 0.0, 0.0, 0.12)));
    rt.DrawLine(pt(0.0, TOOLH + MB - 0.5), pt(wd, TOOLH + MB - 0.5), br, 1.0, None);
    let tools = [(T_PEN, 0xE76D), (T_HILITE, 0xE7E6), (T_RECT, 0xE739), (T_OVAL, 0xEA3A), (T_ARROW, 0xE72A), (T_TEXT, 0xE8D2), (T_SIGN, 0xEE56), (T_CROP, 0xE7A8)];
    let compact = wd < 704.0;
    let (mut x, cy) = (14.0, TOOLH + MB / 2.0);
    for (t, g) in tools {
        if t == T_CROP && a().pdf {
            continue;
        }
        let r = rf(x, cy - 14.0, x + if compact { 27.0 } else { 32.0 }, cy + 14.0);
        if a().tool == t || a().hover_tool == Some(t) {
            br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, 0.18), col(0.0, 0.0, 0.0, 0.10)));
            rt.FillRoundedRectangle(&rr(r, 6.0, 6.0), br);
        }
        br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, 0.85), col(0.0, 0.0, 0.0, 0.75)));
        glyph(rt, br, g, r);
        a().mbtns.push(MBtn { kind: 0, arg: t, r });
        x += if compact { 29.0 } else { 36.0 };
    }
    x += 14.0;
    let colors_available = ((wd - (if capture_edit() { 108.0 } else { 70.0 }) - x - 156.0)
        / (if compact { 23.0 } else { 28.0 })).floor().clamp(0.0, 7.0) as usize;
    for (i, c) in COLORS.iter().take(colors_available).enumerate() {
        let ce = pt(x + 11.0, cy);
        br.SetColor(c);
        rt.FillEllipse(&ell(ce, 9.0, 9.0), br);
        br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, 0.3), col(0.0, 0.0, 0.0, 0.25)));
        rt.DrawEllipse(&ell(ce, 9.0, 9.0), br, 1.0, None);
        if i == a().color {
            br.SetColor(&col(0.04, 0.52, 1.0, 1.0));
            rt.DrawEllipse(&ell(ce, 12.5, 12.5), br, 2.0, None);
        }
        a().mbtns.push(MBtn { kind: 1, arg: i as i32, r: rf(x, cy - 12.0, x + 22.0, cy + 12.0) });
        x += if compact { 23.0 } else { 28.0 };
    }
    x += 14.0;
    let u = rf(x, cy - 14.0, x + 32.0, cy + 14.0);
    let al = if revision::available(a(), false) { 0.85 } else { 0.3 };
    br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, al), col(0.0, 0.0, 0.0, al - 0.1)));
    glyph(rt, br, 0xE7A7, u);
    a().mbtns.push(MBtn { kind: 2, arg: 0, r: u });
    let redo = rf(u.right, cy - 14.0, u.right + 26.0, cy + 14.0);
    let al = if revision::available(a(), true) { 0.85 } else { 0.3 };
    br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, al), col(0.0, 0.0, 0.0, al - 0.1)));
    glyph(rt, br, 0xE7A6, redo);
    a().mbtns.push(MBtn { kind: 2, arg: 1, r: redo });
    let more = rf(redo.right + 4.0, cy - 14.0, redo.right + 34.0, cy + 14.0);
    br.SetColor(&if a().color == COLORS.len() {
        extras::custom_color()
    } else {
        c2(dark, col(1.0, 1.0, 1.0, 0.85), col(0.0, 0.0, 0.0, 0.75))
    });
    glyph(rt, br, 0xE712, more);
    a().mbtns.push(MBtn { kind: 4, arg: 0, r: more });
    if !a().pages.is_empty() {
        let drag = rf(more.right, cy - 14.0, more.right + 26.0, cy + 14.0);
        br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, 0.85), col(0.0, 0.0, 0.0, 0.75)));
        glyph(rt, br, 0xE7AC, drag);
        a().mbtns.push(MBtn { kind: 5, arg: 0, r: drag });
    }
    if a().tool == T_SIGN && !capture_edit() && wd > u.right + 200.0 {
        let tip = if a().sign.is_empty() || a().sign_capture { tr("Desenhe a assinatura na página; ela fica guardada.") } else { tr("Clique na página para pôr a assinatura. Botão direito: desenhar outra.") };
        br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, 0.55), col(0.0, 0.0, 0.0, 0.55)));
        txt(rt, br, &tip, &a().tf_sub, rf(more.right + 12.0, TOOLH, wd - 100.0, TOOLH + MB), true);
    }
    let saving = capture_edit() || a().editor.project.is_some();
    let button_width = if saving { 108.0 } else { 70.0 };
    let ok = rf(wd - button_width - 14.0, cy - 13.0, wd - 14.0, cy + 13.0);
    let enabled = !saving || a().dirty || !a().text.is_invalid();
    br.SetColor(&if enabled { col(0.02, 0.37, 0.81, 1.0) } else { c2(dark, col(0.30, 0.30, 0.32, 1.0), col(0.82, 0.82, 0.84, 1.0)) });
    rt.FillRoundedRectangle(&rr(ok, 6.0, 6.0), br);
    br.SetColor(&if enabled { col(1.0, 1.0, 1.0, 1.0) } else { c2(dark, col(0.78, 0.78, 0.80, 1.0), col(0.27, 0.27, 0.30, 1.0)) });
    let label = if saving { capture_text("Salvar", "Save", "Enregistrer") } else { "OK".to_string() };
    txt(rt, br, &label, &a().tf_empty, ok, true);
    a().mbtns.push(MBtn { kind: 3, arg: 0, r: ok });
}
unsafe fn glass(rt: &ID2D1RenderTarget, br: &ID2D1SolidColorBrush, dark: bool, r: RectF) {
    let rad = (r.bottom - r.top) / 2.0;
    for k in (1..=3).rev() {
        let k = k as f32;
        br.SetColor(&col(0.0, 0.0, 0.0, if dark { 0.10 } else { 0.035 }));
        rt.FillRoundedRectangle(&rr(rf(r.left - k * 0.5, r.top + k * 0.6, r.right + k * 0.5, r.bottom + k * 1.1), rad + k, rad + k), br);
    }
    br.SetColor(&c2(dark, col(0.24, 0.24, 0.245, 1.0), col(0.985, 0.985, 0.985, 1.0)));
    rt.FillRoundedRectangle(&rr(r, rad, rad), br);
    br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, 0.13), col(0.0, 0.0, 0.0, 0.09)));
    rt.DrawRoundedRectangle(&rr(rf(r.left + 0.25, r.top + 0.25, r.right - 0.25, r.bottom - 0.25), rad - 0.25, rad - 0.25), br, 0.5, None);
}
fn paint() {
    create_res();
    let (Some(rt), Some(br)) = (a().rt.clone(), a().br.clone()) else { return };
    let dark = dark();
    let (vw, vh) = view_size();
    let tb = a().tb;
    unsafe {
        rt.BeginDraw();
        rt.Clear(Some(&c2(dark, col(0.118, 0.118, 0.122, 1.0), col(0.89, 0.89, 0.90, 1.0))));
        // páginas
        let (pl, tw, _) = layout();
        let xs = side_w();
        let (z, s) = (zoom(), sc());
        rt.PushAxisAlignedClip(&rf(xs, tb, xs + vw, tb + vh), D2D1_ANTIALIAS_MODE_ALIASED);
        for p in &pl {
            let r = page_rect_of(p, tw, vw);
            if r.bottom < tb - 200.0 || r.top > tb + vh + 200.0 {
                continue;
            }
            let idx = p.1;
            if a().pdf {
                // pede a página na resolução da tela (de novo se o zoom mudou bastante)
                let want = 6000.min(((r.right - r.left) * s).round() as i32);
                let pg = &mut a().pages[idx];
                if !pg.pending && (pg.rendered_w == 0 || (pg.rendered_w - want).abs() > want / 6) {
                    pg.pending = true;
                    request(idx as i32, want);
                }
                br.SetColor(&col(0.0, 0.0, 0.0, 0.18));
                rt.FillRectangle(&rf(r.left + 1.0, r.top + 2.0, r.right + 1.0, r.bottom + 3.0), &br);
                br.SetColor(&col(1.0, 1.0, 1.0, 1.0));
                rt.FillRectangle(&r, &br);
            }
            if let Some(bmp) = a().pages[idx].bmp.clone() {
                let c = pt((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
                let mut old = mat::ident();
                rt.GetTransform(&mut old);
                let mut dst = r;
                let rot = a().rot;
                if !a().pdf && rot != 0 {
                    rt.SetTransform(&mat::mul(&mat::rot(90.0 * rot as f32, c.x, c.y), &old));
                    if rot & 1 == 1 {
                        let (hw, hh) = ((r.bottom - r.top) / 2.0, (r.right - r.left) / 2.0);
                        dst = rf(c.x - hw, c.y - hh, c.x + hw, c.y + hh);
                    }
                }
                rt.DrawBitmap(&bmp, Some(&dst), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                rt.SetTransform(&old);
            }
            rt.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_ALIASED);
            if !a().pdf {
                extras::draw_layers(&rt, r, z, true);
                if a().markup {
                    if let Some(layer) = a().editor.selected_layer.and_then(|selected| a().editor.layers.get(selected)) {
                        let b = layer.bounds;
                        br.SetColor(&col(0.04, 0.52, 1.0, 1.0));
                        rt.DrawRectangle(&rf(r.left + b.left * z, r.top + b.top * z,
                            r.left + b.right * z, r.top + b.bottom * z), &br, 1.0, None);
                    }
                }
            }
            for (index, an) in annotations_in_render_order(idx) {
                draw_ann(&rt, an, r, z, false);
                if a().editor.selected == Some(index) && a().markup {
                    if let Some(bounds) = annotation_bounds(an) {
                        br.SetColor(&col(0.04, 0.52, 1.0, 1.0));
                        rt.DrawRectangle(&rf(r.left + bounds.left * z, r.top + bounds.top * z,
                            r.left + bounds.right * z, r.top + bounds.bottom * z), &br, 1.0, None);
                    }
                }
            }
            if a().drawing && a().cur.page == idx as i32 {
                let c = a().cur.clone();
                draw_ann(&rt, &c, r, z, true);
            }
            rt.PopAxisAlignedClip();
        }
        rt.PopAxisAlignedClip();
        a().thumb_hits.clear();
        if xs > 0.0 {
            // coluna das miniaturas
            let side_c = c2(dark, col(0.17, 0.165, 0.16, 1.0), col(0.93, 0.93, 0.925, 1.0));
            br.SetColor(&side_c);
            rt.FillRectangle(&rf(0.0, 0.0, xs, tb + vh), &br);
            br.SetColor(&c2(dark, col(0.0, 0.0, 0.0, 0.5), col(0.0, 0.0, 0.0, 0.10)));
            rt.FillRectangle(&rf(xs - 0.5, 0.0, xs, tb + vh), &br);
            rt.PushAxisAlignedClip(&rf(0.0, TOOLH, xs, tb + vh), D2D1_ANTIALIAS_MODE_ALIASED);
            let cur = current_page();
            let mut y = TOOLH + 8.0 - a().thumb_scroll;
            let tw2 = xs - 62.0;
            for i in 0..a().pages.len() {
                let (pw, ph) = (a().pages[i].w, a().pages[i].h);
                let th2 = if pw > 0.0 { tw2 * ph / pw } else { tw2 * 1.3 };
                let pr = rf((xs - tw2) / 2.0, y + 8.0, (xs + tw2) / 2.0, y + 8.0 + th2);
                let cell = rf(14.0, y, xs - 14.0, pr.bottom + 26.0);
                if cell.bottom > TOOLH && cell.top < tb + vh {
                    if i == cur {
                        br.SetColor(&c2(dark, col(0.33, 0.42, 0.58, 0.85), col(0.55, 0.64, 0.78, 0.85)));
                        rt.FillRoundedRectangle(&rr(rf(cell.left, cell.top, cell.right, pr.bottom + 8.0), 8.0, 8.0), &br);
                    }
                    br.SetColor(&col(0.0, 0.0, 0.0, 0.15));
                    rt.FillRectangle(&rf(pr.left + 0.5, pr.top + 1.0, pr.right + 0.5, pr.bottom + 1.5), &br);
                    br.SetColor(&col(1.0, 1.0, 1.0, 1.0));
                    rt.FillRectangle(&pr, &br);
                    let pg = &mut a().pages[i];
                    if let Some(b) = &pg.bmp {
                        rt.DrawBitmap(b, Some(&pr), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                    } else if !pg.pending && pg.rendered_w == 0 {
                        // a miniatura também serve de primeira imagem
                        pg.pending = true;
                        request(i as i32, (tw2 * 2.0 * s).round() as i32);
                    }
                    br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, 0.75), col(0.0, 0.0, 0.0, 0.7)));
                    txt(&rt, &br, &(i + 1).to_string(), &a().tf_thumb, rf(cell.left, pr.bottom + 8.0, cell.right, pr.bottom + 24.0), false);
                }
                a().thumb_hits.push((i as i32, cell));
                y = pr.bottom + 34.0;
            }
            a().thumb_total = y + a().thumb_scroll - TOOLH;
            rt.PopAxisAlignedClip();
        }
        if a().pages.is_empty() {
            let t = if !a().error.is_empty() {
                a().error.clone()
            } else if a().path.is_empty() {
                tr("Abra uma imagem ou um PDF (Ctrl+O) ou solte um arquivo aqui.")
            } else {
                tr("Abrindo…")
            };
            br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, 0.5), col(0.0, 0.0, 0.0, 0.5)));
            txt(&rt, &br, &t, &a().tf_empty, rf(xs + 20.0, tb, xs + vw - 20.0, tb + vh), false);
        }
        // barra de ferramentas (a janela toda; com a coluna, ela fica atrás só do conteúdo)
        let wd = vw + xs;
        br.SetColor(&c2(dark, col(0.17, 0.17, 0.18, 1.0), col(0.965, 0.965, 0.965, 1.0)));
        rt.FillRectangle(&rf(xs, 0.0, wd, TOOLH), &br);
        if xs > 0.0 {
            br.SetColor(&c2(dark, col(0.17, 0.165, 0.16, 1.0), col(0.93, 0.93, 0.925, 1.0)));
            rt.FillRectangle(&rf(0.0, 0.0, xs - 0.5, TOOLH), &br);
        }
        br.SetColor(&c2(dark, col(0.0, 0.0, 0.0, 0.6), col(0.0, 0.0, 0.0, 0.14)));
        rt.DrawLine(pt(0.0, TOOLH - 0.5), pt(wd, TOOLH - 0.5), &br, 1.0, None);
        let name = if a().path.is_empty() { tr("Pré-Visualização") } else { file_name(&a().path) };
        let mut sub = String::new();
        if !a().pages.is_empty() {
            sub = if a().pdf { cf!(tr("Página %d de %d"), current_page() as i32 + 1, a().pages.len() as i32) } else { format!("{} × {}", a().pages[0].w as i32, a().pages[0].h as i32) };
            sub += &format!("   {}%", (zoom() * 100.0).round() as i32);
            if a().markup {
                let info = if a().editor.sampling_screen {
                    capture_text("Clique para capturar a cor", "Click to pick a color", "Cliquez pour prélever une couleur")
                } else {
                    tool_name(a().hover_tool.unwrap_or(a().tool))
                };
                sub += &format!("   ·   {info}");
            }
            if capture_edit() && a().dirty {
                sub += &capture_text("   ·   Alterações não salvas", "   ·   Unsaved changes", "   ·   Modifications non enregistrées");
            }
        }
        if capture_edit() {
            capture_editor::paint_header(&rt, &br, dark, wd, &sub);
        } else {
        // botões à direita
        let empty = a().pages.is_empty();
        let pdf = a().pdf;
        a().btns = [(0xE70F, B_MARK), (0xE78C, B_EXPORT), (0xE7AD, B_ROT), (0xE71F, B_OUT), (0xE8A3, B_IN), (0xE9A6, B_FIT), (0xE749, B_PRINT)].iter().map(|&(g, id)| Btn { glyph: g, id, r: rf(0.0, 0.0, 0.0, 0.0) }).collect();
        let mut bx = wd - 14.0;
        let markup = a().markup;
        let hover = a().hover_btn;
        if a().unified {
            // macOS 27: da direita para a esquerda imprimir, exportar, girar, marcar (redondos) e a cápsula −/ajustar/+
            bx = wd - 8.0;
            for k in [6usize, 1, 2, 0] {
                let r = rf(bx - 36.0, 8.0, bx, 44.0);
                a().btns[k].r = r;
                glass(&rt, &br, dark, r);
                bx -= 44.0;
            }
            let cap = rf(bx - 108.0, 8.0, bx, 44.0);
            glass(&rt, &br, dark, cap);
            a().btns[3].r = rf(cap.left + 2.0, 8.0, cap.left + 36.0, 44.0);
            a().btns[5].r = rf(cap.left + 37.0, 8.0, cap.left + 71.0, 44.0);
            a().btns[4].r = rf(cap.left + 72.0, 8.0, cap.left + 106.0, 44.0);
            bx = cap.left - 8.0;
            if pdf && a().pages.len() > 1 {
                let sx = if xs > 0.0 { xs - 58.0 } else { 84.0 };
                let r = rf(sx, 8.0, sx + 50.0, 44.0);
                a().btns.push(Btn { glyph: 0xE8A0, id: B_SIDE, r });
                glass(&rt, &br, dark, r);
            }
            for i in 0..a().btns.len() {
                let (id, r, g) = (a().btns[i].id, a().btns[i].r, a().btns[i].glyph);
                if i as i32 == hover || (id == B_MARK && markup) {
                    br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, 0.12), col(0.0, 0.0, 0.0, 0.06)));
                    rt.FillRoundedRectangle(&rr(r, 18.0, 18.0), &br);
                }
                let off = (id == B_ROT && pdf) || empty;
                br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, if off { 0.3 } else { 0.88 }), col(0.0, 0.0, 0.0, if off { 0.25 } else { 0.8 })));
                if id == B_SIDE {
                    let (cx, cy) = (r.left + 19.0, 26.0);
                    rt.DrawRoundedRectangle(&rr(rf(cx - 8.0, cy - 6.5, cx + 8.0, cy + 6.5), 2.5, 2.5), &br, 1.3, None);
                    rt.DrawLine(pt(cx - 3.0, cy - 6.0), pt(cx - 3.0, cy + 6.0), &br, 1.3, None);
                    rt.DrawLine(pt(r.right - 17.0, cy - 1.5), pt(r.right - 14.0, cy + 1.5), &br, 1.3, None);
                    rt.DrawLine(pt(r.right - 14.0, cy + 1.5), pt(r.right - 11.0, cy - 1.5), &br, 1.3, None);
                    continue;
                }
                glyph(&rt, &br, g, r);
            }
        } else {
            for i in (0..a().btns.len()).rev() {
                let r = rf(bx - 34.0, TOOLH / 2.0 - 15.0, bx, TOOLH / 2.0 + 15.0);
                a().btns[i].r = r;
                bx -= 38.0;
                let id = a().btns[i].id;
                if i as i32 == hover || (id == B_MARK && markup) {
                    br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, 0.12), col(0.0, 0.0, 0.0, 0.07)));
                    rt.FillRoundedRectangle(&rr(r, 7.0, 7.0), &br);
                }
                let off = (id == B_ROT && pdf) || empty;
                br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, if off { 0.3 } else { 0.82 }), col(0.0, 0.0, 0.0, if off { 0.25 } else { 0.72 })));
                glyph(&rt, &br, a().btns[i].glyph, r);
            }
        }
        br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, 0.92), col(0.0, 0.0, 0.0, 0.88)));
        let tx = if a().unified {
            if xs > 0.0 {
                xs + 12.0
            } else if pdf && a().pages.len() > 1 {
                146.0
            } else {
                96.0
            }
        } else {
            16.0
        };
        txt(&rt, &br, &name, &a().tf_title, rf(tx, 8.0, bx - 10.0, 28.0), true);
        br.SetColor(&c2(dark, col(1.0, 1.0, 1.0, 0.5), col(0.0, 0.0, 0.0, 0.5)));
        txt(&rt, &br, &sub, &a().tf_sub, rf(tx, 28.0, bx - 10.0, 46.0), true);
        }
        if a().unified && a().foto.is_some() {
            // no --foto não há a WacOSWindow.dll: os três botões vão desenhados aqui, onde ela os poria
            for (k, c) in semaforo::pick([col(1.0, 0.373, 0.345, 1.0), col(0.996, 0.737, 0.180, 1.0), col(0.157, 0.784, 0.251, 1.0)], semaforo::Kind::Fill).iter().enumerate() {
                let ce = pt(26.0 + 23.0 * k as f32, 26.0);
                br.SetColor(c);
                rt.FillEllipse(&ell(ce, 7.0, 7.0), &br);
            }
        }
        if capture_edit() {
            capture_editor::paint_controls(&rt, &br, dark, wd, tb + vh);
        } else {
            paint_markup_bar(&rt, &br, dark, wd);
        }
        if let Err(e) = rt.EndDraw(None, None) {
            if e.code() == D2DERR_RECREATE_TARGET {
                drop_res();
            }
        }
    }
}

fn scroll(dx: f32, dy: f32) {
    a().sx += dx;
    a().sy += dy;
    clamp_scroll();
    invalidate();
}
fn go_page(i: i32) {
    let (pl, _, _) = layout();
    if pl.is_empty() {
        return;
    }
    let i = i.clamp(0, pl.len() as i32 - 1) as usize;
    a().sy = pl[i].0.top - MARGIN / 2.0;
    clamp_scroll();
    invalidate();
}
fn open_dialog() {
    let f = tr("Imagens e PDF");
    let t = tr("Todos");
    if let Some(p) = pick_file(false, &[(&f, "*.pdf;*.png;*.jpg;*.jpeg;*.gif;*.bmp;*.tif;*.tiff;*.webp;*.heic;*.ico;*.wacimg"), (&t, "*.*")], None, None) {
        open(&p);
    }
}
fn action(id: i32) {
    if id == B_SIDE {
        a().side = !a().side;
        clamp_scroll();
        invalidate();
        return;
    }
    if a().pages.is_empty() {
        return;
    }
    if capture_edit() && capture_editor::action(id) {
        return;
    }
    match id {
        B_ROT => rotate_image(3),
        B_OUT => set_zoom(zoom() / 1.25, None),
        B_IN => set_zoom(zoom() * 1.25, None),
        B_FIT => {
            a().fit = true;
            a().sx = 0.0;
            a().sy = 0.0;
            clamp_scroll();
            invalidate();
        }
        B_PRINT => imprimir(),
        B_MARK => set_markup(!a().markup),
        B_EXPORT => export(),
        _ => {}
    }
}
// Imprimir pelo próprio Pré-Visualização. Antes ia pelo verbo "print" do Windows, que não faz nada quando o leitor
// de PDF padrão não tem esse verbo (o próprio WacOS, o Edge em alguns PCs) (#455).
fn imprime_pagina(dc: HDC, mut px: Vec<u8>, w_: u32, h: u32) {
    use comum::windows::Win32::Graphics::Gdi::*;
    if w_ == 0 || h == 0 || px.len() < (w_ * h * 4) as usize {
        return;
    }
    for c in px.chunks_exact_mut(4) {
        // pré-multiplicado: o transparente sai branco no papel, não preto
        let f = 255 - c[3];
        for k in 0..3 {
            c[k] = c[k].saturating_add(f);
        }
    }
    unsafe {
        let pw = GetDeviceCaps(dc, HORZRES);
        let ph = GetDeviceCaps(dc, VERTRES);
        let s_ = (pw as f64 / w_ as f64).min(ph as f64 / h as f64);
        let (dw, dh) = ((w_ as f64 * s_) as i32, (h as f64 * s_) as i32);
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w_ as i32;
        bi.bmiHeader.biHeight = -(h as i32);
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB.0;
        SetStretchBltMode(dc, HALFTONE);
        let _ = SetBrushOrgEx(dc, 0, 0, None);
        StretchDIBits(dc, (pw - dw) / 2, (ph - dh) / 2, dw, dh, 0, 0, w_ as i32, h as i32, Some(px.as_ptr() as *const c_void), &bi, DIB_RGB_COLORS, SRCCOPY);
    }
}
fn imprimir() {
    use comum::windows::Win32::Storage::Xps::*;
    use comum::windows::Win32::UI::Controls::Dialogs::*;
    let app = a();
    if !app.pdf && app.img_px.is_empty() {
        let p = wz(&app.path);
        unsafe {
            ShellExecuteW(app.hwnd, w!("print"), pc(&p), None, None, SW_SHOWNORMAL);
        }
        return;
    }
    if !app.pdf && app.rot != 0 {
        bake_rotation();
    }
    let app = a();
    let total = app.pages.len().max(1) as u32;
    let mut faixas = [PRINTPAGERANGE::default(); 16];
    let mut pd = PRINTDLGEXW::default();
    pd.lStructSize = std::mem::size_of::<PRINTDLGEXW>() as u32;
    pd.hwndOwner = app.hwnd;
    pd.Flags = PD_RETURNDC | PD_NOSELECTION | PD_NOCURRENTPAGE | if app.pdf { PRINTDLGEX_FLAGS(0) } else { PD_NOPAGENUMS };
    pd.nStartPage = START_PAGE_GENERAL;
    pd.nCopies = 1;
    pd.nMinPage = 1;
    pd.nMaxPage = total;
    pd.nMaxPageRanges = 16;
    pd.lpPageRanges = faixas.as_mut_ptr();
    let ok = unsafe { PrintDlgExW(&mut pd) }.is_ok() && pd.dwResultAction == PD_RESULT_PRINT && !pd.hDC.is_invalid();
    unsafe {
        if !pd.hDevMode.is_invalid() {
            let _ = comum::windows::Win32::Foundation::GlobalFree(pd.hDevMode);
        }
        if !pd.hDevNames.is_invalid() {
            let _ = comum::windows::Win32::Foundation::GlobalFree(pd.hDevNames);
        }
    }
    if !ok {
        if !pd.hDC.is_invalid() {
            unsafe {
                let _ = DeleteDC(pd.hDC);
            }
        }
        return;
    }
    let mut paginas: Vec<u32> = Vec::new();
    if app.pdf && (pd.Flags & PD_PAGENUMS).0 != 0 {
        for f in &faixas[..pd.nPageRanges as usize] {
            for n in f.nFromPage.max(1)..=f.nToPage.min(total) {
                paginas.push(n - 1);
            }
        }
    } else {
        paginas = (0..total).collect();
    }
    let dc = pd.hDC.0 as isize;
    let path = app.path.clone();
    let nome = path.rsplit(['\\', '/']).next().unwrap_or("").to_string();
    let pdf = app.pdf;
    let img = if pdf {
        Vec::new()
    } else {
        let Ok(image) = render_export(0, true) else {
            unsafe { let _ = DeleteDC(pd.hDC); }
            return;
        };
        let mut pixels = vec![0; app.img_px.len()];
        if unsafe { image.CopyPixels(std::ptr::null(), app.img_w * 4, &mut pixels) }.is_err() {
            unsafe { let _ = DeleteDC(pd.hDC); }
            return;
        }
        pixels
    };
    let (iw, ih) = (app.img_w, app.img_h);
    std::thread::spawn(move || {
        let dc = HDC(dc as *mut c_void);
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let wn = wz(&nome);
            let di = DOCINFOW { cbSize: std::mem::size_of::<DOCINFOW>() as i32, lpszDocName: pc(&wn), ..Default::default() };
            if StartDocW(dc, &di) <= 0 {
                let _ = DeleteDC(dc);
                return;
            }
            if !pdf {
                StartPage(dc);
                imprime_pagina(dc, img, iw, ih);
                EndPage(dc);
            } else if let (Ok(wic), Ok(doc)) = (CoCreateInstance::<_, IWICImagingFactory>(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER), open_pdf(&path)) {
                let larg = GetDeviceCaps(dc, HORZRES).max(1);
                let n = doc.PageCount().unwrap_or(0);
                for i in paginas {
                    if i >= n {
                        break;
                    }
                    // até ~300 ppp da página (a resolução da impressora pode passar disso e gastar muita memória)
                    let lp = doc.GetPage(i).and_then(|p| p.Size()).map(|s| (s.Width / 72.0 * 300.0) as i32).unwrap_or(larg);
                    let w_ = larg.min(lp).max(1);
                    if let Ok(Some((pw, ph, px))) = render_page(&wic, &doc, i as i32, w_) {
                        StartPage(dc);
                        imprime_pagina(dc, px, pw, ph);
                        EndPage(dc);
                    }
                }
            }
            EndDoc(dc);
            let _ = DeleteDC(dc);
        }
    });
}
fn hit(r: &RectF, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// --foto: desenha até as páginas chegarem (ou 8 s), salva e fecha
fn foto_check() {
    a().foto_ticks += 1;
    paint();
    let a_ = a();
    let pronto = !a_.error.is_empty() || (!a_.pages.is_empty() && a_.pages.iter().all(|p| !p.pending) && (!a_.pdf || a_.pages.first().map(|p| p.bmp.is_some()).unwrap_or(false))) || (!a_.pdf && a_.path.is_empty());
    if !pronto && a_.foto_ticks < 27 {
        return;
    }
    paint();
    let p = a().foto.clone().unwrap();
    if let Some(b) = a().foto_bmp.clone() {
        println!("foto: {p} {:?}", salvar_png(&b, &p));
    }
    unsafe {
        let _ = DestroyWindow(a().hwnd);
    }
}

extern "system" fn wnd_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if A.get().is_none() {
            return DefWindowProcW(h, m, w_, l);
        }
        if a().unified && m == WM_NCCALCSIZE && w_.0 != 0 {
            // macOS 27: sem a barra de cima do Windows (as bordas ficam)
            let p = &mut *(l.0 as *mut NCCALCSIZE_PARAMS);
            let top = p.rgrc[0].top;
            let r = DefWindowProcW(h, m, w_, l);
            p.rgrc[0].top = top;
            if IsZoomed(h).as_bool() {
                let dpi = GetDpiForWindow(h);
                p.rgrc[0].top += GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
            }
            return r;
        }
        if a().unified && m == WM_NCHITTEST {
            // arrasta pela barra, menos pelos botões
            let r = DefWindowProcW(h, m, w_, l);
            if r.0 != HTCLIENT as isize {
                return r;
            }
            let p = screen_to_client(h, l);
            let s = sc();
            let (x, y) = (p.x as f32 / s, p.y as f32 / s);
            if !IsZoomed(h).as_bool() && p.y < (5.0 * s) as i32 {
                return LRESULT(HTTOP as isize);
            }
            if y >= TOOLH || x < 84.0 || a().btns.iter().any(|b| hit(&b.r, x, y)) {
                return LRESULT(HTCLIENT as isize);
            }
            return LRESULT(HTCAPTION as isize);
        }
        match m {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(h, &mut ps);
                if a().foto.is_none() {
                    paint();
                }
                let _ = EndPaint(h, &ps);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_GETMINMAXINFO if a().capture.is_some() => {
                let info = &mut *(l.0 as *mut MINMAXINFO);
                info.ptMinTrackSize.x = (620.0 * sc()).round() as i32;
                info.ptMinTrackSize.y = (365.0 * sc()).round() as i32;
                return LRESULT(0);
            }
            WM_SIZE => {
                if let Some(r) = &a().hrt {
                    let _ = r.Resize(&D2D_SIZE_U { width: loword(l.0 as usize), height: hiword(l.0 as usize) });
                }
                clamp_scroll();
                invalidate();
            }
            WM_DPICHANGED => {
                let r = &*(l.0 as *const RECT);
                let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                if let Some(rt) = &a().hrt {
                    rt.SetDpi(hiword(w_.0) as f32, hiword(w_.0) as f32);
                }
                invalidate();
            }
            WM_SETTINGCHANGE => invalidate(),
            WM_TIMER if w_.0 == 7 => foto_check(),
            WM_PV_ASK => open_dialog(),
            WM_PV_INFO => {
                let info = Box::from_raw(l.0 as *mut InfoResult);
                if info.gen == a().gen {
                    a().error = info.error;
                    for (pw, ph) in info.sizes {
                        a().pages.push(Page { w: pw, h: ph, ..Default::default() });
                    }
                    invalidate();
                }
            }
            WM_PV_PAGE => {
                let r = Box::from_raw(l.0 as *mut PageResult);
                if r.gen == a().gen && (r.page as usize) < a().pages.len() {
                    if let Some(rt) = a().rt.clone() {
                        let p = &mut a().pages[r.page as usize];
                        p.pending = false;
                        if !r.px.is_empty() {
                            if let Some(b) = make_bitmap(&rt, r.w, r.h, &r.px) {
                                p.bmp = Some(b);
                                p.rendered_w = r.width;
                                p.pw = r.w;
                                p.ph = r.h;
                                p.px = r.px;
                            }
                        }
                        invalidate();
                    }
                }
            }
            WM_PV_RECOGNITION => {
                recognition_result(*Box::from_raw(l.0 as *mut RecognitionResult));
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let d = wheel_delta(w_) / 120.0;
                let keys = loword(w_.0) as u32;
                let p = screen_to_client(h, l);
                if m == WM_MOUSEWHEEL && keys & 0x0008 != 0 {
                    set_zoom(zoom() * 1.15f32.powf(d), Some(p));
                } else if (p.x as f32 / sc()) < side_w() {
                    // a coluna rola sozinha
                    a().thumb_scroll = (a().thumb_scroll - d * 80.0).clamp(0.0, (a().thumb_total - view_size().1).max(0.0));
                    invalidate();
                } else if m == WM_MOUSEHWHEEL || keys & 0x0004 != 0 {
                    scroll(if m == WM_MOUSEHWHEEL { d * 60.0 } else { -d * 60.0 }, 0.0);
                } else {
                    scroll(0.0, -d * 80.0);
                }
            }
            WM_LBUTTONDOWN => {
                if a().editor.sampling_screen {
                    return LRESULT(0);
                }
                let s = sc();
                let (x, y) = (get_x_lparam(l) as f32 / s, get_y_lparam(l) as f32 / s);
                if let Some(id) = a().btns.iter().find(|b| hit(&b.r, x, y)).map(|b| b.id) {
                    action(id);
                    return LRESULT(0);
                }
                if x < side_w() && y > TOOLH {
                    if let Some(i) = a().thumb_hits.iter().find(|t| y >= t.1.top && y < t.1.bottom).map(|t| t.0) {
                        go_page(i);
                    }
                    return LRESULT(0);
                }
                if let Some((kind, arg, bounds)) = a().mbtns.iter().rev().find(|b| hit(&b.r, x, y)).map(|b| (b.kind, b.arg, b.r)) {
                    commit_text();
                    match kind {
                        0 => capture_editor::choose_tool(arg),
                        1 => extras::color_selected(arg as usize),
                        2 => revision::change(arg != 0),
                        4 => markup_tools(bounds, capture_edit()),
                        5 => sharing::drag_image(),
                        6 => sharing::copy_image(),
                        7 => capture_editor::color_menu(bounds),
                        8 => {},
                        9 => capture_editor::stroke_menu(bounds),
                        _ if capture_edit() => save_capture(),
                        _ if a().editor.project.is_some() => extras::save_project(false),
                        _ => set_markup(false),
                    }
                    invalidate();
                    return LRESULT(0);
                }
                if capture_edit() && y > a().tb + view_size().1 {
                    return LRESULT(0);
                }
                if a().markup && y > a().tb {
                    commit_text();
                    let Some((pg, at)) = page_at(x, y) else { return LRESULT(0) };
                    let tool = a().tool;
                    if tool == extras::TRANSLATE {
                        let selection = a().anns.iter().rposition(|an| {
                            an.page == pg && annotation_bounds(an).is_some_and(|bounds| hit(&bounds, at.x, at.y))
                        });
                        a().editor.selected = selection;
                        a().editor.selected_layer = if selection.is_none() {
                            a().editor.layers.iter().rposition(|layer| hit(&layer.bounds, at.x, at.y))
                        } else { None };
                        if selection.is_some() || a().editor.selected_layer.is_some() {
                            a().editor.moving = Some(at);
                            a().editor.move_recorded = false;
                            SetCapture(h);
                        }
                        invalidate();
                        return LRESULT(0);
                    }
                    if tool == extras::SAMPLE {
                        extras::sample(at);
                        a().tool = T_PEN;
                        invalidate();
                        return LRESULT(0);
                    }
                    if styles::is_text(tool) {
                        start_text(pg, at, x, y - 10.0, tool);
                        return LRESULT(0);
                    }
                    if tool == T_SIGN && !a().sign.is_empty() && !a().sign_capture {
                        // põe a assinatura guardada (180 unidades de largura)
                        let sw = 180.0 * if a().pdf { 1.0 } else { (a().pages[pg as usize].w / 900.0).max(1.0) };
                        revision::checkpoint(a());
                        for s_ in a().sign.clone() {
                            let pts = s_.iter().map(|q| pt(at.x + q.x * sw, at.y + q.y * sw - sw * 0.15)).collect();
                            a().anns.push(Ann { page: pg, tool: T_SIGN, col: COLORS[0], pts, text: String::new() });
                        }
                        invalidate();
                        return LRESULT(0);
                    }
                    if tool == T_SIGN && !a().sign_capture {
                        a().sign_capture = true;
                        a().sign_from = a().anns.len();
                    }
                    let c = if tool == T_SIGN {
                        COLORS[0]
                    } else if tool == T_HILITE && a().color == 0 {
                        COLORS[3]
                    } else {
                        extras::selected_color()
                    };
                    if tool == T_COUNTER {
                        let number = a().anns.iter().filter(|an| an.tool == T_COUNTER && an.page == pg)
                            .filter_map(|an| an.text.parse::<u32>().ok()).max().unwrap_or(0).saturating_add(1);
                        revision::checkpoint(a());
                        a().anns.push(Ann { page: pg, tool, col: c, pts: vec![at], text: number.to_string() });
                        invalidate();
                        return LRESULT(0);
                    }
                    let mut pts = vec![at];
                    if !matches!(tool, T_PEN | T_HILITE | T_SIGN) {
                        pts.push(at);
                    }
                    let text = if tool == T_HILITE && !a().pdf {
                        effects::highlight_width(&a().img_px, a().img_w, a().img_h, at.x as i32, at.y as i32).to_string()
                    } else if capture_edit() && (matches!(tool, T_PEN | T_RECT | T_OVAL | T_LINE) || styles::is_arrow(tool)) {
                        format!("stroke:{}", a().capture_stroke)
                    } else {
                        String::new()
                    };
                    a().cur = Ann { page: pg, tool, col: c, pts, text };
                    a().drawing = true;
                    SetCapture(h);
                    return LRESULT(0);
                }
                if y > a().tb {
                    a().drag = true;
                    a().drag_at = POINT { x: get_x_lparam(l), y: get_y_lparam(l) };
                    a().drag_sx = a().sx;
                    a().drag_sy = a().sy;
                    SetCapture(h);
                }
            }
            WM_MOUSEMOVE => {
                let s = sc();
                let (x, y) = (get_x_lparam(l) as f32 / s, get_y_lparam(l) as f32 / s);
                if let Some((index, previous)) = a().editor.selected.zip(a().editor.moving) {
                    if let Some(rect) = a().anns.get(index).and_then(|an| page_rect(an.page)) {
                        let z = zoom();
                        let now = pt((x - rect.left) / z, (y - rect.top) / z);
                        if !a().editor.move_recorded && now != previous {
                            revision::checkpoint(a());
                            a().editor.move_recorded = true;
                        }
                        for point in &mut a().anns[index].pts {
                            point.x += now.x - previous.x;
                            point.y += now.y - previous.y;
                        }
                        a().editor.moving = Some(now);
                        invalidate();
                    }
                    return LRESULT(0);
                }
                if let Some((index, previous)) = a().editor.selected_layer.zip(a().editor.moving) {
                    if let Some(rect) = page_rect(0) {
                        let z = zoom();
                        let now = pt((x - rect.left) / z, (y - rect.top) / z);
                        if !a().editor.move_recorded && now != previous {
                            revision::checkpoint(a());
                            a().editor.move_recorded = true;
                        }
                        a().editor.layers[index].move_by(now.x - previous.x, now.y - previous.y);
                        a().editor.moving = Some(now);
                        invalidate();
                    }
                    return LRESULT(0);
                }
                if a().drawing {
                    let z = zoom();
                    let pg = a().cur.page;
                    if let Some(r) = page_rect(pg) {
                        let (pw, ph) = (a().pages[pg as usize].w, a().pages[pg as usize].h);
                        let q = pt(((x - r.left) / z).clamp(0.0, pw), ((y - r.top) / z).clamp(0.0, ph));
                        let q = if a().cur.tool == T_CROP {
                            extras::crop_point(a().cur.pts[0], q, pw, ph, z)
                        } else { q };
                        let c = &mut a().cur;
                        if c.tool == T_HILITE && app2d::key_down(VK_SHIFT.0) {
                            c.pts.truncate(1);
                            c.pts.push(pt(q.x, c.pts[0].y));
                        } else if matches!(c.tool, T_PEN | T_HILITE | T_SIGN) {
                            c.pts.push(q);
                        } else {
                            *c.pts.last_mut().unwrap() = q;
                        }
                    }
                    invalidate();
                    return LRESULT(0);
                }
                if a().drag {
                    a().sx = a().drag_sx - (get_x_lparam(l) - a().drag_at.x) as f32 / s;
                    a().sy = a().drag_sy - (get_y_lparam(l) - a().drag_at.y) as f32 / s;
                    clamp_scroll();
                    invalidate();
                    return LRESULT(0);
                }
                let hv = a().btns.iter().rposition(|b| hit(&b.r, x, y)).map(|i| i as i32).unwrap_or(-1);
                let tool = a().mbtns.iter().find_map(|b| {
                    if !hit(&b.r, x, y) { return None; }
                    match b.kind {
                        0 => Some(b.arg),
                        5 => Some(T_DRAG_EXPORT),
                        _ => None,
                    }
                });
                if hv != a().hover_btn || tool != a().hover_tool {
                    a().hover_btn = hv;
                    a().hover_tool = tool;
                    invalidate();
                }
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            }
            WM_MOUSELEAVE => {
                if a().hover_btn >= 0 || a().hover_tool.is_some() {
                    a().hover_btn = -1;
                    a().hover_tool = None;
                    invalidate();
                }
            }
            WM_LBUTTONUP => {
                if std::mem::take(&mut a().editor.sampling_screen) {
                    let mut position = POINT::default();
                    if GetCursorPos(&mut position).is_ok() {
                        let screen = GetDC(None);
                        let color = GetPixel(screen, position.x, position.y);
                        ReleaseDC(None, screen);
                        extras::apply_sample(color);
                    }
                    let _ = ReleaseCapture();
                    invalidate();
                    return LRESULT(0);
                }
                if a().editor.moving.take().is_some() {
                    let _ = ReleaseCapture();
                    return LRESULT(0);
                }
                if a().drawing {
                    a().drawing = false;
                    let _ = ReleaseCapture();
                    let c = std::mem::take(&mut a().cur);
                    if c.tool == T_CROP {
                        if c.pts.len() >= 2 {
                            apply_crop(c.pts[0], *c.pts.last().unwrap());
                        }
                    } else if matches!(c.tool, T_OCR_AREA | T_QR_AREA) {
                        if let Some((p, q)) = c.pts.first().zip(c.pts.last()) {
                            let kind = if c.tool == T_OCR_AREA { recognition::Kind::Text } else { recognition::Kind::Qr };
                            recognize(kind, c.page as usize, Some((*p, *q)));
                        }
                    } else {
                        revision::checkpoint(a());
                        a().anns.push(c);
                    }
                    invalidate();
                    return LRESULT(0);
                }
                if a().drag {
                    a().drag = false;
                    let _ = ReleaseCapture();
                }
            }
            WM_CAPTURECHANGED => {
                a().editor.sampling_screen = false;
                a().editor.moving = None;
                a().drawing = false;
                a().drag = false;
            }
            WM_RBUTTONUP => {
                // assinatura: botão direito desenha outra
                if a().markup && a().tool == T_SIGN {
                    a().sign.clear();
                    a().sign_capture = false;
                    invalidate();
                }
            }
            WM_PV_TEXTO => {
                if !a().text.0.is_null() && GetFocus() != a().text {
                    commit_text();
                }
            }
            WM_LBUTTONDBLCLK => {
                if a().markup {
                    if let Some((index, page, at, text, style)) = a().editor.selected.and_then(|index| {
                        let an = a().anns.get(index).filter(|an| styles::is_text(an.tool))?;
                        Some((index, an.page, *an.pts.first()?, an.text.clone(), an.tool))
                    }) {
                        if let Some(bounds) = page_rect(page) {
                            let z = zoom();
                            start_text(page, at, bounds.left + at.x * z, bounds.top + at.y * z - 10.0, style);
                            if !a().text.is_invalid() {
                                a().text_replace = Some(index);
                                let value = wz(&text);
                                let _ = SetWindowTextW(a().text, pc(&value));
                                SendMessageW(a().text, EM_SETSEL, WPARAM(0), LPARAM(-1));
                            }
                        }
                    }
                    return LRESULT(0);
                }
                // duplo clique na página: alterna entre ajustar e tamanho real
                if get_y_lparam(l) as f32 / sc() <= a().tb || a().markup {
                    return LRESULT(0);
                }
                if a().fit {
                    set_zoom(1.0, Some(POINT { x: get_x_lparam(l), y: get_y_lparam(l) }));
                } else {
                    action(B_FIT);
                }
            }
            WM_SETCURSOR => {
                if a().editor.sampling_screen {
                    SetCursor(LoadCursorW(None, IDC_CROSS).unwrap_or_default());
                    return LRESULT(1);
                }
                if loword(l.0 as usize) == HTCLIENT {
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    let _ = ScreenToClient(h, &mut p);
                    let c = if p.y as f32 / sc() > a().tb && !a().pages.is_empty() {
                        if a().markup {
                            if styles::is_text(a().tool) {
                                IDC_IBEAM
                            } else {
                                IDC_CROSS
                            }
                        } else {
                            IDC_HAND
                        }
                    } else {
                        IDC_ARROW
                    };
                    SetCursor(LoadCursorW(None, c).unwrap_or_default());
                    return LRESULT(1);
                }
                return DefWindowProcW(h, m, w_, l);
            }
            WM_KEYDOWN => {
                let k = w_.0 as u16;
                if k == VK_ESCAPE.0 && std::mem::take(&mut a().editor.sampling_screen) {
                    let _ = ReleaseCapture();
                    invalidate();
                    return LRESULT(0);
                }
                if capture_edit() && k == VK_F10.0 && app2d::key_down(VK_SHIFT.0) {
                    action(capture_editor::B_MORE);
                    return LRESULT(0);
                }
                if k == VK_DELETE.0 {
                    if let Some(index) = a().editor.selected.take().filter(|&index| index < a().anns.len()) {
                        revision::checkpoint(a());
                        a().anns.remove(index);
                        invalidate();
                        return LRESULT(0);
                    }
                    if let Some(index) = a().editor.selected_layer.take().filter(|&index| index < a().editor.layers.len()) {
                        revision::checkpoint(a());
                        a().editor.layers.remove(index);
                        invalidate();
                        return LRESULT(0);
                    }
                }
                let (_, vh) = view_size();
                if app2d::key_down(VK_CONTROL.0) {
                    match k {
                        0x4F => open_dialog(),
                        0x43 => sharing::copy_image(),
                        0x53 if capture_edit() && !app2d::key_down(VK_SHIFT.0) => save_capture(),
                        0x53 if a().editor.project.is_some() && !app2d::key_down(VK_SHIFT.0) => extras::save_project(false),
                        0x53 => export(),
                        0x5A => revision::change(app2d::key_down(VK_SHIFT.0)),
                        0x59 => revision::change(true),
                        0x41 if app2d::key_down(VK_SHIFT.0) => set_markup(!a().markup),
                        0x57 => {
                            let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                        0x50 => action(B_PRINT),
                        0x52 => rotate_image(1),
                        0x4C => action(B_ROT),
                        _ if k == VK_OEM_PLUS.0 || k == VK_ADD.0 => action(B_IN),
                        _ if k == VK_OEM_MINUS.0 || k == VK_SUBTRACT.0 => action(B_OUT),
                        _ if k == 0x30 || k == VK_NUMPAD0.0 => set_zoom(1.0, None),
                        0x39 => action(B_FIT),
                        _ => {}
                    }
                    return LRESULT(0);
                }
                let pdf = a().pdf;
                match VIRTUAL_KEY(k) {
                    VK_LEFT => {
                        if pdf {
                            scroll(-60.0, 0.0)
                        } else {
                            neighbor(-1)
                        }
                    }
                    VK_RIGHT => {
                        if pdf {
                            scroll(60.0, 0.0)
                        } else {
                            neighbor(1)
                        }
                    }
                    VK_UP => scroll(0.0, -60.0),
                    VK_DOWN => scroll(0.0, 60.0),
                    VK_SPACE => scroll(0.0, if app2d::key_down(VK_SHIFT.0) { -vh * 0.9 } else { vh * 0.9 }),
                    VK_PRIOR => {
                        if pdf {
                            go_page(current_page() as i32 - 1)
                        } else {
                            scroll(0.0, -vh * 0.9)
                        }
                    }
                    VK_NEXT => {
                        if pdf {
                            go_page(current_page() as i32 + 1)
                        } else {
                            scroll(0.0, vh * 0.9)
                        }
                    }
                    VK_HOME => go_page(0),
                    VK_END => go_page(a().pages.len() as i32 - 1),
                    VK_ESCAPE => {
                        if !a().fit {
                            action(B_FIT)
                        }
                    }
                    _ => {}
                }
            }
            WM_DROPFILES => {
                let hd = HDROP(w_.0 as *mut c_void);
                let mut b = [0u16; 520];
                let n = DragQueryFileW(hd, 0, Some(&mut b));
                if n > 0 {
                    let file = from_w(&b[..n as usize]);
                    if a().markup && !a().pdf && !a().img_px.is_empty() && is_image(&file) {
                        if app2d::key_down(VK_SHIFT.0) {
                            extras::combine_file(Some(&file), true);
                        } else {
                            extras::insert_layer(Some(&file));
                        }
                    } else {
                        open(&file);
                    }
                }
                DragFinish(hd);
            }
            WM_CLOSE => {
                if confirm_edits() {
                    let _ = DestroyWindow(h);
                }
            }
            WM_DESTROY => {
                JANELA.store(0, Ordering::SeqCst);
                let (mx, cv) = fila();
                mx.lock().unwrap().quit = true;
                cv.notify_all();
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(h, m, w_, l),
        }
        LRESULT(0)
    }
}

fn fmt(fam: &str, size: f32, wt: DWRITE_FONT_WEIGHT, al: DWRITE_TEXT_ALIGNMENT, pa: DWRITE_PARAGRAPH_ALIGNMENT) -> IDWriteTextFormat {
    let f = cjk::format(dw(), fam, wt, DWRITE_FONT_STYLE_NORMAL, size, "").or_else(|| cjk::format(dw(), "Segoe UI", wt, DWRITE_FONT_STYLE_NORMAL, size, "")).expect("fonte");
    unsafe {
        let _ = f.SetTextAlignment(al);
        let _ = f.SetParagraphAlignment(pa);
        let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    }
    f
}

fn init_app(foto: Option<String>) {
    if !app2d::init() {
        std::process::exit(1);
    }
    let fam = ["SF Pro Text", "Inter"].into_iter().find(|f| app2d::has_font(f)).unwrap_or("Segoe UI");
    let (lead, cen) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER);
    let pc_ = DWRITE_PARAGRAPH_ALIGNMENT_CENTER;
    let tf_title = fmt(fam, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, lead, pc_);
    let tf_empty = fmt(fam, 14.0, DWRITE_FONT_WEIGHT_NORMAL, cen, pc_);
    unsafe {
        let _ = tf_empty.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
        if let Ok(e) = dw().CreateEllipsisTrimmingSign(&tf_title) {
            let t = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            let _ = tf_title.SetTrimming(&t, &e);
        }
    }
    let Ok(wic) = (unsafe { CoCreateInstance::<_, IWICImagingFactory>(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }) else { std::process::exit(1) };
    let round = unsafe {
        let sp = D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND, lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 10.0, ..Default::default() };
        d2d().CreateStrokeStyle(&sp, None).ok()
    };
    *A.get() = Some(App {
        hwnd: HWND::default(),
        rt: None,
        hrt: None,
        br: None,
        wic,
        foto,
        foto_bmp: None,
        foto_ticks: 0,
        tf_sub: fmt(fam, 11.0, DWRITE_FONT_WEIGHT_NORMAL, lead, pc_),
        tf_thumb: fmt(fam, 11.0, DWRITE_FONT_WEIGHT_NORMAL, cen, pc_),
        tf_icon: fmt(if app2d::has_font("Segoe Fluent Icons") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" }, 15.0, DWRITE_FONT_WEIGHT_NORMAL, cen, pc_),
        tf_title,
        tf_empty,
        round,
        unified: false,
        tb: TOOLH,
        pages: Vec::new(),
        path: String::new(),
        capture: None,
        error: String::new(),
        pdf: false,
        gen: 0,
        fit: true,
        zoom: 1.0,
        rot: 0,
        sx: 0.0,
        sy: 0.0,
        drag: false,
        drag_at: POINT::default(),
        drag_sx: 0.0,
        drag_sy: 0.0,
        hover_btn: -1,
        hover_tool: None,
        capture_stroke: 4,
        btns: Vec::new(),
        side: true,
        thumb_total: 0.0,
        thumb_scroll: 0.0,
        thumb_hits: Vec::new(),
        anns: Vec::new(),
        markup: false,
        drawing: false,
        dirty: false,
        recognition_pending: false,
        editor: extras::Editor::load(),
        tool: T_PEN,
        color: 1,
        cur: Ann::default(),
        img_px: Arc::default(),
        img_w: 0,
        img_h: 0,
        img_dpi: (96.0, 96.0),
        sign: Vec::new(),
        sign_capture: false,
        sign_from: 0,
        text: HWND::default(),
        text_old: 0,
        text_at: pt(0.0, 0.0),
        text_page: -1,
        text_style: T_TEXT,
        text_replace: None,
        text_font: HFONT::default(),
        mbtns: Vec::new(),
        list: Vec::new(),
    });
}

fn main() {
    if tem_arg("--capture-text") || tem_arg("--capture-qr") {
        analyze_capture(if tem_arg("--capture-qr") { recognition::Kind::Qr } else { recognition::Kind::Text });
        return;
    }
    let foto = arg_valor("--foto");
    init_app(foto.clone());
    unsafe {
        let hi: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hi,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(hi, PCWSTR(1 as *const u16)).unwrap_or_default(),
            lpszClassName: w!("PreVisualizacaoJanela"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        // tamanho: 70% x 80% da área de trabalho, no meio (no --foto, 1000 x 700)
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut c = POINT::default();
        let _ = GetCursorPos(&mut c);
        let monitor = MonitorFromPoint(c, MONITOR_DEFAULTTOPRIMARY);
        let _ = GetMonitorInfoW(monitor, &mut mi);
        let wk = mi.rcWork;
        let (ww, hh) = if foto.is_some() {
            (1000, 700)
        } else {
            let work_width = wk.right - wk.left;
            let mut width = 1400.min(work_width * 7 / 10);
            if tem_arg("--captura") {
                let (mut dx, mut dy) = (96, 96);
                let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
                width = width.max((620 * dx / 96) as i32).min(work_width);
            }
            (width, (wk.bottom - wk.top) * 8 / 10)
        };
        let mac = if foto.is_some() { false } else { barramac::ligar() };
        let titulo = wz(&tr("Pré-Visualização"));
        let estilo = if foto.is_some() { WS_POPUP } else { WS_OVERLAPPEDWINDOW };
        let Ok(h) = CreateWindowExW(WS_EX_ACCEPTFILES, w!("PreVisualizacaoJanela"), pc(&titulo), estilo, wk.left + (wk.right - wk.left - ww) / 2, wk.top + (wk.bottom - wk.top - hh) / 2, ww, hh, None, None, hi, None) else {
            std::process::exit(1)
        };
        a().hwnd = h;
        app2d::s().wnd = h;
        JANELA.store(h.0 as isize, Ordering::SeqCst);
        let dk = BOOL::from(dark());
        let _ = DwmSetWindowAttribute(h, DWMWINDOWATTRIBUTE(20), &dk as *const _ as *const c_void, 4);
        if (mac || foto.is_some()) && semaforo::aqua() {
            // macOS 27: barra unificada (a DLL só desenha os três botões)
            a().unified = true;
            if foto.is_none() {
                let _ = SetPropW(h, w!("WacOSBarraUnificada"), HANDLE(52 as *mut c_void));
                let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        std::thread::spawn(pdf_thread);
        if let Some(lista) = arg_valor("--lista") {
            load_list(&lista);
            let _ = std::fs::remove_file(&lista);
        }
        create_res();
        // o arquivo: o primeiro argumento que não é opção nem valor de opção
        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut arq = None;
        let mut i = 0;
        while i < args.len() {
            if matches!(args[i].as_str(), "--foto" | "--lista") {
                i += 2;
                continue;
            }
            if !args[i].starts_with("--") {
                arq = Some(args[i].clone());
                break;
            }
            i += 1;
        }
        match arq {
            Some(p) => {
                if tem_arg("--captura") && matches!(ext_of(&p).as_str(), "png" | "jpg" | "jpeg") {
                    a().capture = Some(CaptureFile { path: p.clone(), version: None });
                    a().color = 1;
                }
                open(&p);
            }
            None if foto.is_none() => {
                let _ = PostMessageW(h, WM_PV_ASK, WPARAM(0), LPARAM(0));
            }
            None => {}
        }
        if tem_arg("--captura") || tem_arg("--marcar") {
            set_markup(true);
        }
        if foto.is_none() {
            let _ = ShowWindow(h, SW_SHOWNORMAL);
            let _ = UpdateWindow(h);
        }
        if foto.is_some() {
            if tem_arg("--marcar") {
                // um exemplo de cada traço, para a foto
                if !a().pages.is_empty() {
                    let (pw, ph) = (a().pages[0].w, a().pages[0].h);
                    let r = |x: f32, y: f32| pt(pw * x, ph * y);
                    let ex = [(T_RECT, 1, vec![r(0.1, 0.1), r(0.45, 0.4)]), (T_OVAL, 5, vec![r(0.55, 0.15), r(0.9, 0.45)]), (T_ARROW, 4, vec![r(0.2, 0.8), r(0.6, 0.55)]), (T_PEN, 2, (0..40).map(|k| r(0.1 + k as f32 * 0.02, 0.7 + (k as f32 * 0.4).sin() * 0.05)).collect())];
                    for (t, c, pts) in ex {
                        a().anns.push(Ann { page: 0, tool: t, col: COLORS[c], pts, text: String::new() });
                    }
                    a().anns.push(Ann { page: 0, tool: T_TEXT, col: COLORS[0], pts: vec![r(0.55, 0.75)], text: "Rust".into() });
                    a().dirty = true;
                }
            }
            SetTimer(h, 7, 300, None);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cropped_markup_survives_saving_and_reopening_the_capture() {
        init_app(Some("test".to_string()));
        let folder = std::env::temp_dir().join(format!("wacos-preview-test-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("Screenshot fixture.png");
        let path_string = path.to_string_lossy().into_owned();
        let canvas = unsafe { a().wic.CreateBitmap(96, 72, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).unwrap() };
        let props = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: bitmap_props().pixelFormat, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
        let rt: ID2D1RenderTarget = unsafe { d2d().CreateWicBitmapRenderTarget(&canvas, &props).unwrap().cast().unwrap() };
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&col(0.0, 0.0, 0.0, 0.0)));
            let blue = brush(&rt, col(0.0, 0.0, 1.0, 1.0)).unwrap();
            rt.FillRectangle(&rf(20.0, 18.0, 78.0, 62.0), &blue);
            rt.EndDraw(None, None).unwrap();
        }
        encode(&canvas, &path_string, false, (144.0, 144.0)).unwrap();
        let original_created = std::fs::metadata(&path).unwrap().created().unwrap();
        a().rt = Some(rt);
        a().capture = Some(CaptureFile { path: path_string.clone(), version: None });
        open(&path_string);
        assert!(capture_edit());
        let other_editor = CaptureFile { path: path_string.clone(), version: a().capture.as_ref().unwrap().version.clone() };
        assert!(other_editor.is_current());
        a().anns.push(Ann { page: 0, tool: T_RECT, col: COLORS[1], pts: vec![pt(30.0, 25.0), pt(62.0, 48.0)], text: String::new() });
        a().anns.push(Ann { page: 0, tool: T_MASK, col: COLORS[0], pts: vec![pt(46.0, 35.0), pt(59.0, 43.0)], text: String::new() });
        a().editor.layers.push(project::Layer {
            width: 1, height: 1, bounds: rf(45.0, 35.0, 61.0, 44.0),
            pixels: vec![0, 255, 0, 255].into(), screen_bitmap: None,
        });
        apply_crop(pt(10.0, 10.0), pt(86.0, 66.0));
        assert!(a().dirty);
        revision::change(false);
        assert_eq!((a().img_w, a().img_h), (96, 72));
        assert!(!a().dirty);
        revision::change(true);
        assert_eq!((a().img_w, a().img_h), (76, 56));
        assert!(a().dirty);
        save_capture();
        assert!(!a().dirty);
        revision::change(false);
        assert!(a().dirty);
        revision::change(true);
        assert!(!a().dirty);
        assert!(!other_editor.is_current());
        assert_eq!(std::fs::metadata(&path).unwrap().created().unwrap(), original_created);
        open(&path_string);
        let (width, height) = (a().img_w, a().img_h);
        assert_eq!((width, height), (76, 56));
        let pixel = |x, y| {
            let i = ((y * width + x) * 4) as usize;
            &a().img_px[i..i + 4]
        };
        assert_eq!(pixel(0, 0), [0, 0, 0, 0]);
        assert_eq!(pixel(30, 20), [255, 0, 0, 255]);
        assert_eq!(pixel(41, 28), [0, 0, 0, 255]);
        assert_eq!(pixel(49, 30), [0, 255, 0, 255]);
        assert_eq!(pixel(20, 20), [48, 59, 255, 255]);
        assert!((a().img_dpi.0 - 144.0).abs() < 0.1);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        let jpeg = folder.join("Screenshot fixture.JPEG");
        let jpeg_path = jpeg.to_string_lossy().into_owned();
        let output = render_export(0, true).unwrap();
        encode_at_quality(&output, &jpeg_path, true, (144.0, 144.0), 95).unwrap();
        a().capture = Some(CaptureFile { path: jpeg_path.clone(), version: None });
        open(&jpeg_path);
        apply_crop(pt(2.0, 2.0), pt(68.0, 48.0));
        save_capture();
        assert!(!a().dirty);
        let bytes = std::fs::read(&jpeg).unwrap();
        assert_eq!(&bytes[..3], &[0xFF, 0xD8, 0xFF]);
        open(&jpeg_path);
        assert_eq!((a().img_w, a().img_h), (66, 46));
        assert!((a().img_dpi.0 - 144.0).abs() < 0.1);
        std::fs::remove_file(jpeg).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }
}
