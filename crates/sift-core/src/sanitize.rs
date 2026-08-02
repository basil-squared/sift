//! Turning arbitrary tag strings into path segments that survive the target
//! filesystem. The destination is usually Linux, but people put music on SMB
//! shares and exFAT drives, so the rules are a profile, not a constant.

use deunicode::deunicode;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

/// What the destination filesystem will tolerate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetFs {
    /// ext4, btrfs, zfs. Only `/` and NUL are illegal.
    Posix,
    /// NTFS, exFAT, and any SMB share regardless of what backs it.
    /// Reserved device names, no trailing dots or spaces, extra illegal chars.
    Windows,
    /// APFS/HFS+. Posix rules, but the filesystem normalizes to NFD, so we
    /// pre-normalize to avoid two files that look identical colliding.
    Darwin,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SanitizeOptions {
    pub target: TargetFs,
    /// Fold everything to ASCII. Off by default — `Ἀποκάλυψις` is the album's
    /// actual name and Linux handles it fine.
    pub transliterate: bool,
    /// Per-segment cap. 255 is the ext4/NTFS limit in bytes; we cut below it
    /// because multibyte characters make byte length and char length diverge.
    pub max_segment_bytes: usize,
}

impl Default for SanitizeOptions {
    fn default() -> Self {
        Self {
            target: TargetFs::Posix,
            transliterate: false,
            max_segment_bytes: 200,
        }
    }
}

/// Windows reserved device names. Illegal as a whole segment, and also
/// illegal as a stem before an extension — `CON.flac` fails too.
const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Sanitize one path segment (an artist name, an album name, a filename stem).
/// Never returns an empty string — falls back to `_` so a plan never contains
/// a path with a zero-length component.
pub fn segment(input: &str, opts: &SanitizeOptions) -> String {
    let mut s = input.trim().to_string();

    if opts.transliterate {
        s = deunicode(&s);
    } else if opts.target == TargetFs::Darwin {
        s = s.nfc().collect();
    }

    // Control characters are illegal everywhere and usually indicate a
    // corrupt tag rather than intent.
    s = s.chars().filter(|c| !c.is_control()).collect();

    // `/` would silently create directory levels nobody asked for. This is the
    // one substitution that matters most — "AC/DC" must not become two folders.
    s = s.replace('/', "\u{2215}");

    // Backslash is legal on POSIX, but it breaks `sha256sum -c` parsing (which
    // treats a leading backslash as an escape marker) and it's the character
    // that caused the Windows separator bug. Nothing good comes of keeping it.
    s = s.replace('\\', "\u{29F5}");

    if opts.target == TargetFs::Windows {
        s = s
            .chars()
            .map(|c| match c {
                '<' => '\u{2039}',
                '>' => '\u{203A}',
                ':' => '\u{2236}',
                '"' => '\u{201D}',
                '|' => '\u{2223}',
                '?' => '\u{FF1F}',
                '*' => '\u{2217}',
                other => other,
            })
            .collect();
    }

    // Collapse runs of whitespace so `Album   Name` doesn't produce a segment
    // that's hard to type and hard to match against later.
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");

    s = truncate_bytes(&s, opts.max_segment_bytes);

    if opts.target == TargetFs::Windows {
        // Trailing dots and spaces are silently stripped by the Win32 layer,
        // which means the file we think we wrote isn't the file that exists.
        s = s.trim_end_matches(['.', ' ']).to_string();

        let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
        if RESERVED.contains(&stem.as_str()) {
            s = format!("_{s}");
        }
    }

    // `.` and `..` are traversal, and a leading dot hides the folder.
    if s.is_empty() || s == "." || s == ".." {
        return "_".to_string();
    }
    if s.starts_with('.') {
        s = format!("_{s}");
    }

    s
}

/// Truncate to a byte budget without splitting a UTF-8 codepoint.
fn truncate_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].trim_end().to_string()
}

/// Zero-pad a track number the way a directory listing wants to sort it.
/// Albums with 100+ tracks exist (live sets, DJ mixes) and need three digits.
pub fn track_prefix(track: Option<u32>, total: Option<u32>) -> String {
    match track {
        None => String::new(),
        Some(n) => {
            let width = if total.unwrap_or(0) >= 100 { 3 } else { 2 };
            format!("{n:0width$}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn posix() -> SanitizeOptions {
        SanitizeOptions::default()
    }

    fn windows() -> SanitizeOptions {
        SanitizeOptions {
            target: TargetFs::Windows,
            ..Default::default()
        }
    }

    #[test]
    fn slash_does_not_become_a_directory() {
        assert_eq!(segment("AC/DC", &posix()), "AC∕DC");
    }

    #[test]
    fn backslash_is_substituted_on_every_profile() {
        // Not just cosmetic: a literal backslash breaks `sha256sum -c` on the
        // server, which is how transfers are verified.
        assert_eq!(segment("AC\\DC", &posix()), "AC⧵DC");
        assert_eq!(segment("AC\\DC", &windows()), "AC⧵DC");
    }

    #[test]
    fn unicode_survives_by_default() {
        assert_eq!(segment("Ἀποκάλυψις", &posix()), "Ἀποκάλυψις");
    }

    #[test]
    fn transliteration_is_opt_in() {
        let opts = SanitizeOptions {
            transliterate: true,
            ..Default::default()
        };
        assert_eq!(segment("Sigur Rós", &opts), "Sigur Ros");
    }

    #[test]
    fn windows_reserved_names_get_escaped() {
        assert_eq!(segment("CON", &windows()), "_CON");
        assert_eq!(segment("con.flac", &windows()), "_con.flac");
        assert_eq!(segment("CONCERT", &windows()), "CONCERT");
    }

    #[test]
    fn windows_strips_trailing_dots() {
        assert_eq!(segment("Album...", &windows()), "Album");
    }

    #[test]
    fn empty_and_traversal_become_placeholder() {
        assert_eq!(segment("", &posix()), "_");
        assert_eq!(segment("..", &posix()), "_");
        assert_eq!(segment("   ", &posix()), "_");
    }

    #[test]
    fn leading_dot_is_unhidden() {
        assert_eq!(segment(".hidden", &posix()), "_.hidden");
    }

    #[test]
    fn truncation_respects_char_boundaries() {
        let opts = SanitizeOptions {
            max_segment_bytes: 10,
            ..Default::default()
        };
        let out = segment("ああああああああ", &opts);
        assert!(out.len() <= 10);
        assert!(out.chars().count() == 3);
    }

    #[test]
    fn track_width_scales_with_album_length() {
        assert_eq!(track_prefix(Some(7), Some(12)), "07");
        assert_eq!(track_prefix(Some(7), Some(140)), "007");
        assert_eq!(track_prefix(None, Some(12)), "");
    }
}
