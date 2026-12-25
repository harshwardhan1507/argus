import asyncio
import json

from freefall.audio import windows_voice


def test_unavailable_parakeet_probes_windows_fallback(monkeypatch, capsys):
    async def probe(self):
        assert self.culture == "en-US"

    monkeypatch.setattr(windows_voice.local_speech, "problem", lambda _: "Speech model not downloaded")
    monkeypatch.setattr(windows_voice.local_speech, "downloaded", lambda: None)
    monkeypatch.setattr(windows_voice.local_speech, "runtime_available", lambda: True)
    monkeypatch.setattr(windows_voice.WindowsSpeech, "probe", probe)

    asyncio.run(windows_voice.recognize("parakeet:v3", None))

    events = [json.loads(line) for line in capsys.readouterr().out.splitlines()]
    assert events[0]["event"] == "recognition_failed"
    assert events[-1] == {"event": "recognition_ready", "provider": "windows-speech:en-US"}


def test_empty_sapi_result_passes_same_utterance_to_neural_fallback(monkeypatch, capsys):
    from freefall.audio import stt

    pcm = b"\x01\x02" * 240

    async def no_match(self, audio, rate):
        assert audio == pcm and rate == 24000
        self.no_match_detail = "Windows Dictation found no matching words"
        return ""

    class LocalEngine:
        async def transcribe(self, audio, rate):
            assert audio == pcm and rate == 24000
            return "Open Notepad"

    monkeypatch.setattr(windows_voice.WindowsSpeech, "transcribe", no_match)
    monkeypatch.setattr(windows_voice.local_speech, "downloaded", lambda: "whisper:small")
    monkeypatch.setattr(windows_voice.local_speech, "problem", lambda _: None)
    monkeypatch.setattr(stt, "make_stt", lambda *args: LocalEngine())
    asyncio.run(windows_voice.recognize("windows-speech:en-US", pcm))

    events = [json.loads(line) for line in capsys.readouterr().out.splitlines()]
    assert [event["provider"] for event in events if event["event"] == "recognition_started"] == [
        "windows-speech:en-US",
        "whisper:small",
    ]
    assert events[-1] == {"event": "transcript", "text": "Open Notepad", "stop": False}
