// SPDX-License-Identifier: MPL-2.0
//! Physical-pixel geometry shared by the native split view and unit tests.

pub fn pane_widths(width: u32, gutter: u32) -> Option<(u32, u32)> {
    pane_widths_ratio(width, gutter, 50)
}

/// The selected integer percentage is constrained to 25–75%.
pub fn pane_widths_ratio(width: u32, gutter: u32, left_percent: u32) -> Option<(u32, u32)> {
    if !(25..=75).contains(&left_percent) {
        return None;
    }
    let usable = width.checked_sub(gutter)?;
    if usable < 2 {
        return None;
    }
    let left = ((u64::from(usable) * u64::from(left_percent)) / 100) as u32;
    let left = left.clamp(1, usable - 1);
    Some((left, usable - left))
}

/// Keep the painter/WebView binding fixed. Only physical child placement changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub x: u32,
    pub width: u32,
}

/// Returns primary and auxiliary placement, plus the physical divider position.
/// The split percentage always describes the physical left side.
pub fn placements(
    width: u32,
    gutter: u32,
    left_percent: u32,
    swapped: bool,
) -> Option<(Placement, Placement, u32)> {
    let (left, right) = pane_widths_ratio(width, gutter, left_percent)?;
    let left_pane = Placement { x: 0, width: left };
    let right_pane = Placement {
        x: width.checked_sub(right)?,
        width: right,
    };
    Some(if swapped {
        (right_pane, left_pane, left)
    } else {
        (left_pane, right_pane, left)
    })
}

/// Convert a parent-client physical x coordinate to the nearest allowed ratio.
pub fn ratio_at(width: u32, gutter: u32, x: i32) -> Option<u32> {
    let usable = width.checked_sub(gutter)?;
    if usable < 2 {
        return None;
    }
    let center = i64::from(x) - i64::from(gutter / 2);
    let scaled = (center.max(0) as u64 * 100 + u64::from(usable / 2)) / u64::from(usable);
    Some(scaled.clamp(25, 75) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swap_moves_existing_roles_without_overlap_or_width_loss() {
        for width in [8, 1006, 2012, u32::MAX] {
            for percent in [25, 50, 75] {
                let (primary, auxiliary, divider) = placements(width, 6, percent, false).unwrap();
                let (new_primary, new_auxiliary, new_divider) =
                    placements(width, 6, percent, true).unwrap();
                assert_eq!(
                    (new_primary, new_auxiliary, new_divider),
                    (auxiliary, primary, divider)
                );
                assert_eq!(primary.x, 0);
                assert_eq!(primary.width, divider);
                assert_eq!(auxiliary.x, divider + 6);
                assert_eq!(auxiliary.x + auxiliary.width, width);
            }
        }
        assert!(placements(6, 6, 50, true).is_none());
    }

    #[test]
    fn drag_coordinate_is_bounded_and_dpi_independent() {
        assert_eq!(ratio_at(1006, 6, 503), Some(50));
        assert_eq!(ratio_at(2012, 12, 1006), Some(50));
        assert_eq!(ratio_at(1006, 6, -100), Some(25));
        assert_eq!(ratio_at(1006, 6, i32::MAX), Some(75));
        assert_eq!(ratio_at(6, 6, 0), None);
    }
    #[test]
    fn asymmetric_widths_and_overflow() {
        assert_eq!(pane_widths_ratio(1006, 6, 25), Some((250, 750)));
        assert_eq!(pane_widths_ratio(1006, 6, 75), Some((750, 250)));
        assert_eq!(pane_widths_ratio(8, 6, 25), Some((1, 1)));
        assert_eq!(pane_widths_ratio(100, 6, 76), None);
        assert_eq!(
            pane_widths_ratio(u32::MAX, 0, 75).map(|(a, b)| a + b),
            Some(u32::MAX)
        );
    }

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
