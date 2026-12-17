"""Bidirectional bridge between Antigravity and Subverse P2P weaves."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

from .backend import (
    AgentBackend,
    ApprovalRequestInfo,
    DocumentStepEvent,
    LiveAntigravityBackend,
    MockAntigravityBackend,
    RecordedCall,
    ScopeConfig,
    StagedAttachment,
    ThoughtStepEvent,
    ToolStepEvent,
    TurnStepEvent,
    sdk_conversation_id_for_scope,
)
from .subverse_client import SubverseEvalError, SubverseHeadlessClient

if TYPE_CHECKING:
    from .bridge import AntigravityBridge, DEFAULT_WORKSPACES


def __getattr__(name: str) -> Any:
    if name in ("AntigravityBridge", "DEFAULT_WORKSPACES"):
        from . import bridge

        return getattr(bridge, name)
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")


__all__ = [
    "AgentBackend",
    "AntigravityBridge",
    "ApprovalRequestInfo",
    "DEFAULT_WORKSPACES",
    "DocumentStepEvent",
    "LiveAntigravityBackend",
    "MockAntigravityBackend",
    "RecordedCall",
    "ScopeConfig",
    "StagedAttachment",
    "SubverseEvalError",
    "SubverseHeadlessClient",
    "ThoughtStepEvent",
    "ToolStepEvent",
    "TurnStepEvent",
    "sdk_conversation_id_for_scope",
]
