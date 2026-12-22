//! What setup knows of the program, to see like a viewer whether somebody can connect. Setup cannot use the program's
//! code for it without much weight, so tests of the program compare this with it.

/// What a viewer says first: step 1 of the handshake, `CpaceStep1`, in its frame. It needs no password, and every release
/// answers it. Compared in src/direct_service/flood_tests.rs.
pub(crate) const GREETING: [u8; 29] = *b"\x70\x0a\x1a\x0a\x10\
    \x07\x07\x07\x07\x07\x07\x07\x07\x07\x07\x07\x07\x07\x07\x07\x07\x12\x06viewer";

pub(crate) const USUAL_PORT: u16 = 21118;

/// The port at which the service answers with these settings (`RustDesk.toml`), or nothing if it has no password.
/// Compared in libs/hbb_common/src/config/last_password.rs.
pub(crate) fn answering_port(settings: &str) -> Option<u16> {
    let settings = format!("\n{settings}");
    let value = |name: &str| Some(settings.split_once(&format!("\n{name} = "))?.1);
    let password = value("password_prs")?;
    if ["\"\"", "''"].iter().any(|nothing| password.starts_with(nothing)) {
        return None;
    }
    let chosen = value("public_ports").and_then(|ports| {
        let ports = ports.trim_start_matches(|character: char| character == '[' || character.is_whitespace());
        ports.split(|character: char| !character.is_ascii_digit()).next()?.parse().ok()
    });
    Some(chosen.unwrap_or(USUAL_PORT))
}
