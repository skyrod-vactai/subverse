use crate::mapper::extract_assoc_entries;
use crate::ui_model::{
    SpecSlotCheck, StackBridge, SuggestedWord, WordCompletion, WordExample, WordModuleCount,
    WordSuggestionsResult,
};
use kcats::derivation::TryDerive;
use kcats::serialize::{self, Emit};
use kcats::stdlib_hashes;
use kcats::types::container::dictionary::{Entry, StackSpec};
use kcats::types::container::environment::{check_type, Environment};
use kcats::types::{Item, Word};
use kcats::{fit, list};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::OnceLock;

static MODULE_HASH_TO_STEM: OnceLock<HashMap<&'static [u8], &'static str>> = OnceLock::new();

fn module_stem_map() -> &'static HashMap<&'static [u8], &'static str> {
    MODULE_HASH_TO_STEM.get_or_init(stdlib_hashes::get_module_names)
}

/// Maps a module namespace + word name into a clean IDE module group.
pub fn module_display_name(ns: &[u8], word: Option<&str>, subverse_ns: Option<&[u8]>) -> String {
    if !ns.is_empty() && subverse_ns == Some(ns) {
        return "Subverse".to_string();
    }
    let Some(stem) = module_stem_map().get(ns).copied() else {
        return "Custom".to_string();
    };
    match stem {
        "stack-builtins" | "stack" | "motion-builtins" | "motion" => "Stack & Motion".to_string(),
        "collections-builtins" | "collections" => "Collections".to_string(),
        "execute-builtins" | "execute" => "Flow & Combinators".to_string(),
        "associations-builtins" | "associations" => "Associations".to_string(),
        "math-builtins" | "math" | "compare-builtins" | "compare" => "Math & Compare".to_string(),
        "boolean-builtins" => "Logic".to_string(),
        "strings-builtins" | "encode-builtins" | "encode" | "serialize-builtins" => {
            "Strings & Data".to_string()
        }
        "sets-builtins" => "Sets".to_string(),
        "pipes-builtins" | "pipes" | "time" => {
            if let Some(w) = word {
                if w.starts_with("graph-") || w.starts_with("cypher") {
                    return "Graph".to_string();
                }
                if w.starts_with("peer-")
                    || w.starts_with("stream-")
                    || w.starts_with("dht-")
                    || w.starts_with("root-")
                    || w == "default-peer"
                    || w == "identity-status"
                {
                    return "P2P & Streams".to_string();
                }
            }
            "Pipes & Time".to_string()
        }
        "crypto-builtins" | "crypto" => "Crypto".to_string(),
        "generators" => "Generators".to_string(),
        "dictionary-builtins" | "dictionary" | "environment-builtins" | "environment" => {
            "Dictionary & Env".to_string()
        }
        "errors-builtins" | "errors" | "debug" | "methods" => "Errors & Debug".to_string(),
        _ => "Custom".to_string(),
    }
}

/// Returns `true` when an item is a compiled `Program` or a non-association `List` that contains
/// at least one unquoted dictionary word (e.g. `[inc]`, `[2 *]`, `[[odd?] [positive?]]`), as
/// opposed to plain data lists like `[1 2 3]` or `["a" "b"]`.
pub fn looks_like_program(item: &Item, env: &Environment) -> bool {
    match item {
        Item::Program(_) => true,
        Item::List(l) if !l.is_empty() && extract_assoc_entries(item).is_none() => {
            l.iter().any(|el| match el {
                Item::Word(w) => !w.quoted && env.dictionary.get_entry(w).is_some(),
                Item::List(_) | Item::Program(_) => looks_like_program(el, env),
                _ => false,
            })
        }
        _ => false,
    }
}

#[derive(Clone, Debug)]
pub enum ProjectedSlot {
    Concrete(Item),
    Abstract(String),
}

impl ProjectedSlot {
    pub fn type_label(&self) -> String {
        match self {
            ProjectedSlot::Concrete(item) => concrete_type_label(item),
            ProjectedSlot::Abstract(t) => t.clone(),
        }
    }
}

fn concrete_type_label(item: &Item) -> String {
    match item {
        Item::Int(_) => "integer".to_string(),
        Item::Float(_) => "float".to_string(),
        Item::Char(_) => "character".to_string(),
        Item::Bytes(_) => "bytes".to_string(),
        Item::String(_) => "string".to_string(),
        Item::Word(_) => "word".to_string(),
        Item::List(_) | Item::Nothing => "list".to_string(),
        Item::Program(_) => "program".to_string(),
        Item::Set(_) => "set".to_string(),
        Item::Assoc(_) => "association".to_string(),
        Item::DictEntry(_) => "dict-entry".to_string(),
        Item::Words(_) => "words".to_string(),
        Item::Dictionary(_) => "dictionary".to_string(),
        Item::Env(_) => "environment".to_string(),
        Item::Error(_) => "error".to_string(),
        Item::Task(_) => "task".to_string(),
        Item::StreamIn(_) | Item::StreamOut(_) => "stream".to_string(),
        Item::Standard
        | Item::Handoff(_)
        | Item::Socket(_)
        | Item::ServerSocket(_)
        | Item::StaticFile(_)
        | Item::Time
        | Item::Timer(_)
        | Item::Watch(_) => "pipe".to_string(),
        Item::Builtin(_) => "builtin".to_string(),
    }
}

pub fn check_abstract_type(actual_type: &str, expected: &str) -> bool {
    if expected == "item" {
        return true;
    }
    match actual_type {
        "integer" => matches!(expected, "integer" | "number"),
        "float" => matches!(expected, "float" | "number"),
        "number" => matches!(expected, "number"),
        "character" => matches!(expected, "character"),
        "bytes" => matches!(
            expected,
            "bytes" | "ordered" | "sized" | "dispenser" | "receptacle"
        ),
        "string" => matches!(
            expected,
            "string" | "ordered" | "sized" | "dispenser" | "receptacle"
        ),
        "word" | "boolean" => matches!(expected, "word"),
        "pipe" => matches!(expected, "pipe" | "dispenser" | "receptacle"),
        "stream" => matches!(expected, "pipe" | "dispenser" | "receptacle"),
        "task" => matches!(expected, "pipe" | "dispenser"),
        "list" | "program" => matches!(
            expected,
            "list" | "program" | "ordered" | "sized" | "dispenser" | "receptacle"
        ),
        "set" => matches!(expected, "set" | "sized" | "dispenser" | "receptacle"),
        "dictionary" => matches!(
            expected,
            "dictionary" | "association" | "associative" | "sized" | "dispenser" | "receptacle"
        ),
        "error" => matches!(
            expected,
            "error" | "association" | "associative" | "sized" | "dispenser" | "receptacle"
        ),
        "environment" => matches!(
            expected,
            "environment" | "association" | "associative" | "sized" | "dispenser" | "receptacle"
        ),
        "association" | "associative" | "dict-entry" | "words" => matches!(
            expected,
            "association" | "associative" | "sized" | "dispenser" | "receptacle"
        ),
        "ordered" => matches!(expected, "ordered" | "sized" | "dispenser" | "receptacle"),
        "sized" => matches!(expected, "sized" | "dispenser" | "receptacle"),
        "dispenser" => matches!(expected, "dispenser"),
        "receptacle" => matches!(expected, "receptacle"),
        "item" => matches!(expected, "item"),
        _ => actual_type == expected,
    }
}

pub fn check_projected_type(slot: &ProjectedSlot, expected: &Word) -> bool {
    match slot {
        ProjectedSlot::Concrete(item) => {
            if expected.data.as_str() == "associative" {
                check_type(item, &fit!("association"))
            } else {
                check_type(item, expected)
            }
        }
        ProjectedSlot::Abstract(ty) => check_abstract_type(ty.as_str(), expected.data.as_str()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftToken {
    Bracketed(String),
    StringLit(String),
    Atom(String),
}

#[derive(Debug, Clone)]
pub struct DraftScan {
    pub top_level_tokens: Vec<DraftToken>,
    pub inner_tokens: Vec<DraftToken>,
    pub bracket_depth: usize,
    pub in_string: bool,
    pub in_comment: bool,
    pub trailing_prefix: String,
}

/// Scans `src` (the portion of the editor before the cursor) into complete tokens + trailing
/// incomplete prefix, accurately handling `"..."` escapes, `;;` comments, `#b64 "..."`, and `[...]`.
pub fn tokenize_kcats_draft(src: &str) -> DraftScan {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    let mut top_level_tokens: Vec<DraftToken> = Vec::new();
    let mut bracket_stack: Vec<usize> = Vec::new(); // byte starts of open `[`
    let mut inner_tokens_stack: Vec<Vec<DraftToken>> = Vec::new();
    let mut in_string = false;
    let mut in_comment = false;
    let mut trailing_prefix = String::new();

    let push_token = |tok: DraftToken,
                      top: &mut Vec<DraftToken>,
                      inner_stack: &mut Vec<Vec<DraftToken>>| {
        if let Some(last) = inner_stack.last_mut() {
            last.push(tok);
        } else {
            top.push(tok);
        }
    };

    while i < len {
        let ch = src[i..].chars().next().unwrap();
        let ch_len = ch.len_utf8();

        if ch == ';' && i + 1 < len && bytes[i + 1] == b';' {
            in_comment = true;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            if i < len && bytes[i] == b'\n' {
                in_comment = false;
                i += 1;
            }
            continue;
        }

        if ch.is_whitespace() {
            i += ch_len;
            continue;
        }

        if ch == '"' {
            let start = i;
            i += 1;
            let mut closed = false;
            let mut escaped = false;
            while i < len {
                let c = src[i..].chars().next().unwrap();
                i += c.len_utf8();
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    closed = true;
                    break;
                }
            }
            if !closed {
                in_string = true;
                break;
            }
            if bracket_stack.is_empty() {
                push_token(
                    DraftToken::StringLit(src[start..i].to_string()),
                    &mut top_level_tokens,
                    &mut inner_tokens_stack,
                );
            } else {
                push_token(
                    DraftToken::StringLit(src[start..i].to_string()),
                    &mut top_level_tokens,
                    &mut inner_tokens_stack,
                );
            }
            continue;
        }

        if ch == '[' {
            bracket_stack.push(i);
            inner_tokens_stack.push(Vec::new());
            i += 1;
            continue;
        }

        if ch == ']' {
            if let Some(open_start) = bracket_stack.pop() {
                inner_tokens_stack.pop();
                i += 1;
                if bracket_stack.is_empty() {
                    top_level_tokens.push(DraftToken::Bracketed(src[open_start..i].to_string()));
                } else {
                    push_token(
                        DraftToken::Bracketed(src[open_start..i].to_string()),
                        &mut top_level_tokens,
                        &mut inner_tokens_stack,
                    );
                }
            } else {
                i += 1;
            }
            continue;
        }

        // Reader dispatch e.g. `#b64 "..."` or `#...`
        let start = i;
        while i < len {
            let c = src[i..].chars().next().unwrap();
            if c.is_whitespace() || c == '[' || c == ']' || c == '"' || c == ';' {
                break;
            }
            i += c.len_utf8();
        }
        let atom = &src[start..i];
        if atom == "#b64" {
            let mut j = i;
            while j < len && src[j..].chars().next().unwrap().is_whitespace() {
                j += src[j..].chars().next().unwrap().len_utf8();
            }
            if j < len && bytes[j] == b'"' {
                j += 1;
                let mut closed = false;
                let mut escaped = false;
                while j < len {
                    let c = src[j..].chars().next().unwrap();
                    j += c.len_utf8();
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == '"' {
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    in_string = true;
                    break;
                }
                i = j;
                push_token(
                    DraftToken::Bracketed(src[start..i].to_string()),
                    &mut top_level_tokens,
                    &mut inner_tokens_stack,
                );
                continue;
            }
        }

        if i == len {
            trailing_prefix = atom.to_string();
        } else {
            push_token(
                DraftToken::Atom(atom.to_string()),
                &mut top_level_tokens,
                &mut inner_tokens_stack,
            );
        }
    }

    let inner_tokens = inner_tokens_stack.pop().unwrap_or_default();
    DraftScan {
        top_level_tokens,
        inner_tokens,
        bracket_depth: bracket_stack.len(),
        in_string,
        in_comment,
        trailing_prefix,
    }
}

fn parse_single_item(raw: &str) -> Option<Item> {
    let mut parsed = serialize::parse(raw.to_string()).ok()?;
    if parsed.len() == 1 {
        parsed.pop_front()
    } else {
        None
    }
}

fn apply_token_to_projected(
    tok: &DraftToken,
    stack: &mut Vec<ProjectedSlot>,
    env: &Environment,
) {
    match tok {
        DraftToken::Bracketed(raw) => {
            if let Some(item) = parse_single_item(raw) {
                stack.insert(0, ProjectedSlot::Concrete(item));
            } else {
                stack.insert(0, ProjectedSlot::Abstract("list".to_string()));
            }
        }
        DraftToken::StringLit(raw) => {
            if let Some(item) = parse_single_item(raw) {
                stack.insert(0, ProjectedSlot::Concrete(item));
            } else {
                stack.insert(0, ProjectedSlot::Abstract("string".to_string()));
            }
        }
        DraftToken::Atom(atom) => {
            if atom == "🔳" {
                stack.insert(0, ProjectedSlot::Concrete(Item::Nothing));
                return;
            }
            if atom == "✅" {
                stack.insert(0, ProjectedSlot::Concrete(Item::Word(fit!("✅"))));
                return;
            }
            if atom.starts_with('\\') {
                if let Some(item) = parse_single_item(atom) {
                    stack.insert(0, ProjectedSlot::Concrete(item));
                    return;
                }
            }
            if let Ok(n) = atom.parse::<i64>() {
                stack.insert(0, ProjectedSlot::Concrete(Item::Int(n)));
                return;
            }
            if atom.contains('.') {
                if let Ok(f) = atom.parse::<f64>() {
                    if !f.is_nan() && !f.is_infinite() {
                        stack.insert(0, ProjectedSlot::Concrete(Item::Float(f)));
                        return;
                    }
                }
            }

            let Ok(w) = Word::try_derive(atom.as_str()) else {
                stack.insert(0, ProjectedSlot::Abstract("item".to_string()));
                return;
            };
            let Some(entry) = env.dictionary.get_entry(&w) else {
                stack.insert(0, ProjectedSlot::Abstract("item".to_string()));
                return;
            };

            // Concrete fast-paths for common stack shuffles and wrapping/unwrapping
            match atom.as_str() {
                "🗑️" if !stack.is_empty() => {
                    stack.remove(0);
                    return;
                }
                "👥" if !stack.is_empty() => {
                    let top = stack[0].clone();
                    stack.insert(0, top);
                    return;
                }
                "🔀" if stack.len() >= 2 => {
                    stack.swap(0, 1);
                    return;
                }
                "🛟" if stack.len() >= 3 => {
                    let third = stack.remove(2);
                    stack.insert(0, third);
                    return;
                }
                "⚓" if stack.len() >= 3 => {
                    let top = stack.remove(0);
                    stack.insert(2, top);
                    return;
                }
                "flip" if stack.len() >= 3 => {
                    stack.swap(0, 2);
                    return;
                }
                "🎁" if !stack.is_empty() => {
                    let top = stack.remove(0);
                    match top {
                        ProjectedSlot::Concrete(it) => {
                            stack.insert(0, ProjectedSlot::Concrete(Item::List(Box::new(list![it]))));
                        }
                        _ => {
                            stack.insert(0, ProjectedSlot::Abstract("list".to_string()));
                        }
                    }
                    return;
                }
                "🍫" if !stack.is_empty() => {
                    if let ProjectedSlot::Concrete(Item::List(l)) = &stack[0] {
                        let items: Vec<ProjectedSlot> =
                            l.iter().cloned().map(ProjectedSlot::Concrete).collect();
                        stack.remove(0);
                        for it in items {
                            stack.insert(0, it);
                        }
                        return;
                    } else if matches!(&stack[0], ProjectedSlot::Concrete(Item::Nothing)) {
                        stack.remove(0);
                        return;
                    }
                }
                "dictionary" => {
                    stack.insert(0, ProjectedSlot::Abstract("dictionary".to_string()));
                    return;
                }
                "lingo" | "words" => {
                    stack.insert(0, ProjectedSlot::Abstract("words".to_string()));
                    return;
                }
                _ => {}
            }

            if let Some((in_spec, out_spec)) = &entry.spec {
                let fits = in_spec.len() <= stack.len()
                    && in_spec
                        .iter()
                        .enumerate()
                        .all(|(idx, el)| check_projected_type(&stack[idx], &el.elemtype));
                if fits {
                    for _ in 0..in_spec.len() {
                        stack.remove(0);
                    }
                    if out_spec.iter().any(|el| el.elemtype.data.as_str() == "*") {
                        if out_spec.len() == 1 && out_spec[0].elemtype.data.as_str() == "*" {
                            stack.insert(0, ProjectedSlot::Abstract("item".to_string()));
                        } else {
                            for el in out_spec.iter().rev() {
                                let t = el.elemtype.data.as_str();
                                stack.insert(
                                    0,
                                    ProjectedSlot::Abstract(if t == "*" {
                                        "item".to_string()
                                    } else {
                                        t.to_string()
                                    }),
                                );
                            }
                        }
                    } else {
                        for el in out_spec.iter().rev() {
                            stack.insert(
                                0,
                                ProjectedSlot::Abstract(el.elemtype.data.to_string()),
                            );
                        }
                    }
                } else {
                    stack.insert(0, ProjectedSlot::Abstract("item".to_string()));
                }
            } else {
                stack.insert(0, ProjectedSlot::Abstract("item".to_string()));
            }
        }
    }
}

pub fn project_stack_with_draft(
    env: &Environment,
    draft_before_cursor: &str,
) -> (Vec<ProjectedSlot>, DraftScan) {
    let scan = tokenize_kcats_draft(draft_before_cursor);
    let mut stack: Vec<ProjectedSlot> = if scan.bracket_depth == 0 {
        env.stack
            .to_list()
            .iter()
            .cloned()
            .map(ProjectedSlot::Concrete)
            .collect()
    } else {
        Vec::new()
    };

    let tokens = if scan.bracket_depth == 0 {
        &scan.top_level_tokens
    } else {
        &scan.inner_tokens
    };

    for tok in tokens {
        apply_token_to_projected(tok, &mut stack, env);
    }

    (stack, scan)
}

fn slot_looks_like_program(slot: &ProjectedSlot, env: &Environment) -> bool {
    match slot {
        ProjectedSlot::Concrete(item) => looks_like_program(item, env),
        ProjectedSlot::Abstract(ty) => ty == "program",
    }
}

fn passes_semantic_guard(
    word: &str,
    stack: &[ProjectedSlot],
    weave_id: &str,
    env: &Environment,
) -> bool {
    if matches!(
        word,
        "photos"
            | "images"
            | "contacts"
            | "identity"
            | "identities"
            | "linked-identities"
            | "schemas"
            | "peers"
            | "jobs"
            | "vault"
            | "weaves-db"
    ) && weave_id != "workspace"
    {
        return false;
    }

    if matches!(word, "▶️" | "launch") {
        return stack
            .first()
            .is_some_and(|s| slot_looks_like_program(s, env));
    }

    if word == "halt" {
        return matches!(stack.first(), Some(ProjectedSlot::Concrete(Item::Task(_))));
    }

    if word == "📮" {
        if stack.len() < 2 {
            return false;
        }
        let valid_container = match &stack[1] {
            ProjectedSlot::Concrete(nos) => {
                matches!(
                    nos,
                    Item::Nothing | Item::List(_) | Item::StreamIn(_) | Item::Handoff(_)
                ) && extract_assoc_entries(nos).is_none()
            }
            ProjectedSlot::Abstract(ty) => {
                matches!(ty.as_str(), "list" | "pipe" | "receptacle" | "sized")
            }
        };
        if !valid_container {
            return false;
        }
        if let (ProjectedSlot::Concrete(tos), ProjectedSlot::Concrete(nos)) =
            (&stack[0], &stack[1])
        {
            if matches!(nos, Item::StreamIn(_) | Item::Handoff(_))
                && crate::mapper::is_non_stream_pipe(tos)
            {
                return false;
            }
        }
        return true;
    }

    if word == "new-stream" {
        return match stack.first() {
            Some(ProjectedSlot::Concrete(Item::String(s))) => !s.trim().is_empty(),
            Some(ProjectedSlot::Concrete(other)) => extract_assoc_entries(other)
                .map(|e| {
                    let t = e
                        .get("type")
                        .and_then(crate::mapper::item_as_str)
                        .unwrap_or_default()
                        .to_lowercase();
                    (t.is_empty() || t == "streammeta" || t == "metadata")
                        && e.contains_key("title")
                })
                .unwrap_or(false),
            Some(ProjectedSlot::Abstract(ty)) => matches!(ty.as_str(), "string" | "association"),
            None => false,
        };
    }

    if word == "new-weave" {
        return match stack.first() {
            Some(ProjectedSlot::Concrete(it)) => extract_assoc_entries(it)
                .map(|e| e.contains_key("title") && e.contains_key("program"))
                .unwrap_or(false),
            Some(ProjectedSlot::Abstract(ty)) => ty == "association",
            None => false,
        };
    }

    if word == "introduce" {
        let is_intro_party = |slot: &ProjectedSlot| -> bool {
            match slot {
                ProjectedSlot::Concrete(it) => extract_assoc_entries(it)
                    .map(|e| {
                        let t = e
                            .get("type")
                            .and_then(crate::mapper::item_as_str)
                            .unwrap_or_default()
                            .to_lowercase();
                        t == "subverseidentity"
                            || t == "person"
                            || (e.contains_key("address") && e.contains_key("display_name"))
                    })
                    .unwrap_or(false),
                ProjectedSlot::Abstract(ty) => ty == "association",
            }
        };
        return stack.len() >= 2 && is_intro_party(&stack[0]) && is_intro_party(&stack[1]);
    }

    true
}

fn check_entry_fits_stack(
    word: &str,
    entry: &Entry,
    stack: &[ProjectedSlot],
    weave_id: &str,
    env: &Environment,
) -> (bool, Vec<SpecSlotCheck>) {
    let Some((in_spec, _out_spec)) = &entry.spec else {
        return (false, Vec::new());
    };
    let mut all_ok = in_spec.len() <= stack.len();
    let mut checks = Vec::with_capacity(in_spec.len());
    for (idx, el) in in_spec.iter().enumerate() {
        let actual = stack.get(idx);
        let ok = actual.is_some_and(|s| check_projected_type(s, &el.elemtype));
        if !ok {
            all_ok = false;
        }
        checks.push(SpecSlotCheck {
            slot_index: idx as u32,
            expected_type: el.elemtype.data.to_string(),
            param_name: el.name.map(|n| n.data.to_string()),
            actual_type: actual.map(ProjectedSlot::type_label),
            matches: ok,
        });
    }

    let fits = all_ok && passes_semantic_guard(word, stack, weave_id, env);
    (fits, checks)
}

fn format_spec_side(spec: &StackSpec, prefix_slot_nums: bool) -> String {
    if spec.is_empty() {
        return "🔳".to_string();
    }
    let show_slot = prefix_slot_nums && spec.len() > 1;
    let parts: Vec<String> = spec
        .iter()
        .enumerate()
        .map(|(idx, el)| {
            let ty = el.elemtype.data.as_str();
            let base = if let Some(n) = el.name {
                format!("[{ty} {}]", n.data)
            } else {
                ty.to_string()
            };
            if show_slot {
                format!("#{idx}:{base}")
            } else {
                base
            }
        })
        .collect();
    parts.join(" ")
}

pub fn format_spec_summary(entry: &Entry) -> String {
    let Some((in_spec, out_spec)) = &entry.spec else {
        return String::new();
    };
    let lhs = format_spec_side(in_spec, true);
    let rhs = format_spec_side(out_spec, false);
    format!("( {lhs} -- {rhs} )")
}

pub fn extract_word_examples(entry: &Entry) -> Vec<WordExample> {
    let Some(ref ex_list) = entry.examples else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ex in ex_list.iter().take(3) {
        let Item::List(parts) = ex else {
            continue;
        };
        let Some(prog_item) = parts.get(0) else {
            continue;
        };
        let Some(exp_item) = parts.get(1) else {
            continue;
        };
        let format_prog = |it: &Item| -> String {
            match it {
                Item::List(l) => l
                    .iter()
                    .map(|x| x.emit())
                    .collect::<Vec<_>>()
                    .join(" "),
                Item::Nothing => "🔳".to_string(),
                other => other.emit(),
            }
        };
        let desc = parts.get(2).and_then(|d| match d {
            Item::String(s) if !s.trim().is_empty() => Some((**s).clone()),
            _ => None,
        });
        out.push(WordExample {
            code: format_prog(prog_item),
            expected: format_prog(exp_item),
            description: desc,
        });
    }
    out
}

fn type_specificity_weight(ty: &str) -> i32 {
    match ty {
        "dictionary" | "environment" | "error" | "pipe" | "bytes" | "string" | "integer"
        | "float" | "character" | "word" | "set" | "program" | "association" | "associative" => 30,
        "number" | "list" | "ordered" => 20,
        "sized" | "dispenser" | "receptacle" => 12,
        "item" => 4,
        _ => 18,
    }
}

fn is_combinator_word(w: &str) -> bool {
    matches!(
        w,
        "▶️" | "launch"
            | "🚜"
            | "🚜🔗"
            | "🧲"
            | "🪜"
            | "🪗"
            | "🛡️"
            | "•🛡️"
            | "••🛡️"
            | "🪄"
            | "•🪄"
            | "••🪄"
            | "🐋"
            | "•🐋"
            | "••🐋"
            | "💯"
            | "📣"
            | "🎭"
            | "⚖️"
            | "when"
            | "⏳"
            | "until"
            | "🌀"
            | "times"
            | "both"
            | "both?"
            | "🩹"
            | "💉"
            | "dipped"
            | "decide"
            | "🧤"
            | "sort"
            | "walk"
            | "primrec"
    )
}

fn mru_bonus(word: &str, mru_words: &[String]) -> i32 {
    // `mru_words` is stored newest-first (index 0 = most recently evaluated)
    for (idx, w) in mru_words.iter().enumerate() {
        if w == word {
            return (10i32 - idx as i32).max(1);
        }
    }
    0
}

fn score_fitting_word(
    word: &str,
    entry: &Entry,
    stack: &[ProjectedSlot],
    env: &Environment,
    mru_words: &[String],
) -> (i32, bool) {
    let Some((in_spec, _)) = &entry.spec else {
        return (0, false);
    };

    let mut score: i32 = if in_spec.is_empty() {
        if stack.is_empty() {
            match word {
                "dictionary" => 96,
                "photos" | "contacts" | "identity" | "schemas" | "peers" => 84,
                "lingo" | "words" | "platform" | "handoff" | "timestamps" => 72,
                _ => 32,
            }
        } else {
            // Producers stay available when stack is non-empty, but rank behind stack-consuming words
            2
        }
    } else {
        let spec_sum: i32 = in_spec
            .iter()
            .map(|el| type_specificity_weight(el.elemtype.data.as_str()))
            .sum();
        spec_sum + (in_spec.len() as i32) * 6
    };

    // Context boosts
    let tos_is_program = stack
        .first()
        .is_some_and(|s| slot_looks_like_program(s, env));
    let is_dict_or_words = |s: &ProjectedSlot| match s {
        ProjectedSlot::Concrete(Item::Dictionary(_) | Item::Words(_)) => true,
        ProjectedSlot::Abstract(ty) => matches!(ty.as_str(), "dictionary" | "words"),
        _ => false,
    };
    let tos_is_dict_or_words = stack.first().is_some_and(is_dict_or_words);
    let slot1_is_dict_or_words = stack.get(1).is_some_and(is_dict_or_words);

    if tos_is_program && is_combinator_word(word) {
        score += if matches!(word, "▶️" | "launch") {
            45
        } else {
            28
        };
    }

    if tos_is_dict_or_words
        && matches!(
            word,
            "lingo" | "words" | "📏" | "📤" | "empty" | "unassign"
        )
    {
        score += 80;
    }

    if (tos_is_dict_or_words || slot1_is_dict_or_words)
        && matches!(word, "🔍" | "🧲" | "assign" | "update")
    {
        score += 80;
    }

    // Domain-level high-signal matches
    if word == "halt" && matches!(stack.first(), Some(ProjectedSlot::Concrete(Item::Task(_)))) {
        score += 65;
    }
    if word == "📮" && !in_spec.is_empty() {
        score += 24;
    }
    if matches!(word, "introduce" | "new-stream" | "new-weave") && !in_spec.is_empty() {
        score += 45;
    }

    // Mild penalty on type-predicate spam unless ToS is already ambiguous
    if word.ends_with('?') && word != "between?" && word != "contains?" && word != "both?" {
        score -= 6;
    }

    // Penalize debug/noise words slightly
    if matches!(word, "disassemble" | "trace" | "fail") {
        score -= 8;
    }

    score += mru_bonus(word, mru_words);

    let is_primary = (stack.is_empty()
        && matches!(word, "dictionary" | "photos" | "contacts" | "schemas" | "peers"))
        || (tos_is_program && matches!(word, "▶️" | "launch"))
        || matches!(
            word,
            "halt" | "📮" | "introduce" | "new-stream" | "new-weave"
        )
        || (tos_is_dict_or_words && word == "lingo")
        || ((tos_is_dict_or_words || slot1_is_dict_or_words) && matches!(word, "🔍" | "🧲"));

    (score, is_primary)
}

/// Evaluates EVERY word in `env.dictionary.lingo` against the projected stack for `draft_before_cursor`.
/// Only directly fitting words are included, and labels contain ONLY the canonical word (never English names).
pub fn suggest_words_for_draft(
    env: &Environment,
    weave_id: &str,
    draft_before_cursor: &str,
    subverse_ns: Option<&[u8]>,
    mru_words: &[String],
) -> WordSuggestionsResult {
    let (proj_stack, _scan) = project_stack_with_draft(env, draft_before_cursor);
    let mut words: Vec<SuggestedWord> = Vec::new();
    let mut module_counts: BTreeMap<String, u32> = BTreeMap::new();

    for (w, entry) in env.dictionary.lingo.iter() {
        let w_str = w.data.as_str();
        let (fits, slot_checks) =
            check_entry_fits_stack(w_str, entry, &proj_stack, weave_id, env);
        if !fits {
            continue;
        }

        let module = module_display_name(entry.namespace.as_slice(), Some(w_str), subverse_ns);
        *module_counts.entry(module.clone()).or_insert(0) += 1;

        let (score, is_primary) =
            score_fitting_word(w_str, entry, &proj_stack, env, mru_words);

        words.push(SuggestedWord {
            word: w_str.to_string(),
            label: w_str.to_string(),
            doc: entry.doc.clone(),
            is_primary,
            is_peer_word: module == "Custom",
            module,
            spec_summary: format_spec_summary(entry),
            slot_checks,
            examples: extract_word_examples(entry),
            score,
        });
    }

    // Surface `🔳` literal (empty list / false) cleanly when useful
    let has_list_top = proj_stack.iter().take(2).any(|s| match s {
        ProjectedSlot::Concrete(Item::Nothing) => true,
        ProjectedSlot::Concrete(Item::List(_)) => {
            if let ProjectedSlot::Concrete(it) = s {
                extract_assoc_entries(it).is_none()
            } else {
                false
            }
        }
        _ => false,
    });
    if proj_stack.is_empty() || !has_list_top {
        let module = "Collections".to_string();
        *module_counts.entry(module.clone()).or_insert(0) += 1;
        words.push(SuggestedWord {
            word: "🔳".to_string(),
            label: "🔳".to_string(),
            doc: Some("Empty list / false literal".to_string()),
            is_primary: false,
            is_peer_word: false,
            module,
            spec_summary: "( -- list )".to_string(),
            slot_checks: Vec::new(),
            examples: Vec::new(),
            score: if proj_stack.is_empty() { 40 } else { 15 },
        });
    }

    words.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.word.cmp(&b.word))
    });

    let mut modules: Vec<WordModuleCount> = module_counts
        .into_iter()
        .map(|(module, count)| WordModuleCount { module, count })
        .collect();
    modules.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.module.cmp(&b.module))
    });

    let draft_projected_types = proj_stack
        .iter()
        .take(6)
        .map(ProjectedSlot::type_label)
        .collect();

    WordSuggestionsResult {
        words,
        modules,
        draft_projected_types,
    }
}

fn apply_shuffle_op(state: &mut Vec<usize>, op: &str) -> bool {
    match op {
        "🔀" if state.len() >= 2 => {
            state.swap(0, 1);
            true
        }
        "•🔀" if state.len() >= 3 => {
            state.swap(1, 2);
            true
        }
        "••🔀" if state.len() >= 4 => {
            state.swap(2, 3);
            true
        }
        "🛟" if state.len() >= 3 => {
            let v = state.remove(2);
            state.insert(0, v);
            true
        }
        "⚓" if state.len() >= 3 => {
            let v = state.remove(0);
            state.insert(2, v);
            true
        }
        "flip" if state.len() >= 3 => {
            state.swap(0, 2);
            true
        }
        "🗑️" if !state.is_empty() => {
            state.remove(0);
            true
        }
        "•🗑️" if state.len() >= 2 => {
            state.remove(1);
            true
        }
        "👥" if !state.is_empty() && state.len() < 5 => {
            let v = state[0];
            state.insert(0, v);
            true
        }
        _ => false,
    }
}

fn compute_shuffle_bridges(
    word: &str,
    entry: &Entry,
    proj_stack: &[ProjectedSlot],
    weave_id: &str,
    env: &Environment,
) -> Vec<StackBridge> {
    let Some((in_spec, _)) = &entry.spec else {
        return Vec::new();
    };
    if in_spec.is_empty() || proj_stack.is_empty() {
        return Vec::new();
    }
    let window_len = proj_stack.len().min(4);
    let initial: Vec<usize> = (0..window_len).collect();
    let tail_start = window_len;

    const OPS: &[&str] = &["🔀", "•🔀", "••🔀", "🛟", "⚓", "flip", "👥", "🗑️", "•🗑️"];

    let mut queue: VecDeque<(Vec<usize>, Vec<&'static str>)> = VecDeque::new();
    let mut visited: HashSet<Vec<usize>> = HashSet::new();
    visited.insert(initial.clone());
    queue.push_back((initial, Vec::new()));

    let mut results: Vec<(bool, StackBridge)> = Vec::new(); // (used_drop, bridge)

    while let Some((state, ops)) = queue.pop_front() {
        if ops.len() >= 2 {
            continue;
        }
        for &op in OPS {
            let mut next = state.clone();
            if !apply_shuffle_op(&mut next, op) {
                continue;
            }
            if !visited.insert(next.clone()) {
                continue;
            }

            let mut candidate_stack: Vec<ProjectedSlot> =
                next.iter().map(|&idx| proj_stack[idx].clone()).collect();
            candidate_stack.extend(proj_stack[tail_start..].iter().cloned());

            let (fits, _) = check_entry_fits_stack(word, entry, &candidate_stack, weave_id, env);
            let mut next_ops = ops.clone();
            next_ops.push(op);

            if fits {
                let seq = next_ops.join(" ");
                let used_drop = next_ops.iter().any(|o| *o == "🗑️" || *o == "•🗑️");
                results.push((
                    used_drop,
                    StackBridge {
                        code: format!("{seq} {word}"),
                        explanation: format!("Reorder stack with `{seq}` before `{word}`"),
                    },
                ));
                if results.len() >= 6 {
                    break;
                }
            } else if next_ops.len() < 2 {
                queue.push_back((next, next_ops));
            }
        }
        if results.len() >= 6 {
            break;
        }
    }

    // Prefer bridges that don't drop items, then shortest
    results.sort_by_key(|(used_drop, b)| (*used_drop, b.code.len()));
    results.into_iter().map(|(_, b)| b).take(2).collect()
}

fn try_pure_tos_conversions(slot: &ProjectedSlot) -> Vec<(&'static str, &'static str, Vec<ProjectedSlot>)> {
    let mut out = Vec::new();
    let ty = slot.type_label();
    match ty.as_str() {
        "string" => {
            out.push((
                "encode",
                "Convert string to UTF-8 bytes",
                vec![ProjectedSlot::Abstract("bytes".to_string())],
            ));
            if let ProjectedSlot::Concrete(Item::String(s)) = slot {
                let t = s.trim();
                if let Ok(n) = t.parse::<i64>() {
                    out.push((
                        "number",
                        "Parse string to integer",
                        vec![ProjectedSlot::Concrete(Item::Int(n))],
                    ));
                } else if let Ok(f) = t.parse::<f64>() {
                    if !f.is_nan() && !f.is_infinite() {
                        out.push((
                            "number",
                            "Parse string to float",
                            vec![ProjectedSlot::Concrete(Item::Float(f))],
                        ));
                    }
                }
                if t.starts_with('{') || t.starts_with('[') {
                    out.push((
                        "decodejson",
                        "Decode JSON string",
                        vec![ProjectedSlot::Abstract("association".to_string())],
                    ));
                }
                if t.starts_with('[') {
                    out.push((
                        "read",
                        "Parse EDN string as list",
                        vec![ProjectedSlot::Abstract("list".to_string())],
                    ));
                }
            } else {
                out.push((
                    "number",
                    "Parse string to number",
                    vec![ProjectedSlot::Abstract("number".to_string())],
                ));
                out.push((
                    "decodejson",
                    "Decode JSON string",
                    vec![ProjectedSlot::Abstract("association".to_string())],
                ));
            }
        }
        "bytes" => {
            out.push((
                "string",
                "Decode UTF-8 bytes to string",
                vec![ProjectedSlot::Abstract("string".to_string())],
            ));
        }
        "list" => {
            if let ProjectedSlot::Concrete(Item::List(l)) = slot {
                if extract_assoc_entries(&Item::List(l.clone())).is_some() {
                    out.push((
                        "association",
                        "Promote pair-list to association",
                        vec![ProjectedSlot::Abstract("association".to_string())],
                    ));
                } else if !l.is_empty() && l.len() <= 6 {
                    // `🍫` puts the last item on ToS (index 0)
                    let unwrapped: Vec<ProjectedSlot> = l
                        .iter()
                        .rev()
                        .cloned()
                        .map(ProjectedSlot::Concrete)
                        .collect();
                    out.push(("🍫", "Unwrap list items onto stack", unwrapped));
                }
            }
            out.push((
                "set",
                "Convert list to set",
                vec![ProjectedSlot::Abstract("set".to_string())],
            ));
        }
        "stream" => {
            out.push((
                "stream-info",
                "Inspect stream metadata association",
                vec![ProjectedSlot::Abstract("association".to_string())],
            ));
        }
        "pipe" => {
            out.push((
                "📤",
                "Take next item from pipe",
                vec![
                    ProjectedSlot::Abstract("item".to_string()),
                    ProjectedSlot::Abstract("pipe".to_string()),
                ],
            ));
        }
        _ => {}
    }

    if ty != "list" {
        if let ProjectedSlot::Concrete(it) = slot {
            out.push((
                "🎁",
                "Wrap ToS in a 1-element list",
                vec![ProjectedSlot::Concrete(Item::List(Box::new(list![it.clone()])))],
            ));
        } else {
            out.push((
                "🎁",
                "Wrap ToS in a 1-element list",
                vec![ProjectedSlot::Abstract("list".to_string())],
            ));
        }
    }

    out
}

fn compute_coercion_bridges(
    word: &str,
    entry: &Entry,
    proj_stack: &[ProjectedSlot],
    weave_id: &str,
    env: &Environment,
) -> Vec<StackBridge> {
    let Some((in_spec, _)) = &entry.spec else {
        return Vec::new();
    };
    if in_spec.is_empty() || proj_stack.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();

    // 1. Direct conversion on ToS
    for (conv, desc, produced) in try_pure_tos_conversions(&proj_stack[0]) {
        let mut candidate = produced;
        candidate.extend(proj_stack[1..].iter().cloned());
        let (fits, _) = check_entry_fits_stack(word, entry, &candidate, weave_id, env);
        if fits {
            out.push(StackBridge {
                code: format!("{conv} {word}"),
                explanation: desc.to_string(),
            });
            if out.len() >= 2 {
                return out;
            }
        }
    }

    // 2. If binary+ op and ToS already matches slot 0, try dipping conversion onto #1 (`[conv] 🪄`)
    if out.is_empty()
        && in_spec.len() >= 2
        && proj_stack.len() >= 2
        && check_projected_type(&proj_stack[0], &in_spec[0].elemtype)
    {
        for (conv, desc, produced) in try_pure_tos_conversions(&proj_stack[1]) {
            if produced.len() != 1 {
                continue;
            }
            let mut candidate = vec![proj_stack[0].clone()];
            candidate.extend(produced);
            candidate.extend(proj_stack[2..].iter().cloned());
            let (fits, _) = check_entry_fits_stack(word, entry, &candidate, weave_id, env);
            if fits {
                out.push(StackBridge {
                    code: format!("[{conv}] 🪄 {word}"),
                    explanation: format!("{desc} on #1"),
                });
                if out.len() >= 2 {
                    return out;
                }
            }
        }
    }

    out
}

fn compute_bridges_for_word(
    word: &str,
    entry: &Entry,
    proj_stack: &[ProjectedSlot],
    weave_id: &str,
    env: &Environment,
) -> Vec<StackBridge> {
    let mut bridges = compute_shuffle_bridges(word, entry, proj_stack, weave_id, env);
    for b in compute_coercion_bridges(word, entry, proj_stack, weave_id, env) {
        if !bridges.iter().any(|existing| existing.code == b.code) {
            bridges.push(b);
        }
    }
    bridges.truncate(4);
    bridges
}

/// Inline prefix completion matching both canonical words AND English `[names]` aliases.
/// Populates `matched_alias` ONLY when an English alias matched (not on canonical matches),
/// and computes shuffle / 1-hop pure coercion bridges ONLY when `!fits_stack`.
pub fn complete_token(
    env: &Environment,
    prefix: &str,
    draft_before_cursor: &str,
    weave_id: &str,
    subverse_ns: Option<&[u8]>,
    mru_words: &[String],
) -> Vec<WordCompletion> {
    let q = prefix.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let q_lower = q.to_lowercase();
    let (proj_stack, _scan) = project_stack_with_draft(env, draft_before_cursor);

    // (match_tier, fits, score, WordCompletion)
    // match_tier: 0 = canonical exact, 1 = canonical starts_with, 2 = alias exact, 3 = alias starts_with, 4 = canonical/alias contains
    let mut candidates: Vec<(u8, bool, i32, WordCompletion)> = Vec::new();

    for (w, entry) in env.dictionary.lingo.iter() {
        let w_str = w.data.as_str();
        let w_lower = w_str.to_lowercase();

        let (tier, matched_alias): (u8, Option<String>) = if w_lower == q_lower {
            (0, None)
        } else if w_lower.starts_with(&q_lower) {
            (1, None)
        } else if let Some(alias) = entry
            .names
            .iter()
            .find(|n| n.to_lowercase() == q_lower)
        {
            (2, Some(alias.clone()))
        } else if let Some(alias) = entry
            .names
            .iter()
            .find(|n| n.to_lowercase().starts_with(&q_lower))
        {
            (3, Some(alias.clone()))
        } else if w_lower.contains(&q_lower) {
            (4, None)
        } else if let Some(alias) = entry
            .names
            .iter()
            .find(|n| n.to_lowercase().contains(&q_lower))
        {
            (4, Some(alias.clone()))
        } else {
            continue;
        };

        let (fits, slot_checks) =
            check_entry_fits_stack(w_str, entry, &proj_stack, weave_id, env);
        let module = module_display_name(entry.namespace.as_slice(), Some(w_str), subverse_ns);
        let (base_score, _) = if fits {
            score_fitting_word(w_str, entry, &proj_stack, env, mru_words)
        } else {
            (mru_bonus(w_str, mru_words), false)
        };
        let bridges = if fits {
            Vec::new()
        } else {
            compute_bridges_for_word(w_str, entry, &proj_stack, weave_id, env)
        };

        candidates.push((
            tier,
            fits,
            base_score,
            WordCompletion {
                word: w_str.to_string(),
                matched_alias,
                module,
                spec_summary: format_spec_summary(entry),
                fits_stack: fits,
                doc: entry.doc.clone(),
                slot_checks,
                examples: extract_word_examples(entry),
                bridges,
            },
        ));
    }

    // Also include `🔳` literal for empty/nothing/false/nil
    const NOTHING_ALIASES: &[&str] = &["nothing", "empty", "false", "nil"];
    let nothing_match = if "🔳" == q {
        Some((0u8, None))
    } else if let Some(&a) = NOTHING_ALIASES.iter().find(|a| **a == q_lower) {
        Some((2u8, Some(a.to_string())))
    } else if let Some(&a) = NOTHING_ALIASES.iter().find(|a| a.starts_with(&q_lower)) {
        Some((3u8, Some(a.to_string())))
    } else {
        None
    };
    if let Some((tier, matched_alias)) = nothing_match {
        candidates.push((
            tier,
            true,
            20,
            WordCompletion {
                word: "🔳".to_string(),
                matched_alias,
                module: "Collections".to_string(),
                spec_summary: "( -- list )".to_string(),
                fits_stack: true,
                doc: Some("Empty list / false literal".to_string()),
                slot_checks: Vec::new(),
                examples: Vec::new(),
                bridges: Vec::new(),
            },
        ));
    }

    candidates.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.3.word.cmp(&b.3.word))
    });

    candidates
        .into_iter()
        .take(12)
        .map(|(_, _, _, item)| item)
        .collect()
}

/// Returns canonical dictionary word names found in `code` (including inside `[ ... ]` subprograms)
/// so REPL evaluations update the MRU list without duplicating tokenizer logic elsewhere.
pub fn extract_recognized_words(env: &Environment, code: &str) -> Vec<String> {
    fn collect_tokens(env: &Environment, src: &str, depth: usize, out: &mut Vec<String>) {
        if depth > 16 {
            return;
        }
        let scan = tokenize_kcats_draft(src);
        for tok in scan.top_level_tokens.iter().chain(scan.inner_tokens.iter()) {
            match tok {
                DraftToken::Atom(atom) => {
                    if let Ok(w) = Word::try_derive(atom.as_str()) {
                        if !w.quoted && env.dictionary.lingo.contains_key(&w) {
                            out.push(w.data.to_string());
                        }
                    }
                }
                DraftToken::Bracketed(inner) => {
                    if let Some(body) = inner.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                        collect_tokens(env, body, depth + 1, out);
                    }
                }
                DraftToken::StringLit(_) => {}
            }
        }
        if !scan.in_string && !scan.in_comment && !scan.trailing_prefix.is_empty() {
            if let Ok(w) = Word::try_derive(scan.trailing_prefix.as_str()) {
                if !w.quoted && env.dictionary.lingo.contains_key(&w) {
                    out.push(w.data.to_string());
                }
            }
        }
    }
    let mut out = Vec::new();
    collect_tokens(env, code, 0, &mut out);
    out
}
