#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod draw;
mod keys;
mod motion;
mod probe;
mod shell;
mod storage;
#[cfg(test)]
mod tests;
use draw::{Frame, Painter};
use motion::*;
use serde_json::json;
use std::{mem::zeroed, ptr::null_mut, time::Instant};
use storage::{Log, Settings};
use windows::core::Result;
use windows_sys::Win32::{
    Foundation::*,
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

struct Pet {
    h: HWND,
    bubble: HWND,
    isolated: bool,
    settings: Settings,
    log: Log,
    paint: Painter,
    balloon: Option<Painter>,
    size: Size,
    pos: Pos,
    face: f32,
    angle: f32,
    hover: Option<Pos>,
    drag: Option<Drag>,
    action: Option<(Action, u64)>,
    clicks: usize,
    walk: Option<Pos>,
    walk_at: u64,
    walk_pos: Option<(f32, f32)>,
    flight: Option<Flight>,
    reduced: bool,
    hidden: bool,
    random: u64,
    quote: String,
    idle: u64,
    hide_at: u64,
    keys: keys::Keys,
    registered: bool,
    probe: probe::Probe,
    session: u64,
    deadline: u64,
    poll_at: u64,
    retry: bool,
    saved: Option<(Pos, Size)>,
    start: Instant,
    previous: u64,
    frame_at: u64,
    timer: u32,
    check_at: u64,
    heartbeat: u64,
    save_at: u64,
}
impl Pet {
    unsafe fn new(h: HWND, bubble: HWND, isolated: bool, log: Log) -> Result<Self> {
        let settings = Settings::load(isolated);
        let (screen, dpi) = shell::screen((0, 0));
        let size = Size::new(settings.scale, dpi, settings.keyboard);
        let pos = size.place((
            screen.center().0 + if isolated { screen.w / 4 } else { 0 },
            screen.bottom(),
        ));
        let mut p = Self {
            h,
            bubble,
            isolated,
            settings,
            log,
            paint: Painter::new()?,
            balloon: None,
            size,
            pos,
            face: 1.,
            angle: 0.,
            hover: None,
            drag: None,
            action: None,
            clicks: 0,
            walk: None,
            walk_at: 0,
            walk_pos: None,
            flight: None,
            reduced: shell::reduced(),
            hidden: false,
            random: (std::process::id() as u64) << 16 | 1,
            quote: String::new(),
            idle: 0,
            hide_at: 0,
            keys: keys::Keys::default(),
            registered: false,
            probe: probe::Probe::default(),
            session: 0,
            deadline: 0,
            poll_at: 0,
            retry: false,
            saved: None,
            start: Instant::now(),
            previous: 0,
            frame_at: 0,
            timer: 0,
            check_at: 4000,
            heartbeat: 60_000,
            save_at: 0,
        };
        p.reset_idle(0);
        p.apply_top();
        p.listen();
        Ok(p)
    }
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn rand(&mut self) -> u64 {
        let mut x = self.random;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.random = x;
        x
    }
    fn reset_idle(&mut self, t: u64) {
        self.idle = t + 90_000 + self.rand() % 90_001
    }
    unsafe fn apply_top(&self) {
        for hwnd in [self.h, self.bubble] {
            shell::top(hwnd, self.settings.top)
        }
    }
    unsafe fn listen(&mut self) {
        let want =
            !self.isolated && (self.settings.keyboard || (self.settings.follow && !self.reduced));
        if want != self.registered {
            if keys::register(self.h, want) {
                self.registered = want
            } else {
                self.log.record(
                    "exception",
                    json!({"source":"raw_input","win32":GetLastError()}),
                );
            }
        }
    }
    fn save(&mut self) {
        self.save_at = 0;
        if !self.isolated && !self.settings.save() {
            self.log.record("exception", json!({"source":"settings"}))
        }
    }
    unsafe fn current(&self) -> (Rect, f32) {
        shell::screen((
            self.pos.0 + self.size.window().0 / 2,
            self.pos.1 + self.size.window().1 / 2,
        ))
    }
    fn resize(&mut self, dpi: f32) {
        let foot = self.size.anchor(self.pos);
        self.size = Size::new(self.settings.scale, dpi, self.settings.keyboard);
        self.pos = self.size.place(foot);
        self.walk_pos = None;
        self.walk = None;
        self.frame_at = 0;
    }
    fn stop_follow(&mut self) {
        self.deadline = 0;
        self.retry = false;
        self.session += 1;
        if let Some((p, size)) = self.saved.take() {
            self.pos = p;
            self.size = size;
            self.frame_at = 0;
        }
    }
    fn pause(&mut self, t: u64) {
        self.walk = None;
        self.walk_pos = None;
        self.walk_at = t + 2000 + self.rand() % 4001;
    }
    fn catch(&mut self, t: u64) {
        if self.flight.take().is_some() {
            self.pause(t);
            self.reset_idle(t)
        }
    }
    fn follow_key(&mut self, t: u64) {
        if self.hidden
            || self.isolated
            || self.reduced
            || self.drag.is_some()
            || !self.settings.follow
        {
            return;
        }
        self.deadline = t + 1000;
        if self.saved.is_some() {
            self.poll_at = self.poll_at.min(t + 50)
        } else if self.probe.busy {
            self.retry = true
        } else {
            self.probe.request(self.h, self.session)
        }
    }
    unsafe fn follow_result(&mut self, t: u64) {
        let Some((session, result)) = self.probe.receive() else {
            return;
        };
        self.accept_context(t, session, result, GetForegroundWindow() as usize);
    }
    unsafe fn accept_context(
        &mut self,
        t: u64,
        session: u64,
        result: Option<probe::Context>,
        foreground: usize,
    ) {
        let retry = std::mem::take(&mut self.retry);
        if t >= self.deadline || self.reduced || self.drag.is_some() || !self.settings.follow {
            return;
        }
        let Some(c) = result.filter(|c| session == self.session && c.fg == foreground) else {
            if retry {
                self.probe.request(self.h, self.session)
            }
            return;
        };
        self.catch(t);
        if self.saved.is_none() {
            self.saved = Some((self.pos, self.size));
            self.poll_at = t + 50;
        }
        let (screen, dpi) = shell::screen(c.caret.center());
        let size = Size::new(
            self.settings.small as f32 / 100.,
            dpi,
            self.settings.keyboard,
        );
        if size.window() != self.size.window() {
            self.frame_at = 0
        }
        self.size = size;
        self.pos = safe_position(c.caret, c.focus, c.candidate, size.window(), screen, dpi);
    }
    unsafe fn say(&mut self, text: &str, t: u64) -> Result<()> {
        if let Err(e) = self.show_bubble(text, t) {
            ShowWindow(self.bubble, SW_HIDE);
            self.hide_at = 0;
            self.balloon = None;
            self.log
                .record("exception", json!({"source":"bubble","hresult":e.code().0}));
        }
        Ok(())
    }
    unsafe fn show_bubble(&mut self, text: &str, t: u64) -> Result<()> {
        let (s, dpi) = self.current();
        let above = self.pos.1 - 80 > s.y;
        let anchor = (
            self.pos.0 + self.size.window().0 / 2,
            self.pos.1
                + if above {
                    self.size.cat().y - (6. * dpi) as i32
                } else {
                    self.size.window().1 + (6. * dpi) as i32
                },
        );
        if self.balloon.is_none() {
            self.balloon = Some(Painter::new()?)
        }
        self.balloon
            .as_mut()
            .unwrap()
            .bubble(self.bubble, anchor, above, s, dpi, text)?;
        self.hide_at = t + (text.chars().count() as u64 * 180).clamp(2000, 6000);
        Ok(())
    }
    unsafe fn chatter(&mut self, click: bool, t: u64) -> Result<()> {
        let seed = self.rand();
        let text = storage::pick(click, &self.quote, seed, self.isolated);
        self.say(&text, t)?;
        self.quote = text;
        Ok(())
    }
    fn play(&mut self, t: u64) {
        if !self.reduced {
            self.action = Some((
                [Action::Jump, Action::Squash, Action::Shake][self.clicks % 3],
                t,
            ));
            self.clicks += 1;
            self.frame_at = 0
        }
    }
    unsafe fn release(&mut self, t: u64, p: Pos) -> Result<()> {
        let Some(d) = self.drag.take() else {
            return Ok(());
        };
        ReleaseCapture();
        self.pause(t);
        if (p.0 - d.start.0).abs() + (p.1 - d.start.1).abs() < (6. * self.size.dpi) as i32 {
            self.chatter(true, t)?;
            self.play(t)
        } else if !self.reduced {
            if let Some((vx, vy)) = d.velocity(t, p, self.size.dpi) {
                self.flight = Some(Flight {
                    x: self.pos.0 as f32,
                    y: self.pos.1 as f32,
                    vx,
                    vy,
                    screen: self.current().0,
                    start: t,
                });
                self.previous = t;
            }
        }
        Ok(())
    }
    unsafe fn movement(&mut self, t: u64, dt: f32) {
        if self.hidden || self.reduced || self.drag.is_some() || self.saved.is_some() {
            return;
        }
        if let Some(f) = &mut self.flight {
            if let Some((side, v)) = f.step(dt, self.size) {
                self.action = Some((Action::Impact(side, v), t));
                self.frame_at = 0
            }
            self.pos = (f.x.round() as i32, f.y.round() as i32);
            if f.vx.abs() > 40. * self.size.dpi && self.face != f.vx.signum() {
                self.face = f.vx.signum();
                self.frame_at = 0
            }
            if t - f.start >= 10000 || (f.grounded(self.size) && f.vx.abs() < 30. * self.size.dpi) {
                self.catch(t)
            }
            return;
        }
        if !self.settings.walk || self.hide_at != 0 || t < self.walk_at {
            return;
        }
        let area = self.size.walk_bounds(self.current().0);
        let dest = if let Some(p) = self.walk {
            p
        } else {
            let p = (
                area.x + (self.rand() % area.w as u64) as i32,
                area.y + (self.rand() % area.h as u64) as i32,
            );
            self.walk = Some(p);
            p
        };
        let (x, y) = self
            .walk_pos
            .unwrap_or((self.pos.0 as f32, self.pos.1 as f32));
        let (dx, dy) = (dest.0 as f32 - x, dest.1 as f32 - y);
        let dist = dx.hypot(dy);
        let step = 60. * self.size.dpi * dt;
        if dx.abs() > 4. * self.size.dpi && self.face != dx.signum() {
            self.face = dx.signum();
            self.frame_at = 0
        }
        if dist <= step {
            self.pos = dest;
            self.pause(t)
        } else {
            let (a, b) = (x + dx * step / dist, y + dy * step / dist);
            self.walk_pos = Some((a, b));
            self.pos = (a.round() as i32, b.round() as i32);
        }
    }
    unsafe fn menu(&mut self, t: u64) -> Result<bool> {
        self.catch(t);
        self.stop_follow();
        self.reset_idle(t);
        self.keys.reset();
        let available = self.isolated
            || self.registered
            || (!self.settings.keyboard && (!self.settings.follow || self.reduced));
        let id = shell::popup(
            self.h,
            &self.settings,
            self.keys.top(),
            self.isolated,
            available,
        );
        let t = self.now();
        self.previous = t;
        match id {
            1 => {
                self.settings.top = !self.settings.top;
                self.apply_top()
            }
            2 => {
                self.settings.walk = !self.settings.walk;
                self.walk = None;
                self.walk_pos = None;
                self.walk_at = 0;
                self.face = 1.
            }
            3 => {
                self.settings.keyboard = !self.settings.keyboard;
                self.resize(self.size.dpi);
                self.listen()
            }
            4 => {
                self.settings.follow = !self.settings.follow;
                self.listen()
            }
            5 if !self.isolated => {
                if !storage::autostart(!storage::auto_enabled()) {
                    self.say("开机自启动设置失败", t)?
                }
            }
            6 if !self.isolated => {
                let ok = storage::edit_file().is_ok_and(|p| shell::open(&p));
                self.say(
                    if ok {
                        "改完保存后我就会说新话啦~"
                    } else {
                        "语录文件打开失败"
                    },
                    t,
                )?
            }
            7 => {
                let ok = shell::copy(self.h, &self.probe.report());
                self.say(
                    if ok {
                        "诊断信息已复制到剪贴板~"
                    } else {
                        "无法写入剪贴板"
                    },
                    t,
                )?
            }
            8 if !self.isolated => {
                if !shell::open(&storage::log_folder()) {
                    self.say("无法打开运行日志目录", t)?
                }
            }
            9 => return Ok(false),
            20 | 25 | 30 | 40 => self.settings.small = id,
            _ => (),
        }
        if matches!(id, 1..=4 | 20 | 25 | 30 | 40) {
            self.save()
        }
        self.frame_at = 0;
        Ok(true)
    }
    unsafe fn event(&mut self, m: &MSG, t: u64) -> Result<bool> {
        match m.message {
            WM_LBUTTONDOWN => {
                self.catch(t);
                self.stop_follow();
                self.reset_idle(t);
                self.drag = Some(Drag::new(t, self.pos, shell::cursor()));
                self.hover = None;
                SetCapture(self.h);
            }
            WM_MOUSEMOVE => {
                self.reset_idle(t);
                let p = shell::cursor();
                if let Some(d) = &mut self.drag {
                    d.track(t, p);
                    self.pos = (p.0 - d.offset.0, p.1 - d.offset.1);
                    let dpi = shell::screen(p).1;
                    if dpi != self.size.dpi {
                        let old = self.size.dpi;
                        self.resize(dpi);
                        if let Some(d) = &mut self.drag {
                            d.offset = (
                                (d.offset.0 as f32 * dpi / old) as i32,
                                (d.offset.1 as f32 * dpi / old) as i32,
                            );
                            self.pos = (p.0 - d.offset.0, p.1 - d.offset.1)
                        }
                    }
                } else {
                    self.hover = Some((p.0 - self.pos.0, p.1 - self.pos.1));
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.h,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut track);
                }
            }
            windows_sys::Win32::UI::Controls::WM_MOUSELEAVE => self.hover = None,
            WM_LBUTTONUP => {
                self.release(t, shell::cursor())?;
            }
            WM_RBUTTONUP => {
                if GetCapture() == self.h {
                    ReleaseCapture();
                }
                return self.menu(t);
            }
            WM_RBUTTONDOWN => {
                self.catch(t);
                if self.saved.is_some() {
                    SetCapture(self.h);
                }
                self.stop_follow();
                self.reset_idle(t);
                self.walk_at = t + 500;
            }
            WM_TIMER if self.drag.is_some() => {
                let p = shell::cursor();
                if GetAsyncKeyState(VK_LBUTTON as i32) >= 0 {
                    self.release(t, p)?;
                } else if let Some(d) = &mut self.drag {
                    let pos = (p.0 - d.offset.0, p.1 - d.offset.1);
                    if pos != self.pos {
                        d.track(t, p);
                        self.pos = pos
                    }
                }
            }
            WM_MOUSEWHEEL => {
                self.catch(t);
                self.stop_follow();
                self.reset_idle(t);
                let dy = (m.wParam >> 16) as i16;
                if dy != 0 {
                    self.settings.scale = (self.settings.scale
                        * if dy > 0 { 1.08 } else { 1. / 1.08 })
                    .clamp(0.25, 1.5);
                    self.resize(self.size.dpi);
                    self.save_at = t + 800;
                }
            }
            WM_INPUT if self.registered => {
                if let Some(k) = keys::raw(m.lParam) {
                    if k.Flags & 1 == 0 {
                        self.follow_key(t)
                    }
                    if self.settings.keyboard && self.keys.event(&k, t, self.reduced) {
                        self.frame_at = 0
                    }
                }
            }
            shell::WAKE => {
                self.catch(t);
                self.stop_follow();
                ShowWindow(self.h, SW_SHOWNOACTIVATE);
                self.apply_top();
                self.say("我已经在这里啦，别再开一只喵~", t)?;
                self.reset_idle(t);
            }
            probe::READY => self.follow_result(t),
            v if v == WM_APP + 2 => {
                self.check_at = 0;
                if self.saved.is_none() && self.drag.is_none() {
                    self.resize(self.current().1)
                }
            }
            v if v == WM_APP + 3 => {
                if GetCapture() != self.h {
                    self.drag = None
                }
                self.stop_follow();
            }
            v if v == WM_APP + 4 => {
                self.hidden = m.wParam == 0;
                if self.hidden {
                    self.hover = None;
                    self.drag = None;
                    self.catch(t);
                    self.action = None;
                    self.stop_follow();
                    self.frame_at = u64::MAX;
                } else {
                    self.frame_at = 0
                }
            }
            _ => (),
        }
        Ok(true)
    }
    unsafe fn update(&mut self, t: u64, before: Pos) -> Result<()> {
        // TrackPopupMenu 有自己的消息循环，可能已经取走 READY 通知。
        if self.probe.busy {
            self.follow_result(t);
        }
        let dt = (t - self.previous).min(64) as f32 / 1000.;
        self.previous = t;
        if t >= self.check_at {
            self.check_at = t + 4000;
            let reduce = shell::reduced();
            if self.reduced != reduce {
                self.reduced = reduce;
                self.catch(t);
                self.stop_follow();
                self.action = None;
                self.angle = 0.;
                self.frame_at = 0;
                self.keys.reset();
                self.listen();
            }
        }
        if self.save_at > 0 && t >= self.save_at {
            self.save()
        }
        if t >= self.heartbeat {
            self.log.record("heartbeat", json!({}));
            self.heartbeat = t + 60000
        }
        if self.hide_at > 0 && t >= self.hide_at {
            ShowWindow(self.bubble, SW_HIDE);
            self.hide_at = 0;
            self.balloon = None;
        }
        if self.deadline != 0 {
            if t >= self.deadline {
                self.stop_follow()
            } else if self.saved.is_some() && t >= self.poll_at {
                self.probe.request(self.h, self.session);
                self.poll_at = t + if self.deadline - t <= 800 { 150 } else { 50 };
            }
        }
        if self.keys.clear_at != 0 && t >= self.keys.clear_at {
            self.keys.label.clear();
            self.keys.clear_at = 0;
            self.frame_at = 0
        }
        if self.idle <= t {
            if !self.hidden && self.drag.is_none() && self.flight.is_none() {
                self.chatter(false, t)?
            }
            self.reset_idle(t);
        }
        self.movement(t, dt);
        if self
            .action
            .is_some_and(|(a, start)| t - start >= a.duration())
        {
            self.action = None;
            self.frame_at = 0
        }
        let target = if self.reduced {
            0.
        } else {
            self.hover.map_or(0., |p| self.size.angle(p, self.face))
        };
        let moving = (target - self.angle).abs() > 0.0003;
        if moving {
            self.angle += (target - self.angle) * (1. - (-dt / 0.12).exp());
            if (self.angle - target).abs() < 0.0003 {
                self.angle = target
            }
        }
        let interval = if self.action.is_some() {
            16
        } else if moving || self.keys.lifting(t) {
            33
        } else {
            (100. / self.settings.scale.max(1.)) as u64
        };
        if self.hidden {
            self.frame_at = u64::MAX;
        } else if t >= self.frame_at
            || (!self.reduced && interval <= 33 && self.frame_at > t + interval)
        {
            let cacheable = !self.reduced
                && self.action.is_none()
                && self.angle == 0.
                && self.keys.label.is_empty()
                && self.keys.progress(t) == [0., 0.]
                && self.saved.is_none()
                && self.size.h <= 260;
            let phase = (t % 3400) * 32 / 3400;
            let slot = cacheable.then_some(((phase + 8) % 32).abs_diff(16) as usize);
            let breath = if self.reduced {
                0.
            } else if let Some(i) = slot {
                (i as f32 * std::f32::consts::PI / 16.).cos()
            } else {
                ((t % 3400) as f32 / 3400. * std::f32::consts::TAU).sin()
            };
            let frame = Frame {
                idle_slot: slot,
                size: self.size,
                rect: layout(self.size, self.face, breath, self.action, t),
                face: self.face,
                angle: self.angle,
                paws: self.keys.progress(t),
                key: &self.keys.label,
            };
            if let Err(e) = self.paint.paint(self.h, self.pos, frame) {
                self.log
                    .record("exception", json!({"source":"paint","hresult":e.code().0}));
                self.paint = Painter::new()?;
                self.frame_at = t + 100;
            } else {
                self.frame_at = if self.reduced {
                    u64::MAX
                } else if cacheable {
                    t - t % 3400 + ((phase + 1) * 3400).div_ceil(32)
                } else {
                    t + interval
                }
            }
        } else if self.pos != before {
            SetWindowPos(
                self.h,
                null_mut(),
                self.pos.0,
                self.pos.1,
                0,
                0,
                SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        let mut wake = self
            .check_at
            .min(self.heartbeat)
            .min(self.frame_at)
            .min(self.idle);
        for due in [
            self.deadline,
            self.hide_at,
            self.save_at,
            self.keys.clear_at,
        ] {
            if due > 0 {
                wake = wake.min(due)
            }
        }
        if self.saved.is_some() {
            wake = wake.min(self.poll_at)
        }
        if self.flight.is_some() || self.drag.is_some() {
            wake = wake.min(t + 16)
        }
        if self.settings.walk
            && !self.hidden
            && !self.reduced
            && self.saved.is_none()
            && self.hide_at == 0
            && self.drag.is_none()
        {
            wake = wake.min(self.walk_at.max(t + 33))
        }
        let ms = wake.saturating_sub(t).clamp(10, 4000) as u32;
        if self.timer != ms {
            if SetTimer(self.h, 1, ms, None) == 0 {
                return Err(windows::core::Error::from_win32());
            }
            self.timer = ms
        }
        Ok(())
    }
}

unsafe fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    let smoke = args.iter().any(|s| s == "--smoke");
    let isolated = smoke || args.iter().any(|s| s == "--preview");
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let Some(_guard) = shell::acquire(isolated) else {
        return Ok(());
    };
    let log = Log::new(isolated);
    let (h, bubble) = shell::create(isolated)?;
    let mut pet = Pet::new(h, bubble, isolated, log)?;
    pet.update(0, pet.pos)?;
    ShowWindow(h, SW_SHOWNOACTIVATE);
    if smoke {
        pet.paint.snapshot("idle.png")?;
        pet.keys.down(65, 30, "A".into(), true, 0, false);
        pet.face = -1.;
        pet.angle = 0.15;
        pet.frame_at = 0;
        pet.update(1, pet.pos)?;
        pet.paint.snapshot("key.png")?;
        pet.say("喵～今天也要加油！", 1)?;
        pet.balloon.as_ref().unwrap().snapshot("bubble.png")?;
        pet.keys.reset();
        pet.resize(pet.size.dpi);
        pet.play(1);
    }
    let mut source = "windows";
    let mut m: MSG = zeroed();
    loop {
        let ok = GetMessageW(&mut m, null_mut(), 0, 0);
        if ok < 0 {
            return Err(windows::core::Error::from_win32());
        }
        if ok == 0 {
            break;
        }
        if m.hwnd == h
            && matches!(
                m.message,
                WM_TIMER
                    | WM_MOUSEMOVE
                    | WM_LBUTTONDOWN
                    | WM_LBUTTONUP
                    | WM_RBUTTONDOWN
                    | WM_RBUTTONUP
                    | WM_MOUSEWHEEL
                    | WM_INPUT
                    | windows_sys::Win32::UI::Controls::WM_MOUSELEAVE
                    | WM_APP..=0x8008
            )
        {
            let t = pet.now();
            let before = pet.pos;
            if !pet.event(&m, t)? {
                source = "menu";
                break;
            }
            pet.update(pet.now(), before)?;
            if smoke && t > 1200 {
                break;
            }
        }
        if !(m.hwnd == h && m.message == WM_RBUTTONUP) {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
    pet.log.record("quitting", json!({"source":source}));
    KillTimer(h, 1);
    if pet.registered {
        keys::register(h, false);
    }
    pet.save();
    DestroyWindow(bubble);
    DestroyWindow(h);
    pet.log.record("exit", json!({"code":0}));
    Ok(())
}
fn main() {
    if let Err(e) = unsafe { run() } {
        let message = format!("桌宠启动或运行失败 {e}");
        if std::env::args_os().any(|s| s == "--smoke") {
            let _ = std::fs::write("smoke-error.txt", message);
        } else {
            unsafe {
                MessageBoxW(
                    null_mut(),
                    wide(&message).as_ptr(),
                    wide("DesktopPet Rust").as_ptr(),
                    MB_OK | MB_ICONERROR,
                );
            }
        }
        std::process::exit(1)
    }
}
