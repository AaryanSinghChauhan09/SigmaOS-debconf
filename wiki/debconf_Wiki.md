# SigmaOS-debconf Component Wiki

debconf protocol: frontend/backend wire protocol, selections store, question database

## Overview

SigmaOS-debconf is a SigmaOS component. **Language:** rust · **Tier:** 3 · **Stability:** beta

**Provides:** `sigmaos-debconf-communicate`, `debconf`, `debconf-get-selections`, `debconf-set-selections`, `debconf-copydb`, `debconf-show`, `debconf-escape`, `debconf-apt-progress`, `dpkg-preconfigure`, `dpkg-reconfigure`

**Depends on:** (none)

**License:** GPL-3.0-or-later · **Maturity:** Implemented

**Test evidence:** cargo test; tests/build-deb.sh PASS

## Engineering principles

SigmaOS components follow fleet-wide rules: single responsibility,
fail-fast errors, secure defaults, SOLID/GRASP, DRY/KISS/YAGNI,
AAA + FIRST testing, SigmaOS identity only, GPL-3.0-or-later, and
`#![forbid(unsafe_code)]` outside kernel/driver modules.

## Development & verification

Run the build/test/lint gates before committing:

```sh
cargo build
cargo test
cargo clippy -- -D warnings
cargo fmt --check
```

See `AGENTS.md` and `COMPONENT.toml` for the full contract and agent rules.

## Roadmap

**Next milestone:** template expansion + gettext

## See Also

- [Home](Home.md)
- [SigmaOS connector](https://github.com/AaryanSinghChauhan09/SigmaOS) — fleet registry and hub

---

*This page summarizes registry metadata; implementation details are established from the component repository's source, CI, and release evidence.*
