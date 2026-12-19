use crate::{
    gpu::{Card, Sample},
    guard::{self, Session},
    model::*,
    paint::*,
    storage::{self, Prefs},
};
use std::{
    collections::{HashMap, VecDeque},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};
use windows::Win32::{Foundation::*, UI::WindowsAndMessaging::*};
use windows::core::BOOL;
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Id {
    #[default]
    None,
    Detach,
    Metric(usize),
    Series,
    Nav(usize),
    Cog,
    Min,
    Max,
    Close,
    Tab(usize),
    Undo,
    Redo,
    Expand,
    Plot,
    Node(usize),
    Plus,
    Minus,
    Flat,
    Field(usize),
    Slider(usize),
    Mode(usize),
    Slot(usize),
    Save,
    Lock,
    Step(i32),
    Limits(bool),
    Reset,
    ResetMenu,
    ResetProfile,
    ResetStock,
    StockOverlay,
    Update,
    Apply,
    Toggle(usize),
    Cancel,
    Ok,
    Back,
    End,
}
#[derive(PartialEq, Clone, Copy)]
pub enum Modal {
    Review,
    Trial,
    Overwrite,
    Replace,
    Quit,
}
#[derive(Clone)]
pub struct Hit {
    pub id: Id,
    pub b: R,
    pub label: String,
    pub enabled: bool,
}
enum Feed {
    Board(Box<Board>),
    Current(Option<Vec<(i32, i32)>>),
    Problem(String),
    Sample(Sample, bool),
}
pub struct Anim {
    pub hot: f32,
    pub down: f32,
}
#[derive(Clone, Copy, Default)]
pub struct Graph {
    pub b: R,
    pub x0: f32,
    pub x1: f32,
    pub y0: f32,
    pub y1: f32,
}
impl Graph {
    pub fn px(self, x: i32) -> f32 {
        self.b.x + self.b.w * (x as f32 - self.x0) / (self.x1 - self.x0)
    }
    pub fn py(self, y: i32) -> f32 {
        self.b.bottom() - self.b.h * (y as f32 - self.y0) / (self.y1 - self.y0)
    }
    pub fn values(self, x: f32, y: f32) -> (i32, i32) {
        (
            (self.x0 + (x - self.b.x) / self.b.w * (self.x1 - self.x0)).round() as i32,
            (self.y0 + (self.b.bottom() - y) / self.b.h * (self.y1 - self.y0)).round() as i32,
        )
    }
}
#[derive(Clone)]
pub struct Edit {
    pub d: Draft,
    pub selected: [usize; 2],
}
pub struct App {
    pub reset_open: bool,
    pub show_stock: bool,
    pub updates: crate::updater::Shared,
    pub update_tx: mpsc::Sender<crate::updater::Action>,
    pub update_dirty: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub board: Option<Box<Board>>,
    pub edit: Option<Edit>,
    pub undo: Vec<Edit>,
    pub redo: Vec<Edit>,
    pub history: VecDeque<Sample>,
    pub sample: Sample,
    pub blocked: bool,
    pub problem: String,
    pub prefs: Prefs,
    pub sys: [String; 4],
    pub slots: [bool; 5],
    pub slot: usize,
    pub locked: bool,
    pub step: i32,
    pub limits: bool,
    pub current: Option<Vec<(i32, i32)>>,
    pub peaks: [i32; 10],
    pub pending: usize,
    pub metric: usize,
    pub page: usize,
    pub prior: usize,
    pub tab: usize,
    pub expanded: bool,
    pub maximized: bool,
    pub hits: Vec<Hit>,
    pub hot: Id,
    pub down: Id,
    pub focus: Id,
    pub anim: HashMap<Id, Anim>,
    pub mouse: (f32, f32),
    grab: (f32, f32),
    before: Option<Edit>,
    pub input: Option<(usize, String, bool)>,
    pub graph: Graph,
    pub tracks: [R; 6],
    pub zoom: f32,
    pub center: f32,
    pub modal: Option<Modal>,
    pub notice: String,
    pub notice_time: Instant,
    pub session: Option<Session>,
    pub dry: bool,
    pub last: Instant,
    pub hover_time: Instant,
    pub fade: f32,
    pub travel: f32,
    pub reduced: bool,
    pub rendering: bool,
    pub interactive: bool,
    pub tool: bool,
    pub width: f32,
    pub height: f32,
    rx: Receiver<Feed>,
    pub stale: Instant,
    pub ready: bool,
    pub last_beat: Instant,
    pub panel_out: bool,
    pub panel_alpha: f32,
}
fn feed(window: isize) -> Receiver<Feed> {
    let (tx, rx) = mpsc::sync_channel(4);
    std::thread::spawn(move || {
        let push = |msg| {
            if tx.send(msg).is_err() {
                return false;
            }
            unsafe {
                PostMessageW(Some(HWND(window as _)), WM_APP + 7, WPARAM(0), LPARAM(0)).is_ok()
            }
        };
        let c = match Card::open() {
            Ok(c) => c,
            Err(e) => {
                push(Feed::Problem(e));
                return;
            }
        };
        let layout = match Board::read(&c) {
            Ok(b) => {
                let mask = b.mask;
                push(Feed::Board(Box::new(b)));
                Some(mask)
            }
            Err(e) => {
                push(Feed::Problem(e));
                None
            }
        };
        let mut blocked = guard::conflict();
        let mut curve_due = false;
        for n in 0u32.. {
            let at = Instant::now();
            if n % 5 == 4 {
                blocked = guard::conflict();
            }
            // Only the main editor needs the driver curve. Keep the regular
            // live samples for history and the independent compact monitor.
            // Coalesce any missed curve reads into the first poll after restore.
            curve_due |= n % 3 == 2;
            if curve_due
                && !unsafe { IsIconic(HWND(window as _)).as_bool() }
                && let Some(mask) = layout
            {
                curve_due = false;
                push(Feed::Current(Board::current(&c, &mask).ok()));
            }
            if !push(Feed::Sample(c.sample(), blocked)) {
                break;
            }
            std::thread::sleep(Duration::from_secs(1).saturating_sub(at.elapsed()));
        }
    });
    rx
}
impl App {
    pub fn new(hwnd: HWND) -> Self {
        let t = Instant::now();
        let mut motion = BOOL::from(true);
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&mut motion as *mut BOOL).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        let update_dirty = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let changed = update_dirty.clone();
        let (updates, update_tx) = crate::updater::start(move || {
            changed.store(true, std::sync::atomic::Ordering::Release)
        });
        Self {
            reset_open: false,
            show_stock: false,
            updates,
            update_tx,
            update_dirty,
            board: None,
            edit: None,
            undo: vec![],
            redo: vec![],
            history: VecDeque::with_capacity(120),
            sample: Sample::default(),
            blocked: true,
            problem: "Reading the NVIDIA driver…".into(),
            prefs: Prefs::read(),
            sys: storage::system(),
            slots: storage::profiles(),
            slot: 0,
            locked: storage::locked(),
            step: storage::step(),
            limits: false,
            peaks: [0; 10],
            current: None,
            pending: 0,
            metric: 4,
            page: 4,
            prior: 4,
            tab: 0,
            expanded: false,
            maximized: false,
            hits: vec![],
            hot: Id::None,
            down: Id::None,
            focus: Id::None,
            anim: HashMap::new(),
            mouse: (-1., -1.),
            grab: (0., 0.),
            before: None,
            input: None,
            graph: Graph::default(),
            tracks: [R::default(); 6],
            zoom: 1.,
            center: 895.,
            modal: None,
            notice: String::new(),
            notice_time: t,
            session: None,
            dry: storage::rehearsal(),
            last: t,
            hover_time: t,
            fade: 0.,
            travel: 0.,
            reduced: !motion.as_bool(),
            rendering: true,
            interactive: false,
            tool: false,
            width: 0.,
            height: 0.,
            rx: feed(hwnd.0 as isize),
            stale: t,
            ready: false,
            last_beat: t,
            panel_out: false,
            panel_alpha: 0.,
        }
    }
    pub fn poll(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Feed::Board(b) => {
                    self.edit = Some(Edit {
                        selected: [b.initial.lines[0].nearest(895), 2],
                        d: b.initial.clone(),
                    });
                    self.current = Some(b.base.clone());
                    self.board = Some(b);
                    self.problem.clear()
                }
                Feed::Problem(e) => self.problem = e,
                Feed::Current(curve) => {
                    self.current = curve
                        .filter(|c| c.iter().map(|p| p.0).eq(self.b().base.iter().map(|p| p.0)))
                }
                Feed::Sample(s, blocked) => {
                    if self.stale.elapsed().as_secs() > 4 {
                        self.history.clear();
                    }
                    if self.history.len() >= 62 {
                        self.history.pop_front();
                    }
                    self.history.push_back(s.clone());
                    for (channel, top) in self.peaks.iter_mut().enumerate() {
                        *top = crate::charts::ceiling(&self.history, channel, *top);
                    }
                    self.sample = s;
                    self.blocked = blocked;
                    self.stale = Instant::now();
                    self.ready = true;
                }
            }
        }
    }
    pub fn phase(&self) -> f32 {
        if self.reduced || self.prefs.0[3] || self.history.len() < 2 || !self.ready {
            1.
        } else {
            self.stale.elapsed().as_secs_f32().min(1.)
        }
    }
    pub fn tick(&mut self) -> bool {
        let mut changed = false;
        if self.stale.elapsed().as_secs() > 4 && self.ready {
            self.ready = false;
            self.sample = Sample::default();
            changed = true;
        }
        if !self.notice.is_empty()
            && self.notice_time.elapsed().as_secs() > 5
            && !self.notice.contains("unverified")
        {
            self.notice.clear();
            changed = true
        }
        if !self.tool
            && self.hot != Id::None
            && self.down == Id::None
            && self.hover_time.elapsed().as_millis() >= 650
        {
            self.tool = true;
            changed = true
        }
        if let Some(session) = &mut self.session {
            if self.last_beat.elapsed().as_millis() > 720 {
                session.signal("beat");
                self.last_beat = Instant::now()
            }
            let mut done = None;
            loop {
                match session.events.try_recv() {
                    Ok(msg) if msg == "trial" => {
                        session.until = Some(Instant::now() + Duration::from_secs(15));
                    }
                    Ok(msg) if msg == "kept" => {
                        session.kept = true;
                        self.panel_out = true;
                        changed = true
                    }
                    Ok(msg) => {
                        done = Some(msg.trim_start_matches("end ").to_owned());
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        done =
                            Some("Guard stopped. Restore unverified. Check GPU and fans.".into());
                        break;
                    }
                    _ => break,
                }
            }
            if self.modal == Some(Modal::Trial) {
                changed = true
            }
            if let Some(msg) = done {
                self.session = None;
                self.panel_out = true;
                self.say(msg);
                changed = true
            }
        }
        changed
    }
    pub fn e(&self) -> &Edit {
        self.edit.as_ref().unwrap()
    }
    pub fn b(&self) -> &Board {
        self.board.as_ref().unwrap()
    }
    pub fn line(&self) -> &Line {
        &self.e().d.lines[self.tab]
    }
    pub fn sel(&self) -> usize {
        self.e().selected[self.tab]
    }
    pub fn dirty(&self) -> bool {
        self.edit.is_some() && self.e().d != self.b().initial
    }
    pub fn say(&mut self, s: impl Into<String>) {
        self.notice = s.into();
        self.notice_time = Instant::now();
        self.tool = false
    }
    fn goto(&mut self, n: usize) {
        if self.page != n {
            if self.page != 3 {
                self.prior = self.page
            }
            self.page = n;
            self.fade = 1.;
            self.focus = Id::None;
            self.hot = Id::None;
            self.tool = false;
        }
    }
    fn remember(&mut self, before: Edit) {
        if self.e().d != before.d {
            if self.undo.len() >= 80 {
                self.undo.remove(0);
            }
            self.undo.push(before);
            self.redo.clear()
        }
    }
    fn history(&mut self, back: bool) {
        if self.session.is_some() {
            return;
        }
        let (src, dst) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        if let Some(e) = src.pop() {
            dst.push(self.edit.replace(e).unwrap());
        }
    }
    fn snapped(&self, x: i32) -> i32 {
        if self.tab == 1 {
            return x.clamp(30, 85);
        }
        self.b()
            .base
            .iter()
            .min_by_key(|a| (a.0 - x).abs())
            .unwrap()
            .0
    }
    pub fn val(&self, i: usize) -> i32 {
        if i < 6 {
            return self.e().d.v[i];
        }
        let (x, y) = self.line().points[self.sel()];
        if i == X {
            x
        } else {
            y + if self.tab == 0 { self.e().d.v[CORE] } else { 0 }
        }
    }
    fn value(&mut self, i: usize, v: i32) {
        if i < 6 {
            let (l, h) = self.b().bounds[i];
            self.edit.as_mut().unwrap().d.v[i] = v.clamp(l, h);
            return;
        }
        let (x, y) = if i == X {
            (v, self.val(Y))
        } else {
            (self.val(X), v)
        };
        self.point(x, y)
    }
    fn point(&mut self, x: i32, y: i32) {
        let j = self.sel();
        let (lo, hi) = self.line().xlim(j);
        let x = self.snapped(x.clamp(lo, hi));
        let x = if x < lo || x > hi { self.val(X) } else { x };
        let y = if self.tab == 1 {
            y.clamp(self.b().bounds[FAN].0, 100)
        } else {
            (y.clamp(100, 3600) - self.e().d.v[CORE]).clamp(60, 4100)
        };
        self.edit.as_mut().unwrap().d.lines[self.tab].change(j, x, y)
    }
    fn add(&mut self, where_at: Option<(i32, i32)>) {
        let sel = self.sel();
        let l = self.line();
        let pair = l
            .points
            .windows(2)
            .enumerate()
            .filter(|(_, a)| {
                self.snapped((a[0].0 + a[1].0) / 2) > a[0].0
                    && self.snapped((a[0].0 + a[1].0) / 2) < a[1].0
            })
            .min_by_key(|(i, _)| i.abs_diff(sel));
        let Some((_, p)) = pair else {
            self.say("All available points are in use");
            return;
        };
        let x = self.snapped(where_at.map_or((p[0].0 + p[1].0) / 2, |v| v.0));
        let y = if self.tab == 1 {
            l.at(x)
        } else {
            self.b().freq(&self.e().d, x) - self.e().d.v[CORE]
        };
        let e = self.edit.as_mut().unwrap();
        e.selected[self.tab] = e.d.lines[self.tab].add(x, y);
        if let Some((_, v)) = where_at {
            self.point(x, v)
        }
    }
    fn commit(&mut self) {
        if let Some((i, s, _)) = self.input.take() {
            if let Ok(v) = s.parse::<i32>() {
                let before = self.e().clone();
                self.value(i, v);
                self.remember(before);
                if self.val(i) != v {
                    self.say(format!("Nearest available value: {}", self.val(i)))
                }
            } else {
                self.say("Enter a whole number")
            }
        }
    }
    pub fn hit(&self, x: f32, y: f32) -> Id {
        self.hits
            .iter()
            .rev()
            .find(|h| h.b.has(x, y))
            .map_or(Id::None, |h| h.id)
    }
    pub fn enabled(&self, id: Id) -> bool {
        self.hits.iter().any(|h| h.id == id && h.enabled)
    }
    pub fn motion(&mut self, x: f32, y: f32) -> bool {
        let prev = self.hot;
        self.mouse = (x, y);
        let id = self.hit(x, y);
        self.hot = id;
        if prev != id {
            self.tool = false;
            self.hover_time = Instant::now()
        }
        match self.down {
            Id::Node(_) => {
                let (a, b) = self.graph.values(x - self.grab.0, y - self.grab.1);
                // Resolve each drag against its starting shape, so a reversal
                // releases any neighbors that no longer need to move.
                if let Some(start) = self.before.as_ref() {
                    let edit = self.edit.as_mut().unwrap();
                    edit.d.lines[self.tab].clone_from(&start.d.lines[self.tab]);
                }
                let height = if self.tab == 0 {
                    snap_mhz(self.val(Y), b, self.step)
                } else {
                    b
                };
                self.point(a, height);
                true
            }
            Id::Slider(i) => {
                let t = self.tracks[i];
                let (lo, hi) = self.b().bounds[i];
                let k = ((x - self.grab.0 - t.x) / t.w).clamp(0., 1.);
                self.value(i, lo + (k * (hi - lo) as f32).round() as i32);
                true
            }
            _ => prev != id || matches!(id, Id::Plot | Id::Series | Id::Node(_)),
        }
    }
    pub fn press(&mut self, x: f32, y: f32, double: bool) {
        self.motion(x, y);
        let id = self.hot;
        if self.reset_open
            && !matches!(
                id,
                Id::ResetMenu | Id::Reset | Id::ResetProfile | Id::ResetStock
            )
        {
            self.reset_open = false;
            return;
        }
        self.focus = Id::None;
        self.tool = false;
        if self.input.as_ref().is_some_and(|t| Id::Field(t.0) != id) {
            self.commit()
        }
        if self.panel_out || !self.enabled(id) {
            return;
        }
        if !self.notice.contains("unverified") {
            self.notice.clear()
        }
        self.down = id;
        match id {
            Id::Node(_) | Id::Slider(_) => {
                if let Id::Node(i) = id {
                    self.edit.as_mut().unwrap().selected[self.tab] = i;
                }
                let b = self.hits.iter().find(|f| f.id == id).unwrap().b;
                self.grab = (x - b.cx(), y - b.cy());
                self.before = self.edit.clone();
            }
            Id::Plot if double => {
                let b = self.e().clone();
                self.add(Some(self.graph.values(x, y)));
                self.remember(b)
            }
            _ => {}
        }
    }
    pub fn cancel_drag(&mut self) {
        if let Some(old) = self.before.take() {
            self.edit = Some(old)
        }
        self.down = Id::None
    }
    pub fn release(&mut self, x: f32, y: f32) -> Id {
        let id = self.down;
        if matches!(id, Id::Slider(_) | Id::Node(_)) {
            if (self.mouse.0 - x).abs() + (self.mouse.1 - y).abs() > 0.01 {
                self.motion(x, y);
            }
            if let Some(before) = self.before.take() {
                self.remember(before)
            }
        } else if id != Id::None && self.hit(x, y) == id {
            self.down = Id::None;
            return self.action(id);
        }
        self.down = Id::None;
        Id::None
    }
    fn open(&mut self, m: Modal) {
        self.notice.clear();
        self.modal = Some(m);
        self.panel_out = false;
        self.panel_alpha = 0.;
        self.focus = Id::None;
        self.hot = Id::None;
        self.hits.clear()
    }
    fn save(&mut self) {
        if self.board.is_none() {
            return;
        }
        match storage::save(self.slot, self.b(), &self.e().d) {
            Ok(()) => {
                self.slots[self.slot] = true;
                self.say(format!("Profile {} saved", self.slot + 1))
            }
            Err(e) => self.say(e),
        }
    }
    fn load(&mut self) {
        if self.slots[self.pending] {
            match storage::load(self.pending, self.b()) {
                Ok(d) => {
                    let old = self.e().clone();
                    self.edit = Some(Edit {
                        selected: [d.lines[0].nearest(895), d.lines[1].nearest(55)],
                        d,
                    });
                    self.remember(old);
                    self.say("Profile loaded as a draft")
                }
                Err(e) => {
                    self.say(e);
                    return;
                }
            }
        }
        self.slot = self.pending;
    }
    fn unsaved(&self) -> bool {
        self.dirty()
            && !self
                .slots
                .iter()
                .enumerate()
                .any(|(i, b)| *b && storage::load(i, self.b()).ok().as_ref() == Some(&self.e().d))
    }
    fn update_safe(&self) -> bool {
        self.session.is_none()
            && self.modal.is_none()
            && self.input.is_none()
            && self.down == Id::None
            && !self.unsaved()
    }
    pub fn restart_update(&mut self) -> bool {
        if self.updates.view.lock().unwrap().phase != crate::updater::Phase::Restarting {
            return false;
        }
        if !self.update_safe() {
            self.updates
                .fail("Save or reset the draft and end any trial first.".into());
            return false;
        }
        match self.updates.install() {
            Ok(()) => true,
            Err(e) => {
                self.updates.fail(e.to_string());
                false
            }
        }
    }
    pub fn close(&mut self) -> Id {
        self.reset_open = false;
        if let Some(s) = &mut self.session {
            s.signal("stop");
            return Id::Close;
        }
        if self.unsaved() {
            self.open(Modal::Quit);
            Id::None
        } else {
            Id::Close
        }
    }
    pub fn action(&mut self, id: Id) -> Id {
        use Id::*;
        self.tool = false;
        self.hover_time = Instant::now();
        if self.panel_out && self.modal.is_some() {
            return None;
        }
        if self.modal.is_some() && !matches!(id, Ok | Cancel) {
            return None;
        }
        if id != ResetMenu {
            self.reset_open = false;
        }
        match id {
            ResetMenu => self.reset_open = !self.reset_open,
            StockOverlay => self.show_stock = !self.show_stock,
            ResetProfile if self.edit.is_some() && self.session.is_none() => {
                self.pending = self.slot;
                self.load();
                self.zoom = 1.;
            }
            Toggle(2) => {
                let auto = self.updates.view.lock().unwrap().automatic;
                let _ = self.update_tx.send(crate::updater::Action::Auto(!auto));
            }
            Update => {
                use crate::updater::{Action, Phase};
                let view = self.updates.view.lock().unwrap().clone();
                if !view.phase.busy() {
                    let cmd = if view.version.is_some()
                        && !matches!(view.phase, Phase::CheckFailed(_))
                    {
                        if !self.update_safe() {
                            self.updates
                                .fail("Save or reset the draft and end any trial first.".into());
                            return None;
                        }
                        Action::Install
                    } else {
                        Action::Check
                    };
                    let _ = self.update_tx.send(cmd);
                }
            }
            Close => return self.close(),
            Min | Max | Detach => return id,
            Cog => self.goto(if self.page == 3 { self.prior } else { 3 }),
            Back => self.goto(self.prior),
            Nav(i) => self.goto(i),
            Metric(i) => {
                self.metric = i;
                self.fade = 0.4;
            }
            Toggle(i) => {
                if let Err(e) = self.prefs.flip(i) {
                    self.say(e)
                }
            }
            Tab(i) => {
                self.tab = i;
                self.zoom = 1.;
                self.fade = 0.6
            }
            Expand => {
                self.expanded = !self.expanded;
                self.fade = 0.6
            }
            Undo => self.history(true),
            Redo => self.history(false),
            Limits(v) => {
                self.limits = v;
                self.fade = 0.25;
            }
            Lock => match storage::lock(!self.locked) {
                Result::Ok(()) => {
                    self.locked = !self.locked;
                    self.say(if self.locked {
                        "Profiles locked"
                    } else {
                        "Profiles unlocked"
                    });
                }
                Err(e) => self.say(e),
            },
            Step(v @ (1 | 15)) => match storage::set_step(v) {
                Result::Ok(()) => self.step = v,
                Err(e) => self.say(e),
            },
            Save if self.locked => self.say("Unlock profiles before saving"),
            Save if self.edit.is_some() => {
                if self.slots[self.slot] {
                    self.open(Modal::Overwrite)
                } else {
                    self.save()
                }
            }
            Slot(i) => {
                self.pending = i;
                if self.slots[i] && self.dirty() {
                    self.open(Modal::Replace)
                } else {
                    self.load()
                }
            }
            Field(i) => self.input = Some((i, self.val(i).to_string(), true)),
            Apply => {
                if self.blocked && !self.dry {
                    self.say("Close MSI Afterburner and other tuners before applying. Editing and saving are available.");
                } else if !self.ready {
                    self.say("Waiting for the temperature sensor")
                } else if let Err(e) = self.b().plan(&self.e().d) {
                    self.say(e)
                } else {
                    self.open(Modal::Review)
                }
            }
            End => {
                if let Some(s) = &mut self.session {
                    s.signal("stop")
                }
            }
            Cancel => {
                if self.modal == Some(Modal::Trial) {
                    if let Some(s) = &mut self.session {
                        s.signal("stop")
                    }
                } else {
                    self.panel_out = true
                }
            }
            Ok => {
                match self.modal {
                    Some(Modal::Quit) => return Close,
                    Some(Modal::Replace) => self.load(),
                    Some(Modal::Overwrite) => self.save(),
                    Some(Modal::Review) => match Session::launch(self.b(), &self.e().d, self.dry) {
                        Result::Ok(s) => {
                            self.session = Some(s);
                            self.open(Modal::Trial);
                            return None;
                        }
                        Err(e) => self.say(e),
                    },
                    Some(Modal::Trial) => {
                        if let Some(s) = &mut self.session
                            && s.until.is_some()
                        {
                            s.signal("keep")
                        }
                        return None;
                    }
                    _ => {}
                }
                self.panel_out = true;
            }
            Mode(_) | Plus | Minus | Flat | Reset | ResetStock
                if self.edit.is_some() && self.session.is_none() =>
            {
                let old = self.e().clone();
                let j = self.sel();
                match id {
                    Mode(i) => {
                        self.edit.as_mut().unwrap().d.mode = i;
                        if i == 2 {
                            self.tab = 1;
                            self.zoom = 1.
                        }
                    }
                    Plus => self.add(std::option::Option::None),
                    Minus => {
                        let e = self.edit.as_mut().unwrap();
                        e.selected[self.tab] = e.d.lines[self.tab].remove(j)
                    }
                    Flat => {
                        let p = &mut self.edit.as_mut().unwrap().d.lines[self.tab].points;
                        let val = p[j].1;
                        for q in &mut p[j..] {
                            q.1 = val
                        }
                    }
                    ResetStock => {
                        if self.tab == 0 {
                            if let Some(stock) = self.b().stock.as_ref() {
                                let line = stock.handles.clone();
                                let edit = self.edit.as_mut().unwrap();
                                edit.d.stock = true;
                                edit.d.v[CORE] = 0;
                                edit.selected[0] = line.nearest(895);
                                edit.d.lines[0] = line;
                            }
                        } else {
                            let line = self.b().initial.lines[1].clone();
                            let edit = self.edit.as_mut().unwrap();
                            edit.d.mode = 0;
                            edit.selected[1] = line.nearest(55);
                            edit.d.lines[1] = line;
                        }
                        self.zoom = 1.;
                    }
                    Reset => {
                        self.edit = Some(Edit {
                            d: self.b().initial.clone(),
                            selected: [self.b().initial.lines[0].nearest(895), 2],
                        });
                        self.zoom = 1.;
                    }
                    _ => {}
                }
                self.remember(old)
            }
            _ => {}
        }
        None
    }
    pub fn wheel(&mut self, delta: f32) {
        if self.tab != 0
            || self.modal.is_some()
            || self.down != Id::None
            || !matches!(self.hot, Id::Plot | Id::Node(_))
        {
            return;
        }
        let x = self.graph.values(self.mouse.0, self.mouse.1).0 as f32;
        let next = (self.zoom * 1.23f32.powf(delta)).clamp(1., 5.);
        self.center = x
            + (self.graph.x1 - self.graph.x0)
                * (0.5 - (self.mouse.0 - self.graph.b.x) / self.graph.b.w)
                * self.zoom
                / next;
        self.zoom = next;
    }
    pub fn key(&mut self, k: usize, ctrl: bool, shift: bool) -> Id {
        if self.down != Id::None {
            if k == 27 {
                self.cancel_drag()
            }
            return Id::None;
        }
        if self.panel_out && self.modal.is_some() {
            return Id::None;
        }
        if self.reset_open && k == 27 {
            self.reset_open = false;
            self.focus = Id::None;
            return Id::None;
        }
        if ctrl
            && matches!(k, 89 | 90)
            && self.modal.is_none()
            && self.page == 0
            && self.edit.is_some()
            && self.session.is_none()
        {
            self.input = None;
            return self.action(if k == 89 || shift { Id::Redo } else { Id::Undo });
        }
        if let Some((_, s, sel)) = &mut self.input {
            if k == 27 {
                self.input = None;
                return Id::None;
            }
            if k == 13 || k == 9 {
                self.commit();
                if k == 13 {
                    return Id::None;
                }
            } else {
                if k == 65 && ctrl {
                    *sel = true
                }
                if k == 8 || k == 46 {
                    if *sel {
                        s.clear()
                    } else {
                        s.pop();
                    }
                    *sel = false
                }
                if matches!(k,48..=57|96..=105|189|109) {
                    if *sel {
                        s.clear();
                        *sel = false
                    }
                    if s.len() < 5 {
                        if k == 189 || k == 109 {
                            if s.is_empty() {
                                s.push('-')
                            }
                        } else {
                            s.push(char::from(b'0' + (k % 48) as u8))
                        }
                    }
                }
                return Id::None;
            }
        }
        if k == 9 {
            let ids: Vec<_> = self
                .hits
                .iter()
                .filter(|h| h.enabled && !matches!(h.id, Id::Plot | Id::Node(_)))
                .map(|h| h.id)
                .collect();
            if !ids.is_empty() {
                let i = ids.iter().position(|i| *i == self.focus).map_or(0, |i| {
                    if shift {
                        (i + ids.len() - 1) % ids.len()
                    } else {
                        (i + 1) % ids.len()
                    }
                });
                self.focus = ids[i]
            }
            return Id::None;
        }
        if k == 27 {
            if self.modal.is_some() {
                return self.action(Id::Cancel);
            }
            if self.page == 3 {
                return self.action(Id::Back);
            }
            if self.expanded {
                self.expanded = false
            } else if self.zoom > 1. {
                self.zoom = 1.
            } else {
                self.focus = Id::None
            }
            return Id::None;
        }
        if (k == 13 || k == 32) && self.enabled(self.focus) {
            return self.action(self.focus);
        }
        if self.modal.is_some() || self.page != 0 || self.edit.is_none() {
            return Id::None;
        }
        if ctrl && k == 83 {
            return self.action(Id::Save);
        }
        if self.session.is_some() {
            return Id::None;
        }

        if k == 46 {
            return self.action(Id::Minus);
        }
        if k == 45 {
            return self.action(Id::Plus);
        }
        if (37..=40).contains(&k) {
            let before = self.e().clone();
            let dir = if k == 37 || k == 40 { -1 } else { 1 };
            if let Id::Slider(i) | Id::Field(i) = self.focus {
                let step = if self.tab == 0 && i == Y {
                    if shift { 16 - self.step } else { self.step }
                } else if shift {
                    10
                } else {
                    1
                };
                self.value(i, self.val(i) + dir * step)
            } else if k == 37 || k == 39 {
                let j = (self.sel() as i32 + dir).clamp(0, self.line().points.len() as i32 - 1)
                    as usize;
                self.edit.as_mut().unwrap().selected[self.tab] = j;
                self.center = self.val(X) as f32
            } else {
                let step = if self.tab == 0 {
                    if shift { 16 - self.step } else { self.step }
                } else if shift {
                    5
                } else {
                    1
                };
                self.value(Y, self.val(Y) + dir * step)
            }
            self.remember(before)
        }
        Id::None
    }
}

pub fn snap_mhz(origin: i32, value: i32, step: i32) -> i32 {
    origin + ((value - origin) as f32 / step as f32).round() as i32 * step
}
