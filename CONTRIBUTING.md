# Contributing to Noknok

Thank you for your interest in improving **Noknok**!

## Guiding Principles
- **100% local & offline**: No telemetry, no cloud uploads, no account walls.
- **Zero FFmpeg overhead**: Rely on native Windows Media Foundation, Windows Graphics Capture (WGC), WASAPI, and self-contained Rust encoders (`gif`, `webp-animation`).
- **Simple & predictable UI**: Recording controls stay out of capture (`WDA_EXCLUDEFROMCAPTURE`), stopping saves immediately, and every error message must be localized in all 4 supported languages (`ko`, `en`, `ja`, `zh`).

## Development Setup (Windows 10 / 11 x64)
1. Install [Rust](https://rustup.rs/) (stable MSVC toolchain) and [Node.js](https://nodejs.org/) 20+.
2. Clone the repository and install Tauri CLI dependencies:
   ```powershell
   npm install
   ```
3. Run in development mode:
   ```powershell
   npm run dev
   ```

## Local Checks Before Opening a Pull Request
All pull requests must pass:
```powershell
npm run check:ui
npm run check:render
npm run check:installer
cargo fmt --all -- --check
cargo fmt --manifest-path installer/Cargo.toml -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo clippy --locked --manifest-path installer/Cargo.toml --all-targets -- -D warnings
cargo test --locked --workspace
cargo test --locked --manifest-path installer/Cargo.toml
```

## Licensing
All contributions to this repository are licensed under the **GNU General Public License v3.0 only (`GPL-3.0-only`)**. See [LICENSE](LICENSE) for full terms.
