# Magpie Desktop App — Material Design 3 Color Theme Specification

## 1. Overview & Design Intent

- **Target:** Rust desktop application following **Material Design 3 (M3)** with the **M3 Expressive** light-container contrast shift (`on*Container` at Tone 30 instead of Tone 10).
- **Brand Inspiration:** This color theme should be inspired by the Magpie logo ([`assets/branding/magpie.png`](../assets/branding/magpie.png)), translating its warm golden yellow, amber, coral orange, terracotta, crimson, espresso burgundy, and cream tones into an accessible, restrained M3 tonal palette rather than using raw logo colors directly on UI chrome.
- **Primary Seed Color:** `#EC713E` (Coral Orange from `assets/branding/magpie.png`, HCT `H=39.4°, C=60.3, T=61.6`).
- **Why `#EC713E` instead of `#AE353A` (Crimson Red):** Seeding from crimson makes primary CTAs crowd M3's default red `error` role (`#BA1A1A`). Seeding from coral orange preserves warm brand identity while keeping errors visually distinct.
- **Tonal Scheme:** Standard M3 `TonalSpot` with neutral chroma `6` and neutral-variant chroma `8`:
  - `primary`: `H=39.4°, C=36`
  - `secondary`: `H=39.4°, C=16`
  - `tertiary`: `H=75.4°, C=36` *(custom override aligned to the logo's Warm Amber `#FEB335`; see note below for strict `H+60°`)*
  - `error`: `H=25.0°, C=84` (standard M3 error palette)
  - `neutral`: `H=39.4°, C=6`
  - `neutralVariant`: `H=39.4°, C=8`
- **Important notes for implementation:**
  - In light mode, `primaryContainer` and `secondaryContainer` both resolve to `#FFDBCE` because Hue `39.4°` hits the sRGB red gamut ceiling (`R=255`) at Tone `90` (`C=13.2`). Differentiate them using their paired text/icon roles (`#71361D` vs. `#5D4035`), not by altering `#FFDBCE`.
  - Use **semantic role tokens** throughout UI components — never hardcode raw logo hex values onto buttons, panels, or body text.
  - Because `tertiary` (`H=75.4°`) sits close in hue to `warning`, always pair warning badges/alerts with a distinct icon and label (or use the high-visibility amber pill override in Section 4).
  - *Alternative strict `TonalSpot` tertiary (`H=99.4°, C=24`, golden-olive):* Light `tertiary` `#685E30`, `tertiaryContainer` `#F1E3A8`, `onTertiaryContainer` `#50471A`; Dark `tertiary` `#D4C78E`, `tertiaryContainer` `#50471A`, `onTertiaryContainer` `#F1E3A8`.

---

## 2. Source Logo Palette (`assets/branding/magpie.png` — Reference Only)

Reserve these exact sampled colors for the logo mark, splash screen, onboarding art, and sparse decorative accents (never standard M3 component backgrounds):

| Name | Hex | RGB | HCT (`H° / C / T`) | Logo Region |
| :--- | :--- | :--- | :--- | :--- |
| Golden Yellow | `#FEC657` | `rgb(254, 198, 87)` | `82.4 / 45.7 / 83.0` | Top frame highlight |
| Warm Amber | `#FEB335` | `rgb(254, 179, 53)` | `75.4 / 53.1 / 78.2` | Upper wing tip |
| Soft Tangerine | `#F7953C` | `rgb(247, 149, 60)` | `57.6 / 52.8 / 70.6` | Mid upper wing |
| **Coral Orange (Seed)** | **`#EC713E`** | **`rgb(236, 113, 62)`** | **`39.4 / 60.3 / 61.6`** | Dominant wing & frame |
| Burnt Terracotta | `#CD5338` | `rgb(206, 84, 57)` | `31.2 / 61.8 / 51.2` | Lower wing midtone |
| Crimson Red | `#AE353A` | `rgb(174, 53, 58)` | `19.8 / 63.7 / 41.0` | Bottom frame |
| Deep Maroon | `#8C2C2D` | `rgb(140, 44, 45)` | `21.0 / 53.9 / 33.1` | Crown & chest curve |
| Espresso Burgundy | `#4A1722` | `rgb(74, 23, 34)` | `9.3 / 33.4 / 16.4` | Head, neck & tail base |
| Darkest Tail | `#43171F` | `rgb(67, 23, 31)` | `10.5 / 29.3 / 15.0` | Deepest tail shadow |
| Warm Cream | `#FDF1E2` | `rgb(253, 241, 226)` | `82.4 / 6.7 / 95.7` | Belly highlight |
| Warm Peach-Beige | `#E8C7B2` | `rgb(232, 199, 178)` | `54.7 / 14.0 / 82.5` | Belly shadow |

### Decorative Brand Gradient
Use **only** on non-interactive accents (e.g., 2–3 px active-tab underline, progress indicator, titlebar hairline, splash screen). Never place text directly on top of this gradient:

```text
linear-gradient(90deg, #FEC657, #F7953C, #EC713E, #AE353A)
```

---

## 3. Material Design 3 Color Roles (Light & Dark)

Exact HCT-computed hex tokens. Every text/background pair verified against WCAG AA (`>= 4.5:1`; interactive outlines `>= 3.0:1`).

### Core Brand & Error Roles

| Role Token (`snake_case` / `camelCase`) | Light Hex (Tone) | Dark Hex (Tone) | Typical Usage |
| :--- | :--- | :--- | :--- |
| `primary` | `#8E4C32` (T40) | `#FFB59A` (T80) | Filled buttons, active icons, switches, links |
| `on_primary` / `onPrimary` | `#FFFFFF` (T100) | `#552009` (T20) | Text/icons inside `primary` |
| `primary_container` / `primaryContainer` | `#FFDBCE` (T90) | `#71361D` (T30) | FABs, active nav pills, selected chips |
| `on_primary_container` / `onPrimaryContainer` | `#71361D` (T30) | `#FFDBCE` (T90) | Text/icons inside `primaryContainer` *(classic M3 light uses T10 `#370E00`)* |
| `secondary` | `#77574B` (T40) | `#E7BEAF` (T80) | Secondary actions, less prominent icons/badges |
| `on_secondary` / `onSecondary` | `#FFFFFF` (T100) | `#442A20` (T20) | Text/icons inside `secondary` |
| `secondary_container` / `secondaryContainer` | `#FFDBCE` (T90) | `#5D4035` (T30) | Tonal buttons, filter chips, sidebar active fill |
| `on_secondary_container` / `onSecondaryContainer` | `#5D4035` (T30) | `#FFDBCE` (T90) | Text/icons inside `secondaryContainer` |
| `tertiary` | `#7F560F` (T40) | `#F3BD6E` (T80) | Warm amber contrasting accents, secondary highlights |
| `on_tertiary` / `onTertiary` | `#FFFFFF` (T100) | `#442B00` (T20) | Text/icons inside `tertiary` |
| `tertiary_container` / `tertiaryContainer` | `#FFDDB2` (T90) | `#624000` (T30) | Callout pills, subtle warm badges |
| `on_tertiary_container` / `onTertiaryContainer` | `#624000` (T30) | `#FFDDB2` (T90) | Text/icons inside `tertiaryContainer` |
| `error` | `#BA1A1A` (T40) | `#FFB4AB` (T80) | Destructive actions, validation error borders/text |
| `on_error` / `onError` | `#FFFFFF` (T100) | `#690005` (T20) | Text/icons inside `error` |
| `error_container` / `errorContainer` | `#FFDAD6` (T90) | `#93000A` (T30) | Error banner/alert background |
| `on_error_container` / `onErrorContainer` | `#93000A` (T30) | `#FFDAD6` (T90) | Text/icons inside `errorContainer` |

### Surface, Container & Neutral Roles

Desktop apps use tonal Surface Container steps instead of heavy drop shadows to separate panes:

| Role Token | Light Hex (Tone) | Dark Hex (Tone) | Desktop UI Mapping |
| :--- | :--- | :--- | :--- |
| `surface` | `#FFF8F6` (T98) | `#1A110E` (T6) | Primary window canvas (alias for legacy `background`) |
| `surface_dim` / `surfaceDim` | `#E8D6D1` (T87) | `#1A110E` (T6) | Dimmed background behind overlays / inactive panes |
| `surface_bright` / `surfaceBright` | `#FFF8F6` (T98) | `#423733` (T24) | High-emphasis surface variant |
| `surface_container_lowest` / `surfaceContainerLowest` | `#FFFFFF` (T100) | `#140C09` (T4) | Crisp inner editor / document well |
| `surface_container_low` / `surfaceContainerLow` | `#FFF1EC` (T96) | `#231A16` (T10) | Subtle cards, grouped settings rows |
| `surface_container` / `surfaceContainer` | `#FCEAE4` (T94) | `#271D1A` (T12) | Default navigation sidebar / rail / toolbar |
| `surface_container_high` / `surfaceContainerHigh` | `#F7E4DF` (T92) | `#322824` (T17) | Menus, popovers, inspector panels, modals |
| `surface_container_highest` / `surfaceContainerHighest` | `#F1DFD9` (T90) | `#3D322F` (T22) | Dialog inputs, pressed/toggled container chrome, tooltips |
| `on_surface` / `onSurface` | `#231A16` (T10) | `#F1DFD9` (T90) | Primary text & icons (alias for legacy `onBackground`) |
| `on_surface_variant` / `onSurfaceVariant` | `#53433E` (T30) | `#D8C2BB` (T80) | Secondary/muted text, timestamps, helper labels |
| `outline` | `#85736D` (T50) | `#A08D86` (T60) | Interactive control borders (text fields, outlined buttons) |
| `outline_variant` / `outlineVariant` | `#D8C2BB` (T80) | `#53433E` (T30) | Decorative hairlines, pane dividers, outlined card edges |
| `inverse_surface` / `inverseSurface` | `#392E2A` (T20) | `#F1DFD9` (T90) | Snackbars, floating toasts, dark tooltips in light mode |
| `inverse_on_surface` / `inverseOnSurface` | `#FFEDE7` (T95) | `#392E2A` (T20) | Text/icons inside `inverseSurface` |
| `inverse_primary` / `inversePrimary` | `#FFB59A` (T80) | `#8E4C32` (T40) | Action button/link inside snackbars |
| `surface_tint` / `surfaceTint` | `#8E4C32` (`primary`) | `#FFB59A` (`primary`) | Optional subtle elevation tint |
| `scrim` | `#000000` (T0) | `#000000` (T0) | Modal backdrop (apply at ~32% alpha) |
| `shadow` | `#000000` (T0) | `#000000` (T0) | Subtle drop shadow base (low opacity only) |

### Fixed Roles (Identical in Light & Dark Modes)

Use only when an element must hold constant color regardless of theme switching (e.g., branded badges, shared status tags, pinned headers):

| Role Token | Hex (Tone) | Paired Foreground |
| :--- | :--- | :--- |
| `primary_fixed` | `#FFDBCE` (T90) | `on_primary_fixed`: `#370E00` (T10) · `on_primary_fixed_variant`: `#71361D` (T30) |
| `primary_fixed_dim` | `#FFB59A` (T80) | `on_primary_fixed`: `#370E00` (T10) · `on_primary_fixed_variant`: `#71361D` (T30) |
| `secondary_fixed` | `#FFDBCE` (T90) | `on_secondary_fixed`: `#2C160D` (T10) · `on_secondary_fixed_variant`: `#5D4035` (T30) |
| `secondary_fixed_dim` | `#E7BEAF` (T80) | `on_secondary_fixed`: `#2C160D` (T10) · `on_secondary_fixed_variant`: `#5D4035` (T30) |
| `tertiary_fixed` | `#FFDDB2` (T90) | `on_tertiary_fixed`: `#291800` (T10) · `on_tertiary_fixed_variant`: `#624000` (T30) |
| `tertiary_fixed_dim` | `#F3BD6E` (T80) | `on_tertiary_fixed`: `#291800` (T10) · `on_tertiary_fixed_variant`: `#624000` (T30) |

---

## 4. Extended Semantic Status Colors (Non-M3 Additions)

Material 3 omits `success`, `warning`, and `info`. These palettes use matching HCT tones (`40 / 100 / 90 / 30` light, `80 / 20 / 30 / 90` dark):

| Status | Mode | Base | On Base | Container | On Container |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Success** (`H=148°, C=42`) | Light | `#2E6A35` | `#FFFFFF` | `#B0F3AF` | `#13521F` |
| **Success** (`H=148°, C=42`) | Dark | `#95D695` | `#00390F` | `#13521F` | `#B0F3AF` |
| **Warning** (`H=75.4°, C=52`) | Light | `#815500` | `#FFFFFF` | `#FFDDB2` | `#624000` |
| **Warning** (`H=75.4°, C=52`) | Dark | `#FFB94C` | `#442B00` | `#624000` | `#FFDDB2` |
| **Info** (`H=245°, C=42`) | Light | `#0D6494` | `#FFFFFF` | `#CCE5FF` | `#004B72` |
| **Info** (`H=245°, C=42`) | Dark | `#91CDFF` | `#003350` | `#004B72` | `#CCE5FF` |

- **Optional high-visibility warning pill:** `#FEB335` (logo Warm Amber) background with `#442B00` text (`7.36:1` contrast) — works in both light and dark modes.

---

## 5. Interaction State Layers & Opacities

Do **not** invent separate hover/press hex codes. Alpha-composite the component's foreground (`on*` or `on_surface`) color on top of its background surface/container color:

| State | Overlay Color | Opacity |
| :--- | :--- | :--- |
| Hover | Component's `on*` / `on_surface` | `0.08` (8%) |
| Focus | Component's `on*` / `on_surface` | `0.10` (10%) |
| Pressed | Component's `on*` / `on_surface` | `0.10` (10%) |
| Dragged | Component's `on*` / `on_surface` | `0.16` (16%) |
| Disabled Container | `on_surface` | `0.12` (12%) |
| Disabled Content (text/icon) | `on_surface` | `0.38` (38%) |
| Modal Scrim | `scrim` (`#000000`) | `0.32` (32%) |

```text
composite_channel = base * (1.0 - alpha) + overlay * alpha
```

*Focus ring:* `2px` solid stroke in `primary` (or `secondary`) with `2px` offset for clear keyboard navigation.

---

## 6. Key Verified Contrast Ratios

| Pair | Light | Dark | Target |
| :--- | :--- | :--- | :--- |
| `on_primary` / `primary` | `6.50:1` | `7.72:1` | `>= 4.5:1` |
| `on_primary_container` / `primary_container` | `7.24:1` | `7.24:1` | `>= 4.5:1` |
| `on_secondary` / `secondary` | `6.46:1` | `7.75:1` | `>= 4.5:1` |
| `on_secondary_container` / `secondary_container` | `7.23:1` | `7.23:1` | `>= 4.5:1` |
| `on_tertiary` / `tertiary` | `6.48:1` | `7.74:1` | `>= 4.5:1` |
| `on_tertiary_container` / `tertiary_container` | `7.21:1` | `7.21:1` | `>= 4.5:1` |
| `on_error` / `error` | `6.46:1` | `7.72:1` | `>= 4.5:1` |
| `on_error_container` / `error_container` | `7.24:1` | `7.24:1` | `>= 4.5:1` |
| `on_surface` / `surface` | `16.26:1` | `14.42:1` | `>= 4.5:1` |
| `on_surface` / `surface_container_highest` | `13.24:1` | `9.61:1` | `>= 4.5:1` |
| `on_surface_variant` / `surface` | `8.93:1` | `10.93:1` | `>= 4.5:1` |
| `on_surface_variant` / `surface_container_highest` | `7.27:1` | `7.29:1` | `>= 4.5:1` |
| `primary` / `surface` | `6.19:1` | `10.91:1` | `>= 4.5:1` |
| `outline` / `surface` | `4.28:1` | `5.88:1` | `>= 3.0:1` |
| `outline` / `surface_container_highest` | `3.49:1` | `3.92:1` | `>= 3.0:1` |
| `inverse_on_surface` / `inverse_surface` | `11.59:1` | `10.20:1` | `>= 4.5:1` |
| `success` on / base | `6.50:1` | `7.74:1` | `>= 4.5:1` |
| `warning` on / base | `6.50:1` | `7.73:1` | `>= 4.5:1` |
| `info` on / base | `6.43:1` | `7.79:1` | `>= 4.5:1` |

---

## 7. Rust Implementation Structure

Expose one toolkit-agnostic `ThemeColors` struct (storing `u32` `0xRRGGBB` values or converting to the GUI crate's native color type such as `iced::Color`, `egui::Color32`, or `gtk4::gdk::RGBA`). Provide `ThemeColors::LIGHT` and `ThemeColors::DARK` consts directly from Section 3 & 4 so builds are deterministic:

```rust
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

pub fn apply_state_layer(base_rgb: u32, overlay_rgb: u32, alpha: f32) -> u32 {
    let blend = |shift: u32| -> u32 {
        let b = ((base_rgb >> shift) & 0xFF) as f32;
        let o = ((overlay_rgb >> shift) & 0xFF) as f32;
        (b * (1.0 - alpha) + o * alpha).round().clamp(0.0, 255.0) as u32
    };
    (blend(16) << 16) | (blend(8) << 8) | blend(0)
}
```

*(If generating dynamically at runtime instead of using the static table, use `material-colors` `0.5.0` with `ThemeBuilder::with_source(Rgb::from_u32(0xEC713E)).build()` and apply the custom `tertiary` / M3 Expressive Tone-30 overrides on top.)*

---

## 8. Component Role Mapping Cheat Sheet

| Desktop Component | Fill / Background | Text / Icon | Border / Indicator |
| :--- | :--- | :--- | :--- |
| Main window | `surface` | `on_surface` | — |
| Titlebar / Toolbar | `surface_container` | `on_surface` / `on_surface_variant` | `outline_variant` bottom hairline |
| Navigation rail / Sidebar | `surface_container` | `on_surface_variant` | `outline_variant` right divider |
| Active nav item | `secondary_container` | `on_secondary_container` | Optional `2px` `#FEC657 → #AE353A` accent |
| Primary filled button | `primary` | `on_primary` | State layer on hover/press |
| Secondary tonal button | `secondary_container` | `on_secondary_container` | State layer on hover/press |
| Outlined button | Transparent | `primary` | `1px` `outline` |
| Text / ghost button | Transparent | `primary` | State layer (`primary` @ `0.08`/`0.10`) |
| Destructive button | `error` | `on_error` | State layer on hover/press |
| Text input | `surface_container_highest` (filled) or transparent (outlined) | `on_surface` (label: `on_surface_variant`) | `outline` resting, `primary` `2px` focused, `error` invalid |
| Card / Panel | `surface_container_low` | `on_surface` | Optional `outline_variant` |
| Modal / Dialog / Popover | `surface_container_high` | `on_surface` | `scrim` @ `0.32` behind modal |
| Snackbar / Toast | `inverse_surface` | `inverse_on_surface` | Action button in `inverse_primary` |

---

## 9. Rules for the Implementing Model

### Do
- Define every color once in a central theme module (`LIGHT` and `DARK` instances) and detect OS light/dark preference on launch with a manual override.
- Separate UI layers using the 5 `surface_container_*` tiers rather than heavy drop shadows.
- Apply interaction feedback using `apply_state_layer` with M3 opacity constants (`0.08` hover, `0.10` focus/pressed, `0.16` dragged).
- Pair every status color (`error`, `warning`, `success`, `info`) with an icon or text label for colorblind accessibility.

### Do Not
- Do **not** use raw `#EC713E` (Coral Orange) as a filled button background with `#FFFFFF` white text (fails WCAG contrast at `3.00:1`).
- Do **not** use `#AE353A` (Crimson Red) for normal CTAs — reserve red strictly for `error`/destructive roles.
- Do **not** use `#CD5338` (Burnt Terracotta) behind small body or button text (`< 4.5:1` against white, cream, and dark brown).
- Do **not** replace `surface` with heavily saturated `#FDF1E2` cream or `#1C0B0F` burgundy unless the user explicitly asks to opt out of strict M3 neutral chroma `6` for stronger brand warmth.
- Do **not** place text over the logo gradient.
