"""The desktop's text-only wire protocol must never carry a screen or a partial reply."""

import asyncio

import httpx
import pytest

from freefall import fast_qa
from freefall.providers import _http
from freefall.providers.base import ProviderError, StreamTiming

MODEL = "nvidia:nvidia/nemotron-3.5-super-vl-120b-a12b"


def events(monkeypatch, chunks=(), error=None, truncated=False, question="what is the capital of India"):
    class Route:
        name = MODEL
        timing = StreamTiming()

        async def stream(self, messages, *, images, tools, max_tokens):
            assert messages[-1].content == question
            assert not images and not tools and max_tokens <= 200
            for text in chunks:
                yield text
            self.timing.truncated = truncated
            if error:
                raise error

    monkeypatch.setattr(fast_qa, "get_provider", lambda _: Route())
    received = []
    asyncio.run(fast_qa.answer(MODEL, question, received.append))
    return received


def test_one_first_token_and_one_complete_answer(monkeypatch):
    assert events(monkeypatch, (" ", "New", " Delhi")) == [{"first": True}, {"answer": "New Delhi"}]


@pytest.mark.parametrize(("status", "retry"), [(429, True), (503, True), (401, False), (403, False)])
def test_pre_content_error_excludes_details(monkeypatch, status, retry):
    got = events(monkeypatch, error=ProviderError("PRIVATE_DETAIL", status=status))
    assert got == [{"error": "provider", "status": status, "retry": retry}]


def test_partial_error_and_truncation_never_return_an_answer_or_retry(monkeypatch):
    got = events(monkeypatch, ("partial",), ProviderError("PRIVATE_DETAIL", status=503))
    assert got == [{"first": True}, {"error": "provider", "status": 503, "retry": False}]
    assert events(monkeypatch, ("cut",), truncated=True) == [{"first": True}, {"error": "truncated"}]


def test_never_start_a_provider_for_an_empty_or_oversize_question(monkeypatch):
    for question in ("", " \n", "x" * 201):
        assert events(monkeypatch, question=question) == [{"error": "invalid"}]


@pytest.mark.parametrize("vendor", ["nvidia", "groq"])
def test_connection_close_after_content_never_completes_an_answer(monkeypatch, vendor):
    async def run():
        def respond(request):
            data = b'data: {"choices":[{"delta":{"content":"partial"}}]}\n\n'
            return httpx.Response(200, content=data)

        async with httpx.AsyncClient(transport=httpx.MockTransport(respond)) as client:
            monkeypatch.setenv(vendor.upper() + "_API_KEY", "test-key")
            monkeypatch.setattr(_http, "client", lambda _: client)
            received = []
            await fast_qa.answer(f"{vendor}:example", "test", received.append)
            assert received == [{"first": True}, {"error": "provider", "status": 503, "retry": False}]

    asyncio.run(run())
