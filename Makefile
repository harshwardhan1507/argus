# Optional GNU Make entry points for Git Bash on Windows.
SHELL := bash
PY := .venv/Scripts/python.exe
CLIENTS := clients/Cargo.toml
RUST_TOOLCHAIN := 1.98.1

.PHONY: test venv test-python test-clients test-protocol check-windows build-clients
test: test-python test-clients

venv: $(PY)

$(PY):
	python -m venv .venv
	$(PY) -m pip install -e ".[dev]"

test-python: venv
	$(PY) -m pytest

test-clients: venv
	FREEFALL_PYTHON="$(abspath $(PY))" cargo test --locked --workspace --manifest-path $(CLIENTS)

test-protocol: ci-schema

check-windows:
	cargo check --locked --workspace --manifest-path $(CLIENTS)

build-clients:
	cargo build --locked --workspace --manifest-path $(CLIENTS)

TOOLS_BIN := .tools/bin
TPY := .tools/venv/Scripts
CARGO = rustup run $(RUST_TOOLCHAIN) cargo
COV_FAIL_UNDER := 0
# Own temp folder: the shared system one is cleaned up by other pytest runs on
# the same machine, which fails tests at setup.
PYTEST_ARGS := -p no:cacheprovider --basetemp .scratch/pytest-tmp
# These scans only use the standard library. Prefer an existing project
# interpreter, or the Python 3.11+ selected by the standalone CI job.
GATE_PY = $(firstword $(wildcard $(PY)) $(wildcard $(TPY)/python) python)
LEAK_SCAN = $(GATE_PY) scripts/ci/gate.py leaks

.PHONY: ci tools fmt ci-lint ci-style ci-types ci-schema ci-python ci-rust ci-security ci-secrets ci-deps ci-workflows ci-leaks ci-conflicts

ci: ci-lint ci-schema ci-python ci-rust ci-security
	@echo "make ci: PASS"

CI_TOOLS := tools-python tools-gitleaks tools-actionlint tools-cargo-deny
.PHONY: $(CI_TOOLS)
tools: $(CI_TOOLS)

$(CI_TOOLS):
	@scripts/ci/tools.sh $(@:tools-%=%)

fmt: tools-python
	$(TPY)/ruff check --fix .
	$(TPY)/ruff format .
	$(CARGO) fmt --manifest-path $(CLIENTS) --all

# Lint: ruff (rules in pyproject.toml), ruff format, cargo fmt; mypy reports only.
ci-lint: ci-style ci-types

ci-style: tools-python venv
	$(TPY)/ruff check .
	$(TPY)/ruff format --check .
	$(CARGO) fmt --manifest-path $(CLIENTS) --all --check

ci-types: tools-python venv
	@n=$$($(TPY)/mypy --python-executable $(PY) 2>&1 | grep -c ': error:' || true); \
		echo "mypy (report only, not a gate yet): $$n error(s) in src/"

# The protocol schema is valid JSON Schema and every example in it validates,
# and the brain's frames match it (tests/test_protocol_spec.py).
ci-schema: venv
	@mkdir -p .scratch  # --basetemp's parent: a fresh checkout has no .scratch yet
	$(PY) -m pytest $(PYTEST_ARGS) tests/test_protocol_spec.py

ci-python: venv
	@mkdir -p .scratch/coverage  # also --basetemp's parent (.scratch)
	$(PY) -m coverage run -m pytest $(PYTEST_ARGS)
	@echo "line coverage (%), floor $(COV_FAIL_UNDER):"
	$(PY) -m coverage report --format=total --fail-under=$(COV_FAIL_UNDER)

# Clippy and headless Rust tests on Windows.
ci-rust: venv
	$(CARGO) clippy --locked --manifest-path $(CLIENTS) --workspace --all-targets --exclude freefall-windows -- -D warnings
	$(CARGO) clippy --locked --manifest-path $(CLIENTS) -p freefall-windows --all-targets -- -D warnings \
		--force-warn clippy::large_enum_variant --force-warn clippy::incompatible_msrv --force-warn clippy::manual_range_contains \
		--force-warn clippy::collapsible_if --force-warn clippy::too_many_arguments --force-warn clippy::missing_transmute_annotations
	FREEFALL_PYTHON="$(abspath $(PY))" $(CARGO) test --locked --manifest-path $(CLIENTS)
	# The deny patterns' timing guard (debug builds skip it).
	$(CARGO) test --locked --release --manifest-path $(CLIENTS) -p freefall-gate --test backtracking

ci-security: ci-secrets ci-deps ci-workflows ci-leaks ci-conflicts

# Secrets anywhere in the git history (.gitleaksignore lists the reviewed false positives).
ci-secrets: tools-gitleaks
	$(TOOLS_BIN)/gitleaks detect --source . --no-banner --redact --exit-code 1

# Known vulnerabilities: every exact Python pin (pyproject.toml, all platforms
# and extras), the Windows brain lock, the CI tools' lock; then RustSec
# advisories, licenses and sources (crates.io only) with cargo-deny.
# The ignore on the two calls that cover Pillow: CVE-2026-137940
# (GHSA-rr9w-vmjp-9cg9, ImageMath crash), fixed upstream but in no release yet,
# and Freefall never uses ImageMath (public #2860). Remove together
# with the Pillow bump once a release with the fix ships; `gate.py
# audit-ignores` fails once it does, or once the pin moves with the ignore left.
ci-deps: tools-python tools-cargo-deny
	$(TPY)/python scripts/ci/gate.py pins --out .scratch/ci/pins.txt
	$(TPY)/python scripts/ci/gate.py audit-ignores --pip-audit $(TPY)/pip-audit
	$(TPY)/pip-audit --strict --progress-spinner off --no-deps --disable-pip --ignore-vuln CVE-2026-137940 -r .scratch/ci/pins.txt
	$(TPY)/pip-audit --strict --progress-spinner off --require-hashes --disable-pip --ignore-vuln CVE-2026-137940 -r scripts/brain-lock-windows.txt
	$(TPY)/pip-audit --strict --progress-spinner off --require-hashes --disable-pip -r scripts/ci/requirements-tools.txt
	RUSTUP_TOOLCHAIN=$(RUST_TOOLCHAIN) $(TOOLS_BIN)/cargo-deny --manifest-path $(CLIENTS) --locked check

# Workflows: actionlint, zizmor, and our policy (no pull_request_target,
# actions pinned by commit, read-only token by default, a timeout on every
# job, no continue-on-error).
ci-workflows: tools-python tools-actionlint
	@sh scripts/ci/test_tools.sh
	$(TOOLS_BIN)/actionlint
	$(TPY)/zizmor --no-progress --min-severity low .github
	$(TPY)/python scripts/ci/gate.py workflows

ci-leaks:
	$(LEAK_SCAN)

# Merge conflict markers in any tracked text file, docs/ included (stdlib only).
ci-conflicts:
	$(GATE_PY) scripts/ci/gate.py conflicts

# End of speech to feedback, first action and first written answer, offline:
# fake model, fixture audio, a simulated FixtureApp, fixed seed.
# ARGS="--runs 5 --scenario search" for a quick look, ARGS="--replay" for the endpoint only.
.PHONY: bench-speed
bench-speed: venv
	$(PY) scripts/bench_speed.py $(ARGS)

# BENCHMARKS.md, rendered from the raw runs in benchmarks/ (never edit it by hand).
.PHONY: bench-report
bench-report: venv
	$(PY) scripts/bench_report.py

