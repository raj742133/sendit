//! Network address detection and file-name safety.
use std::net::IpAddr;
use std::path::Path;

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};

#[derive(Clone, Debug)]
pub struct Lan {
    pub ip: String,
    pub name: String,
    pub score: i32,
}

const VIRTUAL: &[&str] = &[
    "vethernet", "virtualbox", "vmware", "vbox", "hyper-v", "wsl", "docker", "loopback", "tailscale",
    "zerotier", "vpn", "tap-", "tun", "bluetooth", "npcap", "vmnet", "utun", "br-", "veth",
];

fn is_private(o: [u8; 4]) -> bool {
    o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
}

/// Candidate LAN IPv4 addresses, best first. Wi-Fi / Ethernet before virtual adapters.
pub fn lan_addresses() -> Vec<Lan> {
    let mut out: Vec<Lan> = Vec::new();
    let Ok(ifs) = if_addrs::get_if_addrs() else { return out };
    for i in ifs {
        if i.is_loopback() {
            continue;
        }
        let IpAddr::V4(v4) = i.ip() else { continue };
        let o = v4.octets();
        if o[0] == 169 && o[1] == 254 {
            continue; // link-local: no DHCP lease
        }
        let name = i.name.clone();
        let n = name.to_lowercase();
        let mut score = 0;
        if is_private(o) {
            score += 4;
        }
        if VIRTUAL.iter().any(|v| n.contains(v)) {
            score -= 6;
        }
        if n.contains("wi-fi") || n.contains("wifi") || n.contains("wlan") || n.contains("wireless") || n.starts_with("wl") {
            score += 2;
        }
        if n.contains("ethernet") || n.starts_with("en") || n.starts_with("eth") {
            score += 1;
        }
        if out.iter().any(|x| x.ip == v4.to_string()) {
            continue;
        }
        out.push(Lan { ip: v4.to_string(), name, score });
    }
    out.sort_by(|a, b| b.score.cmp(&a.score));
    out
}

// ---- file name safety ------------------------------------------------------

fn is_reserved(s: &str) -> bool {
    let stem = s.split('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || ((stem.starts_with("com") || stem.starts_with("lpt")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit())
}

/// Make one path segment safe on Windows and everywhere else.
pub fn safe_segment(seg: &str) -> String {
    let mut s: String = seg
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .collect();
    s = s.trim_end_matches(['.', ' ']).trim_start().to_string();
    if s.is_empty() || s == "." || s == ".." {
        s = "_".into();
    }
    if is_reserved(&s) {
        s = format!("_{s}");
    }
    if s.chars().count() > 180 {
        let ext: String = Path::new(&s)
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy().chars().take(19).collect::<String>()))
            .unwrap_or_default();
        let keep = 180usize.saturating_sub(ext.chars().count());
        s = s.chars().take(keep).collect::<String>() + &ext;
    }
    s
}

/// Relative path from a client ("Photos/2024/a.jpg") as safe segments. Never escapes.
pub fn safe_rel_path(rel: &str) -> Vec<String> {
    rel.split(['/', '\\'])
        .filter(|x| !x.is_empty() && *x != "." && *x != "..")
        .take(24)
        .map(safe_segment)
        .collect()
}

/// "name.ext" -> "name (1).ext" until `taken` says it is free.
pub fn unique_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_string();
    }
    let p = Path::new(name);
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let base = &name[..name.len() - ext.len()];
    for i in 1..10000 {
        let n = format!("{base} ({i}){ext}");
        if !taken(&n) {
            return n;
        }
    }
    format!("{base}-{}{ext}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0))
}

const ATTR: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

pub fn content_disposition(name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| if (' '..='~').contains(&c) && c != '"' && c != '\\' { c } else { '_' })
        .collect();
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{}", utf8_percent_encode(name, ATTR))
}

/// Open a folder in the platform file manager.
pub fn open_folder(dir: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(dir).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(dir).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

/// The "Send with SendIt" entry in the Windows Explorer right-click menu (this user only, no admin needed).
#[cfg(windows)]
pub mod shell_menu {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const KEYS: [&str; 2] = [r"HKCU\Software\Classes\*\shell\SendIt", r"HKCU\Software\Classes\Directory\shell\SendIt"];

    fn reg(args: &[&str]) -> bool {
        Command::new("reg").args(args).creation_flags(0x0800_0000).output().map(|o| o.status.success()).unwrap_or(false)
    }

    pub fn available() -> bool {
        true
    }

    pub fn enabled() -> bool {
        KEYS.iter().all(|k| reg(&["query", &format!(r"{k}\command")]))
    }

    pub fn set(on: bool) -> bool {
        if !on {
            return KEYS.iter().all(|k| reg(&["delete", k, "/f"]) || !reg(&["query", k]));
        }
        let Ok(exe) = std::env::current_exe() else { return false };
        let exe = exe.display().to_string();
        KEYS.iter().all(|k| {
            reg(&["add", k, "/ve", "/d", "Send with SendIt", "/f"])
                && reg(&["add", k, "/v", "Icon", "/d", &format!("\"{exe}\",0"), "/f"])
                && reg(&["add", &format!(r"{k}\command"), "/ve", "/d", &format!("\"{exe}\" \"%1\""), "/f"])
        })
    }
}

#[cfg(not(windows))]
pub mod shell_menu {
    pub fn available() -> bool {
        false
    }
    pub fn enabled() -> bool {
        false
    }
    pub fn set(_on: bool) -> bool {
        false
    }
}

/// Open a web address in the default browser. Callers must pass only addresses they allow.
pub fn open_url(url: &str) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(url).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

/// Open a file with the program the system uses for it. Callers pass only files they know the person received.
pub fn open_file(file: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // `start` takes the first quoted argument as a window title, so give it an empty one.
        let _ = std::process::Command::new("cmd").raw_arg(format!("/c start \"\" \"{}\"", file.display())).creation_flags(0x0800_0000).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(file).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(file).spawn();
    }
}

/// Files that would run code or change the system when opened.
pub fn risky_to_open(file: &Path) -> bool {
    const RISKY: &[&str] = &[
        "exe", "com", "bat", "cmd", "ps1", "psm1", "msi", "msp", "scr", "pif", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "jar", "reg", "lnk", "url", "cpl", "dll", "sys", "appx", "msix", "application", "gadget", "inf", "sh", "command", "app", "dmg", "pkg", "deb", "rpm", "appimage", "run", "bin", "desktop", "scf", "chm", "settingcontent-ms",
    ];
    match file.extension().and_then(|e| e.to_str()) {
        Some(e) => RISKY.contains(&e.to_ascii_lowercase().as_str()),
        None => true,
    }
}

/// True while Windows reports a presentation, or a full-screen app or game in front. Always false elsewhere.
pub fn presenting() -> bool {
    #[cfg(windows)]
    {
        #[link(name = "shell32")]
        extern "system" {
            fn SHQueryUserNotificationState(state: *mut i32) -> i32;
        }
        let mut s = 0i32;
        // 2 = busy (full screen), 3 = full-screen Direct3D, 4 = presentation mode
        unsafe { SHQueryUserNotificationState(&mut s) == 0 && matches!(s, 2..=4) }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Play the system's notification sound.
pub fn beep() {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn MessageBeep(kind: u32) -> i32;
        }
        unsafe {
            MessageBeep(0x40);
        }
    }
}

/// Show a file selected in the platform file manager.
pub fn reveal_file(file: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", file.display()))
            .spawn();
    }
    #[cfg(not(windows))]
    {
        if let Some(parent) = file.parent() {
            open_folder(parent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments() {
        assert_eq!(safe_segment("a:b?.txt"), "a_b_.txt");
        assert_eq!(safe_segment("CON"), "_CON");
        assert_eq!(safe_segment("con.txt"), "_con.txt");
        assert_eq!(safe_segment("com1"), "_com1");
        assert_eq!(safe_segment("com10"), "com10");
        assert_eq!(safe_segment(".."), "_");
        assert_eq!(safe_segment("name. "), "name");
    }

    #[test]
    fn rel_paths_never_escape() {
        assert_eq!(safe_rel_path("../../x/y.txt"), vec!["x", "y.txt"]);
        assert_eq!(safe_rel_path("C:\\Windows\\win.ini"), vec!["C_", "Windows", "win.ini"]);
        assert_eq!(safe_rel_path("/etc/passwd"), vec!["etc", "passwd"]);
    }

    #[test]
    fn unique() {
        let taken = |n: &str| n == "a.txt" || n == "a (1).txt";
        assert_eq!(unique_name("a.txt", taken), "a (2).txt");
        assert_eq!(unique_name("b.txt", taken), "b.txt");
    }
}

#[cfg(all(test, windows))]
mod shell_menu_tests {
    use super::shell_menu;

    #[test]
    fn menu_entry_can_be_added_and_removed() {
        let was = shell_menu::enabled();
        assert!(shell_menu::set(true), "add");
        assert!(shell_menu::enabled());
        assert!(shell_menu::set(false), "remove");
        assert!(!shell_menu::enabled());
        if was {
            let _ = shell_menu::set(true);
        }
    }
}

/// The text currently on the system clipboard, if any (None in a headless session).
pub fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok().filter(|t| !t.trim().is_empty())
}

pub fn set_clipboard_text(t: &str) -> bool {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(t.to_string())).is_ok()
}
