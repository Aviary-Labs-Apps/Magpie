# AGENTS.md — Engineering & Design Contract for Magpie

Read this file and [docs/PLAN.md](docs/PLAN.md) before modifying any code (and [docs/Theme.md](docs/Theme.md) for any UI or theme work). Work through **one task at a time**, pass all gates, and commit each completed milestone before starting the next.

---

## 1. Architecture & Crate Boundaries

```text
magpie-app  ──►  magpie-ui       (Material Design 3 theme, layouts, widgets; NO I/O or processes)
   │
   ├──►  magpie-media          (FFmpeg decode/mux, wgpu shader frames, cpal audio; NO ADB/scrcpy)
   └──►  magpie-scrcpy ──► magpie-adb   (Protocol & ADB smart-socket; ZERO iced/wgpu/cpal deps)
```

- **Pure-protocol crates stay UI-free:** `magpie-adb` and `magpie-scrcpy` must never depend on `iced`, `wgpu`, or `cpal`.
- **Keep files focused:** Target ~150–350 lines per module. Split parsing, transport, state, and view rendering into cohesive submodules.
- **Keep `legacy/` untouched:** Files in `legacy/` (`main.js`, `index.html`, `package.json`) are reference-only for `scrcpy-server.jar` (`5.0.1`) wire constants and must not be modified or shipped.

---

## 2. Mandatory Rust & Security Standards

- **No panicking shortcuts:** `unwrap_used`, `expect_used`, and `panic` are **denied** by workspace Clippy lints in production code (`clippy.toml` permits them only in `#[cfg(test)]`). Use `thiserror` in libraries and structured logging (`tracing`) in `magpie-app`.
- **No `unsafe`:** `unsafe_code = "deny"` workspace-wide unless explicitly justified at an audited FFI boundary.
- **No shell interpolation:** Never invoke `sh -c` or `cmd /C`. Use `tokio::process::Command::new(...)` with discrete `.arg(...)` calls only for launching the fallback `adb start-server` or `scrcpy-server`.
- **Cross-platform paths:** Use `std::path::Path` / `PathBuf` everywhere — never `.split('/')` on host paths.
- **Do not break host dev tools:** Never run `adb reverse --remove-all` (only remove the specific `localabstract:scrcpy_<scid>` reverse tunnel created by the active session).
- **Multi-device concurrency:** Never hardcode fixed TCP ports (`27183`, `28200`); always bind `127.0.0.1:0` and read the assigned port.

---

## 3. Protocol Guardrails (`scrcpy-server.jar` `5.0.1`)

- Bundled server JAR: `assets/scrcpy-server.jar` (`SCRCPY_SERVER_VERSION = "5.0.1"`).
- **Single server per device:** Launch one unified `scrcpy-server` (`video=true`, `audio=true`, `control=true`, `audio_codec=opus`, `cleanup=true`). Do not spawn a duplicate `raw` PCM server.
- **Verify unified handshake:** In `legacy/main.js`, single-stream video used an 80-byte header (`[0..63]` device name, `[64..67]` codecId, `[68..71]` flags, `[72..79]` width/height) and audio used 68 bytes (`[0..63]` device name, `[64..67]` codecId). In unified multi-socket mode, verify whether `send_device_meta` is emitted only on socket #1 or per socket, and test `send_dummy_byte` explicitly against `assets/scrcpy-server.jar`.
- **Bidirectional control:** Always run a reader loop on the control socket for `DeviceMessage` (phone-to-desktop clipboard sync & ACKs).
- **Dynamic video dimensions:** Update touch scaling dimensions directly from decoded video frames (not from a delayed `dumpsys` timer), so auto-rotation stays synchronized.
- **Real timestamps & zero-reencode recording:** Forward `pts_us` from packet headers instead of fabricating `16666` us deltas, and remux incoming H.264/H.265/AV1 + Opus packets locally via `libavformat` instead of `adb shell screenrecord`.

---

## 4. Material Design 3 & Anti-AI-Slop UI Rules

1. **Zero Emojis Anywhere:** Never put Unicode emojis in UI labels, tooltips, notifications, logs, or docs. Use **Material Symbols Rounded** font codepoints exclusively.
2. **Logo-Inspired M3 Expressive Theme (Dark Default + Light Mode):** Follow [docs/Theme.md](docs/Theme.md) as the canonical color specification (implemented in `magpie_ui::theme::ThemeColors`):
   - Palette is inspired by `assets/branding/magpie.png`, seeded from Coral Orange `#EC713E` (`TonalSpot`, neutral chroma `6`, neutral-variant chroma `8`, Tone-30 `on*Container` in light mode, custom warm-amber tertiary `H=75.4°, C=36`).
   - Define all colors centrally via `ThemeColors::DARK` (`#1A110E` surface) and `ThemeColors::LIGHT` (`#FFF8F6` surface), including extended `success`, `warning`, and `info` semantic roles; detect OS theme preference on launch with a manual override.
   - Separate panes with the 5 `surface_container_*` tiers rather than heavy shadows; compute interaction states with `apply_state_layer` (`0.08` hover, `0.10` focus/press, `0.16` dragged, `0.32` modal scrim); pair every status color with an icon or text label.
   - Never use Tailwind slate/blue hex values (`#020617`, `#0F172A`, `#1E293B`, `#3B82F6`), raw `#EC713E` with white text (`3.00:1`), `#AE353A` for normal CTAs, `#CD5338` behind small text, heavily saturated cream/burgundy surfaces (unless explicitly requested), or text over the decorative logo gradient (`#FEC657 -> #AE353A`).
3. **Dual Layouts:** Support **Multi-Panel Studio** as default (Navigation Rail + Device Sidebar + Mirror Stage + Contextual File/App Inspector) and **Lean Mode** as a user toggle (compact, aspect-fitted window + minimal collapsible controls).
4. **Pixel Fidelity:** Render square-cornered video inside the viewport by default (never clip Android UI corners with `border-radius` unless the user opts into a device frame in Settings).
5. **Copywriting:** Use concise, factual desktop terminology (`"No devices connected"`, `"Saved to Desktop/Screenshot_20261206.png"`, `"USB"`, `"Wireless"`, `"1080p / 16 Mbps"`). Avoid exclamation marks, `"Ready to Mirror"`, `"Action completed successfully"`, or `"•"` bullet clutter.

---

## 5. Verification Gate (Required After Every Task)

Run all checks before declaring any task complete:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

When modifying FFmpeg integration in `magpie-media`, also run:

```bash
cargo check --workspace --all-features
```

---

## 6. Commit Message Convention

Use **Conventional Commits** (`<type>(<scope>): [P<phase>.<task>] <imperative summary>`), committing only after all verification gates pass:

- **Types:** `feat`, `fix`, `refactor`, `test`, `docs`, `chore`, `ci`
- **Scopes (optional):** crate or area name (`magpie-adb`, `magpie-scrcpy`, `magpie-media`, `magpie-ui`, `magpie-app`, `workspace`, `ci`, `docs`)
- **Task ID:** include the corresponding `docs/PLAN.md` task as `P<phase>.<task>` (e.g., Phase 2, Task 1 -> `P2.1`). Omit only for commits not tied to a plan task.
- **Style:** imperative present tense (`implement ...`, not `implemented ...`), ~72 chars max on the subject line, no trailing period, and no emojis.
- **Examples:**
  - `feat(magpie-adb): [P1.1] implement smart-socket transport and fallback`
  - `feat(magpie-scrcpy): [P2.1] implement unified session lifecycle`
  - `test(magpie-media): [P3.4] add golden packet remux check for Mp4Recorder`

---

## 7. Git Branch Naming Conventions

Use lowercase, hyphen-separated branch names that include the type, task number, and short description:

```text
<type>/task-<NN>-<short-kebab-description>
```

**Allowed `<type>` prefixes:**
* `feat/` — New functionality (e.g., `feat/P3.4a-media-recorder-types`)
* `fix/` — Bug fixes (e.g., `fix/P3.2b-wake-reconcile`)
* `ui/` — UI layout and theming work (e.g., `ui/P6.1b-files-drawer`)
* `refactor/` — Code restructuring without behavior changes
* `docs/` — Documentation updates
* `chore/` — Tooling, CI, dependencies, packaging
