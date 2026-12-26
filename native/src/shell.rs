use crate::{
    motion::{Pos, Rect},
    storage::{self, Settings, SCALES},
    wide,
};
use std::{
    io::Write,
    mem::{size_of, zeroed},
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*, Threading::*},
    UI::{HiDpi::*, Shell::ShellExecuteW, WindowsAndMessaging::*},
};
pub const WAKE: u32 = WM_APP + 1;
const CLASS: &str = "DesktopPetRust1";
pub struct Guard(HANDLE);
impl Drop for Guard {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
pub unsafe fn acquire(isolated: bool) -> Option<Guard> {
    let user: String = std::env::var("USERNAME")
        .unwrap_or_else(|_| "default".into())
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    let name = format!(
        "DesktopPet-{user}{}",
        if isolated { "-preview" } else { "" }
    );
    let mutex_name = wide(&format!(r"Local\{name}"));
    let h = CreateMutexW(null(), 0, mutex_name.as_ptr());
    let existing = GetLastError() == ERROR_ALREADY_EXISTS;
    if h.is_null() {
        return None;
    }
    let guard = Guard(h);
    if !existing {
        return Some(guard);
    }
    for _ in 0..8 {
        let hwnd = FindWindowW(wide(CLASS).as_ptr(), wide(title(isolated)).as_ptr());
        if !hwnd.is_null() {
            PostMessageW(hwnd, WAKE, 0, 0);
            break;
        }
        if !isolated {
            if let Ok(mut pipe) = std::fs::OpenOptions::new()
                .write(true)
                .open(format!(r"\\.\pipe\{name}"))
            {
                let _ = pipe.write_all(b"show");
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    None
}
fn title(preview: bool) -> &'static str {
    if preview {
        "DesktopPet Rust Preview"
    } else {
        "DesktopPet Rust"
    }
}
// 窗口过程只转发可能同步重入的通知。所有状态修改都在主消息循环处理。
unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => {
            PostQuitMessage(0);
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_SHOWWINDOW => {
            PostMessageW(h, WM_APP + 4, w, 0);
            DefWindowProcW(h, msg, w, l)
        }
        WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            PostMessageW(h, WM_APP + 2, 0, 0);
            0
        }
        WM_CAPTURECHANGED | WM_KILLFOCUS => {
            PostMessageW(h, WM_APP + 3, 0, 0);
            0
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}
pub unsafe fn create(isolated: bool) -> windows::core::Result<(HWND, HWND)> {
    let module = GetModuleHandleW(null());
    let name = wide(CLASS);
    let mut class: WNDCLASSW = zeroed();
    class.lpfnWndProc = Some(proc);
    class.hInstance = module;
    class.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
    class.lpszClassName = name.as_ptr();
    if RegisterClassW(&class) == 0 {
        return Err(windows::core::Error::from_win32());
    }
    let make = |label: &str, ex| {
        CreateWindowExW(
            ex | WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            name.as_ptr(),
            wide(label).as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            module,
            null(),
        )
    };
    let h = make(title(isolated), 0);
    let bubble = make("DesktopPet Bubble", WS_EX_TRANSPARENT);
    if h.is_null() || bubble.is_null() {
        return Err(windows::core::Error::from_win32());
    }
    Ok((h, bubble))
}
pub unsafe fn top(h: HWND, on: bool) {
    SetWindowPos(
        h,
        if on { HWND_TOPMOST } else { HWND_NOTOPMOST },
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
    );
}
pub unsafe fn cursor() -> Pos {
    let mut p = zeroed();
    GetCursorPos(&mut p);
    (p.x, p.y)
}
pub unsafe fn screen((x, y): Pos) -> (Rect, f32) {
    let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
    let mut info: MONITORINFO = zeroed();
    info.cbSize = size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(m, &mut info);
    let r = info.rcWork;
    let (mut dx, mut dy) = (96, 96);
    let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    (
        Rect {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
        },
        (dx as f32 / 96.).clamp(1., 5.),
    )
}
pub unsafe fn reduced() -> bool {
    let mut on = 1i32;
    SystemParametersInfoW(
        SPI_GETCLIENTAREAANIMATION,
        0,
        (&mut on as *mut i32).cast(),
        0,
    ) != 0
        && on == 0
}

pub unsafe fn popup(
    h: HWND,
    s: &Settings,
    stats: Vec<String>,
    isolated: bool,
    available: bool,
) -> u32 {
    let m = CreatePopupMenu();
    let count = CreatePopupMenu();
    let scale = CreatePopupMenu();
    let add = |menu: HMENU, id: usize, text: &str, flags: u32| {
        AppendMenuW(menu, flags, id, wide(text).as_ptr());
    };
    let check = |v| if v { MF_CHECKED } else { 0 };
    add(
        m,
        0,
        concat!("DesktopPet ", env!("CARGO_PKG_VERSION"), " · Rust"),
        MF_GRAYED,
    );
    add(m, 0, "", MF_SEPARATOR);
    add(m, 1, "始终置顶", check(s.top));
    add(m, 2, "自动走动", check(s.walk));
    add(
        m,
        3,
        if available {
            "键盘互动"
        } else {
            "键盘互动（不可用）"
        },
        check(s.keyboard) | if available { 0 } else { MF_GRAYED },
    );
    if stats.is_empty() {
        add(count, 0, "本次运行暂无输入", MF_GRAYED)
    }
    for entry in stats {
        add(count, 0, &entry, MF_GRAYED)
    }
    add(m, count as usize, "字符输入统计", MF_POPUP);
    add(m, 4, "输入跟随", check(s.follow));
    for v in SCALES {
        add(scale, v as usize, &format!("{v}%"), check(s.small == v))
    }
    add(m, scale as usize, "输入跟随大小", MF_POPUP);
    add(
        m,
        5,
        "开机自动启动",
        if isolated {
            MF_GRAYED
        } else {
            check(storage::auto_enabled())
        },
    );
    add(m, 0, "", MF_SEPARATOR);
    add(m, 6, "编辑语录…", if isolated { MF_GRAYED } else { 0 });
    add(m, 7, "复制输入跟随诊断", 0);
    add(m, 8, "打开运行日志", if isolated { MF_GRAYED } else { 0 });
    add(m, 0, "", MF_SEPARATOR);
    add(m, 9, "退出", 0);
    let (x, y) = cursor();
    SetForegroundWindow(h);
    let id = TrackPopupMenu(
        m,
        TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
        x,
        y,
        0,
        h,
        null(),
    ) as u32;
    PostMessageW(h, WM_NULL, 0, 0);
    DestroyMenu(m);
    id
}
pub unsafe fn open(path: &Path) -> bool {
    ShellExecuteW(
        null_mut(),
        wide("open").as_ptr(),
        wide(&path.to_string_lossy()).as_ptr(),
        null(),
        null(),
        SW_SHOWNORMAL,
    ) as isize
        > 32
}
pub unsafe fn copy(h: HWND, s: &str) -> bool {
    let data = wide(s);
    let mem = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2);
    if mem.is_null() {
        return false;
    }
    let p = GlobalLock(mem);
    if p.is_null() {
        GlobalFree(mem);
        return false;
    }
    std::ptr::copy_nonoverlapping(data.as_ptr(), p.cast(), data.len());
    GlobalUnlock(mem);
    if OpenClipboard(h) == 0 {
        GlobalFree(mem);
        return false;
    }
    let ok = EmptyClipboard() != 0 && !SetClipboardData(13, mem).is_null();
    CloseClipboard();
    if !ok {
        GlobalFree(mem);
    }
    ok
}
