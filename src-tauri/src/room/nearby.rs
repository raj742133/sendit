//! Nearby devices. Speaks the LocalSend v2 protocol (UDP multicast discovery plus
//! prepare-upload / upload over HTTP), so two SendIt apps find each other on the same
//! network, and SendIt also shows up in LocalSend apps and the other way round.
//!
//! Safety model: nothing arrives without the host pressing Accept; unknown requests are
//! rate limited; browsers cannot drive these routes (requests carrying an Origin header are
//! refused); every upload needs a per-file token that only the accepted sender received.
use super::*;

use socket2::{Domain, Protocol, SockRef, Socket, Type};

pub(super) const LS_PORT: u16 = 53317;
const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 167);
const OFFER_WAIT: Duration = Duration::from_secs(60);
const PEER_TTL: Duration = Duration::from_secs(30);
const MAX_FILES: usize = 2000;
const MAX_PEERS: usize = 64;
const MAX_PENDING_OFFERS: usize = 4;

pub(super) fn clean(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_string()
}

fn peer_id(fingerprint: &str) -> String {
    sha(fingerprint)[..16].to_string()
}

// ---- state types ----------------------------------------------------------

#[derive(Clone)]
#[allow(dead_code)]
pub(super) struct Peer {
    pid: String,
    fingerprint: String,
    alias: String,
    model: String,
    device_type: String,
    ip: IpAddr,
    port: u16,
    https: bool,
    /// Signing key it announced (SendIt only); empty for other apps.
    pk: String,
    seen: Instant,
}

impl Peer {
    fn base(&self) -> String {
        format!("{}://{}:{}", if self.https { "https" } else { "http" }, self.ip, self.port)
    }
}

struct OfferFile {
    id: String,
    segs: Vec<String>,
    size: u64,
    token: String,
    started: bool,
    done: bool,
    /// A short message from the sender (LocalSend sends text as a file with a `preview`). Stored as a note, not a file.
    text: Option<String>,
}

pub(super) struct Offer {
    id: String,
    from_ip: IpAddr,
    from_fp: String,
    alias: String,
    device_type: String,
    files: Vec<OfferFile>,
    accepted: bool,
    decide: Option<oneshot::Sender<bool>>,
    created: Instant,
    expires_ms: u64,
}

/// Files waiting for the person to type the other device's PIN.
pub(super) struct PinWait {
    found: Vec<(PathBuf, String, u64)>,
    label: String,
    text: Option<String>,
    owner: String,
    via: Option<String>,
    at: Instant,
}

pub(super) struct Outgoing {
    id: String,
    peer_pid: String,
    peer_alias: String,
    /// Who started it: the host, or the id of an approved device sending through this PC.
    owner: String,
    label: String,
    files: usize,
    done_files: usize,
    total: u64,
    sent: Arc<AtomicU64>,
    state: &'static str, // waiting | sending | done | declined | busy | pin | failed | cancelled
    stop: Arc<AtomicBool>,
    stop_n: Arc<tokio::sync::Notify>,
    client: reqwest::Client,
    secure: bool,
    /// The receiver is a SendIt that can carry on a half-sent file.
    resumable: bool,
    /// The host can pause this send (file sends to a SendIt receiver that can carry on where it stopped).
    pausable: bool,
    paused: Arc<AtomicBool>,
    pause_n: Arc<tokio::sync::Notify>,
    session: String,
    tokens: HashMap<String, String>,
    base: String,
    at: Instant,
    finished: Option<Instant>,
}

#[derive(Clone)]
pub(super) struct OutFile {
    id: String,
    name: String,
    size: u64,
    mime: String,
    preview: Option<String>,
}

/// Removes a still-undecided offer if the sender gives up while the host is deciding.
struct OfferGuard {
    room: Room,
    id: String,
    keep: bool,
}
impl Drop for OfferGuard {
    fn drop(&mut self) {
        if !self.keep {
            self.room.st().offers.remove(&self.id);
            self.room.notify();
        }
    }
}

/// A channel receiver as a `Stream`, so a request body can be forwarded to another server.
struct RxStream(tokio::sync::mpsc::Receiver<Result<bytes::Bytes, std::io::Error>>);
impl futures_util::Stream for RxStream {
    type Item = Result<bytes::Bytes, std::io::Error>;
    fn poll_next(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

fn v4_lans() -> Vec<Ipv4Addr> {
    lan_addresses().iter().filter_map(|l| l.ip.parse().ok()).collect()
}

// ---- Room: discovery ------------------------------------------------------

impl Room {
    pub(super) fn nearby_on(&self) -> bool {
        self.st().nearby
    }

    /// Our own description, as LocalSend devices expect it.
    fn my_info(&self) -> Value {
        let st = self.st();
        let secure = st.tls_port != 0;
        json!({
            "alias": self.0.host_name, "version": "2.0", "deviceModel": "SendIt", "deviceType": "desktop",
            "fingerprint": st.device_id, "port": if secure { st.tls_port } else { st.port }, "protocol": if secure { "https" } else { "http" }, "download": false,
            "sendit": { "pk": self.my_pk() },
        })
    }

    pub(super) fn start_nearby(&self) {
        let me = self.clone();
        let h = tokio::spawn(async move { me.discovery().await });
        self.0.tasks.lock().unwrap().push(h);
        let me = self.clone();
        let w = tokio::spawn(async move { me.watch_loop().await });
        self.0.tasks.lock().unwrap().push(w);
    }

    pub(super) fn stop_nearby(&self) {
        for h in self.0.tasks.lock().unwrap().drain(..) {
            h.abort();
        }
    }

    fn bind_listener() -> Option<tokio::net::UdpSocket> {
        let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).ok()?;
        s.set_reuse_address(true).ok()?;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let _ = s.set_reuse_port(true);
        s.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, LS_PORT)).into()).ok()?;
        s.set_nonblocking(true).ok()?;
        let _ = s.set_multicast_loop_v4(true);
        tokio::net::UdpSocket::from_std(s.into()).ok()
    }

    async fn discovery(self) {
        // If another app owns the port exclusively we can still announce, and replies arrive over HTTP.
        let sock = Self::bind_listener();
        let mut joined: HashSet<Ipv4Addr> = HashSet::new();
        let mut tick = tokio::time::interval(Duration::from_secs(6));
        let mut buf = vec![0u8; 8192];
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    if let Some(s) = &sock {
                        for ip in v4_lans() {
                            if joined.insert(ip) {
                                let _ = s.join_multicast_v4(GROUP, ip);
                            }
                        }
                    }
                    if self.nearby_on() {
                        self.send_announce(true);
                    }
                    self.prune();
                }
                r = async { match &sock { Some(s) => s.recv_from(&mut buf).await, None => std::future::pending().await } } => {
                    match r {
                        Ok((n, src)) => {
                            if let Ok(v) = serde_json::from_slice::<Value>(&buf[..n]) {
                                let me = self.clone();
                                tokio::spawn(async move { me.on_announce(v, src.ip()).await });
                            }
                        }
                        Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
                    }
                }
            }
        }
    }

    /// Multicast our presence out of every LAN adapter.
    fn send_announce(&self, announce: bool) {
        let mut v = self.my_info();
        v["announce"] = json!(announce);
        let data = v.to_string();
        for ip in v4_lans() {
            let Ok(s) = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)) else { continue };
            let _ = s.set_multicast_if_v4(&ip);
            let _ = s.set_multicast_loop_v4(true);
            let _ = s.set_multicast_ttl_v4(1);
            if s.bind(&SocketAddr::from((ip, 0)).into()).is_err() {
                continue;
            }
            let _ = SockRef::from(&s).send_to(data.as_bytes(), &SocketAddr::from((GROUP, LS_PORT)).into());
        }
    }

    fn parse_peer(&self, v: &Value, ip: IpAddr) -> Option<Peer> {
        let fingerprint = clean(v["fingerprint"].as_str()?, 128);
        if fingerprint.is_empty() || fingerprint == self.st().device_id {
            return None;
        }
        let port = v["port"].as_u64().filter(|p| (1..=65535).contains(p)).unwrap_or(LS_PORT as u64) as u16;
        let alias = clean(v["alias"].as_str().unwrap_or(""), 48);
        Some(Peer {
            pid: peer_id(&fingerprint),
            fingerprint,
            alias: if alias.is_empty() { "Unknown device".into() } else { alias },
            model: clean(v["deviceModel"].as_str().unwrap_or(""), 48),
            device_type: match v["deviceType"].as_str() {
                Some(t @ ("mobile" | "desktop" | "web" | "headless" | "server")) => t.to_string(),
                _ => "desktop".into(),
            },
            ip,
            port,
            https: v["protocol"].as_str() == Some("https"),
            pk: v["sendit"]["pk"].as_str().filter(|k| trust::valid_pk(k)).unwrap_or("").to_string(),
            seen: Instant::now(),
        })
    }

    fn upsert_peer(&self, p: Peer) {
        let changed = {
            let mut st = self.st();
            if st.peers.len() >= MAX_PEERS && !st.peers.contains_key(&p.pid) {
                return;
            }
            match st.peers.insert(p.pid.clone(), p.clone()) {
                Some(old) => old.alias != p.alias || old.ip != p.ip || old.port != p.port,
                None => true,
            }
        };
        if changed {
            self.notify();
        }
    }

    async fn on_announce(&self, v: Value, ip: IpAddr) {
        if !self.nearby_on() {
            return;
        }
        let Some(p) = self.parse_peer(&v, ip) else { return };
        let wants_reply = v["announce"].as_bool() == Some(true);
        self.upsert_peer(p.clone());
        if wants_reply {
            // Preferred reply: tell them about us over HTTP; fall back to a multicast reply.
            let Some(client) = self.client_for(&p) else { return };
            let ok = client
                .post(format!("{}/api/localsend/v2/register", p.base()))
                .timeout(Duration::from_secs(3))
                .json(&self.my_info())
                .send()
                .await
                .map(|r| r.status().is_success())
                .unwrap_or(false);
            if !ok {
                self.send_announce(false);
            }
        }
    }

    fn prune(&self) {
        let changed = {
            let mut st = self.st();
            let before = st.peers.len() + st.offers.len() + st.outgoing.len();
            st.peers.retain(|_, p| p.seen.elapsed() < PEER_TTL);
            st.offers.retain(|_, o| o.created.elapsed() < Duration::from_secs(6 * 3600));
            st.outgoing.retain(|_, o| o.finished.map(|t| t.elapsed() < Duration::from_secs(8)).unwrap_or(o.at.elapsed() < Duration::from_secs(6 * 3600)));
            before != st.peers.len() + st.offers.len() + st.outgoing.len()
        };
        if changed {
            self.notify();
        }
    }

    pub(super) fn nearby_snapshot(st: &State_) -> Value {
        let mut peers: Vec<&Peer> = if st.nearby { st.peers.values().filter(|p| p.seen.elapsed() < PEER_TTL).collect() } else { vec![] };
        peers.sort_by(|a, b| a.alias.to_lowercase().cmp(&b.alias.to_lowercase()));
        let peers: Vec<Value> = peers
            .iter()
            .map(|p| json!({ "id": p.pid, "name": p.alias, "type": p.device_type, "model": p.model, "ip": p.ip.to_string(), "secure": p.https,
                "code": if p.https && !p.pk.is_empty() { trust::code_of(&p.pk) } else { String::new() }, "trusted": !p.pk.is_empty() && st.trusted.iter().any(|t| t.pk == p.pk) }))
            .collect();
        let mut offers: Vec<&Offer> = st.offers.values().filter(|o| o.decide.is_some()).collect();
        offers.sort_by_key(|o| o.expires_ms);
        let offers: Vec<Value> = offers
            .iter()
            .map(|o| {
                json!({
                    "id": o.id, "from": o.alias, "type": o.device_type, "ip": o.from_ip.to_string(), "count": o.files.len(),
                    "bytes": o.files.iter().map(|f| f.size).sum::<u64>(),
                    "names": o.files.iter().take(4).map(|f| match &f.text { Some(t) => format!("\u{201c}{}\u{201d}", t.trim().lines().next().unwrap_or("").chars().take(60).collect::<String>()), None => f.segs.join("/") }).collect::<Vec<_>>(),
                    "expiresAt": o.expires_ms,
                })
            })
            .collect();
        let mut sends: Vec<&Outgoing> = st.outgoing.values().collect();
        sends.sort_by_key(|o| std::cmp::Reverse(o.at));
        let sends: Vec<Value> = sends
            .iter()
            .map(|o| {
                json!({
                    "id": o.id, "peer": o.peer_pid, "to": o.peer_alias, "label": o.label, "files": o.files, "doneFiles": o.done_files,
                    "total": o.total, "sent": o.sent.load(Ordering::Relaxed), "state": o.state, "secure": o.secure, "pausable": o.pausable,
                })
            })
            .collect();
        let watch = st.watch.as_ref().map(|w| json!({ "dir": w.dir, "name": w.name, "peer": w.peer }));
        json!({ "on": st.nearby, "peers": peers, "offers": offers, "sends": sends, "pin": st.pin, "watch": watch, "code": st.my_code,
            "trusted": st.trusted.iter().map(|t| json!({ "pk": t.pk, "name": t.name, "code": trust::code_of(&t.pk) })).collect::<Vec<_>>() })
    }
}

// ---- Room: receiving (LocalSend v2 server side) ----------------------------

impl Room {
    pub(super) async fn localsend(&self, addr: SocketAddr, req: Request<Body>, route: &str) -> Response<Body> {
        // Real LocalSend clients are not browsers. A web page must never be able to drive these routes.
        if req.headers().contains_key(header::ORIGIN) {
            return err(StatusCode::FORBIDDEN, "forbidden");
        }
        if !self.nearby_on() {
            return err(StatusCode::FORBIDDEN, "nearby-off");
        }
        let method = req.method().clone();
        let q = query_map(req.uri().query());
        match (method.as_str(), route) {
            ("GET", "info") => json_resp(StatusCode::OK, self.my_info()),
            ("POST", "register") => {
                let Ok(v) = read_json(req.into_body(), 8 * 1024).await else { return err(StatusCode::BAD_REQUEST, "bad-json") };
                if let Some(p) = self.parse_peer(&v, addr.ip()) {
                    self.upsert_peer(p);
                }
                json_resp(StatusCode::OK, self.my_info())
            }
            ("POST", "prepare-upload") => {
                let tls = req.extensions().get::<tls::ViaTls>().is_some();
                let headers = req.headers().clone();
                let Ok(bytes) = axum::body::to_bytes(req.into_body(), 2 * 1024 * 1024).await else { return err(StatusCode::BAD_REQUEST, "bad-json") };
                // A trusted device proves who it is, so it skips the PIN and the accept step.
                let trusted = self.verify_auth(&headers, &bytes, tls);
                if trusted.is_none() {
                    if let Some(refusal) = self.check_pin(addr.ip(), q.get("pin").map(String::as_str).unwrap_or("")) {
                        return refusal;
                    }
                }
                self.prepare_upload(addr.ip(), bytes, trusted).await
            }
            ("POST", "upload") => self.peer_upload(addr.ip(), &q, req.into_body()).await,
            ("GET", "upload-status") => self.peer_upload_status(addr.ip(), &q).await,
            ("POST", "cancel") => {
                let sid = q.get("sessionId").cloned().unwrap_or_default();
                let removed = {
                    let mut st = self.st();
                    match st.offers.get(&sid) {
                        Some(o) if o.from_ip == addr.ip() => st.offers.remove(&sid).is_some(),
                        _ => false,
                    }
                };
                if removed {
                    self.notify();
                }
                json_resp(StatusCode::OK, json!({}))
            }
            _ => not_found(),
        }
    }

    /// If this device has a PIN, a sender must give it. Wrong guesses are rate limited per address.
    fn check_pin(&self, ip: IpAddr, given: &str) -> Option<Response<Body>> {
        let mut st = self.st();
        if st.pin.is_empty() {
            return None;
        }
        let now = Instant::now();
        let right = safe_eq(given, &st.pin);
        let hits = st.pin_hits.entry(ip).or_default();
        hits.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
        if hits.len() >= 5 {
            return Some(err(StatusCode::TOO_MANY_REQUESTS, "slow-down"));
        }
        if right {
            return None;
        }
        hits.push(now);
        Some(err(StatusCode::UNAUTHORIZED, "pin-required"))
    }

    async fn prepare_upload(&self, ip: IpAddr, body: bytes::Bytes, trusted: Option<String>) -> Response<Body> {
        let Ok(v) = serde_json::from_slice::<Value>(&body) else { return err(StatusCode::BAD_REQUEST, "bad-json") };
        let Some(files_in) = v["files"].as_object().filter(|m| !m.is_empty() && m.len() <= MAX_FILES) else {
            return err(StatusCode::BAD_REQUEST, "bad-files");
        };
        let alias = clean(v["info"]["alias"].as_str().unwrap_or("Unknown device"), 48);
        let alias = if alias.is_empty() { "Unknown device".to_string() } else { alias };
        let device_type = match v["info"]["deviceType"].as_str() {
            Some(t @ ("mobile" | "desktop" | "web" | "headless" | "server")) => t.to_string(),
            _ => "desktop".into(),
        };
        let from_fp = clean(v["info"]["fingerprint"].as_str().unwrap_or(""), 128);

        let mut files = Vec::new();
        for (key, f) in files_in {
            let id = clean(f["id"].as_str().unwrap_or(key), 64);
            let segs = safe_rel_path(f["fileName"].as_str().unwrap_or("file"));
            let Some(size) = f["size"].as_u64() else { return err(StatusCode::BAD_REQUEST, "bad-size") };
            if id.is_empty() {
                return err(StatusCode::BAD_REQUEST, "bad-id");
            }
            let text = f["preview"].as_str().filter(|t| !t.trim().is_empty() && f["fileType"].as_str().map(|m| m.starts_with("text/")).unwrap_or(false) && size as usize <= MAX_TEXT && t.len() <= MAX_TEXT).map(|t| t.to_string());
            files.push(OfferFile { id, segs: if segs.is_empty() { vec!["file".into()] } else { segs }, size, token: rand_b64(16), started: false, done: false, text });
        }

        let sid = rand_b64(12);
        let (tx, rx) = oneshot::channel::<bool>();
        {
            let mut st = self.st();
            let now = Instant::now();
            let hits = st.offer_hits.entry(ip).or_default();
            hits.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
            hits.push(now);
            if hits.len() > 8 {
                return err(StatusCode::TOO_MANY_REQUESTS, "slow-down");
            }
            if st.offers.values().filter(|o| o.decide.is_some()).count() >= MAX_PENDING_OFFERS {
                return err(StatusCode::TOO_MANY_REQUESTS, "busy");
            }
            st.offers.insert(
                sid.clone(),
                Offer { id: sid.clone(), from_ip: ip, from_fp, alias: alias.clone(), device_type, files, accepted: false, decide: Some(tx), created: now, expires_ms: now_ms() + OFFER_WAIT.as_millis() as u64 },
            );
        }
        if trusted.is_some() {
            let tx = self.st().offers.get_mut(&sid).and_then(|o| {
                o.accepted = true;
                o.decide.take()
            });
            if let Some(tx) = tx {
                let _ = tx.send(true);
            }
        }
        let (count, bytes) = {
            let st = self.st();
            let o = &st.offers[&sid];
            (o.files.len(), o.files.iter().map(|f| f.size).sum::<u64>())
        };
        let mut guard = OfferGuard { room: self.clone(), id: sid.clone(), keep: false };
        self.notify();
        self.emit(RoomEvent::Offer { from_name: alias, files: count, bytes });

        match tokio::time::timeout(OFFER_WAIT, rx).await {
            Ok(Ok(true)) => {
                guard.keep = true;
                let st = self.st();
                let Some(o) = st.offers.get(&sid) else { return err(StatusCode::FORBIDDEN, "rejected") };
                let tokens: serde_json::Map<String, Value> = o.files.iter().map(|f| (f.id.clone(), json!(f.token))).collect();
                json_resp(StatusCode::OK, json!({ "sessionId": sid, "files": tokens }))
            }
            _ => err(StatusCode::FORBIDDEN, "rejected"),
        }
    }

    /// How much of a file has arrived, for a SendIt sender that lost its connection.
    async fn peer_upload_status(&self, ip: IpAddr, q: &HashMap<String, String>) -> Response<Body> {
        let (sid, fid, token) = (q.get("sessionId").cloned().unwrap_or_default(), q.get("fileId").cloned().unwrap_or_default(), q.get("token").cloned().unwrap_or_default());
        let (busy, from, size) = {
            let st = self.st();
            let Some(o) = st.offers.get(&sid).filter(|o| o.accepted && o.from_ip == ip) else { return err(StatusCode::FORBIDDEN, "invalid") };
            let Some(f) = o.files.iter().find(|f| f.id == fid && safe_eq(&f.token, &token)) else { return err(StatusCode::FORBIDDEN, "invalid") };
            (f.started, format!("peer:{}", &peer_id(&o.from_fp)[..8]), f.size)
        };
        let base_dir = self.st().receive_dir.clone();
        let uid = sha(&format!("{sid}|{fid}"))[..32].to_string();
        let have = tokio::fs::metadata(resume_path(&base_dir, &from, &uid)).await.map(|m| m.len()).unwrap_or(0).min(size);
        json_resp(StatusCode::OK, json!({ "have": have, "busy": busy }))
    }

    async fn peer_upload(&self, ip: IpAddr, q: &HashMap<String, String>, body: Body) -> Response<Body> {
        let (sid, fid, token) = (q.get("sessionId").cloned().unwrap_or_default(), q.get("fileId").cloned().unwrap_or_default(), q.get("token").cloned().unwrap_or_default());
        if sid.is_empty() || fid.is_empty() || token.is_empty() {
            return err(StatusCode::BAD_REQUEST, "missing-params");
        }
        // Validate and claim the file under the lock.
        let (segs, size, alias, fp, is_text) = {
            let mut st = self.st();
            let Some(o) = st.offers.get_mut(&sid) else { return err(StatusCode::FORBIDDEN, "invalid") };
            if !o.accepted || o.from_ip != ip {
                return err(StatusCode::FORBIDDEN, "invalid");
            }
            let (alias, fp) = (o.alias.clone(), o.from_fp.clone());
            let Some(f) = o.files.iter_mut().find(|f| f.id == fid) else { return err(StatusCode::FORBIDDEN, "invalid") };
            if !safe_eq(&f.token, &token) || f.started || f.done {
                return err(StatusCode::FORBIDDEN, "invalid");
            }
            f.started = true;
            (f.segs.clone(), f.size, alias, fp, f.text.is_some())
        };
        if is_text {
            return self.take_text(&sid, &fid, &alias, &fp, body).await;
        }

        let base_dir = self.st().receive_dir.clone();
        if tokio::fs::create_dir_all(&base_dir).await.is_err() {
            return err(StatusCode::INTERNAL_SERVER_ERROR, "cannot-create-folder");
        }
        let batch: String = if segs.len() > 1 {
            format!("{}{}", &sid.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect::<String>(), &sha(&segs[0])[..8])
        } else {
            rand_b64(8).chars().filter(|c| c.is_ascii_alphanumeric()).collect()
        };
        let from = format!("peer:{}", &peer_id(&fp)[..8]);
        // A SendIt sender says where it starts (`offset`), so a dropped connection can be carried on.
        let resume = q.get("offset").and_then(|o| o.parse::<u64>().ok()).filter(|o| *o <= size).map(|offset| Resume { uid: sha(&format!("{sid}|{fid}"))[..32].to_string(), offset, total: size });
        let res = self.store_file(base_dir, segs, batch, size, from, Some(alias), Store::Received, body, resume).await;

        let all_done = {
            let mut st = self.st();
            let mut finished = false;
            if let Some(o) = st.offers.get_mut(&sid) {
                if let Some(f) = o.files.iter_mut().find(|f| f.id == fid) {
                    f.started = false;
                    f.done = res.is_ok();
                }
                finished = o.files.iter().all(|f| f.done);
            }
            if finished {
                st.offers.remove(&sid);
            }
            finished
        };
        let _ = all_done;
        match res {
            Ok(item) => {
                self.record_history("received", "file", &item.name, item.size, &item.from_name, item.path.as_deref());
                self.add_item(item);
                self.notify();
                json_resp(StatusCode::OK, json!({}))
            }
            Err(r) => r,
        }
    }
}

impl Room {
    /// A message from a nearby device arrives as the body of its "file"; keep it as a note.
    async fn take_text(&self, sid: &str, fid: &str, alias: &str, fp: &str, body: Body) -> Response<Body> {
        let bytes = match axum::body::to_bytes(body, MAX_TEXT).await {
            Ok(b) => b,
            Err(_) => {
                if let Some(f) = self.st().offers.get_mut(sid).and_then(|o| o.files.iter_mut().find(|f| f.id == fid)) {
                    f.started = false;
                }
                return err(StatusCode::PAYLOAD_TOO_LARGE, "too-big");
            }
        };
        let text = String::from_utf8_lossy(&bytes).to_string();
        {
            let mut st = self.st();
            let mut finished = false;
            if let Some(o) = st.offers.get_mut(sid) {
                if let Some(f) = o.files.iter_mut().find(|f| f.id == fid) {
                    f.started = false;
                    f.done = !text.trim().is_empty();
                }
                finished = o.files.iter().all(|f| f.done);
            }
            if finished {
                st.offers.remove(sid);
            }
        }
        if text.trim().is_empty() {
            return err(StatusCode::BAD_REQUEST, "empty");
        }
        let item = Item {
            id: rand_b64(9),
            kind: "text",
            name: text.trim().lines().next().unwrap_or("").chars().take(80).collect(),
            rel: String::new(),
            size: text.len() as u64,
            from: format!("peer:{}", &peer_id(fp)[..8]),
            from_name: alias.to_string(),
            at: now_ms(),
            batch: rand_b64(6),
            downloads: 0,
            text: Some(text),
            path: None,
            store: Store::Received,
        };
        self.record_history("received", "text", &item.name, item.size, &item.from_name, None);
        self.add_item(item);
        self.notify();
        json_resp(StatusCode::OK, json!({}))
    }
}

// ---- Room: sending ---------------------------------------------------------

fn mime_of(name: &str) -> String {
    mime_guess::from_path(name).first_or_octet_stream().to_string()
}

/// Files and folders on disk as (absolute path, name as sent, size). Folder members keep "Folder/sub/file".
async fn walk_paths(paths: Vec<PathBuf>) -> Vec<(PathBuf, String, u64)> {
    tokio::task::spawn_blocking(move || {
        fn walk(abs: &Path, rel: Vec<String>, out: &mut Vec<(PathBuf, String, u64)>, depth: usize) {
            if out.len() >= MAX_FILES || depth > 24 {
                return;
            }
            let Ok(md) = std::fs::metadata(abs) else { return };
            if md.is_dir() {
                let Ok(rd) = std::fs::read_dir(abs) else { return };
                for e in rd.flatten() {
                    let mut r = rel.clone();
                    r.push(e.file_name().to_string_lossy().into_owned());
                    walk(&e.path(), r, out, depth + 1);
                }
            } else if md.is_file() {
                out.push((abs.to_path_buf(), rel.join("/"), md.len()));
            }
        }
        let mut out = Vec::new();
        for p in &paths {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !name.is_empty() {
                walk(p, vec![name], &mut out, 0);
            }
        }
        out
    })
    .await
    .unwrap_or_default()
}

impl Room {
    /// The HTTP client for one peer: plain for http devices, and for https devices one that only accepts
    /// the certificate they announced.
    fn client_for(&self, p: &Peer) -> Option<reqwest::Client> {
        if !p.https {
            return Some(self.0.http.clone());
        }
        let mut st = self.st();
        if let Some(c) = st.clients.get(&p.fingerprint) {
            return Some(c.clone());
        }
        let c = super::tls::pinned_client(&p.fingerprint)?;
        if st.clients.len() > 64 {
            st.clients.clear();
        }
        st.clients.insert(p.fingerprint.clone(), c.clone());
        Some(c)
    }

    /// (id, name) of a device that is on the network right now.
    pub(super) fn peer_label(&self, pid: &str) -> Option<(String, String)> {
        self.find_peer(pid).map(|p| (p.pid, p.alias))
    }

    /// The id of that device if it is there now: by id, else by name.
    pub(super) fn peer_now(&self, pid: &str, name: &str) -> Option<String> {
        if self.find_peer(pid).is_some() {
            return Some(pid.to_string());
        }
        let st = self.st();
        st.peers.values().find(|p| p.alias == name && p.seen.elapsed() < PEER_TTL * 2).map(|p| p.pid.clone())
    }

    fn find_peer(&self, pid: &str) -> Option<Peer> {
        self.st().peers.get(pid).filter(|p| p.seen.elapsed() < PEER_TTL * 2).cloned()
    }

    fn set_send_state(&self, id: &str, state: &'static str) {
        if let Some(o) = self.st().outgoing.get_mut(id) {
            if o.finished.is_none() {
                o.state = state;
                if matches!(state, "done" | "declined" | "busy" | "failed" | "cancelled") {
                    o.finished = Some(Instant::now());
                }
            }
        }
        self.notify();
    }

    fn stopper(&self, id: &str) -> Option<(Arc<AtomicBool>, Arc<tokio::sync::Notify>)> {
        self.st().outgoing.get(id).map(|o| (o.stop.clone(), o.stop_n.clone()))
    }

    /// Pause or resume a file send. A pause drops the connection; the receiver keeps what it has and the
    /// send carries on from there when resumed.
    pub(super) fn pause_send(&self, id: &str, pause: bool) -> bool {
        let n = {
            let mut st = self.st();
            let Some(o) = st.outgoing.get_mut(id) else { return false };
            if !o.pausable || o.finished.is_some() || o.owner != HOST_ID {
                return false;
            }
            match (pause, o.state) {
                (true, "sending") => {
                    o.state = "paused";
                    o.paused.store(true, Ordering::SeqCst);
                }
                (false, "paused") => {
                    o.state = "sending";
                    o.paused.store(false, Ordering::SeqCst);
                }
                _ => return false,
            }
            o.pause_n.clone()
        };
        if pause {
            n.notify_waiters();
        }
        self.notify();
        true
    }

    /// Hold here while the send is paused. False when it was cancelled meanwhile.
    async fn wait_unpaused(&self, id: &str) -> bool {
        loop {
            let (paused, stopped) = match self.st().outgoing.get(id) {
                Some(o) => (o.paused.load(Ordering::SeqCst), o.stop.load(Ordering::SeqCst)),
                None => return false,
            };
            if stopped {
                return false;
            }
            if !paused {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    /// Stop a send that is waiting for the other side or already uploading, and tell the other device.
    pub(super) fn cancel_send(&self, id: &str, only_owner: Option<&str>) -> bool {
        let (stop, n, base, session, live, client) = {
            let st = self.st();
            let Some(o) = st.outgoing.get(id) else { return false };
            if only_owner.map(|w| w != o.owner).unwrap_or(false) {
                return false;
            }
            (o.stop.clone(), o.stop_n.clone(), o.base.clone(), o.session.clone(), o.finished.is_none(), o.client.clone())
        };
        if !live {
            return false;
        }
        stop.store(true, Ordering::SeqCst);
        n.notify_one();
        self.set_send_state(id, "cancelled");
        if !session.is_empty() {
            let (http, url) = (client, format!("{base}/api/localsend/v2/cancel?sessionId={session}"));
            tokio::spawn(async move {
                let _ = http.post(url).timeout(Duration::from_secs(5)).send().await;
            });
        }
        true
    }

    /// Ask the peer to accept these files. Resolves when the person on the other side decides.
    async fn begin_send(&self, pid: &str, files: Vec<OutFile>, label: String, pin: Option<String>, owner: String, via: Option<String>) -> Result<String, (StatusCode, &'static str)> {
        let Some(peer) = self.find_peer(pid) else { return Err((StatusCode::NOT_FOUND, "peer-gone")) };
        self.st().outgoing.retain(|_, o| !(o.peer_pid == peer.pid && o.state == "pin"));
        if files.is_empty() || files.len() > MAX_FILES {
            return Err((StatusCode::BAD_REQUEST, "bad-files"));
        }
        let Some(client) = self.client_for(&peer) else { return Err((StatusCode::BAD_GATEWAY, "failed")) };
        let send_id = rand_b64(9);
        let sent = Arc::new(AtomicU64::new(0));
        {
            let mut st = self.st();
            st.outgoing.insert(
                send_id.clone(),
                Outgoing {
                    id: send_id.clone(),
                    peer_pid: peer.pid.clone(),
                    peer_alias: peer.alias.clone(),
                    owner: owner.clone(),
                    label,
                    files: files.len(),
                    done_files: 0,
                    total: files.iter().map(|f| f.size).sum(),
                    sent,
                    state: "waiting",
                    stop: Arc::new(AtomicBool::new(false)),
                    stop_n: Arc::new(tokio::sync::Notify::new()),
                    client: client.clone(),
                    secure: peer.https,
                    resumable: peer.https && !peer.pk.is_empty(),
                    pausable: false,
                    paused: Arc::new(AtomicBool::new(false)),
                    pause_n: Arc::new(tokio::sync::Notify::new()),
                    session: String::new(),
                    tokens: HashMap::new(),
                    base: peer.base(),
                    at: Instant::now(),
                    finished: None,
                },
            );
        }
        self.notify();

        let map: serde_json::Map<String, Value> = files
            .iter()
            .map(|f| (f.id.clone(), json!({ "id": f.id, "fileName": f.name, "size": f.size, "fileType": f.mime, "sha256": null, "preview": f.preview })))
            .collect();
        let mut info = self.my_info();
        if let Some(v) = via.as_deref() {
            info["alias"] = json!(clean(&format!("{v} via {}", self.0.host_name), 48));
        }
        let body = json!({ "info": info, "files": map });
        let (stop, stop_n) = self.stopper(&send_id).expect("just inserted");
        let q = match pin.as_deref().filter(|p| !p.is_empty()) {
            Some(p) => format!("?{}", form_urlencoded::Serializer::new(String::new()).append_pair("pin", p).finish()),
            None => String::new(),
        };
        let raw = serde_json::to_vec(&body).unwrap_or_default();
        let mut rb = client.post(format!("{}/api/localsend/v2/prepare-upload{q}", peer.base())).timeout(Duration::from_secs(90)).header("content-type", "application/json");
        if peer.https && !peer.pk.is_empty() {
            rb = rb.header("x-sendit-auth", self.sign_auth(&peer.pk, &raw));
        }
        let req = rb.body(raw).send();
        let resp = tokio::select! {
            r = req => r,
            _ = stop_n.notified() => return Err((StatusCode::GONE, "cancelled")),
        };
        if stop.load(Ordering::SeqCst) {
            return Err((StatusCode::GONE, "cancelled"));
        }
        let (state, code): (&'static str, (StatusCode, &'static str)) = match resp {
            Ok(r) => match r.status().as_u16() {
                200 => {
                    let v: Value = r.json().await.unwrap_or_default();
                    let session = v["sessionId"].as_str().unwrap_or("").to_string();
                    let tokens: HashMap<String, String> = v["files"].as_object().map(|m| m.iter().filter_map(|(k, t)| t.as_str().map(|t| (k.clone(), t.to_string()))).collect()).unwrap_or_default();
                    if session.is_empty() || tokens.is_empty() {
                        ("failed", (StatusCode::BAD_GATEWAY, "bad-reply"))
                    } else {
                        if let Some(o) = self.st().outgoing.get_mut(&send_id) {
                            o.session = session;
                            o.tokens = tokens;
                            o.state = "sending";
                        }
                        self.notify();
                        return Ok(send_id);
                    }
                }
                204 => ("done", (StatusCode::OK, "nothing-to-send")),
                403 => ("declined", (StatusCode::FORBIDDEN, "declined")),
                401 => ("pin", (StatusCode::UNAUTHORIZED, "pin-required")),
                409 | 429 => ("busy", (StatusCode::CONFLICT, "busy")),
                _ => ("failed", (StatusCode::BAD_GATEWAY, "failed")),
            },
            Err(_) => ("failed", (StatusCode::BAD_GATEWAY, "unreachable")),
        };
        self.set_send_state(&send_id, state);
        Err(code)
    }

    /// POST one file to the peer. `body` is counted as it goes, which drives the progress bar.
    /// Send one file. `offset` is where the body starts (a resumed file). On failure the error says whether trying again can help.
    async fn post_file(&self, send_id: &str, pid: &str, file_id: &str, size: u64, offset: Option<u64>, body: reqwest::Body) -> Result<(), bool> {
        let (base, session, token, client, pause_n) = {
            let st = self.st();
            let Some(o) = st.outgoing.get(send_id) else { return Err(false) };
            if o.peer_pid != pid {
                return Err(false);
            }
            if o.state == "paused" && offset.is_some() {
                return Err(true);
            }
            if o.state != "sending" {
                return Err(false);
            }
            let Some(t) = o.tokens.get(file_id) else { return Err(false) };
            (o.base.clone(), o.session.clone(), t.clone(), o.client.clone(), o.pause_n.clone())
        };
        let qs = {
            let mut ser = form_urlencoded::Serializer::new(String::new());
            ser.append_pair("sessionId", &session).append_pair("fileId", file_id).append_pair("token", &token);
            if let Some(off) = offset {
                ser.append_pair("offset", &off.to_string());
            }
            ser.finish()
        };
        let Some((stop, stop_n)) = self.stopper(send_id) else { return Err(false) };
        if stop.load(Ordering::SeqCst) {
            return Err(false);
        }
        let req = client.post(format!("{base}/api/localsend/v2/upload?{qs}")).header(header::CONTENT_LENGTH, size - offset.unwrap_or(0)).body(body).send();
        let r = tokio::select! {
            r = req => r,
            _ = stop_n.notified() => return Err(false),
            // A pause drops the upload on purpose; the caller waits and then carries on from what the receiver kept.
            _ = pause_n.notified(), if offset.is_some() => return Err(true),
        };
        let (ok, retry) = match &r {
            Ok(r) => (r.status().is_success(), r.status().is_server_error() || r.status() == StatusCode::CONFLICT || r.status() == StatusCode::FORBIDDEN),
            Err(_) => (false, true),
        };
        if !ok {
            // A resumable send is given another go by the caller; only a final failure shows as failed.
            if !(offset.is_some() && retry) {
                self.set_send_state(send_id, "failed");
            }
            return Err(retry);
        }
        let finished = {
            let mut st = self.st();
            match st.outgoing.get_mut(send_id) {
                Some(o) => {
                    o.done_files += 1;
                    o.done_files >= o.files
                }
                None => false,
            }
        };
        if finished {
            self.set_send_state(send_id, "done");
        } else {
            self.notify();
        }
        Ok(())
    }

    /// Ask a SendIt receiver how many bytes of a file it already holds, and whether it is still busy with a broken attempt.
    async fn upload_have(&self, send_id: &str, file_id: &str) -> Option<(u64, bool)> {
        let (base, session, token, client) = {
            let st = self.st();
            let o = st.outgoing.get(send_id)?;
            (o.base.clone(), o.session.clone(), o.tokens.get(file_id)?.clone(), o.client.clone())
        };
        let qs = form_urlencoded::Serializer::new(String::new()).append_pair("sessionId", &session).append_pair("fileId", file_id).append_pair("token", &token).finish();
        let r = client.get(format!("{base}/api/localsend/v2/upload-status?{qs}")).timeout(Duration::from_secs(10)).send().await.ok()?;
        let v: Value = r.json().await.ok()?;
        Some((v["have"].as_u64()?, v["busy"].as_bool().unwrap_or(false)))
    }

    fn counter(&self, send_id: &str) -> Arc<AtomicU64> {
        self.st().outgoing.get(send_id).map(|o| o.sent.clone()).unwrap_or_default()
    }

    /// Offer `found` to the peer and upload each file once they accept. With a wrong or missing PIN the files wait
    /// (see `PinWait`) until the person types the right one.
    fn spawn_send(&self, pid: String, found: Vec<(PathBuf, String, u64)>, label: String, pin: Option<String>) {
        let files: Vec<OutFile> = found.iter().enumerate().map(|(i, (_, n, s))| OutFile { id: format!("f{i}"), name: n.clone(), size: *s, mime: mime_of(n), preview: None }).collect();
        let me = self.clone();
        tokio::spawn(async move {
            let send_id = match me.begin_send(&pid, files, label.clone(), pin, HOST_ID.to_string(), None).await {
                Ok(id) => id,
                Err((StatusCode::UNAUTHORIZED, _)) => {
                    let mut st = me.st();
                    if st.pin_wait.len() > 16 {
                        st.pin_wait.clear();
                    }
                    st.pin_wait.insert(pid, PinWait { found, label, text: None, owner: HOST_ID.to_string(), via: None, at: Instant::now() });
                    return;
                }
                Err(_) => return,
            };
            let sent = me.counter(&send_id);
            let names: Vec<String> = found.iter().map(|f| f.1.clone()).collect();
            let path_for_log: Vec<PathBuf> = found.iter().map(|f| f.0.clone()).collect();
            let (resumable, paused) = {
                let mut st = me.st();
                match st.outgoing.get_mut(&send_id) {
                    Some(o) => {
                        o.pausable = o.resumable;
                        (o.resumable, o.paused.clone())
                    }
                    None => (false, Arc::new(AtomicBool::new(false))),
                }
            };
            for (i, (path, _, size)) in found.into_iter().enumerate() {
                let fid = format!("f{i}");
                let base = sent.load(Ordering::Relaxed);
                let mut offset = 0u64;
                let mut tries = 0;
                loop {
                    if !me.wait_unpaused(&send_id).await {
                        return;
                    }
                    let Ok(mut file) = tokio::fs::File::open(&path).await else {
                        me.set_send_state(&send_id, "failed");
                        return;
                    };
                    if offset > 0 && tokio::io::AsyncSeekExt::seek(&mut file, std::io::SeekFrom::Start(offset)).await.is_err() {
                        me.set_send_state(&send_id, "failed");
                        return;
                    }
                    sent.store(base + offset, Ordering::Relaxed);
                    let (c, m) = (sent.clone(), me.clone());
                    let mut last = Instant::now();
                    // Debug builds only: a test can make the first attempt break part way, to prove the resume.
                    let drop_at = if cfg!(debug_assertions) && tries == 0 && offset == 0 && path.to_string_lossy().contains("resume") { std::env::var("SENDIT_TEST_DROP").ok().and_then(|v| v.parse::<u64>().ok()) } else { None };
                    // Debug builds only: slow the upload down so a test can pause it half way.
                    let slow = if cfg!(debug_assertions) { std::env::var("SENDIT_TEST_SLOW").ok().and_then(|v| v.parse::<u64>().ok()) } else { None };
                    let mut seen = 0u64;
                    let pz = paused.clone();
                    let stream = ReaderStream::with_capacity(file, 256 * 1024).map(move |r| {
                        if pz.load(Ordering::Relaxed) {
                            return Err(std::io::Error::other("paused"));
                        }
                        if let (Ok(b), Some(d)) = (&r, drop_at) {
                            seen += b.len() as u64;
                            if seen > d {
                                return Err(std::io::Error::other("test drop"));
                            }
                        }
                        if let Ok(b) = &r {
                            c.fetch_add(b.len() as u64, Ordering::Relaxed);
                            if last.elapsed() > Duration::from_millis(300) {
                                last = Instant::now();
                                m.notify();
                            }
                        }
                        r
                    })
                    .then(move |r| async move {
                        if let Some(ms) = slow {
                            tokio::time::sleep(Duration::from_millis(ms)).await;
                        }
                        r
                    });
                    match me.post_file(&send_id, &pid, &fid, size, resumable.then_some(offset), reqwest::Body::wrap_stream(stream)).await {
                        Ok(()) => break,
                        Err(true) if resumable && (paused.load(Ordering::SeqCst) || tries < 8) => {
                            if !paused.load(Ordering::SeqCst) {
                                tries += 1;
                            }
                            // The connection broke (or was paused): find out how much the other side kept, then carry on from there.
                            let mut waited = 0;
                            loop {
                                if !me.wait_unpaused(&send_id).await {
                                    return;
                                }
                                tokio::time::sleep(Duration::from_secs(1 + (tries as u64).min(4))).await;
                                waited += 1;
                                if me.stopper(&send_id).map(|(s, _)| s.load(Ordering::SeqCst)).unwrap_or(true) {
                                    return;
                                }
                                match me.upload_have(&send_id, &fid).await {
                                    Some((have, false)) => {
                                        offset = have.min(size);
                                        break;
                                    }
                                    _ if waited > 20 => {
                                        me.set_send_state(&send_id, "failed");
                                        return;
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Err(_) => {
                            if resumable {
                                me.set_send_state(&send_id, "failed");
                            }
                            return;
                        }
                    }
                }
                let who = me.find_peer(&pid).map(|p| p.alias).unwrap_or_default();
                me.record_history("sent", "file", &names[i], size, &who, Some(&path_for_log[i]));
            }
        });
    }

    /// Send a short text (a note or the clipboard) to a nearby device. It shows up there as a note.
    pub(super) fn spawn_send_text(&self, pid: String, text: String, pin: Option<String>, owner: String, via: Option<String>) {
        let me = self.clone();
        tokio::spawn(async move {
            let len = text.len() as u64;
            let file = OutFile { id: "f0".into(), name: "message.txt".into(), size: len, mime: "text/plain".into(), preview: Some(text.clone()) };
            let send_id = match me.begin_send(&pid, vec![file], "a text message".into(), pin, owner.clone(), via.clone()).await {
                Ok(id) => id,
                Err((StatusCode::UNAUTHORIZED, _)) => {
                    me.st().pin_wait.insert(pid, PinWait { found: Vec::new(), label: String::new(), text: Some(text), owner, via, at: Instant::now() });
                    return;
                }
                Err(_) => return,
            };
            me.counter(&send_id).fetch_add(len, Ordering::Relaxed);
            let first: String = text.trim().lines().next().unwrap_or("").chars().take(80).collect();
            if me.post_file(&send_id, &pid, "f0", len, None, reqwest::Body::from(text)).await.is_ok() {
                let who = me.find_peer(&pid).map(|p| p.alias).unwrap_or_default();
                me.record_history("sent", "text", &first, len, &who, None);
            }
        });
    }

    /// The person typed the other device's PIN for a send that was waiting for it.
    fn retry_with_pin(&self, send_id: &str, pin: String, only_owner: Option<&str>) -> bool {
        let pid = {
            let st = self.st();
            match st.outgoing.get(send_id) {
                Some(o) if o.state == "pin" && only_owner.map(|w| w == o.owner).unwrap_or(true) => o.peer_pid.clone(),
                _ => return false,
            }
        };
        let wait = self.st().pin_wait.remove(&pid).filter(|w| w.at.elapsed() < Duration::from_secs(600));
        let Some(w) = wait else { return false };
        self.st().outgoing.remove(send_id);
        match w.text {
            Some(t) => self.spawn_send_text(pid, t, Some(pin), w.owner, w.via),
            None => self.spawn_send(pid, w.found, w.label, Some(pin)),
        }
        true
    }

    /// Send files and folders that are already on this PC (native picker or drop from Explorer / Finder).
    pub(super) async fn send_paths(&self, pid: &str, paths: Vec<PathBuf>) -> Result<usize, (StatusCode, &'static str)> {
        if self.find_peer(pid).is_none() {
            return Err((StatusCode::NOT_FOUND, "peer-gone"));
        }
        let found = walk_paths(paths).await;
        if found.is_empty() {
            return Err((StatusCode::BAD_REQUEST, "nothing-to-send"));
        }
        let label = if found.len() == 1 { found[0].1.clone() } else { format!("{} files", found.len()) };
        let n = found.len();
        self.spawn_send(pid.to_string(), found, label, None);
        Ok(n)
    }

    /// Forward a browser upload (from this PC's own window) to the peer.
    async fn relay_file(&self, pid: &str, send_id: &str, file_id: &str, owner: &str, headers: &HeaderMap, body: Body) -> Response<Body> {
        if self.st().outgoing.get(send_id).map(|o| o.owner != owner).unwrap_or(true) {
            return err(StatusCode::FORBIDDEN, "not-yours");
        }
        let Some(size) = headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<u64>().ok()) else {
            return err(StatusCode::LENGTH_REQUIRED, "length-required");
        };
        let sent = self.counter(send_id);
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<bytes::Bytes, std::io::Error>>(8);
        let me = self.clone();
        let pump = tokio::spawn(async move {
            let mut stream = body.into_data_stream();
            let mut last = Instant::now();
            while let Some(chunk) = stream.next().await {
                let item = chunk.map_err(std::io::Error::other);
                if let Ok(b) = &item {
                    sent.fetch_add(b.len() as u64, Ordering::Relaxed);
                    if last.elapsed() > Duration::from_millis(300) {
                        last = Instant::now();
                        me.notify();
                    }
                }
                if tx.send(item).await.is_err() {
                    break;
                }
            }
        });
        let r = self.post_file(send_id, pid, file_id, size, None, reqwest::Body::wrap_stream(RxStream(rx))).await;
        pump.abort();
        match r {
            Ok(()) => json_resp(StatusCode::OK, json!({ "ok": true })),
            Err(_) => err(StatusCode::BAD_GATEWAY, "send-failed"),
        }
    }
}

// ---- Room: approved devices sending through this PC (only when the host allows it) ----

impl Room {
    /// What an approved device may see: the nearby devices (names and kind, never addresses) and its own sends.
    pub(super) fn nearby_guest_snapshot(st: &State_, me: &str) -> Value {
        let mut peers: Vec<&Peer> = st.peers.values().filter(|p| p.seen.elapsed() < PEER_TTL).collect();
        peers.sort_by(|a, b| a.alias.to_lowercase().cmp(&b.alias.to_lowercase()));
        let peers: Vec<Value> = peers.iter().map(|p| json!({ "id": p.pid, "name": p.alias, "type": p.device_type, "model": p.model, "secure": p.https })).collect();
        let mut sends: Vec<&Outgoing> = st.outgoing.values().filter(|o| o.owner == me).collect();
        sends.sort_by_key(|o| std::cmp::Reverse(o.at));
        let sends: Vec<Value> = sends
            .iter()
            .map(|o| json!({ "id": o.id, "peer": o.peer_pid, "to": o.peer_alias, "label": o.label, "files": o.files, "doneFiles": o.done_files, "total": o.total, "sent": o.sent.load(Ordering::Relaxed), "state": o.state, "secure": o.secure }))
            .collect();
        json!({ "on": true, "peers": peers, "offers": [], "sends": sends, "guest": true })
    }

    /// The same relay the host's own page uses, for approved devices: no local paths, only their own sends.
    pub(super) async fn guest_nearby(&self, who: &Who, m: &Method, parts: &[&str], headers: &HeaderMap, body: Body) -> Response<Body> {
        if !who.approved || who.host || !self.nearby_on() {
            return err(StatusCode::FORBIDDEN, "forbidden");
        }
        let via = self.st().devices.get(&who.id).map(|d| clean(&d.name, 24)).filter(|n| !n.is_empty()).unwrap_or_else(|| "A phone".into());
        match (m.as_str(), parts) {
            ("POST", ["peers", pid, "offer"]) if wellformed_id(pid) => self.relay_offer(pid, body, &who.id, Some(via)).await,
            ("PUT", ["peers", pid, "upload", send_id, file_id]) if wellformed_id(pid) && wellformed_id(send_id) && wellformed_id(file_id) => self.relay_file(pid, send_id, file_id, &who.id, headers, body).await,
            ("POST", ["peers", pid, "send-text"]) if wellformed_id(pid) => {
                let v = read_json(body, MAX_TEXT + 4096).await.unwrap_or_default();
                let text = v["text"].as_str().unwrap_or("").to_string();
                if text.trim().is_empty() || text.len() > MAX_TEXT {
                    return err(StatusCode::BAD_REQUEST, "bad-text");
                }
                if self.find_peer(pid).is_none() {
                    return err(StatusCode::NOT_FOUND, "peer-gone");
                }
                self.spawn_send_text(pid.to_string(), text, None, who.id.clone(), Some(via));
                json_resp(StatusCode::OK, json!({ "ok": true }))
            }
            ("POST", ["sends", id, "cancel"]) if wellformed_id(id) => {
                if self.cancel_send(id, Some(&who.id)) {
                    json_resp(StatusCode::OK, json!({ "ok": true }))
                } else {
                    err(StatusCode::NOT_FOUND, "gone")
                }
            }
            ("POST", ["sends", id, "pin"]) if wellformed_id(id) => {
                let v = read_json(body, 1024).await.unwrap_or_default();
                let pin = clean(v["pin"].as_str().unwrap_or(""), 16);
                if !pin.is_empty() && self.retry_with_pin(id, pin, Some(&who.id)) {
                    json_resp(StatusCode::OK, json!({ "ok": true }))
                } else {
                    err(StatusCode::NOT_FOUND, "gone")
                }
            }
            _ => err(StatusCode::NOT_FOUND, "unknown"),
        }
    }
}

// ---- Room: host-only routes ------------------------------------------------

const OPEN_OK: &[&str] = &["https://github.com/raj742133", "https://github.com/raj742133/sendit"];

fn open_allowed(u: &str) -> bool {
    OPEN_OK.contains(&u) || (u.starts_with(super::update::PAGE_PREFIX) && !u.contains("..") && u.len() < 200 && u.chars().all(|c| c.is_ascii_alphanumeric() || "/:.-_".contains(c)))
}

impl Room {
    /// A browser's file list offered to a nearby device. The browser then uploads each file through `relay_file`.
    async fn relay_offer(&self, pid: &str, body: Body, owner: &str, via: Option<String>) -> Response<Body> {
        let v = match read_json(body, 1024 * 1024).await {
            Ok(v) => v,
            Err(c) => return err(c, "bad-json"),
        };
        let files: Vec<OutFile> = v["files"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|f| {
                        let name = clean(f["name"].as_str()?, 400);
                        Some(OutFile { id: clean(f["id"].as_str()?, 40), mime: f["type"].as_str().filter(|t| !t.is_empty()).map(|t| clean(t, 100)).unwrap_or_else(|| mime_of(&name)), name, size: f["size"].as_u64()?, preview: None })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if files.iter().any(|f| !wellformed_id(&f.id) || f.name.is_empty()) {
            return err(StatusCode::BAD_REQUEST, "bad-files");
        }
        let label = clean(v["label"].as_str().unwrap_or(""), 80);
        let label = if label.is_empty() { format!("{} files", files.len()) } else { label };
        let pin = v["pin"].as_str().map(|p| clean(p, 16));
        match self.begin_send(pid, files, label, pin, owner.to_string(), via).await {
            Ok(id) => json_resp(StatusCode::OK, json!({ "sendId": id })),
            Err((code, e)) => err(code, e),
        }
    }
}

impl Room {
    pub(super) async fn host_nearby(&self, m: &str, parts: &[&str], _q: &HashMap<String, String>, headers: &HeaderMap, body: Body) -> Response<Body> {
        match (m, parts) {
            ("POST", ["nearby"]) => {
                let v = read_json(body, 1024).await.unwrap_or_default();
                let on = v["on"].as_bool().unwrap_or(true);
                {
                    let mut st = self.st();
                    st.nearby = on;
                    if !on {
                        st.peers.clear();
                    }
                }
                self.save();
                self.notify();
                if on {
                    let me = self.clone();
                    tokio::task::spawn_blocking(move || me.send_announce(true));
                }
                json_resp(StatusCode::OK, json!({ "on": on }))
            }
            ("POST", ["sends", id, "cancel"]) if wellformed_id(id) => {
                if self.cancel_send(id, None) {
                    json_resp(StatusCode::OK, json!({ "ok": true }))
                } else {
                    err(StatusCode::NOT_FOUND, "gone")
                }
            }
            ("POST", ["sends", id, action]) if wellformed_id(id) && matches!(*action, "pause" | "resume") => {
                if self.pause_send(id, *action == "pause") {
                    json_resp(StatusCode::OK, json!({ "ok": true }))
                } else {
                    err(StatusCode::CONFLICT, "cannot")
                }
            }
            // The same files to several nearby devices: pick (or take) the files once, offer them to each device.
            ("POST", ["send-many"]) => {
                let v = read_json(body, 256 * 1024).await.unwrap_or_default();
                let mut pids: Vec<String> = v["peers"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().filter(|p| wellformed_id(p)).map(String::from)).take(16).collect()).unwrap_or_default();
                pids.sort();
                pids.dedup();
                pids.retain(|p| self.find_peer(p).is_some());
                if pids.is_empty() {
                    return err(StatusCode::NOT_FOUND, "peer-gone");
                }
                let mut paths: Vec<PathBuf> = v["paths"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(PathBuf::from)).take(200).collect()).unwrap_or_default();
                if paths.is_empty() {
                    let Some(f) = self.0.hooks.pick.clone() else { return err(StatusCode::NOT_IMPLEMENTED, "unsupported") };
                    paths = f(if v["kind"] == "folder" { PickKind::Folder } else { PickKind::Files }).await;
                    if paths.is_empty() {
                        return json_resp(StatusCode::OK, json!({ "count": 0, "devices": 0 }));
                    }
                }
                let (mut count, mut devices) = (0, 0);
                for pid in &pids {
                    if let Ok(n) = self.send_paths(pid, paths.clone()).await {
                        count = n;
                        devices += 1;
                    }
                }
                if devices == 0 {
                    return err(StatusCode::BAD_REQUEST, "nothing-to-send");
                }
                json_resp(StatusCode::OK, json!({ "count": count, "devices": devices }))
            }
            ("POST", ["peers", pid, "send-text"]) if wellformed_id(pid) => {
                let v = read_json(body, MAX_TEXT + 4096).await.unwrap_or_default();
                let text = v["text"].as_str().unwrap_or("").to_string();
                if text.trim().is_empty() || text.len() > MAX_TEXT {
                    return err(StatusCode::BAD_REQUEST, "bad-text");
                }
                if self.find_peer(pid).is_none() {
                    return err(StatusCode::NOT_FOUND, "peer-gone");
                }
                self.spawn_send_text(pid.to_string(), text, None, HOST_ID.to_string(), None);
                json_resp(StatusCode::OK, json!({ "ok": true }))
            }
            ("GET" | "DELETE", ["history"]) | ("POST", ["history", _, "reveal" | "open"]) => match self.host_history(m, parts, _q).await {
                Some(r) => r,
                None => err(StatusCode::NOT_FOUND, "unknown"),
            },
            ("POST", ["history", id, "resend"]) if wellformed_id(id) => {
                let v = read_json(body, 1024).await.unwrap_or_default();
                let pid = v["peer"].as_str().unwrap_or("").to_string();
                if !wellformed_id(&pid) {
                    return err(StatusCode::BAD_REQUEST, "bad-peer");
                }
                self.history_resend(id, &pid).await
            }
            ("POST", ["watch"]) => self.host_watch(body).await,
            ("POST", ["notify"]) => self.host_notify(body).await,
            ("POST", ["notify", "test"]) => self.notify_test(),
            ("POST", ["peers", pid, "trust"]) if wellformed_id(pid) => {
                let v = read_json(body, 256).await.unwrap_or_default();
                let on = v["on"].as_bool().unwrap_or(true);
                let Some(pk) = self.find_peer(pid).map(|p| (p.pk, p.alias, p.https)) else { return err(StatusCode::NOT_FOUND, "peer-gone") };
                if pk.0.is_empty() || !pk.2 {
                    return err(StatusCode::CONFLICT, "not-sendit");
                }
                self.set_trust(&pk.0, &pk.1, on);
                json_resp(StatusCode::OK, json!({ "trusted": on }))
            }
            ("POST", ["trust", "forget"]) => {
                let v = read_json(body, 512).await.unwrap_or_default();
                let pk = v["pk"].as_str().unwrap_or("").to_string();
                self.set_trust(&pk, "", false);
                json_resp(StatusCode::OK, json!({ "ok": true }))
            }
            ("POST", ["peers", pid, "send-clipboard"]) if wellformed_id(pid) => {
                if self.find_peer(pid).is_none() {
                    return err(StatusCode::NOT_FOUND, "peer-gone");
                }
                let Some(text) = tokio::task::spawn_blocking(util::clipboard_text).await.ok().flatten() else {
                    return err(StatusCode::CONFLICT, "clipboard-empty");
                };
                if text.len() > MAX_TEXT {
                    return err(StatusCode::BAD_REQUEST, "bad-text");
                }
                self.spawn_send_text(pid.to_string(), text, None, HOST_ID.to_string(), None);
                json_resp(StatusCode::OK, json!({ "ok": true }))
            }
            ("POST", ["sends", id, "pin"]) if wellformed_id(id) => {
                let v = read_json(body, 1024).await.unwrap_or_default();
                let pin = clean(v["pin"].as_str().unwrap_or(""), 16);
                if !pin.is_empty() && self.retry_with_pin(id, pin, None) {
                    json_resp(StatusCode::OK, json!({ "ok": true }))
                } else {
                    err(StatusCode::NOT_FOUND, "gone")
                }
            }
            ("POST", ["context-menu"]) => {
                let v = read_json(body, 256).await.unwrap_or_default();
                if self.0.hooks.pick.is_none() || !util::shell_menu::available() {
                    return err(StatusCode::NOT_IMPLEMENTED, "unsupported");
                }
                let on = v["on"].as_bool().unwrap_or(false);
                let ok = tokio::task::spawn_blocking(move || util::shell_menu::set(on)).await.unwrap_or(false);
                self.notify();
                if ok {
                    json_resp(StatusCode::OK, json!({ "on": on }))
                } else {
                    err(StatusCode::INTERNAL_SERVER_ERROR, "failed")
                }
            }
            ("POST", ["share-nearby"]) => {
                let v = read_json(body, 256).await.unwrap_or_default();
                let on = v["on"].as_bool().unwrap_or(false);
                self.st().share_nearby = on;
                self.save();
                self.notify();
                json_resp(StatusCode::OK, json!({ "on": on }))
            }
            ("POST", ["pin"]) => {
                let v = read_json(body, 1024).await.unwrap_or_default();
                let pin = clean(v["pin"].as_str().unwrap_or(""), 16);
                if !pin.chars().all(|c| c.is_ascii_alphanumeric()) {
                    return err(StatusCode::BAD_REQUEST, "bad-pin");
                }
                self.st().pin = pin.clone();
                self.save();
                self.notify();
                json_resp(StatusCode::OK, json!({ "pin": pin }))
            }
            ("POST", ["offers", id, action]) if wellformed_id(id) && matches!(*action, "accept" | "decline") => {
                let tx = {
                    let mut st = self.st();
                    match st.offers.get_mut(*id) {
                        Some(o) => {
                            o.accepted = *action == "accept";
                            o.decide.take()
                        }
                        None => None,
                    }
                };
                match tx {
                    Some(tx) => {
                        let _ = tx.send(*action == "accept");
                        if *action == "decline" {
                            self.st().offers.remove(*id);
                        }
                        self.notify();
                        json_resp(StatusCode::OK, json!({ "ok": true }))
                    }
                    None => err(StatusCode::NOT_FOUND, "gone"),
                }
            }
            ("POST", ["peers", pid, "offer"]) if wellformed_id(pid) => self.relay_offer(pid, body, HOST_ID, None).await,
            ("PUT", ["peers", pid, "upload", send_id, file_id]) if wellformed_id(pid) && wellformed_id(send_id) && wellformed_id(file_id) => self.relay_file(pid, send_id, file_id, HOST_ID, headers, body).await,
            ("POST", ["peers", pid, "pick"]) if wellformed_id(pid) => {
                let Some(f) = self.0.hooks.pick.clone() else { return err(StatusCode::NOT_IMPLEMENTED, "unsupported") };
                let v = read_json(body, 1024).await.unwrap_or_default();
                let kind = if v["kind"] == "folder" { PickKind::Folder } else { PickKind::Files };
                let paths = f(kind).await;
                if paths.is_empty() {
                    return json_resp(StatusCode::OK, json!({ "count": 0 }));
                }
                match self.send_paths(pid, paths).await {
                    Ok(n) => json_resp(StatusCode::OK, json!({ "count": n })),
                    Err((code, e)) => err(code, e),
                }
            }
            ("POST", ["peers", pid, "send-paths"]) if wellformed_id(pid) => {
                let v = read_json(body, 256 * 1024).await.unwrap_or_default();
                let paths: Vec<PathBuf> = v["paths"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(PathBuf::from)).take(200).collect()).unwrap_or_default();
                match self.send_paths(pid, paths).await {
                    Ok(n) => json_resp(StatusCode::OK, json!({ "count": n })),
                    Err((code, e)) => err(code, e),
                }
            }
            ("POST", ["add-paths"]) => {
                let v = read_json(body, 256 * 1024).await.unwrap_or_default();
                let paths: Vec<PathBuf> = v["paths"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(PathBuf::from)).take(200).collect()).unwrap_or_default();
                let n = if paths.is_empty() { 0 } else { self.add_local_paths(paths).await };
                json_resp(StatusCode::OK, json!({ "added": n }))
            }
            ("POST", ["open-url"]) => {
                let v = read_json(body, 1024).await.unwrap_or_default();
                match v["url"].as_str() {
                    Some(u) if open_allowed(u) => {
                        util::open_url(u);
                        json_resp(StatusCode::OK, json!({ "ok": true }))
                    }
                    _ => err(StatusCode::BAD_REQUEST, "not-allowed"),
                }
            }
            ("POST", ["update", rest @ ..]) => self.host_update("POST", rest).await,
            _ => err(StatusCode::NOT_FOUND, "unknown"),
        }
    }
}
