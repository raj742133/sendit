//! When SendIt may show a notification or play a sound, and when it stays quiet.
//! The desktop app asks `notify_mode` before it shows anything.

use super::*;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct NotifyPrefs {
    /// For each kind of event: "off", "toast" (a notification) or "sound" (a notification and a sound).
    pub joins: String,
    pub offers: String,
    pub received: String,
    /// Stay quiet until this time (milliseconds since 1970). `u64::MAX` means until switched back on.
    pub mute_until: u64,
    /// Stay quiet while presenting or running a full-screen app (Windows only).
    pub quiet_when_presenting: bool,
}

impl Default for NotifyPrefs {
    fn default() -> Self {
        Self { joins: "toast".into(), offers: "toast".into(), received: "toast".into(), mute_until: 0, quiet_when_presenting: true }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NotifyMode {
    Off,
    Toast,
    Sound,
}

fn level(v: &str) -> Option<&'static str> {
    match v {
        "off" => Some("off"),
        "toast" => Some("toast"),
        "sound" => Some("sound"),
        _ => None,
    }
}

impl Room {
    fn muted_now(p: &NotifyPrefs) -> bool {
        p.mute_until > now_ms() || (p.quiet_when_presenting && util::presenting())
    }

    /// What to do for an event of this kind right now: `joins`, `offers` or `received`.
    pub fn notify_mode(&self, kind: &str) -> NotifyMode {
        let st = self.st();
        let p = &st.notify;
        if Self::muted_now(p) {
            return NotifyMode::Off;
        }
        let v = match kind {
            "joins" => &p.joins,
            "offers" => &p.offers,
            _ => &p.received,
        };
        match v.as_str() {
            "off" => NotifyMode::Off,
            "sound" => NotifyMode::Sound,
            _ => NotifyMode::Toast,
        }
    }

    pub(super) fn notify_snapshot(st: &State_) -> Value {
        let p = &st.notify;
        json!({
            "joins": p.joins, "offers": p.offers, "received": p.received,
            "muteUntil": if p.mute_until > now_ms() { p.mute_until } else { 0 },
            "quietPresenting": p.quiet_when_presenting,
            "presenting": p.quiet_when_presenting && util::presenting(),
            "muted": Self::muted_now(p),
        })
    }

    pub(super) async fn host_notify(&self, body: Body) -> Response<Body> {
        let v = read_json(body, 1024).await.unwrap_or_default();
        {
            let mut st = self.st();
            let p = &mut st.notify;
            for (key, slot) in [("joins", &mut p.joins), ("offers", &mut p.offers), ("received", &mut p.received)] {
                if let Some(x) = v[key].as_str() {
                    match level(x) {
                        Some(l) => *slot = l.into(),
                        None => return err(StatusCode::BAD_REQUEST, "bad-level"),
                    }
                }
            }
            if let Some(b) = v["quietPresenting"].as_bool() {
                p.quiet_when_presenting = b;
            }
            if let Some(m) = v["muteMinutes"].as_i64() {
                p.mute_until = match m {
                    0 => 0,
                    m if m < 0 => u64::MAX,
                    m => now_ms().saturating_add((m.min(7 * 24 * 60) as u64) * 60_000),
                };
            }
        }
        self.save();
        self.notify();
        json_resp(StatusCode::OK, json!({ "ok": true }))
    }

    /// Show a test notification the way the current settings would.
    pub(super) fn notify_test(&self) -> Response<Body> {
        let mode = self.notify_mode("received");
        self.emit(RoomEvent::Test);
        json_resp(StatusCode::OK, json!({ "shown": mode != NotifyMode::Off, "sound": mode == NotifyMode::Sound }))
    }
}
