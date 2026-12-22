# SigmaOS-debconf — Status, Connections & AI Agent Development Rules

> **Last Inspected:** 2026-12-08 | **Component ID:** `sigmaos-debconf` | **License:** `GPL-3.0-or-later`

## 1. Current Working Status

- **Description:** debconf protocol: frontend/backend wire protocol, selections store, question database
- **Working State:** **Implemented & Tested**
- **Component Metadata:** Name `SigmaOS-debconf` · Version `0.1.0` · Kind `component` · Category `unclassified`
- **Declared Maturity:** `Implemented` | **Active Registry (`COMPONENTS-ACTIVE.toml`):** No
- **Test Evidence:** cargo test
- **Next Milestone:** template expansion + gettext
- **Primary Language & Build:** `Rust` (`Cargo.toml`)
- **Codebase Footprint:** 5 source file(s), 762 non-empty LOC, 0 dedicated test file(s), Unit/Inline Tests: Yes
- **Rust Safety Guard:** Yes (`#![forbid(unsafe_code)]` present)
- **CI Workflows:** `component-ci.yml`
- **Git State:** Branch `main` · Remote `https://github.com/AaryanSinghChauhan09/SigmaOS-debconf.git` · Last Commit: `da0f72e (2026-12-08) chore: untrack target/ build artifacts, add .gitignore` · Dirty Paths: 2

## 2. Connection Status (SigmaOS Fleet Interconnectivity)

- **Provides:** `sigmaos-debconf-communicate`, `debconf`, `debconf-get-selections`, `debconf-set-selections`, `debconf-copydb`, `debconf-show`, `debconf-escape`, `debconf-apt-progress`, `dpkg-preconfigure`, `dpkg-reconfigure`
- **Consolidation / Suite Status:** Standalone (not part of a consolidated suite in `CONSOLIDATION.toml`)
- **Fleet Control Plane (`SigmaOS`):** `tools-sigmaos.sh` Present · `AGENTS.md` Present · `COMPONENTS.toml` Not Registered
- **GitHub Wiki Staging (`wiki/`):** Missing
- **Reverse Dependents (0):** None
- **Declared Dependencies (0, 0 unresolved):**
- None declared (`depends_on = []`).

## 3. AI Agent Rules for Future Development

### 3.1 Core SigmaOS Engineering Rules (Mandatory)

- **No Demo & No Stub:** Every scaffold or placeholder must be upgraded to real, tested, production-ready code. Never leave `todo!()`, `unimplemented!()`, or dummy outputs.
- **SigmaOS Identity Only:** Shipped code, comments, UI strings, and docs must carry SigmaOS identity only — never reference upstream/external project names in shipped code or UI.
- **Verification Gate:** Before marking any change done:
  - Enforce `#![forbid(unsafe_code)]` in crate root (`src/lib.rs` / `src/main.rs`).
  - Run `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo build`, and `cargo test`.
- **Testing Standard (AAA + FIRST):** Write Fast, Isolated, Repeatable, Self-Validating, Timely tests using Arrange-Act-Assert, including deterministic failure-path tests.
- **Security & Git Hygiene:** Single `main` branch (feature branches only for tested work, merged after tests pass). Never commit secrets/keys/tokens; use env vars or SigmaOS secret manager. Maintain `GPL-3.0-or-later` licensing and SOLID/DRY/KISS/YAGNI principles.
- **Registry Sync:** Keep `COMPONENT.toml` truthful and run `make verify` in `SigmaOS` when changing `[contract]` `provides` or `depends_on`.

### 3.2 Domain-Specific Rules (Databases, Storage Engines, Search & BI Analytics)

Architectural and reliability patterns inspired by mature open-source components in this domain:

- **Comparable Open-Source Inspirations:** SQLite & PostgreSQL (WAL, ACID transactions, query planning); DuckDB & Apache Arrow (columnar vectorized analytics); Tantivy & RocksDB (inverted indexes & LSM-tree compaction).

- Enforce transactional integrity (WAL/MVCC) and parameterized query interfaces to eliminate injection classes.
- Bound memory pools, cache sizes, and result-set streaming so large queries cannot OOM the host.
- Separate storage engine internals from SQL/query parsing and presentation/BI layers.
- Include crash-recovery, concurrency-contention, and boundary-type tests.

## 4. Future Development Plan (Open-Source Inspired Roadmap)

### 4.1 Immediate Actions (Stabilize & Verify)

- [ ] Generate clean component documentation in `wiki/` and sync to the SigmaOS GitHub Wiki.
- [ ] Deliver declared next milestone: template expansion + gettext.

### 4.2 Architecture & Feature Roadmap (Databases, Storage Engines, Search & BI Analytics)

1. Implement WAL-backed ACID transactions, vectorized query execution, and bounded buffer pools (SQLite/DuckDB pattern).
2. Add deterministic crash-recovery, lock-contention, and SQL/query fuzzing tests.
3. Expose clean Arrow/JSON streaming connectors for SigmaOS BI and analytics siblings.

## Debian-Edition Readiness

SigmaOS ships two base tracks (Arch pacman / Debian trixie apt). Debian-track obligations for this component:

- [ ] `.deb` packaging: lintian-clean build (component `build-deb.sh` or the
      `SigmaOS-pkgs-deb` `trixie-sigmaos` overlay) with a
      `dpkg-parsechangelog`-valid `debian/changelog`.
- [ ] Debian-track semantics: match the reference tool's Debian behavior
      (config paths, exit codes, systemd units). If consumed by the live
      image, add it via `SigmaOS-ISO/iso/debian-live` package lists or `includes.chroot`
      and verify through the `debian-installer-e2e` / `debian-live-build`
      gates rather than the Arch ISO path.

## Debian-track readiness (agent guide)

This component ships as a `sigmaos-*` `.deb` in the `trixie-sigmaos` apt
overlay: `scripts/build-deb.sh` builds it, `tests/build-deb.sh` verifies
control fields/payload, and the `deb-lintian` CI job gates on lintian
errors. Open release gates before it is "ready to use" on installed
systems:

1. **Signed publish** — the `.deb` must be ingested into the
   `trixie-sigmaos` reprepro suite by `SigmaOS-pkgs-deb`
   (`publish-deb.sh`) with a maintainer-held GPG signing key
   (`SIGMAOS_DEB_SIGN_KEY` from CI secrets, never committed).
2. **Repo hosting** — the suite must be served over HTTPS and referenced
   via `SIGMAOS_DEB_REPO_URL` when building the Debian live image.
3. **Installed-system verification** — `apt install sigmaos-*` on a
   clean trixie system; `piuparts` install/upgrade and `autopkgtest`
   smoke (`--help`, exit codes) are still TODO in CI.
4. **Parity upkeep** — keep differential tests vs the reference tool
   current as Debian point releases land; bump `COMPONENT.toml`
   `next_milestone` when a gate flips.

<!-- sigmaos-whats-next:begin -->

## What's next

- **Declared maturity:** `Implemented`
- **Next milestone:** template expansion + gettext
- **Test evidence:** cargo test; tests/build-deb.sh PASS
- Declared next milestone: template expansion + gettext
- Harden edge cases, extend differential tests against the reference behavior, and wire the component into the ISO image / dependent suites.
- Agent entry points: `AGENTS.md` (rules), `STATUS.md` (current state + fleet connections), `COMPONENT.toml` (contract), `wiki/` (full docs).

<!-- sigmaos-whats-next:end -->
