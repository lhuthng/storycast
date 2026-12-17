# storycast — one-command operations.
#
#   make build                  compile the workspace
#   make tts                    cross-build the linux TTS sidecar + stage its runtime
#   make tui                    live cluster dashboard (needs the inductor up)
#   make tui-release            same dashboard, release binaries throughout
#   make serve                  run the inductor, held (START=1 COUNT=100 by default)
#                               — GO=1 to start distributing as soon as it is up
#   make agent                  run a local worker (needs the inductor up)
#   make digest-assistant API=… KEY=… MODEL=…   be the digestor yourself
#   make provision ADDR=<ip>    onboard a machine by address (one-shot)
#   make provision BOX=<name>    onboard a linked machine (see `link` below)
#   make link NAME=<n> ADDR=<ip>  remember a machine in .bm/machines.json
#   make test                   full test suite + clippy
#   make preset-manager         preset packs admin UI (http://localhost:5173)
#
# Variables (override with `make tui API=http://box:8901`):
#   API        inductor base URL        (default http://127.0.0.1:8901)
#              — for `digest-assistant` this is the **model** API instead,
#                e.g. https://openrouter.ai/api/v1; the inductor it reports to
#                is this machine's own control port from settings.
#   START      first chapter for serve  (default 1)
#   COUNT      how many chapters        (default 100)
#   GO         1 to distribute on start (default: held, `:go` in the TUI)
#   TASK_PORT  what a local worker answers the inductor on (default 8917)
#   BOX        linked box name for provision (default box-1 when linked)
#   KEY        API key for `digest-assistant` (required there; never written to .env)
#   MODEL      the model to answer with  (required there)

BACKEND_DIR := backend
BIN := $(BACKEND_DIR)/target/debug
RELEASE_BIN := $(BACKEND_DIR)/target/release
# `cargo` is not always on PATH — a rustup shim lives in ~/.cargo/bin, which a
# non-login shell may not have. Fall back to it rather than failing obscurely.
CARGO := $(shell command -v cargo 2>/dev/null || echo $(HOME)/.cargo/bin/cargo)
# cargo's sibling tools live beside it; `cargo-zigbuild` shells out to `zig`, so
# both have to be findable on PATH for the build, not just for the check.
CARGO_BIN_DIR := $(patsubst %/,%,$(dir $(CARGO)))
ZIG := $(shell command -v zig 2>/dev/null || echo $(CARGO_BIN_DIR)/zig)
# Same story for bun: the preset-manager is the one target that needs it.
BUN := $(shell command -v bun 2>/dev/null || echo $(HOME)/.bun/bin/bun)
API ?= http://127.0.0.1:8901
# `digest-assistant` reads API as the *model* service, so it needs a model
# default of its own; this is what API falls back to there when it still holds
# the inductor's loopback address.
MODEL_API ?= https://openrouter.ai/api/v1
START ?= 1
COUNT ?= 100
# Deliberately empty: a process boots **held**, so a restart never resumes a run
# nobody asked for. `make serve GO=1` is the automation escape hatch.
GO ?=
# Must match `bm_proto::DEFAULT_TASK_PORT`, which is the port the launcher
# records on the machine: a worker that does not answer there is dialled, reads
# silent, and is stamped offline — so it is offered nothing.
TASK_PORT ?= 8917

.PHONY: build build-inductor build-inductor-release tui tui-release serve agent digest-assistant provision link test preset-manager

build:
	$(CARGO) build --workspace --manifest-path $(BACKEND_DIR)/Cargo.toml

# The dashboard and the inductor never touch the TTS sidecar binary, so
# they must not wait on it: `bm-tts` links C++ system libraries, and a
# toolchain move (Xcode CLT clang 17 -> 21) breaks that link while the
# Rust crates are fine. Building only what these commands run keeps
# `make tui` working through it.
build-inductor:
	$(CARGO) build -p bm-inductor -p bm-agent --manifest-path $(BACKEND_DIR)/Cargo.toml

tui: build-inductor
	$(BIN)/bm-inductor tui --api $(API)

# Pure release: the dashboard plus the local worker it drives. A debug
# sidecar decodes an order of magnitude slower per step, so a machine that
# both renders and merges must run release throughout, not just the TUI.
build-inductor-release:
	$(CARGO) build --release -p bm-inductor -p bm-agent --manifest-path $(BACKEND_DIR)/Cargo.toml

tui-release: build-inductor-release
	$(RELEASE_BIN)/bm-inductor tui --api $(API)

serve: build-inductor
	$(BIN)/bm-inductor serve --bind 0.0.0.0 --port 8901 --start $(START) --count $(COUNT) $(if $(GO),--go,)

agent: build-inductor
	$(BIN)/bm-agent worker --inductor $(API) --serve-tasks $(TASK_PORT)

# The digest assistant: be the analyzer yourself while the cluster's has no
# quota. It runs the worker's own two prompts (attribution, then staging), the
# same validators, and reports every accepted chapter to the inductor's
# /api/complete under the reserved `operator` id — so the ledger, the bible and
# the cast move exactly as they do for a worker.
#
# Three things, and the three are the whole contract:
#
#   API    the **model** API — where the two digest calls go
#          (default https://openrouter.ai/api/v1). NOT the inductor.
#   KEY    the credential for that API, and it is also how the service is
#          identified: `sk-or-` is OpenRouter, `AIza` is Google. So there is no
#          backend to name and nothing in settings to edit.
#   MODEL  the model that answers.
#
# The inductor is not a variable: it is this machine's own control API on the
# port in settings, exactly as `make tui` assumes, and it must already be up —
# the report is the only thing that makes a chapter count. The key is passed to
# the process env and never written to `.env`, so a borrowed or expiring one is
# not persisted.
#
# Chapters run from the one after the last digested one to the end of the book,
# in order, because each chapter's bible delta lands on its predecessor's.
digest-assistant: build-inductor
ifndef KEY
	$(error KEY is required: make digest-assistant KEY=<api-key> MODEL=<model>)
endif
ifndef MODEL
	$(error MODEL is required: make digest-assistant KEY=<api-key> MODEL=<model>)
endif
	@case '$(API)' in \
		http://127.0.0.1:*|*localhost*) model_api='$(MODEL_API)' ;; \
		*) model_api='$(API)' ;; \
	esac; \
	echo "digest-assistant: model API $$model_api · model $(MODEL) · reporting to the local inductor"; \
	OPENROUTER_API_KEY='$(KEY)' GEMINI_API_KEY='$(KEY)' $(BIN)/bm-inductor backup \
		--api "$$model_api" --model '$(MODEL)'

# No `tts` prerequisite on purpose. `bm-inductor provision` cross-builds the
# sidecar itself when the target is linux/x86_64, and errors with the exact
# manual command when it is not, so gating this target on `make tts` only
# blocked provisioning on hosts without zig.
provision: build
ifdef ADDR
	$(BIN)/bm-inductor provision --addr $(ADDR) --user thang
else
	$(BIN)/bm-inductor provision --box $(BOX)
endif

link: build
ifndef NAME
	$(error NAME and ADDR are required: make link NAME=box-1 ADDR=192.168.2.2)
endif
ifndef ADDR
	$(error NAME and ADDR are required: make link NAME=box-1 ADDR=192.168.2.2)
endif
	$(BIN)/bm-inductor link --name $(NAME) --addr $(ADDR) --user thang $(if $(KEY),--key $(KEY))

BOX ?= box-1
KEY ?=

test:
	$(CARGO) test --workspace --manifest-path $(BACKEND_DIR)/Cargo.toml
	$(CARGO) clippy --all-targets --manifest-path $(BACKEND_DIR)/Cargo.toml -- -D warnings

# The preset-packs admin UI (backend/preset-manager). It finds the repo root
# from its cwd, so the `cd` is load-bearing. Listing the bucket needs the `aws`
# CLI and R2 credentials, which it reads from the checkout's own `.env`.
# The port is pinned and strict: otherwise a stray copy of the server keeps 5173
# and this one quietly moves to the next free port.
preset-manager:
	cd $(BACKEND_DIR)/preset-manager && $(BUN) run dev -- --port 5173 --strictPort

# ── the TTS sidecar: its runtime, and its binary ────────────────────────────
#
# bm-tts is not built like the rest of the workspace. Two differences, both
# deliberate:
#
#   * It is a **release** cross-build. `agent_binary_for` ships the agent as a
#     debug build, but bm-tts's hot loop is a hand-written SIMD matvec — a debug
#     build would undo it. Hence `release` here.
#   * It links a **shared** ONNX Runtime rather than the one `ort-sys`
#     downloads. That is not a preference: `ort-sys` would otherwise
#     static-link a C++ archive, and `zig cc` is a C driver, so libstdc++ never
#     arrives and the link fails on `std::filesystem`. Both env vars below are
#     required — `ORT_LIB_LOCATION` alone is ignored.

ORT_VERSION := 1.31.0
# Must match the `ort` crate's default API version (rc.15 needs API 31/1.31).
# Pinned so the runtime is a verified artifact, not whatever the CDN serves.
ORT_TARBALL_SHA256 := cc5c72baf5ae5c8238a6841f0897227be2d02826b9cf98eaf02fdefaeeb03a57
ORT_URL := https://github.com/microsoft/onnxruntime/releases/download/v$(ORT_VERSION)/onnxruntime-linux-x64-$(ORT_VERSION).tgz
# Absolute: `ort-sys` resolves this relative to the *crate* directory, not to
# wherever make was invoked from, so a relative path fails with "Failed to read
# contents of … (does it exist?)".
ORT_DIR := $(CURDIR)/$(BACKEND_DIR)/target/ort-linux-x64
TTS_TARGET := x86_64-unknown-linux-gnu
TTS_BIN := $(BACKEND_DIR)/target/$(TTS_TARGET)/release/bm-tts

# The sidecar's cargo features, from the active workspace's engine. `pocket` is
# default-off in bm-tts, so a build without it produces a sidecar that boots,
# answers /health, and then refuses a pocket model tree on the first render.
# The engine -> feature fact lives in `voices::consts::EngineDecl::tts_features`
# and `bm-inductor provision` reads the same one; override with
# `make tts TTS_FEATURES="--features pocket"`.
ACTIVE_ENGINE := $(shell n=$$(cat .bm/active-workspace 2>/dev/null); s=workspaces/$$n/settings.json; [ -f "$$s" ] && sed -n 's/^[[:space:]]*"engine":[[:space:]]*"\([^"]*\)".*/\1/p' "$$s" | head -1)
ifeq ($(ACTIVE_ENGINE),pocket)
TTS_FEATURES ?= --features pocket
else
TTS_FEATURES ?=
endif

.PHONY: runtime tts

runtime:
	@mkdir -p "$(ORT_DIR)"
	@if [ -e "$(ORT_DIR)/libonnxruntime.so.$(ORT_VERSION)" ] && [ -e "$(ORT_DIR)/libonnxruntime.so" ] && [ -e "$(ORT_DIR)/libonnxruntime.so.1" ]; then \
		echo "onnxruntime $(ORT_VERSION) already staged in $(ORT_DIR)"; \
	else \
		set -e; \
		echo "fetching onnxruntime $(ORT_VERSION)"; \
		rm -rf "$(ORT_DIR)"; \
		mkdir -p "$(ORT_DIR)"; \
		cd "$(ORT_DIR)"; \
		curl -fsSL -o ort.tgz "$(ORT_URL)"; \
		echo "$(ORT_TARBALL_SHA256)  ort.tgz" | shasum -a 256 -c -; \
		tar xzf ort.tgz --strip-components=2 \
			onnxruntime-linux-x64-$(ORT_VERSION)/lib/libonnxruntime.so.$(ORT_VERSION) \
			onnxruntime-linux-x64-$(ORT_VERSION)/lib/libonnxruntime.so.1 \
			onnxruntime-linux-x64-$(ORT_VERSION)/lib/libonnxruntime.so; \
		rm -f ort.tgz; \
		echo "staged: $$(ls | tr '\n' ' ')"; \
	fi

tts: runtime
	@if [ ! -x "$(CARGO_BIN_DIR)/cargo-zigbuild" ] && ! command -v cargo-zigbuild >/dev/null 2>&1; then \
		echo "cargo-zigbuild is required: $(CARGO) install cargo-zigbuild"; exit 1; fi
	@[ -x "$(ZIG)" ] || { echo "zig is required (looked for $(ZIG)): https://ziglang.org/download"; exit 1; }
	PATH="$(CARGO_BIN_DIR):$$PATH" ORT_LIB_LOCATION="$(ORT_DIR)" ORT_PREFER_DYNAMIC_LINK=1 \
		$(CARGO) zigbuild --release --target $(TTS_TARGET) -p bm-tts --bin bm-tts \
		$(TTS_FEATURES) \
		--manifest-path $(BACKEND_DIR)/Cargo.toml
	@echo "  engine $(or $(ACTIVE_ENGINE),none) -> features '$(or $(TTS_FEATURES),none)'"
	@ls -l "$(TTS_BIN)" | awk '{printf "  %d bytes  %s\n", $$5, $$NF}'
