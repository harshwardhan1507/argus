"""Unit tests for the NVIDIA NIM OpenAI-compatible provider (offline)."""

from __future__ import annotations

from freefall.config import DEFAULT_BASE_URLS, DEFAULT_KEY_ENVS, Config
from freefall.providers import VENDORS, get_provider, spec_problem
from freefall.providers.openai_compatible import OpenAICompatibleProvider


def test_nvidia_config_defaults() -> None:
    assert DEFAULT_KEY_ENVS["nvidia"] == ["NVIDIA_API_KEY"]
    assert DEFAULT_BASE_URLS["nvidia"] == "https://integrate.api.nvidia.com/v1"
    assert VENDORS["nvidia"] == "openai_compatible"


def test_nvidia_spec_validation() -> None:
    assert spec_problem("nvidia:meta/llama-3.1-8b-instruct") is None
    assert spec_problem("nvidia:") is not None


def test_nvidia_get_provider_uses_openai_compatible(monkeypatch) -> None:
    monkeypatch.setenv("NVIDIA_API_KEY", "nvapi-test-key")
    cfg = Config()
    provider = get_provider("nvidia:meta/llama-3.1-8b-instruct", cfg)

    assert isinstance(provider, OpenAICompatibleProvider)
    assert provider.vendor == "nvidia"
    assert provider.model == "meta/llama-3.1-8b-instruct"
    assert provider.name == "nvidia:meta/llama-3.1-8b-instruct"
    assert provider.base_url == "https://integrate.api.nvidia.com/v1"
    assert provider.think_off is False
    assert provider.headers()["authorization"] == "Bearer nvapi-test-key"
