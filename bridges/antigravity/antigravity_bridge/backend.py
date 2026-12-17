"""Antigravity SDK backend + deterministic mock backend for E2E P2P tests."""

from __future__ import annotations

import asyncio
import os
import time
import uuid
from abc import ABC, abstractmethod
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


DEFAULT_STREAM_EMIT_INTERVAL_S = float(os.environ.get("SUBVERSE_AGY_STREAM_INTERVAL", "1.5"))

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


@dataclass
class StagedAttachment:
    attachment_id: str
    kind: str  # "image" | "file"
    filename: str
    mime_type: str
    data: bytes


def is_turbo_policy(policy_name: str) -> bool:
    return policy_name in ("turbo", "autonomous")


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
class TurnUpdate:
    thoughts: str = ""
    tool_summary: list[str] = field(default_factory=list)
    text: str = ""
    done: bool = False


class AgentBackend(ABC):
    @abstractmethod
    async def run_turn(
        self,
        *,
        convo_id: str,
        config: ScopeConfig,
        prompt: str,
        attachments: list[StagedAttachment],
        on_update: Callable[[TurnUpdate], Awaitable[None]],
        on_approval: Callable[[ApprovalRequestInfo], Awaitable[bool]],
    ) -> TurnUpdate:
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
        # Try native multimodal document conversion for PDFs/audio/video
        try:
            if mime in ("application/pdf",) or mime.startswith(("audio/", "video/")):
                parts.append(from_bytes(att.data, mime, description=att.filename))
                continue
        except Exception:
            pass
        # Stage arbitrary files inside workspace inbox so local tools can inspect them safely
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
    """Live Google Antigravity SDK backend supporting streaming, models, efforts, and tool policies."""

    def __init__(
        self,
        *,
        app_data_dir: str | Path | None = None,
        stream_emit_interval: float = DEFAULT_STREAM_EMIT_INTERVAL_S,
    ) -> None:
        self.app_data_dir = str(app_data_dir) if app_data_dir else None
        self.stream_emit_interval = max(0.0, float(stream_emit_interval))
        self._sessions: dict[str, tuple[tuple[str, str, str, str], Agent, str | None]] = {}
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

        sdk_convo_id: str | None = None
        if existing is not None:
            old_agent = existing[1]
            sdk_convo_id = existing[2]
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
            conversation_id=sdk_convo_id,
            session_continuation_mode=(
                types.SessionContinuationMode.RESUME_OR_CREATE
                if sdk_convo_id
                else None
            ),
            app_data_dir=self.app_data_dir,
        )
        agent = Agent(cfg)
        await agent.__aenter__()
        live_cid = getattr(agent, "conversation_id", None) or sdk_convo_id
        self._sessions[convo_id] = (sig, agent, live_cid)
        return agent

    async def run_turn(
        self,
        *,
        convo_id: str,
        config: ScopeConfig,
        prompt: str,
        attachments: list[StagedAttachment],
        on_update: Callable[[TurnUpdate], Awaitable[None]],
        on_approval: Callable[[ApprovalRequestInfo], Awaitable[bool]],
    ) -> TurnUpdate:
        self._approval_hooks[convo_id] = on_approval
        self._live_configs[convo_id] = config
        try:
            agent = await self._get_or_start_agent(convo_id, config)
            content = _build_content_parts(config.workspace_path, prompt, attachments)
            resp = await agent.chat(content)

            thoughts_buf: list[str] = []
            text_buf: list[str] = []
            tools_log: list[str] = []
            last_emit = 0.0
            last_emitted_sig: tuple[int, int, int] | None = None
            dirty = False

            async def emit_current(*, done: bool) -> None:
                nonlocal last_emit, last_emitted_sig, dirty
                thoughts_s = "".join(thoughts_buf)
                text_s = "".join(text_buf)
                tools_copy = list(tools_log)
                last_emit = time.monotonic()
                last_emitted_sig = (len(thoughts_s), len(tools_copy), len(text_s))
                dirty = False
                await on_update(
                    TurnUpdate(
                        thoughts=thoughts_s,
                        tool_summary=tools_copy,
                        text=text_s,
                        done=done,
                    )
                )

            async def maybe_emit(*, flush_dirty: bool = False) -> None:
                nonlocal dirty
                dirty = True
                cur_sig = (
                    sum(len(t) for t in thoughts_buf),
                    len(tools_log),
                    sum(len(t) for t in text_buf),
                )
                if cur_sig == last_emitted_sig:
                    dirty = False
                    return
                now = time.monotonic()
                if (flush_dirty and dirty) or (now - last_emit >= self.stream_emit_interval):
                    await emit_current(done=False)

            async def flush_before_approval() -> None:
                if dirty:
                    await maybe_emit(flush_dirty=True)

            self._flush_hooks[convo_id] = flush_before_approval

            async for chunk in resp.chunks:
                if isinstance(chunk, types.Thought):
                    thoughts_buf.append(chunk.text)
                    await maybe_emit()
                elif isinstance(chunk, types.Text):
                    text_buf.append(chunk.text)
                    await maybe_emit()
                elif isinstance(chunk, types.ToolCall):
                    tname = getattr(chunk.name, "value", str(chunk.name))
                    tools_log.append(f"▶ {tname}")
                    await maybe_emit()
                elif isinstance(chunk, types.ToolResult):
                    tname = getattr(chunk.name, "value", str(chunk.name))
                    status = f"ERR: {chunk.error}" if chunk.error else "ok"
                    tools_log.append(f"✓ {tname} ({status})")
                    await maybe_emit()

            final = TurnUpdate(
                thoughts="".join(thoughts_buf),
                tool_summary=list(tools_log),
                text="".join(text_buf),
                done=True,
            )
            await on_update(final)
            return final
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


class MockAntigravityBackend(AgentBackend):
    """Deterministic scriptable mock backend for real multi-node P2P E2E tests."""

    def __init__(self) -> None:
        self.calls: list[RecordedCall] = []

    async def run_turn(
        self,
        *,
        convo_id: str,
        config: ScopeConfig,
        prompt: str,
        attachments: list[StagedAttachment],
        on_update: Callable[[TurnUpdate], Awaitable[None]],
        on_approval: Callable[[ApprovalRequestInfo], Awaitable[bool]],
    ) -> TurnUpdate:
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
            )
        )

        thoughts = f"Analyzing in {config.workspace_slug} ({config.workspace_path})..."
        tools: list[str] = []
        await on_update(TurnUpdate(thoughts=thoughts, tool_summary=tools, text="", done=False))
        await asyncio.sleep(0.02)

        reply_body: str
        if "RUN_SHELL:" in prompt:
            cmd = prompt.split("RUN_SHELL:", 1)[1].strip()
            tools.append(f"▶ run_command: {cmd}")
            await on_update(TurnUpdate(thoughts=thoughts, tool_summary=tools, text="", done=False))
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
                tools.append("✗ run_command (denied)")
                reply_body = f"Command `{cmd}` was denied by user under policy `{config.policy}`."
            else:
                tools.append("✓ run_command (approved)")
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

        final = TurnUpdate(thoughts=thoughts, tool_summary=tools, text=reply_body, done=True)
        await on_update(final)
        return final
