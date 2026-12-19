pub const FONTS: [&[u8]; 2] = [
    include_bytes!("../assets/sans.ttf"),
    include_bytes!("../assets/strong.ttf"),
];

pub const INK: u32 = 0xf6f6fd;
pub const DIM: u32 = 0xa4a6b9;
pub const FAINT: u32 = 0x81849a;
pub const ACC: u32 = 0x76e5ff;
pub const PINK: u32 = 0xff7fa3;
pub const LIME: u32 = 0x66efb5;
pub const LILAC: u32 = 0xb29aff;
pub const SUN: u32 = 0xffb36d;
pub const COLORS: [u32; 10] = [
    ACC, LILAC, 0xff80c6, SUN, LIME, 0xff7489, 0x8bbaff, 0xbda1ff, 0x5ae3ea, 0xff92d4,
];
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub fn r(x: f32, y: f32, w: f32, h: f32) -> R {
    R { x, y, w, h }
}
impl R {
    pub fn cx(self) -> f32 {
        self.x + self.w / 2.
    }
    pub fn cy(self) -> f32 {
        self.y + self.h / 2.
    }
    pub fn right(self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }
    pub fn inset(self, d: f32) -> Self {
        r(self.x + d, self.y + d, self.w - 2. * d, self.h - 2. * d)
    }
    pub fn has(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}
pub fn mix(a: u32, b: u32, k: f32) -> u32 {
    let ch =
        |s: u32| (((a >> s) & 255) as f32 * (1. - k) + ((b >> s) & 255) as f32 * k).round() as u32;
    ch(16) << 16 | ch(8) << 8 | ch(0)
}

// GPUI owns the scene, path rasterization, glyph cache, and presentation.
use gpui::{
    self as ui, BorderStyle, Bounds, Hsla, PathBuilder, Pixels, RenderImage, point, px, size,
};
use std::{cell::RefCell, sync::Arc};
use windows::core::Result;
fn color(c: u32, a: f32) -> Hsla {
    ui::rgba((c << 8) | (a.clamp(0., 1.) * 255.).round() as u32).into()
}
fn bounds(b: R) -> Bounds<Pixels> {
    Bounds::new(point(px(b.x), px(b.y)), size(px(b.w), px(b.h)))
}
pub fn rocket() -> Arc<RenderImage> {
    let ico = include_bytes!("../assets/rocket.ico");
    let at = 6 + 16 * 7 + 12;
    let pos = u32::from_le_bytes(ico[at..at + 4].try_into().unwrap()) as usize + 40;
    let mut raw = Vec::with_capacity(65536);
    for row in ico[pos..pos + 65536].as_chunks::<512>().0.iter().rev() {
        raw.extend_from_slice(row);
    }
    let im = image::RgbaImage::from_raw(128, 128, raw).unwrap();
    Arc::new(RenderImage::new(vec![image::Frame::new(im)]))
}
pub struct Paint<'a> {
    pub size: (u32, u32),
    pub dpi: f32,
    pub adapter: &'a str,
    icon: &'a Arc<RenderImage>,
    frame: RefCell<(&'a mut ui::Window, &'a mut ui::App)>,
}
impl<'a> Paint<'a> {
    pub fn new(
        window: &'a mut ui::Window,
        cx: &'a mut ui::App,
        icon: &'a Arc<RenderImage>,
        adapter: &'a str,
    ) -> Self {
        let dpi = window.scale_factor();
        let s = window.viewport_size();
        Self {
            size: (
                (f32::from(s.width) * dpi).round() as _,
                (f32::from(s.height) * dpi).round() as _,
            ),
            dpi,
            adapter,
            icon,
            frame: RefCell::new((window, cx)),
        }
    }
    pub fn begin(&self, params: [f32; 8]) {
        gpui_renderer_d3d11::ion_lightfall::lightfall_params(params);
    }
    pub fn end(&self) -> Result<()> {
        Ok(())
    }
    pub fn logo(&self, b: R) {
        let _ = self.frame.borrow_mut().0.paint_image(
            bounds(b),
            bounds(b),
            Default::default(),
            self.icon.clone(),
            0,
            false,
        );
    }
    pub fn fill(&self, b: R, rad: f32, c: u32, a: f32) {
        if b.w > 0. && b.h > 0. && a > 0. {
            self.frame.borrow_mut().0.paint_quad(
                ui::fill(bounds(b), color(c, a)).corner_radii(px(rad.min(b.h.min(b.w) * 0.5))),
            );
        }
    }
    fn border(&self, b: R, rad: f32, c: u32, a: f32, weight: f32) {
        self.frame.borrow_mut().0.paint_quad(ui::quad(
            bounds(b),
            px(rad),
            ui::transparent_black(),
            px(weight),
            color(c, a),
            BorderStyle::Solid,
        ));
    }
    pub fn edge(&self, b: R, rad: f32, c: u32, a: f32) {
        self.border(b, rad, c, a, 1.);
    }
    pub fn dot(&self, x: f32, y: f32, rad: f32, c: u32, a: f32) {
        let d = rad * 2.;
        self.fill(r(x - rad, y - rad, d, d), rad, c, a);
    }
    pub fn ring(&self, x: f32, y: f32, rad: f32, c: u32, a: f32, weight: f32) {
        let rad = rad + weight * 0.5;
        self.border(r(x - rad, y - rad, rad * 2., rad * 2.), rad, c, a, weight);
    }
    pub fn line(&self, x: f32, y: f32, z: f32, w: f32, c: u32, a: f32, width: f32) {
        if (y - w).abs() < 0.001 {
            self.fill(
                r(x.min(z), y - width / 2., (x - z).abs(), width),
                width / 2.,
                c,
                a,
            )
        } else if (x - z).abs() < 0.001 {
            self.fill(
                r(x - width / 2., y.min(w), width, (y - w).abs()),
                width / 2.,
                c,
                a,
            )
        } else {
            self.stroke(&[(x, y), (z, w)], width, color(c, a), false);
        }
    }
    fn shape(&self, s: &str, sz: f32, bold: bool, c: u32) -> ui::ShapedLine {
        let mut font = ui::font("IBM Plex Sans");
        if bold {
            font.weight = ui::FontWeight::MEDIUM;
        }
        let text = ui::SharedString::from(s.replace(['\r', '\n'], " "));
        let run = ui::TextRun {
            len: text.len(),
            font,
            color: color(c, 1.),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        self.frame
            .borrow()
            .0
            .text_system()
            .shape_line(text, px(sz), &[run], None)
    }
    pub fn measure(&self, s: &str, sz: f32) -> f32 {
        self.text_width(s, sz, true)
    }
    pub fn text_width(&self, s: &str, sz: f32, strong: bool) -> f32 {
        self.shape(s, sz, strong, INK).width.into()
    }
    pub fn text(&self, b: R, s: &str, sz: f32, bold: bool, c: u32, align: i32) {
        if s.is_empty() || b.w <= 0. {
            return;
        }
        let line = self.shape(s, sz, bold, c);
        let x = match align {
            1 => b.cx() - f32::from(line.width) * 0.5,
            2 => b.right() - f32::from(line.width),
            _ => b.x,
        };
        let (window, cx) = &mut *self.frame.borrow_mut();
        let snap = |x: f32| px((x * self.dpi).round() / self.dpi);
        let _ = line.paint(
            point(snap(x), snap(b.y)),
            px(b.h),
            ui::TextAlign::Left,
            None,
            window,
            cx,
        );
    }
    fn path(&self, b: PathBuilder, c: impl Into<ui::Background>) {
        if let Ok(p) = b.build() {
            self.frame.borrow_mut().0.paint_path(p, c);
        }
    }
    fn stroke(&self, p: &[(f32, f32)], width: f32, c: impl Into<ui::Background>, dash: bool) {
        if p.len() < 2 {
            return;
        }
        let mut b = PathBuilder::stroke(px(width));
        if dash {
            b = b.dash_array(&[px(2.), px(4.)]);
        }
        b.move_to(point(px(p[0].0), px(p[0].1)));
        for &(x, y) in &p[1..] {
            b.line_to(point(px(x), px(y)))
        }
        self.path(b, c)
    }
    pub fn trace(&self, p: &[(f32, f32)], c: u32, width: f32) {
        if p.len() == 1 {
            self.dot(p[0].0, p[0].1, width * 0.7, c, 1.);
        }
        self.stroke(p, width * 3., color(c, 0.09), false);
        self.stroke(p, width, color(c, 1.), false);
    }
    pub fn stock(&self, p: &[(f32, f32)]) {
        self.stroke(p, 2., color(0x53edc6, 0.93), true)
    }
    pub fn reference(&self, p: &[(f32, f32)]) {
        self.stroke(p, 1.7, color(0xe2e6fa, 0.65), true)
    }
    pub fn curve(&self, p: &[(f32, f32)], plot: R, colors: &[u32]) -> Result<()> {
        if colors.len() < 2 || p.len() < 2 {
            return Ok(());
        }
        let tint = |x: f32| {
            let f = ((x - plot.x) / plot.w).clamp(0., 1.) * (colors.len() - 1) as f32;
            let i = (f as usize).min(colors.len() - 2);
            mix(colors[i], colors[i + 1], f - i as f32)
        };
        for (a, w) in [(0.10, 8.), (1., 2.5)] {
            for seg in p.windows(2) {
                let bg = ui::linear_gradient(
                    90.,
                    ui::linear_color_stop(color(tint(seg[0].0), a), 0.),
                    ui::linear_color_stop(color(tint(seg[1].0), a), 1.),
                );
                self.stroke(seg, w, bg, false);
            }
        }
        Ok(())
    }
    pub fn area(&self, p: &[(f32, f32)], base: f32, top: f32, c: u32) {
        if p.len() < 2 {
            return;
        }
        let mut path = PathBuilder::fill();
        path.move_to(point(px(p[0].0), px(base)));
        for &(x, y) in p {
            path.line_to(point(px(x), px(y)))
        }
        path.line_to(point(px(p.last().unwrap().0), px(base)));
        path.close();
        let ymax = p.iter().map(|v| v.1).fold(base, f32::min);
        let alpha = 0.006 + 0.184 * ((base - ymax) / (base - top).max(1.)).clamp(0., 1.);
        self.path(
            path,
            ui::linear_gradient(
                180.,
                ui::linear_color_stop(color(c, alpha), 0.),
                ui::linear_color_stop(color(c, 0.006), 1.),
            ),
        );
    }

    pub fn panel(&self, b: R) {
        self.fill(b, 22., 0x14151e, 1.);
        self.edge(b, 22., 0x363743, 1.);
        self.line(
            b.x + 22.,
            b.y + 0.6,
            b.right() - 22.,
            b.y + 0.6,
            0xffffff,
            0.055,
            1.,
        );
    }
    pub fn thumb(&self, x: f32, y: f32, c: u32, rad: f32, k: f32) {
        self.dot(x, y, rad + 5. + 3. * k, c, 0.09 + 0.1 * k);
        self.dot(x, y, rad + 2., c, 0.22);
        self.dot(x, y, rad, c, 1.);
        self.dot(x, y - 0.8, rad - 1., mix(c, 0xffffff, 0.48), 1.);
        self.dot(x, y - 1.5, rad * 0.52, 0xffffff, 0.75);
    }
    pub fn icon(&self, x: f32, y: f32, name: &str, size: f32, c: u32) {
        // The GPUI sprite atlas caches each vector mask by path and pixel size.
        macro_rules! svg {
            ($file:literal) => {
                (
                    concat!("icons/", $file, ".svg"),
                    include_bytes!(concat!("../assets/icons/", $file, ".svg")).as_slice(),
                )
            };
        }
        let (key, data) = match name {
            "grid" => svg!("layout-dashboard"),
            "sliders" => svg!("sliders-horizontal"),
            "monitor" => svg!("monitor"),
            "pulse" => svg!("activity"),
            "chip" => svg!("cpu"),
            "gear" => svg!("settings"),
            "curve" => svg!("spline"),
            "fan" => svg!("fan"),
            "usage" => svg!("gauge"),
            "clock" => svg!("clock-3"),
            "memory" => svg!("memory-stick"),
            "therm" => svg!("thermometer"),
            "bolt" => svg!("zap"),
            "power" => svg!("power"),
            "lock" => svg!("lock-keyhole"),
            "unlock" => svg!("lock-keyhole-open"),
            "save" => svg!("save"),
            "check" => svg!("check"),
            "undo" => svg!("undo-2"),
            "redo" => svg!("redo-2"),
            "expand" => svg!("maximize"),
            "shrink" => svg!("minimize"),
            "minus" => svg!("minus"),
            "plus" => svg!("plus"),
            "close" => svg!("x"),
            "max" => svg!("square"),
            "restore" => svg!("copy"),
            "back" => svg!("arrow-left"),
            "detach" => svg!("external-link"),
            "dock" => svg!("panel-top"),
            "flat" => svg!("chart-line"),
            _ => {
                debug_assert!(false, "unknown icon {name}");
                return;
            }
        };
        let (window, cx) = &mut *self.frame.borrow_mut();
        let rect = r(x - size * 0.5, y - size * 0.5, size, size);
        let _ = window.paint_svg(
            bounds(rect),
            key.into(),
            Some(data),
            ui::TransformationMatrix::unit(),
            color(c, 1.),
            cx,
        );
    }
}
