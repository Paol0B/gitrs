//! Commit signatures (SPEC-EVOLUTIVA E2.3), verified in-process: SSHSIG with `ssh-key`,
//! OpenPGP with `pgp`. The signed payload is the raw commit without its `gpgsig` header, as
//! `git verify-commit` computes it.

use pgp::composed::{Deserializable, DetachedSignature, SignedPublicKey};
use pgp::types::KeyDetails;

pub enum Signature {
    Ssh(Box<ssh_key::SshSig>),
    Pgp(Box<DetachedSignature>),
}

pub struct Parsed {
    pub payload: Vec<u8>,
    pub signature: Signature,
    pub committer_email: String,
}

impl Parsed {
    pub fn kind(&self) -> &'static str {
        match self.signature {
            Signature::Ssh(_) => "SSH",
            Signature::Pgp(_) => "PGP",
        }
    }
}

/// Splits a raw commit object into payload, signature and committer email. None if unsigned or
/// the signature cannot be read.
pub fn parse_commit(raw: &[u8]) -> Option<Parsed> {
    let mut payload = Vec::with_capacity(raw.len());
    let mut sig = String::new();
    let mut in_sig = false;
    let mut in_headers = true;
    let mut committer_email = String::new();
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
            if let Some(rest) = line.strip_prefix(b"committer ") {
                let s = String::from_utf8_lossy(rest);
                if let (Some(a), Some(b)) = (s.find('<'), s.find('>')) {
                    committer_email = s[a + 1..b].to_string();
                }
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
    Some(Parsed {
        payload,
        signature,
        committer_email,
    })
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

/// Does `sig` sign `payload` with the stored armored key (primary key or any subkey)?
pub fn verify_pgp(key: &str, sig: &DetachedSignature, payload: &[u8]) -> bool {
    let Ok((k, _)) = SignedPublicKey::from_string(key) else {
        return false;
    };
    sig.verify(&k.primary_key, payload).is_ok()
        || k.public_subkeys
            .iter()
            .any(|s| sig.verify(&s.key, payload).is_ok())
}

pub struct GpgInfo {
    pub primary_keyid: String,
    pub fingerprint: String,
    pub emails: Vec<String>,
    pub subkeys: Vec<String>,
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
        subkeys: k
            .public_subkeys
            .iter()
            .map(|s| hex::encode_upper(s.key.legacy_key_id().as_ref()))
            .collect(),
    })
}
