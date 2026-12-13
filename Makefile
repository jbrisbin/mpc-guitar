PYTHON ?= python3
SDK := vendor/mpc-plugin-builder-sdk
PROJECT := plugins/MPC Guitar
NATIVE_EXT := $(if $(filter Darwin,$(shell uname -s)),dylib,so)

.PHONY: all setup build native test validate package clean

all: build

setup:
	$(PYTHON) tools/build.py --setup-sdk

build: setup
	$(PYTHON) tools/build.py

native: setup
	$(PYTHON) tools/build.py --target native

test: native
	cargo test --locked --manifest-path "$(PROJECT)/dsp/Cargo.toml" --target-dir "$(PROJECT)/build/rust"
	$(PYTHON) tools/test_plugin.py "$(PROJECT)/build/native/mpc-guitar.$(NATIVE_EXT)"
	$(SDK)/.sdk-tools/host_sim "$(PROJECT)/build/native/mpc-guitar.$(NATIVE_EXT)" test --seconds 3 --wav "$(PROJECT)/build/test.wav"

validate: build
	$(PYTHON) $(SDK)/tools/validate.py "$(PROJECT)"

package: build
	$(MAKE) test
	$(PYTHON) $(SDK)/tools/package.py "$(PROJECT)"

clean:
	rm -rf "$(PROJECT)/build" "$(PROJECT)/dist" "$(PROJECT)/dsp/target"
