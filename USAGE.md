# Subverse Usage Guide

Practical guide to building and running the Subverse headless CLI (`subverse`), using Subverse `kcats` workspace and `BlobStore` words, republishing and consuming external datasets (`English Wikipedia`, `Wikidata`, `Project Gutenberg`), navigating on-demand Markdown citations in the Desktop reader, and deploying to a remote server.

For protocol architecture and dataset design notes, see [republishing.org](republishing.org).

---

## Quick Start: Connect & Consume From Your Laptop

### Quick Start A: Browse Live English Wikipedia (Remote Publisher → Your Laptop)

A publisher running `subverse-wikipedia.service` serves the full **`enwiki-20261101` English Wikipedia** dump (`7,255,345` articles and `12,097,294` redirects across `256` sharded metadata substreams + `136` `64-KiB`-chunked CAS packs). Clients fetch only the matched index shards and byte ranges on demand (~`10 MB` on disk vs `25.27 GiB` raw `.xml.bz2`).

- **Publisher `Root Address`:** `<WIKIPEDIA_PUBLISHER_ROOT_ADDRESS>`

#### Option 1 — Desktop GUI
1. Launch Desktop from this repository:
   ```bash
   ./scripts/run_desktop.sh
   ```
   *(If starting with a fresh profile, complete initial onboarding first.)*
2. In the `kcats` input bar at the bottom, follow the live Wikipedia publisher and list discovered weaves:
   ```kcats
   "<WIKIPEDIA_PUBLISHER_ROOT_ADDRESS>" follow
   ```
   Then evaluate:
   ```kcats
   weaves trusted graph-query [[w] 🔍] 🚜 ▶️
   ```
3. On the **`📖 Wikipedia`** card (`weave_wikipedia`), click **`[▶ Run Weave]`** (it switches to **`[Open Weave]`**), open it, and send a query:
   - Exact title: `"Quantum mechanics"`
   - Redirect title: `"USA"` *(resolves to `United States` alongside prefix hits)*
   - Keyword / citation link: `"matrix mechanics"` or `"wiki:Rust_%28programming_language%29"`
4. Open any returned `Document` card to read clean CommonMark. Click any internal `subverse:wiki:...` link (including section links like `#syntax`) to fetch that target article on demand and jump to the heading, or click **`← Back`** in the reader header to step back through navigation history. Missing redlinks return `CitationNotFound` cleanly without blocking future lookups.

#### Option 2 — Headless CLI (one command)
From the repository root (build first if needed: `cargo build --manifest-path headless/Cargo.toml`):

```bash
rm -rf /tmp/subverse_wiki_test
./headless/target/debug/subverse \
  --data-dir /tmp/subverse_wiki_test \
  -p '3000 sleep "<WIKIPEDIA_PUBLISHER_ROOT_ADDRESS>" follow 🗑️ 3000 sleep weaves trusted graph-query [[w] 🔍 weave] 🚜 ▶️ 🗑️ 1500 sleep node [weaves input] 🔍 "weave_wikipedia" ask 📤 •🗑️ "Matrix mechanics" 📮 "USA" 📮 "wiki:Rust_%28programming_language%29" 📮 🗑️ 20000 sleep node [weaves items] 🔍 "weave_wikipedia" ask liberator collect •🗑️ [[body] unassign] 🚜 ▶️'
du -sh /tmp/subverse_wiki_test
rm -rf /tmp/subverse_wiki_test
```

Expect `[type Document]` associations for `Matrix mechanics`, `United States` (resolved from the `"USA"` redirect, alongside `USA*` prefix hits), and `Rust (programming language)` printed in EDN (omit `[[body] unassign] 🚜 ▶️` to print each article's full CommonMark `[body]` as well), with `/tmp/subverse_wiki_test` using only ~`10M` on disk.

---

### Quick Start B: Publish Your Own Test Dataset (Remote Server → Your Laptop)

Once `~/workspace/subverse/headless/target/release/subverse` and a relay (`subverse-relay.service`, port `41017`) are running on your server, you can test cross-machine publishing and consuming in under a minute without downloading any large dumps.

### Step 1 — Start a Test Publisher on Your Server

On your server, create a tiny sample dataset (`wikidata.json` + Gutenberg RDF + sample EPUB) and start the publisher daemon:

```bash
ssh <user>@<server>
```

```bash
rm -rf /tmp/subverse_quickstart
mkdir -p /tmp/subverse_quickstart/rdf /tmp/subverse_quickstart/epubs

cat >/tmp/subverse_quickstart/wikidata.json <<'JSON'
[
{"type":"item","id":"Q42","labels":{"en":{"language":"en","value":"Douglas Adams"}},"descriptions":{"en":{"language":"en","value":"English science fiction writer and humorist"}},"aliases":{"en":[{"language":"en","value":"Douglas Noel Adams"}]},"claims":{"P31":[{"mainsnak":{"snaktype":"value","datavalue":{"value":{"id":"Q5"}}}}]},"sitelinks":{"enwiki":{"site":"enwiki","title":"Douglas Adams"}}},
{"type":"item","id":"Q170583","labels":{"en":{"language":"en","value":"Pride and Prejudice"}},"descriptions":{"en":{"language":"en","value":"1813 novel by Jane Austen"}},"claims":{"P31":[{"mainsnak":{"snaktype":"value","datavalue":{"value":{"id":"Q7725634"}}}}],"P2034":[{"mainsnak":{"snaktype":"value","datavalue":{"value":"1342"}}}]},"sitelinks":{"enwiki":{"site":"enwiki","title":"Pride and Prejudice"}}}
]
JSON

cat >/tmp/subverse_quickstart/rdf/pg1342.rdf <<'XML'
<?xml version="1.0" encoding="utf-8"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
         xmlns:dcterms="http://purl.org/dc/terms/"
         xmlns:pgterms="http://www.gutenberg.org/2009/pgterms/">
  <pgterms:ebook rdf:about="ebooks/1342">
    <dcterms:title>Pride and Prejudice</dcterms:title>
    <dcterms:creator><pgterms:agent rdf:about="2009/agents/68"><pgterms:name>Austen, Jane</pgterms:name></pgterms:agent></dcterms:creator>
    <dcterms:subject><rdf:Description><rdf:value>Love stories</rdf:value></rdf:Description></dcterms:subject>
  </pgterms:ebook>
</rdf:RDF>
XML

# Fetch real Pride and Prejudice EPUB (~700 KB), or fall back to a dummy test file if offline
curl -fsSL "https://www.gutenberg.org/ebooks/1342.epub.images" -o /tmp/subverse_quickstart/epubs/pg1342.epub \
  || python3 -c 'open("/tmp/subverse_quickstart/epubs/pg1342.epub","wb").write(b"PK\x03\x04" + b"subverse-test-epub"*20000)'

~/workspace/subverse/headless/target/release/subverse \
  --data-dir /tmp/subverse_quickstart/pub_data \
  --name "Quickstart Publisher" \
  --listen /ip4/0.0.0.0/tcp/0 \
  --listen /ip6/::/tcp/0 \
  --print-invite \
  --daemon \
  -p '2500 sleep "/tmp/subverse_quickstart/wikidata.json" publish-wikidata 🗑️ [[path "/tmp/subverse_quickstart/rdf"] [epubs-dir "/tmp/subverse_quickstart/epubs"]] publish-gutenberg 🗑️ "READY"'
```

Wait a few seconds for `"READY"` and copy the **`Root Address:`** line printed at startup (leave this terminal running while you test Step 2).

### Step 2 — Consume on Your Laptop (Desktop GUI *or* CLI)

#### Option A — Desktop GUI
1. From this repo on your laptop, start the Desktop app:
   ```bash
   ./scripts/run_desktop.sh
   ```
   *(If starting with a fresh profile, complete the initial onboarding first.)*
2. In the `kcats` input bar at the bottom, follow your server publisher and list discovered weaves:
   ```kcats
   "<PUBLISHER_ROOT_ADDRESS>" follow
   ```
   Then evaluate:
   ```kcats
   weaves trusted graph-query [[w] 🔍] 🚜 ▶️
   ```
3. On the **Wikidata** card, click **`[▶ Run Weave]`** (it changes to **`[Open Weave]`**), open it, and send `"Douglas Adams"` or `"Q170583"`.
4. On the **Project Gutenberg** card, click **`[▶ Run Weave]`** / **`[Open Weave]`**, send `"Pride and Prejudice"`, and click **`[📖 Open]`** on the returned `Book` card to download the Merkle-verified EPUB from the publisher and open it locally.

#### Option B — Headless CLI (one command)
From the repository root on your laptop (build first if needed: `cargo build --manifest-path headless/Cargo.toml`):

```bash
./headless/target/debug/subverse \
  --data-dir /tmp/subverse_laptop_test \
  -p '2500 sleep "<PUBLISHER_ROOT_ADDRESS>" follow 🗑️ 1500 sleep weaves-db [new-weave] 🚜 ▶️ 🗑️ 1000 sleep "weave_wikidata" "Douglas Adams" send-to "weave_gutenberg" "Pride and Prejudice" send-to 8000 sleep "weave_wikidata" weave-items "weave_gutenberg" weave-items first book-open'
```

Expect two items printed (ToS first): the exported local `.epub` file path (and it launches your OS reader unless `SUBVERSE_NO_SPAWN=1` is set) followed by the synced `wikidata:Q42` entity record for Douglas Adams.

### Step 3 — Clean Up Test Directories
When finished testing, press `Ctrl-C` in the server terminal and clean up the temporary directories:

```bash
ssh <user>@<server> 'rm -rf /tmp/subverse_quickstart'
rm -rf /tmp/subverse_laptop_test
```

When you are ready to run a permanent server publisher against real `.bz2` / `.tar.bz2` archives under `~/.local/share/subverse_pub`, see [Section 4](#4-republishing--consuming-external-datasets-connectors).

---

## 1. Prerequisites & Building Locally

### Companion Checkouts & Assets
`subverse_core/Cargo.toml` and `connectors/Cargo.toml` expect the following local paths (relative paths resolve cleanly across machines):

| Component | Local Path | Notes |
| --- | --- | --- |
| `kcats` & `cache` crates | `../../kcats` | Sibling checkout of `kcats` |
| `graph_store` crate | `../../graph_node/graph_store` | Sibling checkout of `graph_node` |
| Core JSON schemas | `../graph_node/schemas` | Falls back to `android/app/src/main/assets/schemas` or `$SUBVERSE_SCHEMAS_DIR` |
| Compiled `kcats` stdlib cache | `~/.local/share/kcats/cache` | Built/updated by `kcats`'s `build.rs`; override via `KCATS_CACHE` |

### Local Rust Toolchain
On this workstation, the system `rustc` is older than the crate toolchain under `/home/v/.cargo/bin`. Prefix local `cargo` commands with:

```bash
export RUSTUP_HOME="/home/v/.rustup" CARGO_HOME="/home/v/.cargo" PATH="/home/v/.cargo/bin:${PATH}"
```

### Build Commands
- **Build headless `subverse` CLI (with `connectors` enabled by default):**
  ```bash
  cargo build --manifest-path headless/Cargo.toml
  # Release binary:
  cargo build --release --manifest-path headless/Cargo.toml
  ```
- **Run Desktop GUI:**
  ```bash
  ./scripts/run_desktop.sh
  ```
- **Build Universal Apple Client (`apple/` — iOS 18+, iPadOS 18+, macOS 15+):**
  ```bash
  # 1. Build Release Rust XCFramework (--all includes macOS + iOS Simulator + physical iOS arm64),
  #    sync shared app_icon.png, generate UniFFI Swift bindings, sync stdlib cache/schemas, and run xcodegen:
  ./scripts/sync_apple.sh --all
  # 2. Run Swift 6 unit & FFI integration tests:
  cd apple/SubverseKit && SUBVERSE_NO_DEFAULT_RELAY=1 swift test
  # 3. Local Simulator / macOS development works out of the box (unsigned ad-hoc Signing.xcconfig).
  #    For physical iPhone/iPad & TestFlight once your Apple Developer account is active:
  cp apple/LocalSigning.xcconfig.example apple/LocalSigning.xcconfig
  #    Edit apple/LocalSigning.xcconfig (set DEVELOPMENT_TEAM and optional SUBVERSE_BUNDLE_ID_PREFIX), then:
  (cd apple && xcodegen generate --spec project.yml)
  open apple/Subverse.xcodeproj
  ```
- **Sync Single-Source App Icon (`assets/app_icon.png` → Apple, Android & Desktop):**
  ```bash
  # Replace assets/app_icon.png (auto-normalized to 1024x1024 opaque RGB) and run:
  ./scripts/sync_icons.sh
  # (Also runs automatically inside sync_apple.sh and sync_android.sh)
  ```
- **Build Signed Android Release APK (for family/friends across build machines):**
  ```bash
  cp android/keystore.properties.example android/keystore.properties
  # Point storeFile/passwords in android/keystore.properties to your persistent .jks outside git, then:
  ./scripts/sync_android.sh --release
  ```
- **Run persistent dual-stack libp2p Relay v2 + Kademlia Hub (defaults to port `41017`, DB at `~/.local/share/subverse/relay_hub.db`):**
  ```bash
  ./scripts/run_relay_hub.sh
  # Print a systemd user service unit for 24/7 operation across reboots:
  ./scripts/run_relay_hub.sh --print-systemd
  ```

---

## 2. Headless `subverse` CLI (`headless/`)

`headless/src/main.rs` compiles to the general-purpose `subverse` binary. It boots a persistent `SubverseNode` with `subverse_core` workspace axioms and optional `subverse_connectors` registered, then executes arbitrary `kcats` programs or keeps P2P replication running as a daemon.

### CLI Flags
```text
subverse [OPTIONS] [SCRIPT]
```

| Flag | Value | Description |
| --- | --- | --- |
| `--data-dir` | `<PATH>` | Directory for `subverse.db`, `keystore.json`, `subverse.lock`, and `blobs/` |
| `--schemas-dir` | `<PATH>` | Directory containing `graph_node` core JSON schemas |
| `--cache-dir` | `<PATH>` | Directory containing compiled `kcats` stdlib cache |
| `--name` | `<NAME>` | Human-readable device name published in local identity metadata |
| `--listen` | `<MULTIADDR>` | `libp2p` listen multiaddr (repeatable, e.g. `/ip4/0.0.0.0/tcp/0`) |
| `--relay` | `<MULTIADDR>` | `libp2p` circuit relay multiaddr (repeatable) |
| `--no-default-relay` | — | Disable any default relays configured via `SUBVERSE_DEFAULT_RELAYS` (Subverse ships with no hardcoded default relay; bootstrap occurs via inviter seed nodes or `--relay` / `SUBVERSE_DEFAULT_RELAYS`) |
| `--no-mdns` | — | Disable local mDNS peer discovery |
| `--relay-server` | — | Run as a dedicated `libp2p` circuit relay v2 + Kademlia DHT server (lets a single headless node serve as both backup service and relay hub) |
| `--daemon` | — | Stay alive after startup `-p`/`-f`/invite printing until `SIGINT` or `SIGTERM` |
| `--print-invite` | — | Print `Root Address`, `Peer ID`, `Listen` addrs, and `QR Invite` payload (writes to `stderr` when paired with `-p`, `-f`, `-i`, or piped stdin so `stdout` stays clean EDN) |
| `--auto-accept-invites` | — | Automatically confirm scanned QR introductions and incoming peer introductions |
| `-p`, `--program` | `<CODE>` | Evaluate inline `kcats` program and print stack items |
| `-f`, `--file` | `<PATH>` | Evaluate a `.kcats` script file and print stack items (same as positional `[SCRIPT]`) |
| `-r`, `--repl` | — | Start interactive line-oriented REPL (`subverse> `) |
| `-i`, `--interactive` | — | Length-prefixed framing mode (`<len>\n<utf8>`) compatible with `kcats -i` |

### Environment Variables

| Variable | Default / Effect |
| --- | --- |
| `SUBVERSE_DATA_DIR` | Fallback `--data-dir` (before OS local data dir `org.skyrod.subverse` and `.subverse`) |
| `SUBVERSE_SCHEMAS_DIR` / `SUBVERSE_SCHEMAS` | Override schema JSON directory lookup |
| `KCATS_CACHE` | Override compiled `kcats` stdlib cache directory (`~/.local/share/kcats/cache`) |
| `SUBVERSE_DEVICE_NAME` | Fallback device name (`<hostname> (Headless)`) |
| `SUBVERSE_NO_DEFAULT_RELAY` | Disable `SUBVERSE_DEFAULT_RELAYS` dialing inside `subverse_core` when set |
| `SUBVERSE_DEFAULT_RELAYS` | Comma-separated bootstrap relay multiaddrs (empty by default; TODO: firm up inviter-seed bootstrapping) |
| `SUBVERSE_NO_SPAWN` | Prevent `book-open` / `[📖 Open]` from launching the OS external viewer (still exports and returns the file path) |

### Data Directory & Process Locking
On startup, `subverse` opens `<data_dir>/subverse.lock` with a non-blocking exclusive `flock(LOCK_EX | LOCK_NB)`. A second concurrent process pointing at the same `--data-dir` fails immediately with exit code `1`:
```text
Another subverse process is already running on /tmp/pub (/tmp/pub/subverse.lock is locked)
```
Keys are stored in `<data_dir>/keystore.json` with `0600` permissions on Unix and automatically reused across restarts.

### CLI Examples

#### One-shot `-p` evaluation
```bash
subverse --data-dir /tmp/subverse_demo --no-mdns --no-default-relay -p '1 2 +'
```
Output:
```text
3
```

Check persisted identity & address:
```bash
subverse --data-dir /tmp/subverse_demo -p 'identity graph-query first [i] 🔍 [address display_name] [pair] 🤹 •🗑️'
```
Output (example):
```text
["<ROOT_ADDRESS>" "blinky (Headless)"]
```

#### Stdin / File Script Execution
```bash
printf '10 20 +' | subverse --data-dir /tmp/subverse_demo --no-mdns --no-default-relay
# Output: 30

subverse --data-dir /tmp/subverse_demo script.kcats
```

#### Length-Prefixed Interactive Mode (`-i`)
Each request and response uses `<byte_length>\n<utf8_payload>`:
```bash
python3 -c '
import subprocess
p = subprocess.Popen(
    ["subverse", "--data-dir", "/tmp/subverse_demo", "--no-mdns", "--no-default-relay", "-i"],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE
)
req = b"\"hello\" 📏"
p.stdin.write(f"{len(req)}\n".encode() + req)
p.stdin.flush()
n = int(p.stdout.readline().decode().strip())
print("Reply:", p.stdout.read(n).decode())
p.stdin.close(); p.wait()
'
```
Output:
```text
Reply: 5
```

#### Persistent Bot / Publisher Daemon
```bash
subverse \
  --data-dir ~/.local/share/subverse_pub \
  --name "My Publisher" \
  --listen /ip4/0.0.0.0/tcp/0 \
  --listen /ip6/::/tcp/0 \
  --print-invite \
  --auto-accept-invites \
  --daemon \
  -f /path/to/startup.kcats
```
> **Timing note (`sleep`)**: `kcats`'s `sleep` word expects **milliseconds**, not seconds (e.g., `2500 sleep` waits 2.5 seconds; `25 sleep` is 25 ms). Always wrap headless test commands in `timeout`.

---

## 3. Subverse `kcats` Workspace & `BlobStore` Words

All stacks below follow `kcats` ToS-first `[spec [[in1 in2 ...] [out1 ...]]]` ordering (`in1` is Top-of-Stack). Full definitions live in [subverse.kcats](subverse_core/src/subverse.kcats) and [lib.rs](subverse_core/src/lib.rs).

### Workspace, Identity, Stream & Weave Words

| Word | Stack Effect | Description |
| --- | --- | --- |
| `local-peer` | `( -- peer )` | Returns this node's active `libp2p` `Peer` association |
| `peers` | `( -- list )` | Lists connected `PeerId` strings |
| `identity` / `identities` | `( -- list )` | Queries own or trusted `SubverseIdentity` nodes |
| `contacts` / `photos` / `schemas` | `( -- list )` | Queries trusted `Person`, `Image`, or `NodeType` records |
| `trusted` | `( -- list )` | Pushes `[trusted-scope ...]` constraint for `graph-query` |
| `ensure-stream` | `( spec -- pipe )` | Idempotently opens/resumes a keyed stream (`role` string or `[[key ...] [encrypted ...] [batch-size ...] [skip-unchanged ...] [share ✅] [title "..."]]`) |
| `public-stream` | `( -- pipe )` | Opens/resumes this device's unencrypted public profile stream and publishes its slot key to DHT |
| `new-stream` | `( meta -- pipe )` | Opens an append-only stream with `meta` string or `[type StreamMeta]` item #1 |
| `stream-cap` | `( stream -- assoc )` | Extracts a shareable `[type Stream]` read capability from a pipe or stream ID (strips `[secret]`, and strips `[key]` if unencrypted) |
| `follow` | `( target -- assoc )` | Follows a root address (or `[type Stream]` capability), records trust, and syncs root & public profile streams |
| `weaves-db` | `( -- list )` | Lists persisted `[type Weave]` specs from trusted streams |
| `new-weave` | `( spec -- wid )` | Registers and launches a live `[type Weave]` worker |
| `view-stream` | `( pipe -- wid )` | Creates a live Weave displaying non-metadata items from a stream/pipe |
| `send-to` | `( payload target -- )` | Sends payload to a target weave ID/title or group room |
| `weave-items` | `( wid -- list )` | Returns display items currently emitted by a running weave |
| `weave-pipe` | `( wid -- pipe )` | Returns the interactive `local-input` pipe for a weave |
| `book-open` (`open-book`, `open-external`) | `( target -- path )` | Syncs the CAS `Blob` for a `Book`/`File`/`Blob` or node ID, hardlinks/exports a read-only file, opens the OS viewer (unless `SUBVERSE_NO_SPAWN` is set), and returns its path |
| `bg` / `jobs` / `stop` | `( item name -- )` / `( -- list )` / `( name -- bool )` | Launches, inspects, and stops background `kcats` tasks |
| `notify-when` / `reset-notify` / `notify-policy` | `( prog wid -- bool )` / ... | Configures per-weave `kcats` notification predicates |

### `BlobStore` & Diff/Materialization Words (`kcats`)
- **Blobs**:
  - `blob-put` `( opts source -- blob )`: chunks bytes or a file path into CAS (`[encrypted 🔳]` for public blobs, `[chunk_size 65536]` or `262144`)
  - `blob-info` `( blob -- status )`: returns `present_chunks`, `chunk_count`, `complete`, `has_key`
  - `blob-share` `( blob peer -- bool )`: announces `merkle_root` on Kademlia DHT
  - `blob-sync` `( blob peer -- status )` / `blob-get` `( blob peer -- bytes )`: downloads and RFC-6962-verifies all chunks
  - `blob-slice` `( len offset blob peer -- bytes )`: range-verified partial read (fetches only overlapping chunks)
  - `blob-file` `( blob peer -- path )`: syncs & exports read-only file path (zero-copy hardlink when unencrypted)
- **Diffs / Materialization** (`src/kcats/stdlib/generators.kcats`): `diff-assoc`, `diff-step`, `diff-stream`, `materialize-step`.

### Sandboxed `[type Weave]` Execution & On-Demand Citation Navigation
Published/shared `[type Weave]` records remain inert data until explicitly launched by `new-weave` (or **`[▶ Run Weave]`** in Desktop). Once launched, their `program` evaluates under `weave_dict` ([lib.rs](subverse_core/src/lib.rs)), which permits read queries (`graph-query`, `cypher`, `graph-fts`), `graph-watch`, `stream-sync`/`stream-follow` on shard handles, `blob-slice`/`blob-get`/`blob-sync`, and `local-peer`, while stripping `file-in`, `file-out`, `socket`, `book-open`, `my-dh`, `vault`, `dht-put`/`dht-get`, `graph-node`/`cypher-write`, `new-weave`, and `follow`.

A `[type Weave]` spec may also declare `[citation-prefix "<prefix>"]` (for example `[citation-prefix "wiki:"]` on `wikipedia-weave`):
- When a user clicks an internal `subverse:<prefix>...` link (such as `subverse:wiki:Rust_%28programming_language%29#syntax`) in the Desktop `Document` reader and the target node is not yet cached locally, `subverse_core` normalizes the target ID and forwards it to the running Weave matching `[citation-prefix]`.
- If the link target does not exist, the Weave emits `[type CitationNotFound]` (`SessionInner.citation_misses`), letting the reader fail fast on repeated clicks without re-querying.
- Clicking links pushes the previous document onto the reader's history stack (navigable via **`← Back`** in the reader header), and optional `#anchor` fragments scroll to the matching heading.

---

## 4. Republishing & Consuming External Datasets (`connectors/`)

`connectors/src/connectors.kcats` combines bounded streaming Rust reader pipes (`wikidata-records`, `gutenberg-records`) and parallel dump preparation (`wikipedia-prepare`, `wikipedia-cleanup`) with pure-`kcats` 4-worker parallel shard ingestion (`ingest-dataset-records`), catalog sealing (`seal-dataset-catalog`), warm resumption (`serve-dataset`), and self-contained interactive `[type Weave]` definitions (`wikipedia-weave`, `wikidata-weave`, `gutenberg-weave`). Publishers do **not** run any special connector service; consumers do **not** even need `connectors/` compiled in.

### Publishing English Wikipedia (`publish-wikipedia`)
`publish-wikipedia` indexes a full MediaWiki multistream XML dump into a hybrid substream + content-addressed CAS pack layout so clients can search, resolve `#REDIRECT`s (up to 4 hops), and read clean CommonMark articles on demand without syncing the entire dataset:
- **Title metadata substreams (`wikipedia:title_0..255`):** `256` unencrypted shard streams hold compact ~85-byte descriptor nodes (`~91.6k` total for `enwiki-20261101`):
  - `WikiExactBucket` across `65,536` SHA-256 normalized-title buckets mapping exact titles (`{"o", "l", "p", "t", "s", "m"}`) and redirects (`{"r"}`) to pack offsets or target titles.
  - `WikiSearchPrefix` holding top-`250` ranked postings per 1..3-character title token prefix (`{"t", "k", "o", "l", "p", "s", "m"}`).
- **Catalog (`wikipedia:catalog`):** opened via `ensure-catalog-stream`, storing `DatasetShard` handles, `WikiBlobPack` refs, and `WikiDatasetMeta`.
- **CAS blob packs (`.mdpack` & `.idxpack`):** rolling `<= 256 MiB` UTF-8 CommonMark packs (`136` packs for `enwiki-20261101`) and JSON index tables stored via `blob-put` (`[encrypted 🔳] [chunk-size 65536]`) and announced via `blob-share`; clients read byte ranges via verified `blob-slice`.
- **Words & Weave (`connectors.kcats`):** `publish-wikipedia`, `serve-dataset` (idempotently resumes all `DatasetShard` streams, re-announces `WikiBlobPack` CAS blobs, and returns the `ensure-catalog-stream` read capability in ~3 seconds without re-parsing the dump), `wikipedia-prepare`, `wikipedia-cleanup`, `ensure-catalog-stream`, and `wikipedia-weave` (sets `[citation-prefix "wiki:"]`).

Options association accepted by `publish-wikipedia` / `wikipedia-prepare` (a plain path string is shorthand for `[[path "<dump>"]]`):
- `[path "<dump>"]` (**required**; alias `dump-path` / `dump_path`): MediaWiki XML dump (`.xml.bz2`, `.xml.gz`, or `.xml`). Automatically detects a sibling `*-pages-articles-multistream-index.txt.bz2` (or `.txt`) to decompress and convert `.bz2` streams in parallel across threads.
- `[index-path "<txt.bz2>"]` (optional; alias `index_path`): explicit multistream index path overriding auto-detection.
- `[work-dir "<dir>"]` (optional; alias `work_dir`): temporary spill/pack build directory (defaults to `<dump_dir>/subverse_wiki_work_<pid>_<ts>`, removed automatically by `wikipedia-cleanup` after `blob-put`).
- `[title-shards N]` (default `256`), `[exact-buckets N]` (default `65536`), `[pack-max-bytes N]` (default `268435456` / 256 MiB), `[max-prefix-results N]` (default `250`), `[threads N]` (default CPU count clamped `1..48` for config default, `1..64` explicit), `[limit N]` (optional page cap for smoke tests), `[rebuild ✅]` (forces cold `wikipedia-prepare` instead of `serve-dataset` warm resume), plus optional Weave overrides `[id "..."]`, `[title "..."]`, `[icon "..."]`.

#### Production Server Ingestion & Systemd Service
Because `256` active shard streams + storage handles exceed Linux's default `1024` open-file limit, raise `ulimit -n` to `8192` (`LimitNOFILE=8192`) during ingest and service operation.

One-shot initial ingestion of `$HOME/datasets/wikipedia/enwiki-20261101-pages-articles-multistream.xml.bz2` (+ sibling `-index.txt.bz2`):
```bash
ulimit -n 8192
~/workspace/subverse/headless/target/release/subverse \
  --data-dir ~/.local/share/subverse-wikipedia \
  --schemas-dir ~/workspace/subverse/android/app/src/main/assets/schemas \
  --name "Subverse Starter Content" \
  --listen /ip4/0.0.0.0/tcp/0 \
  --listen /ip6/::/tcp/0 \
  --print-invite \
  -p '2500 sleep "/path/to/datasets/wikipedia/enwiki-20261101-pages-articles-multistream.xml.bz2" publish-wikipedia [id] 🔍'
```
Once complete (~9.5 minutes for `7,255,345` articles and `12,097,294` redirects; `34 GiB` in `~/.local/share/subverse-wikipedia`), run persistently via `~/.config/systemd/user/subverse-wikipedia.service`:
```ini
[Unit]
Description=Subverse English Wikipedia Publisher (256 Title Substreams + CAS Blob Packs)
After=network-online.target subverse-relay.service

[Service]
Type=simple
LimitNOFILE=8192
ExecStart=%h/workspace/subverse/headless/target/release/subverse --data-dir %h/.local/share/subverse-wikipedia --schemas-dir %h/workspace/subverse/android/app/src/main/assets/schemas --name "Subverse Starter Content" --listen /ip4/0.0.0.0/tcp/0 --listen /ip6/::/tcp/0 --print-invite --daemon -p '2500 sleep "%h/datasets/wikipedia/enwiki-20261101-pages-articles-multistream.xml.bz2" publish-wikipedia 🗑️ "WIKIPEDIA_READY"'
Restart=always
RestartSec=5

[Install]
WantedBy=default.target
```
On restart, `publish-wikipedia` detects the sealed `DatasetShard` and `WikiDatasetMeta` entries, invokes `serve-dataset`, and prints `"WIKIPEDIA_READY"` in ~3 seconds.

### Publishing Wikidata (`publish-wikidata`)
Options association accepted by `publish-wikidata` (and `wikidata-records`):
- `[path "<dump>"]` (**required**): `.json.bz2` (multi-stream supported via `MultiBzDecoder`), `.json.gz`, or `.json` Wikidata entity dump (filters to items with an `enwiki` sitelink and emits `Q`-buckets + `EntityIndex` 2-char SHA-256 prefix shards).
- `[abstracts-path "<xml.gz>"]` (optional): English Wikipedia `enwiki-*-abstract.xml.gz` leads attached as `abstract_text`.
- `[entity-buckets N]` (optional, default `1024`) and `[prefix-shards N]` (optional, default `256`).
- `[limit N]` (optional, max entities in `wikidata-records` / `gutenberg-records`), plus optional weave overrides `[id "..."]`, `[title "..."]`, `[icon "..."]`.

### Publishing Project Gutenberg (`publish-gutenberg`)
Options association accepted by `publish-gutenberg` (and `gutenberg-records`):
- `[path "<rdf>"]` (**required**): path to `rdf-files.tar.bz2` or an extracted RDF directory.
- `[epubs-dir "<dir>"]` (optional): local EPUB mirror directory. `resolve_epub_path` searches `<dir>/pg{id}.epub`, `<dir>/{id}/pg{id}.epub`, `<dir>/cache/epub/{id}/pg{id}.epub`, `<dir>/1/3/4/1342/pg1342.epub` (nested Gutenberg digit tree for multi-digit IDs), and `-images.epub` variants, chunking matching EPUBs via `blob-put` (`262144` bytes, `[encrypted 🔳]`), `has_blob` edges, and `blob-share`.
- `[book-buckets N]` (optional, default `64`) and `[prefix-shards N]` (optional, default `64`).

All publisher streams use `[batch-size 256] [skip-unchanged ✅]`, so re-running `publish-wikidata` or `publish-gutenberg` on the same dump skips unchanged records without duplicating chunks.

### Live Flight Status Proxy & Map Track Sub-Streams (`publish-flight-service`)
`connectors/src/flights.rs` and `connectors/src/connectors.kcats` run a live, zero-cost flight status proxy on a dedicated **`✈️ Flight Status`** persona inside any headless `subverse` daemon (such as the Starter Content / Wikipedia publisher):

- **Data sources (zero credit card required)**:
  - **AirLabs Free Tier (`AIRLABS_API_KEY`)**: optional free key (`1,000 req/mo`, no credit card) providing departure/arrival gates, terminals, baggage claim, scheduled vs. estimated times, delays, status, and aircraft Mode-S `hex`.
  - **Hard local monthly quota cap (`FLIGHT_AIRLABS_MONTHLY_CAP`, default `900`)**: persisted in `state-path` (`flights_state.json`) across restarts, auto-resetting each UTC month and slowing polling automatically at `>= 80%` usage.
  - **Free keyless ADS-B (`adsb.lol` primary + OpenSky fallback) + `adsbdb.com` route metadata**: works out of the box with zero API key—immediately resolves airline and origin/destination airports (`GRU → ATL`) for an instant materialized card, tracks live airborne telemetry (`lat`, `lon`, `altitude_ft`, `ground_speed_kt`, `heading_deg`, `vertical_rate_fpm`, `on_ground?`) at zero quota during cruise, and calculates live Haversine remaining distance, `%` progress, and ETA!
- **Per-flight streams & map `Location` sub-stream**:
  - `flights:catalog`: public catalog of `FlightCatalogEntry` records mapping `(flight_iata, flight_date)` to both stream capabilities.
  - `flight:<CODE>:<YYYY-MM-DD>`: public status stream storing materialized `FlightState` snapshots, diffed `FlightEvent` transitions, and a `has_track` edge pointing to the track sub-stream.
  - `flight:<CODE>:<YYYY-MM-DD>:track`: dedicated map **Location sub-stream** of deduplicated `[type Location]` trackpoints (`lat`, `lon`, `altitude_ft`, `ground_speed_kt`, `heading_deg`, `hex`, `timestamp_ms`, `part_of`), referenced via `[track_stream <Stream>]` on `FlightState` and `FlightCatalogEntry` (plus the `has_track` graph edge) for future map widgets without cluttering chat bubbles.
- **Hybrid UX (materialized state + embedded flight map + timeline alerts)**:
  - Sends one concise in-place updating `[type FlightStatus]` card (`[replace ✅] [replace_key "flight:<CODE>:<DATE>"]`) per flight showing current status/airline/aircraft, an embedded interactive `[type Map]` component (`🛫` origin airport, `🛬` destination airport, rotated `✈️` live aircraft marker, ADS-B flown track polyline, great-circle remaining route arc, and automatic `[tile_publisher]` wiring when co-hosted with `publish-map-service`), a native `ProgressBar` while airborne, chronological `from` and `to` legs, and last `updated` UTC time.
  - Appends `[notify ✅]` timeline alerts only on meaningful changes (gate/terminal assignment or change, delay `>= 10m`, ETA shift `>= 10m`, boarding, takeoff, landing, baggage claim, cancellation).
- **Commands (plain text or `module_flight_status_v1` chips)**:
  - Plain DM text: `UA123`, `UA123 2026-12-31`, `untrack UA123`, `list`, `refresh`, `quota`, `help`.
  - Counterparty `KcatsModule` words: `track`, `untrack`, `my-flights`, `refresh-flights`, `flight-quota`, `flight-help`.
  - Also publishes a read-only **`✈️ Flight Tracker`** (`weave_flights`) custom `[type Weave]` to `[[role "public"]]`.
- **Launching on a headless publisher daemon**:
  ```kcats
  [[persona-name "Flight Status"]
   [state-path "/path/to/data/flights_state.json"]
   [monthly-cap 900]] association publish-flight-service
  ```
  Run the daemon with `--auto-accept-invites --print-invite --daemon`; when `publish-flight-service` activates the dedicated `Flight Status` persona, `headless` automatically re-arms and prints the `Flight Status` persona's `Root Address` and `QR Invite` banner. Single-shot CLI/REPL checks also work via `"UA123" flight-poll-once`.

### Publisher Script Example (`publish.kcats`)
```kcats
;; Wait 2.5s so relay reservation & peer mesh stabilize before DHT announcements
2500 sleep
[[path "/data/wikidata-latest-all.json.bz2"]
 [abstracts-path "/data/enwiki-latest-abstract.xml.gz"]
 [entity-buckets 1024]
 [prefix-shards 256]] publish-wikidata 🗑️
[[path "/data/rdf-files.tar.bz2"]
 [epubs-dir "/data/gutenberg_epubs"]
 [book-buckets 64]
 [prefix-shards 64]] publish-gutenberg 🗑️
1500 sleep
local-peer peer-peers 📏 string "SERVER_PUBLISH_READY peers=" 🔀 🔗
```
Run as a continuous daemon:
```bash
subverse \
  --data-dir ~/.local/share/subverse_pub \
  --name "Dataset Publisher" \
  --listen /ip4/0.0.0.0/tcp/0 \
  --listen /ip6/::/tcp/0 \
  --print-invite \
  --daemon \
  -f publish.kcats
```
Expected stdout/stderr output:
```text
Root Address: <PUBLISHER_ROOT_ADDRESS>
Peer ID: <PEER_ID>
Listen: ...
"SERVER_PUBLISH_READY peers=4"
```
Record `<PUBLISHER_ROOT_ADDRESS>` for consumers.

### Consuming Datasets

#### A. Desktop UI Workflow
1. Launch Desktop: `./scripts/run_desktop.sh`.
2. In the workspace evaluator, run `"<PUBLISHER_ROOT_ADDRESS>" follow`.
3. Inspect the synced Weaves card list (`weaves-db`):
   - Cards carrying an inert `[type Weave]` display **`[▶ Run Weave]`** (`UiAction::RunWeaveHandle`). Clicking it validates and launches the Weave under `weave_dict`, switching the button to **`[Open Weave]`** (`UiAction::OpenRunningWeave`).
   - Open the Wikidata or Project Gutenberg Weave and enter a query (e.g., `"Douglas Adams"`, `"Q170583"`, or `"Pride and Prejudice"`). The Weave syncs **only** the single matched prefix/bucket shard on demand.
   - Any card backed by a `Blob` or `Book` attachment renders **`[📖 Open]`** (`UiAction::OpenExternalHandle`), which runs `book-open` to download verified chunks, export a read-only hardlink under `<data_dir>/blobs/exports/`, and open the OS viewer.

#### B. Headless CLI Consumer Workflow (`consume.kcats`)
```kcats
2500 sleep
"<PUBLISHER_ROOT_ADDRESS>" follow 🗑️
1500 sleep
weaves-db [new-weave] 🚜 ▶️ 🗑️
1000 sleep
"weave_wikidata" "Douglas Adams" send-to
"weave_wikidata" "Q170583" send-to
"weave_gutenberg" "Pride and Prejudice" send-to
10000 sleep
"weave_wikidata" weave-items
local-peer "weave_gutenberg" weave-items first 300000 4096 blob-slice 📏
"weave_gutenberg" weave-items first book-open
```
Run locally:
```bash
SUBVERSE_NO_SPAWN=1 timeout 60s ./headless/target/debug/subverse \
  --data-dir /tmp/subverse_consumer \
  -f consume.kcats
```
Expected stack output (ToS first):
```text
"/tmp/subverse_consumer/blobs/exports/<hash>.epub" 4096 [[[abstract_text "Douglas Noel Adams was an English author..."] ... [id "wikidata:Q42"] [name "Douglas Adams"] ...] [[description "1813 novel by Jane Austen"] [gutenberg_ebook_id "1342"] [id "wikidata:Q170583"] ... [same_entity_as ["pg:ebook:1342"]] ...]]
```
Notice unqueried Wikidata buckets (e.g. `Q4361`) stay unsynced (`0` rows in `subverse.db`), and `blob-slice` downloads only the single 256 KiB Merkle chunk covering offset `300000..304096` before `book-open` fetches the remaining chunks and exports the verified EPUB.

---

## 5. Helper Scripts & Server Deployment

### Local Scripts (`scripts/`)
- [`scripts/run_desktop.sh`](scripts/run_desktop.sh): exports `/home/v/.rustup` + `/home/v/.cargo/bin` if present and runs `cargo run "$@"` in `desktop/` (supports `--build-only`).
- [`scripts/run_relay_hub.sh`](scripts/run_relay_hub.sh): starts a local `kcats` libp2p Relay v2 + Kademlia server on port `41017` (`SUBVERSE_RELAY_PORT`, `SUBVERSE_HUB_DB`) and auto-configures `adb reverse tcp:41017` for USB-connected Android devices.
- [`scripts/sync_android.sh`](scripts/sync_android.sh): builds Kotlin UniFFI bindings, Android native libraries, `kcats` stdlib cache, and JSON schemas into `android/app`, and assembles `android/app/build/outputs/apk/debug/app-debug.apk` by default (use `-i`/`--install` to also install via Gradle, or `--no-apk` to skip Gradle).

### Deploying to a Remote Relay / Publisher Host
Ensure sibling checkouts of `kcats`, `graph_node`, and `subverse` exist on the server, build release binaries (`cargo build --release` in `kcats` and `cargo build --release --manifest-path headless/Cargo.toml` in `subverse`), sync `graph_node/schemas/` into `android/app/src/main/assets/schemas/`, and run `subverse-relay.service` (see `./scripts/run_relay_hub.sh --print-systemd`).

---

## 6. Rich Media, Threading & Arbitrary MIME File Attachments (Desktop & Android)

Both the Desktop (`desktop/`) and Android (`android/`) clients share the same `subverse_core` domain logic (`SubverseNode`) and `UiTree` (`UiKind`) schema.

### Rich Input Types & Threading
- **Voice Notes (`🎙️ Voice Note` / `UiKind::Audio`)**: Records 16 kHz mono PCM, encodes to FLAC in `subverse_core`, generates a 48-bar amplitude waveform, stores the encrypted audio stream, and pushes the `Audio` capability onto your Stack (`ToS`). Playback supports waveform click/drag scrubbing and sticky `1×` / `1.5×` / `2×` pitch-preserving speed (`PlaybackParams` on Android, `rodio`/resampling on Desktop). Android prompts for `RECORD_AUDIO` when tapping Record.
- **Markdown Documents (`📝 New Doc` / `UiKind::Document`)**: Compose Markdown documents with formatting toolbar shortcuts, Stack item snippet insertion (`[[doc ...]]` / citations / media refs), and live Markdown preview. Opening a card launches the full Document Reader with clickable `subverse:...` citations, `#anchor` scrolling, and `← Back` navigation history.
- **Images (`🖼️ Image` / `UiKind::Image`)**: In-app file picker (or Android `ACTION_SEND` `image/*`) scales oversized images if needed, stores encrypted image blobs in `subverse.db`, and opens an interactive pinch/pan lightbox when tapped.
- **Composite Multimedia Messages on the Stack (Ad-Hoc `Assoc` & Mixed `List`)**: Combine images, voice notes, files, and text into a single message on the Stack using pure `kcats` primitives—either by dropping items onto a `List` (`🔳`) via `📮` (`[<Image> "Why does this overlap?"]` or `"Why does this overlap?" pair`), or as an ad-hoc association (`[[text "Why does this overlap?"] [image 1️⃣]] 🎒` or `[[before 2️⃣] [after 1️⃣] [question "Compare layouts"]] 🎒`). Headerless ad-hoc associations and mixed lists render nested media full-width alongside full multi-line prose without fallback `"Record"`/`"Association"` titles, and drag/send as a single message into any weave (including Antigravity and Assistant).
- **Cross-Stream Threading (`responds_to` & `cites`)**: Any `Message`, `Document`, `Audio`, `Image`, `AssociationCard`, or `FileAttachment` with an ID can be targeted via **`↩ Respond`** (replying in the current weave or into a `StreamIn` pipe on the Stack) and inspected via **`💬 <N>`** / **`🔗 <N>`** in the Relations modal. All relationship & target resolution lives centrally in `subverse_core`.

### Arbitrary MIME File Attachments (`UiKind::FileAttachment`)

#### Attaching Files
- **Desktop**: Click **`📎 File`** in the Stack dock header (or empty inspector), click **`📎`** in an active weave input dock, or drag and drop any file onto the Subverse window (`zenity` file chooser or `FileDropped`).
- **Android**: Tap **`📎`** / **`📎 File`** in the Stack dock (`ACTION_OPEN_DOCUMENT` `*/*`) or use the Android system Share Sheet (`ACTION_SEND` / `ACTION_SEND_MULTIPLE` `*/*`) to share spreadsheets, PDFs, archives, or other files straight onto the Subverse Stack.

#### Smart Ingest Routing
When importing a file from Desktop (`ingest_file_from_path`) or Android (`SubverseRuntime.ingestArbitraryUri`) or calling `SubverseNode::ingest_file_attachment`:
1. **Decodable raster images** (`.png`, `.jpg`, `.jpeg`, `.webp`, `.gif`, `.bmp` — excluding SVG) route through `ingest_shared_image` as `UiKind::Image` so thumbnails and the lightbox work identically to adding an image directly.
2. **Markdown files (strict rule)**: Only files whose filename ends with `.md` (case-insensitive) **and** whose payload is valid UTF-8 with no NUL bytes (`!bytes.contains(&0)`) import as `UiKind::Document`. Binary `.md` files and `.txt` files containing Markdown syntax (such as `# Heading`) are **not** guessed as Markdown and stay generic `File` attachments.
3. **All other MIME types** (for example `.ods`, `.xlsx`, `.csv`, `.pdf`, `.zip`, `.svg`, `.blend`) are chunked and encrypted in CAS `BlobStore` (`256 KiB` chunks via `SubverseNode::ingest_file_attachment`), announced on Kademlia DHT (`blob-share`), appended to the local `media` index pipe if provisioned, and pushed onto `ToS` as a `[type File]` association (`UiKind::FileAttachment`).

#### Stack-Only `Open` and `Save Copy` (`export_file_attachment`)
- **Feed View Restriction**: Inside weave feeds, `FileAttachment` cards intentionally hide `Open` and `Save Copy` actions and display **`Push to Stack (+) to open or save`**.
- **Stack Actions**: Tap **`+`** to push a file onto your Stack, then select it in the Stack Inspector (Desktop) or expanded Stack Canvas (Android):
  - **`📂 Open`**: Runs `export_file_attachment(handle, true)` — pulls any missing encrypted CAS chunks over P2P (`blob-file`), decrypts them, stages a read-only (`0444`) copy under `<data_dir>/blobs/friendly_exports/<short_hash>/<filename>` (Desktop) or `cacheDir/shared_exports/<short_hash>/<filename>` served via `${applicationId}.fileprovider` (Android), and launches the system viewer (`xdg-open` / `open` / `cmd /C start` on Desktop unless `SUBVERSE_NO_SPAWN` is set; `Intent.ACTION_VIEW` with `FLAG_GRANT_READ_URI_PERMISSION` on Android).
  - **`💾 Save Copy` / `💾 Save`**: Runs `export_file_attachment(handle, false)` and writes a **writable** (`0644`) copy to the destination chosen via `zenity --save` (falling back to `~/Downloads/<filename>` with collision numbering on Desktop) or Storage Access Framework (`ACTION_CREATE_DOCUMENT`) on Android.
- **Spreadsheet Edit & Re-Attach Round-Trip** *(e.g. LibreOffice / Android Sheets)*:
  1. Push a received `.ods` / `.xlsx` attachment from a conversation to your Stack (`+`).
  2. Click **`💾 Save Copy`** (or open read-only and **Save As** a working file) so your spreadsheet app has a writable local copy.
  3. Edit and save the spreadsheet, then attach the new version with **`📎 File`** (or drag & drop / Share Sheet) and send it into your own stream/conversation.
- **Executable / Script Open Safety**:
  - Potentially executable files (`.exe`, `.msi`, `.sh`, `.bash`, `.ps1`, `.bat`, `.cmd`, `.desktop`, `.apk`, `.xapk`, `.jar`, `.dmg`, `.pkg`, `.deb`, `.rpm`, `.so`, `.dll`, `.js`, etc., and corresponding executable MIME types) are flagged `open_blocked = true`.
  - Direct **`📂 Open`** is replaced with **`⚠ Save only`** (`export_file_attachment(_, true)` refuses to launch them), while **`💾 Save Copy`** (`for_open = false`) stays enabled so you can still explicitly export a copy to disk.

---

## 7. Post-Quantum Cryptography, Multi-Identity Personas ("Worlds"), Scoped Weaves & Deniable Unmasking

Subverse uses an all-post-quantum / hybrid application cryptographic stack (zero `< 384`-bit elliptic curves) and supports multiple independent cryptographic identities ("personas" / "worlds") backed up by a single 12-word (or 24-word) BIP-39 recovery phrase, while keeping one unified local SQLite `subverse.db` (`graph_store`) and a single Global `kcats` Stack.

### Cryptographic Stack, Key Hierarchy, Vault Sync & Lazy Anonymous Personas
- **Cold Root Key (`root_address` — `SLH-DSA-SHA2-192s`)**: Every persona's permanent root identity is anchored by FIPS 205 stateless hash-based signatures (`SLH-DSA-SHA2-192s`, pure SHA-256, 48-byte public key, 32-byte `SHA-256(top_lock_edn)` 43-char `base64url` address — zero elliptic-curve and zero lattice assumptions in permanent identities). New identities mint a 12-word BIP-39 phrase by default, while restore, `upgrade-hop1`, and `revoke_device_with_mnemonic` accept **both 12-word and 24-word** phrases (`kind == "root"` streams also accept depth-0 cold root override signatures).
- **Hot Per-Device Working & Stream Keys (`ML-DSA-65`)**: Day-to-day stream signing uses non-exportable per-device FIPS 204 `ML-DSA-65` keys authorized via 1-hop (`Root → Device`) or N-hop (`Root → Authorizing Device → Paired Device`) `delegate-chain` locks. `StreamHead` signatures deduplicate static lock/key preimages via `[$preimage <32B>]` tokens (keeping signed heads `< 5 KB`), prune superseded historical `stream_heads.signature` blobs in SQLite, and coalesce rapid bursts with adaptive `50 ms / 256-item` sealing (`0 ms` immediate seal when idle).
- **Key Encapsulation, Sealed Grants & QR Handshakes (Hybrid `ML-KEM-1024 + P-384`)**: All encryption keys (`kem-key`, `ml-kem-1024-p384-v1`) combine FIPS 203 `ML-KEM-1024` with `P-384` ECDH (`1,617`-byte public keys & ciphertexts):
  - **Directional DM Capabilities (`DmSlotBeacon`)**: Replaces static NIKE with directional per-contact secrets (`dm_out_secret`, `dm_in_secret`, `intro_rv_token`) exchanged during QR handshake (`QrClaim`/`QrAck`) or lazily granted via KEM-sealed `DmSlotBeacon` streams (`sealed_grant` + `self_box`).
  - **Compact QR URIs (`subverse:intro2:` & `subverse:pair2:`)**: Embed 32-byte `SHA-256` public-key commitments (`97` binary bytes + dial hints) and exchange full PQ keys in the initial P2P `QrOffer` / `PairHello` round-trip.
  - **Disk-Wrapped Drawer (`drawer_wrap_key_v2`) & Isolated Personas**: Stores a 48-byte `[wrap_key || file_id]` in the OS keystore and AEAD-seals `<db_dir>/subverse_drawer_<file_id>.enc` on disk. Persona `0` derives deterministically from the cold seed (`derive_master_hierarchy`), while secondary named (`1..N`) and anonymous personas mint isolated random seeds, seal a `cold_recovery_box` to the cold recovery `ML-KEM-1024 + P-384` public key (zero shared `persona_drawer_secret` on hot devices), immediately zeroize `root_sk` after signing a 1-hop `delegate-chain`, and sync per-sibling KEM grants via `"personas"`.
- **Lazy Anonymous Roots**: Minting an anonymous persona (`🕶️ New Anonymous`, `🕶️ Fresh Anon Chat`, `🕶️ Fresh Anonymous` in `🤝 Introduce`, or `new-anon`) sets `root_published = false` (`stream_tree_size == 0`) with zero network or root-stream footprint until its first external action. When published, `root_assign` advertises only the Hybrid `ML-KEM-1024 + P-384` `DiffieHellmanKey` (`kem-key`)—never `display_name`, `public_profile_stream`, local label, or OS `device_name`.

### Unified `subverse.db` Confinement (`persona_streams` & Writer Guards)
- **Display-only weaves (`0` outputs) & local REPL (`eval_kcats`)**: Run with `TASK_PERSONA_ROOT = None` so you retain your unified brain view across all local circles (`graph-query`, `cypher`, `graph-fts`, `graph-activate`), while REPL stream writes remain gated by `TASK_WRITER_ROOT = Some(active_root_address)`.
- **External/output-capable weaves (`1+` outputs)**: Run strictly confined to `Some(owner_root)` across `graph-query`, `cypher`, `graph-fts`, `graph-activate`, `graph-watch`, anti-confused-deputy capability checks, and `TASK_WRITER_ROOT` writer guards so scripts owned by one identity cannot exfiltrate private streams belonging to your other personas.

### `kcats` REPL Words & Examples

| Word (Aliases) | Stack Spec | Behavior |
| :--- | :--- | :--- |
| `my-identities` (`personas`) | `[ -- list]` | Lists local persona associations (`type`, `index`, `address`, `label`, `display_name`, `glyph`, `bio`, `public_profile_stream`, `anonymous?`, `cold_derived?`, `published?`, `active?`, `linked_roots`). |
| `new-identity` (`new-persona`) | `[spec -- assoc]` | Mints, publishes, and activates a named persona from a label string, vCard string, or spec association (`[[name ...] [icon ...] [bio ...] [email ...] [phone ...] [org ...] [address ...] [vcard ...] [fields [...]] [shipping_address ...]]`) and seals any supplied profile fields. |
| `set-profile` (`update-profile`, `edit-profile`) | `[spec -- assoc]` | Updates and seals the active named persona's public profile stream (from a vCard string, display name string, or profile association; `email`/`phone`/`org`/`address` accept a string or list of strings, with `""` clearing that field kind; `shipping_address` stays in private encrypted Vault only). Rejected when acting as an anonymous persona. |
| `new-anon` | `[ -- assoc]` | Mints and activates a fresh lazy anonymous persona (`published?` starts `🔳`). |
| `act-as` | `[target -- assoc]` | Switches the active persona by root address or label while preserving the Global Stack. |
| `unmask-as` (`prove-identity`) | `[weave-id target-persona -- assoc]` | Initiates an automatic 1-RTT counterparty-scoped deniable Hybrid `ML-KEM-1024 + P-384` challenge-response identity-link proof (`IdentityLinkIntent` → `IdentityLinkChallenge` → `IdentityLinkProof`) tying the weave owner to `target-persona` (`same_actor_as`), returning `[[type IdentityLinkSent] [ok ✅] [current_address ...] [linked_address ...]]`. |
| `link-identity` | `[spec -- assoc]` | Signs a `same_actor_as` assertion from the active persona (`"<target_addr>"` or `[[target "<addr>"] [weave "..."] [role "persona"\|"proxy"] [label "..."] [primary "<addr>"]]`) via `node [personas link]`. |
| `unlink-identity` | `[spec -- assoc]` | Revokes the active persona's `same_actor_as` assertion to `<target_addr>` (`"<target_addr>"` or `[[target "<addr>"] [weave "..."]]`) via `node [personas unlink]`. |
| `resolve-identity` | `[target -- IdentityResolution]` | Explains how `<target_addr>` resolves to its canonical display identity from your local perspective, listing equivalence group members and verified `same_actor_as` proofs via `node [personas resolve]`. |
| `upgrade-hop1` | `[mnemonic-or-spec -- assoc]` | Power-user REPL action (`node [personas upgrade-hop1]`): upgrades a QR-paired multi-hop chained device key in place to a direct 1-hop root delegation using your 12-word or 24-word recovery phrase string (or `[[phrase "..."] [passphrase "..."]]`), making this device independent of the device that paired it without changing stream IDs. |
| `new-stream` | `[meta -- pipe]` | Opens an append-only stream signed under the active persona and grants it in `persona_streams`. |

Examples in the Desktop Workbench or headless `subverse -p`:

```kcats
[[name "Work"]
 [icon "💼"]
 [bio "Distributed systems"]
 [email "alice@work.example"]
 [phone "+1-555-0100"]
 [org "Acme"]] new-identity
my-identities 📏
```
Expected: `[type Persona]` with `[label "Work"]`, `[bio "Distributed systems"]`, `[public_profile_stream "..."]`, and `[active? ✅]` on ToS, then `2` after creating `"Work"`.

Update individual public profile fields later (unspecified fields like `phone` and `org` are preserved; pass `""` to clear a field kind):

```kcats
[[email "lead@work.example"] [bio "Principal engineer"]] set-profile
[[email ""]] update-profile
```
Expected: seals a compact delta `Snippet` onto the active named persona's per-device public profile stream (patching only changed fields like `email` / `bio` without rebroadcasting unchanged `PhoneNumber` / `Organization` sub-nodes) and materializes it into `view:<profile_stream>`, automatically tombstoning cleared sub-nodes (e.g. `EmailAddress`) without touching private Vault `shipping_address` unless `[shipping_address "..."]` is provided.

```kcats
"shared_note"
new-anon [address] 🔍 "Anon" act-as
```
Expected: creates lazy anonymous persona, switches active persona while keeping `"shared_note"` intact on the stack; attempting to write into another persona's stream or weave via `weave-pipe`, `send-to`, or `📮` fails with a write-block error until switching back.

```kcats
"peer:<peer_prefix>:as:<anon_prefix>" "Work" unmask-as
```
Expected: emits `[[type IdentityLinkSent] [ok ✅] [current_address ...] [linked_address ...]]` over the encrypted peer channel without mutating the weave's cryptographic owner.

### Desktop, Android & Apple GUI Workflows
- **Top-Right Acting-As Pill**: Displays the active persona's avatar and name (plus compact `🔗` badges for any personas you have unmasked inside the currently selected weave).
- **Identity Drawer / Persona Sheet (`Acting As:`)**: Lists your named personas plus the currently active anonymous persona (without cluttering the menu with hundreds of prior anonymous identities), alongside `+ New Persona`, `🕶️ New Anonymous` (`🕶️ New Anon`), `✏️ Edit Public Profile` (for named personas), and `Unmask / Link Persona in this Weave:` chips when viewing a writable weave.
- **Public Profile Modal (`+ New Persona` & `✏️ Edit Public Profile`)**: Clicking **`+ New Persona`** opens the same Public Profile Stream modal used during initial onboarding (emoji glyph, avatar photo chooser, `.vcf` vCard import, Display Name, Bio, and Phone/Email/Organization/Address fields with privacy-safe `Public` opt-in checkboxes). Clicking **`✏️ Edit Public Profile`** opens the modal pre-populated with the active named persona's current profile data.
- **Auto-Switch & Read-Only Write-Gating**: Clicking a weave in the sidebar automatically switches Acting-As to that weave's owner while keeping your Global Stack intact; manually switching Acting-As via the top-right drawer keeps the current weave open in read-only mode (`🔒 Read-only while acting as ... — owned by ...` with a one-click `Act as <owner>` button) and blocks text submission, `+ Push weave-pipe`, drag-and-drop, and `↑ Weave`.
- **Two-Step Anonymous Introductions**: To introduce yourself anonymously, first create/switch to an anonymous persona (`🕶️ New Anonymous` / `🕶️ New Anon`), then open **`🤝 Introduce`**.
- **REPL-Only Direct 1-Hop Delegation Upgrade (`upgrade-hop1`)**: Devices paired via QR from another device start with a 2-hop chained delegation (`Root → Authorizing Device → This Device`). To decouple this device so revoking the authorizing device later will not invalidate it, run `"word1 word2 ... word12" upgrade-hop1` (or a 24-word phrase, or `[[phrase "word1 ..."] [passphrase "..."]] upgrade-hop1`) in your Personal Workspace REPL.

---

## Materialized Views & Snippet Streams

Subverse supports **delta/snippet streams** that materialize into local `kind = 'view'` streams inside `graph_store` with automatic diffing and tombstoning:

- **Wire format**: Append `Snippet` nodes (`[[type "Snippet"] [target "<entity_id>"] [code "<kcats_patch>"]]`, or `[op "tombstone"]`) to a normal Merkle-verified stream `S_raw`.
- **Zero-guessing typed projection**: Every node carries `[type "<NodeType>"]`. Nested typed associations (or keyed maps / lists of typed associations) become child nodes + edges; `[ref "<target_id>"]` emits an edge without asserting or tombstoning the target; all other keys stay inline JSON properties.
- **O(1) per-entity materialization**: `S_view` (`view:<S_raw>`) acts as the backing `entity_id → typed_node` store. Only `target` (and owned `target/*` children) is hydrated, transformed in a step-limited `functional` sandbox, flattened, and atomically diffed into `S_view` (inheriting `S_raw`'s `_asserter` for 1:1 views).

### `kcats` Builtins

| Word | Stack Effect | Behavior |
| :--- | :--- | :--- |
| `graph-view-ensure` | `( view_id source_id_or_nil -- view_id )` | Registers/returns a local `kind = 'view'` stream, inheriting `_asserter` and `persona_streams` grants from `source_id` when provided. |
| `graph-view-apply` | `( view_id target_id typed_item_or_nil -- stats )` | Flattens a typed association tree (or `🔳` to tombstone `target` and `target/*`) and atomically diffs it into `view_id`. |
| `graph-view-step` | `( view_id snippet_assoc -- stats )` | Hydrates `target` from `view_id`, evaluates `code` in a step-limited `functional` sandbox, and atomically diffs the result into `view_id`. |

Example:
```kcats
"view:contacts" 🔳 graph-view-ensure 🗑️
"view:contacts" [[target "bob"] [code "[[type \"Person\"] [name \"Bob\"] [has_email [[work [[type \"EmailAddress\"] [address \"bob@old.com\"]]]]]]"]] graph-view-step
"view:contacts" [[target "bob"] [code "[has_email work address] \"bob@new.com\" assign"]] graph-view-step
"view:contacts" [[target "bob"] [code "[has_email work] unassign"]] graph-view-step
```
Expected: step 1 upserts `bob` + `bob/has_email/work` + edge; step 2 upserts only `bob/has_email/work` (1 write); step 3 tombstones `bob/has_email/work` and its edge cleanly.



---

## Subverse `kcats` API (`node` Capability Pipes & Composable Queries)

All external Subverse runtime state (streams, weaves, personas, contacts/follow, notifications, OS open) is exposed through a single self-describing capability association returned by `node` — zero imperative state-mutating axioms and zero synonym aliases.

### 1. Core Module (`subverse_core/src/subverse.kcats`)

- **`node`**: pushes a nested `association` of per-action `handoff` pipes (call anytime to inspect or look up a pipe):
  - `node [peer] 🔍` — libp2p peer handle for base `kcats` P2P words (`peer-peers`, `stream-sync`, `blob-share`, `blob-slice`)
  - `node [follow] 🔍` — follow a root address/identity or stream descriptor
  - `node [streams open] 🔍` — create a new stream (title/metadata), reopen a previously created stream (`id` or `StreamMeta` record), or open a keyed (`[key ...]`), public (`[role "public"]`), or built-in Vault role (`[role "tutorial"]`, `[role "media"]`, `[role "contacts"]`, etc.) stream
  - `node [streams roles] 🔍` — active persona's role stream IDs (including `tutorial_stream`)
  - `node [weaves list|new|send|input|task|items|pause|resume|hide|show|delete|room|batteries|enable-battery] 🔍`
  - `node [weaves jobs start|list|stop] 🔍`
  - `node [personas list|current|new|anon|act-as|profile|unmask|introduce|encryption-key|shared-secret|trust-scope|upgrade-hop1] 🔍` (`trust-scope` accepts `🔳` for the active persona or `"all"` for all local personas across attached device slots)
  - `node [notify policy|default] 🔍` — swap-semantic notification predicate pipes (`["party" []]` reads, `["party" [[["pizza"] keywords]]]` updates & returns previous policy, `["party" [🔳]]` resets to inherited/factory default)
  - `node [gc now|threshold|interval|space-pct] 🔍` — periodic half-life mark-and-sweep GC:
    - `node [gc now] 🔍 ✅ ask 📤 •🗑️`: triggers an immediate sweep for any truthy payload and returns a `GcStats` association (`nodes_expired`, `edges_expired`, `view_nodes_deleted`, `threshold`, `effective_threshold`, `db_bytes`, `free_disk_bytes`, `total_disk_bytes`, `details`; supports `[dry_run ✅]`); falsy `🔳` is a no-op returning `🔳`.
    - `node [gc threshold] 🔍`: swap pipe on base half-life multiplier (default `7`; send `[]` to inspect, `[10]` to set to `10`, `[inc]` to increment — always returns a copy of the previous value).
    - `node [gc interval] 🔍`: swap pipe on periodic background GC interval in seconds (default `3600`; `[0]` or `[🔳]` pauses background sweeps).
    - `node [gc space-pct] 🔍`: swap pipe on optional target disk-space budget percentage (`🔳` default = constant threshold; setting e.g. `[5]` smoothly lowers `effective_threshold` toward `1.0` as `db_bytes` approaches 5% of volume capacity).
  - `node [backup offer|accept|status|health|sync] 🔍`
  - `node [os open|contacts|calendar|status|add-native|timezone] 🔍` *(TODO: migrate OS/platform pipes such as external file open, power/battery status, and timezone into base `kcats`)*
    - `node [os timezone] 🔍 🔳 ask 📤 •🗑️`: returns the system's current local `TimeZone` association (`name`, `offset`, `offset_seconds`, `offset_minutes`, `local_iso`). Pass an integer `epoch_ms` (e.g. `node [os timezone] 🔍 1704114000000 ask 📤 •🗑️`) to evaluate the DST-accurate local offset, `local_iso`, and compact `display` at that instant. Also available read-only inside sandboxed weaves.
- **`ask`** `( pipe payload -- reply-pipe )`: pure `kcats` helper that sends `[[arg payload] [reply tx]]` into `pipe` and returns the `rx` promise/stream pipe.
  - Single-value actions send 1 item then close (`📤 •🗑️`).
  - Collection actions (`weaves/list`, `weaves/items`, `weaves/batteries`, `weaves/jobs/list`, `personas/list`) stream items then close so you can compose with `liberator`, `keep`, `each`, `collect`, or `pump`.
- **`pump`** `( src dst -- )` & **`unique-by`** `( [key-prog] -- [gen] )`: pure `kcats` pipe/generator combinators.
- **Composable DB Query Builders** (push `constraints returns` for `graph-query` or `graph-watch`):
  - `streams`, `weaves`, `photos`, `contacts`, `identity`, `identities`, `linked-identities`, `schemas`, `schema`, `responses`, `cited-by`
  - `trusted` `( constraints returns -- scoped-constraints returns )`: prepends the active persona's live `trusted-scope` onto any query pair.
- **Pure Data Transforms**: `stream-cap`, `item-ref`, `respond-to`, `cite`, `stream-view-spec`.

### 2. Default-Enabled REPL Convenience Module (`subverse_core/src/subverse_repl.kcats`)

Pure `kcats` shortcuts built strictly on `node` + `ask`:
- `stream` — create, reopen, or open keyed/public stream (`"Notes" stream`)
- `parcel` — create or open a shared, followed stream (`stream` + `stream-follow` with `[share ✅]` on `node [peer]`) from a title string, stream spec, existing stream pipe, or content object (wrapping content objects in a titled stream and appending them), leaving the writable stream pipe on the stack ready to append more items or drag directly into a conversation (`"Trip Photos" parcel`, or `<doc-or-note> parcel`)
- `weave` — polymorphic launcher accepting either a Weave spec assoc or a `Stream`/`Pipe` (`"Notes" stream 👥 weave`)
- `persona`, `act-as`, `set-profile`, `upgrade-hop1`, `follow`, `peers`

### Examples

```kcats
;; Create a shared, followed stream ready to drag directly into a conversation:
"Trip Photos" parcel

;; Or wrap an existing object (Note, Document, Image, etc.) into a titled shared stream:
[[type Note] [title "Field Note"] [text "Packaged!"]] association parcel

;; Create a stream, drop the handle, later discover & reopen it to append:
"Field Notes" stream [[type Note] [id "n1"] [text "First"]] association 📮 🗑️
streams graph-query [[s title] 🔍 "Field Notes" =] 🧲 ▶️ first [s] 🔍 stream
  [[type Note] [id "n2"] [text "Second"]] association 📮 🗑️

;; Composable DB queries (one-shot or live watch):
photos trusted graph-query
identities trusted graph-watch liberator [[i] 🔍] each [[id] 🔍] unique-by display pump

;; Stream live workspace weaves and filter:
node [weaves list] 🔍 🔳 ask [liberator [[running?] 🔍] keep collect] assemble
```


## Friend-to-Friend Blind Backups (`backup-offer` / `backup-accept`)

Subverse supports blind (ciphertext-only) stream backups with per-contact storage quotas and schema `half_life` decay eviction, defined in `graph_node/schemas/subverse_backup.json` (`BackupTarget`, `BackupOffer`, `BackupAcceptance`, `BackupStatus`).

### 1. Requester: Create a `BackupOffer` and send it to a friend in DM
```kcats
;; Refreshes your encrypted keyless `backup_manifest` stream (root, vault, role streams,
;; custom streams, and authored doc/media sub-streams — zero decryption keys!)
;; and pushes a shareable `BackupOffer` onto the Stack:
backup-offer
```
Send the `BackupOffer` card on your stack into your DM with Bob (or pass optional note / future economic fields via `node [backup offer] 🔍 [[note "Please back up my node"]] association ask 📤 •🗑️`).

### 2. Backup Provider (Bob): Accept with a storage quota
Tap the `BackupOffer` from your DM onto the Stack, optionally set a fixed cap (`quota_mb` / `quota_bytes`) or free-disk percentage (`quota_free_pct`, default `5%`), and run `backup-accept`:
```kcats
;; Accept with a 500 MB cap:
[quota_mb] 500 assign backup-accept

;; Or accept with 5% of free disk space:
[quota_free_pct] 5.0 assign backup-accept
```
Bob follows your `backup_manifest` stream, blindly pins your `core` streams first (`stream-follow [share ✅]` into `opaque_chunks`, never decrypting them), then pins `data` streams in descending half-life decay order ($2^{-\text{age}/\text{half\_life}}$), evicting the lowest-scoring non-`core` streams if usage exceeds quota.

### 3. Live `🛡️ Backup Health` materialized weave & manual status commands
- **Live Backup Health weave (recommended):** Enable **🛡️ Backup Health** from **`+ Starter Weaves`** (or `node [weaves enable-battery] 🔍 "backup_health" ask 📤 •🗑️`).
  - Backup providers check every **5 seconds** for newly arrived chunks and push an updated `BackupStatus` total **only when something changed**.
  - The pure-`kcats` **Backup Health** weave (`backup-status->health`) compares each device's `BackupStatus` against local `BackupTarget`s and live `stream-info`, and materializes **one card per device** (`Backed Up` and `Server Quota` progress bars across Desktop, Android, and Apple, replacing older status updates in place via canonical `[replace_key]`).
- **Manual REPL commands:**
```kcats
backup-status
backup-health
;; Refresh your own backup_manifest after creating new streams/posts:
node [backup sync] 🔍 🔳 ask 📤 •🗑️
```

---

## Contextual Schema & Counterparty `KcatsModule`s

Weaves and `SchemaStream`s can package domain `NodeType` contracts, `kcats` words, and contextual `[suggest]` ranking rules without leaking across weaves or mutating non-workspace dictionaries.

### 1. Domain `NodeType` Contracts in `[spec]` (`SchemaModuleRegistry`)
- `SchemaModuleRegistry` plugs into `kcats`'s $O(1)$ `TypeOracle` so words can declare schema `NodeType`s directly in `[spec]` (for example `[spec [[[Shoe shoe]] [Order]]]`, `[spec [[[BackupOffer offer]] [BackupAcceptance]]]`, or explicit stream-qualified namespaces like `[<b64_or_stream_id>/Order]`).
- Polymorphic words can declare $O(1)$ union `[spec]` slots via `[[[Type1 Type2 ...] param_name]]` (for example `follow` accepts `[[[SubverseIdentity Stream SubverseStream string] target]]` and tooltips display `[SubverseIdentity|Stream|SubverseStream|string target]` instead of generic `sized`), matching when the stack item satisfies any listed type while suppressing unrelated collections/types.
- Type checking stays strictly $O(1)$ (no fake `list<T>` element-wise scans):
  - Checks `required_fields` (and `(required)` entries from schema `fields`) declared on matching `NodeType`s in `current_nodes`.
  - Honors transitive `composed_of` supertypes (e.g., a `Shoe` matches a word expecting `[Product item]`, with smaller score bonus than exact distance-`0` matches).
  - Disambiguates colliding type names across schemas (such as `Order` in Shoe Shop vs. Restaurant) via `[type ...]` word namespace, explicit `_schema` field, `required_fields`, and the module's active schema scope.

### 2. Packaging `KcatsModule`s
`SchemaModuleRegistry` loads `KcatsModule` definitions from any of three sources:
1. **JSON `SchemaStream`s** (`graph_node/schemas/*.json`): via `"kcats_module": { "id", "name", "code", "suggest" }` or a `"type": "KcatsModule"` entry in `"nodes"` (optionally linked to schemas via `"part_of"` edges). Global `stream_schema_core_v1` / `stream_schema_subverse_*` modules apply in `"workspace"` (`is_peer_word = false`, group `"Subverse"`), whereas third-party domain schemas stay scoped to matching weaves.
2. **Peer Public Profile Streams** (`[[role "public"]] stream`): any `[type KcatsModule]` published on a contact's unencrypted public profile stream (`_asserter == peer_root`) is automatically discovered and activated in your 1:1 DM weave with that peer. For example, [`scripts/backup_service.kcats`](scripts/backup_service.kcats) publishes `quota-policy` and its `[suggest]` booster to `[[role "public"]] stream`.
3. **`[type Weave]` Specs**: reference `[schemas ["<schema_stream_id>" ...]]` or attach an inline `[module ...]` association directly inside the weave spec.

### 3. Per-Weave `confine` Overlays, `send`, and `[suggest]` Sandbox
- **Single Global Stack, Scoped Overlays**: Counterparty and domain modules compile against `weave_dict` (filesystem, sockets, and wallet keys stripped) and run inside a `250,000`-step `confine` trampoline (`spawn` → `evaluate-bounded` → `[stack] 🔍 restore`) over the single global stack. Built-in `kcats`, `Subverse`, and `send` words cannot be shadowed by counterparty modules, and overlay namespaces are stripped after every evaluation so words never leak into `"workspace"` or other weaves.
- **Global Subverse Entity Words (`stream_schema_subverse_public_v1`)**:
  - Domain-typed query builders on `SubverseIdentity`: `identity-keys` (delegated & DH keys + revocations), `identity-contacts` (linked `Person`, DH key, contact endpoints), `introduced-peers` (`1..6` hop trust paths), `identity-links` (`same_actor_as` links), `identity-streams` (`StreamMeta` authored by identity), plus `person-endpoints` on `Person` (compose any of these with `trusted` / `graph-query` / `graph-watch`).
  - Polymorphic entity support: `identity-status` accepts a `SubverseIdentity` / `Persona` (`[address]`) as well as `root-id`/`script-hash`/keypair/string; `act-as` accepts a `Persona` or `SubverseIdentity` association as well as a string; `schema` accepts a `NodeType` association or type-name string.
- **Weave-Contextual `send`**: Writable non-workspace weaves expose `send` (`( [item payload] -- )`) to send the top-of-stack payload directly into the active weave.
- **Pure-`functional` `[suggest]` Score Booster**: Optional `[suggest]` quotations evaluate locally inside `kcats`'s pure `functional` sandbox (`5,000`-step budget, zero I/O or network access) against `[[stack ...] [last_word ...] [weave_id ...]]` (each stack slot descriptor carries `kcats_type`, `schema_type`, $O(1)$ `first_type` peek on lists/sets, `count`, and up to 16 `keys`) and emit `[[word delta] ...]` boosts clamped to `-50..=120`.
- **Desktop & Android UX**:
  - Counterparty module chips render with a distinct warm amber/gold accent (`is_peer_word = true`).
  - Empty non-workspace weaves display clickable **First Action** cards for top boosted 0-arity actions.
  - Clicking a word chip (`ChipWordClicked` on Desktop, chip tap on Android) executes immediately when the editor is empty and inserts into the draft when the editor already contains text.
  - **Android Personal Workspace**: Moves REPL guidance and starter expressions (`node`, `schemas graph-query`, `photos trusted graph-query`, `contacts trusted graph-query`, `identity graph-query`, `peers`, QR introduction) behind the top-bar **`?`** button (`WorkspaceHelpDialog`), dedicating the full screen to the Object Browser (`UiTreeView`), compact Stack strip, expandable module-filtered Word Suggest palette with long-press `[spec]` inspector and live prefix/alias completions, `[ ]` / `" "` / `🔳` quick-insert pills, and multi-line REPL input box.

### Example: Publishing a Public Counterparty `KcatsModule`
```kcats
[[role "public"]] stream
[[type KcatsModule]
 [id "module_backup_service_v1"]
 [name "Backup Service"]
 [code [[quota-policy [[spec [🔳 [association]]]
                      [doc "Shows this Backup Service's storage policy."]
                      [definition [[[type BackupQuotaPolicy] [quota_free_pct 5.0]] association]]]]]]
 [suggest [[stack] 🔍
           [[[empty?] [🗑️ [[backup-offer 100] [quota-policy 85] [backup-health 75]]]]
            [[first [schema_type] 🔍 "BackupOffer" =] [🗑️ [[send 115]]]]
            [[first [schema_type] 🔍 "BackupStatus" =] [🗑️ [[backup-status->health 95]]]]
            [[✅] [🗑️ 🔳]]]
           decide]]]
association 📮 🗑️
```

---

## Interactive `kcats` Tutorial (`Learn kcats`) & Starter Weaves

Subverse bundles 12 premade Starter Weaves (`batteries.kcats`), grouped in **`+ Starter Weaves`** across Desktop, Android, and Apple by role:
- **Interactive (`[default? ✅]`)**: **`Learn kcats`** (`[icon "🎓"]`, `kcats_tutorial` / `weave_kcats_tutorial`) — the synced interactive `kcats` tutorial backed by `graph_node/schemas/subverse_tutorial.json` (`TutorialLesson` and `TutorialProgress`). Only curriculum metadata (`publisher-root` and `stream-key` `"kcats:tutorial:v1"`) is bundled in binaries/APKs—lessons sync lazily over P2P via deterministic keyed stream discovery (`derive_public_keyed_stream_cap`), and learner progress plus `↩ Respond` lesson notes are stored in a multi-device-synced, F2F-blind-backed-up role stream (`"tutorial"`).
- **Automatic Views**: Read-only live queries over `subverse.db` — **`📰 Blog Posts`**, **`🖼️ Photos`**, and **`💬 Replies & Comments`** (enabled by default; `Replies & Comments` captures all `responds_to` replies across streams, posts, chats, and replies-to-replies), plus optional **`🎙️ Voice Notes`**, **`🤝 Trusted Peers`** (trusted cryptographic `SubverseIdentity` peers excluding self), **`🛡️ Backup Health`**, **`⚡ Invoices`**, **`📍 Places`**, and **`🎬 Videos`**. Every read-only automatic-view weave supports `[note "<markdown>"]` (`WEAVE_INTRO_NOTE_ID`), rendering an explanation card at the top while empty that automatically disappears once the first real item arrives.
- **Device Sync**: Optional device-local background importers — **`📇 Device Contacts Sync`** (`battery_contacts`) and **`📅 Device Calendar Sync`** (`battery_calendar`).

### 1. Enabling & Learning
- **Enabled by default on new profiles** (or re-enable anytime under **`+ Starter Weaves`**, or in the REPL):
  ```kcats
  node [weaves enable-battery] 🔍 "kcats_tutorial" ask 📤 •🗑️
  ```
- **Weave-scoped `Tutorial` module commands** (active inside `Learn kcats` with contextual `[suggest]` ranking):
  - `check-answer` `( [item candidate] -- )`: posts a compact outgoing **`You`** turn bubble with your submitted `ToS` item (re-pushable onto `ToS` with `+`) and substitutes it directly into the `___` equation blank(s) with zero hidden bracket stripping (`5 7 ___ ▶️   ──▶   5 7 12`, `-7 [negative?] 🛡️ ___ [] ⚖️ ▶️   ──▶   7`), supporting both left-hand blanks and right-hand result blanks (`──▶ ___`). Every grading response (`✅ Correct!`, `✅ Fixed!`, `3/3` mastery, and `❌ Not quite`) shows the filled equation trace. Dynamic lessons (`generator_edn`, `target_streak: 3`) deal fresh parameterized variations every round and require **3 consecutive first-try `check-answer` passes** to complete the topic—any wrong `check-answer` (including runtime/syntax errors during `... check-answer` or submitting an `error` item on `ToS`) resets the streak to `0/3` inside a normal tutorial `❌` card without leaving an uncleared red banner, while `check-answer` on an empty stack posts a friendly nudge without resetting your streak. Standalone scratch-REPL errors format concisely, boost `🗑️` to `#1` in word suggestions, and can be dismissed in 1 tap via the `✕` button on either the error banner or the `error` stack pill.
  - `hint`: shows the hint tailored to the active generated problem variant.
  - `topics`: lists all synced topics with completion status (`✅` / `⬜`).
  - `skip-topic`: marks the active topic completed and advances.
  - `reset-tutorial`: appends a timestamped `"reset"` record to reset progress across all paired devices back to Lesson 1.1.
  - `starter`: prints a scratch-workspace tip (and never pushes unevaluated `[ ... ]` lists onto the stack on pre-`▶️` lessons).
  - `output-stream` *(from the weave-scoped `Subverse` overlay on any weave with a persisted output stream)*: pushes `Learn kcats`'s live `"tutorial"` `StreamIn` pipe onto `ToS` (`#0`) with `[share ✅]` (or run `[[role "tutorial"]] parcel` anywhere) so you can drag that stream pill into any DM or Group conversation to share your lesson comments and progress.
- **Responding to Lessons (`↩ Respond`)**: Primary lesson cards carry the `TutorialLesson`'s canonical `[id]` (while ephemeral grading traces, hints, and `+` cards omit `[id]` and hide `↩ Respond`). Submitting `↩ Respond` to `Current Weave · Learn kcats (saved to your stream)` appends `[type Comment]` + `responds_to` directly into the persisted `"tutorial"` stream without triggering the REPL grader, syncing your notes across paired devices and surfacing them in **`💬 Replies & Comments`** (as well as on any peer's **`💬 Replies & Comments`** once you drag `output-stream` into a conversation with them).
- **Automatic Scratch-Stack Data & Generator Cards (`>= 4` tokens)**: Whenever an active equation contains blank-free evaluated data containers of 4 or more leaf tokens (e.g. `[10 20 30 40]`, `[1 2 3 4 5]`, `[[width 6] [height 7]] association`) or a post-`▶️` nested generator skeleton (`[integers generator 1 dropper 4 taker collect]`), the tutorial automatically emits compact `[type Program]` cards right beneath the challenge so tapping `+` pushes the list, association, or quotation onto `ToS`.
- **Drag-and-Drop & Direct Chat Input**: Use the REPL as a scratch workspace and submit via `check-answer`, drag the `ToS` pill onto the tutorial weave (`send_stack_slot_to_weave`), or type commands and single-item answers (`hint`, `topics`, `skip-topic`, `reset-tutorial`, `10`, `[[-] 🛡️ ▶️]`) directly in the weave message bar.
- **Opt-in Markdown Messages (`[format "markdown"]` / `[markdown? ✅]`)**: `Message` records default to plain text (`UiKind::Text`) when neither field is present so ordinary chat messages never trigger accidental Markdown formatting. Passing `[format "markdown"]` (or `[markdown? ✅]`) on a `Message` with string `content` renders structured `UiKind::Markdown` blocks inline on Desktop and Android (used by `Learn kcats` lesson cards and hints).

### 2. Custom Weave Input Protection & Role Outputs
- **`[wrap-input? ✅]`**: Wraps every `local-input` delivery (from `send`, `send_stack_slot_to_weave`, `send_to_weave`, or `respond_to_item`) as `[[type WeaveInput] [source "module"|"stack"|"text"|"reply"] [value <payload>]]` association. This ensures falsy payloads like `🔳` (`[]`) or `""` never accidentally trigger `kcats` `Handoff::put` end-of-stream closure. On non-wrapped weaves (`!wrap_local_input`), falsy `🔳`/`""` submissions are rejected cleanly with an error before mutating stack slots or closing the pipe.
- **`[role-output "tutorial"]`**: Grants the weave write access only to the anchor persona's per-device `"tutorial"` role stream (keeping `WeaveInstance.output_caps` empty so private `signer_edn` material is never serialized into the `"weaves"` role stream). Sibling devices mount `"tutorial"` streams read-only and converge automatically via `TutorialProgress` CRDT timestamps (`updated_at_ms`), while `"tutorial"` is included in `core` tier `backup-offer` manifests for blind F2F backups.

### 3. Publishing or Self-Hosting Curriculum Lessons
- [`scripts/publish_tutorial.kcats`](scripts/publish_tutorial.kcats) publishes **Chapter 1: Foundations of `kcats` (`course: "kcats_core_v2"`)** — 11 gentle-slope lessons grounded in `book-of-kcats.org` (Meet the Stack/Items/Words, Stack Order `-`/`/`, Lists/Strings & Emoji Words `🔗`/`📏`, Stack Motion `👥`/`🔀`/`🗑️`/`•🗑️`, Empty Means False `✅`/`🔳`/`☯️`/`or`, Paused Programs & `▶️`, Shield `🛡️` & Dip `🪄`, Transforming & Filtering Lists `🚜`/`🧲`, Branching `↔️`/`⚖️`, Key-Value Associations `🔍`/`assign`/`🤹`, and Lazy Generators `reap`) — with per-lesson `generator_edn` dynamic problem generators to `[[key "kcats:tutorial:v1"] [share ✅] [provide ✅]] stream` (automatically preferred over legacy `"kcats_core_v1"` once synced).
- For local testing or custom curriculum forks, override the bundled publisher root before launching the weave:
  ```bash
  SUBVERSE_TUTORIAL_PUBLISHER_ROOT="<your_root_address>" cargo run --bin subverse_desktop
  ```

---

## Selectable Text & Copy

Both clients support native text selection across messages, Object Browser values/cards/tables/programs, Markdown documents, pinned word help, inspector/mesh/identity panels, banners, errors, SAS codes, and command/schema history. Buttons, clickable navigation chips/badges, hover tooltips, and 12-word recovery backup seed cards stay non-selectable so clicks and gestures behave cleanly.

### Desktop (`subverse_desktop`)
- **Select**: Click and drag across plain or formatted Markdown text, **double-click** to select a word (including hyphenated `kcats` identifiers such as `graph-query`), **triple-click** to select a line, **`Shift+Click`** to extend an existing selection, or press **`Ctrl+A`** / **`Cmd+A`** while focused.
- **Copy & Linux Primary Selection**: Press **`Ctrl+C`** / **`Cmd+C`** to copy the active selection to both the standard clipboard and the X11/Wayland Primary selection (releasing a drag, double/triple-click, or `Select All` also populates Primary selection for middle-click paste).
- **Right-click Menu**: Right-click any selectable text to open an inline **Copy** / **Select All** overlay menu (`Esc` or clicking outside dismisses the menu and clears focus).
- **Markdown Links**: Clicking a citation, anchor, or copy-URL span (`<= 3 px` movement) activates the link; dragging across a link (`> 3 px`) selects the underlying text instead. Focusing the Workbench editor automatically unfocuses and clears active text selections.

### Android (`org.skyrod.subverse`)
- **Select & Copy**: Long-press any readable text in weave messages, the Object Browser, Markdown documents/reader, word help inspector cards, network/contact info sheets, status/error banners, inspected weave programs, SAS codes, or History/Schema sheets, drag the selection handles, and tap **Copy** in the system toolbar.
- Interactive controls inside cards (buttons, filter chips, visual hash copy badges, and the invoice slide-to-pay track) isolate gestures via `DisableSelection` so tapping them never fights text selection.

---

## Scoped Weaves (`part_of`), Branching (`branch_on_input?`), & Collection Views (`List | Grid | Table`)

Weaves stay contact/source-oriented on the left sidebar while organizing arbitrarily nested topics, workspace threads, and comparisons inside the weave itself using generic graph fields:

- **Scope containers (`[scope? ✅]` & `[part_of "<parent_id>"]`)**: Any association carrying `[scope? ✅]` can be zoomed into as a nested scope (`Open ›`), filtering the main canvas to direct children with `[part_of "<parent_id>"]` and displaying a `ScopeRollup` banner summarizing descendant counts. Desktop and Android display the active breadcrumb path at the top of the weave, and Android's hardware/gesture back button pops one scope at a time.
- **Branching on input (`[branch_on_input? ✅]` & `[no_branch? ✅]`)**:
  - When a scope card sets `[branch_on_input? ✅]`, normal user messages sent inside that scope remain anchored with `[part_of "<focus_id>"]` so the first message starts a distinct conversation branch; follow-up items sent while zoomed into that child branch share `[part_of "<child_id>"]`.
  - Tap **`⑂ Branch`** on any weave item to zoom into a branch rooted at that item.
  - Control/reply associations marked `[no_branch? ✅]` (such as Antigravity `AgyControl` or `ToolApprovalResponse` packets) stay attached to the active scope without opening a new branch.
- **`List | Grid | Table` projection modes**: Switch per-scope view mode from the weave header bar. **`Table`** mode unwraps `Message`-wrapped associations into structured comparison columns with per-row **`Open ›`**, **`⑂ Branch`**, and **`+`** (push onto stack) actions.
- **Headless / `kcats` scope parity**:
  - From any weave REPL/workbench: `<card_or_id> focus`, `unfocus`, `scope`, `"table" scope-mode`, and `<scope_card_or_id> <msg_or_assoc> in-scope send`.
  - From the global workspace or `subverse -i` IPC: `"Antigravity" weave-scope`, `[[weave "Antigravity"] [focus "ws_subverse"] [mode "table"]] association weave-focus` (`node [weaves scope]` / `node [weaves focus]`), `[[since 1] [timeout_ms 15000]] association node [weaves wait] 🔍 🔀 ask 📤 •🗑️` (event-driven wake on `WeaveUpdated`), `[[weave "Antigravity"] [focus "ws_subverse"]] association node [weaves items] 🔍 🔀 ask liberator collect 🔀 🗑️`, and `<scope> children trusted graph-query`.
- **Live in-place updates (`[replace ✅]` & `Snippet`)**:
  - Items with `[replace ✅]` and `[replace_key "<key>"]` update an existing item in place both live and when hydrating from `subverse.db`.
  - Per-item `[notify ✅]` / `[notify 🔳]` overrides default replacement suppression (`notify 🔳` suppresses notifications on intermediate streaming drafts or status cards; `notify ✅` emits a notification once the final response arrives, using `[summary "..."]` as the excerpt for `Document` items).
  - `[type Snippet]` events patch an existing target (`[target "<id>"]`) via `[code "[status] \"thinking\" assign"]`, or remove it via `[op "tombstone"]` (also accepts `"delete"`).

```kcats
;; Seed a branchable scope card and patch it in place later
[[type "Workspace"] [id "ws_subverse"] [title "subverse"]
 [status "idle"] [scope? ✅] [branch_on_input? ✅]
 [notify 🔳] [replace ✅] [replace_key "ws_subverse"]] association send

[[type "Snippet"] [target "ws_subverse"] [code "[status] \"thinking\" assign"]] association send
[[type "Snippet"] [target "staged_notice_1"] [op "tombstone"] [code ""]] association send

;; Headless/stack-driven alternative: push a Workspace card onto stack and ask directly
"Summarize scope zoom" in-scope send
```

---

## Network Status, Multi-Relay Roaming & Automatic Bandwidth Donation

Subverse keeps persistent connections only to warm circuit relays (`3` targets on AC + unmetered Wi-Fi/wired, `2` on battery or metered links) and clients it actively relays for. All other P2P peers dial on demand over QUIC-first UDP (`25s` idle close), with recent direct and relayed addresses retained across network switches and TTL stream subscribers (`2h`) woken on demand via `PushHead` dials.

### Top-Bar Indicator & Network Status View (Desktop & Android)

- **Reachability pill / signal bars**: Replaces raw connected-peer counts with actual reachability (`Direct + 2 Relays`, `2 Relays`, `LAN Only (N)`, `Connecting Relay…`, or `Offline`), plus a `Relaying (N)` chip on Desktop when actively donating bandwidth.
- **Relaying for us (`active / target`)**: Lists each connected relay's host label, transport (`QUIC` or `TCP`), and ping RTT.
- **Relaying for others (read-only)**: Volunteer relaying runs automatically in `Auto` mode only when the node is **publicly reachable** (AutoNAT public or global IPv6), **unmetered**, and on **AC power / charging** (disconnecting relayed circuits immediately if unplugged or moved to cellular). Shows either `Active · N peers (M circuits)` or the pause reason (e.g., `Paused on battery power`, `Paused behind NAT`).
- **Known DHT nodes & Active syncs (last 10s)**: Displays routing-table peer count (`Providing: N`), and coalesces transfers from the past 10 seconds with human-readable names (e.g., `↓ Bob · 2 chunks · 14 KB (2s ago)` or `Idle`).
- **Collapsed `Bootstrap Relays`**: Tap/click `▸ Bootstrap Relays` at the bottom of the panel to add or remove custom relay multiaddrs (`saved_relays` / `connect_relay` / `remove_saved_relay`). Raw `PeerId`, listen multiaddrs, and manual direct peer dials remain available via the `kcats` REPL.

---

## Native LocalAI Research & Graph Assistant (`assistant/`)

`assistant/` compiles to `subverse-assistant`, a pure-Rust, first-class Subverse peer that connects directly to an OpenAI-compatible LocalAI server, executes a crash-resumable `StateGraph` persisted inside `subverse.db` (`agents_and_workflows.json`), researches the web (`Tavily` / `SearXNG` / keyless `DuckDuckGo` + SSRF-guarded HTML-to-CommonMark extraction), and queries streams shared with it in Subverse using per-weave isolated Spreading Activation + validated openCypher.

### 1. Building & Running `subverse-assistant`

```bash
export RUSTUP_HOME="/home/v/.rustup" CARGO_HOME="/home/v/.cargo" PATH="/home/v/.cargo/bin:${PATH}"
cargo build --release --manifest-path assistant/Cargo.toml

./assistant/target/release/subverse-assistant \
  --data-dir ~/.local/share/subverse_assistant \
  --name "Emitt" \
  --localai-url "http://127.0.0.1:8080/v1" \
  --model "qwen3.8-27b" \
  --listen /ip4/0.0.0.0/tcp/0 \
  --listen /ip6/::/tcp/0
```

#### CLI Flags & Environment Variables

| Flag | Env Var | Default / Description |
| --- | --- | --- |
| `--data-dir <PATH>` | `SUBVERSE_ASSISTANT_DATA_DIR` | Node state directory (`~/.local/share/org.skyrod.subverse_assistant`) |
| `--schemas-dir <PATH>` | `SUBVERSE_SCHEMAS_DIR` | Directory containing `graph_node` JSON schemas (`agents_and_workflows.json`, etc.) |
| `--cache-dir <PATH>` | `KCATS_CACHE` | Compiled `kcats` stdlib cache directory (`~/.local/share/kcats/cache`) |
| `--name <NAME>` | `SUBVERSE_ASSISTANT_NAME` | Published Subverse display name (default `"Emitt"`) |
| `--localai-url <URL>` | `LOCALAI_URL` | OpenAI-compatible API endpoint (`http://127.0.0.1:8080/v1`; also accepts `/v1/chat/completions`) |
| `--localai-api-key <KEY>` | `LOCALAI_API_KEY` | Bearer token if required (default `"not-needed"`) |
| `--model <ID>` | `LOCALAI_MODEL` | Primary LocalAI model for `large` reasoning/synthesis states (default `"qwen3.8-27b"`) |
| `--small-model <ID>` | `LOCALAI_SMALL_MODEL` | Optional fast model for `small` classification/schema-discovery/folding states (defaults to `--model` with `reasoning_effort="none"`) |
| `--effort <LEVEL>` | `LOCALAI_EFFORT` | Default `reasoning_effort` (`none`, `low`, `medium`, `high`; default `low`) |
| `--brave-api-key <KEY>` | `BRAVE_API_KEY` | Optional Brave Search API subscription token (preferred when set) |
| `--tavily-api-key <KEY>` | `TAVILY_API_KEY` | Optional Tavily `/search` + `/extract` API key (falls back to `--searxng-url` and keyless DuckDuckGo + local Rust HTML-to-Markdown scraper) |
| `--searxng-url <URL>` | `SEARXNG_URL` | Optional self-hosted SearXNG base URL |
| `--follow-publisher <ROOT>` | — | Public dataset publisher Root Address to follow globally across weave scopes (repeatable, e.g. English Wikipedia `<WIKIPEDIA_PUBLISHER_ROOT_ADDRESS>`) |
| `--listen <MULTIADDR>` / `--relay <MULTIADDR>` | — | Repeatable `libp2p` listen / circuit relay multiaddrs (`--no-default-relay`, `--no-mdns` also supported) |
| `--step-half-life <SECS>` | `SUBVERSE_ASSISTANT_STEP_HALF_LIFE` | Half-life for ephemeral `💭` thinking and `▶`/`✓`/`✗` tool cards (default `3600` = 1h) |

### 2. Pairing, Sharing Streams & Group Weaves

1. **Pair**: Scan the printed **QR Invite** in Desktop or Android (also saved at `<data_dir>/qr_invite.txt`, kept active until scanned, and automatically rotated to a fresh single-use QR URI after each pairing), or follow the printed **Root Address** (`"<ASSISTANT_ROOT>" follow`).
2. **Share Any Stream With the Assistant (Just Like a Human)**:
   - Create or push any stream/parcel onto your Stack (for example `"Family Contacts" parcel` or `"Notes" stream`), then tap the amber **`share-stream`** chip followed by **`send`** inside the assistant's DM weave.
   - The assistant unlocks and syncs the stream over P2P, grants it strictly to `scope:<weave_id>` in `persona_streams` (preventing any cross-peer leakage to other users paired with the same assistant), posts `📡 Subscribed to shared stream ...`, and automatically grounds future questions against that stream via `ask_graph`.
3. **Group Weaves**: In multi-party weaves (`> 2` participants), the assistant stays quiet unless `@mentioned` by name/address or directly replied to via **`↩ Respond`**.

### 3. Counterparty `Assistant` Module Words & Slash Shortcuts

Inside an assistant DM weave, `assistant/src/assistant_module.kcats` provides amber suggestion chips (`[no_branch? ✅]`):

- **Inspection**: `ai-status` (`/status`), `ai-models` (`/models`), `shared-streams` (`/streams`)
- **Stream sharing**: `share-stream` *(auto-boosted when a `pipe` or `Stream` is on ToS)* + `send`
- **Thinking effort**: `effort-low`, `effort-medium`, `effort-high` (`/effort none|low|medium|high`)
- **Web research budget**: `research-standard` (`5` searches / `15` scrapes, `/standard`), `research-deep` (`15` searches / `30` scrapes, `/deep`)
- **Role / Persona (`agents_and_workflows.json`)**: `persona-assistant` (`/persona assistant`), `persona-researcher` (`/persona researcher`), `persona-writer` (`/persona writer`)

### 4. Crash-Resumable DB `StateGraph` & Bounded Sub-Tasks

- Workflow definitions (`wf_assistant_turn`, `wf_subtask`, `wf_graph_query`) and state transitions (`[:transitions_to {condition, priority}]`) load directly from `subverse.db`.
- Live execution checkpoints (`WorkflowRun`, `WorkflowStep`, `ToolCall`) write onto a private, non-shared local stream (`[[key "assistant:runs:v1"] [share 🔳] [encrypted ✅]]`) with `owned_by_target` 7-day `half_life` cascade GC.
- On restart, `subverse-assistant` automatically resumes interrupted `WorkflowRun`s (`depth DESC`), reusing completed `ToolCall` outputs without re-running them and enforcing `depth < max_depth` (`default 2`) on child `spawn_subtask` and `wf_graph_query` runs.

---

## Native Contacts & Calendar Pipes, Materializer Weaves, and 1-Tap Sharing

Device contacts and calendar events stay completely inert until you opt in by enabling the **📇 Device Contacts Sync** (`battery_contacts`) or **📅 Device Calendar Sync** (`battery_calendar`) starter weave — or by reading `node [os contacts]` / `node [os calendar]` directly. Imported native data lives exclusively in local-only `view:os_contacts` and `view:os_calendar` views scoped to your primary persona (`0`) and is never uploaded to peers or the DHT unless you explicitly share an item (for cryptographic Subverse peers, use **🤝 Trusted Peers** / `identities trusted`).

### 1. Enabling Live Native Sync (Android & iOS)

1. Open **Starter Weaves** and enable **📇 Device Contacts Sync** and/or **📅 Device Calendar Sync**.
2. The weave subscribes to the lazy `node [os contacts]` / `node [os calendar]` pipe, which prompts the mobile OS permission dialog on first read (`READ_CONTACTS` / `READ_CALENDAR` on Android; `CNContactStore` / `EKEventStore` full access on iOS — no write permissions required).
3. Once granted, the pipe delivers typed entity snapshots into `diff-assoc`, which posts minimal `[upsert id tree]` and `[tombstone id]` updates into `view:os_contacts` / `view:os_calendar` and stays live via OS change observers (`ContentObserver` on Android, `CNContactStoreDidChange` / `EKEventStoreChanged` on iOS).
4. Enabling Contacts or Calendar on one device never auto-launches it on paired sibling devices (`[os-input]` batteries are device-local).

### 2. Querying Contacts & Calendar in `kcats`

```kcats
contacts trusted graph-query
calendars trusted graph-query
calendar-events trusted graph-query
```

Cross-domain join between calendar attendees and imported contacts (using shared deterministic `email_<slug>` IDs):

```kcats
[[e? CalendarEvent] [e? has_attendee em?] [em? EmailAddress] [p? reachable_by em?] [p? Person]]
[[event e?.title] [person p?.name]]
graph-query
```

Inspect OS pipe status, query the system time zone, or open a native Add Contact / Add Event sheet from the REPL:

```kcats
node [os status] 🔍 🔳 ask 📤 •🗑️
node [os timezone] 🔍 🔳 ask 📤 •🗑️
node [os contacts] 🔍 🔳 ask 📤 •🗑️
node [os add-native] 🔍 <person-or-event> ask 📤 •🗑️
```

### 3. Sharing & 1-Tap Native Add

- **Sending to a weave or stream**: Push any `Person` or `CalendarEvent` onto your Stack (`+` or from `graph-query`) and send it to a DM/group weave or drag it onto a `StreamIn` pipe. Outbound publishing automatically bundles the 1-hop subgraph into an encrypted shareable substream (`contact_stream_id` / `calendar_stream_id`) along with `.vcf` / `.ics` metadata.
- **Receiving `.vcf` / `.ics` files**: Android Share Sheet (`text/x-vcard`, `text/calendar`), iOS Share Extension (`UTType.vCard`, `public.calendar-event`), and Desktop file attach / drag-drop all parse and seal imported contacts and events onto `ToS`.
- **1-Tap Native Add**: Received and queried `Person` / `CalendarEvent` cards render **`📇 Add to Contacts`** / **`📅 Add to Calendar`** buttons:
  - **Android**: Opens `Intent.ACTION_INSERT` directly in the native Contacts or Calendar save screen (no `.vcf`/`.ics` file juggling).
  - **iOS**: Presents `CNContactViewController` or `EKEventEditViewController` modally inside Subverse.
  - **Desktop**: Writes `<data_dir>/pim_exports/<slug>.vcf` or `.ics` and opens it with the OS default handler (suppressed when `SUBVERSE_NO_SPAWN=1`).

### 4. System Location Pipe (`node [os location]`) & Live Location Sharing (`share-location`)

System location services stay completely inert until code reads from `node [os location]` or you start a location share.

- **Per-Client Coalescing Watch Pipes (`node [os location]`)**:
  - `node [os location] 🔍 opts ask` prompts for OS location permission on first demand (`ACCESS_FINE_LOCATION` / `ACCESS_COARSE_LOCATION` on Android; `CLLocationManager` When-In-Use on iOS/macOS; in-app permission dialog + XDG Desktop Portal `org.freedesktop.portal.Location` / system `org.freedesktop.GeoClue2` on Linux Desktop) and returns a dedicated watch pipe for that caller.
  - **No polling, no queue pile-up**: the 1st `📤` (`take`) emits as soon as a fix is ready, and subsequent `📤`s block until your location changes. Rapid GPS bursts overwrite a capacity-1 coalescing slot in place so slow consumers always receive the single latest position without burning through stale fixes.
  - **Automatic GPS spin-down**: when all handed-out location watch pipes are dropped or reach expiration (`0` active subscribers after a `2s` grace window), Subverse stops OS location updates automatically.
  - **Optional `opts` association** (pass `🔳` for defaults, integer `ms`, or `"15m"` / `"1h"` string):
    - `[duration_ms N]` / `[duration_secs S]` / `[duration_mins M]` / `[until_ms T]`: automatically closes the watch pipe at expiration, emitting `[]` (`🔳`) end-of-stream to the taker.
    - `[min_interval_ms N]` & `[min_distance_m D]`: throttle noisy sub-meter GPS jitter before waking the subscriber.
    - `[buffer N]` (default `1` = overwrite-latest; `2..256` = bounded drop-oldest ring buffer).
- **Normalized + Platform-Specific `[type Location]` Keys**:
  - **Normalized cross-platform keys**: `type` (`Location`), `lat`, `lon`, `timestamp_ms`, and (when reported) `accuracy_m`, `altitude_m`, `vertical_accuracy_m`, `speed_mps`, `speed_accuracy_mps`, `heading_deg`, `heading_accuracy_deg`, `floor`, `provider`, `is_mock?`.
  - **Platform-specific keys preserved losslessly**:
    - Android: `msl_altitude_m`, `msl_altitude_accuracy_m`, `elapsed_realtime_ns`, `elapsed_realtime_uncertainty_ns`, `satellites`, `network_location_type`, plus any extra GNSS/provider bundle entries (`android_<key>`).
    - Apple (`CoreLocation`): `ellipsoidal_altitude_m`, `is_produced_by_accessory?`.
    - Linux Desktop (`xdg_portal` / `geoclue2`): `description` and `linux_<key>` properties.
- **Sharing One-Shot & Timed Live Location Streams with Friends**:
  - **GUI (`📍 Location`)**: Available alongside `📝 New Doc`, `🎙️ Voice Note`, `🖼️ Image`, and `📎 File` in Desktop, Android, and Apple—offering **Current Location (Snapshot)**, **Live · 15 min / 1 hour / 8 hours** (plus custom minutes on Desktop), and **⏹ Stop** for active shares.
  - **`kcats` REPL shortcuts**:
    ```kcats
    ;; Read one current system Location fix onto ToS (prompts permission once, then releases GPS)
    location

    ;; Open a dedicated 30-second location watch pipe (emits [] at expiration)
    node [os location] 🔍 [[duration_secs 30] [min_distance_m 5]] ask

    ;; Inside a friend's or group weave REPL, generate a 15-minute Live Location stream and send it:
    "15m" share-location send

    ;; One-shot Location snapshot stream
    0 share-location

    ;; Inspect active live shares and stop a share (or all shares with 🔳) early
    location-shares
    🔳 stop-location
    ```
  - When shared into any DM or group weave, friends automatically follow the encrypted substream and render a live interactive **`Map`** card (`🟢 <Name> · Live Location · until HH:MM`) with your moving pin, rotated heading, breadcrumb polyline track, and Place Card telemetry—automatically closing the stream with `[]` and transitioning to `⏹ ... Ended` when the timer expires or you stop sharing.

---

## Automatic Mutual Identity Merging (`same_actor_as`) & Clickable Provenance (`🔗 via <label>`)

When two cryptographic Subverse identities `X` and `Y` **mutually** assert `(subverse_X)-[:same_actor_as]->(subverse_Y)` (signed on a stream owned by `X`) and `(subverse_Y)-[:same_actor_as]->(subverse_X)` (signed on a stream owned by `Y`, with neither link nor root identity revoked), Subverse automatically collapses them into one equivalence class in the UI without requiring third-party viewers to confirm manually:

- **Viewer-Relative Canonical Ranking**: When an equivalence group `{Y, X, P, ...}` contains multiple identities, each viewer deterministically selects the canonical display identity matching their own mental model:
  1. Viewer's own local persona (primary `index 0` > weave's active owner persona > local named persona > local anonymous persona) — renders right-aligned as **You (`is_own = true`)**.
  2. Closest Web-of-Trust distance (`hop_depth = 1` direct contact > shortest `introduced` path `2..6` > unintroduced).
  3. Non-proxy (`primary`) identity over `role = "proxy"`.
  4. Named public profile over anonymous/unnamed root.
  5. Earliest `introduced` timestamp, then lexicographical Root Address.
- **Leaf-Only Proxy Non-Transitivity (`role = "proxy"`)**: A proxy identity `X` authorized by `Y` (`Y ↔ X` with `role: "proxy"`, `primary: Y`) displays as `Y`, but **cannot transitively bridge** a third identity `Z` (`X ↔ Z`) into `Y`'s equivalence class unless `Y` itself signs `Y → Z`. Revoking `Y → X` (`unlink-identity`) detaches `X` immediately.
- **Clickable Provenance Badge (`🔗 via <label>`)**: Whenever a message's actual stream signer differs from its resolved canonical identity (on both incoming messages and your own proxy messages), Desktop, Android, and Apple render a clickable **`🔗 via <signer_label>`** pill (and a **`🔗 Identity Resolution`** button inside Peek ID) opening the **Identity Resolution** modal with the canonical identity, selection reason, actual stream signer, equivalence group members, and verified `same_actor_as` assertions.

```kcats
;; Authorize a headless proxy identity X from your active persona Y inside a weave
[[target "<PROXY_ROOT_ADDRESS>"]
 [weave "room:dev"]
 [role "proxy"]
 [label "Workstation Proxy"]] link-identity

;; Inspect how any signer address resolves and list all verified same_actor_as edges
"<PROXY_ROOT_ADDRESS>" resolve-identity

;; Revoke the link at any time
[[target "<PROXY_ROOT_ADDRESS>"] [weave "room:dev"]] unlink-identity
```

---

## Local Contact Assertions (Implicit Profile Weave) & Introduction Conflict Handling

Subverse never renders raw or truncated cryptographic root IDs as human-readable author names (unnamed identities display as **`No public name`** alongside their deterministic VisualHash face avatar).

- **Same Contact Schema, Distinguished by `_asserter`**:
  - Clicking or tapping any displayed author name (or **`No public name`**) on a message or document card, **`👤 Profile`** in a peer weave header, or **`👤 Profile / Overlay`** inside Peek ID opens a unified **Merged Profile** card.
  - Under the hood, no separate overlay schema is used: saving local fields writes a `Snippet` targeting `subverse_<address>` using the standard `SubverseIdentity` + `EmailAddress` / `PhoneNumber` / `Organization` / `PostalAddress` contact schema into your active persona's encrypted `"contacts"` role stream (`view:<contacts_sid>`, with `_asserter` set to your persona root).
  - Across author labels, `Trusted Peers`, and the profile modal, Subverse implicitly weaves your `"contacts"` stream assertions over their self-asserted public stream (`_asserter == address`) so your non-empty assertions override theirs while blank fields let their public assertions shine through. Resetting overrides tombstones your `view:<contacts_sid>` entity back to their public assertions.
- **Brokered Introductions (`🔗 Introduce…`)**:
  - When introducing two contacts, Subverse compares your `"contacts"` assertions (`_asserter == you`) against each contact's self-asserted public `SubverseIdentity` (`_asserter == subject`).
  - If there are **no conflicts**, introductions send immediately without extra prompts.
  - If any field you asserted differs from their public field (including when their public field is blank), a conflict chooser appears for **only the conflicting fields**, defaulting every field to **Public** (even if blank) unless you explicitly select **My Overlay**.

---

## Interactive Map Component (`Map` / `map-card`), QuadKey Spatial Streams & Weave Control Points

### 1. Plotting Places, Custom Marker Icons & Tracks (`map-card` / `[type Map]`)

Render an interactive pannable/zoomable OpenStreetMap view on **Android** (inline card + **`⛶ Expand`** fullscreen modal), **Desktop** (drag-pan, cursor-anchored wheel zoom, double-click zoom, + **`⛶ Expand`** fullscreen modal), and **Apple** (`Canvas` + `DragGesture`/`MagnifyGesture` + fullscreen sheet) from any `Location`, `FlightStatus`/`FlightState`, `Person`, `CalendarEvent`, `Document`, or list of items:

```kcats
[[[type Location]
  [id "place_meiji"]
  [name "Meiji Jingu"]
  [subtitle "Shibuya, Tokyo"]
  [icon "⛩️"]
  [color "#10B981"]
  [lat 35.6764]
  [lon 139.6993]
  [citation "wiki:Meiji_Shrine"]
  [description "# Meiji Jingu\n\nForested Shinto shrine dedicated to Emperor Meiji."]]
 [[type FlightStatus]
  [id "flight:NH108:2027-01-01"]
  [flight_iata "NH108"]
  [route "HND → SFO"]
  [icon "✈️"]
  [heading_deg 62.0]
  [lat 35.5494]
  [lon 139.7798]]]
map-card
```

- **Per-Item Marker Icons & Polylines**: Pass `[icon "⛩️"]` (or `[marker_icon]`, `[glyph]`, `[emoji]`, optional `[color "#RRGGBB"]`, and `[heading_deg 62.0]`). Omitting `[icon]` selects smart defaults (`✈️` for flights, `👤` for contacts, `📅` for events, `📍` for locations). Items with `[track_stream]` (such as live ADS-B `FlightStatus` tracks) or inline `[track [[lat lon] ...]]` render full polyline paths automatically.
- **Google Maps-Style Place Card & Document Reader**: Tapping or clicking any marker opens a Place Card showing summary metadata, copyable coordinates, **`+` Push to Stack**, **`🔗 Article`** (when `[citation "wiki:..."]` is present), and **`📖 Details`** (opening Subverse's full `DocumentReader` over an inline `[document]` or synthesized Markdown document).

### 2. Running the `🗺️ Map Tiles` Bridge Persona (Co-Hosted With `✈️ Flight Status`)

Clients never contact clearnet tile servers directly. Instead, a headless Bridge node hosts the **`🗺️ Map Tiles`** persona alongside **`✈️ Flight Status`** in the **same `subverse` process** using explicit `[persona]` stream routing:

```bash
./headless/target/release/subverse \
  --data-dir ~/.local/share/subverse_bridge \
  --name "Subverse Services" \
  --listen /ip4/0.0.0.0/tcp/41018 \
  --listen /ip6/::/tcp/41018 \
  --daemon \
  -p '2000 sleep
      🔳 publish-flight-service [persona] 🔍 "Flight Status Root: " 🔀 🔗 print
      [[rps 2.0] [revalidate-days 60]] publish-map-service [persona] 🔍 "Map Tiles Root: " 🔀 🔗 print'
```

- **Options for `publish-map-service`**:
  - `[tile-url "https://tile.openstreetmap.org/{z}/{x}/{y}.png"]` *(or `SUBVERSE_MAP_TILE_URL`; supports `{z}`, `{x}`, `{y}`, `{-y}`, `{s}`)*
  - `[mbtiles-path "/path/to/planet.mbtiles"]` *(or `SUBVERSE_MAP_MBTILES` for offline SQLite MBTiles 1.3 serving)*
  - `[rps 2.0]` *(token-bucket upstream HTTP rate limit; default `2.0` req/s with `SubverseMapBridge/0.1` `User-Agent`)*
  - `[revalidate-days 60]` *(warm Bridge tiles are served straight from local SQLite + CAS `BlobStore` with `0` upstream HTTP calls; after 60 days, conditional `If-None-Match` / `If-Modified-Since` `304 Not Modified` checks run on demand)*
- **QuadKey Spatial Stream Pyramid (`Δz = 2`) & Mobile 2-Day Half-Life**:
  - `maps:root` seeds `z = 0..2` (`21` world overview tiles) + `16` `[type MapSubstream]` pointers (`maps:q:<q2>` covering `z = 3..4`, down to `maps:q:<q16>` covering `z = 17..18`, `20` tiles per stream).
  - `MapSubstream` and `MapTile` are exempt from recursive auto-follow: deeper substreams materialize lazily via `peer-demand` only when a client zooms into that QuadKey region (rendering upscaled ancestor UV sub-quadrants while child tiles stream in).
  - Client replicas age by local `last_accessed_at` (`half_life = 172800`s = **2 days**). When expired, GC evicts the unowned replica stream (`tree_size -> 0`, `followed -> 0`) and deletes unreferenced CAS `.blob` files so zooming back to that place later cleanly re-downloads the tiles from the Bridge's long-term cache.
- **Consuming on a Client**: Follow `<MAP_TILES_ROOT_ADDRESS>` (`"<MAP_TILES_ROOT_ADDRESS>" follow`), launch the published **`🗺️ World Map`** weave (`weave_world_map`), or set `[tile_publisher "<MAP_TILES_ROOT_ADDRESS>"]` (or `SUBVERSE_MAPS_PUBLISHER_ROOT`).

### 3. Weave Control Points (`here`, `node [weave]`, `weave-control`) & Dynamic Weave Inputs

Every running weave exposes a structured capability tree mirroring `node` (`inputs/{static,list,add,remove,events}`, `outputs/{static,primary}`, `display`, `local-input`, `scope/{get,focus,pop,mode}`, `items`, `notify/policy`, `lifecycle/{status,pause,resume}`):

- **Inside a running weave program**: `node [weave]` (e.g. `node [weave inputs add] 🔍 <stream-or-list> ask 📤 •🗑️` to dynamically subscribe to ref-counted streams and read multiplexed `[[stream_id "..."] [item <node>]]` updates from `node [weave inputs events] 🔍`).
- **In a weave's interactive REPL**: `here` (e.g. `here [inputs list] 🔍 🔳 ask liberator collect •🗑️`).
- **From Workspace or scripts**: `"<weave_id>" weave-control` (or `node [weaves control] 🔍 "<weave_id>" ask 📤 •🗑️`).
