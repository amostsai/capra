use super::Point;
use super::*;
use std::sync::Arc;
use x11rb::protocol::{
    xinput::{ConnectionExt as InputExt, EventMask as InputMask, XIEventMask},
    Event,
};
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{
        shape::{ConnectionExt as ShapeExt, SK, SO},
        xproto::*,
    },
    rust_connection::RustConnection,
};

pub(super) fn start(
    control: Arc<StudioControl>,
    stop: Arc<AtomicBool>,
    started: Instant,
) -> Result<JoinHandle<()>, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let worker = std::thread::Builder::new()
        .name("capra-studio-x11".into())
        .spawn(move || {
            let result = run(control.clone(), stop, started, &tx);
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
        Err(e) => Err(format!("Studio X11 initialization failed: {e}")),
    }
}
fn run(
    control: Arc<StudioControl>,
    stop: Arc<AtomicBool>,
    started: Instant,
    ready: &std::sync::mpsc::SyncSender<Result<(), String>>,
) -> Result<(), String> {
    fn err(e: impl std::fmt::Display) -> String {
        format!("X11 studio: {e}")
    }
    let (conn, screen) = RustConnection::connect(None).map_err(err)?;
    let root = &conn.setup().roots[screen];
    let w = root.width_in_pixels;
    let h = root.height_in_pixels;
    let visual = root
        .allowed_depths
        .iter()
        .find(|d| d.depth == 32)
        .and_then(|d| {
            d.visuals
                .iter()
                .find(|v| v.class == VisualClass::TRUE_COLOR)
        })
        .ok_or("X11 studio needs an ARGB visual and desktop compositor")?;
    let compositor = conn
        .intern_atom(false, format!("_NET_WM_CM_S{screen}").as_bytes())
        .map_err(err)?
        .reply()
        .map_err(err)?
        .atom;
    if conn
        .get_selection_owner(compositor)
        .map_err(err)?
        .reply()
        .map_err(err)?
        .owner
        == 0
    {
        return Err("X11 studio requires an active compositing window manager for a transparent drawing overlay".into());
    }
    let window = conn.generate_id().map_err(err)?;
    let cmap = conn.generate_id().map_err(err)?;
    conn.create_colormap(ColormapAlloc::NONE, cmap, root.root, visual.visual_id)
        .map_err(err)?
        .check()
        .map_err(err)?;
    conn.create_window(
        32,
        window,
        root.root,
        0,
        0,
        w,
        h,
        0,
        WindowClass::INPUT_OUTPUT,
        visual.visual_id,
        &CreateWindowAux::new()
            .background_pixel(0)
            .border_pixel(0)
            .colormap(cmap)
            .override_redirect(1)
            .event_mask(EventMask::EXPOSURE | EventMask::KEY_PRESS | EventMask::KEY_RELEASE),
    )
    .map_err(err)?
    .check()
    .map_err(err)?;
    // An empty input region is genuinely click-through, including over opaque ink.
    conn.shape_rectangles(
        SO::SET,
        SK::INPUT,
        ClipOrdering::UNSORTED,
        window,
        0,
        0,
        &[],
    )
    .map_err(err)?
    .check()
    .map_err(err)?;
    conn.xinput_xi_query_version(2, 0)
        .map_err(err)?
        .reply()
        .map_err(err)?;
    conn.xinput_xi_select_events(
        root.root,
        &[InputMask {
            deviceid: 1,
            mask: vec![
                XIEventMask::RAW_BUTTON_PRESS
                    | XIEventMask::RAW_BUTTON_RELEASE
                    | XIEventMask::RAW_KEY_PRESS
                    | XIEventMask::RAW_KEY_RELEASE,
            ],
        }],
    )
    .map_err(err)?
    .check()
    .map_err(err)?;
    let gc = conn.generate_id().map_err(err)?;
    conn.create_gc(gc, window, &CreateGCAux::new())
        .map_err(err)?
        .check()
        .map_err(err)?;
    conn.map_window(window).map_err(err)?.check().map_err(err)?;
    conn.flush().map_err(err)?;
    let geometry = CaptureGeometry {
        x: 0.,
        y: 0.,
        width: w as f32,
        height: h as f32,
    };
    control.set_geometry(geometry);
    let min = conn.setup().min_keycode;
    let max = conn.setup().max_keycode;
    let mapping = conn
        .get_keyboard_mapping(min, max - min + 1)
        .map_err(err)?
        .reply()
        .map_err(err)?;
    for wanted in [b'd' as u32, b'h' as u32] {
        let code = (min..=max)
            .find(|code| {
                mapping.keysyms[(*code - min) as usize * mapping.keysyms_per_keycode as usize]
                    == wanted
            })
            .ok_or("Cannot map studio shortcut key")?;
        for locks in [
            ModMask::default(),
            ModMask::LOCK,
            ModMask::M2,
            ModMask::LOCK | ModMask::M2,
        ] {
            conn.grab_key(
                false,
                root.root,
                ModMask::CONTROL | ModMask::M1 | locks,
                code,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )
            .map_err(err)?
            .check()
            .map_err(|e| {
                format!(
                    "Studio Ctrl+Alt+{} shortcut conflict: {e}",
                    char::from_u32(wanted).unwrap()
                )
            })?;
        }
    }
    let mut held = conn.query_keymap().map_err(err)?.reply().map_err(err)?.keys;

    let mut drawing = false;
    let mut last_render = Instant::now();
    let max_bytes = conn.maximum_request_bytes().saturating_sub(64);
    let rows = (max_bytes / (w as usize * 4)).clamp(1, 64);
    ready.send(Ok(())).map_err(err)?;
    let result = (|| {
        while !stop.load(Ordering::Acquire) {
            while let Some(event) = conn.poll_for_event().map_err(err)? {
                match event {
                    Event::KeyPress(event) => {
                        let code = event.detail;
                        if code >= min && code <= max {
                            let symbol = mapping.keysyms
                                [(code - min) as usize * mapping.keysyms_per_keycode as usize];
                            if symbol == 0xff1b
                                || (event.state.contains(KeyButMask::CONTROL)
                                    && symbol == b'z' as u32)
                            {
                                control.key(
                                    &key_name(symbol),
                                    event.state.contains(KeyButMask::CONTROL),
                                    event.state.contains(KeyButMask::MOD1),
                                    event.state.contains(KeyButMask::MOD4),
                                    event.state.contains(KeyButMask::SHIFT),
                                    started.elapsed().as_secs_f64(),
                                );
                            }
                        }
                    }
                    Event::XinputRawButtonPress(event) if matches!(event.detail, 1 | 3) => {
                        let p = conn
                            .query_pointer(root.root)
                            .map_err(err)?
                            .reply()
                            .map_err(err)?;
                        control.pointer(
                            Point {
                                x: p.root_x as f32,
                                y: p.root_y as f32,
                            },
                            event.detail == 1,
                            event.detail == 3,
                            started.elapsed().as_secs_f64(),
                        );
                    }
                    Event::XinputRawButtonRelease(event) if event.detail == 1 => {
                        let p = conn
                            .query_pointer(root.root)
                            .map_err(err)?
                            .reply()
                            .map_err(err)?;
                        control.motion(
                            Point {
                                x: p.root_x as f32,
                                y: p.root_y as f32,
                            },
                            false,
                        );
                    }
                    Event::XinputRawKeyPress(event) => {
                        let code = event.detail as usize;
                        if code < min as usize || code > max as usize {
                            continue;
                        }
                        let old = held[code / 8] & (1 << (code % 8)) != 0;
                        held[code / 8] |= 1 << (code % 8);
                        if old {
                            continue;
                        }
                        let is_held = |symbols: &[u32]| {
                            (min..=max).any(|c| {
                                held[c as usize / 8] & (1 << (c as usize % 8)) != 0
                                    && symbols.contains(
                                        &mapping.keysyms[(c - min) as usize
                                            * mapping.keysyms_per_keycode as usize],
                                    )
                            })
                        };
                        let symbol = mapping.keysyms
                            [(code - min as usize) * mapping.keysyms_per_keycode as usize];
                        if control.drawing()
                            && (symbol == 0xff1b
                                || (symbol == b'z' as u32 && is_held(&[0xffe3, 0xffe4])))
                        {
                            continue;
                        }
                        control.key(
                            &key_name(symbol),
                            is_held(&[0xffe3, 0xffe4]),
                            is_held(&[0xffe9, 0xffea]),
                            is_held(&[0xffeb, 0xffec]),
                            is_held(&[0xffe1, 0xffe2]),
                            started.elapsed().as_secs_f64(),
                        );
                    }
                    Event::XinputRawKeyRelease(event) => {
                        let code = event.detail as usize;
                        if code < 256 {
                            held[code / 8] &= !(1 << (code % 8));
                        }
                    }
                    _ => {}
                }
            }
            let pointer = conn
                .query_pointer(root.root)
                .map_err(err)?
                .reply()
                .map_err(err)?;
            let at = Point {
                x: pointer.root_x as f32,
                y: pointer.root_y as f32,
            };
            let now = started.elapsed().as_secs_f64();
            control.motion(at, pointer.mask.contains(KeyButMask::BUTTON1));
            let active = control.drawing();
            if active != drawing {
                let rects = if active {
                    vec![Rectangle {
                        x: 0,
                        y: 0,
                        width: w,
                        height: h,
                    }]
                } else {
                    vec![]
                };
                conn.shape_rectangles(
                    SO::SET,
                    SK::INPUT,
                    ClipOrdering::UNSORTED,
                    window,
                    0,
                    0,
                    &rects,
                )
                .map_err(err)?
                .check()
                .map_err(err)?;
                if active {
                    let grab = conn
                        .grab_keyboard(
                            false,
                            window,
                            x11rb::CURRENT_TIME,
                            GrabMode::ASYNC,
                            GrabMode::ASYNC,
                        )
                        .map_err(err)?
                        .reply()
                        .map_err(err)?;
                    if grab.status != GrabStatus::SUCCESS {
                        control.set_drawing(false);
                        return Err(
                            "Drawing keyboard grab failed; Escape could not be guaranteed".into(),
                        );
                    }
                } else {
                    conn.ungrab_keyboard(x11rb::CURRENT_TIME)
                        .map_err(err)?
                        .check()
                        .map_err(err)?;
                }
                drawing = active;
            }
            if last_render.elapsed() >= std::time::Duration::from_millis(33) {
                let root_geometry = conn
                    .get_geometry(root.root)
                    .map_err(err)?
                    .reply()
                    .map_err(err)?;
                if root_geometry.width != w || root_geometry.height != h {
                    control.set_geometry(CaptureGeometry::default());
                    return Err("Desktop dimensions changed; stop and restart recording to remap studio tools".into());
                }
                let pixels = control.overlay(w as usize, h as usize, geometry, now);
                for y in (0..h as usize).step_by(rows) {
                    let lines = rows.min(h as usize - y);
                    conn.put_image(
                        ImageFormat::Z_PIXMAP,
                        window,
                        gc,
                        w,
                        lines as u16,
                        0,
                        y as i16,
                        0,
                        32,
                        &pixels[y * w as usize * 4..(y + lines) * w as usize * 4],
                    )
                    .map_err(err)?;
                }
                conn.configure_window(
                    window,
                    &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
                )
                .map_err(err)?;
                conn.flush().map_err(err)?;
                last_render = Instant::now();
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        Ok(())
    })();
    let _ = conn.ungrab_keyboard(x11rb::CURRENT_TIME);
    let _ = conn.destroy_window(window);
    let _ = conn.free_gc(gc);
    let _ = conn.free_colormap(cmap);
    let _ = conn.flush();
    result
}
fn key_name(symbol: u32) -> String {
    match symbol {
        0xff1b => "Escape",
        0xff09 => "Tab",
        0xff50 => "Home",
        0xff57 => "End",
        0xff55 => "PageUp",
        0xff56 => "PageDown",
        0xff51 => "Left",
        0xff52 => "Up",
        0xff53 => "Right",
        0xff54 => "Down",
        0xff63 => "Insert",
        0xffff => "Delete",
        0xff61 => "PrintScreen",
        0xffe1 | 0xffe2 => "Shift",
        0xffe3 | 0xffe4 => "Ctrl",
        0xffe9 | 0xffea => "Alt",
        0xffeb | 0xffec => "Super",
        0xffe5 => "CapsLock",
        0xffbe..=0xffd5 => return format!("F{}", symbol - 0xffbe + 1),
        0x20..=0x7e => {
            return char::from_u32(symbol)
                .unwrap()
                .to_ascii_uppercase()
                .to_string()
        }
        _ => "Unknown",
    }
    .into()
}
