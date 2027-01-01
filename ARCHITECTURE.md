# `subverse` Architecture & Codebase Map

> **Keep this file concise (~150–200 lines) and up to date.** Whenever you add, split, rename, or move modules, or change cross-platform wiring, update the relevant entry here so future sessions can jump straight to the right file without grepping.

## Repository Layout

| Directory | Role |
|---|---|
| `subverse_core/` | Shared Rust core library (kcats VM, crypto/identities, P2P streams, weaves, UI model, UniFFI boundary) |
| `desktop/` | Native desktop GUI built with `iced` (links `subverse_core` directly) |
| `android/` | Android Jetpack Compose app (talks to `subverse_core` via UniFFI Kotlin bindings) |
| `apple/` | Universal Apple SwiftUI client (iOS 18+ / iPadOS 18+ / macOS 15+, talks to `subverse_core` via UniFFI Swift XCFramework; see `apple.org`) |
| `ios/` | Earlier iOS-only SwiftUI bootstrap + `IosPimBridge.swift` reference (superseded by universal `apple/`) |
| `headless/` | CLI/headless node binary for automation, relays, and scripted peers |
| `assistant/` | Native Rust LocalAI research & Graph DB assistant (`subverse-assistant`) with DB-persisted resumable `StateGraph` |
| `connectors/` | External knowledge & live proxy connectors (`wikipedia.rs`, `wikidata.rs`, `gutenberg.rs`, `flights.rs`, `maps.rs`, `connectors.kcats`) |
| `assets/` | Shared cross-platform app assets (`app_icon.png` single-source 1024×1024 opaque master icon synced across Apple, Android, and Desktop) |
| `scripts/` | Dev/build helpers (`run_desktop.sh` defaulting to `--release`, `run_relay_hub.sh`, `sync_icons.sh`, `sync_android.sh`, `sync_apple.sh`, `publish_tutorial.kcats`) |
| `.cargo/config.toml` | Shared Rust build config (`sccache` wrapper + bundled `lld` linker) |

---

## `subverse_core/src/` Module Map

| File | Responsibility |
|---|---|
| `lib.rs` | Crate root, `uniffi::setup_scaffolding!()`, `PlatformHost` trait, `SubverseNode` struct, core session/weave/persona state types (`SessionInner`, `WeaveInstance`, `HeadlessNodeConfig`), `TOKIO_RT` & `block_on_tokio` |
| `node_api.rs` | **`#[uniffi::export] impl SubverseNode`** — the entire FFI public API surface (`peer_mesh_status` with human-readable 10s sync feed, `saved_relays`, `remove_saved_relay`, etc.) |
| `node_internal.rs` | Non-UniFFI `impl SubverseNode` methods (`init_internal`, persona/workspace helpers, `Drop`) |
| `keys.rs` | `StreamReadCap`, `StreamWriteCap`, `NodeKeys`, `SLH-DSA-SHA2-192s` cold root identities (`root_address` + depth-0 root override), non-exportable per-device `ML-DSA-65` working keys, Hybrid `ML-KEM-1024 + P-384` (`ml-kem-1024-p384-v1`) encryption & cold-recovery KEM sealing, disk-wrapped drawer (`drawer_wrap_key_v2`), epoch-aware Vault/role caps, `ProfileSlotBeacon`/`DmSlotBeacon` KEM grants, `delegate-chain` bundles, drawer provisioning & root identity hydration |
| `seed.rs` | 12/24-word BIP-39 mnemonic generation/recovery, BIP-32-style deterministic slot-tree paths, `SLH-DSA-SHA2-192s` / `ML-DSA-65` / Hybrid `ML-KEM-1024 + P-384` KEM sealed-box helpers, `PersistedDrawerStateV1` (zero shared `persona_drawer_secret`) |
| `weaves.rs` | Workspace weave, custom weave spec parsing & launching (`[wrap-input?]`, `[role-output]`, `[publisher-root]`/`[stream-key]`, `[note]` auto-hiding empty explanation), ref-counted dynamic weave inputs (`WeaveDynamicState`), `apply_persisted_weave_item`, starter batteries, pause/resume/hide/delete, peer/group weave creation |
| `weave_pumps.rs` | Outbound item append (`IdentityLinkClaim`/`IdentityUnlinkClaim` edges & `WeaveStreamGrant` multi-writer stream grants), `[replace ✅]` & `Snippet` display-pump materialization, receiver draining, `branch_on_input?` auto-parenting, per-item `[notify ✅/🔳]` overrides & `BackupStatus` suppression, weave watchers & preview summaries |
| `vault_sync.rs` | Vault stream/device/persona/`VaultEpochRotation` item builders & parsers, per-sibling Hybrid `ML-KEM-1024 + P-384` persona grants, directional `dm_out_secret`/`dm_in_secret`/`intro_rv_token` contact reconciliation, intro & 1-RTT KEM identity-link gating, `WeaveStreamGrant` hydration, `hydrate_weave_inputs_sync` |
| `identity_resolution.rs` | Authenticated mutual `same_actor_as` equivalence resolver (`commit_clock.seq`-cached), leaf-only `role="proxy"` non-transitivity, 5-tier viewer-relative canonical ranking, and `IdentityResolutionView` provenance explainer |
| `mesh_watchers.rs` | Own/sibling/public profile watchers, `Snippet` → `view:` stream materializer (`materialize_snippet_event_async`), deterministic vault-slot probing & epoch rotation handler, authenticated `ProfileSlotBeacon` and KEM-sealed `DmSlotBeacon` stream discovery (replacing NIKE & mutable DHT KV slot lists), system & role stream watchers, universal commit-bus substream/key watcher, relay dialer, background mesh worker |
| `pairing_qr.rs` | Compact pubkey-commitment `subverse:intro2:` / `subverse:pair2:` QR handshakes, multi-device pairing offer/grant payloads & watcher, onboarding status snapshot, zero-poll QR presenter/scanner handshakes (targeted `PushHead` with inline preimages), trusted intro commit & auto-intros |
| `intro.rs` | Introduction / brokered-introduction protocol primitives, `subverse:intro2:` / `subverse:pair2:` QR URI codecs, & 1-RTT designated-verifier KEM `IdentityLinkChallenge`/`IdentityLinkProof` codecs |
| `node_actor.rs` | Single `node` (`AXIOM_NODE` / `AXIOM_WEAVE_NODE`) `kcats` axiom & async actor bridging per-action `handoff` pipes (`streams` w/ explicit `[persona]`, `weaves/{control,inputs,scope,focus,output,wait,items,...}`, `weave` control point, `personas`, `follow`, `notify`, `gc`, `backup`, `os`) to `SubverseNode` |
| `axioms.rs` | Async domain helpers called by `node_actor.rs`, persona & intro-party resolvers, profile spec parser |
| `blobs.rs` | Blob/image/audio/file stream builders, attachment filename/MIME/open-safety checks, unified substream extractor & commit-driven recursive substream/key scanner (`scan_commits_for_keys_and_substreams`), read/write cap store registration |
| `backup.rs` | F2F blind backup manifest (`BackupTarget`), DM `BackupOffer`/`BackupAcceptance`/`BackupStatus`, per-contact MB/`% free` quota enforcement & `half_life` decay eviction |
| `gc.rs` | Periodic background half-life mark-and-sweep GC worker (`spawn_periodic_gc_worker`), `node [gc now]` promise trigger returning `GcStats`, DB + `statvfs` disk-pressure threshold scaling, & swap-semantic config pipes (`threshold`, `interval`, `space-pct`) |
| `relations.rs` | Author identity name lookup, relation counts, item refs, `part_of`/reply/citation edge extraction & recursive scope counts |
| `notifications.rs` | `install_subverse_module`, sandbox revoked-word lists, notify policy prefs & predicate evaluation |
| `ui_model.rs` | Platform-neutral `UiNode` / `UiKind` (incl. `Map` / `UiMapMarker` / `UiMapTrack` / `MapViewportQuery` / `MapRenderedTile`), `WeaveScopeView`, `ScopeRollup`, `CollectionMode`, `PeerMeshStatus`, and snapshot types exported over UniFFI |
| `mapper.rs` | Maps `kcats` `Item`s and weave records (incl. `[type Map]`, `FlightStatus` tracks, and synthesized place `Document`s) into `UiNode` trees (`ui_model.rs`) & computes scoped `part_of` projections/rollups |
| `maps.rs` | Web Mercator (`EPSG:3857`) & `Δz = 2` QuadKey spatial stream tree geometry (`maps:root` + `maps:q:<prefix>`), auto-fit camera bounds, and lazy client-side `MapTileManager` (ancestor UV upscale fallback + 48-cell pipelined MRU ref-counted `stream-follow` & concurrent blob sync) |
| `markdown_doc.rs` | Markdown document parsing, anchor extraction, and `UiNode` rendering |
| `schema_modules.rs` | `SchemaModuleRegistry` $O(1)$ `TypeOracle` & compiled module/overlay cache (`compiled_trampolines`/`compiled_overlays`), per-weave `KcatsModule` `confine` overlays (`here`/`focus`/`unfocus`/`scope`/`scope-mode`/`send`/`output-stream`), pure-`functional` `[suggest]` booster |
| `word_help.rs` | `kcats` word completion, dictionary docs, continuous stack + `[suggest]` scoring, counterparty `is_peer_word` tagging |
| `audio.rs` | Audio waveform/metadata helpers |
| `vcard.rs` | vCard (`.vcf`) parser/exporter, structured `NativeContactRecord` → typed snapshot assoc, & persona-scoped DB resolver |
| `ical.rs` | RFC 5545 iCalendar (`.ics`) parser/exporter, structured `NativeCalendarEventRecord` → typed snapshot assoc, & persona-scoped DB resolver |
| `os_pim.rs` | Lazy `OsPimHub` (`node [os contacts/calendar/location/share-location/location-shares/stop-location/status/add-native]`), coalescing per-client location watch pipes with auto GPS spin-down, timed live-location stream publisher, micro-batched `view:os_*` sink pipes, & native app presentation |
| `timezone.rs` | Cross-platform system local time zone detection (`chrono` + `iana-time-zone` + Android `localtime_r` fallback), local timestamp formatting (`format_epoch_ms`), & `node [os timezone]` metadata |
| `visual_hash.rs` | Deterministic visual-hash / avatar generation for IDs and roots |
| `*.kcats` | Embedded scripts: `subverse.kcats` (pure core: `node`, `ask`, `pump`, `unique-by`, `children`, `in-scope`, `map-card`, query builders, pure transforms), `subverse_repl.kcats` (`weave-control`, `weave-scope`, `weave-focus`, `link-identity`, `unlink-identity`, `resolve-identity`, `location`, `share-location`, `location-shares`, `stop-location`, default-enabled REPL shortcuts), `batteries.kcats` (starter weaves including `kcats_tutorial`), `chat_weaver.kcats`, `notify.kcats` |
| `tests.rs` | Unit & P2P integration tests (`#[cfg(test)] mod tests`) |

---

## `desktop/src/` Module Map

| File | Responsibility |
|---|---|
| `main.rs` | Entry point (`main()`), `SubverseDesktop` state struct, `Message` enum, `boot()` |
| `update.rs` | `SubverseDesktop::update` (event-coalesced `NodeEvent` draining & scope-filtered `refresh_for_weave_updates`), `subscription`, event handling, and state mutation helpers |
| `views_chrome.rs` | Top-level `view()`, reachability top-bar pill, minimal Network Status drawer, Peek ID & `IdentityResolutionView` (`🔗 via <label>`) provenance modals, collapsible drawers, left sidebar |
| `views_workspace.rs` | Stack inspector canvas, active weave breadcrumb + `List \| Grid \| Table` view & inspector, kcats workbench/REPL |
| `views_modals.rs` | Doc composer, doc reader, relations, and response modals + `modal_backdrop_layer` |
| `ui_tree.rs` | Renders `subverse_core::ui_model::UiNode` trees (`ScopeRollup`, `CollectionMode::Table`, `FocusScope` `⑂ Branch`) into `iced` widgets |
| `map_widget.rs` | Interactive `iced` Web Mercator OpenStreetMap tile compositor, custom-icon marker pins, polyline tracks, and Place Card overlay |
| `selectable_text.rs` | Selectable plain/rich text widgets (`SelectableText`, `SelectableRich`) with drag, double/triple-click, Shift+Click, `Ctrl+C`/`Ctrl+A`, Primary clipboard, and right-click context menu |
| `tooltips.rs` | Word chips, rich completion tooltips, drag-drop checks, `FindDocAnchorOffset` |
| `file_io.rs` | Image/file ingestion from disk, save-file chooser, external viewer spawning |
| `onboarding.rs` | Onboarding / restore / pairing screens |
| `platform.rs` | Desktop `PlatformHost` implementation, Linux XDG Desktop Portal / GeoClue2 D-Bus location provider & in-app permission prompt, Linux `NETLINK_ROUTE` / route-IP network change monitor, & data-dir resolution |
| `audio_io.rs` | Desktop audio recording & playback |
| `theme.rs` | Light/dark `Palette`, card/chip styles, `KcatsEmojiHighlighter`, emoji font setup |
| `visual_hash.rs` | `iced` canvas renderer for `subverse_core::visual_hash` |
| `tests.rs` | Desktop UI & helper unit tests |

---

## `android/` Key Files

Root package: `android/app/src/main/java/org/skyrod/subverse/`

| File | Responsibility |
|---|---|
| `ffi/subverse_core.kt` | **Generated** UniFFI Kotlin bindings (regenerate via `scripts/sync_android.sh`, never hand-edit) |
| `MainActivity.kt` | Top-level Compose scaffold, `weaveScope` stack & `BackHandler`, navigation, modals, event wiring |
| `SubverseRuntime.kt` | Singleton lifecycle wrapper around `SubverseNode` |
| `AndroidPlatformHost.kt` | Android implementation of `PlatformHost` (network/power/multicast/prefs/PIM bridge) |
| `AndroidPimBridge.kt` | Lazy `READ_CONTACTS` / `READ_CALENDAR` / `ACCESS_FINE_LOCATION`+`ACCESS_COARSE_LOCATION` permission bridge, `ContactsContract` / `CalendarContract` / `LocationManager` readers, observers, & `ACTION_INSERT` launchers |
| `SubverseMeshService.kt` / `SubverseSyncJobService.kt` / `SubverseBootReceiver.kt` | Background mesh foreground service & periodic sync |
| `SubverseNotifications.kt` | Android notification channels & delivery |
| `audio/AndroidAudioController.kt` | Android audio record/play |
| `ui/UiNodeRenderer.kt` | Renders `UiNode` trees (`ScopeRollup` banner, `FocusScope` / `⑂ Branch`, collection modes) in Jetpack Compose |
| `ui/WorkbenchComponents.kt` | Reachability-aware `ReceptionBarsButton`, Personal Workspace full-height Object Browser, `?` REPL help dialog, module-filtered word palette, stack pills, and live token/alias completions |
| `ui/RichViewerComponents.kt` | Rich media, comparison `Table`, document, and file attachment viewers |
| `ui/MapComponents.kt` | Jetpack Compose interactive Web Mercator OpenStreetMap tile compositor (`MapCardView` + fullscreen dialog), pinch/pan gestures, custom-icon markers, polyline tracks, and Place Card sheet |
| `ui/OnboardingAndIntroSheets.kt` | Onboarding, QR pairing, and brokered-intro sheets |
| `ui/PersonaProfileSheet.kt` | Compose sheet for creating named personas & editing public profiles |
| `ui/VisualHashBadge.kt` | Compose visual-hash avatar badge, Peek ID sheet, and `IdentityResolutionDialog` (`🔗 via <label>`) |

---

## `apple/` Key Files

Parity spec & milestone plan: `apple.org`. Rebuild XCFramework & Swift bindings via `scripts/sync_apple.sh`.

| File | Responsibility |
|---|---|
| `project.yml` / `Signing.xcconfig` | XcodeGen manifest (`UILaunchScreen`, orientations, `AppIcon`, universal `Subverse` + zero-Rust `ShareExtension`) & default signing config (`#include? "LocalSigning.xcconfig"` override via `LocalSigning.xcconfig.example`, plus `SubverseMulticast.entitlements`) |
| `SubverseKit/Package.swift` | Shared Swift Package (`SubverseCoreFFI` binary XCFramework wrapper + `SubverseKit` + `SubverseKitTests`) |
| `SubverseKit/Sources/SubverseCoreFFI/SubverseCoreFFI.swift` | **Generated** UniFFI Swift bindings (regenerate via `scripts/sync_apple.sh`, never hand-edit) |
| `SubverseKit/Sources/SubverseKit/Runtime/` | `ApplePlatformHost.swift` (`NWPathMonitor`, battery/IOKit power, device-local Keychain `ThisDeviceOnly`, `lightning:` URI), `ApplePimBridge.swift` (`CNContactStore` / `EKEventStore` / `CLLocationManager` bridge), `SubverseRuntime.swift` (`@MainActor @Observable` lifecycle + coalesced event loop), `ShareInbox.swift` (App Group inbox drainer), `BackgroundSync.swift` (`BGAppRefreshTask` + suspend grace), `Notifications.swift` (`UNUserNotificationCenter`), `CacheSync.swift`, `FFISendable.swift` |
| `SubverseKit/Sources/SubverseKit/App/` | `SubverseAppRoot.swift` (adaptive `NavigationSplitView` / `NavigationStack` + deep-link routing), `WeavesSidebarView.swift` (+ Starter Weaves & drag-to-weave drop target), `WeaveDetailView.swift` (Personal Workspace Object Browser, chat timeline, contact provenance header, scope breadcrumbs), `NetworkStatusView.swift`, `NotifyPolicySheet.swift` (`notify.kcats` editor) |
| `SubverseKit/Sources/SubverseKit/Workbench/` | `StackWorkbenchDock.swift` (ToS-left stack strip, `✎ Edit`, multi-select, drag pills, inline Object Inspector), `WordPaletteView.swift` (module-filtered word chips + hover tooltips), `KcatsComposerBar.swift` (dual `Text` / `kcats` composer, `+` attach/voice menu, bracket auto-pairing, live completions, `Tab`/`↑↓` shortcuts), `KcatsDraftScanner.swift`, `HistoryAndHelpSheets.swift` |
| `SubverseKit/Sources/SubverseKit/Media/` | `VoiceRecorder.swift` (`AVAudioEngine` 16 kHz mono PCM + 24-bar banner), `VoicePlayer.swift` (in-memory FLAC + 48-bar scrub + sticky `1×/1.5×/2×`), `MediaIngest.swift` (HEIC→JPEG transcode, 1280px resize, vCard/iCal/file routing), `FileBridge.swift` (`openBlocked` guard, QuickLook/`fileExporter`), `DocumentSheets.swift` (`DocumentReaderSheet` + `MarkdownDocComposerSheet`), `ThreadingSheets.swift` (`RespondSheetView` + `ItemRelationsSheetView`) |
| `SubverseKit/Sources/SubverseKit/Onboarding/` | `OnboardingFlowView.swift`, `PersonaSheetView.swift` (+ device revocation), `QrCodeSupport.swift` (`CIQRCodeGenerator` + iOS `AVCaptureSession` QR scanner), `QrAndPairingSheets.swift` (QR Intro, Link New Device, Brokered Intros) |
| `SubverseKit/Sources/SubverseKit/UiTree/` | `UiNodeView.swift` (all 25 `UiKind` variants incl. `Map` & `Markdown` + interactive audio/file/relations + `🔗 via` provenance pill), `MapCardView.swift` (SwiftUI `Canvas` tile compositor + Place Card), `CollectionViews.swift` (`List \| Grid \| Table`), `VisualHashView.swift` (`Canvas` portrait, Peek ID, & `IdentityResolutionSheet`) |
| `App/SubverseApp.swift` / `ShareExtension/ShareViewController.swift` | Universal SwiftUI `@main` entry point (`BGAppRefreshTask` registration) & zero-Rust iOS Share Extension staging into App Group `ShareInbox/` |

---

## `assistant/src/` Module Map

| File | Responsibility |
|---|---|
| `main.rs` | `subverse-assistant` daemon CLI (`--localai-url`, `--model`, `--small-model`, `--follow-publisher`, `--tavily-api-key`, `--searxng-url`), `PlatformHost` wiring, boot crash-recovery sweep |
| `assistant_module.kcats` | Counterparty `KcatsModule` (`Assistant`) published to `[[role "public"]] stream`: `ai-status`, `ai-models`, `shared-streams`, `share-stream`, `effort-*`, `research-*`, `persona-*` |
| `kcats_driver.rs` | Dedicated non-Tokio worker thread driving `SubverseNode::eval_kcats` (`stream`, `parcel`, `📮`, `stream-cap`, `stream-view-spec`, `follow`, `weaves/input`, `blob-file`) |
| `localai.rs` | OpenAI-compatible LocalAI client (`tools`, parallel `tool_calls`, `reasoning_effort`, `reasoning`/`<think>` stripping, `<tool_call>` XML & `Action:` fallback parsers) |
| `scope_isolation.rs` | Enforces per-weave `persona_streams` (`scope:<weave_id>`) isolation across shared `[type Stream]` capabilities, child substreams, and global public publishers; hides internal `"assistant:runs:v1"` |
| `state_graph.rs` | DB-backed resumable `StateGraphEngine` executing `Workflow`/`State`/`[:transitions_to]` from `agents_and_workflows.json`, checkpointing `WorkflowRun`/`WorkflowStep`/`ToolCall` + depth-bounded sub-tasks |
| `weave_router.rs` | Event-driven `NodeEvent::WeaveUpdated` router, 1:1 vs group `@mention`/`responds_to` gatekeeper, `Image`/`File`/`Document` staging, replaceable `💭`/`▶`/`✓` cards, and final `Document` replies |
| `tools/{mod,web,graph_rag}.rs` | `schemars`-typed `AgentTool` registry, shared turn `ResearchBudget`, `Tavily`/`SearXNG`/keyless `DuckDuckGo` + SSRF-safe HTML-to-CommonMark scraper, scoped Text2Cypher + Spreading Activation, `spawn_subtask`, `signal_topic_change` |

---

## Cross-Cutting Checklists

### Adding a UI / State Feature Across Core + Desktop + Android
1. **Core data & logic**: Implement in the relevant `subverse_core/src/` domain module (`weaves.rs`, `vault_sync.rs`, `pairing_qr.rs`, etc.).
2. **UI model (if rendered in trees)**: Add/update `UiNode` or snapshot structs in `subverse_core/src/ui_model.rs` and mapping in `subverse_core/src/mapper.rs`.
3. **FFI surface (only if explicitly requested)**: Add/update exported methods in `subverse_core/src/node_api.rs`, then regenerate Kotlin bindings with `scripts/sync_android.sh`.
4. **Desktop**: Wire `Message` in `desktop/src/main.rs`, handler in `desktop/src/update.rs`, UI in `views_chrome.rs` / `views_workspace.rs` / `views_modals.rs` (or `ui_tree.rs` for `UiNode`s).
5. **Android**: Wire state/actions in `MainActivity.kt` and Compose UI in `ui/UiNodeRenderer.kt`, `ui/OnboardingAndIntroSheets.kt`, `ui/RichViewerComponents.kt`, or `ui/WorkbenchComponents.kt`.

### Adding a Subverse `node` Action Pipe
1. Add the async handler and register a `handoff` pipe in `spawn_node_actor` in `subverse_core/src/node_actor.rs` (keeping `weave_node` read-only attenuated for sandboxed weaves).
2. Expose a pure-`kcats` combinator in `subverse_core/src/subverse.kcats` (or REPL shortcut in `subverse_core/src/subverse_repl.kcats`) if warranted — no synonym aliases.
3. Add completion/help metadata in `subverse_core/src/word_help.rs` if custom bridges are needed.
4. Add a unit test in `subverse_core/src/tests.rs`.

> **TODO**: Migrate `node [os open]` and OS/platform capabilities (external file open, power/battery status) from `subverse_core` into base `kcats`.

---

## Fast Verification Workflow

Always prefix Rust commands with the local toolchain:
```bash
export RUSTUP_HOME="/home/v/.rustup" CARGO_HOME="/home/v/.cargo" PATH="/home/v/.cargo/bin:${PATH}"
```
- **Tight edit loop** (fast, no linking): `timeout 120s cargo check --tests` inside `subverse_core/` or `desktop/`.
- **Targeted tests**: `timeout 120s cargo test --lib <filter> -- --test-threads=4` inside `subverse_core/`; `timeout 120s cargo test` inside `desktop/`.
- **Android unit tests / compile**: `cd android && timeout 180s ./gradlew :app:testDebugUnitTest`.
- **Apple XCFramework & Swift smoke tests**: `./scripts/sync_apple.sh --debug && cd apple/SubverseKit && SUBVERSE_NO_DEFAULT_RELAY=1 swift test`.
- **Shared build cache**: `.cargo/config.toml` enables `sccache` (`/home/v/.cargo/bin/sccache`) so new `git worktree`s reuse compiled dependencies automatically.
