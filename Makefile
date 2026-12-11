# The one entry point for what a contributor runs and what CI runs: the jobs in
# .github/workflows/ call these targets, so a local `make ci` runs every target
# they require of a pull request. `make` alone lists them.
.DEFAULT_GOAL := help
.PHONY: help setup tools tool-spec check test test-features fuzz coverage msrv \
	miri deny semver vendored-pin packaged-crate ci docs docs-build bump-core \
	check-guide release ship test-scripts

# Pins. A tool's version is written once: in the tool's own file if it reads
# one, otherwise here. Everything else, CI included, reads it from there.
#
#   Rust compiler and components    rust-toolchain.toml
#   Minimum supported Rust          rust-version in Cargo.toml
#   Miri's nightly                  MIRI_TOOLCHAIN below
#   cargo tools                     below; CI installs them via `make tool-spec`
#   Docs Python packages            docs/requirements.txt, the full frozen set
#   Docs Python                     docs/.python-version
#   GitHub Actions                  their commit SHAs
#
# Dependabot bumps rust-toolchain.toml, docs/requirements.txt and the action
# SHAs. The cargo tools, Miri's nightly and docs/.python-version are bumped by
# hand, and the minimum supported Rust moves only by decision. The weekly run
# builds with the newest stable, so a compiler release that breaks the build
# shows there; nothing signals a new release of a cargo tool.
#
# Not pinned, on purpose: the runner labels (GitHub cannot share one label
# across jobs, and a versioned image still changes weekly), and clang and
# libclang from apt, which follow the runner image. An action's SHA repeats
# once per use; Dependabot bumps every copy in one pull request.
PIN_cargo-deny          := 0.22.2
PIN_cargo-llvm-cov      := 0.9.3
PIN_cargo-semver-checks := 0.52.0
TOOLS := $(sort $(patsubst PIN_%,%,$(filter PIN_%,$(.VARIABLES))))

# The nightly `make miri` runs, dated so a Miri change does not fail a pull
# request that changed nothing. Not a PIN_ variable: those are cargo tools.
MIRI_TOOLCHAIN := nightly-2026-12-01

# The minimum supported Rust, as the manifest states it.
MSRV := $(shell sed -n 's/^rust-version = "\(.*\)"$$/\1/p' Cargo.toml)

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

# The opt-in features: `check` lints each alone and `test-features` tests each
# alone, so a feature named here gets both.
OPT_FEATURES := jiff chrono serde

# A line break: a $(foreach) that ends each word with it writes one recipe line
# per word, each echoed and run on its own, the first to fail stopping make.
define newline


endef

help: ## List the targets
	@awk -F':.*## ' '/^[a-z-]+:.*## / { printf "  %-14s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

setup: ## Fetch the vendored C sources (git submodules) and install the pinned tools
	git submodule update --init --recursive
	$(MAKE) tools

# `cargo install` compiles each tool, which takes minutes; CI downloads
# prebuilt binaries of the same versions. With cargo-binstall installed,
# CARGO_INSTALL='cargo binstall --no-confirm --locked' downloads them too.
CARGO_INSTALL ?= cargo install --locked
tools: ## Install the cargo tools the Pins block names, at their pinned versions
	$(CARGO_INSTALL) $(foreach t,$(TOOLS),$(t)@$(PIN_$(t)))

tool-spec: ## Print a pinned tool's install spec, name@version: TOOL=cargo-deny
	@$(if $(PIN_$(TOOL)),echo '$(TOOL)@$(PIN_$(TOOL))',echo "TOOL is '$(TOOL)', expected one of: $(TOOLS)" >&2; exit 1)

# clippy runs with the default features, which turn none on, and with each
# opt-in feature alone: the lint table must hold in each build, and each
# feature gates code only its builds compile.
check: ## Formatting, clippy and rustdoc, with warnings denied
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets --locked -- -D warnings
	$(foreach f,$(OPT_FEATURES),cargo clippy --workspace --all-targets --features $(f) --locked -- -D warnings$(newline))
	RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features --locked

test: ## Tests, against a real server. CORE=debug arms the core's DFD; ARGS go to cargo test
	core="$$(./scripts/core-server.sh)" && \
	RAYFORCE_BINARY="$$core/rayforce" RAYFORCE_REQUIRE_SERVER=1 \
	  cargo test --workspace --locked $(FEATURE_ARGS) $(ARGS)

# CI's feature legs, one per opt-in feature: the default features have none,
# so each feature's code compiles only in its own leg. A leg's feature rides in
# FEATURE_ARGS; the caller's ARGS reaches each sub-make through MAKEFLAGS as it
# was given, so quotes inside it survive.
test-features: ## The suite once per opt-in feature, each alone; ARGS go to cargo test
	$(foreach f,$(OPT_FEATURES),$(MAKE) test FEATURE_ARGS="--features $(f)"$(newline))

# A pull request's `make test` runs the property-based lifecycle test at a few
# hundred cases; this is the weekly run's count. CORE=debug arms the detector,
# and core-archive.sh checks the archive is that flavour. The fuzz starts no
# server, so it builds none.
CASES ?= 20000
fuzz: ## The property-based lifecycle test at CASES cases, the weekly run's count by default
	./scripts/core-archive.sh >/dev/null && \
	PROPTEST_CASES=$(CASES) cargo test -p rayforce --test lifecycle_fuzz --locked

coverage: ## Test coverage of the rayforce crate, printed as a table
	core="$$(./scripts/core-server.sh)" && \
	RAYFORCE_BINARY="$$core/rayforce" RAYFORCE_REQUIRE_SERVER=1 \
	  cargo llvm-cov --workspace --locked --no-report
	cargo llvm-cov report $(COV_IGNORE)

# `+version` outranks rust-toolchain.toml.
msrv: ## Check the library with the minimum supported Rust (rust-version in Cargo.toml)
	rustup run $(MSRV) rustc --version >/dev/null 2>&1 || \
	  rustup toolchain install $(MSRV) --profile minimal
	cargo +$(MSRV) check --workspace --all-features --locked

# Miri cannot run the core, so it runs the tests that need none, each a
# `miri` module beside the cast it covers, over memory made in Rust: the
# reference casts behind downcast_ref and as_any, a vector's cells read as its
# element type, bytes read as Text, and a handler's arguments lent as values.
miri: ## The casts under Miri, on the nightly MIRI_TOOLCHAIN names
	rustup component list --installed --toolchain $(MIRI_TOOLCHAIN) 2>/dev/null | \
	  grep -q '^rust-src' && rustup run $(MIRI_TOOLCHAIN) cargo miri --version >/dev/null 2>&1 || \
	  rustup toolchain install $(MIRI_TOOLCHAIN) --profile minimal --component miri,rust-src
	cargo +$(MIRI_TOOLCHAIN) miri test -p rayforce --lib --locked ::miri::

# CI's deny job runs the groups as separate legs. --workspace without
# --all-features, so deny.toml's [graph] decides the features.
DENY_CHECKS ?= advisories bans licenses sources
deny: ## cargo-deny over the dependency graph; DENY_CHECKS picks the groups
	cargo deny --workspace check $(DENY_CHECKS)

semver: ## Compare the public API with the newest release on crates.io (advisory in CI)
	cargo semver-checks check-release

vendored-pin: ## Check the vendored core submodule matches the pin in rayforce-sys/build.rs
	./scripts/check-vendored-pin.sh

# ALLOW_DIRTY=1 checks a working tree. The release workflow leaves it unset,
# so a release from a dirty tree fails before publishing.
packaged-crate: ## Check the packaged rayforce-sys carries the vendored core; ALLOW_DIRTY=1 for a working tree
	./scripts/check-packaged-crate.sh $(if $(ALLOW_DIRTY),--allow-dirty)

test-scripts: ## Test the release scripts in scratch repositories, offline
	./scripts/test-release.sh

# The gate: every target ci.yml and docs.yml require of a pull request, in one
# run. In a serial run, the checks that build no Rust come first, so a broken
# docs link or a dependency deny.toml refuses fails before the Rust build. The
# debug core's leg runs last, after every release build: build.rs rebuilds the
# archive whenever the flavour changes.
ci: ALLOW_DIRTY = 1
# On a pull request, ci.yml's deny job reports advisories without requiring
# them, so a new advisory does not fail the gate; `make deny` still checks them.
# `make ci DENY_CHECKS=...` on the command line overrides the list below.
ci: DENY_CHECKS = bans licenses sources
ci: vendored-pin test-scripts docs-build deny check test msrv miri packaged-crate ## The gate: every target CI requires of a pull request
	$(MAKE) test-features
	$(MAKE) test CORE=debug

# The docs site's config, exported to every recipe. docs and docs-build pass it
# to mkdocs; scripts/check-guide.sh reads the folder that holds it.
export MKDOCS_YML := docs/mkdocs.yml
# mkdocs runs from docs/.venv, which scripts/docs-venv.sh makes and keeps.
MKDOCS = bin="$$(./scripts/docs-venv.sh)" && "$$bin/mkdocs"
docs: ## Serve the docs site locally
	$(MKDOCS) serve -f $(MKDOCS_YML)

docs-build: ## Build the docs site, failing on any warning, as CI does
	$(MKDOCS) build --strict -f $(MKDOCS_YML)

bump-core: ## Move the vendored core: REF=v3.6.0, or REF=<commit> VERSION=<newest release it contains>
	./scripts/bump-core.sh "$(REF)" "$(VERSION)"

# VERSION reaches the scripts through the environment, as typed: in a
# recipe's text make would expand a `$` in it, and the shell a backquote or quote.
check-guide release: export RELEASE_VERSION = $(value VERSION)
check-guide: ## Refuse VERSION off the release grammar, or a stable VERSION whose docs site at REF names a pre-release
	./scripts/check-guide.sh "$$RELEASE_VERSION" "$(REF)"

release: ## Step 1 of a release: open the pull request into dev that sets VERSION=X.Y.Z
	./scripts/release-pr.sh "$$RELEASE_VERSION"

ship: ## Step 2, once dev carries the version: open the dev -> master pull request; its merge publishes
	git fetch --quiet origin dev
	@v="$$(git show origin/dev:Cargo.toml | sed -n 's/^version = "\(.*\)"$$/\1/p' | head -1)"; \
	if git ls-remote --exit-code --tags origin "refs/tags/$$v" > /dev/null; then \
	  echo "dev is at $$v, which is released; run 'make release VERSION=...' and merge its pull request first" >&2; exit 1; \
	fi; \
	gh pr create --base master --head dev --title "$$v" \
	  --body "Releases $$v: the merge publishes both crates to crates.io, tags the commit and creates the GitHub Release from the changelog section. Merge with a merge commit, not a squash."
