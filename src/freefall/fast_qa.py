"""One text-only attempt for the Windows app. No screen, tools or microphone."""

from __future__ import annotations

import asyncio
import json
import sys
from collections.abc import Callable
from contextlib import aclosing

from .providers import get_provider
from .providers.fallback import TOTAL_TIMEOUT_S, bounded_stream, is_failover_error
from .providers.openai_compatible import OpenAICompatibleProvider
from .types import Message


async def answer(spec: str, question: str, emit: Callable[[dict], None]) -> None:
    """Rust owns retry selection. Never emit a second provider's partial answer."""
    if not question.strip() or len(question) > 200:
        emit({"error": "invalid"})
        return
    deadline = asyncio.get_running_loop().time() + TOTAL_TIMEOUT_S
    parts: list[str] = []
    try:
        provider = get_provider(spec)
        if isinstance(provider, OpenAICompatibleProvider):
            provider.concise_voice_answer = True
        messages = [
            Message(
                "system",
                "Give a direct answer for spoken playback. Use just the answer, no preamble. "
                "For a name, place, date or number, return only that name, place, date or number. "
                "Otherwise use one short sentence. No markdown.",
            ),
            Message("user", question),
        ]
        source = provider.stream(messages, images=(), tools=(), max_tokens=200)
        async with aclosing(bounded_stream(source, deadline=deadline, provider=provider)) as stream:
            async for chunk in stream:
                if not parts:
                    emit({"first": True})
                parts.append(chunk)
        if provider.timing.truncated:
            emit({"error": "truncated"})
            return
        emit({"answer": "".join(parts).strip()})
    except Exception as exc:
        retry, status, _ = is_failover_error(exc)
        # No exception detail, model output or credentials in error messages.
        emit(
            {
                "error": "timeout" if isinstance(exc, TimeoutError) else "provider",
                "status": status,
                "retry": retry and not parts,
            }
        )


def main() -> None:
    request = json.loads(sys.stdin.buffer.readline(4096))
    asyncio.run(answer(request["model"], request["question"], lambda e: print(json.dumps(e), flush=True)))


if __name__ == "__main__":
    main()
