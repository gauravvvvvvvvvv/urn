// SPDX-License-Identifier: MPL-2.0
//! Physical-pixel geometry shared by the native split view and unit tests.

pub fn pane_widths(width: u32, gutter: u32) -> Option<(u32, u32)> {
    let usable = width.checked_sub(gutter)?;
    if usable < 2 { return None; }
    let left = usable / 2;
    Some((left, usable - left))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_cover_exactly_the_available_space_without_overlap() {
        for width in 2..2048 {
            for gutter in [0, 1, 4, 6, 9, 12] {
                match pane_widths(width, gutter) {
                    Some((left, right)) => {
                        assert!(left > 0 && right > 0);
                        assert_eq!(left + right + gutter, width);
                        assert!(left.abs_diff(right) <= 1);
                    }
                    None => assert!(width < gutter + 2),
                }
            }
        }
        assert_eq!(pane_widths(0, 6), None);
        assert_eq!(pane_widths(u32::MAX, u32::MAX), None);
    }
}
