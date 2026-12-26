"""Pre-first-token cross-provider failover wrapper (e.g. NVIDIA NIM -> Groq)."""

from __future__ import annotations

import asyncio
import time
from collections.abc import Awaitable, Callable
from contextlib import aclosing, suppress
from typing import AsyncIterator, Sequence

import httpx

from .base import BLIP_STATUS, Frame, Message, Provider, ProviderError, StreamTiming, ToolSpec, _status

HARD_TTFT_S = 7.0
TOTAL_TIMEOUT_S = 25.0
DEFAULT_COOLDOWN_S = 15.0
MIN_COOLDOWN_S = 1.0
MAX_COOLDOWN_S = 60.0
Progress = Callable[[str], Awaitable[None]]


async def bounded_stream(
    source: AsyncIterator[str],
    *,
    deadline: float,
    provider: Provider,
    ttft_timeout_s: float = HARD_TTFT_S,
    progress: Progress | None = None,
    attempt: str = "provider_wait",
) -> AsyncIterator[str]:
    """Bound each read, never the caller's task while a chunk is yielded.

    Reasoning heartbeats may renew a shorter inactivity threshold. They cannot
    move the absolute deadline for the first content token or for the turn.
    """
    loop = asyncio.get_running_loop()
    if progress:
        await progress(attempt)
    first_by = loop.time() + HARD_TTFT_S
    idle_by = loop.time() + ttft_timeout_s
    last_ping = getattr(provider, "last_liveness", 0.0)
    emitted = False
    async with aclosing(source):
        while True:
            pending = asyncio.ensure_future(anext(source))
            try:
                while True:
                    limit = deadline if emitted else min(deadline, first_by, idle_by)
                    remaining = limit - loop.time()
                    if remaining <= 0:
                        stage = "total" if limit == deadline else "TTFT"
                        raise TimeoutError(f"{provider.name} exceeded {stage} timeout")
                    wait = remaining if emitted or idle_by >= first_by else min(remaining, 0.05)
                    done, _ = await asyncio.wait({pending}, timeout=wait)
                    if done:
                        chunk = pending.result()
                        break
                    ping = getattr(provider, "last_liveness", 0.0)
                    if not emitted and ping > last_ping:
                        last_ping = ping
                        idle_by = loop.time() + ttft_timeout_s
            except StopAsyncIteration:
                if not emitted:
                    raise ProviderError("No content returned by provider", status=503) from None
                return
            finally:
                if not pending.done():
                    pending.cancel()
                # Observe the task even if cancellation raced its completion.
                # Preserve the original timeout, exception or cancellation.
                with suppress(asyncio.CancelledError, Exception):
                    await pending
            if not emitted and not chunk.strip():
                continue
            if not emitted and progress:
                await progress("provider_first")
            emitted = True
            yield chunk


def is_failover_error(exc: BaseException) -> tuple[bool, int | None, float | None]:
    """Return `(should_failover, http_status, retry_after_s)`."""
    if isinstance(
        exc, (TimeoutError, httpx.TimeoutException, httpx.ConnectError, httpx.ReadError, httpx.RemoteProtocolError)
    ):
        return True, None, None
    status = _status(exc)
    if status in BLIP_STATUS:
        retry_after = getattr(exc, "retry_after", None) if isinstance(exc, ProviderError) else None
        return True, status, retry_after
    return False, status, None


class FallbackProvider:
    """Wrap a primary provider with safe pre-first-token failover to a fallback.

    Rules:
    - Never switches providers mid-stream once the first content token is yielded.
    - Enforces bounded TTFT for both routes and one total budget.
    - Honors an in-memory 429 cooldown so a rate-limited primary is bypassed briefly.
    - Never silently forwards `images` to a text-only fallback (`supports_images=False`).
    """

    def __init__(
        self,
        primary: Provider,
        fallback: Provider,
        *,
        ttft_timeout_s: float = 7.0,
        clock=time.monotonic,
        total_timeout_s: float = TOTAL_TIMEOUT_S,
    ):
        self.primary = primary
        self.fallback = fallback
        self.name = primary.name
        self.vendor = getattr(primary, "vendor", "")
        self.model = getattr(primary, "model", "")
        self.supports_images = bool(getattr(primary, "supports_images", True))
        self.supports_audio_in = bool(getattr(primary, "supports_audio_in", False))
        self.coordinate_space = getattr(primary, "coordinate_space", None)
        self.ttft_timeout_s = max(0.05, float(ttft_timeout_s))
        self.total_timeout_s = min(TOTAL_TIMEOUT_S, max(0.05, total_timeout_s))
        self._clock = clock
        self._cooldown_until: float = 0.0
        self.timing = StreamTiming()
        self.last_used_fallback: bool = False
        self.on_progress: Progress | None = None

    def _in_cooldown(self) -> bool:
        return self._clock() < self._cooldown_until

    def _set_cooldown(self, retry_after: float | None) -> None:
        wait = retry_after if retry_after is not None else DEFAULT_COOLDOWN_S
        wait = max(MIN_COOLDOWN_S, min(MAX_COOLDOWN_S, float(wait)))
        self._cooldown_until = self._clock() + wait

    def _can_fallback_for(self, images: Sequence[Frame]) -> bool:
        if images and not getattr(self.fallback, "supports_images", True):
            return False
        return True

    async def stream(
        self,
        messages: list[Message],
        *,
        images: Sequence[Frame] = (),
        tools: Sequence[ToolSpec] = (),
        max_tokens: int = 800,
    ) -> AsyncIterator[str]:
        self.last_used_fallback = False

        loop = asyncio.get_running_loop()
        deadline = loop.time() + self.total_timeout_s
        can_switch = self._can_fallback_for(images)
        routes = [self.fallback] if can_switch and self._in_cooldown() else [self.primary]
        if can_switch and routes[0] is self.primary:
            routes.append(self.fallback)
        for route in routes:
            self.last_used_fallback = route is self.fallback
            emitted = False
            source = route.stream(messages, images=images, tools=tools, max_tokens=max_tokens)
            try:
                async with aclosing(
                    bounded_stream(
                        source,
                        deadline=deadline,
                        provider=route,
                        ttft_timeout_s=self.ttft_timeout_s,
                        progress=self.on_progress,
                        attempt="provider_fallback" if route is self.fallback else "provider_wait",
                    )
                ) as stream:
                    async for chunk in stream:
                        emitted = True
                        yield chunk
                return
            except Exception as exc:
                retry, status, retry_after = is_failover_error(exc)
                if emitted or not retry or not can_switch or self.last_used_fallback or loop.time() >= deadline:
                    raise
                if status == 429:
                    self._set_cooldown(retry_after)
            finally:
                self.timing = getattr(route, "timing", StreamTiming())
