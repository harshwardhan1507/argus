"""Run a warm Antigravity planner with a structured final result per turn."""

from __future__ import annotations

import asyncio
import atexit
import json
import os
import re
import shutil
import tempfile
import time
from contextlib import suppress
from pathlib import Path
from typing import AsyncIterator, Sequence

from ..commands import Command, parse_line
from ..config import Config
from .base import Frame, Message, ProviderError, StreamTiming, ToolSpec

_INIT_S = 25
_FIRST_RESPONSE_S = 35
_STREAM_IDLE_S = 20
_TOTAL_TURN_S = 85
_KEEP_ALIVE_S = 180
_CLOSE_S = 2
_MAX_PLAN_LINES = 64
_MAX_LINE_CHARS = 4096

_DEFAULT_MODEL_NAMES = frozenset({"", "default", "auto"})
_PLAN_SCHEMA = {
    "type": "object",
    "properties": {
        "lines": {
            "type": "array",
            "minItems": 1,
            "maxItems": _MAX_PLAN_LINES,
            "items": {"type": "string", "maxLength": _MAX_LINE_CHARS},
        },
    },
    "required": ["lines"],
    "additionalProperties": False,
}


def _validated_lines(response: object) -> str:
    """Validate the plan envelope and syntax before handing lines to the brain."""
    if not isinstance(response, str):
        raise ProviderError("Antigravity returned an invalid structured plan")
    try:
        plan = json.loads(response)
    except (ValueError, RecursionError) as exc:
        raise ProviderError("Antigravity returned an invalid structured plan") from exc
    if not isinstance(plan, dict) or plan.keys() != {"lines"}:
        raise ProviderError("Antigravity returned an invalid structured plan")
    lines = plan["lines"]
    if not isinstance(lines, list) or not 1 <= len(lines) <= _MAX_PLAN_LINES:
        raise ProviderError("Antigravity returned an invalid number of plan lines")
    for index, line in enumerate(lines, start=1):
        if (
            not isinstance(line, str)
            or not 1 <= len(line) <= _MAX_LINE_CHARS
            or line.splitlines() != [line]
            or any(ord(char) < 32 and char != "\t" for char in line)
        ):
            raise ProviderError(f"Antigravity plan line {index} is invalid")
        # Printed element numbers only establish syntax here. The brain validates
        # each reference against the actual table and current frame before acting.
        refs = {int(n): {} for n in re.findall(r"#([0-9]{1,6})\b", line)}
        if not isinstance(parse_line(line, elements=refs), Command):
            raise ProviderError(f"Antigravity plan line {index} is invalid")
    return "\n".join(lines) + "\n"


def find_agy_bin(config: Config | None = None) -> Path:
    """Locate the `agy` executable on this machine."""
    del config
    env_bin = os.environ.get("FREEFALL_AGY_BIN", "").strip()
    if env_bin:
        p = Path(env_bin)
        if p.is_file():
            return p
        raise ProviderError(f"FREEFALL_AGY_BIN points to a missing file: {env_bin}")

    found = shutil.which("agy") or shutil.which("agy.exe")
    if found:
        return Path(found)

    candidates: list[Path] = []
    if local := os.environ.get("LOCALAPPDATA"):
        candidates.append(Path(local) / "agy" / "bin" / "agy.exe")
    home = Path.home()
    candidates.extend(
        [
            home / "AppData" / "Local" / "agy" / "bin" / "agy.exe",
            home / ".local" / "bin" / "agy",
            home / ".agy" / "bin" / "agy",
        ]
    )
    for c in candidates:
        if c.is_file():
            return c
    raise ProviderError(
        "agy CLI not found. Install Antigravity CLI (`agy`) and sign in with `agy login`, "
        "or set FREEFALL_AGY_BIN to its path."
    )


def _format_prompt(messages: Sequence[Message], frame_paths: Sequence[Path], first_turn: bool) -> str:
    """Format Freefall messages into a concise prompt.

    On subsequent turns inside the same persistent session we omit repeating
    the entire system prompt when unchanged, letting agy reuse prompt cache.
    """
    parts: list[str] = []
    if first_turn:
        parts.append(
            'You are the ARGUS desktop planner. Return a JSON object with a "lines" array '
            "containing one exact Freefall command line per string. Do not execute the plan yourself."
        )
        for msg in messages:
            content = (msg.content or "").strip()
            if content:
                parts.append(f"\n[{msg.role.upper()}]\n{content}")
    else:
        # Subsequent turn: send only the latest user context + concise reminder.
        user_msgs = [m.content.strip() for m in messages if m.role == "user" and (m.content or "").strip()]
        latest = user_msgs[-1] if user_msgs else ""
        parts.append('Next turn: return the JSON object with the exact command lines in "lines".')
        if latest:
            parts.append(latest)

    if frame_paths:
        parts.append("\n[SCREEN_FRAMES]")
        for i, fp in enumerate(frame_paths, 1):
            parts.append(f"Frame {i}: {fp}")
        parts.append("Inspect with view_file if needed.")
    return "\n".join(parts).strip()


class _PersistentSession:
    """Own a single headless conversation and dispose of it after inactivity."""

    def __init__(self, binary: Path, model: str, scratch_dir: Path) -> None:
        self.binary = binary
        self.model = model
        self.scratch_dir = scratch_dir
        self.proc: asyncio.subprocess.Process | None = None
        self.lock = asyncio.Lock()
        self.turns = 0
        self.init_ms: float = 0.0
        self.last_system_prompt: str = ""
        self._idle: asyncio.TimerHandle | None = None

    def alive(self) -> bool:
        return self.proc is not None and self.proc.returncode is None

    def cancel_idle(self) -> None:
        if self._idle is not None:
            self._idle.cancel()
            self._idle = None

    def keep_warm(self) -> None:
        self.cancel_idle()
        self._idle = asyncio.get_running_loop().call_later(_KEEP_ALIVE_S, self._idle_elapsed, self.proc)

    def _idle_elapsed(self, proc: asyncio.subprocess.Process | None) -> None:
        self._idle = None
        asyncio.create_task(self._finish_idle(proc))

    async def _finish_idle(self, proc: asyncio.subprocess.Process | None) -> None:
        async with self.lock:
            if self.proc is proc and self._idle is None:
                await self.reset(graceful=True)

    async def ensure_started(self) -> None:
        if self.alive():
            return
        try:
            async with asyncio.timeout(_INIT_S):
                await self._start()
        except TimeoutError as exc:
            await self.reset()
            raise ProviderError("Antigravity provider initialization timed out waiting for NDJSON init") from exc
        except BaseException:
            await self.reset()
            raise

    async def _start(self) -> None:
        t0 = time.monotonic()
        self.scratch_dir.mkdir(parents=True, exist_ok=True)
        _SESSIONS.add(self)
        settings = {
            "agentMode": "",
            "toolPermission": "strict",
            "permissions": {
                "allow": [f"read_file({self.scratch_dir})"],
                "deny": [
                    "write_file(*)",
                    "command(*)",
                    "unsandboxed(*)",
                    "read_url(*)",
                    "execute_url(*)",
                    "mcp(*)",
                ],
            },
        }
        args = [
            str(self.binary),
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--disable-slash-commands",
            "--no-server",
            "--effort",
            "low",
            "--print-timeout",
            f"{_TOTAL_TURN_S}s",
            "--json-schema",
            json.dumps(_PLAN_SCHEMA),
            "--settings",
            json.dumps(settings),
        ]
        if self.model.lower() not in _DEFAULT_MODEL_NAMES:
            args.extend(["--model", self.model])
        creationflags = 0x0800_0000 if os.name == "nt" else 0
        try:
            self.proc = await asyncio.create_subprocess_exec(
                *args,
                stdin=asyncio.subprocess.PIPE,
                stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.DEVNULL,
                limit=1024 * 1024,
                creationflags=creationflags,
                cwd=self.scratch_dir,
            )
        except FileNotFoundError as exc:
            raise ProviderError(f"agy CLI executable not found at {self.binary}") from exc
        except OSError as exc:
            raise ProviderError(f"failed to start agy CLI: {exc}") from exc

        # Wait for the initial `{"event":"init",...}` line.
        assert self.proc.stdout is not None
        while True:
            raw = await self.proc.stdout.readline()
            if not raw:
                raise ProviderError(
                    "Antigravity exited before initialization. Check that agy is installed and signed in."
                )
            line = raw.decode("utf-8", errors="replace").strip()
            if not line:
                continue
            try:
                ev = json.loads(line)
            except json.JSONDecodeError:
                continue
            if isinstance(ev, dict) and ev.get("event") == "init":
                self.init_ms = (time.monotonic() - t0) * 1000.0
                self.turns = 0
                self.last_system_prompt = ""
                return

    def stop_sync(self) -> None:
        proc = self.proc
        self.proc = None
        if proc is not None:
            for stream in (proc.stdin, proc.stdout, proc.stderr):
                if stream is not None and hasattr(stream, "close"):
                    try:
                        stream.close()
                    except Exception:
                        pass
            if proc.returncode is None:
                try:
                    proc.kill()
                except ProcessLookupError:
                    pass

    async def reset(self, *, graceful: bool = False) -> None:
        self.cancel_idle()
        proc, self.proc = self.proc, None
        self.turns = 0
        self.last_system_prompt = ""
        reaper = None
        try:
            if proc is not None:
                reaper = asyncio.create_task(proc.communicate())
                if graceful:
                    try:
                        async with asyncio.timeout(_CLOSE_S / 2):
                            await asyncio.shield(reaper)
                        return
                    except (TimeoutError, OSError):
                        pass
                if proc.returncode is None:
                    with suppress(ProcessLookupError):
                        proc.kill()
                with suppress(TimeoutError, OSError):
                    async with asyncio.timeout(_CLOSE_S):
                        await reaper
        finally:
            if proc is not None and proc.returncode is None:
                with suppress(ProcessLookupError):
                    proc.kill()
            if reaper is not None and not reaper.done():
                reaper.cancel()
            _SESSIONS.discard(self)
            shutil.rmtree(self.scratch_dir, ignore_errors=True)


_SESSIONS: set[_PersistentSession] = set()


def _cleanup_all() -> None:
    for sess in list(_SESSIONS):
        sess.stop_sync()
        shutil.rmtree(sess.scratch_dir, ignore_errors=True)
    _SESSIONS.clear()


atexit.register(_cleanup_all)


class AgyProvider:
    """Streams planner replies from a warm persistent `agy` CLI session."""

    supports_images: bool = True
    supports_audio_in: bool = False

    def __init__(self, model: str = "default", config: Config | None = None) -> None:
        self.vendor = "agy"
        self.model = (model or "default").strip()
        self.config = config or Config()
        self.timing: StreamTiming | None = None
        self._bin = find_agy_bin(self.config)
        self._scratch: Path | None = None
        self._sessions: dict[asyncio.AbstractEventLoop, _PersistentSession] = {}
        self.last_init_ms: float = 0.0
        self.last_cache_read_tokens: int = 0

    @property
    def name(self) -> str:
        return f"agy:{self.model or 'default'}"

    def _session(self) -> _PersistentSession:
        loop = asyncio.get_running_loop()
        sess = self._sessions.get(loop)
        if sess is None:
            scratch = self._scratch or Path(tempfile.mkdtemp(prefix="freefall-agy-"))
            sess = _PersistentSession(self._bin, self.model, scratch)
            self._sessions[loop] = sess
        return sess

    async def warmup(self) -> float:
        """Start the persistent `agy` subprocess early so turn 1 skips init overhead."""
        sess = self._session()
        async with sess.lock:
            sess.cancel_idle()
            await sess.ensure_started()
            sess.keep_warm()
            self.last_init_ms = sess.init_ms
            return sess.init_ms

    async def aclose(self) -> None:
        """Close the session when its caller owns a dedicated event loop."""
        loop = asyncio.get_running_loop()
        if (sess := self._sessions.get(loop)) is not None:
            async with sess.lock:
                await sess.reset(graceful=True)

    async def stream(
        self,
        messages: Sequence[Message],
        *,
        images: Sequence[Frame] = (),
        frames: Sequence[Frame] = (),
        tools: Sequence[ToolSpec] = (),
        temperature: float | None = None,
        max_tokens: int | None = None,
        stop: Sequence[str] = (),
    ) -> AsyncIterator[str]:
        del tools, temperature, max_tokens, stop
        all_frames = images or frames
        t0 = time.monotonic()

        sess = self._session()
        async with sess.lock:
            self.timing = StreamTiming(request_start=t0)
            self.last_cache_read_tokens = 0
            sess.cancel_idle()
            turn_dir = sess.scratch_dir / f"turn_{time.time_ns()}"
            try:
                sys_prompt = "\n".join(m.content or "" for m in messages if m.role == "system")
                if sess.turns and sys_prompt != sess.last_system_prompt:
                    await sess.reset()
                await sess.ensure_started()
                self.last_init_ms = sess.init_ms
                self.timing.mark_headers()

                frame_paths = []
                if all_frames:
                    turn_dir.mkdir(parents=True, exist_ok=True)
                    for idx, frame in enumerate(all_frames[-3:], 1):
                        fp = turn_dir / f"frame_{idx}.jpg"
                        fp.write_bytes(frame.jpeg)
                        frame_paths.append(fp)
                prompt = _format_prompt(messages, frame_paths, first_turn=sess.turns == 0)
                response = await self._request(sess, prompt)
                self.timing.mark_token()
                self.timing.mark_done()
                sess.turns += 1
                sess.last_system_prompt = sys_prompt
                sess.keep_warm()
            except BaseException:
                await sess.reset()
                raise
            finally:
                shutil.rmtree(turn_dir, ignore_errors=True)

        # JSON schema constrains the final result, not the intermediate deltas.
        # A failed or cancelled stream must never execute even part of a plan.
        yield response

    async def _request(self, sess: _PersistentSession, prompt: str) -> str:
        assert sess.proc is not None and sess.proc.stdin is not None and sess.proc.stdout is not None
        loop = asyncio.get_running_loop()
        total_deadline = loop.time() + _TOTAL_TURN_S
        response_deadline = loop.time() + _FIRST_RESPONSE_S
        msg_line = json.dumps({"event": "user", "message": {"role": "user", "content": prompt}}) + "\n"
        try:
            sess.proc.stdin.write(msg_line.encode("utf-8"))
            async with asyncio.timeout_at(min(total_deadline, response_deadline)):
                await sess.proc.stdin.drain()
        except TimeoutError as exc:
            raise ProviderError("Antigravity timed out accepting the request over NDJSON") from exc
        except OSError as exc:
            raise ProviderError("Antigravity closed its input before accepting the request") from exc

        saw_delta = False
        while True:
            try:
                async with asyncio.timeout_at(min(total_deadline, response_deadline)):
                    raw = await sess.proc.stdout.readline()
            except TimeoutError as exc:
                if total_deadline <= response_deadline:
                    message = "Antigravity total response timed out"
                elif saw_delta:
                    message = "Antigravity response streaming stalled"
                else:
                    message = "Antigravity first response timed out"
                raise ProviderError(message) from exc
            except ValueError as exc:
                raise ProviderError("Antigravity NDJSON response exceeded the supported line size") from exc
            if not raw:
                raise ProviderError("Antigravity closed its output before returning a plan")
            try:
                event = json.loads(raw)
            except (ValueError, RecursionError):
                continue
            if not isinstance(event, dict):
                continue
            if event.get("event") == "step_update":
                update = event.get("step_update")
                if isinstance(update, dict) and update.get("step_type") == "agent_response":
                    delta = update.get("text_delta")
                    if isinstance(delta, str) and delta:
                        saw_delta = True
                        response_deadline = loop.time() + _STREAM_IDLE_S
            elif event.get("event") == "result":
                return self._read_plan(event.get("result"))

    def _read_plan(self, result: object) -> str:
        if not isinstance(result, dict):
            raise ProviderError("Antigravity returned an invalid NDJSON result")
        if result.get("status") != "SUCCESS":
            raise ProviderError("Antigravity could not complete the planning turn")
        plan = _validated_lines(result.get("response"))
        usage = result.get("usage")
        if isinstance(usage, dict) and self.timing is not None:
            if isinstance(usage.get("input_tokens"), int):
                self.timing.input_tokens = usage["input_tokens"]
            if isinstance(usage.get("output_tokens"), int):
                self.timing.output_tokens = usage["output_tokens"]
            if isinstance(usage.get("cache_read_tokens"), int):
                self.last_cache_read_tokens = usage["cache_read_tokens"]
        return plan


def create(model: str, config: Config) -> AgyProvider:
    return AgyProvider(model=model, config=config)
