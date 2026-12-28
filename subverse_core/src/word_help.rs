use crate::mapper::extract_assoc_entries;
use crate::ui_model::{
    SpecSlotCheck, StackBridge, SuggestedWord, WordCompletion, WordExample, WordModuleCount,
    WordSuggestionsResult,
};
use kcats::derivation::TryDerive;
use kcats::serialize::{self, Emit};
use kcats::stdlib_hashes;
use kcats::types::container::dictionary::{
    is_core_spec_type, Entry, Namespace, SpecElement, StackSpec,
};
use kcats::types::container::environment::{check_type_with_dict, Environment};
use kcats::types::{Item, Word};
use kcats::{fit, list};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::OnceLock;

/// Per-weave contextual metadata passed to the suggestion and completion rankers.
#[derive(Default)]
pub struct SuggestContext<'a> {
    pub subverse_ns: Option<&'a [u8]>,
    pub local_modules: Option<&'a HashMap<Namespace, String>>,
    pub peer_modules: Option<&'a HashMap<Namespace, String>>,
    pub dynamic_boost_fn: Option<&'a dyn Fn(&[ProjectedSlot]) -> HashMap<String, i32>>,
}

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
                    || w.starts_with("blob-")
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
    Abstract { type_name: String, def_ns: Namespace },
}

impl ProjectedSlot {
    pub fn abstract_core(type_name: impl Into<String>) -> Self {
        Self::Abstract {
            type_name: type_name.into(),
            def_ns: Namespace::default(),
        }
    }

    pub fn type_label(&self) -> String {
        match self {
            ProjectedSlot::Concrete(item) => concrete_type_label(item),
            ProjectedSlot::Abstract { type_name, .. } => type_name.clone(),
        }
    }

    pub fn display_type(&self) -> String {
        slot_domain_type_name(self).unwrap_or_else(|| self.type_label())
    }

    pub fn display_type_for_expected(&self, _expected: &Word) -> String {
        self.display_type()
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
        Item::StreamIn(_) => "stream".to_string(),
        Item::Standard
        | Item::Handoff(_)
        | Item::Socket(_)
        | Item::ServerSocket(_)
        | Item::StaticFile(_)
        | Item::Time
        | Item::Timer(_)
        | Item::Watch(_)
        | Item::GraphWatch(_) => "pipe".to_string(),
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
        "word" => matches!(expected, "word"),
        "boolean" => matches!(expected, "boolean" | "word"),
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
            "dictionary" | "associative" | "sized" | "dispenser" | "receptacle"
        ),
        "error" => matches!(
            expected,
            "error" | "associative" | "sized" | "dispenser" | "receptacle"
        ),
        "environment" => matches!(
            expected,
            "environment" | "associative" | "sized" | "dispenser" | "receptacle"
        ),
        "dict-entry" | "words" => matches!(
            expected,
            "associative" | "sized" | "dispenser" | "receptacle"
        ),
        "association" => matches!(
            expected,
            "association" | "associative" | "sized" | "dispenser" | "receptacle"
        ),
        "associative" => matches!(
            expected,
            "associative" | "sized" | "dispenser" | "receptacle"
        ),
        "ordered" => matches!(expected, "ordered" | "sized" | "dispenser" | "receptacle"),
        "sized" => matches!(expected, "sized" | "dispenser" | "receptacle"),
        "dispenser" => matches!(expected, "dispenser"),
        "receptacle" => matches!(expected, "receptacle"),
        "item" => matches!(expected, "item"),
        _ => actual_type == expected,
    }
}

pub fn check_projected_type(
    slot: &ProjectedSlot,
    expected: &Word,
    def_ns: &Namespace,
    env: &Environment,
) -> bool {
    match slot {
        ProjectedSlot::Concrete(item) => {
            check_type_with_dict(item, expected, &env.dictionary, def_ns)
        }
        ProjectedSlot::Abstract {
            type_name,
            def_ns: actual_ns,
        } => {
            if is_core_spec_type(expected) {
                let exp_s = expected.data.as_str();
                if let Ok(actual_w) = Word::try_derive(type_name.as_str()) {
                    if is_core_spec_type(&actual_w) {
                        return check_abstract_type(type_name.as_str(), exp_s);
                    }
                }
                matches!(
                    exp_s,
                    "item" | "association" | "associative" | "sized" | "dispenser" | "receptacle"
                )
            } else {
                let Ok(actual_w) = Word::try_derive(type_name.as_str()) else {
                    return false;
                };
                if is_core_spec_type(&actual_w) {
                    return false;
                }
                if let Some(ref oracle) = env.dictionary.type_oracle {
                    oracle
                        .subtyping_distance(&actual_w, expected, actual_ns, def_ns)
                        .is_some()
                } else {
                    type_name == expected.data.as_str()
                }
            }
        }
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
                stack.insert(0, ProjectedSlot::abstract_core("list"));
            }
        }
        DraftToken::StringLit(raw) => {
            if let Some(item) = parse_single_item(raw) {
                stack.insert(0, ProjectedSlot::Concrete(item));
            } else {
                stack.insert(0, ProjectedSlot::abstract_core("string"));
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
                stack.insert(0, ProjectedSlot::abstract_core("item"));
                return;
            };
            let Some(entry) = env.dictionary.get_entry(&w) else {
                stack.insert(0, ProjectedSlot::abstract_core("item"));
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
                            stack.insert(0, ProjectedSlot::abstract_core("list"));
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
                _ => {}
            }

            if let Some((in_spec, out_spec)) = &entry.spec {
                let fits = in_spec.len() <= stack.len()
                    && in_spec.iter().enumerate().all(|(idx, el)| {
                        check_projected_spec_elem(&stack[idx], el, &entry.namespace, env)
                    });
                if fits {
                    for _ in 0..in_spec.len() {
                        stack.remove(0);
                    }
                    if out_spec.iter().any(|el| el.elemtype.data.as_str() == "*") {
                        if out_spec.len() == 1 && out_spec[0].elemtype.data.as_str() == "*" {
                            stack.insert(0, ProjectedSlot::abstract_core("item"));
                        } else {
                            for el in out_spec.iter().rev() {
                                let t = el.elemtype.data.as_str();
                                if t == "*" {
                                    stack.insert(0, ProjectedSlot::abstract_core("item"));
                                } else {
                                    stack.insert(
                                        0,
                                        ProjectedSlot::Abstract {
                                            type_name: t.to_string(),
                                            def_ns: el.elemtype.namespace.unwrap_or(entry.namespace),
                                        },
                                    );
                                }
                            }
                        }
                    } else {
                        for el in out_spec.iter().rev() {
                            stack.insert(
                                0,
                                ProjectedSlot::Abstract {
                                    type_name: el.elemtype.data.to_string(),
                                    def_ns: el.elemtype.namespace.unwrap_or(entry.namespace),
                                },
                            );
                        }
                    }
                } else {
                    stack.insert(0, ProjectedSlot::abstract_core("item"));
                }
            } else {
                stack.insert(0, ProjectedSlot::abstract_core("item"));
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
        ProjectedSlot::Abstract { type_name, .. } => type_name == "program",
    }
}

fn check_projected_spec_elem(
    slot: &ProjectedSlot,
    el: &SpecElement,
    def_ns: &Namespace,
    env: &Environment,
) -> bool {
    el.allowed_types().iter().any(|t| {
        if t.data.as_str() == "program" && !slot_looks_like_program(slot, env) {
            return false;
        }
        check_projected_type(slot, t, def_ns, env)
    })
}

fn slot_match_weight_elem(
    slot: &ProjectedSlot,
    el: &SpecElement,
    def_ns: &Namespace,
    env: &Environment,
) -> i32 {
    let mut best: Option<i32> = None;
    for t in el.allowed_types() {
        let type_ok = if t.data.as_str() == "program" {
            slot_looks_like_program(slot, env) && check_projected_type(slot, t, def_ns, env)
        } else {
            check_projected_type(slot, t, def_ns, env)
        };
        if type_ok {
            let w = slot_match_weight(slot, t, def_ns, env);
            best = Some(best.map_or(w, |b| b.max(w)));
        }
    }
    let raw = best.unwrap_or_else(|| slot_match_weight(slot, &el.elemtype, def_ns, env));
    let n_types = el.allowed_types().len() as i32;
    if n_types > 1 && raw <= 40 {
        let union_penalty = ((n_types - 1) * 4).min(12);
        (raw - union_penalty).max(2)
    } else {
        raw
    }
}

fn format_spec_elem_types(el: &SpecElement, sep: &str) -> String {
    el.allowed_types()
        .iter()
        .map(|w| w.data.as_str())
        .collect::<Vec<_>>()
        .join(sep)
}

fn check_entry_fits_stack(
    _word: &str,
    entry: &Entry,
    stack: &[ProjectedSlot],
    _weave_id: &str,
    env: &Environment,
) -> (bool, Vec<SpecSlotCheck>) {
    let Some((in_spec, _out_spec)) = &entry.spec else {
        return (false, Vec::new());
    };
    let mut all_ok = in_spec.len() <= stack.len();
    let mut checks = Vec::with_capacity(in_spec.len());
    for (idx, el) in in_spec.iter().enumerate() {
        let actual = stack.get(idx);
        let expected_ty = format_spec_elem_types(el, " | ");
        let ok = actual.is_some_and(|s| check_projected_spec_elem(s, el, &entry.namespace, env));
        if !ok {
            all_ok = false;
        }
        checks.push(SpecSlotCheck {
            slot_index: idx as u32,
            expected_type: expected_ty,
            param_name: el.name.map(|n| n.data.to_string()),
            actual_type: actual.map(ProjectedSlot::display_type),
            matches: ok,
        });
    }

    (all_ok, checks)
}

fn format_spec_side(spec: &StackSpec, _prefix_slot_nums: bool) -> String {
    if spec.is_empty() {
        return "🔳".to_string();
    }
    let parts: Vec<String> = spec
        .iter()
        .map(|el| {
            let ty = format_spec_elem_types(el, "|");
            if let Some(n) = el.name {
                format!("[{ty} {}]", n.data)
            } else {
                ty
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

fn is_domain_schema_type_word(w: &Word) -> bool {
    !is_core_spec_type(w) && w.data.chars().next().is_some_and(|c| c.is_uppercase())
}

fn slot_domain_type_name(slot: &ProjectedSlot) -> Option<String> {
    match slot {
        ProjectedSlot::Concrete(item) => {
            let s = extract_assoc_entries(item)
                .and_then(|e| e.get("type").and_then(crate::mapper::item_as_str))?;
            if Word::try_derive(s.as_str()).is_ok_and(|w| !is_core_spec_type(&w)) {
                Some(s)
            } else {
                None
            }
        }
        ProjectedSlot::Abstract { type_name, .. } => {
            if Word::try_derive(type_name.as_str()).is_ok_and(|w| !is_core_spec_type(&w)) {
                Some(type_name.clone())
            } else {
                None
            }
        }
    }
}

fn slot_match_weight(
    slot: &ProjectedSlot,
    expected: &Word,
    def_ns: &Namespace,
    env: &Environment,
) -> i32 {
    let expected_ty = expected.data.as_str();
    if expected_ty == "item" {
        return 2;
    }
    if !is_core_spec_type(expected) {
        let exact_weight = if is_domain_schema_type_word(expected) {
            96
        } else {
            76
        };
        let (actual_w_opt, actual_ns) = match slot {
            ProjectedSlot::Concrete(item) => {
                let domain_s = extract_assoc_entries(item)
                    .and_then(|e| e.get("type").and_then(crate::mapper::item_as_str));
                (
                    domain_s.and_then(|s| Word::try_derive(s.as_str()).ok()),
                    Namespace::default(),
                )
            }
            ProjectedSlot::Abstract { type_name, def_ns } => {
                (Word::try_derive(type_name.as_str()).ok(), *def_ns)
            }
        };
        if let (Some(actual_w), Some(ref oracle)) = (actual_w_opt, &env.dictionary.type_oracle) {
            return match oracle.subtyping_distance(&actual_w, expected, &actual_ns, def_ns) {
                Some(0) => exact_weight,
                Some(1) => 78,
                Some(2) => 28,
                Some(3) => 14,
                Some(_) => 2,
                None => exact_weight,
            };
        }
        return exact_weight;
    }
    if expected_ty == "program" && slot_looks_like_program(slot, env) {
        return 40;
    }
    if matches!(expected_ty, "association" | "associative") && slot_domain_type_name(slot).is_some()
    {
        return 28;
    }
    let actual_ty = slot.type_label();
    if actual_ty == expected_ty
        || (matches!(actual_ty.as_str(), "pipe" | "stream" | "task") && expected_ty == "pipe")
        || (actual_ty == "association" && matches!(expected_ty, "association" | "associative"))
    {
        40
    } else if matches!(
        expected_ty,
        "number" | "ordered" | "association" | "associative"
    ) {
        24
    } else if matches!(
        expected_ty,
        "sized" | "dispenser" | "receptacle" | "list"
    ) {
        14
    } else {
        16
    }
}

fn item_contains_query_var(clause: &Item) -> bool {
    let Item::List(els) = clause else {
        return false;
    };
    els.iter().any(|el| match el {
        Item::Word(w) => w.data.as_str().ends_with('?'),
        _ => false,
    })
}

fn looks_like_structural_query_pair(stack: &[ProjectedSlot]) -> bool {
    if stack.len() < 2 {
        return false;
    }
    let returns_ok =
        matches!(&stack[0], ProjectedSlot::Concrete(Item::List(r)) if !r.is_empty());
    if !returns_ok {
        return false;
    }
    let ProjectedSlot::Concrete(Item::List(constraints)) = &stack[1] else {
        return false;
    };
    !constraints.is_empty() && constraints.iter().any(item_contains_query_var)
}

fn mru_bonus(word: &str, mru_words: &[String]) -> i32 {
    // `mru_words` is stored newest-first (index 0 = most recently evaluated)
    for (idx, w) in mru_words.iter().take(6).enumerate() {
        if w == word {
            return (6i32 - idx as i32).max(1);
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
    suggest_boost: i32,
    is_peer_word: bool,
) -> (i32, bool) {
    let Some((in_spec, out_spec)) = &entry.spec else {
        return (0, false);
    };

    let mut score: i32 = if in_spec.is_empty() {
        // Empty-stack producer ranking derived solely from declared output spec
        match out_spec.first().map(|el| &el.elemtype) {
            Some(w) if is_domain_schema_type_word(w) => 32,
            Some(w) if !is_core_spec_type(w) => 18,
            Some(w) if matches!(w.data.as_str(), "list" | "association" | "associative") => 25,
            Some(w) if w.data.as_str() == "pipe" => 15,
            Some(w) if w.data.as_str() == "dictionary" => 12,
            Some(w) if w.data.as_str() == "program" => 5,
            None => -10,
            Some(_) => 10,
        }
    } else {
        let spec_sum: i32 = in_spec
            .iter()
            .enumerate()
            .map(|(idx, el)| {
                let raw_w = stack.get(idx).map_or(16, |s| {
                    slot_match_weight_elem(s, el, &entry.namespace, env)
                });
                match idx {
                    0 => raw_w,
                    1 => (raw_w * 9) / 20,
                    _ => raw_w / 4,
                }
            })
            .sum();
        let non_wildcard_count = in_spec
            .iter()
            .filter(|el| !el.allowed_types().iter().any(|t| t.data.as_str() == "item"))
            .count() as i32;
        let predicate_demotion = if in_spec.len() == 1
            && in_spec[0].allowed_types().len() == 1
            && in_spec[0].elemtype.data.as_str() == "item"
            && out_spec.len() == 1
            && out_spec[0].elemtype.data.as_str() == "boolean"
        {
            4
        } else {
            0
        };
        let query_pair_boost = if looks_like_structural_query_pair(stack)
            && matches!(
                word,
                "trusted" | "graph-query" | "graph-watch" | "graph-cypher"
            ) {
            45
        } else {
            0
        };
        spec_sum + (non_wildcard_count * 4) - predicate_demotion + query_pair_boost
    };

    let clamped_boost = suggest_boost.clamp(-50, 120);
    score += clamped_boost;
    score += mru_bonus(word, mru_words);

    let is_primary = score >= 40 || (is_peer_word && score >= 20) || clamped_boost >= 30;
    (score, is_primary)
}

fn resolve_module_and_peer(
    entry: &Entry,
    w_str: &str,
    ctx: &SuggestContext<'_>,
) -> (String, bool) {
    if let Some(peer_name) = ctx.peer_modules.and_then(|m| m.get(&entry.namespace)) {
        return (peer_name.clone(), true);
    }
    if let Some(local_name) = ctx.local_modules.and_then(|m| m.get(&entry.namespace)) {
        return (local_name.clone(), false);
    }
    (
        module_display_name(entry.namespace.as_slice(), Some(w_str), ctx.subverse_ns),
        false,
    )
}

/// Evaluates EVERY word in `env.dictionary.lingo` against the projected stack for `draft_before_cursor`.
/// Only directly fitting words are included (excluding 0-arity producers when stack is non-empty),
/// and labels contain ONLY the canonical word (never English names).
pub fn suggest_words_for_draft(
    env: &Environment,
    weave_id: &str,
    draft_before_cursor: &str,
    subverse_ns: Option<&[u8]>,
    mru_words: &[String],
) -> WordSuggestionsResult {
    let ctx = SuggestContext {
        subverse_ns,
        ..Default::default()
    };
    suggest_words_for_draft_with_context(env, weave_id, draft_before_cursor, &ctx, mru_words)
}

fn suggest_tie_key(w_str: &str, names: &[String]) -> (usize, usize, String) {
    let leading_dots = w_str.chars().take_while(|&c| c == '•').count();
    let best_name = names
        .iter()
        .filter(|n| !n.trim().is_empty())
        .map(|n| n.to_lowercase())
        .min_by(|a, b| {
            a.chars()
                .count()
                .cmp(&b.chars().count())
                .then_with(|| a.cmp(b))
        })
        .unwrap_or_else(|| w_str.to_lowercase());
    (leading_dots, best_name.chars().count(), best_name)
}

pub fn suggest_words_for_draft_with_context(
    env: &Environment,
    weave_id: &str,
    draft_before_cursor: &str,
    ctx: &SuggestContext<'_>,
    mru_words: &[String],
) -> WordSuggestionsResult {
    let (proj_stack, _scan) = project_stack_with_draft(env, draft_before_cursor);
    let boosts = ctx
        .dynamic_boost_fn
        .map(|f| f(&proj_stack))
        .unwrap_or_default();
    let mut ranked_words: Vec<((usize, usize, String), SuggestedWord)> = Vec::new();
    let mut module_counts: BTreeMap<String, u32> = BTreeMap::new();

    for (w, entry) in env.dictionary.lingo.iter() {
        let w_str = w.data.as_str();
        if w_str.starts_with('_') {
            continue;
        }
        let is_zero_arity = entry.spec.as_ref().is_some_and(|(in_s, _)| in_s.is_empty());
        if is_zero_arity && !proj_stack.is_empty() {
            continue;
        }

        let (fits, slot_checks) =
            check_entry_fits_stack(w_str, entry, &proj_stack, weave_id, env);
        if !fits {
            continue;
        }

        let (module, is_peer_word) = resolve_module_and_peer(entry, w_str, ctx);
        *module_counts.entry(module.clone()).or_insert(0) += 1;

        let is_error_tos = proj_stack.first().is_some_and(|s| match s {
            ProjectedSlot::Concrete(Item::Error(_)) => true,
            ProjectedSlot::Abstract { type_name, .. } => type_name == "error",
            _ => false,
        });
        let mut boost = boosts.get(w_str).copied().unwrap_or(0);
        if is_error_tos && w_str == "🗑️" {
            boost += 120;
        }
        let (mut score, mut is_primary) = score_fitting_word(
            w_str,
            entry,
            &proj_stack,
            env,
            mru_words,
            boost,
            is_peer_word,
        );
        if is_error_tos && w_str == "🗑️" {
            score += 60;
            is_primary = true;
        }

        let tie_key = suggest_tie_key(w_str, &entry.names);
        ranked_words.push((
            tie_key,
            SuggestedWord {
                word: w_str.to_string(),
                label: w_str.to_string(),
                doc: entry.doc.clone(),
                is_primary,
                is_peer_word,
                module,
                spec_summary: format_spec_summary(entry),
                slot_checks,
                examples: extract_word_examples(entry),
                score,
            },
        ));
    }

    // Surface `🔳` literal (empty list / false) cleanly when stack is empty
    if proj_stack.is_empty() {
        let module = "Collections".to_string();
        *module_counts.entry(module.clone()).or_insert(0) += 1;
        ranked_words.push((
            (0, 3, "nil".to_string()),
            SuggestedWord {
                word: "🔳".to_string(),
                label: "🔳".to_string(),
                doc: Some("Empty list / false literal".to_string()),
                is_primary: false,
                is_peer_word: false,
                module,
                spec_summary: "( -- list )".to_string(),
                slot_checks: Vec::new(),
                examples: Vec::new(),
                score: 20,
            },
        ));
    }

    ranked_words.sort_by(|a, b| {
        b.1.score
            .cmp(&a.1.score)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.word.cmp(&b.1.word))
    });
    let words: Vec<SuggestedWord> = ranked_words.into_iter().map(|(_, w)| w).collect();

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
                vec![ProjectedSlot::abstract_core("bytes")],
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
                        vec![ProjectedSlot::abstract_core("association")],
                    ));
                }
                if t.starts_with('[') {
                    out.push((
                        "read",
                        "Parse EDN string as list",
                        vec![ProjectedSlot::abstract_core("list")],
                    ));
                }
            } else {
                out.push((
                    "number",
                    "Parse string to number",
                    vec![ProjectedSlot::abstract_core("number")],
                ));
                out.push((
                    "decodejson",
                    "Decode JSON string",
                    vec![ProjectedSlot::abstract_core("association")],
                ));
            }
        }
        "bytes" => {
            out.push((
                "string",
                "Decode UTF-8 bytes to string",
                vec![ProjectedSlot::abstract_core("string")],
            ));
        }
        "list" => {
            if let ProjectedSlot::Concrete(Item::List(l)) = slot {
                if extract_assoc_entries(&Item::List(l.clone())).is_some() {
                    out.push((
                        "association",
                        "Promote pair-list to association",
                        vec![ProjectedSlot::abstract_core("association")],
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
                vec![ProjectedSlot::abstract_core("set")],
            ));
        }
        "stream" => {
            out.push((
                "stream-info",
                "Inspect stream metadata association",
                vec![ProjectedSlot::abstract_core("association")],
            ));
        }
        "association" => {
            if let ProjectedSlot::Concrete(item) = slot {
                if let Some(entries) = extract_assoc_entries(item) {
                    let is_stream_cap = entries
                        .get("type")
                        .and_then(|v| match v {
                            Item::String(s) => Some(s.as_str()),
                            Item::Word(w) => Some(w.data.as_str()),
                            _ => None,
                        })
                        .is_some_and(|t| t.eq_ignore_ascii_case("stream"))
                        && entries.contains_key("id");
                    if is_stream_cap {
                        out.push((
                            "node [peer] 🔍 over stream-follow 🗑️ stream-query graph-watch",
                            "Follow stream capability and watch its nodes via graph-watch",
                            vec![ProjectedSlot::abstract_core("pipe")],
                        ));
                    }
                }
            }
        }
        "pipe" => {
            out.push((
                "📤",
                "Take next item from pipe",
                vec![
                    ProjectedSlot::abstract_core("item"),
                    ProjectedSlot::abstract_core("pipe"),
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
                vec![ProjectedSlot::abstract_core("list")],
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
        && check_projected_spec_elem(&proj_stack[0], &in_spec[0], &entry.namespace, env)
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
    let ctx = SuggestContext {
        subverse_ns,
        ..Default::default()
    };
    complete_token_with_context(env, prefix, draft_before_cursor, weave_id, &ctx, mru_words)
}

pub fn complete_token_with_context(
    env: &Environment,
    prefix: &str,
    draft_before_cursor: &str,
    weave_id: &str,
    ctx: &SuggestContext<'_>,
    mru_words: &[String],
) -> Vec<WordCompletion> {
    let q = prefix.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let q_lower = q.to_lowercase();
    let (proj_stack, _scan) = project_stack_with_draft(env, draft_before_cursor);
    let boosts = ctx
        .dynamic_boost_fn
        .map(|f| f(&proj_stack))
        .unwrap_or_default();

    struct CompletionCandidate {
        /// 0 = exact (canonical or alias), 1 = prefix (canonical or alias), 2 = contains
        match_strength: u8,
        fits: bool,
        base_score: i32,
        matched_len: usize,
        is_alias: bool,
        matched_lower: String,
        completion: WordCompletion,
    }

    let mut candidates: Vec<CompletionCandidate> = Vec::new();

    for (w, entry) in env.dictionary.lingo.iter() {
        let w_str = w.data.as_str();
        if w_str.starts_with('_') {
            continue;
        }
        let w_lower = w_str.to_lowercase();

        let shortest_matching_alias = |pred: &dyn Fn(&str) -> bool| -> Option<(String, String)> {
            entry
                .names
                .iter()
                .filter_map(|n| {
                    let lower = n.to_lowercase();
                    pred(&lower).then(|| (n.clone(), lower))
                })
                .min_by(|a, b| {
                    a.1.chars()
                        .count()
                        .cmp(&b.1.chars().count())
                        .then_with(|| a.1.cmp(&b.1))
                })
        };

        let (match_strength, is_alias, matched_alias, matched_lower): (
            u8,
            bool,
            Option<String>,
            String,
        ) = if w_lower == q_lower {
            (0, false, None, w_lower)
        } else if let Some((alias, alias_lower)) =
            shortest_matching_alias(&|n| n == q_lower)
        {
            (0, true, Some(alias), alias_lower)
        } else if w_lower.starts_with(&q_lower) {
            (1, false, None, w_lower)
        } else if let Some((alias, alias_lower)) =
            shortest_matching_alias(&|n| n.starts_with(&q_lower))
        {
            (1, true, Some(alias), alias_lower)
        } else if w_lower.contains(&q_lower) {
            (2, false, None, w_lower)
        } else if let Some((alias, alias_lower)) =
            shortest_matching_alias(&|n| n.contains(&q_lower))
        {
            (2, true, Some(alias), alias_lower)
        } else {
            continue;
        };

        let (fits, slot_checks) =
            check_entry_fits_stack(w_str, entry, &proj_stack, weave_id, env);
        let (module, is_peer_word) = resolve_module_and_peer(entry, w_str, ctx);
        let mut boost = boosts.get(w_str).copied().unwrap_or(0);
        if w_str == "🗑️"
            && proj_stack.first().is_some_and(|s| match s {
                ProjectedSlot::Concrete(Item::Error(_)) => true,
                ProjectedSlot::Abstract { type_name, .. } => type_name == "error",
                _ => false,
            })
        {
            boost += 120;
        }
        let (base_score, _) = if fits {
            score_fitting_word(
                w_str,
                entry,
                &proj_stack,
                env,
                mru_words,
                boost,
                is_peer_word,
            )
        } else {
            (mru_bonus(w_str, mru_words) + boost.clamp(-50, 120), false)
        };
        let bridges = if fits {
            Vec::new()
        } else {
            compute_bridges_for_word(w_str, entry, &proj_stack, weave_id, env)
        };

        let matched_len = matched_lower.chars().count();
        candidates.push(CompletionCandidate {
            match_strength,
            fits,
            base_score,
            matched_len,
            is_alias,
            matched_lower,
            completion: WordCompletion {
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
        });
    }

    // Also include `🔳` literal for empty/nothing/false/nil
    const NOTHING_ALIASES: &[&str] = &["nothing", "empty", "false", "nil"];
    let nothing_match = if "🔳" == q {
        Some((0u8, false, None, "🔳".to_string()))
    } else if let Some(&a) = NOTHING_ALIASES.iter().find(|a| **a == q_lower) {
        Some((0u8, true, Some(a.to_string()), a.to_string()))
    } else if let Some(&a) = NOTHING_ALIASES
        .iter()
        .filter(|a| a.starts_with(&q_lower))
        .min_by_key(|a| (a.len(), **a))
    {
        Some((1u8, true, Some(a.to_string()), a.to_string()))
    } else {
        None
    };
    if let Some((match_strength, is_alias, matched_alias, matched_lower)) = nothing_match {
        let matched_len = matched_lower.chars().count();
        candidates.push(CompletionCandidate {
            match_strength,
            fits: true,
            base_score: 20,
            matched_len,
            is_alias,
            matched_lower,
            completion: WordCompletion {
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
        });
    }

    candidates.sort_by(|a, b| {
        a.match_strength
            .cmp(&b.match_strength)
            .then_with(|| b.fits.cmp(&a.fits))
            .then_with(|| b.base_score.cmp(&a.base_score))
            .then_with(|| a.matched_len.cmp(&b.matched_len))
            .then_with(|| a.is_alias.cmp(&b.is_alias))
            .then_with(|| a.matched_lower.cmp(&b.matched_lower))
            .then_with(|| a.completion.word.cmp(&b.completion.word))
    });

    candidates
        .into_iter()
        .take(12)
        .map(|c| c.completion)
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
