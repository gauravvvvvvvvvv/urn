// SPDX-License-Identifier: MPL-2.0
//! Small browser-owned bookmark and recent-navigation collections.
//! Full URLs and titles are sensitive data; disk storage is opt-in.

use crate::session_store::{AtomicTextFile, persistable};
use std::io;
use std::path::PathBuf;
use urn_engine::Url;

const BOOKMARKS_LIMIT: usize = 256;
const HISTORY_LIMIT: usize = 256;
const TITLE_LIMIT: usize = 120;
const MAX_BYTES: usize = 128 + (BOOKMARKS_LIMIT + HISTORY_LIMIT) * (16_384 + TITLE_LIMIT * 4 + 4);
const HEADER: &str = "URN-LIBRARY-1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub url: Url,
    pub title: String,
}

fn eligible(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && persistable(url)
}

fn safe_title(title: &str) -> String {
    // Prevent control characters and bidi overrides from spoofing native chrome.
    title.chars().filter(|c| !c.is_control() &&
        !matches!(*c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(TITLE_LIMIT).collect::<String>().trim().to_owned()
}

impl Entry {
    fn new(url: &Url, title: Option<&str>) -> Option<Self> {
        if !eligible(url) {
            return None;
        }
        Some(Self {
            url: url.clone(),
            title: safe_title(title.unwrap_or_default()),
        })
    }

    pub fn label(&self) -> String {
        let host = self.url.host_str().unwrap_or("Unknown host");
        if self.title.is_empty() {
            self.url.as_str().chars().take(120).collect()
        } else {
            format!("{host} | {}", self.title)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct LibraryData {
    bookmarks: Vec<Entry>,
    history: Vec<Entry>,
}

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid URN library file")
}

impl LibraryData {
    fn encode(&self) -> String {
        let mut text = format!("{HEADER}\n");
        for (kind, entries) in [("B", &self.bookmarks), ("H", &self.history)] {
            for entry in entries {
                text.push_str(&format!("{kind}\t{}\t{}\n", entry.url, entry.title));
            }
        }
        text
    }

    fn decode(text: &str) -> io::Result<Self> {
        if text.len() > MAX_BYTES || !text.ends_with('\n') {
            return Err(bad());
        }
        let mut lines = text.split_terminator('\n');
        if lines.next() != Some(HEADER) {
            return Err(bad());
        }
        let mut data = Self::default();
        for line in lines {
            let mut parts = line.splitn(3, '\t');
            let kind = parts.next().ok_or_else(bad)?;
            let raw = parts.next().ok_or_else(bad)?;
            let title = parts.next().ok_or_else(bad)?;
            if raw.len() > 16_384
                || raw.chars().any(|c| c.is_control() || c.is_whitespace())
                || safe_title(title) != title
            {
                return Err(bad());
            }
            let url = Url::parse(raw).map_err(|_| bad())?;
            let entry = Entry::new(&url, Some(title)).ok_or_else(bad)?;
            let (entries, limit) = match kind {
                "B" => (&mut data.bookmarks, BOOKMARKS_LIMIT),
                "H" => (&mut data.history, HISTORY_LIMIT),
                _ => return Err(bad()),
            };
            if entries.len() >= limit || entries.iter().any(|e| e.url == url) {
                return Err(bad());
            }
            entries.push(entry);
        }
        Ok(data)
    }

    fn toggle(&mut self, entry: Entry) -> io::Result<bool> {
        if let Some(index) = self.bookmarks.iter().position(|e| e.url == entry.url) {
            self.bookmarks.remove(index);
            return Ok(false);
        }
        if self.bookmarks.len() >= BOOKMARKS_LIMIT {
            return Err(io::Error::other("Bookmark limit reached"));
        }
        self.bookmarks.insert(0, entry);
        Ok(true)
    }

    fn visit(&mut self, entry: Entry) {
        if let Some(index) = self.history.iter().position(|e| e.url == entry.url) {
            if index == 0 && self.history[0] == entry {
                return;
            }
            self.history.remove(index);
        }
        self.history.insert(0, entry);
        self.history.truncate(HISTORY_LIMIT);
    }
}

#[derive(Default)]
pub struct Library {
    data: LibraryData,
    file: Option<AtomicTextFile>,
    dirty: bool,
}

impl Library {
    /// Without a file path the library exists only for this process.
    pub fn open(path: Option<PathBuf>) -> io::Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let file = AtomicTextFile::open(path)?;
        let data = file
            .read(MAX_BYTES)?
            .map(|text| LibraryData::decode(&text))
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            data,
            file: Some(file),
            dirty: false,
        })
    }

    pub fn bookmarks(&self) -> &[Entry] {
        &self.data.bookmarks
    }
    pub fn history(&self) -> &[Entry] {
        &self.data.history
    }
    pub fn contains(&self, url: &Url) -> bool {
        self.data.bookmarks.iter().any(|entry| &entry.url == url)
    }

    pub fn toggle_bookmark(&mut self, url: &Url, title: Option<&str>) -> io::Result<bool> {
        let entry = Entry::new(url, title)
            .ok_or_else(|| io::Error::other("Only HTTP(S) pages can be bookmarked"))?;
        let added = self.data.toggle(entry)?;
        self.dirty = true;
        Ok(added)
    }

    /// True only if the ordered recent-page collection changed. Hosts can
    /// avoid rebuilding native list controls for duplicate load notifications.
    pub fn visit(&mut self, url: &Url, title: Option<&str>) -> bool {
        if let Some(entry) = Entry::new(url, title) {
            if self.data.history.first() == Some(&entry) {
                return false;
            }
            self.data.visit(entry);
            self.dirty = true;
            return true;
        }
        false
    }

    pub fn clear_history(&mut self) {
        self.data.history.clear();
        self.dirty = true;
    }

    pub fn flush(&mut self) -> io::Result<()> {
        if self.dirty {
            if let Some(file) = &self.file {
                file.replace(&self.data.encode())?;
            }
            self.dirty = false;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmark_toggle_and_history_deduplication() {
        let a = Url::parse("https://example.org/a").unwrap();
        let b = Url::parse("https://example.org/b").unwrap();
        let mut library = Library::default();
        assert!(library.toggle_bookmark(&a, Some("a")).unwrap());
        assert!(library.contains(&a));
        assert!(!library.toggle_bookmark(&a, None).unwrap());
        assert!(library.visit(&a, Some("A")));
        assert!(!library.visit(&a, Some("A")));
        assert!(library.visit(&b, Some("B")));
        library.visit(&a, Some("updated"));
        assert_eq!(library.history().len(), 2);
        assert_eq!(library.history()[0].title, "updated");
        assert_eq!(library.history()[1].url, b);
        library.clear_history();
        assert!(library.history().is_empty());
    }

    #[test]
    fn format_round_trips_and_rejects_privileged_malformed_and_duplicate_entries() {
        let mut data = LibraryData::default();
        let url = Url::parse("https://example.org/?a=1#x").unwrap();
        let entry = Entry::new(&url, Some("a\tb\u{202e}c")).unwrap();
        assert_eq!(entry.title, "abc");
        data.toggle(entry.clone()).unwrap();
        data.visit(entry);
        assert_eq!(LibraryData::decode(&data.encode()).unwrap(), data);
        for text in [
            "URN-LIBRARY-2\n",
            "URN-LIBRARY-1\nB\tfile:///C:/private\tX\n",
            "URN-LIBRARY-1\nB\thttps://user:pass@example.org/\tX\n",
            "URN-LIBRARY-1\nB\thttps://example.org/\tA\tB\n",
            "URN-LIBRARY-1\nH\thttps://example.org/\tA\nH\thttps://example.org/\tB\n",
            "URN-LIBRARY-1\nQ\thttps://example.org/\tX\n",
        ] {
            assert!(LibraryData::decode(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn history_is_bounded_and_no_implicit_disk_writes() {
        let mut library = Library::default();
        for i in 0..300 {
            library.visit(
                &Url::parse(&format!("https://example.org/{i}")).unwrap(),
                None,
            );
        }
        assert_eq!(library.history().len(), HISTORY_LIMIT);
        assert_eq!(library.history()[0].url.path(), "/299");
        assert_eq!(library.history().last().unwrap().url.path(), "/44");
        assert!(library.file.is_none());
        library.flush().unwrap();
    }
}
