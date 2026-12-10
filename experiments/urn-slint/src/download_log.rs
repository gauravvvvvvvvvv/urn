// SPDX-License-Identifier: MPL-2.0
//! Bounded terminal download records. Strings are display-only; they never
//! become paths to open, execute or delete. Persistence requires opt-in.
use crate::session_store::AtomicTextFile;
use std::{io, path::PathBuf};

const HEADER: &str = "URN-SLINT-DOWNLOADS-1";
const LIMIT: usize = 128;
const MAX_CHARS: usize = 1024;
const MAX_BYTES: usize = 4 * LIMIT * MAX_CHARS + 1024;

fn safe_record(value: &str) -> String {
    value.chars().filter(|c| !c.is_control() && !matches!(*c,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(MAX_CHARS).collect()
}

fn invalid() -> io::Error { io::Error::new(io::ErrorKind::InvalidData, "Invalid preview download log") }

fn decode(text: &str) -> io::Result<Vec<String>> {
    if text.len() > MAX_BYTES || !text.ends_with('\n') { return Err(invalid()); }
    let mut lines = text.split_terminator('\n');
    if lines.next() != Some(HEADER) { return Err(invalid()); }
    let mut result = Vec::new();
    for line in lines {
        if result.len() >= LIMIT || line.is_empty() || safe_record(line) != line {
            return Err(invalid());
        }
        result.push(line.to_owned());
    }
    Ok(result)
}

fn encode(entries: &[String]) -> String {
    let mut text = format!("{HEADER}\n");
    for entry in entries { text.push_str(entry); text.push('\n'); }
    text
}

#[derive(Default)]
pub struct DownloadLog {
    file: Option<AtomicTextFile>,
    entries: Vec<String>,
    dirty: bool,
}

impl DownloadLog {
    pub fn open(path: Option<PathBuf>) -> io::Result<Self> {
        let file = path.map(AtomicTextFile::open).transpose()?;
        let entries = match &file {
            Some(file) => file.read(MAX_BYTES)?.map(|text| decode(&text)).transpose()?.unwrap_or_default(),
            None => Vec::new(),
        };
        Ok(Self { file, entries, dirty: false })
    }
    pub fn entries(&self) -> &[String] { &self.entries }
    pub fn record(&mut self, text: &str) {
        let text = safe_record(text);
        if text.is_empty() { return; }
        self.entries.insert(0, text);
        self.entries.truncate(LIMIT);
        self.dirty = true;
    }
    pub fn clear(&mut self) {
        self.entries.clear();
        self.dirty = true;
    }
    pub fn flush(&mut self) -> io::Result<()> {
        if self.dirty {
            if let Some(file) = &self.file { file.replace(&encode(&self.entries))?; }
            self.dirty = false;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_sanitized_display_only_log() {
        let mut log = DownloadLog::default();
        for i in 0..200 { log.record(&format!("Saved: fixture-{i}\t\u{202e}.bin")); }
        assert_eq!(log.entries().len(), LIMIT);
        assert_eq!(log.entries()[0], "Saved: fixture-199.bin");
        assert_eq!(decode(&encode(log.entries())).unwrap(), log.entries());
        log.clear();
        log.flush().unwrap();
        assert!(decode(&encode(log.entries())).unwrap().is_empty());
    }

    #[test]
    fn rejects_malformed_or_unbounded_storage() {
        for value in [
            "wrong\n", "URN-SLINT-DOWNLOADS-1\nbad\tentry\n",
            "URN-SLINT-DOWNLOADS-1\nbad\u{202e}entry\n", "URN-SLINT-DOWNLOADS-1\n\n",
            "URN-SLINT-DOWNLOADS-1\nunterminated",
        ] { assert!(decode(value).is_err()); }
        assert!(decode(&format!("{HEADER}\n{}\n", "x".repeat(MAX_CHARS + 1))).is_err());
        assert!(decode(&format!("{HEADER}\n{}", "x\n".repeat(LIMIT + 1))).is_err());
    }
    #[test]
    fn persistence_round_trip_and_clear() {
        let path = std::env::temp_dir().join(format!("urn-download-log-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&path).unwrap();
        let file = path.join("downloads.txt");
        {
            let mut log = DownloadLog::open(Some(file.clone())).unwrap();
            log.record("Saved: fixture.bin (42 bytes)");
            log.flush().unwrap();
            assert!(DownloadLog::open(Some(file.clone())).is_err());
        }
        {
            let mut log = DownloadLog::open(Some(file.clone())).unwrap();
            assert_eq!(log.entries(), &["Saved: fixture.bin (42 bytes)"]);
            log.clear();
            log.flush().unwrap();
        }
        assert!(DownloadLog::open(Some(file)).unwrap().entries().is_empty());
        std::fs::remove_dir_all(path).unwrap();
    }
}
