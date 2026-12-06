# The one entry point for what a contributor runs and what CI runs: the jobs in
# .github/workflows/ci.yml call these targets, so a local `make ci` is the same
# check. `make` alone lists them.
.DEFAULT_GOAL := help
.PHONY: help setup check test coverage ci docs bump-core release tag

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

coverage: ## Test coverage of the rayforce crate, to the terminal and target/coverage.json (needs cargo-llvm-cov)
	core="$$(./scripts/core-server.sh)" && \
	RAYFORCE_BINARY="$$core/rayforce" RAYFORCE_REQUIRE_SERVER=1 \
	  cargo llvm-cov --workspace --locked --no-report
	cargo llvm-cov report $(COV_IGNORE) --json --summary-only --output-path target/coverage.json
	cargo llvm-cov report $(COV_IGNORE)

ci: check test ## Everything CI requires of a pull request (needs cargo-deny)
	./scripts/check-vendored-pin.sh
	./scripts/check-packaged-crate.sh --allow-dirty
	cargo deny check

docs: ## Serve the docs site locally (pip install -r docs/requirements.txt)
	mkdocs serve -f docs/mkdocs.yml

bump-core: ## Move the vendored core: REF=v3.6.0, or REF=<commit> VERSION=<newest release it contains>
	./scripts/bump-core.sh "$(REF)" "$(VERSION)"

release: ## Open the release pull request: VERSION=X.Y.Z
	./scripts/release-pr.sh "$(VERSION)"

tag: ## Once the release pull request is merged: tag master's head with its version, push that one tag
	git fetch --quiet origin master
	@v="$$(git show origin/master:Cargo.toml | sed -n 's/^version = "\(.*\)"$$/\1/p' | head -1)"; \
	if ! git show -s --format=%s origin/master | grep -q "^release: $$v\b"; then \
	  echo "master's head is not the 'release: $$v' commit; merge the release pull request first" >&2; exit 1; \
	fi; \
	git tag "$$v" origin/master && git push origin "refs/tags/$$v" && \
	echo "pushed tag $$v: the Release workflow publishes it"
