"""Local speech worker for the Windows desktop app. PCM is read only on stdin."""

import asyncio
import json
import sys

from . import local_speech
from .utterance import clean_transcript, heard_speech, is_stop
from .windows_speech import WindowsSpeech

RATE = 24_000
MAX_BYTES = RATE * 2 * 45


def emit(event, **fields):
    print(json.dumps({"event": event, **fields}), flush=True)


def candidates(requested):
    installed = local_speech.downloaded()
    if requested in ("", "windows-speech:auto"):
        requested = installed or "windows-speech:en-US"
    fallback = installed if installed and installed != requested else "windows-speech:en-US"
    return list(dict.fromkeys((requested, fallback)))


async def recognize(requested, pcm):
    from ..config import Config
    from .stt import make_stt

    failures = []
    for spec in candidates(requested):
        try:
            if spec.startswith("windows-speech:"):
                engine = WindowsSpeech(spec.split(":", 1)[1])
            elif local_speech.is_local(spec):
                if issue := local_speech.problem(spec):
                    if not local_speech.runtime_available():
                        issue = "Install Freefall with the local-stt extra on Python 3.12 or 3.13."
                    raise RuntimeError(issue)
                engine = make_stt(spec, Config(stt=spec))
            else:
                raise RuntimeError("The desktop speech worker supports installed offline recognizers")
            emit("recognition_started", provider=spec)
            if pcm is None:
                if isinstance(engine, WindowsSpeech):
                    await engine.probe()
                else:
                    async with asyncio.timeout(25):
                        await engine.warm()
                emit("recognition_ready", provider=spec)
            else:
                try:
                    async with asyncio.timeout(48 if isinstance(engine, WindowsSpeech) else 25):
                        text = clean_transcript(await engine.transcribe(pcm, RATE))
                except TimeoutError as exc:
                    raise RuntimeError("Speech transcription timed out") from exc
                emit("recognition_ready", provider=spec)
                if not text:
                    raise RuntimeError(
                        getattr(engine, "no_match_detail", "") or "Speech recognizer returned no words"
                    )
                emit("transcript", text=text, stop=is_stop(text))
            return
        except RuntimeError as exc:
            failures.append(f"{spec}: {exc}")
        except TimeoutError:
            failures.append(f"{spec}: speech initialization timed out")
        except Exception as exc:
            failures.append(f"{spec}: speech engine failed ({type(exc).__name__})")
        emit("recognition_failed", provider=spec, message=failures[-1])
    emit("error", message="; ".join(failures))


def main():
    spec, action, provider = sys.argv[1:]
    if action == "ai":
        asyncio.run(test_ai(provider))
        return
    pcm = None if action == "probe" else sys.stdin.buffer.read(MAX_BYTES + 2)
    if pcm is not None and (len(pcm) > MAX_BYTES or len(pcm) % 2):
        emit("error", message="Microphone delivered invalid PCM")
    elif pcm is not None and not heard_speech(pcm, RATE):
        emit("error", message="No speech detected in microphone audio")
    else:
        asyncio.run(recognize(spec, pcm))


async def test_ai(spec):
    from ..config import load_config
    from ..providers import get_provider
    from ..providers.base import Message

    provider = None
    try:
        cfg = load_config(overrides={"provider": spec})
        provider = get_provider(spec, cfg)
        emit("ai_submitted", ai_provider=spec)
        output = []
        async with asyncio.timeout(70):
            async for chunk in provider.stream([Message("user", "Reply with the single word ready.")]):
                if not output:
                    emit("ai_first_response")
                output.append(chunk)
        if not "".join(output).strip():
            raise RuntimeError("AI provider returned an empty response")
        emit("completed", result="AI provider returned a response")
    except TimeoutError:
        emit("error", message="AI provider diagnostic timed out")
    except Exception as exc:
        emit("error", message=f"AI provider diagnostic failed: {exc}")
    finally:
        if (close := getattr(provider, "aclose", None)) is not None:
            await close()


if __name__ == "__main__":
    main()
