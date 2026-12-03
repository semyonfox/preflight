# AGENTS.md

attribution: off

The README is the source of truth for what preflight does, how it's laid out and how to build it. Keep it in step with the code.

- `crates/` is one Cargo workspace (core and CLI). `app/src-tauri` is its own workspace because it needs webkit to build
- `cargo test` builds its test films with ffmpeg, so it needs ffmpeg and ffprobe 6.1 or newer on PATH
- the app's UI is plain HTML, CSS and JS with no build step. `app/ui/index.html` opens in a browser with sample results
- presets are TOML in `crates/preflight-core/presets/` and editor steps live in `crates/preflight-core/guides.toml`. Say in a preset's `notes` what the festival published and what we assumed
- writing for commits and docs: en-GB, plain and conversational, no em dashes
