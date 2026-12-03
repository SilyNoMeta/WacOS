use super::*;

/// A small owner-modal numeric form used for precise image and canvas sizes.
pub fn numbers(title: &str, fields: &[(&str, u32)], owner: HWND) -> Option<Vec<u32>> {
    if fields.is_empty() {
        return None;
    }
    struct Form {
        finished: bool,
        inputs: Vec<HWND>,
        result: Option<Vec<u32>>,
    }

    unsafe extern "system" fn procedure(
        hwnd: HWND,
        message: u32,
        wp: WPARAM,
        lp: LPARAM,
    ) -> LRESULT {
        if message == WM_NCCREATE {
            let create = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Form;
        if !state.is_null() {
            if message == WM_CLOSE || (message == WM_COMMAND && wp.0 & 0xFFFF == 2) {
                (*state).finished = true;
                return LRESULT(0);
            }
            if message == WM_COMMAND && wp.0 & 0xFFFF == 1 {
                let values = (*state)
                    .inputs
                    .iter()
                    .map(|&field| {
                        let mut text = [0; 24];
                        let len = GetWindowTextW(field, &mut text);
                        String::from_utf16_lossy(&text[..len as usize])
                            .trim()
                            .parse::<u32>()
                            .ok()
                    })
                    .collect::<Option<Vec<_>>>();
                if let Some(values) = values {
                    (*state).result = Some(values);
                    (*state).finished = true;
                } else {
                    let error = wz(&capture_text(
                        "Digite números inteiros.",
                        "Enter whole numbers.",
                        "Saisissez des nombres entiers.",
                    ));
                    MessageBoxW(hwnd, pc(&error), w!("WacOS"), MB_OK | MB_ICONWARNING);
                }
                return LRESULT(0);
            }
        }
        DefWindowProcW(hwnd, message, wp, lp)
    }

    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        let class = w!("WacOSPreviewNumericForm");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: class,
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as *mut c_void),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let mut state = Form {
            finished: false,
            inputs: Vec::new(),
            result: None,
        };
        let px = |n: i32| (n as f32 * sc()).round() as i32;
        let width = px(340);
        let height = px(85 + fields.len() as i32 * 38);
        let mut rect = RECT::default();
        GetWindowRect(owner, &mut rect).ok()?;
        let title = wz(title);
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT,
            class,
            pc(&title),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            (rect.left + rect.right - width) / 2,
            (rect.top + rect.bottom - height) / 2,
            width,
            height,
            owner,
            None,
            instance,
            Some((&mut state as *mut Form).cast()),
        )
        .ok()?;
        let child = |class, text: &str, style, rect: RECT, id| {
            let text = wz(text);
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                pc(&text),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                px(rect.left),
                px(rect.top),
                px(rect.right),
                px(rect.bottom),
                hwnd,
                HMENU(id as usize as *mut c_void),
                instance,
                None,
            )
            .ok()
        };
        let font = GetStockObject(DEFAULT_GUI_FONT);
        for (index, &(label, value)) in fields.iter().enumerate() {
            let y = 16 + index as i32 * 38;
            let controls = [
                (
                    w!("STATIC"),
                    label.to_owned(),
                    0,
                    RECT {
                        left: 18,
                        top: y + 3,
                        right: 180,
                        bottom: 23,
                    },
                    0,
                ),
                (
                    w!("EDIT"),
                    value.to_string(),
                    (WS_BORDER | WS_TABSTOP).0 | (ES_NUMBER | ES_AUTOHSCROLL) as u32,
                    RECT {
                        left: 204,
                        top: y,
                        right: 105,
                        bottom: 25,
                    },
                    10 + index as i32,
                ),
            ];
            for (class, text, style, bounds, id) in controls {
                if let Some(control) = child(class, &text, style, bounds, id) {
                    SendMessageW(control, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(0));
                    if id > 0 {
                        state.inputs.push(control);
                    }
                }
            }
        }
        let y = 15 + fields.len() as i32 * 38;
        for (id, x, label, style) in [
            (
                2,
                124,
                capture_text("Cancelar", "Cancel", "Annuler"),
                BS_PUSHBUTTON,
            ),
            (
                1,
                222,
                capture_text("Aplicar", "Apply", "Appliquer"),
                BS_DEFPUSHBUTTON,
            ),
        ] {
            if let Some(control) = child(
                w!("BUTTON"),
                &label,
                WS_TABSTOP.0 | style as u32,
                RECT {
                    left: x,
                    top: y,
                    right: 86,
                    bottom: 27,
                },
                id,
            ) {
                SendMessageW(control, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(0));
            }
        }
        if state.inputs.len() != fields.len() {
            let _ = DestroyWindow(hwnd);
            return None;
        }
        let _ = EnableWindow(owner, false);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetFocus(state.inputs[0]);
        SendMessageW(state.inputs[0], EM_SETSEL, WPARAM(0), LPARAM(-1));
        let mut message = MSG::default();
        while !state.finished {
            let status = GetMessageW(&mut message, None, 0, 0).0;
            if status <= 0 {
                if status == 0 {
                    PostQuitMessage(message.wParam.0 as i32);
                }
                break;
            }
            if message.message == WM_KEYDOWN && message.wParam.0 == VK_ESCAPE.0 as usize {
                SendMessageW(hwnd, WM_COMMAND, WPARAM(2), LPARAM(0));
            } else if message.message == WM_KEYDOWN && message.wParam.0 == VK_RETURN.0 as usize {
                SendMessageW(hwnd, WM_COMMAND, WPARAM(1), LPARAM(0));
            } else if !IsDialogMessageW(hwnd, &message).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        let _ = EnableWindow(owner, true);
        let _ = DestroyWindow(hwnd);
        let _ = SetForegroundWindow(owner);
        state.result
    }
}
