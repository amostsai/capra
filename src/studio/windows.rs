//! Win32 physical-coordinate input hooks and a per-pixel layered overlay.
//! The overlay is excluded from capture; effects are composited in the video probe.
use super::*;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
#[derive(Clone, Copy)]
enum Input {
    Pointer(Point, u32),
    Key(u32, bool),
}
thread_local! {static INPUT:std::cell::RefCell<Vec<Input>>=const {std::cell::RefCell::new(Vec::new())};static OVERFLOW:std::cell::Cell<bool>=const {std::cell::Cell::new(false)};}
fn enqueue(event: Input) {
    INPUT.with(|q| {
        let mut q = q.borrow_mut();
        if q.len() < 4096 {
            q.push(event)
        } else {
            OVERFLOW.with(|f| f.set(true));
        }
    })
}
unsafe extern "system" fn mouse_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 {
            let e = &*(l as *const MSLLHOOKSTRUCT);
            if matches!(
                w as u32,
                WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP
            ) {
                enqueue(Input::Pointer(
                    Point {
                        x: e.pt.x as f32,
                        y: e.pt.y as f32,
                    },
                    w as u32,
                ));
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, w, l)
    }
}
unsafe extern "system" fn key_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 {
            let e = &*(l as *const KBDLLHOOKSTRUCT);
            if matches!(
                w as u32,
                WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP
            ) {
                enqueue(Input::Key(
                    e.vkCode,
                    matches!(w as u32, WM_KEYDOWN | WM_SYSKEYDOWN),
                ));
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, w, l)
    }
}
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}
pub(super) fn start(
    control: Arc<StudioControl>,
    stop: Arc<AtomicBool>,
    started: Instant,
) -> Result<JoinHandle<()>, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let worker = std::thread::Builder::new()
        .name("capra-studio-win32".into())
        .spawn(move || {
            let result = unsafe { run(control.clone(), stop, started, &tx) };
            if let Err(e) = result {
                let _ = tx.try_send(Err(e.clone()));
                control.fail(e);
            }
        })
        .map_err(|e| e.to_string())?;
    match rx.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(Ok(())) => Ok(worker),
        Ok(Err(e)) => {
            let _ = worker.join();
            Err(e)
        }
        Err(e) => Err(format!("Windows studio initialization: {e}")),
    }
}
unsafe fn run(
    control: Arc<StudioControl>,
    stop: Arc<AtomicBool>,
    started: Instant,
    ready: &std::sync::mpsc::SyncSender<Result<(), String>>,
) -> Result<(), String> {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(std::ptr::null());
        let class: Vec<u16> = "CapraStudioOverlay\0".encode_utf16().collect();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        if RegisterClassW(&wc) == 0 && GetLastError() != 1410 {
            return Err("Cannot register studio overlay window class".into());
        }
        let w = GetSystemMetrics(SM_CXSCREEN);
        let h = GetSystemMetrics(SM_CYSCREEN);
        if w <= 0 || h <= 0 {
            return Err("Cannot resolve primary monitor physical dimensions".into());
        }
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP,
            0,
            0,
            w,
            h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return Err("Cannot create studio overlay".into());
        }
        let result = (|| -> Result<(), String> {
            if SetWindowDisplayAffinity(hwnd, 0x11) == 0 {
                return Err("Windows refused to exclude the studio overlay from capture".into());
            }
            if RegisterHotKey(hwnd, 1, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, b'D' as u32) == 0 {
                return Err("Studio shortcut Ctrl+Alt+D is already registered".into());
            }
            if RegisterHotKey(hwnd, 2, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, b'H' as u32) == 0 {
                return Err("Studio shortcut Ctrl+Alt+H is already registered".into());
            }
            let screen = GetDC(std::ptr::null_mut());
            if screen.is_null() {
                return Err("Cannot access desktop drawing context".into());
            }
            let dc = CreateCompatibleDC(screen);
            if dc.is_null() {
                ReleaseDC(std::ptr::null_mut(), screen);
                return Err("Cannot create studio drawing context".into());
            }
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(
                screen,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if bitmap.is_null() {
                DeleteDC(dc);
                ReleaseDC(std::ptr::null_mut(), screen);
                return Err("Cannot allocate studio surface".into());
            }
            let old = SelectObject(dc, bitmap);
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let geometry = CaptureGeometry {
                x: 0.,
                y: 0.,
                width: w as f32,
                height: h as f32,
            };
            control.set_geometry(geometry);
            let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), instance, 0);
            let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), instance, 0);
            if mouse.is_null() || keyboard.is_null() {
                if !mouse.is_null() {
                    UnhookWindowsHookEx(mouse);
                }
                if !keyboard.is_null() {
                    UnhookWindowsHookEx(keyboard);
                }
                SelectObject(dc, old);
                DeleteObject(bitmap);
                DeleteDC(dc);
                ReleaseDC(std::ptr::null_mut(), screen);
                return Err("Cannot install global studio input hooks".into());
            }
            let mut held = [false; 256];
            for key in 1..256 {
                held[key] = GetAsyncKeyState(key as i32) < 0;
            }
            let mut left_down = held[VK_LBUTTON as usize];
            let mut drawing = false;
            let mut previous_foreground = std::ptr::null_mut();
            let mut last_render = Instant::now();
            ready.send(Ok(())).map_err(|e| e.to_string())?;
            let run = (|| -> Result<(), String> {
                while !stop.load(Ordering::Acquire) {
                    let mut msg: MSG = std::mem::zeroed();
                    while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) != 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    if OVERFLOW.with(|f| f.replace(false)) {
                        return Err("Studio input queue overflowed".into());
                    }
                    let now = started.elapsed().as_secs_f64();
                    let events = INPUT.with(|q| std::mem::take(&mut *q.borrow_mut()));
                    for event in events {
                        match event {
                            Input::Pointer(point, message) => {
                                if message == WM_LBUTTONDOWN {
                                    left_down = true;
                                    control.pointer(point, true, false, now);
                                }
                                if message == WM_RBUTTONDOWN {
                                    control.pointer(point, false, true, now);
                                }
                                if message == WM_LBUTTONUP {
                                    left_down = false;
                                }
                                control.motion(point, left_down);
                            }
                            Input::Key(key, down) => {
                                let key = key as usize;
                                if key >= 256 {
                                    continue;
                                }
                                let previous = update_key(&mut held, key, down);
                                if down && !previous {
                                    let ctrl = held[VK_CONTROL as usize]
                                        || held[VK_LCONTROL as usize]
                                        || held[VK_RCONTROL as usize];
                                    let alt = held[VK_MENU as usize]
                                        || held[VK_LMENU as usize]
                                        || held[VK_RMENU as usize];
                                    let shift = held[VK_SHIFT as usize]
                                        || held[VK_LSHIFT as usize]
                                        || held[VK_RSHIFT as usize];
                                    control.key(
                                        &key_name(key as u32),
                                        ctrl,
                                        alt,
                                        held[VK_LWIN as usize] || held[VK_RWIN as usize],
                                        shift,
                                        now,
                                    );
                                }
                            }
                        }
                    }
                    let active = control.drawing();
                    if active != drawing {
                        let flags = WS_EX_LAYERED
                            | WS_EX_TOPMOST
                            | WS_EX_TOOLWINDOW
                            | if active {
                                0
                            } else {
                                WS_EX_TRANSPARENT | WS_EX_NOACTIVATE
                            };
                        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, flags as isize);
                        if active {
                            let previous = GetForegroundWindow();
                            if previous != hwnd {
                                previous_foreground = previous;
                            }
                            SetForegroundWindow(hwnd);
                        } else if !previous_foreground.is_null()
                            && IsWindow(previous_foreground) != 0
                        {
                            SetForegroundWindow(previous_foreground);
                        }
                        drawing = active;
                    }
                    if last_render.elapsed() >= std::time::Duration::from_millis(33) {
                        if GetSystemMetrics(SM_CXSCREEN) != w || GetSystemMetrics(SM_CYSCREEN) != h
                        {
                            control.set_geometry(CaptureGeometry::default());
                            return Err(
                                "Primary monitor changed; restart recording to remap studio tools"
                                    .into(),
                            );
                        }
                        let pixels = control.overlay(w as usize, h as usize, geometry, now);
                        std::ptr::copy_nonoverlapping(
                            pixels.as_ptr(),
                            bits.cast::<u8>(),
                            pixels.len(),
                        );
                        let size = SIZE { cx: w, cy: h };
                        let origin = POINT { x: 0, y: 0 };
                        let blend = BLENDFUNCTION {
                            BlendOp: AC_SRC_OVER as u8,
                            BlendFlags: 0,
                            SourceConstantAlpha: 255,
                            AlphaFormat: AC_SRC_ALPHA as u8,
                        };
                        if UpdateLayeredWindow(
                            hwnd, screen, &origin, &size, dc, &origin, 0, &blend, ULW_ALPHA,
                        ) == 0
                        {
                            return Err("Studio desktop overlay update failed".into());
                        }
                        last_render = Instant::now();
                    }
                    std::thread::sleep(std::time::Duration::from_millis(8));
                }
                Ok(())
            })();
            if GetForegroundWindow() == hwnd
                && !previous_foreground.is_null()
                && IsWindow(previous_foreground) != 0
            {
                SetForegroundWindow(previous_foreground);
            }
            UnhookWindowsHookEx(mouse);
            UnhookWindowsHookEx(keyboard);
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
            ReleaseDC(std::ptr::null_mut(), screen);
            run
        })();
        UnregisterHotKey(hwnd, 1);
        UnregisterHotKey(hwnd, 2);
        DestroyWindow(hwnd);
        result
    }
}
fn update_key(held: &mut [bool; 256], key: usize, down: bool) -> bool {
    let previous = held[key];
    held[key] = down;
    // GetAsyncKeyState seeds generic modifiers too, while low-level hooks
    // report side-specific releases. Keep both representations synchronized.
    for (generic, left, right) in [
        (VK_CONTROL, VK_LCONTROL, VK_RCONTROL),
        (VK_MENU, VK_LMENU, VK_RMENU),
        (VK_SHIFT, VK_LSHIFT, VK_RSHIFT),
    ] {
        if key == left as usize || key == right as usize {
            held[generic as usize] = held[left as usize] || held[right as usize];
        }
    }
    previous
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn releasing_modifier_held_at_recording_start_clears_generic_state() {
        for (generic, left, right) in [
            (VK_CONTROL, VK_LCONTROL, VK_RCONTROL),
            (VK_MENU, VK_LMENU, VK_RMENU),
            (VK_SHIFT, VK_LSHIFT, VK_RSHIFT),
        ] {
            let mut held = [false; 256];
            // GetAsyncKeyState seeds both the generic and side-specific states.
            held[generic as usize] = true;
            held[left as usize] = true;
            assert!(update_key(&mut held, left as usize, false));
            assert!(!held[generic as usize]);
            update_key(&mut held, left as usize, true);
            update_key(&mut held, right as usize, true);
            update_key(&mut held, left as usize, false);
            assert!(held[generic as usize]);
            update_key(&mut held, right as usize, false);
            assert!(!held[generic as usize]);
        }
    }
}

fn key_name(key: u32) -> String {
    match key {
        0x1b => "Escape",
        0x09 => "Tab",
        0x24 => "Home",
        0x23 => "End",
        0x21 => "PageUp",
        0x22 => "PageDown",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0x2d => "Insert",
        0x2e => "Delete",
        0x2c => "PrintScreen",
        0x10 | 0xa0 | 0xa1 => "Shift",
        0x11 | 0xa2 | 0xa3 => "Ctrl",
        0x12 | 0xa4 | 0xa5 => "Alt",
        0x5b | 0x5c => "Super",
        0x14 => "CapsLock",
        0x70..=0x87 => return format!("F{}", key - 0x70 + 1),
        0x30..=0x39 | 0x41..=0x5a => return char::from_u32(key).unwrap().to_string(),
        _ => "Unknown",
    }
    .into()
}
