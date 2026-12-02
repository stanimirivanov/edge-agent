"""Source and observed migration fingerprints for the Gateway browser profile."""

from __future__ import annotations

import hashlib
from pathlib import Path
import re


FINGERPRINT_VERSION = 1
OWNER_MIGRATIONS = {"research": "research-postgres", "marketData": "market-data-postgres"}
SHARED_MIGRATIONS = ("inbox-postgres", "outbox-postgres")
MIGRATION_FILE = re.compile(r"([0-9]{4})_[a-z][a-z0-9_]*\.sql")
CHECKSUM = re.compile(r"[0-9a-f]{64}")
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")


def source_inventory(root: Path, owner: str) -> list[tuple[str, str]]:
    records = []
    for scope in (*SHARED_MIGRATIONS, OWNER_MIGRATIONS[owner]):
        directory = root / "crates" / scope / "migrations"
        files = sorted(directory.glob("*.sql"))
        if not files:
            raise ValueError(f"missing source migrations for {scope}")
        for version, path in enumerate(files, start=1):
            match = MIGRATION_FILE.fullmatch(path.name)
            if match is None or int(match[1]) != version:
                raise ValueError(f"invalid source migration sequence for {scope}: {path.name}")
            checksum = hashlib.sha256(path.read_bytes()).hexdigest()
            records.append((f"{scope}/{path.name}", checksum))
    return records


def fingerprint(owner: str, records: list[tuple[str, str]]) -> str:
    canonical = f"edgeagent.gateway.browser.postgres/v{FINGERPRINT_VERSION}\n{owner}\n"
    canonical += "".join(f"{identity}\t{checksum}\n" for identity, checksum in records)
    return f"sha256:{hashlib.sha256(canonical.encode('ascii')).hexdigest()}"


def declaration(root: Path) -> dict:
    return {
        "fingerprintVersion": FINGERPRINT_VERSION,
        "supportedPair": {
            owner: fingerprint(owner, source_inventory(root, owner)) for owner in OWNER_MIGRATIONS
        },
    }


def validate_declaration(value: object) -> None:
    if isinstance(value, dict) and set(value) == {"fingerprintVersion", "supportedPair"}:
        version, pair = value["fingerprintVersion"], value["supportedPair"]
        if (
            type(version) is int and version == FINGERPRINT_VERSION
            and isinstance(pair, dict) and pair.keys() == OWNER_MIGRATIONS.keys()
            and all(isinstance(digest, str) and DIGEST.fullmatch(digest) for digest in pair.values())
        ):
            return
    raise ValueError("invalid Gateway database compatibility declaration")


def check_observation(compatibility: object, observation: object) -> None:
    validate_declaration(compatibility)
    if (
        not isinstance(observation, dict) or set(observation) != {"fingerprintVersion", "owners"}
        or type(observation["fingerprintVersion"]) is not int
        or observation["fingerprintVersion"] != FINGERPRINT_VERSION
        or not isinstance(observation["owners"], dict)
        or observation["owners"].keys() - OWNER_MIGRATIONS.keys()
    ):
        raise ValueError("invalid PostgreSQL owner migration observation")
    for owner in OWNER_MIGRATIONS:
        records = observation["owners"].get(owner)
        if not isinstance(records, list) or not records:
            raise ValueError(f"missing {owner} migration history")
        migrations = []
        for record in records:
            if not isinstance(record, dict) or set(record) != {"identity", "sha256"}:
                raise ValueError(f"incomplete {owner} migration record")
            identity, checksum = record["identity"], record["sha256"]
            if not isinstance(identity, str) or not isinstance(checksum, str):
                raise ValueError(f"invalid {owner} migration record")
            scope, _, filename = identity.partition("/")
            if (
                scope not in (*SHARED_MIGRATIONS, OWNER_MIGRATIONS[owner])
                or not MIGRATION_FILE.fullmatch(filename)
                or not CHECKSUM.fullmatch(checksum)
            ):
                raise ValueError(f"invalid {owner} migration identity or recorded checksum")
            migrations.append((identity, checksum))
        if fingerprint(owner, migrations) != compatibility["supportedPair"][owner]:
            raise ValueError(f"observed {owner} migration history does not match the supported pair")
