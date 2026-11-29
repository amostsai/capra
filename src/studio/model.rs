#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordinary_typing_is_never_displayed() {
        assert_eq!(shortcut("a", false, false, false, false), None);
        assert_eq!(shortcut("A", false, false, false, true), None);
        assert_eq!(
            shortcut("P", true, false, false, true),
            Some("Ctrl + Shift + P".into())
        );
        assert_eq!(
            shortcut("F5", false, false, false, false),
            Some("F5".into())
        );
    }
    #[test]
    fn masks_persist_beyond_vanishing_ink_and_are_final() {
        let mut scene = Scene::default();
        scene.items.push(Item {
            tool: Tool::Pen,
            points: vec![Point { x: 2., y: 2. }, Point { x: 8., y: 8. }],
            born: 0.,
            color: [255, 0, 0, 255],
            width: 3.,
            lifetime: Some(2.),
        });
        scene.items.push(Item {
            tool: Tool::Solid,
            points: vec![Point { x: 0., y: 0. }, Point { x: 10., y: 10. }],
            born: 0.,
            color: [0, 0, 0, 255],
            width: 1.,
            lifetime: Some(2.),
        });
        scene.expire(4.);
        assert_eq!(scene.items.len(), 1);
        let mut frame = vec![255; 10 * 10 * 4];
        scene.redact(&mut frame, 10, 10, 40);
        assert!(frame.chunks_exact(4).all(|p| p == [0, 0, 0, 255]));
    }
    #[test]
    fn negative_origin_maps_and_invalid_geometry_fails_closed() {
        let g = CaptureGeometry {
            x: -1920.,
            y: 0.,
            width: 1920.,
            height: 1080.,
        };
        assert_eq!(
            g.map(Point { x: -960., y: 540. }, 960, 540),
            Some(Point { x: 480., y: 270. })
        );
        assert!(CaptureGeometry::default()
            .map(Point { x: 1., y: 1. }, 20, 20)
            .is_none());
    }
    #[test]
    fn mosaic_and_blur_change_only_the_sensitive_rectangle() {
        for tool in [Tool::Mosaic, Tool::Blur] {
            let mut pixels = vec![0u8; 32 * 32 * 4];
            for y in 0..32 {
                for x in 0..32 {
                    let p = (y * 32 + x) * 4;
                    let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                    pixels[p..p + 4].copy_from_slice(&[v, v, v, 255]);
                }
            }
            let original = pixels.clone();
            let scene = Scene {
                items: vec![Item {
                    tool,
                    points: vec![Point { x: 8., y: 8. }, Point { x: 24., y: 24. }],
                    born: 0.,
                    color: [0, 0, 0, 255],
                    width: 1.,
                    lifetime: None,
                }],
                ..Default::default()
            };
            scene.redact(&mut pixels, 32, 32, 128);
            for y in 0..32 {
                for x in 0..32 {
                    let p = (y * 32 + x) * 4;
                    if (8..24).contains(&x) && (8..24).contains(&y) {
                        assert!((100..=155).contains(&pixels[p]));
                    } else {
                        assert_eq!(&pixels[p..p + 4], &original[p..p + 4]);
                    }
                }
            }
        }
    }
    #[test]
    fn every_vector_tool_rasterizes_and_highlighter_has_lower_opacity() {
        for tool in [
            Tool::Pen,
            Tool::Highlighter,
            Tool::Arrow,
            Tool::Rectangle,
            Tool::Ellipse,
        ] {
            let scene = Scene {
                items: vec![Item {
                    tool,
                    points: vec![Point { x: 10., y: 10. }, Point { x: 50., y: 50. }],
                    born: 0.,
                    color: [255, 0, 0, 255],
                    width: 4.,
                    lifetime: None,
                }],
                ..Default::default()
            };
            let frame = scene.paint(64, 64, 0., 32., [255; 4], [255; 4], 2., 0);
            let alpha = frame.chunks_exact(4).map(|p| p[3]).max().unwrap();
            assert!(alpha > 0, "{tool:?}");
            if tool == Tool::Highlighter {
                assert!(alpha < 100);
            } else {
                assert!(alpha > 200);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum Tool {
    #[default]
    Pen,
    Select,
    Highlighter,
    Arrow,
    Rectangle,
    Ellipse,
    Mosaic,
    Blur,
    Solid,
}
impl Tool {
    pub fn is_mask(self) -> bool {
        matches!(self, Self::Mosaic | Self::Blur | Self::Solid)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CaptureGeometry {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
impl CaptureGeometry {
    pub fn map(self, p: Point, w: usize, h: usize) -> Option<Point> {
        if ![self.x, self.y, self.width, self.height, p.x, p.y]
            .iter()
            .all(|x| x.is_finite())
            || self.width <= 0.
            || self.height <= 0.
        {
            return None;
        }
        Some(Point {
            x: (p.x - self.x) * w as f32 / self.width,
            y: (p.y - self.y) * h as f32 / self.height,
        })
    }
}
#[derive(Clone, Debug)]
pub struct Item {
    pub tool: Tool,
    pub points: Vec<Point>,
    pub born: f64,
    pub color: [u8; 4],
    pub width: f32,
    pub lifetime: Option<f64>,
}
impl Item {
    fn bounds(&self, w: usize, h: usize) -> (usize, usize, usize, usize) {
        let a = self.points.first().copied().unwrap_or_default();
        let b = self.points.last().copied().unwrap_or(a);
        (
            a.x.min(b.x).floor().max(0.) as usize,
            a.y.min(b.y).floor().max(0.) as usize,
            (a.x.max(b.x).ceil().max(0.) as usize).min(w),
            (a.y.max(b.y).ceil().max(0.) as usize).min(h),
        )
    }
}
#[derive(Default, Clone)]
pub struct Scene {
    pub items: Vec<Item>,
    pub clicks: Vec<(Point, bool, f64)>,
    pub shortcut: Option<(String, f64)>,
}
impl Scene {
    pub fn expire(&mut self, now: f64) {
        self.items
            .retain(|i| i.tool.is_mask() || i.lifetime.is_none_or(|t| now - i.born < t));
        self.clicks.retain(|c| now - c.2 < 0.6);
    }
    pub fn mapped(&self, g: CaptureGeometry, w: usize, h: usize) -> Option<Self> {
        let mut s = self.clone();
        for i in &mut s.items {
            for p in &mut i.points {
                *p = g.map(*p, w, h)?
            }
            i.width *= w as f32 / g.width;
        }
        for c in &mut s.clicks {
            c.0 = g.map(c.0, w, h)?
        }
        Some(s)
    }
    pub fn redact(&self, frame: &mut [u8], w: usize, h: usize, stride: usize) {
        for item in self.items.iter().filter(|i| i.tool.is_mask()) {
            let (x0, y0, x1, y1) = item.bounds(w, h);
            if x0 >= x1 || y0 >= y1 {
                continue;
            }
            if item.tool == Tool::Solid {
                for y in y0..y1 {
                    for x in x0..x1 {
                        let p = y * stride + x * 4;
                        frame[p..p + 4].copy_from_slice(&[
                            item.color[2],
                            item.color[1],
                            item.color[0],
                            255,
                        ]);
                    }
                }
                continue;
            }
            // Pixel blocks never sample outside the redacted rectangle. Blur uses smaller blocks plus a box pass.
            let block = if item.tool == Tool::Mosaic { 16 } else { 8 };
            for by in (y0..y1).step_by(block) {
                for bx in (x0..x1).step_by(block) {
                    let ex = (bx + block).min(x1);
                    let ey = (by + block).min(y1);
                    let mut sum = [0u64; 3];
                    for y in by..ey {
                        for x in bx..ex {
                            for c in 0..3 {
                                sum[c] += frame[y * stride + x * 4 + c] as u64;
                            }
                        }
                    }
                    let n = ((ex - bx) * (ey - by)) as u64;
                    for y in by..ey {
                        for x in bx..ex {
                            let p = y * stride + x * 4;
                            for c in 0..3 {
                                frame[p + c] = (sum[c] / n) as u8;
                            }
                            frame[p + 3] = 255;
                        }
                    }
                }
            }
            if item.tool == Tool::Blur {
                let original = frame.to_vec();
                for y in y0..y1 {
                    for x in x0..x1 {
                        let mut sum = [0u32; 3];
                        let mut n = 0;
                        for yy in y.saturating_sub(3).max(y0)..=(y + 3).min(y1 - 1) {
                            for xx in x.saturating_sub(3).max(x0)..=(x + 3).min(x1 - 1) {
                                n += 1;
                                for c in 0..3 {
                                    sum[c] += original[yy * stride + xx * 4 + c] as u32;
                                }
                            }
                        }
                        for c in 0..3 {
                            frame[y * stride + x * 4 + c] = (sum[c] / n) as u8;
                        }
                    }
                }
            }
        }
    }
    #[allow(clippy::too_many_arguments)] // Shared raster entrypoint mirrors the validated effect settings.
    pub fn paint(
        &self,
        w: usize,
        h: usize,
        now: f64,
        halo: f32,
        left: [u8; 4],
        right: [u8; 4],
        key_seconds: f64,
        key_corner: u8,
    ) -> Vec<u8> {
        let mut p = tiny_skia::Pixmap::new(w as u32, h as u32).expect("validated frame size");
        for item in self.items.iter().filter(|i| !i.tool.is_mask()) {
            if item.points.is_empty() {
                continue;
            }
            let alpha = item
                .lifetime
                .map_or(1., |t| ((t - (now - item.born)) / 0.4).clamp(0., 1.) as f32);
            let mut paint = tiny_skia::Paint::default();
            let c = item.color;
            paint.set_color_rgba8(
                c[0],
                c[1],
                c[2],
                (c[3] as f32
                    * alpha
                    * if item.tool == Tool::Highlighter {
                        0.35
                    } else {
                        1.
                    }) as u8,
            );
            let mut path = tiny_skia::PathBuilder::new();
            let a = item.points[0];
            let b = *item.points.last().unwrap();
            match item.tool {
                Tool::Rectangle => {
                    if let Some(r) = tiny_skia::Rect::from_ltrb(
                        a.x.min(b.x),
                        a.y.min(b.y),
                        a.x.max(b.x),
                        a.y.max(b.y),
                    ) {
                        path.push_rect(r)
                    }
                }
                Tool::Ellipse => {
                    if let Some(r) = tiny_skia::Rect::from_ltrb(
                        a.x.min(b.x),
                        a.y.min(b.y),
                        a.x.max(b.x),
                        a.y.max(b.y),
                    ) {
                        path.push_oval(r)
                    }
                }
                _ => {
                    path.move_to(a.x, a.y);
                    for q in item.points.iter().skip(1) {
                        path.line_to(q.x, q.y)
                    }
                    if item.points.len() == 1 {
                        path.line_to(a.x + 0.1, a.y)
                    }
                    if item.tool == Tool::Arrow {
                        let angle = (b.y - a.y).atan2(b.x - a.x);
                        for d in [-0.5f32, 0.5] {
                            path.move_to(b.x, b.y);
                            path.line_to(
                                b.x - 18. * (angle + d).cos(),
                                b.y - 18. * (angle + d).sin(),
                            );
                        }
                    }
                }
            }
            if let Some(path) = path.finish() {
                p.stroke_path(
                    &path,
                    &paint,
                    &tiny_skia::Stroke {
                        width: item.width,
                        line_cap: tiny_skia::LineCap::Round,
                        line_join: tiny_skia::LineJoin::Round,
                        ..Default::default()
                    },
                    tiny_skia::Transform::identity(),
                    None,
                );
            }
        }
        for (at, r, born) in &self.clicks {
            let t = ((now - born) / 0.6).clamp(0., 1.) as f32;
            let c = if *r { right } else { left };
            let mut paint = tiny_skia::Paint::default();
            paint.set_color_rgba8(c[0], c[1], c[2], (c[3] as f32 * (1. - t)) as u8);
            let mut pb = tiny_skia::PathBuilder::new();
            pb.push_circle(at.x, at.y, halo * (0.3 + 0.7 * t));
            if let Some(path) = pb.finish() {
                p.stroke_path(
                    &path,
                    &paint,
                    &tiny_skia::Stroke {
                        width: 3.,
                        ..Default::default()
                    },
                    tiny_skia::Transform::identity(),
                    None,
                );
            }
        }
        let mut out = p.take(); // premultiplied RGBA -> BGRA for both native overlays and the video compositor.
        for c in out.chunks_exact_mut(4) {
            c.swap(0, 2);
        }
        if let Some((text, born)) = &self.shortcut {
            if now - born < key_seconds {
                draw_text(&mut out, w, h, text, key_corner);
            }
        }
        out
    }
}
pub fn shortcut(key: &str, ctrl: bool, alt: bool, super_key: bool, shift: bool) -> Option<String> {
    if matches!(
        key,
        "Shift" | "Ctrl" | "Alt" | "Super" | "CapsLock" | "Unknown"
    ) {
        return None;
    }
    let special = key
        .strip_prefix('F')
        .is_some_and(|s| s.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)))
        || matches!(
            key,
            "Tab"
                | "Escape"
                | "Home"
                | "End"
                | "PageUp"
                | "PageDown"
                | "Left"
                | "Right"
                | "Up"
                | "Down"
                | "Insert"
                | "Delete"
                | "PrintScreen"
        );
    if !ctrl && !alt && !super_key && !special {
        return None;
    }
    let mut parts = Vec::new();
    if ctrl {
        parts.push("Ctrl".into())
    }
    if alt {
        parts.push("Alt".into())
    }
    if super_key {
        parts.push("Super".into())
    }
    if shift {
        parts.push("Shift".into())
    }
    parts.push(key.to_uppercase());
    Some(parts.join(" + "))
}
fn draw_text(frame: &mut [u8], w: usize, h: usize, text: &str, corner: u8) {
    let text = text.to_ascii_uppercase();
    let width = text.len() * 18 + 20;
    let x0 = if corner.is_multiple_of(2) {
        20
    } else {
        w.saturating_sub(width + 20)
    };
    let y0 = if corner < 2 { 20 } else { h.saturating_sub(55) };
    for y in y0..(y0 + 35).min(h) {
        for x in x0..(x0 + width).min(w) {
            frame[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&[20, 20, 20, 220]);
        }
    }
    for (n, c) in text.chars().enumerate() {
        let rows = glyph(c);
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..5 {
                if bits & (1 << (4 - col)) != 0 {
                    for yy in 0..3 {
                        for xx in 0..3 {
                            let x = x0 + 10 + n * 18 + col * 3 + xx;
                            let y = y0 + 7 + row * 3 + yy;
                            if x < w && y < h {
                                frame[(y * w + x) * 4..(y * w + x) * 4 + 4]
                                    .copy_from_slice(&[255, 255, 255, 255]);
                            }
                        }
                    }
                }
            }
        }
    }
}
fn glyph(c: char) -> [u8; 7] {
    match c {
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'B' => [30, 17, 17, 30, 17, 17, 30],
        'C' => [14, 17, 16, 16, 16, 17, 14],
        'D' => [30, 17, 17, 17, 17, 17, 30],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'F' => [31, 16, 16, 30, 16, 16, 16],
        'G' => [14, 17, 16, 23, 17, 17, 15],
        'H' => [17, 17, 17, 31, 17, 17, 17],
        'I' => [14, 4, 4, 4, 4, 4, 14],
        'J' => [7, 2, 2, 2, 18, 18, 12],
        'K' => [17, 18, 20, 24, 20, 18, 17],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'M' => [17, 27, 21, 21, 17, 17, 17],
        'N' => [17, 25, 21, 19, 17, 17, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'Q' => [14, 17, 17, 17, 21, 18, 13],
        'R' => [30, 17, 17, 30, 20, 18, 17],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'U' => [17, 17, 17, 17, 17, 17, 14],
        'V' => [17, 17, 17, 17, 17, 10, 4],
        'W' => [17, 17, 17, 21, 21, 21, 10],
        'X' => [17, 17, 10, 4, 10, 17, 17],
        'Y' => [17, 17, 10, 4, 4, 4, 4],
        'Z' => [31, 1, 2, 4, 8, 16, 31],
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [30, 1, 1, 14, 1, 1, 30],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 16, 30, 1, 1, 30],
        '6' => [14, 16, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 1, 14],
        '+' => [0, 4, 4, 31, 4, 4, 0],
        ' ' => [0; 7],
        _ => [31, 17, 1, 2, 4, 0, 4],
    }
}
