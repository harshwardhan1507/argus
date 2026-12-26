"""Tests for NVIDIA NIM + Groq config, vision guards, and FallbackProvider."""

from __future__ import annotations

import asyncio
from typing import AsyncIterator, Sequence

import pytest

from freefall.config import DEFAULT_BASE_URLS, DEFAULT_KEY_ENVS, Config
from freefall.providers import VENDORS, get_provider
from freefall.providers.base import Frame, Message, ProviderError, StreamTiming
from freefall.providers.fallback import FallbackProvider
from freefall.providers.openai_compatible import TEXT_ONLY_MODELS, OpenAICompatibleProvider


class _StubProvider:
    def __init__(
        self,
        name: str,
        *,
        chunks: Sequence[str] = (),
        error: Exception | None = None,
        fail_after: int | None = None,
        delay_before_first: float = 0.0,
        liveness_pings: int = 0,
        liveness_interval: float = 0.04,
        supports_images: bool = True,
    ):
        self.name = name
        self.vendor = name.split(":", 1)[0]
        self.model = name.split(":", 1)[1] if ":" in name else name
        self.chunks = list(chunks)
        self.error = error
        self.fail_after = fail_after
        self.delay_before_first = delay_before_first
        self.liveness_pings = liveness_pings
        self.liveness_interval = liveness_interval
        self.supports_images = supports_images
        self.supports_audio_in = False
        self.coordinate_space = None
        self.timing = StreamTiming()
        self.last_liveness = 0.0
        self.calls = 0

    async def stream(
        self,
        messages: list[Message],
        *,
        images: Sequence[Frame] = (),
        tools: Sequence = (),
        max_tokens: int = 800,
    ) -> AsyncIterator[str]:
        self.calls += 1
        if self.liveness_pings > 0:
            loop = asyncio.get_running_loop()
            for _ in range(self.liveness_pings):
                await asyncio.sleep(self.liveness_interval)
                self.last_liveness = loop.time()
        elif self.delay_before_first > 0:
            await asyncio.sleep(self.delay_before_first)

        if self.error is not None and self.fail_after is None:
            raise self.error

        for i, chunk in enumerate(self.chunks):
            yield chunk
            if self.error is not None and self.fail_after is not None and i + 1 == self.fail_after:
                raise self.error


async def _collect(provider, *, images: Sequence[Frame] = ()) -> str:
    parts: list[str] = []
    async for chunk in provider.stream([Message("user", "hi")], images=images):
        parts.append(chunk)
    return "".join(parts)


def _dummy_frame() -> Frame:
    return Frame(jpeg=b"\xff\xd8\xff\xd9", width=1, height=1, t=0.0)


def test_groq_config_and_vendor_registration():
    assert DEFAULT_KEY_ENVS["groq"] == ["GROQ_API_KEY"]
    assert DEFAULT_BASE_URLS["groq"] == "https://api.groq.com/openai/v1"
    assert VENDORS["groq"] == "openai_compatible"
    cfg = Config()
    assert cfg.ttft_timeout_s == 7.0
    assert cfg.fallback_provider == ""


def test_text_only_models_disable_images():
    for model in ("openai/gpt-oss-20b", "nvidia/nemotron-3.5-bolt-e4b"):
        assert model in TEXT_ONLY_MODELS
        p = OpenAICompatibleProvider(model, "k", "https://example.com/v1", vendor="groq")
        assert p.supports_images is False

    for vision_model in ("nvidia/nemotron-3.5-super-vl-120b-a12b", "qwen/qwen3.8-27b"):
        assert vision_model not in TEXT_ONLY_MODELS
        vp = OpenAICompatibleProvider(vision_model, "k", "https://example.com/v1", vendor="groq")
        assert vp.supports_images is True


def test_get_provider_wraps_with_fallback_when_configured():
    cfg = Config(fallback_provider="groq:openai/gpt-oss-20b", ttft_timeout_s=7.0)
    p = get_provider("nvidia:nvidia/nemotron-3.5-bolt-e4b", cfg)
    assert isinstance(p, FallbackProvider)
    assert p.primary.name == "nvidia:nvidia/nemotron-3.5-bolt-e4b"
    assert p.fallback.name == "groq:openai/gpt-oss-20b"
    assert p.fallback.supports_images is False


def test_429_fails_over_and_triggers_cooldown():
    async def run():
        now = [100.0]
        primary = _StubProvider(
            "nvidia:nvidia/nemotron-3.5-bolt-e4b",
            error=ProviderError("HTTP 429 rate limited", status=429, retry_after=10.0),
        )
        fallback = _StubProvider("groq:openai/gpt-oss-20b", chunks=["from-groq"])
        fp = FallbackProvider(primary, fallback, ttft_timeout_s=0.2, clock=lambda: now[0])

        assert await _collect(fp) == "from-groq"
        assert fp.last_used_fallback is True
        assert primary.calls == 1
        assert fallback.calls == 1

        # During cooldown, primary is bypassed directly.
        now[0] += 5.0
        assert await _collect(fp) == "from-groq"
        assert fp.last_used_fallback is True
        assert primary.calls == 1
        assert fallback.calls == 2

        # After cooldown expires, primary is tried again.
        now[0] += 10.0
        primary.error = None
        primary.chunks = ["from-nvidia"]
        assert await _collect(fp) == "from-nvidia"
        assert fp.last_used_fallback is False
        assert primary.calls == 2

    asyncio.run(run())


def test_reasoning_pings_cannot_extend_the_hard_ttft(monkeypatch):
    import freefall.providers.fallback as limits

    monkeypatch.setattr(limits, "HARD_TTFT_S", 0.15)
    primary = _StubProvider("nvidia:one", chunks=["late"], liveness_pings=25, liveness_interval=0.02)
    fallback = _StubProvider("groq:two", chunks=["complete"])
    provider = FallbackProvider(primary, fallback, ttft_timeout_s=0.1)
    assert asyncio.run(_collect(provider)) == "complete"
    assert primary.calls == fallback.calls == 1


@pytest.mark.parametrize("empty", [(), (" ", "\t")])
def test_empty_or_whitespace_is_not_a_first_token(empty):
    primary = _StubProvider("nvidia:one", chunks=empty)
    fallback = _StubProvider("groq:two", chunks=["New", " Delhi"])
    assert asyncio.run(_collect(FallbackProvider(primary, fallback))) == "New Delhi"


def test_both_fallback_and_cooldown_reads_are_bounded():
    primary = _StubProvider("nvidia:one", error=ProviderError("busy", status=429))
    fallback = _StubProvider("groq:two", delay_before_first=2, chunks=["too late"])
    provider = FallbackProvider(primary, fallback, ttft_timeout_s=0.07)
    for _ in range(2):
        with pytest.raises(TimeoutError, match="TTFT"):
            asyncio.run(_collect(provider))
    assert primary.calls == 1
    assert fallback.calls == 2


def test_total_timeout_does_not_restart_after_the_first_token():
    class Stall(_StubProvider):
        async def stream(self, *_args, **_kwargs):
            try:
                yield "first"
                await asyncio.sleep(2)
            finally:
                self.closed = True

    primary = Stall("nvidia:one")
    fallback = _StubProvider("groq:two", chunks=["spliced"])
    provider = FallbackProvider(primary, fallback, total_timeout_s=0.08)
    with pytest.raises(TimeoutError, match="total"):
        asyncio.run(_collect(provider))
    assert primary.closed and fallback.calls == 0


def test_cancellation_closes_the_stream_without_trying_the_next_route():
    async def run():
        started = asyncio.Event()
        closed = asyncio.Event()

        class Waiting(_StubProvider):
            async def stream(self, *_args, **_kwargs):
                try:
                    started.set()
                    await asyncio.sleep(2)
                    yield "late"
                finally:
                    closed.set()

        fallback = _StubProvider("groq:two", chunks=["unexpected"])
        request = asyncio.create_task(_collect(FallbackProvider(Waiting("nvidia:one"), fallback)))
        await started.wait()
        request.cancel()
        with pytest.raises(asyncio.CancelledError):
            await request
        assert closed.is_set() and fallback.calls == 0

    asyncio.run(run())


def test_503_fails_over_to_fallback():
    async def run():
        primary = _StubProvider(
            "nvidia:nvidia/nemotron-3.5-bolt-e4b",
            error=ProviderError("HTTP 503 unavailable", status=503),
        )
        fallback = _StubProvider("groq:openai/gpt-oss-20b", chunks=["ok"])
        fp = FallbackProvider(primary, fallback, ttft_timeout_s=0.2)

        assert await _collect(fp) == "ok"
        assert fp.last_used_fallback is True

    asyncio.run(run())


def test_progress_reports_only_route_and_first_content_once():
    async def run():
        stages = []

        async def progress(stage):
            stages.append(stage)

        primary = _StubProvider("nvidia:one", error=ProviderError("busy", status=503))
        fallback = _StubProvider("groq:two", chunks=[" ", "New", " Delhi"])
        route = FallbackProvider(primary, fallback)
        route.on_progress = progress
        assert await _collect(route) == "New Delhi"
        assert stages == ["provider_wait", "provider_fallback", "provider_first"]

    asyncio.run(run())


def test_ttft_timeout_fails_over():
    async def run():
        primary = _StubProvider(
            "nvidia:nvidia/nemotron-3.5-bolt-e4b",
            chunks=["late"],
            delay_before_first=0.6,
        )
        fallback = _StubProvider("groq:openai/gpt-oss-20b", chunks=["fast-fallback"])
        fp = FallbackProvider(primary, fallback, ttft_timeout_s=0.12)

        assert await _collect(fp) == "fast-fallback"
        assert fp.last_used_fallback is True

    asyncio.run(run())


def test_reasoning_content_liveness_prevents_false_failover():
    async def run():
        primary = _StubProvider(
            "nvidia:nvidia/nemotron-3.5-super-vl-120b-a12b",
            chunks=["answer"],
            liveness_pings=4,
            liveness_interval=0.05,
        )
        fallback = _StubProvider("groq:openai/gpt-oss-20b", chunks=["wrong-fallback"])
        fp = FallbackProvider(primary, fallback, ttft_timeout_s=0.12)

        # Total wait is ~0.20s (> 0.12s TTFT), kept alive by reasoning_content pings.
        assert await _collect(fp) == "answer"
        assert fp.last_used_fallback is False
        assert fallback.calls == 0

    asyncio.run(run())


def test_mid_stream_error_does_not_splice_fallback():
    async def run():
        primary = _StubProvider(
            "nvidia:nvidia/nemotron-3.5-bolt-e4b",
            chunks=["part1", "part2"],
            error=ProviderError("HTTP 503 dropped mid-stream", status=503),
            fail_after=1,
        )
        fallback = _StubProvider("groq:openai/gpt-oss-20b", chunks=["spliced"])
        fp = FallbackProvider(primary, fallback, ttft_timeout_s=0.2)

        got: list[str] = []
        with pytest.raises(ProviderError, match="mid-stream"):
            async for chunk in fp.stream([Message("user", "hi")]):
                got.append(chunk)

        assert got == ["part1"]
        assert fallback.calls == 0
        assert fp.last_used_fallback is False

    asyncio.run(run())


def test_vision_turn_never_silently_fails_over_to_text_only_fallback():
    async def run():
        primary = _StubProvider(
            "nvidia:nvidia/nemotron-3.5-super-vl-120b-a12b",
            error=ProviderError("HTTP 503 unavailable", status=503),
            supports_images=True,
        )
        fallback = _StubProvider(
            "groq:openai/gpt-oss-20b",
            chunks=["should-not-run"],
            supports_images=False,
        )
        fp = FallbackProvider(primary, fallback, ttft_timeout_s=0.2)

        with pytest.raises(ProviderError, match="503"):
            await _collect(fp, images=[_dummy_frame()])
        assert fallback.calls == 0

    asyncio.run(run())
