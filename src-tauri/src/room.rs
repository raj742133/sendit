//! One SendIt room: an HTTP server on the LAN guarded by a secret path token,
//! a per-device cookie and host approval for every new device.
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, Request, Response, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use futures_util::future::BoxFuture;
use futures_util::StreamExt;
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::{broadcast, oneshot};
use tokio_util::io::ReaderStream;

use crate::util::{self, content_disposition, lan_addresses, safe_rel_path, safe_segment, unique_name};
use crate::zip::{write_zip, zip_fits, Entry};

mod history;
mod prefs;
pub use prefs::NotifyMode;
mod nearby;
mod tls;
mod trust;
mod update;
mod watch;
use nearby::{Offer, Outgoing, Peer};
use update::Update;

pub const DEFAULT_PORT: u16 = 47821;
const MAX_TEXT: usize = 256 * 1024;
const MAX_ITEMS: usize = 400;
const MAX_PENDING: usize = 8;
pub const HOST_ID: &str = "host";

#[derive(RustEmbed)]
#[folder = "../web"]
struct Web;

// ---- public types ---------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PickKind {
    Files,
    Folder,
}

#[derive(Clone, Debug)]
pub enum RoomEvent {
    JoinRequest { name: String },
    Item { from: String, from_name: String, kind: String, name: String },
    /// The person asked for a test notification.
    Test,
    /// A nearby device wants to send files and is waiting for the host to accept.
    Offer { from_name: String, files: usize, bytes: u64 },
    Rotated,
    /// An update was installed; the app should exit so the new version can start.
    Quit,
}

pub type PickFn = Arc<dyn Fn(PickKind) -> BoxFuture<'static, Vec<PathBuf>> + Send + Sync>;
pub type ChooseFolderFn = Arc<dyn Fn(PathBuf) -> BoxFuture<'static, Option<PathBuf>> + Send + Sync>;
pub type EventFn = Arc<dyn Fn(RoomEvent) + Send + Sync>;

/// Optional desktop integrations. The headless CLI leaves `pick` and `choose_folder` empty.
#[derive(Clone, Default)]
pub struct Hooks {
    pub pick: Option<PickFn>,
    pub choose_folder: Option<ChooseFolderFn>,
    pub on_event: Option<EventFn>,
}

pub struct RoomOptions {
    pub config_dir: PathBuf,
    pub receive_dir: PathBuf,
    pub host_name: String,
    pub hooks: Hooks,
    pub port: Option<u16>,
}

#[derive(Clone, Debug, Serialize)]
pub struct LinkInfo {
    pub ip: String,
    pub name: String,
    pub url: String,
}

#[derive(Clone, Debug)]
pub struct Info {
    pub port: u16,
    pub links: Vec<LinkInfo>,
    pub host_url: String,
    pub receive_dir: PathBuf,
    pub host_name: String,
}

// ---- state ----------------------------------------------------------------

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Config {
    #[serde(default)]
    token: String,
    #[serde(default)]
    port: u16,
    #[serde(default)]
    receive_dir: Option<PathBuf>,
    #[serde(default)]
    devices: Vec<SavedDevice>,
    #[serde(default)]
    device_id: String,
    #[serde(default)]
    nearby: Option<bool>,
    /// An update version the person chose to skip. A newer one is offered again.
    #[serde(default)]
    skip_version: String,
    /// Optional code a sender must type before this device shows an incoming offer.
    #[serde(default)]
    pin: String,
    /// Let approved phones and laptops on the private link see nearby devices and send to them through this PC.
    #[serde(default)]
    share_nearby: bool,
    #[serde(default)]
    watch: Option<watch::WatchCfg>,
    #[serde(default)]
    trusted: Vec<trust::Trusted>,
    #[serde(default)]
    notify: prefs::NotifyPrefs,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct SavedDevice {
    id: String,
    name: String,
    secret_hash: String,
}

struct Device {
    id: String,
    name: String,
    secret_hash: String,
    approved: bool,
    host: bool,
    sse: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Store {
    Received,
    Outgoing,
    Ref,
}

#[derive(Clone)]
struct Item {
    id: String,
    kind: &'static str, // "file" | "text"
    name: String,
    rel: String,
    size: u64,
    from: String,
    from_name: String,
    at: u64,
    batch: String,
    downloads: u32,
    text: Option<String>,
    path: Option<PathBuf>,
    store: Store,
}

struct Arriving {
    from: String,
    from_name: String,
    name: String,
    size: u64,
    got: Arc<AtomicU64>,
}

struct State_ {
    token: String,
    port: u16,
    receive_dir: PathBuf,
    host_key: String,
    epoch: u64,
    devices: HashMap<String, Device>,
    items: Vec<Item>,
    arriving: HashMap<String, Arriving>,
    batch_roots: HashMap<String, String>,
    reserved: HashSet<PathBuf>,
    hits: HashMap<IpAddr, Vec<Instant>>,
    // nearby devices (LocalSend v2 compatible)
    device_id: String,
    tls_port: u16,
    clients: HashMap<String, reqwest::Client>,
    nearby: bool,
    peers: HashMap<String, Peer>,
    offers: HashMap<String, Offer>,
    outgoing: HashMap<String, Outgoing>,
    offer_hits: HashMap<IpAddr, Vec<Instant>>,
    update: Update,
    skip_version: String,
    pin: String,
    pin_hits: HashMap<IpAddr, Vec<Instant>>,
    pin_wait: HashMap<String, nearby::PinWait>,
    /// Resumable uploads currently being written, so two requests never append to one partial file.
    resuming: HashSet<String>,
    share_nearby: bool,
    watch: Option<watch::WatchCfg>,
    trusted: Vec<trust::Trusted>,
    auth_seen: HashMap<String, Instant>,
    my_code: String,
    notify: prefs::NotifyPrefs,
}

struct Inner {
    config_dir: PathBuf,
    outgoing_dir: PathBuf,
    host_name: String,
    hooks: Hooks,
    state: Mutex<State_>,
    tx: broadcast::Sender<()>,
    shutdown: Mutex<Option<(oneshot::Sender<()>, tokio::task::JoinHandle<()>)>>,
    tls_shutdown: Mutex<Option<(oneshot::Sender<()>, tokio::task::JoinHandle<()>)>>,
    identity: Option<tls::Identity>,
    http: reqwest::Client,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    history: Mutex<Vec<history::Entry>>,
    pair: ed25519_dalek::SigningKey,
}

#[derive(Clone)]
pub struct Room(Arc<Inner>);

// ---- small helpers --------------------------------------------------------

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn rand_b64(n: usize) -> String {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).expect("system random source");
    URL_SAFE_NO_PAD.encode(buf)
}

fn rand_hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).expect("system random source");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha(s: &str) -> String {
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn safe_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.as_bytes().ct_eq(b.as_bytes()).into()
}

fn json_resp(code: StatusCode, v: Value) -> Response<Body> {
    let s = v.to_string();
    Response::builder()
        .status(code)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
        .body(Body::from(s))
        .unwrap()
}

fn err(code: StatusCode, e: &str) -> Response<Body> {
    json_resp(code, json!({ "error": e }))
}

fn not_found() -> Response<Body> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from("Not found"))
        .unwrap()
}

/// Only IP literals and "localhost" are valid Host values. Blocks DNS rebinding.
fn host_ok(h: &HeaderMap) -> bool {
    let Some(host) = h.get(header::HOST).and_then(|v| v.to_str().ok()) else { return false };
    let (name, port) = if let Some(rest) = host.strip_prefix('[') {
        match rest.split_once(']') {
            Some((n, p)) => (format!("[{n}]"), p.strip_prefix(':').unwrap_or("")),
            None => return false,
        }
    } else {
        match host.rsplit_once(':') {
            Some((n, p)) => (n.to_string(), p),
            None => (host.to_string(), ""),
        }
    };
    if !port.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    lower == "localhost"
        || name.parse::<Ipv4Addr>().is_ok()
        || (name.starts_with('[') && name.ends_with(']') && name[1..name.len() - 1].parse::<Ipv6Addr>().is_ok())
}

fn same_origin(h: &HeaderMap) -> bool {
    let Some(o) = h.get(header::ORIGIN) else { return true };
    let Ok(o) = o.to_str() else { return false };
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    o.split_once("://").map(|(_, rest)| rest.trim_end_matches('/') == host).unwrap_or(false)
}

fn cookie_sid(h: &HeaderMap) -> Option<String> {
    let raw = h.get(header::COOKIE)?.to_str().ok()?;
    raw.split(';').find_map(|p| p.trim().strip_prefix("sid=").map(|v| v.to_string()))
}

fn query_map(q: Option<&str>) -> HashMap<String, String> {
    form_urlencoded::parse(q.unwrap_or("").as_bytes()).map(|(k, v)| (k.into_owned(), v.into_owned())).collect()
}

fn wellformed_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 40 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Undoes an upload's bookkeeping however its request ends, including being dropped mid-way.
struct UploadGuard {
    room: Room,
    up_id: String,
    target: PathBuf,
    rkey: Option<String>,
}

impl Drop for UploadGuard {
    fn drop(&mut self) {
        let mut st = self.room.st();
        st.arriving.remove(&self.up_id);
        st.reserved.remove(&self.target);
        if let Some(k) = &self.rkey {
            st.resuming.remove(k);
        }
    }
}

/// A resumable upload carries its own id, where it starts and how big the whole file is.
struct Resume {
    uid: String,
    offset: u64,
    total: u64,
}

/// Half-finished resumable uploads nobody came back to are removed after a day.
async fn sweep_stale_partials(dir: &Path) {
    let Ok(mut rd) = tokio::fs::read_dir(dir).await else { return };
    while let Ok(Some(e)) = rd.next_entry().await {
        let name = e.file_name().to_string_lossy().to_string();
        if !(name.starts_with(".sendit-resume-") && name.ends_with(".part")) {
            continue;
        }
        let old = e.metadata().await.ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).map(|a| a > Duration::from_secs(24 * 3600)).unwrap_or(false);
        if old {
            let _ = tokio::fs::remove_file(e.path()).await;
        }
    }
}

fn wellformed_uid(s: &str) -> bool {
    (8..=64).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Where the bytes of a resumable upload wait until the file is complete.
fn resume_path(base_dir: &Path, from: &str, uid: &str) -> PathBuf {
    base_dir.join(format!(".sendit-resume-{}.part", &sha(&format!("{from}|{uid}"))[..24]))
}

async fn read_json(body: Body, limit: usize) -> Result<Value, StatusCode> {
    let bytes = axum::body::to_bytes(body, limit).await.map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    if bytes.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&bytes).map_err(|_| StatusCode::BAD_REQUEST)
}

/// Authenticated caller.
#[derive(Clone)]
struct Who {
    id: String,
    host: bool,
    approved: bool,
}

struct SseGuard {
    room: Room,
    id: String,
}
impl Drop for SseGuard {
    fn drop(&mut self) {
        if let Some(d) = self.room.st().devices.get_mut(&self.id) {
            d.sse = d.sse.saturating_sub(1);
        }
        self.room.notify();
    }
}

impl Room {
    pub fn new(o: RoomOptions) -> std::io::Result<Room> {
        std::fs::create_dir_all(&o.config_dir)?;
        let hist = history::load(&o.config_dir);
        let pair = trust::load_key(&o.config_dir);
        let my_code = trust::code_of(&URL_SAFE_NO_PAD.encode(pair.verifying_key().as_bytes()));
        let outgoing = o.config_dir.join("outgoing");
        std::fs::create_dir_all(&outgoing)?;
        let cfg_path = o.config_dir.join("config.json");
        let mut cfg: Config = std::fs::read_to_string(&cfg_path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        if cfg.token.is_empty() {
            cfg.token = rand_b64(16);
        }
        if let Some(p) = o.port {
            cfg.port = p;
        }
        if cfg.port == 0 {
            cfg.port = DEFAULT_PORT;
        }
        if cfg.device_id.is_empty() {
            cfg.device_id = rand_hex(16);
        }
        let receive_dir = cfg.receive_dir.clone().unwrap_or(o.receive_dir);
        let _ = tls::provider().as_ref().clone().install_default();
        let identity = tls::load_or_create(&o.config_dir);

        let mut devices = HashMap::new();
        for d in &cfg.devices {
            devices.insert(d.id.clone(), Device { id: d.id.clone(), name: d.name.clone(), secret_hash: d.secret_hash.clone(), approved: true, host: false, sse: 0 });
        }
        devices.insert(HOST_ID.into(), Device { id: HOST_ID.into(), name: o.host_name.clone(), secret_hash: String::new(), approved: true, host: true, sse: 0 });

        let (tx, _) = broadcast::channel(32);
        let room = Room(Arc::new(Inner {
            config_dir: o.config_dir,
            outgoing_dir: outgoing,
            host_name: o.host_name,
            hooks: o.hooks,
            state: Mutex::new(State_ {
                token: cfg.token,
                port: cfg.port,
                receive_dir,
                host_key: rand_b64(24),
                epoch: 0,
                devices,
                items: Vec::new(),
                arriving: HashMap::new(),
                batch_roots: HashMap::new(),
                reserved: HashSet::new(),
                hits: HashMap::new(),
                device_id: identity.as_ref().map(|i| i.fingerprint.clone()).unwrap_or(cfg.device_id),
                tls_port: 0,
                clients: HashMap::new(),
                nearby: cfg.nearby.unwrap_or(true),
                peers: HashMap::new(),
                offers: HashMap::new(),
                outgoing: HashMap::new(),
                offer_hits: HashMap::new(),
                update: Update::default(),
                skip_version: cfg.skip_version,
                pin: cfg.pin,
                pin_hits: HashMap::new(),
                pin_wait: HashMap::new(),
                resuming: HashSet::new(),
                share_nearby: cfg.share_nearby,
                watch: cfg.watch,
                trusted: cfg.trusted,
                auth_seen: HashMap::new(),
                my_code,
                notify: cfg.notify,
            }),
            tx,
            shutdown: Mutex::new(None),
            tls_shutdown: Mutex::new(None),
            identity,
            // LAN peers use self-signed certificates (that is how LocalSend works), so certificates are not checked for them.
            http: reqwest::Client::builder().use_native_tls().danger_accept_invalid_certs(true).connect_timeout(Duration::from_secs(5)).build().map_err(std::io::Error::other)?,
            tasks: Mutex::new(Vec::new()),
            history: Mutex::new(hist),
            pair,
        }));
        room.save();
        Ok(room)
    }

    fn st(&self) -> MutexGuard<'_, State_> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn notify(&self) {
        let _ = self.0.tx.send(());
    }

    fn emit(&self, e: RoomEvent) {
        if let Some(f) = &self.0.hooks.on_event {
            f(e);
        }
    }

    fn save(&self) {
        let cfg = {
            let st = self.st();
            Config {
                token: st.token.clone(),
                port: st.port,
                receive_dir: Some(st.receive_dir.clone()),
                devices: st
                    .devices
                    .values()
                    .filter(|d| !d.host && d.approved)
                    .map(|d| SavedDevice { id: d.id.clone(), name: d.name.clone(), secret_hash: d.secret_hash.clone() })
                    .collect(),
                device_id: st.device_id.clone(),
                nearby: Some(st.nearby),
                skip_version: st.skip_version.clone(),
                pin: st.pin.clone(),
                share_nearby: st.share_nearby,
                watch: st.watch.clone(),
                trusted: st.trusted.clone(),
                notify: st.notify.clone(),
            }
        };
        if let Ok(s) = serde_json::to_string_pretty(&cfg) {
            let _ = std::fs::write(self.0.config_dir.join("config.json"), s);
        }
    }

    pub fn receive_dir(&self) -> PathBuf {
        self.st().receive_dir.clone()
    }

    pub fn info(&self) -> Info {
        let st = self.st();
        let links = lan_addresses()
            .into_iter()
            .map(|a| LinkInfo { url: format!("http://{}:{}/r/{}/", a.ip, st.port, st.token), ip: a.ip, name: a.name })
            .collect();
        Info {
            port: st.port,
            links,
            host_url: format!("http://127.0.0.1:{}/r/{}/?hk={}", st.port, st.token, st.host_key),
            receive_dir: st.receive_dir.clone(),
            host_name: self.0.host_name.clone(),
        }
    }

    // ---- lifecycle --------------------------------------------------------

    pub async fn start(&self) -> std::io::Result<Info> {
        let start_port = self.st().port;
        let mut listener = None;
        for p in start_port..start_port.saturating_add(25) {
            if let Ok(l) = tokio::net::TcpListener::bind(("0.0.0.0", p)).await {
                listener = Some(l);
                break;
            }
        }
        let listener = match listener {
            Some(l) => l,
            None => tokio::net::TcpListener::bind(("0.0.0.0", 0)).await?,
        };
        self.st().port = listener.local_addr()?.port();
        self.save();

        let app = axum::Router::new().fallback(handle).with_state(self.clone());
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
                .with_graceful_shutdown(async {
                    let _ = stop_rx.await;
                })
                .await;
        });
        *self.0.shutdown.lock().unwrap() = Some((stop_tx, handle));
        self.start_tls().await;
        self.start_nearby();
        self.start_update_checks();
        Ok(self.info())
    }

    /// The encrypted twin of the server: same routes, on its own port, with this install's certificate.
    async fn start_tls(&self) {
        let Some(cfg) = self.0.identity.as_ref().and_then(tls::server_config) else { return };
        let Ok(tcp) = tokio::net::TcpListener::bind(("0.0.0.0", 0)).await else { return };
        let Ok(l) = tls::TlsListener::new(tcp, cfg) else { return };
        let Ok(addr) = axum::serve::Listener::local_addr(&l) else { return };
        self.st().tls_port = addr.port();
        let app = axum::Router::new().fallback(handle_tls).with_state(self.clone());
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let h = tokio::spawn(async move {
            let _ = axum::serve(l, app.into_make_service_with_connect_info::<tls::RemoteAddr>())
                .with_graceful_shutdown(async {
                    let _ = stop_rx.await;
                })
                .await;
        });
        *self.0.tls_shutdown.lock().unwrap() = Some((stop_tx, h));
    }

    pub async fn stop(&self) {
        self.stop_nearby();
        if let Some((tx, handle)) = self.0.tls_shutdown.lock().unwrap().take() {
            let _ = tx.send(());
            handle.abort();
        }
        self.st().tls_port = 0;
        let taken = self.0.shutdown.lock().unwrap().take();
        if let Some((tx, handle)) = taken {
            let _ = tx.send(());
            self.st().epoch += 1;
            self.notify();
            if tokio::time::timeout(Duration::from_secs(1), &mut { handle }).await.is_err() { /* SSE streams: let the runtime drop them */ }
        }
        self.save();
    }

    /// New secret link: old link and every approved device stop working.
    pub fn rotate(&self) -> Info {
        {
            let mut st = self.st();
            st.token = rand_b64(16);
            st.host_key = rand_b64(24);
            st.epoch += 1;
            st.devices.retain(|id, _| id == HOST_ID);
            st.items.retain(|i| i.from == HOST_ID);
        }
        self.save();
        self.notify();
        self.emit(RoomEvent::Rotated);
        self.info()
    }

    // ---- snapshot / presence ---------------------------------------------

    fn dev_name(st: &State_, id: &str, fallback: &str) -> String {
        st.devices.get(id).map(|d| d.name.clone()).unwrap_or_else(|| fallback.to_string())
    }

    fn public_item(st: &State_, i: &Item) -> Value {
        json!({
            "id": i.id, "kind": i.kind, "name": i.name, "rel": i.rel, "size": i.size, "from": i.from,
            "fromName": Self::dev_name(st, &i.from, &i.from_name), "at": i.at, "batch": i.batch,
            "downloads": i.downloads, "text": i.text,
        })
    }

    fn snapshot(&self, id: &str) -> Option<Value> {
        let st = self.st();
        let d = st.devices.get(id)?;
        let me = json!({ "id": d.id, "name": d.name, "host": d.host, "status": if d.approved { "approved" } else { "pending" } });
        if !d.approved {
            return Some(json!({ "me": me, "hostName": self.0.host_name }));
        }
        let mut devices: Vec<&Device> = st.devices.values().filter(|x| x.approved || d.host).collect();
        devices.sort_by(|a, b| b.host.cmp(&a.host).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        let devices: Vec<Value> = devices
            .iter()
            .map(|x| json!({ "id": x.id, "name": x.name, "host": x.host, "approved": x.approved, "online": x.host || x.sse > 0 }))
            .collect();
        // Files that came from nearby devices are for the host only.
        let items: Vec<Value> = st.items.iter().filter(|i| d.host || !i.from.starts_with("peer:")).map(|i| Self::public_item(&st, i)).collect();
        let arriving: Vec<Value> = st
            .arriving
            .iter()
            .map(|(k, a)| json!({ "id": k, "from": a.from, "fromName": Self::dev_name(&st, &a.from, &a.from_name), "name": a.name, "size": a.size, "got": a.got.load(Ordering::Relaxed) }))
            .collect();
        let mut snap = json!({ "me": me, "hostName": self.0.host_name, "devices": devices, "items": items, "arriving": arriving });
        if d.host {
            snap["host"] = json!({ "receiveDir": st.receive_dir, "native": self.0.hooks.pick.is_some() || (cfg!(debug_assertions) && std::env::var_os("SENDIT_TEST_NATIVE").is_some()), "canChooseFolder": self.0.hooks.choose_folder.is_some() });
            snap["nearby"] = Self::nearby_snapshot(&st);
            snap["update"] = self.update_snapshot(&st);
            snap["nearby"]["share"] = json!(st.share_nearby);
            snap["notify"] = Self::notify_snapshot(&st);
            snap["shell"] = json!({ "can": self.0.hooks.pick.is_some() && util::shell_menu::available(), "on": self.0.hooks.pick.is_some() && util::shell_menu::enabled() });
        } else if d.approved && st.share_nearby && st.nearby {
            snap["nearby"] = Self::nearby_guest_snapshot(&st, &d.id);
        }
        Some(snap)
    }

    fn who(&self, h: &HeaderMap) -> Option<Who> {
        let raw = cookie_sid(h)?;
        let (id, secret) = raw.split_once('.')?;
        let st = self.st();
        let d = st.devices.get(id)?;
        let ok = if d.host { safe_eq(&sha(secret), &sha(&st.host_key)) } else { safe_eq(&sha(secret), &d.secret_hash) };
        ok.then(|| Who { id: d.id.clone(), host: d.host, approved: d.approved })
    }

    fn add_item(&self, item: Item) {
        {
            let mut st = self.st();
            st.items.insert(0, item.clone());
            st.items.truncate(MAX_ITEMS);
        }
        // Things that arrive from nearby devices are logged where they are received; phones on the link are logged here.
        if item.from != HOST_ID && !item.from.starts_with("peer:") {
            let (name, size) = match item.kind {
                "text" => (item.text.as_deref().unwrap_or("").trim().lines().next().unwrap_or("").chars().take(80).collect::<String>(), item.text.as_deref().map(|t| t.len() as u64).unwrap_or(0)),
                _ => (item.name.clone(), item.size),
            };
            self.push_history("received", item.kind, &name, size, &item.from_name, item.path.as_deref());
        }
        self.emit(RoomEvent::Item { from: item.from.clone(), from_name: item.from_name.clone(), kind: item.kind.into(), name: item.name.clone() });
        self.notify();
    }

    /// Host window: offer files and folders already on this PC without copying them.
    pub async fn add_local_paths(&self, paths: Vec<PathBuf>) -> usize {
        let batch_seed = rand_b64(6);
        let host_name = self.0.host_name.clone();
        let found = tokio::task::spawn_blocking(move || {
            fn walk(abs: &Path, rel: Vec<String>, out: &mut Vec<(PathBuf, Vec<String>, u64, bool)>, single: bool) {
                let Ok(md) = std::fs::metadata(abs) else { return };
                if md.is_dir() {
                    let Ok(rd) = std::fs::read_dir(abs) else { return };
                    for e in rd.flatten() {
                        let mut r = rel.clone();
                        r.push(e.file_name().to_string_lossy().into_owned());
                        walk(&e.path(), r, out, false);
                    }
                } else if md.is_file() {
                    out.push((abs.to_path_buf(), rel, md.len(), single));
                }
            }
            let mut out = Vec::new();
            for p in &paths {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if name.is_empty() {
                    continue;
                }
                walk(p, vec![name], &mut out, true);
            }
            out
        })
        .await
        .unwrap_or_default();

        let n = found.len();
        {
            let mut st = self.st();
            for (i, (abs, rel, size, single)) in found.into_iter().enumerate() {
                // Every top-level file or folder gets its own batch.
                let batch = if single { format!("{batch_seed}{i}") } else { format!("{batch_seed}-{}", rel[0]) };
                let batch: String = batch.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(24).collect();
                st.items.insert(
                    0,
                    Item {
                        id: rand_b64(9),
                        kind: "file",
                        name: rel.last().cloned().unwrap_or_default(),
                        rel: if single { String::new() } else { rel.join("/") },
                        size,
                        from: HOST_ID.into(),
                        from_name: host_name.clone(),
                        at: now_ms(),
                        batch,
                        downloads: 0,
                        text: None,
                        path: Some(abs),
                        store: Store::Ref,
                    },
                );
            }
            st.items.truncate(MAX_ITEMS);
        }
        self.notify();
        n
    }
}

// ---- HTTP entry point -----------------------------------------------------

async fn handle_tls(State(room): State<Room>, ConnectInfo(addr): ConnectInfo<tls::RemoteAddr>, mut req: Request<Body>) -> Response<Body> {
    req.extensions_mut().insert(tls::ViaTls);
    handle(State(room), ConnectInfo(addr.0), req).await
}

async fn handle(State(room): State<Room>, ConnectInfo(addr): ConnectInfo<SocketAddr>, req: Request<Body>) -> Response<Body> {
    if !host_ok(req.headers()) {
        return not_found();
    }
    let path = req.uri().path().to_string();

    if let Some(rel) = path.strip_prefix("/s/") {
        return static_file(rel, false);
    }
    if path == "/favicon.png" {
        return static_file("favicon.png", false);
    }

    if let Some(route) = path.strip_prefix("/api/localsend/v2/") {
        let route = route.trim_end_matches('/').to_string();
        return room.localsend(addr, req, &route).await;
    }

    let Some(rest) = path.strip_prefix("/r/") else { return not_found() };
    let (tok, route) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    {
        let st = room.st();
        if !safe_eq(tok, &st.token) {
            return not_found();
        }
    }

    if route == "/" {
        if req.method() != Method::GET && req.method() != Method::HEAD {
            return not_found();
        }
        return static_file("index.html", true);
    }
    if route == "/manifest.webmanifest" {
        if req.method() != Method::GET && req.method() != Method::HEAD {
            return not_found();
        }
        // start_url "./" resolves to this private link, so the home-screen icon opens the same room.
        let m = r##"{"name":"SendIt","short_name":"SendIt","start_url":"./","scope":"./","display":"standalone","background_color":"#f4f1ea","theme_color":"#2a3099","icons":[{"src":"/s/icon.png","sizes":"512x512","type":"image/png","purpose":"any"}]}"##;
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/manifest+json")
            .header(header::CACHE_CONTROL, "no-store")
            .header("x-content-type-options", "nosniff")
            .body(Body::from(m))
            .unwrap_or_else(|_| not_found());
    }
    let Some(api) = route.strip_prefix("/api/") else { return not_found() };

    let method = req.method().clone();
    if method != Method::GET && method != Method::HEAD {
        let hdr_ok = req.headers().get("x-sendit").map(|v| v == "1").unwrap_or(false);
        if !same_origin(req.headers()) || !hdr_ok {
            return err(StatusCode::FORBIDDEN, "forbidden");
        }
    }
    let api = api.to_string();
    room.api(addr, req, &api).await
}

fn static_file(rel: &str, is_index: bool) -> Response<Body> {
    if rel.contains("..") || rel.contains('\\') || rel.starts_with('/') {
        return not_found();
    }
    let Some(file) = Web::get(rel) else { return not_found() };
    let mime = mime_guess::from_path(rel).first_or_octet_stream();
    let mut b = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, if mime.type_() == "text" || mime.essence_str() == "application/javascript" { format!("{mime}; charset=utf-8") } else { mime.to_string() })
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "no-referrer");
    if is_index {
        b = b.header(header::CACHE_CONTROL, "no-store").header(
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        );
    } else if rel.ends_with(".woff2") {
        b = b.header(header::CACHE_CONTROL, "public, max-age=86400");
    } else {
        b = b.header(header::CACHE_CONTROL, "no-cache");
    }
    b.body(Body::from(file.data.into_owned())).unwrap()
}

// ---- API ------------------------------------------------------------------

impl Room {
    async fn api(&self, addr: SocketAddr, req: Request<Body>, route: &str) -> Response<Body> {
        let method = req.method().clone();
        let headers = req.headers().clone();
        let q = query_map(req.uri().query());

        if route == "join" && method == Method::POST {
            return self.join(addr.ip(), &headers, req.into_body()).await;
        }
        if route == "hello" && method == Method::GET {
            return json_resp(StatusCode::OK, json!({ "app": "sendit", "hostName": self.0.host_name }));
        }

        let Some(who) = self.who(&headers) else { return err(StatusCode::UNAUTHORIZED, "no-session") };

        if route == "events" && method == Method::GET {
            return self.sse(who);
        }
        if !who.approved {
            return err(StatusCode::FORBIDDEN, "pending");
        }

        if route == "upload-status" && method == Method::GET {
            return self.upload_status(&who, &q).await;
        }
        if route == "upload" && method == Method::PUT {
            return self.upload(&who, &q, &headers, req.into_body()).await;
        }
        if route == "text" && method == Method::POST {
            return self.text(&who, req.into_body()).await;
        }

        let parts: Vec<&str> = route.split('/').collect();
        match (method.as_str(), parts.as_slice()) {
            ("GET" | "HEAD", ["items", id, "file"]) if wellformed_id(id) => return self.download(&headers, &method, id).await,
            ("DELETE", ["items", id]) if wellformed_id(id) => return self.remove_item(&who, id),
            ("GET", ["batches", id, "zip"]) if wellformed_id(id) => return self.zip(id).await,
            _ => {}
        }
        if parts[0] == "nearby" {
            if !self.st().share_nearby {
                return err(StatusCode::FORBIDDEN, "not-shared");
            }
            return self.guest_nearby(&who, &method, &parts[1..], &headers, req.into_body()).await;
        }
        if parts[0] == "host" {
            if !who.host {
                return err(StatusCode::FORBIDDEN, "host-only");
            }
            return self.host_api(&method, &parts[1..], &q, &headers, req.into_body()).await;
        }
        err(StatusCode::NOT_FOUND, "unknown")
    }

    async fn join(&self, ip: IpAddr, headers: &HeaderMap, body: Body) -> Response<Body> {
        {
            let mut st = self.st();
            let now = Instant::now();
            let hits = st.hits.entry(ip).or_default();
            hits.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
            hits.push(now);
            if hits.len() > 30 {
                return err(StatusCode::TOO_MANY_REQUESTS, "slow-down");
            }
        }
        let body = match read_json(body, 4096).await {
            Ok(b) => b,
            Err(c) => return err(c, "bad-request"),
        };
        let name: String = body["name"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(40).collect();
        let name = if name.is_empty() { "Unnamed device".to_string() } else { name };

        if let Some(who) = self.who(headers) {
            if who.host {
                return json_resp(StatusCode::OK, json!({ "status": "approved" }));
            }
            if let Some(d) = self.st().devices.get_mut(&who.id) {
                d.name = name;
            }
            self.save();
            self.notify();
            return json_resp(StatusCode::OK, json!({ "status": if who.approved { "approved" } else { "pending" } }));
        }

        let token = self.st().token.clone();
        let cookie_opts = format!("Path=/r/{token}/; HttpOnly; SameSite=Strict; Max-Age=31536000");

        if let Some(hk) = body["hk"].as_str() {
            let key = self.st().host_key.clone();
            if !hk.is_empty() && safe_eq(hk, &key) {
                let mut r = json_resp(StatusCode::OK, json!({ "status": "approved" }));
                r.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&format!("sid={HOST_ID}.{key}; {cookie_opts}")).unwrap());
                return r;
            }
        }

        let id = rand_hex(6);
        let secret = rand_b64(24);
        {
            let mut st = self.st();
            if st.devices.values().filter(|d| !d.approved).count() >= MAX_PENDING {
                return err(StatusCode::TOO_MANY_REQUESTS, "too-many-requests");
            }
            st.devices.insert(id.clone(), Device { id: id.clone(), name: name.clone(), secret_hash: sha(&secret), approved: false, host: false, sse: 0 });
        }
        let mut r = json_resp(StatusCode::OK, json!({ "status": "pending" }));
        r.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&format!("sid={id}.{secret}; {cookie_opts}")).unwrap());
        self.emit(RoomEvent::JoinRequest { name });
        self.notify();
        r
    }

    fn sse(&self, who: Who) -> Response<Body> {
        let room = self.clone();
        let mut rx = self.0.tx.subscribe();
        let epoch = self.st().epoch;
        if let Some(d) = self.st().devices.get_mut(&who.id) {
            d.sse += 1;
        }
        let guard = SseGuard { room: self.clone(), id: who.id.clone() };
        let id = who.id;
        let stream = async_stream::stream! {
            let _guard = guard;
            if let Some(s) = room.snapshot(&id) {
                yield Ok::<Event, Infallible>(Event::default().event("state").data(s.to_string()));
            }
            room.notify();
            loop {
                match rx.recv().await {
                    Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
                tokio::time::sleep(Duration::from_millis(60)).await;
                while rx.try_recv().is_ok() {}
                if room.st().epoch != epoch {
                    break;
                }
                match room.snapshot(&id) {
                    Some(s) => yield Ok(Event::default().event("state").data(s.to_string())),
                    None => break, // device refused or removed
                }
            }
        };
        let mut r = Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("ping")).into_response();
        r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        r.headers_mut().insert("x-accel-buffering", HeaderValue::from_static("no"));
        r
    }

    async fn text(&self, who: &Who, body: Body) -> Response<Body> {
        let v = match read_json(body, MAX_TEXT + 4096).await {
            Ok(v) => v,
            Err(c) => return err(c, "bad-request"),
        };
        let mut text = v["text"].as_str().unwrap_or("").to_string();
        if text.len() > MAX_TEXT {
            let mut cut = MAX_TEXT;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
        }
        if text.trim().is_empty() {
            return err(StatusCode::BAD_REQUEST, "empty");
        }
        let name: String = text.trim().lines().next().unwrap_or("").chars().take(80).collect();
        let from_name = self.st().devices.get(&who.id).map(|d| d.name.clone()).unwrap_or_default();
        let item = Item {
            id: rand_b64(9),
            kind: "text",
            name,
            rel: String::new(),
            size: text.len() as u64,
            from: who.id.clone(),
            from_name,
            at: now_ms(),
            batch: rand_b64(6),
            downloads: 0,
            text: Some(text),
            path: None,
            store: Store::Received,
        };
        let out = Self::public_item(&self.st(), &item);
        self.add_item(item);
        json_resp(StatusCode::CREATED, out)
    }

    async fn upload(&self, who: &Who, q: &HashMap<String, String>, headers: &HeaderMap, body: Body) -> Response<Body> {
        let Some(len) = headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<u64>().ok()) else {
            return err(StatusCode::LENGTH_REQUIRED, "length-required");
        };
        let name = q.get("name").cloned().unwrap_or_else(|| "file".into());
        let rel_raw = q.get("rel").cloned().unwrap_or_default();
        let batch: String = q.get("batch").map(|b| b.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').take(24).collect()).unwrap_or_default();
        let batch = if batch.is_empty() { rand_b64(6) } else { batch };

        let base_dir = if who.host { self.0.outgoing_dir.clone() } else { self.st().receive_dir.clone() };
        if tokio::fs::create_dir_all(&base_dir).await.is_err() {
            return err(StatusCode::INTERNAL_SERVER_ERROR, "cannot-create-folder");
        }
        let mut segs = safe_rel_path(&rel_raw);
        if segs.is_empty() {
            segs = vec![safe_segment(&name)];
        }
        let store = if who.host { Store::Outgoing } else { Store::Received };
        let resume = match q.get("uid") {
            Some(uid) if wellformed_uid(uid) => {
                let offset = q.get("offset").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
                let Some(total) = q.get("total").and_then(|s| s.parse::<u64>().ok()) else { return err(StatusCode::BAD_REQUEST, "bad-total") };
                if offset.checked_add(len) != Some(total) {
                    return err(StatusCode::BAD_REQUEST, "bad-range");
                }
                Some(Resume { uid: uid.clone(), offset, total })
            }
            Some(_) => return err(StatusCode::BAD_REQUEST, "bad-uid"),
            None => None,
        };
        if resume.as_ref().map(|r| r.offset == 0).unwrap_or(false) {
            sweep_stale_partials(&base_dir).await;
        }
        match self.store_file(base_dir, segs, batch, len, who.id.clone(), None, store, body, resume).await {
            Ok(item) => {
                let out = Self::public_item(&self.st(), &item);
                self.add_item(item);
                json_resp(StatusCode::CREATED, out)
            }
            Err(r) => r,
        }
    }

    /// How many bytes of a resumable upload are already safely on disk (0 if none).
    async fn upload_status(&self, who: &Who, q: &HashMap<String, String>) -> Response<Body> {
        let Some(uid) = q.get("uid").filter(|u| wellformed_uid(u)) else { return err(StatusCode::BAD_REQUEST, "bad-uid") };
        let base_dir = if who.host { self.0.outgoing_dir.clone() } else { self.st().receive_dir.clone() };
        let have = tokio::fs::metadata(resume_path(&base_dir, &who.id, uid)).await.map(|m| m.len()).unwrap_or(0);
        let busy = self.st().resuming.contains(&format!("{}|{uid}", who.id));
        json_resp(StatusCode::OK, json!({ "have": have, "busy": busy }))
    }

    /// Stream one file to disk under `base_dir` (never overwriting, via a `.sendit-part` temp file) and return its item.
    #[allow(clippy::too_many_arguments)]
    async fn store_file(&self, base_dir: PathBuf, mut segs: Vec<String>, batch: String, len: u64, from: String, from_name_hint: Option<String>, store: Store, body: Body, resume: Option<Resume>) -> Result<Item, Response<Body>> {
        // Decide the final path under the lock so concurrent uploads never collide.
        let target = {
            let mut st = self.st();
            if segs.len() > 1 {
                let key = format!("{batch}|{}", segs[0]);
                let root = match st.batch_roots.get(&key) {
                    Some(r) => r.clone(),
                    None => {
                        let r = unique_name(&segs[0], |n| base_dir.join(n).exists() || st.reserved.contains(&base_dir.join(n)));
                        st.batch_roots.insert(key, r.clone());
                        r
                    }
                };
                segs[0] = root;
            }
            let mut target = segs.iter().fold(base_dir.clone(), |p, s| p.join(s));
            if !target.starts_with(&base_dir) {
                return Err(err(StatusCode::BAD_REQUEST, "bad-path"));
            }
            let parent = target.parent().map(Path::to_path_buf).unwrap_or(base_dir.clone());
            if std::fs::create_dir_all(&parent).is_err() {
                return Err(err(StatusCode::INTERNAL_SERVER_ERROR, "cannot-create-folder"));
            }
            if target.exists() || st.reserved.contains(&target) {
                let last = segs.last().cloned().unwrap_or_default();
                let fixed = unique_name(&last, |n| parent.join(n).exists() || st.reserved.contains(&parent.join(n)));
                *segs.last_mut().unwrap() = fixed.clone();
                target = parent.join(fixed);
            }
            st.reserved.insert(target.clone());
            target
        };

        let rkey = resume.as_ref().map(|r| format!("{from}|{}", r.uid));
        let tmp = match &resume {
            Some(r) => resume_path(&base_dir, &from, &r.uid),
            None => PathBuf::from(format!("{}.sendit-part", target.display())),
        };
        if let (Some(k), Some(r)) = (&rkey, &resume) {
            let have = tokio::fs::metadata(&tmp).await.map(|m| m.len()).unwrap_or(0);
            let mut st = self.st();
            let bad = if !st.resuming.insert(k.clone()) {
                Some(("busy", have))
            } else if r.offset != 0 && r.offset != have {
                st.resuming.remove(k);
                Some(("offset", have))
            } else {
                None
            };
            if let Some((why, have)) = bad {
                st.reserved.remove(&target);
                return Err(json_resp(StatusCode::CONFLICT, json!({ "error": why, "have": have })));
            }
        }
        let full = resume.as_ref().map(|r| r.total).unwrap_or(len);
        let start = resume.as_ref().map(|r| r.offset).unwrap_or(0);
        let up_id = rand_b64(6);
        let got = Arc::new(AtomicU64::new(start));
        let from_name = {
            let mut st = self.st();
            let from_name = from_name_hint.unwrap_or_else(|| st.devices.get(&from).map(|d| d.name.clone()).unwrap_or_default());
            st.arriving.insert(up_id.clone(), Arriving { from: from.clone(), from_name: from_name.clone(), name: segs.join("/"), size: full, got: got.clone() });
            from_name
        };

        // If the client vanishes and this request is dropped half way, the bookkeeping must still be undone.
        let _cleanup = UploadGuard { room: self.clone(), up_id: up_id.clone(), target: target.clone(), rkey: rkey.clone() };
        let result: Result<(), ()> = async {
            let mut file = if start > 0 { tokio::fs::OpenOptions::new().append(true).open(&tmp).await.map_err(|_| ())? } else { tokio::fs::File::create(&tmp).await.map_err(|_| ())? };
            let mut stream = body.into_data_stream();
            let mut last = Instant::now();
            let mut stream_ok = true;
            while let Some(chunk) = stream.next().await {
                let Ok(c) = chunk else {
                    stream_ok = false;
                    break;
                };
                file.write_all(&c).await.map_err(|_| ())?;
                got.fetch_add(c.len() as u64, Ordering::Relaxed);
                if last.elapsed() > Duration::from_millis(400) {
                    last = Instant::now();
                    self.notify();
                }
            }
            file.flush().await.map_err(|_| ())?;
            drop(file);
            if !stream_ok || got.load(Ordering::Relaxed) != full {
                return Err(());
            }
            tokio::fs::rename(&tmp, &target).await.map_err(|_| ())
        }
        .await;

        drop(_cleanup);
        if result.is_err() {
            // A resumable upload keeps what arrived so the next attempt can carry on from there.
            if resume.is_none() {
                let _ = tokio::fs::remove_file(&tmp).await;
            }
            self.notify();
            return Err(err(StatusCode::BAD_REQUEST, "upload-failed"));
        }

        Ok(Item {
            id: rand_b64(9),
            kind: "file",
            name: segs.last().cloned().unwrap_or_default(),
            rel: if segs.len() > 1 { segs.join("/") } else { String::new() },
            size: full,
            from,
            from_name,
            at: now_ms(),
            batch,
            downloads: 0,
            text: None,
            path: Some(target),
            store,
        })
    }

    fn find(&self, id: &str) -> Option<Item> {
        self.st().items.iter().find(|i| i.id == id).cloned()
    }

    async fn download(&self, headers: &HeaderMap, method: &Method, id: &str) -> Response<Body> {
        let Some(item) = self.find(id) else { return err(StatusCode::NOT_FOUND, "gone") };
        let Some(path) = item.path.clone().filter(|_| item.kind == "file") else { return err(StatusCode::NOT_FOUND, "gone") };
        let Ok(md) = tokio::fs::metadata(&path).await else { return err(StatusCode::GONE, "file-missing") };
        if !md.is_file() {
            return err(StatusCode::GONE, "file-missing");
        }
        let size = md.len();
        let mut start = 0u64;
        let mut end = size.saturating_sub(1);
        let mut partial = false;
        if let Some(r) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()).and_then(|s| s.strip_prefix("bytes=")) {
            if let Some((a, b)) = r.split_once('-') {
                if !a.is_empty() || !b.is_empty() {
                    if !a.is_empty() {
                        start = a.parse().unwrap_or(u64::MAX);
                        if let Ok(b) = b.parse::<u64>() {
                            end = end.min(b);
                        }
                    } else {
                        start = size.saturating_sub(b.parse().unwrap_or(0));
                    }
                    if start > end || start >= size {
                        return Response::builder().status(StatusCode::RANGE_NOT_SATISFIABLE).header(header::CONTENT_RANGE, format!("bytes */{size}")).body(Body::empty()).unwrap();
                    }
                    partial = true;
                }
            }
        }
        let mut b = Response::builder()
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::CONTENT_DISPOSITION, content_disposition(&item.name))
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CACHE_CONTROL, "no-store")
            .header("x-content-type-options", "nosniff");
        let body_len = if size == 0 { 0 } else { end - start + 1 };
        b = if partial {
            b.status(StatusCode::PARTIAL_CONTENT).header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"))
        } else {
            b.status(StatusCode::OK)
        };
        b = b.header(header::CONTENT_LENGTH, body_len);
        if start == 0 {
            if let Some(i) = self.st().items.iter_mut().find(|i| i.id == id) {
                i.downloads += 1;
            }
            self.notify();
        }
        if *method == Method::HEAD || body_len == 0 {
            return b.body(Body::empty()).unwrap();
        }
        let Ok(mut f) = tokio::fs::File::open(&path).await else { return err(StatusCode::GONE, "file-missing") };
        if start > 0 && f.seek(std::io::SeekFrom::Start(start)).await.is_err() {
            return err(StatusCode::GONE, "file-missing");
        }
        b.body(Body::from_stream(ReaderStream::with_capacity(f.take(body_len), 256 * 1024))).unwrap()
    }

    async fn zip(&self, batch: &str) -> Response<Body> {
        let files: Vec<Item> = self.st().items.iter().filter(|i| i.batch == batch && i.kind == "file").cloned().collect();
        if files.is_empty() {
            return err(StatusCode::NOT_FOUND, "gone");
        }
        let mut entries = Vec::new();
        for f in &files {
            let Some(p) = &f.path else { continue };
            if let Ok(md) = tokio::fs::metadata(p).await {
                let mtime = md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or_else(now_ms);
                entries.push(Entry { name: if f.rel.is_empty() { f.name.clone() } else { f.rel.clone() }, path: p.clone(), size: md.len(), mtime_ms: mtime });
            }
        }
        if entries.is_empty() {
            return err(StatusCode::GONE, "file-missing");
        }
        if !zip_fits(&entries) {
            return err(StatusCode::PAYLOAD_TOO_LARGE, "too-big-for-zip");
        }
        let root = files[0].rel.split('/').next().filter(|s| !s.is_empty() && files[0].rel.contains('/')).unwrap_or("SendIt-files").to_string();
        {
            let mut st = self.st();
            for i in st.items.iter_mut().filter(|i| i.batch == batch && i.kind == "file") {
                i.downloads += 1;
            }
        }
        self.notify();
        let (w, r) = tokio::io::duplex(256 * 1024);
        tokio::spawn(async move {
            let _ = write_zip(entries, w).await;
        });
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/zip")
            .header(header::CONTENT_DISPOSITION, content_disposition(&format!("{root}.zip")))
            .header(header::CACHE_CONTROL, "no-store")
            .header("x-content-type-options", "nosniff")
            .body(Body::from_stream(ReaderStream::new(r)))
            .unwrap()
    }

    fn remove_item(&self, who: &Who, id: &str) -> Response<Body> {
        let removed = {
            let mut st = self.st();
            let Some(pos) = st.items.iter().position(|i| i.id == id) else { return err(StatusCode::NOT_FOUND, "gone") };
            if !who.host && st.items[pos].from != who.id {
                return err(StatusCode::FORBIDDEN, "not-yours");
            }
            st.items.remove(pos)
        };
        if removed.store == Store::Outgoing {
            if let Some(p) = removed.path {
                let _ = std::fs::remove_file(p);
            }
        }
        self.notify();
        json_resp(StatusCode::OK, json!({ "ok": true }))
    }

    // ---- host-only API ----------------------------------------------------

    async fn host_api(&self, method: &Method, parts: &[&str], q: &HashMap<String, String>, headers: &HeaderMap, body: Body) -> Response<Body> {
        let m = method.as_str();
        match (m, parts) {
            ("GET", ["links"]) => {
                let i = self.info();
                json_resp(StatusCode::OK, json!({ "links": i.links, "port": i.port }))
            }
            ("GET", ["qr.svg"]) => {
                let info = self.info();
                let link = q.get("ip").and_then(|ip| info.links.iter().find(|l| &l.ip == ip)).or(info.links.first());
                let Some(link) = link else { return err(StatusCode::NOT_FOUND, "no-network") };
                let Ok(code) = qrcode::QrCode::with_error_correction_level(link.url.as_bytes(), qrcode::EcLevel::M) else { return err(StatusCode::INTERNAL_SERVER_ERROR, "qr") };
                let svg = code
                    .render::<qrcode::render::svg::Color>()
                    .quiet_zone(false)
                    .min_dimensions(168, 168)
                    .dark_color(qrcode::render::svg::Color("#1b2169"))
                    .light_color(qrcode::render::svg::Color("#ffffff"))
                    .build();
                Response::builder().header(header::CONTENT_TYPE, "image/svg+xml").header(header::CACHE_CONTROL, "no-store").body(Body::from(svg)).unwrap()
            }
            ("POST", ["devices", id, action]) if wellformed_id(id) && matches!(*action, "approve" | "deny" | "remove") => {
                {
                    let mut st = self.st();
                    match st.devices.get_mut(*id) {
                        Some(d) if !d.host => {
                            if *action == "approve" {
                                d.approved = true;
                            } else {
                                st.devices.remove(*id);
                            }
                        }
                        _ => return err(StatusCode::NOT_FOUND, "unknown-device"),
                    }
                }
                self.save();
                self.notify();
                json_resp(StatusCode::OK, json!({ "ok": true }))
            }
            ("POST", ["rotate"]) => {
                let info = self.rotate();
                let u = info.host_url.split_once(&format!("127.0.0.1:{}", info.port)).map(|(_, p)| p.to_string()).unwrap_or_default();
                json_resp(StatusCode::OK, json!({ "hostPath": u }))
            }
            ("POST", ["open-folder"]) => {
                util::open_folder(&self.receive_dir());
                json_resp(StatusCode::OK, json!({ "ok": true }))
            }
            ("POST", ["choose-folder"]) => {
                let Some(f) = self.0.hooks.choose_folder.clone() else { return err(StatusCode::NOT_IMPLEMENTED, "unsupported") };
                if let Some(dir) = f(self.receive_dir()).await {
                    if std::fs::create_dir_all(&dir).is_ok() {
                        self.st().receive_dir = dir;
                        self.save();
                        self.notify();
                    }
                }
                json_resp(StatusCode::OK, json!({ "receiveDir": self.receive_dir() }))
            }
            ("POST", ["pick"]) => {
                let Some(f) = self.0.hooks.pick.clone() else { return err(StatusCode::NOT_IMPLEMENTED, "unsupported") };
                let v = read_json(body, 1024).await.unwrap_or_default();
                let kind = if v["kind"] == "folder" { PickKind::Folder } else { PickKind::Files };
                let paths = f(kind).await;
                let n = if paths.is_empty() { 0 } else { self.add_local_paths(paths).await };
                json_resp(StatusCode::OK, json!({ "added": n }))
            }
            ("POST", ["reveal", id]) if wellformed_id(id) => match self.find(id).and_then(|i| i.path) {
                Some(p) => {
                    util::reveal_file(&p);
                    json_resp(StatusCode::OK, json!({ "ok": true }))
                }
                None => err(StatusCode::NOT_FOUND, "gone"),
            },
            _ => self.host_nearby(m, parts, q, headers, body).await,
        }
    }
}

// Silence an unused-import warning on platforms where AsyncReadExt is only used via `take`.
#[allow(dead_code)]
fn _assert_read_ext<T: AsyncReadExt>() {}
