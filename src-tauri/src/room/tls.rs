//! Encryption for nearby transfers (LocalSend v2 style).
//!
//! Each install makes one self-signed certificate and keeps it. Its SHA-256 is the device
//! fingerprint announced to the network. A sender only talks to a device over HTTPS if the
//! certificate the device shows is exactly the one it announced, so an eavesdropper cannot read
//! the files and a different device cannot take over an announced identity afterwards.
//! What this does not give: proof of who the sender is to the receiver (LocalSend senders present
//! no certificate), and trust in the first announcement (multicast is unauthenticated).
use super::*;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerifier, ServerCertVerified};
use rustls::crypto::{ring, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, ServerConfig, SignatureScheme};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::server::TlsStream;

pub(super) struct Identity {
    cert: Vec<u8>,
    key: Vec<u8>,
    pub fingerprint: String,
}

pub(super) fn fingerprint_of(cert_der: &[u8]) -> String {
    Sha256::digest(cert_der).iter().map(|b| format!("{b:02x}")).collect()
}

/// Load the saved certificate, or make a new one (valid for decades, so it never needs renewing).
pub(super) fn load_or_create(dir: &Path) -> Option<Identity> {
    let (cp, kp) = (dir.join("nearby-cert.der"), dir.join("nearby-key.der"));
    if let (Ok(cert), Ok(key)) = (std::fs::read(&cp), std::fs::read(&kp)) {
        if rcgen::KeyPair::try_from(key.as_slice()).is_ok() && !cert.is_empty() {
            return Some(Identity { fingerprint: fingerprint_of(&cert), cert, key });
        }
    }
    let ck = rcgen::generate_simple_self_signed(vec!["sendit.local".to_string()]).ok()?;
    let (cert, key) = (ck.cert.der().to_vec(), ck.key_pair.serialize_der());
    std::fs::write(&cp, &cert).ok()?;
    std::fs::write(&kp, &key).ok()?;
    Some(Identity { fingerprint: fingerprint_of(&cert), cert, key })
}

#[allow(deprecated)]
pub(super) fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(ring::default_provider())
}

/// The address of the device on the other end of an encrypted connection.
#[derive(Clone, Copy)]
pub(super) struct RemoteAddr(pub SocketAddr);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, TlsListener>> for RemoteAddr {
    fn connect_info(s: axum::serve::IncomingStream<'_, TlsListener>) -> Self {
        RemoteAddr(*s.remote_addr())
    }
}

pub(super) fn server_config(id: &Identity) -> Option<Arc<ServerConfig>> {
    let cfg = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .ok()?
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(id.cert.clone())], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(id.key.clone())))
        .ok()?;
    Some(Arc::new(cfg))
}

/// Accepts one certificate only: the one whose SHA-256 is the fingerprint the device announced.
#[derive(Debug)]
struct Pinned {
    fp: String,
    algs: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, end_entity: &CertificateDer<'_>, _intermediates: &[CertificateDer<'_>], _name: &ServerName<'_>, _ocsp: &[u8], _now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        if safe_eq(&fingerprint_of(end_entity), &self.fp) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("certificate does not match the announced fingerprint".into()))
        }
    }
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }
    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

/// An HTTP client that will only complete a TLS handshake with the certificate `fp`.
pub(super) fn pinned_client(fp: &str) -> Option<reqwest::Client> {
    let p = provider();
    let algs = p.signature_verification_algorithms;
    let cfg = ClientConfig::builder_with_provider(p)
        .with_safe_default_protocol_versions()
        .ok()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned { fp: fp.to_lowercase(), algs }))
        .with_no_client_auth();
    reqwest::Client::builder().use_preconfigured_tls(cfg).connect_timeout(Duration::from_secs(5)).build().ok()
}

/// Plain TCP in, TLS out. Handshakes run in their own tasks so a slow client cannot hold up others.
pub(super) struct TlsListener {
    rx: mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>,
    addr: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl TlsListener {
    pub fn new(tcp: TcpListener, cfg: Arc<ServerConfig>) -> std::io::Result<Self> {
        let addr = tcp.local_addr()?;
        let (tx, rx) = mpsc::channel(32);
        let acceptor = tokio_rustls::TlsAcceptor::from(cfg);
        let task = tokio::spawn(async move {
            loop {
                match tcp.accept().await {
                    Ok((sock, peer)) => {
                        let (acceptor, tx) = (acceptor.clone(), tx.clone());
                        tokio::spawn(async move {
                            if let Ok(Ok(s)) = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(sock)).await {
                                let _ = tx.send((s, peer)).await;
                            }
                        });
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                }
            }
        });
        Ok(Self { rx, addr, task })
    }
}

impl Drop for TlsListener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.rx.recv().await {
            Some(x) => x,
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(self.addr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pinned_client_talks_only_to_the_pinned_certificate() {
        let dir = std::env::temp_dir().join(format!("sendit-tls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let id = load_or_create(&dir).unwrap();
        assert_eq!(id.fingerprint.len(), 64);
        let again = load_or_create(&dir).unwrap();
        assert_eq!(again.fingerprint, id.fingerprint, "the certificate is kept between runs");

        let tcp = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = tcp.local_addr().unwrap().port();
        let app = axum::Router::new().fallback(|| async { "hello over tls" });
        let l = TlsListener::new(tcp, server_config(&id).unwrap()).unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(l, app).await;
        });

        let url = format!("https://127.0.0.1:{port}/");
        let good = pinned_client(&id.fingerprint).unwrap();
        assert_eq!(good.get(&url).send().await.unwrap().text().await.unwrap(), "hello over tls");
        let bad = pinned_client(&"00".repeat(32)).unwrap();
        assert!(bad.get(&url).send().await.is_err(), "a different fingerprint is refused");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Marks a request that arrived over the encrypted listener.
#[derive(Clone, Copy)]
pub(super) struct ViaTls;
