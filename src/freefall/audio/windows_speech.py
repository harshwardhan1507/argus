"""Windows' installed dictation recognizer, offline and without an API key.

The small .NET Framework helper consumes a bounded WAV on stdin. Audio is
never written to a file, put in process arguments or sent over the network.
"""

from __future__ import annotations

import asyncio
from array import array
import hashlib
import os
from pathlib import Path
import subprocess
import sys


def prepare_dictation_audio(pcm: bytes) -> bytes:
    """Bring quiet PCM into the recognizer's input range without clipping."""
    samples = array("h")
    samples.frombytes(pcm)
    if sys.byteorder != "little":
        samples.byteswap()
    peak = max((abs(sample) for sample in samples), default=0)
    # Leave noise-only captures and speech with enough headroom alone.
    if peak < 58 or peak >= 16_384:
        return pcm
    gain = min(12.0, 16_384 / peak)
    prepared = array("h", (round(sample * gain) for sample in samples))
    if sys.byteorder != "little":
        prepared.byteswap()
    return prepared.tobytes()


def helper_path() -> Path:
    if sys.platform != "win32":
        raise RuntimeError("windows-speech is available only on Windows")
    source = Path(__file__).with_name("windows_speech.cs")
    digest = hashlib.sha256(source.read_bytes()).hexdigest()[:16]
    directory = Path(os.environ["LOCALAPPDATA"]) / "Freefall" / "speech"
    directory.mkdir(parents=True, exist_ok=True)
    output = directory / f"dictation-{digest}.exe"
    if output.is_file():
        return output
    windows = Path(os.environ["WINDIR"])
    compiler = windows / "Microsoft.NET/Framework64/v4.0.30319/csc.exe"
    assemblies = sorted((windows / "Microsoft.NET/assembly/GAC_MSIL/System.Speech").glob("*/System.Speech.dll"))
    if not compiler.is_file() or not assemblies:
        raise RuntimeError("Windows .NET Framework System.Speech is unavailable")
    # A readiness probe and a spoken request may first run at the same time.
    # Publish the executable only after compilation succeeds.
    from tempfile import TemporaryDirectory

    with TemporaryDirectory(dir=directory) as temp:
        staged = Path(temp) / output.name
        try:
            result = subprocess.run(
                [str(compiler), "/nologo", "/target:exe", f"/reference:{assemblies[0]}", f"/out:{staged}", str(source)],
                stdin=subprocess.DEVNULL,
                capture_output=True,
                timeout=15,
                creationflags=subprocess.CREATE_NO_WINDOW,
                check=False,
            )
        except subprocess.TimeoutExpired as exc:
            raise RuntimeError("Windows speech helper compilation timed out") from exc
        if result.returncode or not staged.is_file():
            raise RuntimeError("Could not compile the Windows offline speech helper")
        try:
            staged.rename(output)
        except FileExistsError:
            pass
    return output


class WindowsSpeech:
    name = "windows-speech"
    key_missing = False

    def __init__(self, culture: str = "en-US"):
        self.culture = culture or "en-US"
        self.no_match_detail = ""

    async def probe(self) -> None:
        helper = await asyncio.to_thread(helper_path)
        await self._run(helper, None)

    async def transcribe(self, pcm: bytes, rate: int) -> str:
        from .stt import pcm_to_wav

        if not pcm:
            return ""
        if rate <= 0 or len(pcm) % 2 or len(pcm) > rate * 2 * 60:
            raise ValueError("Windows dictation requires PCM16 mono audio of at most 60 seconds")
        helper = await asyncio.to_thread(helper_path)
        return await self._run(helper, pcm_to_wav(prepare_dictation_audio(pcm), rate))

    async def _run(self, helper: Path, wav: bytes | None) -> str:
        process = await asyncio.create_subprocess_exec(
            str(helper),
            self.culture,
            *(("--probe",) if wav is None else ()),
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
        try:
            try:
                async with asyncio.timeout(10 if wav is None else 30):
                    stdout, stderr = await process.communicate(wav)
            except TimeoutError as exc:
                stage = "initialization" if wav is None else "transcription"
                raise RuntimeError(f"Windows speech {stage} timed out") from exc
            if process.returncode == 3:
                raise RuntimeError("Windows speech transcription timed out")
            if process.returncode:
                raise RuntimeError(
                    f"Windows offline dictation failed. Install the {self.culture} Speech language pack "
                    "in Windows Settings > Time & language."
                )
            self.no_match_detail = {
                b"low_confidence": "Windows Dictation found words below its confidence threshold",
                b"speech_rejected": "Windows Dictation rejected the audio as unrecognized speech",
                b"no_match": "Windows Dictation found no matching words",
            }.get(stderr.strip(), "")
            return stdout.decode("utf-8-sig").strip()
        finally:
            if process.returncode is None:
                process.kill()
                await process.wait()
