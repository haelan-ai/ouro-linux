# SPDX-License-Identifier: MPL-2.0
.DEFAULT_GOAL := check
NATURL_BUILD_HOME ?= $(firstword $(wildcard ../../naturl-build-system ../../../code/naturl-build-system))
TEST_TARGETS := --lib --bins --tests
export PATH := $(HOME)/.elan/bin:$(PATH)
ifneq ($(wildcard $(NATURL_BUILD_HOME)/make/cargo.mk),)
include $(NATURL_BUILD_HOME)/make/cargo.mk
else
.PHONY: lint test
LOCAL_ARGS = $(CARGO_FLAGS) $(if $(filter 1,$(NO_DEFAULT_FEATURES)),--no-default-features) $(if $(FEATURES),--features "$(FEATURES)")
lint:
	cargo clippy --locked $(LOCAL_ARGS) --all-targets -- -D warnings
test:
	cargo test --locked $(LOCAL_ARGS) $(TEST_TARGETS) --no-fail-fast -- $(TEST_ARGS)
endif

# This binary binds exactly one record source. The workload opts in to an
# existing private archive. Ordinary tests never discover a user's data.
.PHONY: mcp proofs compare workload check
mcp:
	cargo build --locked $(CARGO_FLAGS) $(if $(filter 1,$(NO_DEFAULT_FEATURES)),--no-default-features) --bin ouro-mcp
proofs:
	@mkdir -p "$(CURDIR)/target/proofs"
	cd proofs && export LEAN_PATH="$(CURDIR)/target/proofs" && \
	lean -j1 -DwarningAsError=true -o "$$LEAN_PATH/ReadOnly.olean" ReadOnly.lean && \
	"$$(elan which leanchecker)" --verbose ReadOnly && lean -j1 --run Audit.lean ReadOnly && \
	lean -j1 --run Cases.lean > "$$LEAN_PATH/tools.tsv"
compare: proofs
	TOOL_CASES="$(CURDIR)/target/proofs/tools.tsv" cargo test --locked --no-default-features --bin ouro-mcp published_tools -- --exact
workload:
	@test -n "$$RECALL_DIRECTORY" && test -n "$$RECALL_SOURCE" && test -n "$$RECALL_LITERAL" || { echo "Set RECALL_DIRECTORY, RECALL_SOURCE and RECALL_LITERAL"; exit 1; }
	cargo test --locked --no-default-features --features workload --test client explicit_local_archive_survives_a_fresh_process -- --ignored --exact --nocapture
check: lint test compare
