//! "Send new files from this folder to that device on their own". Plain polling: no extra dependencies, and a
//! file is only sent once its size and time have stopped changing, so half-written downloads are left alone.

use super::*;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct WatchCfg {
    pub dir: PathBuf,
    /// Nearby id of the target device, plus its name to find it again if the id ever changes.
    pub peer: String,
    pub name: String,
}

type Stamp = (u64, u64); // size, modified (ms)

fn stamp(p: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(p).ok()?;
    if !m.is_file() {
        return None;
    }
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64;
    Some((m.len(), t))
}

fn ignorable(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with('.') || n.starts_with("~$") || n.ends_with(".part") || n.ends_with(".crdownload") || n.ends_with(".tmp") || n.ends_with(".partial") || n == "desktop.ini" || n == "thumbs.db"
}

fn scan(dir: &Path) -> HashMap<PathBuf, Stamp> {
    let mut out = HashMap::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten().take(5000) {
            let p = e.path();
            if p.file_name().map(|n| ignorable(&n.to_string_lossy())).unwrap_or(true) {
                continue;
            }
            if let Some(s) = stamp(&p) {
                out.insert(p, s);
            }
        }
    }
    out
}

impl Room {
    pub(super) async fn watch_loop(self) {
        let mut current: Option<PathBuf> = None;
        // Files that were already there (or have been sent), and files seen changing.
        let mut done: HashMap<PathBuf, Stamp> = HashMap::new();
        let mut pending: HashMap<PathBuf, Stamp> = HashMap::new();
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let cfg = self.st().watch.clone();
            let Some(cfg) = cfg else {
                current = None;
                continue;
            };
            let dir = cfg.dir.clone();
            let found = tokio::task::spawn_blocking(move || scan(&dir)).await.unwrap_or_default();
            if current.as_ref() != Some(&cfg.dir) {
                // A new folder: what is in it now is not "new".
                current = Some(cfg.dir.clone());
                done = found;
                pending.clear();
                continue;
            }
            let mut ready: Vec<PathBuf> = Vec::new();
            for (p, s) in &found {
                if done.get(p) == Some(s) {
                    continue;
                }
                if pending.get(p) == Some(s) {
                    ready.push(p.clone());
                } else {
                    pending.insert(p.clone(), *s);
                }
            }
            pending.retain(|p, _| found.contains_key(p) && !ready.contains(p));
            if ready.is_empty() {
                continue;
            }
            let pid = self.peer_now(&cfg.peer, &cfg.name);
            let Some(pid) = pid else { continue }; // the device is away: try again later, nothing is lost
            ready.sort();
            ready.truncate(50);
            for p in &ready {
                if let Some(s) = found.get(p) {
                    done.insert(p.clone(), *s);
                }
            }
            let _ = self.send_paths(&pid, ready).await;
        }
    }

    pub(super) async fn host_watch(&self, body: Body) -> Response<Body> {
        let v = read_json(body, 4096).await.unwrap_or_default();
        let peer = v["peer"].as_str().unwrap_or("").to_string();
        if v["off"].as_bool().unwrap_or(false) {
            self.st().watch = None;
            self.save();
            self.notify();
            return json_resp(StatusCode::OK, json!({ "on": false }));
        }
        let dir: Option<PathBuf> = if v["pick"].as_bool().unwrap_or(false) {
            let Some(f) = self.0.hooks.choose_folder.clone() else { return err(StatusCode::NOT_IMPLEMENTED, "unsupported") };
            f(self.receive_dir()).await
        } else {
            v["dir"].as_str().map(PathBuf::from)
        };
        let existing = self.st().watch.clone();
        let Some(dir) = dir.or_else(|| existing.as_ref().map(|w| w.dir.clone())) else { return err(StatusCode::BAD_REQUEST, "no-folder") };
        if !dir.is_dir() {
            return err(StatusCode::BAD_REQUEST, "not-a-folder");
        }
        // Watching the folder files arrive in would bounce them straight back out.
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if canon(&dir) == canon(&self.receive_dir()) {
            return err(StatusCode::BAD_REQUEST, "receive-folder");
        }
        let target = if peer.is_empty() { existing.as_ref().map(|w| (w.peer.clone(), w.name.clone())) } else { self.peer_label(&peer) };
        let Some((peer, name)) = target else { return err(StatusCode::NOT_FOUND, "peer-gone") };
        self.st().watch = Some(WatchCfg { dir, peer, name });
        self.save();
        self.notify();
        json_resp(StatusCode::OK, json!({ "on": true }))
    }
}
