//! 所有窗口位置都使用虚拟桌面的物理像素，矩形右下边界不包含在内。
use std::collections::VecDeque;
use std::f32::consts::PI;
pub type Pos = (i32, i32);
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl Rect {
    pub fn right(self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(self) -> i32 {
        self.y + self.h
    }
    pub fn center(self) -> Pos {
        (self.x + (self.w - 1) / 2, self.y + (self.h - 1) / 2)
    }
    pub fn inside(self, (x, y): Pos) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    fn grow(self, g: i32) -> Self {
        Self {
            x: self.x - g,
            y: self.y - g,
            w: self.w + 2 * g,
            h: self.h + 2 * g,
        }
    }
    fn intersects(self, r: Self) -> bool {
        self.x < r.right() && self.right() > r.x && self.y < r.bottom() && self.bottom() > r.y
    }
    pub fn score(self, caret: Self) -> Option<(i32, i32)> {
        if !(80..=1200).contains(&self.w) || !(24..=180).contains(&self.h) {
            return None;
        }
        let dx = (self.x - caret.right() + 1)
            .max(caret.x - self.right() + 1)
            .max(0);
        let dy = (self.y - caret.bottom() + 1)
            .max(caret.y - self.bottom() + 1)
            .max(0);
        if dx > 240 || dy > 240 {
            return None;
        }
        Some((dx * dx + dy * dy, -self.w))
    }
}
pub fn safe_position(
    c: Rect,
    focus: Option<Rect>,
    candidate: Option<Rect>,
    (w, h): Pos,
    s: Rect,
    dpi: f32,
) -> Pos {
    let gap = (12. * dpi).round() as i32;
    let clamp = |x: i32| x.min(s.right() - w).max(s.x);
    let (cx, cy) = c.center();
    let center = clamp(cx - w / 2);
    let side = cy - h / 2;
    let top = c.y - gap - h;
    let mut avoid = vec![];
    if let Some(f) = focus
        .filter(|f| f.inside((cx, cy)) && f.h <= ((96. * dpi) as i32).max(h + gap * 2).max(c.h * 4))
    {
        avoid.push(f.grow(gap))
    }
    let mut y = c.bottom()
        + if candidate.is_none() {
            (66. * dpi) as i32
        } else {
            gap
        };
    let below = |y| Rect { x: center, y, w, h };
    let mut choices = Vec::new();
    if let Some(r) = candidate {
        let a = r.grow(gap);
        avoid.push(a);
        if below(y).intersects(a) {
            choices.extend([
                (a.x - w, side),
                (a.right(), side),
                (center, a.bottom()),
                (center, top),
            ]);
        }
    }
    for _ in 0..=avoid.len() {
        if let Some(v) = avoid
            .iter()
            .filter(|a| below(y).intersects(**a))
            .map(|a| a.bottom())
            .max()
        {
            y = v
        } else {
            break;
        }
    }
    if choices.is_empty() {
        choices.extend([
            (center, y),
            (center, top),
            (c.x - gap - w, side),
            (c.right() + gap, side),
        ])
    }
    for a in &avoid {
        choices.extend([
            (center, a.y - h - 1),
            (a.x - w - 1, side),
            (a.right() + 1, side),
            (center, a.bottom() + 1),
        ])
    }
    for (x, y) in choices {
        let x = clamp(x);
        if y >= s.y
            && y + h <= s.bottom()
            && x + w <= s.right()
            && avoid.iter().all(|a| !a.intersects(Rect { x, y, w, h }))
        {
            return (x, y);
        }
    }
    (center, y.min(s.bottom() - h).max(s.y))
}
#[derive(Clone, Copy)]
pub struct Size {
    pub w: i32,
    pub h: i32,
    pub pad: i32,
    pub bottom: i32,
    pub dpi: f32,
}
impl Size {
    pub fn new(scale: f32, dpi: f32, kb: bool) -> Self {
        let h = (260. * scale * dpi).round();
        let w = (h * 631. / 600.).round();
        Self {
            w: w as i32,
            h: h as i32,
            pad: (w * 0.15).round() as i32,
            bottom: if kb { (h * 0.12).round() as i32 } else { 0 },
            dpi,
        }
    }
    pub fn window(self) -> Pos {
        (
            self.w + self.pad * 2,
            self.h + self.bottom + (self.h as f32 * 0.32 + 6. * self.dpi).round() as i32,
        )
    }
    pub fn cat(self) -> Rect {
        Rect {
            x: self.pad,
            y: self.window().1 - self.bottom - self.h - (3. * self.dpi).round() as i32,
            w: self.w,
            h: self.h,
        }
    }
    pub fn anchor(self, pos: Pos) -> Pos {
        let (w, h) = self.window();
        (pos.0 + w / 2, pos.1 + h)
    }
    pub fn place(self, foot: Pos) -> Pos {
        let (w, h) = self.window();
        (foot.0 - w / 2, foot.1 - h)
    }
    pub fn walk_bounds(self, s: Rect) -> Rect {
        let (w, h) = self.window();
        let x = s.x + s.w / 2;
        let y = s.y + s.h / 2;
        let dw = s.right() - x - w;
        let dh = s.bottom() - y - h;
        Rect {
            x: x + dw.min(0) / 2,
            y: y + dh.min(0),
            w: dw.max(0) + 1,
            h: dh.max(0) + 1,
        }
    }
    pub fn angle(self, p: Pos, face: f32) -> f32 {
        let c = self.cat();
        if !c.inside(p) {
            return 0.;
        }
        let dx = (p.0 - c.x) as f32 - c.w as f32 * (0.5 + 0.16 * face);
        let dy = c.h as f32 * 0.34 - (p.1 - c.y) as f32;
        (0.5 * dx.atan2(dy.max(8. * self.dpi))).clamp(-PI / 15., PI / 15.)
    }
}

#[derive(Default)]
pub struct Drag {
    pub offset: Pos,
    pub start: Pos,
    samples: VecDeque<(u64, Pos)>,
}
impl Drag {
    pub fn new(t: u64, pos: Pos, p: Pos) -> Self {
        Self {
            offset: (p.0 - pos.0, p.1 - pos.1),
            start: p,
            samples: VecDeque::from([(t, p)]),
        }
    }
    pub fn track(&mut self, t: u64, p: Pos) {
        while self.samples.len() >= 256 || self.samples.front().is_some_and(|a| t - a.0 > 200) {
            self.samples.pop_front();
        }
        self.samples.push_back((t, p));
    }
    pub fn velocity(&self, t: u64, p: Pos, dpi: f32) -> Option<(f32, f32)> {
        if t - self.samples.back()?.0 > 80 {
            return None;
        }
        let (then, first) = self.samples.iter().find(|a| t - a.0 <= 120)?;
        let span = (t - then) as f32;
        if span < 20. {
            return None;
        }
        let vx = (p.0 - first.0) as f32 * 1000. / span;
        let vy = (p.1 - first.1) as f32 * 1000. / span;
        let v = vx.hypot(vy);
        let k = (3000. * dpi / v).min(1.);
        (v >= 500. * dpi).then_some((vx * k, vy * k))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wall {
    Left,
    Right,
    Top,
    Bottom,
}
pub struct Flight {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub screen: Rect,
    pub start: u64,
}
impl Flight {
    pub fn step(&mut self, dt: f32, size: Size) -> Option<(Wall, f32)> {
        let damp = (-0.8 * dt).exp();
        self.vx *= damp;
        self.vy = (self.vy + 600. * size.dpi * dt) * damp;
        let r = size.cat();
        let mut hit = None;
        let mut bounce = |p: &mut f32, v: &mut f32, lo: i32, hi: i32, a, b, friction: f32| {
            if lo >= hi {
                *p = (lo + hi) as f32 / 2.;
                *v = 0.;
                return;
            }
            *p = (*p + *v * dt).clamp(lo as f32, hi as f32);
            let wall = if *p <= lo as f32 && *v < 0. {
                a
            } else if *p >= hi as f32 && *v > 0. {
                b
            } else {
                return;
            };
            let speed = v.abs() / size.dpi;
            if wall == Wall::Bottom && speed < 60. {
                *v = 0.;
                return;
            }
            if speed >= 200. && hit.is_none_or(|(_, old)| speed > old) {
                hit = Some((wall, speed))
            }
            *v *= -friction;
        };
        let s = self.screen;
        bounce(
            &mut self.x,
            &mut self.vx,
            s.x - r.x,
            s.right() - r.right(),
            Wall::Left,
            Wall::Right,
            0.75,
        );
        bounce(
            &mut self.y,
            &mut self.vy,
            s.y - r.y,
            s.bottom() - size.window().1,
            Wall::Top,
            Wall::Bottom,
            0.70,
        );
        if self.grounded(size) {
            self.vx *= (-2.5 * dt).exp()
        }
        hit
    }
    pub fn grounded(&self, size: Size) -> bool {
        self.y >= (self.screen.bottom() - size.window().1) as f32 && self.vy == 0.
    }
}
#[derive(Clone, Copy)]
pub enum Action {
    Jump,
    Squash,
    Shake,
    Impact(Wall, f32),
}
impl Action {
    pub fn duration(self) -> u64 {
        match self {
            Self::Jump => 620,
            Self::Squash => 520,
            Self::Shake => 700,
            Self::Impact(..) => 380,
        }
    }
}
pub fn layout(
    size: Size,
    face: f32,
    breath: f32,
    action: Option<(Action, u64)>,
    now: u64,
) -> [f32; 4] {
    let w = size.w as f32;
    let h = size.h as f32;
    let (mut dx, mut dy, mut sx, mut sy) = (0., 0., 1., 1.);
    if let Some((a, t)) = action {
        let u = ((now - t) as f32 / a.duration() as f32).min(1.);
        let curve = |peak: f32| {
            if u < peak {
                (u / peak * PI / 2.).sin()
            } else {
                let v = (u - peak) / (1. - peak);
                (-4. * v).exp() * (v * 1.5 * PI).cos()
            }
        };
        match a {
            Action::Jump => dy = h * 1.2 * u * (1. - u),
            Action::Shake => dx = w * 0.055 * (-3. * u).exp() * (u * 6. * PI).sin(),
            Action::Squash => {
                sy = 1. - 0.38 * curve(0.35);
                sx = 1. + (1. - sy) * 0.6
            }
            Action::Impact(side, speed) => {
                let d = (0.15 + 0.2 * (speed / 1500.).min(1.)) * curve(0.2);
                match side {
                    Wall::Left | Wall::Right => {
                        sx = 1. - d;
                        sy = 1. + d * 0.6;
                        dx = w * d * face * if side == Wall::Right { 0.5 } else { -0.5 }
                    }
                    _ => {
                        sy = 1. - d;
                        sx = 1. + d * 0.6;
                        if side == Wall::Top {
                            dy = h * d.max(0.)
                        }
                    }
                }
            }
        }
    }
    let width = w * sx * (1. - 0.006 * breath);
    let height = h * sy * (1. + 0.015 * breath);
    [
        (size.window().0 as f32 - width) / 2. + dx,
        size.cat().bottom() as f32 - height - dy,
        width,
        height,
    ]
}
