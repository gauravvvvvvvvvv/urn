// SPDX-License-Identifier: MPL-2.0
//! Single atomic fixture session containing both existing native tab metadata
//! and the real Servo URL back/forward projection. Legacy sessions migrate.
use crate::session_store::{AtomicTextFile, Snapshot};
use std::{io, path::PathBuf};
use urn_engine::{RequestPolicy, UrlHistory};

const HEADER: &str = "URN-SLINT-SESSION-1";
const MAX_BYTES: usize = 28 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewSnapshot {
    pub base: Snapshot,
    pub histories: Vec<Option<UrlHistory>>,
}

fn invalid() -> io::Error { io::Error::new(io::ErrorKind::InvalidData, "Invalid preview history session") }

impl PreviewSnapshot {
    fn validate(&self) -> io::Result<()> {
        crate::validate_preview_session(&self.base)?;
        if self.histories.len() != self.base.tabs.len() { return Err(invalid()); }
        let policy = RequestPolicy::controlled_loopback();
        for (url, history) in self.base.tabs.iter().zip(&self.histories) {
            if let Some(history) = history {
                if !history.valid_for(&policy) || history.entries.get(history.current) != Some(url)
                    || history.entries.iter().any(|entry| crate::fixture_address(entry.as_str()).is_err()) {
                    return Err(invalid());
                }
            }
        }
        Ok(())
    }

    fn encode(&self) -> io::Result<String> {
        self.validate()?;
        let base = self.base.encode()?;
        let mut result = format!("{HEADER}\n{}\n{base}", base.len());
        for history in &self.histories {
            if let Some(history) = history {
                result.push_str(&format!("{}\t{}\n", history.entries.len(), history.current));
                for url in &history.entries { result.push_str(url.as_str()); result.push('\n'); }
            } else { result.push_str("0\t0\n"); }
        }
        if result.len() > MAX_BYTES { return Err(invalid()); }
        Ok(result)
    }

    fn decode(text: &str) -> io::Result<Self> {
        if text.len() > MAX_BYTES || !text.ends_with('\n') { return Err(invalid()); }
        let (header, rest) = text.split_once('\n').ok_or_else(invalid)?;
        if header != HEADER {
            let base = Snapshot::decode(text)?;
            let result = Self { histories: vec![None; base.tabs.len()], base };
            result.validate()?;
            return Ok(result);
        }
        let (size, payload) = rest.split_once('\n').ok_or_else(invalid)?;
        let size = size.parse::<usize>().map_err(|_| invalid())?;
        if size > payload.len() || !payload.is_char_boundary(size) { return Err(invalid()); }
        let (base, histories) = payload.split_at(size);
        let base = Snapshot::decode(base)?;
        crate::validate_preview_session(&base)?;
        let mut lines = histories.split_terminator('\n');
        let mut result = Self { base, histories: Vec::new() };
        for _ in &result.base.tabs {
            let (count, current) = lines.next().and_then(|line| line.split_once('\t')).ok_or_else(invalid)?;
            let count = count.parse::<usize>().map_err(|_| invalid())?;
            let current = current.parse::<usize>().map_err(|_| invalid())?;
            if count == 0 && current == 0 {
                result.histories.push(None);
                continue;
            }
            if count == 0 || count > 64 || current >= count { return Err(invalid()); }
            let mut entries = Vec::with_capacity(count);
            for _ in 0..count {
                entries.push(crate::fixture_address(lines.next().ok_or_else(invalid)?).map_err(|_| invalid())?);
            }
            result.histories.push(Some(UrlHistory { entries, current }));
        }
        if lines.next().is_some() { return Err(invalid()); }
        result.validate()?;
        Ok(result)
    }
}

pub struct PreviewSessionStore {
    file: AtomicTextFile,
    initial: Option<PreviewSnapshot>,
}

impl PreviewSessionStore {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        let file = AtomicTextFile::open(path)?;
        let initial = file.read(MAX_BYTES)?.map(|text| PreviewSnapshot::decode(&text)).transpose()?;
        Ok(Self { file, initial })
    }
    pub fn initial(&self) -> Option<&PreviewSnapshot> { self.initial.as_ref() }
    pub fn save(&mut self, snapshot: &PreviewSnapshot) -> io::Result<()> {
        if self.initial.as_ref() == Some(snapshot) { return Ok(()); }
        self.file.replace(&snapshot.encode()?)?;
        self.initial = Some(snapshot.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use urn_engine::Url;

    fn snapshot() -> PreviewSnapshot {
        let a = Url::parse("http://127.0.0.1:8765/a").unwrap();
        let b = Url::parse("http://127.0.0.1:8765/b").unwrap();
        let c = Url::parse("http://127.0.0.1:8765/c").unwrap();
        PreviewSnapshot {
            base: Snapshot { active: 0, tabs: vec![b.clone()], tab_metadata: vec![(0, true)], record_history: false },
            histories: vec![Some(UrlHistory { entries: vec![a, b, c], current: 1 })],
        }
    }
    #[test]
    fn round_trip_actual_back_forward_order_and_legacy_migration() {
        let value = snapshot();
        assert_eq!(PreviewSnapshot::decode(&value.encode().unwrap()).unwrap(), value);
        let legacy = PreviewSnapshot::decode(&value.base.encode().unwrap()).unwrap();
        assert_eq!(legacy.base, value.base);
        assert_eq!(legacy.histories, vec![None]);
    }
    #[test]
    fn mismatched_selected_entry_and_external_addresses_fail_closed() {
        let mut value = snapshot();
        value.histories[0].as_mut().unwrap().current = 0;
        assert!(value.encode().is_err());
        value.histories[0].as_mut().unwrap().current = 1;
        value.histories[0].as_mut().unwrap().entries[2] = Url::parse("https://example.org/").unwrap();
        assert!(value.encode().is_err());
        assert!(PreviewSnapshot::decode("URN-SLINT-SESSION-1\n999999999\n").is_err());
        assert!(PreviewSnapshot::decode(&(snapshot().encode().unwrap() + "unexpected\n")).is_err());
    }
}
