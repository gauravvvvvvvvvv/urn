// SPDX-License-Identifier: MPL-2.0
//! Per-tab native layout zoom; integer steps avoid floating-point drift.

const LEVELS: [u16; 14] = [50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300, 400];
const DEFAULT: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Zoom(usize);

impl Default for Zoom {
    fn default() -> Self {
        Self(DEFAULT)
    }
}

impl Zoom {
    pub fn percent(self) -> u16 {
        LEVELS[self.0]
    }
    pub fn factor(self) -> f32 {
        f32::from(self.percent()) / 100.0
    }
    pub fn increase(self) -> Self {
        Self((self.0 + 1).min(LEVELS.len() - 1))
    }
    pub fn decrease(self) -> Self {
        Self(self.0.saturating_sub(1))
    }
    pub fn can_increase(self) -> bool {
        self.0 + 1 < LEVELS.len()
    }
    pub fn can_decrease(self) -> bool {
        self.0 > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_and_reversible_steps() {
        let start = Zoom::default();
        assert_eq!(start.percent(), 100);
        assert_eq!(start.factor(), 1.0);
        assert_eq!(start.increase().percent(), 110);
        assert_eq!(start.decrease().percent(), 90);
        assert_eq!(start.increase().decrease(), start);
        let mut upper = start;
        let mut lower = start;
        for _ in 0..100 {
            upper = upper.increase();
            lower = lower.decrease();
        }
        assert_eq!(upper.percent(), 400);
        assert_eq!(lower.percent(), 50);
        assert!(!upper.can_increase());
        assert!(!lower.can_decrease());
        assert!(upper.can_decrease());
        assert!(lower.can_increase());
        assert_eq!(upper.increase(), upper);
        assert_eq!(lower.decrease(), lower);
    }
}
