-include .env

BUILD_BACKEND ?= native
CONTAINER_CLI ?= docker
CONTAINER_RUN_ARGS ?= --cpus 8 --memory 2g
CONTAINER_BUILD_ARGS ?=
CONTAINER_PROXY ?=
APPLE_CONTAINER_NETWORK ?= default
PROXY ?= false
IMAGE := rust-kindle-armv7hf-builder
WORKDIR := /work
CONTAINER_BACKEND := $(notdir $(CONTAINER_CLI))
CARGO_CACHE_DIR ?= $(CURDIR)/.cache/cargo/$(CONTAINER_BACKEND)
IMAGE_STAMP := target/.container-image-$(CONTAINER_BACKEND)
MENU_JSON := kindle-extension/paperpad/menu.json

CONTAINER_PROXY_BUILD_ARGS :=
CONTAINER_PROXY_RUN_ARGS :=
CONTAINER_PROXY_WRAPPER :=
PROXY_ENV_NAMES := http_proxy https_proxy

ifneq ($(filter container,$(BUILD_BACKEND))$(filter image shell _image _ensure-image _build _shell,$(MAKECMDGOALS)),)
ifneq ($(PROXY),true)
ifneq ($(PROXY),false)
$(error PROXY must be true or false)
endif
endif
endif

ifeq ($(CONTAINER_CLI),container)
ifeq ($(PROXY),true)
ifeq ($(strip $(CONTAINER_PROXY)),)
CONTAINER_PROXY_WRAPPER := python3 scripts/apple-container-proxy.py \
	--network $(APPLE_CONTAINER_NETWORK) --
else
CONTAINER_PROXY_BUILD_ARGS := $(foreach name,$(PROXY_ENV_NAMES),\
	--build-arg $(name)=$(CONTAINER_PROXY))
CONTAINER_PROXY_RUN_ARGS := $(foreach name,$(PROXY_ENV_NAMES),\
	-e $(name)=$(CONTAINER_PROXY))
endif
endif
endif

.PHONY: check
.PHONY: check-menu
.PHONY: check-toolchain

check: check-menu check-toolchain
	cargo fmt --all --check
	cargo check --workspace
	cargo clippy --workspace --all-targets -- -D warnings
	cargo test --workspace
	sh -n kindle-extension/paperpad/bin/run.sh
	bash -n scripts/build-kindle-armv7hf.sh
	bash -n scripts/check-static.sh
	bash -n scripts/deploy-kindle-mtp.sh
	python3 scripts/apple-container-proxy.py --help >/dev/null
	python3 scripts/test-analyze-latency.py
	bash scripts/test-deploy-kindle-mtp.sh

.PHONY: quality
quality:
	rustquty --verbose qa

check-menu:
	sh scripts/check-menu.sh "$(MENU_JSON)"

check-toolchain:
	@native=$$(sed -n 's/.*rust-bin\.stable\."\([0-9][0-9.]*\)"\.minimal.*/\1/p' flake.nix); \
	container=$$(sed -n 's/^FROM rust:\([0-9][0-9.]*\)-bookworm$$/\1/p' Dockerfile); \
	if [ -z "$$native" ] || [ "$$native" != "$$container" ]; then \
		printf 'ERROR: Rust pins in flake.nix (%s) and Dockerfile (%s) must match.\n' "$$native" "$$container" >&2; \
		exit 1; \
	fi

.PHONY: image
.PHONY: _image
.PHONY: _ensure-image
.PHONY: _prepare-cargo-cache
.PHONY: build
.PHONY: _build
.PHONY: verify
.PHONY: shell
.PHONY: _shell
.PHONY: clean
.PHONY: clean-cache
.PHONY: clean-gnu
.PHONY: clean-target

image:
	$(CONTAINER_PROXY_WRAPPER) $(MAKE) _image

shell:
	$(CONTAINER_PROXY_WRAPPER) $(MAKE) _shell

_image:
	$(CONTAINER_CLI) build $(CONTAINER_BUILD_ARGS) $(CONTAINER_PROXY_BUILD_ARGS) -t $(IMAGE) .
	@mkdir -p "$(dir $(IMAGE_STAMP))"
	@touch "$(IMAGE_STAMP)"

$(IMAGE_STAMP): Dockerfile
	$(MAKE) _image

_ensure-image: $(IMAGE_STAMP)
	@$(CONTAINER_CLI) image inspect $(IMAGE) >/dev/null 2>&1 || $(MAKE) _image

_prepare-cargo-cache:
	@mkdir -p "$(CARGO_CACHE_DIR)"

_build: _ensure-image _prepare-cargo-cache
	$(CONTAINER_CLI) run --rm $(CONTAINER_RUN_ARGS) $(CONTAINER_PROXY_RUN_ARGS) \
		-v "$$(pwd)":$(WORKDIR) \
		-v "$(CARGO_CACHE_DIR)":/cargo \
		-e CARGO_HOME=/cargo \
		-w $(WORKDIR) \
		$(IMAGE)

ifeq ($(BUILD_BACKEND),native)
build:
	bash scripts/build-kindle-armv7hf.sh

verify:
	bash scripts/check-static.sh
else ifeq ($(BUILD_BACKEND),container)
build:
	$(CONTAINER_PROXY_WRAPPER) $(MAKE) _build

verify:
	$(CONTAINER_CLI) run --rm $(CONTAINER_RUN_ARGS) $(CONTAINER_PROXY_RUN_ARGS) \
		-v "$$(pwd)":$(WORKDIR) \
		-w $(WORKDIR) \
		$(IMAGE) \
		bash scripts/check-static.sh
else
$(error Unsupported BUILD_BACKEND '$(BUILD_BACKEND)'. Use native or container)
endif

_shell: _ensure-image _prepare-cargo-cache
	$(CONTAINER_CLI) run --rm -it $(CONTAINER_RUN_ARGS) $(CONTAINER_PROXY_RUN_ARGS) \
		-v "$$(pwd)":$(WORKDIR) \
		-v "$(CARGO_CACHE_DIR)":/cargo \
		-e CARGO_HOME=/cargo \
		-w $(WORKDIR) \
		$(IMAGE) \
		bash

clean-cache:
	rm -rf .cache/cargo

clean-gnu:
	rm -rf target/armv7-unknown-linux-gnueabihf

clean-target:
	rm -rf target

clean:
	rm -rf target logs
	rm -f kindle-extension/paperpad/bin/paperpad
