"""Stdio JSON-RPC 2.0 MCP client for communicating with the Rust ``hunt-mcp`` server."""

from __future__ import annotations

import json
import os
import subprocess
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from typing import Any

from hunt_orchestrator.events import (
    EventStreamEmitter,
    SafetyGateEnforcer,
    ToolCallEvent,
    ToolResultEvent,
    is_board_telemetry,
)

MCP_PROTOCOL_VERSION = "2024-11-05"


class McpClientError(RuntimeError):
    """Base error for MCP stdio client lifecycle and transport failures."""


class McpProtocolError(McpClientError):
    """Raised when the MCP server returns malformed or error JSON-RPC payloads."""


@dataclass(frozen=True)
class McpToolDefinition:
    """Typed MCP tool descriptor returned by ``tools/list``."""

    name: str
    description: str
    input_schema: dict[str, Any]


@dataclass(frozen=True)
class McpToolCallResult:
    """Structured result returned by ``tools/call``."""

    tool_name: str
    ok: bool
    is_error: bool
    text: str
    payload: Any
    raw: dict[str, Any]


class HuntMcpStdioClient:
    """Zero-dependency newline-delimited JSON-RPC 2.0 MCP stdio client.

    Spawns ``hunt-mcp`` (or any custom MCP stdio server command) as a supervised child
    process, performs the MCP ``initialize`` + ``notifications/initialized`` handshake,
    and routes every tool call through ``EventStreamEmitter`` and ``SafetyGateEnforcer``.
    """

    def __init__(
        self,
        command: Sequence[str],
        *,
        cwd: str | None = None,
        env: Mapping[str, str] | None = None,
        role: str = "orchestrator",
        enabled_tools: Sequence[str] | None = None,
        emitter: EventStreamEmitter | None = None,
        safety_gate: SafetyGateEnforcer | None = None,
        shutdown_timeout_secs: float = 5.0,
    ) -> None:
        if not command:
            raise McpClientError("MCP server command must not be empty")
        self._command = tuple(command)
        self._cwd = cwd
        self._env = dict(env) if env is not None else None
        self._role = role
        self._enabled_tools = frozenset(enabled_tools) if enabled_tools is not None else None
        self._emitter = emitter
        self._safety_gate = safety_gate or SafetyGateEnforcer()
        self._shutdown_timeout_secs = shutdown_timeout_secs
        self._proc: subprocess.Popen[str] | None = None
        self._next_id = 1
        self._server_info: dict[str, Any] | None = None

    @classmethod
    def from_db(
        cls,
        db_path: str = ":memory:",
        *,
        binary: str = "hunt-mcp",
        board_db_path: str | None = None,
        fact_graph: str | None = None,
        role: str = "orchestrator",
        enabled_tools: Sequence[str] | None = None,
        emitter: EventStreamEmitter | None = None,
        safety_gate: SafetyGateEnforcer | None = None,
    ) -> HuntMcpStdioClient:
        """Create a client configured to spawn ``hunt-mcp --db <db_path>``."""
        cmd: list[str] = [binary, "--db", db_path]
        if board_db_path is not None:
            cmd.extend(["--board-db", board_db_path])
        if fact_graph is not None:
            cmd.extend(["--fact-graph", fact_graph])
        return cls(cmd, role=role, enabled_tools=enabled_tools, emitter=emitter, safety_gate=safety_gate)

    @property
    def server_info(self) -> dict[str, Any] | None:
        return self._server_info

    @property
    def process(self) -> subprocess.Popen[str] | None:
        return self._proc

    def start(self) -> dict[str, Any]:
        """Spawn the child MCP server process and complete the MCP handshake."""
        if self._proc is not None:
            raise McpClientError("HuntMcpStdioClient is already started")

        child_env = os.environ.copy()
        if self._env is not None:
            child_env.update(self._env)

        try:
            self._proc = subprocess.Popen(
                list(self._command),
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                cwd=self._cwd,
                env=child_env,
                text=True,
                bufsize=1,
            )
        except OSError as exc:
            raise McpClientError(f"Failed to spawn MCP server {self._command!r}: {exc}") from exc

        try:
            init_result = self.initialize()
            self._send_notification("notifications/initialized")
            return init_result
        except Exception:
            self.close()
            raise

    def close(self) -> None:
        """Gracefully shut down the MCP child process with zero leaked processes."""
        proc = self._proc
        self._proc = None
        if proc is None:
            return

        try:
            if proc.stdin is not None and not proc.stdin.closed:
                proc.stdin.close()
        except OSError:
            pass

        try:
            proc.wait(timeout=self._shutdown_timeout_secs)
        except subprocess.TimeoutExpired:
            proc.terminate()
            try:
                proc.wait(timeout=self._shutdown_timeout_secs)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=self._shutdown_timeout_secs)
        finally:
            for stream in (proc.stdout, proc.stderr):
                if stream is not None and not stream.closed:
                    try:
                        stream.close()
                    except OSError:
                        pass

    def __enter__(self) -> HuntMcpStdioClient:
        self.start()
        return self

    def __exit__(self, _exc_type: Any, _exc: Any, _tb: Any) -> None:
        self.close()

    def _require_proc(self) -> subprocess.Popen[str]:
        if self._proc is None or self._proc.stdin is None or self._proc.stdout is None:
            raise McpClientError("MCP stdio client is not running; call start() or use context manager")
        return self._proc

    def _write_message(self, message: Mapping[str, Any]) -> None:
        proc = self._require_proc()
        assert proc.stdin is not None
        line = json.dumps(message, separators=(",", ":")) + "\n"
        try:
            proc.stdin.write(line)
            proc.stdin.flush()
        except OSError as exc:
            raise McpClientError(f"Failed writing to MCP stdin: {exc}") from exc

    def _send_notification(self, method: str, params: Mapping[str, Any] | None = None) -> None:
        msg: dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            msg["params"] = dict(params)
        self._write_message(msg)

    def _request(self, method: str, params: Mapping[str, Any] | None = None) -> dict[str, Any]:
        proc = self._require_proc()
        assert proc.stdout is not None
        req_id = self._next_id
        self._next_id += 1

        msg: dict[str, Any] = {"jsonrpc": "2.0", "id": req_id, "method": method}
        if params is not None:
            msg["params"] = dict(params)
        self._write_message(msg)

        while True:
            raw_line = proc.stdout.readline()
            if raw_line == "":
                stderr_tail = ""
                if proc.stderr is not None and not proc.stderr.closed:
                    try:
                        stderr_tail = proc.stderr.read().strip()
                    except OSError:
                        stderr_tail = ""
                raise McpProtocolError(
                    f"MCP server closed stdout before answering {method!r} (id={req_id})"
                    + (f"; stderr={stderr_tail}" if stderr_tail else "")
                )

            stripped = raw_line.strip()
            if not stripped:
                continue

            try:
                response = json.loads(stripped)
            except json.JSONDecodeError as exc:
                raise McpProtocolError(
                    f"Invalid JSON received from MCP server on {method!r}: {stripped!r}"
                ) from exc

            if not isinstance(response, dict):
                raise McpProtocolError(f"Expected JSON object from MCP server, got {type(response).__name__}")

            # Skip server-initiated JSON-RPC notifications (no 'id' field).
            if "id" not in response:
                continue
            if response.get("id") != req_id:
                raise McpProtocolError(
                    f"Mismatched JSON-RPC response id: expected {req_id}, got {response.get('id')!r}"
                )
            if "error" in response and response["error"] is not None:
                err = response["error"]
                raise McpProtocolError(f"MCP error on {method!r}: {err}")
            result = response.get("result")
            if not isinstance(result, dict):
                raise McpProtocolError(f"MCP {method!r} returned non-object result: {result!r}")
            return result

    def initialize(self) -> dict[str, Any]:
        result = self._request(
            "initialize",
            {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "hunt-orchestrator", "version": "0.1.0"},
            },
        )
        info = result.get("serverInfo")
        if isinstance(info, dict):
            self._server_info = info
        return result

    def ping(self) -> dict[str, Any]:
        return self._request("ping")

    def list_tools(self) -> list[McpToolDefinition]:
        result = self._request("tools/list")
        raw_tools = result.get("tools")
        if not isinstance(raw_tools, list):
            raise McpProtocolError(f"tools/list missing 'tools' list: {result!r}")

        tools: list[McpToolDefinition] = []
        for entry in raw_tools:
            if not isinstance(entry, dict) or not isinstance(entry.get("name"), str):
                raise McpProtocolError(f"Invalid tool descriptor in tools/list: {entry!r}")
            if self._enabled_tools is not None and entry["name"] not in self._enabled_tools:
                continue
            schema = entry.get("inputSchema")
            tools.append(
                McpToolDefinition(
                    name=entry["name"],
                    description=str(entry.get("description", "")),
                    input_schema=schema if isinstance(schema, dict) else {},
                )
            )
        return tools

    def call_tool(
        self,
        name: str,
        arguments: Mapping[str, Any] | None = None,
        *,
        halt_on_pause: bool = True,
    ) -> McpToolCallResult:
        """Invoke an MCP tool, emit streaming telemetry, and enforce fail-closed safety pauses."""
        if self._enabled_tools is not None and name not in self._enabled_tools:
            raise McpClientError(f"Tool not enabled for role {self._role}")
        args_dict = dict(arguments or {})
        if self._emitter is not None:
            self._emitter.emit(
                ToolCallEvent(
                    role=self._role,
                    tool_name=name,
                    arguments_redacted=args_dict,
                )
            )

        try:
            raw = self._request("tools/call", {"name": name, "arguments": args_dict})
        except McpProtocolError:
            if not is_board_telemetry(name):
                raise
            # Malformed replies, JSON-RPC errors and stderr can echo private text.
            raise McpProtocolError(f"MCP protocol error calling {name}") from None
        is_error = bool(raw.get("isError", False))

        text_parts: list[str] = []
        content = raw.get("content")
        if isinstance(content, list):
            for block in content:
                if isinstance(block, dict) and block.get("type") == "text":
                    text_parts.append(str(block.get("text", "")))
        combined_text = "\n".join(text_parts)

        payload: Any = combined_text
        if combined_text.strip():
            try:
                payload = json.loads(combined_text)
            except json.JSONDecodeError:
                payload = combined_text

        summary = _summarize_tool_payload(payload, is_error=is_error)
        if self._emitter is not None:
            self._emitter.emit(
                ToolResultEvent(
                    role=self._role,
                    tool_name=name,
                    ok=not is_error,
                    summary=summary,
                )
            )

        if halt_on_pause:
            self._safety_gate.check_or_halt(
                payload, role=self._role, emitter=self._emitter, tool_name=name
            )

        return McpToolCallResult(
            tool_name=name,
            ok=not is_error,
            is_error=is_error,
            text=combined_text,
            payload=payload,
            raw=raw,
        )


def _summarize_tool_payload(payload: Any, *, is_error: bool) -> str:
    if isinstance(payload, Mapping):
        status = payload.get("status")
        if status == "paused":
            reason = payload.get("pause_reason", "UNKNOWN")
            return f"paused ({reason})"
        if "message" in payload:
            return str(payload["message"])[:160]
        if "count" in payload:
            return f"count={payload['count']}"
        return f"keys={','.join(sorted(str(k) for k in payload.keys()))}"
    if isinstance(payload, str):
        compact = " ".join(payload.split())
        if len(compact) > 160:
            compact = compact[:157] + "..."
        return compact or ("error" if is_error else "ok")
    return "error" if is_error else "ok"
