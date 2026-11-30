#!/usr/bin/env python3
"""Build the real Audit Projector and run the protected account history proofs."""

import json
import os
from pathlib import Path
import subprocess
import sys


def main() -> int:
    root = Path(__file__).resolve().parent.parent
    command = ["test", "--locked", "-p", "edgeagent-execution-simulator",
               "--test", "account_history", "--", "--ignored"]
    if sys.argv[1:] != command or not os.environ.get("EDGEAGENT_POSTGRES_URL"):
        print("expected the protected account history proof and its PostgreSQL fixture", file=sys.stderr)
        return 1
    build = subprocess.run(
        ["cargo", "build", "--locked", "-p", "edgeagent-audit-projector",
         "--bin", "edgeagent-audit-projector", "--message-format=json-render-diagnostics"],
        cwd=root, stdout=subprocess.PIPE, text=True, check=False,
    )
    if build.returncode:
        return build.returncode
    for line in build.stdout.splitlines():
        message = json.loads(line)
        if (message.get("reason") == "compiler-artifact"
                and message["target"]["name"] == "edgeagent-audit-projector"
                and message.get("executable")):
            return subprocess.run(
                ["cargo", *command], cwd=root, check=False,
                env={**os.environ, "EDGEAGENT_PROCESS_PROJECTOR": message["executable"]},
            ).returncode
    print("build did not return the Audit Projector executable", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
