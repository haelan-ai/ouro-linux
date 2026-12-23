# SPDX-License-Identifier: MPL-2.0

# The desktop app, built as a person builds it: the web front end with
# npm, then Tauri bundles it with the Rust side, which builds against
# the OS's libraries (../os). make release leaves the Mac app in RELEASES,
# named and versioned as the OS's release names the cli. Tauri signs it
# where APPLE_SIGNING_IDENTITY names a Developer ID, as make release at the
# repository's top does. Without a desktop session, as over SSH or on a CI
# runner, Tauri can't script Finder to lay out the disk image's window and
# times out; there, CI=true make release, and Tauri skips that layout (the
# image holds the same app).

# Where the release goes, as the OS's make release puts its own.
RELEASES ?= target/releases
CLI := $(shell sed -n 's/^CLI = "\(.*\)"/\1/p' ../.cargo/config.toml)
VERSION := $(shell ../os/tools/version)
DMG := $(CLI)-gui-darwin-$(VERSION)-$(shell uname -m).dmg

.PHONY: help check release clean

help: ## List the targets.
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | sed 's/:.*## /\t/'

node_modules: package.json package-lock.json
	npm ci
	@touch node_modules

check: $(if $(wildcard node_modules/.bin/tsc),,node_modules) ## Check the interface, its TypeScript bindings and the Rust commands.
	npm run check
	./node_modules/.bin/tsc --noEmit
	cd src-tauri && cargo test --locked

# Tauri takes only a semantic version: v0.1.0 is 0.1.0 to it, and a build
# from before the first tag, dev-<commit>, is 0.0.0-dev-<commit>.
release: node_modules ## Build the Mac app into RELEASES (target/releases unless set) as a disk image, <cli>-gui-darwin-<version>-<arch>.dmg.
	rm -rf src-tauri/target/release/bundle
	npx tauri build --bundles dmg --config '{"version":"$(patsubst dev-%,0.0.0-dev-%,$(VERSION:v%=%))"}'
	@mkdir -p "$(RELEASES)"
	cp src-tauri/target/release/bundle/dmg/*.dmg "$(RELEASES)/$(DMG)"
	@echo "Built:"
	@echo "  $(RELEASES)/$(DMG)"

clean: ## Remove the release folder and Tauri's bundles.
	rm -rf "$(RELEASES)" src-tauri/target/release/bundle
