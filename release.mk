# SPDX-License-Identifier: MPL-2.0

# What `make release` needs here and in a product's own repository, whose
# Makefile includes this file.

# A program holds the path of each source file it was built from, to say
# where it panicked. In a release those start at ~, so that it doesn't
# carry the name of whoever built it. The node's programs need it said
# apart: Cargo gives a target with flags of its own no others.
release: export CARGO_BUILD_RUSTFLAGS := --remap-path-prefix=$(HOME)=~
release: export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS := $(CARGO_BUILD_RUSTFLAGS)

# macOS runs a downloaded program only if its maker signed it and Apple has
# checked it. The first Developer ID in the keychain signs, or the one
# APPLICATION_SIGNING_IDENTITY names; set to nothing, or with none there,
# the files stay unsigned. NOTARY_KEYCHAIN_PROFILE is notarytool's sign-in,
# which a release tries before it builds anything.
APPLICATION_SIGNING_IDENTITY ?= $(shell security find-identity -v -p codesigning 2>/dev/null | awk '/Developer ID Application/ {print $$2; exit}')
NOTARY_KEYCHAIN_PROFILE ?= NotarizationProfile
NOTARIZE := $(dir $(lastword $(MAKEFILE_LIST)))os/tools/notarize

.PHONY: preflight notarize
preflight:
	$(if $(APPLICATION_SIGNING_IDENTITY),xcrun notarytool history --keychain-profile "$(NOTARY_KEYCHAIN_PROFILE)" >/dev/null)

notarize: ## Sign and notarize the Mac's files in target/releases, as release does last. Run it alone if only this step failed.
	@identity="$(APPLICATION_SIGNING_IDENTITY)"; \
	test -n "$$identity" || { echo "Not signed: macOS will block the Mac's files once they are downloaded."; exit 0; }; \
	for file in "$(RELEASES)"/*-darwin-*; do "$(NOTARIZE)" "$$file" "$$identity" "$(NOTARY_KEYCHAIN_PROFILE)" || exit 1; done
