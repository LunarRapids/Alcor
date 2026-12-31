//! Places in a right-to-left interface (Alcor is LTR-only, so `physical` and
//! `left_to_right` pass through cleanly).
use super::*;

/// Placing an element at an x already in the window's direction.
pub(in crate::frontend) trait PlacedAt: Styled + Sized {
    fn left_at(self, x: impl Into<Length> + Clone) -> Self {
        self.left(x)
    }
}

impl<T: Styled> PlacedAt for T {}

/// `child`, a figure with its unit or the like, read left to right.
pub(in crate::frontend) fn left_to_right(child: impl IntoElement) -> Div {
    div().flex().child(physical(child))
}

/// `child`, laid out left to right.
pub(in crate::frontend) fn physical(child: impl IntoElement) -> AnyElement {
    child.into_any_element()
}

/// Arrow key `key` as it moves in a left-to-right interface.
pub(in crate::frontend) fn logical_key(key: &str) -> &str {
    key
}

/// `x`, a pointer's x or how far it moved to the right.
pub(in crate::frontend) fn logical_x(x: Pixels) -> f32 {
    f32::from(x)
}
