use crate::wide;
use serde_json::{json, Value};
use std::{
    env,
    fs::{self, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::SYSTEMTIME,
    System::{Registry::*, SystemInformation::GetLocalTime},
};
const SETTINGS: &str = r"Software\DesktopPet\DesktopPet";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const QUOTES: &str = include_str!("../../quotes.json");
pub const SCALES: [u32; 4] = [20, 25, 30, 40];

fn read(path: &str, key: &str) -> Option<String> {
    unsafe {
        let mut kind = 0;
        let mut data = [0u16; 2048];
        let mut len = std::mem::size_of_val(&data) as u32;
        if RegGetValueW(
            HKEY_CURRENT_USER,
            wide(path).as_ptr(),
            wide(key).as_ptr(),
            RRF_RT_ANY,
            &mut kind,
            data.as_mut_ptr().cast(),
            &mut len,
        ) != 0
        {
            return None;
        }
        match kind {
            REG_DWORD => Some((data[0] as u32 + ((data[1] as u32) << 16)).to_string()),
            REG_SZ | REG_EXPAND_SZ => Some(String::from_utf16_lossy(
                &data[..(len as usize / 2).saturating_sub(1)],
            )),
            _ => None,
        }
    }
}
fn write(path: &str, key: &str, value: &str) -> bool {
    if key == "input_scale_pct" {
        let Ok(v) = value.parse::<u32>() else {
            return false;
        };
        return unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                wide(path).as_ptr(),
                wide(key).as_ptr(),
                REG_DWORD,
                v.to_le_bytes().as_ptr().cast(),
                4,
            ) == 0
        };
    }
    let data = wide(value);
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            wide(path).as_ptr(),
            wide(key).as_ptr(),
            REG_SZ,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        ) == 0
    }
}
pub fn auto_enabled() -> bool {
    read(RUN, "DesktopPet").is_some()
}
pub fn autostart(on: bool) -> bool {
    if on {
        env::current_exe().is_ok_and(|p| write(RUN, "DesktopPet", &format!("\"{}\"", p.display())))
    } else {
        matches!(
            unsafe {
                RegDeleteKeyValueW(
                    HKEY_CURRENT_USER,
                    wide(RUN).as_ptr(),
                    wide("DesktopPet").as_ptr(),
                )
            },
            0 | 2
        )
    }
}
#[derive(Debug, PartialEq)]
pub struct Settings {
    pub top: bool,
    pub walk: bool,
    pub keyboard: bool,
    pub follow: bool,
    pub scale: f32,
    pub small: u32,
}
impl Settings {
    pub fn load(isolated: bool) -> Self {
        Self::parse(|key| if isolated { None } else { read(SETTINGS, key) })
    }
    fn parse(get: impl Fn(&str) -> Option<String>) -> Self {
        let flag = |key, default| match get(key).as_deref() {
            Some("true" | "1") => true,
            Some("false" | "0") => false,
            _ => default,
        };
        Self {
            top: flag("topmost", true),
            walk: flag("walk", false),
            keyboard: flag("keyboard", true),
            follow: flag("input_follow", true),
            scale: get("scale")
                .and_then(|s| s.parse().ok())
                .filter(|v| (0.25..=1.50).contains(v))
                .unwrap_or(1.),
            small: get("input_scale_pct")
                .and_then(|s| s.parse().ok())
                .filter(|v| SCALES.contains(v))
                .unwrap_or(20),
        }
    }
    pub fn save(&self) -> bool {
        [
            ("topmost", self.top.to_string()),
            ("walk", self.walk.to_string()),
            ("keyboard", self.keyboard.to_string()),
            ("input_follow", self.follow.to_string()),
            ("scale", self.scale.to_string()),
            ("input_scale_pct", self.small.to_string()),
        ]
        .into_iter()
        .all(|(k, v)| write(SETTINGS, k, &v))
    }
}

fn local() -> SYSTEMTIME {
    unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    }
}
fn folder(var: &str) -> PathBuf {
    env::var_os(var)
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("DesktopPet")
}
pub fn quotes_file() -> PathBuf {
    folder("APPDATA").join("quotes.json")
}
pub fn edit_file() -> std::io::Result<PathBuf> {
    let p = quotes_file();
    fs::create_dir_all(p.parent().unwrap())?;
    match OpenOptions::new().write(true).create_new(true).open(&p) {
        Ok(mut f) => f.write_all(QUOTES.as_bytes())?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    Ok(p)
}
fn pool(hour: u16) -> &'static str {
    match hour {
        5..=10 => "morning",
        11..=13 => "noon",
        14..=17 => "afternoon",
        18..=22 => "evening",
        _ => "night",
    }
}
fn candidates<'a>(base: &'a Value, custom: &'a Value, context: &str, hour: u16) -> Vec<&'a str> {
    let mut out = Vec::new();
    for key in [context, pool(hour)] {
        for source in [custom, base] {
            let n = out.len();
            if let Some(items) = source[key].as_array() {
                out.extend(
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty()),
                );
            }
            if out.len() > n {
                break;
            }
        }
    }
    out
}
pub fn pick(click: bool, last: &str, seed: u64, isolated: bool) -> String {
    let base = serde_json::from_str(QUOTES).unwrap_or_default();
    let custom = if isolated {
        Value::Null
    } else {
        fs::read(quotes_file())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    };
    let mut items = candidates(
        &base,
        &custom,
        if click { "click" } else { "idle" },
        local().wHour,
    );
    if items.iter().any(|s| *s != last) {
        items.retain(|s| *s != last)
    }
    if items.is_empty() {
        return "喵~".into();
    }
    items[seed as usize % items.len()].to_owned()
}

pub fn log_folder() -> PathBuf {
    folder("LOCALAPPDATA").join("logs")
}
pub fn debug(message: &str) {
    let file = env::var("DESKTOPPET_LOG").unwrap_or_default();
    let enabled = env::var("DESKTOPPET_DEBUG").unwrap_or_default();
    if file.trim().is_empty() && matches!(enabled.trim(), "" | "false" | "False" | "0") {
        return;
    }
    let t = local();
    let line = format!(
        "{:02}:{:02}:{:02} input_follow: {message}",
        t.wHour, t.wMinute, t.wSecond
    );
    if !file.trim().is_empty() {
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(file.trim())
        {
            let _ = writeln!(f, "{line}");
            return;
        }
    }
    let _ = writeln!(std::io::stderr(), "{line}");
}
fn previous(path: &std::path::Path) -> Option<Value> {
    let mut f = OpenOptions::new().read(true).append(true).open(path).ok()?;
    let start = f.metadata().ok()?.len().saturating_sub(65536);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut data = vec![];
    f.read_to_end(&mut data).ok()?;
    if !data.is_empty() && !data.ends_with(b"\n") {
        let _ = f.write_all(b"\n");
    }
    data.rsplit(|&b| b == b'\n')
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .find(|r| r.get("event").is_some() && r.get("time").is_some() && r.get("pid").is_some())
}
pub struct Log {
    start: Instant,
    folder: Option<PathBuf>,
}
impl Log {
    pub fn new(isolated: bool) -> Self {
        let this = Self {
            start: Instant::now(),
            folder: (!isolated).then(log_folder),
        };
        if let Some(dir) = &this.folder {
            let _ = fs::create_dir_all(dir);
            let old = previous(&dir.join("runtime.jsonl"));
            this.record("start", json!({}));
            if let Some(row) = old.filter(|r| r["event"] != "exit") {
                this.record("previous_incomplete",json!({"last_time":row["time"],"last_pid":row["pid"],"last_event":row["event"]}));
            }
            let fault = dir.join("fault.log");
            if fault.metadata().is_ok_and(|m| m.len() > 0)
                && fs::rename(fault, dir.join("fault.previous.log")).is_ok()
            {
                this.record("previous_fault", json!({}));
            }
            std::panic::set_hook(Box::new(|info| {
                let file = log_folder().join("fault.log");
                if let Ok(mut f) = OpenOptions::new().append(true).create(true).open(file) {
                    let _ = writeln!(
                        f,
                        "panic at {:?}\n{}",
                        info.location(),
                        std::backtrace::Backtrace::force_capture()
                    );
                }
            }));
        }
        this
    }
    pub fn record(&self, event: &str, mut row: Value) {
        let Some(dir) = &self.folder else { return };
        let p = dir.join("runtime.jsonl");
        if p.metadata().is_ok_and(|m| m.len() >= 1024 * 1024) {
            let _ = fs::rename(&p, dir.join("runtime.jsonl.1"));
        }
        let mut t = unsafe { std::mem::zeroed() };
        unsafe { windows_sys::Win32::System::SystemInformation::GetSystemTime(&mut t) };
        row["time"] = json!(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        ));
        row["pid"] = json!(std::process::id());
        row["event"] = json!(event);
        row["uptime_s"] = json!(self.start.elapsed().as_secs());
        row["version"] = json!(concat!(env!("CARGO_PKG_VERSION"), "-rust"));
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(file, "{row}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn truncated_log_tail() {
        let path = env::temp_dir().join(format!("pet-tail-{}.jsonl", std::process::id()));
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .unwrap();
        f.write_all(b"{\"event\":\"heartbeat\",\"pid\":1,\"time\":0}\n{\"even")
            .unwrap();
        drop(f);
        assert_eq!(previous(&path).unwrap()["event"], "heartbeat");
        assert!(fs::read(&path).unwrap().ends_with(b"\n"));
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn defaults() {
        let s = Settings::load(true);
        assert!(s.top && s.follow && s.keyboard && !s.walk);
        assert_eq!(s.small, 20);
    }
    #[test]
    fn settings_validation() {
        for val in ["NaN", "1.6", "0.1", "x"] {
            assert_eq!(Settings::parse(|_| Some(val.into())).scale, 1.)
        }
        assert_eq!(Settings::parse(|_| Some("25".into())).small, 25);
    }
    #[test]
    fn times() {
        assert_eq!(
            [4, 5, 11, 14, 18, 23].map(pool),
            ["night", "morning", "noon", "afternoon", "evening", "night"]
        );
    }
    #[test]
    fn override_pool() {
        assert_eq!(
            candidates(
                &json!({"idle":["old"],"night":["n"]}),
                &json!({"idle":[1," x "],"night":[]}),
                "idle",
                23
            ),
            ["x", "n"]
        );
    }
}
