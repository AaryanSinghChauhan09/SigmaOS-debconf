# Changelog

## Unreleased

### Added

- ship changelog.Debian.gz in .deb payload (2026-12-20, `215a804`)
- add .deb packaging for the SigmaOS Debian overlay (2026-12-20, `4741092`)
- Add Debconf::Db driver layer (perl DbDriver port) (2026-12-09, `7ff9ae1`)

### Fixed

- strip ELF payload and repair changelog test (2026-12-20, `6b345a6`)
- reference common-licenses/GPL-3 in copyright (2026-12-20, `c8ae54f`)
- BackendReply::parse remainder + INPUTBOOLEAN priority (2026-12-08, `1ec189a`)
- INPUTBOOLEAN priority parse, template body until blank line (2026-12-08, `8b82f2a`)

### Changed

- Port dpkg-preconfigure and dpkg-reconfigure onto the debconf stack (2026-12-09, `e8b5e14`)
- Port debconf-apt-progress onto the frontend/ConfModule stack (2026-12-09, `c6814fc`)
- Port Debconf frontend/ConfModule subsystem + debconf & debconf-communicate (2026-12-09, `e0ee78a`)
- Port debconf-set-selections onto the Debconf::Db layer (2026-12-09, `e725976`)
- Port debconf-show onto the Debconf::Db driver layer (2026-12-09, `cd419ae`)
- debconf-copydb: faithful port onto Debconf::Db layer (2026-12-09, `3327a15`)
- Refresh AI-AGENT-STATUS.md (2026-12-09, `c20436d`)
- add debconf-escape binary (perl-compatible) (2026-12-09, `9b1d000`)
- Parse and write real debconf config.dat/templates.dat formats (2026-12-09, `f962040`)
- structured .templates parsing (Type/Choices/Default/Description) (2026-12-09, `3caf285`)
- wire protocol, selections store, templates parser (2026-12-08, `b89eb52`)
