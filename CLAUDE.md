# explorer.rs

Native, WebView-free Windows 11 shell: small native Rust programs (Start, Search, taskbar, launcher, supervisor, installer) that replace the web-based parts of the Windows shell. Cargo workspace under `crates/`.

## Commands
- Install: `cargo fetch`
- Run locally: `cargo run -p explorer-launcher` (Windows target; most crates also compile on Linux for tests)
- Quick checks (before commit): `bash .github/scripts/ci.sh quick`
- Full CI (same Linux checks as the `linux` job): `bash .github/scripts/ci.sh full`
- Windows build and installer: see `docs/PACKAGING.md`

## Structure
- `crates/explorer-core/`: shared logic (layout, search, config, i18n...), testable on Linux
- `crates/explorer-win`, `explorer-taskbar`, `explorer-launcher`, `explorer-supervisor`, `explorer-desktop`, `explorer-setup`: Windows programs
- `crates/explorer-index*`: file index library, daemon and client
- `config/`, `docs/`: default config and documentation

## Git workflow
- Forge: GitHub. Remote names: origin.
- Branches: `feat/*` and `fix/*` from `development`, PR into `development`; `hotfix/*` from `main`, PR into `main`; release = PR `development` → `main`, merge commit only.
- `main` and `development` are protected: no direct commits, no force push, no deletion; CI checks: see `.github/workflows/ci.yml` (jobs `linux`, `deny`, `windows`).
- Versions are bumped only by `.github/workflows/version.yml`; files with the version: see `.github/version-files`.
- Releases: `release.yml` builds the installer and portable zip on Windows and publishes a GitHub release on every commit to `main` (own versioning; it overlaps with `version.yml`, to be reconciled).
- Hooks in `.claude/` block commits when quick CI fails or the branch name is wrong, block pushes to protected branches and run full CI before finishing. In cloud sessions they also install dependencies at start and require the branch to be pushed at the end.
- Cloud sessions: reachable (GitHub).
- Linux CI does not build the Windows binaries; `ci.yml` has a separate Windows job.
