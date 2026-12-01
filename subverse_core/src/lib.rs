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
use kcats::types::container::pipe::platform::{
    NetworkSnapshot, PlatformStateHub, PowerSnapshot,
};
use kcats::types::container::List;
use kcats::types::Item;
use mapper::{extract_assoc_entries, item_as_str, ArenaBuilder};
use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::runtime::Runtime;

uniffi::setup_scaffolding!();

static TOKIO_RT: Lazy<Runtime> =
    Lazy::new(|| Runtime::new().expect("Failed to initialize Tokio runtime"));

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
}

struct SessionInner {
    env: Environment,
    chats: HashMap<String, ChatRoom>,
    chat_order: Vec<String>,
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

fn seed_demo_chats() -> (Vec<String>, HashMap<String, ChatRoom>) {
    let order = vec![
        "workspace".to_string(),
        "party".to_string(),
        "llm".to_string(),
        "shoes".to_string(),
    ];
    let mut map = HashMap::new();

    map.insert(
        "workspace".to_string(),
        ChatRoom {
            summary: ConversationSummary {
                chat_id: "workspace".to_string(),
                display_name: "Personal Workspace".to_string(),
                avatar_glyph: "🗂️".to_string(),
                is_anonymous: false,
                provenance: "Private scratchpad over local subverse.db".to_string(),
                preview: "Browse local streams, curate lists & build weaves".to_string(),
            },
            messages: vec![StoredMessage {
                id: "w_0".to_string(),
                sender_label: "System".to_string(),
                from_me: false,
                is_system: true,
                item: "Tap starter words below (photos, 🔳) or evaluate kcats directly."
                    .to_string()
                    .fit(),
            }],
        },
    );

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
        },
    );

    let llm_prog = parse_kcats_literal(
        "[[[p? Photo [[evening \"Sat Night\"]]]] [[photo p?]] graph-query]",
    );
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
        },
    );

    (order, map)
}

fn demo_photos_collection() -> Item {
    parse_kcats_literal(
        r#"[[[type Photo] [id "ph_1"] [stream_id "sub_a81"] [title "Backyard String Lights"] [author "Alice"] [size_bytes 3200000] [reshare? ✅]]
            [[type Photo] [id "ph_2"] [stream_id "sub_b19"] [title "Wood-Fired Pizza"] [author "Bob"] [size_bytes 4100000] [reshare? ✅]]
            [[type Photo] [id "ph_3"] [stream_id "sub_m04"] [title "Patio Toast"] [author "You"] [size_bytes 3800000] [reshare? ✅]]
            [[type Photo] [id "ph_4"] [stream_id "sub_a99"] [title "Karaoke Duet"] [author "Alice"] [size_bytes 2900000] [reshare? 🔳]]
            [[type Photo] [id "ph_5"] [stream_id "sub_b24"] [title "Midnight Bonfire"] [author "Bob"] [size_bytes 3500000] [reshare? ✅]]]"#,
    )
}

#[uniffi::export]
impl SubverseNode {
    #[uniffi::constructor]
    pub fn new(cache_path: String, db_path: String, host: Arc<dyn PlatformHost>) -> Arc<Self> {
        let init_net = to_net_snapshot(&host.network_state());
        let init_pow = to_power_snapshot(&host.power_state());
        let state_hub = Arc::new(PlatformStateHub::new(init_net, init_pow));

        let cache = Cache::new(PathBuf::from(cache_path)).expect("valid kcats stdlib cache path");
        PlatformConfig::init_with_hub(PathBuf::from(db_path), cache, state_hub.clone())
            .expect("PlatformConfig init");

        let env = Environment::default();
        let (chat_order, chats) = seed_demo_chats();

        Arc::new(Self {
            host,
            state_hub,
            inner: Mutex::new(SessionInner {
                env,
                chats,
                chat_order,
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
                    ..
                } = *guard;
                let mut builder = ArenaBuilder {
                    nodes: Vec::new(),
                    handle_registry: handles,
                    next_handle_seq,
                    stack_items: &stack_snapshot,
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
            .map(|(idx, item)| mapper::summarize_stack_item(idx as u32, item))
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
            ..
        } = *guard;
        let mut builder = ArenaBuilder {
            nodes: Vec::new(),
            handle_registry: handles,
            next_handle_seq,
            stack_items: &stack_snapshot,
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

        match trimmed {
            "photos" => {
                let mut guard = self.inner.lock().unwrap();
                guard.env.stack.push_front(demo_photos_collection());
                guard.history.push(HistoryEntry {
                    action_label: "Loaded local DB photos".to_string(),
                    kcats_source: "photos".to_string(),
                });
                let depth = guard.env.stack.len() as u32;
                drop(guard);
                self.host.on_event(NodeEvent::StackChanged { depth });
                return EvalOutcome {
                    ok: true,
                    error_message: None,
                    stack_depth: depth,
                };
            }
            "new-stream" => return self.create_stream_from_tos(),
            "checkout" => return self.execute_shoe_checkout(&chat_id),
            "📮" => {
                let handled = {
                    let guard = self.inner.lock().unwrap();
                    let sv = stack_to_vec(&guard.env);
                    if sv.len() >= 2 {
                        extract_assoc_entries(&sv[1])
                            .and_then(|e| e.get("type").and_then(item_as_str))
                            .map(|t| t.eq_ignore_ascii_case("stream") || t.eq_ignore_ascii_case("pipe"))
                            .unwrap_or(false)
                    } else {
                        false
                    }
                };
                if handled {
                    self.put_into(0, 1);
                    let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                    return EvalOutcome {
                        ok: true,
                        error_message: None,
                        stack_depth: depth,
                    };
                }
            }
            _ => {}
        }

        let mut guard = self.inner.lock().unwrap();
        let mut env_val = std::mem::take(&mut guard.env);
        let program_with_handler = format!("{trimmed} handle");

        let outcome = match serialize::parse_input(&mut env_val, program_with_handler) {
            Ok(_) => {
                env_val = TOKIO_RT.block_on(axiom::eval(env_val));
                let err_msg = match env_val.stack.front() {
                    Some(Item::Error(e)) => Some(format!("{e:?}")),
                    _ => None,
                };
                guard.history.push(HistoryEntry {
                    action_label: "Eval".to_string(),
                    kcats_source: trimmed.to_string(),
                });
                let depth = env_val.stack.len() as u32;
                guard.env = env_val;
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
        };
        let depth = outcome.stack_depth;
        drop(guard);
        self.host.on_event(NodeEvent::StackChanged { depth });
        outcome
    }

    pub fn send_chat_message(&self, chat_id: String, text: String) {
        let clean = text.trim();
        if clean.is_empty() {
            return;
        }
        let mut guard = self.inner.lock().unwrap();
        guard.next_msg_seq += 1;
        let msg_id = format!("m_{}", guard.next_msg_seq);
        guard.next_msg_seq += 1;
        let reply_id = format!("m_{}", guard.next_msg_seq);

        if let Some(room) = guard.chats.get_mut(&chat_id) {
            room.preview_update(clean);
            room.messages.push(StoredMessage {
                id: msg_id,
                sender_label: "You".to_string(),
                from_me: true,
                is_system: false,
                item: clean.to_string().fit(),
            });

            if chat_id == "llm" {
                let q = parse_kcats_literal(
                    "[[[p? Photo [[evening \"Sat Night\"]]]] [[photo p?]] graph-query]",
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
        drop(guard);
        self.host
            .on_event(NodeEvent::ConversationUpdated { chat_id });
    }

    pub fn push_chat_pipe(&self, chat_id: String) {
        let mut guard = self.inner.lock().unwrap();
        let chat_name = guard
            .chats
            .get(&chat_id)
            .map(|c| c.summary.display_name.clone())
            .unwrap_or_else(|| chat_id.clone());

        let pipe_assoc: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("Pipe")),
            (fit!("chat_id"), chat_id.clone().fit()),
            (fit!("title"), chat_name.clone().fit()),
            (fit!("target"), chat_name.fit()),
        ])
        .fit();

        guard.env.stack.push_front(pipe_assoc);
        guard.history.push(HistoryEntry {
            action_label: "Opened outbound chat Pipe".to_string(),
            kcats_source: format!("\"{chat_id}\" chat-pipe"),
        });
        let depth = guard.env.stack.len() as u32;
        drop(guard);
        self.host.on_event(NodeEvent::StackChanged { depth });
    }

    pub fn tap_item_handle(&self, handle: String) {
        let item_opt = {
            let guard = self.inner.lock().unwrap();
            guard.handles.get(&handle).cloned()
        };
        let Some(item) = item_opt else {
            return;
        };

        let action_kind = {
            let guard = self.inner.lock().unwrap();
            let tos_opt = guard.env.stack.front().cloned();
            match tos_opt {
                Some(Item::Nothing) => "into_empty_list",
                Some(ref tos) if matches!(tos, Item::List(_)) && extract_assoc_entries(tos).is_none() => {
                    "into_list"
                }
                Some(ref tos) => {
                    let is_stream = extract_assoc_entries(tos)
                        .and_then(|e| e.get("type").and_then(item_as_str))
                        .map(|t| t.eq_ignore_ascii_case("stream"))
                        .unwrap_or(false);
                    if is_stream && tos != &item {
                        "into_stream"
                    } else {
                        "push_or_toggle"
                    }
                }
                None => "push_or_toggle",
            }
        };

        match action_kind {
            "into_empty_list" => {
                let mut guard = self.inner.lock().unwrap();
                guard.env.stack.pop_front();
                let new_list: Item = List::derive_iter([item]).fit();
                guard.env.stack.push_front(new_list);
                guard.history.push(HistoryEntry {
                    action_label: "Appended into ToS List".to_string(),
                    kcats_source: "📮".to_string(),
                });
            }
            "into_list" => {
                let mut guard = self.inner.lock().unwrap();
                if let Some(Item::List(l)) = guard.env.stack.pop_front() {
                    let mut vec: Vec<Item> = l.iter().cloned().collect();
                    if let Some(pos) = vec.iter().position(|x| x == &item) {
                        vec.remove(pos);
                    } else {
                        vec.push(item);
                    }
                    let updated: Item = List::derive_iter(vec).fit();
                    guard.env.stack.push_front(updated);
                    guard.history.push(HistoryEntry {
                        action_label: "Updated ToS List".to_string(),
                        kcats_source: "📮".to_string(),
                    });
                }
            }
            "into_stream" => {
                let mut guard = self.inner.lock().unwrap();
                guard.env.stack.push_front(item);
                drop(guard);
                self.put_into(0, 1);
                return;
            }
            _ => {
                let mut guard = self.inner.lock().unwrap();
                let mut vec = stack_to_vec(&guard.env);
                if let Some(pos) = vec.iter().position(|x| x == &item) {
                    vec.remove(pos);
                    guard.history.push(HistoryEntry {
                        action_label: "Removed item from stack".to_string(),
                        kcats_source: "🗑️".to_string(),
                    });
                } else {
                    vec.insert(0, item);
                    guard.history.push(HistoryEntry {
                        action_label: "Pushed item onto stack".to_string(),
                        kcats_source: handle,
                    });
                }
                set_stack_from_vec(&mut guard.env, vec);
            }
        }

        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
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

    pub fn put_into(&self, value_idx: u32, container_idx: u32) {
        let mut notify_chat: Option<String> = None;
        {
            let mut guard = self.inner.lock().unwrap();
            let v_i = value_idx as usize;
            let c_i = container_idx as usize;
            let mut vec = stack_to_vec(&guard.env);
            if v_i >= vec.len() || c_i >= vec.len() || v_i == c_i {
                return;
            }

            let val = vec[v_i].clone();
            let container = vec[c_i].clone();

            if matches!(container, Item::Nothing) {
                vec[c_i] = List::derive_iter([val]).fit();
                vec.remove(v_i);
                set_stack_from_vec(&mut guard.env, vec);
                guard.history.push(HistoryEntry {
                    action_label: "Put item into List".to_string(),
                    kcats_source: "📮".to_string(),
                });
            } else if let Some(c_entries) = extract_assoc_entries(&container) {
                let c_type = c_entries
                    .get("type")
                    .and_then(item_as_str)
                    .unwrap_or_default()
                    .to_lowercase();

                if c_type == "stream" {
                    let mut subs: Vec<Item> = match c_entries.get("substreams") {
                        Some(Item::List(l)) => l.iter().cloned().collect(),
                        _ => Vec::new(),
                    };
                    let new_sub = item_to_substream_entry(&val);
                    let new_sid = extract_assoc_entries(&new_sub)
                        .and_then(|e| e.get("stream_id").and_then(item_as_str));
                    let already_sealed = subs.iter().any(|existing| {
                        extract_assoc_entries(existing)
                            .and_then(|e| e.get("stream_id").and_then(item_as_str))
                            == new_sid
                    });
                    if !already_sealed {
                        subs.push(new_sub);
                    }
                    let title = c_entries
                        .get("title")
                        .and_then(item_as_str)
                        .unwrap_or_else(|| "Saturday Party".to_string());
                    let sid = c_entries
                        .get("id")
                        .and_then(item_as_str)
                        .unwrap_or_else(|| "strm_party".to_string());
                    vec[c_i] = assoc::Association::derive_iter([
                        (fit!("type"), fit!("Stream")),
                        (fit!("id"), sid.fit()),
                        (fit!("title"), title.fit()),
                        (fit!("substreams"), List::derive_iter(subs).fit()),
                    ])
                    .fit();
                    vec.remove(v_i);
                    set_stack_from_vec(&mut guard.env, vec);
                    guard.history.push(HistoryEntry {
                        action_label: "Sealed item into append-only Stream".to_string(),
                        kcats_source: "📮".to_string(),
                    });
                } else if c_type == "pipe" {
                    let dest_chat = c_entries
                        .get("chat_id")
                        .and_then(item_as_str)
                        .unwrap_or_else(|| "party".to_string());
                    vec.remove(v_i);
                    set_stack_from_vec(&mut guard.env, vec);
                    guard.next_msg_seq += 1;
                    let msg_id = format!("m_{}", guard.next_msg_seq);
                    if let Some(room) = guard.chats.get_mut(&dest_chat) {
                        room.messages.push(StoredMessage {
                            id: msg_id,
                            sender_label: "You".to_string(),
                            from_me: true,
                            is_system: false,
                            item: val,
                        });
                    }
                    guard.history.push(HistoryEntry {
                        action_label: format!("Sent item via {dest_chat} Pipe"),
                        kcats_source: "📮".to_string(),
                    });
                    notify_chat = Some(dest_chat);
                }
            } else if let Item::List(ref l) = container {
                let mut items: Vec<Item> = l.iter().cloned().collect();
                items.push(val);
                vec[c_i] = List::derive_iter(items).fit();
                vec.remove(v_i);
                set_stack_from_vec(&mut guard.env, vec);
                guard.history.push(HistoryEntry {
                    action_label: "Put item into List".to_string(),
                    kcats_source: "📮".to_string(),
                });
            }
        }

        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        self.host.on_event(NodeEvent::StackChanged { depth });
        if let Some(cid) = notify_chat {
            self.host
                .on_event(NodeEvent::ConversationUpdated { chat_id: cid });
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
                    let id_matches = entries
                        .get("id")
                        .and_then(item_as_str)
                        .as_deref()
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

    fn create_stream_from_tos(&self) -> EvalOutcome {
        let mut guard = self.inner.lock().unwrap();
        let mut subs: Vec<Item> = Vec::new();
        let tos_opt = guard.env.stack.front().cloned();
        if let Some(ref tos) = tos_opt {
            if let Item::List(l) = tos {
                if extract_assoc_entries(tos).is_none() {
                    guard.env.stack.pop_front();
                    for elem in l.iter() {
                        subs.push(item_to_substream_entry(elem));
                    }
                }
            }
        }
        let stream_assoc: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("Stream")),
            (fit!("id"), "strm_party_2026".to_string().fit()),
            (fit!("title"), "Saturday Party".to_string().fit()),
            (fit!("substreams"), List::derive_iter(subs).fit()),
        ])
        .fit();
        guard.env.stack.push_front(stream_assoc);
        guard.history.push(HistoryEntry {
            action_label: "Created append-only Stream".to_string(),
            kcats_source: "default-peer stream-create 🔀 [📮] 🪜 ▶️".to_string(),
        });
        let depth = guard.env.stack.len() as u32;
        drop(guard);
        self.host.on_event(NodeEvent::StackChanged { depth });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    fn execute_shoe_checkout(&self, chat_id: &str) -> EvalOutcome {
        let mut guard = self.inner.lock().unwrap();
        let mut kept: Vec<Item> = Vec::new();
        let mut chosen_names: Vec<String> = Vec::new();
        let mut total_usd: i64 = 0;

        for it in stack_to_vec(&guard.env).iter() {
            let prod_info = extract_assoc_entries(it).and_then(|e| {
                let is_prod = e
                    .get("type")
                    .and_then(item_as_str)
                    .map(|t| t.eq_ignore_ascii_case("product"))
                    .unwrap_or(false);
                if is_prod {
                    let name = e
                        .get("name")
                        .and_then(item_as_str)
                        .unwrap_or_else(|| "Shoes".to_string());
                    let price = e.get("price").and_then(mapper::item_as_i64).unwrap_or(180);
                    Some((name, price))
                } else {
                    None
                }
            });
            if let Some((n, p)) = prod_info {
                chosen_names.push(format!("{n} (${p})"));
                total_usd += p;
            } else {
                kept.push(it.clone());
            }
        }

        if chosen_names.is_empty() {
            let depth = guard.env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("No products on stack".to_string()),
                stack_depth: depth,
            };
        }

        set_stack_from_vec(&mut guard.env, kept);
        let addr = guard.shipping_address.clone();
        let summary = chosen_names.join(" + ");
        guard.next_msg_seq += 1;
        let ord_msg_id = format!("m_{}", guard.next_msg_seq);
        guard.next_msg_seq += 1;
        let inv_msg_id = format!("m_{}", guard.next_msg_seq);
        let inv_id = format!("inv_{}", guard.next_msg_seq);

        let inv_item: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("Invoice")),
            (fit!("id"), inv_id.clone().fit()),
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

        if let Some(room) = guard.chats.get_mut(chat_id) {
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

        guard.history.push(HistoryEntry {
            action_label: "Submitted checkout order".to_string(),
            kcats_source: "pair my-shipping-address checkout".to_string(),
        });
        let depth = guard.env.stack.len() as u32;
        drop(guard);
        self.host.on_event(NodeEvent::StackChanged { depth });
        self.host.on_event(NodeEvent::ConversationUpdated {
            chat_id: chat_id.to_string(),
        });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }
}

impl ChatRoom {
    fn preview_update(&mut self, text: &str) {
        self.summary.preview = text.chars().take(48).collect();
    }
}

fn item_to_substream_entry(item: &Item) -> Item {
    if let Some(e) = extract_assoc_entries(item) {
        let sid = e
            .get("stream_id")
            .or_else(|| e.get("id"))
            .and_then(item_as_str)
            .unwrap_or_else(|| "sub_item".to_string());
        let title = e
            .get("title")
            .or_else(|| e.get("name"))
            .and_then(item_as_str)
            .unwrap_or_else(|| sid.clone());
        let author = e
            .get("author")
            .and_then(item_as_str)
            .unwrap_or_else(|| "You".to_string());
        let sz = e
            .get("size_bytes")
            .and_then(mapper::item_as_i64)
            .unwrap_or(3_000_000);
        let reshare = e.get("reshare?").map(mapper::item_as_bool).unwrap_or(true);
        return assoc::Association::derive_iter([
            (fit!("stream_id"), sid.fit()),
            (fit!("title"), title.fit()),
            (fit!("author"), author.fit()),
            (fit!("size_bytes"), Item::Int(sz)),
            (fit!("reshare?"), reshare.fit()),
            (fit!("include_key?"), reshare.fit()),
        ])
        .fit();
    }
    assoc::Association::derive_iter([
        (fit!("stream_id"), "sub_literal".to_string().fit()),
        (fit!("title"), item.emit().fit()),
        (fit!("author"), "You".to_string().fit()),
        (fit!("size_bytes"), Item::Int(1024)),
        (fit!("reshare?"), true.fit()),
        (fit!("include_key?"), true.fit()),
    ])
    .fit()
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn subverse_node_platform_bridge_and_spec_put_semantics() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let db_path = std::env::temp_dir().join("subverse_core_test.db");

        let node = SubverseNode::new(
            cache_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            Arc::new(MockHost),
        );

        let res = node.eval_kcats(
            "workspace".to_string(),
            "platform [power] 🔍 📤 •🗑️ [level] 🔍".to_string(),
        );
        assert!(res.ok);
        let strip = node.stack_strip();
        assert_eq!(strip[0].summary, "77");
        node.drop_slot(0);

        node.eval_kcats("workspace".to_string(), "photos".to_string());
        let tree = node.inspect_slot(0).expect("photos UiTree");
        let first_photo_handle = tree
            .nodes
            .iter()
            .find_map(|n| match &n.kind {
                UiKind::Image { .. } => n.item_handle.clone(),
                _ => None,
            })
            .expect("photo handle");

        node.eval_kcats("workspace".to_string(), "🔳".to_string());
        node.tap_item_handle(first_photo_handle);
        node.eval_kcats("workspace".to_string(), "new-stream".to_string());
        node.drop_slot(1);

        node.push_chat_pipe("party".to_string());
        let words_before_swap = node.suggested_words("party".to_string());
        assert!(!words_before_swap.iter().any(|w| w.word == "📮"));
        assert!(words_before_swap.iter().any(|w| w.word == "🔀"));

        node.eval_kcats("party".to_string(), "🔀".to_string());
        let words_after_swap = node.suggested_words("party".to_string());
        assert!(words_after_swap.iter().any(|w| w.word == "📮"));

        node.eval_kcats("party".to_string(), "📮".to_string());
        let party_msgs = node.timeline_messages("party".to_string());
        assert_eq!(party_msgs.len(), 3);
    }
}
