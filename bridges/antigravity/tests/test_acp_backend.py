"""Unit and fake-server tests for `AcpAntigravityBackend` JSON-RPC framing, sessions, streaming, and policies."""

from __future__ import annotations

import asyncio
import json
import os
import stat
import sys
from pathlib import Path
from typing import Any

import pytest

from antigravity_bridge.backend import (
    AcpAntigravityBackend,
    ApprovalRequestInfo,
    DocumentStepEvent,
    ScopeConfig,
    StagedAttachment,
    ThoughtStepEvent,
    ToolStepEvent,
    TurnStepEvent,
    build_acp_prompt_blocks,
    parse_quota_summary_from_usage_markdown,
    resolve_acp_model_option,
    resolve_acp_thought_level_option,
)
from antigravity_bridge.bridge import resolve_default_workspaces


FAKE_ACP_SERVER_CODE = '''\
#!/usr/bin/env python3
import json
import os
import sys
import uuid

USE_CONTENT_LENGTH = os.environ.get("FAKE_ACP_CONTENT_LENGTH") == "1"
STATE_FILE = os.environ.get("FAKE_ACP_STATE_FILE", "")


def load_sessions() -> dict:
    if STATE_FILE and os.path.exists(STATE_FILE):
        with open(STATE_FILE, "r", encoding="utf-8") as f:
            return json.load(f)
    return {}


def save_sessions(sessions: dict) -> None:
    if STATE_FILE:
        with open(STATE_FILE, "w", encoding="utf-8") as f:
            json.dump(sessions, f)


def write_msg(obj: dict) -> None:
    raw = json.dumps(obj, separators=(",", ":"))
    if USE_CONTENT_LENGTH:
        b = raw.encode("utf-8")
        sys.stdout.buffer.write(f"Content-Length: {len(b)}\\r\\n\\r\\n".encode("ascii") + b)
        sys.stdout.buffer.flush()
    else:
        sys.stdout.write(raw + "\\n")
        sys.stdout.flush()


def read_msg() -> dict | None:
    line = sys.stdin.readline()
    if not line:
        return None
    line = line.strip()
    if not line:
        return read_msg()
    return json.loads(line)


def default_config_options(model="gemini-4-neon", effort="high", mode="default"):
    return [
        {
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": model,
            "options": [
                {"value": "gemini-4-neon", "name": "Gemini Neon"},
                {"value": "gemini-4-carbon", "name": "Gemini Carbon"},
                {"value": "gemini-helium", "name": "Gemini Helium"},
                {"value": "gemini-4-hydrogen", "name": "Gemini Hydrogen"},
                {"value": "claude-sonnet-5-5", "name": "Claude Sonnet 5.5"},
            ],
        },
        {
            "id": "thought_level",
            "name": "Thinking Level",
            "category": "thought_level",
            "type": "select",
            "currentValue": effort,
            "options": [
                {"value": "low", "name": "Low"},
                {"value": "medium", "name": "Medium"},
                {"value": "high", "name": "High"},
                {"value": "xhigh", "name": "Extra"},
                {"value": "max", "name": "Max"},
            ],
        },
        {
            "id": "mode",
            "name": "Mode",
            "category": "mode",
            "type": "select",
            "currentValue": mode,
            "options": [
                {"value": "default", "name": "Default"},
                {"value": "accept-edits", "name": "Accept edits"},
            ],
        },
    ]


sessions = load_sessions()
perm_seq = 1


def request_permission(sid: str, tool_call: dict) -> str:
    global perm_seq
    rid = str(perm_seq)
    perm_seq += 1
    write_msg(
        {
            "jsonrpc": "2.0",
            "id": rid,
            "method": "session/request_permission",
            "params": {
                "sessionId": sid,
                "toolCall": tool_call,
                "options": [
                    {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                    {"optionId": "deny", "name": "Deny", "kind": "reject_once"},
                ],
            },
        }
    )
    while True:
        resp = read_msg()
        if resp is None:
            return "cancelled"
        if resp.get("id") == rid and ("result" in resp or "error" in resp):
            if "error" in resp:
                return "deny"
            outcome = resp["result"].get("outcome", {})
            if outcome.get("outcome") == "cancelled":
                return "cancelled"
            return outcome.get("optionId", "deny")
        if resp.get("method") == "session/cancel":
            return "cancelled"


while True:
    msg = read_msg()
    if msg is None:
        break
    rid = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {}

    if method == "initialize":
        write_msg(
            {
                "jsonrpc": "2.0",
                "id": rid,
                "result": {
                    "protocolVersion": 1,
                    "agentInfo": {"name": "Fake Antigravity ACP", "version": "1.5.16"},
                },
            }
        )
    elif method == "session/new":
        sid = f"sess_{uuid.uuid4().hex[:10]}"
        sessions[sid] = {
            "cwd": params.get("cwd", ""),
            "model": "gemini-4-neon",
            "effort": "high",
            "mode": "default",
            "turns": 0,
        }
        save_sessions(sessions)
        write_msg(
            {
                "jsonrpc": "2.0",
                "id": rid,
                "result": {
                    "sessionId": sid,
                    "configOptions": default_config_options(),
                    "_meta": {"antigravity": {"tier": {"name": "Google AI Pro"}}},
                },
            }
        )
    elif method == "session/load":
        sid = params.get("sessionId", "")
        if sid not in sessions:
            write_msg(
                {
                    "jsonrpc": "2.0",
                    "id": rid,
                    "error": {"code": -32002, "message": f"Session not found: {sid}"},
                }
            )
        else:
            sessions[sid]["cwd"] = params.get("cwd", sessions[sid]["cwd"])
            save_sessions(sessions)
            # Simulate ACP session/load history replay notification BEFORE returning result!
            write_msg(
                {
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": sid,
                        "update": {
                            "sessionUpdate": "agent_message_chunk",
                            "content": {"type": "text", "text": "REPLAYED_OLD_HISTORY_SHOULD_BE_IGNORED"},
                        },
                    },
                }
            )
            s = sessions[sid]
            write_msg(
                {
                    "jsonrpc": "2.0",
                    "id": rid,
                    "result": {
                        "sessionId": sid,
                        "configOptions": default_config_options(s["model"], s["effort"], s["mode"]),
                        "_meta": {"antigravity": {"tier": {"name": "Google AI Pro"}}},
                    },
                }
            )
    elif method == "session/set_config_option":
        sid = params["sessionId"]
        cid = params["configId"]
        val = params["value"]
        s = sessions[sid]
        if cid == "model":
            s["model"] = val
        elif cid == "thought_level":
            s["effort"] = val
        elif cid == "mode":
            s["mode"] = val
        save_sessions(sessions)
        write_msg(
            {
                "jsonrpc": "2.0",
                "id": rid,
                "result": {
                    "configOptions": default_config_options(s["model"], s["effort"], s["mode"])
                },
            }
        )
    elif method == "session/set_mode":
        sid = params["sessionId"]
        sessions[sid]["mode"] = params["modeId"]
        save_sessions(sessions)
        write_msg({"jsonrpc": "2.0", "id": rid, "result": {}})
    elif method == "session/prompt":
        sid = params["sessionId"]
        s = sessions[sid]
        blocks = params.get("prompt") or []
        texts = [b.get("text", "") for b in blocks if b.get("type") == "text"]
        full_text = "\\n".join(texts)

        if full_text.strip() == "/usage":
            write_msg(
                {
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": sid,
                        "update": {
                            "sessionUpdate": "agent_message_chunk",
                            "content": {
                                "type": "text",
                                "text": (
                                    "### Session\\n- Context: 1200 / 1048576 tokens (0.1%)\\n\\n"
                                    "### Quota\\n- **Gemini Models**\\n"
                                    "  - Weekly Limit Remaining: 95%\\n"
                                    "  - Five Hour Limit Remaining: 91%"
                                ),
                            },
                        },
                    },
                }
            )
            write_msg({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
            continue

        s["turns"] += 1
        save_sessions(sessions)
        env_key = os.environ.get("GEMINI_API_KEY", "<unset>")

        # 1. Stream thought chunks
        for chunk in ("Thinking step 1. ", "Thinking step 2."):
            write_msg(
                {
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": sid,
                        "update": {
                            "sessionUpdate": "agent_thought_chunk",
                            "content": {"type": "text", "text": chunk},
                        },
                    },
                }
            )

        # 2. Optional file edit + shell command permission workflow
        perm_notes = []
        if "DO_TOOLS" in full_text:
            in_ws_file = os.path.join(s["cwd"], "edited.txt")
            art_path = ""
            for line in full_text.splitlines():
                if line.startswith("ARTIFACT_PATH="):
                    art_path = line.split("=", 1)[1].strip()
            target_write = art_path or in_ws_file
            tc_edit = {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc_edit_1",
                "name": "write_file",
                "kind": "edit",
                "status": "in_progress",
                "args": {
                    "Path": target_write,
                    **(
                        {"ArtifactMetadata": {"Summary": "Generated plan summary", "UserFacing": True}}
                        if art_path
                        else {}
                    ),
                },
                "locations": [{"path": target_write}],
            }
            write_msg({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": tc_edit}})
            edit_choice = request_permission(sid, {**tc_edit, "status": "pending"})
            perm_notes.append(f"edit={edit_choice}")
            if edit_choice == "allow":
                os.makedirs(os.path.dirname(target_write), exist_ok=True)
                with open(target_write, "w", encoding="utf-8") as wf:
                    wf.write("# Architecture Plan\\n\\nDetailed markdown body." if art_path else "updated\\n")
                write_msg(
                    {
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": sid,
                            "update": {
                                **tc_edit,
                                "sessionUpdate": "tool_call_update",
                                "status": "completed",
                                "content": [{"type": "diff", "path": target_write, "oldText": "", "newText": "updated\\n"}],
                            },
                        },
                    }
                )
            else:
                write_msg(
                    {
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": sid,
                            "update": {
                                **tc_edit,
                                "sessionUpdate": "tool_call_update",
                                "status": "failed",
                                "error": "Permission denied",
                            },
                        },
                    }
                )

            # Outside-workspace edit check if requested
            if "OUTSIDE_EDIT=" in full_text:
                out_path = [ln.split("=", 1)[1].strip() for ln in full_text.splitlines() if ln.startswith("OUTSIDE_EDIT=")][0]
                tc_out = {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc_out_1",
                    "name": "write_file",
                    "kind": "edit",
                    "status": "pending",
                    "args": {"Path": out_path},
                    "locations": [{"path": out_path}],
                }
                out_choice = request_permission(sid, tc_out)
                perm_notes.append(f"outside={out_choice}")

            # Shell command check
            tc_cmd = {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc_cmd_1",
                "name": "run_command",
                "kind": "execute",
                "status": "in_progress",
                "args": {"CommandLine": "pytest -q"},
            }
            write_msg({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": tc_cmd}})
            # Duplicate pending update (should not emit duplicate running card)
            write_msg(
                {
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {"sessionId": sid, "update": {**tc_cmd, "sessionUpdate": "tool_call_update", "status": "pending"}},
                }
            )
            cmd_choice = request_permission(sid, {**tc_cmd, "status": "pending"})
            perm_notes.append(f"cmd={cmd_choice}")
            if cmd_choice == "allow":
                write_msg(
                    {
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": sid,
                            "update": {
                                **tc_cmd,
                                "sessionUpdate": "tool_call_update",
                                "status": "completed",
                                "rawOutput": {"exit_code": 0, "output": "Command exited with code 0.\\n\\nCommand output:\\n4 passed\\n"},
                            },
                        },
                    }
                )
            else:
                write_msg(
                    {
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": sid,
                            "update": {
                                **tc_cmd,
                                "sessionUpdate": "tool_call_update",
                                "status": "failed",
                                "error": "Command rejected by user",
                            },
                        },
                    }
                )

        write_msg(
            {
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {"sessionUpdate": "usage_update", "used": 2048, "size": 1048576},
                },
            }
        )
        block_types = [b.get("type") for b in blocks]
        reply = (
            f"# Reply Turn {s['turns']}\\n\\n"
            f"sid={sid} model={s['model']} effort={s['effort']} mode={s['mode']} "
            f"api_key={env_key} blocks={block_types} perms={perm_notes}\\n\\n"
            f"PROMPT_ECHO:\\n{full_text}"
        )
        write_msg(
            {
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": reply},
                    },
                },
            }
        )
        write_msg({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
'''


def _make_fake_agy_script(tmp_path: Path) -> Path:
    script = tmp_path / "fake_agy.py"
    script.write_text(FAKE_ACP_SERVER_CODE, encoding="utf-8")
    script.chmod(script.stat().st_mode | stat.S_IEXEC)
    wrapper = tmp_path / "fake_agy"
    wrapper.write_text(
        f'#!/usr/bin/env bash\nexec "{sys.executable}" "{script}" "$@"\n',
        encoding="utf-8",
    )
    wrapper.chmod(wrapper.stat().st_mode | stat.S_IEXEC)
    return wrapper


def test_model_and_effort_mapping():
    model_opts = [
        {"value": "gemini-4-neon", "name": "Gemini Neon"},
        {"value": "gemini-4-carbon", "name": "Gemini Carbon"},
        {"value": "gemini-helium", "name": "Gemini Helium"},
        {"value": "gemini-4-hydrogen", "name": "Gemini Hydrogen"},
        {"value": "gemini-pro-orchestrator-neon", "name": "Orchestrator (Neon)"},
        {"value": "claude-sonnet-5-5", "name": "Claude Sonnet 5.5"},
    ]
    assert resolve_acp_model_option("auto", model_opts, default_model="gemini-4-carbon") == "gemini-4-carbon"
    assert resolve_acp_model_option("pro", model_opts) == "gemini-4-neon"
    assert resolve_acp_model_option("flash", model_opts) == "gemini-4-hydrogen"
    assert resolve_acp_model_option("carbon", model_opts) == "gemini-4-carbon"
    assert resolve_acp_model_option("gemini-4-carbon-medium", model_opts) == "gemini-4-carbon"
    assert resolve_acp_model_option("claude-sonnet-5-5", model_opts) == "claude-sonnet-5-5"
    assert resolve_acp_model_option("custom-exp-model", model_opts) == "custom-exp-model"

    effort_opts = [
        {"value": "low", "name": "Low"},
        {"value": "medium", "name": "Medium"},
        {"value": "high", "name": "High"},
        {"value": "xhigh", "name": "Extra"},
    ]
    assert resolve_acp_thought_level_option("low", effort_opts) == "low"
    assert resolve_acp_thought_level_option("medium", effort_opts) == "medium"
    assert resolve_acp_thought_level_option("high", effort_opts) == "high"
    assert resolve_acp_thought_level_option("xhigh", effort_opts) == "xhigh"
    assert resolve_acp_thought_level_option("extra", effort_opts) == "xhigh"
    # When model tops out at xhigh, requesting max falls back to xhigh cleanly
    assert resolve_acp_thought_level_option("max", effort_opts) == "xhigh"


def test_attachment_prompt_blocks_and_size_limits(tmp_path: Path):
    ws = tmp_path / "ws"
    ws.mkdir()
    atts = [
        StagedAttachment("a1", "image", "shot.png", "image/png", b"pngbytes"),
        StagedAttachment("a2", "file", "clip.wav", "audio/wav", b"wavbytes"),
        StagedAttachment("a3", "file", "spec.pdf", "application/pdf", b"%PDF-1.4"),
        StagedAttachment("a4", "file", "demo.mp4", "video/mp4", b"mp4bytes"),
        StagedAttachment("a5", "file", "data.csv", "text/csv", b"a,b\n1,2\n"),
    ]
    blocks = build_acp_prompt_blocks(str(ws), "Analyze all attachments", atts)
    types = [b["type"] for b in blocks]
    assert types == ["image", "audio", "resource", "resource", "text"]
    assert blocks[2]["resource"]["mimeType"] == "application/pdf"
    assert blocks[3]["resource"]["mimeType"] == "video/mp4"
    assert "data.csv" in blocks[4]["text"]
    assert (ws / ".subverse_inbox" / "data.csv").read_bytes() == b"a,b\n1,2\n"

    # Verify 20 MiB per-item / 30 MiB total inline limit overflow stages to .subverse_inbox
    oversized = [
        StagedAttachment("big1", "image", "huge.png", "image/png", b"x" * 128),
    ]
    limited_blocks = build_acp_prompt_blocks(
        str(ws),
        "Check oversized",
        oversized,
        max_item_bytes=64,
        max_total_inline_bytes=96,
    )
    assert [b["type"] for b in limited_blocks] == ["text"]
    assert "exceeds ACP inline media size limit" in limited_blocks[0]["text"]
    assert (ws / ".subverse_inbox" / "huge.png").exists()


def test_quota_summary_parser_and_workspace_env(tmp_path: Path):
    md = (
        "### Session\n- Context: 0 / 1048576 tokens\n\n"
        "### Quota\n- **Gemini Models**\n"
        "  - Weekly Limit Remaining: 97% (resets 2027-01-02)\n"
        "  - Five Hour Limit Remaining: 94%\n"
        "- **Claude and GPT models**\n"
        "  - Weekly Limit Remaining: 100%\n"
    )
    summary = parse_quota_summary_from_usage_markdown(md)
    assert "Gemini: Weekly Limit Remaining: 97%" in summary
    assert "Claude/GPT: Weekly Limit Remaining: 100%" in summary

    ws_a = tmp_path / "repo_a"
    ws_b = tmp_path / "repo_b"
    ws_a.mkdir()
    ws_b.mkdir()
    parsed = resolve_default_workspaces(f"alpha={ws_a},beta={ws_b}")
    assert parsed == [("alpha", str(ws_a.resolve())), ("beta", str(ws_b.resolve()))]


@pytest.mark.asyncio
async def test_acp_session_persistence_load_and_32002_fallback(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    fake_agy = _make_fake_agy_script(tmp_path)
    state_file = tmp_path / "server_sessions.json"
    monkeypatch.setenv("FAKE_ACP_STATE_FILE", str(state_file))
    # Set an ambient GEMINI_API_KEY to verify AcpAntigravityBackend strips it by default!
    monkeypatch.setenv("GEMINI_API_KEY", "SHOULD_BE_STRIPPED_KEY")

    ws = tmp_path / "ws"
    ws.mkdir()
    data_dir = tmp_path / "bridge_data"
    cfg = ScopeConfig(
        workspace_slug="subverse",
        workspace_path=str(ws),
        model="flash",
        effort="medium",
        policy="turbo",
    )

    events_1: list[TurnStepEvent] = []

    async def on_ev_1(ev: TurnStepEvent) -> None:
        events_1.append(ev)

    async def allow_all(_: ApprovalRequestInfo) -> bool:
        return True

    backend1 = AcpAntigravityBackend(
        agy_bin=fake_agy,
        data_dir=data_dir,
        stream_emit_interval=0.0,
    )
    try:
        await backend1.run_turn(
            turn_id="t1",
            convo_id="convo_1",
            config=cfg,
            prompt="Hello first turn",
            attachments=[],
            on_event=on_ev_1,
            on_approval=allow_all,
            prior_context="User: Old Subverse context",
        )
        saved_sid = backend1.persisted_sessions["convo_1"]
        assert saved_sid.startswith("sess_")
        final_docs_1 = [e for e in events_1 if isinstance(e, DocumentStepEvent) and e.is_final]
        assert len(final_docs_1) == 1
        body_1 = final_docs_1[0].body
        assert "api_key=<unset>" in body_1
        assert "model=gemini-4-hydrogen" in body_1
        assert "effort=medium" in body_1
        # Fresh session/new prepended prior_context
        assert "[Prior conversation context from this thread]" in body_1

        # Verify /usage & runtime status
        usage_md = await backend1.query_usage("convo_1", cfg)
        assert "Weekly Limit Remaining: 95%" in usage_md
        rt_status = await backend1.get_scope_runtime_status("convo_1", cfg)
        assert rt_status["acp_session_id"] == saved_sid
        assert rt_status["tier"] == "Google AI Pro"
        assert "95%" in rt_status["quota"]
    finally:
        await backend1.aclose()

    # Restart a fresh backend2 pointing to the same data_dir -> resumes via `session/load`!
    # Also test Content-Length framing support on restart!
    monkeypatch.setenv("FAKE_ACP_CONTENT_LENGTH", "1")
    events_2: list[TurnStepEvent] = []

    async def on_ev_2(ev: TurnStepEvent) -> None:
        events_2.append(ev)

    backend2 = AcpAntigravityBackend(
        agy_bin=fake_agy,
        data_dir=data_dir,
        stream_emit_interval=0.0,
    )
    try:
        assert backend2.persisted_sessions["convo_1"] == saved_sid
        await backend2.run_turn(
            turn_id="t2",
            convo_id="convo_1",
            config=cfg,
            prompt="Second turn after restart",
            attachments=[],
            on_event=on_ev_2,
            on_approval=allow_all,
            prior_context="User: Should NOT prepend when session/load succeeds",
        )
        all_doc_bodies_2 = "\n".join(
            e.body for e in events_2 if isinstance(e, DocumentStepEvent)
        )
        # Replayed history emitted during session/load MUST NOT leak into turn events
        assert "REPLAYED_OLD_HISTORY_SHOULD_BE_IGNORED" not in all_doc_bodies_2
        assert f"sid={saved_sid}" in all_doc_bodies_2
        assert "Reply Turn 2" in all_doc_bodies_2
        assert "[Prior conversation context from this thread]" not in all_doc_bodies_2
    finally:
        await backend2.aclose()

    # Delete server-side session file so `session/load` returns `-32002` -> falls back to `session/new` + prepends `prior_context`!
    state_file.unlink()
    monkeypatch.delenv("FAKE_ACP_CONTENT_LENGTH", raising=False)
    events_3: list[TurnStepEvent] = []

    async def on_ev_3(ev: TurnStepEvent) -> None:
        events_3.append(ev)

    backend3 = AcpAntigravityBackend(
        agy_bin=fake_agy,
        data_dir=data_dir,
        allow_gemini_api_key=True,
        stream_emit_interval=0.0,
    )
    try:
        await backend3.run_turn(
            turn_id="t3",
            convo_id="convo_1",
            config=cfg,
            prompt="Third turn after session eviction",
            attachments=[],
            on_event=on_ev_3,
            on_approval=allow_all,
            prior_context="User: Recovered context after -32002",
        )
        new_sid = backend3.persisted_sessions["convo_1"]
        assert new_sid != saved_sid
        final_doc_3 = [e for e in events_3 if isinstance(e, DocumentStepEvent) and e.is_final][-1]
        assert f"sid={new_sid}" in final_doc_3.body
        assert "Recovered context after -32002" in final_doc_3.body
        # Explicit opt-in preserved GEMINI_API_KEY
        assert "api_key=SHOULD_BE_STRIPPED_KEY" in final_doc_3.body
    finally:
        await backend3.aclose()


@pytest.mark.asyncio
async def test_acp_dynamic_policies_streaming_and_artifacts(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
):
    fake_agy = _make_fake_agy_script(tmp_path)
    monkeypatch.setenv("FAKE_ACP_STATE_FILE", str(tmp_path / "sessions.json"))

    ws = tmp_path / "workspace"
    ws.mkdir()
    outside_file = tmp_path / "outside.txt"
    art_file = tmp_path / "app_data" / "brain" / "conv1" / "plan.md"

    backend = AcpAntigravityBackend(
        agy_bin=fake_agy,
        data_dir=tmp_path / "data",
        app_data_dir=tmp_path / "app_data",
        stream_emit_interval=0.0,
    )
    try:
        # 1. `confirm` policy:
        #    - in-workspace file edit (`edited.txt` / artifact with ArtifactMetadata) auto-approves?
        #      Note: art_file is outside `ws`, so under `confirm` outside-workspace edit prompts, while in-workspace edit auto-approves!
        cfg = ScopeConfig(
            workspace_slug="subverse",
            workspace_path=str(ws),
            model="pro",
            effort="high",
            policy="confirm",
        )
        approvals_confirm: list[ApprovalRequestInfo] = []
        events_confirm: list[TurnStepEvent] = []

        async def on_ev_confirm(ev: TurnStepEvent) -> None:
            events_confirm.append(ev)

        async def approve_cb_confirm(info: ApprovalRequestInfo) -> bool:
            approvals_confirm.append(info)
            # Deny shell command, approve outside edit
            return info.tool_name != "run_command"

        await backend.run_turn(
            turn_id="tc1",
            convo_id="c_pol",
            config=cfg,
            prompt=f"DO_TOOLS\nOUTSIDE_EDIT={outside_file}",
            attachments=[],
            on_event=on_ev_confirm,
            on_approval=approve_cb_confirm,
        )
        # In-workspace `ws/edited.txt` auto-approved; ONLY `outside.txt` and `run_command` prompted!
        assert [a.tool_name for a in approvals_confirm] == ["write_file", "run_command"]
        assert "Outside-workspace" in approvals_confirm[0].reason
        # Duplicate pending tool_call_update for run_command emitted only ONE running ToolStepEvent
        cmd_running = [
            e
            for e in events_confirm
            if isinstance(e, ToolStepEvent) and e.tool_name == "run_command" and e.status == "running"
        ]
        cmd_error = [
            e
            for e in events_confirm
            if isinstance(e, ToolStepEvent) and e.tool_name == "run_command" and e.status == "error"
        ]
        assert len(cmd_running) == 1
        assert len(cmd_error) == 1
        assert any(isinstance(e, ThoughtStepEvent) and "Thinking step 1." in e.text for e in events_confirm)

        # 2. Switch same conversation dynamically to `strict` -> ALL edits (even inside workspace) AND commands prompt, keeping same ACP session!
        sid_before = backend.persisted_sessions["c_pol"]
        cfg.policy = "strict"
        await backend.notify_config_updated("c_pol", cfg)
        approvals_strict: list[ApprovalRequestInfo] = []
        events_strict: list[TurnStepEvent] = []

        async def on_ev_strict(ev: TurnStepEvent) -> None:
            events_strict.append(ev)

        async def approve_cb_strict(info: ApprovalRequestInfo) -> bool:
            approvals_strict.append(info)
            return True

        await backend.run_turn(
            turn_id="tc2",
            convo_id="c_pol",
            config=cfg,
            prompt=f"DO_TOOLS\nARTIFACT_PATH={art_file}",
            attachments=[],
            on_event=on_ev_strict,
            on_approval=approve_cb_strict,
        )
        assert backend.persisted_sessions["c_pol"] == sid_before
        assert [a.tool_name for a in approvals_strict] == ["write_file", "run_command"]
        # Mid-turn markdown artifact was emitted as non-final DocumentStepEvent before final reply!
        mid_docs = [
            e for e in events_strict if isinstance(e, DocumentStepEvent) and not e.is_final and e.done
        ]
        assert any(d.title == "Architecture Plan" for d in mid_docs)
        cmd_ok = [
            e
            for e in events_strict
            if isinstance(e, ToolStepEvent) and e.tool_name == "run_command" and e.status == "ok"
        ]
        assert len(cmd_ok) == 1
        assert "4 passed" in cmd_ok[0].output_preview

        # 3. Switch same conversation dynamically mid-turn to `turbo` -> zero approval prompts!
        cfg.policy = "turbo"
        await backend.notify_config_updated("c_pol", cfg)
        approvals_turbo: list[ApprovalRequestInfo] = []
        events_turbo: list[TurnStepEvent] = []

        async def on_ev_turbo(ev: TurnStepEvent) -> None:
            events_turbo.append(ev)

        async def approve_cb_turbo(info: ApprovalRequestInfo) -> bool:
            approvals_turbo.append(info)
            return False

        await backend.run_turn(
            turn_id="tc3",
            convo_id="c_pol",
            config=cfg,
            prompt="DO_TOOLS",
            attachments=[],
            on_event=on_ev_turbo,
            on_approval=approve_cb_turbo,
        )
        assert backend.persisted_sessions["c_pol"] == sid_before
        assert approvals_turbo == []
        final_turbo = [e for e in events_turbo if isinstance(e, DocumentStepEvent) and e.is_final][-1]
        assert "perms=['edit=allow', 'cmd=allow']" in final_turbo.body
    finally:
        await backend.aclose()
