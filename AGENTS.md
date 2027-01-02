# `subverse` Project Guidelines

## Design Principles (`PRINCIPLES.md`)

Follow the architectural intent and design principles below (maintained in [`PRINCIPLES.md`](PRINCIPLES.md) and expanded inline on every prompt; update [`PRINCIPLES.md`](PRINCIPLES.md) whenever core design decisions evolve, keeping it concise within the always-on rules budget):

@[PRINCIPLES.md](PRINCIPLES.md)

## Architecture Map (`ARCHITECTURE.md`)

Read [`ARCHITECTURE.md`](ARCHITECTURE.md) before doing broad codebase searches—it maps every module in `subverse_core/`, `desktop/`, and `android/`, plus cross-platform checklists.

**Keep `ARCHITECTURE.md` up to date**:
- Whenever you add, split, rename, or remove a module/file, or change how features wire across Core ↔ Desktop ↔ Android, update [`ARCHITECTURE.md`](ARCHITECTURE.md) in the same change/commit.
- Keep it concise (~150–200 lines) and high-signal (file responsibilities, invariants, checklists—not prose essays).

## Feature & Usage Documentation

Maintain clear, practical usage documentation in **`USAGE.md`** at the repository root (linked from [`README.org`](README.org) / [`subverse.org`](subverse.org)) for **user-facing features**:

1. **When implementing a new user-facing feature**:
   - After finishing the implementation, add a section to `USAGE.md` documenting how to use it (entry points, commands, CLI flags, `kcats` words, UI workflows, prerequisites, and concrete examples).
   - Purely internal refactors do not need `USAGE.md` entries.

2. **When using an undocumented existing feature**:
   - If you have to read through the codebase to understand how an existing feature works in order to use it, document how to use it in `USAGE.md` right away so the next session doesn't have to repeat the same code archaeology.

## Build, Execution & Git Hygiene

- **Local Rust toolchain**: On this workstation (`/home/v`), system `rustc` is older than the pinned toolchain; prefix local `cargo` invocations with:
  `export RUSTUP_HOME="/home/v/.rustup" CARGO_HOME="/home/v/.cargo" PATH="/home/v/.cargo/bin:${PATH}"`
- **Fast edit loop**: Use `cargo check --tests` during iterative edits, and run filtered `cargo test --lib <filter> -- --test-threads=4` once compilation succeeds. `.cargo/config.toml` enables `sccache` so worktrees share compiled dependencies.
- **Timeouts**: Always wrap `cargo`, `kcats`, and headless `subverse` test/evaluation commands in `timeout` (and run `subverse_core --lib` P2P tests sequentially or with `--test-threads=4` to avoid swarm CPU saturation).
- **UniFFI ABI**: Never change `#[uniffi::export]`, `#[uniffi::constructor]`, or `#[derive(uniffi::...)]` signatures in `subverse_core` unless explicitly asked.
- **Git & OPSEC hygiene**: Always check `git status` before modifying/staging, and stage explicit target paths only (never `git add .` or `git add -A`). Never commit real names, personal domains, residential IP/street addresses, local LAN IPs, or private home directory paths; verify `git config user.name` and `git config user.email` match the project pseudonym before committing. **Always commit and push verified changes to `origin`** when finishing a task (the user works across two dev machines).
