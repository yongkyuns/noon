#!/usr/bin/env python3
"""Build a local Noon Sketch application package."""

import argparse
import json
from pathlib import Path
import platform
import plistlib
import shutil
import subprocess
import sys
import tempfile


APP = Path(__file__).resolve().parent
ROOT = APP.parent.parent
MANIFEST = APP / "Cargo.toml"
WASM_TARGET = "wasm32-unknown-unknown"


def build(target, package, equations):
    command = ["cargo", "build", "--release", "--locked", "--manifest-path", str(MANIFEST)]
    if target == "web":
        command.extend(["--target", WASM_TARGET, "--lib"])
    else:
        version = subprocess.check_output(["rustc", "-vV"], cwd=APP, text=True)
        host = next(line[6:] for line in version.splitlines() if line.startswith("host: "))
        command.extend(["--target", host, "--bin", package["name"]])
    if equations:
        command.extend(["--features", "equations"])

    artifact = None
    with subprocess.Popen(
        [*command, "--message-format=json-render-diagnostics"],
        cwd=APP, stdout=subprocess.PIPE, text=True,
    ) as process:
        for line in process.stdout:
            message = json.loads(line)
            if message["reason"] == "compiler-message":
                print(message["message"]["rendered"] or "", end="", file=sys.stderr)
            elif message["reason"] == "compiler-artifact" and message["package_id"] == package["id"]:
                if target == "web":
                    for filename in message["filenames"]:
                        if Path(filename).suffix == ".wasm":
                            artifact = Path(filename)
                elif message["executable"]:
                    artifact = Path(message["executable"])
        if process.wait():
            raise ValueError("Cargo build failed.")
    if artifact is None or not artifact.is_file():
        raise ValueError("Cargo did not produce the Sketch runtime.")
    return artifact


def copy_notices(destination):
    destination.mkdir(parents=True, exist_ok=True)
    shutil.copy2(ROOT / "LICENSE", destination / "LICENSE")
    notices = destination / "licenses"
    notices.mkdir()
    shutil.copytree(ROOT / "licenses/typst-assets-0.15.1", notices / "typst-assets-0.15.1")
    shutil.copy2(ROOT / "crates/noon/assets/arimo/OFL.txt", notices / "Arimo-OFL.txt")
    for license_name in (
        "material-symbols-LICENSE.txt",
        "GoogleSansCode-OFL.txt",
        "sublime-packages-LICENSE.txt",
        "syntect-LICENSE.txt",
    ):
        shutil.copy2(APP / "assets" / license_name, notices)


def web_package(artifact, stage, package):
    shutil.copy2(APP / "web/index.html", stage / "index.html")
    module = package["name"].replace("-", "_")
    subprocess.run(
        ["wasm-bindgen", str(artifact), "--target", "web", "--out-name", module,
         "--out-dir", str(stage / "pkg"), "--no-typescript"],
        check=True,
    )
    copy_notices(stage)
    return "Serve this folder on HTTPS or localhost and open index.html in a WebGPU browser."


def macos_package(artifact, stage, package):
    bundle = stage / "Noon Sketch.app"
    contents = bundle / "Contents"
    executable = contents / "MacOS" / "NoonSketch"
    executable.parent.mkdir(parents=True)
    shutil.copy2(artifact, executable, follow_symlinks=True)
    info = {
        "CFBundleDevelopmentRegion": "en",
        "CFBundleDisplayName": "Noon Sketch",
        "CFBundleExecutable": executable.name,
        "CFBundleIdentifier": "io.github.yongkyuns.noon.sketch",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleName": "Noon Sketch",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": package["version"],
        "CFBundleVersion": package["version"],
        "NSHighResolutionCapable": True,
    }
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    copy_notices(contents / "Resources")
    subprocess.run(["codesign", "--force", "--sign", "-", str(bundle)], check=True)
    subprocess.run(["codesign", "--verify", "--strict", str(bundle)], check=True)
    return "Open Noon Sketch.app on the Mac architecture used to build it."


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=["macos", "web"])
    parser.add_argument("destination", type=Path, help="new directory for the package")
    parser.add_argument("--equations", action="store_true", help="include the Typst equation compiler")
    args = parser.parse_args()

    destination = args.destination.absolute()
    if destination.exists() or destination.is_symlink():
        parser.exit(1, f"Package destination already exists: {destination}\n")
    if args.target == "macos" and platform.system() != "Darwin":
        parser.exit(1, "Build the macOS package on macOS.\n")
    try:
        metadata = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--no-deps", "--locked", "--format-version", "1",
             "--manifest-path", str(MANIFEST)],
            cwd=APP,
        ))
        package, = metadata["packages"]
        if args.target == "web":
            version = next(dep["req"] for dep in package["dependencies"] if dep["name"] == "wasm-bindgen")
            installed = subprocess.check_output(["wasm-bindgen", "--version"], text=True).strip()
            if installed != f"wasm-bindgen {version.removeprefix('=')}":
                raise ValueError(f"Expected wasm-bindgen {version}, found {installed}.")

        artifact = build(args.target, package, args.equations)
        destination.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix=".noon-sketch-", dir=destination.parent) as staging:
            stage = Path(staging) / "package"
            stage.mkdir()
            launch = (web_package if args.target == "web" else macos_package)(artifact, stage, package)
            examples = stage / "examples"
            examples.mkdir()
            shutil.copy2(APP / "examples" / "signal-handoff.noon", examples)
            if args.equations:
                shutil.copy2(APP / "examples" / "rise-over-run.noon", examples)
                hint = "Open Drawing files and choose Signal handoff or Rise over run."
            else:
                hint = "Open Drawing files and choose Signal handoff. Build with --equations for Typst."
            (stage / "README.txt").write_text(f"Noon Sketch\n\n{launch}\n\n{hint}\n", encoding="utf-8")
            # mkdir is exclusive and leaves other packages alone if two builds use
            # the same destination. Move the finished directory on this filesystem.
            destination.mkdir()
            try:
                stage.rename(destination)
            except OSError:
                destination.rmdir()
                raise
        print(destination)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Could not package Noon Sketch: {error}\n")


if __name__ == "__main__":
    main()
