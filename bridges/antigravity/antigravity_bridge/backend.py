"""Antigravity ACP (`agy acp`) stdio JSON-RPC backend + deterministic mock backend."""

from __future__ import annotations

import asyncio
import base64
import hashlib
import json
import os
import re
import shutil
import time
import uuid
from abc import ABC, abstractmethod
from collections import deque
from collections.abc import Awaitable, Callable
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any


DEFAULT_STREAM_EMIT_INTERVAL_S = float(os.environ.get("SUBVERSE_AGY_STREAM_INTERVAL", "1.0"))

ACP_PROTOCOL_VERSION = 1
ACP_SESSION_NOT_FOUND_CODE = -32002
ACP_AUTH_REQUIRED_CODE = -32000

ACP_MAX_ITEM_BYTES = 20 * 1024 * 1024  # 20 MiB per media item
ACP_MAX_TOTAL_INLINE_BYTES = 30 * 1024 * 1024  # 30 MiB total inline media per prompt
ACP_STREAM_READER_LIMIT = 64 * 1024 * 1024  # 64 MiB NDJSON line buffer limit

_FILE_WRITE_TOOLS = frozenset(
    {
        "create_file",
        "write_file",
        "write_to_file",
        "edit_file",
        "replace_file_content",
        "multi_replace_file_content",
    }
)
_READ_ONLY_TOOLS = frozenset(
    {
        "read_file",
        "view_file",
        "view_file_outline",
        "view_code_item",
        "list_directory",
        "list_dir",
        "grep_search",
        "find_by_name",
        "find_file",
        "search_directory",
    }
)
_VERBOSE_READ_TOOLS = _READ_ONLY_TOOLS | _FILE_WRITE_TOOLS

_EFFORT_ALIASES: dict[str, tuple[str, ...]] = {
    "none": ("none",),
    "low": ("low",),
    "medium": ("medium",),
    "high": ("high",),
    "xhigh": ("xhigh", "extra"),
    "extra": ("xhigh", "extra"),
    "max": ("max", "xhigh", "extra", "high"),
}

_TRAILING_EFFORT_SUFFIX_RE = re.compile(r"-(none|low|medium|high|xhigh|extra|max)$", re.IGNORECASE)


class AcpError(RuntimeError):
    """Base error for ACP transport or JSON-RPC failures."""


class AcpRpcError(AcpError):
    """Structured JSON-RPC error returned by `agy acp`."""

    def __init__(self, code: int, message: str, data: Any = None) -> None:
        super().__init__(f"ACP RPC error {code}: {message}")
        self.code = int(code)
        self.rpc_message = message
        self.data = data


def resolve_default_agy_bin() -> str:
    """Finds the `agy` CLI binary via `SUBVERSE_AGY_BIN`, `PATH`, or `~/.local/bin/agy`."""
    env_bin = os.environ.get("SUBVERSE_AGY_BIN", "").strip()
    if env_bin:
        return str(Path(env_bin).expanduser())
    found = shutil.which("agy")
    if found:
        return found
    local_cand = Path.home() / ".local" / "bin" / "agy"
    if local_cand.exists():
        return str(local_cand)
    return "agy"


@dataclass
class StagedAttachment:
    attachment_id: str
    kind: str  # "image" | "file"
    filename: str
    mime_type: str
    data: bytes


def is_turbo_policy(policy_name: str) -> bool:
    return policy_name in ("turbo", "autonomous")


def sdk_conversation_id_for_scope(convo_id: str) -> str:
    """Deterministic 32-hex identifier for a Subverse conversation scope."""
    return hashlib.sha256(f"subverse:{convo_id}".encode("utf-8")).hexdigest()[:32]


@dataclass
class ScopeConfig:
    workspace_slug: str
    workspace_path: str
    model: str = "auto"
    effort: str = "high"
    policy: str = "confirm"  # "strict" | "confirm" | "turbo"


@dataclass
class ApprovalRequestInfo:
    request_id: str
    tool_name: str
    command_or_summary: str
    args: dict[str, Any] = field(default_factory=dict)
    reason: str = ""


@dataclass
class ThoughtStepEvent:
    item_key: str
    text: str
    done: bool = False


@dataclass
class ToolStepEvent:
    item_key: str
    tool_name: str
    summary: str
    status: str  # "running" | "ok" | "error"
    output_preview: str = ""
    error: str = ""


@dataclass
class DocumentStepEvent:
    item_key: str
    title: str
    body: str
    summary: str = ""
    is_final: bool = False
    done: bool = False


TurnStepEvent = ThoughtStepEvent | ToolStepEvent | DocumentStepEvent


def _clip_line(text: str, limit: int = 160) -> str:
    clean = " ".join(text.split())
    if len(clean) > limit:
        return clean[: limit - 1].rstrip() + "…"
    return clean


def _extract_markdown_title_and_summary(
    md: str, fallback_title: str, meta_summary: str = ""
) -> tuple[str, str]:
    title = fallback_title
    first_prose = ""
    for raw_line in md.splitlines():
        stripped = raw_line.strip()
        if not stripped:
            continue
        if title == fallback_title and stripped.startswith("# "):
            cand = stripped[2:].strip()
            if cand:
                title = cand[:120]
                continue
        if not first_prose:
            cleaned = stripped.lstrip("#>*-`").strip()
            cleaned = " ".join(cleaned.split())
            if cleaned:
                first_prose = cleaned
        if title != fallback_title and first_prose:
            break
    summary_src = meta_summary.strip() or first_prose
    return title, _clip_line(summary_src, 160) if summary_src else ""


def _summarize_tool_call(
    tool_name: str, args: dict[str, Any], canonical_path: str | None = None
) -> str:
    tlow = tool_name.lower()
    if tlow in ("run_command", "execute", "bash", "shell"):
        cmd = str(args.get("CommandLine") or args.get("command") or args.get("cmd") or "").strip()
        return _clip_line(cmd, 180) if cmd else "shell command"

    path_val = str(
        canonical_path
        or args.get("AbsolutePath")
        or args.get("TargetFile")
        or args.get("Path")
        or args.get("file_path")
        or args.get("path")
        or args.get("DirectoryPath")
        or args.get("SearchPath")
        or args.get("SearchDirectory")
        or ""
    ).strip()

    if tlow in ("view_file", "read_file"):
        start_l = args.get("StartLine") or args.get("start_line")
        end_l = args.get("EndLine") or args.get("end_line")
        if path_val and start_l is not None and end_l is not None:
            return f"{path_val} (L{start_l}-{end_l})"
        if path_val:
            return path_val

    if tlow in _FILE_WRITE_TOOLS:
        if path_val:
            return path_val

    if tlow in ("search_directory", "grep_search", "find_file", "find_by_name"):
        q = str(args.get("Query") or args.get("Pattern") or args.get("query") or "").strip()
        if q and path_val:
            return f"{q!r} in {path_val}"
        if q:
            return repr(q)
        if path_val:
            return path_val

    if tlow in ("list_directory", "list_dir") and path_val:
        return path_val

    if tlow == "invoke_subagent":
        role = str(args.get("Role") or args.get("role") or args.get("TypeName") or "").strip()
        if role:
            return role

    if tlow == "search_web":
        q = str(args.get("query") or args.get("Query") or "").strip()
        if q:
            return repr(q)

    if tlow == "read_url_content":
        u = str(args.get("url") or args.get("Url") or "").strip()
        if u:
            return u

    if path_val:
        return path_val

    parts: list[str] = []
    for k, v in list(args.items())[:3]:
        if k == "ArtifactMetadata":
            continue
        vs = _clip_line(str(v), 50)
        parts.append(f"{k}={vs}")
    return ", ".join(parts)


def _summarize_diff_content(content_items: Any) -> str:
    if not isinstance(content_items, list):
        return ""
    diff_summaries: list[str] = []
    for entry in content_items:
        if not isinstance(entry, dict) or entry.get("type") != "diff":
            continue
        old_txt = str(entry.get("oldText") or "")
        new_txt = str(entry.get("newText") or "")
        added = len(new_txt.splitlines()) if new_txt else 0
        removed = len(old_txt.splitlines()) if old_txt else 0
        diff_summaries.append(f"+{added}/-{removed} lines")
    return ", ".join(diff_summaries[:3])


def _extract_acp_content_text(content_items: Any) -> str:
    if isinstance(content_items, dict):
        if content_items.get("type") == "text":
            return str(content_items.get("text") or "")
        inner = content_items.get("content")
        if isinstance(inner, dict) and inner.get("type") == "text":
            return str(inner.get("text") or "")
        return ""
    if isinstance(content_items, list):
        chunks: list[str] = []
        for entry in content_items:
            txt = _extract_acp_content_text(entry)
            if txt:
                chunks.append(txt)
        return "\n".join(chunks)
    return ""


def _summarize_tool_result(
    tool_name: str, result: Any, content_items: Any = None
) -> str:
    tlow = tool_name.lower()
    diff_note = _summarize_diff_content(content_items)
    if tlow in _FILE_WRITE_TOOLS:
        return diff_note
    if tlow in _VERBOSE_READ_TOOLS:
        return ""
    text = ""
    if isinstance(result, dict):
        parts: list[str] = []
        if "exit_code" in result or "ExitCode" in result:
            code = result.get("exit_code", result.get("ExitCode"))
            parts.append(f"exit={code}")
        body = (
            result.get("combined_output")
            or result.get("output")
            or result.get("stdout")
            or result.get("summary")
            or ""
        )
        body_s = str(body).strip()
        if not body_s and content_items:
            body_s = _extract_acp_content_text(content_items).strip()
        if body_s:
            # Strip noisy "Command exited with code X.\n\nCommand output:\n" prefix when exit_code is already shown
            if "Command output:\n" in body_s:
                body_s = body_s.split("Command output:\n", 1)[1].strip()
            lines = [ln.rstrip() for ln in body_s.splitlines() if ln.strip()]
            if lines:
                parts.append("\n".join(lines[-4:]))
        text = "\n".join(parts)
    elif isinstance(result, str) and result.strip():
        raw = result.strip()
        lines = [ln.rstrip() for ln in raw.splitlines() if ln.strip()]
        text = "\n".join(lines[-4:]) if tlow == "run_command" else _clip_line(raw, 200)
    elif content_items:
        raw = _extract_acp_content_text(content_items).strip()
        if raw:
            lines = [ln.rstrip() for ln in raw.splitlines() if ln.strip()]
            text = "\n".join(lines[-4:]) if tlow == "run_command" else _clip_line(raw, 200)
    elif diff_note:
        text = diff_note

    if len(text) > 320:
        return "…" + text[-319:]
    return text


def _detect_artifact_markdown_path(
    tool_name: str,
    args: dict[str, Any],
    canonical_path: str | None,
    app_data_dir: str | None,
) -> tuple[Path, str] | None:
    if tool_name.lower() not in _FILE_WRITE_TOOLS:
        return None
    raw_path = str(
        canonical_path
        or args.get("TargetFile")
        or args.get("Path")
        or args.get("AbsolutePath")
        or args.get("file_path")
        or args.get("path")
        or ""
    ).strip()
    if not raw_path:
        return None
    p = Path(raw_path)
    if p.suffix.lower() != ".md":
        return None

    art_meta = args.get("ArtifactMetadata")
    if isinstance(art_meta, dict):
        if art_meta.get("UserFacing") is False:
            return None
        return (p, str(art_meta.get("Summary") or "").strip())

    candidate_dirs = [app_data_dir] if app_data_dir else []
    default_cli_dir = Path.home() / ".gemini" / "antigravity-cli"
    if str(default_cli_dir) not in candidate_dirs:
        candidate_dirs.append(str(default_cli_dir))

    for base_dir in candidate_dirs:
        if not base_dir:
            continue
        try:
            brain_root = (Path(base_dir) / "brain").resolve()
            resolved = p.resolve()
            rel = resolved.relative_to(brain_root)
            parts_low = [part.lower() for part in rel.parts]
            if ".system_generated" not in parts_low and "scratch" not in parts_low:
                return (p, "")
        except Exception:
            continue
    return None


def _extract_tool_paths(
    args: dict[str, Any], locations: Any = None, content_items: Any = None
) -> list[str]:
    paths: list[str] = []
    if isinstance(locations, list):
        for loc in locations:
            if isinstance(loc, dict) and loc.get("path"):
                paths.append(str(loc["path"]))
    if isinstance(content_items, list):
        for entry in content_items:
            if isinstance(entry, dict) and entry.get("path"):
                paths.append(str(entry["path"]))
    for key in ("AbsolutePath", "TargetFile", "Path", "file_path", "path", "DirectoryPath", "SearchPath"):
        val = args.get(key)
        if isinstance(val, str) and val.strip():
            paths.append(val.strip())
    deduped: list[str] = []
    for p in paths:
        if p not in deduped:
            deduped.append(p)
    return deduped


def _is_path_within_workspace(raw_path: str, workspace_path: str) -> bool:
    try:
        ws_root = Path(workspace_path).resolve()
        candidate = Path(raw_path)
        if not candidate.is_absolute():
            candidate = ws_root / candidate
        resolved = candidate.resolve()
        return resolved == ws_root or resolved.is_relative_to(ws_root)
    except Exception:
        return False


def _pick_permission_option_id(options: list[dict[str, Any]], *, approved: bool) -> str:
    if approved:
        for preferred_kind in ("allow_once", "allow_always"):
            for opt in options:
                if str(opt.get("kind") or "").lower() == preferred_kind and opt.get("optionId"):
                    return str(opt["optionId"])
        for opt in options:
            oid = str(opt.get("optionId") or "")
            name = str(opt.get("name") or "")
            kind = str(opt.get("kind") or "")
            if oid and ("allow" in kind.lower() or "allow" in oid.lower() or "allow" in name.lower()):
                return oid
        return "allow"

    for preferred_kind in ("reject_once", "reject_always"):
        for opt in options:
            if str(opt.get("kind") or "").lower() == preferred_kind and opt.get("optionId"):
                return str(opt["optionId"])
    for opt in options:
        oid = str(opt.get("optionId") or "")
        name = str(opt.get("name") or "")
        kind = str(opt.get("kind") or "")
        low = f"{kind} {oid} {name}".lower()
        if oid and ("reject" in low or "deny" in low):
            return oid
    return "deny"


def build_acp_prompt_blocks(
    workspace_path: str,
    prompt: str,
    attachments: list[StagedAttachment],
    *,
    max_item_bytes: int = ACP_MAX_ITEM_BYTES,
    max_total_inline_bytes: int = ACP_MAX_TOTAL_INLINE_BYTES,
) -> list[dict[str, Any]]:
    """Builds ACP v1 `session/prompt` ContentBlock entries respecting 20 MiB / 30 MiB limits."""
    blocks: list[dict[str, Any]] = []
    notes: list[str] = []
    inbox_dir = Path(workspace_path) / ".subverse_inbox"
    inline_bytes_used = 0
    used_filenames: set[str] = set()

    def _stage_to_inbox(att: StagedAttachment) -> Path:
        inbox_dir.mkdir(parents=True, exist_ok=True)
        raw_name = Path(att.filename or f"{att.attachment_id}.bin").name or f"{att.attachment_id}.bin"
        safe_name = raw_name
        if safe_name in used_filenames:
            safe_name = f"{att.attachment_id}_{raw_name}"
        used_filenames.add(safe_name)
        dest = inbox_dir / safe_name
        dest.write_bytes(att.data)
        return dest

    for att in attachments:
        mime = (att.mime_type or "application/octet-stream").lower().strip()
        size = len(att.data)
        can_inline = size <= max_item_bytes and (inline_bytes_used + size) <= max_total_inline_bytes

        if (att.kind == "image" or mime.startswith("image/")) and can_inline:
            img_mime = mime if mime.startswith("image/") else "image/png"
            blocks.append(
                {
                    "type": "image",
                    "data": base64.b64encode(att.data).decode("ascii"),
                    "mimeType": img_mime,
                }
            )
            inline_bytes_used += size
            continue

        if mime.startswith("audio/") and can_inline:
            blocks.append(
                {
                    "type": "audio",
                    "data": base64.b64encode(att.data).decode("ascii"),
                    "mimeType": mime,
                }
            )
            inline_bytes_used += size
            continue

        if (mime == "application/pdf" or mime.startswith("video/")) and can_inline:
            dest = _stage_to_inbox(att)
            blocks.append(
                {
                    "type": "resource",
                    "resource": {
                        "uri": dest.resolve().as_uri(),
                        "mimeType": mime,
                        "blob": base64.b64encode(att.data).decode("ascii"),
                    },
                }
            )
            inline_bytes_used += size
            continue

        dest = _stage_to_inbox(att)
        limit_note = ""
        if not can_inline and (
            att.kind == "image"
            or mime == "application/pdf"
            or mime.startswith(("image/", "audio/", "video/"))
        ):
            limit_note = " (staged on disk: exceeds ACP inline media size limit)"
        notes.append(f"[Attached file staged at {dest} ({mime}, {size} bytes){limit_note}]")

    text_parts = list(notes)
    if prompt.strip():
        text_parts.append(prompt)
    elif not blocks:
        text_parts.append("Please inspect the attached file(s).")
    text_body = "\n".join(text_parts).strip()
    if text_body or not blocks:
        blocks.append({"type": "text", "text": text_body or prompt})
    return blocks


def resolve_acp_model_option(
    requested_model: str,
    options: list[dict[str, Any]],
    default_model: str = "",
) -> str:
    """Resolves `ScopeConfig.model` (`auto`, `pro`, `flash`, or direct slug) to an ACP `model` option value."""
    req = (requested_model or "auto").strip()
    req_low = req.lower()
    values = [str(o.get("value") or "") for o in options if o.get("value")]

    if not values:
        if req_low in ("auto", ""):
            return default_model
        return req

    if req_low in ("auto", ""):
        if default_model and default_model in values:
            return default_model
        return values[0]

    # Exact option value match (case-insensitive)
    for v in values:
        if v.lower() == req_low:
            return v

    # Combined model-effort ID like `gemini-4-carbon-medium` -> `gemini-4-carbon`
    stripped = _TRAILING_EFFORT_SUFFIX_RE.sub("", req_low)
    if stripped != req_low:
        for v in values:
            if v.lower() == stripped:
                return v

    if req_low == "pro":
        # Prefer frontier Gemini reasoning tiers (Neon / Carbon), excluding orchestrator meta-agents
        for kw in ("neon", "carbon", "pro"):
            for v in values:
                vlow = v.lower()
                if kw in vlow and "orchestrator" not in vlow:
                    return v
        return default_model if (default_model and default_model in values) else values[0]

    if req_low == "flash":
        # Prefer fast tiers (Hydrogen / Helium / Flash)
        for kw in ("hydrogen", "helium", "flash"):
            for v in values:
                if kw in v.lower():
                    return v
        return default_model if (default_model and default_model in values) else values[0]

    # Friendly short-slug passthrough (`carbon`, `neon`, `hydrogen`, `helium`, `sonnet`, `opus`)
    for o in options:
        val = str(o.get("value") or "")
        name = str(o.get("name") or "")
        vlow = val.lower()
        if "orchestrator" in vlow and "orchestrator" not in req_low:
            continue
        if req_low in vlow or req_low in name.lower():
            return val

    return req


def resolve_acp_thought_level_option(
    requested_effort: str,
    options: list[dict[str, Any]],
) -> str | None:
    """Maps `ScopeConfig.effort` (`low`, `medium`, `high`, `xhigh`, `max`) to ACP `thought_level`."""
    if not options:
        return None
    req_low = (requested_effort or "high").strip().lower()
    candidates = _EFFORT_ALIASES.get(req_low, (req_low,))
    for cand in candidates:
        for opt in options:
            val = str(opt.get("value") or "")
            name = str(opt.get("name") or "")
            if val.lower() == cand or name.lower() == cand:
                return val
    # Fallback to last (highest) option for high/xhigh/max, or first option for low
    if req_low in ("high", "xhigh", "extra", "max"):
        return str(options[-1].get("value") or "") or None
    return str(options[0].get("value") or "") or None


def acp_mode_for_policy(policy_name: str) -> str:
    """Maps Subverse policy (`strict`, `confirm`, `turbo`) to ACP mode ID."""
    if policy_name == "strict":
        return "default"
    return "accept-edits"


def parse_quota_summary_from_usage_markdown(usage_md: str) -> str:
    """Extracts a concise one-line quota summary from `agy acp` `/usage` Markdown output."""
    if not usage_md.strip():
        return ""
    section = ""
    gemini_parts: list[str] = []
    other_parts: list[str] = []
    for raw_line in usage_md.splitlines():
        line = raw_line.strip()
        if not line:
            continue
        low = line.lower()
        if "**gemini" in low:
            section = "gemini"
            continue
        if "**claude" in low or "**gpt" in low:
            section = "other"
            continue
        if line.startswith("#"):
            section = ""
            continue
        if line.startswith("- ") and "limit remaining:" in low:
            cleaned = line[2:].strip()
            if section == "gemini":
                gemini_parts.append(cleaned)
            elif section == "other":
                other_parts.append(cleaned)
            else:
                gemini_parts.append(cleaned)
    pieces: list[str] = []
    if gemini_parts:
        pieces.append("Gemini: " + "; ".join(gemini_parts))
    if other_parts:
        pieces.append("Claude/GPT: " + "; ".join(other_parts))
    return " | ".join(pieces)


@dataclass
class _AcpSessionRuntime:
    session_id: str
    convo_id: str
    cwd: str
    default_model: str = ""
    current_model: str = ""
    current_effort: str = ""
    current_mode: str = "default"
    model_options: list[dict[str, Any]] = field(default_factory=list)
    effort_options: list[dict[str, Any]] = field(default_factory=list)
    mode_options: list[dict[str, Any]] = field(default_factory=list)
    tier_name: str = ""
    context_used: int = 0
    context_size: int = 0
    last_turn_tokens: int = 0

    def apply_session_payload(self, payload: dict[str, Any]) -> None:
        meta_agy = (payload.get("_meta") or {}).get("antigravity") or {}
        tier = meta_agy.get("tier")
        if isinstance(tier, dict) and tier.get("name"):
            self.tier_name = str(tier["name"])

        modes_obj = payload.get("modes")
        if isinstance(modes_obj, dict):
            if modes_obj.get("currentModeId"):
                self.current_mode = str(modes_obj["currentModeId"])
            avail_modes = modes_obj.get("availableModes")
            if isinstance(avail_modes, list):
                self.mode_options = [
                    {"value": m.get("id"), "name": m.get("name", m.get("id"))}
                    for m in avail_modes
                    if isinstance(m, dict) and m.get("id")
                ]

        cfg_opts = payload.get("configOptions")
        if isinstance(cfg_opts, list):
            self.apply_config_options(cfg_opts)
        elif not self.model_options:
            models_obj = payload.get("models")
            if isinstance(models_obj, dict):
                avail = models_obj.get("availableModels")
                if isinstance(avail, list):
                    seen_bases: list[dict[str, Any]] = []
                    seen_set: set[str] = set()
                    for entry in avail:
                        if not isinstance(entry, dict) or not entry.get("modelId"):
                            continue
                        mid = str(entry["modelId"])
                        base = _TRAILING_EFFORT_SUFFIX_RE.sub("", mid)
                        if base not in seen_set:
                            seen_set.add(base)
                            seen_bases.append({"value": base, "name": str(entry.get("name") or base)})
                    if seen_bases:
                        self.model_options = seen_bases
                cur_mid = str(models_obj.get("currentModelId") or "")
                if cur_mid:
                    base_cur = _TRAILING_EFFORT_SUFFIX_RE.sub("", cur_mid)
                    self.current_model = base_cur
                    if not self.default_model:
                        self.default_model = base_cur

    def apply_config_options(self, cfg_opts: list[Any]) -> None:
        has_effort = False
        for opt in cfg_opts:
            if not isinstance(opt, dict):
                continue
            oid = str(opt.get("id") or "")
            cur_val = str(opt.get("currentValue") or "")
            raw_options = [o for o in (opt.get("options") or []) if isinstance(o, dict)]
            if oid == "model":
                self.model_options = raw_options
                if cur_val:
                    self.current_model = cur_val
                    if not self.default_model:
                        self.default_model = cur_val
            elif oid == "thought_level":
                has_effort = True
                self.effort_options = raw_options
                if cur_val:
                    self.current_effort = cur_val
            elif oid == "mode":
                self.mode_options = raw_options
                if cur_val:
                    self.current_mode = cur_val
        if not has_effort and cfg_opts:
            # Active model offers no thought_level variants
            self.effort_options = []


class AgentBackend(ABC):
    @abstractmethod
    async def run_turn(
        self,
        *,
        turn_id: str,
        convo_id: str,
        config: ScopeConfig,
        prompt: str,
        attachments: list[StagedAttachment],
        on_event: Callable[[TurnStepEvent], Awaitable[None]],
        on_approval: Callable[[ApprovalRequestInfo], Awaitable[bool]],
        prior_context: str = "",
    ) -> None:
        """Executes a single conversational turn in `config.workspace_path`."""

    async def notify_config_updated(self, convo_id: str, config: ScopeConfig) -> None:
        """Notifies the backend of an immediate mid-session model/effort/policy change."""
        return None

    async def get_scope_runtime_status(
        self, convo_id: str, config: ScopeConfig, *, fetch_quota: bool = False
    ) -> dict[str, Any]:
        """Returns backend runtime metadata (ACP session ID, resolved model, quota, etc.)."""
        return {
            "backend": self.__class__.__name__,
            "resolved_model": config.model,
            "resolved_effort": config.effort,
        }

    async def query_usage(self, convo_id: str, config: ScopeConfig) -> str:
        """Queries live session token usage and account quota if supported."""
        return f"Model: `{config.model}` | Effort: `{config.effort}` | Policy: `{config.policy}`"

    async def aclose(self) -> None:
        return None


class AcpAntigravityBackend(AgentBackend):
    """Live `agy acp` stdio JSON-RPC 2.0 backend running against cached Google OAuth."""

    def __init__(
        self,
        *,
        agy_bin: str | Path | None = None,
        agy_extra_args: list[str] | None = None,
        data_dir: str | Path | None = None,
        app_data_dir: str | Path | None = None,
        save_dir: str | Path | None = None,
        session_map_path: str | Path | None = None,
        cli_dir_name: str | None = None,
        trusted_workspaces: list[str] | None = None,
        allow_gemini_api_key: bool | None = None,
        stream_emit_interval: float = DEFAULT_STREAM_EMIT_INTERVAL_S,
        rpc_timeout: float = 60.0,
    ) -> None:
        self.agy_bin = str(agy_bin) if agy_bin else resolve_default_agy_bin()
        self.agy_extra_args = list(agy_extra_args or [])
        base_data_dir = Path(data_dir) if data_dir else (Path(save_dir) if save_dir else None)
        self.data_dir = base_data_dir
        if self.data_dir:
            self.data_dir.mkdir(parents=True, exist_ok=True)
        self.app_data_dir = (
            str(app_data_dir)
            if app_data_dir
            else str(Path.home() / ".gemini" / "antigravity-cli")
        )
        if session_map_path is not None:
            self.session_map_path: Path | None = Path(session_map_path)
        elif self.data_dir is not None:
            self.session_map_path = self.data_dir / "acp_sessions.json"
        else:
            self.session_map_path = None

        if allow_gemini_api_key is None:
            env_opt_in = os.environ.get("SUBVERSE_AGY_ALLOW_GEMINI_API_KEY", "").strip().lower()
            self.allow_gemini_api_key = env_opt_in in ("1", "true", "yes")
        else:
            self.allow_gemini_api_key = bool(allow_gemini_api_key)

        if cli_dir_name is None:
            env_cli_dir = os.environ.get("SUBVERSE_AGY_CLI_DIR_NAME")
            if env_cli_dir is not None:
                self.cli_dir_name = env_cli_dir.strip() or None
            elif Path(self.agy_bin).name.startswith("agy"):
                self.cli_dir_name = "subverse_acp"
            else:
                self.cli_dir_name = None
        else:
            self.cli_dir_name = cli_dir_name.strip() or None

        self.trusted_workspaces = list(trusted_workspaces or [])
        self.stream_emit_interval = max(0.0, float(stream_emit_interval))
        self.rpc_timeout = float(rpc_timeout)

        # Persisted Subverse convo_id -> ACP sessionId
        self.persisted_sessions: dict[str, str] = {}
        self._external_save_hook: Callable[[], None] | None = None
        self._load_persisted_sessions()

        # Subprocess + JSON-RPC multiplex state
        self._proc: asyncio.subprocess.Process | None = None
        self._proc_lock = asyncio.Lock()
        self._write_lock = asyncio.Lock()
        self._stdout_task: asyncio.Task[None] | None = None
        self._stderr_task: asyncio.Task[None] | None = None
        self._bg_tasks: set[asyncio.Task[Any]] = set()
        self._stderr_tail: deque[str] = deque(maxlen=60)
        self._next_rpc_id = 1
        self._pending_rpcs: dict[int | str, asyncio.Future[dict[str, Any]]] = {}
        self._initialized = False
        self.agent_info: dict[str, Any] = {}

        # Active sessions loaded in the current `agy acp` process
        self._sessions_by_convo: dict[str, _AcpSessionRuntime] = {}
        self._sessions_by_id: dict[str, _AcpSessionRuntime] = {}
        self._session_locks: dict[str, asyncio.Lock] = {}

        # Active turn event queues & permission callbacks keyed by ACP sessionId
        self._turn_queues: dict[str, asyncio.Queue[dict[str, Any] | BaseException | None]] = {}
        self._perm_handlers: dict[str, Callable[[dict[str, Any]], Awaitable[dict[str, Any]]]] = {}
        self._active_turn_sessions: set[str] = set()
        self._live_configs: dict[str, ScopeConfig] = {}

        # Cached account/model discovery & quota summary across sessions
        self._known_model_options: list[dict[str, Any]] = []
        self._known_effort_options: list[dict[str, Any]] = []
        self._default_model_id: str = ""
        self._account_tier: str = ""
        self._last_quota_summary: str = ""
        self._last_usage_markdown: str = ""

    def bind_session_store(
        self,
        sessions_dict: dict[str, str],
        save_hook: Callable[[], None],
    ) -> None:
        """Binds `convo_id -> acp_session_id` persistence into `AntigravityBridge`'s `bridge_state.json`."""
        merged = dict(self.persisted_sessions)
        merged.update(sessions_dict)
        sessions_dict.clear()
        sessions_dict.update(merged)
        self.persisted_sessions = sessions_dict
        self._external_save_hook = save_hook
        self._save_persisted_sessions()

    def _load_persisted_sessions(self) -> None:
        if self.session_map_path and self.session_map_path.exists():
            try:
                raw = json.loads(self.session_map_path.read_text(encoding="utf-8"))
                if isinstance(raw, dict):
                    src = raw.get("acp_sessions", raw)
                    if isinstance(src, dict):
                        self.persisted_sessions = {
                            str(k): str(v) for k, v in src.items() if k and v
                        }
            except Exception:
                pass

    def _save_persisted_sessions(self) -> None:
        if self._external_save_hook is not None:
            try:
                self._external_save_hook()
            except Exception:
                pass
        if self.session_map_path is not None:
            try:
                self.session_map_path.parent.mkdir(parents=True, exist_ok=True)
                self.session_map_path.write_text(
                    json.dumps(self.persisted_sessions, indent=2, sort_keys=True),
                    encoding="utf-8",
                )
            except Exception:
                pass

    def _prepare_isolated_cli_settings(self, cwd: str) -> str | None:
        """Prepares an isolated `--cli_dir_name` settings.json so global `allow(*)` rules don't bypass ACP policies."""
        if not self.cli_dir_name:
            return None
        base_app_dir = Path(self.app_data_dir)
        if not base_app_dir.exists():
            return None
        target_dir = base_app_dir / self.cli_dir_name
        try:
            target_dir.mkdir(parents=True, exist_ok=True)
            base_settings: dict[str, Any] = {}
            host_settings_path = base_app_dir / "settings.json"
            if host_settings_path.exists():
                try:
                    loaded = json.loads(host_settings_path.read_text(encoding="utf-8"))
                    if isinstance(loaded, dict):
                        base_settings = dict(loaded)
                except Exception:
                    base_settings = {}

            # Never propagate a forced `"modelProvider": "gemini"` API-key override
            if base_settings.get("modelProvider") == "gemini" and not self.allow_gemini_api_key:
                base_settings.pop("modelProvider", None)

            trusted = list(base_settings.get("trustedWorkspaces") or [])
            for extra_ws in [cwd, *self.trusted_workspaces]:
                if extra_ws:
                    resolved_ws = str(Path(extra_ws).resolve())
                    if resolved_ws not in trusted:
                        trusted.append(resolved_ws)
            base_settings["trustedWorkspaces"] = trusted

            # Allow read-only inspections; route all commands and file writes to ACP `session/request_permission`
            base_settings["permissions"] = {
                "allow": sorted(_READ_ONLY_TOOLS, key=str),
                "ask": ["command(*)", "write_file(*)", "edit_file(*)", "create_file(*)"],
            }
            # Format `read_file` etc. with `(*)` wildcard syntax expected by Antigravity CLI permissions
            base_settings["permissions"]["allow"] = [f"{name}(*)" for name in sorted(_READ_ONLY_TOOLS)]

            (target_dir / "settings.json").write_text(
                json.dumps(base_settings, indent=2),
                encoding="utf-8",
            )
            return self.cli_dir_name
        except Exception:
            return None

    def _build_child_env(self) -> dict[str, str]:
        env = os.environ.copy()
        if not self.allow_gemini_api_key:
            env.pop("GEMINI_API_KEY", None)
        return env

    async def _ensure_started(self, cwd: str) -> None:
        async with self._proc_lock:
            if self._proc is not None and self._proc.returncode is None and self._initialized:
                return
            await self._shutdown_proc_locked()

            ws_dir = Path(cwd)
            run_cwd = str(ws_dir) if ws_dir.exists() else None
            cmd = [self.agy_bin, "acp"]
            cli_subdir = self._prepare_isolated_cli_settings(cwd)
            if cli_subdir:
                cmd.extend(["--cli_dir_name", cli_subdir])
            cmd.extend(self.agy_extra_args)

            self._stderr_tail.clear()
            self._sessions_by_convo.clear()
            self._sessions_by_id.clear()
            self._initialized = False

            self._proc = await asyncio.create_subprocess_exec(
                *cmd,
                stdin=asyncio.subprocess.PIPE,
                stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.PIPE,
                cwd=run_cwd,
                env=self._build_child_env(),
                limit=ACP_STREAM_READER_LIMIT,
            )
            self._stdout_task = asyncio.create_task(self._stdout_reader_loop(self._proc))
            self._stderr_task = asyncio.create_task(self._stderr_reader_loop(self._proc))

            init_res = await self._send_rpc_raw(
                "initialize",
                {
                    "protocolVersion": ACP_PROTOCOL_VERSION,
                    "clientCapabilities": {
                        "fs": {"readTextFile": False, "writeTextFile": False},
                        "terminal": False,
                    },
                    "clientInfo": {
                        "name": "subverse-antigravity-bridge",
                        "version": "0.2.0",
                    },
                },
                timeout=self.rpc_timeout,
            )
            if isinstance(init_res, dict):
                self.agent_info = dict(init_res.get("agentInfo") or {})
            self._initialized = True

    async def _write_jsonrpc(self, payload: dict[str, Any]) -> None:
        proc = self._proc
        if proc is None or proc.stdin is None or proc.stdin.is_closing():
            raise AcpError("agy acp stdin is not open")
        line = (json.dumps(payload, ensure_ascii=False, separators=(",", ":")) + "\n").encode("utf-8")
        async with self._write_lock:
            proc.stdin.write(line)
            await proc.stdin.drain()

    async def _send_notification(self, method: str, params: dict[str, Any]) -> None:
        await self._write_jsonrpc({"jsonrpc": "2.0", "method": method, "params": params})

    async def _send_rpc_raw(
        self, method: str, params: dict[str, Any], *, timeout: float | None = None
    ) -> Any:
        rid = self._next_rpc_id
        self._next_rpc_id += 1
        loop = asyncio.get_running_loop()
        fut: asyncio.Future[dict[str, Any]] = loop.create_future()
        self._pending_rpcs[rid] = fut
        try:
            await self._write_jsonrpc(
                {"jsonrpc": "2.0", "id": rid, "method": method, "params": params}
            )
            msg = await asyncio.wait_for(fut, timeout=timeout)
        except BaseException:
            self._pending_rpcs.pop(rid, None)
            raise

        if "error" in msg and msg["error"] is not None:
            err = msg["error"]
            if isinstance(err, dict):
                raise AcpRpcError(
                    int(err.get("code", -32603)),
                    str(err.get("message") or "ACP RPC error"),
                    err.get("data"),
                )
            raise AcpRpcError(-32603, str(err))
        return msg.get("result")

    async def _stderr_reader_loop(self, proc: asyncio.subprocess.Process) -> None:
        assert proc.stderr is not None
        try:
            while True:
                raw = await proc.stderr.readline()
                if not raw:
                    break
                line = raw.decode("utf-8", errors="replace").rstrip("\r\n")
                if line:
                    self._stderr_tail.append(line)
        except asyncio.CancelledError:
            return
        except Exception:
            return

    async def _stdout_reader_loop(self, proc: asyncio.subprocess.Process) -> None:
        assert proc.stdout is not None
        eof_exc: BaseException | None = None
        try:
            while True:
                raw = await proc.stdout.readline()
                if not raw:
                    break
                stripped = raw.decode("utf-8", errors="replace").strip()
                if not stripped:
                    continue
                if stripped.lower().startswith("content-length:"):
                    length = int(stripped.split(":", 1)[1].strip())
                    while True:
                        sep = await proc.stdout.readline()
                        if not sep or not sep.strip():
                            break
                    body = await proc.stdout.readexactly(length)
                    msg = json.loads(body.decode("utf-8", errors="replace"))
                else:
                    msg = json.loads(stripped)
                if not isinstance(msg, dict):
                    continue
                self._dispatch_incoming_message(msg)
        except asyncio.CancelledError:
            return
        except Exception as exc:
            eof_exc = exc

        tail = "\n".join(self._stderr_tail)
        rc = proc.returncode
        err_msg = f"agy acp stdout closed unexpectedly (rc={rc})"
        if eof_exc is not None:
            err_msg += f": {eof_exc}"
        if tail:
            err_msg += f"\n{tail}"
        err = AcpError(err_msg)
        for _, fut in list(self._pending_rpcs.items()):
            if not fut.done():
                fut.set_exception(err)
        self._pending_rpcs.clear()
        for q in list(self._turn_queues.values()):
            q.put_nowait(err)

    def _dispatch_incoming_message(self, msg: dict[str, Any]) -> None:
        has_id = "id" in msg and msg["id"] is not None
        has_method = "method" in msg and isinstance(msg["method"], str)

        if has_id and not has_method and ("result" in msg or "error" in msg):
            fut = self._pending_rpcs.pop(msg["id"], None)
            if fut is not None and not fut.done():
                fut.set_result(msg)
            return

        if has_id and has_method:
            task = asyncio.create_task(self._handle_server_request(msg))
            self._bg_tasks.add(task)
            task.add_done_callback(self._bg_tasks.discard)
            return

        if has_method and msg["method"] == "session/update":
            params = msg.get("params")
            if not isinstance(params, dict):
                return
            sid = str(params.get("sessionId") or "")
            update = params.get("update")
            if not sid or not isinstance(update, dict):
                return
            self._update_session_runtime_from_notif(sid, update)
            q = self._turn_queues.get(sid)
            if q is not None:
                q.put_nowait(update)

    def _update_session_runtime_from_notif(self, sid: str, update: dict[str, Any]) -> None:
        rt = self._sessions_by_id.get(sid)
        kind = str(update.get("sessionUpdate") or "")
        if kind == "config_option_update":
            cfg_opts = update.get("configOptions")
            if isinstance(cfg_opts, list):
                if rt is not None:
                    rt.apply_config_options(cfg_opts)
                self._cache_global_options(rt)
        elif kind == "current_mode_update":
            mode_id = str(update.get("currentModeId") or update.get("modeId") or "")
            if rt is not None and mode_id:
                rt.current_mode = mode_id
        elif kind == "usage_update" and rt is not None:
            if isinstance(update.get("used"), int):
                rt.context_used = int(update["used"])
            if isinstance(update.get("size"), int):
                rt.context_size = int(update["size"])
            turn_u = ((update.get("_meta") or {}).get("antigravity") or {}).get("turnUsage")
            if isinstance(turn_u, dict) and isinstance(turn_u.get("totalTokens"), int):
                rt.last_turn_tokens = int(turn_u["totalTokens"])

    def _cache_global_options(self, rt: _AcpSessionRuntime | None) -> None:
        if rt is None:
            return
        if rt.model_options:
            self._known_model_options = list(rt.model_options)
        if rt.effort_options:
            self._known_effort_options = list(rt.effort_options)
        if rt.default_model and not self._default_model_id:
            self._default_model_id = rt.default_model
        if rt.tier_name:
            self._account_tier = rt.tier_name

    async def _handle_server_request(self, msg: dict[str, Any]) -> None:
        req_id = msg["id"]
        method = str(msg.get("method") or "")
        params = msg.get("params") if isinstance(msg.get("params"), dict) else {}

        if method == "session/request_permission":
            sid = str(params.get("sessionId") or "")
            handler = self._perm_handlers.get(sid)
            try:
                if handler is not None:
                    result = await handler(params)
                else:
                    options = params.get("options") if isinstance(params.get("options"), list) else []
                    deny_id = _pick_permission_option_id(options, approved=False)
                    result = {"outcome": {"outcome": "selected", "optionId": deny_id}}
                await self._write_jsonrpc({"jsonrpc": "2.0", "id": req_id, "result": result})
            except asyncio.CancelledError:
                try:
                    await self._write_jsonrpc(
                        {
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {"outcome": {"outcome": "cancelled"}},
                        }
                    )
                except Exception:
                    pass
            except Exception:
                options = params.get("options") if isinstance(params.get("options"), list) else []
                deny_id = _pick_permission_option_id(options, approved=False)
                try:
                    await self._write_jsonrpc(
                        {
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {"outcome": {"outcome": "selected", "optionId": deny_id}},
                        }
                    )
                except Exception:
                    pass
            return

        try:
            await self._write_jsonrpc(
                {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {"code": -32601, "message": f"Unsupported client method: {method}"},
                }
            )
        except Exception:
            pass

    async def _get_or_open_session(
        self, convo_id: str, config: ScopeConfig
    ) -> tuple[_AcpSessionRuntime, bool]:
        """Returns `(runtime_session, resumed_existing_history)`."""
        await self._ensure_started(config.workspace_path)
        ws_cwd = str(Path(config.workspace_path).resolve())

        existing_rt = self._sessions_by_convo.get(convo_id)
        if existing_rt is not None:
            if existing_rt.cwd == ws_cwd:
                return existing_rt, True
            # Workspace directory changed for this session; reload in new cwd
            try:
                load_res = await self._send_rpc_raw(
                    "session/load",
                    {"sessionId": existing_rt.session_id, "cwd": ws_cwd, "mcpServers": []},
                    timeout=self.rpc_timeout,
                )
                existing_rt.cwd = ws_cwd
                if isinstance(load_res, dict):
                    existing_rt.apply_session_payload(load_res)
                self._cache_global_options(existing_rt)
                return existing_rt, True
            except AcpRpcError as exc:
                if exc.code != ACP_SESSION_NOT_FOUND_CODE:
                    raise
                self._sessions_by_convo.pop(convo_id, None)
                self._sessions_by_id.pop(existing_rt.session_id, None)

        saved_sid = self.persisted_sessions.get(convo_id)
        if saved_sid:
            try:
                load_res = await self._send_rpc_raw(
                    "session/load",
                    {"sessionId": saved_sid, "cwd": ws_cwd, "mcpServers": []},
                    timeout=self.rpc_timeout,
                )
                rt = _AcpSessionRuntime(session_id=saved_sid, convo_id=convo_id, cwd=ws_cwd)
                if isinstance(load_res, dict):
                    rt.apply_session_payload(load_res)
                if not rt.default_model and self._default_model_id:
                    rt.default_model = self._default_model_id
                self._sessions_by_convo[convo_id] = rt
                self._sessions_by_id[saved_sid] = rt
                self._cache_global_options(rt)
                return rt, True
            except AcpRpcError as exc:
                if exc.code != ACP_SESSION_NOT_FOUND_CODE:
                    raise
                # -32002 Session not found: fall through cleanly to session/new!

        new_res = await self._send_rpc_raw(
            "session/new",
            {"cwd": ws_cwd, "mcpServers": []},
            timeout=self.rpc_timeout,
        )
        if not isinstance(new_res, dict) or not new_res.get("sessionId"):
            raise AcpError(f"session/new returned invalid response: {new_res!r}")
        new_sid = str(new_res["sessionId"])
        rt = _AcpSessionRuntime(session_id=new_sid, convo_id=convo_id, cwd=ws_cwd)
        rt.apply_session_payload(new_res)
        self._sessions_by_convo[convo_id] = rt
        self._sessions_by_id[new_sid] = rt
        self._cache_global_options(rt)
        self.persisted_sessions[convo_id] = new_sid
        self._save_persisted_sessions()
        return rt, False

    async def _sync_session_config(
        self, rt: _AcpSessionRuntime, config: ScopeConfig
    ) -> None:
        """Applies `config.model`, `config.effort`, and `config.policy` onto the ACP session."""
        target_model = resolve_acp_model_option(
            config.model,
            rt.model_options or self._known_model_options,
            default_model=rt.default_model or self._default_model_id,
        )
        if target_model and target_model != rt.current_model:
            res = await self._send_rpc_raw(
                "session/set_config_option",
                {
                    "sessionId": rt.session_id,
                    "configId": "model",
                    "value": target_model,
                },
                timeout=self.rpc_timeout,
            )
            rt.current_model = target_model
            if isinstance(res, dict) and isinstance(res.get("configOptions"), list):
                rt.apply_config_options(res["configOptions"])
                self._cache_global_options(rt)

        target_effort = resolve_acp_thought_level_option(config.effort, rt.effort_options)
        if target_effort and target_effort != rt.current_effort:
            res = await self._send_rpc_raw(
                "session/set_config_option",
                {
                    "sessionId": rt.session_id,
                    "configId": "thought_level",
                    "value": target_effort,
                },
                timeout=self.rpc_timeout,
            )
            rt.current_effort = target_effort
            if isinstance(res, dict) and isinstance(res.get("configOptions"), list):
                rt.apply_config_options(res["configOptions"])

        target_mode = acp_mode_for_policy(config.policy)
        if target_mode != rt.current_mode:
            await self._send_rpc_raw(
                "session/set_mode",
                {"sessionId": rt.session_id, "modeId": target_mode},
                timeout=self.rpc_timeout,
            )
            rt.current_mode = target_mode

    async def notify_config_updated(self, convo_id: str, config: ScopeConfig) -> None:
        self._live_configs[convo_id] = config
        rt = self._sessions_by_convo.get(convo_id)
        if rt is None or self._proc is None or self._proc.returncode is not None:
            return
        # Update ACP mode immediately even mid-turn; update model/effort if idle
        target_mode = acp_mode_for_policy(config.policy)
        try:
            if target_mode != rt.current_mode:
                await self._send_rpc_raw(
                    "session/set_mode",
                    {"sessionId": rt.session_id, "modeId": target_mode},
                    timeout=10.0,
                )
                rt.current_mode = target_mode
            if rt.session_id not in self._active_turn_sessions:
                await self._sync_session_config(rt, config)
        except Exception:
            pass

    async def get_scope_runtime_status(
        self, convo_id: str, config: ScopeConfig, *, fetch_quota: bool = False
    ) -> dict[str, Any]:
        rt = self._sessions_by_convo.get(convo_id)
        sid = rt.session_id if rt else self.persisted_sessions.get(convo_id, "")
        if fetch_quota and not self._last_quota_summary and (not rt or rt.session_id not in self._active_turn_sessions):
            try:
                await self.query_usage(convo_id, config)
                rt = self._sessions_by_convo.get(convo_id)
                sid = rt.session_id if rt else self.persisted_sessions.get(convo_id, "")
            except Exception:
                pass

        model_opts = (rt.model_options if rt and rt.model_options else self._known_model_options)
        effort_opts = (rt.effort_options if rt and rt.effort_options else self._known_effort_options)
        default_mod = (rt.default_model if rt and rt.default_model else self._default_model_id)
        resolved_model = (
            rt.current_model
            if (rt and rt.current_model and config.model == "auto")
            else resolve_acp_model_option(config.model, model_opts, default_model=default_mod)
        )
        resolved_effort = (
            resolve_acp_thought_level_option(config.effort, effort_opts) or config.effort
        )

        status: dict[str, Any] = {
            "backend": "agy-acp",
            "acp_session_id": sid,
            "resolved_model": resolved_model or config.model,
            "resolved_effort": resolved_effort,
            "acp_mode": acp_mode_for_policy(config.policy),
        }
        if self._account_tier:
            status["tier"] = self._account_tier
        if rt is not None and rt.context_size > 0:
            pct = (100.0 * rt.context_used / rt.context_size) if rt.context_size else 0.0
            status["context_tokens"] = f"{rt.context_used} / {rt.context_size} ({pct:.1f}%)"
        if self._last_quota_summary:
            status["quota"] = self._last_quota_summary
        return status

    async def query_usage(self, convo_id: str, config: ScopeConfig) -> str:
        """Executes ACP `/usage` (zero model turn cost) and returns formatted session + quota Markdown."""
        lock = self._session_locks.setdefault(convo_id, asyncio.Lock())
        if lock.locked():
            # Turn currently active on this conversation: return latest cached summary without colliding
            cached = self._last_usage_markdown or self._last_quota_summary or "_Turn in progress; try `agy-usage` again once idle._"
            return cached

        async with lock:
            rt, _ = await self._get_or_open_session(convo_id, config)
            await self._sync_session_config(rt, config)
            q: asyncio.Queue[dict[str, Any] | BaseException | None] = asyncio.Queue()
            self._turn_queues[rt.session_id] = q
            chunks: list[str] = []
            try:
                await self._send_rpc_raw(
                    "session/prompt",
                    {
                        "sessionId": rt.session_id,
                        "prompt": [{"type": "text", "text": "/usage"}],
                    },
                    timeout=20.0,
                )
                while not q.empty():
                    item = q.get_nowait()
                    if isinstance(item, dict) and item.get("sessionUpdate") == "agent_message_chunk":
                        txt = _extract_acp_content_text(item.get("content"))
                        if txt:
                            chunks.append(txt)
            finally:
                self._turn_queues.pop(rt.session_id, None)

            usage_md = "".join(chunks).strip()
            if usage_md:
                self._last_usage_markdown = usage_md
                parsed = parse_quota_summary_from_usage_markdown(usage_md)
                if parsed:
                    self._last_quota_summary = parsed

            header_lines = [
                f"# Antigravity Usage & Quota (`{config.workspace_slug}`)",
                "",
                f"- **ACP Session**: `{rt.session_id}`",
                f"- **Model**: `{rt.current_model or config.model}` (requested: `{config.model}`)",
                f"- **Thinking Level**: `{rt.current_effort or config.effort}`",
                f"- **Policy / ACP Mode**: `{config.policy}` (`{rt.current_mode}`)",
            ]
            if self._account_tier:
                header_lines.append(f"- **Subscription Tier**: `{self._account_tier}`")
            header_lines.append("")
            if usage_md:
                header_lines.append(usage_md)
            else:
                header_lines.append("_No usage report returned by ACP server._")
            return "\n".join(header_lines)

    async def run_turn(
        self,
        *,
        turn_id: str,
        convo_id: str,
        config: ScopeConfig,
        prompt: str,
        attachments: list[StagedAttachment],
        on_event: Callable[[TurnStepEvent], Awaitable[None]],
        on_approval: Callable[[ApprovalRequestInfo], Awaitable[bool]],
        prior_context: str = "",
    ) -> None:
        lock = self._session_locks.setdefault(convo_id, asyncio.Lock())
        async with lock:
            self._live_configs[convo_id] = config
            rt, had_acp_history = await self._get_or_open_session(convo_id, config)
            await self._sync_session_config(rt, config)

            effective_prompt = prompt
            if not had_acp_history and prior_context.strip():
                effective_prompt = (
                    "[Prior conversation context from this thread]\n"
                    f"{prior_context.strip()}\n\n"
                    "[Current user message]\n"
                    f"{prompt}"
                )

            prompt_blocks = build_acp_prompt_blocks(
                config.workspace_path, effective_prompt, attachments
            )

            thought_seq = 0
            cur_thought_key: str | None = None
            cur_thought_chunks: list[str] = []
            last_thought_emit = 0.0
            last_thought_sent_len = -1
            thought_dirty = False

            doc_seq = 0
            cur_doc_key: str | None = None
            cur_doc_chunks: list[str] = []
            last_doc_emit = 0.0
            last_doc_sent_len = -1
            doc_dirty = False

            tool_seq = 0
            # toolCallId -> (item_key, tool_name, summary, art_info, last_running_summary)
            tools_by_id: dict[
                str, tuple[str, str, str, tuple[Path, str] | None, str | None]
            ] = {}
            completed_tool_ids: set[str] = set()
            last_artifact_summary = ""

            flush_lock = asyncio.Lock()

            async def flush_thought(*, done: bool) -> None:
                nonlocal cur_thought_key, last_thought_emit, last_thought_sent_len, thought_dirty
                if cur_thought_key is None:
                    return
                txt = "".join(cur_thought_chunks).strip()
                if txt and (len(txt) != last_thought_sent_len or (done and thought_dirty)):
                    last_thought_emit = time.monotonic()
                    last_thought_sent_len = len(txt)
                    thought_dirty = False
                    await on_event(ThoughtStepEvent(item_key=cur_thought_key, text=txt, done=done))
                if done:
                    cur_thought_key = None
                    cur_thought_chunks.clear()
                    last_thought_sent_len = -1
                    thought_dirty = False

            async def flush_doc(*, is_final: bool, done: bool) -> bool:
                nonlocal cur_doc_key, last_doc_emit, last_doc_sent_len, doc_dirty
                if cur_doc_key is None:
                    return False
                raw_md = "".join(cur_doc_chunks).strip()
                if not raw_md:
                    if done:
                        cur_doc_key = None
                        cur_doc_chunks.clear()
                        last_doc_sent_len = -1
                        doc_dirty = False
                    return False
                if done or len(raw_md) != last_doc_sent_len:
                    title, summary_txt = _extract_markdown_title_and_summary(
                        raw_md, fallback_title=f"Antigravity ({config.workspace_slug})"
                    )
                    last_doc_emit = time.monotonic()
                    last_doc_sent_len = len(raw_md)
                    doc_dirty = False
                    await on_event(
                        DocumentStepEvent(
                            item_key=cur_doc_key,
                            title=title,
                            body=raw_md,
                            summary=summary_txt,
                            is_final=is_final,
                            done=done,
                        )
                    )
                if done:
                    cur_doc_key = None
                    cur_doc_chunks.clear()
                    last_doc_sent_len = -1
                    doc_dirty = False
                return True

            async def handle_update(update: dict[str, Any]) -> None:
                nonlocal thought_seq, cur_thought_key, thought_dirty
                nonlocal doc_seq, cur_doc_key, doc_dirty
                nonlocal tool_seq, last_artifact_summary

                su = str(update.get("sessionUpdate") or "")
                now = time.monotonic()

                async with flush_lock:
                    if su == "agent_thought_chunk":
                        txt = _extract_acp_content_text(update.get("content"))
                        if not txt:
                            return
                        if cur_doc_chunks:
                            await flush_doc(is_final=False, done=True)
                        if cur_thought_key is None:
                            cur_thought_key = f"{turn_id}_thought_{thought_seq}"
                            thought_seq += 1
                        cur_thought_chunks.append(txt)
                        thought_dirty = True
                        if last_thought_sent_len < 0 and "".join(cur_thought_chunks).strip():
                            await flush_thought(done=False)
                        elif now - last_thought_emit >= self.stream_emit_interval:
                            await flush_thought(done=False)
                        return

                    if su == "agent_message_chunk":
                        txt = _extract_acp_content_text(update.get("content"))
                        if not txt:
                            return
                        await flush_thought(done=True)
                        if cur_doc_key is None:
                            cur_doc_key = f"{turn_id}_doc_{doc_seq}"
                            doc_seq += 1
                        cur_doc_chunks.append(txt)
                        doc_dirty = True
                        if last_doc_sent_len < 0 and "".join(cur_doc_chunks).strip():
                            await flush_doc(is_final=False, done=False)
                        elif now - last_doc_emit >= self.stream_emit_interval:
                            await flush_doc(is_final=False, done=False)
                        return

                    if su in ("tool_call", "tool_call_update"):
                        await flush_thought(done=True)
                        await flush_doc(is_final=False, done=True)

                        tc_id = str(update.get("toolCallId") or "")
                        existing = tools_by_id.get(tc_id) if tc_id else None
                        tname = str(
                            update.get("name")
                            or (existing[1] if existing else "")
                            or update.get("kind")
                            or "tool"
                        )
                        args_dict = dict(update.get("args") or update.get("rawInput") or {})
                        paths = _extract_tool_paths(
                            args_dict, update.get("locations"), update.get("content")
                        )
                        canon_path = paths[0] if paths else None
                        summary = _summarize_tool_call(tname, args_dict, canon_path)
                        if not summary:
                            title_s = str(update.get("title") or "").strip()
                            summary = _clip_line(title_s, 180) if title_s else (existing[2] if existing else "")
                        art_info = _detect_artifact_markdown_path(
                            tname, args_dict, canon_path, self.app_data_dir
                        ) or (existing[3] if existing else None)

                        if existing is None:
                            tkey = f"{turn_id}_tool_{tool_seq}"
                            tool_seq += 1
                            last_running_sum: str | None = None
                        else:
                            tkey = existing[0]
                            last_running_sum = existing[4]

                        raw_status = str(update.get("status") or "in_progress").lower()
                        if raw_status in ("pending", "in_progress", "running"):
                            if tc_id and tc_id in completed_tool_ids:
                                return
                            if last_running_sum != summary or existing is None:
                                last_running_sum = summary
                                if tc_id:
                                    tools_by_id[tc_id] = (
                                        tkey,
                                        tname,
                                        summary,
                                        art_info,
                                        last_running_sum,
                                    )
                                await on_event(
                                    ToolStepEvent(
                                        item_key=tkey,
                                        tool_name=tname,
                                        summary=summary,
                                        status="running",
                                    )
                                )
                            return

                        if tc_id:
                            completed_tool_ids.add(tc_id)
                            tools_by_id[tc_id] = (tkey, tname, summary, art_info, last_running_sum)

                        is_err = raw_status in ("failed", "error", "rejected", "cancelled")
                        raw_out = update.get("rawOutput")
                        err_str = ""
                        if isinstance(update.get("error"), str):
                            err_str = update["error"].strip()
                        elif isinstance(raw_out, dict) and isinstance(raw_out.get("error"), str):
                            err_str = raw_out["error"].strip()
                        if is_err and not err_str:
                            err_str = (
                                _extract_acp_content_text(update.get("content")).strip()
                                or f"Tool call {raw_status}"
                            )
                        if err_str:
                            is_err = True

                        preview = (
                            ""
                            if is_err
                            else _summarize_tool_result(tname, raw_out, update.get("content"))
                        )
                        await on_event(
                            ToolStepEvent(
                                item_key=tkey,
                                tool_name=tname,
                                summary=summary,
                                status="error" if is_err else "ok",
                                output_preview=preview,
                                error=_clip_line(err_str, 240) if err_str else "",
                            )
                        )

                        if not is_err and art_info is not None:
                            art_path, art_meta_summary = art_info
                            try:
                                if art_path.exists():
                                    art_body = art_path.read_text(encoding="utf-8").strip()
                                    if art_body:
                                        art_hash = hashlib.sha256(
                                            str(art_path).encode("utf-8")
                                        ).hexdigest()[:12]
                                        art_key = f"doc_art_{art_hash}"
                                        art_title, art_sum = _extract_markdown_title_and_summary(
                                            art_body,
                                            fallback_title=art_path.name,
                                            meta_summary=art_meta_summary,
                                        )
                                        last_artifact_summary = (
                                            f"Created/updated `{art_title}` (`{art_path}`)"
                                        )
                                        await on_event(
                                            DocumentStepEvent(
                                                item_key=art_key,
                                                title=art_title,
                                                body=art_body,
                                                summary=art_sum,
                                                is_final=False,
                                                done=True,
                                            )
                                        )
                            except Exception:
                                pass

            async def handle_permission_request(params: dict[str, Any]) -> dict[str, Any]:
                options = params.get("options") if isinstance(params.get("options"), list) else []
                live_cfg = self._live_configs.get(convo_id, config)
                if is_turbo_policy(live_cfg.policy):
                    allow_id = _pick_permission_option_id(options, approved=True)
                    return {"outcome": {"outcome": "selected", "optionId": allow_id}}

                tc = params.get("toolCall") if isinstance(params.get("toolCall"), dict) else {}
                tool_name = str(tc.get("name") or tc.get("kind") or "tool")
                tlow = tool_name.lower()
                kind = str(tc.get("kind") or "").lower()
                args_dict = dict(tc.get("args") or tc.get("rawInput") or {})
                paths = _extract_tool_paths(args_dict, tc.get("locations"), tc.get("content"))
                all_in_ws = bool(paths) and all(
                    _is_path_within_workspace(p, live_cfg.workspace_path) for p in paths
                )

                # Read-only operations inside the workspace never need user prompts
                if (tlow in _READ_ONLY_TOOLS or kind in ("read", "search", "think")) and (
                    not paths or all_in_ws
                ):
                    allow_id = _pick_permission_option_id(options, approved=True)
                    return {"outcome": {"outcome": "selected", "optionId": allow_id}}

                # Under `confirm`, in-workspace file creations & edits auto-approve
                is_file_edit = (tlow in _FILE_WRITE_TOOLS or kind == "edit") and kind != "execute" and tlow != "run_command"
                if live_cfg.policy == "confirm" and is_file_edit and all_in_ws:
                    allow_id = _pick_permission_option_id(options, approved=True)
                    return {"outcome": {"outcome": "selected", "optionId": allow_id}}

                # Ensure any queued update chunks before the permission prompt are drained & flushed first
                while not turn_q.empty():
                    pending_upd = turn_q.get_nowait()
                    if isinstance(pending_upd, dict):
                        await handle_update(pending_upd)
                async with flush_lock:
                    if thought_dirty:
                        await flush_thought(done=True)
                    if doc_dirty:
                        await flush_doc(is_final=False, done=True)

                canon_path = paths[0] if paths else None
                summary = _summarize_tool_call(tool_name, args_dict, canon_path)
                if tlow in ("run_command", "execute", "bash", "shell") or kind == "execute":
                    cmd_or_sum = (
                        str(
                            args_dict.get("CommandLine")
                            or args_dict.get("command")
                            or args_dict.get("cmd")
                            or tc.get("title")
                            or summary
                        ).strip()
                        or summary
                    )
                    reason = f"Shell command requires approval under `{live_cfg.policy}` policy"
                else:
                    cmd_or_sum = f"{tool_name}: {summary}" if summary else str(tc.get("title") or tool_name)
                    if live_cfg.policy == "confirm" and paths and not all_in_ws:
                        reason = "Outside-workspace file access requires approval under `confirm` policy"
                    else:
                        reason = f"`{tool_name}` requires approval under `{live_cfg.policy}` policy"

                info = ApprovalRequestInfo(
                    request_id=f"req_{uuid.uuid4().hex[:12]}",
                    tool_name=tool_name,
                    command_or_summary=cmd_or_sum,
                    args=args_dict,
                    reason=reason,
                )
                approved = await on_approval(info)
                opt_id = _pick_permission_option_id(options, approved=bool(approved))
                return {"outcome": {"outcome": "selected", "optionId": opt_id}}

            turn_q: asyncio.Queue[dict[str, Any] | BaseException | None] = asyncio.Queue()
            self._turn_queues[rt.session_id] = turn_q
            self._perm_handlers[rt.session_id] = handle_permission_request
            self._active_turn_sessions.add(rt.session_id)

            async def _consume_updates() -> None:
                while True:
                    item = await turn_q.get()
                    if item is None:
                        break
                    if isinstance(item, BaseException):
                        raise item
                    await handle_update(item)

            consumer_task = asyncio.create_task(_consume_updates())
            try:
                await self._send_rpc_raw(
                    "session/prompt",
                    {
                        "sessionId": rt.session_id,
                        "prompt": prompt_blocks,
                    },
                    timeout=None,
                )
                turn_q.put_nowait(None)
                await consumer_task

                async with flush_lock:
                    await flush_thought(done=True)
                    emitted_final = await flush_doc(is_final=True, done=True)
                    if not emitted_final:
                        fallback_body = last_artifact_summary or "_Completed._"
                        await on_event(
                            DocumentStepEvent(
                                item_key=f"{turn_id}_doc_{doc_seq}",
                                title=f"Antigravity ({config.workspace_slug})",
                                body=fallback_body,
                                summary=_clip_line(fallback_body, 160),
                                is_final=True,
                                done=True,
                            )
                        )
            except asyncio.CancelledError:
                try:
                    await self._send_notification("session/cancel", {"sessionId": rt.session_id})
                except Exception:
                    pass
                raise
            finally:
                self._active_turn_sessions.discard(rt.session_id)
                self._perm_handlers.pop(rt.session_id, None)
                self._turn_queues.pop(rt.session_id, None)
                if not consumer_task.done():
                    consumer_task.cancel()
                    try:
                        await consumer_task
                    except BaseException:
                        pass

    async def _shutdown_proc_locked(self) -> None:
        proc = self._proc
        self._proc = None
        self._initialized = False

        if proc is not None:
            for sid in list(self._active_turn_sessions):
                try:
                    if proc.stdin and not proc.stdin.is_closing():
                        line = (
                            json.dumps(
                                {
                                    "jsonrpc": "2.0",
                                    "method": "session/cancel",
                                    "params": {"sessionId": sid},
                                }
                            )
                            + "\n"
                        ).encode("utf-8")
                        proc.stdin.write(line)
                        await proc.stdin.drain()
                except Exception:
                    pass
            if proc.stdin and not proc.stdin.is_closing():
                try:
                    proc.stdin.close()
                except Exception:
                    pass
            try:
                await asyncio.wait_for(proc.wait(), timeout=1.5)
            except asyncio.TimeoutError:
                proc.terminate()
                try:
                    await asyncio.wait_for(proc.wait(), timeout=2.0)
                except asyncio.TimeoutError:
                    proc.kill()
                    await proc.wait()

        for task in (self._stdout_task, self._stderr_task, *list(self._bg_tasks)):
            if task is not None and not task.done():
                task.cancel()
                try:
                    await task
                except BaseException:
                    pass
        self._stdout_task = None
        self._stderr_task = None
        self._bg_tasks.clear()
        self._sessions_by_convo.clear()
        self._sessions_by_id.clear()

    async def aclose(self) -> None:
        async with self._proc_lock:
            await self._shutdown_proc_locked()


# Backward-compatible alias for callers importing `LiveAntigravityBackend`
LiveAntigravityBackend = AcpAntigravityBackend


@dataclass
class RecordedCall:
    convo_id: str
    config: ScopeConfig
    prompt: str
    attachments: list[StagedAttachment]
    prior_context: str = ""


class MockAntigravityBackend(AgentBackend):
    """Deterministic scriptable mock backend for real multi-node P2P E2E tests."""

    def __init__(self) -> None:
        self.calls: list[RecordedCall] = []

    async def get_scope_runtime_status(
        self, convo_id: str, config: ScopeConfig, *, fetch_quota: bool = False
    ) -> dict[str, Any]:
        return {
            "backend": "mock",
            "acp_session_id": f"mock_session_{convo_id}",
            "resolved_model": config.model,
            "resolved_effort": config.effort,
            "acp_mode": acp_mode_for_policy(config.policy),
            "quota": "Gemini: Weekly Limit Remaining: 100%",
        }

    async def query_usage(self, convo_id: str, config: ScopeConfig) -> str:
        return (
            f"# Antigravity Usage & Quota (`{config.workspace_slug}`)\n\n"
            f"- **ACP Session**: `mock_session_{convo_id}`\n"
            f"- **Model**: `{config.model}`\n"
            f"- **Thinking Level**: `{config.effort}`\n"
            f"- **Policy**: `{config.policy}`\n\n"
            "### Quota\n- **Gemini Models**\n  - Weekly Limit Remaining: 100%"
        )

    async def run_turn(
        self,
        *,
        turn_id: str,
        convo_id: str,
        config: ScopeConfig,
        prompt: str,
        attachments: list[StagedAttachment],
        on_event: Callable[[TurnStepEvent], Awaitable[None]],
        on_approval: Callable[[ApprovalRequestInfo], Awaitable[bool]],
        prior_context: str = "",
    ) -> None:
        snap_cfg = ScopeConfig(
            workspace_slug=config.workspace_slug,
            workspace_path=config.workspace_path,
            model=config.model,
            effort=config.effort,
            policy=config.policy,
        )
        self.calls.append(
            RecordedCall(
                convo_id=convo_id,
                config=snap_cfg,
                prompt=prompt,
                attachments=list(attachments),
                prior_context=prior_context,
            )
        )

        thought_key = f"{turn_id}_thought_0"
        thoughts = f"Analyzing in {config.workspace_slug} ({config.workspace_path})..."
        await on_event(ThoughtStepEvent(item_key=thought_key, text=thoughts, done=False))
        await asyncio.sleep(0.02)
        await on_event(ThoughtStepEvent(item_key=thought_key, text=thoughts, done=True))

        if "MID_DOC:" in prompt:
            topic = prompt.split("MID_DOC:", 1)[1].strip() or "Draft Plan"
            await on_event(
                DocumentStepEvent(
                    item_key=f"{turn_id}_doc_0",
                    title=f"Plan: {topic}",
                    body=f"# {topic}\n\nInitial mid-turn plan before running checks.",
                    summary="Initial mid-turn plan before running checks.",
                    is_final=False,
                    done=True,
                )
            )
            tkey = f"{turn_id}_tool_0"
            await on_event(
                ToolStepEvent(
                    item_key=tkey,
                    tool_name="view_file",
                    summary=f"{config.workspace_path}/README.md",
                    status="running",
                )
            )
            await asyncio.sleep(0.01)
            await on_event(
                ToolStepEvent(
                    item_key=tkey,
                    tool_name="view_file",
                    summary=f"{config.workspace_path}/README.md",
                    status="ok",
                )
            )
            final_body = f"Finished verification for `{topic}`."
            await on_event(
                DocumentStepEvent(
                    item_key=f"{turn_id}_doc_1",
                    title=f"Antigravity ({config.workspace_slug})",
                    body=final_body,
                    summary=final_body,
                    is_final=True,
                    done=True,
                )
            )
            return

        reply_body: str
        if "RUN_SHELL:" in prompt:
            cmd = prompt.split("RUN_SHELL:", 1)[1].strip()
            tkey = f"{turn_id}_tool_0"
            await on_event(
                ToolStepEvent(
                    item_key=tkey,
                    tool_name="run_command",
                    summary=cmd,
                    status="running",
                )
            )
            approved = True
            if config.policy in ("confirm", "strict"):
                req = ApprovalRequestInfo(
                    request_id=f"req_{uuid.uuid4().hex[:10]}",
                    tool_name="run_command",
                    command_or_summary=cmd,
                    args={"CommandLine": cmd},
                    reason="Shell command requires confirmation under current policy",
                )
                approved = await on_approval(req)
            if not approved:
                await on_event(
                    ToolStepEvent(
                        item_key=tkey,
                        tool_name="run_command",
                        summary=cmd,
                        status="error",
                        error="Denied by user",
                    )
                )
                reply_body = f"Command `{cmd}` was denied by user under policy `{config.policy}`."
            else:
                await on_event(
                    ToolStepEvent(
                        item_key=tkey,
                        tool_name="run_command",
                        summary=cmd,
                        status="ok",
                        output_preview="exit=0\nok",
                    )
                )
                reply_body = f"Command approved and executed: `{cmd}`."
        else:
            att_desc = ", ".join(
                f"{a.filename} ({a.kind}, {len(a.data)} B)" for a in attachments
            )
            reply_body = (
                f"[{config.workspace_slug}] model={config.model} effort={config.effort} "
                f"policy={config.policy}\n\nPrompt: {prompt}"
            )
            if att_desc:
                reply_body += f"\nAttachments: {att_desc}"

        await on_event(
            DocumentStepEvent(
                item_key=f"{turn_id}_doc_0",
                title=f"Antigravity ({config.workspace_slug})",
                body=reply_body,
                summary=_clip_line(reply_body, 160),
                is_final=True,
                done=True,
            )
        )
