"""Pack and exercise the common counter component in the actual target's GUI."""

import argparse
import hashlib
import json
import platform
import subprocess
import tarfile
from pathlib import Path


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def verify(component, expected_hash, binaries, output):
    target, executable = {
        ("Linux", "x86_64"): ("linux-x86-64", "Counter/omochi-app"),
        ("Windows", "amd64"): ("windows-x86-64", "Counter/omochi-app.exe"),
        ("Darwin", "arm64"): ("macos-arm64", "Counter.app/Contents/MacOS/omochi-app"),
    }[(platform.system(), platform.machine().lower())]
    output.mkdir(parents=True, exist_ok=True)
    executable = output / executable
    bundle = output / executable.relative_to(output).parts[0]
    suffix = executable.suffix
    if sha256(component) != expected_hash:
        raise ValueError("input differs from the common build")
    subprocess.run(
        [
            binaries / ("omochi" + suffix),
            "pack",
            component,
            "--host",
            binaries / ("omochi-app-host" + suffix),
            "--target",
            target,
            "--output",
            bundle,
        ],
        check=True,
    )
    if sha256(executable.with_name("app.wasm")) != expected_hash:
        raise ValueError("pack changed component bytes")
    result = subprocess.run(
        [executable.resolve(), "--check-counter", "--trace"],
        cwd=output,
        check=False,
        capture_output=True,
        text=True,
        timeout=90,
    )
    print(result.stdout, result.stderr, sep="", flush=True)
    result.check_returncode()
    trace = [json.loads(line) for line in result.stdout.splitlines()]
    actions = [
        entry["message"]["action"] for entry in trace if entry["direction"] == "action"
    ]
    if len(actions) != 1 or actions[0]["name"] != "increment":
        raise ValueError(f"expected exactly one increment action, got {actions}")
    for label in ("0", "1"):
        if not (output / f"counter-{label}.png").is_file():
            raise ValueError(f"missing frame for count {label}")
    (output / "trace.jsonl").write_text(result.stdout, encoding="utf-8")
    (output / "component.sha256").write_text(expected_hash + "\n", encoding="utf-8")
    with tarfile.open(output / f"counter-{target}.tar.gz", "w:gz") as archive:
        archive.add(bundle, arcname=bundle.name)
    print(f"{target}: packed {expected_hash}, rendered 0 -> 1")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("component", type=Path)
    parser.add_argument("sha256")
    parser.add_argument("binaries", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    verify(args.component, args.sha256, args.binaries, args.output)
