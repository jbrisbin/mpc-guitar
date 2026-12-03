#!/usr/bin/env python3
"""Build the Rust DSP, then use the pinned SDK for the plugin and packaging layout."""

import importlib.util
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
SDK_ROOT = ROOT / "vendor" / "mpc-plugin-builder-sdk"
PROJECT = ROOT / "plugins" / "MPC Guitar"
SDK_URL = "https://github.com/inmusic-software/mpc-plugin-builder-sdk.git"
SDK_REVISION = "c2a720c87dd68cec2d95fe0382099f9b279c3707"


def ensure_sdk():
    """Download the pinned SDK without coupling its Git object format to ours."""
    try:
        if not SDK_ROOT.exists():
            SDK_ROOT.parent.mkdir(parents=True, exist_ok=True)
            subprocess.run(["git", "clone", "--no-checkout", SDK_URL, str(SDK_ROOT)], check=True)
            subprocess.run(["git", "-C", str(SDK_ROOT), "checkout", "--detach", SDK_REVISION], check=True)
        revision = subprocess.check_output(
            ["git", "-C", str(SDK_ROOT), "rev-parse", "HEAD"], text=True
        ).strip()
        if revision != SDK_REVISION or not (SDK_ROOT / "tools" / "build.py").is_file():
            sys.exit("SDK checkout differs from the pinned revision. Move it aside and rerun make setup; it will not be overwritten.")
    except (FileNotFoundError, subprocess.CalledProcessError) as error:
        sys.exit("Could not prepare the SDK (Git and internet access are required): %s" % error)


if __name__ == "__main__":
    ensure_sdk()
    if sys.argv[1:] == ["--setup-sdk"]:
        print("SDK ready at " + SDK_REVISION)
        sys.exit(0)

spec = importlib.util.spec_from_file_location("mpc_sdk_build", SDK_ROOT / "tools" / "build.py")
sdk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sdk)


class RustBuilder(sdk.Builder):
    def dump_params(self, native_lib, params_json):
        if not super().dump_params(native_lib, params_json):
            raise sdk.BuildError("The native plugin failed to load; refusing to reuse a stale parameter dump.")
        return True

    def compile(self, label, argv, output, allow_version_script_retry=False):
        if self.toolchain != "zig" or label not in ("native", "arm32", "arm64"):
            raise sdk.BuildError("The Rust integration supports --toolchain zig and --target native|arm32|arm64|all.")

        targets = {
            "arm32": ("armv7-unknown-linux-gnueabihf", "cortex-a17"),
            "arm64": ("aarch64-unknown-linux-gnu", "cortex-a55"),
        }
        try:
            if label == "native":
                version = subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True)
                target = next(line.removeprefix("host: ") for line in version.splitlines() if line.startswith("host: "))
                cpu = None
            else:
                target, cpu = targets[label]

            target_dir = PROJECT / "build" / "rust"
            command = ["cargo", "build", "--locked", "--manifest-path", str(PROJECT / "dsp" / "Cargo.toml"),
                       "--target-dir", str(target_dir), "--target", target]
            if not self.args.debug:
                command.append("--release")
            flags = "-C relocation-model=pic"
            if cpu:
                flags += " -C target-cpu=" + cpu
            env = dict(os.environ, RUSTFLAGS=flags)
            sdk.log("  [rust/%s] %s" % (label, " ".join(command)))
            subprocess.run(command, cwd=ROOT, env=env, check=True)
        except FileNotFoundError as error:
            raise sdk.BuildError("Install Rust with rustup and put cargo/rustc on PATH: %s" % error) from error
        except subprocess.CalledProcessError as error:
            raise sdk.BuildError("Rust build failed: %s" % error) from error

        profile = "debug" if self.args.debug else "release"
        library = "mpc_guitar_dsp.lib" if "windows-msvc" in target else "libmpc_guitar_dsp.a"
        argv = argv + [str(target_dir / target / profile / library)]
        if label == "native":
            # Keep Rust archive internals private, as in the SDK's ARM builds.
            if sdk.IS_MAC:
                argv += ["-Wl,-dead_strip", "-Wl,-exported_symbol,_VSTPluginMain",
                         "-Wl,-exported_symbol,_main_macho"]
            elif sdk.IS_WINDOWS:
                argv.append("-Wl,--gc-sections")
            else:
                argv += ["-Wl,--version-script=" + sdk.EXPORTS_MAP, "-Wl,--gc-sections"]
        if not sdk.IS_WINDOWS:
            argv.append("-lm")
        if label != "native" or sys.platform.startswith("linux"):
            argv.append("-Wl,--no-undefined")
        return super().compile(label, argv, output, allow_version_script_retry)


if __name__ == "__main__":
    sdk.Builder = RustBuilder
    sys.exit(sdk.main([str(PROJECT), *sys.argv[1:]]))
