use sha2::{Digest, Sha256};
use sodiumoxide::{base64, crypto::secretbox};

use crate::password_security::symmetric_crypt;

pub(super) const PERMANENT_PASSWORD_ENC_VERSION: &str = "01";
pub(super) const PERMANENT_PASSWORD_HASH_PREFIX: &str = "00";
pub(super) const PERMANENT_PASSWORD_H1_LEN: usize = 32;
pub(super) const DEFAULT_SALT_LEN: usize = 32;
pub const ENCRYPT_MAX_LEN: usize = 128; // used for password, pin, etc, not for all

// The hash envelope is the largest credential plaintext. Versioned secretbox
// storage adds one format byte, a nonce and the authentication tag.
const MAX_ENCODED_CREDENTIAL_LEN: usize = {
    let plaintext_len = PERMANENT_PASSWORD_HASH_PREFIX.len()
        + (PERMANENT_PASSWORD_H1_LEN + 2) / 3 * 4;
    let ciphertext_len = 1 + secretbox::NONCEBYTES + secretbox::MACBYTES + plaintext_len;
    (ciphertext_len + 2) / 3 * 4
};

#[cfg(test)]
pub(super) fn is_permanent_password_hashed_storage(v: &str) -> bool {
    decode_permanent_password_h1_from_hashed_storage(v).is_some()
}

#[cfg(test)]
pub(super) fn compute_permanent_password_h1(
    password: &str,
    salt: &str,
) -> [u8; PERMANENT_PASSWORD_H1_LEN] {
    let mut hasher = Sha256::new();
    hasher.update(password.as_bytes());
    hasher.update(salt.as_bytes());
    let out = hasher.finalize();
    let mut h1 = [0u8; PERMANENT_PASSWORD_H1_LEN];
    h1.copy_from_slice(&out[..PERMANENT_PASSWORD_H1_LEN]);
    h1
}

pub(super) fn encode_permanent_password_storage_from_h1(
    h1: &[u8; PERMANENT_PASSWORD_H1_LEN],
) -> String {
    PERMANENT_PASSWORD_HASH_PREFIX.to_owned() + &base64::encode(h1, base64::Variant::Original)
}

pub(super) fn encode_permanent_password_encrypted_storage_from_h1(
    h1: &[u8; PERMANENT_PASSWORD_H1_LEN],
) -> Option<String> {
    let hashed_storage = encode_permanent_password_storage_from_h1(h1);
    encrypt_permanent_password_storage(&hashed_storage)
}

pub(super) fn decode_permanent_password_h1_from_hashed_storage(
    storage: &str,
) -> Option<[u8; PERMANENT_PASSWORD_H1_LEN]> {
    decode_password_h1_after_prefix(storage, PERMANENT_PASSWORD_HASH_PREFIX)
}

fn decode_password_h1_after_prefix(
    storage: &str,
    prefix: &str,
) -> Option<[u8; PERMANENT_PASSWORD_H1_LEN]> {
    let encoded = storage.strip_prefix(prefix)?;

    let v = base64::decode(encoded.as_bytes(), base64::Variant::Original).ok()?;
    if v.len() != PERMANENT_PASSWORD_H1_LEN {
        return None;
    }
    let mut h1 = [0u8; PERMANENT_PASSWORD_H1_LEN];
    h1.copy_from_slice(&v[..PERMANENT_PASSWORD_H1_LEN]);
    Some(h1)
}

fn encrypt_permanent_password_storage(storage: &str) -> Option<String> {
    if storage.chars().count() > ENCRYPT_MAX_LEN {
        return None;
    }
    let encrypted = symmetric_crypt(storage.as_bytes(), true).ok()?;
    Some(
        PERMANENT_PASSWORD_ENC_VERSION.to_owned()
            + &base64::encode(encrypted, base64::Variant::Original),
    )
}

pub(super) fn decrypt_permanent_password_storage(storage: &str) -> Option<String> {
    open_permanent_password_storage(storage, |sealed| symmetric_crypt(sealed, false))
}

fn open_permanent_password_storage(
    storage: &str,
    open: impl FnOnce(&[u8]) -> Result<Vec<u8>, ()>,
) -> Option<String> {
    let encoded = storage.strip_prefix(PERMANENT_PASSWORD_ENC_VERSION)?;
    if encoded.is_empty() || encoded.len() > MAX_ENCODED_CREDENTIAL_LEN {
        return None;
    }
    let decoded = base64::decode(encoded.as_bytes(), base64::Variant::Original).ok()?;
    let plaintext = open(&decoded).ok()?;
    Some(String::from_utf8_lossy(&plaintext).to_string())
}

// ── R-P1: the memory-hard CPace PRS derivation (Argon2id) ────────────────────
//
// The CPace PRS is NEITHER the plaintext password NOR a fast hash of it: it is a
// memory-hard, salted Argon2id hash. So the value stored at rest (and the value fed
// to the balanced PAKE) cannot be brute-forced offline cheaply if the config file
// leaks. Both ends — the controlled side at provisioning and the viewer at keying —
// MUST compute IDENTICAL bytes, so EVERY parameter here is FIXED FOREVER.

/// R-P1 Argon2id salt domain separator. The PRS salt is a FIXED domain-separation
/// constant — `SHA256(CPACE_PRS_SALT_DSI)[..16]`, the same 16 bytes compiled into every
/// build, bound to no per-box value — so both ends (the box at `--password` time and the
/// viewer at connect time, from the typed password) reach an IDENTICAL PRS from the
/// password alone, with nothing per-box to distribute, pin, or agree (R-P1/R-P5).
///
/// DETERMINISTIC, NON-SECRET SALT — BY DESIGN, NOT AN OVERSIGHT. This salt is a public,
/// deterministic constant, not a random per-credential salt. A balanced, serverless PAKE has no
/// channel to exchange a random salt, and both ends MUST derive the IDENTICAL PRS with no exchange
/// (R-P1). The accepted consequence: Argon2id here delivers memory-hardness (taxing a dictionary
/// attack that would recover the *plaintext* password from a leaked at-rest PRS) but NOT cross-box
/// precomputation-separation — a single Argon2id dictionary now applies to every fork box under a
/// given password. That bears only on offline guessing across many endpoints, which the §2 threat
/// model places out of scope (endpoint at-rest read and password secrecy are assumed): recovering
/// the plaintext first requires reading the at-rest PRS, i.e. endpoint compromise, at which point
/// the PRS is already connect-equivalent (Appendix C #14), and the per-guess memory-hardness still
/// taxes any guessing. A random exchanged salt would break the no-exchange, serverless design R-P1
/// mandates, so it is deliberately not used.
const CPACE_PRS_SALT_DSI: &[u8] = b"rustdesk-cpace-prs-salt-v1";

/// The libsodium Argon2id13 INTERACTIVE cost parameters (R-P1) — phone-safe
/// (Android/iOS viewers derive this too). FIXED FOREVER: the controlled side's
/// at-rest PRS and the viewer's freshly-derived PRS must agree, so changing these
/// would break every stored credential. (OpsLimit(2) / MemLimit(64 MiB) are exactly
/// `crypto_pwhash_argon2id_OPSLIMIT_INTERACTIVE` / `..._MEMLIMIT_INTERACTIVE`.)
const CPACE_PRS_OPSLIMIT: usize = 2;
const CPACE_PRS_MEMLIMIT: usize = 64 * 1024 * 1024;

/// Derive the raw 32 bytes of the CPace PRS:
///   `Argon2id( NFC(password), salt = SHA256(CPACE_PRS_SALT_DSI)[..16] )`.
/// `None` when the password is empty after NFC normalization (no shared secret ⇒ the
/// handshake fails closed, R-S9), or on the practically-impossible Argon2id failure.
/// This is the SINGLE source of truth for the PRS bytes — both the base64 PRS string
/// and the at-rest storage are built from it.
fn derive_cpace_prs_raw(password: &str) -> Option<[u8; PERMANENT_PASSWORD_H1_LEN]> {
    use sodiumoxide::crypto::pwhash::argon2id13::{
        derive_key, MemLimit, OpsLimit, Salt, SALTBYTES,
    };
    // R-P1: the IDENTICAL NFC (no case-fold) normalization the CPace path applies to
    // the password before the PAKE — so the Argon2id input and the PAKE input are the
    // same bytes. Empty after normalization ⇒ no credential (R-S9).
    let nfc_pwd = pake::nfc_normalize(password);
    if nfc_pwd.is_empty() {
        return None;
    }
    // salt = SHA256(CPACE_PRS_SALT_DSI)[..16]  (16 == crypto_pwhash_argon2id_SALTBYTES) —
    // a FIXED global constant, identical in every build (R-P1), so both ends agree with no
    // salt exchange and nothing per-box enters the derivation.
    let mut hasher = Sha256::new();
    hasher.update(CPACE_PRS_SALT_DSI);
    let digest = hasher.finalize();
    let mut salt = Salt([0u8; SALTBYTES]);
    salt.0.copy_from_slice(&digest[..SALTBYTES]);
    let mut out = [0u8; PERMANENT_PASSWORD_H1_LEN];
    derive_key(
        &mut out,
        nfc_pwd.as_slice(),
        &salt,
        OpsLimit(CPACE_PRS_OPSLIMIT),
        MemLimit(CPACE_PRS_MEMLIMIT),
    )
    .ok()?;
    Some(out)
}

/// R-P1: the CPace PRS as the fixed ASCII string both ends feed to the balanced PAKE
/// as the shared secret:
///   `base64_Original( Argon2id( NFC(password), SHA256(CPACE_PRS_SALT_DSI)[..16] ) )`.
/// The controlled side derives it at provisioning (`--password`); the viewer derives it
/// from the typed password at connect time — both reach the IDENTICAL PRS from the
/// password alone (R-P1), with nothing per-box to distribute or pin. `None` on an empty
/// password (the handshake then has no shared secret and fails closed, R-S9).
pub fn derive_cpace_prs(password: &str) -> Option<String> {
    let raw = derive_cpace_prs_raw(password)?;
    Some(base64::encode(raw, base64::Variant::Original))
}

/// R-P1: build BOTH at-rest forms of the permanent-password credential from ONE
/// Argon2id derivation, so neither the plaintext nor any fast (SHA256) hash of the
/// password is EVER written to disk:
///   - `.0` → `config.password`: the PRS's raw 32 bytes in the legacy hashed-storage
///            envelope (machine-UUID-encrypted). The Argon2id output simply REPLACES
///            the old SHA256 `h1` inside the exact same envelope, so all the "is a
///            password set" / load / store / service-sync machinery keeps working
///            unchanged — only the 32 bytes inside are now memory-hard, never a fast
///            hash, never the plaintext.
///   - `.1` → `config.password_prs`: the base64 PRS string the CPace handshake reads
///            live (`read_permanent_password_prs`), machine-UUID-encrypted.
/// `None` on an empty password or a derivation/encoding failure.
pub(super) fn derive_permanent_password_storages(password: &str) -> Option<(String, String)> {
    let raw = derive_cpace_prs_raw(password)?;
    let password_storage = encode_permanent_password_encrypted_storage_from_h1(&raw)?;
    let prs_string = base64::encode(raw, base64::Variant::Original);
    let prs_storage = encrypt_permanent_password_prs_storage(&prs_string)?;
    Some((password_storage, prs_storage))
}

/// Accept an explicit clear or the canonical base64 representation of one PRS.
pub(super) fn validate_permanent_password_prs(prs: &str) -> Result<(), &'static str> {
    if prs.is_empty() {
        return Ok(());
    }
    // Admit the fixed padded representation before decoding can allocate from its length.
    if prs.len() != (PERMANENT_PASSWORD_H1_LEN + 2) / 3 * 4 {
        return Err("value");
    }
    let mut decoded = base64::decode(prs.as_bytes(), base64::Variant::Original)
        .map_err(|_| "encoding")?;
    let mut canonical = base64::encode(&decoded, base64::Variant::Original).into_bytes();
    let valid = decoded.len() == PERMANENT_PASSWORD_H1_LEN && canonical.as_slice() == prs.as_bytes();
    sodiumoxide::utils::memzero(&mut decoded);
    sodiumoxide::utils::memzero(&mut canonical);
    if valid { Ok(()) } else { Err("value") }
}

/// R-P1: store the memory-hard CPace PRS (the Argon2id base64 string from
/// `derive_cpace_prs`) at rest — encrypted under the same machine-UUID wrapper as the
/// hashed storage (R-S9). NOT the plaintext (the wrapper is harmless on a hash). The
/// CPace handshake reads it live; an empty result means there is no usable credential.
pub(super) fn encrypt_permanent_password_prs_storage(prs: &str) -> Option<String> {
    validate_permanent_password_prs(prs).ok()?;
    encrypt_permanent_password_storage(prs)
}

pub(super) fn decrypt_permanent_password_prs_storage(storage: &str) -> Option<String> {
    require_permanent_password_prs(decrypt_permanent_password_storage(storage)?)
}

/// Whether `storage`, in either form, was sealed with this key.
#[cfg(any(target_os = "linux", test))]
pub(super) fn is_sealed_with(storage: &str, storage_key: &[u8]) -> bool {
    let open = |sealed: &[u8]| crate::password_security::open(sealed, storage_key.to_vec());
    open_permanent_password_storage(storage, open).is_some()
}

/// Opens a PRS that was sealed when this machine had another storage key.
pub(super) fn open_permanent_password_prs_storage_with(
    storage: &str,
    storage_key: Vec<u8>,
) -> Option<String> {
    require_permanent_password_prs(open_permanent_password_storage(storage, |sealed| {
        crate::password_security::open(sealed, storage_key)
    })?)
}

fn require_permanent_password_prs(plaintext: String) -> Option<String> {
    if validate_permanent_password_prs(&plaintext).is_err() {
        sodiumoxide::utils::memzero(&mut plaintext.into_bytes());
        return None;
    }
    Some(plaintext)
}

pub fn decode_permanent_password_h1_from_storage(
    storage: &str,
) -> Option<[u8; PERMANENT_PASSWORD_H1_LEN]> {
    let hashed_storage = decrypt_permanent_password_storage(storage)?;
    decode_permanent_password_h1_from_hashed_storage(&hashed_storage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_permanent_password_h1_storage_roundtrip() {
        let salt = "salt123";
        let password = "p@ssw0rd";
        let h1 = compute_permanent_password_h1(password, salt);
        let stored = encode_permanent_password_storage_from_h1(&h1);
        assert!(stored.starts_with(PERMANENT_PASSWORD_HASH_PREFIX));
        assert!(is_permanent_password_hashed_storage(&stored));
        let decoded = decode_permanent_password_h1_from_hashed_storage(&stored).unwrap();
        assert_eq!(&decoded[..], &h1[..]);
    }

    #[test]
    fn test_permanent_password_encrypted_storage_uses_01_outer_and_00_inner() {
        let h1 = compute_permanent_password_h1("p@ssw0rd", "salt123");
        let storage = encode_permanent_password_encrypted_storage_from_h1(&h1).unwrap();

        assert!(storage.starts_with(PERMANENT_PASSWORD_ENC_VERSION));
        assert!(!is_permanent_password_hashed_storage(&storage));

        let inner = decrypt_permanent_password_storage(&storage).unwrap();
        assert!(inner.starts_with(PERMANENT_PASSWORD_HASH_PREFIX));
        assert_eq!(
            decode_permanent_password_h1_from_storage(&storage),
            Some(h1)
        );
    }

    #[test]
    fn prs_storage_reconstructs_from_password_storage() {
        // config.password (the storage envelope) and config.password_prs both encode the
        // SAME 32 PRS bytes, so any credential snapshot that carries ONLY `storage` can
        // rebuild the live PRS from it. Prove the reconstruction is byte-identical to
        // deriving the PRS straight from the original password.
        let password = "correct horse battery staple";
        let (storage, _prs_storage) = derive_permanent_password_storages(password).unwrap();
        let raw = decode_permanent_password_h1_from_storage(&storage).unwrap();
        let reconstructed_prs = base64::encode(raw, base64::Variant::Original);
        assert_eq!(reconstructed_prs, derive_cpace_prs(password).unwrap());
        // …and the rebuilt at-rest PRS storage decrypts back to that same PRS string.
        let prs_storage = encrypt_permanent_password_prs_storage(&reconstructed_prs).unwrap();
        assert_eq!(
            decrypt_permanent_password_prs_storage(&prs_storage).as_deref(),
            Some(reconstructed_prs.as_str())
        );
    }
}
