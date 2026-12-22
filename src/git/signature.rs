//! Commit signatures (SPEC-EVOLUTIVA E2.3), verified in-process: SSHSIG with `ssh-key`,
//! OpenPGP with `pgp`. The signed payload is the raw commit without its `gpgsig` header, as
//! `git verify-commit` computes it.

use pgp::composed::{Deserializable, DetachedSignature, SignedPublicKey, SignedPublicSubKey};
use pgp::packet::{Signature as PgpSignature, SignatureType};
use pgp::types::{KeyDetails, Tag, Timestamp};

pub enum Signature {
    Ssh(Box<ssh_key::SshSig>),
    Pgp(Box<DetachedSignature>),
}

pub struct Parsed {
    pub payload: Vec<u8>,
    pub signature: Signature,
}

impl Parsed {
    pub fn kind(&self) -> &'static str {
        match self.signature {
            Signature::Ssh(_) => "SSH",
            Signature::Pgp(_) => "PGP",
        }
    }
}

/// Splits a raw commit object into payload and signature. None if unsigned or the signature cannot
/// be read.
pub fn parse_commit(raw: &[u8]) -> Option<Parsed> {
    let mut payload = Vec::with_capacity(raw.len());
    let mut sig = String::new();
    let mut in_sig = false;
    let mut in_headers = true;
    for line in raw.split_inclusive(|b| *b == b'\n') {
        if in_headers {
            if in_sig && line.first() == Some(&b' ') {
                sig.push_str(&String::from_utf8_lossy(&line[1..]));
                continue;
            }
            in_sig = false;
            if let Some(rest) = line.strip_prefix(b"gpgsig ") {
                sig.push_str(&String::from_utf8_lossy(rest));
                in_sig = true;
                continue;
            }
            if line == b"\n" {
                in_headers = false;
            }
        }
        payload.extend_from_slice(line);
    }
    let sig = sig.trim();
    let signature = if sig.starts_with("-----BEGIN SSH SIGNATURE-----") {
        Signature::Ssh(Box::new(ssh_key::SshSig::from_pem(sig).ok()?))
    } else if sig.starts_with("-----BEGIN PGP SIGNATURE-----") {
        Signature::Pgp(Box::new(DetachedSignature::from_string(sig).ok()?.0))
    } else {
        return None;
    };
    Some(Parsed { payload, signature })
}

pub fn ssh_fingerprint(sig: &ssh_key::SshSig) -> String {
    sig.public_key()
        .fingerprint(ssh_key::HashAlg::Sha256)
        .to_string()
}

/// Does `sig` (namespace `git`) sign `payload` with the stored OpenSSH public key?
pub fn verify_ssh(key: &str, sig: &ssh_key::SshSig, payload: &[u8]) -> bool {
    ssh_key::PublicKey::from_openssh(key).is_ok_and(|k| k.verify("git", payload, sig).is_ok())
}

/// Issuer key ids of a signature (16 uppercase hex digits), from the issuer and issuer
/// fingerprint subpackets.
pub fn pgp_issuers(sig: &DetachedSignature) -> Vec<String> {
    let mut out: Vec<String> = sig
        .signature
        .issuer_key_id()
        .into_iter()
        .map(|k| hex::encode_upper(k.as_ref()))
        .collect();
    for f in sig.signature.issuer_fingerprint() {
        let b = f.as_bytes();
        // v4 key ids are the low 64 bits of the fingerprint, v6 the high 64 bits.
        let id = if b.len() == 20 {
            &b[12..]
        } else {
            &b[..8.min(b.len())]
        };
        let id = hex::encode_upper(id);
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// When a key ends (Unix time), by its newest self-signature. `None` = it does not expire.
fn key_end<'a>(
    created: Timestamp,
    self_signatures: impl Iterator<Item = &'a PgpSignature>,
) -> Option<i64> {
    self_signatures
        .max_by_key(|s| s.created().map_or(0, Timestamp::as_secs))
        .and_then(PgpSignature::key_expiration_time)
        .and_then(|d| d.as_secs())
        .map(|d| i64::from(created.as_secs()) + i64::from(d))
}

/// Checks that `sig` signs `payload` with the stored armored key: its primary key, or a signing
/// subkey bound to it, neither revoked nor expired. The library verifies signatures only; what a
/// key may still be used for is decided here. `None` = no valid signature, `Some(end)` = one that
/// counts until the key ends (Unix time), if it does.
pub fn verify_pgp(key: &str, sig: &DetachedSignature, payload: &[u8]) -> Option<Option<i64>> {
    let (k, _) = SignedPublicKey::from_string(key).ok()?;
    let primary = &k.primary_key;
    if is_revoked(&k) {
        return None;
    }
    let own: Vec<&PgpSignature> = k
        .details
        .direct_signatures
        .iter()
        .filter(|s| s.verify_key(primary).is_ok())
        .chain(k.details.users.iter().flat_map(|u| {
            u.signatures.iter().filter(|s| {
                s.is_certification() && s.verify_certification(primary, Tag::UserId, &u.id).is_ok()
            })
        }))
        .collect();
    if own.is_empty() {
        return None;
    }
    let now = chrono::Utc::now().timestamp();
    let end = key_end(primary.created_at(), own.into_iter());
    if end.is_some_and(|e| e <= now) {
        return None;
    }
    if sig.verify(primary, payload).is_ok() {
        return Some(end);
    }
    k.public_subkeys
        .iter()
        .filter(|s| signing_subkey(s, primary) && sig.verify(&s.key, payload).is_ok())
        .map(|s| key_end(s.key.created_at(), s.signatures.iter()))
        .find(|e| e.is_none_or(|e| e > now))
        .map(|e| [end, e].into_iter().flatten().min())
}

/// Did the key's owner revoke it?
fn is_revoked(k: &SignedPublicKey) -> bool {
    k.details.revocation_signatures.iter().any(|s| {
        s.typ() == Some(SignatureType::KeyRevocation) && s.verify_key(&k.primary_key).is_ok()
    })
}

/// Is the subkey bound to the primary key for signing (each agrees to the other), and not revoked?
fn signing_subkey(s: &SignedPublicSubKey, primary: &pgp::packet::PublicKey) -> bool {
    s.verify_bindings(primary).is_ok()
        && s.signatures
            .iter()
            .all(|x| x.typ() == Some(SignatureType::SubkeyBinding))
        && s.signatures
            .iter()
            .max_by_key(|x| x.created().map_or(0, Timestamp::as_secs))
            .is_some_and(|x| x.key_flags().sign())
}

pub struct GpgInfo {
    pub primary_keyid: String,
    pub fingerprint: String,
    pub emails: Vec<String>,
    pub subkeys: Vec<String>,
    pub revoked: bool,
}

/// Key ids, fingerprint and user id emails of an armored public key.
pub fn gpg_key_info(text: &str) -> Option<GpgInfo> {
    let (k, _) = SignedPublicKey::from_string(text.trim()).ok()?;
    let emails = k
        .details
        .users
        .iter()
        .filter_map(|u| {
            let id = String::from_utf8_lossy(u.id.id()).to_string();
            match (id.rfind('<'), id.rfind('>')) {
                (Some(a), Some(b)) if a < b => Some(id[a + 1..b].to_string()),
                _ => id.contains('@').then_some(id),
            }
        })
        .collect();
    Some(GpgInfo {
        primary_keyid: hex::encode_upper(k.primary_key.legacy_key_id().as_ref()),
        fingerprint: hex::encode_upper(k.primary_key.fingerprint().as_bytes()),
        emails,
        revoked: is_revoked(&k),
        // Only those the key's owner bound to it.
        subkeys: k
            .public_subkeys
            .iter()
            .filter(|s| s.verify_bindings(&k.primary_key).is_ok())
            .map(|s| hex::encode_upper(s.key.legacy_key_id().as_ref()))
            .collect(),
    })
}
