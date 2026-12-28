//! Passes the "downloaded from the internet" mark of an archive on to the files it contains.
//!
//! Windows keeps this mark (Mark of the Web) in an alternate data stream named
//! `Zone.Identifier`. SmartScreen and Office Protected View depend on it, so a file that loses it
//! while it is extracted opens without the warning.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

/// The mark to put on every extracted file. Empty when the archive has none.
#[derive(Debug, Clone, Default)]
pub struct ZoneMark {
    zone: Option<u8>,
}

impl ZoneMark {
    /// Reads the mark of an archive. For a split archive one marked volume is enough.
    pub fn of_archive(volumes: &[PathBuf]) -> Self {
        Self {
            zone: volumes.iter().filter_map(|path| read_zone(path)).max(),
        }
    }

    /// Creates an extracted file. It gets the mark before its content, so a cancelled extraction
    /// leaves no unmarked file behind.
    pub fn create_file(&self, path: &Path) -> io::Result<File> {
        let file = File::create(path)?;
        self.apply(path);
        Ok(file)
    }

    /// Puts the mark on an existing file.
    pub fn apply(&self, path: &Path) {
        if let Some(zone) = self.zone {
            // FAT and some network drives have no alternate data streams. The file is still
            // written there, as Windows Explorer does.
            let _ = write_zone(path, zone);
        }
    }
}

/// Internet (3) and restricted (4) are the zones that Windows warns about.
#[cfg(any(windows, test))]
fn parse_zone(stream: &[u8]) -> Option<u8> {
    let text = String::from_utf8_lossy(stream);
    let id = text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        key.trim().eq_ignore_ascii_case("ZoneId").then(|| value.trim().parse::<u8>().ok())?
    });
    match id {
        Some(0..=2) => None,
        Some(4) => Some(4),
        // The stream is there but not readable: keep the warning.
        _ => Some(3),
    }
}

#[cfg(windows)]
fn stream_path(path: &Path) -> io::Result<PathBuf> {
    // An absolute path, because "a:Zone.Identifier" would mean drive A.
    let mut name = std::path::absolute(path)?.into_os_string();
    name.push(":Zone.Identifier");
    Ok(name.into())
}

#[cfg(windows)]
fn read_zone(path: &Path) -> Option<u8> {
    use std::io::Read;
    let mut stream = Vec::new();
    File::open(stream_path(path).ok()?)
        .ok()?
        .take(64 * 1024)
        .read_to_end(&mut stream)
        .ok()?;
    parse_zone(&stream)
}

/// Only the zone is written. The download address in the original mark can be private.
#[cfg(windows)]
fn write_zone(path: &Path, zone: u8) -> io::Result<()> {
    std::fs::write(stream_path(path)?, format!("[ZoneTransfer]\r\nZoneId={zone}\r\n"))
}

#[cfg(not(windows))]
fn read_zone(_path: &Path) -> Option<u8> {
    None
}

#[cfg(not(windows))]
fn write_zone(_path: &Path, _zone: u8) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_untrusted_zones_are_passed_on() {
        assert_eq!(parse_zone(b"[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://a.test/?q=1\r\n"), Some(3));
        assert_eq!(parse_zone(b"[ZoneTransfer]\nzoneid = 4\n"), Some(4));
        assert_eq!(parse_zone(b"[ZoneTransfer]\r\nZoneId=0\r\n"), None);
        assert_eq!(parse_zone(b"[ZoneTransfer]\r\nZoneId=2\r\n"), None);
        assert_eq!(parse_zone(b"damaged"), Some(3));
        assert_eq!(parse_zone(b"[ZoneTransfer]\r\nZoneId=x\r\n"), Some(3));
    }
}
