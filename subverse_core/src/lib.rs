pub mod mapper;
pub mod ui_model;

pub use ui_model::*;

use cache::cache::Cache;
use kcats::axiom;
use kcats::config::PlatformConfig;
use kcats::derivation::*;
use kcats::fit;
use kcats::serialize::{self, Emit};
use kcats::types::container::associative as assoc;
use kcats::types::container::environment::Environment;
use kcats::types::container::pipe::channel::Handoff;
use kcats::types::container::pipe::platform::{
    NetworkSnapshot, PlatformStateHub, PowerSnapshot,
};
use kcats::types::Item;
use mapper::{extract_assoc_entries, is_non_stream_pipe, item_as_str, ArenaBuilder};
use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::runtime::Runtime;

uniffi::setup_scaffolding!();

static TOKIO_RT: Lazy<Runtime> =
    Lazy::new(|| Runtime::new().expect("Failed to initialize Tokio runtime"));

const SUBVERSE_MODULE_KCATS: &str = r#"[[new-stream [[spec [[[sized meta]] [pipe]]]
               [doc "Creates an append-only stream using ToS (title string or metadata association) as item #1."]
               [definition [[string?] 🛡️
                            [🗑️ [[type StreamMeta]] 🔀 [title] 🔀 assign]
                            [[[type] 🔍 ☯️] 🛡️ [🗑️ [type] [StreamMeta] first assign] when ▶️]
                            ⚖️ ▶️
                            [[share 🔳]] 🔀 [metadata] 🔀 assign
                            default-peer 🔀 stream-open]]]]
  [photos [[spec [🔳 [list]]]
           [doc "Queries Photo items from local GraphStore."]
           [definition [[[p? Photo 🔳]] [p?] graph-query [[p] 🔍] 🚜 ▶️]]]]
  [checkout [[spec [[[list items]] [association]]]
             [doc "Submits the ToS list of selected store items as an order and requests an invoice."]
             [definition [[[_subverse_op "checkout"]] 🔀 [items] 🔀 assign]]]]]"#;

/// Bidirectional callback interface implemented by Android (Kotlin) and iOS (Swift).
#[uniffi::export(with_foreign)]
pub trait PlatformHost: Send + Sync {
    fn network_state(&self) -> HostNetworkState;
    fn power_state(&self) -> HostPowerState;
    fn secure_get(&self, key: String) -> Option<Vec<u8>>;
    fn secure_set(&self, key: String, value: Vec<u8>) -> bool;
    fn set_multicast_lock(&self, enabled: bool);
    fn launch_payment_uri(&self, uri: String) -> bool;
    fn on_event(&self, event: NodeEvent);
}

#[derive(Clone)]
struct StoredMessage {
    id: String,
    sender_label: String,
    from_me: bool,
    is_system: bool,
    item: Item,
}

struct ChatRoom {
    summary: ConversationSummary,
    messages: Vec<StoredMessage>,
    outbound_pipe: Option<Handoff<Item>>,
    outbound_rx: Option<flume::Receiver<Item>>,
}

struct SessionInner {
    env: Environment,
    chats: HashMap<String, ChatRoom>,
    chat_order: Vec<String>,
    handoff_labels: HashMap<usize, String>,
    shipping_address: String,
    history: Vec<HistoryEntry>,
    handles: HashMap<String, Item>,
    next_handle_seq: u64,
    next_msg_seq: u64,
}

#[derive(uniffi::Object)]
pub struct SubverseNode {
    host: Arc<dyn PlatformHost>,
    state_hub: Arc<PlatformStateHub>,
    inner: Mutex<SessionInner>,
}

fn stack_to_vec(env: &Environment) -> Vec<Item> {
    env.stack.to_list().iter().cloned().collect()
}

fn set_stack_from_vec(env: &mut Environment, items: Vec<Item>) {
    env.stack = Default::default();
    for it in items.into_iter().rev() {
        env.stack.push_front(it);
    }
}

fn to_net_snapshot(s: &HostNetworkState) -> NetworkSnapshot {
    NetworkSnapshot {
        online: s.online,
        metered: s.metered,
        saver: s.saver,
        kind: s.kind.clone(),
    }
}

fn to_power_snapshot(s: &HostPowerState) -> PowerSnapshot {
    PowerSnapshot {
        source: s.source.clone(),
        level: s.level,
        charging: s.charging,
        saver: s.saver,
    }
}

fn parse_kcats_literal(code: &str) -> Item {
    let mut tmp = Environment::default();
    if serialize::parse_input(&mut tmp, code.to_string()).is_ok() {
        let out = TOKIO_RT.block_on(axiom::eval(tmp));
        if let Some(top) = out.stack.front() {
            return top.clone();
        }
    }
    code.to_string().fit()
}

fn install_subverse_module(mut env: Environment) -> Environment {
    let mut builder = env.clone();
    let escaped = SUBVERSE_MODULE_KCATS.replace('\\', "\\\\").replace('"', "\\\"");
    let prog = format!(
        "dictionary \"{escaped}\" encode inscribe 🔀 🎁 [1️⃣ 🔗] 🎒 [modules] 🔀 update"
    );
    if serialize::parse_input(&mut builder, prog).is_ok() {
        let mut out = TOKIO_RT.block_on(axiom::eval(builder));
        if let Some(top) = out.stack.pop_front() {
            if let Ok(mut dict) =
                kcats::types::container::dictionary::Dictionary::try_derive(top)
            {
                dict.resolve();
                env.dictionary = dict;
            }
        }
    }
    env
}

fn seed_demo_photo_streams_if_empty(base_env: &Environment) {
    let mut check_env = base_env.clone();
    if serialize::parse_input(&mut check_env, "photos 📏".to_string()).is_ok() {
        let checked = TOKIO_RT.block_on(axiom::eval(check_env));
        if let Some(Item::Int(n)) = checked.stack.front() {
            if *n > 0 {
                return;
            }
        }
    }

    let seed_prog = r#"
[[[type Photo] [id "ph_1"] [title "Backyard String Lights"] [author "Alice"] [evening "Sat Night"] [size_bytes 3200000] [reshare? ✅]]
 [[type Photo] [id "ph_2"] [title "Wood-Fired Pizza"] [author "Bob"] [evening "Sat Night"] [size_bytes 4100000] [reshare? ✅]]
 [[type Photo] [id "ph_3"] [title "Patio Toast"] [author "You"] [evening "Sat Night"] [size_bytes 3800000] [reshare? ✅]]
 [[type Photo] [id "ph_4"] [title "Karaoke Duet"] [author "Alice"] [evening "Sat Night"] [size_bytes 2900000] [reshare? 🔳]]
 [[type Photo] [id "ph_5"] [title "Sunday Morning Espresso"] [author "Bob"] [evening "Sun Morning"] [size_bytes 3500000] [reshare? ✅]]]
[default-peer [[share 🔳]] stream-open 👥 stream-info [id] 🔍 •🔀 [stream_id] 🔀 assign 📮 🗑️] 🪜 ▶️
"#;
    let mut seed_env = base_env.clone();
    if serialize::parse_input(&mut seed_env, seed_prog.to_string()).is_ok() {
        let _ = TOKIO_RT.block_on(axiom::eval(seed_env));
    }
}

/// Serializes a stack `Item` for transmission into a conversation:
/// - Rejects local/ephemeral non-stream pipes (`Watch`, `Handoff`, sockets, timers, errors).
/// - Serializes `StreamIn` / `StreamOut` as `[[type Stream] [id <32-byte Item::Bytes>]]` so recipients
///   fetch metadata (item #1) and items via the 32-byte stream ID.
/// - Passes ordinary `kcats` values (`String`, `List`, `Assoc`, `Program`, numbers, etc.) directly.
fn serialize_for_conversation(item: Item) -> Result<Item, String> {
    if is_non_stream_pipe(&item) {
        return Err("Non-stream pipes are local handles and cannot be sent into a conversation.".to_string());
    }
    match item {
        Item::StreamIn(s) => {
            let id_bytes = s
                .id_bytes_32()
                .ok_or_else(|| format!("Stream '{}' does not have a 32-byte ID", s.stream_id))?;
            Ok(assoc::Association::derive_iter([
                (fit!("type"), fit!("Stream")),
                (fit!("id"), id_bytes.to_vec().fit()),
            ])
            .fit())
        }
        Item::StreamOut(s) => {
            let id_bytes = s
                .id_bytes_32()
                .ok_or_else(|| format!("Stream '{}' does not have a 32-byte ID", s.stream_id))?;
            Ok(assoc::Association::derive_iter([
                (fit!("type"), fit!("Stream")),
                (fit!("id"), id_bytes.to_vec().fit()),
            ])
            .fit())
        }
        other => Ok(other),
    }
}

fn seed_demo_chats() -> (
    Vec<String>,
    HashMap<String, ChatRoom>,
    HashMap<usize, String>,
) {
    let order = vec![
        "workspace".to_string(),
        "party".to_string(),
        "llm".to_string(),
        "shoes".to_string(),
    ];
    let mut map = HashMap::new();
    let mut handoff_labels = HashMap::new();

    map.insert(
        "workspace".to_string(),
        ChatRoom {
            summary: ConversationSummary {
                chat_id: "workspace".to_string(),
                display_name: "Personal Workspace".to_string(),
                avatar_glyph: "🗂️".to_string(),
                is_anonymous: false,
                provenance: "Private kcats REPL over local subverse.db".to_string(),
                preview: "REPL scratchpad · Query streams, curate lists & weave albums".to_string(),
            },
            messages: vec![StoredMessage {
                id: "w_0".to_string(),
                sender_label: "System".to_string(),
                from_me: false,
                is_system: true,
                item: "REPL scratchpad over subverse.db. Try `photos`, `🔳`, `\"Roof Party\" new-stream`, or `platform [network] 🔍 📤 •🗑️`."
                    .to_string()
                    .fit(),
            }],
            outbound_pipe: None,
            outbound_rx: None,
        },
    );

    let (party_pipe, party_rx) = Handoff::unbounded_sink();
    handoff_labels.insert(party_pipe.id, "Saturday Party".to_string());
    map.insert(
        "party".to_string(),
        ChatRoom {
            summary: ConversationSummary {
                chat_id: "party".to_string(),
                display_name: "Saturday Party".to_string(),
                avatar_glyph: "🎉".to_string(),
                is_anonymous: false,
                provenance: "Group · You, Alice Smith, Bob Jones, Charlie Kim".to_string(),
                preview: "Charlie: Anyone putting together an album stream?".to_string(),
            },
            messages: vec![
                StoredMessage {
                    id: "p_1".to_string(),
                    sender_label: "Alice".to_string(),
                    from_me: false,
                    is_system: false,
                    item: "Such a great night! I streamed my photos earlier."
                        .to_string()
                        .fit(),
                },
                StoredMessage {
                    id: "p_2".to_string(),
                    sender_label: "Charlie".to_string(),
                    from_me: false,
                    is_system: false,
                    item: "Anyone putting together an album stream of everyone's shots?"
                        .to_string()
                        .fit(),
                },
            ],
            outbound_pipe: Some(party_pipe),
            outbound_rx: Some(party_rx),
        },
    );

    let llm_prog = parse_kcats_literal(
        "[[[p? Photo [[evening \"Sat Night\"]]]] [p?] graph-query [[p] 🔍] 🚜 ▶️]",
    );
    let (llm_pipe, llm_rx) = Handoff::unbounded_sink();
    handoff_labels.insert(llm_pipe.id, "Local Assistant".to_string());
    map.insert(
        "llm".to_string(),
        ChatRoom {
            summary: ConversationSummary {
                chat_id: "llm".to_string(),
                display_name: "Local Assistant".to_string(),
                avatar_glyph: "🤖".to_string(),
                is_anonymous: false,
                provenance: "Local Hub Agent · Translates English to kcats".to_string(),
                preview: "Ask me to write a query or filter quotation".to_string(),
            },
            messages: vec![
                StoredMessage {
                    id: "l_1".to_string(),
                    sender_label: "Assistant".to_string(),
                    from_me: false,
                    is_system: false,
                    item: "Ask for a query, tap + to push the quotation onto your stack, then tap ▶️."
                        .to_string()
                        .fit(),
                },
                StoredMessage {
                    id: "l_2".to_string(),
                    sender_label: "Assistant".to_string(),
                    from_me: false,
                    is_system: false,
                    item: llm_prog,
                },
            ],
            outbound_pipe: Some(llm_pipe),
            outbound_rx: Some(llm_rx),
        },
    );

    let shoe_catalog = parse_kcats_literal(
        r#"[[[type Product]
             [id "shoe_oxford_10"]
             [name "Cap-Toe Oxford"]
             [price 180]
             [description "Hand-welted espresso calfskin dress oxford."]
             [size 10]
             [sole "Goodyear Leather"]
             [photo [[type Image] [stream_id "img_oxford"] [title "Cap-Toe Oxford"]]]]
            [[type Product]
             [id "shoe_wingtip_10"]
             [name "Wingtip Derby Brogue"]
             [price 195]
             [description "Walnut full-grain brogue with storm welt."]
             [size 10]
             [sole "Dainite Studded"]
             [photo [[type Image] [stream_id "img_wingtip"] [title "Wingtip Brogue"]]]]
            [[type Product]
             [id "shoe_monk_10"]
             [name "Single Monk Strap"]
             [price 225]
             [description "Sleek black box calf with brass buckle."]
             [size 10]
             [sole "Oak Bark Leather"]
             [photo [[type Image] [stream_id "img_monk"] [title "Single Monk Strap"]]]]]"#,
    );

    let (shoes_pipe, shoes_rx) = Handoff::unbounded_sink();
    handoff_labels.insert(shoes_pipe.id, "Joe's Shoes".to_string());
    map.insert(
        "shoes".to_string(),
        ChatRoom {
            summary: ConversationSummary {
                chat_id: "shoes".to_string(),
                display_name: "Joe's Shoes".to_string(),
                avatar_glyph: "👞".to_string(),
                is_anonymous: true,
                provenance: "Introduced by Alice Smith".to_string(),
                preview: "Men's dress shoes catalog · Size 10".to_string(),
            },
            messages: vec![
                StoredMessage {
                    id: "s_1".to_string(),
                    sender_label: "You".to_string(),
                    from_me: true,
                    is_system: false,
                    item: "Hi, I'm looking for men's dress shoes size 10"
                        .to_string()
                        .fit(),
                },
                StoredMessage {
                    id: "s_2".to_string(),
                    sender_label: "Joe's Shoes".to_string(),
                    from_me: false,
                    is_system: false,
                    item: shoe_catalog,
                },
            ],
            outbound_pipe: Some(shoes_pipe),
            outbound_rx: Some(shoes_rx),
        },
    );

    (order, map, handoff_labels)
}

#[uniffi::export]
impl SubverseNode {
    #[uniffi::constructor]
    pub fn new(cache_path: String, db_path: String, host: Arc<dyn PlatformHost>) -> Arc<Self> {
        let init_net = to_net_snapshot(&host.network_state());
        let init_pow = to_power_snapshot(&host.power_state());
        let state_hub = Arc::new(PlatformStateHub::new(init_net, init_pow));

        let cache = Cache::new(PathBuf::from(cache_path)).expect("valid kcats stdlib cache path");
        let _ = PlatformConfig::init_with_hub(PathBuf::from(db_path), cache, state_hub.clone());

        let env = install_subverse_module(Environment::default());
        seed_demo_photo_streams_if_empty(&env);
        let (chat_order, chats, handoff_labels) = seed_demo_chats();

        Arc::new(Self {
            host,
            state_hub,
            inner: Mutex::new(SessionInner {
                env,
                chats,
                chat_order,
                handoff_labels,
                shipping_address: "742 Evergreen Terrace, Springfield, OR 97477".to_string(),
                history: Vec::new(),
                handles: HashMap::new(),
                next_handle_seq: 1,
                next_msg_seq: 100,
            }),
        })
    }

    pub fn notify_network_changed(&self, state: HostNetworkState) {
        self.state_hub.update_network(to_net_snapshot(&state));
        self.host.on_event(NodeEvent::NetworkChanged { state });
    }

    pub fn notify_power_changed(&self, state: HostPowerState) {
        self.state_hub.update_power(to_power_snapshot(&state));
    }

    pub fn conversations(&self) -> Vec<ConversationSummary> {
        let guard = self.inner.lock().unwrap();
        guard
            .chat_order
            .iter()
            .filter_map(|id| guard.chats.get(id).map(|c| c.summary.clone()))
            .collect()
    }

    pub fn set_persona_anonymous(&self, chat_id: String, anonymous: bool) {
        let mut guard = self.inner.lock().unwrap();
        if let Some(room) = guard.chats.get_mut(&chat_id) {
            room.summary.is_anonymous = anonymous;
        }
    }

    pub fn shipping_address(&self) -> String {
        self.inner.lock().unwrap().shipping_address.clone()
    }

    pub fn set_shipping_address(&self, address: String) {
        let mut guard = self.inner.lock().unwrap();
        guard.shipping_address = address;
    }

    pub fn timeline_messages(&self, chat_id: String) -> Vec<TimelineMessage> {
        let mut guard = self.inner.lock().unwrap();
        let stack_snapshot = stack_to_vec(&guard.env);
        let msgs = guard
            .chats
            .get(&chat_id)
            .map(|c| c.messages.clone())
            .unwrap_or_default();

        msgs.into_iter()
            .map(|m| {
                let SessionInner {
                    ref mut handles,
                    ref mut next_handle_seq,
                    ref handoff_labels,
                    ..
                } = *guard;
                let mut builder = ArenaBuilder {
                    nodes: Vec::new(),
                    handle_registry: handles,
                    next_handle_seq,
                    stack_items: &stack_snapshot,
                    handoff_labels,
                };
                let tree = builder.build_tree(&m.item, true);
                TimelineMessage {
                    id: m.id,
                    sender_label: m.sender_label,
                    from_me: m.from_me,
                    is_system: m.is_system,
                    content: tree,
                }
            })
            .collect()
    }

    /// Returns the horizontal Stack Strip ordered ToS-first (`index = 0` on the left).
    pub fn stack_strip(&self) -> Vec<StackPill> {
        let guard = self.inner.lock().unwrap();
        stack_to_vec(&guard.env)
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                mapper::summarize_stack_item(idx as u32, item, &guard.handoff_labels)
            })
            .collect()
    }

    /// Projects stack slot `index` into a semantic `UiTree` for the expandable Stack Detail Canvas.
    pub fn inspect_slot(&self, index: u32) -> Option<UiTree> {
        let mut guard = self.inner.lock().unwrap();
        let stack_snapshot = stack_to_vec(&guard.env);
        let target = stack_snapshot.get(index as usize)?.clone();
        let SessionInner {
            ref mut handles,
            ref mut next_handle_seq,
            ref handoff_labels,
            ..
        } = *guard;
        let mut builder = ArenaBuilder {
            nodes: Vec::new(),
            handle_registry: handles,
            next_handle_seq,
            stack_items: &stack_snapshot,
            handoff_labels,
        };
        Some(builder.build_tree(&target, true))
    }

    pub fn suggested_words(&self, chat_id: String) -> Vec<SuggestedWord> {
        let guard = self.inner.lock().unwrap();
        mapper::suggest_words_from_specs(&guard.env, &chat_id)
    }

    pub fn command_history(&self) -> Vec<HistoryEntry> {
        self.inner.lock().unwrap().history.clone()
    }

    pub fn eval_kcats(&self, chat_id: String, code: String) -> EvalOutcome {
        let trimmed = code.trim();
        if trimmed.is_empty() {
            let depth = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: true,
                error_message: None,
                stack_depth: depth,
            };
        }

        let mut updated_chats: Vec<String> = Vec::new();
        let outcome = {
            let mut guard = self.inner.lock().unwrap();
            let mut env_val = std::mem::take(&mut guard.env);
            let program_with_handler = format!("{trimmed} handle");

            match serialize::parse_input(&mut env_val, program_with_handler) {
                Ok(_) => {
                    env_val = TOKIO_RT.block_on(axiom::eval(env_val));
                    guard.env = env_val;
                    guard.history.push(HistoryEntry {
                        action_label: "Eval".to_string(),
                        kcats_source: trimmed.to_string(),
                    });

                    // Drain any items sent into conversation Handoff pipes via `📮`!
                    updated_chats.extend(drain_chat_receivers(&mut guard));

                    // Handle sentinel `[[_subverse_op "checkout"] [items <list>]]` produced by `checkout`
                    if let Some(checkout_err_or_chat) =
                        process_checkout_sentinel(&mut guard, &chat_id)
                    {
                        match checkout_err_or_chat {
                            Ok(cid) => updated_chats.push(cid),
                            Err(msg) => {
                                let depth = guard.env.stack.len() as u32;
                                return EvalOutcome {
                                    ok: false,
                                    error_message: Some(msg),
                                    stack_depth: depth,
                                };
                            }
                        }
                    }

                    let err_msg = match guard.env.stack.front() {
                        Some(Item::Error(e)) => Some(format!("{e:?}")),
                        _ => None,
                    };
                    let depth = guard.env.stack.len() as u32;
                    EvalOutcome {
                        ok: err_msg.is_none(),
                        error_message: err_msg,
                        stack_depth: depth,
                    }
                }
                Err(e) => {
                    let depth = env_val.stack.len() as u32;
                    guard.env = env_val;
                    EvalOutcome {
                        ok: false,
                        error_message: Some(format!("{e:?}")),
                        stack_depth: depth,
                    }
                }
            }
        };

        self.host.on_event(NodeEvent::StackChanged {
            depth: outcome.stack_depth,
        });
        for cid in updated_chats {
            self.host
                .on_event(NodeEvent::ConversationUpdated { chat_id: cid });
        }
        outcome
    }

    pub fn send_chat_message(&self, chat_id: String, text: String) {
        if chat_id == "workspace" {
            return;
        }
        let clean = text.trim();
        if clean.is_empty() {
            return;
        }
        let mut guard = self.inner.lock().unwrap();
        append_outbound_item_to_chat(&mut guard, &chat_id, clean.to_string().fit());
        drop(guard);
        self.host
            .on_event(NodeEvent::ConversationUpdated { chat_id });
    }

    /// Sends stack slot `slot_idx` into `chat_id` (used when dragging a stack pill into the conversation).
    /// Rejects `workspace` and non-stream pipes; serializes `StreamIn`/`StreamOut` as 32-byte IDs.
    pub fn send_stack_slot_to_chat(&self, slot_idx: u32, chat_id: String) -> EvalOutcome {
        if chat_id == "workspace" {
            let depth = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("Personal Workspace is REPL-only.".to_string()),
                stack_depth: depth,
            };
        }

        let (depth, ok, error_message) = {
            let mut guard = self.inner.lock().unwrap();
            let idx = slot_idx as usize;
            let mut vec = stack_to_vec(&guard.env);
            if idx >= vec.len() {
                (vec.len() as u32, false, Some("Invalid stack slot.".to_string()))
            } else {
                match serialize_for_conversation(vec[idx].clone()) {
                    Ok(wire_item) => {
                        vec.remove(idx);
                        set_stack_from_vec(&mut guard.env, vec);
                        append_outbound_item_to_chat(&mut guard, &chat_id, wire_item);
                        guard.history.push(HistoryEntry {
                            action_label: format!("Dragged stack item #{slot_idx} to {chat_id}"),
                            kcats_source: format!("\"{chat_id}\" chat-pipe 🔀 📮 •🗑️"),
                        });
                        (guard.env.stack.len() as u32, true, None)
                    }
                    Err(msg) => (vec.len() as u32, false, Some(msg)),
                }
            }
        };

        if ok {
            self.host.on_event(NodeEvent::StackChanged { depth });
            self.host
                .on_event(NodeEvent::ConversationUpdated { chat_id });
        }
        EvalOutcome {
            ok,
            error_message,
            stack_depth: depth,
        }
    }

    pub fn push_chat_pipe(&self, chat_id: String) {
        if chat_id == "workspace" {
            return;
        }
        let mut guard = self.inner.lock().unwrap();
        let Some(pipe) = guard
            .chats
            .get(&chat_id)
            .and_then(|c| c.outbound_pipe.clone())
        else {
            return;
        };

        guard.env.stack.push_front(Item::Handoff(Box::new(pipe)));
        guard.history.push(HistoryEntry {
            action_label: format!("Pushed {chat_id} outbound Pipe"),
            kcats_source: format!("\"{chat_id}\" chat-pipe"),
        });
        let depth = guard.env.stack.len() as u32;
        drop(guard);
        self.host.on_event(NodeEvent::StackChanged { depth });
    }

    /// Pure `kcats` manual selection: tapping `+` on an item pushes that single `Item` solo onto `ToS`.
    /// Building lists, streams, or sending to pipes is done explicitly on the stack via `🔳`, `🔀`, and `📮`.
    pub fn tap_item_handle(&self, handle: String) {
        let depth = {
            let mut guard = self.inner.lock().unwrap();
            let Some(item) = guard.handles.get(&handle).cloned() else {
                return;
            };
            guard.env.stack.push_front(item);
            guard.history.push(HistoryEntry {
                action_label: "Pushed item onto ToS".to_string(),
                kcats_source: handle,
            });
            guard.env.stack.len() as u32
        };
        self.host.on_event(NodeEvent::StackChanged { depth });
    }

    pub fn drop_slot(&self, index: u32) {
        let mut guard = self.inner.lock().unwrap();
        let idx = index as usize;
        let mut vec = stack_to_vec(&guard.env);
        if idx < vec.len() {
            vec.remove(idx);
            set_stack_from_vec(&mut guard.env, vec);
            guard.history.push(HistoryEntry {
                action_label: format!("Dropped slot #{index}"),
                kcats_source: if idx == 0 {
                    "🗑️".to_string()
                } else {
                    "•🗑️".to_string()
                },
            });
        }
        let depth = guard.env.stack.len() as u32;
        drop(guard);
        self.host.on_event(NodeEvent::StackChanged { depth });
    }

    pub fn reorder_stack(&self, from_idx: u32, to_idx: u32) {
        let mut guard = self.inner.lock().unwrap();
        let f = from_idx as usize;
        let t = to_idx as usize;
        let mut vec = stack_to_vec(&guard.env);
        if f < vec.len() && t <= vec.len() && f != t {
            let item = vec.remove(f);
            let insert_at = t.min(vec.len());
            vec.insert(insert_at, item);
            set_stack_from_vec(&mut guard.env, vec);
            guard.history.push(HistoryEntry {
                action_label: "Reordered stack".to_string(),
                kcats_source: if (f == 0 && t == 1) || (f == 1 && t == 0) {
                    "🔀".to_string()
                } else {
                    ";; stack reorder".to_string()
                },
            });
        }
        let depth = guard.env.stack.len() as u32;
        drop(guard);
        self.host.on_event(NodeEvent::StackChanged { depth });
    }

    /// Places `value_idx` at `ToS` (`0`) and `container_idx` at `NoS` (`1`), then executes real `kcats` `📮`!
    pub fn put_into(&self, value_idx: u32, container_idx: u32) {
        let ready = {
            let mut guard = self.inner.lock().unwrap();
            let v_i = value_idx as usize;
            let c_i = container_idx as usize;
            let mut vec = stack_to_vec(&guard.env);
            if v_i >= vec.len() || c_i >= vec.len() || v_i == c_i {
                false
            } else {
                let val = vec[v_i].clone();
                let container = vec[c_i].clone();
                if matches!(container, Item::StreamIn(_) | Item::Handoff(_))
                    && is_non_stream_pipe(&val)
                {
                    false
                } else {
                    // Remove higher index first so lower index stays valid
                    if v_i > c_i {
                        vec.remove(v_i);
                        vec.remove(c_i);
                    } else {
                        vec.remove(c_i);
                        vec.remove(v_i);
                    }
                    vec.insert(0, container);
                    vec.insert(0, val);
                    set_stack_from_vec(&mut guard.env, vec);
                    true
                }
            }
        };

        if ready {
            let _ = self.eval_kcats("workspace".to_string(), "📮".to_string());
        }
    }

    pub fn pay_invoice(&self, chat_id: String, invoice_id: String) -> bool {
        let mut bolt11_uri = String::new();
        {
            let mut guard = self.inner.lock().unwrap();
            guard.next_msg_seq += 1;
            let rcpt_id = format!("m_{}", guard.next_msg_seq);
            let addr = guard.shipping_address.clone();

            let Some(room) = guard.chats.get_mut(&chat_id) else {
                return false;
            };
            for msg in room.messages.iter_mut() {
                if let Some(entries) = extract_assoc_entries(&msg.item) {
                    let is_inv = entries
                        .get("type")
                        .and_then(item_as_str)
                        .map(|t| t.eq_ignore_ascii_case("invoice"))
                        .unwrap_or(false);
                    let id_matches = entries.get("id").and_then(item_as_str).as_deref()
                        == Some(invoice_id.as_str());
                    if is_inv && id_matches {
                        let b11 = entries
                            .get("bolt11")
                            .and_then(item_as_str)
                            .unwrap_or_default();
                        bolt11_uri = format!("lightning:{b11}");
                        let mut updated: Vec<(assoc::KeyItem, Item)> = Vec::new();
                        for (k, v) in entries.iter() {
                            if k == "paid?" {
                                continue;
                            }
                            if let Ok(ki) = assoc::KeyItem::try_derive(k.as_str()) {
                                updated.push((ki, v.clone()));
                            }
                        }
                        updated.push((assoc::KeyItem::try_derive("paid?").unwrap(), true.fit()));
                        msg.item = assoc::Association::derive_iter(updated).fit();
                    }
                }
            }
            room.messages.push(StoredMessage {
                id: rcpt_id,
                sender_label: "Joe's Shoes".to_string(),
                from_me: false,
                is_system: false,
                item: format!("Payment confirmed! Order #{invoice_id} shipping to {addr}.").fit(),
            });
            guard.history.push(HistoryEntry {
                action_label: format!("Paid invoice {invoice_id}"),
                kcats_source: format!("\"{invoice_id}\" pay"),
            });
        }

        if !bolt11_uri.is_empty() {
            let _ = self.host.launch_payment_uri(bolt11_uri);
        }
        self.host
            .on_event(NodeEvent::ConversationUpdated { chat_id });
        true
    }
}

fn append_outbound_item_to_chat(guard: &mut SessionInner, chat_id: &str, item: Item) {
    guard.next_msg_seq += 1;
    let msg_id = format!("m_{}", guard.next_msg_seq);
    guard.next_msg_seq += 1;
    let reply_id = format!("m_{}", guard.next_msg_seq);

    let preview_str = match &item {
        Item::String(s) => (**s).clone(),
        other => {
            if let Some(entries) = extract_assoc_entries(other) {
                if entries
                    .get("type")
                    .and_then(item_as_str)
                    .map(|t| t.eq_ignore_ascii_case("stream"))
                    .unwrap_or(false)
                {
                    let sid = entries
                        .get("id")
                        .and_then(mapper::resolve_stream_id_field)
                        .unwrap_or_default();
                    let (title, _, _) = mapper::inspect_stream_contents(&sid, None, None);
                    format!("Shared stream: {title}")
                } else {
                    other.emit()
                }
            } else {
                other.emit()
            }
        }
    };

    if let Some(room) = guard.chats.get_mut(chat_id) {
        room.preview_update(&preview_str);
        room.messages.push(StoredMessage {
            id: msg_id,
            sender_label: "You".to_string(),
            from_me: true,
            is_system: false,
            item,
        });

        if chat_id == "llm" {
            let q = parse_kcats_literal(
                "[[[p? Photo [[evening \"Sat Night\"]]]] [p?] graph-query [[p] 🔍] 🚜 ▶️]",
            );
            room.messages.push(StoredMessage {
                id: reply_id,
                sender_label: "Assistant".to_string(),
                from_me: false,
                is_system: false,
                item: q,
            });
        }
    }
}

fn drain_chat_receivers(guard: &mut SessionInner) -> Vec<String> {
    let mut pending: Vec<(String, Item)> = Vec::new();
    for (cid, room) in guard.chats.iter() {
        if let Some(ref rx) = room.outbound_rx {
            while let Ok(raw_item) = rx.try_recv() {
                if let Ok(wire_item) = serialize_for_conversation(raw_item) {
                    pending.push((cid.clone(), wire_item));
                }
            }
        }
    }
    let mut touched = Vec::new();
    for (cid, wire_item) in pending {
        append_outbound_item_to_chat(guard, &cid, wire_item);
        if !touched.contains(&cid) {
            touched.push(cid);
        }
    }
    touched
}

fn process_checkout_sentinel(
    guard: &mut SessionInner,
    active_chat_id: &str,
) -> Option<Result<String, String>> {
    let tos = guard.env.stack.front()?.clone();
    let entries = extract_assoc_entries(&tos)?;
    if entries.get("_subverse_op").and_then(item_as_str).as_deref() != Some("checkout") {
        return None;
    }

    // Pop the sentinel off ToS
    guard.env.stack.pop_front();
    let items_val = entries.get("items")?.clone();

    let Item::List(list) = items_val else {
        // Restore item if somehow not a list
        guard.env.stack.push_front(items_val);
        return Some(Err(
            "checkout expects a list of products on ToS (use 🔳 and 📮 to build a list)."
                .to_string(),
        ));
    };

    if extract_assoc_entries(&Item::List(list.clone())).is_some() {
        guard.env.stack.push_front(Item::List(list));
        return Some(Err(
            "checkout expects a list of products on ToS, not a single association (push 🔳, swap 🔀, and 📮 put items into the list first)."
                .to_string(),
        ));
    }

    let mut chosen_names = Vec::new();
    let mut total_usd: i64 = 0;

    for elem in list.iter() {
        if let Some(e) = extract_assoc_entries(elem) {
            let is_prod = e
                .get("type")
                .and_then(item_as_str)
                .map(|t| t.eq_ignore_ascii_case("product"))
                .unwrap_or(false);
            if is_prod {
                let name = e
                    .get("name")
                    .and_then(item_as_str)
                    .unwrap_or_else(|| "Item".to_string());
                let price = e.get("price").and_then(mapper::item_as_i64).unwrap_or(180);
                chosen_names.push(format!("{name} (${price})"));
                total_usd += price;
            }
        }
    }

    if chosen_names.is_empty() {
        guard.env.stack.push_front(Item::List(list));
        return Some(Err(
            "ToS list contains no store Product items to check out.".to_string(),
        ));
    }

    let target_chat = if guard.chats.contains_key(active_chat_id) && active_chat_id != "workspace" {
        active_chat_id.to_string()
    } else {
        "shoes".to_string()
    };

    let addr = guard.shipping_address.clone();
    let summary = chosen_names.join(" + ");
    guard.next_msg_seq += 1;
    let ord_msg_id = format!("m_{}", guard.next_msg_seq);
    guard.next_msg_seq += 1;
    let inv_msg_id = format!("m_{}", guard.next_msg_seq);
    let inv_id = format!("inv_{}", guard.next_msg_seq);

    let inv_item: Item = assoc::Association::derive_iter([
        (fit!("type"), fit!("Invoice")),
        (fit!("id"), inv_id.fit()),
        (fit!("amount_usd"), Item::Int(total_usd)),
        (fit!("sats"), Item::Int(total_usd * 1020)),
        (
            fit!("bolt11"),
            format!("lnbc{}0n1psubverse", total_usd * 1020).fit(),
        ),
        (fit!("memo"), summary.clone().fit()),
        (fit!("shipping"), addr.clone().fit()),
        (fit!("paid?"), false.fit()),
    ])
    .fit();

    if let Some(room) = guard.chats.get_mut(&target_chat) {
        room.preview_update(&format!("Invoice: ${total_usd}.00"));
        room.messages.push(StoredMessage {
            id: ord_msg_id,
            sender_label: "You".to_string(),
            from_me: true,
            is_system: false,
            item: format!("Order: {summary} · Ship to {addr}").fit(),
        });
        room.messages.push(StoredMessage {
            id: inv_msg_id,
            sender_label: "Joe's Shoes".to_string(),
            from_me: false,
            is_system: false,
            item: inv_item,
        });
    }

    Some(Ok(target_chat))
}

impl ChatRoom {
    fn preview_update(&mut self, text: &str) {
        self.summary.preview = text.chars().take(52).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct MockHost;
    impl PlatformHost for MockHost {
        fn network_state(&self) -> HostNetworkState {
            HostNetworkState {
                online: true,
                metered: false,
                saver: false,
                kind: Some("wifi".to_string()),
            }
        }
        fn power_state(&self) -> HostPowerState {
            HostPowerState {
                source: "battery".to_string(),
                level: Some(77),
                charging: false,
                saver: false,
            }
        }
        fn secure_get(&self, _key: String) -> Option<Vec<u8>> {
            None
        }
        fn secure_set(&self, _key: String, _value: Vec<u8>) -> bool {
            true
        }
        fn set_multicast_lock(&self, _enabled: bool) {}
        fn launch_payment_uri(&self, _uri: String) -> bool {
            true
        }
        fn on_event(&self, _event: NodeEvent) {}
    }

    #[test]
    fn subverse_real_streams_solo_cart_and_drag_serialization() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_core_test_{unique_ns}.db"));
        std::env::set_var("KCATS_DB", &db_path);

        let node = SubverseNode::new(
            cache_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            Arc::new(MockHost),
        );

        // 1. Platform watch-pipe works; non-stream pipe is marked `can_send_to_chat == false`
        let res = node.eval_kcats("workspace".to_string(), "platform [power] 🔍".to_string());
        assert!(res.ok);
        let strip = node.stack_strip();
        assert_eq!(strip[0].type_name, "Pipe");
        assert!(!strip[0].can_send_to_chat);
        let rejected = node.send_stack_slot_to_chat(0, "party".to_string());
        assert!(!rejected.ok);
        assert_eq!(node.stack_strip().len(), 1);

        let res_take = node.eval_kcats("workspace".to_string(), "📤 •🗑️ [level] 🔍".to_string());
        assert!(res_take.ok);
        assert_eq!(node.stack_strip()[0].summary, "77");
        node.drop_slot(0);

        // 2. Real `photos` GraphStore query + real `new-stream` taking title off the stack
        let ph_res = node.eval_kcats("workspace".to_string(), "photos".to_string());
        assert!(ph_res.ok, "photos failed: {:?}", ph_res.error_message);
        let tree = node.inspect_slot(0).expect("photos UiTree");
        let photo_handles: Vec<String> = tree
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                UiKind::Image { .. } => n.item_handle.clone(),
                _ => None,
            })
            .collect();
        assert_eq!(photo_handles.len(), 5);
        node.drop_slot(0);

        // Create a stream named "Lakeside Campfire" (NOT hardcoded "Saturday Party"!)
        node.eval_kcats(
            "workspace".to_string(),
            "\"Lakeside Campfire\" new-stream".to_string(),
        );
        let stream_pill = &node.stack_strip()[0];
        assert_eq!(stream_pill.type_name, "Stream");
        assert_eq!(stream_pill.summary, "Lakeside Campfire");
        assert!(stream_pill.can_send_to_chat);

        // Push a photo solo onto ToS and `📮` put it into the StreamIn pipe beneath it
        node.tap_item_handle(photo_handles[0].clone());
        assert_eq!(node.stack_strip().len(), 2);
        let put_res = node.eval_kcats("workspace".to_string(), "📮".to_string());
        assert!(put_res.ok);
        assert_eq!(node.stack_strip().len(), 1);

        // Drag/send the StreamIn from stack into "party": serializes as 32-byte ID and resolves metadata + items!
        let drag_res = node.send_stack_slot_to_chat(0, "party".to_string());
        assert!(drag_res.ok);
        assert_eq!(node.stack_strip().len(), 0);

        let party_msgs = node.timeline_messages("party".to_string());
        assert_eq!(party_msgs.len(), 3);
        let last_tree = &party_msgs[2].content;
        match &last_tree.nodes[last_tree.root as usize].kind {
            UiKind::StreamView {
                title, substreams, ..
            } => {
                assert_eq!(title, "Lakeside Campfire");
                assert_eq!(substreams.len(), 1);
            }
            other => panic!("Expected StreamView, got {other:?}"),
        }

        // 3. Shoe shopping the pure `kcats` way: solo items -> `🔳` + `📮` -> `checkout`
        let shoes_msgs = node.timeline_messages("shoes".to_string());
        let catalog_tree = &shoes_msgs[1].content;
        let prod_handles: Vec<String> = catalog_tree
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                UiKind::AssociationCard { .. } => n.item_handle.clone(),
                _ => None,
            })
            .collect();
        assert_eq!(prod_handles.len(), 3);

        // Tap 2 shoes: they land solo on the stack (not in a hidden cart!)
        node.tap_item_handle(prod_handles[0].clone());
        node.tap_item_handle(prod_handles[1].clone());
        assert_eq!(node.stack_strip().len(), 2);
        // `checkout` is NOT suggested yet because ToS is a solo Product, not a List!
        assert!(!node
            .suggested_words("shoes".to_string())
            .iter()
            .any(|w| w.word == "checkout"));

        // Build a list using `🔳` and `📮` (`put_into` or REPL `🔳 🔀 📮 🔀 📮`)
        let list_res = node.eval_kcats("shoes".to_string(), "🔳 🔀 📮 🔀 📮".to_string());
        assert!(list_res.ok);
        assert_eq!(node.stack_strip().len(), 1);
        assert_eq!(node.stack_strip()[0].type_name, "List");

        // Now `checkout` IS suggested via `[spec [[[list items]] ...]]`!
        assert!(node
            .suggested_words("shoes".to_string())
            .iter()
            .any(|w| w.word == "checkout"));

        let co_res = node.eval_kcats("shoes".to_string(), "checkout".to_string());
        assert!(co_res.ok, "checkout failed: {:?}", co_res.error_message);
        assert_eq!(node.stack_strip().len(), 0);
        let shoes_after = node.timeline_messages("shoes".to_string());
        assert_eq!(shoes_after.len(), 4); // s_1, s_2, Order, Invoice
    }
}
