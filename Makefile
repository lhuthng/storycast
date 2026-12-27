# storycast — one-command operations.
#
# `bm` is the single entry point.
#
#   make build                  compile the workspace
#   make bm                     compile only the `bm` binary
#   make run WS=<name>          run the pipeline (`UNTIL=merge.mix` by default)
#   make plan WS=<name>         show what `bm run` would run
#   make worker AT=<host:port>  join a conductor as a worker
#   make test                   full test suite + clippy
#
# Variables:
#   ROOT       storycast root for bm            (default .)
#   ORIGINS    model origins folder             (default <root>/origins)
#   WS         workspace name for run/plan
#   UNTIL      last step for bm run             (default merge.mix)
#   FIRST      first chapter of the range
#   LAST       last chapter of the range
#   PLAN       1 to pass --plan to `run`
#   LISTEN     host:port for `bm run --listen`
#   WAIT       seconds to wait for a worker     (default 30)
#   AT         conductor host:port for `bm worker`
#   NAME       worker name                      (default worker)
#   SECRET     worker join secret
#   SECRET_FILE worker join secret file
#   CACHE      worker cache directory
#   RUNTIME    extra `--runtime` values, space-separated

BACKEND_DIR := backend
BIN := $(BACKEND_DIR)/target/debug
BM := $(BIN)/bm
ROOT ?= .
UNTIL ?= merge.mix
WAIT ?= 30
NAME ?= worker
PLAN ?=
FIRST ?=
LAST ?=
LISTEN ?=
ORIGINS ?=
CACHE ?=
RUNTIME ?=

# `cargo` is not always on PATH — a rustup shim lives in ~/.cargo/bin, which a
# non-login shell may not have. Fall back to it rather than failing obscurely.
CARGO := $(shell command -v cargo 2>/dev/null || echo $(HOME)/.cargo/bin/cargo)
# cargo's sibling tools live beside it; `cargo-zigbuild` shells out to `zig`, so
# both have to be findable on PATH for the build, not just for the check.
CARGO_BIN_DIR := $(patsubst %/,%,$(dir $(CARGO)))
ZIG := $(shell command -v zig 2>/dev/null || echo $(CARGO_BIN_DIR)/zig)

.PHONY: all build bm run plan worker test

all: bm

build:
	$(CARGO) build --workspace --manifest-path $(BACKEND_DIR)/Cargo.toml

bm:
	$(CARGO) build -p bm-kernel --bin bm --manifest-path $(BACKEND_DIR)/Cargo.toml

run: bm
ifndef WS
	$(error WS is required: make run WS=<workspace>)
endif
	$(BM) --root "$(ROOT)" $(if $(ORIGINS),--origins "$(ORIGINS)") \
		run "$(WS)" --until "$(UNTIL)" \
		$(if $(FIRST),--first "$(FIRST)") \
		$(if $(LAST),--last "$(LAST)") \
		$(if $(LISTEN),--listen "$(LISTEN)" --wait "$(WAIT)") \
		$(if $(filter-out 0,$(PLAN)),--plan)

plan: bm
ifndef WS
	$(error WS is required: make plan WS=<workspace>)
endif
	$(BM) --root "$(ROOT)" $(if $(ORIGINS),--origins "$(ORIGINS)") \
		run "$(WS)" --until "$(UNTIL)" \
		$(if $(FIRST),--first "$(FIRST)") \
		$(if $(LAST),--last "$(LAST)") \
		--plan

worker: bm
ifndef AT
	$(error AT is required: make worker AT=<host:port> SECRET_FILE=<file>)
endif
ifndef SECRET_FILE
ifndef SECRET
	$(error SECRET_FILE or SECRET is required)
endif
endif
	$(BM) --root "$(ROOT)" worker --at "$(AT)" --name "$(NAME)" \
		$(if $(SECRET_FILE),--secret-file "$(SECRET_FILE)",--secret "$(SECRET)") \
		$(if $(CACHE),--cache "$(CACHE)") \
		$(foreach runtime,$(RUNTIME),--runtime "$(runtime)")

test:
	$(CARGO) test --workspace --manifest-path $(BACKEND_DIR)/Cargo.toml
	$(CARGO) clippy --all-targets --manifest-path $(BACKEND_DIR)/Cargo.toml -- -D warnings
