//! Logo-inspired Material Design 3 Expressive color theme specification.
//!
//! All tokens match `docs/Theme.md`, seeded from Coral Orange (`#EC713E`) in
//! `assets/branding/magpie.png` with Tone-30 `on*Container` light contrast.

use iced::theme::Palette;
use iced::{Color, Theme};
use serde::{Deserialize, Serialize};

/// Application color scheme preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

/// Interaction state layer opacities from Material Design 3.
pub mod state_opacity {
    pub const HOVER: f32 = 0.08;
    pub const FOCUS: f32 = 0.10;
    pub const PRESSED: f32 = 0.10;
    pub const DRAGGED: f32 = 0.16;
    pub const DISABLED_CONTAINER: f32 = 0.12;
    pub const DISABLED_CONTENT: f32 = 0.38;
    pub const MODAL_SCRIM: f32 = 0.32;
}

/// Fixed Material Design 3 color roles shared across Light and Dark modes.
pub mod fixed {
    pub const PRIMARY_FIXED: u32 = 0xFFDBCE;
    pub const PRIMARY_FIXED_DIM: u32 = 0xFFB59A;
    pub const ON_PRIMARY_FIXED: u32 = 0x370E00;
    pub const ON_PRIMARY_FIXED_VARIANT: u32 = 0x71361D;

    pub const SECONDARY_FIXED: u32 = 0xFFDBCE;
    pub const SECONDARY_FIXED_DIM: u32 = 0xE7BEAF;
    pub const ON_SECONDARY_FIXED: u32 = 0x2C160D;
    pub const ON_SECONDARY_FIXED_VARIANT: u32 = 0x5D4035;

    pub const TERTIARY_FIXED: u32 = 0xFFDDB2;
    pub const TERTIARY_FIXED_DIM: u32 = 0xF3BD6E;
    pub const ON_TERTIARY_FIXED: u32 = 0x291800;
    pub const ON_TERTIARY_FIXED_VARIANT: u32 = 0x624000;
}

/// Toolkit-agnostic `0xRRGGBB` Material Design 3 color role set for Magpie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeColors {
    // Primary / Secondary / Tertiary / Error
    pub primary: u32,
    pub on_primary: u32,
    pub primary_container: u32,
    pub on_primary_container: u32,
    pub secondary: u32,
    pub on_secondary: u32,
    pub secondary_container: u32,
    pub on_secondary_container: u32,
    pub tertiary: u32,
    pub on_tertiary: u32,
    pub tertiary_container: u32,
    pub on_tertiary_container: u32,
    pub error: u32,
    pub on_error: u32,
    pub error_container: u32,
    pub on_error_container: u32,

    // Surfaces & Neutrals
    pub surface: u32,
    pub surface_dim: u32,
    pub surface_bright: u32,
    pub surface_container_lowest: u32,
    pub surface_container_low: u32,
    pub surface_container: u32,
    pub surface_container_high: u32,
    pub surface_container_highest: u32,
    pub on_surface: u32,
    pub on_surface_variant: u32,
    pub outline: u32,
    pub outline_variant: u32,
    pub inverse_surface: u32,
    pub inverse_on_surface: u32,
    pub inverse_primary: u32,
    pub scrim: u32,
    pub shadow: u32,

    // Extended Semantic Status
    pub success: u32,
    pub on_success: u32,
    pub success_container: u32,
    pub on_success_container: u32,
    pub warning: u32,
    pub on_warning: u32,
    pub warning_container: u32,
    pub on_warning_container: u32,
    pub info: u32,
    pub on_info: u32,
    pub info_container: u32,
    pub on_info_container: u32,
}

impl ThemeColors {
    /// Material Design 3 Expressive light color palette.
    pub const LIGHT: Self = Self {
        primary: 0x8E4C32,
        on_primary: 0xFFFFFF,
        primary_container: 0xFFDBCE,
        on_primary_container: 0x71361D,
        secondary: 0x77574B,
        on_secondary: 0xFFFFFF,
        secondary_container: 0xFFDBCE,
        on_secondary_container: 0x5D4035,
        tertiary: 0x7F560F,
        on_tertiary: 0xFFFFFF,
        tertiary_container: 0xFFDDB2,
        on_tertiary_container: 0x624000,
        error: 0xBA1A1A,
        on_error: 0xFFFFFF,
        error_container: 0xFFDAD6,
        on_error_container: 0x93000A,

        surface: 0xFFF8F6,
        surface_dim: 0xE8D6D1,
        surface_bright: 0xFFF8F6,
        surface_container_lowest: 0xFFFFFF,
        surface_container_low: 0xFFF1EC,
        surface_container: 0xFCEAE4,
        surface_container_high: 0xF7E4DF,
        surface_container_highest: 0xF1DFD9,
        on_surface: 0x231A16,
        on_surface_variant: 0x53433E,
        outline: 0x85736D,
        outline_variant: 0xD8C2BB,
        inverse_surface: 0x392E2A,
        inverse_on_surface: 0xFFEDE7,
        inverse_primary: 0xFFB59A,
        scrim: 0x000000,
        shadow: 0x000000,

        success: 0x2E6A35,
        on_success: 0xFFFFFF,
        success_container: 0xB0F3AF,
        on_success_container: 0x13521F,
        warning: 0x815500,
        on_warning: 0xFFFFFF,
        warning_container: 0xFFDDB2,
        on_warning_container: 0x624000,
        info: 0x0D6494,
        on_info: 0xFFFFFF,
        info_container: 0xCCE5FF,
        on_info_container: 0x004B72,
    };

    /// Default Material Design 3 Expressive dark color palette.
    pub const DARK: Self = Self {
        primary: 0xFFB59A,
        on_primary: 0x552009,
        primary_container: 0x71361D,
        on_primary_container: 0xFFDBCE,
        secondary: 0xE7BEAF,
        on_secondary: 0x442A20,
        secondary_container: 0x5D4035,
        on_secondary_container: 0xFFDBCE,
        tertiary: 0xF3BD6E,
        on_tertiary: 0x442B00,
        tertiary_container: 0x624000,
        on_tertiary_container: 0xFFDDB2,
        error: 0xFFB4AB,
        on_error: 0x690005,
        error_container: 0x93000A,
        on_error_container: 0xFFDAD6,

        surface: 0x1A110E,
        surface_dim: 0x1A110E,
        surface_bright: 0x423733,
        surface_container_lowest: 0x140C09,
        surface_container_low: 0x231A16,
        surface_container: 0x271D1A,
        surface_container_high: 0x322824,
        surface_container_highest: 0x3D322F,
        on_surface: 0xF1DFD9,
        on_surface_variant: 0xD8C2BB,
        outline: 0xA08D86,
        outline_variant: 0x53433E,
        inverse_surface: 0xF1DFD9,
        inverse_on_surface: 0x392E2A,
        inverse_primary: 0x8E4C32,
        scrim: 0x000000,
        shadow: 0x000000,

        success: 0x95D695,
        on_success: 0x00390F,
        success_container: 0x13521F,
        on_success_container: 0xB0F3AF,
        warning: 0xFFB94C,
        on_warning: 0x442B00,
        warning_container: 0x624000,
        on_warning_container: 0xFFDDB2,
        info: 0x91CDFF,
        on_info: 0x003350,
        info_container: 0x004B72,
        on_info_container: 0xCCE5FF,
    };

    /// Returns the palette corresponding to a [`ThemeMode`].
    pub const fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::DARK,
            ThemeMode::Light => Self::LIGHT,
        }
    }

    /// Surface tint alias (`primary`).
    pub const fn surface_tint(self) -> u32 {
        self.primary
    }

    /// Converts these color tokens into an Iced custom [`Theme`].
    pub fn into_iced_theme(self, mode: ThemeMode) -> Theme {
        let name = match mode {
            ThemeMode::Dark => "Magpie Material Dark",
            ThemeMode::Light => "Magpie Material Light",
        };
        Theme::custom(
            name.to_owned(),
            Palette {
                background: rgb_to_color(self.surface),
                text: rgb_to_color(self.on_surface),
                primary: rgb_to_color(self.primary),
                success: rgb_to_color(self.success),
                warning: rgb_to_color(self.warning),
                danger: rgb_to_color(self.error),
            },
        )
    }
}

/// Alpha-composites an interaction state overlay (`overlay_rgb`) over `base_rgb`.
pub fn apply_state_layer(base_rgb: u32, overlay_rgb: u32, alpha: f32) -> u32 {
    let alpha = alpha.clamp(0.0, 1.0);
    let blend = |shift: u32| -> u32 {
        let b = ((base_rgb >> shift) & 0xFF) as f32;
        let o = ((overlay_rgb >> shift) & 0xFF) as f32;
        (b * (1.0 - alpha) + o * alpha).round().clamp(0.0, 255.0) as u32
    };
    (blend(16) << 16) | (blend(8) << 8) | blend(0)
}

/// Converts a packed `0xRRGGBB` value into an opaque [`iced::Color`].
pub const fn rgb_to_color(rgb: u32) -> Color {
    let r = ((rgb >> 16) & 0xFF) as u8;
    let g = ((rgb >> 8) & 0xFF) as u8;
    let b = (rgb & 0xFF) as u8;
    Color::from_rgb8(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relative_luminance(rgb: u32) -> f64 {
        let channel = |shift: u32| -> f64 {
            let srgb = ((rgb >> shift) & 0xFF) as f64 / 255.0;
            if srgb <= 0.03928 {
                srgb / 12.92
            } else {
                ((srgb + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    fn contrast_ratio(a: u32, b: u32) -> f64 {
        let la = relative_luminance(a);
        let lb = relative_luminance(b);
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn dark_is_default_mode_and_distinct_from_light() {
        assert_eq!(ThemeMode::default(), ThemeMode::Dark);
        assert_eq!(ThemeColors::for_mode(ThemeMode::Dark), ThemeColors::DARK);
        assert_eq!(ThemeColors::for_mode(ThemeMode::Light), ThemeColors::LIGHT);
        assert_ne!(ThemeColors::DARK.surface, ThemeColors::LIGHT.surface);
        assert_ne!(ThemeColors::DARK.primary, ThemeColors::LIGHT.primary);
    }

    #[test]
    fn verified_wcag_contrast_ratios_match_spec() {
        let light = ThemeColors::LIGHT;
        let dark = ThemeColors::DARK;

        let text_pairs = [
            (light.on_primary, light.primary, 4.5),
            (light.on_primary_container, light.primary_container, 4.5),
            (light.on_secondary, light.secondary, 4.5),
            (light.on_secondary_container, light.secondary_container, 4.5),
            (light.on_tertiary, light.tertiary, 4.5),
            (light.on_tertiary_container, light.tertiary_container, 4.5),
            (light.on_error, light.error, 4.5),
            (light.on_error_container, light.error_container, 4.5),
            (light.on_surface, light.surface, 4.5),
            (light.on_surface, light.surface_container_highest, 4.5),
            (light.on_surface_variant, light.surface, 4.5),
            (
                light.on_surface_variant,
                light.surface_container_highest,
                4.5,
            ),
            (light.primary, light.surface, 4.5),
            (light.outline, light.surface, 3.0),
            (light.outline, light.surface_container_highest, 3.0),
            (light.inverse_on_surface, light.inverse_surface, 4.5),
            (light.on_success, light.success, 4.5),
            (light.on_warning, light.warning, 4.5),
            (light.on_info, light.info, 4.5),
            (dark.on_primary, dark.primary, 4.5),
            (dark.on_primary_container, dark.primary_container, 4.5),
            (dark.on_secondary, dark.secondary, 4.5),
            (dark.on_secondary_container, dark.secondary_container, 4.5),
            (dark.on_tertiary, dark.tertiary, 4.5),
            (dark.on_tertiary_container, dark.tertiary_container, 4.5),
            (dark.on_error, dark.error, 4.5),
            (dark.on_error_container, dark.error_container, 4.5),
            (dark.on_surface, dark.surface, 4.5),
            (dark.on_surface, dark.surface_container_highest, 4.5),
            (dark.on_surface_variant, dark.surface, 4.5),
            (dark.on_surface_variant, dark.surface_container_highest, 4.5),
            (dark.primary, dark.surface, 4.5),
            (dark.outline, dark.surface, 3.0),
            (dark.outline, dark.surface_container_highest, 3.0),
            (dark.inverse_on_surface, dark.inverse_surface, 4.5),
            (dark.on_success, dark.success, 4.5),
            (dark.on_warning, dark.warning, 4.5),
            (dark.on_info, dark.info, 4.5),
        ];

        for (fg, bg, min_ratio) in text_pairs {
            let ratio = contrast_ratio(fg, bg);
            assert!(
                ratio >= min_ratio,
                "contrast {ratio:.2}:1 for #{fg:06X} on #{bg:06X} is below {min_ratio:.1}:1"
            );
        }
    }

    #[test]
    fn apply_state_layer_blends_and_clamps() {
        assert_eq!(apply_state_layer(0x000000, 0xFFFFFF, 0.0), 0x000000);
        assert_eq!(apply_state_layer(0x000000, 0xFFFFFF, 1.0), 0xFFFFFF);
        assert_eq!(apply_state_layer(0x000000, 0xFFFFFF, -0.5), 0x000000);
        assert_eq!(apply_state_layer(0x000000, 0xFFFFFF, 1.5), 0xFFFFFF);

        let hovered = apply_state_layer(
            ThemeColors::DARK.surface,
            ThemeColors::DARK.on_surface,
            state_opacity::HOVER,
        );
        assert_ne!(hovered, ThemeColors::DARK.surface);
        assert_eq!(hovered, 0x2B211E);
    }

    #[test]
    fn converts_packed_rgb_and_builds_iced_theme() {
        assert_eq!(rgb_to_color(0x1A110E), Color::from_rgb8(0x1A, 0x11, 0x0E));
        let dark_theme = ThemeColors::DARK.into_iced_theme(ThemeMode::Dark);
        let light_theme = ThemeColors::LIGHT.into_iced_theme(ThemeMode::Light);
        assert_eq!(
            dark_theme.palette().background,
            rgb_to_color(ThemeColors::DARK.surface)
        );
        assert_eq!(
            light_theme.palette().primary,
            rgb_to_color(ThemeColors::LIGHT.primary)
        );
    }
}
