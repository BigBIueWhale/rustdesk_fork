use super::*;
use super::write_native_tests::{native_text, wait_for_native_lock};

fn screenshot(png: bytes::Bytes) -> String {
    crate::client::screenshot::handle_screenshot(png, "1".to_owned())
}

fn png() -> Vec<u8> {
    let mut bytes = Vec::new();
    repng::encode(&mut bytes, 1, 1, &[19, 83, 147, 255]).unwrap();
    bytes
}

fn seed() {
    crate::require_native_test_vm();
    set_native_clipboard_data(
        vec![ClipboardData::Text("before-screenshot-copy".to_owned())],
        ClipboardSide::Client,
    ).unwrap();
}

#[test]
#[ignore = "presses keys or changes the clipboard: runs in the VM with --native-tests x11"]
fn screenshot_copy_waits_for_native_publication() {
    seed();
    let expected = png();
    let content = bytes::Bytes::from(expected.clone());
    let native_lock = ARBOARD_MTX.lock().unwrap();
    let (done, completion) = mpsc::sync_channel(1);
    let caller = std::thread::spawn(move || done.send(screenshot(content)).unwrap());
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        match CLIPBOARD_CTX.try_lock() {
            Err(std::sync::TryLockError::WouldBlock) => break,
            Err(std::sync::TryLockError::Poisoned(_)) => panic!("clipboard context poisoned"),
            Ok(context) => drop(context),
        }
        assert!(std::time::Instant::now() < deadline, "screenshot did not reach native admission");
        std::thread::yield_now();
    }
    let barrier = wait_for_native_lock();
    let premature = completion.recv_timeout(Duration::from_millis(150)).ok();
    let returned_early = premature.is_some();
    drop(native_lock);
    barrier.recv_timeout(Duration::from_secs(2)).unwrap();
    let result = premature.unwrap_or_else(|| completion.recv_timeout(Duration::from_secs(2)).unwrap());
    caller.join().unwrap();
    let mut observer = arboard::Clipboard::new().unwrap();
    let data = observer.get_formats(&[ClipboardFormat::ImagePng]).unwrap();
    let published = data.into_iter().find_map(|data| match data {
        ClipboardData::Image(arboard::ImageData::Png(bytes)) => Some(bytes.into_owned()),
        _ => None,
    }).unwrap();
    println!("SCREENSHOT_COPY_COMPLETION=observed returned_before_native_write={returned_early} result_empty={} png_exact={}", result.is_empty(), published == expected);
    assert!(result.is_empty());
    assert_eq!(published, expected);
    assert!(!returned_early, "screenshot copy reported success while the native write was blocked");
}

#[test]
#[ignore = "presses keys or changes the clipboard: runs in the VM with --native-tests x11"]
fn screenshot_copy_wins_over_an_older_clip() {
    seed();
    let owner = ClipboardWriteOwner::controlled();
    let native_lock = ARBOARD_MTX.lock().unwrap();
    owner.writer().update_controlled(vec![Clipboard {
        format: hbb_common::message_proto::ClipboardFormat::Text.into(),
        content: b"copied-before-screenshot".to_vec().into(),
        ..Default::default()
    }]);
    let barrier = wait_for_native_lock();
    let older = CLIPBOARD_UPDATES.newest();
    let caller = std::thread::spawn(|| screenshot(bytes::Bytes::from(png())));
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while CLIPBOARD_UPDATES.is_newest(older) {
        assert!(std::time::Instant::now() < deadline, "screenshot did not reach the queue");
        std::thread::yield_now();
    }
    drop(native_lock);
    barrier.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(caller.join().unwrap().is_empty());
    let mut observer = arboard::Clipboard::new().unwrap();
    let formats = [ClipboardFormat::Text, ClipboardFormat::ImagePng];
    let data = observer.get_formats(&formats).unwrap();
    assert!(!data.iter().any(|data| matches!(data, ClipboardData::Text(_))));
    assert!(data.iter().any(|data| matches!(data,
        ClipboardData::Image(arboard::ImageData::Png(bytes)) if **bytes == png())));
}

#[test]
#[ignore = "presses keys or changes the clipboard: runs in the VM with --native-tests x11"]
fn screenshot_copy_returns_payload_refusal_without_changing_clipboard() {
    seed();
    let error = screenshot(bytes::Bytes::from(vec![0; MAX_NATIVE_CLIPBOARD_PAYLOAD_BYTES + 1]));
    if CLIPBOARD_UPDATER.get().is_some() {
        let (done, completion) = mpsc::sync_channel(1);
        after_clipboard_updates(move || done.send(()).unwrap());
        completion.recv_timeout(Duration::from_secs(2)).unwrap();
    }
    let unchanged = native_text() == "before-screenshot-copy";
    println!("SCREENSHOT_COPY_LIMIT=observed refused={} clipboard_unchanged={unchanged}", !error.is_empty());
    assert!(unchanged);
    assert!(!error.is_empty(), "oversized screenshot refusal was reported as copy success");
}

#[test]
#[ignore = "needs a display that is not there: runs in the VM with --native-tests x11"]
fn screenshot_copy_reports_native_backend_error() {
    crate::require_native_test_vm();
    std::env::set_var("DISPLAY", ":99");
    let error = screenshot(bytes::Bytes::from(png()));
    println!("SCREENSHOT_COPY_BACKEND=observed error_returned={}", !error.is_empty());
    assert!(!error.is_empty(), "unavailable native clipboard was reported as screenshot copy success");
}
