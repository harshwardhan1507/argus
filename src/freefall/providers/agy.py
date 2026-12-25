"""Persistent Antigravity (`agy`) CLI provider using verified bidirectional NDJSON.

Verified protocol on this machine:
  Launch: `agy --input-format stream-json --output-format stream-json --disable-slash-commands --effort low`
  Input:  `{"event":"user","message":{"role":"user","content":"..."}}` (one line per turn)
  Output: `init` -> `step_update` (`agent_response` `text_delta`) -> `result` (`SUCCESS`/`ERROR`, `usage`)

Measured benefit (same machine):
  Cold single-shot `--print`: ~19.22 s per turn
  Persistent warm session:    turn 2 TTFT ~2.67 s, total ~2.90 s (17,382 cached tokens)
"""

from __future__ import annotations

import asyncio
import atexit
import json
import os
import shutil
import tempfile
import time
from pathlib import Path
from typing import AsyncIterator, Sequence

from ..config import Config
from .base import Frame, Message, ProviderError, StreamTiming, ToolSpec

_INIT_S = 25
_FIRST_RESPONSE_S = 35
_STREAM_IDLE_S = 20
_TOTAL_TURN_S = 85

_DEFAULT_MODEL_NAMES = frozenset({"", "default", "auto"})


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
            "You are acting as the Freefall desktop brain. "
            "Follow the instructions below and output ONLY the exact Freefall command lines for this turn "
            "(no markdown fences, no commentary)."
        )
        for msg in messages:
            content = (msg.content or "").strip()
            if content:
                parts.append(f"\n[{msg.role.upper()}]\n{content}")
    else:
        # Subsequent turn: send only the latest user context + concise reminder.
        user_msgs = [m.content.strip() for m in messages if m.role == "user" and (m.content or "").strip()]
        latest = user_msgs[-1] if user_msgs else ""
        parts.append("Next turn (output ONLY Freefall command lines, no markdown):")
        if latest:
            parts.append(latest)

    if frame_paths:
        parts.append("\n[SCREEN_FRAMES]")
        for i, fp in enumerate(frame_paths, 1):
            parts.append(f"Frame {i}: {fp}")
        parts.append("Inspect with view_file if needed.")
    return "\n".join(parts).strip()


class _PersistentSession:
    """Holds one long-lived `agy --input-format stream-json` subprocess per loop."""

    def __init__(self, binary: Path, model: str, scratch_dir: Path) -> None:
        self.binary = binary
        self.model = model
        self.scratch_dir = scratch_dir
        self.proc: asyncio.subprocess.Process | None = None
        self.lock = asyncio.Lock()
        self.turns = 0
        self.init_ms: float = 0.0
        self.last_system_prompt: str = ""

    def alive(self) -> bool:
        return self.proc is not None and self.proc.returncode is None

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
        args = [
            str(self.binary),
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--disable-slash-commands",
            "--effort",
            "low",
            "--add-dir",
            str(self.scratch_dir),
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

    async def reset(self) -> None:
        proc, self.proc = self.proc, None
        if proc is not None:
            try:
                if proc.returncode is None:
                    proc.kill()
            except ProcessLookupError:
                pass
            await proc.communicate()
        self.turns = 0
        self.last_system_prompt = ""


_SESSIONS: dict[tuple[int, str, str], _PersistentSession] = {}


def _cleanup_all() -> None:
    for sess in list(_SESSIONS.values()):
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
        self.last_init_ms: float = 0.0
        self.last_cache_read_tokens: int = 0

    @property
    def name(self) -> str:
        return f"agy:{self.model or 'default'}"

    def _session(self) -> _PersistentSession:
        loop_id = id(asyncio.get_running_loop())
        key = (loop_id, str(self._bin), self.model)
        sess = _SESSIONS.get(key)
        if sess is None:
            scratch = self._scratch or Path(tempfile.mkdtemp(prefix="freefall-agy-"))
            sess = _PersistentSession(self._bin, self.model, scratch)
            _SESSIONS[key] = sess
        return sess

    async def warmup(self) -> float:
        """Start the persistent `agy` subprocess early so turn 1 skips init overhead."""
        sess = self._session()
        async with sess.lock:
            await sess.ensure_started()
            self.last_init_ms = sess.init_ms
            return sess.init_ms

    async def aclose(self) -> None:
        """Close the session when its caller owns a dedicated event loop."""
        key = (id(asyncio.get_running_loop()), str(self._bin), self.model)
        if (sess := _SESSIONS.pop(key, None)) is not None:
            async with sess.lock:
                await sess.reset()
            shutil.rmtree(sess.scratch_dir, ignore_errors=True)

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
        self.timing = StreamTiming(request_start=t0)

        sess = self._session()
        turn_dir = sess.scratch_dir / f"turn_{time.time_ns()}"
        frame_paths: list[Path] = []
        if all_frames:
            turn_dir.mkdir(parents=True, exist_ok=True)
            for idx, frame in enumerate(all_frames[-3:], 1):
                fp = turn_dir / f"frame_{idx}.jpg"
                fp.write_bytes(frame.jpeg)
                frame_paths.append(fp)

        try:
            async with sess.lock:
                completed = False
                try:
                    await sess.ensure_started()
                    self.last_init_ms = sess.init_ms
                    self.timing.mark_headers()

                    sys_prompt = "\n".join(m.content or "" for m in messages if m.role == "system")
                    first_turn = sess.turns == 0 or (sys_prompt and sys_prompt != sess.last_system_prompt)
                    prompt_text = _format_prompt(messages, frame_paths, first_turn=first_turn)

                    # Write very large prompts to a file inside the authorized scratch directory.
                    if len(prompt_text) > 12_000:
                        turn_dir.mkdir(parents=True, exist_ok=True)
                        pf = turn_dir / "prompt.txt"
                        pf.write_text(prompt_text, encoding="utf-8")
                        payload_text = (
                            f"Read {pf} using view_file and output ONLY the exact Freefall command lines "
                            "(no markdown fences, no commentary)."
                        )
                    else:
                        payload_text = prompt_text

                    assert sess.proc is not None and sess.proc.stdin is not None and sess.proc.stdout is not None
                    msg_line = (
                        json.dumps({"event": "user", "message": {"role": "user", "content": payload_text}}) + "\n"
                    )
                    sess.proc.stdin.write(msg_line.encode("utf-8"))
                    submitted = asyncio.get_running_loop().time()
                    total_deadline = submitted + _TOTAL_TURN_S
                    response_deadline = submitted + _FIRST_RESPONSE_S
                    try:
                        async with asyncio.timeout_at(response_deadline):
                            await sess.proc.stdin.drain()
                    except TimeoutError as exc:
                        raise ProviderError("Antigravity timed out accepting the request over NDJSON") from exc

                    emitted_any = False
                    final_response = ""
                    final_error = ""

                    while True:
                        deadline = min(total_deadline, response_deadline)
                        try:
                            async with asyncio.timeout_at(deadline):
                                raw = await sess.proc.stdout.readline()
                        except TimeoutError as exc:
                            if total_deadline <= response_deadline:
                                message = "Antigravity total response timed out"
                            elif emitted_any:
                                message = "Antigravity response streaming stalled"
                            else:
                                message = "Antigravity first response timed out"
                            raise ProviderError(message) from exc
                        except ValueError as exc:
                            raise ProviderError("Antigravity NDJSON response exceeded the supported line size") from exc
                        if not raw:
                            final_error = "agy persistent session closed unexpectedly"
                            break
                        line = raw.decode("utf-8", errors="replace").strip()
                        if not line:
                            continue
                        try:
                            event = json.loads(line)
                        except json.JSONDecodeError:
                            continue

                        if not isinstance(event, dict):
                            continue
                        kind = event.get("event")
                        if kind == "step_update":
                            su = event.get("step_update") or {}
                            if isinstance(su, dict) and su.get("step_type") == "agent_response":
                                delta = su.get("text_delta") or ""
                                if isinstance(delta, str) and delta:
                                    if not emitted_any:
                                        self.timing.mark_token()
                                    emitted_any = True
                                    response_deadline = asyncio.get_running_loop().time() + _STREAM_IDLE_S
                                    yield delta
                        elif kind == "result":
                            res = event.get("result") or {}
                            if not isinstance(res, dict):
                                raise ProviderError("Antigravity returned an invalid NDJSON result")
                            status = str(res.get("status") or "").upper()
                            final_response = str(res.get("response") or "")
                            usage = res.get("usage") or {}
                            if not isinstance(usage, dict):
                                usage = {}
                            if isinstance(usage.get("input_tokens"), int):
                                self.timing.input_tokens = usage["input_tokens"]
                            if isinstance(usage.get("output_tokens"), int):
                                self.timing.output_tokens = usage["output_tokens"]
                            if isinstance(usage.get("cache_read_tokens"), int):
                                self.last_cache_read_tokens = usage["cache_read_tokens"]
                            self.timing.mark_done()
                            if status and status != "SUCCESS":
                                final_error = str(res.get("error") or f"agy returned status {status}")
                            completed = not final_error
                            break

                    if final_error:
                        raise ProviderError(f"agy CLI error: {final_error}")

                    sess.turns += 1
                    if first_turn:
                        sess.last_system_prompt = sys_prompt
                    if not emitted_any and final_response:
                        self.timing.mark_token()
                        yield final_response
                finally:
                    if not completed:
                        # Finish cleanup while still holding the turn lock.
                        await sess.reset()
        finally:
            shutil.rmtree(turn_dir, ignore_errors=True)


def create(model: str, config: Config) -> AgyProvider:
    return AgyProvider(model=model, config=config)
