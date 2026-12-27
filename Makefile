# Makefile for rust-template.
#
# NOTE: the template ships only tooling crates (deps-lock, xtask); add your own
# under crates/ (see crates/README.md).

-include .env
export

CARGO ?= cargo

# Name of the server crate used by the CSS targets. Override once you create it:
#   make css-build SERVER_CRATE=my-server
SERVER_CRATE ?= app-server

.PHONY: all build check clean fmt fmt-check lint doc conventions test doc-test test-coverage test-mutants deny crypto-gates ci hooks css-dev css-build run help

all: build

##@ Build

build: ## Build the workspace (release)
	$(CARGO) build --release

check: ## Type-check the workspace
	$(CARGO) check --workspace --all-targets --all-features

clean: ## Remove the cargo target/ build artifacts
	$(CARGO) clean

##@ Quality

fmt: ## Format all code
	$(CARGO) fmt --all

fmt-check: ## Verify formatting without writing
	$(CARGO) fmt --all --check

lint: ## Run clippy with warnings denied
	$(CARGO) clippy --locked --workspace --all-targets --all-features -- -D warnings

doc: ## Build the API docs, which checks their links
	$(CARGO) doc --locked --workspace --all-features --no-deps

conventions: ## Check type, API and CLI rules and the workspace configuration
	$(CARGO) xtask conventions

test: ## Run unit and integration tests (requires cargo-nextest)
	$(CARGO) nextest run --locked --workspace --all-features

doc-test: ## Run doc tests, which cargo-nextest does not
	$(CARGO) test --doc --locked --workspace --all-features

test-coverage: ## Generate an HTML coverage report (requires cargo-llvm-cov and cargo-nextest)
	$(CARGO) llvm-cov nextest --workspace --html
	@echo "Coverage report: target/llvm-cov/html/index.html"

test-mutants: ## Run mutation testing (requires cargo-mutants and cargo-nextest)
	$(CARGO) mutants --test-tool nextest

deny: ## Check advisories, licenses, bans, and sources
	$(CARGO) deny check

crypto-gates: ## No ring or OpenSSL anywhere in the dependency tree (see docs/crypto.md)
	@for crate in ring openssl-sys; do \
		out=$$($(CARGO) tree --locked -i "$$crate" 2>&1); status=$$?; \
		if [ $$status -ne 0 ]; then \
			echo "$$out" | grep -q 'did not match any packages' && continue; \
			echo "$$out"; exit 1; \
		fi; \
		if echo "$$out" | grep -q "^$$crate v"; then \
			echo "$$crate is in the dependency tree:"; echo "$$out"; exit 1; \
		fi; \
	done; echo "dependency tree is clean of ring and OpenSSL"

ci: ## Run every check a change must pass (cargo xtask ci)
	$(CARGO) xtask ci

hooks: ## Install prek git hooks (pre-commit + pre-push)
	prek install

##@ UI assets

css-dev: ## Watch and rebuild Tailwind CSS for the server crate
	cd crates/$(SERVER_CRATE) && tailwindcss -i styles/input.css -o static/css/output.css --watch

css-build: ## Build minified Tailwind CSS for the server crate
	cd crates/$(SERVER_CRATE) && tailwindcss -i styles/input.css -o static/css/output.css --minify

##@ Run

run: ## Run a binary: make run BIN=<name> ARGS="..."
	$(CARGO) run --bin $(BIN) -- $(ARGS)

##@ Help

help: ## Show this help
	@awk 'BEGIN {FS = ":.*##"; printf "\nUsage:\n  make \033[36m<target>\033[0m\n"} /^[a-zA-Z_0-9-]+:.*?##/ { printf "  \033[36m%-14s\033[0m %s\n", $$1, $$2 } /^##@/ { printf "\n\033[1m%s\033[0m\n", substr($$0, 5) }' $(MAKEFILE_LIST)
