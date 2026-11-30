#!/usr/bin/env python3
"""Build pinned historical binaries from Git and qualify mixed-version account state."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory


PRE_TRACE = "63b34f508a266ac7027d637fe64dfc41455ffc7d"
PRE_REPORT_SOCKET = "dbb8741c08193462c96be839cf0aeeec0eb389fd"
PROJECTOR = "edgeagent-audit-projector"
SIMULATOR = "edgeagent-execution-simulator"
TEST = ["test", "--locked", "-p", "edgeagent-event-spine-conformance",
        "--test", "account_admission", "--", "--ignored"]


def archive(root: Path, revision: str, destination: Path) -> None:
    ancestry = subprocess.run(["git", "merge-base", "--is-ancestor", revision, "HEAD"],
                              cwd=root, check=False)
    if ancestry.returncode:
        raise RuntimeError(f"required ancestor {revision} unavailable; use a full checkout")
    destination.mkdir()
    with subprocess.Popen(["git", "archive", revision], cwd=root, stdout=subprocess.PIPE) as git:
        with tarfile.open(fileobj=git.stdout, mode="r|") as stream:
            stream.extractall(destination, filter="data")
        if git.wait():
            raise RuntimeError("historical source archive failed")


def build(source: Path, target: Path, output: Path, label: str,
          binaries: dict[str, str]) -> dict[str, str]:
    command = ["cargo", "build", "--locked", "--target-dir", str(target),
               "--message-format=json-render-diagnostics"]
    for package in sorted(set(binaries.values())):
        command.extend(["-p", package])
    for binary in binaries:
        command.extend(["--bin", binary])
    result = subprocess.run(command, cwd=source, stdout=subprocess.PIPE, check=True, text=True)
    paths = {}
    for line in result.stdout.splitlines():
        message = json.loads(line)
        name = message.get("target", {}).get("name")
        if message.get("reason") == "compiler-artifact" and name in binaries and message.get("executable"):
            paths[name] = str(shutil.copy2(message["executable"], output / f"{label}-{name}"))
    if paths.keys() != binaries.keys():
        raise RuntimeError("Cargo did not return every required executable")
    return paths


def main() -> int:
    if sys.argv[1:] != TEST or not os.environ.get("EDGEAGENT_POSTGRES_URL"):
        print("expected the protected account proof and its PostgreSQL fixture", file=sys.stderr)
        return 1
    root = Path(__file__).resolve().parent.parent
    target = root / "target"
    target.mkdir(exist_ok=True)
    with TemporaryDirectory(prefix="m08-binaries-", dir=target) as temporary:
        output = Path(temporary)
        for name, revision in [("writer-source", PRE_TRACE), ("reader-source", PRE_REPORT_SOCKET)]:
            archive(root, revision, output / name)
        writer = build(output / "writer-source", target / "m08-legacy-writer", output, "legacy",
                       {"account-worker": "edgeagent-event-spine-conformance"})
        readers = {PROJECTOR: PROJECTOR, SIMULATOR: SIMULATOR}
        previous = build(output / "reader-source", target / "m08-previous-readers", output, "previous", readers)
        current = build(root, target, output, "current", readers)
        env = {**os.environ,
               "EDGEAGENT_LEGACY_ACCOUNT_WORKER": writer["account-worker"],
               "EDGEAGENT_PREVIOUS_PROJECTOR": previous[PROJECTOR],
               "EDGEAGENT_PREVIOUS_SIMULATOR": previous[SIMULATOR],
               "EDGEAGENT_CURRENT_PROJECTOR": current[PROJECTOR],
               "EDGEAGENT_CURRENT_SIMULATOR": current[SIMULATOR]}
        return subprocess.run(["cargo", *TEST], cwd=root, env=env, check=False).returncode


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, subprocess.CalledProcessError, tarfile.TarError, RuntimeError) as error:
        print(f"account compatibility setup failed: {error}", file=sys.stderr)
        raise SystemExit(1)
