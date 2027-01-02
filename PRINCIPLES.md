# `subverse` Design Principles

> **Keep this file concise (~80–130 lines, <15 KB) and up to date.** It is inlined into `AGENTS.md` via `@[PRINCIPLES.md](PRINCIPLES.md)` so every prompt inherits these architectural intents without exceeding the always-on rules budget.

Subverse is sovereign, programmable communication software (`subverse.org`, `whats-wrong-web.org`). Rather than mimicking the document-and-account web (servers, browsers, logins, passwords, CAPTCHAs, corporate data silos, remote UI), Subverse models interaction as **authenticated append-only streams of facts** refined locally by **composable `kcats` weaves**.

---

## 1. The Value Refinery: Streams vs. Bridges vs. Weaves

Where traditional software splits into Model / View / Controller, Subverse splits into **Streams (raw materials) → Weaves (crafting & refinement) → Local Views / Derived Streams / Bounded Actions** (`recipes.org`, `design-notes.org`).

### 1.1 Streams: As Close to Raw Observations as Possible
- **Raw Materials ("Flour")**: A stream should record primary observations and assertions as close to the originating event or measurement as possible (`recipes.org`). Raw observations rarely dictate every future use in isolation; baking premature aggregation, filtering, or single-view assumptions into the source stream destroys downstream composability.
- **Assertions With Provenance, Not Ground Truth**: Stream items are signed claims (`(identity_id, seq)` / `_asserter`), not universal truth (`design-notes.org`). Recipients decide what to trust locally via their Web-of-Trust (`trusted-scope`).
- **Facts Only — Zero Presentation**: Streams transport domain facts (`Node`/`Edge` events, `Snippet` patches, `Blob` descriptors), *never* HTML, CSS, layout trees, or widget styling (`design-notes.org`, `ux-design.org`).
- **Scoped by Capability & Retention, Not Display Grouping**: Split or merge streams along **access-control boundaries** (who holds the read/write capability) and **retention tiers** (`stream.half_life`), not how items appear on screen (`design-notes.org`, `rollups.org`). Group related items across streams semantically via graph edges (`part_of`, `responds_to`, `cites`).
- **Granular Sub-Streams & Honest Attribution**: Emit media attachments, documents, live location tracks, and shareable artifacts as standalone encrypted sub-streams (~64 B capability refs) so re-sharing is $O(1)$ without copying multi-megabyte payloads, leaking surrounding chat context, or stripping the original creator's cryptographic signature (`ux-design.org`). Honor `reshare?: false` ("for your eyes only") by withholding decryption keys by default when re-weaving.

### 1.2 Weaves & Recipes: Crafting Raw Materials Into Higher-Order Utility
- **Crafting Model**: Like crafting in Minecraft, a **Weave** (or **Recipe**) takes raw or intermediate input streams and refines, correlates, filters, or combines them into something more useful—a rich interactive workspace, a materialized local view, a higher-level derived stream, or an automated decision (`Information -> Prediction -> Value`, `recipes.org`).
- **Code/Data Duality**: Because `kcats` is homoiconic, weaves and recipes are ordinary `[type Weave]` records stored, signed, encrypted, and shared inside streams (`recipes.org`, `republishing.org`). They sit inert as data until explicitly launched inside a capability-attenuated sandbox (`weave_dict` + `AXIOM_WEAVE_NODE`).
- **Single-Owner Decision Hierarchy for Actuation**: Never run multiple competing recipes that fight over the same physical or financial actuator (`recipes.org`). Layer pipelines cleanly:
  1. *Level 1 — Raw observation streams* (sensors, calendars, presence, prices, manual overrides).
  2. *Level 2 — Reusable intermediate derived streams* (occupancy, arrival forecasts, comfort index).
  3. *Level 3 — One authoritative decision recipe per actuator* with explicit priority rules, multi-source confidence fallback, logged explainability (*why* it fired), bounded capability limits, and conversational override feedback.
- **Pragmatic Schema Pluralism**: Do not demand universal upfront schema consensus across independent publishers. Resolve format, resolution, and semantic differences at weave/query time using `SchemaStream` modules, `DerivedRelation` macros, and composable transformations (`recipes.org`).

### 1.3 Bridges (`connectors/`, `os_pim.rs`): Pragmatic Transitional Compromises
- **Why Bridges Are Non-Ideal by Nature**: When bridging legacy clearnet APIs, static dumps (Wikipedia, Wikidata, Gutenberg, OpenStreetMap, ADS-B flights), or host OS databases (Contacts, Calendar, GPS), we do not have native raw Subverse streams from the original source—so we extract the cleanest, most faithful observations available without over-cooking them (`republishing.org`).
- **Zero Protocol Ceremony for Proxying**: There is no protocol distinction between "being" an upstream publisher and mirroring/bridging one (`republishing.org`). Bridges publish under ordinary Subverse identities (or leaf-only `role="proxy"` mutual `same_actor_as` links). When an upstream source eventually publishes native streams, subscribers simply follow the new identity—zero DNS proofs, key handovers, or sunset ceremonies.
- **Shield Client Privacy & Keep Consumers Vanilla**:
  - Client apps **never** query clearnet map, flight, or media servers directly; bridges absorb rate limits and republish standard P2P streams and `Blob`s (`USAGE.md`).
  - For `on_demand` converters, check deterministic DHT cache keys first (zero converter contact on hit) and use fresh **ephemeral identities** on cache miss so bridges cannot compile watch/search dossiers (`republishing.org`).
  - Local OS bridges (`node [os ...]`) must stay completely inert on boot (zero permission prompts, zero background GPS drain), materialize strictly into local-only `view:os_*` streams (never auto-uploaded), and spin down hardware watchers automatically when pipes drop (`os_pim.rs`).
  - Keep adapters lightweight: bounded-memory Rust streaming readers *only* where binary/compression throughput demands it, piping into pure-`kcats` sharding, `parse` diffing (`[skip-unchanged ✅]`), and `blob-put`. Consumer nodes require **zero** `connectors` code (`republishing.org`).

---

## 2. Sovereign Identity, Local Petnames & Capability Trust

- **Identity Is a Lock Predicate, Not a Global Name**: Permanent identities (`root_address`) are 32-byte SHA-256 hashes of `kcats` lock scripts (`p2pk`, multi-hop `delegate-chain`, M-of-N `threshold`) verified fail-closed in `functional` sandboxes (`background.org`, `keys.rs`).
- **Post-Quantum & Theft-Over-Loss Key Hierarchy**: Cold roots use stateless hash-based `SLH-DSA-SHA2-192s` from a single BIP-39 mnemonic; per-device working keys use non-exportable `ThisDeviceOnly` `ML-DSA-65` delegations (individually revocable); key encapsulation uses Hybrid `ML-KEM-1024 + P-384`. Prioritize **theft prevention over loss prevention**—friends can easily re-introduce a fresh identity, whereas silent key theft is catastrophic (`design-notes.org`, `apple.org`).
- **Abandon Universal Names ("Names Are for Brains, Not Machines")**: Global human-readable namespaces (DNS/usernames) cause phishing and squatting (`background.org`, `whats-wrong-web.org`). All human names in Subverse are local petnames woven from the viewer's private `contacts` stream (`_asserter == viewer`) over self-asserted profiles. Never render raw hex/base64 hashes as display names—use deterministic `VisualHash` portraits + `"No public name"` (raw IDs stay behind `Peek ID`).
- **Introduction-Only Reachability & No Hardcoded Central Relays**: Nobody can message you without an introduction (face-to-face QR or trusted brokered intro whose quality feeds back into introducer trust), making spam structurally impossible (`subverse.org`). Ship zero hardcoded central relays; bootstrap via invite addresses and volunteer `libp2p` Relay v2 nodes on public + unmetered + AC power.
- **Compartmentalized Personas & Mutual-Only Equivalence**: Support separate personas ("worlds") and zero-footprint lazy anonymous personas (`new-anon`), deniable 1-RTT KEM unmasking (`IdentityLinkChallenge`), and viewer-relative identity merging **only** on mutual signed `same_actor_as` edges with non-transitive leaf-only `role="proxy"`.

---

## 3. Graph + Blob Storage & Lifecycle ("Disposing of Toxic Waste")

- **Single-Copy SQLite Property Graph (`graph_store`)**: All decrypted streams land in one embedded append-only SQLite property graph (`nodes`, `edges`, live `nodes_fts`, `graph-activate` spreading activation) following `graph_node`'s ontology rules: **generic reusable edge verbs** (`part_of`, `member_of`, `references`, `responds_to`), **`composed_of` over `subclass_of`**, **virtual `DerivedRelation` macros**, and **entity decomposition**. Canonical JSON serialization reconstructs encrypted RFC 6962 Merkle wire chunks byte-for-byte on demand with zero duplicate chunk log (`design-notes.org`).
- **Strict Graph vs. Binary `BlobStore` Split**: Never embed large binaries in `nodes.properties`. Keep compact searchable metadata in the graph linked via `has_blob` to fixed-stride (64 KiB random-access / 256 KiB streaming) Merkle-verified CAS blobs (`republishing.org`). Key CAS storage and wire fetches strictly by `(merkle_root, chunk_index)`—never coupled to `stream_id` or `identity_id`.
- **Aging Unneeded Data Is Liability ("Toxic Waste")**: Old personal chaff is worth more to adversaries than to you (`marketing.org`). Manage retention with the **two-layer `half_life` model** (`rollups.org`):
  1. *Type-level `half_life`*: intrinsic fact value (guides rollup sorting).
  2. *Stream-level `half_life`*: operational retention bucket (governs keyless friend-to-friend blind backup eviction and `tail`-sync ceilings).
  Separate rollup outputs into short-`half_life` **`hot` (`carry`)** and long-`half_life` **`archive`** streams behind a `RollupPointer` stream to avoid `half_life` taint and $O(E^2)$ re-copy amplification.

---

## 4. UX, Core-First Architecture & Role of AI

- **Zero Remote Styling & Local Presentation**: `subverse_core/src/mapper.rs` maps raw domain values into ~25 fixed semantic `UiKind` primitives inside smart `AssociationCard` and `List | Grid | Table` containers (`ux-design.org`). Plain messages default to plain text unless explicitly marked Markdown.
- **The Formula Bar Principle & Universal `📮` Algebra**: Every UI tap/drag executes real `kcats` on the private **Global Stack** (ToS-left, shared across weaves; timelines show *only* shared counterparty events). `📮` (`put`) behaves uniformly across `List`, `Stream`, and conversation `Pipe` (`ux-design.org`). Nest sub-topics inside weaves via `part_of` scopes (`[scope? ✅]`, `⑂ Branch`) rather than proliferating sidebar entries.
- **"Never Lose a User's Input" vs. External Irreversibility**: External committed sends are append-only (`responds_to` for corrections; *"you can't unsay things in real life"*). Local drafting across every text box is protected by a shared 1-D append-only **Undo Tree** (`UiUndoNode` with immutable `created_at_ms` + `UiUndoCursor`) flushed to SQLite WAL every ~32 B / 2–3s and *before* destructive edits (`ui-stream.org`).
- **Silent Security & Intentional File Handling**: Verification is silent when valid (no padlock/"Merkle verified" clutter; warn only on failure/offline). Files in feeds cannot be opened in 1 tap—users push to Stack (`+`) first, where `Open` exports read-only `0444` files and blocks executable formats (`open_blocked`).
- **Strict Three-Layer Crate Boundary**:
  1. `kcats`: pure language, stdlib, `graph_store` & `libp2p` pipes—zero UI or FFI concepts.
  2. `subverse_core`: *all* domain logic, `UiNode` mapping, stable UniFFI ABI, single `node` `handoff`-pipe capability root (zero imperative axioms or synonym aliases), and persona DB confinement (`1+`-output weaves strictly confined to `Some(owner_root)`).
  3. Thin native shells (`desktop/` `iced`, `android/` Compose, `apple/` SwiftUI, `headless/` CLI): match semantic UX invariants while adapting chrome to OS idioms (`apple.org`).
- **Programs & Streams Hold Truth; LLMs Translate**: AI assistants (`subverse-assistant`) are ordinary Subverse contacts (`scope:<weave_id>` isolated) that translate natural language and messy external inputs into inspectable, deterministic `kcats` weaves and Cypher queries—never replacing streams and `graph_store` as the source of truth (`role-of-ai.org`).

---

## 5. Quick Anti-Pattern Checklist

| Avoid | Prefer |
|---|---|
| Pre-aggregating or baking UI assumptions into source streams | Emitting raw-as-possible observations; crafting views/summaries in weaves |
| Proliferating domain-specific edge names or `subclass_of` | Generic verbs (`part_of`, `member_of`, `references`), `composed_of`, `DerivedRelation` macros |
| Putting HTML/CSS/layout in streams or UI words in `kcats` | Pure domain data mapped locally to `UiKind` trees in `subverse_core` |
| Direct client HTTP calls to clearnet map/flight/media APIs | Privacy-shielding Subverse bridges publishing P2P streams + CAS `Blob`s |
| Global usernames/DNS or showing raw hashes as names | 32-byte lock hashes + local `contacts` petnames + `VisualHash` portraits |
| Storing binaries in `nodes.properties` or stream-coupled blob keys | `has_blob` + `(merkle_root, chunk_index)` CAS `BlobStore` |
| Mixing ephemeral chaff and permanent records in one stream | Separate streams/rollups (`hot` vs. `archive`) by two-layer `half_life` |
| Adding imperative `kcats` axioms, word aliases, or casual UniFFI breaks | Single `node` pipe hierarchy, pure `subverse_repl.kcats` helpers, stable UniFFI ABI |
