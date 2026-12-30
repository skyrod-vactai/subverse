"""Bidirectional Antigravity ACP (`agy acp`) <-> Subverse bridge daemon & CLI."""

from __future__ import annotations

import argparse
import asyncio
import hashlib
import json
import os
import re
import signal
import uuid
from pathlib import Path
from typing import Any

from .backend import (
    AcpAntigravityBackend,
    AgentBackend,
    ApprovalRequestInfo,
    DocumentStepEvent,
    ScopeConfig,
    StagedAttachment,
    ThoughtStepEvent,
    ToolStepEvent,
    TurnStepEvent,
    resolve_default_agy_bin,
)
from .kcats_format import decode_kcats_bytes, is_kcats_truthy, kcats_str, unwrap_kcats_assoc
from .subverse_client import DEFAULT_HEADLESS_BIN, SubverseHeadlessClient


REPO_ROOT = Path(__file__).resolve().parents[3]


def parse_workspace_arg(raw: str) -> tuple[str, str]:
    if "=" in raw:
        slug, path = raw.split("=", 1)
        return slug.strip(), str(Path(path.strip()).expanduser().resolve())
    p = Path(raw.strip()).expanduser().resolve()
    return p.name, str(p)


def resolve_default_workspaces(env_value: str | None = None) -> list[tuple[str, str]]:
    """Resolves default workspaces from `SUBVERSE_AGY_WORKSPACES` or the `subverse` repo root."""
    raw_env = (
        env_value
        if env_value is not None
        else os.environ.get("SUBVERSE_AGY_WORKSPACES", "")
    ).strip()
    if raw_env:
        entries = [tok.strip() for tok in re.split(r"[,;\n]+", raw_env) if tok.strip()]
        parsed = [parse_workspace_arg(tok) for tok in entries]
        if parsed:
            return parsed

    workspaces: list[tuple[str, str]] = [("subverse", str(REPO_ROOT))]
    if os.environ.get("SUBVERSE_AGY_DISCOVER_SIBLINGS", "").strip().lower() in ("1", "true", "yes"):
        parent = REPO_ROOT.parent
        if parent.is_dir():
            for child in sorted(parent.iterdir()):
                if (
                    child.is_dir()
                    and child != REPO_ROOT
                    and not child.name.endswith(".old")
                    and (child / ".git").exists()
                ):
                    workspaces.append((child.name, str(child.resolve())))
    return workspaces


DEFAULT_WORKSPACES: list[tuple[str, str]] = [("subverse", str(REPO_ROOT))]

DEFAULT_STEP_HALF_LIFE_SECS = int(os.environ.get("SUBVERSE_AGY_STEP_HALF_LIFE", "3600"))

AGY_MODULE_PATH = Path(__file__).resolve().parents[1] / "agy_module.kcats"


def _ws_id(slug: str) -> str:
    return f"ws_{slug}"


def _make_prompt_ref(target_id: str, author_id: str | None, prompt: str) -> dict[str, Any]:
    clean = " ".join(prompt.split())
    excerpt = (clean[:71].rstrip() + "…") if len(clean) > 72 else clean
    return {
        "type": "ItemRef",
        "target_id": target_id,
        "author_id": author_id or "",
        "title": excerpt or target_id,
        "excerpt": excerpt or target_id,
    }


def _format_thought_text(text: str) -> str:
    clean = text.strip()
    return f"💭 {clean}" if clean else "💭 Thinking…"


def _format_tool_text(ev: ToolStepEvent) -> str:
    icon = {"running": "▶", "ok": "✓", "error": "✗"}.get(ev.status, "•")
    head = f"{icon} `{ev.tool_name}`"
    if ev.summary:
        head += f": {ev.summary}"
    if ev.error:
        return f"{head}\nERR: {ev.error}"
    if ev.output_preview:
        return f"{head}\n{ev.output_preview}"
    return head


class AntigravityBridge:
    """Drives a Subverse node and routes scoped DM items to Antigravity ACP sessions."""

    def __init__(
        self,
        *,
        client: SubverseHeadlessClient,
        backend: AgentBackend,
        workspaces: list[tuple[str, str]] | None = None,
        state_path: str | Path | None = None,
        module_path: str | Path = AGY_MODULE_PATH,
        default_policy: str = "confirm",
        step_half_life_secs: int = DEFAULT_STEP_HALF_LIFE_SECS,
    ) -> None:
        self.client = client
        self.backend = backend
        self.workspaces = workspaces or resolve_default_workspaces()
        self.workspace_map: dict[str, str] = {slug: path for slug, path in self.workspaces}
        self.default_slug = self.workspaces[0][0]
        self.default_policy = "turbo" if default_policy == "autonomous" else default_policy
        self.step_half_life_secs = max(60, int(step_half_life_secs))
        self.state_path = Path(state_path) if state_path else (client.data_dir / "bridge_state.json")
        self.module_path = Path(module_path)

        self.root_address: str = ""
        self.published_module_sha256: str = ""
        self.seeded_weaves: set[str] = set()
        self._synced_cards_this_boot: set[str] = set()
        self.processed_ids: set[str] = set()

        # Parent pointers (item_id / canon_id -> part_of) so deeply nested turns stay in convo/workspace
        self.item_parents: dict[str, str] = {}
        self.convo_to_workspace: dict[str, str] = {}
        self.acp_sessions: dict[str, str] = {}
        self.workspace_configs: dict[str, ScopeConfig] = {
            slug: ScopeConfig(workspace_slug=slug, workspace_path=path, policy=self.default_policy)
            for slug, path in self.workspaces
        }
        self.convo_configs: dict[str, ScopeConfig] = {}

        # Per-scope attachment queue: wait until text or `agy-send` arrives
        self.staged_attachments: dict[str, list[StagedAttachment]] = {}
        self.staged_notice_present: set[str] = set()

        # Pending approvals keyed by request_id -> (weave_id, convo_id, ws_id, info, future)
        self.pending_approvals: dict[
            str, tuple[str, str, str, ApprovalRequestInfo, asyncio.Future[bool]]
        ] = {}
        self.pending_order: list[str] = []
        self._active_turn_tasks: set[asyncio.Task[None]] = set()
        self._convo_locks: dict[str, asyncio.Lock] = {}
        self._load_state()
        if isinstance(self.backend, AcpAntigravityBackend):
            self.backend.bind_session_store(self.acp_sessions, self._save_state)

    def _load_state(self) -> None:
        if not self.state_path.exists():
            return
        try:
            raw = json.loads(self.state_path.read_text(encoding="utf-8"))
        except Exception:
            return
        self.published_module_sha256 = str(raw.get("published_module_sha256") or "")
        self.seeded_weaves = set(raw.get("seeded_weaves", []))
        self.processed_ids = set(raw.get("processed_ids", []))
        self.item_parents = dict(raw.get("item_parents", {}))
        self.convo_to_workspace = dict(raw.get("convo_to_workspace", {}))
        raw_acp_sessions = raw.get("acp_sessions")
        if isinstance(raw_acp_sessions, dict):
            self.acp_sessions = {
                str(k): str(v) for k, v in raw_acp_sessions.items() if k and v
            }
        for slug, cfg_raw in (raw.get("workspace_configs") or {}).items():
            if slug in self.workspace_configs and isinstance(cfg_raw, dict):
                cfg = self.workspace_configs[slug]
                if cfg_raw.get("model"):
                    cfg.model = str(cfg_raw["model"])
                if cfg_raw.get("effort"):
                    cfg.effort = str(cfg_raw["effort"])
                if cfg_raw.get("policy"):
                    pol = str(cfg_raw["policy"])
                    cfg.policy = "turbo" if pol == "autonomous" else pol
        for cid, cfg_raw in (raw.get("convo_configs") or {}).items():
            if isinstance(cfg_raw, dict):
                slug = str(cfg_raw.get("workspace_slug") or "")
                if slug in self.workspace_map:
                    pol = str(cfg_raw.get("policy") or self.workspace_configs[slug].policy)
                    self.convo_configs[cid] = ScopeConfig(
                        workspace_slug=slug,
                        workspace_path=self.workspace_map[slug],
                        model=str(cfg_raw.get("model") or self.workspace_configs[slug].model),
                        effort=str(cfg_raw.get("effort") or self.workspace_configs[slug].effort),
                        policy="turbo" if pol == "autonomous" else pol,
                    )

    def _save_state(self) -> None:
        self.state_path.parent.mkdir(parents=True, exist_ok=True)
        payload = {
            "published_module_sha256": self.published_module_sha256,
            "seeded_weaves": sorted(self.seeded_weaves),
            "processed_ids": sorted(self.processed_ids),
            "item_parents": self.item_parents,
            "convo_to_workspace": self.convo_to_workspace,
            "acp_sessions": self.acp_sessions,
            "workspace_configs": {
                slug: {"model": c.model, "effort": c.effort, "policy": c.policy}
                for slug, c in self.workspace_configs.items()
            },
            "convo_configs": {
                cid: {
                    "workspace_slug": c.workspace_slug,
                    "model": c.model,
                    "effort": c.effort,
                    "policy": c.policy,
                }
                for cid, c in self.convo_configs.items()
            },
        }
        self.state_path.write_text(json.dumps(payload, indent=2), encoding="utf-8")

    async def start(self) -> None:
        await self.client.start()
        persona = await self.client.current_persona()
        self.root_address = str(persona.get("address", ""))
        if self.module_path.exists():
            mod_sha = hashlib.sha256(self.module_path.read_bytes()).hexdigest()
            if self.published_module_sha256 != mod_sha:
                await self.client.publish_module_file(self.module_path)
                self.published_module_sha256 = mod_sha
                self._save_state()

    async def aclose(self) -> None:
        for _, _, _, _, fut in list(self.pending_approvals.values()):
            if not fut.done():
                fut.cancel()
        self.pending_approvals.clear()
        self.pending_order.clear()
        for t in list(self._active_turn_tasks):
            t.cancel()
        for t in list(self._active_turn_tasks):
            try:
                await t
            except BaseException:
                pass
        await self.backend.aclose()
        await self.client.close()

    async def _seed_workspaces_in_weave(self, weave_id: str) -> None:
        for slug, path in self.workspaces:
            wid = _ws_id(slug)
            cfg = self.workspace_configs[slug]
            await self.client.send_weave_assoc(
                weave_id,
                {
                    "type": "Workspace",
                    "id": wid,
                    "name": slug,
                    "title": slug,
                    "path": path,
                    "model": cfg.model,
                    "effort": cfg.effort,
                    "policy": cfg.policy,
                    "status": "idle",
                    "scope?": True,
                    "branch_on_input?": True,
                    "notify": False,
                    "replace": True,
                    "replace_key": wid,
                },
            )
        self.seeded_weaves.add(weave_id)
        self._synced_cards_this_boot.add(weave_id)
        self._save_state()

    def _canonical_ids(self, item: dict[str, Any]) -> tuple[str, str, dict[str, Any] | str, str | None, str | None]:
        """Returns `(msg_id, canon_id, content, part_of, author_id)`."""
        msg_id = str(item.get("id") or "")
        author_id = item.get("author_id")
        if isinstance(author_id, str):
            author_str: str | None = author_id
        else:
            author_str = None

        content = item.get("content", item)
        if not isinstance(content, (dict, str, list)):
            content = item
        if isinstance(content, list):
            content_u = unwrap_kcats_assoc(content)
            content = content_u if content_u else content

        canon_id = ""
        if isinstance(content, dict):
            canon_id = str(content.get("id") or content.get("doc_id") or "")
        if not canon_id:
            canon_id = msg_id

        part_of = item.get("part_of")
        if not part_of and isinstance(content, dict):
            part_of = content.get("part_of")
        part_of_str = str(part_of) if isinstance(part_of, str) and part_of else None
        return msg_id, canon_id, content, part_of_str, author_str

    @staticmethod
    def _extract_responds_to_id(
        item: dict[str, Any], content: dict[str, Any] | str | list[Any]
    ) -> str | None:
        raw_resp = item.get("responds_to") or item.get("reply_to")
        if not raw_resp and isinstance(content, dict):
            raw_resp = content.get("responds_to") or content.get("reply_to")
        if isinstance(raw_resp, str) and raw_resp.strip():
            return raw_resp.strip()
        if isinstance(raw_resp, (dict, list)):
            rdict = unwrap_kcats_assoc(raw_resp)
            rt = str(rdict.get("target_id") or rdict.get("id") or "").strip()
            if rt:
                return rt
        return None

    def _walk_to_convo(self, start_id: str | None) -> tuple[str | None, str | None]:
        """Walks `item_parents` / `convo_to_workspace` returning `(found_convo, found_ws)`."""
        cur = start_id
        visited: set[str] = set()
        while cur and cur not in visited:
            visited.add(cur)
            if cur.startswith("ws_") and cur[3:] in self.workspace_map:
                return None, cur[3:]
            if cur in self.convo_to_workspace:
                return cur, self.convo_to_workspace[cur]
            cur = self.item_parents.get(cur)
        return None, None

    def _resolve_workspace_and_convo(
        self,
        canon_id: str,
        part_of: str | None,
        *,
        no_branch: bool,
        responds_to_id: str | None = None,
    ) -> tuple[str, str, str]:
        """Returns `(workspace_slug, scope_id, convo_id)`.

        When focused on `ws_<slug>`, normal prompts open a new `convo_id = canon_id` while
        `no_branch` control/approval packets stay attached to `scope_id = ws_<slug>`.
        """
        if (
            not no_branch
            and responds_to_id
            and not responds_to_id.startswith("ws_")
            and (part_of is None or part_of.startswith("ws_"))
        ):
            r_convo, r_ws = self._walk_to_convo(responds_to_id)
            if r_convo and r_ws:
                self.item_parents[canon_id] = r_convo
                return r_ws, r_convo, r_convo

        found_convo, found_ws = self._walk_to_convo(part_of)

        if part_of and part_of.startswith("ws_") and part_of[3:] in self.workspace_map:
            slug = part_of[3:]
            if no_branch:
                return slug, part_of, part_of
            convo_id = canon_id
            if self.convo_to_workspace.get(convo_id) != slug:
                self.convo_to_workspace[convo_id] = slug
                self._save_state()
            return slug, convo_id, convo_id

        if found_convo and found_ws:
            return found_ws, found_convo, found_convo

        slug = found_ws or self.default_slug
        if no_branch:
            target = part_of if part_of else _ws_id(slug)
            return slug, target, target
        convo_id = part_of if part_of else canon_id
        if self.convo_to_workspace.get(convo_id) != slug:
            self.convo_to_workspace[convo_id] = slug
            self._save_state()
        return slug, convo_id, convo_id

    def _get_scope_config(self, slug: str, scope_id: str) -> ScopeConfig:
        base = self.workspace_configs[slug]
        if scope_id == _ws_id(slug):
            return base
        cfg = self.convo_configs.get(scope_id)
        if cfg is None:
            cfg = ScopeConfig(
                workspace_slug=base.workspace_slug,
                workspace_path=base.workspace_path,
                model=base.model,
                effort=base.effort,
                policy=base.policy,
            )
            self.convo_configs[scope_id] = cfg
        return cfg

    async def _patch_workspace_card(self, weave_id: str, slug: str, patch_kcats: str) -> None:
        await self.client.send_weave_snippet(weave_id, _ws_id(slug), patch_kcats)

    async def _emit_status_card(
        self, weave_id: str, scope_id: str, slug: str, *, fetch_quota: bool = False
    ) -> None:
        cfg = self._get_scope_config(slug, scope_id)
        staged_cnt = len(self.staged_attachments.get(scope_id, []))
        rt_status = await self.backend.get_scope_runtime_status(
            scope_id, cfg, fetch_quota=fetch_quota
        )
        card_id = f"status_{scope_id}"
        payload: dict[str, Any] = {
            "type": "AgyStatus",
            "id": card_id,
            "part_of": scope_id,
            "workspace": slug,
            "path": cfg.workspace_path,
            "model": cfg.model,
            "resolved_model": str(rt_status.get("resolved_model") or cfg.model),
            "effort": cfg.effort,
            "resolved_effort": str(rt_status.get("resolved_effort") or cfg.effort),
            "policy": cfg.policy,
            "backend": str(rt_status.get("backend") or "agy-acp"),
            "acp_mode": str(rt_status.get("acp_mode") or ""),
            "acp_session_id": str(rt_status.get("acp_session_id") or self.acp_sessions.get(scope_id, "")),
            "staged_attachments": staged_cnt,
            "half_life": self.step_half_life_secs,
            "no_branch?": True,
            "notify": False,
            "replace": True,
            "replace_key": card_id,
        }
        if rt_status.get("tier"):
            payload["tier"] = str(rt_status["tier"])
        if rt_status.get("context_tokens"):
            payload["context_tokens"] = str(rt_status["context_tokens"])
        if rt_status.get("quota"):
            payload["quota"] = str(rt_status["quota"])
        await self.client.send_weave_assoc(weave_id, payload)

    async def _emit_usage_card(self, weave_id: str, scope_id: str, slug: str) -> None:
        cfg = self._get_scope_config(slug, scope_id)
        usage_md = await self.backend.query_usage(scope_id, cfg)
        card_id = f"usage_{scope_id}"
        await self.client.send_weave_assoc(
            weave_id,
            {
                "type": "Document",
                "id": card_id,
                "title": f"Antigravity Usage & Quota ({slug})",
                "part_of": scope_id,
                "body": usage_md,
                "summary": f"ACP usage and quota for {slug}",
                "half_life": self.step_half_life_secs,
                "no_branch?": True,
                "notify": False,
                "replace": True,
                "replace_key": card_id,
            },
        )
        await self._emit_status_card(weave_id, scope_id, slug, fetch_quota=False)

    async def _handle_approval_response(
        self, weave_id: str, scope_id: str, content: dict[str, Any]
    ) -> None:
        req_id = str(content.get("request_id") or "latest")
        approved = is_kcats_truthy(content.get("approved"))

        target_req_id: str | None = None
        if req_id != "latest" and req_id in self.pending_approvals:
            target_req_id = req_id
        else:
            # Prefer matching pending request in the exact scope, then anywhere in this weave
            for cand in reversed(self.pending_order):
                entry = self.pending_approvals.get(cand)
                if entry and entry[0] == weave_id and (scope_id == _ws_id(entry[2].removeprefix("ws_")) or entry[1] == scope_id):
                    target_req_id = cand
                    break
            if target_req_id is None:
                for cand in reversed(self.pending_order):
                    entry = self.pending_approvals.get(cand)
                    if entry and entry[0] == weave_id:
                        target_req_id = cand
                        break

        if target_req_id is None:
            return
        w_id, c_id, ws_id, info, fut = self.pending_approvals.pop(target_req_id)
        if target_req_id in self.pending_order:
            self.pending_order.remove(target_req_id)

        status_str = "approved" if approved else "denied"
        await self.client.send_weave_assoc(
            w_id,
            {
                "type": "ToolApprovalRequest",
                "id": target_req_id,
                "request_id": target_req_id,
                "part_of": c_id,
                "tool": info.tool_name,
                "command": info.command_or_summary,
                "reason": info.reason,
                "hint": "Reply 'approve' or 'deny' (or '/turbo' to auto-approve commands), or run: approve-latest send",
                "status": status_str,
                "half_life": self.step_half_life_secs,
                "no_branch?": True,
                "notify": False,
                "replace": True,
                "replace_key": target_req_id,
            },
        )
        if not fut.done():
            fut.set_result(approved)

    def _pop_staged_for_turn(self, slug: str, convo_id: str) -> list[StagedAttachment]:
        atts: list[StagedAttachment] = []
        ws_key = _ws_id(slug)
        if ws_key in self.staged_attachments and ws_key != convo_id:
            atts.extend(self.staged_attachments.pop(ws_key, []))
        atts.extend(self.staged_attachments.pop(convo_id, []))
        return atts

    async def _clear_staged_notice(self, weave_id: str, scope_id: str) -> None:
        notice_id = f"staged_{scope_id}"
        if notice_id in self.staged_notice_present:
            self.staged_notice_present.discard(notice_id)
            await self.client.send_weave_snippet(weave_id, notice_id, "", op="tombstone")

    async def _stage_attachment(
        self, weave_id: str, scope_id: str, att: StagedAttachment
    ) -> None:
        self.staged_attachments.setdefault(scope_id, []).append(att)
        cnt = len(self.staged_attachments[scope_id])
        notice_id = f"staged_{scope_id}"
        self.staged_notice_present.add(notice_id)
        await self.client.send_weave_assoc(
            weave_id,
            {
                "type": "StagingNotice",
                "id": notice_id,
                "part_of": scope_id,
                "staged_count": cnt,
                "summary": f"📎 {cnt} attachment(s) staged — send prompt text or run agy-send",
                "half_life": self.step_half_life_secs,
                "no_branch?": True,
                "notify": False,
                "replace": True,
                "replace_key": notice_id,
            },
        )

    async def _extract_attachment(
        self, canon_id: str, content: dict[str, Any]
    ) -> StagedAttachment | None:
        ctype = str(content.get("type") or "").lower()
        if ctype == "image":
            kind = "image"
            filename = str(
                content.get("filename")
                or content.get("name")
                or content.get("alt")
                or f"{canon_id}.png"
            )
            mime = str(content.get("mime_type") or "image/png")
        elif ctype in ("file", "fileattachment"):
            kind = "file"
            filename = str(
                content.get("filename")
                or content.get("name")
                or content.get("alt")
                or f"{canon_id}.bin"
            )
            mime = str(content.get("mime_type") or "application/octet-stream")
        else:
            return None

        raw_bytes = b""
        blob_val = content.get("blob")
        blob_dict = unwrap_kcats_assoc(blob_val) if isinstance(blob_val, (dict, list)) else {}
        if blob_dict:
            raw_bytes = await self.client.export_blob_bytes(blob_dict)
        elif content.get("merkle_root"):
            raw_bytes = await self.client.export_blob_bytes(content)
        elif content.get("blob_stream_id"):
            raw_bytes = await self.client.export_substream_blob_bytes(content)
        elif "data" in content and content["data"] is not None:
            raw_bytes = decode_kcats_bytes(content["data"])
        return StagedAttachment(
            attachment_id=canon_id,
            kind=kind,
            filename=filename,
            mime_type=mime,
            data=raw_bytes,
        )

    def _spawn_turn(
        self,
        *,
        weave_id: str,
        slug: str,
        convo_id: str,
        prompt: str,
        attachments: list[StagedAttachment],
        prompt_ref: dict[str, Any] | None = None,
        prior_context: str = "",
    ) -> None:
        task = asyncio.create_task(
            self._run_turn_task(
                weave_id=weave_id,
                slug=slug,
                convo_id=convo_id,
                prompt=prompt,
                attachments=attachments,
                prompt_ref=prompt_ref,
                prior_context=prior_context,
            )
        )
        self._active_turn_tasks.add(task)
        task.add_done_callback(self._active_turn_tasks.discard)

    async def _run_turn_task(
        self,
        *,
        weave_id: str,
        slug: str,
        convo_id: str,
        prompt: str,
        attachments: list[StagedAttachment],
        prompt_ref: dict[str, Any] | None = None,
        prior_context: str = "",
    ) -> None:
        lock = self._convo_locks.setdefault(convo_id, asyncio.Lock())
        async with lock:
            turn_id = f"turn_{uuid.uuid4().hex[:10]}"
            cfg = self._get_scope_config(slug, convo_id)
            await self._patch_workspace_card(weave_id, slug, '[status] "thinking" assign')

            async def on_event(ev: TurnStepEvent) -> None:
                if isinstance(ev, ThoughtStepEvent):
                    payload: dict[str, Any] = {
                        "type": "ReplyText",
                        "id": ev.item_key,
                        "text": _format_thought_text(ev.text),
                        "part_of": convo_id,
                        "no_branch?": True,
                        "notify": False,
                        "half_life": self.step_half_life_secs,
                        "replace": True,
                        "replace_key": ev.item_key,
                    }
                    if prompt_ref:
                        payload["responds_to"] = prompt_ref
                    await self.client.send_weave_assoc(weave_id, payload)
                elif isinstance(ev, ToolStepEvent):
                    payload = {
                        "type": "ReplyText",
                        "id": ev.item_key,
                        "text": _format_tool_text(ev),
                        "part_of": convo_id,
                        "no_branch?": True,
                        "notify": False,
                        "half_life": self.step_half_life_secs,
                        "replace": True,
                        "replace_key": ev.item_key,
                    }
                    if prompt_ref:
                        payload["responds_to"] = prompt_ref
                    await self.client.send_weave_assoc(weave_id, payload)
                elif isinstance(ev, DocumentStepEvent):
                    doc: dict[str, Any] = {
                        "type": "Document",
                        "id": ev.item_key,
                        "title": ev.title,
                        "part_of": convo_id,
                        "body": ev.body,
                        "notify": bool(ev.is_final and ev.done),
                        "replace": True,
                        "replace_key": ev.item_key,
                    }
                    if ev.summary:
                        doc["summary"] = ev.summary
                    if prompt_ref:
                        doc["responds_to"] = prompt_ref
                    await self.client.send_weave_assoc(weave_id, doc)

            async def on_approval(info: ApprovalRequestInfo) -> bool:
                loop = asyncio.get_running_loop()
                fut: asyncio.Future[bool] = loop.create_future()
                self.pending_approvals[info.request_id] = (
                    weave_id,
                    convo_id,
                    _ws_id(slug),
                    info,
                    fut,
                )
                self.pending_order.append(info.request_id)
                await self._patch_workspace_card(
                    weave_id, slug, '[status] "awaiting approval" assign'
                )
                req_assoc: dict[str, Any] = {
                    "type": "ToolApprovalRequest",
                    "id": info.request_id,
                    "request_id": info.request_id,
                    "part_of": convo_id,
                    "tool": info.tool_name,
                    "command": info.command_or_summary,
                    "reason": info.reason,
                    "hint": "Reply 'approve' or 'deny' (or '/turbo' to auto-approve commands), or run: approve-latest send",
                    "status": "pending",
                    "half_life": self.step_half_life_secs,
                    "no_branch?": True,
                    "notify": False,
                    "replace": True,
                    "replace_key": info.request_id,
                }
                if prompt_ref:
                    req_assoc["responds_to"] = prompt_ref
                await self.client.send_weave_assoc(weave_id, req_assoc)
                try:
                    return await fut
                finally:
                    self.pending_approvals.pop(info.request_id, None)
                    if info.request_id in self.pending_order:
                        self.pending_order.remove(info.request_id)
                    await self._patch_workspace_card(
                        weave_id, slug, '[status] "thinking" assign'
                    )

            try:
                await self.backend.run_turn(
                    turn_id=turn_id,
                    convo_id=convo_id,
                    config=cfg,
                    prompt=prompt,
                    attachments=attachments,
                    on_event=on_event,
                    on_approval=on_approval,
                    prior_context=prior_context,
                )
            except asyncio.CancelledError:
                raise
            except Exception as exc:
                err_txt = f"Error running Antigravity turn: `{exc}`"
                await on_event(
                    DocumentStepEvent(
                        item_key=f"{turn_id}_err",
                        title=f"Antigravity ({slug})",
                        body=err_txt,
                        summary=err_txt[:160],
                        is_final=True,
                        done=True,
                    )
                )
            finally:
                await self._patch_workspace_card(weave_id, slug, '[status] "idle" assign')

    async def _auto_approve_pending_for_scope(
        self, weave_id: str, slug: str, scope_id: str, *, include_all_in_weave: bool = False
    ) -> None:
        matching: list[str] = []
        ws_id = _ws_id(slug)
        for cand in list(self.pending_order):
            entry = self.pending_approvals.get(cand)
            if not entry or entry[0] != weave_id:
                continue
            if include_all_in_weave or entry[1] == scope_id or entry[2] == scope_id or scope_id == ws_id:
                matching.append(cand)
        for req_id in matching:
            await self._handle_approval_response(weave_id, scope_id, {"request_id": req_id, "approved": True})

    def _matching_pending_for_scope(self, weave_id: str, part_of: str | None) -> str | None:
        if not self.pending_order:
            return None
        resolved_scope = part_of
        cur = part_of
        seen: set[str] = set()
        while cur and cur not in seen:
            seen.add(cur)
            if cur in self.convo_to_workspace or cur.startswith("ws_"):
                resolved_scope = cur
                break
            cur = self.item_parents.get(cur)
        for cand in reversed(self.pending_order):
            entry = self.pending_approvals.get(cand)
            if not entry or entry[0] != weave_id:
                continue
            if resolved_scope is None or entry[1] == resolved_scope or entry[2] == resolved_scope:
                return cand
        for cand in reversed(self.pending_order):
            entry = self.pending_approvals.get(cand)
            if entry and entry[0] == weave_id:
                return cand
        return None

    @staticmethod
    def _parse_slash_control(prompt: str) -> tuple[str, str] | None:
        parts = prompt.strip().split()
        if not parts or not parts[0].startswith("/"):
            return None
        cmd = parts[0].lower()
        arg = parts[1].strip() if len(parts) > 1 else ""
        arg_low = arg.lower()
        if cmd in ("/turbo", "/autonomous"):
            return ("set_policy", "turbo")
        if cmd == "/confirm":
            return ("set_policy", "confirm")
        if cmd == "/strict":
            return ("set_policy", "strict")
        if cmd in ("/pro", "/flash", "/auto"):
            return ("set_model", cmd[1:])
        if cmd == "/model" and arg:
            return ("set_model", arg_low)
        if cmd == "/effort" and arg_low in ("none", "low", "medium", "high", "xhigh", "extra", "max"):
            return ("set_effort", "xhigh" if arg_low == "extra" else arg_low)
        if cmd == "/status":
            return ("status", "now")
        if cmd in ("/usage", "/quota"):
            return ("usage", "now")
        if cmd == "/send":
            return ("flush_staged", "now")
        if cmd == "/clear":
            return ("clear_staged", "now")
        return None

    async def _handle_control(
        self, weave_id: str, slug: str, scope_id: str, content: dict[str, Any], *, from_root: bool = False
    ) -> None:
        action = str(content.get("action") or "")
        value = str(content.get("value") or "")
        cfg = self._get_scope_config(slug, scope_id)

        if action == "set_model" and value:
            cfg.model = value
            if scope_id == _ws_id(slug):
                await self._patch_workspace_card(weave_id, slug, f"[model] {kcats_str(value)} assign")
            self._save_state()
            await self.backend.notify_config_updated(scope_id, cfg)
            await self._emit_status_card(weave_id, scope_id, slug)
        elif action == "set_effort" and value:
            cfg.effort = value
            if scope_id == _ws_id(slug):
                await self._patch_workspace_card(weave_id, slug, f"[effort] {kcats_str(value)} assign")
            self._save_state()
            await self.backend.notify_config_updated(scope_id, cfg)
            await self._emit_status_card(weave_id, scope_id, slug)
        elif action == "set_policy" and value:
            norm_pol = "turbo" if value == "autonomous" else value
            cfg.policy = norm_pol
            target_slugs = list(self.workspace_map.keys()) if (from_root and norm_pol == "turbo") else [slug]
            for s in target_slugs:
                if scope_id == _ws_id(s) or from_root:
                    self.workspace_configs[s].policy = norm_pol
                    await self._patch_workspace_card(weave_id, s, f"[policy] {kcats_str(norm_pol)} assign")
            ws_id = _ws_id(slug)
            affected_convos: list[tuple[str, ScopeConfig]] = [(scope_id, cfg)]
            for cid, ccfg in self.convo_configs.items():
                if from_root or cid == scope_id or (scope_id == ws_id and ccfg.workspace_slug == slug):
                    ccfg.policy = norm_pol
                    affected_convos.append((cid, ccfg))
            if norm_pol == "turbo":
                for _, entry in list(self.pending_approvals.items()):
                    if entry[0] == weave_id and (from_root or entry[1] == scope_id or entry[2] == scope_id or scope_id == ws_id):
                        pending_slug = entry[2].removeprefix("ws_")
                        pcfg = self._get_scope_config(pending_slug, entry[1])
                        pcfg.policy = "turbo"
                        affected_convos.append((entry[1], pcfg))
            self._save_state()
            for cid, ccfg in affected_convos:
                await self.backend.notify_config_updated(cid, ccfg)
            if norm_pol == "turbo":
                await self._auto_approve_pending_for_scope(
                    weave_id, slug, scope_id, include_all_in_weave=from_root
                )
            await self._emit_status_card(weave_id, scope_id, slug)
        elif action == "status":
            await self._emit_status_card(weave_id, scope_id, slug, fetch_quota=True)
        elif action == "usage":
            await self._emit_usage_card(weave_id, scope_id, slug)
        elif action == "clear_staged":
            self.staged_attachments.pop(scope_id, None)
            await self._clear_staged_notice(weave_id, scope_id)
            await self._emit_status_card(weave_id, scope_id, slug)
        elif action == "flush_staged":
            atts = self._pop_staged_for_turn(slug, scope_id)
            await self._clear_staged_notice(weave_id, scope_id)
            if scope_id != _ws_id(slug):
                await self._clear_staged_notice(weave_id, _ws_id(slug))
            if not atts:
                await self._emit_status_card(weave_id, scope_id, slug)
                return
            self._spawn_turn(
                weave_id=weave_id,
                slug=slug,
                convo_id=scope_id,
                prompt="Please inspect the attached file(s).",
                attachments=atts,
            )

    def _belongs_to_convo(self, canon_id: str, part_of: str | None, convo_id: str) -> bool:
        if canon_id == convo_id or part_of == convo_id:
            return True
        cur = part_of
        visited: set[str] = set()
        while cur and cur not in visited and len(visited) < 32:
            visited.add(cur)
            if cur == convo_id:
                return True
            if cur.startswith("ws_"):
                return False
            cur = self.item_parents.get(cur)
        return False

    def _build_prior_thread_context(
        self, items: list[dict[str, Any]], convo_id: str, exclude_ids: set[str]
    ) -> str:
        lines: list[str] = []
        for it in items:
            mid, cid, content, pof, aid = self._canonical_ids(it)
            if not mid or mid in exclude_ids or cid in exclude_ids:
                continue
            if not self._belongs_to_convo(cid, pof, convo_id):
                continue
            hl = it.get("half_life")
            if hl is None and isinstance(content, dict):
                hl = content.get("half_life")
            if isinstance(hl, (int, float)) and 0 < int(hl) <= self.step_half_life_secs:
                continue
            ctype = content.get("type", "").lower() if isinstance(content, dict) else ""
            if ctype in (
                "identitylinkproof",
                "workspace",
                "snippet",
                "agystatus",
                "stagingnotice",
                "toolapprovalrequest",
                "toolapprovalresponse",
                "agycontrol",
            ):
                continue
            if aid != self.root_address:
                txt = ""
                if isinstance(content, str):
                    txt = content.strip()
                elif isinstance(content, dict):
                    txt = str(
                        content.get("body")
                        or content.get("text")
                        or content.get("prompt")
                        or ""
                    ).strip()
                if not txt or txt.startswith("/"):
                    continue
                if txt.lower() in ("y", "yes", "approve", "approved", "ok", "n", "no", "deny", "denied"):
                    continue
                lines.append(f"User: {txt}")
            elif isinstance(content, dict) and ctype in ("document", "documentsummary", "article", "blogpost"):
                body = str(content.get("body") or content.get("text") or "").strip()
                if (
                    not body
                    or body.startswith("Error running Antigravity turn:")
                    or body == "_Completed._"
                ):
                    continue
                title = str(content.get("title") or "Assistant").strip()
                lines.append(f"Assistant ({title}): {body}")

        if not lines:
            return ""

        def _clip_entry(entry: str) -> str:
            return entry if len(entry) <= 2000 else (entry[:1999] + "…")

        if len(lines) <= 12:
            candidates = lines
            root_entry: str | None = None
        else:
            root_entry = _clip_entry(lines[0])
            candidates = lines[-12:]

        budget = 12000 - (len(root_entry) + 40 if root_entry else 0)
        kept: list[str] = []
        total_chars = 0
        for entry in reversed(candidates):
            clipped = _clip_entry(entry)
            if total_chars + len(clipped) > budget and kept:
                break
            kept.append(clipped)
            total_chars += len(clipped)
        kept.reverse()

        if root_entry is not None:
            omitted = len(lines) - 1 - len(kept)
            if omitted > 0:
                return "\n\n".join([root_entry, f"[… {omitted} earlier message(s) omitted …]", *kept])
            return "\n\n".join([root_entry, *kept])
        return "\n\n".join(kept)

    async def poll_once(self) -> None:
        weaves = await self.client.list_weaves()
        for w in weaves:
            wid = str(w.get("weave_id") or "")
            if not wid.startswith("peer:"):
                continue
            if wid not in self.seeded_weaves or wid not in self._synced_cards_this_boot:
                await self._seed_workspaces_in_weave(wid)

            items = await self.client.weave_items(wid)
            for item in items:
                msg_id, canon_id, content, part_of, author_id = self._canonical_ids(item)
                if not msg_id:
                    continue
                responds_to_id = self._extract_responds_to_id(item, content)
                if part_of:
                    self.item_parents[canon_id] = part_of
                    self.item_parents[msg_id] = part_of

                if author_id == self.root_address:
                    continue
                if msg_id in self.processed_ids:
                    continue
                self.processed_ids.add(msg_id)
                self._save_state()

                # Ignore non-user bridge system messages or control metadata without body
                no_branch = is_kcats_truthy(item.get("no_branch?")) or (
                    isinstance(content, dict) and is_kcats_truthy(content.get("no_branch?"))
                )
                ctype = content.get("type", "").lower() if isinstance(content, dict) else ""
                if ctype in ("identitylinkproof", "workspace", "snippet", "agystatus", "stagingnotice", "toolapprovalrequest"):
                    continue

                if ctype == "toolapprovalresponse":
                    slug, scope_id, _ = self._resolve_workspace_and_convo(
                        canon_id, part_of, no_branch=True, responds_to_id=responds_to_id
                    )
                    await self._handle_approval_response(wid, scope_id, content)  # type: ignore[arg-type]
                    continue

                if ctype == "agycontrol":
                    slug, scope_id, _ = self._resolve_workspace_and_convo(
                        canon_id, part_of, no_branch=True, responds_to_id=responds_to_id
                    )
                    await self._handle_control(
                        wid, slug, scope_id, content, from_root=(part_of is None)  # type: ignore[arg-type]
                    )
                    continue

                # Solo Image or File/FileAttachment -> stage without invoking backend
                if isinstance(content, dict) and ctype in ("image", "file", "fileattachment"):
                    slug, scope_id, convo_id = self._resolve_workspace_and_convo(
                        canon_id, part_of, no_branch=no_branch, responds_to_id=responds_to_id
                    )
                    att = await self._extract_attachment(canon_id, content)
                    if att is not None:
                        await self._stage_attachment(wid, convo_id, att)
                    continue

                # Extract prompt text before conversation resolution so approvals & `/...` shortcuts stay `no_branch`
                prompt = ""
                if isinstance(content, str):
                    prompt = content.strip()
                elif isinstance(content, dict):
                    prompt = str(
                        content.get("body")
                        or content.get("text")
                        or content.get("prompt")
                        or content.get("title")
                        or ""
                    ).strip()

                if not prompt:
                    continue

                prompt_low = prompt.lower()
                if prompt_low in ("y", "yes", "approve", "approved", "ok", "n", "no", "deny", "denied"):
                    pending_req = self._matching_pending_for_scope(wid, part_of)
                    if pending_req is not None:
                        await self._handle_approval_response(
                            wid,
                            part_of or pending_req,
                            {
                                "request_id": pending_req,
                                "approved": prompt_low in ("y", "yes", "approve", "approved", "ok"),
                            },
                        )
                        continue

                slash_ctrl = self._parse_slash_control(prompt)
                if slash_ctrl is not None:
                    act, val = slash_ctrl
                    slug, scope_id, _ = self._resolve_workspace_and_convo(
                        canon_id, part_of, no_branch=True, responds_to_id=responds_to_id
                    )
                    await self._handle_control(
                        wid,
                        slug,
                        scope_id,
                        {"action": act, "value": val},
                        from_root=(part_of is None),
                    )
                    continue

                slug, scope_id, convo_id = self._resolve_workspace_and_convo(
                    canon_id, part_of, no_branch=no_branch, responds_to_id=responds_to_id
                )

                atts = self._pop_staged_for_turn(slug, convo_id)
                await self._clear_staged_notice(wid, convo_id)
                await self._clear_staged_notice(wid, _ws_id(slug))
                prompt_ref = _make_prompt_ref(canon_id, author_id, prompt)
                prior_context = self._build_prior_thread_context(
                    items, convo_id, exclude_ids={msg_id, canon_id}
                )
                self._spawn_turn(
                    weave_id=wid,
                    slug=slug,
                    convo_id=convo_id,
                    prompt=prompt,
                    attachments=atts,
                    prompt_ref=prompt_ref,
                    prior_context=prior_context,
                )

    async def wait_for_active_turns(self, timeout: float = 10.0) -> None:
        if not self._active_turn_tasks:
            return
        await asyncio.wait_for(
            asyncio.gather(*list(self._active_turn_tasks), return_exceptions=True),
            timeout=timeout,
        )

    async def run_forever(self, *, poll_interval: float = 0.25, stop_event: asyncio.Event | None = None) -> None:
        ev = stop_event or asyncio.Event()
        last_seq, _ = await self.client.wait_weave_change(since_seq=None, timeout_ms=0)
        await self.poll_once()
        while not ev.is_set():
            if self._active_turn_tasks and not self.pending_approvals:
                # Leave stdio RPC lock uncontended while an active turn streams chunks
                active_wait = max(poll_interval, 1.25)
                try:
                    await asyncio.wait_for(ev.wait(), timeout=active_wait)
                except asyncio.TimeoutError:
                    pass
                new_seq, _ = await self.client.wait_weave_change(since_seq=last_seq, timeout_ms=0)
                if new_seq != last_seq:
                    last_seq = new_seq
                    await self.poll_once()
                continue

            wait_ms = 1000 if self.pending_approvals else 15000
            wait_task = asyncio.create_task(
                self.client.wait_weave_change(since_seq=last_seq, timeout_ms=wait_ms)
            )
            stop_task = asyncio.create_task(ev.wait())
            done, pending = await asyncio.wait(
                {wait_task, stop_task}, return_when=asyncio.FIRST_COMPLETED
            )
            for p in pending:
                p.cancel()
            if stop_task in done and ev.is_set():
                try:
                    await wait_task
                except BaseException:
                    pass
                break
            last_seq, _ = await wait_task
            await self.poll_once()


async def _async_main(args: argparse.Namespace) -> None:
    workspaces = (
        [parse_workspace_arg(w) for w in args.workspace]
        if args.workspace
        else resolve_default_workspaces()
    )
    client = SubverseHeadlessClient(
        data_dir=args.data_dir,
        name=args.name,
        headless_bin=args.headless_bin,
        schemas_dir=args.schemas_dir,
        listen_addrs=args.listen or [],
        relays=args.relay or [],
        no_default_relay=args.no_default_relay,
        no_mdns=args.no_mdns,
        print_invite=True,
        auto_accept_invites=True,
    )
    backend = AcpAntigravityBackend(
        agy_bin=args.agy_bin,
        data_dir=args.data_dir,
        trusted_workspaces=[path for _, path in workspaces],
        allow_gemini_api_key=args.allow_gemini_api_key,
    )
    bridge = AntigravityBridge(
        client=client,
        backend=backend,
        workspaces=workspaces,
        default_policy=args.default_policy,
        step_half_life_secs=args.step_half_life,
    )

    stop_event = asyncio.Event()
    loop = asyncio.get_running_loop()
    for sig in (signal.SIGINT, signal.SIGTERM):
        try:
            loop.add_signal_handler(sig, stop_event.set)
        except NotImplementedError:
            pass

    await bridge.start()
    print("Antigravity ACP bridge online!", flush=True)
    print(f"AGY Binary:   {backend.agy_bin}", flush=True)
    print(f"Root Address: {bridge.root_address}", flush=True)
    if client.startup_info.qr_invite:
        print(f"QR Invite:    {client.startup_info.qr_invite}", flush=True)
    for addr in client.startup_info.listen_addrs:
        print(f"Listen:       {addr}", flush=True)
    print(f"Workspaces:   {', '.join(f'{s}={p}' for s, p in workspaces)}", flush=True)

    try:
        await bridge.run_forever(poll_interval=args.poll_interval, stop_event=stop_event)
    finally:
        await bridge.aclose()


def _default_bridge_data_dir() -> Path:
    override = os.environ.get("SUBVERSE_BRIDGE_DATA_DIR", "").strip()
    if override:
        return Path(override).expanduser()
    xdg = os.environ.get("XDG_DATA_HOME", "").strip()
    base = Path(xdg).expanduser() if xdg else (Path.home() / ".local" / "share")
    return base / "subverse_agy_bridge"


def main() -> None:
    parser = argparse.ArgumentParser(description="Antigravity ACP (`agy acp`) <-> Subverse P2P bridge")
    parser.add_argument(
        "--data-dir",
        default=str(_default_bridge_data_dir()),
        help="Subverse node data directory (default: $SUBVERSE_BRIDGE_DATA_DIR or ~/.local/share/subverse_agy_bridge)",
    )
    parser.add_argument("--name", default="Antigravity", help="Subverse display name")
    parser.add_argument("--headless-bin", default=str(DEFAULT_HEADLESS_BIN), help="Path to `subverse` binary")
    parser.add_argument(
        "--agy-bin",
        default=resolve_default_agy_bin(),
        help="Path to `agy` CLI binary (env: SUBVERSE_AGY_BIN, default: which agy)",
    )
    parser.add_argument(
        "--allow-gemini-api-key",
        action="store_true",
        default=os.environ.get("SUBVERSE_AGY_ALLOW_GEMINI_API_KEY", "").strip().lower() in ("1", "true", "yes"),
        help="Do not strip GEMINI_API_KEY from `agy acp` child environment (env: SUBVERSE_AGY_ALLOW_GEMINI_API_KEY)",
    )
    parser.add_argument("--schemas-dir", default=None, help="Optional graph_node schemas directory")
    parser.add_argument("--listen", action="append", help="libp2p listen multiaddr")
    parser.add_argument("--relay", action="append", help="libp2p relay multiaddr")
    parser.add_argument("--no-default-relay", action="store_true")
    parser.add_argument("--no-mdns", action="store_true")
    parser.add_argument(
        "--workspace",
        action="append",
        help="Workspace slug=/path/to/dir (repeatable; defaults to SUBVERSE_AGY_WORKSPACES or subverse repo root)",
    )
    parser.add_argument("--poll-interval", type=float, default=0.25)
    parser.add_argument(
        "--default-policy",
        default=os.environ.get("SUBVERSE_AGY_POLICY", "confirm"),
        choices=["strict", "confirm", "turbo", "autonomous"],
        help="Default safety policy for new workspaces (env: SUBVERSE_AGY_POLICY)",
    )
    parser.add_argument(
        "--step-half-life",
        type=int,
        default=DEFAULT_STEP_HALF_LIFE_SECS,
        help="Half-life (seconds) assigned to ephemeral thinking/tool/status steps (env: SUBVERSE_AGY_STEP_HALF_LIFE, default: 3600)",
    )
    args = parser.parse_args()
    asyncio.run(_async_main(args))


if __name__ == "__main__":
    main()
