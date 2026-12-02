#!/usr/bin/env python3
"""Generate the tagged Gateway release predicate from source-owned inputs."""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re
import sys
import tomllib

from gateway_database_compatibility import check_observation, declaration, validate_declaration
from prepare_release import build_release_plan


SCHEMA_VERSION = 2
PREDICATE_TYPES = {
    version: f"https://github.com/stanimirivanov/edge-agent/attestations/gateway-deployment-handoff/v{version}"
    for version in (1, SCHEMA_VERSION)
}
PREDICATE_TYPE = PREDICATE_TYPES[SCHEMA_VERSION]
CONTRACT_VERSION = "1.0.0"
MAX_EVIDENCE_BYTES = 2 * 1024 * 1024


def read_toml(path: Path) -> dict:
    with path.open("rb") as source:
        return tomllib.load(source)


def schema_pin(root: Path, contract: str) -> dict[str, str]:
    directory = root / "crates" / "contracts" / "browser" / contract / CONTRACT_VERSION
    manifest = json.loads((directory / "manifest.json").read_bytes())
    published = (directory / "openapi.json").read_bytes()
    pin = {
        "contract": f"edgeagent.gateway.browser.{contract}",
        "version": CONTRACT_VERSION,
        "sha256": hashlib.sha256(published).hexdigest(),
    }
    if manifest != {**pin, "schema": "openapi.json"}:
        raise ValueError(f"{contract} schema bytes do not match the published manifest")
    return pin


def build_handoff(root: Path, args: argparse.Namespace) -> dict:
    policy = read_toml(root / "supply-chain" / "release.toml")
    _, matrix = build_release_plan(
        root, tag=args.tag, repository=args.repository, registry=policy["registry"],
    )
    gateway = next(image for image in matrix["include"] if image["service"] == "gateway")
    if args.image != gateway["image"]:
        raise ValueError("the image must be the Gateway repository from the release plan")
    if re.fullmatch(r"sha256:[0-9a-f]{64}", args.digest) is None:
        raise ValueError("the Gateway image requires an immutable SHA-256 digest")
    if re.fullmatch(r"[0-9a-f]{40}", args.source_revision) is None:
        raise ValueError("the Gateway handoff requires a full source revision")

    inventory = read_toml(root / "deploy" / "images.toml")
    build = inventory["build"]
    user, group = map(int, build["runtime_user"].split(":"))
    if min(user, group) <= 0:
        raise ValueError("the Gateway image requires a non-root runtime identity")
    runtime = read_toml(root / "deploy" / "gateway-browser.toml")
    arguments = runtime.pop("arguments")
    if set(runtime) != {
        "profile", "readOnlyRootFilesystem", "allowPrivilegeEscalation", "dropCapabilities",
        "listener", "proxy", "sessions", "configuration", "dependencies", "lifecycle",
    } or arguments != ["serve-browser"]:
        raise ValueError("expected the complete Gateway browser runtime requirements")
    return {
        "schemaVersion": SCHEMA_VERSION,
        "component": inventory["images"]["gateway"]["component"],
        "source": {
            "repository": f"https://github.com/{args.repository}",
            "revision": args.source_revision,
            "tag": args.tag,
        },
        "image": {"repository": args.image, "digest": args.digest, "platform": policy["platform"]},
        "databaseCompatibility": declaration(root),
        "browserApiContracts": [schema_pin(root, name) for name in ("research-outcome", "session")],
        "runtime": {**runtime, "command": [build["entrypoint"], *arguments],
                    "runAsUser": user, "runAsGroup": group},
    }


def read_unique_json(path: Path) -> object:
    def unique_fields(pairs: list[tuple[str, object]]) -> dict[str, object]:
        fields = dict(pairs)
        if len(fields) != len(pairs):
            raise ValueError("Gateway evidence has duplicate JSON fields")
        return fields

    with path.open("rb") as source:
        evidence = source.read(MAX_EVIDENCE_BYTES + 1)
    if len(evidence) > MAX_EVIDENCE_BYTES:
        raise ValueError("Gateway evidence exceeds the 2 MiB input limit")
    return json.loads(evidence, object_pairs_hook=unique_fields)


def check_verified_handoff(handoff_path: Path, verification_path: Path) -> None:
    """Compare the predicate and subject after the workflow's cryptographic gate."""
    expected = read_unique_json(handoff_path)
    version = expected["schemaVersion"]
    if type(version) is not int or version not in PREDICATE_TYPES:
        raise ValueError("unsupported Gateway handoff schema version")
    if version == SCHEMA_VERSION:
        validate_declaration(expected.get("databaseCompatibility"))
    elif "databaseCompatibility" in expected:
        raise ValueError("Gateway handoff v1 does not declare database compatibility")
    wanted = json.dumps(expected, sort_keys=True, allow_nan=False)
    image = expected["image"]
    digest = image["digest"].removeprefix("sha256:")
    results = read_unique_json(verification_path)
    mismatch = "verified attestation does not match the Gateway handoff and image subject"
    if not isinstance(results, list) or not results:
        raise ValueError(mismatch)
    for result in results:
        statement = result["verificationResult"]["statement"]
        subjects = statement["subject"]
        if not (
            statement["predicateType"] == PREDICATE_TYPES[version]
            and len(subjects) == 1
            and subjects[0]["name"] == image["repository"]
            and subjects[0]["digest"] == {"sha256": digest}
            and json.dumps(statement["predicate"], sort_keys=True, allow_nan=False) == wanted
        ):
            raise ValueError(mismatch)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    write = commands.add_parser("write", help="generate the predicate from tagged source")
    for option in ("image", "digest", "tag", "repository", "source-revision"):
        write.add_argument(f"--{option}", required=True)
    write.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    write.add_argument("--output", type=Path, required=True)
    verify = commands.add_parser("verify", help="compare trusted verifier output to the predicate")
    verify.add_argument("--handoff", type=Path, required=True)
    verify.add_argument("--verification", type=Path, required=True)
    database = commands.add_parser("check-database", help="compare an independently observed database state to an authenticated handoff")
    database.add_argument("--handoff", type=Path, required=True)
    database.add_argument("--observation", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        if args.command == "write":
            handoff = build_handoff(args.root, args)
            args.output.parent.mkdir(parents=True, exist_ok=True)
            args.output.write_text(
                json.dumps(handoff, indent=2, sort_keys=True) + "\n", encoding="utf-8",
            )
        elif args.command == "verify":
            check_verified_handoff(args.handoff, args.verification)
            print("OK: verified Gateway handoff matches the generated predicate and OCI subject")
        else:
            handoff = read_unique_json(args.handoff)
            if (
                not isinstance(handoff, dict)
                or type(handoff.get("schemaVersion")) is not int
                or handoff["schemaVersion"] != SCHEMA_VERSION
            ):
                raise ValueError("database compatibility requires a Gateway handoff v2")
            check_observation(handoff.get("databaseCompatibility"), read_unique_json(args.observation))
            print("OK: observed PostgreSQL owner migration histories match the supported pair")
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"Gateway handoff failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
