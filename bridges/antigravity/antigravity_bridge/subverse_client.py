"""Async IPC client driving headless `subverse -i` over length-prefixed stdio."""

from __future__ import annotations

import asyncio
import base64
import json
import os
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from .kcats_format import (
    decode_kcats_bytes,
    is_kcats_truthy,
    kcats_str,
    to_kcats,
    unwrap_kcats_assoc,
)


def _resolve_default_headless_bin() -> Path:
    target_dir = Path(__file__).resolve().parents[3] / "headless" / "target"
    rel = target_dir / "release" / "subverse"
    dbg = target_dir / "debug" / "subverse"
    if rel.exists() and (not dbg.exists() or rel.stat().st_mtime >= dbg.stat().st_mtime):
        return rel
    if dbg.exists():
        return dbg
    return rel


DEFAULT_HEADLESS_BIN = _resolve_default_headless_bin()


class SubverseEvalError(RuntimeError):
    """Raised when `subverse -i` returns an error response."""


@dataclass
class HeadlessStartupInfo:
    root_address: str = ""
    peer_id: str = ""
    listen_addrs: list[str] = field(default_factory=list)
    qr_invite: str = ""


class SubverseHeadlessClient:
    """Async controller for a headless `subverse -i` P2P node."""

    def __init__(
        self,
        *,
        data_dir: str | Path,
        name: str = "Antigravity",
        headless_bin: str | Path | None = None,
        schemas_dir: str | Path | None = None,
        cache_dir: str | Path | None = None,
        listen_addrs: list[str] | None = None,
        relays: list[str] | None = None,
        no_default_relay: bool = False,
        no_mdns: bool = False,
        print_invite: bool = True,
        auto_accept_invites: bool = True,
    ) -> None:
        self.data_dir = Path(data_dir)
        self.name = name
        self.headless_bin = Path(headless_bin) if headless_bin else DEFAULT_HEADLESS_BIN
        self.schemas_dir = Path(schemas_dir) if schemas_dir else None
        self.cache_dir = Path(cache_dir) if cache_dir else None
        self.listen_addrs = listen_addrs or []
        self.relays = relays or []
        self.no_default_relay = no_default_relay
        self.no_mdns = no_mdns
        self.print_invite = print_invite
        self.auto_accept_invites = auto_accept_invites

        self._proc: asyncio.subprocess.Process | None = None
        self._lock = asyncio.Lock()
        self._stderr_task: asyncio.Task[None] | None = None
        self._stderr_lines: list[str] = []
        self.startup_info = HeadlessStartupInfo()
        self._invite_ready = asyncio.Event()

    async def start(self) -> None:
        if self._proc is not None:
            return
        self.data_dir.mkdir(parents=True, exist_ok=True)
        cmd = [
            str(self.headless_bin),
            "--data-dir",
            str(self.data_dir),
            "--name",
            self.name,
        ]
        if self.schemas_dir:
            cmd += ["--schemas-dir", str(self.schemas_dir)]
        if self.cache_dir:
            cmd += ["--cache-dir", str(self.cache_dir)]
        for addr in self.listen_addrs:
            cmd += ["--listen", addr]
        for relay in self.relays:
            cmd += ["--relay", relay]
        if self.no_default_relay:
            cmd.append("--no-default-relay")
        if self.no_mdns:
            cmd.append("--no-mdns")
        if self.print_invite:
            cmd.append("--print-invite")
        if self.auto_accept_invites:
            cmd.append("--auto-accept-invites")
        cmd.append("-i")

        self._proc = await asyncio.create_subprocess_exec(
            *cmd,
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
            env=os.environ.copy(),
        )
        self._stderr_task = asyncio.create_task(self._drain_stderr())
        # Probe until runtime initialization finishes and returns persona info
        await self.current_persona()
        if self.print_invite:
            try:
                await asyncio.wait_for(self._invite_ready.wait(), timeout=5.0)
            except asyncio.TimeoutError:
                pass

    async def _drain_stderr(self) -> None:
        assert self._proc is not None and self._proc.stderr is not None
        while True:
            raw = await self._proc.stderr.readline()
            if not raw:
                break
            line = raw.decode("utf-8", errors="replace").rstrip("\r\n")
            self._stderr_lines.append(line)
            if line.startswith("Root Address: "):
                self.startup_info.root_address = line.split(": ", 1)[1].strip()
            elif line.startswith("Peer ID: "):
                self.startup_info.peer_id = line.split(": ", 1)[1].strip()
            elif line.startswith("Listen: "):
                self.startup_info.listen_addrs.append(line.split(": ", 1)[1].strip())
            elif line.startswith("QR Invite: "):
                self.startup_info.qr_invite = line.split(": ", 1)[1].strip()
                self._invite_ready.set()

    async def close(self) -> None:
        proc = self._proc
        self._proc = None
        if proc is not None:
            if proc.stdin and not proc.stdin.is_closing():
                try:
                    proc.stdin.close()
                except Exception:
                    pass
            try:
                await asyncio.wait_for(proc.wait(), timeout=0.5)
            except asyncio.TimeoutError:
                proc.terminate()
                try:
                    await asyncio.wait_for(proc.wait(), timeout=2.0)
                except asyncio.TimeoutError:
                    proc.kill()
                    await proc.wait()
        if self._stderr_task is not None:
            self._stderr_task.cancel()
            try:
                await self._stderr_task
            except BaseException:
                pass
            self._stderr_task = None

    async def eval_raw(self, expr: str, *, reset_stack: bool = True) -> str:
        """Evaluates a kcats expression on the headless node and returns the raw emitted frame."""
        if self._proc is None:
            raise RuntimeError("SubverseHeadlessClient is not started")
        assert self._proc.stdin is not None and self._proc.stdout is not None

        full_expr = f"🔳 restore {expr}" if reset_stack else expr
        payload = full_expr.encode("utf-8")
        header = f"{len(payload)}\n".encode("ascii")

        async with self._lock:
            self._proc.stdin.write(header + payload)
            await self._proc.stdin.drain()

            while True:
                hdr_line = await self._proc.stdout.readline()
                if not hdr_line:
                    rc = self._proc.returncode
                    tail = "\n".join(self._stderr_lines[-20:])
                    raise SubverseEvalError(
                        f"subverse -i EOF while reading response header (rc={rc})\n{tail}"
                    )
                stripped = hdr_line.decode("ascii", errors="replace").strip()
                if not stripped:
                    continue
                n = int(stripped)
                break

            body = await self._proc.stdout.readexactly(n)
            reply = body.decode("utf-8", errors="replace")
            if reply.startswith("ERROR:"):
                raise SubverseEvalError(reply)
            return reply

    async def eval_json(self, expr_producing_one_value: str) -> Any:
        """Evaluates an expression ending with a single value on ToS and decodes via `encodejson`."""
        raw = await self.eval_raw(f"{expr_producing_one_value} encodejson")
        raw_s = raw.strip()
        if not raw_s:
            return None
        try:
            unquoted = json.loads(raw_s)
        except json.JSONDecodeError:
            unquoted = raw_s
        if isinstance(unquoted, str):
            try:
                parsed = json.loads(unquoted)
            except json.JSONDecodeError:
                parsed = unquoted
        else:
            parsed = unquoted
        if isinstance(parsed, dict) and parsed.get("type") == "Error":
            raise SubverseEvalError(
                f"{parsed.get('op', 'subverse')}: {parsed.get('message', parsed)}"
            )
        return parsed

    async def current_persona(self) -> dict[str, Any]:
        res = await self.eval_json("node [personas current] 🔍 🔳 ask 📤 •🗑️")
        assert isinstance(res, dict)
        if not self.startup_info.root_address and res.get("address"):
            self.startup_info.root_address = str(res["address"])
        return res

    async def peer_info(self) -> dict[str, Any]:
        res = await self.eval_json("node [peer] 🔍")
        assert isinstance(res, dict)
        return res

    async def connect_peer(self, multiaddr: str) -> Any:
        return await self.eval_json(f"node [peer] 🔍 {kcats_str(multiaddr)} peer-connect")

    async def follow_peer(
        self, root_address: str, *, display_name: str = "Peer", open_dm: bool = True
    ) -> dict[str, Any]:
        spec = to_kcats(
            {
                "address": root_address,
                "display_name": display_name,
                "dm": open_dm,
            }
        )
        res = await self.eval_json(f"node [follow] 🔍 {spec} ask 📤 •🗑️")
        return res if isinstance(res, dict) else {"result": res}

    async def publish_public_module(self, module_kcats_expr: str) -> None:
        await self.eval_json(
            f'[[role "public"]] stream ({module_kcats_expr}) 📮 🗑️ "ok"'.replace("(", "").replace(")", "")
        )

    async def publish_module_file(self, kcats_path: str | Path) -> None:
        mod_src = Path(kcats_path).read_text(encoding="utf-8").strip()
        await self.eval_json(f'[[role "public"]] stream {mod_src} 📮 🗑️ "ok"')

    async def list_weaves(self) -> list[dict[str, Any]]:
        res = await self.eval_json("node [weaves list] 🔍 🔳 ask liberator collect 🔀 🗑️")
        if isinstance(res, list):
            return [w for w in res if isinstance(w, dict)]
        return []

    async def weave_items(self, weave_id: str) -> list[dict[str, Any]]:
        res = await self.eval_json(
            f"node [weaves items] 🔍 {kcats_str(weave_id)} ask liberator collect 🔀 🗑️"
        )
        if isinstance(res, list):
            return [it for it in res if isinstance(it, dict)]
        return []

    async def send_weave_item(self, weave_id: str, item_kcats_expr: str) -> None:
        await self.eval_json(
            f'node [weaves input] 🔍 {kcats_str(weave_id)} ask 📤 •🗑️ {item_kcats_expr} 📮 🗑️ "ok"'
        )

    async def send_weave_assoc(self, weave_id: str, fields: dict[str, Any]) -> None:
        await self.send_weave_item(weave_id, to_kcats(fields))

    async def send_weave_snippet(
        self,
        weave_id: str,
        target_id: str,
        code: str = "",
        *,
        op: str | None = None,
    ) -> None:
        snip: dict[str, Any] = {
            "type": "Snippet",
            "target": target_id,
            "code": code,
        }
        if op:
            snip["op"] = op
        await self.send_weave_assoc(weave_id, snip)

    async def export_blob_bytes(self, blob_desc: dict[str, Any]) -> bytes:
        """Syncs and exports a CAS `Blob` association via `blob-file`, returning raw bytes."""
        blob_fields = (
            "merkle_root",
            "merkle-root",
            "byte_size",
            "byte-size",
            "chunk_size",
            "chunk-size",
            "chunk_count",
            "chunk-count",
            "encrypted",
            "mime_type",
            "mime-type",
            "sha256",
            "filename",
            "key",
            "nonce",
            "blob_key",
        )
        fixed_desc: dict[str, Any] = {"type": "Blob"}
        for k in blob_fields:
            if k not in blob_desc or blob_desc[k] is None:
                continue
            v = blob_desc[k]
            if k in ("key", "nonce", "blob_key"):
                if v:
                    target_k = "key" if k == "blob_key" else k
                    fixed_desc[target_k] = decode_kcats_bytes(v)
            elif k in ("merkle_root", "merkle-root", "sha256"):
                if isinstance(v, (bytes, bytearray)) or (
                    isinstance(v, list) and all(isinstance(x, int) and 0 <= x <= 255 for x in v)
                ):
                    fixed_desc[k] = base64.urlsafe_b64encode(bytes(v)).decode("ascii").rstrip("=")
                else:
                    fixed_desc[k] = v
            else:
                fixed_desc[k] = v
        blob_expr = to_kcats(fixed_desc)
        path_str = await self.eval_json(f"node [peer] 🔍 {blob_expr} blob-file")
        if not isinstance(path_str, str) or not path_str:
            raise SubverseEvalError(f"blob-file returned invalid path: {path_str!r}")
        return Path(path_str).read_bytes()

    async def export_substream_blob_bytes(self, content: dict[str, Any]) -> bytes:
        """Syncs a legacy image/file blob substream (`blob_stream_id`) and returns raw bytes."""
        sid = str(content.get("blob_stream_id") or "").strip()
        if not sid:
            return b""
        blob_pubkey = content.get("blob_pubkey")
        if blob_pubkey:
            sync_spec: dict[str, Any] = {
                "id": sid,
                "pubkey": decode_kcats_bytes(blob_pubkey),
                "encrypted": bool(content.get("blob_key")),
            }
            if content.get("blob_key"):
                sync_spec["key"] = decode_kcats_bytes(content["blob_key"])
            try:
                await self.eval_json(f"node [peer] 🔍 {to_kcats(sync_spec)} stream-sync")
            except SubverseEvalError:
                pass
        for _ in range(12):
            rows = await self.graph_query(f"[[b? Blob [[_stream {kcats_str(sid)}]]]]", "[b?]")
            for row in rows:
                blob_obj = row.get("b?") if isinstance(row, dict) else row
                if isinstance(blob_obj, list):
                    blob_obj = unwrap_kcats_assoc(blob_obj)
                if isinstance(blob_obj, dict) and blob_obj.get("data") is not None:
                    return decode_kcats_bytes(blob_obj["data"])
            await asyncio.sleep(0.2)
        return b""

    async def graph_query(self, constraints_kcats: str, returns_kcats: str) -> list[dict[str, Any]]:
        res = await self.eval_json(f"{constraints_kcats} {returns_kcats} graph-query")
        return res if isinstance(res, list) else []

    async def wait_weave_change(
        self, *, since_seq: int | None = None, timeout_ms: int = 15000
    ) -> tuple[int, bool]:
        """Blocks on `node [weaves wait]` until weaves change or timeout expires."""
        spec: dict[str, Any] = {"timeout_ms": timeout_ms}
        if since_seq is not None:
            spec["since"] = since_seq
        res = await self.eval_json(f"node [weaves wait] 🔍 {to_kcats(spec)} ask 📤 •🗑️")
        if isinstance(res, dict):
            seq = int(res.get("seq", since_seq or 0))
            changed = is_kcats_truthy(res.get("changed?"))
            return seq, changed
        return (since_seq or 0), False
