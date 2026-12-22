//! A saved choice that protects the user is never replaced by a default because of an error.

use super::{option_tests::in_private_process, *};
use std::os::unix::fs::PermissionsExt;

const HOST: &str = "192.0.2.41";

fn write(path: &Path, bytes: &[u8], mode: u32) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn saved_credential() -> Vec<u8> {
    let file: toml::Value =
        toml::from_str(&fs::read_to_string(PeerConfig::path(HOST)).unwrap()).unwrap();
    let bytes = file.get("password_prs").unwrap().as_array().unwrap();
    bytes
        .iter()
        .map(|byte| byte.as_integer().unwrap() as u8)
        .collect()
}

#[test]
fn unreadable_settings_are_named_and_stay() {
    const NAME: &str = "config::host_settings_tests::unreadable_settings_are_named_and_stay";
    in_private_process(NAME, |_| {
        UserDefaultConfig::set_option("disable_clipboard".into(), "Y".into()).unwrap();
        let mut saved = PeerConfig::load(HOST).unwrap();
        assert!(
            saved.disable_clipboard.v,
            "a new host has the user's defaults"
        );
        saved.view_only.v = true;
        saved.store(HOST).unwrap();

        let file = PeerConfig::path(HOST);
        let healthy = fs::read(&file).unwrap();
        for (broken, mode) in [
            (&b"view_only = "[..], 0o600),
            (&b"\xff\xfe"[..], 0o600),
            (&healthy[..], 0o000),
        ] {
            write(&file, broken, mode);
            for refusal in [
                PeerConfig::load(HOST).unwrap_err().to_string(),
                PeerConfig::load_for_write(HOST).unwrap_err().to_string(),
                PeerConfig::set_option(HOST, "alias", "lost".into())
                    .unwrap_err()
                    .to_string(),
            ] {
                assert!(refusal.contains(file.to_str().unwrap()), "{}", refusal);
            }
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(fs::read(&file).unwrap(), broken, "the file must stay");
            write(&file, &healthy, 0o600);
            assert_eq!(PeerConfig::load(HOST).unwrap(), saved);
        }
    });
}

/// One damaged file must not touch the hosts whose own files say what protects the user.
#[test]
fn damaged_defaults_matter_only_where_a_host_relies_on_them() {
    const NAME: &str =
        "config::host_settings_tests::damaged_defaults_matter_only_where_a_host_relies_on_them";
    in_private_process(NAME, |_| {
        let mut saved = PeerConfig::load(HOST).unwrap();
        saved.view_only.v = true;
        saved.store(HOST).unwrap();
        let defaults = Config::file_("_default");
        write(&defaults, b"[options", 0o600);

        assert!(PeerConfig::load(HOST).unwrap().view_only.v);
        PeerConfig::set_option(HOST, "alias", "saved".into()).unwrap();
        assert_eq!(PeerConfig::read_option(HOST, "alias").unwrap(), "saved");

        let refusal = PeerConfig::load("192.0.2.42").unwrap_err().to_string();
        assert!(refusal.contains(defaults.to_str().unwrap()), "{}", refusal);
        write(
            &PeerConfig::path(HOST),
            b"[options]\nalias = 'old'\n",
            0o600,
        );
        assert!(
            PeerConfig::load(HOST).is_err(),
            "an older file relies on them"
        );
    });
}

#[test]
fn defaults_that_were_never_read_do_not_stand_in() {
    const NAME: &str = "config::host_settings_tests::defaults_that_were_never_read_do_not_stand_in";
    in_private_process(NAME, |_| {
        let defaults = Config::file_("_default");
        write(&defaults, b"[options", 0o600);
        assert_eq!(UserDefaultConfig::get_option("view_only"), "");
        assert!(PeerConfig::load(HOST).is_err());

        // `read` would still give the value above for a second.
        write(&defaults, b"[options]\nview_only = 'Y'\n", 0o600);
        assert!(PeerConfig::load(HOST).unwrap().view_only.v);
    });
}

#[test]
fn an_undecryptable_credential_is_missing_but_stays_in_the_file() {
    const NAME: &str =
        "config::host_settings_tests::an_undecryptable_credential_is_missing_but_stays_in_the_file";
    in_private_process(NAME, |_| {
        let foreign = format!("00{}", base64::encode([7u8; 64], base64::Variant::Original));
        let file = toml::to_string(&HashMap::from([("password_prs", foreign.as_bytes())])).unwrap();
        let path = PeerConfig::path(HOST);

        write(&path, file.as_bytes(), 0o600);
        let config = PeerConfig::load(HOST).unwrap();
        assert!(config.password_prs.is_empty() && config.has_undecryptable_credential());
        PeerConfig::set_option(HOST, "alias", "kept".into()).unwrap();
        assert_eq!(saved_credential(), foreign.as_bytes());

        PeerConfig::forget_password(HOST).unwrap();
        assert!(saved_credential().is_empty());
        assert!(!PeerConfig::load(HOST)
            .unwrap()
            .has_undecryptable_credential());

        write(&path, file.as_bytes(), 0o600);
        let mut config = PeerConfig::load(HOST).unwrap();
        config.password_prs = b"entered-again".to_vec();
        config.store(HOST).unwrap();
        let config = PeerConfig::load(HOST).unwrap();
        assert_eq!(config.password_prs, b"entered-again");
        assert!(!config.has_undecryptable_credential());
    });
}
