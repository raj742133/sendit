//! Trusted devices. Every SendIt keeps a small signing key (`pair.key`) and announces its public half. A sender
//! signs each offer with it (the time, the receiver's key and a hash of the offer are covered). A receiver that was
//! told to trust that key checks the signature and accepts the files by itself. LocalSend has no way to prove who
//! is sending, which is why this only works between two SendIt apps, and only over the encrypted connection.

use super::*;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};

const MAX_SKEW_MS: u64 = 60_000;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Trusted {
    pub pk: String,
    pub name: String,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The key this device signs with, created on first use and kept next to the settings.
pub(super) fn load_key(dir: &Path) -> SigningKey {
    let path = dir.join("pair.key");
    if let Some(seed) = std::fs::read_to_string(&path).ok().and_then(|s| URL_SAFE_NO_PAD.decode(s.trim()).ok()).and_then(|v| <[u8; 32]>::try_from(v).ok()) {
        return SigningKey::from_bytes(&seed);
    }
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).expect("system random source");
    let _ = std::fs::write(&path, URL_SAFE_NO_PAD.encode(seed));
    SigningKey::from_bytes(&seed)
}

/// A short code both people can read out and compare, e.g. `AB12-CD34`.
pub(super) fn code_of(pk_b64: &str) -> String {
    let Ok(raw) = URL_SAFE_NO_PAD.decode(pk_b64) else { return String::new() };
    let h = hex(&Sha256::digest(&raw));
    format!("{}-{}", h[..4].to_uppercase(), h[4..8].to_uppercase())
}

pub(super) fn valid_pk(pk: &str) -> bool {
    URL_SAFE_NO_PAD.decode(pk).ok().and_then(|v| <[u8; 32]>::try_from(v).ok()).is_some_and(|b| VerifyingKey::from_bytes(&b).is_ok())
}

fn message(ts: u64, receiver_pk: &str, body: &[u8]) -> String {
    format!("sendit-auth-v1\n{ts}\n{receiver_pk}\n{}", hex(&Sha256::digest(body)))
}

impl Room {
    pub(super) fn my_pk(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0.pair.verifying_key().as_bytes())
    }

    /// The `x-sendit-auth` header value for an offer going to a device that announced `peer_pk`.
    pub(super) fn sign_auth(&self, peer_pk: &str, body: &[u8]) -> String {
        let ts = now_ms();
        let sig = self.0.pair.sign(message(ts, peer_pk, body).as_bytes());
        format!("v1.{}.{ts}.{}", self.my_pk(), URL_SAFE_NO_PAD.encode(sig.to_bytes()))
    }

    /// Who the sender is, if it proved it holds the key of a device this one trusts. Only over the encrypted
    /// connection, and every signature is good for one use.
    pub(super) fn verify_auth(&self, headers: &HeaderMap, body: &[u8], tls: bool) -> Option<String> {
        if !tls {
            return None;
        }
        let v = headers.get("x-sendit-auth")?.to_str().ok()?;
        let mut it = v.split('.');
        let (ver, pk, ts, sig) = (it.next()?, it.next()?, it.next()?, it.next()?);
        if ver != "v1" || it.next().is_some() {
            return None;
        }
        let ts: u64 = ts.parse().ok()?;
        if now_ms().abs_diff(ts) > MAX_SKEW_MS {
            return None;
        }
        let name = self.st().trusted.iter().find(|t| t.pk == pk)?.name.clone();
        let key = VerifyingKey::from_bytes(&<[u8; 32]>::try_from(URL_SAFE_NO_PAD.decode(pk).ok()?).ok()?).ok()?;
        let sg = Signature::from_bytes(&<[u8; 64]>::try_from(URL_SAFE_NO_PAD.decode(sig).ok()?).ok()?);
        key.verify(message(ts, &self.my_pk(), body).as_bytes(), &sg).ok()?;
        let mut st = self.st();
        let now = Instant::now();
        st.auth_seen.retain(|_, t| now.duration_since(*t) < Duration::from_secs(180));
        st.auth_seen.insert(sig.to_string(), now).is_none().then_some(name)
    }

    pub(super) fn set_trust(&self, pk: &str, name: &str, on: bool) {
        {
            let mut st = self.st();
            st.trusted.retain(|t| t.pk != pk);
            if on {
                st.trusted.push(Trusted { pk: pk.to_string(), name: name.to_string() });
            }
        }
        self.save();
        self.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_is_stable_and_short() {
        let k = SigningKey::from_bytes(&[7u8; 32]);
        let pk = URL_SAFE_NO_PAD.encode(k.verifying_key().as_bytes());
        assert!(valid_pk(&pk));
        assert_eq!(code_of(&pk), code_of(&pk));
        assert_eq!(code_of(&pk).len(), 9);
        assert!(!valid_pk("nope"));
    }

    #[test]
    fn message_binds_receiver_and_body() {
        assert_ne!(message(1, "a", b"x"), message(1, "b", b"x"));
        assert_ne!(message(1, "a", b"x"), message(1, "a", b"y"));
        assert_ne!(message(1, "a", b"x"), message(2, "a", b"x"));
    }
}
