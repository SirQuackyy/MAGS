//! Inspect only the blobs already verified by the restore review. Retain no
//! file content in the review, UI events, checkpoint report or database.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Difference {
    Added,
    Removed,
    ModeOnly,
    TextLine(usize),
    Byte(usize),
}

pub(super) fn difference(before: Option<&[u8]>, after: Option<&[u8]>) -> Difference {
    let (a, b) = match (before, after) {
        (None, Some(_)) => return Difference::Added,
        (Some(_), None) => return Difference::Removed,
        (Some(a), Some(b)) if a != b => (a, b),
        _ => return Difference::ModeOnly,
    };
    // Empty files, trailing newlines and truncation all have a well-defined
    // first difference. Binary offsets are presented as one-based positions.
    let first = a
        .iter()
        .zip(b)
        .position(|(x, y)| x != y)
        .unwrap_or_else(|| a.len().min(b.len()));
    if [a, b]
        .iter()
        .all(|v| !v.contains(&0) && std::str::from_utf8(v).is_ok())
    {
        Difference::TextLine(1 + a[..first].iter().filter(|&&c| c == b'\n').count())
    } else {
        Difference::Byte(first + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::{difference, Difference::*};
    #[test]
    fn distinguishes_missing_empty_and_executable_only() {
        assert_eq!(difference(None, Some(b"")), Added);
        assert_eq!(difference(Some(b""), None), Removed);
        assert_eq!(difference(Some(b""), Some(b"")), ModeOnly);
        assert_eq!(difference(Some(b"echo"), Some(b"echo")), ModeOnly);
    }
    #[test]
    fn handles_shared_prefixes_newlines_utf8_and_binary_truncation() {
        let check = |a: &[u8], b: &[u8], want| {
            assert_eq!(difference(Some(a), Some(b)), want);
            assert_eq!(difference(Some(b), Some(a)), want);
        };
        check(b"", b"x", TextLine(1));
        check(b"one\n", b"one\ntwo\n", TextLine(2));
        check(b"a\r\nb\r\nc", b"a\r\nb\r\nx", TextLine(3));
        check("雨\nété".as_bytes(), "雨\nête".as_bytes(), TextLine(2));
        check(b"end", b"end\n", TextLine(1));
        check(b"a\0b", b"a\0", Byte(3));
        check(&[0xf0, 0xff], &[0xf0, 0xfc], Byte(2));
    }
}
