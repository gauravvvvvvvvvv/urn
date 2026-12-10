// SPDX-License-Identifier: MPL-2.0
//! Own a new temporary directory for this host and its content subprocesses.
//! Only the directory created by this process is ever removed.
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct TempRoot(Option<PathBuf>);

impl TempRoot {
    pub fn create(parent: &Path) -> io::Result<Self> {
        let parent = std::fs::canonicalize(parent)?;
        if !parent.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "temporary parent is not a directory",
            ));
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        for attempt in 0..32 {
            let path = parent.join(format!(
                "urn-temporary-{}-{nonce}-{attempt}",
                std::process::id()
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self(Some(path))),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "temporary directory name collision",
        ))
    }

    pub fn path(&self) -> &Path {
        self.0.as_deref().expect("owned temporary root")
    }

    pub fn cleanup(mut self) -> io::Result<()> {
        let path = self.0.take().expect("owned temporary root");
        // Do not remove any siblings or sweep other processes' roots.
        std::fs::remove_dir_all(path)
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

/// Independent of the normal browser's lifetime. The child creates its own
/// nested root; this supervisor removes the outer root even after abnormal
/// child exit. No arbitrary path or executable is accepted from web content.
#[cfg(windows)]
pub fn supervise(executable: io::Result<PathBuf>) -> io::Result<std::process::ExitStatus> {
    let root = TempRoot::create(&std::env::temp_dir())?;
    let mut command = std::process::Command::new(executable?);
    command
        .arg("--temporary-window")
        .env("TEMP", root.path())
        .env("TMP", root.path())
        .env_remove("URN_SESSION_FILE")
        .env_remove("URN_LIBRARY_FILE")
        .env_remove("URN_SITE_PROFILE_DIR");
    let result = command.status();
    // Even if spawn fails or the host crashes, attempt removal. Surviving
    // renderer handles can prevent deletion; report failure, never sweep.
    root.cleanup()?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owns_only_its_own_tree() {
        let parent = TempRoot::create(&std::env::temp_dir()).unwrap();
        let a = TempRoot::create(parent.path()).unwrap();
        let b = TempRoot::create(parent.path()).unwrap();
        let sibling = parent.path().join("unrelated");
        std::fs::write(&sibling, b"keep").unwrap();
        std::fs::create_dir(a.path().join("storage")).unwrap();
        std::fs::write(a.path().join("storage/db"), b"synthetic").unwrap();
        let removed = a.path().to_owned();
        a.cleanup().unwrap();
        assert!(!removed.exists());
        assert!(b.path().is_dir());
        assert_eq!(std::fs::read(sibling).unwrap(), b"keep");
        drop(b);
        parent.cleanup().unwrap();
    }
}
