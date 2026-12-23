# SPDX-License-Identifier: MPL-2.0

# The terminal owns one binary. Linux packages that same binary for its
# release and tests. Neither the host library nor the node links it.
.DEFAULT_GOAL := cli
export CARGO_TARGET_DIR := $(CURDIR)/target
export PATH := $(HOME)/.elan/bin:$(PATH)
CLI := $(shell sed -n 's/^CLI = "\(.*\)"/\1/p' ../.cargo/config.toml)
PROOFS := $(CURDIR)/target/proofs

# Share the Rust targets when the development build system is available.
# Source checkouts also work with just the published Rust and Lean tools.
NATURL_BUILD_HOME ?= $(firstword $(wildcard ../../naturl-build-system ../../../code/naturl-build-system))
TEST_TARGETS := --bins --tests
ifneq ($(wildcard $(NATURL_BUILD_HOME)/make/cargo.mk),)
include $(NATURL_BUILD_HOME)/make/cargo.mk
else
.PHONY: lint test
lint:
	cargo clippy --locked --all-targets -- -D warnings
test:
	cargo test --locked $(TEST_TARGETS) --no-fail-fast --profile "$(or $(TEST_PROFILE),dev)"
endif

.PHONY: cli check fmt format unit-test nightly lock proofs compare parity
cli:
	cargo build --locked --release --bin "$(CLI)"
fmt:
	cargo fmt --all
format:
	cargo fmt --all --check
check: format lint unit-test compare
unit-test: test
nightly:
	HARNESS_CASES=$(or $(CASES),50000) cargo test --locked --release
# Refresh the local workspace graph after a path package moves. Keep the
# existing package versions. Normal builds and checks use locked inputs.
lock:
	cargo tree --offline --manifest-path "$(or $(CARGO_MANIFEST),Cargo.toml)" --depth 0

# Both sides of the comparison must write fresh output. A missing Rust
# test otherwise looks like a successful run of a filtered test suite.
proofs:
	@mkdir -p "$(PROOFS)"
	cd proofs && lean -o "$(PROOFS)/Dispatch.olean" Dispatch.lean
	cd proofs && LEAN_PATH="$(PROOFS)" lean --run Cases.lean > "$(PROOFS)/dispatch.lean.tsv"
compare: proofs
	@set -eu; \
	out=$$(mktemp -d "$(PROOFS)/run.XXXXXXXX"); \
	DISPATCH_OUT="$$out/dispatch.rust.tsv" cargo test --locked --bin "$(CLI)" others::tests::dispatch_cases -- --exact; \
	cmp "$(PROOFS)/dispatch.lean.tsv" "$$out/dispatch.rust.tsv"; \
	cp "$$out/dispatch.rust.tsv" "$(PROOFS)/dispatch.rust.tsv"; \
	echo "Rust and Lean agree on $$(( $$(wc -l < "$$out/dispatch.rust.tsv") - 1 )) routing decisions."
# Compare every invocation to an independently supplied executable.
parity:
	@test -n "$(OLD_CLI)" && test -x "$(OLD_CLI)" || { echo "Set OLD_CLI to a previous executable." >&2; exit 1; }
	OLD_CLI="$(abspath $(OLD_CLI))" cargo test --locked --test terminal

# Exercise the process tests against a supplied executable alone. This
# also works when the current workspace cannot compile. The tests use
# only the standard library and the path Cargo normally gives them.
.PHONY: baseline
baseline:
	@test -x "$(OLD_CLI)" || { echo "Set OLD_CLI to a previous executable." >&2; exit 1; }
	@mkdir -p target
	CLI="$(CLI)" CLI_VARIABLE="$(shell echo $(CLI) | tr a-z A-Z)" CARGO_BIN_EXE_$(CLI)="$(abspath $(OLD_CLI))" rustc --edition 2024 --test tests/terminal.rs -o target/baseline
	env -u OLD_CLI target/baseline $(TEST)
