# SigmaOS-debconf

`debconf`-compatible frontend/backend configuration protocol, question database, and selections store (`#![forbid(unsafe_code)]`, `GPL-3.0-or-later`).

## Capabilities

- Provides `debconf-set-selections`, `debconf-get-selections`, `debconf-show`, `debconf-copydb`, `debconf-escape`, `debconf-communicate`, `debconf-apt-progress`, `dpkg-preconfigure`, and `dpkg-reconfigure` parity.
- Supports stacked template/config databases and password-redacted `debconf-show` output.

## Verification

- `cargo fmt --all -- --check`
- `cargo clippy --all-targets --all-features -- -D warnings`
- `cargo test --offline` (including `tests/show.rs`)

## Roadmap

- Add full template localization/expansion (`gettext`) and `SigmaOS-preseed` end-to-end integration.
