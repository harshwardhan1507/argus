"""Provider registry: "vendor:model" -> Provider instance (lazy imports)."""

from __future__ import annotations

import importlib
import inspect
from typing import Any

from ..config import Config, ConfigError, split_spec
from .base import Frame, Message, Provider, ProviderError, StreamTiming, ToolSpec

__all__ = ["get_provider", "VENDORS", "Provider", "Message", "Frame", "ToolSpec", "StreamTiming", "ProviderError"]

# vendor alias -> module name inside freefall.providers
VENDORS: dict[str, str] = {
    "openai": "openai_responses",
    "openai-responses": "openai_responses",
    "openai-realtime": "openai_realtime",
    "realtime": "openai_realtime",
    "anthropic": "anthropic",
    "claude": "anthropic",
    "gemini": "gemini",
    "google": "gemini",
    "gemini-live": "gemini_live",
    "gemini-computer-use": "gemini_computer_use",
    "openrouter": "openrouter",
    "deepseek": "deepseek",
    "vercel": "vercel",
    "openai-compatible": "openai_compatible",
    "ollama": "openai_compatible",
    "lmstudio": "openai_compatible",
    "vllm": "openai_compatible",
    "nvidia": "openai_compatible",
    "groq": "openai_compatible",
    "chatgpt": "chatgpt",
    "codex": "chatgpt",
    "agy": "agy",
    "antigravity": "agy",
    "fake": "fake",
}


def instantiate(module: Any, suffix: str, rest: str, config: Config, **extra: Any) -> Any:
    """Call module.create(rest, config) or fall back to a `*<suffix>` class."""
    create = getattr(module, "create", None)
    if callable(create):
        return create(rest, config, **extra) if extra else create(rest, config)
    for _, cls in inspect.getmembers(module, inspect.isclass):
        if cls.__module__ == module.__name__ and cls.__name__.endswith(suffix):
            params = inspect.signature(cls).parameters
            kwargs: dict[str, Any] = {}
            if "model" in params:
                kwargs["model"] = rest
            if "config" in params:
                kwargs["config"] = config
            kwargs.update({k: v for k, v in extra.items() if k in params})
            return cls(**kwargs)
    raise ValueError(f"{module.__name__} has no create() or *{suffix} class")


def spec_problem(spec: str) -> str | None:
    """Why a provider spec can never make a provider (an unknown vendor, a
    vendor without a model), or None. Builds nothing and needs no key."""
    vendor, model = split_spec(spec)
    if VENDORS.get(vendor) is None:
        return f"unknown provider vendor {vendor!r}; known: {', '.join(sorted(VENDORS))}"
    # The CLI providers can select their own default model.
    if not model and vendor not in ("fake", "chatgpt", "codex", "agy", "antigravity"):
        return f"provider spec {spec!r} needs a model, e.g. {vendor}:<model>"
    return None


def is_free_tier_spec(spec: str) -> bool:
    vendor, model = split_spec(spec)
    if vendor in ("fake", "ollama", "lmstudio", "vllm", "agy", "antigravity", "nvidia", "groq", "gemini", "gemini-live"):
        return True
    if vendor == "openrouter":
        return model.endswith(":free")
    return False


def get_provider(spec: str, config: Config | None = None) -> Provider:
    import os

    config = config or Config()
    if why := spec_problem(spec):
        raise ConfigError(why)
    if os.environ.get("FREEFALL_FREE_TIER_ONLY", "").strip() == "1" and not is_free_tier_spec(spec):
        raise ConfigError(f"model {spec!r} is blocked while free-tier-only mode is enabled")
    vendor, model = split_spec(spec)
    mod_name = VENDORS[vendor]
    try:
        module = importlib.import_module(f"{__name__}.{mod_name}")
    except ModuleNotFoundError as exc:
        raise ConfigError(f"provider {vendor!r} is not available in this build ({exc.name})") from exc
    extra = {"vendor": vendor} if mod_name == "openai_compatible" else {}
    primary = instantiate(module, "Provider", model, config, **extra)
    fb_spec = (getattr(config, "fallback_provider", "") or "").strip()
    if fb_spec and fb_spec != spec and vendor not in ("fake",):
        from .fallback import FallbackProvider

        fb_vendor, fb_model = split_spec(fb_spec)
        if fb_vendor in VENDORS and not spec_problem(fb_spec):
            fb_mod = importlib.import_module(f"{__name__}.{VENDORS[fb_vendor]}")
            fb_extra = {"vendor": fb_vendor} if VENDORS[fb_vendor] == "openai_compatible" else {}
            fallback = instantiate(fb_mod, "Provider", fb_model, config, **fb_extra)
            return FallbackProvider(primary, fallback, ttft_timeout_s=getattr(config, "ttft_timeout_s", 7.0))
    return primary
