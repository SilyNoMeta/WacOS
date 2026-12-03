use super::*;
use comum::windows::Win32::System::DataExchange::*;
use comum::windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use comum::windows::Win32::System::Ole::{
    OleInitialize, OleUninitialize, CF_DIBV5, DROPEFFECT_COPY, DROPEFFECT_NONE,
};

fn output_message(message: String) {
    message_box(&message, &tr("Pré-Visualização"), MB_OK | MB_ICONERROR);
}

pub fn copy_image() {
    commit_text();
    if a().pages.is_empty() {
        return;
    }
    let page = current_page();
    let result = (|| unsafe {
        let bitmap = render_export(page, false)?;
        let wic = &a().wic;
        let mut width = 0;
        let mut height = 0;
        bitmap.GetSize(&mut width, &mut height)?;
        let bytes = project::byte_count(width, height).ok_or_else(|| Error::from(E_INVALIDARG))?;
        let converter = wic.CreateFormatConverter()?;
        converter.Initialize(
            &bitmap,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;

        let size = std::mem::size_of::<BITMAPV5HEADER>();
        let memory = GlobalAlloc(GMEM_MOVEABLE, size + bytes)?;
        let data = GlobalLock(memory).cast::<u8>();
        if data.is_null() {
            let _ = GlobalFree(memory);
            return Err(Error::from(E_FAIL));
        }
        let header = BITMAPV5HEADER {
            bV5Size: size as u32,
            bV5Width: width as i32,
            bV5Height: -(height as i32),
            bV5Planes: 1,
            bV5BitCount: 32,
            bV5Compression: BI_BITFIELDS,
            bV5SizeImage: bytes as u32,
            bV5RedMask: 0x00FF0000,
            bV5GreenMask: 0x0000FF00,
            bV5BlueMask: 0x000000FF,
            bV5AlphaMask: 0xFF000000,
            bV5CSType: 0x73524742, // LCS_sRGB
            ..Default::default()
        };
        data.cast::<BITMAPV5HEADER>().write(header);
        let copied = converter.CopyPixels(
            std::ptr::null(),
            width * 4,
            std::slice::from_raw_parts_mut(data.add(size), bytes),
        );
        let _ = GlobalUnlock(memory);
        let mut transferred = false;
        if copied.is_ok() && OpenClipboard(a().hwnd).is_ok() {
            transferred = EmptyClipboard().is_ok()
                && SetClipboardData(CF_DIBV5.0 as u32, HANDLE(memory.0)).is_ok();
            let _ = CloseClipboard();
        }
        if transferred {
            Ok(())
        } else {
            let _ = GlobalFree(memory);
            Err(Error::from(E_FAIL))
        }
    })();
    if result.is_err() {
        output_message(capture_text(
            "Não foi possível copiar a imagem.",
            "Could not copy the image.",
            "Impossible de copier l’image.",
        ));
    }
}

fn temp_share() -> std::io::Result<std::path::PathBuf> {
    let dir = std::env::temp_dir().join("WacOSPreviewShare");
    std::fs::create_dir_all(&dir)?;
    if let Ok(files) = std::fs::read_dir(&dir) {
        for entry in files.flatten() {
            let name = entry.file_name();
            if name
                .to_str()
                .is_some_and(|name| name.starts_with("WacOS-Preview-") && name.ends_with(".png"))
                && entry
                    .metadata()
                    .ok()
                    .and_then(|meta| meta.modified().ok())
                    .and_then(|modified| modified.elapsed().ok())
                    .is_some_and(|age| age.as_secs() > 86_400)
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let stamp = std::time::UNIX_EPOCH
        .elapsed()
        .map_err(std::io::Error::other)?
        .as_nanos();
    let path = dir.join(format!("WacOS-Preview-{}-{stamp}.png", std::process::id()));
    std::fs::File::create_new(&path)?;
    Ok(path)
}

fn drag_payload() -> Result<(std::path::PathBuf, IDataObject)> {
    let image = render_export(current_page(), false)?;
    let path = temp_share()?;
    let name = path.to_string_lossy();
    let dpi = if a().pdf { (96.0, 96.0) } else { a().img_dpi };
    let data = encode(&image, &name, false, dpi).and_then(|_| unsafe {
        let wide = wz(&name);
        SHCreateItemFromParsingName::<_, _, IShellItem>(pc(&wide), None)
            .and_then(|item| item.BindToHandler::<_, IDataObject>(None, &BHID_DataObject))
    });
    match data {
        Ok(data) => Ok((path, data)),
        Err(error) => {
            let _ = std::fs::remove_file(path);
            Err(error)
        }
    }
}

pub fn drag_image() {
    commit_text();
    if a().pages.is_empty() {
        return;
    }
    let operation = || unsafe {
        OleInitialize(None)?;
        let payload = drag_payload();
        let result = payload.and_then(|(path, data)| {
            let outcome = SHDoDragDrop(a().hwnd, &data, None, DROPEFFECT_COPY);
            if outcome.as_ref().is_err()
                || outcome
                    .as_ref()
                    .is_ok_and(|&effect| effect == DROPEFFECT_NONE)
            {
                let _ = std::fs::remove_file(path);
            }
            outcome.map(|_| ())
        });
        OleUninitialize();
        result
    };
    if operation().is_err() {
        output_message(capture_text(
            "Não foi possível arrastar a imagem.",
            "Could not drag the image.",
            "Impossible de glisser l’image.",
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use comum::windows::Win32::System::Ole::{
        IDropTarget, IDropTarget_Impl, ReleaseStgMedium, CF_HDROP, DROPEFFECT,
    };
    use comum::windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    #[implement(IDropTarget)]
    struct TestTarget {
        received: Rc<RefCell<Vec<PathBuf>>>,
    }

    impl IDropTarget_Impl for TestTarget_Impl {
        fn DragEnter(
            &self,
            _: Option<&IDataObject>,
            _: MODIFIERKEYS_FLAGS,
            _: &POINTL,
            effect: *mut DROPEFFECT,
        ) -> Result<()> {
            unsafe {
                *effect = DROPEFFECT_COPY;
            }
            Ok(())
        }
        fn DragOver(
            &self,
            _: MODIFIERKEYS_FLAGS,
            _: &POINTL,
            effect: *mut DROPEFFECT,
        ) -> Result<()> {
            unsafe {
                *effect = DROPEFFECT_COPY;
            }
            Ok(())
        }
        fn DragLeave(&self) -> Result<()> {
            Ok(())
        }
        fn Drop(
            &self,
            data: Option<&IDataObject>,
            _: MODIFIERKEYS_FLAGS,
            _: &POINTL,
            effect: *mut DROPEFFECT,
        ) -> Result<()> {
            let ft = FORMATETC {
                cfFormat: CF_HDROP.0,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };
            unsafe {
                *effect = DROPEFFECT_NONE;
                let mut medium = data.ok_or_else(|| Error::from(E_POINTER))?.GetData(&ft)?;
                let memory = medium.u.hGlobal;
                let data = GlobalLock(memory);
                if !data.is_null() {
                    let drop = HDROP(data);
                    for i in 0..DragQueryFileW(drop, 0xFFFFFFFF, None) {
                        let len = DragQueryFileW(drop, i, None);
                        let mut text = vec![0; len as usize + 1];
                        let written = DragQueryFileW(drop, i, Some(&mut text));
                        self.received
                            .borrow_mut()
                            .push(PathBuf::from(from_w(&text[..written as usize])));
                    }
                    let _ = GlobalUnlock(memory);
                }
                ReleaseStgMedium(&mut medium);
                *effect = if self.received.borrow().is_empty() {
                    DROPEFFECT_NONE
                } else {
                    DROPEFFECT_COPY
                };
            }
            Ok(())
        }
    }

    #[test]
    #[ignore = "exercises the native Shell data object and a private in-process OLE drop target"]
    fn native_editor_drag_payload_delivers_only_a_flattened_png_to_local_ole_target() {
        init_app(None);
        unsafe {
            OleInitialize(None).unwrap();
            a().img_w = 96;
            a().img_h = 64;
            a().img_dpi = (96.0, 96.0);
            a().path = "synthetic input image.png".into();
            a().img_px = Arc::new([0, 170, 230, 255].repeat(96 * 64));
            a().pages.push(Page {
                w: 96.0,
                h: 64.0,
                ..Default::default()
            });
            a().anns.push(Ann {
                page: 0,
                tool: T_MASK,
                col: COLORS[0],
                pts: vec![pt(16.0, 16.0), pt(48.0, 48.0)],
                text: String::new(),
            });
            let received = Rc::new(RefCell::new(Vec::new()));
            let target: IDropTarget = TestTarget {
                received: received.clone(),
            }
            .into();
            let (path, data) = drag_payload().unwrap();
            let mut effect = DROPEFFECT_COPY;
            target
                .Drop(&data, MODIFIERKEYS_FLAGS(0), POINTL::default(), &mut effect)
                .unwrap();
            drop(data);
            drop(target);
            assert_eq!(effect, DROPEFFECT_COPY);
            assert_eq!(received.borrow().as_slice(), [path.clone()]);
            assert_eq!(path.extension().unwrap(), "png");
            assert!(path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("WacOS-Preview-"));
            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
            let mut pos = 8;
            while pos + 12 <= bytes.len() {
                let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
                assert!(!matches!(
                    &bytes[pos + 4..pos + 8],
                    b"tEXt" | b"iTXt" | b"zTXt" | b"eXIf"
                ));
                pos += len + 12;
            }
            let wide = wz(&path.to_string_lossy());
            let stream = SHCreateStreamOnFileEx(
                pc(&wide),
                (STGM_READ | STGM_SHARE_DENY_NONE).0,
                0,
                FALSE,
                None,
            )
            .unwrap();
            let decoded = decode_stream(&a().wic, &stream).unwrap();
            drop(stream);
            std::fs::remove_file(path).unwrap();
            OleUninitialize();
            let pixel = |x: usize, y: usize| {
                let at = (y * 96 + x) * 4;
                &decoded.pixels[at..at + 4]
            };
            assert_eq!((decoded.width, decoded.height), (96, 64));
            assert_eq!(pixel(24, 24), [0, 0, 0, 255]);
            assert_eq!(pixel(60, 28), [0, 170, 230, 255]);
        }
    }
}
