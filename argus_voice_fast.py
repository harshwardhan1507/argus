"""Persistent, low-RAM, fast voice runner for A.R.G.U.S.

Keeps the local speech model (canary:180m-flash) and HTTP client warm in a
single Python process, filters background noise/filler utterances, handles
common OS actions (open app, close app, open file in Downloads/Desktop/Documents
with fuzzy matching) in < 50 ms without cloud vision turns, and falls back to
OpenRouter for complex visual tasks.
"""

from __future__ import annotations

import asyncio
import difflib
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

from dotenv import load_dotenv

from freefall.audio.sources import mic_chunks
from freefall.audio.stt import make_stt
from freefall.audio.vad import EnergyVAD
from freefall.config import Config

# Common filler / background-noise transcripts to ignore.
NOISE_PHRASES = {
    "uh", "um", "hmm", "hm", "ah", "oh", "er", "mhm", "uh huh",
    "yeah", "yes", "no", "ok", "okay", "right", "sure", "hi", "hello",
    "thank you", "thanks", "thank you.", "thanks.", "bye", "sorry",
    "you", "the", "a", "and", "so", "well", "like", "just",
}

FILLER_PREFIX = re.compile(
    r"^(?:hey\s+argus|argus|freefall|ok(?:ay)?|uh+|um+|please|can\s+you|could\s+you|just)\s+",
    re.IGNORECASE,
)

APP_ALIASES: dict[str, tuple[str, str]] = {
    "brave": ("brave.exe", "brave.exe"),
    "brave browser": ("brave.exe", "brave.exe"),
    "chrome": ("chrome.exe", "chrome.exe"),
    "google chrome": ("chrome.exe", "chrome.exe"),
    "edge": ("msedge.exe", "msedge.exe"),
    "microsoft edge": ("msedge.exe", "msedge.exe"),
    "notepad": ("notepad.exe", "notepad.exe"),
    "calculator": ("calc.exe", "CalculatorApp.exe"),
    "calc": ("calc.exe", "CalculatorApp.exe"),
    "terminal": ("wt.exe", "WindowsTerminal.exe"),
    "powershell": ("powershell.exe", "powershell.exe"),
    "cmd": ("cmd.exe", "cmd.exe"),
    "command prompt": ("cmd.exe", "cmd.exe"),
    "file explorer": ("explorer.exe", "explorer.exe"),
    "explorer": ("explorer.exe", "explorer.exe"),
    "files": ("explorer.exe", "explorer.exe"),
    "vscode": ("code.cmd", "Code.exe"),
    "vs code": ("code.cmd", "Code.exe"),
    "code": ("code.cmd", "Code.exe"),
    "spotify": ("spotify.exe", "Spotify.exe"),
    "discord": ("discord.exe", "Discord.exe"),
    "obsidian": ("obsidian.exe", "Obsidian.exe"),
    "task manager": ("taskmgr.exe", "Taskmgr.exe"),
    "settings": ("ms-settings:", "SystemSettings.exe"),
}

KNOWN_FOLDERS: dict[str, Path] = {
    "downloads": Path.home() / "Downloads",
    "download": Path.home() / "Downloads",
    "desktop": Path.home() / "Desktop",
    "documents": Path.home() / "Documents",
    "document": Path.home() / "Documents",
    "pictures": Path.home() / "Pictures",
    "music": Path.home() / "Music",
    "videos": Path.home() / "Videos",
}


def clean_voice_text(raw: str) -> str:
    """Strip background litter/punctuation and return '' if it is noise."""
    text = re.sub(r"\s+", " ", (raw or "").strip())
    if not text:
        return ""
    stripped = text.strip(".,!?;:\"'`~ ").lower()
    if not stripped or stripped in NOISE_PHRASES:
        return ""
    # Strip repeated leading filler words ("uh please open brave" -> "open brave").
    cleaned = text
    for _ in range(3):
        nxt = FILLER_PREFIX.sub("", cleaned).strip()
        if nxt == cleaned:
            break
        cleaned = nxt
    cleaned_low = cleaned.strip(".,!?;:\"'`~ ").lower()
    if not cleaned_low or cleaned_low in NOISE_PHRASES:
        return ""
    # Ignore single random words that aren't actionable commands.
    words = cleaned_low.split()
    if len(words) == 1 and words[0] not in {"stop", "pause", "quit", "exit", "downloads", "explorer"}:
        return ""
    return cleaned


def _find_shortcut(name: str) -> Path | None:
    """Search Windows Start Menu shortcuts (.lnk) for an app name."""
    roots = [
        Path(os.environ.get("APPDATA", "")) / "Microsoft/Windows/Start Menu/Programs",
        Path(os.environ.get("PROGRAMDATA", "")) / "Microsoft/Windows/Start Menu/Programs",
    ]
    candidates: list[tuple[str, Path]] = []
    for root in roots:
        if root.is_dir():
            for lnk in root.rglob("*.lnk"):
                candidates.append((lnk.stem.lower(), lnk))
    target = name.lower().strip()
    for stem, path in candidates:
        if target == stem or target in stem:
            return path
    stems = [s for s, _ in candidates]
    matches = difflib.get_close_matches(target, stems, n=1, cutoff=0.6)
    if matches:
        for stem, path in candidates:
            if stem == matches[0]:
                return path
    return None


def _fuzzy_find_file(query: str, folder: Path) -> Path | None:
    """Fuzzy-match a spoken filename (e.g. 'LinkedIn Panner PNG') in a folder."""
    if not folder.is_dir():
        return None
    files = [p for p in folder.iterdir() if p.is_file()]
    if not files:
        return None

    q_tokens = set(re.findall(r"[a-z0-9]+", query.lower()))
    if not q_tokens:
        return None

    best_score = 0.0
    best_path: Path | None = None
    for f in files:
        f_name = f.name.lower()
        f_tokens = set(re.findall(r"[a-z0-9]+", f_name))
        # Token overlap + sequence similarity (handles 'panner' -> 'banner', 'png' -> '.png').
        overlap = len(q_tokens & f_tokens) / max(1, len(q_tokens))
        seq = difflib.SequenceMatcher(None, query.lower(), f_name).ratio()
        # Bonus if extension matches (e.g. 'png' in query and f.suffix == '.png').
        ext = f.suffix.lstrip(".").lower()
        ext_bonus = 0.25 if ext and ext in q_tokens else 0.0
        score = overlap * 0.55 + seq * 0.45 + ext_bonus
        if score > best_score:
            best_score = score
            best_path = f

    return best_path if best_score >= 0.42 else None


def try_fast_local_command(text: str) -> str | None:
    """Execute simple open/close/folder/file commands locally in < 50 ms.

    Returns a short status string if handled locally, or None to fall back to
    the vision-action planner.
    """
    low = text.strip().rstrip(".!?").lower()

    # 1. Open <file> in <folder> (e.g. "open linkedin panner png in downloads folder")
    m_file = re.match(
        r"^(?:open|show|launch|view)\s+(.+?)\s+(?:in|from)\s+(?:the\s+)?(downloads?|desktop|documents?|pictures|music|videos)(?:\s+folder)?$",
        low,
    )
    if m_file:
        query, folder_key = m_file.group(1).strip(), m_file.group(2).strip()
        folder = KNOWN_FOLDERS.get(folder_key)
        if folder and (match := _fuzzy_find_file(query, folder)):
            os.startfile(str(match))
            return f"Opened {match.name} from {folder.name}"

    # 2. Open <folder> directly (e.g. "open downloads" / "open downloads folder")
    m_folder = re.match(
        r"^(?:open|show|go to)\s+(?:my\s+|the\s+)?(downloads?|desktop|documents?|pictures|music|videos)(?:\s+folder)?$",
        low,
    )
    if m_folder:
        folder = KNOWN_FOLDERS.get(m_folder.group(1).strip())
        if folder and folder.is_dir():
            os.startfile(str(folder))
            return f"Opened {folder}"

    # 3. Open <app> (e.g. "open brave", "open my brave", "launch notepad")
    m_open = re.match(r"^(?:open|launch|start|run)\s+(?:my\s+|the\s+)?(.+?)(?:\s+app|\s+browser)?$", low)
    if m_open:
        target = m_open.group(1).strip()
        # Only fast-path if it doesn't look like a web search or multi-step instruction.
        if not any(kw in target for kw in (" and ", " to ", " search ", " for ", " with ")):
            if target in APP_ALIASES:
                launch_cmd, _ = APP_ALIASES[target]
                if launch_cmd.endswith(":"):
                    os.startfile(launch_cmd)
                else:
                    subprocess.Popen(["cmd", "/c", "start", "", launch_cmd], shell=False)
                return f"Opened {target}"
            if lnk := _find_shortcut(target):
                os.startfile(str(lnk))
                return f"Opened {lnk.stem}"
            if exe := shutil.which(target):
                subprocess.Popen([exe], shell=False)
                return f"Opened {target}"

    # 4. Close <app> (e.g. "close brave", "quit notepad")
    m_close = re.match(r"^(?:close|quit|exit|kill|shut down)\s+(?:my\s+|the\s+)?(.+?)(?:\s+app|\s+browser)?$", low)
    if m_close:
        target = m_close.group(1).strip()
        proc_name = APP_ALIASES[target][1] if target in APP_ALIASES else f"{target}.exe"
        res = subprocess.run(
            ["taskkill", "/IM", proc_name, "/F"],
            capture_output=True,
            text=True,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
        if res.returncode == 0:
            return f"Closed {proc_name}"
        return f"Could not find running process {proc_name}"

    return None


async def listen_and_run() -> None:
    load_dotenv(override=False)
    cfg = Config(
        provider="openrouter:anthropic/claude-haiku-5.5",
        decider="local",
        stt="canary:180m-flash",
        dry_run=False,
        confirmations=False,
        max_turns=8,
        fps=2.0,
    )
    stt = make_stt(cfg.stt, cfg)

    print("A.R.G.U.S. Fast Voice Mode (canary:180m-flash + local fast-path + OpenRouter)", flush=True)
    print("Loading speech model once...", flush=True)
    # Warm up ONNX model with 0.2s of silence so the first command is instant.
    await stt.transcribe(b"\x00" * 6400, 16000)
    print("Ready! Speak into your microphone. (Ctrl+C to exit, Esc twice to abort an action)", flush=True)

    vad = EnergyVAD(rate=16000, margin_db=13.0, min_db=-42.0, start_ms=90, hangover_ms=420)

    while True:
        print("\n[Listening...]", flush=True)
        utterance_pcm: bytes | None = None
        async for chunk, rate in mic_chunks(rate=16000):
            for ev in vad.feed(chunk, emit_speech=False):
                if ev.kind == "end":
                    utterance_pcm = ev.pcm
                    break
            if utterance_pcm is not None:
                break

        if not utterance_pcm or len(utterance_pcm) < 16000 * 2 * 0.35:
            continue

        raw = await stt.transcribe(utterance_pcm, 16000)
        cmd = clean_voice_text(raw)
        if not cmd:
            if raw.strip():
                print(f"[ignored noise/filler: {raw!r}]", flush=True)
            continue

        print(f"[heard] {cmd}", flush=True)
        local_res = try_fast_local_command(cmd)
        if local_res is not None:
            print(f"[fast-path] {local_res}", flush=True)
            continue

        print("[planner] Running via OpenRouter...", flush=True)
        await asyncio.to_thread(
            subprocess.run,
            [
                sys.executable,
                "-m",
                "freefall.cli",
                "run",
                "--provider",
                "openrouter:anthropic/claude-haiku-5.5",
                "--decider",
                "local",
                "--live",
                "--yes-live",
                "--no-confirm",
                "--max-turns",
                "8",
                "--fps",
                "2",
                "--text",
                cmd,
            ],
            check=False,
        )


if __name__ == "__main__":
    try:
        asyncio.run(listen_and_run())
    except KeyboardInterrupt:
        print("\nStopped.")
