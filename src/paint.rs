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
        let mut font = ui::font(FONTS.get().expect("fonts installed")[usize::from(bold)].clone());
        if bold {
            font.weight = ui::FontWeight::BOLD;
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
        self.shape(s, sz, true, INK).width.into()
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
        let k = size / 24.;
        let w = 1.7 * k;
        let stroke = |v: &[(f32, f32)]| {
            let mut prev = None;
            for &(a, b) in v {
                let u = x + (a - 12.) * k;
                let z = y + (b - 12.) * k;
                if let Some((i, j)) = prev {
                    self.line(i, j, u, z, c, 1., w)
                }
                self.dot(u, z, w / 2., c, 1.);
                prev = Some((u, z))
            }
        };
        let ring = |a: f32, b: f32, d: f32| {
            self.ring(x + (a - 12.) * k, y + (b - 12.) * k, d * k, c, 1., w)
        };
        match name {
            "lock" | "unlock" => {
                let body = r(x - 8. * k, y - 1. * k, 16. * k, 11. * k);
                self.edge(body, 2.5 * k, c, 1.);
                stroke(&[
                    (7., 11.),
                    (7., 7.),
                    (7.5, 5.),
                    (9., 3.5),
                    (11., 2.7),
                    (13., 2.7),
                    (15., 3.5),
                    (16.5, 5.),
                    (17., 7.),
                ]);
                if name == "lock" {
                    stroke(&[(17., 7.), (17., 11.)]);
                }
                stroke(&[(12., 15.), (12., 18.)])
            }
            "gear" => {
                let mut pts = vec![];
                for i in 0..8 {
                    for (a, d) in [
                        (-0.29, 7.1),
                        (-0.20, 7.6),
                        (-0.15, 9.4),
                        (0.15, 9.4),
                        (0.20, 7.6),
                        (0.29, 7.1),
                    ] {
                        let angle = i as f32 * std::f32::consts::FRAC_PI_4 + a;
                        pts.push((12. + d * angle.cos(), 12. + d * angle.sin()))
                    }
                }
                pts.push(pts[0]);
                stroke(&pts);
                ring(12., 12., 3.1)
            }
            "grid" => {
                for a in [-5., 5.] {
                    for b in [-5., 5.] {
                        self.edge(
                            r(x + (a - 3.75) * k, y + (b - 3.75) * k, 7.5 * k, 7.5 * k),
                            1.7 * k,
                            c,
                            1.,
                        )
                    }
                }
            }
            "chip" => {
                self.edge(r(x - 7. * k, y - 7. * k, 14. * k, 14. * k), 3., c, 1.);
                self.edge(r(x - 3. * k, y - 3. * k, 6. * k, 6. * k), 1., c, 1.);
                for a in [9., 15.] {
                    for (b, e) in [(2., 5.), (19., 22.)] {
                        stroke(&[(a, b), (a, e)]);
                        stroke(&[(b, a), (e, a)])
                    }
                }
            }
            "clock" => {
                ring(12., 12., 9.);
                stroke(&[(12., 6.), (12., 12.), (16., 14.)])
            }
            "memory" => {
                stroke(&[(3., 6.), (21., 6.), (21., 17.), (3., 17.), (3., 6.)]);
                for i in [7., 12., 17.] {
                    stroke(&[(i, 10.), (i, 13.)]);
                    stroke(&[(i, 17.), (i, 19.)])
                }
            }
            "bolt" => stroke(&[
                (14., 2.),
                (4., 14.),
                (11., 14.),
                (10., 22.),
                (20., 9.5),
                (13., 9.5),
                (14., 2.),
            ]),
            "therm" => {
                stroke(&[
                    (9., 14.),
                    (9., 5.),
                    (10., 3.),
                    (12., 2.5),
                    (14., 3.),
                    (15., 5.),
                    (15., 14.),
                    (16.5, 16.),
                    (16., 19.),
                    (14., 21.),
                    (10., 21.),
                    (8., 19.),
                    (7.5, 16.),
                    (9., 14.),
                ]);
                stroke(&[(12., 11.), (12., 17.)])
            }
            "pulse" => stroke(&[
                (2., 12.),
                (6., 12.),
                (10., 3.),
                (14., 21.),
                (18., 12.),
                (22., 12.),
            ]),
            "curve" => {
                stroke(&[
                    (3., 17.),
                    (7., 16.),
                    (10., 13.),
                    (14., 8.),
                    (17., 6.),
                    (21., 6.),
                ]);
                ring(4., 17., 2.);
                ring(20., 6., 2.)
            }
            "sliders" => {
                for (u, v) in [(8., 7.), (16., 17.)] {
                    stroke(&[(3., v), (u - 2., v)]);
                    ring(u, v, 2.5);
                    stroke(&[(u + 2., v), (21., v)])
                }
            }
            "monitor" => {
                stroke(&[(3., 4.), (21., 4.), (21., 17.), (3., 17.), (3., 4.)]);
                stroke(&[(8., 21.), (16., 21.)]);
                stroke(&[(12., 17.), (12., 21.)])
            }
            "save" => {
                stroke(&[
                    (4., 3.),
                    (16., 3.),
                    (21., 8.),
                    (21., 21.),
                    (4., 21.),
                    (4., 3.),
                ]);
                stroke(&[(8., 3.), (8., 9.), (16., 9.), (16., 3.)]);
                stroke(&[(8., 21.), (8., 14.), (17., 14.), (17., 21.)])
            }
            "check" => stroke(&[(4., 12.), (10., 18.), (21., 6.)]),
            "undo" | "redo" => {
                let f = |a| if name == "undo" { a } else { 24. - a };
                stroke(&[(f(9.), 4.), (f(3.), 10.), (f(9.), 16.)]);
                stroke(&[
                    (f(4.), 10.),
                    (f(15.), 10.),
                    (f(19.), 12.),
                    (f(21.), 15.),
                    (f(21.), 19.),
                ])
            }
            "expand" | "shrink" => {
                for (a, b) in [(1., 1.), (-1., -1.), (1., -1.), (-1., 1.)] {
                    let (q, t) = if name == "expand" { (8., 3.) } else { (3., 8.) };
                    stroke(&[
                        (12. + a * t, 12. + b * q),
                        (12. + a * q, 12. + b * q),
                        (12. + a * q, 12. + b * t),
                    ])
                }
            }
            "plus" => {
                stroke(&[(4., 12.), (20., 12.)]);
                stroke(&[(12., 4.), (12., 20.)])
            }
            "minus" => stroke(&[(4., 12.), (20., 12.)]),
            "close" => {
                stroke(&[(5., 5.), (19., 19.)]);
                stroke(&[(5., 19.), (19., 5.)])
            }
            "max" => stroke(&[(5., 5.), (19., 5.), (19., 19.), (5., 19.), (5., 5.)]),
            "restore" => {
                stroke(&[(4., 8.), (16., 8.), (16., 20.), (4., 20.), (4., 8.)]);
                stroke(&[(8., 7.), (8., 4.), (20., 4.), (20., 16.), (17., 16.)])
            }
            "flat" => stroke(&[(3., 19.), (10., 9.), (22., 9.)]),
            "fan" => {
                ring(12., 12., 2.);
                for i in 0..3 {
                    let a = i as f32 * std::f32::consts::TAU / 3.;
                    let mut v = vec![];
                    for (u, b) in [
                        (0., -2.),
                        (1., -7.),
                        (4., -9.),
                        (7., -7.),
                        (8., -4.),
                        (5., -4.),
                        (2., -1.),
                    ] {
                        v.push((
                            12. + a.cos() * u - a.sin() * b,
                            12. + a.sin() * u + a.cos() * b,
                        ))
                    }
                    stroke(&v)
                }
            }
            "power" => {
                let v: Vec<_> = (0..27)
                    .map(|i| {
                        let a = 0.6 + i as f32 * 5.08 / 26.;
                        (12. + a.sin() * 9., 12. - a.cos() * 9.)
                    })
                    .collect();
                stroke(&v);
                stroke(&[(12., 2.), (12., 11.)])
            }
            "back" => {
                stroke(&[(10., 5.), (3., 12.), (10., 19.)]);
                stroke(&[(4., 12.), (21., 12.)])
            }
            _ => {}
        }
    }
}

// DirectWrite may append an optical size (14pt) to a registered family.
static FONTS: std::sync::OnceLock<[ui::SharedString; 2]> = std::sync::OnceLock::new();
pub fn set_fonts(normal: String, strong: String) {
    FONTS.get_or_init(|| [normal.into(), strong.into()]);
}
