//! Raw Input 仅供拍爪、短暂键名和本次进程的聚合计数。无按键序列或持久化。
use std::{
    collections::HashMap,
    mem::{size_of, zeroed},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Input::{KeyboardAndMouse::*, *},
        WindowsAndMessaging::*,
    },
};

pub unsafe fn register(hwnd: HWND, enable: bool) -> bool {
    let device = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 6,
        dwFlags: if enable {
            RIDEV_INPUTSINK
        } else {
            RIDEV_REMOVE
        },
        hwndTarget: if enable { hwnd } else { null_mut() },
    };
    RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0
}
pub unsafe fn raw(l: isize) -> Option<RAWKEYBOARD> {
    let mut input: RAWINPUT = zeroed();
    let mut size = size_of::<RAWINPUT>() as u32;
    let n = GetRawInputData(
        l as HRAWINPUT,
        RID_INPUT,
        (&mut input as *mut RAWINPUT).cast(),
        &mut size,
        size_of::<RAWINPUTHEADER>() as u32,
    );
    if n == u32::MAX
        || n < (size_of::<RAWINPUTHEADER>() + size_of::<RAWKEYBOARD>()) as u32
        || input.header.dwType != RIM_TYPEKEYBOARD
        || input.header.hDevice.is_null()
    {
        return None;
    }
    let k = input.data.keyboard;
    (k.VKey != 255).then_some(k)
}
pub fn key_id(k: &RAWKEYBOARD) -> u32 {
    let scan = k.MakeCode as u32;
    if scan == 0 {
        0x10000 + k.VKey as u32
    } else {
        scan | (((k.Flags as u32) & 6) << 15)
    }
}
pub fn vk(k: &RAWKEYBOARD) -> u16 {
    let ext = k.Flags & 2 != 0;
    match k.VKey {
        16 => {
            if k.MakeCode == 54 {
                161
            } else {
                160
            }
        }
        17 => {
            if ext {
                163
            } else {
                162
            }
        }
        18 => {
            if ext {
                165
            } else {
                164
            }
        }
        v => v,
    }
}
unsafe fn decode(k: &RAWKEYBOARD) -> (String, bool) {
    let v = vk(k);
    let down = |v| GetAsyncKeyState(v) < 0;
    let altgr = down(165);
    let shortcut = down(91) || down(92) || down(164) || down(17) != altgr;
    let fixed = match v {
        8 => "⌫",
        9 => "Tab",
        13 => "↵",
        20 => "Caps",
        27 => "Esc",
        32 => "空格",
        33 => "PgUp",
        34 => "PgDn",
        35 => "End",
        36 => "Home",
        37 => "←",
        38 => "↑",
        39 => "→",
        40 => "↓",
        45 => "Ins",
        46 => "Del",
        91 | 92 => "Win",
        160 | 161 => "Shift",
        162 | 163 => "Ctrl",
        164 | 165 => "Alt",
        _ => "",
    };
    if !fixed.is_empty() {
        return (fixed.into(), v == 32 && !shortcut);
    }
    if (112..=135).contains(&v) {
        return (format!("F{}", v - 111), false);
    }
    let mut state = [0u8; 256];
    state[16] = u8::from(down(16)) * 128;
    state[20] = (GetKeyState(20) & 1) as u8;
    if altgr {
        for i in [17, 18, 165] {
            state[i] = 128;
        }
    }
    let mut b = [0u16; 64];
    let layout = GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), null_mut()));
    let count = ToUnicodeEx(
        v as u32,
        k.MakeCode as u32,
        state.as_ptr(),
        b.as_mut_ptr(),
        64,
        4,
        layout,
    );
    let label = String::from_utf16_lossy(&b[..(count.unsigned_abs() as usize).min(64)]);
    if !label.is_empty() && !label.chars().any(char::is_control) {
        return (label, count > 0 && !shortcut);
    }
    let n = GetKeyNameTextW(
        ((k.MakeCode as i32) << 16) | (((k.Flags as i32) & 2) << 23),
        b.as_mut_ptr(),
        64,
    );
    (String::from_utf16_lossy(&b[..n.max(0) as usize]), false)
}
#[derive(Default)]
pub struct Keys {
    held: HashMap<u32, usize>,
    pressed: [u32; 2],
    lift: [Option<u64>; 2],
    alternate: usize,
    pub label: String,
    pub clear_at: u64,
    counts: Vec<(char, u64)>,
}
impl Keys {
    pub fn reset(&mut self) {
        self.held.clear();
        self.pressed = [0; 2];
        self.lift = [None; 2];
        self.label.clear();
        self.clear_at = 0;
    }
    // 返回是否需要立即重绘。系统连发仍参与统计，但不重复播放拍爪。
    pub unsafe fn event(&mut self, k: &RAWKEYBOARD, now: u64, reduce: bool) -> bool {
        let id = key_id(k);
        if k.Flags & 1 != 0 {
            return self.up(id, now);
        }
        let (label, count) = decode(k);
        self.down(vk(k), id, label, count, now, reduce)
    }
    pub fn down(
        &mut self,
        v: u16,
        id: u32,
        label: String,
        count: bool,
        now: u64,
        reduce: bool,
    ) -> bool {
        if count {
            for c in if v == 32 { " " } else { &label }.chars() {
                if let Some(pair) = self.counts.iter_mut().find(|p| p.0 == c) {
                    pair.1 += 1
                } else {
                    self.counts.push((c, 1))
                }
            }
        }
        if reduce || self.held.contains_key(&id) {
            return false;
        }
        let side = match v {
            27 | 9 | 20 | 160 | 162 | 91 | 164 | 49..=54 => 0,
            8 | 13 | 161 | 163 | 186..=191 | 219..=222 | 48 | 55..=57 => 1,
            v if b"QWERTASDFGZXCVB".contains(&(v as u8)) => 0,
            v if b"YUIOPHJKLNM".contains(&(v as u8)) => 1,
            _ => {
                self.alternate ^= 1;
                self.alternate
            }
        };
        self.held.insert(id, side);
        self.pressed[side] += 1;
        self.lift[side] = Some(now + 90);
        self.label = label;
        self.clear_at = now + 550;
        true
    }
    pub fn up(&mut self, id: u32, now: u64) -> bool {
        if let Some(i) = self.held.remove(&id) {
            self.pressed[i] -= 1;
            if self.pressed[i] == 0 {
                self.lift[i] = Some(now.max(self.lift[i].unwrap_or(0)));
                return true;
            }
        }
        false
    }
    pub fn progress(&self, now: u64) -> [f32; 2] {
        [0, 1].map(|i| {
            if self.pressed[i] > 0 {
                1.
            } else if let Some(t) = self.lift[i] {
                let u = (now.saturating_sub(t) as f32 / 130.).min(1.);
                1. - u * u * (3. - 2. * u)
            } else {
                0.
            }
        })
    }
    pub fn lifting(&self, now: u64) -> bool {
        (0..2).any(|i| self.pressed[i] == 0 && self.lift[i].is_some_and(|t| t + 130 > now))
    }
    pub fn top(&self) -> Vec<String> {
        let mut v = self.counts.clone();
        v.sort_by_key(|p| std::cmp::Reverse(p.1));
        v.into_iter()
            .take(5)
            .map(|(c, n)| {
                format!(
                    "{}　{} 次",
                    match c {
                        ' ' => "空格".into(),
                        '&' => "&&".into(),
                        _ => c.to_string(),
                    },
                    n
                )
            })
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeats() {
        let mut k = Keys::default();
        for i in 0..3 {
            assert_eq!(k.down(65, 30, "a".into(), true, i, false), i == 0);
        }
        assert_eq!(k.top(), ["a　3 次"]);
        assert!(k.up(30, 50));
        assert!(!k.up(30, 51));
        assert_eq!(k.progress(90), [1., 0.]);
        assert_eq!(k.progress(220), [0., 0.]);
    }
    #[test]
    fn simultaneous_keys_do_not_release_a_busy_paw() {
        let mut k = Keys::default();
        assert!(k.down(65, 30, "a".into(), true, 0, false));
        assert!(k.down(83, 31, "s".into(), true, 1, false));
        assert!(!k.up(30, 2));
        assert_eq!(k.progress(200), [1., 0.]);
        assert!(k.up(31, 201));
        assert_eq!(k.progress(331), [0., 0.]);
    }
    #[test]
    fn reduced() {
        let mut k = Keys::default();
        assert!(!k.down(32, 1, "空格".into(), true, 1, true));
        assert_eq!(k.top(), ["空格　1 次"]);
        assert!(k.label.is_empty());
    }
}
