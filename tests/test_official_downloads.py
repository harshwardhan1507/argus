"""Keep the Windows download instructions aligned with the release workflow."""

from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RELEASES = "https://github.com/harshwardhan1507/argus/releases"
INSTALLER = "Freefall-windows-x64.msi"


def test_the_install_section_names_the_official_downloads():
    for name in ("README.md", "SECURITY.md"):
        text = (ROOT / name).read_text(encoding="utf-8")
        assert RELEASES in text and "SHA256SUMS" in text
    readme = (ROOT / "README.md").read_text(encoding="utf-8")
    assert f"Get-FileHash {INSTALLER} -Algorithm SHA256" in readme


def test_the_facts_match_the_release_workflow():
    workflow = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
    assert f"out/{INSTALLER}" in workflow
    assert "SHA256SUMS" in workflow and "dependency-graph/sbom" in workflow
    assert "actions/attest-build-provenance@" in workflow
