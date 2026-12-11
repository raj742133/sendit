//! A searchable log of what was sent to and received from nearby devices, kept in `history.json`.
//! Only names, sizes, times and the file's location are stored; the contents of a file never are.
//! A text note keeps its first line so it can be found again.

use super::nearby::clean;
use super::*;

const MAX_HISTORY: usize = 500;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Entry {
    pub id: String,
    pub at: u64,
    /// "sent" or "received"
    pub dir: String,
    /// "file" or "text"
    pub kind: String,
    pub name: String,
    pub size: u64,
    pub peer: String,
    #[serde(default)]
    pub path: Option<String>,
}

pub(super) fn load(dir: &Path) -> Vec<Entry> {
    std::fs::read_to_string(dir.join("history.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

impl Room {
    pub(super) fn record_history(&self, dir: &str, kind: &str, name: &str, size: u64, peer: &str, path: Option<&Path>) {
        self.push_history(dir, kind, name, size, peer, path);
    }

    pub(super) fn push_history(&self, dir: &str, kind: &str, name: &str, size: u64, peer: &str, path: Option<&Path>) {
        let e = Entry {
            id: rand_b64(8).chars().filter(|c| c.is_ascii_alphanumeric()).collect(),
            at: now_ms(),
            dir: dir.into(),
            kind: kind.into(),
            name: clean(name, 200),
            size,
            peer: clean(peer, 80),
            path: path.map(|p| p.to_string_lossy().into_owned()),
        };
        let snapshot = {
            let mut h = self.0.history.lock().unwrap();
            h.insert(0, e);
            h.truncate(MAX_HISTORY);
            serde_json::to_string(&*h).ok()
        };
        if let Some(s) = snapshot {
            let _ = std::fs::write(self.0.config_dir.join("history.json"), s);
        }
        self.notify();
    }

    pub(super) async fn host_history(&self, m: &str, parts: &[&str], q: &HashMap<String, String>) -> Option<Response<Body>> {
        match (m, parts) {
            ("GET", ["history"]) => {
                let needle = q.get("q").map(|s| s.trim().to_lowercase()).unwrap_or_default();
                let only = q.get("dir").map(String::as_str).filter(|d| matches!(*d, "sent" | "received")).map(String::from);
                let list: Vec<Value> = self
                    .0
                    .history
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|e| only.as_deref().map(|d| d == e.dir).unwrap_or(true))
                    .filter(|e| needle.is_empty() || e.name.to_lowercase().contains(&needle) || e.peer.to_lowercase().contains(&needle))
                    .take(200)
                    .map(|e| json!({ "id": e.id, "at": e.at, "dir": e.dir, "kind": e.kind, "name": e.name, "size": e.size, "peer": e.peer, "here": e.path.as_deref().map(|p| Path::new(p).exists()).unwrap_or(false) }))
                    .collect();
                let since = q.get("since").and_then(|v| v.parse::<u64>().ok()).unwrap_or(u64::MAX);
                let (received, sent, fresh) = {
                    let h = self.0.history.lock().unwrap();
                    (h.iter().filter(|e| e.dir == "received").count(), h.iter().filter(|e| e.dir == "sent").count(), h.iter().filter(|e| e.dir == "received" && e.at > since).count())
                };
                Some(json_resp(StatusCode::OK, json!({ "entries": list, "received": received, "sent": sent, "fresh": fresh })))
            }
            ("DELETE", ["history"]) => {
                self.0.history.lock().unwrap().clear();
                let _ = std::fs::remove_file(self.0.config_dir.join("history.json"));
                self.notify();
                Some(json_resp(StatusCode::OK, json!({ "ok": true })))
            }
            ("POST", ["history", id, "open"]) if wellformed_id(id) => {
                let p = self.0.history.lock().unwrap().iter().find(|e| e.id == *id && e.kind == "file").and_then(|e| e.path.clone());
                match p.map(PathBuf::from).filter(|p| p.is_file()) {
                    // Programs and scripts are never started from here; "Show" still reveals them.
                    Some(p) if util::risky_to_open(&p) => Some(err(StatusCode::FORBIDDEN, "unsafe-type")),
                    Some(p) => {
                        util::open_file(&p);
                        Some(json_resp(StatusCode::OK, json!({ "ok": true })))
                    }
                    None => Some(err(StatusCode::NOT_FOUND, "gone")),
                }
            }
            ("POST", ["history", id, "reveal"]) if wellformed_id(id) => {
                let p = self.0.history.lock().unwrap().iter().find(|e| e.id == *id).and_then(|e| e.path.clone());
                match p.map(PathBuf::from).filter(|p| p.exists()) {
                    Some(p) => {
                        util::reveal_file(&p);
                        Some(json_resp(StatusCode::OK, json!({ "ok": true })))
                    }
                    None => Some(err(StatusCode::NOT_FOUND, "gone")),
                }
            }
            _ => None,
        }
    }

    /// Send a file from the history again, to a device that is nearby now.
    pub(super) async fn history_resend(&self, id: &str, pid: &str) -> Response<Body> {
        let p = self.0.history.lock().unwrap().iter().find(|e| e.id == id).and_then(|e| e.path.clone());
        let Some(p) = p.map(PathBuf::from).filter(|p| p.exists()) else { return err(StatusCode::NOT_FOUND, "file-moved") };
        match self.send_paths(pid, vec![p]).await {
            Ok(n) => json_resp(StatusCode::OK, json!({ "count": n })),
            Err((code, e)) => err(code, e),
        }
    }
}
