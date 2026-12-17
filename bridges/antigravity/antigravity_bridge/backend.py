"""Antigravity SDK backend + deterministic mock backend for E2E P2P tests."""

from __future__ import annotations

import asyncio
import hashlib
import os
import time
import uuid
from abc import ABC, abstractmethod
from collections import deque
from collections.abc import Awaitable, Callable
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from google.antigravity import (
    Agent,
    CapabilitiesConfig,
    GeminiAPIEndpoint,
    GeminiModelOptions,
    Image,
    LocalAgentConfig,
    ModelTarget,
    ThinkingLevel,
    VertexEndpoint,
    from_bytes,
    models,
    types,
)
from google.antigravity.hooks import policy


DEFAULT_STREAM_EMIT_INTERVAL_S = float(os.environ.get("SUBVERSE_AGY_STREAM_INTERVAL", "1.0"))

MODEL_NAME_MAP: dict[str, str] = {
    "auto": models.DEFAULT_MODEL,
    "pro": "gemini-2.5-pro",
    "flash": "gemini-2.5-flash",
}

EFFORT_LEVEL_MAP: dict[str, ThinkingLevel] = {
    "low": ThinkingLevel.LOW,
    "medium": ThinkingLevel.MEDIUM,
    "high": ThinkingLevel.HIGH,
}

_FILE_WRITE_TOOLS = frozenset(
    {
        "create_file",
        "write_to_file",
        "edit_file",
        "replace_file_content",
        "multi_replace_file_content",
    }
)
_VERBOSE_READ_TOOLS = frozenset(
    {
        "view_file",
        "list_directory",
        "list_dir",
        "create_file",
        "write_to_file",
        "edit_file",
        "replace_file_content",
        "multi_replace_file_content",
    }
)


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
    """Deterministic 32-hex identifier matching LocalAgentConfig.conversation_id rules."""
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
    if tlow == "run_command":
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

    if tlow in ("view_file",):
        start_l = args.get("StartLine") or args.get("start_line")
        end_l = args.get("EndLine") or args.get("end_line")
        if path_val and start_l is not None and end_l is not None:
            return f"{path_val} (L{start_l}-{end_l})"
        if path_val:
            return path_val

    if tlow in ("edit_file", "create_file", "write_to_file", "replace_file_content", "multi_replace_file_content"):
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


def _summarize_tool_result(tool_name: str, result: Any) -> str:
    tlow = tool_name.lower()
    if tlow in _VERBOSE_READ_TOOLS or result is None:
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
        if body_s:
            lines = [ln.rstrip() for ln in body_s.splitlines() if ln.strip()]
            tail = "\n".join(lines[-4:])
            parts.append(tail)
        text = "\n".join(parts)
    elif tlow == "run_command" or isinstance(result, str):
        raw = str(result).strip()
        if raw:
            lines = [ln.rstrip() for ln in raw.splitlines() if ln.strip()]
            text = "\n".join(lines[-4:]) if tlow == "run_command" else _clip_line(raw, 200)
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

    if app_data_dir:
        try:
            brain_root = (Path(app_data_dir) / "brain").resolve()
            resolved = p.resolve()
            rel = resolved.relative_to(brain_root)
            parts_low = [part.lower() for part in rel.parts]
            if ".system_generated" not in parts_low and "scratch" not in parts_low:
                return (p, "")
        except Exception:
            pass
    return None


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

    async def aclose(self) -> None:
        return None


def _build_content_parts(
    workspace_path: str, prompt: str, attachments: list[StagedAttachment]
) -> str | list[Any]:
    if not attachments:
        return prompt
    parts: list[Any] = []
    notes: list[str] = []
    inbox_dir = Path(workspace_path) / ".subverse_inbox"
    for att in attachments:
        mime = (att.mime_type or "application/octet-stream").lower()
        if att.kind == "image" or mime.startswith("image/"):
            parts.append(
                Image(
                    data=att.data,
                    mime_type=mime if mime.startswith("image/") else "image/png",
                    description=att.filename or att.attachment_id,
                )
            )
            continue
        try:
            if mime in ("application/pdf",) or mime.startswith(("audio/", "video/")):
                parts.append(from_bytes(att.data, mime, description=att.filename))
                continue
        except Exception:
            pass
        inbox_dir.mkdir(parents=True, exist_ok=True)
        safe_name = Path(att.filename or f"{att.attachment_id}.bin").name
        dest = inbox_dir / safe_name
        dest.write_bytes(att.data)
        notes.append(f"[Attached file staged at {dest} ({mime}, {len(att.data)} bytes)]")

    text_body = "\n".join(notes + ([prompt] if prompt else []))
    if not parts:
        return text_body
    if text_body.strip():
        parts.append(text_body)
    return parts


class LiveAntigravityBackend(AgentBackend):
    """Live Google Antigravity SDK backend with persistent sessions & chronological step events."""

    def __init__(
        self,
        *,
        app_data_dir: str | Path | None = None,
        save_dir: str | Path | None = None,
        stream_emit_interval: float = DEFAULT_STREAM_EMIT_INTERVAL_S,
    ) -> None:
        self.app_data_dir = str(app_data_dir) if app_data_dir else None
        self.save_dir = str(save_dir) if save_dir else None
        if self.save_dir:
            Path(self.save_dir).mkdir(parents=True, exist_ok=True)
        self.stream_emit_interval = max(0.0, float(stream_emit_interval))
        self._sessions: dict[str, tuple[tuple[str, str, str, str], Agent, str]] = {}
        self._approval_hooks: dict[str, Callable[[ApprovalRequestInfo], Awaitable[bool]]] = {}
        self._flush_hooks: dict[str, Callable[[], Awaitable[None]]] = {}
        self._live_configs: dict[str, ScopeConfig] = {}

    def _resolve_model(self, name: str) -> str:
        return MODEL_NAME_MAP.get(name, name or models.DEFAULT_MODEL)

    async def _get_or_start_agent(self, convo_id: str, config: ScopeConfig) -> Agent:
        sig = (config.workspace_path, config.model, config.effort, config.policy)
        existing = self._sessions.get(convo_id)
        if existing is not None and existing[0] == sig:
            return existing[1]

        sdk_cid = existing[2] if existing is not None else sdk_conversation_id_for_scope(convo_id)
        if existing is not None:
            old_agent = existing[1]
            try:
                await old_agent.__aexit__(None, None, None)
            except Exception:
                pass

        async def ask_user_handler(
            call: types.ToolCall, reason: str | None = None
        ) -> bool:
            live_cfg = self._live_configs.get(convo_id)
            if live_cfg is not None and is_turbo_policy(live_cfg.policy):
                return True
            cb = self._approval_hooks.get(convo_id)
            if cb is None:
                return False
            args_dict = dict(call.args or {})
            cmd = (
                args_dict.get("CommandLine")
                or args_dict.get("command")
                or args_dict.get("cmd")
                or f"{call.name}({args_dict})"
            )
            req_id = f"req_{uuid.uuid4().hex[:12]}"
            info = ApprovalRequestInfo(
                request_id=req_id,
                tool_name=str(getattr(call.name, "value", call.name)),
                command_or_summary=str(cmd),
                args=args_dict,
                reason=reason or "",
            )
            flush_cb = self._flush_hooks.get(convo_id)
            if flush_cb is not None:
                await flush_cb()
            return await cb(info)

        if is_turbo_policy(config.policy):
            policies = [policy.allow_all()]
        elif config.policy == "strict":
            policies = policy.safe_defaults(handler=ask_user_handler)
        else:
            policies = policy.confirm_run_command(handler=ask_user_handler)

        model_name = self._resolve_model(config.model)
        level = EFFORT_LEVEL_MAP.get(config.effort, ThinkingLevel.HIGH)
        use_vertex = os.environ.get("GOOGLE_GENAI_USE_VERTEXAI", "").lower() in ("1", "true") or (
            not os.environ.get("GEMINI_API_KEY")
            and bool(os.environ.get("GOOGLE_CLOUD_PROJECT"))
            and bool(os.environ.get("GOOGLE_CLOUD_LOCATION"))
        )
        endpoint = (
            VertexEndpoint(options=GeminiModelOptions(thinking_level=level))
            if use_vertex
            else GeminiAPIEndpoint(options=GeminiModelOptions(thinking_level=level))
        )
        target = ModelTarget(name=model_name, endpoint=endpoint)
        cfg = LocalAgentConfig(
            workspaces=[config.workspace_path],
            capabilities=CapabilitiesConfig(
                agent_behavior=types.AgentBehavior.AUTONOMOUS
            ),
            policies=policies,
            model=target,
            models=[target],
            conversation_id=sdk_cid,
            session_continuation_mode=types.SessionContinuationMode.CREATE_OR_RESUME,
            save_dir=self.save_dir,
            app_data_dir=self.app_data_dir,
        )
        agent = Agent(cfg)
        await agent.__aenter__()
        live_cid = getattr(agent, "conversation_id", None) or sdk_cid
        self._sessions[convo_id] = (sig, agent, live_cid)
        return agent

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
        self._approval_hooks[convo_id] = on_approval
        self._live_configs[convo_id] = config
        try:
            agent = await self._get_or_start_agent(convo_id, config)
            has_sdk_history = False
            try:
                has_sdk_history = len(agent.conversation.history) > 0
            except Exception:
                has_sdk_history = False

            effective_prompt = prompt
            if not has_sdk_history and prior_context.strip():
                effective_prompt = (
                    "[Prior conversation context from this thread]\n"
                    f"{prior_context.strip()}\n\n"
                    "[Current user message]\n"
                    f"{prompt}"
                )

            content = _build_content_parts(config.workspace_path, effective_prompt, attachments)
            resp = await agent.chat(content)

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
            pending_tools_by_id: dict[str, tuple[str, str, tuple[Path, str] | None]] = {}
            pending_tools_by_name: dict[str, deque[tuple[str, str, tuple[Path, str] | None]]] = {}
            last_artifact_summary = ""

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

            async def flush_before_approval() -> None:
                if thought_dirty:
                    await flush_thought(done=True)
                if doc_dirty:
                    await flush_doc(is_final=False, done=True)

            self._flush_hooks[convo_id] = flush_before_approval

            async for chunk in resp.chunks:
                now = time.monotonic()
                if isinstance(chunk, types.Thought):
                    if cur_doc_chunks:
                        await flush_doc(is_final=False, done=True)
                    if cur_thought_key is None:
                        cur_thought_key = f"{turn_id}_thought_{thought_seq}"
                        thought_seq += 1
                    cur_thought_chunks.append(chunk.text)
                    thought_dirty = True
                    if last_thought_sent_len < 0 and "".join(cur_thought_chunks).strip():
                        await flush_thought(done=False)
                    elif now - last_thought_emit >= self.stream_emit_interval:
                        await flush_thought(done=False)
                elif isinstance(chunk, types.Text):
                    await flush_thought(done=True)
                    if cur_doc_key is None:
                        cur_doc_key = f"{turn_id}_doc_{doc_seq}"
                        doc_seq += 1
                    cur_doc_chunks.append(chunk.text)
                    doc_dirty = True
                    if last_doc_sent_len < 0 and "".join(cur_doc_chunks).strip():
                        await flush_doc(is_final=False, done=False)
                    elif now - last_doc_emit >= self.stream_emit_interval:
                        await flush_doc(is_final=False, done=False)
                elif isinstance(chunk, types.ToolCall):
                    await flush_thought(done=True)
                    await flush_doc(is_final=False, done=True)
                    tname = str(getattr(chunk.name, "value", chunk.name))
                    args_dict = dict(chunk.args or {})
                    summary = _summarize_tool_call(
                        tname, args_dict, getattr(chunk, "canonical_path", None)
                    )
                    art_info = _detect_artifact_markdown_path(
                        tname, args_dict, getattr(chunk, "canonical_path", None), self.app_data_dir
                    )
                    tkey = f"{turn_id}_tool_{tool_seq}"
                    tool_seq += 1
                    entry = (tkey, summary, art_info)
                    if chunk.id:
                        pending_tools_by_id[chunk.id] = entry
                    pending_tools_by_name.setdefault(tname, deque()).append(entry)
                    await on_event(
                        ToolStepEvent(
                            item_key=tkey,
                            tool_name=tname,
                            summary=summary,
                            status="running",
                        )
                    )
                elif isinstance(chunk, types.ToolResult):
                    tname = str(getattr(chunk.name, "value", chunk.name))
                    entry = None
                    if chunk.id and chunk.id in pending_tools_by_id:
                        entry = pending_tools_by_id.pop(chunk.id)
                        q = pending_tools_by_name.get(tname)
                        if q and entry in q:
                            q.remove(entry)
                    elif pending_tools_by_name.get(tname):
                        entry = pending_tools_by_name[tname].popleft()
                    if entry is None:
                        tkey = f"{turn_id}_tool_{tool_seq}"
                        tool_seq += 1
                        summary = ""
                        art_info = None
                    else:
                        tkey, summary, art_info = entry
                    err_str = str(chunk.error or "").strip()
                    preview = "" if err_str else _summarize_tool_result(tname, chunk.result)
                    await on_event(
                        ToolStepEvent(
                            item_key=tkey,
                            tool_name=tname,
                            summary=summary,
                            status="error" if err_str else "ok",
                            output_preview=preview,
                            error=err_str,
                        )
                    )
                    if not err_str and art_info is not None:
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
                                    last_artifact_summary = f"Created/updated `{art_title}` (`{art_path}`)"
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
        finally:
            self._flush_hooks.pop(convo_id, None)
            self._approval_hooks.pop(convo_id, None)

    async def aclose(self) -> None:
        for _, agent, _ in list(self._sessions.values()):
            try:
                await agent.__aexit__(None, None, None)
            except Exception:
                pass
        self._sessions.clear()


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
                    summary=f"Initial mid-turn plan before running checks.",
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
