//! Independent top-level tool window. No access to other processes or their graphics.
//! GDI keeps the monitor usable without keeping the main swap chain resident.
use crate::{STATE, gpu::*, paint::*, storage};
use std::cell::RefCell;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::*,
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::*,
};
const WIDTH: i32 = 308;
const HEIGHT: i32 = 281;
// The detached window uses GDI, which cannot see GPUI's DirectWrite collection.
// Memory-backed fonts are private to Ion and released when the window closes.
struct MonitorFonts([HANDLE; 2]);
impl MonitorFonts {
    fn load() -> Self {
        Self(FONTS.map(|bytes| {
            let mut count = 0;
            unsafe {
                AddFontMemResourceEx(
                    bytes.as_ptr().cast(),
                    bytes.len() as u32,
                    None,
                    &raw mut count,
                )
            }
        }))
    }
}
impl Drop for MonitorFonts {
    fn drop(&mut self) {
        for handle in self.0 {
            if !handle.is_invalid() {
                let _ = unsafe { RemoveFontMemResourceEx(handle) };
            }
        }
    }
}
#[derive(Default)]
struct Mini {
    _fonts: Option<MonitorFonts>,
    h: HWND,
    hover: u8,
    held: u8,
    focus: u8,
    pin: bool,
}
thread_local! {static MINI:RefCell<Mini>=RefCell::new(Mini::default());}
pub fn active() -> bool {
    MINI.with(|m| !m.borrow().h.is_invalid())
}
pub fn refresh() {
    MINI.with(|s| {
        let h = s.borrow().h;
        if !h.is_invalid() {
            unsafe {
                let _ = InvalidateRect(Some(h), None, false);
            }
        }
    })
}
pub fn close() {
    let h = MINI.with(|s| s.borrow().h);
    if !h.is_invalid() {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}
pub fn toggle(main: HWND) -> Result<()> {
    if active() {
        close();
        return Ok(());
    }
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = w!("Ion.Compact.Monitor");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as _,
            lpfnWndProc: Some(wnd),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let mut area = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as _,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(MonitorFromWindow(main, MONITOR_DEFAULTTONEAREST), &mut area);
        let dpi = GetDpiForWindow(main) as i32;
        let (w, h) = (WIDTH * dpi / 96, HEIGHT * dpi / 96);
        let mut x = area.rcWork.right - w - 22;
        let mut y = area.rcWork.top + 22;
        if let Some((px, py)) = storage::placement() {
            let q = RECT {
                left: px,
                top: py,
                right: px.saturating_add(w),
                bottom: py.saturating_add(h),
            };
            let mon = MonitorFromRect(&q, MONITOR_DEFAULTTONULL);
            if !mon.is_invalid() && GetMonitorInfoW(mon, &mut area).as_bool() {
                x = px.clamp(
                    area.rcWork.left,
                    (area.rcWork.right - w).max(area.rcWork.left),
                );
                y = py.clamp(
                    area.rcWork.top,
                    (area.rcWork.bottom - h).max(area.rcWork.top),
                );
            }
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!("Ion Monitor"),
            WS_POPUP | WS_SYSMENU,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(instance),
            None,
        )?;
        MINI.with(|s| {
            *s.borrow_mut() = Mini {
                h: hwnd,
                _fonts: Some(MonitorFonts::load()),
                ..Default::default()
            }
        });
        for (k, n) in [
            (DWMWA_WINDOW_CORNER_PREFERENCE, 2i32),
            (DWMWA_USE_IMMERSIVE_DARK_MODE, 1),
            (DWMWA_BORDER_COLOR, 0x514540),
        ] {
            let _ = DwmSetWindowAttribute(hwnd, k, (&n as *const i32).cast(), 4);
        }
        let d = GetDpiForWindow(hwnd) as i32;
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            WIDTH * d / 96,
            HEIGHT * d / 96,
            SWP_NOZORDER | SWP_NOMOVE | SWP_NOACTIVATE,
        );
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    Ok(())
}
fn color(v: u32) -> COLORREF {
    COLORREF(((v & 255) << 16) | (v & 0xff00) | (v >> 16))
}
// Rasterize only the small plots between sensor updates. Coverage is the
// maximum across adjacent segments so no seams survive at fractional DPI.
fn spark(dc: HDC, app: &crate::App, i: usize, row: i32, dpi: f32, phase: f32) {
    let k = |v: f32| (v * dpi).round() as i32;
    let (w, h) = (k(54.), k(26.));
    let trace = crate::charts::Trace::new(
        &app.history,
        i,
        r(3. * dpi, 4. * dpi, 48. * dpi, 18. * dpi),
        app.peaks[i],
        24,
        phase,
    );
    let mut cover = vec![0f32; (w * h) as usize];
    let mut segment = |(x, y): (f32, f32), (u, v): (f32, f32), rad: f32| {
        let pad = rad + 0.5;
        let (dx, dy) = (u - x, v - y);
        let length = (dx * dx + dy * dy).max(0.0001);
        for j in ((y.min(v) - pad) as i32).max(0)..((y.max(v) + pad).ceil() as i32).min(h) {
            for k in ((x.min(u) - pad) as i32).max(0)..((x.max(u) + pad).ceil() as i32).min(w) {
                let (a, b) = (k as f32 + 0.5 - x, j as f32 + 0.5 - y);
                let t = ((a * dx + b * dy) / length).clamp(0., 1.);
                let r2 = (a - t * dx).powi(2) + (b - t * dy).powi(2);
                let cell = &mut cover[(w * j + k) as usize];
                *cell = cell.max((pad - r2.sqrt()).min(1.));
            }
        }
    };
    for run in &trace.runs {
        for pair in run.windows(2) {
            segment(pair[0], pair[1], 0.88 * dpi)
        }
        if run.len() == 1 {
            segment(run[0], run[0], dpi)
        }
    }
    if let Some(tip) = trace.tip {
        segment(tip, tip, 1.65 * dpi)
    }
    let pixels: Vec<u32> = cover
        .iter()
        .map(|&a| {
            if a > 0. {
                mix(0x12141d, COLORS[i], a)
            } else {
                0x12141d
            }
        })
        .collect();
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: top-down 32-bit pixels have a DWORD-aligned stride of 4*w.
    unsafe {
        StretchDIBits(
            dc,
            k(141.),
            k(row as f32 + 3.),
            w,
            h,
            0,
            0,
            w,
            h,
            Some(pixels.as_ptr().cast()),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
}

fn invalidate_plots(h: HWND) {
    unsafe {
        let d = GetDpiForWindow(h) as f32 / 96.;
        let rc = RECT {
            left: (140. * d) as i32,
            right: (196. * d).ceil() as i32,
            top: (46. * d) as i32,
            bottom: (274. * d).ceil() as i32,
        };
        let _ = InvalidateRect(Some(h), Some(&rc), false);
    }
}
pub fn frame() {
    let h = MINI.with(|s| s.borrow().h);
    if h.is_invalid() {
        return;
    }
    let animate = STATE.with(|s| {
        s.try_borrow().is_ok_and(|state| {
            state.as_ref().is_some_and(|win| {
                win.app.rendering
                    && win.app.phase() < 1.
                    && crate::charts::changing(&win.app.history, 0..7)
            })
        })
    });
    if animate {
        invalidate_plots(h);
        unsafe {
            let _ = UpdateWindow(h);
        }
    }
}
fn draw(h: HWND, m: &Mini, dpi: f32) {
    // All selected objects are restored before deletion. Use a single small backing bitmap for each sample.
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let screen = BeginPaint(h, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(h, &mut rc);
        let dc = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, rc.right, rc.bottom);
        let old = SelectObject(dc, bmp.into());
        let k = |n: i32| (n as f32 * dpi).round() as i32;
        let rect = |x: i32, y: i32, w: i32, z: i32| RECT {
            left: k(x),
            top: k(y),
            right: k(x + w),
            bottom: k(y + z),
        };
        let fill = |b: RECT, c: u32| {
            let brush = CreateSolidBrush(color(c));
            FillRect(dc, &b, brush);
            let _ = DeleteObject(brush.into());
        };
        let text = |s: &str, mut b: RECT, sz: i32, bold: bool, c: u32, right: bool| {
            let f = CreateFontW(
                -k(sz),
                0,
                0,
                0,
                if bold { 500 } else { 400 },
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                // GDI uses the legacy family name for the medium file.
                if bold {
                    w!("IBM Plex Sans Medm")
                } else {
                    w!("IBM Plex Sans")
                },
            );
            let orig = SelectObject(dc, f.into());
            SetTextColor(dc, color(c));
            SetBkMode(dc, TRANSPARENT);
            DrawTextW(
                dc,
                &mut s.encode_utf16().collect::<Vec<_>>(),
                &mut b,
                DT_SINGLELINE | DT_VCENTER | if right { DT_RIGHT } else { DT_LEFT },
            );
            SelectObject(dc, orig);
            let _ = DeleteObject(f.into());
        };
        let line = |pairs: &[(i32, i32)], c: u32| {
            let pen = CreatePen(PS_SOLID, k(2), color(c));
            let prev = SelectObject(dc, pen.into());
            let _ = Polyline(
                dc,
                &pairs
                    .iter()
                    .map(|&(x, y)| POINT { x: k(x), y: k(y) })
                    .collect::<Vec<_>>(),
            );
            SelectObject(dc, prev);
            let _ = DeleteObject(pen.into());
        };
        let partial =
            ps.rcPaint.left >= k(139) && ps.rcPaint.right <= k(197) && ps.rcPaint.top >= k(45);
        fill(rc, 0x12141d);
        if !partial {
            fill(rect(0, 0, WIDTH, 43), 0x1b1e29);
            text(
                if m.pin {
                    "Ion   ·   Pinned"
                } else {
                    "Ion   ·   Monitor"
                },
                rect(15, 0, 145, 43),
                15,
                true,
                INK,
                false,
            );
            for i in 1..=2 {
                let x = if i == 1 { 207 } else { 267 };
                let hover = m.hover == i || m.focus == i;
                if hover {
                    fill(
                        rect(x, 6, if i == 1 { 58 } else { 34 }, 30),
                        if m.held == i { 0x353e50 } else { 0x293242 },
                    )
                }
                if i == 1 {
                    text(
                        if m.pin { "Unpin" } else { "Pin" },
                        rect(213, 0, 46, 43),
                        14,
                        true,
                        if m.pin || hover { ACC } else { DIM },
                        false,
                    )
                } else {
                    line(&[(278, 16), (289, 27)], if hover { PINK } else { DIM });
                    line(&[(278, 27), (289, 16)], if hover { PINK } else { DIM })
                }
            }
        }
        STATE.with(|s| {
            let Ok(state) = s.try_borrow() else { return };
            if let Some(win) = state.as_ref() {
                let app = &win.app;
                let phase = app.phase();
                if phase < 1.
                    && (crate::tray::inactive(win.hwnd) || !app.rendering)
                    && crate::charts::changing(&app.history, 0..7)
                {
                    SetTimer(Some(h), 2, USER_TIMER_MINIMUM, None);
                } else {
                    let _ = KillTimer(Some(h), 2);
                }
                for (row, i) in [4, 3, 0, 1, 2, 5, 6].into_iter().enumerate() {
                    let y = 49 + row as i32 * 32;
                    spark(dc, app, i, y, dpi, phase);
                    if partial {
                        continue;
                    }
                    let value = app.sample.val[i]
                        .map_or("—".to_owned(), |v| format!("{} {}", v, UNITS[i]));
                    let c = COLORS[i];
                    fill(rect(15, y + 10, 3, 13), c);
                    text(LABELS[i], rect(26, y, 112, 32), 13, false, 0xd7d9e4, false);
                    text(&value, rect(195, y, 96, 32), 14, true, INK, true);
                }
            }
        });
        let _ = BitBlt(screen, 0, 0, rc.right, rc.bottom, Some(dc), 0, 0, SRCCOPY);
        SelectObject(dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
        let _ = EndPaint(h, &ps);
    }
}
fn hit(x: i32, y: i32, d: f32) -> u8 {
    let (x, y) = (x as f32 / d, y as f32 / d);
    if y < 44. && x >= 266. {
        2
    } else if y < 44. && x >= 202. {
        1
    } else {
        0
    }
}
unsafe extern "system" fn wnd(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let d = GetDpiForWindow(h) as f32 / 96.;
        let (x, y) = super::xy(l);
        let id = hit(x, y, d);
        let mut act = 0;
        match msg {
            WM_NCCALCSIZE | WM_ERASEBKGND => return LRESULT(0),
            WM_NCHITTEST => {
                let mut p = POINT { x, y };
                let _ = ScreenToClient(h, &mut p);
                return LRESULT(if hit(p.x, p.y, d) == 0 {
                    HTCAPTION
                } else {
                    HTCLIENT
                } as _);
            }
            WM_DPICHANGED => {
                let b = &*(l.0 as *const RECT);
                let _ = SetWindowPos(
                    h,
                    None,
                    b.left,
                    b.top,
                    (WIDTH as f32 * d) as _,
                    (HEIGHT as f32 * d) as _,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            WM_TIMER if w.0 == 2 => {
                invalidate_plots(h);
                return LRESULT(0);
            }
            WM_PAINT => {
                MINI.with(|s| draw(h, &s.borrow(), d));
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as _,
                    dwFlags: TME_LEAVE,
                    hwndTrack: h,
                    ..Default::default()
                };
                let _ = TrackMouseEvent(&mut track);
                if MINI.with(|s| {
                    let mut m = s.borrow_mut();
                    let same = m.hover == id;
                    m.hover = id;
                    same
                }) {
                    return LRESULT(0);
                }
            }
            0x02a3 => MINI.with(|s| s.borrow_mut().hover = 0),
            WM_LBUTTONDOWN => {
                MINI.with(|s| s.borrow_mut().held = id);
                SetCapture(h);
            }
            WM_LBUTTONUP => {
                MINI.with(|s| {
                    let mut m = s.borrow_mut();
                    if m.held == id {
                        act = id
                    }
                    m.held = 0
                });
                let _ = ReleaseCapture();
            }
            WM_KEYDOWN => match w.0 {
                27 => act = 2,
                80 => act = 1,
                9 => MINI.with(|s| {
                    let mut m = s.borrow_mut();
                    m.focus = m.focus % 2 + 1
                }),
                13 | 32 => act = MINI.with(|s| s.borrow().focus),
                _ => {}
            },
            WM_EXITSIZEMOVE => {
                let mut rc = RECT::default();
                if GetWindowRect(h, &mut rc).is_ok() {
                    storage::position(rc.left, rc.top)
                }
            }
            WM_DESTROY => {
                MINI.with(|s| *s.borrow_mut() = Mini::default());
                STATE.with(|s| {
                    if let Ok(state) = s.try_borrow()
                        && let Some(app) = state.as_ref()
                    {
                        let _ = PostMessageW(Some(app.hwnd), WM_APP + 8, WPARAM(0), LPARAM(0));
                    }
                });
                return LRESULT(0);
            }
            _ => return DefWindowProcW(h, msg, w, l),
        }
        if act == 2 {
            close();
            return LRESULT(0);
        }
        if act == 1 {
            let pin = !MINI.with(|s| s.borrow().pin);
            if SetWindowPos(
                h,
                Some(if pin { HWND_TOPMOST } else { HWND_NOTOPMOST }),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
            .is_ok()
            {
                MINI.with(|s| s.borrow_mut().pin = pin);
            }
        }
        let _ = InvalidateRect(Some(h), None, false);
        LRESULT(0)
    }
}
