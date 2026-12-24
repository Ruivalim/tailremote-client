# tailremote-client: native, lightweight client for TailRemote hosts
#
# `make` or `make help` lists the targets. This Makefile is a facade: every
# target delegates to cargo. New targets need `## description` on the same
# line to show up in help.

SHELL := bash
.SHELLFLAGS := -eu -o pipefail -c
MAKEFLAGS += --warn-undefined-variables --no-builtin-rules --no-print-directory
.DEFAULT_GOAL := help
.DELETE_ON_ERROR:

# ---------------------------------------------------------------------------
# Variables (?= lets you override: `make probe HOST=main DURATION=5`)
# ---------------------------------------------------------------------------

APP     ?= $(notdir $(CURDIR))
HOST    ?= main
DURATION ?= 10

# Colors only when stdout is a terminal (pipes and CI stay clean)
BOLD  :=
CYAN  :=
GREEN :=
RESET :=
ifneq ($(shell [ -t 1 ] && echo tty),)
  BOLD  := $(shell tput bold 2>/dev/null)
  CYAN  := $(shell tput setaf 6 2>/dev/null)
  GREEN := $(shell tput setaf 2 2>/dev/null)
  RESET := $(shell tput sgr0 2>/dev/null)
endif

##@ General

.PHONY: help
help: ## List the available targets
	@awk 'BEGIN { FS = ":.*##"; printf "\n$(BOLD)$(APP)$(RESET)\n\nUsage: make $(CYAN)<target>$(RESET)\n" } \
	  /^##@/ { printf "\n$(BOLD)%s$(RESET)\n", substr($$0, 5) } \
	  /^[a-zA-Z0-9_.\/-]+:.*?##/ { printf "  $(CYAN)%-18s$(RESET) %s\n", $$1, $$2 } \
	  END { printf "\n" }' $(MAKEFILE_LIST)

.PHONY: setup
setup: ## Fetch dependencies
	@echo "$(GREEN)▸ setup$(RESET)"
	cargo fetch

##@ Development

.PHONY: run
run: build ## Start the app at the connection screen (macOS)
	@echo "$(GREEN)▸ run$(RESET)"
	./target/release/tailremote

.PHONY: scan
scan: build ## List TailRemote hosts on the tailnet
	@echo "$(GREEN)▸ scan$(RESET)"
	./target/release/tr-probe scan

.PHONY: probe
probe: build ## Stream from HOST for DURATION seconds without a window and print stats
	@echo "$(GREEN)▸ probe $(HOST)$(RESET)"
	./target/release/tr-probe connect $(HOST) --seconds $(DURATION)

.PHONY: icon
icon: ## Regenerate assets/AppIcon.icns and icon-256.png from assets/icon.svg (macOS)
	@echo "$(GREEN)▸ icon$(RESET)"
	./scripts/make-icon.sh

##@ Quality

.PHONY: fmt
fmt: ## Format the code (modifies files)
	@echo "$(GREEN)▸ fmt$(RESET)"
	cargo fmt --all

.PHONY: lint
lint: ## Check formatting and run clippy, without modifying anything
	@echo "$(GREEN)▸ lint$(RESET)"
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings

.PHONY: test
test: ## Run the tests
	@echo "$(GREEN)▸ test$(RESET)"
	cargo test --workspace

.PHONY: check
check: lint test build ## Everything CI runs: lint, test, build
	@echo "$(GREEN)✓ check ok$(RESET)"

##@ Build

.PHONY: build
build: ## Build release binaries into target/release
	@echo "$(GREEN)▸ build$(RESET)"
	cargo build --workspace --release

.PHONY: app
app: build ## Build target/release/TailRemote.app, ad-hoc signed (macOS)
	@echo "$(GREEN)▸ app$(RESET)"
	./scripts/bundle.sh

.PHONY: install
install: app ## Copy TailRemote.app to /Applications (macOS); macOS asks for Accessibility again
	@echo "$(GREEN)▸ install$(RESET)"
	rm -rf /Applications/TailRemote.app
	cp -R target/release/TailRemote.app /Applications/
	@# Ad-hoc signed builds are told apart by hash, so the Accessibility grant
	@# of the previous build does not cover this one. Drop the stale entry so
	@# the app asks cleanly instead of showing a switch that does nothing.
	-tccutil reset Accessibility io.github.ruivalim.tailremote-client

.PHONY: pad-install
pad-install: ## Build tr-pad on HOST over ssh and run it there as a systemd user service
	@echo "$(GREEN)▸ pad-install $(HOST)$(RESET)"
	./scripts/pad-install.sh $(HOST)

.PHONY: clean
clean: ## Remove build output
	@echo "$(GREEN)▸ clean$(RESET)"
	cargo clean
