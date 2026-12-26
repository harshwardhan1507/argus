"""Pre-first-token cross-provider failover wrapper (e.g. NVIDIA NIM -> Groq)."""

from __future__ import annotations

import asyncio
import time
from typing import AsyncIterator, Sequence

import httpx

from .base import BLIP_STATUS, Frame, Message, Provider, ProviderError, StreamTiming, ToolSpec, _status

DEFAULT_COOLDOWN_S = 15.0
MIN_COOLDOWN_S = 1.0
MAX_COOLDOWN_S = 60.0


def _is_failover_error(exc: BaseException) -> tuple[bool, int | None, float | None]:
    """Return `(should_failover, http_status, retry_after_s)`."""
    if isinstance(exc, (TimeoutError, httpx.TimeoutException, httpx.ConnectError)):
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
    - Enforces `ttft_timeout_s` waiting for the first content token, resetting the
      deadline whenever the underlying stream reports liveness (`delta.reasoning_content`).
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
        self._clock = clock
        self._cooldown_until: float = 0.0
        self.timing = StreamTiming()
        self.last_used_fallback: bool = False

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

    async def _stream_with_ttft(
        self,
        provider: Provider,
        messages: list[Message],
        *,
        images: Sequence[Frame],
        tools: Sequence[ToolSpec],
        max_tokens: int,
    ) -> AsyncIterator[str]:
        gen = provider.stream(messages, images=images, tools=tools, max_tokens=max_tokens).__aiter__()
        emitted_any = False
        last_liveness = getattr(provider, "last_liveness", 0.0)
        while True:
            if not emitted_any:
                deadline = self._clock() + self.ttft_timeout_s
                next_task = asyncio.create_task(gen.__anext__())
                try:
                    while True:
                        remaining = deadline - self._clock()
                        if remaining <= 0:
                            next_task.cancel()
                            raise TimeoutError(f"{provider.name} exceeded TTFT timeout ({self.ttft_timeout_s:.1f}s)")
                        slice_s = min(remaining, 0.05)
                        done, _ = await asyncio.wait({next_task}, timeout=slice_s)
                        if done:
                            try:
                                chunk = next_task.result()
                            except StopAsyncIteration:
                                return
                            break
                        cur_liveness = getattr(provider, "last_liveness", 0.0)
                        if cur_liveness > last_liveness:
                            # `delta.reasoning_content` arrived: reset TTFT liveness window
                            # without cancelling the in-flight generator call.
                            last_liveness = cur_liveness
                            deadline = self._clock() + self.ttft_timeout_s
                except BaseException:
                    if not next_task.done():
                        next_task.cancel()
                    raise
                if chunk:
                    emitted_any = True
                yield chunk
            else:
                try:
                    chunk = await gen.__anext__()
                except StopAsyncIteration:
                    return
                yield chunk

    async def stream(
        self,
        messages: list[Message],
        *,
        images: Sequence[Frame] = (),
        tools: Sequence[ToolSpec] = (),
        max_tokens: int = 800,
    ) -> AsyncIterator[str]:
        self.last_used_fallback = False

        if self._in_cooldown() and self._can_fallback_for(images):
            self.last_used_fallback = True
            async for chunk in self.fallback.stream(messages, images=images, tools=tools, max_tokens=max_tokens):
                yield chunk
            self.timing = getattr(self.fallback, "timing", StreamTiming())
            return

        emitted_any = False
        try:
            async for chunk in self._stream_with_ttft(
                self.primary, messages, images=images, tools=tools, max_tokens=max_tokens
            ):
                if chunk:
                    emitted_any = True
                yield chunk
            self.timing = getattr(self.primary, "timing", StreamTiming())
        except Exception as exc:
            should_failover, status, retry_after = _is_failover_error(exc)
            if emitted_any or not should_failover or not self._can_fallback_for(images):
                raise
            if status == 429:
                self._set_cooldown(retry_after)
            self.last_used_fallback = True
            async for chunk in self.fallback.stream(messages, images=images, tools=tools, max_tokens=max_tokens):
                yield chunk
            self.timing = getattr(self.fallback, "timing", StreamTiming())
