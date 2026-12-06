# Contributing to QUASAR Terminal

Thank you for your interest in contributing to **QUASAR Terminal**!

## License & Attribution

By contributing to this repository, you agree that your contributions will be licensed under the **Apache License, Version 2.0** (see [LICENSE](LICENSE) and [NOTICE](NOTICE)).

## Development Setup

### Prerequisites
- **Rust** toolchain matching `rust-version` in `Cargo.toml` (or newer).
- **Windows:** MinGW-w64 / GCC toolchain + OpenSSL (or MSVC/GNU build environment).
- **Linux (Fedora / Debian / Ubuntu):** `gcc`, `g++`, `cmake`, `pkg-config`, `openssl-devel` (`libssl-dev`), `gtk3-devel` (`libgtk-3-dev`), `webkit2gtk4.1-devel` (`libwebkit2gtk-4.1-dev`), `libxcb-devel`, `wayland-devel`, `libxkbcommon-devel`, `alsa-lib-devel`, `dbus-devel`.

### Building & Testing

```bash
cargo check --bins --locked
cargo build --release --locked
```

## Guidelines

- Keep pull requests focused on a single issue or feature.
- Do not add dependencies with incompatible licenses (no required GPL/AGPL/LGPL/non-commercial crates).
- Add unit tests for new behavior and bug fixes.
- Update localization dictionaries (`locales/*.json`) for all 6 supported languages (`en`, `de`, `es`, `fr`, `zh`, `ru`) when adding or changing user-visible strings.
- Never commit personal profiles, credentials, API keys, or local logs.
