//! The paths in a `DROPFILES`, the form in which Windows programs put copied files on the clipboard. Any program can
//! put any bytes there, so nothing outside of the block is read, whatever its header says.

#[derive(Debug, PartialEq)]
pub(crate) enum Paths {
    Utf16(Vec<Vec<u16>>),
    /// In the code page of the system.
    Ansi(Vec<Vec<u8>>),
}

/// The header is `pFiles`, where the paths begin, a point, `fNC` and `fWide`, with four bytes for each number.
const HEADER: usize = 20;

/// `block` is all that was allocated. Each path ends with a zero and the list with an empty path, or with the block.
pub(crate) fn paths(block: &[u8]) -> Option<Paths> {
    let number = |at: usize| Some(u32::from_le_bytes(block.get(at..at + 4)?.try_into().ok()?));
    let (begin, is_wide) = (usize::try_from(number(0)?).ok()?, number(HEADER - 4)? != 0);
    if begin < HEADER {
        return None;
    }
    let paths = block.get(begin..)?;
    Some(if is_wide {
        let units: Vec<u16> = paths.chunks_exact(2).map(|unit| u16::from_le_bytes([unit[0], unit[1]])).collect();
        Paths::Utf16(split(&units))
    } else {
        Paths::Ansi(split(paths))
    })
}

fn split<T: Copy + Default + PartialEq>(paths: &[T]) -> Vec<Vec<T>> {
    paths
        .split(|unit| *unit == T::default())
        .take_while(|path| !path.is_empty())
        .map(<[T]>::to_vec)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(begin: u32, is_wide: bool, paths: &[u8]) -> Vec<u8> {
        let mut block = begin.to_le_bytes().to_vec();
        block.extend([0; 12]);
        block.extend(u32::from(is_wide).to_le_bytes());
        block.extend(paths);
        block
    }

    fn wide(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn utf16(paths: &[&str]) -> Option<Paths> {
        Some(Paths::Utf16(paths.iter().map(|path| path.encode_utf16().collect()).collect()))
    }

    #[test]
    fn ordinary_lists_are_read_in_both_forms() {
        let list = wide("C:\\a b.txt\0D:\\Übung\0\0rest");
        assert_eq!(paths(&block(20, true, &list)), utf16(&["C:\\a b.txt", "D:\\Übung"]));
        let ansi = Paths::Ansi(vec![b"C:\\a".to_vec(), b"C:\\\xdc".to_vec()]);
        assert_eq!(paths(&block(20, false, b"C:\\a\0C:\\\xdc\0\0")), Some(ansi));
        // Some programs leave room after the header, at an odd place too.
        let mut moved = vec![7; 3];
        moved.extend(wide("C:\\a\0\0"));
        assert_eq!(paths(&block(23, true, &moved)), utf16(&["C:\\a"]));
    }

    #[test]
    fn a_list_without_its_end_stops_with_the_block() {
        assert_eq!(paths(&block(20, true, &wide("C:\\a\0C:\\b"))), utf16(&["C:\\a", "C:\\b"]));
        let mut odd = wide("C:\\a");
        odd.push(b'x');
        assert_eq!(paths(&block(20, true, &odd)), utf16(&["C:\\a"]));
        assert_eq!(paths(&block(20, false, b"C:\\a")), Some(Paths::Ansi(vec![b"C:\\a".to_vec()])));
        assert_eq!(paths(&block(20, true, &[])), utf16(&[]));
    }

    #[test]
    fn a_header_that_points_elsewhere_is_refused() {
        for begin in [0, 19, 25, u32::MAX] {
            assert_eq!(paths(&block(begin, true, &[0; 4])), None, "{begin}");
        }
        for length in 0..HEADER {
            assert_eq!(paths(&block(20, true, &[])[..length]), None, "{length}");
        }
    }
}
