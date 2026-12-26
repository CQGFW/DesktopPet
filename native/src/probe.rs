//! 跨进程调用全部串行放在工作线程。只请求几何信息，不读取控件内容。
use crate::motion::Rect;
use std::{
    collections::{BTreeMap, VecDeque},
    mem::{size_of, zeroed},
    sync::mpsc::{self, Receiver, Sender},
    time::Instant,
};
use windows::Win32::{
    Foundation::{BOOL as Flag, POINT as Point},
    System::{Com::*, Ole::*},
    UI::Accessibility::*,
};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::{
    Foundation::*,
    System::Threading::*,
    UI::{Input::Ime::*, WindowsAndMessaging::*},
};

pub const READY: u32 = WM_APP + 8;
#[derive(Clone, Copy, Debug)]
pub struct Context {
    pub fg: usize,
    pub caret: Rect,
    pub focus: Option<Rect>,
    pub candidate: Option<Rect>,
}
#[derive(Default)]
struct Sample {
    session: u64,
    ctx: Option<Context>,
    source: &'static str,
    ime: &'static str,
    process: String,
    ms: f64,
    stages: String,
}
impl Sample {
    fn elapsed(&mut self, stage: &str, start: Instant) {
        use std::fmt::Write;
        let _ = write!(
            self.stages,
            " {stage}_ms={:.1}",
            start.elapsed().as_secs_f64() * 1000.
        );
    }
}
#[derive(Default)]
pub struct Probe {
    channel: Option<(Sender<u64>, Receiver<Sample>)>,
    pub busy: bool,
    calls: u64,
    hits: u64,
    stats: BTreeMap<String, u64>,
    times: VecDeque<f64>,
    last: String,
    debug: Option<(String, Instant)>,
}
impl Probe {
    #[cfg(test)]
    pub fn queue_test_result(&mut self, session: u64) {
        let (tx, _) = mpsc::channel();
        let (send, rx) = mpsc::channel();
        send.send(Sample {
            session,
            source: "none",
            ime: "none",
            ..Default::default()
        })
        .unwrap();
        self.channel = Some((tx, rx));
        self.busy = true;
        self.debug = Some((" none none".to_owned(), Instant::now()));
    }
    pub fn request(&mut self, h: HWND, session: u64) {
        if self.busy {
            return;
        }
        if self.channel.is_none() {
            let (tx, rx) = mpsc::channel();
            let (send, recv) = mpsc::channel();
            let hwnd = h as usize;
            let worker = std::thread::Builder::new()
                .name("input-geometry".into())
                .spawn(move || unsafe {
                    let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
                    let mut reader = Reader::default();
                    while let Ok(session) = rx.recv() {
                        let start = Instant::now();
                        let mut sample = Sample {
                            session,
                            source: "none",
                            ime: "none",
                            ..Default::default()
                        };
                        sample.ctx = reader.query(&mut sample);
                        sample.ms = start.elapsed().as_secs_f64() * 1000.;
                        if send.send(sample).is_err()
                            || PostMessageW(hwnd as HWND, READY, 0, 0) == 0
                        {
                            break;
                        }
                    }
                    drop(reader);
                    if initialized {
                        CoUninitialize()
                    }
                });
            if worker.is_err() {
                return;
            }
            self.channel = Some((tx, recv))
        }
        self.busy = self.channel.as_ref().unwrap().0.send(session).is_ok();
    }
    pub fn receive(&mut self) -> Option<(u64, Option<Context>)> {
        let s = match self.channel.as_ref()?.1.try_recv() {
            Ok(s) => s,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.channel = None;
                self.busy = false;
                return None;
            }
        };
        self.busy = false;
        self.calls += 1;
        self.hits += u64::from(s.ctx.is_some());
        for key in [
            format!("caret:{}", s.source),
            format!("candidate:{}", s.ime),
        ] {
            *self.stats.entry(key).or_default() += 1
        }
        if self.times.len() >= 200 {
            self.times.pop_front();
        }
        self.times.push_back(s.ms);
        self.last = format!(
            "process={} caret={} candidate={} total_ms={:.1} caret_rect={:?} candidate_rect={:?}",
            s.process,
            s.source,
            s.ime,
            s.ms,
            s.ctx.map(|c| c.caret),
            s.ctx.and_then(|c| c.candidate)
        );
        self.last.push_str(&s.stages);
        let signature = format!("{} {} {}", s.process, s.source, s.ime);
        if self
            .debug
            .as_ref()
            .is_none_or(|(old, t)| *old != signature || t.elapsed().as_secs() >= 5)
        {
            crate::storage::debug(&self.last);
            self.debug = Some((signature, Instant::now()));
        }
        Some((s.session, s.ctx))
    }
    pub fn report(&self) -> String {
        let n = self.times.len();
        if n == 0 {
            return "[输入跟随诊断]\n尚未进行过探测".into();
        }
        format!("[输入跟随诊断]\n探测次数 {}，成功 {}，最近 {} 次平均 {:.1} ms，最长 {:.1} ms\n{}\n最近一次 {}",self.calls,self.hits,n,self.times.iter().sum::<f64>()/n as f64,self.times.iter().copied().fold(0.,f64::max),self.stats.iter().map(|(k,v)|format!("{k}={v}")).collect::<Vec<_>>().join(", "),self.last)
    }
}

unsafe fn process(pid: u32) -> String {
    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if h.is_null() {
        return String::new();
    }
    let mut buf = [0; 512];
    let mut n = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n);
    CloseHandle(h);
    if ok == 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize])
        .rsplit('\\')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}
unsafe fn window_rect(h: HWND) -> Option<Rect> {
    let mut r = zeroed();
    if h.is_null() || GetWindowRect(h, &mut r) == 0 {
        return None;
    }
    Some(Rect {
        x: r.left,
        y: r.top,
        w: r.right - r.left,
        h: r.bottom - r.top,
    })
}
unsafe fn client(h: HWND, x: i32, y: i32) -> Option<POINT> {
    let mut p = POINT { x, y };
    (ClientToScreen(h, &mut p) != 0).then_some(p)
}
unsafe fn imm(h: HWND) -> Option<Rect> {
    let ctx = ImmGetContext(h);
    if ctx.is_null() {
        return None;
    }
    let mut form: CANDIDATEFORM = zeroed();
    let ok = ImmGetCandidateWindow(ctx, 0, &mut form);
    ImmReleaseContext(h, ctx);
    if ok == 0 || form.dwStyle != CFS_CANDIDATEPOS {
        return None;
    }
    let p = client(h, form.ptCurrentPos.x, form.ptCurrentPos.y)?;
    Some(Rect {
        x: p.x,
        y: p.y,
        w: 420,
        h: 120,
    })
}
struct Search {
    caret: Rect,
    excluded: [HWND; 3],
    best: Option<Rect>,
    roots: Vec<HWND>,
    child: bool,
    // 仅限本轮枚举，同一进程的多个窗口共用一次路径查询。
    processes: BTreeMap<u32, String>,
}
impl Search {
    fn process_name(&mut self, pid: u32, lookup: impl FnOnce(u32) -> String) -> &str {
        self.processes.entry(pid).or_insert_with(|| lookup(pid))
    }
    fn consider(&mut self, r: Rect) {
        if let Some(score) = r.score(self.caret) {
            if self
                .best
                .and_then(|b| b.score(self.caret))
                .is_none_or(|old| score < old)
            {
                self.best = Some(r)
            }
        }
    }
}
unsafe extern "system" fn inspect(h: HWND, param: LPARAM) -> i32 {
    let s = &mut *(param as *mut Search);
    if s.excluded.contains(&h) || IsWindowVisible(h) == 0 {
        return 1;
    }
    let mut pid = 0;
    GetWindowThreadProcessId(h, &mut pid);
    if pid == 0 || pid == std::process::id() {
        return 1;
    }
    let name = s.process_name(pid, |id| process(id));
    let known = !name.is_empty();
    let ime = matches!(
        name,
        "wetype.exe" | "chsime.exe" | "textinputhost.exe" | "ctfmon.exe"
    ) || name.starts_with("wetype_");
    if ime && !s.child {
        s.roots.push(h)
    }
    let style = GetWindowLongW(h, GWL_STYLE) as u32;
    let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
    let popup = !s.child
        && known
        && style & WS_POPUP != 0
        && style & (WS_CHILD | WS_CAPTION) == 0
        && ex & (WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_NOACTIVATE) != 0;
    if ime || popup {
        if let Some(r) = window_rect(h) {
            s.consider(r)
        }
    }
    1
}

unsafe fn element_rect(e: &IUIAutomationElement) -> Option<Rect> {
    let r = e.CurrentBoundingRectangle().ok()?;
    let (w, h) = (r.right.checked_sub(r.left)?, r.bottom.checked_sub(r.top)?);
    (w > 0 && h > 0 && w < 1_000_000 && h < 1_000_000).then_some(Rect {
        x: r.left,
        y: r.top,
        w,
        h,
    })
}
unsafe fn range_bounds(range: &IUIAutomationTextRange) -> Option<Rect> {
    let a = range.GetBoundingRectangles().ok()?;
    if a.is_null() {
        return None;
    }
    let result = (|| {
        if SafeArrayGetDim(a) != 1 || SafeArrayGetElemsize(a) != 8 {
            return None;
        }
        let lo = SafeArrayGetLBound(a, 1).ok()?;
        if SafeArrayGetUBound(a, 1).ok()?.checked_sub(lo)? < 3 {
            return None;
        }
        let mut vals = [0f64; 4];
        for (i, v) in vals.iter_mut().enumerate() {
            SafeArrayGetElement(a, &(lo + i as i32), (v as *mut f64).cast()).ok()?;
            if !v.is_finite() || v.abs() > 1_000_000. {
                return None;
            }
        }
        let [x, y, w, h] = vals.map(|v| v.round() as i32);
        (h > 0).then_some(Rect {
            x,
            y,
            w: w.max(1),
            h,
        })
    })();
    let _ = SafeArrayDestroy(a);
    result
}
unsafe fn range_caret(r: IUIAutomationTextRange) -> Option<Rect> {
    let (s, e) = (TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End);
    if r.MoveEndpointByRange(e, &r, s).is_ok() {
        if r.MoveEndpointByUnit(e, TextUnit_Character, 1).unwrap_or(0) > 0 {
            if let Some(b) = range_bounds(&r) {
                return Some(Rect { w: 1, ..b });
            }
            let _ = r.MoveEndpointByRange(e, &r, s);
        }
        if r.MoveEndpointByUnit(s, TextUnit_Character, -1).unwrap_or(0) < 0 {
            if let Some(b) = range_bounds(&r) {
                return Some(Rect {
                    x: b.right(),
                    w: 1,
                    ..b
                });
            }
        }
    }
    let _ = r.ExpandToEnclosingUnit(TextUnit_Character);
    range_bounds(&r)
}
unsafe fn uia_caret(u: &IUIAutomation, s: &mut Sample) -> Option<(Rect, Option<Rect>)> {
    let e = u.GetFocusedElement().ok()?;
    let focus = element_rect(&e);
    if let Some(r) = e
        .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
        .and_then(|p| p.GetSelection())
        .and_then(|a| a.GetElement(0))
        .ok()
        .and_then(|r| range_caret(r))
    {
        s.source = "uia";
        return Some((r, focus));
    }
    let mut active = Flag(0);
    if let Ok(r) = e
        .GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id)
        .and_then(|p| p.GetCaretRange(&mut active))
    {
        if active.as_bool() {
            if let Some(r) = range_caret(r) {
                s.source = "uia";
                return Some((r, focus));
            }
        }
    }
    let f = focus?;
    if e.CurrentControlType().ok()? != UIA_EditControlTypeId
        || e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .ok()?
            .CurrentIsReadOnly()
            .ok()?
            .as_bool()
    {
        return None;
    }
    s.source = "uia_edit";
    Some((
        Rect {
            x: f.x + (f.w / 4).min(f.h / 2),
            w: 1,
            ..f
        },
        focus,
    ))
}

struct Cache {
    session: u64,
    fg: usize,
    when: Instant,
    caret: Rect,
    rect: Option<Rect>,
}
#[derive(Default)]
struct Reader {
    uia: Option<IUIAutomation>,
    cache: Option<Cache>,
}
impl Reader {
    unsafe fn ui(&mut self) -> Option<&IUIAutomation> {
        if self.uia.is_none() {
            self.uia = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()
        }
        self.uia.as_ref()
    }
    unsafe fn query(&mut self, s: &mut Sample) -> Option<Context> {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return None;
        }
        let mut pid = 0;
        let tid = GetWindowThreadProcessId(fg, &mut pid);
        if tid == 0 || pid == std::process::id() {
            return None;
        }
        s.process = process(pid);
        let mut g: GUITHREADINFO = zeroed();
        g.cbSize = size_of::<GUITHREADINFO>() as u32;
        let start = Instant::now();
        let valid = GetGUIThreadInfo(tid, &mut g) != 0;
        s.elapsed("gui", start);
        let ime = if !g.hwndFocus.is_null() {
            g.hwndFocus
        } else if !g.hwndCaret.is_null() {
            g.hwndCaret
        } else {
            fg
        };
        let r = g.rcCaret;
        let native = if valid && !g.hwndCaret.is_null() {
            client(g.hwndCaret, r.left, r.top)
        } else {
            None
        };
        let (caret, focus) = if let Some(p) = native {
            s.source = "guithreadinfo";
            (
                Rect {
                    x: p.x,
                    y: p.y,
                    w: (r.right - r.left).max(1),
                    h: (r.bottom - r.top).max(1),
                },
                window_rect(ime),
            )
        } else {
            let start = Instant::now();
            let result = self.ui().and_then(|u| uia_caret(u, s));
            s.elapsed("uia_caret", start);
            result?
        };
        let mut ctx = Context {
            fg: fg as usize,
            caret,
            focus,
            candidate: None,
        };
        if let Some(old) = &self.cache {
            let (x, y) = old.caret.center();
            let (cx, cy) = caret.center();
            if old.session == s.session
                && old.fg == ctx.fg
                && old.when.elapsed().as_millis() < 200
                && x.abs_diff(cx) <= 24
                && y.abs_diff(cy) <= 24
            {
                s.ime = "cache";
                ctx.candidate = old.rect;
                return Some(ctx);
            }
        }
        let mut search = Search {
            caret,
            excluded: [fg, g.hwndFocus, g.hwndCaret],
            best: None,
            roots: vec![],
            child: false,
            processes: BTreeMap::from([(pid, s.process.clone())]),
        };
        let start = Instant::now();
        EnumWindows(Some(inspect), (&mut search as *mut Search) as isize);
        search.child = true;
        for h in std::mem::take(&mut search.roots) {
            EnumChildWindows(h, Some(inspect), (&mut search as *mut Search) as isize);
        }
        s.elapsed("wechat", start);
        if search.best.is_some() {
            s.ime = "wechat"
        } else {
            let start = Instant::now();
            search.best = imm(ime);
            s.elapsed("imm", start);
            if search.best.is_some() {
                s.ime = "imm"
            }
        }
        if search.best.is_none() {
            let start = Instant::now();
            if let Some(u) = self.ui() {
                for x in [
                    caret.x + 2,
                    caret.right() + 11,
                    caret.right() + 47,
                    caret.right() + 95,
                    caret.right() + 179,
                    caret.right() + 299,
                ] {
                    for y in [
                        caret.bottom() + 3,
                        caret.bottom() + 11,
                        caret.bottom() + 23,
                        caret.bottom() + 39,
                        caret.bottom() + 59,
                        caret.y - 4,
                    ] {
                        if let Ok(e) = u.ElementFromPoint(Point { x, y }) {
                            if let Some(r) = element_rect(&e) {
                                if !r.inside(caret.center())
                                    && r.score(caret).is_some()
                                    && e.CurrentProcessId().unwrap_or_default() as u32
                                        != std::process::id()
                                {
                                    search.consider(r)
                                }
                            }
                        }
                    }
                }
                if search.best.is_some() {
                    s.ime = "uia"
                }
            }
            s.elapsed("uia_cand", start);
        }
        ctx.candidate = search.best;
        self.cache = Some(Cache {
            session: s.session,
            fg: ctx.fg,
            when: Instant::now(),
            caret,
            rect: ctx.candidate,
        });
        Some(ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lookup_once_per_process_per_scan() {
        let scan = || Search {
            caret: Rect::default(),
            excluded: [std::ptr::null_mut(); 3],
            best: None,
            roots: vec![],
            child: false,
            processes: BTreeMap::new(),
        };
        let mut first = scan();
        assert_eq!(
            first.process_name(42, |_| "example.exe".into()),
            "example.exe"
        );
        assert_eq!(first.process_name(42, |_| panic!()), "example.exe");
        assert_eq!(first.process_name(43, |_| String::new()), "");
        assert_eq!(first.process_name(43, |_| panic!()), "");
        assert_eq!(scan().process_name(42, |_| "other.exe".into()), "other.exe");
    }
}
