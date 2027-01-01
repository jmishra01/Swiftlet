PYTHON := ./.venv/bin/python
PIP := ./.venv/bin/pip
MATURIN := ./.venv/bin/maturin
WHEEL_DIR := target/wheels
PYTHONPATH_LOCAL := pyswiftlet/python
PY_EXTENSION_GLOB := pyswiftlet/python/swiftlet/*.so
ROUNDS ?= 200
REPETITIONS ?= 50
ALGORITHM ?= earley

.PHONY: check-rust format-rust format-check-rust lint-rust doc-rust build-rust test-rust build-python build-python-extension test-python bench-rust compare-parsers bench-python check-examples rust-example clean-python-artifacts

check-rust: format-check-rust lint-rust test-rust check-examples doc-rust

format-rust:
	cargo fmt --all

format-check-rust:
	cargo fmt --all -- --check

lint-rust:
	cargo clippy --workspace --all-targets --all-features -- -D warnings

doc-rust:
	RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps

build-rust:
	cargo build -p swiftlet --release

test-rust:
	cargo test --workspace --all-features

bench-rust:
	cargo bench -p swiftlet -q

# Fails if an example does not work. `make rust-example` shows what they print.
check-examples:
	.github/scripts/run-examples.sh

rust-example:
	for f in crates/swiftlet/examples/*.rs; do \
		echo "-------------------------------------------"; \
		echo  "$$(basename "$${f%.rs}")"; \
		echo "-------------------------------------------"; \
		cargo run -p swiftlet --example "$$(basename "$${f%.rs}")" -q; \
	done

# Compares Swiftlet with other Rust parsers.
compare-parsers:
	cd benchmarks && cargo run --release -- $(PARSER)

# Compares Swiftlet with Lark. Needs `make build-python-extension` and benchmarks/python/requirements.txt.
bench-python:
	$(PYTHON) benchmarks/python/compare_lark.py

coverage-rust:
	cargo llvm-cov

build-python:
	mkdir -p $(WHEEL_DIR)
	env -u VIRTUAL_ENV PYO3_PYTHON=$(abspath $(PYTHON)) $(MATURIN) build --release -m pyswiftlet/Cargo.toml -o $(WHEEL_DIR)
	$(PIP) install --force-reinstall $$(ls -t $(WHEEL_DIR)/swiftlet-*.whl | head -n 1)

build-python-extension:
	env -u VIRTUAL_ENV PYO3_PYTHON=$(abspath $(PYTHON)) $(MATURIN) develop --release -m pyswiftlet/Cargo.toml

test-python:
	@set -e; \
	trap '$(MAKE) clean-python-artifacts' EXIT; \
	$(MAKE) build-python-extension; \
	PYTHONPATH=$(PYTHONPATH_LOCAL) $(PYTHON) -m unittest discover -s pyswiftlet/tests -v

clean-python-artifacts:
	find pyswiftlet -type d -name __pycache__ -prune -exec rm -rf {} +
	rm -rf pyswiftlet/python/swiftlet/libpyswiftlet*
	rm -f $(PY_EXTENSION_GLOB)

