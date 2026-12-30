"""Helpers for encoding Python values to kcats literals and decoding JSON/bytes."""

from __future__ import annotations

import base64
import json
import re
from typing import Any


_SAFE_WORD_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_\-?]*$")


def kcats_str(value: str) -> str:
    """Quotes a Python string as a valid kcats string literal."""
    return json.dumps(value, ensure_ascii=False)


def kcats_key(key: str) -> str:
    """Encodes an association key as a bare word when safe, else a string."""
    if _SAFE_WORD_RE.match(key):
        return key
    return kcats_str(key)


def _is_atomic_kcats_literal(value: Any) -> bool:
    """Returns True when `value` can sit unevaluated inside a kcats list/assoc literal."""
    if value is None or isinstance(value, (bool, int, float)):
        return True
    if isinstance(value, str):
        return not value.startswith("#b64 ")
    if isinstance(value, list):
        return all(_is_atomic_kcats_literal(x) for x in value)
    return False


def to_kcats(value: Any) -> str:
    """Converts a Python JSON-like value (or dict/list/bytes) into a kcats literal expression."""
    if value is None:
        return "🔳"
    if isinstance(value, bool):
        return "✅" if value else "🔳"
    if isinstance(value, int):
        return str(value)
    if isinstance(value, float):
        return repr(value)
    if isinstance(value, (bytes, bytearray)):
        b64 = base64.urlsafe_b64encode(bytes(value)).decode("ascii").rstrip("=")
        return f'#b64 "{b64}"'
    if isinstance(value, str):
        if value == "✅":
            return "✅"
        if value == "🔳":
            return "🔳"
        if value.startswith("#b64 "):
            return value
        return kcats_str(value)
    if isinstance(value, list):
        if _is_atomic_kcats_literal(value):
            inner = " ".join(to_kcats(x) for x in value)
            return f"[{inner}]"
        expr = "🔳"
        for x in value:
            expr += f" {to_kcats(x)} [1️⃣] 🎒 🔗"
        return expr
    if isinstance(value, dict):
        atomic_pairs: list[tuple[str, Any]] = []
        dynamic_pairs: list[tuple[str, Any]] = []
        for k, v in value.items():
            ks = str(k)
            if _is_atomic_kcats_literal(v):
                atomic_pairs.append((ks, v))
            else:
                dynamic_pairs.append((ks, v))
        pairs = " ".join(f"[{kcats_key(k)} {to_kcats(v)}]" for k, v in atomic_pairs)
        expr = f"[{pairs}] association"
        for k, v in dynamic_pairs:
            expr += f" [{kcats_key(k)}] {to_kcats(v)} assign"
        return expr
    raise TypeError(f"Unsupported value for kcats encoding: {type(value)!r}")


def to_kcats_value_inside_pair(value: Any) -> str:
    """Encodes a value safely when building via nested `association` calls."""
    return to_kcats(value)


def unwrap_kcats_assoc(value: Any) -> dict[str, Any]:
    """Normalizes `encodejson` output from a kcats association or pair list into a dict."""
    if isinstance(value, dict):
        return value
    if isinstance(value, list) and all(
        isinstance(entry, list) and len(entry) == 2 and isinstance(entry[0], str)
        for entry in value
    ):
        return {str(entry[0]): entry[1] for entry in value}
    return {}


def is_kcats_truthy(val: Any) -> bool:
    if isinstance(val, bool):
        return val
    if val is None or val == [] or val == "" or val == 0:
        return False
    if val == "🔳":
        return False
    if val == "✅":
        return True
    return bool(val)


def decode_kcats_bytes(val: Any) -> bytes:
    """Decodes bytes encoded by kcats (`bytes`, `list[int]`, `#b64`, or dict)."""
    if isinstance(val, (bytes, bytearray)):
        return bytes(val)
    if isinstance(val, list) and all(isinstance(x, int) and 0 <= x <= 255 for x in val):
        return bytes(val)
    if isinstance(val, str):
        s = val.strip()
        if s.startswith("#b64:"):
            s = s[5:].strip()
        elif s.startswith("#b64 "):
            s = s[5:].strip().strip('"')
        pad = "=" * ((4 - len(s) % 4) % 4)
        return base64.urlsafe_b64decode(s + pad)
    if isinstance(val, dict) and "#b64" in val:
        return decode_kcats_bytes(val["#b64"])
    raise ValueError(f"Cannot decode kcats bytes from {val!r}")
