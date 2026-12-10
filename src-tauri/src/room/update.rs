//! Updates from GitHub Releases. The desktop app asks GitHub for the latest release of this
//! repo, and if it is newer the host can download and install it from the UI.
//!
//! What is sent: one HTTPS GET to api.github.com with a `SendIt/<version>` user agent. Nothing
//! about the user or their files. What is installed: only an asset served from this repo's
//! release downloads, only if its SHA-256 matches the `<asset>.sha256` file published with it, and
//! only if `<asset>.sig` is a valid Ed25519 signature (made with `scripts/sign-release.mjs`) by the
//! key built into this app, so a hijacked GitHub account alone cannot push an update.
//! Windows replaces its own exe through a small helper script after quitting; macOS downloads the
//! dmg and opens it (drag to Applications). Install is offered only in the desktop app.
use super::*;

use futures_util::StreamExt;
use std::sync::atomic::AtomicBool;

const API: &str = "https://api.github.com/repos/raj742133/sendit/releases/latest";
const DL_PREFIX: &str = "https://github.com/raj742133/sendit/releases/download/";
pub(super) const PAGE_PREFIX: &str = "https://github.com/raj742133/sendit/releases";
const MAX_ASSET: u64 = 300 * 1024 * 1024;
/// Public half of the release signing key. The private half stays on the maintainer's PC.
const UPDATE_PUBKEY: &str = "ab58898a44fd14e650440420913a9cb8dcda785ad16e34bc2734a2c0ff9b975d";

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// Does `sig_hex` sign exactly this version, file name and SHA-256 under `pubkey_hex`?
fn signature_ok(pubkey_hex: &str, version: &str, asset: &str, sha_hex: &str, sig_hex: &str) -> bool {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let (Some(pk), Some(sg)) = (unhex(pubkey_hex), unhex(sig_hex.split_whitespace().next().unwrap_or(""))) else { return false };
    let (Ok(pk), Ok(sg)): (Result<[u8; 32], _>, Result<[u8; 64], _>) = (pk.try_into(), sg.try_into()) else { return false };
    let Ok(key) = VerifyingKey::from_bytes(&pk) else { return false };
    let msg = format!("sendit-update-v1
{version}
{asset}
{sha_hex}");
    key.verify(msg.as_bytes(), &Signature::from_bytes(&sg)).is_ok()
}
const RECHECK: Duration = Duration::from_secs(6 * 3600);
static STARTED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Default)]
pub(super) struct Update {
    /// idle | checking | none | available | downloading | ready | error
    pub state: String,
    pub latest: String,
    pub notes: String,
    pub page: String,
    pub asset: String,
    pub sums: String,
    pub sig: String,
    pub size: u64,
    pub done: u64,
    pub error: String,
    pub restarting: bool,
}

pub(super) fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn parse_ver(s: &str) -> Vec<u64> {
    s.trim().trim_start_matches('v').split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect()
}

fn newer(latest: &str, cur: &str) -> bool {
    let (a, b) = (parse_ver(latest), parse_ver(cur));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

fn asset_name() -> Option<&'static str> {
    if cfg!(windows) {
        Some("SendIt.exe")
    } else if cfg!(target_os = "macos") {
        Some("SendIt.dmg")
    } else {
        None
    }
}

fn client() -> Option<reqwest::Client> {
    reqwest::Client::builder().user_agent(format!("SendIt/{}", current())).connect_timeout(Duration::from_secs(10)).build().ok()
}

impl Room {
    fn upd(&self) -> Update {
        self.st().update.clone()
    }

    fn set_upd(&self, f: impl FnOnce(&mut Update)) {
        f(&mut self.st().update);
        self.notify();
    }

    /// Can this process replace itself? Only the desktop app, and on Windows only when its folder is writable.
    pub(super) fn can_install(&self) -> bool {
        if self.0.hooks.pick.is_none() || asset_name().is_none() {
            return false;
        }
        if cfg!(windows) {
            let Ok(exe) = std::env::current_exe() else { return false };
            let Some(dir) = exe.parent() else { return false };
            let probe = dir.join(format!(".sendit-write-test-{}", std::process::id()));
            let ok = std::fs::write(&probe, b"x").is_ok();
            let _ = std::fs::remove_file(&probe);
            return ok;
        }
        true
    }

    pub(super) fn update_snapshot(&self, st: &State_) -> Value {
        let u = &st.update;
        json!({
            "state": if u.state.is_empty() { "idle" } else { &u.state }, "current": current(), "latest": u.latest, "notes": u.notes, "page": u.page,
            "size": u.size, "done": u.done, "error": u.error, "restarting": u.restarting, "skipped": !u.latest.is_empty() && u.latest == st.skip_version,
            "canInstall": self.0.hooks.pick.is_some() && asset_name().is_some() && !u.asset.is_empty() && !u.sums.is_empty() && !u.sig.is_empty(),
        })
    }

    pub(super) fn start_update_checks(&self) {
        if STARTED.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(8)).await;
            loop {
                if !matches!(me.upd().state.as_str(), "downloading" | "ready") {
                    me.check_update(false).await;
                }
                tokio::time::sleep(RECHECK).await;
            }
        });
    }

    /// Ask GitHub for the latest release. `manual` surfaces failures to the user; the background check stays quiet.
    pub(super) async fn check_update(&self, manual: bool) {
        self.set_upd(|u| {
            if manual || u.state.is_empty() || u.state == "none" {
                u.state = "checking".into();
            }
            u.error.clear();
        });
        let prev = self.upd();
        let res = self.fetch_latest().await;
        match res {
            Ok(Some(n)) => self.set_upd(|u| *u = n),
            Ok(None) => self.set_upd(|u| {
                *u = Update { state: "none".into(), ..Default::default() };
            }),
            Err(e) => self.set_upd(|u| {
                *u = prev.clone();
                if manual {
                    u.state = "error".into();
                    u.error = e;
                } else if u.state == "checking" {
                    u.state = "idle".into();
                }
            }),
        }
    }

    async fn fetch_latest(&self) -> Result<Option<Update>, String> {
        let c = client().ok_or("no-client")?;
        #[cfg(debug_assertions)]
        let api = std::env::var("SENDIT_UPDATE_API").unwrap_or_else(|_| API.to_string());
        #[cfg(not(debug_assertions))]
        let api = API.to_string();
        let r = c.get(&api).header("accept", "application/vnd.github+json").timeout(Duration::from_secs(20)).send().await.map_err(|_| "offline")?;
        if !r.status().is_success() {
            return Err(if r.status().as_u16() == 404 { "no-release" } else { "github-error" }.into());
        }
        let v: Value = serde_json::from_slice(&r.bytes().await.map_err(|_| "offline")?).map_err(|_| "bad-response")?;
        let tag = v["tag_name"].as_str().unwrap_or("").to_string();
        if tag.is_empty() || !newer(&tag, current()) {
            return Ok(None);
        }
        let find = |name: &str| v["assets"].as_array().and_then(|a| a.iter().find(|x| x["name"].as_str() == Some(name)).cloned());
        let (mut asset, mut sums, mut sig, mut size) = (String::new(), String::new(), String::new(), 0u64);
        if let Some(n) = asset_name() {
            if let Some(a) = find(n) {
                let url = a["browser_download_url"].as_str().unwrap_or("");
                if url.starts_with(DL_PREFIX) {
                    asset = url.to_string();
                    size = a["size"].as_u64().unwrap_or(0);
                    if let Some(s) = find(&format!("{n}.sig")) {
                        let su = s["browser_download_url"].as_str().unwrap_or("");
                        if su.starts_with(DL_PREFIX) {
                            sig = su.to_string();
                        }
                    }
                    if let Some(s) = find(&format!("{n}.sha256")) {
                        let su = s["browser_download_url"].as_str().unwrap_or("");
                        if su.starts_with(DL_PREFIX) {
                            sums = su.to_string();
                        }
                    }
                }
            }
        }
        let page = v["html_url"].as_str().filter(|u| u.starts_with(PAGE_PREFIX)).unwrap_or(PAGE_PREFIX).to_string();
        let notes: String = v["body"].as_str().unwrap_or("").chars().filter(|c| !c.is_control() || *c == '\n').take(600).collect();
        Ok(Some(Update { state: "available".into(), latest: tag.trim_start_matches('v').to_string(), notes, page, asset, sums, sig, size, ..Default::default() }))
    }

    /// Download, verify and apply the update that `check_update` found.
    pub(super) async fn install_update(&self) -> Result<(), &'static str> {
        if !self.can_install() {
            return Err("cannot-install");
        }
        let u = {
            let mut st = self.st();
            if st.update.state != "available" && st.update.state != "error" {
                return Err("nothing-to-install");
            }
            if st.update.asset.is_empty() || st.update.sums.is_empty() || st.update.sig.is_empty() {
                return Err("no-asset");
            }
            st.update.state = "downloading".into();
            st.update.done = 0;
            st.update.error.clear();
            st.update.clone()
        };
        self.notify();
        let me = self.clone();
        tokio::spawn(async move {
            match me.download_and_apply(&u).await {
                Ok(()) => {}
                Err(e) => me.set_upd(|x| {
                    x.state = "error".into();
                    x.error = e.into();
                }),
            }
        });
        Ok(())
    }

    async fn download_and_apply(&self, u: &Update) -> Result<(), &'static str> {
        let c = client().ok_or("no-client")?;
        // checksum first: refuse to install anything we cannot verify
        let want = {
            let t = c.get(&u.sums).timeout(Duration::from_secs(20)).send().await.map_err(|_| "offline")?;
            if !t.status().is_success() {
                return Err("no-checksum");
            }
            let t = t.text().await.map_err(|_| "offline")?;
            let h: String = t.split_whitespace().next().unwrap_or("").to_lowercase();
            if h.len() != 64 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err("no-checksum");
            }
            h
        };
        let sig = {
            let t = c.get(&u.sig).timeout(Duration::from_secs(20)).send().await.map_err(|_| "offline")?;
            if !t.status().is_success() {
                return Err("no-signature");
            }
            t.text().await.map_err(|_| "offline")?
        };
        let r = c.get(&u.asset).send().await.map_err(|_| "offline")?;
        if !r.status().is_success() {
            return Err("download-failed");
        }
        let dir = std::env::temp_dir().join(format!("sendit-update-{}", rand_b64(6).replace(['-', '_'], "x")));
        std::fs::create_dir_all(&dir).map_err(|_| "disk")?;
        let ext = if cfg!(windows) { "exe" } else { "dmg" };
        let file = dir.join(format!("SendIt-{}.{ext}", u.latest));
        let mut out = tokio::fs::File::create(&file).await.map_err(|_| "disk")?;
        let mut hasher = Sha256::new();
        let mut done = 0u64;
        let mut stream = r.bytes_stream();
        use tokio::io::AsyncWriteExt;
        let mut last = Instant::now();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| "download-failed")?;
            done += chunk.len() as u64;
            if done > MAX_ASSET {
                return Err("too-big");
            }
            hasher.update(&chunk);
            out.write_all(&chunk).await.map_err(|_| "disk")?;
            if last.elapsed() > Duration::from_millis(200) {
                last = Instant::now();
                self.set_upd(|x| x.done = done);
            }
        }
        out.flush().await.map_err(|_| "disk")?;
        drop(out);
        let got: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if !safe_eq(&got, &want) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err("checksum-mismatch");
        }
        if !signature_ok(UPDATE_PUBKEY, &u.latest, asset_name().unwrap_or(""), &got, &sig) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err("bad-signature");
        }
        self.set_upd(|x| {
            x.done = done;
            x.state = "ready".into();
        });
        self.apply_update(&file)
    }

    #[cfg(windows)]
    fn apply_update(&self, file: &std::path::Path) -> Result<(), &'static str> {
        use std::os::windows::process::CommandExt;
        let target = std::env::current_exe().map_err(|_| "no-exe")?;
        let script = file.with_file_name("apply.cmd");
        let body = format!(
            "@echo off\r\nset n=0\r\n:retry\r\ncopy /y \"{src}\" \"{dst}\" >nul 2>&1 && goto ok\r\nset /a n+=1\r\nif %n% GEQ 90 exit /b 1\r\nping -n 2 127.0.0.1 >nul\r\ngoto retry\r\n:ok\r\nstart \"\" \"{dst}\"\r\nrmdir /s /q \"{dir}\"\r\n",
            src = file.display(),
            dst = target.display(),
            dir = file.parent().map(|p| p.display().to_string()).unwrap_or_default(),
        );
        std::fs::write(&script, body).map_err(|_| "disk")?;
        std::process::Command::new("cmd").arg("/c").arg(&script).creation_flags(0x0800_0000 | 0x0000_0008).spawn().map_err(|_| "spawn")?;
        self.set_upd(|x| x.restarting = true);
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            me.emit(RoomEvent::Quit);
        });
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn apply_update(&self, file: &std::path::Path) -> Result<(), &'static str> {
        std::process::Command::new("open").arg(file).spawn().map_err(|_| "spawn")?;
        Ok(())
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    fn apply_update(&self, _file: &std::path::Path) -> Result<(), &'static str> {
        Err("cannot-install")
    }

    pub(super) async fn host_update(&self, m: &str, parts: &[&str]) -> Response<Body> {
        match (m, parts) {
            ("POST", ["check"]) => {
                // Asking by hand brings a skipped version back.
                self.st().skip_version.clear();
                self.save();
                self.check_update(true).await;
                json_resp(StatusCode::OK, self.update_snapshot(&self.st()))
            }
            ("POST", ["skip"]) => {
                let v = self.upd().latest;
                if v.is_empty() {
                    return err(StatusCode::CONFLICT, "nothing-to-skip");
                }
                self.st().skip_version = v;
                self.save();
                self.notify();
                json_resp(StatusCode::OK, json!({ "ok": true }))
            }
            ("POST", ["install"]) => match self.install_update().await {
                Ok(()) => json_resp(StatusCode::OK, json!({ "ok": true })),
                Err(e) => err(StatusCode::CONFLICT, e),
            },
            _ => err(StatusCode::NOT_FOUND, "unknown"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{newer, signature_ok};
    use ed25519_dalek::{Signer, SigningKey};

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn signatures_bind_version_file_and_hash() {
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let pk = hex(sk.verifying_key().as_bytes());
        let sha = "ab".repeat(32);
        let sig = hex(&sk.sign(format!("sendit-update-v1
1.2.0
SendIt.exe
{sha}").as_bytes()).to_bytes());
        assert!(signature_ok(&pk, "1.2.0", "SendIt.exe", &sha, &sig));
        assert!(signature_ok(&pk, "1.2.0", "SendIt.exe", &sha, &format!("{sig}
")), "trailing newline in the .sig file is fine");
        assert!(!signature_ok(&pk, "1.2.1", "SendIt.exe", &sha, &sig), "another version");
        assert!(!signature_ok(&pk, "1.2.0", "SendIt.dmg", &sha, &sig), "another file");
        assert!(!signature_ok(&pk, "1.2.0", "SendIt.exe", &"cd".repeat(32), &sig), "another hash");
        let other = hex(SigningKey::from_bytes(&[9u8; 32]).verifying_key().as_bytes());
        assert!(!signature_ok(&other, "1.2.0", "SendIt.exe", &sha, &sig), "another key");
        assert!(!signature_ok(&pk, "1.2.0", "SendIt.exe", &sha, ""), "empty");
        assert!(!signature_ok(&pk, "1.2.0", "SendIt.exe", &sha, "zz"), "not hex");
        assert!(!signature_ok(&pk, "1.2.0", "SendIt.exe", &sha, &sig[..100]), "truncated");
    }

    /// Made by `node scripts/sign-release.mjs sign SendIt.exe 0.0.0` with the real key, so this also
    /// proves the script and the app agree on the message format.
    #[test]
    fn signature_from_the_release_script_verifies() {
        let sha = "9a573fcc2a7b51d2f7b145631a0ff80526970f1f7ec1238ba6ddefad47dc7c0c";
        let sig = "f437b17aae789f4923923ae3954358d89079d502786ffbd8689ae9bc0dfd911b45a66281e857e88b4a557b76e2826d87cfacbc72961ab8372e5e7ecd89bf970b";
        assert!(signature_ok(super::UPDATE_PUBKEY, "0.0.0", "SendIt.exe", sha, sig));
        assert!(!signature_ok(super::UPDATE_PUBKEY, "0.0.1", "SendIt.exe", sha, sig));
    }

    #[test]
    fn built_in_key_is_a_valid_public_key() {
        let k = super::unhex(super::UPDATE_PUBKEY).unwrap();
        assert_eq!(k.len(), 32);
        assert!(ed25519_dalek::VerifyingKey::from_bytes(&k.try_into().unwrap()).is_ok());
    }

    #[test]
    fn compares_versions() {
        assert!(newer("v1.2.0", "1.1.0"));
        assert!(newer("1.10.0", "1.9.9"));
        assert!(!newer("1.1.0", "1.1.0"));
        assert!(!newer("1.0.9", "1.1.0"));
        assert!(newer("1.1.1", "1.1"));
        assert!(!newer("garbage", "1.1.0"));
    }
}
