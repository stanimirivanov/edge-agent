#!/usr/bin/env python3
"""Check migration receipts from the isolated packaged-owner proof's PostgreSQL log."""

from __future__ import annotations

import argparse
import copy
import hashlib
import json
from pathlib import Path
import sys

from gateway_database_compatibility import (
    FINGERPRINT_VERSION,
    check_observation,
    declaration,
    source_inventory,
)


def applied_checksums(schemas: dict[str, str]) -> dict[str, list[str]]:
    starts = {f"CREATE SCHEMA {schema}": owner for owner, schema in schemas.items()}
    transactions: set[str] = set()
    active: dict[str, str] = {}
    preparers: dict[str, str] = {}
    committed = {}
    checksums: dict[str, list[str]] = {}
    for line in sys.stdin.buffer:
        if not line.endswith(b"\n"):
            # PostgreSQL may have just started writing its final log line.
            break
        entry = json.loads(line)
        if not isinstance(entry, dict) or not isinstance(entry.get("message"), str):
            raise TypeError("invalid synthetic PostgreSQL log entry")
        session = entry.get("session_id")
        if session is not None and not isinstance(session, str):
            raise TypeError("invalid synthetic PostgreSQL log session")
        if not session:
            continue
        owner = active.get(session)
        if owner and entry.get("error_severity") in {"ERROR", "FATAL", "PANIC"}:
            raise ValueError(f"synthetic {owner} migration transaction failed")
        message = entry["message"]
        if not message.startswith("statement: "):
            if owner and message.startswith("execute "):
                raise ValueError(f"synthetic {owner} migration identity has no raw SQL record")
            continue
        statement = message.removeprefix("statement: ")
        if statement == "BEGIN":
            if owner:
                raise ValueError(f"unexpected synthetic {owner} migration transaction")
            transactions.add(session)
        elif statement in starts:
            owner = starts[statement]
            if session not in transactions or session in preparers or owner in checksums:
                raise ValueError(f"unbound synthetic {owner} migration transaction")
            active[session] = owner
            preparers[session] = owner
            checksums[owner] = []
        elif statement in {"ROLLBACK", "COMMIT"}:
            transactions.discard(session)
            if owner:
                del active[session]
                if statement == "COMMIT":
                    committed[owner] = checksums[owner]
        elif owner:
            checksums[owner].append(hashlib.sha256(statement.encode("utf-8")).hexdigest())
        elif session in preparers:
            raise ValueError(f"unqualified SQL after synthetic {preparers[session]} migration transaction")
    return committed


def check_fixture(root: Path, schemas: dict[str, str]) -> None:
    committed = applied_checksums(schemas)
    observed = {"fingerprintVersion": FINGERPRINT_VERSION, "owners": {}}
    for owner in schemas:
        actual = committed.get(owner, [])
        expected = source_inventory(root, owner)
        if len(actual) != len(expected):
            raise ValueError(f"missing or unqualified synthetic {owner} migration receipts")
        observed["owners"][owner] = [
            {"identity": identity, "sha256": checksum}
            for (identity, _), checksum in zip(expected, actual, strict=True)
        ]
    supported = declaration(root)
    check_observation(supported, observed)
    for owner in schemas:
        changed = copy.deepcopy(observed)
        changed["owners"][owner][-1]["sha256"] = "0" * 64
        try:
            check_observation(supported, changed)
        except ValueError:
            continue
        raise ValueError(f"compatibility accepted a changed synthetic {owner} migration receipt")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("research_schema")
    parser.add_argument("market_data_schema")
    args = parser.parse_args()
    try:
        check_fixture(
            Path(__file__).resolve().parents[1],
            {"research": args.research_schema, "marketData": args.market_data_schema},
        )
    except (OSError, KeyError, TypeError, RecursionError, UnicodeError, json.JSONDecodeError):
        # Never include the contents of a PostgreSQL statement log in diagnostics.
        print("synthetic PostgreSQL migration receipts are unreadable", file=sys.stderr)
        return 1
    except ValueError as error:
        print(error, file=sys.stderr)
        return 1
    print("OK: packaged Gateway qualified the declared PostgreSQL owner migration pair")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
