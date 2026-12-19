# SigmaOS-debconf

debconf wire protocol (frontend/backend), selections database
(config.dat format), and question database access.

Binaries: `sigmaos-debconf-communicate`, `debconf`,
`debconf-get-selections`, `debconf-set-selections`, `debconf-copydb`,
`debconf-show`, `debconf-escape`, `debconf-apt-progress`,
`dpkg-preconfigure`, `dpkg-reconfigure`.

`debconf-escape` is differential-verified against the reference perl
tool: **137/137 scenarios byte-identical** — `-e`/`-u` transforms on
binary stdin, Getopt::Long semantics (`-`/`+` prefixes, case-insensitive
auto-abbreviated long options, permuting non-options, `--` terminator,
flag-assigns-1 so `-e -e -u` errors while `-e -e` works), getopt error
texts (`Unknown option:`, `Option X does not take an argument`,
canonical-name resolution for `--es=x`), `=`-after-empty-name quirk
(`--=x` → `Unknown option: =x`), and the `\<LF>`/trailing-`\` literal
edges of the `\\.` split.

## Packaging

`scripts/build-deb.sh` builds all nine debconf binaries with cargo and
packs them as `sigmaos-debconf_<ver>_<arch>.deb` via `dpkg-deb` for the
SigmaOS Debian overlay (`SigmaOS-pkgs-deb`, suite `trixie-sigmaos`).
Every binary installs as `/usr/bin/sigmaos-<name>` — never the upstream
archive name — so nothing collides with Debian's `debconf`/`dpkg`
packages. `tests/build-deb.sh` verifies the package. Flags: `--debug`,
`--output=DIR`, `--version=VER` (default `0.1.0-1` from `Cargo.toml`).

## See Also
