# `subverse` Project Guidelines

## Feature & Usage Documentation

Always maintain clear, practical usage documentation in **`USAGE.md`** at the repository root (linked from [`README.org`](README.org) / [`subverse.org`](subverse.org)) so neither the user nor future agent sessions have to spend time reading source code to figure out how something works:

1. **When implementing a new feature**:
   - After finishing the implementation, add a section to `USAGE.md` documenting how to use it.
   - Include:
     - Entry points, commands, CLI flags, `kcats` words, or UI workflows.
     - Required configuration, environment variables, or prerequisites.
     - Concrete usage examples with expected inputs and outputs.

2. **When using an undocumented existing feature**:
   - If you have to read through the codebase to understand how an existing feature works in order to use it, document how to use it in `USAGE.md` right away so the next session doesn't have to repeat the same code archaeology.

## Build, Execution & Git Hygiene

- **Local Rust toolchain**: On this workstation (`/home/v`), system `rustc` is older than the pinned toolchain; prefix local `cargo` invocations with:
  `export RUSTUP_HOME="/home/v/.rustup" CARGO_HOME="/home/v/.cargo" PATH="/home/v/.cargo/bin:${PATH}"`
- **Timeouts**: Always wrap `cargo`, `kcats`, and headless `subverse` test/evaluation commands in `timeout` (and run `subverse_core --lib` P2P tests sequentially or with `--test-threads=4` to avoid swarm CPU saturation).
- **UniFFI ABI**: Never change `#[uniffi::export]`, `#[uniffi::constructor]`, or `#[derive(uniffi::...)]` signatures in `subverse_core` unless explicitly asked.
- **Git hygiene**: Always check `git status` before modifying/staging, and stage explicit target paths only (never `git add .` or `git add -A`).
