use super::into_unknown;
use crate::{item, Error};

// on x11, path will be encode as
// "/home/rustdesk/pictures/🖼️.png" -> "file:///home/rustdesk/pictures/%F0%9F%96%BC%EF%B8%8F.png"
// url encode and decode is needed
//
// A name can hold the characters that mean something in a URL. A program would look for "A" instead of "%41",
// end the name at "#" or "?", or take "\\" for a slash.
const ENCODE_SET: percent_encoding::AsciiSet =
	percent_encoding::CONTROLS.add(b' ').add(b'%').add(b'#').add(b'?').add(b'\\');

pub(super) fn encode_path_to_uri(path: &str) -> String {
	let encoded = percent_encoding::percent_encode(path.as_bytes(), &ENCODE_SET).to_string();
	format!("file://{}", encoded)
}

/// The path in a URL of a file, or nothing if this is something else. Programs also write `file:/path`, or the
/// name of this computer before the path: `file://localhost/path`. Which characters they encode differs, and "#"
/// and "?" belong to the name if they are there.
pub(super) fn parse_uri_to_path(uri: &str) -> Option<String> {
	let (scheme, rest) = uri.split_once(':')?;
	if !scheme.eq_ignore_ascii_case("file") {
		return None;
	}
	let path = match rest.strip_prefix("//") {
		Some(rest) => &rest[rest.find('/')?..],
		None => rest,
	};
	if !path.starts_with('/') {
		return None;
	}
	// A name that is no Unicode cannot be told here. It is not found then, but all the others are.
	Some(percent_encoding::percent_decode_str(path).decode_utf8_lossy().into_owned())
}

// helper parse function
// convert 'text/uri-list' data to a list of valid Paths
// # Note
// - none utf8 data will lead to error
pub(super) fn parse_plain_uri_list(v: Vec<u8>, limit: usize) -> Result<Vec<String>, Error> {
	let text = String::from_utf8(v)
		.map_err(|e| into_unknown("failed to convert file urls to utf-8", e))?;
	parse_uri_list(&text, limit)
}

// helper parse function
// convert 'text/uri-list' data to a list of valid Paths
// # Note
// - lines that are no files are left out
// - the list may hold at most `limit` bytes, which many short paths exceed long before the text does
pub(super) fn parse_uri_list(text: &str, limit: usize) -> Result<Vec<String>, Error> {
	let mut list = Vec::new();
	let mut kept = 0;

	for line in text.lines() {
		let Some(decoded) = parse_uri_to_path(line) else { continue };
		kept += item::kept_in_list(&decoded);
		if kept > limit {
			return Err(item::too_large(kept));
		}
		list.push(decoded)
	}
	Ok(list)
}

#[cfg(test)]
mod uri_test {
	#[test]
	fn test_conversion() {
		let path = "/home/rustdesk/pictures/🖼️.png";
		let uri = super::encode_path_to_uri(&path);
		assert_eq!(uri, "file:///home/rustdesk/pictures/%F0%9F%96%BC%EF%B8%8F.png");
		let convert_back = super::parse_uri_to_path(&uri).unwrap();
		assert_eq!(path, convert_back);
	}

	#[test]
	fn parse_list() {
		let uri_list = r#"file:///home/rustdesk/pictures/%F0%9F%96%BC%EF%B8%8F.png
file:///home/rustdesk/pictures/%F0%9F%96%BC%EF%B8%8F.png
"#;
		let list = super::parse_uri_list(uri_list, 1024).unwrap();
		assert!(list.len() == 2);
		assert_eq!(list[0], list[1]);
		// Each path is kept as a `String` of its own.
		let many = "file:///\n".repeat(100);
		assert_eq!(super::parse_uri_list(&many, 2500).unwrap().len(), 100);
		assert!(super::parse_uri_list(&many, 2499).is_err());
	}

	#[test]
	fn a_file_has_one_path_in_all_forms_of_its_url() {
		for uri in [
			"file:///a%20b/%2541",
			"file:///a b/%2541",
			"file:/a%20b/%2541",
			"file://localhost/a%20b/%2541",
			"file://this-computer/a%20b/%2541",
			"FILE:///a%20b/%2541\r",
		] {
			let list = format!("copy\r\n# a comment\r\n{uri}\n");
			assert_eq!(super::parse_uri_list(&list, 1024).unwrap(), ["/a b/%41"], "{uri}");
		}
		// Not every program encodes these, or in the same way.
		for (uri, path) in [
			("file:///100%", "/100%"),
			("file:///100%.txt", "/100%.txt"),
			("file:///a#b?c", "/a#b?c"),
			("file:///a%23b%3Fc", "/a#b?c"),
			("file:///%c3%a4%5c", "/ä\\"),
			("file:///ä%5C", "/ä\\"),
			("file:////a", "//a"),
			("file:///x%FF", "/x\u{fffd}"),
		] {
			assert_eq!(super::parse_uri_to_path(uri).as_deref(), Some(path));
		}
		for other in ["", "copy", "file", "file:", "file://", "file://host", "file:a", "http://x/y", "/a", "#file:///a"] {
			assert_eq!(super::parse_uri_to_path(other), None, "{other}");
		}
	}
}
