# Bundled Fonts

This directory contains the font binaries and the codepoints list required by `crates/magpie-ui` (Phase 4, Task 1b).

## Required: Material Symbols Rounded

- `MaterialSymbolsRounded.ttf` — the Material Symbols Rounded icon font (Apache-2.0).
- `MaterialSymbolsRounded.codepoints` — the official codepoints list that maps each icon ligature name to its Private Use Area codepoint.

Provenance (Google official repositories):

- Font: `https://github.com/material-foundation/material-symbols-and-variable-fonts` (`public/fonts/MaterialSymbolsRounded.ttf`).
- Codepoints: `https://github.com/google/material-design-icons` (`variablefont/MaterialSymbolsRounded[FILL,GRAD,opsz,wght].codepoints`).

License: Apache-2.0 (see `LICENSE-APACHE` at the repository root).

## Optional fonts

- `Inter-Regular.ttf`, `Inter-Medium.ttf`, `Inter-SemiBold.ttf` (SIL OFL 1.1).
- `JetBrainsMono-Regular.ttf` (SIL OFL 1.1).

When these optional fonts are absent, `magpie-ui` falls back to `iced::Font::DEFAULT` for Inter and `iced::Font::MONOSPACE` for JetBrains Mono.

## Usage

`crates/magpie-ui/src/icons.rs` embeds `MaterialSymbolsRounded.ttf` via `include_bytes!` and exposes the bytes through `font_bytes()` and `has_bundled_icon_font()`. The `Icon` enum codepoints are verified against `MaterialSymbolsRounded.codepoints`.
