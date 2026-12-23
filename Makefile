SHELL := /usr/bin/env bash
PYTHON ?= $(shell command -v python3 2>/dev/null || command -v python 2>/dev/null || echo python3)

.PHONY: test-wayfire-ipc help lint lint-strict test-lint test-ui-visuals test-ui-apps check-snapshot check-deps check-configs check-typography check-icons check-scripts check-changes test-chroot repo publish-repo iso clean

help: ## Show available Kanso OS monorepo targets
	@awk 'BEGIN {FS = ":.*## "} /^[a-zA-Z0-9_-]+:.*## / {printf "  \033[36m%-16s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)

lint: ## Run all Tier 1 static checks (snapshot, deps bleed, configs, scripts, changelog)
	$(PYTHON) scripts/lint.py
	$(PYTHON) -m unittest discover -s scripts/tests -v

lint-strict: ## Run all Tier 1 checks strictly (fails if shellcheck or PyYAML is missing; used on Linux/CI)
	$(PYTHON) scripts/lint.py --strict
	$(PYTHON) -m unittest discover -s scripts/tests -v

SFWBAR ?= /usr/bin/sfwbar
test-wayfire-ipc: ## Exercise Wayfire subscription recovery and backpressure in private sessions
	cargo test --locked --manifest-path apps/kanso-wayfire-ipc/Cargo.toml
	$(PYTHON) scripts/test-wayfire-daemons.py
	$(PYTHON) scripts/run-isolated-session.py -- $(PYTHON) scripts/tests/test_sfwbar_wayfire_session.py "$(SFWBAR)"

.PHONY: test-wayfire-render-recovery
test-wayfire-render-recovery: ## Inject GPU allocation failures in an isolated GLES2 session
	$(PYTHON) scripts/tests/test-wayfire-render-recovery.py

.PHONY: test-wayfire-scale
test-wayfire-scale: ## Check Super+Tab drag and taskbar selection in private sessions
	$(PYTHON) scripts/run-isolated-session.py -- $(PYTHON) scripts/tests/test_scale_dnd.py
	$(PYTHON) scripts/run-isolated-session.py -- $(PYTHON) scripts/tests/test_sfwbar_scale.py "$(SFWBAR)"

test-ui-visuals: ## Check live GTK reloads and four shared widget visual baselines in isolation
	bash scripts/test-ui-visuals.sh

test-ui-apps: ## Check native GTK app interactions in private Dark and Light sessions at 10 and 15 pt
	$(PYTHON) scripts/test-ui-apps.py

test-lint: ## Run unit tests for scripts/lint.py
	$(PYTHON) -m unittest discover -s scripts/tests -v

check-snapshot: ## Validate snapshot.env format and date
	$(PYTHON) scripts/lint.py --only snapshot

check-deps: ## Run GNOME/KDE dependency-bleed & zero-AUR guards across PKGBUILDs, scripts, and archiso
	$(PYTHON) scripts/lint.py --only deps

check-configs: ## Validate INI, YAML, TOML, JSON, CSS/rasi configs under configs/ and calamares/
	$(PYTHON) scripts/lint.py --only configs

check-typography: ## Verify Kanso typography.css single source of truth across GTK, Wayfire, and apps
	$(PYTHON) scripts/lint.py --only typography

check-icons: ## Audit single-source-of-truth Kanso icon wrapper (theme.toml) and 100% *-symbolic coverage
	$(PYTHON) scripts/lint.py --only icons

check-scripts: ## Check LF line endings, shellcheck, and Python syntax across scripts/
	$(PYTHON) scripts/lint.py --only scripts

check-changes: ## Verify .changes/ changelog fragments are well-formed
	$(PYTHON) scripts/lint.py --only changes

test-chroot: ## Stage 0 exit gate: verify ALA-pinned clean-chroot package build inside Arch Build VM
	bash scripts/test-chroot-build.sh

repo: ## Build pinned local packages into build/repo/[kanso-local] and build/repo-public/[kanso]
	bash scripts/build-repo.sh

publish-repo: ## Validate GitHub Pages staging only (use release-publish to promote)
	bash scripts/publish-repo.sh $(if $(filter 1,$(PUSH)),--push,--dry-run)

iso: ## Build bootable UEFI-only Kanso OS ISO into out/ (Stage 3+)
	@test -f scripts/build-iso.sh || { echo "scripts/build-iso.sh is implemented in Stage 3." >&2; exit 1; }
	bash scripts/build-iso.sh

clean: ## Remove local build/work/out artifacts
	rm -rf build work out

.PHONY: release-setup release-check release-plan release-build release-test release-publish release release-clean

release-setup: ## Install builder tools, check KVM and enable the metadata-only user timer
	bash scripts/release-setup.sh

release-check: ## Audit News, advisories and a Pacman simulation (optional DATE=YYYY/MM/DD)
	$(PYTHON) scripts/ai-audit.py $(if $(DATE),"$(DATE)")

release-plan: ## Rehearse a snapshot bump and lint in a temporary checkout
	$(PYTHON) scripts/cut-release.py plan $(if $(DATE),"$(DATE)")

release-build: ## Build candidate packages, ISO and previous-release baseline
	$(PYTHON) scripts/cut-release.py build $(if $(DATE),"$(DATE)")

release-test: ## Boot and verify a built candidate in disposable UEFI VMs
	$(PYTHON) scripts/cut-release.py test $(if $(DATE),"$(DATE)")

release: ## Manually build and test a release without publishing or updating this computer
	$(PYTHON) scripts/cut-release.py release $(if $(DATE),"$(DATE)")

release-publish: ## Publish the tested DATE=YYYY/MM/DD after reviewing the audit and logs
	$(PYTHON) scripts/cut-release.py publish "$(DATE)"

release-clean: ## Remove only regenerable metadata review reports
	$(PYTHON) -c 'from pathlib import Path; [Path("build/release-review", name).unlink(missing_ok=True) for name in ("audit.json", "notes.md")]'
