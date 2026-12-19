#![windows_subsystem = "windows"]
#![allow(clippy::too_many_arguments)]
mod app;
mod charts;
#[cfg(test)]
mod checks;
mod floating;
mod gpu;
mod guard;
mod minimize;
mod model;
mod paint;
mod storage;
mod ui;
mod updater;
use app::{App, Id};
use gpui::{self as g, CursorStyle, MouseButton, canvas, div, prelude::*, px, size};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    borrow::Cow,
    cell::RefCell,
    sync::Arc,
    time::{Duration, Instant},
};
use windows::Win32::{Foundation::*, UI::WindowsAndMessaging::*};
fn xy(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}

// The compact native window and the GPUI canvas share a single live data source.
#[derive(Default)]
struct PointerPace {
    last: Option<((i32, i32), Instant)>,
}
impl PointerPace {
    // Windows can repeat a move at the same position after repainting.
    // Only real movement can extend the short high-refresh interval.
    fn moved(&mut self, pos: (i32, i32), now: Instant) {
        if self.last.is_none_or(|(old, _)| old != pos) {
            self.last = Some((pos, now));
        }
    }
    fn interval(&self, hz: u32, interactive: bool, now: Instant) -> Duration {
        let moving = self.active(now);
        let divisor = if moving || interactive {
            1
        } else {
            hz.div_ceil(60)
        };
        Duration::from_secs_f64(divisor as f64 / hz as f64)
    }
    fn active(&self, now: Instant) -> bool {
        self.last
            .is_some_and(|(_, at)| now.saturating_duration_since(at) < Duration::from_millis(280))
    }
}
struct State {
    app: App,
    hwnd: HWND,
    rocket: Arc<g::RenderImage>,
    adapter: String,
    pointer: PointerPace,
    scheduled: bool,
    deadline: Instant,
}
thread_local! {static STATE:RefCell<Option<State>>=const{RefCell::new(None)};}
fn with_state<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|c| f(c.borrow_mut().as_mut().unwrap()))
}
fn action(id: Id, w: &mut g::Window) {
    match id {
        Id::Close => w.remove_window(),
        Id::Max => w.zoom_window(),
        Id::Min => w.minimize_window(),
        Id::Detach => {
            let h = with_state(|v| v.hwnd);
            if let Err(e) = floating::toggle(h) {
                with_state(|v| v.app.say(e.to_string()));
            }
        }
        _ => {}
    }
    if id != Id::Close {
        w.refresh();
    }
}

fn schedule(w: &mut g::Window, cx: &g::App) {
    let pending = with_state(|v| {
        if v.scheduled
            || !v.app.rendering
            || !w.is_visible()
            || unsafe { IsIconic(v.hwnd).as_bool() }
        {
            return false;
        }
        v.scheduled = true;
        true
    });
    if !pending {
        return;
    }
    let early = w.refresh_interval(cx).unwrap_or(Duration::from_millis(5)) / 2;
    w.on_next_frame(move |w, cx| {
        let draw = with_state(|v| {
            v.scheduled = false;
            if !v.app.rendering || unsafe { IsIconic(v.hwnd).as_bool() } {
                return false;
            }
            v.app.interactive
                || v.pointer.active(Instant::now())
                || Instant::now() + early >= v.deadline
        });
        if draw {
            w.refresh();
        } else {
            schedule(w, cx);
        }
    });
}
fn draw(w: &mut g::Window, cx: &mut g::App) {
    let now = Instant::now();
    let (hot, enabled) = with_state(|v| {
        let a = &mut v.app;
        a.maximized = w.is_maximized();
        a.poll();
        a.tick();
        let paint = paint::Paint::new(w, cx, &v.rocket, &v.adapter);
        let _ = a.frame(&paint);
        let hz = w
            .refresh_interval(cx)
            .map(|dt| (1. / dt.as_secs_f64()).round() as u32)
            .filter(|hz| *hz > 0)
            .unwrap_or(60);
        let interval = v.pointer.interval(hz, false, now);
        if a.interactive
            || v.pointer.active(Instant::now())
            || now.saturating_duration_since(v.deadline) > interval
        {
            v.deadline = now + interval;
        } else if now + interval / 3 >= v.deadline {
            v.deadline += interval;
        }
        (a.hot, a.enabled(a.hot))
    });
    w.set_window_cursor_style(match hot {
        Id::Field(_) => CursorStyle::IBeam,
        Id::Node(_) => CursorStyle::OpenHand,
        Id::Plot => CursorStyle::Crosshair,
        Id::Slider(_) => CursorStyle::ResizeLeftRight,
        Id::None => CursorStyle::Arrow,
        _ if enabled => CursorStyle::PointingHand,
        _ => CursorStyle::Arrow,
    });
    floating::frame();
    schedule(w, cx);
}
fn vk(s: &str) -> usize {
    match s {
        "enter" | "return" => 13,
        "tab" => 9,
        "space" => 32,
        "escape" => 27,
        "backspace" => 8,
        "delete" => 46,
        "left" => 37,
        "up" => 38,
        "right" => 39,
        "down" => 40,
        "home" => 36,
        "end" => 35,
        "-" | "subtract" => 189,
        "+" | "=" => 187,
        _ if s.len() == 1 => s.as_bytes()[0].to_ascii_uppercase() as usize,
        _ => 0,
    }
}
struct Ion {
    focus: g::FocusHandle,
}
impl g::Render for Ion {
    fn render(&mut self, _: &mut g::Window, _: &mut g::Context<Self>) -> impl g::IntoElement {
        div().size_full().track_focus(&self.focus)
        .on_key_down(|e,w,_|{
            let k=&e.keystroke;
            let id=with_state(|v|v.app.key(vk(&k.key),k.modifiers.control,k.modifiers.shift));
            action(id,w);
        })
        .child(canvas(|_,_,_|(),|_,_,w,cx|{
            w.on_mouse_event(|e:&g::MouseMoveEvent,p,w,_|{
                if !p.bubble(){return}
                let (x,y)=(f32::from(e.position.x),f32::from(e.position.y));
                let redraw=with_state(|v|{
                    if v.app.mouse==(x,y){return false;}
                    v.pointer.moved(((x*100.) as i32,(y*100.) as i32), Instant::now());
                    let changed=v.app.motion(x,y);
                    if changed {v.app.interactive=true;v.app.rendering=true;}
                    changed || v.app.rendering
                });
                if redraw{w.refresh();}
            });
            w.on_mouse_event(|_:&g::MouseExitEvent,p,w,_|{
                if p.bubble() && with_state(|v|v.app.down==Id::None && v.app.motion(-1.,-1.)){w.refresh();}
            });
            w.on_mouse_event(|e:&g::MouseDownEvent,p,w,_|{
                if !p.bubble() || e.button!=MouseButton::Left{return}
                let (x,y)=(f32::from(e.position.x),f32::from(e.position.y));
                let drag=with_state(|v|{
                    let a=&mut v.app;
                    if y<65. && a.modal.is_none() && a.hit(x,y)==Id::None{return Some(v.hwnd);}
                    a.press(x,y,e.click_count>=2);None
                });
                if let Some(hwnd)=drag{
                    if e.click_count>1 {w.zoom_window();}
                    else {unsafe{
                        let _=windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                        let _=PostMessageW(Some(hwnd),WM_SYSCOMMAND,WPARAM(SC_MOVE as usize+HTCAPTION as usize),LPARAM(0));
                    }}
                } else {w.refresh();}
            });
            w.on_mouse_event(|e:&g::MouseUpEvent,p,w,_|{
                if p.bubble() && e.button==MouseButton::Left{
                    let id=with_state(|v|v.app.release(e.position.x.into(),e.position.y.into()));
                    action(id,w);
                }
            });
            w.on_mouse_event(|e:&g::ScrollEvent,p,w,_|{
                if p.bubble(){
                    with_state(|v|{
                        v.app.motion(e.position.x.into(),e.position.y.into());
                        v.app.wheel(f32::from(e.delta.pixel_delta(px(32.)).y)/32.);
                    });
                    w.refresh();
                }
            });
            draw(w,cx);
        }).size_full())
    }
}
fn main() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--install-update")
    {
        if updater::handoff::helper(&std::env::args().collect::<Vec<_>>()).is_err() {
            std::process::exit(1)
        }
        return;
    }
    if std::env::args_os().any(|s| s == "--simulate-guard" || s == "--guard") {
        if let Err(e) = guard::run(std::env::args_os().any(|s| s == "--simulate-guard")) {
            println!("end {e}")
        }
        return;
    }
    gpui_renderer_d3d11::ion_lightfall::install_lightfall(
        include_bytes!(concat!(env!("OUT_DIR"), "/vertex")),
        include_bytes!(concat!(env!("OUT_DIR"), "/pixel")),
    );
    gpui_platform::application().run(|cx| {
        cx.text_system()
            .add_fonts(vec![
                Cow::Borrowed(include_bytes!("../assets/sans.ttf").as_slice()),
                Cow::Borrowed(include_bytes!(concat!(env!("OUT_DIR"), "/display.ttf")).as_slice()),
            ])
            .expect("DM Sans");
        let names = cx.text_system().all_font_names();
        let find = |s: &str| {
            names
                .iter()
                .find(|n| n.as_str() == s || n.starts_with(&format!("{s} ")))
                .cloned()
                .unwrap_or_else(|| s.into())
        };
        paint::set_fonts(find("DM Sans 9pt"), find("Ion Display"));
        cx.on_window_closed(|cx, _| {
            floating::close();
            cx.quit();
        })
        .detach();
        let bounds = g::Bounds::centered(None, size(px(1180.), px(810.)), cx);
        let open = cx.open_window(
            g::WindowOptions {
                window_bounds: Some(g::WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(970.), px(726.))),
                titlebar: Some(g::TitlebarOptions {
                    title: Some("Ion".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                inactive_frame_interval: None,
                ..Default::default()
            },
            |w, cx| {
                let RawWindowHandle::Win32(handle) =
                    HasWindowHandle::window_handle(w).unwrap().as_raw()
                else {
                    unreachable!()
                };
                let hwnd = HWND(handle.hwnd.get() as _);
                let adapter = w
                    .gpu_specs()
                    .map(|s| s.device_name)
                    .unwrap_or_else(|| "Windows".into());
                let now = Instant::now();
                STATE.with(|slot| {
                    *slot.borrow_mut() = Some(State {
                        app: App::new(hwnd),
                        hwnd,
                        rocket: paint::rocket(),
                        adapter,
                        pointer: PointerPace::default(),
                        scheduled: false,
                        deadline: now,
                    })
                });
                w.on_next_frame(|w, _| {
                    updater::handoff::startup_ready();
                    if with_state(|v| v.app.prefs.0[1])
                        && !std::env::args_os()
                            .any(|a| a == "--update-start" || a == "--update-rollback")
                    {
                        w.minimize_window();
                    }
                });
                w.observe_window_visibility(|visibility, w, _| {
                    if visibility.is_visible() {
                        with_state(|v| {
                            v.deadline = Instant::now();
                            v.app.last = v.deadline;
                            v.app.poll();
                        });
                        w.refresh();
                    }
                })
                .detach();
                w.on_window_should_close(cx, |w, _| {
                    let close = with_state(|v| v.app.close()) == Id::Close;
                    if !close {
                        w.refresh();
                    }
                    close
                });
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    w.focus(&focus, cx);
                    cx.spawn_in(w, async move |_, cx| {
                        let mut memory = minimize::Minimize::default();
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(200))
                                .await;
                            if cx
                                .update(|w, _| {
                                    let minimized = unsafe { IsIconic(hwnd).as_bool() };
                                    memory.tick(minimized);
                                    let updates = with_state(|v| {
                                        v.app
                                            .update_dirty
                                            .swap(false, std::sync::atomic::Ordering::Acquire)
                                    });
                                    if updates && with_state(|v| v.app.restart_update()) {
                                        w.remove_window();
                                        return;
                                    }
                                    let redraw = with_state(|v| {
                                        let a = &mut v.app;
                                        let stale = a.stale;
                                        a.poll();
                                        let sample = stale != a.stale;
                                        if sample {
                                            floating::refresh();
                                        }
                                        a.tick() || updates || sample && !a.rendering
                                    });
                                    if redraw && w.is_visible() && !minimized {
                                        w.refresh();
                                    }
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                    })
                    .detach();
                    Ion { focus }
                })
            },
        );
        cx.spawn(async move |cx| {
            open.await.expect("Ion window");
            if !with_state(|v| v.app.prefs.0[1]) {
                cx.update(|cx| cx.activate(true));
            }
        })
        .detach();
    });
}
