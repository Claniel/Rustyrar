//! Entry names of ZIP archives that do not say which text encoding they use.
//!
//! The ZIP format knows two encodings for names: UTF-8, marked by a flag, and CP437. In practice
//! many Windows tools wrote names in the code page of the system they ran on (Big5, GBK,
//! Shift_JIS, EUC-KR, CP866) without marking them, so reading those names as CP437 gives garbage.

use chardetng::EncodingDetector;
use encoding_rs::{BIG5, EUC_KR, Encoding, GBK, IBM866, SHIFT_JIS};
use std::io::{Read, Seek};
use zip::ZipArchive;

use crate::RustyRarError;

/// Decoded names of all entries, in index order.
///
/// Listing and extraction must agree on the names, so both take them from here.
pub fn decode_entry_names<R: Read + Seek>(
    archive: &ZipArchive<R>,
) -> Result<Vec<String>, RustyRarError> {
    let mut unmarked = Vec::new();
    for i in 0..archive.len() {
        let entry = archive.by_index_data(i)?;
        if !is_marked_utf8(&entry) && !entry.name_raw().is_ascii() {
            unmarked.push(entry.name_raw().to_vec());
        }
    }
    let encoding = if unmarked.is_empty() {
        None
    } else {
        detect_legacy_encoding(&unmarked, system_encoding())
    };

    (0..archive.len())
        .map(|i| {
            let entry = archive.by_index_data(i)?;
            let raw = entry.name_raw();
            match encoding {
                Some(enc) if !raw.is_ascii() && !is_marked_utf8(&entry) => {
                    Ok(enc.decode_without_bom_handling(raw).0.into_owned())
                }
                // UTF-8 when the bytes are valid UTF-8, CP437 otherwise.
                _ => Ok(entry.name()?.into_owned()),
            }
        })
        .collect()
}

/// Whether a decoded name is a folder. The `zip` crate looks at the last raw byte instead, which
/// is a backslash in Big5 and Shift_JIS names that end with a character like "功".
pub fn is_dir_name(name: &str) -> bool {
    name.ends_with(['/', '\\'])
}

/// General purpose bit 11: the name is UTF-8. The `zip` crate also sets it when it takes the name
/// from an Info-ZIP Unicode Path field.
fn is_marked_utf8(entry: &zip::read::ZipFileEntry<'_>) -> bool {
    entry.flags().as_u16() & (1 << 11) != 0
}

/// Encoding shared by all unmarked names, or `None` to keep the UTF-8 / CP437 reading.
///
/// One short name says little, so the names are judged together. `system` is the encoding old
/// tools use on this computer; it decides when there is too little text to judge.
fn detect_legacy_encoding(
    names: &[Vec<u8>],
    system: Option<&'static Encoding>,
) -> Option<&'static Encoding> {
    // Some tools write UTF-8 but do not set the flag.
    if names.iter().all(|name| std::str::from_utf8(name).is_ok()) {
        return None;
    }
    let fits = |enc: &'static Encoding| {
        names.iter().all(|name| {
            enc.decode_without_bom_handling_and_without_replacement(name)
                .is_some()
        })
    };

    let high_bytes: usize = names.iter().flatten().filter(|b| !b.is_ascii()).count();
    let system = system.filter(|enc| fits(enc));
    if high_bytes < ENOUGH_HIGH_BYTES {
        if system.is_some() && has_dense_high_bytes(names, 2, 2) {
            return system;
        }
        if !has_dense_high_bytes(names, 1, 2) {
            return None;
        }
    } else if !has_dense_high_bytes(names, 2, 3) {
        // The second bytes of katakana are ASCII, so the bytes need not be neighbours here. Two
        // such bytes also occur in Western names ("g\x82n\x82ralit\x82s"); three rarely do.
        return None;
    }

    let mut detector = EncodingDetector::new();
    for name in names {
        detector.feed(name, false);
        detector.feed(b"\n", false);
    }
    detector.feed(b"", true);
    let guess = detector.guess(None, false);

    // Only encodings that were a Windows code page and that the detector can tell from CP437.
    // For Western names it answers windows-1252, which ZIP tools did not use.
    if [BIG5, GBK, SHIFT_JIS, EUC_KR, IBM866].contains(&guess) && fits(guess) {
        return Some(guess);
    }
    // Every byte is valid in CP866, so fitting it proves nothing.
    system.filter(|enc| *enc != IBM866)
}

/// From this many non-ASCII bytes on, the names alone are enough to recognise the encoding.
const ENOUGH_HIGH_BYTES: usize = 12;

/// Whether most non-ASCII bytes are part of a run, with at most `reach` bytes from one to the next.
/// A run without direct neighbours needs `min_run` of them.
///
/// Accented letters stand alone between ASCII letters ("M\x81ller"); those names are what CP437
/// is right for. CJK and Cyrillic names have the bytes side by side, or every second byte when
/// the second half of a double-byte character is ASCII.
fn has_dense_high_bytes(names: &[Vec<u8>], reach: usize, min_run: usize) -> bool {
    let (mut dense, mut total) = (0usize, 0usize);
    for name in names {
        let at: Vec<usize> = (0..name.len()).filter(|&i| !name[i].is_ascii()).collect();
        for run in at.chunk_by(|a, b| b - a <= reach) {
            total += run.len();
            if run.len() >= min_run || run.windows(2).any(|pair| pair[1] - pair[0] == 1) {
                dense += run.len();
            }
        }
    }
    dense * 2 > total
}

/// The encoding that tools without Unicode support use on this computer, if it is one we detect.
#[cfg(windows)]
fn system_encoding() -> Option<&'static Encoding> {
    // SAFETY: GetOEMCP takes no arguments and only reads a system setting.
    match unsafe { windows_sys::Win32::Globalization::GetOEMCP() } {
        950 => Some(BIG5),
        936 => Some(GBK),
        932 => Some(SHIFT_JIS),
        949 => Some(EUC_KR),
        866 => Some(IBM866),
        _ => None,
    }
}

/// The encoding that Windows tools use for the language of this system, if it is one we detect.
#[cfg(not(windows))]
fn system_encoding() -> Option<&'static Encoding> {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
        .and_then(|locale| encoding_for_locale(&locale))
}

#[cfg(any(test, not(windows)))]
fn encoding_for_locale(locale: &str) -> Option<&'static Encoding> {
    if ["zh_TW", "zh_HK", "zh_MO"]
        .iter()
        .any(|traditional| locale.starts_with(traditional))
    {
        return Some(BIG5);
    }
    match locale.split(['_', '.', '@']).next()? {
        "zh" => Some(GBK),
        "ja" => Some(SHIFT_JIS),
        "ko" => Some(EUC_KR),
        "ru" | "uk" | "be" => Some(IBM866),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(
        encoding: &'static Encoding,
        names: &[&str],
        system: Option<&'static Encoding>,
    ) -> Option<&'static Encoding> {
        let raw: Vec<Vec<u8>> = names
            .iter()
            .map(|name| encoding.encode(name).0.into_owned())
            .collect();
        detect_legacy_encoding(&raw, system)
    }

    #[test]
    fn recognises_each_encoding_without_help_from_the_system() {
        let cases: [(&'static Encoding, &[&str]); 5] = [
            (BIG5, &["會議紀錄.docx", "報價單.xlsx", "使用說明.txt"]),
            (GBK, &["会议纪要.docx", "报价单.xlsx", "使用说明.txt"]),
            (
                SHIFT_JIS,
                &["会議録.docx", "はじめに.txt", "新しいフォルダー/"],
            ),
            (EUC_KR, &["회의록.docx", "견적서.xlsx", "사용설명서.txt"]),
            (IBM866, &["документ.docx", "приложение.txt", "отчёт.pdf"]),
        ];
        for (encoding, names) in cases {
            assert_eq!(detect(encoding, names, None), Some(encoding));
            // Enough text: a system with another code page does not change the answer.
            assert_eq!(detect(encoding, names, Some(BIG5)), Some(encoding));
            assert_eq!(detect(encoding, names, Some(SHIFT_JIS)), Some(encoding));
        }
    }

    #[test]
    fn short_names_use_the_encoding_of_the_system() {
        // In "許功蓋" the second byte of every character is a backslash.
        for name in ["許功蓋.txt", "台灣.txt", "測試.pdf"] {
            assert_eq!(detect(BIG5, &[name], Some(BIG5)), Some(BIG5), "{name}");
        }
        assert_eq!(
            detect(SHIFT_JIS, &["予算.txt"], Some(SHIFT_JIS)),
            Some(SHIFT_JIS)
        );
    }

    #[test]
    fn long_names_with_ascii_second_bytes_are_recognised() {
        // The second byte of every character is ASCII, so no two high bytes are neighbours.
        for count in [11, 12, 30] {
            let name = "許".repeat(count) + ".txt";
            assert_eq!(detect(BIG5, &[&name], Some(BIG5)), Some(BIG5), "{count}");
        }
        for system in [None, Some(SHIFT_JIS), Some(BIG5)] {
            let names = ["インストールマニュアル.pdf"];
            assert_eq!(detect(SHIFT_JIS, &names, system), Some(SHIFT_JIS));
        }
    }

    #[test]
    fn many_western_names_are_left_alone() {
        // "généralités1.txt" and so on in CP437: 12 high bytes, some of them two apart.
        let names: Vec<Vec<u8>> = (1..=4)
            .map(|i| [&b"g\x82n\x82ralit\x82s"[..], format!("{i}.txt").as_bytes()].concat())
            .collect();
        for system in [None, Some(BIG5), Some(GBK), Some(SHIFT_JIS), Some(EUC_KR)] {
            assert_eq!(detect_legacy_encoding(&names, system), None);
        }
    }

    #[test]
    fn locale_gives_the_windows_encoding_of_the_language() {
        assert_eq!(encoding_for_locale("zh_TW.UTF-8"), Some(BIG5));
        assert_eq!(encoding_for_locale("zh_CN.UTF-8"), Some(GBK));
        assert_eq!(encoding_for_locale("ja_JP"), Some(SHIFT_JIS));
        assert_eq!(encoding_for_locale("de_DE.UTF-8"), None);
        assert_eq!(encoding_for_locale("C"), None);
    }

    #[test]
    fn western_and_utf8_names_are_left_alone() {
        // "Müller", "façade" and "Zürich" in CP437.
        let western: Vec<Vec<u8>> = [&b"M\x81ller.txt"[..], b"fa\x87ade.jpg", b"Z\x81rich.pdf"]
            .map(<[u8]>::to_vec)
            .to_vec();
        let utf8 = vec!["中文檔名.txt".as_bytes().to_vec()];
        for system in [None, Some(BIG5), Some(SHIFT_JIS)] {
            assert_eq!(detect_legacy_encoding(&western, system), None);
            assert_eq!(detect_legacy_encoding(&western[..1], system), None);
            assert_eq!(detect_legacy_encoding(&utf8, system), None);
        }
    }
}
