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

fn chosen_proxy_now() -> Result<Option<crate::proxy::Proxy>, crate::proxy::ProxyError> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(chosen_proxy())
}

#[test]
fn a_damaged_choice_of_a_proxy_on_the_stick_does_not_lead_around_it() {
    in_private_process("config::memory_tests::a_damaged_choice_of_a_proxy_on_the_stick_does_not_lead_around_it", |root| {
        // The installed program has one as well, which is none of the viewer's business.
        let installed = Config::file_("_proxy");
        fs::create_dir_all(installed.parent().unwrap()).unwrap();
        fs::write(&installed, "address = 'socks5://installed.example:1'").unwrap();
        let folder = root.join("RustDesk Viewer settings");
        fs::create_dir(&folder).unwrap();
        let on_the_stick = folder.join(installed.file_name().unwrap());
        fs::write(&on_the_stick, "address = 'socks5://gate").unwrap();
        keep_nothing().unwrap();
        assert!(!is_behind_proxy() && chosen_proxy_now().unwrap().is_none());
        look_beside(&root.join("rustdesk-viewer.exe"), true);
        assert!(is_behind_proxy());
        assert!(chosen_proxy_now().err().unwrap().needs_user());
        choose_proxy("", "", None).unwrap();
        assert!(!is_behind_proxy() && chosen_proxy_now().unwrap().is_none() && !on_the_stick.exists());
        assert!(fs::read_to_string(&installed).unwrap().contains("installed.example"));
    });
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
    // A file that was replaced can come in another place.
    let mut entries: Vec<_> = fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    entries.sort();
    entries.into_iter().map(|path| if path.is_dir() { texts(&path) } else { fs::read_to_string(path).unwrap() }).collect()
}

#[test]
fn a_stick_gets_the_settings_but_no_password() {
    in_private_process("config::memory_tests::a_stick_gets_the_settings_but_no_password", |root| {
        let folder = root.join("RustDesk Viewer settings");
        // Somebody has put a password there by hand, and something else that is none of our business.
        fs::create_dir_all(folder.join(PEERS)).unwrap();
        let known = PeerConfig::path(ID);
        let on_stick = folder.join(PEERS).join(known.file_name().unwrap());
        fs::write(&on_stick, "password_prs = [1, 2, 3]\nsystem_password = [4, 5, 6]\n[options]\nalias = 'mine'\n[info]\nplatform = 'Linux'\n").unwrap();
        fs::write(folder.join(PEERS).join("broken.toml"), "= = =").unwrap();
        fs::write(folder.join("letter.txt"), "to my aunt").unwrap();
        fs::write(folder.join("OtherApp.toml"), "id = 'x'").unwrap();

        keep_nothing().unwrap();
        assert_eq!(settings_beside(), SettingsBeside::Impossible);
        assert!(keep_settings_beside().is_err());
        look_beside(&root.join("rustdesk-viewer.exe"), true);
        assert_eq!(settings_beside(), SettingsBeside::Yes);
        assert_eq!(PeerConfig::peers(None).len(), 1);
        assert_eq!(PeerConfig::read_option(ID, "alias").unwrap(), "mine");
        assert!(!PeerConfig::credential_status(ID).unwrap().has_saved_prs);
        assert!(!PeerConfig::has_system_password(ID).unwrap());
        assert!(PeerConfig::save_system_password(ID, "of the login screen").is_err());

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

        // The proxy is known at the next computer. Its password is not, and the viewer asks for it there.
        const GATE: &str = "socks5://gate.example:1";
        choose_proxy(GATE, "me", Some("Gate-Pass")).unwrap();
        assert!(chosen_proxy_now().unwrap() == crate::proxy::Proxy::new(GATE, "me", "Gate-Pass"));
        let on_the_stick = folder.join(Config::file_("_proxy").file_name().unwrap());
        assert!(fs::read_to_string(&on_the_stick).unwrap().contains("gate.example"));
        assert!(texts().contains("password = \"not kept\"") && !texts().contains("Gate-Pass"));
        choose_proxy(GATE, "", Some("")).unwrap();
        assert!(!texts().contains("not kept") && on_the_stick.exists());
        choose_proxy("", "", None).unwrap();
        assert!(!is_behind_proxy() && !on_the_stick.exists());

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

        delete_settings_beside().unwrap();
        assert_eq!(settings_beside(), SettingsBeside::No);
        assert!(is_free());
        LocalConfig::set_option("theme".into(), "dark".into()).unwrap();
        assert!(texts().contains("to my aunt") && !texts().contains("dark") && !texts().contains("light"));
        drop(lock);

        // Another one has it, and then it is free.
        keep_settings_beside().unwrap();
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
        look_beside(&root.join("rustdesk-viewer.exe"), true);
        assert_eq!(settings_beside(), SettingsBeside::OfAnotherCopy);
        assert_eq!(Config::get_option("audio-input"), "first");
        Config::set_option("audio-input".into(), "second".into()).unwrap();
        assert_eq!(Config::get_option("audio-input"), "second");
        assert!(delete_settings_beside().is_ok());
        assert!(texts(&folder).contains("first") && !texts(&folder).contains("second"));

        drop(first);
        keep_settings_beside().unwrap();
        assert_eq!(settings_beside(), SettingsBeside::Yes);
        assert!(texts(&folder).contains("second"));
    });
}

#[test]
fn a_prepared_folder_records_nothing_and_can_be_left_as_it_was() {
    in_private_process("config::memory_tests::a_prepared_folder_records_nothing_and_can_be_left_as_it_was", |root| {
        let folder = root.join("RustDesk Viewer settings");
        fs::create_dir_all(folder.join(PEERS)).unwrap();
        let local = folder.join(Config::file_("_local").file_name().unwrap());
        let options = "lang = 'de'\nallow-auto-record-outgoing = 'Y'\nvideo-save-directory = '/srv/theirs'\n";
        fs::write(&local, format!("[options]\n{options}")).unwrap();
        let theirs = folder.join(PEERS).join("192.0.2.99.toml");
        fs::write(&theirs, "[options]\nalias = 'theirs'\n[info]\nplatform = 'Linux'\n").unwrap();
        let proxy = folder.join(Config::file_("_proxy").file_name().unwrap());
        fs::write(proxy, "address = 'http://gate.example:1'\nuser = 'me'\npassword = '00theirs'\n").unwrap();
        let old = SystemTime::now() - Duration::from_secs(86400);
        fs::File::options().write(true).open(&theirs).unwrap().set_modified(old).unwrap();
        let before = texts(&folder);

        keep_nothing().unwrap();
        look_beside(&root.join("rustdesk-viewer.exe"), true);
        assert_eq!(LocalConfig::get_option("lang"), "de");
        assert_eq!(LocalConfig::get_option(keys::OPTION_ALLOW_AUTO_RECORD_OUTGOING), "");
        assert_eq!(LocalConfig::get_option(keys::OPTION_VIDEO_SAVE_DIRECTORY), "");
        // The proxy counts, but nothing is sent to it before the user has entered the password himself.
        let error = chosen_proxy_now().err().unwrap();
        assert!(error.needs_user() && error.to_string().contains("{http://gate.example:1} cannot be read on this computer."), "{error}");
        assert!(is_behind_proxy());
        // What the user chooses himself is in force, and does not get there either.
        LocalConfig::set_option(keys::OPTION_VIDEO_SAVE_DIRECTORY.into(), "/srv/mine".into()).unwrap();
        assert_eq!(LocalConfig::get_option(keys::OPTION_VIDEO_SAVE_DIRECTORY), "/srv/mine");
        PeerConfig::set_option(ID, "alias", "my computer".into()).unwrap();
        PeerConfig::set_option("192.0.2.99", "alias", "changed".into()).unwrap();
        assert!(texts(&folder).contains("my computer") && !texts(&folder).contains("/srv/mine"));

        choose_proxy("http://gate.example:1", "me", Some("mine")).unwrap();
        assert!(chosen_proxy_now().is_ok());

        // It was not his.
        leave_settings_beside().unwrap();
        assert_eq!(settings_beside(), SettingsBeside::No);
        assert_eq!(texts(&folder), before);
        assert_eq!(fs::metadata(&theirs).unwrap().modified().unwrap(), old);
        assert!(!folder.join("in use").exists());
        PeerConfig::set_option(ID, "alias", "later".into()).unwrap();
        assert_eq!(texts(&folder), before);
        assert_eq!(PeerConfig::read_option(ID, "alias").unwrap(), "later");
    });
}

#[test]
fn another_stick_with_the_same_letter_gets_nothing_unasked() {
    in_private_process("config::memory_tests::another_stick_with_the_same_letter_gets_nothing_unasked", |root| {
        let folder = root.join("RustDesk Viewer settings");
        keep_nothing().unwrap();
        look_beside(&root.join("rustdesk-viewer.exe"), true);
        assert_eq!(settings_beside(), SettingsBeside::No);
        assert!(!folder.exists());
        keep_settings_beside().unwrap();
        PeerConfig::set_option(ID, "alias", "mine".into()).unwrap();
        assert!(texts(&folder).contains("mine"));
        fs::rename(&folder, root.join("first stick")).unwrap();

        // One without such a folder.
        PeerConfig::set_option(ID, "alias", "mine again".into()).unwrap();
        assert_eq!(settings_beside(), SettingsBeside::Failed);
        assert!(!folder.exists());

        // One where another copy has left its own.
        fs::create_dir_all(folder.join(PEERS)).unwrap();
        fs::write(folder.join("in use"), "another token").unwrap();
        let other = "[options]\nalias = 'on the second stick'\n";
        fs::write(folder.join(PEERS).join("192.0.2.88.toml"), other).unwrap();
        PeerConfig::set_option(ID, "alias", "mine once more".into()).unwrap();
        assert_eq!(settings_beside(), SettingsBeside::Failed);
        assert!(!texts(&folder).contains("mine"));

        // Only when the user asks for it, and beside what is there.
        keep_settings_beside().unwrap();
        assert_eq!(settings_beside(), SettingsBeside::Yes);
        assert!(texts(&folder).contains("mine once more") && texts(&folder).contains("on the second stick"));
        leave_settings_beside().unwrap();
        assert!(!texts(&folder).contains("mine") && texts(&folder).contains("on the second stick"));
    });
}

/// With such a folder for the computers, no file in it can be written, renamed or removed.
fn make_busy(folder: &Path, is_busy: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if is_busy { 0o500 } else { 0o700 };
    fs::set_permissions(folder.join(PEERS), fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn an_error_does_not_turn_the_decision_into_its_opposite() {
    in_private_process("config::memory_tests::an_error_does_not_turn_the_decision_into_its_opposite", |root| {
        let folder = root.join("RustDesk Viewer settings");
        fs::create_dir_all(folder.join(PEERS)).unwrap();
        fs::write(folder.join(PEERS).join("192.0.2.99.toml"), "[options]\nalias = 'theirs'\n").unwrap();
        let before = texts(&folder);
        keep_nothing().unwrap();
        look_beside(&root.join("rustdesk-viewer.exe"), true);

        for (decide, left) in [(leave_settings_beside as fn() -> _, before.as_str()), (delete_settings_beside, "")] {
            PeerConfig::set_option(ID, "alias", "mine".into()).unwrap();
            assert_eq!(settings_beside(), SettingsBeside::Yes);
            make_busy(&folder, true);
            assert!(decide().is_err());
            assert_eq!(settings_beside(), SettingsBeside::StillThere);

            // The user goes on working, and nothing of that comes there.
            PeerConfig::set_option("192.0.2.8", "alias", "the next one".into()).unwrap();
            LocalConfig::set_option("theme".into(), "dark".into()).unwrap();
            assert_eq!(settings_beside(), SettingsBeside::StillThere);
            make_busy(&folder, false);
            assert!(!texts(&folder).contains("the next one") && !texts(&folder).contains("dark"));

            finish_settings_beside().unwrap();
            assert_eq!(settings_beside(), SettingsBeside::No);
            assert_eq!(texts(&folder), left);
            PeerConfig::set_option("192.0.2.8", "alias", "still working".into()).unwrap();
            assert_eq!(texts(&folder), left);

            // And with the next change it goes by itself.
            keep_settings_beside().unwrap();
            assert!(texts(&folder).contains("still working"));
            make_busy(&folder, true);
            assert!(decide().is_err());
            make_busy(&folder, false);
            PeerConfig::set_option("192.0.2.8", "alias", "later".into()).unwrap();
            assert_eq!(settings_beside(), SettingsBeside::No);
            assert_eq!(texts(&folder), left);
            if !left.is_empty() {
                keep_settings_beside().unwrap();
            }
        }
        assert!(!folder.exists());
    });
}

#[test]
fn what_is_not_ours_stays() {
    in_private_process("config::memory_tests::what_is_not_ours_stays", |root| {
        use std::os::unix::fs::PermissionsExt;

        let folder = root.join("RustDesk Viewer settings");
        let computers = folder.join(PEERS);
        fs::create_dir_all(&computers).unwrap();
        let unreadable = PeerConfig::path(ID);
        let unreadable = computers.join(unreadable.file_name().unwrap());
        fs::write(&unreadable, "[options]\nalias = 'cannot be read'\n").unwrap();
        fs::set_permissions(&unreadable, fs::Permissions::from_mode(0)).unwrap();
        let theirs = computers.join("192.0.2.99.toml");
        fs::write(&theirs, "[options]\nalias = 'theirs'\n[info]\nplatform = 'Linux'\n").unwrap();
        keep_nothing().unwrap();
        look_beside(&root.join("rustdesk-viewer.exe"), true);
        let is_untouched = || {
            fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o600)).unwrap();
            let text = fs::read_to_string(&unreadable).unwrap();
            fs::set_permissions(&unreadable, fs::Permissions::from_mode(0)).unwrap();
            text.contains("cannot be read")
        };

        // The settings of this computer cannot be kept, but those of the others are.
        PeerConfig::set_option(ID, "alias", "mine".into()).unwrap();
        assert_eq!(settings_beside(), SettingsBeside::Failed);
        PeerConfig::set_option("192.0.2.8", "alias", "another of mine".into()).unwrap();
        PeerConfig::remove(ID).unwrap();
        assert!(is_untouched() && theirs.exists());
        assert!(computers.join("192.0.2.8.toml").exists());

        // One that comes from somewhere else in the meantime was never here in memory, so an error does not remove it.
        let others = computers.join("192.0.2.77.toml");
        fs::write(&others, "[options]\nalias = 'from elsewhere'\n").unwrap();
        PeerConfig::remove("192.0.2.99").unwrap();
        assert!(others.exists() && !theirs.exists());

        // What a write has left halfway goes with the rest.
        fs::write(computers.join("192.0.2.8.new"), "[options]\nalias = 'mi").unwrap();
        fs::remove_file(&others).unwrap();
        leave_settings_beside().unwrap();
        assert_eq!(settings_beside(), SettingsBeside::No);
        assert!(is_untouched() && theirs.exists());
        assert_eq!(fs::read_dir(&computers).unwrap().count(), 2);
    });
}

#[test]
fn a_folder_that_was_not_there_goes_again() {
    in_private_process("config::memory_tests::a_folder_that_was_not_there_goes_again", |root| {
        let folder = root.join("RustDesk Viewer settings");
        keep_nothing().unwrap();
        look_beside(&root.join("rustdesk-viewer.exe"), true);
        PeerConfig::set_option(ID, "alias", "mine".into()).unwrap();
        keep_settings_beside().unwrap();
        assert!(texts(&folder).contains("mine"));
        leave_settings_beside().unwrap();
        assert!(!folder.exists());

        // One that was there and empty is a wish of somebody.
        fs::create_dir(&folder).unwrap();
        keep_settings_beside().unwrap();
        leave_settings_beside().unwrap();
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    });
}

#[test]
fn without_a_start_page_the_folder_is_only_read() {
    in_private_process("config::memory_tests::without_a_start_page_the_folder_is_only_read", |root| {
        let folder = root.join("RustDesk Viewer settings");
        fs::create_dir_all(folder.join(PEERS)).unwrap();
        fs::write(folder.join(PEERS).join("192.0.2.99.toml"), "[options]\nalias = 'known'\n").unwrap();
        let before = texts(&folder);
        keep_nothing().unwrap();
        look_beside(&root.join("rustdesk-viewer.exe"), false);
        assert_eq!(PeerConfig::read_option("192.0.2.99", "alias").unwrap(), "known");
        PeerConfig::set_option(ID, "alias", "mine".into()).unwrap();
        assert_eq!(settings_beside(), SettingsBeside::No);
        assert_eq!(texts(&folder), before);
        assert!(!folder.join("in use").exists());
        keep_settings_beside().unwrap();
        assert!(texts(&folder).contains("mine") && texts(&folder).contains("known"));
    });
}
