import asyncio
import sys

import pytest

from freefall.providers import agy
from freefall.providers.base import Message, ProviderError


@pytest.mark.parametrize(
    "replies,expected",
    [
        ([], "first response timed out"),
        (
            [b'{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"say hi"}}\n'],
            "response streaming stalled",
        ),
    ],
)
def test_provider_response_timeout_resets_session(tmp_path, monkeypatch, replies, expected):
    async def run():
        provider = agy.AgyProvider()
        provider._scratch = tmp_path
        session = provider._session()

        class Pipe:
            def write(self, data):
                assert b'"event": "user"' in data

            async def drain(self):
                pass

            async def readline(self):
                if replies:
                    return replies.pop(0)
                await asyncio.Event().wait()

        class Process:
            stdin = stdout = Pipe()
            returncode = None

            def kill(self):
                self.returncode = -1

            async def communicate(self):
                return b"", b""

        session.proc = proc = Process()
        with pytest.raises(ProviderError, match=expected):
            async for _ in provider.stream([Message("user", "Hello")]):
                pass
        assert session.proc is None
        assert proc.returncode == -1
        await provider.aclose()

    monkeypatch.setenv("FREEFALL_AGY_BIN", sys.executable)
    monkeypatch.setattr(agy, "_FIRST_RESPONSE_S", 0.02)
    monkeypatch.setattr(agy, "_STREAM_IDLE_S", 0.02)
    asyncio.run(run())
