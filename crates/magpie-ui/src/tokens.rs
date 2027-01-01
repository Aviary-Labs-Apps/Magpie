//! Centralized design tokens for the Magpie UI.
//!
//! This module is the single source of truth for the desktop spacing grid,
//! shape radii, layout dimensions, the M3 typography scale, the decorative
//! brand gradient stops, and the OS theme preference resolution helper.
//! Every widget and layout must share these values instead of hardcoding
//! geometry so the geometry stays consistent across the shell and its
//! Lean/Studio modes.

use crate::theme::ThemeMode;

/// Desktop spacing grid: all spacing values are multiples of 4.0 px.
pub mod spacing {
    /// Extra-small spacing: 4.0 px.
    pub const XS: f32 = 4.0;
    /// Small spacing: 8.0 px.
    pub const SM: f32 = 8.0;
    /// Medium spacing: 12.0 px.
    pub const MD: f32 = 12.0;
    /// Large spacing: 16.0 px.
    pub const LG: f32 = 16.0;
    /// Extra-large spacing: 20.0 px.
    pub const XL: f32 = 20.0;
    /// Extra-extra-large spacing: 24.0 px.
    pub const XXL: f32 = 24.0;
    /// Section spacing: 32.0 px.
    pub const SECTION: f32 = 32.0;
}

/// Corner radii for Magpie components.
///
/// `VIDEO_DEFAULT` is mandated to `0.0` so video is rendered with
/// square corners by default (see `AGENTS.md` section 4.4; the user may
/// opt into a device frame, but the default never clips Android UI corners).
pub mod radius {
    /// Video frame corner radius: square corners by default.
    pub const VIDEO_DEFAULT: f32 = 0.0;
    /// Extra-small radii: tooltips, subtle badges.
    pub const XS: f32 = 4.0;
    /// Small radii: compact chips, icon buttons, dropdown rows,
    /// dense inspector controls.
    pub const SM: f32 = 8.0;
    /// Medium radii: device cards, text inputs, snackbars,
    /// grouped settings cards.
    pub const MD: f32 = 12.0;
    /// Large radii: inspector sheets, section panels.
    pub const LG: f32 = 16.0;
    /// Extra-large radii: modal dialogs, M3 Expressive sheets.
    pub const XL: f32 = 24.0;
    /// Pill radii for buttons, active nav indicators, status badges,
    /// segmented pills, and lean control pills.
    pub const PILL: f32 = 999.0;
}

/// Layout dimension constants shared by every Magpie layout mode.
pub mod layout {
    /// Top bar height: 44.0 px.
    pub const TOP_BAR_HEIGHT: f32 = 44.0;
    /// Quick navigation bar height: 40.0 px.
    pub const QUICK_NAV_HEIGHT: f32 = 40.0;
    /// Navigation rail width: 64.0 px.
    pub const NAV_RAIL_WIDTH: f32 = 64.0;
    /// Compact navigation rail width: 56.0 px.
    pub const NAV_RAIL_COMPACT_WIDTH: f32 = 56.0;
    /// Device sidebar width: 264.0 px.
    pub const DEVICE_SIDEBAR_WIDTH: f32 = 264.0;
    /// Minimum device sidebar width: 220.0 px.
    pub const DEVICE_SIDEBAR_MIN_WIDTH: f32 = 220.0;
    /// Inspector drawer width: 320.0 px.
    pub const INSPECTOR_DRAWER_WIDTH: f32 = 320.0;
    /// Wide inspector drawer width: 360.0 px.
    pub const INSPECTOR_DRAWER_WIDE_WIDTH: f32 = 360.0;
    /// Inspector bottom drawer height: 240.0 px.
    pub const INSPECTOR_BOTTOM_HEIGHT: f32 = 240.0;
    /// Brand accent hairline height: 2.0 px.
    pub const BRAND_ACCENT_HEIGHT: f32 = 2.0;
}

/// M3 typography scale values (font sizes in px).
pub mod typography {
    /// Title Large.
    pub const TITLE_LG: f32 = 20.0;
    /// Title Medium.
    pub const TITLE_MD: f32 = 16.0;
    /// Title Small.
    pub const TITLE_SM: f32 = 14.0;
    /// Body Medium.
    pub const BODY_MD: f32 = 13.0;
    /// Body Small.
    pub const BODY_SM: f32 = 12.0;
    /// Label Medium.
    pub const LABEL_MD: f32 = 12.0;
    /// Label Small.
    pub const LABEL_SM: f32 = 11.0;
    /// Monospace Small.
    pub const MONO_SM: f32 = 11.5;
}

/// Decorative brand gradient constants, taken from `docs/Theme.md` Section 2.
///
/// # Warning
///
/// This gradient is non-interactive and must only be used for 2-3 px
/// accents, hairlines, and splash decorations. Never place text or
/// interactive content on top of this gradient.
pub mod brand_gradient {
    /// Exact brand gradient stops: `[0xFEC657, 0xF7953C, 0xEC713E, 0xAE353A]`.
    pub const STOPS: [u32; 4] = [0xFEC657, 0xF7953C, 0xEC713E, 0xAE353A];
}

/// Resolves the active theme mode.
///
/// A manual override always wins. When no override is provided,
/// the OS preference (`os_prefers_dark`) decides.
pub const fn resolve_theme_mode(
    override_mode: Option<ThemeMode>,
    os_prefers_dark: bool,
) -> ThemeMode {
    match override_mode {
        Some(mode) => mode,
        None => {
            if os_prefers_dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_default_radius_is_zero() {
        assert_eq!(radius::VIDEO_DEFAULT, 0.0);
    }

    #[test]
    fn spacing_values_are_positive_multiples_of_four() {
        let values = [
            spacing::XS,
            spacing::SM,
            spacing::MD,
            spacing::LG,
            spacing::XL,
            spacing::XXL,
            spacing::SECTION,
        ];
        for value in values {
            assert!(value > 0.0, "spacing value must be positive: {value}");
            assert_eq!(
                value / 4.0,
                (value / 4.0).floor(),
                "spacing value must be a multiple of 4.0: {value}"
            );
        }
    }

    #[test]
    fn brand_gradient_stops_match_theme_spec() {
        assert_eq!(
            brand_gradient::STOPS,
            [0xFEC657, 0xF7953C, 0xEC713E, 0xAE353A]
        );
    }

    #[test]
    fn resolve_theme_mode_returns_manual_override_when_present() {
        assert_eq!(
            resolve_theme_mode(Some(ThemeMode::Light), false),
            ThemeMode::Light
        );
        assert_eq!(
            resolve_theme_mode(Some(ThemeMode::Dark), true),
            ThemeMode::Dark
        );
    }

    #[test]
    fn resolve_theme_mode_uses_os_preference_when_no_override() {
        assert_eq!(resolve_theme_mode(None, true), ThemeMode::Dark);
        assert_eq!(resolve_theme_mode(None, false), ThemeMode::Light);
    }
}
