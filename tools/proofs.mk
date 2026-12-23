# SPDX-License-Identifier: MPL-2.0

# Include every model and comparison driver. Lake rejects an unregistered module.
proof_modules := $(sort $(basename $(notdir $(wildcard proofs/*.lean))))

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
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && mkdir -p "$$out/Foundation" && for m in Definitions Library Schema; do lean -o "$$out/Foundation/$$m.olean" "Foundation/$$m.lean" || exit 1; done && lean --run Cases/Schema.lean > "$$out/schema.lean.tsv"); \
	SHARED_SCHEMA_OUT="$$out/schema.linux.tsv" cargo test --locked -p store --lib admission::comparison::release_schema_and_claim -- --exact; \
	diff -u "$$out/schema.lean.tsv" "$$out/schema.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/schema.linux.tsv") - 1)) shared schema decisions."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && mkdir -p "$$out/Engine" "$$out/Ring" && for m in Foundation/Identity Foundation/Systems Engine/Ownership Ring/Authority; do lean -o "$$out/$$m.olean" "$$m.lean" || exit 1; done && lean --run Cases/Authority.lean > "$$out/authority.lean.tsv"); \
	SHARED_AUTHORITY_OUT="$$out/authority.linux.tsv" cargo test --locked -p store --lib server::authority::comparison::claim_and_read -- --exact; \
	diff -u "$$out/authority.lean.tsv" "$$out/authority.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/authority.linux.tsv") - 1)) authority cases."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Engine/Mutation.olean" Engine/Mutation.lean && lean --run Cases/Mutation.lean > "$$out/mutation.lean.tsv"); \
	MUTATION_OUT="$$out/mutation.linux.tsv" cargo test --locked -p store --lib lifecycle::tests::mutation_cases -- --exact; \
	diff -u "$$out/mutation.lean.tsv" "$$out/mutation.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/mutation.linux.tsv") - 1)) lifecycle cases."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Ring/Projection.olean" Ring/Projection.lean && lean --run Cases/Projection.lean > "$$out/projection.lean.tsv"); \
	PROJECTION_OUT="$$out/projection.linux.tsv" cargo test --locked -p store --lib server::disclosure::watch::comparison::projection_cases -- --exact; \
	diff -u "$$out/projection.lean.tsv" "$$out/projection.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/projection.linux.tsv") - 1)) disclosure cases."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Engine/Recovery.olean" Engine/Recovery.lean && lean --run Cases/Recovery.lean > "$$out/recovery.lean.tsv"); \
	RECOVERY_OUT="$$out/recovery.linux.tsv" cargo test --locked -p store --lib recovery::tests::recovery_cases -- --exact; \
	diff -u "$$out/recovery.lean.tsv" "$$out/recovery.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/recovery.linux.tsv") - 1)) recovery cases."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Engine/Admission.olean" Engine/Admission.lean && lean --run Cases/Intake.lean > "$$out/intake.lean.tsv"); \
	INTAKE_OUT="$$out/intake.linux.tsv" cargo test --locked -p store --lib review::tests::intake_cases -- --exact; \
	diff -u "$$out/intake.lean.tsv" "$$out/intake.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/intake.linux.tsv") - 1)) intake cases."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Engine/Live.olean" Engine/Live.lean && lean --run Cases/Live.lean > "$$out/live.lean.tsv"); \
	LIVE_OUT="$$out/live.linux.tsv" cargo test --locked -p store --lib review::tests::live_cases -- --exact; \
	diff -u "$$out/live.lean.tsv" "$$out/live.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/live.linux.tsv") - 1)) live decisions and observations."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Ring/Enforcement.olean" Ring/Enforcement.lean && lean --run Cases/Enforcement.lean > "$$out/enforcement.lean.tsv"); \
	ENFORCEMENT_OUT="$$out/enforcement.linux.tsv" cargo test --locked -p store --lib server::authority::comparison::enforcement_cases -- --exact; \
	diff -u "$$out/enforcement.lean.tsv" "$$out/enforcement.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/enforcement.linux.tsv") - 1)) enforcement cases."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && mkdir -p "$$out/Client" && lean -o "$$out/Client/Query.olean" Client/Query.lean && lean --run Cases/Query.lean > "$$out/query.lean.tsv"); \
	QUERY_OUT="$$out/query.linux.tsv" cargo test --locked -p store --lib tests::socket::query_cases -- --exact; \
	diff -u "$$out/query.lean.tsv" "$$out/query.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/query.linux.tsv") - 1)) query cases."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && mkdir -p "$$out/Client" && lean -o "$$out/Client/Watch.olean" Client/Watch.lean && lean --run Cases/Watch.lean > "$$out/watch.lean.tsv"); \
	WATCH_OUT="$$out/watch.linux.tsv" cargo test --locked -p store --lib client::watch::tests::watch_cases -- --exact; \
	diff -u "$$out/watch.lean.tsv" "$$out/watch.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/watch.linux.tsv") - 1)) watch cases."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && mkdir -p "$$out/Client" && lean -o "$$out/Client/Submission.olean" Client/Submission.lean && lean --run Cases/Submission.lean > "$$out/submission.lean.tsv"); \
	SUBMISSION_OUT="$$out/submission.linux.tsv" cargo test --locked -p store --lib client::submission::tests::submission_cases -- --exact; \
	diff -u "$$out/submission.lean.tsv" "$$out/submission.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/submission.linux.tsv") - 1)) submission cases."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && mkdir -p "$$out/Client" && lean -o "$$out/Client/Connection.olean" Client/Connection.lean && lean --run Cases/Connection.lean > "$$out/connection.lean.tsv"); \
	CONNECTION_OUT="$$out/connection.linux.tsv" cargo test --locked -p store --lib client::connection::tests::connection_cases -- --exact; \
	diff -u "$$out/connection.lean.tsv" "$$out/connection.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/connection.linux.tsv") - 1)) connection cases."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && mkdir -p "$$out/Ring" && lean -o "$$out/Ring/Inventory.olean" Ring/Inventory.lean && lean --run Cases/Inventory.lean > "$$out/inventory.lean.tsv"); \
	INVENTORY_OUT="$$out/inventory.linux.tsv" cargo test --locked -p plugin --lib inventory::tests::comparison::inventory_cases -- --exact; \
	diff -u "$$out/inventory.lean.tsv" "$$out/inventory.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/inventory.linux.tsv") - 1)) inventory cases."; \
	(cd ../ouro/proofs && LEAN_PATH="$$out" lean --run Cases/Reservation.lean > "$$out/reservation.lean.tsv"); \
	RESERVATION_OUT="$$out/reservation.linux.tsv" cargo test --locked -p store --lib server::application::tests::reservation_cases -- --exact; \
	diff -u "$$out/reservation.lean.tsv" "$$out/reservation.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/reservation.linux.tsv") - 1)) reservation cases."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Client/Review.olean" Client/Review.lean && lean --run Cases/Review.lean > "$$out/review.lean.tsv"); \
	REVIEW_OUT="$$out/review.linux.tsv" cargo test --locked -p store --lib review::tests::review_cases -- --exact; \
	diff -u "$$out/review.lean.tsv" "$$out/review.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/review.linux.tsv") - 1)) review cases."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Engine/Publication.olean" Engine/Publication.lean && lean --run Cases/Publication.lean > "$$out/publication.lean.tsv"); \
	PUBLICATION_OUT="$$out/publication.linux.tsv" cargo test --locked -p config --lib intake::publication::cases::publication_cases -- --exact; \
	diff -u "$$out/publication.lean.tsv" "$$out/publication.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/publication.linux.tsv") - 1)) publication cases."; \
	(cd ../ouro/proofs && export LEAN_PATH="$$out" && lean -o "$$out/Engine/Release.olean" Engine/Release.lean && lean -o "$$out/Engine/Upgrade.olean" Engine/Upgrade.lean && lean --run Cases/Upgrade.lean > "$$out/upgrade.lean.tsv"); \
	UPGRADE_OUT="$$out/upgrade.linux.tsv" cargo test --locked -p host --lib upgrade::tests::upgrade_cases -- --exact; \
	diff -u "$$out/upgrade.lean.tsv" "$$out/upgrade.linux.tsv"; \
	echo "Linux and Lean agree on $$(($$(wc -l < "$$out/upgrade.linux.tsv") - 1)) upgrade cases."; \
	(cd ../ouro/proofs && LEAN_PATH="$$out" lean --run Cases/Conditions.lean > "$$out/conditions.lean.tsv"); \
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
	$(MAKE) -C ../ouro compare OUT="$$out/portable"; \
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
	out=.lake/verification/axioms.tsv; \
	tmp=$$(mktemp "$$out.XXXXXXXX"); \
	lake env lean --run check/Audit.lean $(proof_modules) > "$$tmp" || { cat "$$tmp"; exit 1; }; \
	mv "$$tmp" "$$out"; \
	echo "Replayed $(words $(proof_modules)) modules. Axiom report in proofs/$$out."
