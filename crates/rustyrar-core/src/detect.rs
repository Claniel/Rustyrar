use std::io::Read;
use std::path::Path;

use crate::formats::Cancellable;
use crate::formats::tar_fmt::GzReader;
use crate::progress::CancelToken;
use crate::volume::{MultiVolumeReader, VolumeSet, resolve_volume_set, strip_volume_suffix};
use crate::{ArchiveFormat, RustyRarError};

/// Detect archive format from magic bytes first (including across split volumes `.001` / `.part1.rar`),
/// falling back to extension when needed.
/// Distinguishes `.tar.gz`/`.tgz` vs single `.gz`, and `.tar.zst`/`.tzst` vs single `.zst`.
pub fn detect_format(path: &Path) -> Result<ArchiveFormat, RustyRarError> {
    detect_format_with(path, &CancelToken::new())
}

/// Like `detect_format`, but can be cancelled: to tell a TAR in a compressed file, its start has to
/// be unpacked.
pub(crate) fn detect_format_with(
    path: &Path,
    cancel: &CancelToken,
) -> Result<ArchiveFormat, RustyRarError> {
    let vol_set = resolve_volume_set(path)?;
    let detected = detect_by_magic_set(&vol_set, cancel)?;
    // Then it may not have been recognised.
    cancel.check()?;
    match detected {
        Some(fmt) => Ok(fmt),
        None => detect_by_extension(&vol_set.logical_archive_path),
    }
}

pub fn detect_by_extension(path: &Path) -> Result<ArchiveFormat, RustyRarError> {
    let raw_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let stripped = strip_volume_suffix(raw_name);
    let name = stripped.to_ascii_lowercase();

    if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        return Ok(ArchiveFormat::TarGz);
    }
    if name.ends_with(".tar.zst") || name.ends_with(".tzst") {
        return Ok(ArchiveFormat::TarZst);
    }

    match Path::new(&name)
        .extension()
        .and_then(|s| s.to_str())
    {
        Some("zip") => Ok(ArchiveFormat::Zip),
        Some("7z") => Ok(ArchiveFormat::SevenZ),
        Some("rar") => Ok(ArchiveFormat::Rar),
        Some("tar") => Ok(ArchiveFormat::Tar),
        Some("gz") => Ok(ArchiveFormat::Gz),
        Some("zst") | Some("zstd") => Ok(ArchiveFormat::Zst),
        _ => Err(RustyRarError::UnsupportedFormat(
            path.display().to_string(),
        )),
    }
}

fn detect_by_magic_set(
    vol_set: &VolumeSet,
    cancel: &CancelToken,
) -> Result<Option<ArchiveFormat>, RustyRarError> {
    let mut reader = Cancellable::new(MultiVolumeReader::open(vol_set)?, cancel);
    let mut head = [0u8; 512];
    let n = read_up_to(&mut reader, &mut head)?;
    let buf = &head[..n];

    // ZIP: PK\x03\x04, PK\x05\x06 (empty), PK\x07\x08 (spanned)
    if buf.len() >= 4
        && (buf.starts_with(b"PK\x03\x04")
            || buf.starts_with(b"PK\x05\x06")
            || buf.starts_with(b"PK\x07\x08"))
    {
        return Ok(Some(ArchiveFormat::Zip));
    }

    // 7z: 37 7A BC AF 27 1C
    if buf.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        return Ok(Some(ArchiveFormat::SevenZ));
    }

    // RAR4 (Rar!\x1A\x07\x00) or RAR5 (Rar!\x1A\x07\x01\x00)
    if buf.starts_with(b"Rar!\x1A\x07\x00") || buf.starts_with(b"Rar!\x1A\x07\x01\x00") {
        return Ok(Some(ArchiveFormat::Rar));
    }

    let lower = vol_set
        .logical_archive_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();

    // GZIP: 1F 8B -> check extension or inner tar header
    if buf.starts_with(&[0x1F, 0x8B]) {
        if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") || gzip_holds_tar(vol_set, cancel) {
            return Ok(Some(ArchiveFormat::TarGz));
        }
        return Ok(Some(ArchiveFormat::Gz));
    }

    // ZSTD: 28 B5 2F FD -> check extension or inner tar header
    if buf.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
        if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") || zstd_holds_tar(vol_set, cancel) {
            return Ok(Some(ArchiveFormat::TarZst));
        }
        return Ok(Some(ArchiveFormat::Zst));
    }

    // TAR
    if is_tar_header(buf) {
        return Ok(Some(ArchiveFormat::Tar));
    }

    Ok(None)
}

/// "ustar" at offset 257, or in older files a correct checksum of the header.
fn is_tar_header(head: &[u8]) -> bool {
    if head.get(257..262) == Some(b"ustar") {
        return true;
    }
    let Some(stored) = head.get(148..156).filter(|_| head.len() == 512) else {
        return false;
    };
    let digits: String = stored
        .iter()
        .skip_while(|b| **b == b' ')
        .take_while(|b| !matches!(**b, b' ' | 0))
        .map(|b| char::from(*b))
        .collect();
    // It counts itself as spaces.
    let others = head[..148].iter().chain(&head[156..]);
    let sum = 8 * 32 + others.map(|b| u32::from(*b)).sum::<u32>();
    head[0] != 0 && u32::from_str_radix(&digits, 8) == Ok(sum)
}

fn read_up_to<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<usize, RustyRarError> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..])? {
            0 => break,
            n => filled += n,
        }
    }
    Ok(filled)
}

fn gzip_holds_tar(vol_set: &VolumeSet, cancel: &CancelToken) -> bool {
    let Ok(r) = MultiVolumeReader::open(vol_set) else {
        return false;
    };
    let mut decoder = GzReader::new(Cancellable::new(r, cancel));
    let mut inner = [0u8; 265];
    read_exact_prefix(&mut decoder, &mut inner) && &inner[257..262] == b"ustar"
}

fn zstd_holds_tar(vol_set: &VolumeSet, cancel: &CancelToken) -> bool {
    let Ok(r) = MultiVolumeReader::open(vol_set) else {
        return false;
    };
    let Ok(mut decoder) = zstd::stream::read::Decoder::new(Cancellable::new(r, cancel)) else {
        return false;
    };
    let mut inner = [0u8; 265];
    read_exact_prefix(&mut decoder, &mut inner) && &inner[257..262] == b"ustar"
}

fn read_exact_prefix<R: Read>(reader: &mut R, buf: &mut [u8]) -> bool {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => return false,
            Ok(n) => filled += n,
            Err(_) => return false,
        }
    }
    true
}

/// Strip multi-volume and archive compound extensions for "Extract to [Folder Name]" mode.
/// The result is always the name of a folder inside the parent.
pub fn archive_folder_stem(path: &Path) -> String {
    let stem = stem_of_name(path);
    // `...zip` would otherwise give `..`, and extracting there would write into the folder above.
    // Other names of only dots and spaces are hard to see.
    if stem.trim_matches(['.', ' ']).is_empty() || stem.contains(std::path::is_separator) {
        return "archive".to_owned();
    }
    stem
}

fn stem_of_name(path: &Path) -> String {
    let raw_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("archive");
    let stripped = strip_volume_suffix(raw_name);
    let name = stripped.as_str();
    let lower = name.to_ascii_lowercase();
    for suffix in [
        ".tar.gz", ".tar.zst", ".tar.bz2", ".tar.xz", ".tgz", ".tzst", ".tbz2", ".tbz", ".txz",
        // Other endings of GZ and BZ2 files.
        ".tar.gzip", ".tar.bz", ".gzip", ".bz",
        ".zip", ".7z", ".rar", ".tar", ".gz", ".zst", ".bz2", ".xz", ".iso", ".cab", ".lha", ".lzh",
    ] {
        if lower.ends_with(suffix) && name.len() > suffix.len() {
            return name[..name.len() - suffix.len()].to_owned();
        }
    }
    Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("archive")
        .to_owned()
}
