# Subverse for iOS & iPadOS

SwiftUI iOS/iPadOS client (`org.skyrod.subverse`) and system Share Extension (`org.skyrod.subverse.ShareExtension`), backed by `subverse_core` via UniFFI Swift bindings.

## First-Time macOS Setup

1. Install **Xcode** (with the iOS 17+ SDK & Simulator runtime) and **XcodeGen**:
   ```bash
   brew install xcodegen
   ```
2. Install Rust (`1.80.1+`) and add the iOS cross-compilation targets:
   ```bash
   rustup target add aarch64-apple-ios aarch64-apple-ios-sim
   ```
3. Build `kcats` once on the Mac so `~/.local/share/kcats/cache` is populated (or set `KCATS_CACHE_SRC`), and ensure `graph_node/schemas` is present alongside this repo (or set `SCHEMAS_SRC`).

## Build & Run

From the repository root on macOS:

```bash
# Build SubverseCore.xcframework (device + simulator), generate Swift UniFFI bindings,
# sync kcats stdlib cache & graph_node schemas, and generate ios/Subverse.xcodeproj:
./scripts/sync_ios.sh

# Or iterate quickly on the iOS Simulator only and run an unsigned simulator build:
./scripts/sync_ios.sh --sim-only --build-sim
```

Then open `ios/Subverse.xcodeproj` in Xcode, select your Apple ID / Development Team under **Signing & Capabilities** (or pass `-allowProvisioningUpdates` to `xcodebuild`), and press **Run (`⌘R`)** targeting any Simulator, borrowed iPhone, or iPad.

## Regenerating Swift Bindings on Linux

When working on `subverse_core` from Linux without macOS/Xcode:

```bash
./scripts/sync_ios.sh --bindings-only
```

This builds the host `libsubverse_core.so`, regenerates `ios/Subverse/FFI/SubverseCore.swift`, and syncs `cache/` + `schemas/`.
