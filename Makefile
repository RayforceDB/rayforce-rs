# The one entry point for what a contributor runs and what CI runs: the jobs in
# .github/workflows/ci.yml call these targets, so a local `make ci` is the same
# check. `make` alone lists them.
.DEFAULT_GOAL := help
.PHONY: help setup check test coverage ci docs bump-core release ship

# The flavour of the core the tests link. `debug` compiles it with -DDEBUG and
# arms its detector for a stale retain or release (DFD); see rayforce-sys/build.rs.
# Exported, not passed per recipe, so every cargo call in a run sees one
# flavour: build.rs re-runs when RAYFORCE_CORE_DEBUG changes and would rebuild
# the archive under the tests.
CORE ?= release
ifeq ($(CORE),debug)
export RAYFORCE_CORE_DEBUG := 1
export RAY_DFD := 1
else ifeq ($(CORE),release)
unexport RAYFORCE_CORE_DEBUG
unexport RAY_DFD
else
$(error CORE is '$(CORE)', expected release or debug)
endif

# The runtime is a process-wide singleton, so the tests take turns.
export RUST_TEST_THREADS := 1

# Generated bindings and the -sys crate's shim are not what the tests are for.
COV_IGNORE := --ignore-filename-regex '(rayforce-sys/|/out/bindings\.rs)'

help: ## List the targets
	@awk -F':.*## ' '/^[a-z-]+:.*## / { printf "  %-10s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

setup: ## Fetch the vendored C sources (git submodules)
	git submodule update --init --recursive

check: ## Formatting, clippy and rustdoc, with warnings denied
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets --locked -- -D warnings
	RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features --locked

test: ## Tests, against a real server. CORE=debug arms the core's DFD; ARGS go to cargo test
	core="$$(./scripts/core-server.sh)" && \
	RAYFORCE_BINARY="$$core/rayforce" RAYFORCE_REQUIRE_SERVER=1 \
	  cargo test --workspace --locked $(ARGS)

coverage: ## Test coverage of the rayforce crate, printed as a table (needs cargo-llvm-cov)
	core="$$(./scripts/core-server.sh)" && \
	RAYFORCE_BINARY="$$core/rayforce" RAYFORCE_REQUIRE_SERVER=1 \
	  cargo llvm-cov --workspace --locked --no-report
	cargo llvm-cov report $(COV_IGNORE)

ci: check test ## Everything CI requires of a pull request (needs cargo-deny)
	./scripts/check-vendored-pin.sh
	./scripts/check-packaged-crate.sh --allow-dirty
	cargo deny check

docs: ## Serve the docs site locally (pip install -r docs/requirements.txt)
	mkdocs serve -f docs/mkdocs.yml

bump-core: ## Move the vendored core: REF=v3.6.0, or REF=<commit> VERSION=<newest release it contains>
	./scripts/bump-core.sh "$(REF)" "$(VERSION)"

release: ## Step 1 of a release: open the pull request into dev that sets VERSION=X.Y.Z
	./scripts/release-pr.sh "$(VERSION)"

ship: ## Step 2, once dev carries the version: open the dev -> master pull request; its merge publishes
	git fetch --quiet origin dev
	@v="$$(git show origin/dev:Cargo.toml | sed -n 's/^version = "\(.*\)"$$/\1/p' | head -1)"; \
	if git ls-remote --exit-code --tags origin "refs/tags/$$v" > /dev/null; then \
	  echo "dev is at $$v, which is released; run 'make release VERSION=...' and merge its pull request first" >&2; exit 1; \
	fi; \
	gh pr create --base master --head dev --title "$$v" \
	  --body "Releases $$v: the merge publishes both crates to crates.io, tags the commit and creates the GitHub Release from the changelog section. Merge with a merge commit, not a squash."
