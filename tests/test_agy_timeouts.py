import asyncio
import json
import sys

import pytest

from freefall.providers import agy
from freefall.providers.base import Message, ProviderError


def wire(kind, **body):
    return (json.dumps({"event": kind, kind: body}) + "\n").encode("utf-8")


class FakeProcess:
    def __init__(self, replies):
        self.replies = list(replies)
        self.stdin = self.stdout = self
        self.returncode = None
        self.waiting = asyncio.Event()
        self.stopped = asyncio.Event()
        self.prompts = []

    def write(self, data):
        assert b'"event": "user"' in data
        self.prompts.append(json.loads(data)["message"]["content"])

    async def drain(self):
        pass

    async def readline(self):
        if self.replies:
            return self.replies.pop(0)
        self.waiting.set()
        await asyncio.Event().wait()

    def kill(self):
        self.returncode = -1

    async def communicate(self):
        if self.returncode is None:
            self.returncode = 0
        self.stopped.set()
        return b"", b""


@pytest.fixture
def provider(tmp_path, monkeypatch):
    monkeypatch.setenv("FREEFALL_AGY_BIN", sys.executable)
    value = agy.AgyProvider("gemini-helium-medium")
    value._scratch = tmp_path / "agy"
    return value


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
def test_provider_response_timeout_resets_session(provider, monkeypatch, replies, expected):
    async def run():
        session = provider._session()
        session.proc = proc = FakeProcess(replies)
        with pytest.raises(ProviderError, match=expected):
            async for _ in provider.stream([Message("user", "Hello")]):
                pytest.fail("An incomplete plan must not escape the provider")
        assert session.proc is None
        assert proc.returncode == -1
        await provider.aclose()

    monkeypatch.setattr(agy, "_FIRST_RESPONSE_S", 0.02)
    monkeypatch.setattr(agy, "_STREAM_IDLE_S", 0.02)
    asyncio.run(run())


@pytest.mark.parametrize(
    "plan",
    [
        {"lines": ['say "ok"', "open https://example.org\npress enter"]},
        {"lines": ["press #9 bogus"]},
        {"lines": ['say "ok"'], "extra": True},
        {"lines": ["run shell"]},
    ],
)
def test_invalid_final_plan_never_yields_partial_actions(provider, plan):
    async def run():
        session = provider._session()
        session.proc = proc = FakeProcess(
            [
                wire("step_update", step_type="agent_response", text_delta='say "ignored"\n'),
                wire("result", status="SUCCESS", response=json.dumps(plan)),
            ]
        )
        with pytest.raises(ProviderError, match="Antigravity"):
            async for _ in provider.stream([Message("user", "Hello")]):
                pytest.fail("An invalid plan must not escape the provider")
        assert session.proc is None
        assert proc.returncode == -1

    asyncio.run(run())


def test_warm_turn_uses_only_validated_final_lines_and_reaps_on_idle(provider, monkeypatch):
    launches = []
    children = []
    output = json.dumps({"lines": ["press #2", 'type #4 "hello"', 'say "Finished"']})

    async def spawn(*args, **kwargs):
        launches.append((args, kwargs))
        result = wire("result", status="SUCCESS", response=output)
        proc = FakeProcess(
            [
                wire("init"),
                wire("step_update", step_type="agent_response", text_delta='say "ignored"\n'),
                result,
                result,
            ]
        )
        children.append(proc)
        return proc

    async def run():
        await provider.warmup()
        session = provider._session()
        first = session.proc
        for _ in range(2):
            reply = [chunk async for chunk in provider.stream([Message("user", "Run the test")])]
            assert reply == ['press #2\ntype #4 "hello"\nsay "Finished"\n']
            assert session.proc is first
        assert len(children) == 1
        args, kwargs = launches[0]
        assert args[args.index("--model") + 1] == "gemini-helium-medium"
        assert json.loads(args[args.index("--json-schema") + 1])["required"] == ["lines"]
        settings = json.loads(args[args.index("--settings") + 1])
        assert settings["toolPermission"] == "strict"
        assert "command(*)" in settings["permissions"]["deny"]
        assert kwargs["cwd"] == session.scratch_dir
        async with asyncio.timeout(1):
            await first.stopped.wait()
        assert session.proc is None
        assert first.returncode == 0
        await provider.warmup()
        assert len(children) == 2
        await provider.aclose()

    monkeypatch.setattr(agy, "_KEEP_ALIVE_S", 0.02)
    monkeypatch.setattr(agy.asyncio, "create_subprocess_exec", spawn)
    asyncio.run(run())


def test_cancelling_turn_kills_child_without_waiting_indefinitely(provider, monkeypatch):
    async def run():
        session = provider._session()

        class UnresponsiveProcess(FakeProcess):
            async def communicate(self):
                await asyncio.Event().wait()

        session.proc = proc = UnresponsiveProcess([])

        async def consume():
            async for _ in provider.stream([Message("user", "Hello")]):
                pytest.fail("A cancelled plan must not escape the provider")

        task = asyncio.create_task(consume())
        await asyncio.wait_for(proc.waiting.wait(), 1)
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            async with asyncio.timeout(1):
                await task
        assert session.proc is None
        assert proc.returncode == -1

    monkeypatch.setattr(agy, "_CLOSE_S", 0.02)
    asyncio.run(run())
