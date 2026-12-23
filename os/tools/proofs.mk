# SPDX-License-Identifier: MPL-2.0

# Include every model and comparison driver. Lake rejects an unregistered module.
proof_modules := $(sort $(basename $(notdir $(wildcard proofs/*.lean))))
# A focused replay must not replace the report for the full suite.
proof_report := $(if $(filter command line,$(origin proof_modules)),focused.tsv,axioms.tsv)

.PHONY: proofs foundation rates fields
fields: ## Compare schema admission, authority, lifecycle, recovery, fields and visibility through nested libraries.
	@set -eu; \
	export PATH="$$HOME/.elan/bin:$$PATH"; \
	mkdir -p "$(CURDIR)/target/fields"; \
	out=$$(mktemp -d "$(CURDIR)/target/fields/run.XXXXXXXX"); \
	echo "Fields output in $$out"; \
	(cd proofs && export LEAN_PATH="$$out" && lean -o "$$out/Architecture.olean" Architecture.lean && lean --run ArchitectureCases.lean > "$$out/architecture.lean.tsv"); \
	LAYERS_OUT="$$out/architecture.rust.tsv" cargo test --locked -p xtask layers::tests::dependency_decisions -- --exact; \
	diff -u "$$out/architecture.lean.tsv" "$$out/architecture.rust.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/architecture.rust.tsv") - 1)) dependency decisions."; \
	(cd proofs && export LEAN_PATH="$$out" && lean --run ArchitectureCases.lean producers > "$$out/producers.lean.tsv"); \
	PRODUCERS_OUT="$$out/producers.rust.tsv" cargo test --locked -p xtask wants::tests::producer_cases -- --exact; \
	diff -u "$$out/producers.lean.tsv" "$$out/producers.rust.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/producers.rust.tsv") - 1)) executable selections."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && mkdir -p "$$out/Foundation" && for m in Definitions Library Schema; do lean -o "$$out/Foundation/$$m.olean" "Foundation/$$m.lean" || exit 1; done && lean --run Cases/Schema.lean > "$$out/schema.lean.tsv"); \
	SHARED_SCHEMA_OUT="$$out/schema.linux.tsv" cargo test --locked -p store --lib admission::comparison::release_schema_and_claim -- --exact; \
	diff -u "$$out/schema.lean.tsv" "$$out/schema.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/schema.linux.tsv") - 1)) shared schema decisions."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && mkdir -p "$$out/Engine" "$$out/Ring" && for m in Foundation/Identity Foundation/Systems Engine/Ownership Ring/Authority; do lean -o "$$out/$$m.olean" "$$m.lean" || exit 1; done && lean --run Cases/Authority.lean > "$$out/authority.lean.tsv"); \
	SHARED_AUTHORITY_OUT="$$out/authority.linux.tsv" cargo test --locked -p store --lib server::authority::comparison::claim_and_read -- --exact; \
	diff -u "$$out/authority.lean.tsv" "$$out/authority.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/authority.linux.tsv") - 1)) authority cases."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Engine/Mutation.olean" Engine/Mutation.lean && lean --run Cases/Mutation.lean > "$$out/mutation.lean.tsv"); \
	MUTATION_OUT="$$out/mutation.linux.tsv" cargo test --locked -p store --lib lifecycle::tests::mutation_cases -- --exact; \
	diff -u "$$out/mutation.lean.tsv" "$$out/mutation.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/mutation.linux.tsv") - 1)) lifecycle cases."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Ring/Projection.olean" Ring/Projection.lean && lean --run Cases/Projection.lean > "$$out/projection.lean.tsv"); \
	PROJECTION_OUT="$$out/projection.linux.tsv" cargo test --locked -p store --lib server::disclosure::watch::comparison::projection_cases -- --exact; \
	diff -u "$$out/projection.lean.tsv" "$$out/projection.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/projection.linux.tsv") - 1)) disclosure cases."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Engine/Recovery.olean" Engine/Recovery.lean && lean --run Cases/Recovery.lean > "$$out/recovery.lean.tsv"); \
	RECOVERY_OUT="$$out/recovery.linux.tsv" cargo test --locked -p store --lib recovery::tests::recovery_cases -- --exact; \
	diff -u "$$out/recovery.lean.tsv" "$$out/recovery.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/recovery.linux.tsv") - 1)) recovery cases."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Engine/Admission.olean" Engine/Admission.lean && lean --run Cases/Intake.lean > "$$out/intake.lean.tsv"); \
	INTAKE_OUT="$$out/intake.linux.tsv" cargo test --locked -p store --lib review::tests::intake_cases -- --exact; \
	diff -u "$$out/intake.lean.tsv" "$$out/intake.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/intake.linux.tsv") - 1)) intake cases."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Engine/Live.olean" Engine/Live.lean && lean --run Cases/Live.lean > "$$out/live.lean.tsv"); \
	LIVE_OUT="$$out/live.linux.tsv" cargo test --locked -p store --lib review::tests::live_cases -- --exact; \
	diff -u "$$out/live.lean.tsv" "$$out/live.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/live.linux.tsv") - 1)) live decisions and observations."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Ring/Enforcement.olean" Ring/Enforcement.lean && lean --run Cases/Enforcement.lean > "$$out/enforcement.lean.tsv"); \
	ENFORCEMENT_OUT="$$out/enforcement.linux.tsv" cargo test --locked -p store --lib server::authority::comparison::enforcement_cases -- --exact; \
	diff -u "$$out/enforcement.lean.tsv" "$$out/enforcement.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/enforcement.linux.tsv") - 1)) enforcement cases."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && mkdir -p "$$out/Client" && lean -o "$$out/Client/Query.olean" Client/Query.lean && lean --run Cases/Query.lean > "$$out/query.lean.tsv"); \
	QUERY_OUT="$$out/query.linux.tsv" cargo test --locked -p store --lib tests::socket::query_cases -- --exact; \
	diff -u "$$out/query.lean.tsv" "$$out/query.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/query.linux.tsv") - 1)) query cases."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Client/Routes.olean" Client/Routes.lean && lean --run Cases/Routes.lean > "$$out/routes.lean.tsv"); \
	NAVIGATION_OUT="$$out/routes.linux.tsv" cargo test --locked -p store --lib server::disclosure::tests::navigation::navigation_cases -- --exact; \
	diff -u "$$out/routes.lean.tsv" "$$out/routes.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/routes.linux.tsv") - 1)) navigation cases."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && mkdir -p "$$out/Client" && lean -o "$$out/Client/Watch.olean" Client/Watch.lean && lean --run Cases/Watch.lean > "$$out/watch.lean.tsv"); \
	WATCH_OUT="$$out/watch.linux.tsv" cargo test --locked -p store --lib client::watch::tests::watch_cases -- --exact; \
	diff -u "$$out/watch.lean.tsv" "$$out/watch.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/watch.linux.tsv") - 1)) watch cases."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && mkdir -p "$$out/Client" && lean -o "$$out/Client/Submission.olean" Client/Submission.lean && lean --run Cases/Submission.lean > "$$out/submission.lean.tsv"); \
	SUBMISSION_OUT="$$out/submission.linux.tsv" cargo test --locked -p store --lib client::submission::tests::submission_cases -- --exact; \
	diff -u "$$out/submission.lean.tsv" "$$out/submission.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/submission.linux.tsv") - 1)) submission cases."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && mkdir -p "$$out/Client" && lean -o "$$out/Client/Connection.olean" Client/Connection.lean && lean --run Cases/Connection.lean > "$$out/connection.lean.tsv"); \
	CONNECTION_OUT="$$out/connection.linux.tsv" cargo test --locked -p store --lib client::connection::tests::connection_cases -- --exact; \
	diff -u "$$out/connection.lean.tsv" "$$out/connection.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/connection.linux.tsv") - 1)) connection cases."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && mkdir -p "$$out/Ring" && lean -o "$$out/Ring/Inventory.olean" Ring/Inventory.lean && lean --run Cases/Inventory.lean > "$$out/inventory.lean.tsv"); \
	INVENTORY_OUT="$$out/inventory.linux.tsv" cargo test --locked -p plugin --lib inventory::tests::comparison::inventory_cases -- --exact; \
	diff -u "$$out/inventory.lean.tsv" "$$out/inventory.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/inventory.linux.tsv") - 1)) inventory cases."; \
	(cd ../lib/proofs && LEAN_PATH="$$out" lean --run Cases/Reservation.lean > "$$out/reservation.lean.tsv"); \
	RESERVATION_OUT="$$out/reservation.linux.tsv" cargo test --locked -p store --lib server::application::tests::reservation_cases -- --exact; \
	diff -u "$$out/reservation.lean.tsv" "$$out/reservation.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/reservation.linux.tsv") - 1)) reservation cases."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Client/Review.olean" Client/Review.lean && lean --run Cases/Review.lean > "$$out/review.lean.tsv"); \
	REVIEW_OUT="$$out/review.linux.tsv" cargo test --locked -p store --lib review::tests::review_cases -- --exact; \
	diff -u "$$out/review.lean.tsv" "$$out/review.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/review.linux.tsv") - 1)) review cases."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Engine/Publication.olean" Engine/Publication.lean && lean --run Cases/Publication.lean > "$$out/publication.lean.tsv"); \
	PUBLICATION_OUT="$$out/publication.linux.tsv" cargo test --locked -p config --lib intake::publication::cases::publication_cases -- --exact; \
	diff -u "$$out/publication.lean.tsv" "$$out/publication.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/publication.linux.tsv") - 1)) publication cases."; \
	(cd ../lib/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Engine/Release.olean" Engine/Release.lean && lean -o "$$out/Engine/Upgrade.olean" Engine/Upgrade.lean && lean --run Cases/Upgrade.lean > "$$out/upgrade.lean.tsv"); \
	UPGRADE_OUT="$$out/upgrade.linux.tsv" cargo test --locked -p host --lib upgrade::tests::upgrade_cases -- --exact; \
	diff -u "$$out/upgrade.lean.tsv" "$$out/upgrade.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/upgrade.linux.tsv") - 1)) upgrade cases."; \
	(cd ../lib/proofs && LEAN_PATH="$$out" lean --run Cases/Conditions.lean > "$$out/conditions.lean.tsv"); \
	CONDITIONS_OUT="$$out/conditions.linux.tsv" cargo test --locked -p store --lib client::watch::tests::condition_cases -- --exact; \
	diff -u "$$out/conditions.lean.tsv" "$$out/conditions.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/conditions.linux.tsv") - 1)) condition cases."; \
	(cd proofs && export LEAN_PATH="$$out" && lean -o "$$out/Definitions.olean" Definitions.lean && lean -o "$$out/Fields.olean" Fields.lean && lean --run FieldCases.lean > "$$out/lean.tsv" && lean --run FieldCases.lean lineage > "$$out/lineage.lean.tsv"); \
	FIELDS_OUT="$$out/rust.tsv" cargo test --locked -p store --lib telemetry::tests::field_comparisons -- --exact; \
	LINEAGE_OUT="$$out/lineage.rust.tsv" cargo test --locked -p protocol --lib foundation::field::tests::lineage_across_libraries -- --exact; \
	diff -u "$$out/lean.tsv" "$$out/rust.tsv"; \
	diff -u "$$out/lineage.lean.tsv" "$$out/lineage.rust.tsv"; \
	(cd proofs && export LEAN_PATH="$$out" && lean -o "$$out/Admission.olean" Admission.lean && lean --run AdmissionCases.lean > "$$out/admission.lean.tsv"); \
	ADMISSION_OUT="$$out/admission.rust.tsv" cargo test --locked -p config --lib foundation::tests::schema_admission -- --exact; \
	diff -u "$$out/admission.lean.tsv" "$$out/admission.rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/admission.rust.tsv") - 1)) admission decisions."; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/rust.tsv") - 1)) comparisons and $$(($$(wc -l < "$$out/lineage.rust.tsv") - 1)) paths."

rates: ## Compare the greenhouse, the link collector and both Lean models.
	@set -eu; \
	export PATH="$$HOME/.elan/bin:$$PATH"; \
	mkdir -p "$(CURDIR)/target/rates"; \
	out=$$(mktemp -d "$(CURDIR)/target/rates/run.XXXXXXXX"); \
	echo "Rates output in $$out"; \
	$(MAKE) -C ../lib compare OUT="$$out/portable"; \
	(cd proofs && lean -o "$$out/Rates.olean" Rates.lean && LEAN_PATH="$$out" lean --run RateCases.lean > "$$out/lean.tsv"); \
	RATES_OUT="$$out/rust.tsv" cargo test --locked -p protocol --lib foundation::measurement::tests::rates_match_the_model; \
	cmp "$$out/lean.tsv" "$$out/rust.tsv"; \
	LINK_RATES_OUT="$$out/link.tsv" cargo test --locked -p network --lib statistics::tests::received_packets_match_the_model -- --exact; \
	cmp "$$out/lean.tsv" "$$out/link.tsv"; \
	cmp "$$out/link.tsv" "$$out/portable/counter.rust.tsv"; \
	echo "Lean and Rust agree on $$(($$(wc -l < "$$out/rust.tsv") - 1)) rates."

foundation: proofs fields rates pilot requests references telemetry addresses continuity explicit split rollback ## Replay the proofs and compare the protocol models with Rust.

proofs: ## Build every Lean module, replay it, and audit the axioms behind its theorems.
	@set -eu; cd proofs; \
	export PATH="$$HOME/.elan/bin:$$PATH"; \
	lake --quiet build $(proof_modules); \
	lake env leanchecker --verbose $(proof_modules); \
	mkdir -p .lake/verification; \
	out=".lake/verification/$(proof_report)"; \
	tmp=$$(mktemp "$$out.XXXXXXXX"); \
	lake env lean --run check/Audit.lean $(proof_modules) > "$$tmp" || { cat "$$tmp"; exit 1; }; \
	mv "$$tmp" "$$out"; \
	echo "Replayed $(words $(proof_modules)) modules. Axiom report in proofs/$$out."

# The host-only extraction has a different Lean toolchain from Linux's proofs.
AENEAS_HOME ?= $(abspath ../lib/target/aeneas-admission)
.PHONY: fidelity
fidelity: ## Check small transformer fixtures, Lean and the extracted qualification decision offline.
ifeq ($(VERIFY_CHECK),node)
	cargo check --offline --locked -j1 -p xtask
	cargo test --offline --locked -j1 -p xtask -- models::replay:: --test-threads=1
	cargo test --offline --locked -j1 -p xtask --test receiver -- incoming::tests --test-threads=1
	cargo test --offline --locked -j1 -p inference -p store -p offload --lib -- verification::tests prefix requests_read_back_as_written an_upgrade_streams_its_image_in_chunks upload::tests --test-threads=1
	cargo check --offline --locked --release -j1 --target aarch64-unknown-linux-musl -p inference --bin inference
endif
	@set -eu; home="$(abspath $(AENEAS_HOME))"; \
	unset NANO_GGUF NANO_COMPARE; \
	export PATH="$$HOME/.elan/bin:$$PATH" CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=1; \
	export CARGO_TARGET_DIR="$(CURDIR)/target/fidelity/build" CARGO_PROFILE_DEV_CODEGEN_UNITS=1 CARGO_PROFILE_TEST_CODEGEN_UNITS=1; \
	export RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 LEAN_NUM_THREADS=1; \
	mkdir -p "$(CURDIR)/target/fidelity"; \
	out=$$(mktemp -d "$(CURDIR)/target/fidelity/run.XXXXXXXX"); echo "Checking $$out"; \
	if [ "$(VERIFY_CHECK)" != proofs ]; then \
	    cargo test --locked --offline -j1 -p gguf -p transformer --lib -- fidelity encoder:: nemochonk:: feed_forward_saturates reads_a_file_split_in_parts --test-threads=1; \
	    CARGO_PROFILE_DEV_PANIC=unwind cargo build --locked --offline -j1 -p gguf -p tokenizer -p transformer; \
	    lib="$$CARGO_TARGET_DIR/debug"; \
	    CARGO_MANIFEST_DIR="$(CURDIR)/tools/xtask" rustc --edition 2024 --test -Ccodegen-units=1 -D warnings tools/xtask/src/models/fidelity/mod.rs -L "dependency=$$lib/deps" \
	        --extern gguf="$$lib/libgguf.rlib" --extern tokenizer="$$lib/libtokenizer.rlib" --extern transformer="$$lib/libtransformer.rlib" -o "$$out/fixtures"; \
	    FIDELITY_OUT="$$out" "$$out/fixtures" --test-threads=1; \
	fi; \
	(cd proofs && export LEAN_PATH="$$out" && lean -j1 -DwarningAsError=true -o "$$out/Fidelity.olean" Fidelity.lean && \
	    leanchecker --verbose Fidelity && lean -j1 --run check/Audit.lean Fidelity > "$$out/Fidelity.tsv"); \
	test -x "$$home/tools/charon" && test -x "$$home/tools/aeneas" && test -x "$$home/lean/bin/lean" || { echo "Set AENEAS_HOME to the isolated Aeneas installation"; exit 1; }; \
	cp src/inference/lib/transformer/src/nemochonk/schedule.rs src/inference/lib/transformer/src/product/lanes.rs src/inference/lib/transformer/src/reuse.rs src/inference/lib/transformer/src/hybrid/blocks.rs src/inference/lib/transformer/src/fidelity/verdict.rs src/inference/lib/transformer/src/encoder/bounds.rs proofs/Extraction/Qualification.lean "$$out/"; \
	cd "$$out"; \
	export PATH="$$home/lean/bin:$$home/tools:$$PATH" RUSTUP_HOME="$$home/rustup" CARGO_HOME="$$home/cargo"; \
	export RUSTUP_TOOLCHAIN=nightly-2026-11-25 RUSTUP_AUTO_INSTALL=0; \
	aeneas -version | grep -F 'nightly-2026.12.24-e70d34e'; \
	charon version | grep -F 'bea3fcc27f625ee05ffe2a1acd1d761e8d2f32b9'; \
	lean --version | grep -F 'version 4.36.0,'; \
	export LEAN_PATH=".:$$home/backend/lib/lean$$(printf ':%s' "$$home"/packages/*/.lake/build/lib/lean)"; \
	for source in blocks verdict lanes schedule reuse bounds; do \
	    charon rustc --preset=aeneas --sysroot default -- --edition=2024 --crate-type=lib "$$source.rs"; \
	    aeneas -backend lean "$$source.llbc" > "$$source.log" 2>&1 || { cat "$$source.log"; exit 1; }; \
	done; \
	for module in Blocks Verdict Lanes Schedule Reuse Bounds Qualification; do \
	    lean -j1 -DwarningAsError=true -o "$$module.olean" "$$module.lean"; \
	    leanchecker --verbose "$$module"; \
	    lean -j1 --run "$(CURDIR)/proofs/check/Audit.lean" "$$module" > "$$module.tsv"; \
	done; \
	for name in position coverage stable sharp bytePartition streamIndex cut batches restored rewindGap tileOwner projectionRows projectionOwner projectionInput outputSlot projectionSum packedDot fourLaneDot projectionRoundTrip projectionComplete projectionFold expertBound expertAddresses expertCodes groupedWeights sharedWeights pairedSlots sharedInput cachedWeights vectorOrder regrouped causal chronologicalSelection orderedLanes recurrentPartition recurrentRows recurrentBatch recurrentSequence sameInputs benchmarkRewind benchmarkCoverage stagingBound encoderCoordinate encoderAttention encoderCoverage; do \
	    cut -f2 Fidelity.tsv | grep -Fxq "Fidelity.$$name" || { echo "Missing Fidelity.$$name"; exit 1; }; \
	done; \
	for name in largeError agreement tiesRequireBoth missing empty complete exactReplay byteRange permanent regroup replaced bothRequired pairComplete blockCounts sparseBounds groupIndex independentBanks tileCount matchingExperts expertGroup expertTile projectionTile projectionGrid outputRange pairedOutputs projectionPayload projectionByte projectionCode vectorPrefix causalBatch inputEncoding rewindAdmission checkpointBudget portion expertSlot reuseOnly attentionAccept attentionReject attentionCausal encoderInput encoderToken encoderWidth encoderHeads encoderPooling; do \
	    cut -f2 Qualification.tsv | grep -Fxq "Qualification.$$name" || { echo "Missing Qualification.$$name"; exit 1; }; \
	done; \
	if [ "$(VERIFY_CHECK)" = proofs ]; then echo "Proof replay passed. Rust fixtures were skipped."; \
	else echo "Fixture checks and proof replay passed. Full model and board checks are separate."; fi
