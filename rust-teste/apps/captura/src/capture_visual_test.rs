use super::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};

unsafe fn pump_until(ready: impl Fn() -> bool, minimum: Duration) {
    let start = Instant::now();
    loop {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            if !hotkey_ui::handle_message(&msg) {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if start.elapsed() >= minimum && ready() {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "visual fixture timed out"
        );
        std::thread::sleep(Duration::from_millis(12));
    }
}

#[test]
#[ignore = "opens a gallery and shortcut editor with only generated fixtures"]
fn capture_surfaces_in_both_themes_with_scaled_geometry() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = OleInitialize(None);
        assert!(app2d::init());
        idioma::set(idioma::FR);
        let wic = CoCreateInstance::<_, IWICImagingFactory>(
            &CLSID_WICImagingFactory,
            None,
            CLSCTX_INPROC_SERVER,
        )
        .unwrap();
        *A.get() = Some(App {
            wic,
            family: app2d::family(),
            fonts: Vec::new(),
            cfg: Cfg::default(),
            msg: HWND::default(),
            wm_captura: 0,
            ov: Vec::new(),
            s: Sess::default(),
            cross: HCURSOR::default(),
            camera: HCURSOR::default(),
            cursor_sc: 0.0,
            count: None,
            recording: None,
            exit_after_recording: false,
            thumb: None,
            thumbnail_copies: None,
            foto: true,
        });

        let dir =
            std::env::temp_dir().join(format!("wacos-capture-surface-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let output = PathBuf::from(
            std::env::var_os("WACOS_CAPTURE_VISUAL_OUTPUT")
                .unwrap_or_else(|| dir.clone().into_os_string()),
        );
        let mut synthetic = Img {
            w: 400,
            h: 225,
            px: vec![0; 400 * 225 * 4],
            alpha: false,
        };
        for (index, name) in [
            "Mire de capture du bureau.png",
            "Composition vectorielle.png",
            "Exemple de capture annotée.png",
        ]
        .iter()
        .enumerate()
        {
            for (p, pixel) in synthetic.px.chunks_exact_mut(4).enumerate() {
                let (x, y) = (p % 400, p / 400);
                let color = match (index, x, y) {
                    (_, 15..=380, 15..=26) => [245, 247, 252, 255],
                    (_, 24..=100, 42..=199) => [211, 210, 230, 255],
                    (0, 120..=374, 42..=188) => [194, 119 + (x / 8) as u8, 77, 255],
                    (1, 120..=374, 42..=188) => [154, 145 + (y / 5) as u8, 102, 255],
                    (2, 120..=374, 42..=188) => [160, 122, 105 + (x / 4) as u8, 255],
                    _ => [240, 240, 242, 255],
                };
                pixel.copy_from_slice(&color);
            }
            assert!(save_png(&synthetic, 96.0, dir.join(name).to_str().unwrap()));
        }
        let source = dir.join("Enregistrement de la mire.mp4");
        let video_fixture = synthetic.px.clone();
        std::thread::spawn(move || {
            use recording::{Encoder, MediaFoundation};
            let _mf = MediaFoundation::start().unwrap();
            let mut writer = Encoder::with_fps(&source, 400, 224, false, 24).unwrap();
            for index in 0..48 {
                writer
                    .write(&video_fixture[..400 * 224 * 4], index * 10_000_000 / 24)
                    .unwrap();
            }
            writer.finish().unwrap();
        })
        .join()
        .unwrap();
        hotkeys::visual_fixture();
        let capture = |hwnd, name: &str| {
            let frame = wgc_capture(hwnd, efb_of(hwnd), None).expect("capture test window");
            println!("{name}: {}x{}", frame.w, frame.h);
            assert!(save_png(&frame, 96.0, output.join(name).to_str().unwrap()));
        };
        let themes = [
            (false, 1.0, "clair"),
            (true, 1.0, "sombre"),
            (false, 2.0, "clair-200"),
            (true, 2.0, "sombre-200"),
        ];
        for (dark, scale, theme) in themes {
            let gallery = history::show_fixture(dark, dir.clone(), scale, None);
            let _ = SetWindowPos(
                gallery,
                None,
                20,
                25,
                (920.0 * scale) as i32,
                (320.0 * scale) as i32,
                SWP_NOZORDER,
            );
            pump_until(history::fixture_ready, Duration::from_millis(450));
            capture(gallery, &format!("capture-historique-{theme}.png"));
            let _ = SendMessageW(gallery, WM_KEYDOWN, WPARAM(b'G' as usize), LPARAM(0));
            pump_until(|| true, Duration::from_millis(250));
            if dark && scale == 2.0 {
                capture(gallery, "capture-historique-liste-sombre-200.png");
            }
            history::close();
        }
        let monitor = monitors()
            .into_iter()
            .find(|monitor| monitor.primary)
            .unwrap();
        let anchor = POINT {
            x: monitor.work.right - (90.0 * monitor.sc) as i32,
            y: monitor.work.top,
        };
        for dark in [false, true] {
            let popup = history::show_fixture(dark, dir.clone(), monitor.sc, Some(anchor));
            let style = GetWindowLongW(popup, GWL_STYLE) as u32;
            assert_ne!(style & WS_POPUP.0, 0);
            assert_eq!(style & WS_CAPTION.0, 0);
            let mut bounds = RECT::default();
            GetWindowRect(popup, &mut bounds).unwrap();
            assert!(bounds.top > anchor.y && bounds.right <= monitor.work.right);
            pump_until(history::fixture_ready, Duration::from_millis(450));
            assert_eq!(history::fixture_selection(), Some(0));
            let _ = SendMessageW(
                popup,
                WM_MOUSEWHEEL,
                WPARAM(((-120i16 as u16) as usize) << 16),
                LPARAM(0),
            );
            pump_until(
                || history::fixture_selection() == Some(1),
                Duration::from_millis(280),
            );
            capture(
                popup,
                if dark {
                    "historique-rapide-sombre.png"
                } else {
                    "historique-rapide-clair.png"
                },
            );
            let _ = SendMessageW(popup, WM_ACTIVATE, WPARAM(WA_INACTIVE as usize), LPARAM(0));
            pump_until(|| !IsWindow(popup).as_bool(), Duration::from_millis(0));
        }
        for (dark, scale, theme) in themes {
            let shortcuts = hotkey_ui::show_fixture(dark, scale);
            pump_until(|| true, Duration::from_millis(350));
            capture(shortcuts, &format!("capture-raccourcis-{theme}.png"));
            let _ = DestroyWindow(shortcuts);
        }
        if let Some(monitor) = monitors().first() {
            show_preview(
                &synthetic,
                dir.join("Mire de capture du bureau.png").to_str().unwrap(),
                monitor,
                0,
            );
            pump_until(|| true, Duration::from_millis(450));
            let thumb = a().thumb.as_ref().unwrap();
            let position = |slot: usize| {
                let x = thumb.margin + thumb.card_width * (slot as f32 + 0.5) / 3.0;
                let y = thumb.margin + thumb.img_h + 2.0 * thumb.inset + thumb.footer / 2.0;
                LPARAM((x as isize & 0xFFFF) | ((y as isize & 0xFFFF) << 16))
            };
            assert_eq!(thumb_action_at(thumb, position(0)), Some(1));
            assert_eq!(thumb_action_at(thumb, position(1)), Some(4));
            assert_eq!(thumb_action_at(thumb, position(2)), Some(5));
            capture(thumb.l.h, "capture-miniature.png");
            destroy_thumb();
        }
        hotkeys::shutdown();
        let test_files = std::fs::read_dir(&dir).unwrap();
        for entry in test_files.flatten() {
            let path = entry.path();
            if path != dir && output != dir {
                std::fs::remove_file(path).unwrap();
            }
        }
        if output != dir {
            std::fs::remove_dir(dir).unwrap();
        }
        *A.get() = None;
        comum::capture_paint::release_resources();
        OleUninitialize();
    }
}
