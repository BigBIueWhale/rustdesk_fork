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

/// Everything that lies in the folder, as one text.
fn texts(folder: &Path) -> String {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
    entries.map(|path| if path.is_dir() { texts(&path) } else { fs::read_to_string(path).unwrap() }).collect()
}

#[test]
fn a_stick_gets_the_settings_but_no_password() {
    in_private_process("config::memory_tests::a_stick_gets_the_settings_but_no_password", |root| {
        let folder = root.join("RustDesk Viewer settings");
        // Somebody has put a password there by hand, and something else that is none of our business.
        fs::create_dir_all(folder.join(PEERS)).unwrap();
        let known = PeerConfig::path(ID);
        let on_stick = folder.join(PEERS).join(known.file_name().unwrap());
        fs::write(&on_stick, "password_prs = [1, 2, 3]\n[options]\nalias = 'mine'\n[info]\nplatform = 'Linux'\n").unwrap();
        fs::write(folder.join(PEERS).join("broken.toml"), "= = =").unwrap();
        fs::write(folder.join("letter.txt"), "to my aunt").unwrap();
        fs::write(folder.join("OtherApp.toml"), "id = 'x'").unwrap();

        keep_nothing().unwrap();
        assert_eq!(settings_beside(), SettingsBeside::Impossible);
        assert!(keep_settings_beside(true).is_err());
        look_beside(&root.join("rustdesk-viewer.exe"));
        assert_eq!(settings_beside(), SettingsBeside::Yes);
        assert_eq!(PeerConfig::peers(None).len(), 1);
        assert_eq!(PeerConfig::read_option(ID, "alias").unwrap(), "mine");
        assert!(!PeerConfig::credential_status(ID).unwrap().has_saved_prs);

        // From here on it follows, and what is secret stays in memory.
        let secret = b"a very secret value".to_vec();
        let mut computer = PeerConfig::load_for_write(ID).unwrap();
        computer.password_prs = secret.clone();
        computer.store(ID).unwrap();
        PeerConfig::set_option(ID, "alias", "other name".into()).unwrap();
        let ticket: crate::cpace::Ticket = [7; std::mem::size_of::<crate::cpace::Ticket>()];
        LocalConfig::set_ticket(ID, Some(ticket)).unwrap();
        LocalConfig::set_option("theme".into(), "dark".into()).unwrap();
        Config::set_option("audio-input".into(), "microphone".into()).unwrap();
        UserDefaultConfig::set_option(keys::OPTION_VIEW_STYLE.into(), "adaptive".into()).unwrap();
        let texts = || texts(&folder);
        for kept in ["other name", "dark", "microphone", "adaptive", "to my aunt"] {
            assert!(texts().contains(kept), "{kept}");
        }
        assert_eq!(PeerConfig::load(ID).unwrap().password_prs, secret);
        assert_eq!(LocalConfig::get_ticket(ID), Some(ticket));
        assert!(!texts().contains("password") && !texts().contains("ticket"));

        // Another copy with the same stick reads them, but does not write. Only one of the two can hold the lock.
        let lock = fs::File::open(folder.join("in use")).unwrap();
        let is_free = || {
            use std::os::unix::io::AsRawFd;
            unsafe { crate::libc::flock(lock.as_raw_fd(), crate::libc::LOCK_EX | crate::libc::LOCK_NB) == 0 }
        };
        assert!(!is_free());

        // The stick is gone for a while. What was missed comes with the next change.
        let away = root.join("away");
        fs::rename(&folder, &away).unwrap();
        fs::write(&folder, "in the way").unwrap();
        LocalConfig::set_option("theme".into(), "light".into()).unwrap();
        assert_eq!(settings_beside(), SettingsBeside::Failed);
        PeerConfig::remove(ID).unwrap();
        assert_eq!(settings_beside(), SettingsBeside::Failed);
        fs::remove_file(&folder).unwrap();
        fs::rename(&away, &folder).unwrap();
        assert!(on_stick.exists());
        Config::set_option("audio-input".into(), String::new()).unwrap();
        assert_eq!(settings_beside(), SettingsBeside::Yes);
        assert!(texts().contains("light") && !texts().contains("dark"));
        assert!(!on_stick.exists() && texts().contains("to my aunt"));

        keep_settings_beside(false).unwrap();
        assert_eq!(settings_beside(), SettingsBeside::No);
        assert!(is_free());
        LocalConfig::set_option("theme".into(), "dark".into()).unwrap();
        assert!(texts().contains("to my aunt") && !texts().contains("dark") && !texts().contains("light"));
        drop(lock);

        // Another one has it, and then it is free.
        keep_settings_beside(true).unwrap();
        assert_eq!(settings_beside(), SettingsBeside::Yes);
        assert!(texts().contains("dark"));
    });
}

#[test]
fn the_second_copy_leaves_the_stick_to_the_first() {
    in_private_process("config::memory_tests::the_second_copy_leaves_the_stick_to_the_first", |root| {
        use std::os::unix::io::AsRawFd;

        let folder = root.join("RustDesk Viewer settings");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join(Config2::file().file_name().unwrap()), "[options]\naudio-input = 'first'\n").unwrap();
        let first = fs::File::create(folder.join("in use")).unwrap();
        assert_eq!(unsafe { crate::libc::flock(first.as_raw_fd(), crate::libc::LOCK_EX) }, 0);

        keep_nothing().unwrap();
        look_beside(&root.join("rustdesk-viewer.exe"));
        assert_eq!(settings_beside(), SettingsBeside::OfAnotherCopy);
        assert_eq!(Config::get_option("audio-input"), "first");
        Config::set_option("audio-input".into(), "second".into()).unwrap();
        assert_eq!(Config::get_option("audio-input"), "second");
        assert!(keep_settings_beside(false).is_ok());
        assert!(texts(&folder).contains("first") && !texts(&folder).contains("second"));

        drop(first);
        keep_settings_beside(true).unwrap();
        assert_eq!(settings_beside(), SettingsBeside::Yes);
        assert!(texts(&folder).contains("second"));
    });
}
