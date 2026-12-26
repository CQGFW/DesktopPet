//! 以原版的几何、动画和输入时序为回归基准。不读取真实按键，不写入偏好。
use super::*;
fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect { x, y, w, h }
}
fn default_size() -> Size {
    Size::new(1., 1., true)
}
#[test]
fn matches_default_geometry() {
    let s = default_size();
    assert_eq!(s.window(), (355, 380));
    assert_eq!(s.cat(), r(41, 86, 273, 260));
}
#[test]
fn zoom_anchor() {
    for dpi in [1., 1.25, 1.5, 2.] {
        for scale in [0.2, 0.25, 0.3, 0.4, 0.8, 1., 1.5] {
            for kb in [true, false] {
                let s = Size::new(scale, dpi, kb);
                let foot = (-1500, 1070);
                assert_eq!(s.anchor(s.place(foot)), foot);
                assert_eq!(s.bottom > 0, kb);
            }
        }
    }
}
#[test]
fn breath_limits_and_feet() {
    let s = default_size();
    for f in [-1., 0., 1.] {
        let [x, y, w, h] = layout(s, 1., f, None, 0);
        assert!((x * 2. + w - 355.).abs() < 0.001);
        assert!((y + h - 346.).abs() < 0.001);
        assert!((h - 260.).abs() <= 3.901);
    }
}
#[test]
fn click_curves() {
    let s = default_size();
    let run = |a, t| layout(s, 1., 0., Some((a, 0)), t);
    assert!((run(Action::Jump, 310)[1] - 8.).abs() < 0.01);
    assert!((run(Action::Squash, 182)[3] - 161.2).abs() < 0.01);
    assert!(run(Action::Shake, 58)[0] > run(Action::Shake, 525)[0]);
}
#[test]
fn wall_pins_edge() {
    let s = default_size();
    for face in [-1., 1.] {
        let a = Action::Impact(Wall::Right, 1500.);
        let [x, _, w, _] = layout(s, face, 0., Some((a, 0)), 76);
        assert!(w < 190.);
        assert!((if face > 0. { x + w - 314. } else { x - 41. }).abs() < 0.001)
    }
}
#[test]
fn head_ignores_padding_and_mirrors() {
    let s = default_size();
    assert_eq!(s.angle((2, 2), 1.), 0.);
    assert!(s.angle((280, 100), 1.) > 0.);
    assert!(s.angle((75, 100), -1.) < 0.);
    assert!(s.angle((100, 300), 1.).abs() <= 12_f32.to_radians() + 1e-6);
}
#[test]
fn gentle_release_does_not_fly() {
    let mut d = Drag::new(0, (0, 0), (0, 0));
    d.track(50, (100, 0));
    assert!(d.velocity(140, (100, 0), 1.).is_none());
    assert!(d.velocity(51, (100, 0), 1.).is_some());
}
#[test]
fn bound_diagonal_speed() {
    let mut d = Drag::new(0, (0, 0), (0, 0));
    d.track(25, (100, 100));
    let (x, y) = d.velocity(25, (100, 100), 1.).unwrap();
    assert!((x.hypot(y) - 3000.).abs() < 0.01);
    assert_eq!(x, y)
}
#[test]
fn fling_bounces_then_settles() {
    let mut f = Flight {
        x: 0.,
        y: 0.,
        vx: -2300.,
        vy: -1500.,
        screen: r(0, 0, 1366, 768),
        start: 0,
    };
    let s = default_size();
    let mut hits = vec![];
    for _ in 0..625 {
        if let Some((wall, _)) = f.step(0.016, s) {
            hits.push(wall)
        }
        assert!((-41.0..=1052.).contains(&f.x));
        assert!((-86.0..=388.).contains(&f.y));
    }
    assert!(hits.contains(&Wall::Left));
    assert!(hits.contains(&Wall::Top));
    assert!(f.grounded(s) && f.vx.abs() < 30.);
}
#[test]
fn walk_fits_quadrant() {
    let s = default_size();
    let a = s.walk_bounds(r(-1920, 0, 1920, 1080));
    assert_eq!((a.x, a.y), (-960, 540));
    assert_eq!(a.right() - 1 + s.window().0, 0);
    assert_eq!(a.bottom() - 1 + s.window().1, 1080);
}
#[test]
fn ime_avoidance() {
    let c = r(500, 300, 2, 20);
    let f = Some(r(450, 280, 220, 45));
    let screen = r(0, 0, 1280, 720);
    assert_eq!(safe_position(c, f, None, (60, 52), screen, 1.), (470, 386));
    let p = safe_position(c, f, Some(r(470, 325, 280, 80)), (60, 52), screen, 1.);
    assert_eq!(p, (762, 283));
}
#[test]
fn unknown_candidate_on_hidpi() {
    let p = safe_position(
        r(-1500, 200, 2, 30),
        Some(r(-1920, 0, 1920, 1080)),
        None,
        (105, 116),
        r(-1920, 0, 1920, 1080),
        1.5,
    );
    assert_eq!(p, (-1552, 329));
}
#[test]
fn screen_corner() {
    let p = safe_position(
        r(1268, 690, 2, 20),
        Some(r(1200, 680, 79, 39)),
        None,
        (60, 52),
        r(0, 0, 1280, 720),
        1.,
    );
    assert!(p.0 <= 1220 && p.1 <= 668);
    assert!(p.0 + 60 <= 1200 || p.1 + 52 <= 680);
}
#[test]
fn reject_non_ime() {
    let c = r(226, 105, 2, 22);
    for b in [
        r(216, 134, 20, 10),
        r(216, 134, 2000, 44),
        r(216, 134, 572, 400),
        r(600, 134, 572, 44),
    ] {
        assert_eq!(b.score(c), None)
    }
    assert!(r(216, 134, 572, 44).score(c) < r(216, 134, 300, 44).score(c));
}
#[test]
fn multiple_keys_and_statistics() {
    let mut k = keys::Keys::default();
    for (id, c) in "aA&Bvn".chars().enumerate() {
        k.down(
            c.to_ascii_uppercase() as u16,
            id as u32,
            c.to_string(),
            true,
            0,
            false,
        );
    }
    assert_eq!(k.progress(0), [1., 1.]);
    k.up(0, 100);
    assert_eq!(k.progress(500), [1., 1.]);
    let top = k.top();
    assert_eq!(top.len(), 5);
    assert_eq!(top[2], "&&　1 次");
    k.reset();
    assert_eq!(k.progress(500), [0., 0.]);
    assert_eq!(top, k.top());
}
#[test]
fn isolated_window_state_machine() {
    unsafe {
        let (h, b) = shell::create(true).unwrap();
        draw::tests::check_idle_cycle(h);
        let mut pet = Pet::new(h, b, true, Log::new(true)).unwrap();
        assert!(!pet.registered);
        // 检查 Win32 原始输入注册路径，立即注销，不读取设备事件。
        assert!(keys::register(h, true));
        assert!(keys::register(h, false));
        pet.reduced = false;
        pet.update(0, pet.pos).unwrap();
        let original = pet.pos;
        let old_size = pet.size.window();
        let context = Some(probe::Context {
            fg: 10,
            caret: r(500, 300, 1, 18),
            focus: None,
            candidate: None,
        });
        pet.deadline = 1000;
        pet.accept_context(1, 1, context, 10);
        assert!(pet.saved.is_none());
        pet.accept_context(2, 0, context, 11);
        assert!(pet.saved.is_none());
        for t in 3..10 {
            pet.accept_context(t, 0, context, 10);
        }
        assert!(pet.saved.is_some());
        assert_eq!(pet.size.h, (pet.size.dpi * 52.).round() as i32);
        pet.update(1000, pet.pos).unwrap();
        assert_eq!(pet.pos, original);
        assert_eq!(pet.size.window(), old_size);
        // 右键菜单吃掉 READY 时主循环仍应清除过期请求。
        pet.probe.queue_test_result(0);
        pet.update(1000, pet.pos).unwrap();
        assert!(!pet.probe.busy);
        assert!(pet.saved.is_none());
        pet.settings.walk = true;
        pet.movement(1001, 0.033);
        assert!(pet.walk.is_some());
        pet.reduced = true;
        let p = pet.pos;
        pet.movement(1002, 0.033);
        assert_eq!(pet.pos, p);
        pet.play(1002);
        assert!(pet.action.is_none());
        let mut message: MSG = zeroed();
        message.message = WM_MOUSEWHEEL;
        message.wParam = 120 << 16;
        let foot = pet.size.anchor(p);
        pet.event(&message, 1003).unwrap();
        assert!(pet.settings.scale > 1.);
        assert_eq!(pet.size.anchor(pet.pos), foot);
        pet.settings.walk = false;
        pet.update(1003, pet.pos).unwrap();
        assert_eq!(pet.frame_at, u64::MAX);
        pet.reduced = false;
        message.message = WM_APP + 4;
        message.wParam = 0;
        pet.event(&message, 1004).unwrap();
        pet.update(1004, pet.pos).unwrap();
        assert!(pet.hidden && pet.timer > 100);
        message.wParam = 1;
        pet.event(&message, 1005).unwrap();
        pet.update(1005, pet.pos).unwrap();
        assert!(!pet.hidden && pet.frame_at < 1200);
        KillTimer(h, 1);
        DestroyWindow(b);
        DestroyWindow(h);
    }
}

#[test]
fn synthetic_key_identity_and_tap() {
    use windows_sys::Win32::UI::Input::RAWKEYBOARD;
    let mut input = RAWKEYBOARD {
        MakeCode: 28,
        VKey: 13,
        ..unsafe { zeroed() }
    };
    let id = keys::key_id(&input);
    let mut state = keys::Keys::default();
    unsafe {
        state.event(&input, 0, false);
    }
    assert_eq!(state.label, "↵");
    assert_eq!(state.progress(35), [0., 1.]);
    input.Flags = 1;
    unsafe {
        state.event(&input, 42, false);
    }
    assert_eq!(state.progress(225), [0., 0.]);
    input.Flags = 2;
    assert_ne!(keys::key_id(&input), id);
}
#[test]
fn builtin_quote_repeat_guard() {
    for click in [true, false] {
        let first = storage::pick(click, "", 0, true);
        assert_ne!(first, storage::pick(click, &first, 0, true));
    }
}
