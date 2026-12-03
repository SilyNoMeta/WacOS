use super::*;
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;

pub(super) const CLASS: PCWSTR = w!("WacOSStudioFilmstrip");

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Drag {
    Start,
    End,
    Playhead,
}

pub(super) fn clock(seconds: f64) -> String {
    let seconds = seconds.max(0.0).floor() as u64;
    let (minutes, seconds) = (seconds / 60, seconds % 60);
    format!("{minutes}:{seconds:02}")
}

fn bounds(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut r);
    }
    r
}

fn scale(hwnd: HWND, value: i32) -> i32 {
    value * unsafe { GetDpiForWindow(hwnd).max(96) } as i32 / 96
}

fn left_right(hwnd: HWND) -> (i32, i32) {
    (
        scale(hwnd, 13),
        (bounds(hwnd).right - scale(hwnd, 13)).max(scale(hwnd, 13) + 1),
    )
}

fn range(parent: HWND, duration: f64) -> (f64, f64) {
    let start = read_seconds(parent, START)
        .unwrap_or(0.0)
        .clamp(0.0, duration);
    let end = read_seconds(parent, END)
        .unwrap_or(duration)
        .clamp(start, duration);
    (start, end)
}

pub(super) unsafe extern "system" fn proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND | WM_GETDLGCODE => {
            return LRESULT(if msg == WM_GETDLGCODE {
                DLGC_WANTARROWS as isize
            } else {
                1
            })
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            let _ = InvalidateRect(hwnd, None, false);
        }
        WM_LBUTTONDOWN => {
            let _ = SetFocus(hwnd);
            let player = player();
            if let (Ok(parent), Some(player)) = (GetParent(hwnd), player) {
                let duration = STUDIO.with_borrow(|slot| slot.as_ref().map_or(0.0, |s| s.duration));
                if duration <= 0.0 {
                    return LRESULT(0);
                }
                let (left, right) = left_right(hwnd);
                let x = comum::get_x_lparam(lparam);
                let y = comum::get_y_lparam(lparam);
                let (start, end) = range(parent, duration);
                let from = left + (start / duration * f64::from(right - left)).round() as i32;
                let to = left + (end / duration * f64::from(right - left)).round() as i32;
                let near = scale(hwnd, 10);
                let mode = if (scale(hwnd, 30)..=scale(hwnd, 80)).contains(&y)
                    && (x - from).abs() <= near
                {
                    Drag::Start
                } else if (scale(hwnd, 30)..=scale(hwnd, 80)).contains(&y) && (x - to).abs() <= near
                {
                    Drag::End
                } else {
                    Drag::Playhead
                };
                STUDIO.with_borrow_mut(|slot| {
                    if let Some(s) = slot.as_mut() {
                        s.drag = Some(mode);
                        s.pending_jump = None;
                    }
                });
                let _ = player.Pause();
                SetCapture(hwnd);
                if mode == Drag::Playhead {
                    apply(parent, &player, mode, time_at(hwnd, x, duration), duration);
                }
            }
        }
        WM_MOUSEMOVE | WM_LBUTTONUP => {
            let drag = STUDIO.with_borrow(|slot| {
                slot.as_ref()
                    .and_then(|s| s.drag.map(|drag| (drag, s.duration)))
            });
            if let (Some((drag, duration)), Ok(parent), Some(player)) =
                (drag, GetParent(hwnd), player())
            {
                apply(
                    parent,
                    &player,
                    drag,
                    time_at(hwnd, comum::get_x_lparam(lparam), duration),
                    duration,
                );
                if msg == WM_LBUTTONUP {
                    let _ = ReleaseCapture();
                }
            }
        }
        WM_CAPTURECHANGED => STUDIO.with_borrow_mut(|slot| {
            if let Some(s) = slot.as_mut() {
                s.drag = None;
            }
        }),
        WM_KEYDOWN if matches!(wparam.0 as u16, 0x25 | 0x27) => {
            if let (Ok(parent), Some(player)) = (GetParent(hwnd), player()) {
                let (duration, at) = STUDIO.with_borrow(|slot| {
                    slot.as_ref()
                        .map(|s| (s.duration, s.playhead))
                        .unwrap_or_default()
                });
                if duration > 0.0 {
                    let (start, end) = range(parent, duration);
                    let (mode, at) = if GetKeyState(VK_SHIFT.0 as i32) < 0 {
                        (Drag::Start, start)
                    } else if GetKeyState(VK_CONTROL.0 as i32) < 0 {
                        (Drag::End, end)
                    } else {
                        (Drag::Playhead, at)
                    };
                    let delta = if wparam.0 as u16 == VK_LEFT.0 {
                        -0.10
                    } else {
                        0.10
                    };
                    let _ = player.Pause();
                    apply(parent, &player, mode, at + delta, duration);
                }
            }
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    LRESULT(0)
}

fn time_at(hwnd: HWND, x: i32, duration: f64) -> f64 {
    let (left, right) = left_right(hwnd);
    (f64::from(x.clamp(left, right) - left) / f64::from(right - left)) * duration
}

fn apply(parent: HWND, player: &IMFPMediaPlayer, mode: Drag, target: f64, duration: f64) {
    let (start, end) = range(parent, duration);
    let min_span = 0.02f64.min(duration);
    let target = target.clamp(0.0, duration);
    let at = match mode {
        Drag::Start => {
            let at = target.min((end - min_span).max(0.0));
            set_text(control(parent, START), &seconds_label(at));
            read_seconds(parent, START).unwrap_or(at)
        }
        Drag::End => {
            let at = target.max(start + min_span).min(duration);
            set_text(control(parent, END), &seconds_label(at));
            read_seconds(parent, END).unwrap_or(at)
        }
        Drag::Playhead => target,
    };
    STUDIO.with_borrow_mut(|slot| {
        if let Some(s) = slot.as_mut() {
            s.pending_jump = None;
            s.playhead = at;
        }
    });
    seek(player, at);
    request_preview(parent, at);
    unsafe {
        let _ = InvalidateRect(control(parent, FILMSTRIP), None, false);
    }
}

unsafe fn rect(dc: HDC, area: RECT, color: COLORREF) {
    let brush = CreateSolidBrush(color);
    FillRect(dc, &area, brush);
    let _ = DeleteObject(brush);
}

fn area(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

unsafe fn line(dc: HDC, x: i32, y: i32, xx: i32, yy: i32) {
    let _ = MoveToEx(dc, x, y, None);
    let _ = LineTo(dc, xx, yy);
}

unsafe fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let dc = BeginPaint(hwnd, &mut ps);
    let r = bounds(hwnd);
    if r.right <= 0 || r.bottom <= 0 {
        let _ = EndPaint(hwnd, &ps);
        return;
    }
    let mem = CreateCompatibleDC(dc);
    let bmp = CreateCompatibleBitmap(dc, r.right, r.bottom);
    let old = SelectObject(mem, bmp);
    if let Ok(parent) = GetParent(hwnd) {
        STUDIO.with_borrow(|slot| {
            let Some(s) = slot.as_ref() else { return };
            let (start, end) = range(parent, s.duration);
            let px = |n| scale(hwnd, n);
            let (left, right) = left_right(hwnd);
            let width = right - left;
            let surface = if s.dark {
                COLORREF(0x00232225)
            } else {
                COLORREF(0x00ecebf0)
            };
            let track = if s.dark {
                COLORREF(0x00312d33)
            } else {
                COLORREF(0x00dad9df)
            };
            let text = if s.dark {
                COLORREF(0x00e3e1e9)
            } else {
                COLORREF(0x00434048)
            };
            let trim = if s.dark {
                COLORREF(0x003fdbff)
            } else {
                COLORREF(0x000782a0)
            };
            let place = |at: f64| {
                left + (f64::from(width) * at / s.duration.max(f64::EPSILON)).round() as i32
            };
            rect(mem, r, surface);
            let (film_y, film_bottom) = (px(32), px(76));
            rect(mem, area(left, film_y, right, film_bottom), track);
            for (index, image) in s.filmstrip.iter().enumerate() {
                let x = left + width * index as i32 / s.filmstrip.len() as i32;
                let next = left + width * (index + 1) as i32 / s.filmstrip.len() as i32;
                let slot = area(x, film_y + 2, next - 1, film_bottom - 2);
                // Fill each narrow cell while keeping the source aspect ratio.
                let saved = SaveDC(mem);
                let _ = IntersectClipRect(mem, slot.left, slot.top, slot.right, slot.bottom);
                let h = slot.bottom - slot.top;
                let w = (h * image.width as i32 / image.height as i32).max(slot.right - slot.left);
                let h = (w * image.height as i32 / image.width as i32).max(h);
                let x = (slot.left + slot.right - w) / 2;
                let y = (slot.top + slot.bottom - h) / 2;
                draw_frame(mem, area(x, y, x + w, y + h), image);
                let _ = RestoreDC(mem, saved);
            }
            SelectObject(mem, s.font);
            SetBkMode(mem, TRANSPARENT);
            SetTextColor(mem, text);
            let pen = CreatePen(PS_SOLID, 1, text);
            let pen_old = SelectObject(mem, pen);
            if s.duration > 0.0 {
                for tick in 0..=40 {
                    let x = left + width * tick / 40;
                    let mark = tick % 5 == 0;
                    line(mem, x, px(if mark { 22 } else { 26 }), x, px(30));
                    if mark {
                        let seconds = s.duration * f64::from(tick) / 40.0;
                        let time = if s.duration < 8.0 {
                            seconds_label(seconds)
                        } else {
                            clock(seconds)
                        };
                        let mut label = wz(&time);
                        let mut label_area = area(
                            (x - px(19)).clamp(0, (r.right - px(38)).max(0)),
                            px(3),
                            (x + px(19)).min(r.right),
                            px(20),
                        );
                        DrawTextW(
                            mem,
                            &mut label,
                            &mut label_area,
                            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
                        );
                    }
                }
            }
            SelectObject(mem, pen_old);
            let _ = DeleteObject(pen);
            let audio = area(left, px(82), right, px(105));
            rect(
                mem,
                audio,
                if s.dark {
                    COLORREF(0x004c3450)
                } else {
                    COLORREF(0x00eadcef)
                },
            );
            if s.waveform.is_empty() {
                let mut label = wz(&if s.timeline_loading {
                    t(
                        "Analisando áudio…",
                        "Analyzing audio…",
                        "Analyse de l’audio…",
                    )
                } else {
                    t("Sem faixa de áudio", "No audio track", "Aucune piste audio")
                });
                let mut audio = audio;
                DrawTextW(
                    mem,
                    &mut label,
                    &mut audio,
                    DT_CENTER | DT_SINGLELINE | DT_VCENTER,
                );
            } else {
                let wave = if s.dark {
                    COLORREF(0x00f49cc8)
                } else {
                    COLORREF(0x00843292)
                };
                let pen = CreatePen(PS_SOLID, 1, wave);
                let previous = SelectObject(mem, pen);
                let center = (audio.top + audio.bottom) / 2;
                for x in left..right {
                    let i = (x - left) as usize * s.waveform.len() / width as usize;
                    let peak = s.waveform[i].sqrt();
                    let height =
                        (peak * ((audio.bottom - audio.top) / 2 - 2) as f32).round() as i32;
                    line(mem, x, center - height, x, center + height + 1);
                }
                SelectObject(mem, previous);
                let _ = DeleteObject(pen);
            }
            if s.duration > 0.0 {
                let (from, to) = (place(start), place(end));
                for cut in &s.cuts {
                    let a = place((cut.start as f64 / TICKS as f64).clamp(0.0, s.duration));
                    let b = place((cut.end as f64 / TICKS as f64).clamp(0.0, s.duration));
                    rect(mem, area(a, film_y, b, audio.bottom), surface);
                }
                let edge = px(2).max(1);
                let handle = px(8);
                rect(mem, area(from, film_y, to, film_y + edge), trim);
                rect(mem, area(from, film_bottom - edge, to, film_bottom), trim);
                for x in [from, to] {
                    let x = (x - handle / 2).clamp(left, (right - handle).max(left));
                    rect(mem, area(x, film_y, x + handle, film_bottom), trim);
                    rect(
                        mem,
                        area(
                            x + handle / 2,
                            film_y + px(15),
                            x + handle / 2 + 1,
                            film_bottom - px(15),
                        ),
                        surface,
                    );
                }
                let at = place(s.playhead.clamp(0.0, s.duration));
                rect(mem, area(at, px(20), at + edge, px(111)), text);
                rect(mem, area(at - px(3), px(20), at + px(5), px(24)), text);
            }
            if GetFocus() == hwnd {
                let _ = DrawFocusRect(mem, &area(2, 2, r.right - 2, r.bottom - 2));
            }
        });
    }
    let _ = BitBlt(dc, 0, 0, r.right, r.bottom, mem, 0, 0, SRCCOPY);
    SelectObject(mem, old);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(mem);
    let _ = EndPaint(hwnd, &ps);
}
