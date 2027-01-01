//! Material Design 3 theme tokens, layout modes, and reusable widgets for Magpie.

pub mod icons;
pub mod theme;
pub mod tokens;

#[cfg(test)]
mod icons_tests;

use serde::{Deserialize, Serialize};
pub use theme::{ThemeColors, ThemeMode, apply_state_layer, fixed, rgb_to_color, state_opacity};
pub use tokens::resolve_theme_mode;

/// Top-level workspace layout preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LayoutMode {
    /// Multi-panel studio with navigation rail, device sidebar, stage, and inspector.
    #[default]
    Studio,
    /// Compact device-hugging viewport with collapsible minimal controls.
    Lean,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_is_default_layout() {
        assert_eq!(LayoutMode::default(), LayoutMode::Studio);
    }
}
