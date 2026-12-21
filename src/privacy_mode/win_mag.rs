//! Screen capture without the privacy cover on Windows versions that cannot leave a window out of
//! ordinary captures.

use super::win_topmost_window::{contract::cover_title, owns_window_titled};
use hbb_common::{anyhow::anyhow, bail, log, ResultType};
use std::time::{Duration, Instant};

/// The cover follows a changed screen layout a moment later than the capturer does.
const COVER_DEADLINE: Duration = Duration::from_secs(5);

pub fn create_capturer(
    privacy_mode_id: i32,
    origin: (i32, i32),
    width: usize,
    height: usize,
) -> ResultType<Option<scrap::CapturerMag>> {
    if !super::is_current_privacy_mode_impl(super::PRIVACY_MODE_IMPL_WIN_MAG) {
        return Ok(None);
    }

    let mut capturer = scrap::CapturerMag::new(origin, width, height)
        .map_err(|error| anyhow!("Failed to create magnifier capture {error}"))?;
    let title = cover_title(origin.0, origin.1, width as i32, height as i32);
    let deadline = Instant::now() + COVER_DEADLINE;
    // The capturer finds the window by its title, so check on both sides of that search that the
    // title still leads to a window of the owned cover.
    while !(owns_window_titled(&title)
        && capturer
            .exclude("", &title)
            .map_err(|error| anyhow!("Failed to exclude the privacy cover: {error}"))?
        && owns_window_titled(&title))
    {
        if Instant::now() >= deadline {
            bail!("The privacy cover of this screen was not found");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    log::debug!("Create magnifier capture for {privacy_mode_id}");
    Ok(Some(capturer))
}
