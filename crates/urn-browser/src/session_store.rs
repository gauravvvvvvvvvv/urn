// SPDX-License-Identifier: MPL-2.0
//! Opt-in URL-only session persistence. This is not a cookie/password profile.
//! The OS releases the exclusive writer lock when the host exits or crashes.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use urn_engine::{RequestPolicy, Url};

pub const MAX_TABS: usize = 64;
const MAX_URL_BYTES: usize = 16_384;
const MAX_BYTES: usize = 128 + MAX_TABS * (MAX_URL_BYTES + 8);
const VERSION: &str = "URN-SESSION-2";
const LEGACY_VERSION: &str = "URN-SESSION-1";

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub fn persistable(url: &Url) -> bool {
    url.as_str().len() <= MAX_URL_BYTES
        && !url
            .as_str()
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
        && RequestPolicy::default().allows_url(url)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub active: usize,
    pub tabs: Vec<Url>,
    pub tab_metadata: Vec<(usize, bool)>,
    pub record_history: bool,
}

impl Snapshot {
    fn validate(&self) -> io::Result<()> {
        if self.tabs.is_empty()
            || self.tabs.len() > MAX_TABS
            || self.active >= self.tabs.len()
            || !self.tabs.iter().all(persistable)
            || self.tab_metadata.len() != self.tabs.len()
            || self
                .tab_metadata
                .iter()
                .any(|(workspace, _)| *workspace >= crate::workspace::WORKSPACES.len())
        {
            return Err(invalid("invalid session tab list"));
        }
        Ok(())
    }

    pub(crate) fn encode(&self) -> io::Result<String> {
        self.validate()?;
        let mut text = format!(
            "{VERSION}\n{}\n{}\n",
            self.active,
            u8::from(self.record_history)
        );
        for (url, (workspace, pinned)) in self.tabs.iter().zip(&self.tab_metadata) {
            text.push_str(&format!("{workspace}\t{}\t{url}\n", u8::from(*pinned)));
        }
        Ok(text)
    }

    pub(crate) fn decode(text: &str) -> io::Result<Self> {
        if text.len() > MAX_BYTES || !text.ends_with('\n') {
            return Err(invalid("invalid session file size or termination"));
        }
        let mut lines = text.split_terminator('\n');
        let legacy = match lines.next() {
            Some(VERSION) => false,
            Some(LEGACY_VERSION) => true,
            _ => return Err(invalid("unsupported session version")),
        };
        let active = lines
            .next()
            .and_then(|line| line.parse::<usize>().ok())
            .ok_or_else(|| invalid("invalid session active index"))?;
        let flag = |text: Option<&str>| match text {
            Some("0") => Ok(false),
            Some("1") => Ok(true),
            _ => Err(invalid("invalid session flag")),
        };
        let record_history = if legacy { true } else { flag(lines.next())? };
        let mut tabs = Vec::new();
        let mut tab_metadata = Vec::new();
        for line in lines {
            let (workspace, pinned, line) = if legacy {
                (0, false, line)
            } else {
                let mut parts = line.splitn(3, '\t');
                let workspace = parts
                    .next()
                    .and_then(|v| v.parse::<usize>().ok())
                    .ok_or_else(|| invalid("invalid workspace index"))?;
                let pinned = flag(parts.next())?;
                let url = parts.next().ok_or_else(|| invalid("missing tab URL"))?;
                (workspace, pinned, url)
            };
            if tabs.len() >= MAX_TABS
                || line.len() > MAX_URL_BYTES
                || line.is_empty()
                || line.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return Err(invalid("invalid session URL"));
            }
            let url = Url::parse(line).map_err(|_| invalid("invalid session URL"))?;
            tabs.push(url);
            tab_metadata.push((workspace, pinned));
        }
        let snapshot = Self {
            active,
            tabs,
            tab_metadata,
            record_history,
        };
        snapshot.validate()?;
        Ok(snapshot)
    }
}

/// A single writer for bounded UTF-8 files. File content remains caller-owned:
/// callers must validate existing data before writing anything.
pub(crate) struct AtomicTextFile {
    path: PathBuf,
    _writer_lock: File,
}

fn sibling(path: &Path, suffix: &str) -> io::Result<PathBuf> {
    let mut name = path
        .file_name()
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "storage path needs a filename")
        })?
        .to_os_string();
    name.push(suffix);
    Ok(path.with_file_name(name))
}

impl AtomicTextFile {
    pub(crate) fn open(path: PathBuf) -> io::Result<Self> {
        let lock_path = sibling(&path, ".urn-writer-lock")?;
        let writer_lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(lock_path)?;
        Ok(Self {
            path,
            _writer_lock: writer_lock,
        })
    }

    pub(crate) fn read(&self, limit: usize) -> io::Result<Option<String>> {
        match File::open(&self.path) {
            Ok(file) => {
                let mut text = String::new();
                file.take((limit + 1) as u64).read_to_string(&mut text)?;
                if text.len() > limit {
                    return Err(invalid("storage file exceeds size limit"));
                }
                Ok(Some(text))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn replace(&self, text: &str) -> io::Result<()> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let temporary = sibling(
            &self.path,
            &format!(".urn-tmp-{}-{nonce}", std::process::id()),
        )?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        let result = (|| -> io::Result<()> {
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temporary, &self.path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
}

pub struct SessionStore {
    file: AtomicTextFile,
    last_saved: Option<Snapshot>,
}

impl SessionStore {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        let file = AtomicTextFile::open(path)?;
        let last_saved = file
            .read(MAX_BYTES)?
            .map(|text| Snapshot::decode(&text))
            .transpose()?;
        Ok(Self { file, last_saved })
    }

    pub fn initial(&self) -> Option<&Snapshot> {
        self.last_saved.as_ref()
    }

    pub fn save(&mut self, snapshot: &Snapshot) -> io::Result<()> {
        if self.last_saved.as_ref() == Some(snapshot) {
            return Ok(());
        }
        let text = snapshot.encode()?;
        self.file.replace(&text)?;
        self.last_saved = Some(snapshot.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Snapshot {
        Snapshot {
            active: 1,
            tabs: vec![
                Url::parse("https://example.com/a?x=1#fragment").unwrap(),
                Url::parse("about:blank").unwrap(),
            ],
            tab_metadata: vec![(0, true), (2, false)],
            record_history: false,
        }
    }

    #[test]
    fn round_trip_and_reject_malformed_or_privileged_entries() {
        let snapshot = sample();
        assert_eq!(
            Snapshot::decode(&snapshot.encode().unwrap()).unwrap(),
            snapshot
        );
        for text in [
            "URN-SESSION-2\n0\nabout:blank\n",
            "URN-SESSION-1\n1\nabout:blank\n",
            "URN-SESSION-1\n0\n",
            "URN-SESSION-1\n0\nabout:blank",
            "URN-SESSION-1\n0\nfile:///private\n",
            "URN-SESSION-1\n0\nhttps://user:pass@example.com/\n",
            "URN-SESSION-1\n0\nhttps://example.com/a\tb\n",
        ] {
            assert!(Snapshot::decode(text).is_err(), "{text:?}");
        }
        let migrated = Snapshot::decode("URN-SESSION-1\n0\nabout:blank\n").unwrap();
        assert_eq!(migrated.tab_metadata, vec![(0, false)]);
        assert!(migrated.record_history);
        assert!(Snapshot::decode("URN-SESSION-2\n0\n0\n3\t0\tabout:blank\n").is_err());
        assert!(Snapshot::decode("URN-SESSION-2\n0\n0\n0\t2\tabout:blank\n").is_err());
        let oversized = format!(
            "{VERSION}\n0\n1\n{}",
            "0\t0\tabout:blank\n".repeat(MAX_TABS + 1)
        );
        assert!(Snapshot::decode(&oversized).is_err());
    }

    #[test]
    fn writer_lock_is_exclusive_and_replacement_survives_reopen() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("urn-session-test-{}-{nonce}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("session.txt");
        let mut store = SessionStore::open(path.clone()).unwrap();
        assert!(store.initial().is_none());
        assert!(SessionStore::open(path.clone()).is_err());
        let first = sample();
        store.save(&first).unwrap();
        let mut second = first.clone();
        second.active = 0;
        store.save(&second).unwrap();
        drop(store);
        let reopened = SessionStore::open(path.clone()).unwrap();
        assert_eq!(reopened.initial(), Some(&second));
        drop(reopened);
        fs::remove_dir_all(directory).unwrap();
    }
}
