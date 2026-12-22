//! libsodium starts with default implementations, and `sodium_init` replaces them with the fastest ones for the
//! CPU. Both must give the same bytes, or stored credentials and sessions with older versions would break.
//! This file holds a single test, because only the first library calls of a process still use the defaults.
//!
//! The derived keys come from libargon2 (libs/hbb_common/tests/prs_derivation.rs describes that run), with the
//! salt and cost of the production password derivation. The sealed message comes from a separate implementation
//! of XSalsa20-Poly1305, checked with libsodium's published vector. It is long enough for the widest code paths.

use libc::{c_char, c_int, c_uchar, c_ulonglong};
use libsodium_sys as guarded;

/// The same functions, called without the initialization that the crate adds.
mod bare {
    use super::*;

    extern "C" {
        pub fn sodium_init() -> c_int;
        pub fn crypto_pwhash_argon2id(
            out: *mut c_uchar, outlen: c_ulonglong, passwd: *const c_char, passwdlen: c_ulonglong,
            salt: *const c_uchar, opslimit: c_ulonglong, memlimit: usize, alg: c_int,
        ) -> c_int;
        pub fn crypto_secretbox_easy(
            c: *mut c_uchar, m: *const c_uchar, mlen: c_ulonglong, n: *const c_uchar, k: *const c_uchar,
        ) -> c_int;
        pub fn crypto_secretbox_open_easy(
            m: *mut c_uchar, c: *const c_uchar, clen: c_ulonglong, n: *const c_uchar, k: *const c_uchar,
        ) -> c_int;
        pub fn crypto_hash_sha256(out: *mut c_uchar, in_: *const c_uchar, inlen: c_ulonglong) -> c_int;
    }
}

const SALT: [u8; 16] = 0xcc1a0573d033aeb63a1bb30380abe0c5_u128.to_be_bytes();
const DERIVED: [(&str, &str); 2] = [
    ("Password", "2ffa8dd4d9e16fb6f2f09d12d75a4d248ade1e5d2c51ffcaed3377d7b4bc7708"),
    ("Caf\u{e9}", "16bc39352f7f4ffe4d39f2f6d00b5d5b43af03a6b0f8907670e052dc1e543a64"),
];
const MESSAGE_LEN: usize = 4113;
const SEALED_TAG: &str = "f5d001da8d7238c39e8fe1131992d311";
const SEALED_SHA256: &str = "57de48f2ca4c02d1209214a28f909cae38999591cf3bdffc633896cea3d5c44d";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

macro_rules! check_vectors {
    ($library:ident) => {
        for (password, expected) in DERIVED {
            let mut key = [0u8; 32];
            let status = unsafe {
                $library::crypto_pwhash_argon2id(
                    key.as_mut_ptr(), key.len() as _, password.as_ptr().cast(), password.len() as _,
                    SALT.as_ptr(), 2, 64 * 1024 * 1024, guarded::crypto_pwhash_argon2id_ALG_ARGON2ID13 as _,
                )
            };
            assert_eq!((status, hex(&key).as_str()), (0, expected), "{password}");
        }

        let key: Vec<u8> = (0..32).collect();
        let nonce: Vec<u8> = (100..124).collect();
        let message: Vec<u8> = (0..MESSAGE_LEN).map(|index| (index % 251) as u8).collect();
        let (mut sealed, mut digest) = (vec![0u8; MESSAGE_LEN + 16], [0u8; 32]);
        let mut opened = vec![0u8; MESSAGE_LEN];
        unsafe {
            assert_eq!(0, $library::crypto_secretbox_easy(
                sealed.as_mut_ptr(), message.as_ptr(), message.len() as _, nonce.as_ptr(), key.as_ptr()));
            assert_eq!(0, $library::crypto_hash_sha256(digest.as_mut_ptr(), sealed.as_ptr(), sealed.len() as _));
            assert_eq!(0, $library::crypto_secretbox_open_easy(
                opened.as_mut_ptr(), sealed.as_ptr(), sealed.len() as _, nonce.as_ptr(), key.as_ptr()));
        }
        assert_eq!((hex(&sealed[..16]).as_str(), hex(&digest).as_str()), (SEALED_TAG, SEALED_SHA256));
        assert_eq!(opened, message);
        sealed[MESSAGE_LEN] ^= 1;
        assert_eq!(-1, unsafe { $library::crypto_secretbox_open_easy(
            opened.as_mut_ptr(), sealed.as_ptr(), sealed.len() as _, nonce.as_ptr(), key.as_ptr()) });
    };
}

#[test]
fn default_and_selected_implementations_give_the_same_bytes() {
    check_vectors!(bare);
    // These threads race for the call that initializes the library.
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                check_vectors!(guarded);
            });
        }
    });
    assert_eq!(unsafe { bare::sodium_init() }, 1, "the guarded calls did not initialize the library");
}
