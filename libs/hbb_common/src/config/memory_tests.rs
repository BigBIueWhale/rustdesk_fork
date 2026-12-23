use super::{option_tests::in_private_process, *};
use crate::libc;

#[path = "no_file_changes.rs"]
mod no_file_changes;

const ID: &str = "192.0.2.7";
const LONG: &str = "a-computer-with-a-name-that-is-longer-than-the-file-systems-of-some-old-phones-can-hold-in-one-name\
    -and-therefore-gets-a-file-with-a-short-name.example";

/// What the installed program has left in the same account.
fn installed_settings() -> Vec<(PathBuf, String)> {
    let files = vec![
        (Config::file(), "password_prs = 'installed'\nsalt = 'installed'\n".to_owned()),
        (last_password::file(), "password_prs = 'installed'\n".to_owned()),
        (Config2::file(), "[options]\naudio-input = 'installed'\n".to_owned()),
        (Config::file_("_local"), "remote_id = 'installed'\nfav = ['installed']\n[options]\nlang = 'installed'\n".to_owned()),
        (Config::file_("_default"), "[options]\nview_style = 'adaptive'\n".to_owned()),
        (PeerConfig::path(ID), "[options]\nalias = 'installed'\n[info]\nplatform = 'Linux'\n".to_owned()),
    ];
    for (path, text) in &files {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    files
}

#[test]
fn a_program_that_keeps_nothing_changes_no_file() {
    in_private_process("config::memory_tests::a_program_that_keeps_nothing_changes_no_file", |_| {
        let installed = installed_settings();
        keep_nothing().unwrap();
        no_file_changes::forbid();
        assert!(keeps_nothing());

        // Nothing of the installed program is in use here.
        assert_eq!(Config::get_option("audio-input"), "");
        assert_eq!(LocalConfig::get_remote_id(), "");
        assert!(LocalConfig::get_fav().is_empty());
        assert_eq!(UserDefaultConfig::get_option(keys::OPTION_VIEW_STYLE), "original");
        assert!(!PeerConfig::exists(ID) && PeerConfig::peers(None).is_empty());
        assert!(matches!(Config::read_permanent_password_prs(), PermanentPasswordPrsRead::Empty));

        Config::set_option("audio-input".into(), "microphone".into()).unwrap();
        assert_eq!(Config::get_option("audio-input"), "microphone");
        Config::reload_options().unwrap();
        assert_eq!(Config::get_option("audio-input"), "microphone");
        Config::set_option("audio-input".into(), String::new()).unwrap();
        assert_eq!(Config::get_option("audio-input"), "");

        LocalConfig::set_remote_id(ID).unwrap();
        LocalConfig::set_kb_layout_type("ISO".into()).unwrap();
        LocalConfig::set_option("theme".into(), "dark".into()).unwrap();
        LocalConfig::set_flutter_option("window".into(), "wide".into()).unwrap();
        LocalConfig::set_favorites(vec![ID.into(), LONG.into()], true).unwrap();
        LocalConfig::set_favorites(vec![ID.into()], false).unwrap();
        assert_eq!(LocalConfig::get_remote_id(), ID);
        assert_eq!(LocalConfig::get_kb_layout_type(), "ISO");
        assert_eq!(LocalConfig::get_option_from_file("theme"), "dark");
        assert_eq!(LocalConfig::get_flutter_option("window"), "wide");
        assert_eq!(LocalConfig::get_fav(), [LONG]);
        let ticket: crate::cpace::Ticket = [7; std::mem::size_of::<crate::cpace::Ticket>()];
        LocalConfig::set_ticket(ID, Some(ticket)).unwrap();
        assert_eq!(LocalConfig::get_ticket(ID), Some(ticket));
        LocalConfig::set_ticket(ID, None).unwrap();
        assert_eq!(LocalConfig::get_ticket(ID), None);

        UserDefaultConfig::set_option(keys::OPTION_VIEW_STYLE.into(), "adaptive".into()).unwrap();
        assert_eq!(UserDefaultConfig::get_option(keys::OPTION_VIEW_STYLE), "adaptive");

        for id in [LONG, ID] {
            let mut computer = PeerConfig::load_for_write(id).unwrap();
            assert_eq!(computer.view_style, "adaptive");
            computer.password_prs = b"derived".to_vec();
            computer.info.platform = "Linux".into();
            computer.store(id).unwrap();
            assert!(PeerConfig::exists(id));
        }
        PeerConfig::set_option(ID, "alias", "mine".into()).unwrap();
        assert_eq!(PeerConfig::read_option(ID, "alias").unwrap(), "mine");
        assert_eq!(PeerConfig::load(ID).unwrap().password_prs, b"derived");
        assert_eq!(PeerConfig::id_of("192.0.2.7:21118"), ID);
        let known = || PeerConfig::peers(None).into_iter().map(|(id, ..)| id).collect::<Vec<_>>();
        assert_eq!(known(), [ID, LONG], "the last one comes first");
        PeerConfig::set_option(LONG, "alias", "other".into()).unwrap();
        assert_eq!(known(), [LONG, ID]);
        let transfer = TransferSerde { write_jobs: vec!["job".into()], read_jobs: vec![] };
        PeerConfig::set_transfer(ID, &transfer).unwrap();
        assert_eq!(PeerConfig::load(ID).unwrap().transfer, transfer);
        PeerConfig::add_port_forward(ID, &(8000, "localhost".into(), 80)).unwrap();
        assert!(PeerConfig::remove_port_forward(ID, 8000).unwrap().is_empty());
        assert!(PeerConfig::credential_status(ID).unwrap().has_saved_prs);
        PeerConfig::forget_password(ID).unwrap();
        assert!(!PeerConfig::credential_status(ID).unwrap().has_saved_prs);
        PeerConfig::remove(ID).unwrap();
        assert_eq!(known(), [LONG]);

        // Nobody can control this computer with it.
        assert!(Config::set_permanent_password_persisted("a password").is_err());
        assert!(Config::initialize_linux_service_owned_root_from_home("/root".into()).is_err());

        crate::init_log(false, "viewer");
        assert_eq!(log::max_level(), log::LevelFilter::Off);
        for (path, text) in installed {
            assert_eq!(fs::read_to_string(path).unwrap(), text);
        }
    });
}

#[test]
fn settings_that_are_in_use_stay_in_use() {
    in_private_process("config::memory_tests::settings_that_are_in_use_stay_in_use", |_| {
        installed_settings();
        assert_eq!(Config::get_option("audio-input"), "installed");
        assert!(keep_nothing().is_err());
        assert!(!keeps_nothing());
        LocalConfig::set_remote_id(ID).unwrap();
        assert!(fs::read_to_string(Config::file_("_local")).unwrap().contains(ID));
    });
}

#[test]
fn a_service_keeps_its_settings() {
    in_private_process("config::memory_tests::a_service_keeps_its_settings", |_| {
        Config::initialize_linux_service_owned_root_from_home("/root".into()).unwrap();
        assert!(keep_nothing().is_err());
        assert!(!keeps_nothing());
    });
}
