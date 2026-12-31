# Shortcuts for development. CI (.github/workflows/ci.yml) runs the same commands.

.DEFAULT_GOAL := help
.PHONY: help check fmt fmt-check lint test doc deny lookbook package

# Fails on the lints of cargo, rustc, clippy and rustdoc alike.
DENY_WARNINGS := CARGO_BUILD_WARNINGS=deny

help: ## Show this list
	@awk -F ':.*## ' '/^[a-z-]+:.*## / { printf "  make %-10s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

check: fmt-check lint test doc ## Everything to run before a commit

fmt: ## Format the code
	cargo fmt --all

fmt-check:
	cargo fmt --all --check

# Cargo reports unused dependencies only without --all-targets.
lint: ## Lint the manifests and the code
	$(DENY_WARNINGS) cargo check --workspace
	$(DENY_WARNINGS) cargo clippy --workspace --all-targets

test: ## Run the tests
	cargo test --workspace

doc: ## Build the documentation
	$(DENY_WARNINGS) cargo doc --workspace --no-deps

deny: ## Check advisories, licenses and sources (needs cargo-deny)
	cargo deny check advisories licenses sources

lookbook: ## Draw target/lookbook/index.html, a page with what wavesnap can do
	cargo run --package lookbook -- target/lookbook

# In a new directory each time: for a path it has seen before, cargo reuses the older copy of
# wavesnap with the same version that it keeps in ~/.cargo. `cargo clean` removes the directories.
package: ## Build the crates as crates.io would get them, without publishing
	mkdir -p target
	cargo package --workspace --exclude lookbook --allow-dirty --target-dir "$$(mktemp -d target/package-XXXXXX)"
