# For somebody who reviews the cryptography

**Nobody independent has reviewed it yet.** [R-V3](../requirements.html#R-V3) asks for that. What exists is not a substitute: the tests of this
repository, the reviews of the project itself, and a
[review by an AI](https://github.com/BigBIueWhale/rustdesk_fork/blob/57bcb529e0fa7477bb8a5ed542e013dfbb7bb56f/docs/CRYPTO-AUDIT-2026-07-02.md) of an
earlier design, which found the construction sound. Parts of that design have changed since.

This page says what there is to review, where it is, and what we are least sure of.

## What to review

One exact, public commit of this repository, complete. Please name it in your report, with the versions of the compilers and of the libraries that
you looked at, and publish the report with every finding. We publish our answer to each one.

The specification is section [10](../requirements.html#pake) and section [6](../requirements.html#tcp) of `requirements.html`. It is meant to be
enough for an implementation of your own, and it contains test values for every step. We would like to know where it is not.

The construction is fixed to [draft-irtf-cfrg-cpace-21](https://datatracker.ietf.org/doc/html/draft-irtf-cfrg-cpace-21), suite
`CPACE-RISTR255-SHA512`. Its vectors come from the
[tag of the same name](https://github.com/cfrg/draft-irtf-cfrg-cpace/tree/draft-irtf-cfrg-cpace-21), commit
`8fb4056e1b9201927d9f651b9970d9d5660c7892`.

## What we chose ourselves

These parts are not covered by the published vectors or by the proof as it stands:

- **From the password to the PRS.** NFC, then Argon2id with a fixed public salt. NFC is our own code with fixed memory, on the tables of
  `unicode-normalization`. It deliberately does not do what RFC 8265 also asks for.
- **Symmetric transcript with fixed roles.** The draft has a form for each; we use the symmetric one and check the role of the other side
  explicitly.
- **The confirmation.** The construction is that of the draft, but no published value covers it.
- **The channel identifier** with the name of the fork and a constant port, **and the labels** for the two session keys.
- **The refusal and the ticket**, which are sent without protection beside the exchange. They must not help anybody to test passwords, and must
  not change the exchange.
- **The encryption of the frames**: two keys, one counter for each direction, NaCl `secretbox`.

## Where it is

### Password and PRS

- `libs/hbb_common/src/config/permanent_password.rs`: `derive_cpace_prs_raw`, `derive_cpace_prs`, and how the value is stored
- `libs/pake/src/lib.rs`: `nfc_normalize` and what it calls
- `src/client.rs`: `key_initiator`, where a typed password and a remembered value part
- `src/server.rs`: `authenticate_tcp_stream`, where a change of the password during an exchange must be noticed

### Exchange

- `libs/pake/src/lib.rs`: `derive_generator`, `compute_isk`, `derive_session_keys`, `derive_mac_key`, `compute_tag`, `verify_tag`,
  `sample_scalar`, `decompress`, and the states `Initiator`, `InitiatorAwaitConfirm`, `Responder`, `ResponderAwaitConfirm`.
  [Its README](../libs/pake/README.md) is a map
- `libs/hbb_common/src/cpace.rs`: the messages, their order, lengths and deadlines
- `libs/hbb_common/protos/message.proto`: `Cpace` and its parts
- `src/direct_service/guesses.rs`: who may try a password, and the tickets
- `src/direct_service/prekey_admission.rs`: what a stranger can use up

### Key derivation and encrypted frame lifecycle

- `libs/hbb_common/src/cpace.rs`: `cipher_nonce`, `SealCipher`, `OpenCipher`
- `libs/hbb_common/src/tcp.rs`: `FramedStream`, `SecretboxCodec`, `writer_task`: the switch from the exchange to encrypted frames, the order of
  encrypting and sending, and what happens after an error or an interruption
- `src/server/connection.rs`: the one place where `self.authorized` becomes true

### Tests

`libs/pake/src/tests.rs` and `timing_tests.rs`, `libs/cpace_it`, `libs/config_it/tests/prs_derivation.rs`, `libs/libsodium-sys/tests/vectors.rs`

### Libraries

`curve25519-dalek` 4.1.3, `sha2`, `hkdf`, `hmac`, `subtle`, `zeroize`, `unicode-normalization` and `sodiumoxide` at the versions in `Cargo.lock`.
`libs/libsodium-sys` binds libsodium 1.0.22, which is built from source ([NATIVE-CODEC-WATCH.md](NATIVE-CODEC-WATCH.md)).

## Questions that matter most to us

1. Can anybody who does not know the password get further than one guess for each connection, or test guesses without the host?
2. Can one side be made to accept its own messages, those of an earlier exchange, or those of another connection?
3. Is there any way, also after an error, an interruption or a changed password, in which a key or a counter is used twice, or data is processed
   before both sides have confirmed?
4. Do the compiled programs take the same time for all secret values, on x86-64 and on arm64? Our measurements cannot prove it.
5. Are secrets wiped on every way out?
6. Can a stranger use up the guesses or the place of the owner?
