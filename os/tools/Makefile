# SPDX-License-Identifier: MPL-2.0

# Local development's tasks, by name: `make` lists them. Each is a thin
# wrapper over `cargo xtask` or cli, and prints what it runs. The
# examples are cli's own commands, as an organization runs them; they
# are here to copy, and `cli --help` has the rest.
#
# Settings: ENV, the development environment (dev unless set): a folder,
# target/env/ENV, laid out as a person's ~/.cli is, which make points
# cli at (CLI_HOME), so development runs cli's own steps and
# never touches your home. In it, organizations/ORGANIZATION (dev unless
# set, as CLI_ORGANIZATION) is the organization `make org` founds
# once, its ceremony's public/ and private/, with your credentials
# (CREDENTIALS) and signer (SIGNER), which cli finds there itself, the
# nodes it has pinned, and releases/, the releases it has stamped
# (RELEASE, the one `make node` installs); node/ is the node, its DISK;
# build/ is what xtask builds for it. `make reset` forgets the node,
# `make reset-env` the whole environment, and `make env` prints the
# settings for a shell, to run cli by hand in it.
# EXTENSIONS, packed extensions (`cli extension pack`) the stamp adds,
# spaces between them, each of whose plugins it shows you to accept;
# ACCEPT=yes accepts them without asking, the cli's own --yes, where no
# one is at a terminal (any other value stops make);
# RELEASES, the folder `make release` builds into, target/releases unless
# set (the environment's targets use BUILD/releases);
# NODE_FORWARD, in the environment, ports make boot forwards from this
# computer's loopback to the node's own, such as 8080:80;
# MODEL, a published model to load and chat with (cargo xtask models
# lists them);
# NAME, a published model for `models` to fetch;
# SCENARIOS, which integration scenarios to run (all unless set; `make
# scenarios` lists them); QUALIFY, the model `make qualify` qualifies;
# CASES, the config harness's cases per property in `make nightly`.
# XTASK_WORK, in the environment, keeps a task's keys, images and disks in
# another directory (run's are in target/run), as CI does.

ENV ?= dev
ORGANIZATION ?= dev
ENV_DIR := target/env/$(ENV)
ORGANIZATION_DIR := $(ENV_DIR)/organizations/$(ORGANIZATION)
CEREMONY := $(ORGANIZATION_DIR)
CREDENTIALS ?= $(ORGANIZATION_DIR)/admin.pki
SIGNER ?= $(ORGANIZATION_DIR)/admin.signer.pki
RELEASE ?= $(ORGANIZATION_DIR)/releases/boot.tar
NODE_DIR := $(ENV_DIR)/node
DISK ?= $(NODE_DIR)/node.img
BUILD := $(ENV_DIR)/build
MODEL ?= smollm2-135m
# The CLI's name, as the build gives it (../.cargo/config.toml's CLI): its
# program, and its variables' prefix, the same in capitals.
CLI := $(shell sed -n 's/^CLI = "\(.*\)"/\1/p' ../.cargo/config.toml)
CLI_VARIABLE := $(shell echo '$(CLI)' | tr '[:lower:]' '[:upper:]')
PROGRAM := target/release/$(CLI)
# Only packaging and terminal checks need the separate executable. Linux
# and other clients link the host library without a command parser.
TERMINAL := ../cli
TERMINAL_MAKE = $(MAKE) --no-print-directory -C "$(TERMINAL)"
# The development node's disk and memory: room and memory enough for a model
# of a few billion parameters, such as Llama 3.2 3B.
SIZE ?= 8GiB
MEMORY ?= 6G
export $(CLI_VARIABLE)_HOME := $(abspath $(ENV_DIR))
export $(CLI_VARIABLE)_ORGANIZATION := $(ORGANIZATION)
# xtask, for the environment: its builds in BUILD, signed for its
# organization.
XTASK_ENV := XTASK_WORK="$(BUILD)" XTASK_CEREMONY="$(CEREMONY)"
# The environment's project, where its ceremony made one (cli project
# ceremony, into ENV_DIR/project): its release key signs the releases built
# for the environment, and the organization stamps them.
ENV_PROJECT := $(ENV_DIR)/project
PROJECT_ENV = $(shell test -f "$(ENV_PROJECT)/public/fingerprints" && echo 'XTASK_PROJECT="$(ENV_PROJECT)"')
# The release's version, one definition for the release target, the cli
# it copies beside the releases, and what stamps and installs them: git's
# (git describe of the newest v tag, -dirty with uncommitted changes), or
# dev- and the commit's start before the first v tag. xtask names the
# releases by it (XTASK_VERSION).
VERSION := $(shell tools/version)
ifneq ($(filter-out yes,$(ACCEPT)),)
$(error ACCEPT is yes or unset, not "$(ACCEPT)": ACCEPT=yes accepts the added programs without asking)
endif
# The file name uses a slug. A nested make inherits Cargo's DISTRIBUTION
# for the CLI and must pass that human-readable name through unchanged.
DISTRIBUTION_SLUG := $(shell sed -n 's/^DISTRIBUTION = "\(.*\)"/\1/p' ../.cargo/config.toml | tr '[:upper:] ' '[:lower:]-')
OS := $(shell uname -s | tr '[:upper:]' '[:lower:]')
ARCH := $(shell uname -m | sed 's/aarch64/arm64/')
# What the release target builds, by name: QEMU's generic release, and the
# cli beside it, which stamps and installs it, never one found on the PATH.
# RELEASES, the folder the release target builds into: target/releases
# unless set, its parent the folder xtask works in. The environment's
# targets build into their own, BUILD/releases, so a release its test
# project signed, and the cli beside it, never share a path with a real
# one.
RELEASES ?= target/releases
ifneq ($(notdir $(RELEASES)),releases)
$(error RELEASES is a folder named releases, not "$(RELEASES)": xtask writes into its parent's releases/)
endif
GENERIC := $(BUILD)/releases/$(DISTRIBUTION_SLUG)-qemu-$(VERSION)-arm64.tar
RELEASED_CLI := $(abspath $(BUILD)/releases/$(CLI)-$(OS)-$(VERSION)-$(ARCH))
# make release PROJECT=<folder>: the releases signed with the release key
# of the project there, as its maintainer builds them (cli project
# ceremony made it), and not stamped, which is an organization's. It must
# be given: make release refuses without it.
ifdef PROJECT
RELEASE_ENV := XTASK_PROJECT="$(PROJECT)"
RELEASE_CHECK := @test -f "$(PROJECT)/public/fingerprints" || { echo "$(PROJECT) holds no project's ceremony"; exit 1; }
else
# A release is signed with a project's release key, named, never xtask's
# development keys by default.
RELEASE_CHECK := @{ echo "make release needs PROJECT=<the project's folder>, such as PROJECT=\$$HOME/.$(CLI)/project: a release is signed with its project's release key, never with development keys"; exit 1; }
endif

# The crates that build only for the node (they need syscall, Linux on
# arm64) or for the GPU: every other crate's tests run on this computer, a
# new crate's included without being listed.
NODE_ONLY := syscall boot console devices gpu holdout init kernel luks node state trust cuda install client crash
HOST_LINT := -p xtask -p yaml -p store -p controller -p config -p envelope -p dhcp -p mdns -p ntp -p gguf -p grammar -p models \
	-p tokenizer -p transformer -p host -p churn -p harness -p gpt -p layout -p release -p attest -p pki \
	-p tpm -p efi -p journal -p offload -p screen -p wizard -p view -p stub -p chunks -p checks -p fetch \
	-p protocol -p platform -p controllers
NODE_LINT := -p init -p state -p api -p devices -p boot -p network -p time@0.1.0 \
	-p node -p kernel -p orphans -p mirror -p nameserver -p timeserver \
	-p client -p holdout -p crash -p reboot -p resident -p duty -p store -p controller -p config -p syscall \
	-p volumes -p console -p recovery -p unseal -p inference -p trust -p tee -p loader -p members -p holdings -p carrier -p install \
	-p hello -p facts -p lookup

.DEFAULT_GOAL := help
.PHONY: help org env reset-env smoke-boot baseline signer check boundary layers lint fmt unit-test smoke-test integration-test penetration-test scenarios nightly qualify probes kernel programs initramfs \
	boot try jetson board cuda release upgrade models model chat cli ceremony stamp credentials install node reset clean

help: ## List every task.
	@printf 'usage: make <task> [DISK=...] [RELEASE=...] [CEREMONY=...] [PROJECT=...]\n\n'
	@awk 'BEGIN {FS = ":.*## "} /^## / {printf "\n%s\n", substr($$0, 4)} \
		/^[a-z-]+:.*## / {printf "  %-17s %s\n", $$1, $$2}' $(MAKEFILE_LIST)

## Building

programs: ## Build init and the node's programs.
	cargo xtask programs

initramfs: ## Pack the programs into target/initramfs.cpio.
	cargo xtask initramfs

kernel: ceremony ## Build the environment's release as a person does: the release target, narrowed to QEMU's board, signed with the environment's own project (the one org made with the cli), into the environment's own BUILD/releases, never target/releases.
	$(MAKE) release PROJECT="$(abspath $(ENV_PROJECT))" BOARDS=qemu RELEASES="$(BUILD)/releases"

jetson: ## Build a disk image for the Jetson Orin Nano devkit: target/jetson-disk.img.
	cargo xtask jetson
# The machines a release is built for: each board in src/machine/boards/ unless
# BOARDS names some (BOARDS=spark), QEMU's through the kernel's own build
# (its release is boot).
TOOLS_CLI := $(abspath $(RELEASES)/$(CLI)-$(OS)-$(VERSION)-$(ARCH))
# The release and the VM harness both use this exact copy of the CLI.
define copy_cli
	@$(MAKE) --no-print-directory cli >&2
	@mkdir -p "$(RELEASES)"
	cp target/release/$(CLI) "$(TOOLS_CLI)"
endef

.PHONY: release-cli
release-cli:
	$(copy_cli)
	@printf '%s\n' "$(TOOLS_CLI)"

# For a staged copy, take VERSION from tools/version, SOURCE_DATE_EPOCH
# from git log -1 --format=%ct and COMMIT_TIME from
# TZ=UTC git log -1 --format=%cd --date=format-local:'%a %b %e %H:%M:%S UTC %Y'
# in the original checkout. Carry the printed SHA-256 independently of
# HANDOFF. Use a trusted XTASK in that original checkout to review and
# sign. All paths must be absolute. HANDOFF and RELEASE are new files.
.PHONY: release-tool test-handoff prepare-release check-release sign-release
release-tool: ## Build the release tool on the builder, into target/release/xtask.
	cargo build --release --locked --offline -p xtask

test-handoff: ## Check the unsigned release handoff without any keys.
	cargo test --locked --offline -p xtask --bin xtask -- handoff::tests

prepare-release: release-tool ## Build an unsigned HANDOFF for BOARD with VERSION, SOURCE_DATE_EPOCH and COMMIT_TIME from the source checkout.
	@test "$(origin VERSION)" = "command line" && test -n "$$SOURCE_DATE_EPOCH" && test -n "$$COMMIT_TIME" && test -z "$$PROJECT" || { echo "supply VERSION, SOURCE_DATE_EPOCH and COMMIT_TIME, without PROJECT"; exit 1; }
	CARGO_NET_OFFLINE=true XTASK_WORK="$(CURDIR)/target/prepare" target/release/xtask prepare-release

check-release: ## Verify BOARD, HANDOFF and SHA256 with a trusted XTASK, without keys.
sign-release: ## Repeat check-release and sign with PROJECT into a new RELEASE file.
check-release sign-release:
	@test "$(origin SHA256)" = "command line" && test "$(origin XTASK)" = "command line" && test "$${XTASK#/}" != "$$XTASK" || { echo "supply SHA256 and an absolute XTASK path"; exit 1; }
	@if test "$@" = sign-release; then test "$(origin PROJECT)" = "command line" && test "$(origin RELEASE)" = "command line" || { echo "supply PROJECT and RELEASE"; exit 1; }; fi
	env -u $(CLI_VARIABLE)_HOME -u $(CLI_VARIABLE)_ORGANIZATION -u CARGO CARGO_NET_OFFLINE=true "$$XTASK" "$@"

BOARDS := $(notdir $(wildcard src/machine/boards/*))

# Whether PROJECT names a project, before anything is built.
.PHONY: project
project:
	$(RELEASE_CHECK)

release: project ## Build the CLI and every board's release, or only those BOARDS names (BOARDS=spark), generic and unstamped, its manifests signed with the release key of the project in PROJECT, which it needs (PROJECT=<its folder>), not stamped, into RELEASES (target/releases unless set), each named for what it is: <cli>-<os>-<version>-<arch> and <distribution>-<board>-<version>-arm64.tar (qemu's from the kernel's build), the version tools/version's (git describe of the newest v tag, or dev- and the commit's start before one). Stamping is the CLI's, release stamp, as a person runs it.
	$(copy_cli)
	for board in $(BOARDS); do \
		if [ "$$board" = qemu ]; then $(RELEASE_ENV) XTASK_WORK="$(abspath $(RELEASES)/..)" XTASK_VERSION="$(VERSION)" cargo xtask kernel || exit 1; \
		else $(RELEASE_ENV) XTASK_WORK="$(abspath $(RELEASES)/..)" XTASK_VERSION="$(VERSION)" cargo xtask board $$board || exit 1; fi; \
	done
	@echo "Built:"
	@echo "  $(RELEASES)/$(CLI)-$(OS)-$(VERSION)-$(ARCH)"
	@for board in $(BOARDS); do echo "  $(RELEASES)/$(DISTRIBUTION_SLUG)-$$board-$(VERSION)-arm64.tar"; done

.PHONY: sources
sources: ## The sources a published release carries beside its images, as the licenses of what the images hold ask, into RELEASES: the kernel's and its modules', and the CUDA extension's glibc and GCC's, each file as its publisher released it and the build pins it.
	@mkdir -p "$(RELEASES)"
	docker buildx build --target sources --output "type=tar,dest=$(RELEASES)/$(DISTRIBUTION_SLUG)-kernel-sources-$(VERSION).tar" src/machine/kernel
	docker buildx build --target sources --output "type=tar,dest=$(RELEASES)/$(DISTRIBUTION_SLUG)-cuda-sources-$(VERSION).tar" src/inference/cuda

board: ## Build a board's image and disk, BOARD=<name> (src/machine/boards/<name>): target/<name>.efi and target/<name>-disk.img.
ifdef BENCHMARK_ROOT
	@test "$(origin BENCHMARK_ROOT)" = "command line" && test "$(BOARD)" = spark
	cargo xtask board spark --benchmark "$(BENCHMARK_ROOT)"
else
	cargo xtask board $(BOARD)
endif

# The board declaration selects the driver and matching helper libraries.
cuda: ## Build the unsigned CUDA extension for BOARD=spark or BOARD=jetson.
ifdef BENCHMARK_ROOT
	@test "$(BOARD)" = spark
	cargo xtask cuda spark --check-benchmark "$(BENCHMARK_ROOT)"
ifdef STAGING_RELEASE
	cargo test --locked --offline -j1 -p xtask --test receiver -- stamped_release --ignored --exact --nocapture --test-threads=1
endif
else ifeq ($(CUDA_BENCHMARK),llama.cpp)
	@test "$(origin CUDA_BENCHMARK)" = "command line" && test "$(BOARD)" = spark || { echo "Explicitly select the Spark reference"; exit 1; }
	cargo xtask cuda spark --benchmark
else
	@test -z "$(CUDA_BENCHMARK)" || { echo "Unknown CUDA benchmark"; exit 1; }
	cargo xtask cuda "$(BOARD)"
endif

models: ## Fetch the pinned test model, or the published NAME (smollm2-135m, smollm2-1.7b, llama3.2-3b), into target/models.
	cargo xtask models $(NAME)

probes: ## Build the eBPF probes the loader loads, in Docker: target/probes.
	cargo xtask probes

## Testing, by type: unit and smoke tests on every change (check), integration and penetration tests on merge, the rest nightly, qualify for a model

check: lint boundary layers wants unit-test foundation smoke-test ## Check the source, declarations, unit tests, proofs, comparison cases and smoke boot.

layers: ## Check dependency direction through protocol to Ouro and std, and keep machine code out of the record model.
	cargo xtask layers

wants: ## Every read and wait in the tree's declarations has its producer, nothing is produced twice and no waits loop.
	cargo xtask wants

boundary: ## The open core stands without its products: no file names another distribution, and none names inside, or holds the words of, a product PRODUCTS names (its folders, spaces between).
	cargo xtask boundary $(PRODUCTS)

lint: ## Check the formatting, and run clippy over the host's crates, the node's, the UEFI stub and the GPU helper, warnings as errors.
	$(TERMINAL_MAKE) format lint
	cargo fmt --all --check
	for probes in $(sort $(wildcard plugins/*/probes src/*/*/probes src/*/*/*/probes examples/plugins/*/probes)); do (cd $$probes && cargo fmt --all --check) || exit 1; done
	cargo clippy $(HOST_LINT) --all-targets -- -D warnings
	cargo clippy -p state --bin config --tests -- -D warnings
	cargo clippy -p network -p time@0.1.0 -p inference -p volumes -p tee -p members -p holdings --lib --tests -- -D warnings
	cargo clippy $(NODE_LINT) --release --target aarch64-unknown-linux-musl -- -D warnings
	cargo clippy -p stub --release --target aarch64-unknown-uefi -- -D warnings
	cargo clippy -p gpu -p cuda -p syscall --target aarch64-unknown-linux-gnu -- -D warnings

fmt: ## Format the code, as lint checks it.
	$(TERMINAL_MAKE) fmt
	cargo fmt --all
	for probes in $(sort $(wildcard plugins/*/probes src/*/*/probes src/*/*/*/probes examples/plugins/*/probes)); do (cd $$probes && cargo fmt --all) || exit 1; done

unit-test: ## Unit tests: every crate's but the node's own, on this computer, and those that need Linux's kernel (LUKS2, dm-crypt) in a container.
	cargo test --workspace $(addprefix --exclude ,$(NODE_ONLY))
	cargo test -p state --bin config
	cargo xtask linux-tests
	$(TERMINAL_MAKE) unit-test compare

smoke-test: ## Smoke test: `make org node` itself, from nothing, in an environment of its own, smoke, then that node booted: ready on its own signed first config, only its release's programs, a signed apply, cli verify.
	rm -rf target/env/smoke
	$(MAKE) node smoke-boot ENV=smoke SIZE=1GiB

baseline: ## Keep this tree's boot release, CLI and test credentials for retained-upgrade and from-baseline.
	rm -rf target/baseline
	XTASK_WORK=target/baseline cargo xtask kernel
	$(MAKE) -s release-cli RELEASES=target/baseline/releases
	cp "target/baseline/releases/$(CLI)-$(OS)-$(VERSION)-$(ARCH)" "target/baseline/$(CLI)"
	$(CLI_VARIABLE)_HOME="$(abspath target/baseline/home)" target/baseline/$(CLI) organization credentials \
		--organization "$(abspath target/baseline/ceremony)" --permit all admin "$(abspath target/baseline/admin.pki)"
	$(CLI_VARIABLE)_HOME="$(abspath target/baseline/home)" target/baseline/$(CLI) organization signer \
		--organization "$(abspath target/baseline/ceremony)" admin "$(abspath target/baseline/admin.signer.pki)"

smoke-boot:
	$(PROJECT_ENV) $(XTASK_ENV) XTASK_VERSION="$(VERSION)" XTASK_RELEASE_CLI="$(RELEASED_CLI)" cargo xtask smoke "$(DISK)" "$(RELEASE)"

integration-test: ## Integration tests: boot a node in QEMU, then each scenario (or SCENARIOS) on a copy of it, side by side by default. Set XTASK_JOBS=1 for one at a time.
	cargo xtask run $(SCENARIOS)

scenarios: ## List the integration scenarios.
	cargo xtask run --list

penetration-test: ## Penetration tests: the node attacked from outside, in QEMU (the API's door, permissions, signers, tampered and forged images, Secure Boot off, a wrong cluster key); also part of integration-test.
	cargo xtask run tamper insecure cluster penetration

nightly: ## Nightly tests: the config harness at 50000 cases, and the tests that need a real model or the internet.
	$(TERMINAL_MAKE) nightly
	HARNESS_CASES=$(or $(CASES),50000) cargo test --release -p harness -p network -p time@0.1.0 -p inference -p host
	cargo xtask run model-fetch
	cargo test --release -p transformer -p inference -- --ignored tells_the_story_llama2c_tells fetches_over_https_from_a_model_hub

qualify: ## Compare QUALIFY with llama.cpp, export TRACE_OUT, or replay Nano TRACE_IN against VERIFY_NODE with optional BENCHMARK_OUT.
	cargo xtask models --check "$(or $(QUALIFY),llama3.2-3b)"

## A local node to try things on, in QEMU

org: ceremony credentials signer ## Found the environment's organization, once: its key ceremony, your credentials and your signer; what's there stays.

node: org kernel stamp install ## A node from the organization: its release built, stamped and installed on DISK, through the examples below; then make boot. make smoke-test runs this very recipe.

boot: ## Run DISK in QEMU if it exists (make node installs it), else a disk of its own; Ctrl-A X stops it.
	if [ -f "$(DISK)" ]; then $(XTASK_ENV) NODE_MEMORY=$(MEMORY) cargo xtask boot "$(DISK)"; else NODE_MEMORY=$(MEMORY) cargo xtask boot; fi

try: org ## Boot the same image, of the environment's organization, on a throwaway disk and a free port.
	$(XTASK_ENV) cargo xtask try

env: ## Build cli and print the environment's settings for a shell (eval it), so the cli you run by hand is this tree's, in this environment.
	@$(MAKE) --no-print-directory -s cli >&2
	@echo 'export PATH="$(abspath target/release):$$PATH"'
	@echo 'export $(CLI_VARIABLE)_HOME="$($(CLI_VARIABLE)_HOME)"'
	@echo 'export $(CLI_VARIABLE)_ORGANIZATION="$($(CLI_VARIABLE)_ORGANIZATION)"'

reset: ## Start the node over: forget its disk and the organization's pin of it; the organization stays (cargo's builds too).
	rm -rf "$(NODE_DIR)" "$(ORGANIZATION_DIR)/known_nodes"

reset-env: ## Forget the whole environment: its organization's keys, credentials, signer, releases and pins, its node and its builds.
	rm -rf "$(ENV_DIR)"

clean: ## Remove what the build made (cargo's target directory), keys and disks included.
	cargo clean

## Examples: cli, as an organization runs it

cli: ## Build the terminal and publish it at target/release/<its name>.
	@$(TERMINAL_MAKE) cli >&2
	@mkdir -p target/release
	@set -eu; file=$$(mktemp "$(PROGRAM).XXXXXXXX"); \
	trap 'test ! -f "$$file" || rm "$$file"' EXIT; \
	cp "$(TERMINAL)/target/release/$(CLI)" "$$file"; \
	chmod 755 "$$file"; mv "$$file" "$(PROGRAM)"

ceremony: cli ## Run the key ceremony into CEREMONY, or show the one there: the environment's project first (cli project ceremony), whose releases it trusts, unless the organization is there.
	test -f "$(CEREMONY)/public/fingerprints" || $(PROGRAM) project ceremony
	$(PROGRAM) organization ceremony "$(CEREMONY)"

stamp: cli kernel ## Stamp the release with the ceremony's keys, and EXTENSIONS, as RELEASE: the newest QEMU release the release target built, filed with the cli it built beside it and stamped by its board's name, as a person does.
	"$(RELEASED_CLI)" release add "$(GENERIC)"
	"$(RELEASED_CLI)" release stamp --organization "$(CEREMONY)" $(foreach extension,$(EXTENSIONS),--extension "$(extension)") $(if $(filter yes,$(ACCEPT)),--yes) qemu "$(RELEASE)"

signer: cli ceremony ## Make SIGNER, the admin's signer of config, from the ceremony's config CA, unless it's there; cli signs applies with it.
	test -f "$(SIGNER)" || $(PROGRAM) organization signer --organization "$(CEREMONY)" admin "$(SIGNER)"

credentials: cli ceremony ## Make the admin's credentials, every permission, CREDENTIALS, from the access CA, unless they're there.
	test -f "$(CREDENTIALS)" || $(PROGRAM) organization credentials --organization "$(CEREMONY)" --permit all admin "$(CREDENTIALS)"

install: cli stamp org ## Install RELEASE as a node on DISK, laid out for its board, with its .auth files beside it, with the cli the release built.
	"$(RELEASED_CLI)" node install --organization "$(CEREMONY)" --size "$(SIZE)" "$(RELEASE)" "$(DISK)"

upgrade: cli ## Send RELEASE, a stamped release, to the running node and follow the reboot into it.
	$(PROGRAM) upgrade "$(RELEASE)"

model: cli ## Have the running node fetch and load the published MODEL (smollm2-135m unless set); it adds that model, leaving the node's others.
	mkdir -p target/models
	cargo xtask models --document "$(MODEL)" > "target/models/$(MODEL).yaml"
	$(PROGRAM) apply "target/models/$(MODEL).yaml"

chat: cli ## Chat with the running node's MODEL (smollm2-135m unless set); Ctrl-D ends it.
	$(PROGRAM) model chat "$(MODEL)"

# An independent model supplies the expected decisions. Use a new folder
# on each run so no output from an earlier, successful run can pass.
.PHONY: rollback
rollback: ## Check upgrades and rollback against the latest trusted records.
	@set -eu; \
	export PATH="$$HOME/.elan/bin:$$PATH"; \
	mkdir -p "$(CURDIR)/target/rollback"; \
	out=$$(mktemp -d "$(CURDIR)/target/rollback/run.XXXXXXXX"); \
	echo "Rollback output in $$out"; \
	export LEAN_PATH="$$out"; \
	(cd proofs && lean -o "$$out/Requests.olean" Requests.lean && lean -o "$$out/Split.olean" Split.lean && lean -o "$$out/Rollback.olean" Rollback.lean) > "$$out/axioms.txt" || { cat "$$out/axioms.txt"; exit 1; }; \
	cat "$$out/axioms.txt"; \
	if grep -Eq 'sorryAx|ofReduceBool|ofReduceNat' "$$out/axioms.txt"; then exit 1; fi; \
	(cd proofs && lean --run RollbackCases.lean > "$$out/lean.tsv"); \
	ROLLBACK_OUT="$$out/rust.tsv" cargo test --locked -p store --lib split::tests::rollback::; \
	test "$$(wc -l < "$$out/rust.tsv")" -eq 97; \
	diff -u "$$out/lean.tsv" "$$out/rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/rust.tsv") - 1)) decisions."

.PHONY: split
split: ## Check a reversible split against the original request evidence.
	@set -eu; \
	export PATH="$$HOME/.elan/bin:$$PATH"; \
	mkdir -p "$(CURDIR)/target/split"; \
	out=$$(mktemp -d "$(CURDIR)/target/split/run.XXXXXXXX"); \
	echo "Split output in $$out"; \
	export LEAN_PATH="$$out"; \
	(cd proofs && lean -o "$$out/Requests.olean" Requests.lean && lean -o "$$out/Split.olean" Split.lean) > "$$out/axioms.txt" || { cat "$$out/axioms.txt"; exit 1; }; \
	cat "$$out/axioms.txt"; \
	if grep -Eq 'sorryAx|ofReduceBool|ofReduceNat' "$$out/axioms.txt"; then exit 1; fi; \
	(cd proofs && lean --run SplitCases.lean > "$$out/lean.tsv"); \
	SPLIT_OUT="$$out/rust.tsv" cargo test --locked -p store --lib split::; \
	cargo test --locked -p store --lib server::split_views_preserve_the_writer_and_every_access_decision -- --exact; \
	test "$$(wc -l < "$$out/rust.tsv")" -eq 111; \
	diff -u "$$out/lean.tsv" "$$out/rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/rust.tsv") - 1)) decisions."

.PHONY: explicit
explicit: ## Compare authority before and after relabeling ordinary declarations.
	@set -eu; \
	export PATH="$$HOME/.elan/bin:$$PATH"; \
	mkdir -p "$(CURDIR)/target/explicit"; \
	out=$$(mktemp -d "$(CURDIR)/target/explicit/run.XXXXXXXX"); \
	echo "Explicit output in $$out"; \
	export LEAN_PATH="$$out"; \
	(cd proofs && lean -o "$$out/Requests.olean" Requests.lean && lean -o "$$out/Explicit.olean" Explicit.lean) > "$$out/axioms.txt" || { cat "$$out/axioms.txt"; exit 1; }; \
	cat "$$out/axioms.txt"; \
	if grep -Eq 'sorryAx|ofReduceBool|ofReduceNat' "$$out/axioms.txt"; then exit 1; fi; \
	(cd proofs && lean --run ExplicitCases.lean > "$$out/lean.tsv"); \
	EXPLICIT_OUT="$$out/rust.tsv" cargo test --locked -p store --lib server::explicit_contracts::explicit_decisions -- --exact; \
	diff -u "$$out/lean.tsv" "$$out/rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/rust.tsv") - 1)) decisions."

.PHONY: continuity
continuity: ## Check persistence and replay against Lean.
	@set -eu; \
	export PATH="$$HOME/.elan/bin:$$PATH"; \
	mkdir -p "$(CURDIR)/target/continuity"; \
	out=$$(mktemp -d "$(CURDIR)/target/continuity/run.XXXXXXXX"); \
	echo "Continuity output in $$out"; \
	(cd proofs && lean -o "$$out/Continuity.olean" Continuity.lean > "$$out/axioms.txt") || { cat "$$out/axioms.txt"; exit 1; }; \
	cat "$$out/axioms.txt"; \
	if grep -Eq 'sorryAx|ofReduceBool|ofReduceNat' "$$out/axioms.txt"; then exit 1; fi; \
	(cd proofs && LEAN_PATH="$$out" lean --run ContinuityCases.lean > "$$out/lean.tsv"); \
	CONTINUITY_OUT="$$out/rust.tsv" cargo test --locked -p store --lib tests::continuity_decisions; \
	diff -u "$$out/lean.tsv" "$$out/rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/rust.tsv") - 1)) decisions."; \
	(cd proofs && LEAN_PATH="$$out" lean --run ContinuityCases.lean handoff > "$$out/handoff.lean.tsv"); \
	HANDOFF_OUT="$$out/handoff.rust.tsv" cargo test --locked -p state --bin config proving::handoff_decisions; \
	diff -u "$$out/handoff.lean.tsv" "$$out/handoff.rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/handoff.rust.tsv") - 1)) upgrade checkpoints."; \
	(cd proofs && LEAN_PATH="$$out" lean --run ContinuityCases.lean installation > "$$out/install.lean.tsv"); \
	INSTALLATION_OUT="$$out/install.rust.tsv" cargo test --locked -p state --bin config proving::installation_decisions; \
	diff -u "$$out/install.lean.tsv" "$$out/install.rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/install.rust.tsv") - 1)) installation decisions."

.PHONY: addresses
addresses: ## Check address selection against Lean.
	@set -eu; \
	export PATH="$$HOME/.elan/bin:$$PATH"; \
	mkdir -p "$(CURDIR)/target/addresses"; \
	out=$$(mktemp -d "$(CURDIR)/target/addresses/run.XXXXXXXX"); \
	echo "Addresses output in $$out"; \
	(cd proofs && lean -o "$$out/Addresses.olean" Addresses.lean > "$$out/axioms.txt") || { cat "$$out/axioms.txt"; exit 1; }; \
	cat "$$out/axioms.txt"; \
	if grep -Eq 'sorryAx|ofReduceBool|ofReduceNat' "$$out/axioms.txt"; then exit 1; fi; \
	(cd proofs && LEAN_PATH="$$out" lean --run AddressCases.lean > "$$out/lean.tsv"); \
	ADDRESS_OUT="$$out/rust.tsv" cargo test --locked -p host --lib address::comparisons::address_decisions; \
	diff -u "$$out/lean.tsv" "$$out/rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/rust.tsv") - 1)) decisions."

.PHONY: telemetry
telemetry: ## Check observation discovery, series and probe outputs against Lean.
	@set -eu; \
	export PATH="$$HOME/.elan/bin:$$PATH"; \
	mkdir -p "$(CURDIR)/target/telemetry"; \
	out=$$(mktemp -d "$(CURDIR)/target/telemetry/run.XXXXXXXX"); \
	echo "Telemetry output in $$out"; \
	(cd proofs && lean -o "$$out/Telemetry.olean" Telemetry.lean > "$$out/axioms.txt") || { cat "$$out/axioms.txt"; exit 1; }; \
	cat "$$out/axioms.txt"; \
	if grep -Eq 'sorryAx|ofReduceBool|ofReduceNat' "$$out/axioms.txt"; then exit 1; fi; \
	(cd proofs && LEAN_PATH="$$out" lean --run TelemetryCases.lean > "$$out/lean.tsv"); \
	TELEMETRY_OUT="$$out/rust.tsv" cargo test --locked -p store --lib server::pilot::telemetry_decisions; \
	(cd proofs && LEAN_PATH="$$out" lean --run TelemetryCases.lean probes > "$$out/probes.lean.tsv"); \
	PROBE_OUT="$$out/probes.rust.tsv" cargo test --locked -p plugin --lib tests::probe_decisions; \
	diff -u "$$out/probes.lean.tsv" "$$out/probes.rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/probes.rust.tsv") - 1)) probes."; \
	diff -u "$$out/lean.tsv" "$$out/rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/rust.tsv") - 1)) decisions."

.PHONY: references
references: ## Check references, waits and installation checks against Lean.
	@set -eu; \
	export PATH="$$HOME/.elan/bin:$$PATH"; \
	mkdir -p "$(CURDIR)/target/references"; \
	out=$$(mktemp -d "$(CURDIR)/target/references/run.XXXXXXXX"); \
	echo "Reference output in $$out"; \
	(cd proofs && lean -o "$$out/References.olean" References.lean > "$$out/axioms.txt") || { cat "$$out/axioms.txt"; exit 1; }; \
	cat "$$out/axioms.txt"; \
	if grep -Eq 'sorryAx|ofReduceBool|ofReduceNat' "$$out/axioms.txt"; then exit 1; fi; \
	(cd proofs && LEAN_PATH="$$out" lean --run ReferenceCases.lean > "$$out/lean.tsv"); \
	REFERENCE_OUT="$$out/rust.tsv" cargo test --locked -p config --lib references::; \
	(cd proofs && LEAN_PATH="$$out" lean --run ReferenceCases.lean dependencies > "$$out/wants.lean.tsv"); \
	DEPENDENCY_OUT="$$out/wants.rust.tsv" cargo test --locked -p plugin --lib tests::dependency_decisions; \
	diff -u "$$out/wants.lean.tsv" "$$out/wants.rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/wants.rust.tsv") - 1)) dependencies."; \
	diff -u "$$out/lean.tsv" "$$out/rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/rust.tsv") - 1)) decisions."

.PHONY: requests
requests: ## Check request lifetimes and delegation against Lean.
	@set -eu; \
	export PATH="$$HOME/.elan/bin:$$PATH"; \
	mkdir -p "$(CURDIR)/target/requests"; \
	out=$$(mktemp -d "$(CURDIR)/target/requests/run.XXXXXXXX"); \
	echo "Request output in $$out"; \
	(cd proofs && lean -o "$$out/Requests.olean" Requests.lean > "$$out/axioms.txt") || { cat "$$out/axioms.txt"; exit 1; }; \
	cat "$$out/axioms.txt"; \
	if grep -Eq 'sorryAx|ofReduceBool|ofReduceNat' "$$out/axioms.txt"; then exit 1; fi; \
	(cd proofs && LEAN_PATH="$$out" lean --run RequestCases.lean > "$$out/lean.tsv"); \
	REQUEST_OUT="$$out/rust.tsv" cargo test --locked -p store --lib request::tests; \
	diff -u "$$out/lean.tsv" "$$out/rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/rust.tsv") - 1)) decisions."

.PHONY: pilot
pilot: ## Compare the proposed request and result views with the store and the Lean model on the host.
	@set -eu; \
	export PATH="$$HOME/.elan/bin:$$PATH"; \
	mkdir -p "$(CURDIR)/target/pilot"; \
	out=$$(mktemp -d "$(CURDIR)/target/pilot/run.XXXXXXXX"); \
	echo "Pilot output in $$out"; \
	(cd proofs && lean -o "$$out/Pilot.olean" Pilot.lean > "$$out/axioms.txt") || { cat "$$out/axioms.txt"; exit 1; }; \
	cat "$$out/axioms.txt"; \
	if grep -Eq 'sorryAx|ofReduceBool|ofReduceNat' "$$out/axioms.txt"; then exit 1; fi; \
	(cd proofs && LEAN_PATH="$$out" lean --run PilotCases.lean > "$$out/lean.tsv"); \
	PILOT_OUT="$$out" cargo test --locked -p xtask --test pilot; \
	cargo test --locked -p store --lib server::pilot; \
	diff -u "$$out/lean.tsv" "$$out/rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/rust.tsv") - 1)) decisions."

# Offline comparison runs the same encoder as the inference service. Only
# the host reference uses Transformers. Loading weights is always explicit.
.PHONY: encoder
PYTHON ?= python3
encoder: ## Test encoders, optionally against a pinned local BGE_DIR and on ARM64 with ENCODER_NODE=1.
	cargo test --locked --offline -p tokenizer -p transformer --lib
	cargo test --locked --offline -p store -p inference --lib
	cargo test --locked --offline -p state --bin config
	cargo clippy --locked --offline -p tokenizer -p transformer -p inference -p store --lib --tests -- -D warnings
ifeq ($(ENCODER_NODE),1)
	@test -f target/musl/usr/include/stdlib.h || { echo 'ENCODER_NODE needs cached ARM64 musl headers in target/musl' >&2; exit 1; }
	cargo clippy --locked --offline --target aarch64-unknown-linux-musl -p api -p inference -p state --bins -- -D warnings
endif
ifneq ($(strip $(BGE_DIR)),)
	@set -eu; mkdir -p target/encoder; \
	out=$$(mktemp -d "$(CURDIR)/target/encoder/run.XXXXXXXX"); echo "Encoder output in $$out"; \
	HF_HUB_OFFLINE=1 TRANSFORMERS_OFFLINE=1 "$(PYTHON)" tools/xtask/src/models/fidelity/encoder.py "$(abspath $(BGE_DIR))" "$$out"; \
	BGE_OUT="$$out" cargo test --locked --offline -p inference --lib encoder_fidelity::transformers -- --exact --ignored --nocapture; \
	test -s "$$out/encoder.gguf"
endif
ifneq ($(strip $(BGE_GGUF)),)
	BGE_GGUF="$(abspath $(BGE_GGUF))" cargo test --locked --offline -p inference --lib tests::retrieval::reader -- --ignored --exact --nocapture
endif

include tools/proofs.mk
