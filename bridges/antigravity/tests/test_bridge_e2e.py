"""Real multi-node P2P integration tests for the Antigravity <-> Subverse bridge."""

from __future__ import annotations

import asyncio
import base64
from pathlib import Path
from typing import Any

import pytest

from antigravity_bridge.backend import MockAntigravityBackend, sdk_conversation_id_for_scope
from antigravity_bridge.bridge import AntigravityBridge
from antigravity_bridge.kcats_format import is_kcats_truthy, to_kcats, unwrap_kcats_assoc
from antigravity_bridge.subverse_client import DEFAULT_HEADLESS_BIN, SubverseHeadlessClient


SAMPLE_PNG = (
    b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01"
    b"\x08\x02\x00\x00\x00\x90wS\xde\x00\x00\x00\x0cIDATx\x9cc```\x00\x00"
    b"\x00\x04\x00\x01\xf6\x178U\x00\x00\x00\x00IEND\xaeB`\x82"
)


async def wait_for(predicate, *, timeout: float = 15.0, poll_bridge: AntigravityBridge | None = None):
    deadline = asyncio.get_running_loop().time() + timeout
    last_exc: Exception | None = None
    while asyncio.get_running_loop().time() < deadline:
        if poll_bridge is not None:
            await poll_bridge.poll_once()
        try:
            res = await predicate() if asyncio.iscoroutinefunction(predicate) else predicate()
            if res:
                return res
        except Exception as exc:
            last_exc = exc
        await asyncio.sleep(0.12)
    raise AssertionError(f"Condition timed out after {timeout}s (last_exc={last_exc!r})")


def _unwrap_item(item: dict[str, Any]) -> tuple[dict[str, Any], Any]:
    raw_content = item.get("content", item)
    if isinstance(raw_content, list):
        u = unwrap_kcats_assoc(raw_content)
        if u:
            raw_content = u
    return item, raw_content


def _find_by_id(items: list[dict[str, Any]], target_id: str) -> dict[str, Any] | None:
    for it in reversed(items):
        outer, inner = _unwrap_item(it)
        if outer.get("id") == target_id or (isinstance(inner, dict) and inner.get("id") == target_id):
            return it
    return None


@pytest.mark.asyncio
@pytest.mark.skipif(not DEFAULT_HEADLESS_BIN.exists(), reason="headless subverse binary not built")
async def test_antigravity_bridge_full_p2p_workflow(tmp_path: Path):
    bridge_dir = tmp_path / "bridge_node"
    user_dir = tmp_path / "user_node"
    subverse_ws_path = str(tmp_path / "workspaces" / "subverse")
    kcats_ws_path = str(tmp_path / "workspaces" / "kcats")
    Path(subverse_ws_path).mkdir(parents=True, exist_ok=True)
    Path(kcats_ws_path).mkdir(parents=True, exist_ok=True)
    test_workspaces = [
        ("subverse", subverse_ws_path),
        ("kcats", kcats_ws_path),
    ]

    bridge_client = SubverseHeadlessClient(
        data_dir=bridge_dir,
        name="Antigravity",
        listen_addrs=["/ip4/127.0.0.1/tcp/0"],
        no_default_relay=True,
        no_mdns=True,
        print_invite=True,
        auto_accept_invites=True,
    )
    user_client = SubverseHeadlessClient(
        data_dir=user_dir,
        name="UserNode",
        listen_addrs=["/ip4/127.0.0.1/tcp/0"],
        no_default_relay=True,
        no_mdns=True,
        print_invite=False,
        auto_accept_invites=True,
    )

    mock_backend = MockAntigravityBackend()
    bridge = AntigravityBridge(
        client=bridge_client,
        backend=mock_backend,
        workspaces=test_workspaces,
    )

    try:
        await asyncio.gather(bridge.start(), user_client.start())

        bridge_peer = await bridge_client.peer_info()
        bridge_addrs = bridge_peer.get("addrs") or []
        bridge_pid = bridge_peer.get("peer-id") or ""
        assert bridge_addrs and bridge_pid
        dial_addr = bridge_addrs[0]
        if "/p2p/" not in dial_addr:
            dial_addr = f"{dial_addr}/p2p/{bridge_pid}"

        await user_client.connect_peer(dial_addr)

        bridge_root = bridge.root_address
        user_persona = await user_client.current_persona()
        user_root = str(user_persona["address"])

        # Reciprocal follow with [dm ✅] opens encrypted P2P DM weaves and syncs public KcatsModule
        await bridge_client.follow_peer(user_root, display_name="UserNode", open_dm=True)
        await user_client.follow_peer(bridge_root, display_name="Antigravity", open_dm=True)

        dm_on_user = f"peer:{bridge_root[:16]}"

        # 1. Verify Workspace cards seed into DM weave & KcatsModule syncs to UserNode
        async def check_seeded():
            items = await user_client.weave_items(dm_on_user)
            ids = set()
            for it in items:
                _, inner = _unwrap_item(it)
                if isinstance(inner, dict) and inner.get("id"):
                    ids.add(inner["id"])
            expected = {f"ws_{slug}" for slug, _ in test_workspaces}
            return expected.issubset(ids)

        await wait_for(check_seeded, timeout=15.0, poll_bridge=bridge)

        # Verify KcatsModule synced onto UserNode's SQLite graph
        async def check_module_synced():
            rows = await user_client.graph_query(
                '[[m? KcatsModule [[name "Antigravity"]]]]', "[m?]"
            )
            return len(rows) > 0

        await wait_for(check_module_synced, timeout=15.0, poll_bridge=bridge)

        # Verify workspace card has scope? and branch_on_input? enabled
        user_items = await user_client.weave_items(dm_on_user)
        ws_sub = _find_by_id(user_items, "ws_subverse")
        assert ws_sub is not None
        _, ws_sub_inner = _unwrap_item(ws_sub)
        assert ws_sub_inner["path"] == subverse_ws_path
        assert ws_sub_inner["policy"] == "confirm"
        assert ws_sub_inner["model"] == "auto"
        assert "notify" in ws_sub_inner and not is_kcats_truthy(ws_sub_inner.get("notify"))

        # 2. Multi-workspace & multi-conversation isolation + Snippet status updates
        await user_client.send_weave_assoc(
            dm_on_user,
            {
                "type": "Note",
                "id": "convo_sub_1",
                "part_of": "ws_subverse",
                "text": "Explain weave scope zoom",
            },
        )
        await wait_for(lambda: len(mock_backend.calls) >= 1, timeout=15.0, poll_bridge=bridge)
        await bridge.wait_for_active_turns()
        assert mock_backend.calls[0].convo_id == "convo_sub_1"
        assert mock_backend.calls[0].config.workspace_slug == "subverse"
        assert mock_backend.calls[0].config.workspace_path == subverse_ws_path

        # Verify separate Thought (1h half_life, notify=False) + response Document (notify=True) landed in convo_sub_1
        async def check_reply_1():
            items = await user_client.weave_items(dm_on_user)
            thought_msg = None
            doc_inner = None
            for it in items:
                _, inner = _unwrap_item(it)
                if it.get("part_of") != "convo_sub_1":
                    continue
                if isinstance(inner, str) and "Analyzing in subverse" in inner:
                    thought_msg = it
                if isinstance(inner, dict) and "Explain weave scope zoom" in str(inner.get("body", "")):
                    doc_inner = inner
            ws_item = _find_by_id(items, "ws_subverse")
            ws_idle = ws_item is not None and _unwrap_item(ws_item)[1].get("status") == "idle"
            rto = thought_msg.get("responds_to") if thought_msg else None
            rto_dict = unwrap_kcats_assoc(rto) if isinstance(rto, (dict, list)) else {}
            return (
                thought_msg is not None
                and thought_msg.get("half_life") == 3600
                and "notify" in thought_msg
                and not is_kcats_truthy(thought_msg.get("notify"))
                and rto_dict.get("target_id") == "convo_sub_1"
                and doc_inner is not None
                and is_kcats_truthy(doc_inner.get("notify"))
                and bool(str(doc_inner.get("summary") or "").strip())
                and ws_idle
            )

        await wait_for(check_reply_1, timeout=15.0, poll_bridge=bridge)

        # Follow-up in convo_sub_1 keeps same convo_id
        await user_client.send_weave_assoc(
            dm_on_user,
            {
                "type": "Note",
                "id": "followup_1",
                "part_of": "convo_sub_1",
                "text": "And what about Android?",
            },
        )
        await wait_for(lambda: len(mock_backend.calls) >= 2, timeout=15.0, poll_bridge=bridge)
        await bridge.wait_for_active_turns()
        assert mock_backend.calls[1].convo_id == "convo_sub_1"

        # Start second conversation in kcats workspace
        await user_client.send_weave_assoc(
            dm_on_user,
            {
                "type": "Note",
                "id": "convo_kcats_1",
                "part_of": "ws_kcats",
                "text": "Check lint rules",
            },
        )
        await wait_for(lambda: len(mock_backend.calls) >= 3, timeout=15.0, poll_bridge=bridge)
        await bridge.wait_for_active_turns()
        assert mock_backend.calls[2].convo_id == "convo_kcats_1"
        assert mock_backend.calls[2].config.workspace_path == kcats_ws_path

        # 3. Attachment staging: solo Image does NOT submit to backend until prompt text or agy-send arrives
        calls_before_img = len(mock_backend.calls)
        b64_png = base64.urlsafe_b64encode(SAMPLE_PNG).decode("ascii").rstrip("=")
        blob_meta = await user_client.eval_json(
            f'#b64 "{b64_png}" [] blob-put '
            f'👥 node [peer] 🔍 🔀 blob-share 🗑️'
        )
        assert isinstance(blob_meta, dict)
        await user_client.send_weave_item(
            dm_on_user,
            to_kcats(
                {
                    "type": "Image",
                    "id": "img_stage_1",
                    "mime_type": "image/png",
                    "alt": "ui.png",
                    "part_of": "convo_sub_1",
                    "blob": blob_meta,
                }
            ),
        )

        async def check_staged_notice():
            items = await user_client.weave_items(dm_on_user)
            return _find_by_id(items, "staged_convo_sub_1") is not None

        await wait_for(check_staged_notice, timeout=15.0, poll_bridge=bridge)
        for _ in range(4):
            await bridge.poll_once()
            await asyncio.sleep(0.1)
        assert len(mock_backend.calls) == calls_before_img

        # Now send prompt text -> bundles image bytes + clears staging notice
        await user_client.send_weave_assoc(
            dm_on_user,
            {
                "type": "Note",
                "id": "img_prompt_1",
                "part_of": "convo_sub_1",
                "text": "Describe this UI screenshot",
            },
        )
        await wait_for(
            lambda: len(mock_backend.calls) >= calls_before_img + 1,
            timeout=15.0,
            poll_bridge=bridge,
        )
        await bridge.wait_for_active_turns()
        img_call = mock_backend.calls[-1]
        assert img_call.prompt == "Describe this UI screenshot"
        assert len(img_call.attachments) == 1
        assert img_call.attachments[0].data == SAMPLE_PNG

        async def check_staged_cleared():
            items = await user_client.weave_items(dm_on_user)
            return _find_by_id(items, "staged_convo_sub_1") is None

        await wait_for(check_staged_cleared, timeout=15.0, poll_bridge=bridge)

        # Also test top-level [type File] + `agy-send` (`flush_staged`) without prompt text
        calls_before_flush = len(mock_backend.calls)
        file_bytes = b"hello subverse"
        b64_file = base64.urlsafe_b64encode(file_bytes).decode("ascii").rstrip("=")
        file_blob_meta = await user_client.eval_json(
            f'#b64 "{b64_file}" [] blob-put '
            f'👥 node [peer] 🔍 🔀 blob-share 🗑️'
        )
        assert isinstance(file_blob_meta, dict)
        await user_client.send_weave_assoc(
            dm_on_user,
            {
                **file_blob_meta,
                "type": "File",
                "id": "file_stage_2",
                "filename": "notes.txt",
                "mime_type": "text/plain",
                "part_of": "convo_kcats_1",
            },
        )
        await wait_for(
            lambda: len(bridge.staged_attachments.get("convo_kcats_1", [])) == 1,
            timeout=15.0,
            poll_bridge=bridge,
        )
        await user_client.send_weave_assoc(
            dm_on_user,
            {
                "type": "AgyControl",
                "action": "flush_staged",
                "value": "now",
                "part_of": "convo_kcats_1",
                "no_branch?": True,
            },
        )
        await wait_for(
            lambda: len(mock_backend.calls) >= calls_before_flush + 1,
            timeout=15.0,
            poll_bridge=bridge,
        )
        await bridge.wait_for_active_turns()
        assert len(mock_backend.calls[-1].attachments) == 1
        assert mock_backend.calls[-1].attachments[0].kind == "file"
        assert mock_backend.calls[-1].attachments[0].filename == "notes.txt"
        assert mock_backend.calls[-1].attachments[0].data == file_bytes

        # 4. In-weave `policy-confirm` ToolApprovalRequest pause -> approve-latest -> resume & replace
        calls_before_shell = len(mock_backend.calls)
        await user_client.send_weave_assoc(
            dm_on_user,
            {
                "type": "Note",
                "id": "shell_ask_1",
                "part_of": "convo_sub_1",
                "text": "RUN_SHELL: cargo test --lib",
            },
        )

        async def check_pending_approval():
            items = await user_client.weave_items(dm_on_user)
            req = None
            for it in items:
                _, inner = _unwrap_item(it)
                if isinstance(inner, dict) and inner.get("type") == "ToolApprovalRequest":
                    req = inner
            ws_item = _find_by_id(items, "ws_subverse")
            ws_status = _unwrap_item(ws_item)[1].get("status") if ws_item else None
            return (
                req is not None
                and req.get("status") == "pending"
                and "notify" in req
                and not is_kcats_truthy(req.get("notify"))
                and ws_status == "awaiting approval"
            )

        await wait_for(check_pending_approval, timeout=15.0, poll_bridge=bridge)
        assert len(mock_backend.calls) == calls_before_shell + 1
        assert bridge.pending_approvals

        # Send `approve-latest` equivalent with [no_branch? ✅]
        await user_client.send_weave_assoc(
            dm_on_user,
            {
                "type": "ToolApprovalResponse",
                "request_id": "latest",
                "approved": True,
                "part_of": "convo_sub_1",
                "no_branch?": True,
            },
        )
        await wait_for(lambda: not bridge.pending_approvals, timeout=15.0, poll_bridge=bridge)
        await bridge.wait_for_active_turns()

        async def check_approved_and_resumed():
            items = await user_client.weave_items(dm_on_user)
            req_done = False
            reply_done = False
            for it in items:
                _, inner = _unwrap_item(it)
                if isinstance(inner, dict) and inner.get("type") == "ToolApprovalRequest":
                    if inner.get("status") == "approved":
                        req_done = True
                if isinstance(inner, dict) and "Command approved and executed: `cargo test --lib`" in str(inner.get("body", "")):
                    reply_done = True
            ws_item = _find_by_id(items, "ws_subverse")
            ws_idle = ws_item is not None and _unwrap_item(ws_item)[1].get("status") == "idle"
            return req_done and reply_done and ws_idle

        await wait_for(check_approved_and_resumed, timeout=15.0, poll_bridge=bridge)

        # 5. Control commands (`set_model`, `set_effort`, `set_policy`, `usage`) update Workspace & emit status/usage
        for action, value in [
            ("set_model", "pro"),
            ("set_effort", "medium"),
            ("set_policy", "strict"),
            ("usage", "now"),
        ]:
            await user_client.send_weave_assoc(
                dm_on_user,
                {
                    "type": "AgyControl",
                    "action": action,
                    "value": value,
                    "part_of": "ws_subverse",
                    "no_branch?": True,
                },
            )

        async def check_ws_and_usage_updated():
            items = await user_client.weave_items(dm_on_user)
            ws_item = _find_by_id(items, "ws_subverse")
            status_item = _find_by_id(items, "status_ws_subverse")
            usage_item = _find_by_id(items, "usage_ws_subverse")
            if ws_item is None or status_item is None or usage_item is None:
                return False
            _, inner = _unwrap_item(ws_item)
            _, status_inner = _unwrap_item(status_item)
            _, usage_inner = _unwrap_item(usage_item)
            return (
                inner.get("model") == "pro"
                and inner.get("effort") == "medium"
                and inner.get("policy") == "strict"
                and status_inner.get("acp_session_id") == "mock_session_ws_subverse"
                and "Weekly Limit Remaining" in str(status_inner.get("quota", ""))
                and "Weekly Limit Remaining" in str(usage_inner.get("body", ""))
            )

        await wait_for(check_ws_and_usage_updated, timeout=15.0, poll_bridge=bridge)

        calls_before_ctrl_convo = len(mock_backend.calls)
        await user_client.send_weave_assoc(
            dm_on_user,
            {
                "type": "Note",
                "id": "convo_sub_strict",
                "part_of": "ws_subverse",
                "text": "Inspect strict settings",
            },
        )
        await wait_for(
            lambda: len(mock_backend.calls) >= calls_before_ctrl_convo + 1,
            timeout=15.0,
            poll_bridge=bridge,
        )
        await bridge.wait_for_active_turns()
        last_call = mock_backend.calls[-1]
        assert last_call.convo_id == "convo_sub_strict"
        assert last_call.config.model == "pro"
        assert last_call.config.effort == "medium"
        assert last_call.config.policy == "strict"

        # 6. Headless scope parity (weave-focus / weave-scope / in-scope) + plain-text `approve` & `/turbo`
        focused_scope = await user_client.eval_json(
            f'[[weave "{dm_on_user}"] [focus "ws_subverse"] [mode "table"]] association node [weaves focus] 🔍 🔀 ask 📤 •🗑️'
        )
        assert isinstance(focused_scope, dict)
        assert focused_scope.get("type") == "WeaveScope"
        assert focused_scope.get("focus_id") == "ws_subverse"
        assert focused_scope.get("mode") == "table"

        live_scope = await user_client.eval_json(f'"{dm_on_user}" weave-scope')
        assert isinstance(live_scope, dict)
        assert live_scope.get("focus_id") == "ws_subverse"

        # Pure `in-scope` targeting ws_kcats without zooming UI first
        calls_before_in_scope = len(mock_backend.calls)
        await user_client.eval_json(
            f'node [weaves input] 🔍 "{dm_on_user}" ask 📤 •🗑️ "ws_kcats" "Test in-scope word" in-scope 📮 🗑️ "ok"'
        )
        await wait_for(
            lambda: len(mock_backend.calls) >= calls_before_in_scope + 1,
            timeout=15.0,
            poll_bridge=bridge,
        )
        await bridge.wait_for_active_turns()
        assert mock_backend.calls[-1].config.workspace_path == kcats_ws_path
        assert mock_backend.calls[-1].prompt == "Test in-scope word"

        # Plain-text "approve" unblocks a paused ToolApprovalRequest in ws_kcats
        calls_before_plain_approve = len(mock_backend.calls)
        await user_client.send_weave_assoc(
            dm_on_user,
            {
                "type": "Note",
                "id": "shell_plain_ask",
                "part_of": "convo_kcats_1",
                "text": "RUN_SHELL: echo three",
            },
        )
        await wait_for(lambda: bool(bridge.pending_approvals), timeout=15.0, poll_bridge=bridge)
        await user_client.send_weave_assoc(
            dm_on_user,
            {
                "type": "Note",
                "id": "plain_approve_reply",
                "part_of": "convo_kcats_1",
                "text": "approve",
            },
        )
        await wait_for(lambda: not bridge.pending_approvals, timeout=15.0, poll_bridge=bridge)
        await bridge.wait_for_active_turns()
        assert len(mock_backend.calls) == calls_before_plain_approve + 1

        # `/turbo` mid-turn auto-approves the pending ToolApprovalRequest AND keeps future commands unpaused
        calls_before_turbo = len(mock_backend.calls)
        await user_client.send_weave_assoc(
            dm_on_user,
            {
                "type": "Note",
                "id": "shell_turbo_ask_1",
                "part_of": "convo_sub_1",
                "text": "RUN_SHELL: echo one",
            },
        )
        await wait_for(lambda: bool(bridge.pending_approvals), timeout=15.0, poll_bridge=bridge)
        await user_client.send_weave_assoc(
            dm_on_user,
            {
                "type": "Note",
                "id": "turbo_switch_cmd",
                "part_of": "convo_sub_1",
                "text": "/turbo",
            },
        )
        await wait_for(lambda: not bridge.pending_approvals, timeout=15.0, poll_bridge=bridge)
        await bridge.wait_for_active_turns()

        async def check_turbo_unblocked():
            items = await user_client.weave_items(dm_on_user)
            return any(
                isinstance(_unwrap_item(it)[1], dict)
                and "Command approved and executed: `echo one`" in str(_unwrap_item(it)[1].get("body", ""))
                for it in items
            )

        await wait_for(check_turbo_unblocked, timeout=15.0, poll_bridge=bridge)

        # Next shell command under `/turbo` completes with zero approval pause
        await user_client.send_weave_assoc(
            dm_on_user,
            {
                "type": "Note",
                "id": "shell_turbo_ask_2",
                "part_of": "convo_sub_1",
                "text": "RUN_SHELL: echo two",
            },
        )
        await wait_for(
            lambda: len(mock_backend.calls) >= calls_before_turbo + 2,
            timeout=15.0,
            poll_bridge=bridge,
        )
        await bridge.wait_for_active_turns()
        assert not bridge.pending_approvals

        async def check_turbo_second():
            items = await user_client.weave_items(dm_on_user)
            return any(
                isinstance(_unwrap_item(it)[1], dict)
                and "Command approved and executed: `echo two`" in str(_unwrap_item(it)[1].get("body", ""))
                for it in items
            )

        await wait_for(check_turbo_second, timeout=15.0, poll_bridge=bridge)

        # 7. Event-driven `run_forever` wakes cleanly on `wait_weave_change` and stops fast on `stop_event`
        stop_ev = asyncio.Event()
        runner_task = asyncio.create_task(bridge.run_forever(stop_event=stop_ev))
        try:
            await asyncio.sleep(0.15)
            calls_before_ev = len(mock_backend.calls)
            await user_client.send_weave_assoc(
                dm_on_user,
                {
                    "type": "Note",
                    "id": "event_driven_wake_1",
                    "part_of": "convo_sub_1",
                    "text": "Verify event-driven run_forever",
                },
            )
            await wait_for(lambda: len(mock_backend.calls) >= calls_before_ev + 1, timeout=15.0)
            await bridge.wait_for_active_turns()

            # 8. Mid-turn non-final Document -> Tool (1h half_life) -> Final Document ordering + `responds_to` routing
            await user_client.send_weave_assoc(
                dm_on_user,
                {
                    "type": "Note",
                    "id": "mid_doc_prompt",
                    "part_of": "convo_sub_1",
                    "text": "MID_DOC: Scope Design",
                },
            )

            async def check_mid_doc_sequence():
                items = await user_client.weave_items(dm_on_user)
                seq: list[str] = []
                mid_doc_notify = None
                final_doc_notify = None
                tool_hl = None
                for it in items:
                    if it.get("part_of") != "convo_sub_1":
                        continue
                    _, inner = _unwrap_item(it)
                    if isinstance(inner, dict) and inner.get("title") == "Plan: Scope Design":
                        seq.append("mid_doc")
                        mid_doc_notify = is_kcats_truthy(inner.get("notify"))
                        assert "half_life" not in it
                    elif isinstance(inner, str) and "`view_file`" in inner and "✓" in inner:
                        seq.append("tool")
                        tool_hl = it.get("half_life")
                    elif isinstance(inner, dict) and "Finished verification for `Scope Design`." in str(inner.get("body", "")):
                        seq.append("final_doc")
                        final_doc_notify = is_kcats_truthy(inner.get("notify"))
                return (
                    seq == ["mid_doc", "tool", "final_doc"]
                    and mid_doc_notify is False
                    and tool_hl == 3600
                    and final_doc_notify is True
                )

            await wait_for(check_mid_doc_sequence, timeout=15.0)

            # `responds_to` targeting an existing convo item while in workspace scope continues the same convo
            calls_before_respond = len(mock_backend.calls)
            await user_client.send_weave_assoc(
                dm_on_user,
                {
                    "type": "ReplyText",
                    "id": "reply_via_respond",
                    "part_of": "ws_subverse",
                    "text": "Follow up via Respond button",
                    "responds_to": {
                        "type": "ItemRef",
                        "target_id": "convo_sub_1",
                        "target_type": "Note",
                        "title": "Explain weave scope zoom",
                    },
                },
            )
            await wait_for(lambda: len(mock_backend.calls) >= calls_before_respond + 1, timeout=15.0)
            await bridge.wait_for_active_turns()
            assert mock_backend.calls[-1].convo_id == "convo_sub_1"
            assert "Explain weave scope zoom" in mock_backend.calls[-1].prior_context
            assert "MID_DOC: Scope Design" in mock_backend.calls[-1].prior_context
        finally:
            stop_ev.set()
            await asyncio.wait_for(runner_task, timeout=3.0)
    finally:
        await bridge.aclose()
        await user_client.close()


def test_sdk_conversation_id_format():
    cid = sdk_conversation_id_for_scope("msg_017c37296fa9f08e00f5ee99dc4dfae8")
    assert len(cid) == 32
    assert all(c in "0123456789abcdef" for c in cid)
