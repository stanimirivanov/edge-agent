"""Exercise synthetic PostgreSQL migration qualification at its command boundary."""

import json
from pathlib import Path
import subprocess
import sys
import unittest


ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "qualify_gateway_database.py"
SCHEMAS = {"research-postgres": "research_review", "market-data-postgres": "market_review"}


def entry(session: str, statement: str) -> dict:
    return {"session_id": session, "message": f"statement: {statement}"}


def preparation_log() -> list[dict]:
    return [
        entry(schema, statement)
        for owner, schema in SCHEMAS.items()
        for statement in (
            "BEGIN",
            f"CREATE SCHEMA {schema}",
            *(
                path.read_text(encoding="utf-8")
                for scope in ("inbox-postgres", "outbox-postgres", owner)
                for path in sorted((ROOT / "crates" / scope / "migrations").glob("*.sql"))
            ),
            "COMMIT",
        )
    ]


class QualifyGatewayDatabaseTests(unittest.TestCase):
    def qualify(self, log: list[object]) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, str(SCRIPT), *SCHEMAS.values()],
            input="".join(json.dumps(line) + "\n" for line in log),
            cwd=ROOT, capture_output=True, text=True, check=False, timeout=10,
        )

    def test_refuses_additional_raw_sql_from_either_preparation_session(self) -> None:
        prepared = preparation_log()
        read = {"session_id": "research_review", "message": "execute sqlx_s_1: SELECT 1"}
        result = self.qualify([*prepared, read])
        self.assertEqual(result.returncode, 0, result.stderr)
        for schema in SCHEMAS.values():
            with self.subTest(schema=schema):
                extra = [
                    entry(schema, "BEGIN"),
                    entry(schema, f"CREATE TABLE {schema}.unqualified_migration(id bigint)"),
                    entry(schema, "COMMIT"),
                ]
                result = self.qualify(prepared + extra)
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertIn("unqualified SQL after synthetic", result.stderr)
                self.assertNotIn("unqualified_migration", result.stderr)

    def test_refuses_malformed_log_records_without_emitting_their_contents(self) -> None:
        for bad_record in ([], {"session_id": "test", "message": 0}):
            with self.subTest(record=bad_record):
                result = self.qualify([bad_record, *preparation_log()])
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertEqual(result.stderr, "synthetic PostgreSQL migration receipts are unreadable\n")
