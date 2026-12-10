// SPDX-License-Identifier: MPL-2.0
//! Opt-in, bounded, in-memory browser console transcript.
use std::collections::VecDeque;

const MAX_LINES: usize = 100;
const MAX_CHARS: usize = 1024;

#[derive(Default)]
pub struct ConsoleLog(VecDeque<String>);

impl ConsoleLog {
    pub fn push(&mut self, message: &str) {
        let line: String = message
            .chars()
            .take(MAX_CHARS)
            .map(|c| {
                if c.is_control()
                    || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' |
                '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        if self.0.len() == MAX_LINES {
            self.0.pop_front();
        }
        self.0.push_back(line);
    }

    pub fn text(&self) -> String {
        self.0
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\r\n")
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_and_sanitized() {
        let mut log = ConsoleLog::default();
        for i in 0..110 {
            log.push(&format!("line {i}"));
        }
        assert_eq!(log.0.len(), 100);
        assert_eq!(log.0.front().unwrap(), "line 10");
        log.push("x\0\n\u{202e}z");
        assert_eq!(log.0.back().unwrap(), "x   z");
        log.push(&"a".repeat(2000));
        assert_eq!(log.0.back().unwrap().len(), 1024);
        log.clear();
        assert!(log.text().is_empty());
    }
}
