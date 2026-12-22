use super::{
    session_read_local_dir_sync, session_read_local_empty_dirs_recursive_sync, SessionID,
};
use hbb_common::fs;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir()
            .join(format!("local-file-listing-{}-{nonce}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> String {
        self.0.to_str().unwrap().to_owned()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn assert_failure(path: String, expected_fragment: Option<&str>) {
    let id = SessionID::new_v4();
    let native = [
        fs::read_dir(&fs::get_path(&path), false).err().expect("native flat listing must fail").to_string(),
        fs::get_empty_dirs_recursive(&path, false).err().expect("native empty-directory listing must fail").to_string(),
    ];
    let current = [
        session_read_local_dir_sync(id, path.clone(), false).err().expect("flat export must retain the error").to_string(),
        session_read_local_empty_dirs_recursive_sync(id, path, false).err().expect("empty-directory export must retain the error").to_string(),
    ];
    assert_eq!(current, native, "both exports must retain the original native cause");
    if let Some(fragment) = expected_fragment {
        assert!(current.iter().all(|error| error.contains(fragment)));
    }
}

#[test]
fn listing_exports_preserve_filesystem_errors() {
    let fixture = Fixture::new();
    assert_failure(fixture.0.join("missing").to_str().unwrap().to_owned(), None);
    let source = fixture.0.join("source");
    std::fs::write(&source, b"retained").unwrap();
    assert_failure(source.join("child").to_str().unwrap().to_owned(), None);
    assert_eq!(std::fs::read(source).unwrap(), b"retained");
    let blocked = Fixture::new();
    std::fs::set_permissions(&blocked.0, std::fs::Permissions::from_mode(0)).unwrap();
    assert_failure(blocked.path(), Some("Permission denied"));
}

#[test]
fn listing_exports_have_no_entry_limit() {
    const ENTRIES: usize = 10_001;
    let fixture = Fixture::new();
    for index in 0..ENTRIES {
        std::fs::File::create(fixture.0.join(format!("entry-{index}"))).unwrap();
    }
    let id = SessionID::new_v4();
    let flat: Value = serde_json::from_str(
        &session_read_local_dir_sync(id, fixture.path(), false).unwrap(),
    ).unwrap();
    assert_eq!(flat["path"], fixture.path());
    assert_eq!(flat["entries"].as_array().unwrap().len(), ENTRIES);
    let empty: Value = serde_json::from_str(
        &session_read_local_empty_dirs_recursive_sync(id, fixture.path(), false).unwrap(),
    ).unwrap();
    assert_eq!(empty, serde_json::json!([]));
}

fn entry_names(directory: &Value) -> BTreeSet<&str> {
    directory["entries"].as_array().unwrap().iter()
        .map(|entry| entry["name"].as_str().unwrap()).collect()
}

fn directory_paths(directories: &Value) -> BTreeSet<&str> {
    directories.as_array().unwrap().iter()
        .map(|directory| {
            assert!(directory["entries"].as_array().unwrap().is_empty());
            directory["path"].as_str().unwrap()
        }).collect()
}

#[test]
fn listing_exports_preserve_empty_and_hidden_success_json() {
    let fixture = Fixture::new();
    let id = SessionID::new_v4();
    let fixture_path = fixture.path();
    let flat: Value = serde_json::from_str(
        &session_read_local_dir_sync(id, fixture.path(), false).unwrap(),
    ).unwrap();
    assert_eq!(flat["id"], 0);
    assert_eq!(flat["path"], fixture.path());
    assert!(entry_names(&flat).is_empty());
    let empty: Value = serde_json::from_str(
        &session_read_local_empty_dirs_recursive_sync(id, fixture.path(), false).unwrap(),
    ).unwrap();
    assert_eq!(directory_paths(&empty), BTreeSet::from([fixture_path.as_str()]));

    std::fs::create_dir(fixture.0.join("visible")).unwrap();
    std::fs::create_dir(fixture.0.join(".hidden")).unwrap();
    std::fs::write(fixture.0.join("payload"), b"retained").unwrap();
    for include_hidden in [false, true] {
        let flat: Value = serde_json::from_str(
            &session_read_local_dir_sync(id, fixture.path(), include_hidden).unwrap(),
        ).unwrap();
        let mut names = BTreeSet::from(["payload", "visible"]);
        if include_hidden { names.insert(".hidden"); }
        assert_eq!(entry_names(&flat), names);
        assert_eq!(flat["path"], fixture.path());
        let empty: Value = serde_json::from_str(
            &session_read_local_empty_dirs_recursive_sync(id, fixture.path(), include_hidden).unwrap(),
        ).unwrap();
        let mut paths = BTreeSet::from([format!("{fixture_path}/visible")]);
        if include_hidden { paths.insert(format!("{fixture_path}/.hidden")); }
        assert_eq!(directory_paths(&empty), paths.iter().map(String::as_str).collect());
    }
    assert_eq!(std::fs::read(fixture.0.join("payload")).unwrap(), b"retained");
}
