//! Other file systems to test with.

use std::fs;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;
use tempfile::TempDir;

/// A disk image without extended attributes and without a rename that never replaces, detached when
/// dropped. There macOS keeps the attributes of `x` in a file `._x`, which an archive can name.
pub struct Disk {
    pub mount: PathBuf,
    _tmp: TempDir,
}

/// The file systems to try, with an image size that each accepts.
const DISKS: [(&str, &str); 2] = [("ExFAT", "20m"), ("MS-DOS FAT32", "40m")];

impl Disk {
    /// `None`, with a message, if this system cannot make or attach such an image.
    fn new((file_system, size): (&str, &str)) -> Option<Self> {
        let tmp = TempDir::new().unwrap();
        let image = tmp.path().join("disk.dmg");
        let mount = tmp.path().join("mnt");
        fs::create_dir(&mount).unwrap();
        let run = |command: &mut Command| command.status().is_ok_and(|status| status.success());
        let made = run(Command::new("hdiutil")
            .args([
                "create",
                "-quiet",
                "-size",
                size,
                "-fs",
                file_system,
                "-volname",
                "RRTEST",
            ])
            .arg(&image))
            && run(Command::new("hdiutil")
                .args(["attach", "-quiet", "-nobrowse", "-mountpoint"])
                .arg(&mount)
                .arg(&image));
        if !made {
            // Written directly, so that the test runner does not hide it.
            let message = "hdiutil cannot make or attach an image";
            let _ = writeln!(std::io::stderr(), "NOT TESTED on {file_system}: {message}");
            return None;
        }
        Some(Self { mount, _tmp: tmp })
    }

    /// Whether the folder is on another disk than the one around it.
    fn is_mounted(&self) -> bool {
        let device = |path: &Path| fs::metadata(path).map(|meta| meta.dev()).ok();
        device(&self.mount) != device(self._tmp.path())
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let mut error = String::new();
        let mut detach = || {
            let mut command = Command::new("hdiutil");
            command.args(["detach", "-force"]).arg(&self.mount);
            match command.output() {
                Ok(output) if output.status.success() => return true,
                Ok(output) => error = String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                Err(e) => error = e.to_string(),
            }
            // It can report an error, such as a timeout, and still detach the image.
            !self.is_mounted()
        };
        // On a busy Mac, the system can still use a new disk for a while.
        let detached = (0..60).any(|attempt| {
            if attempt > 0 {
                sleep(Duration::from_secs(1));
            }
            detach()
        });
        if !detached {
            let mount = self.mount.display();
            let message = format!("a test image is still mounted at {mount}: {error}");
            // A second panic would abort without the first one's message.
            assert!(std::thread::panicking(), "{message}");
            eprintln!("{message}");
        }
    }
}

pub fn disks() -> impl Iterator<Item = Disk> {
    DISKS.into_iter().filter_map(Disk::new)
}
