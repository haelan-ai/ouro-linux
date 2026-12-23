# SPDX-License-Identifier: MPL-2.0

# Each project is its own workspace, and its own Makefile has its tasks:
# `make -C os` lists the OS's. This one has the two that take them all: a
# check, and a release.

.DEFAULT_GOAL := help
.PHONY: help check release

include release.mk

# The folder a release is built into, emptied first: what it holds is what
# is published, file for file.
RELEASES := $(CURDIR)/target/releases

help: ## List these tasks.
	@grep -hE '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | sed 's/:.*## /\t/'

check: ## Check every project. The OS's check runs the CLI's too.
	$(MAKE) -C lib check
	$(MAKE) -C os check
	$(MAKE) -C gui check
	$(MAKE) -C mcp check FEATURES=integration

# The project's public folder goes along, since an organization takes a
# release only from a project it has filed, and `project add` files one
# from the web address its files are under.
release: preflight ## Build everything a release holds into target/releases: the CLI, an image for each board, the app and the images' sources. PROJECT=<folder> names the project whose release key signs the images.
	$(MAKE) -C os project
	rm -rf "$(RELEASES)"
	$(if $(APPLICATION_SIGNING_IDENTITY),APPLE_SIGNING_IDENTITY="$(APPLICATION_SIGNING_IDENTITY)") $(MAKE) -C gui release RELEASES="$(RELEASES)"
	$(MAKE) -C os release sources RELEASES="$(RELEASES)"
	rm -rf "$(RELEASES)"/*/
	cp "$(PROJECT)"/public/* "$(RELEASES)"
	$(MAKE) notarize
	@echo "Built, in $(RELEASES):" && cd "$(RELEASES)" && du -h *
