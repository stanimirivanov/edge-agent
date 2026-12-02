"""Exercise the tagged Gateway handoff and release verification command boundaries."""

from __future__ import annotations

import copy
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "gateway_handoff.py"
IMAGE = "ghcr.io/stanimirivanov/edge-agent-gateway"
DIGEST = "sha256:" + "ab" * 32
REVISION = "cd" * 20
TAG = "v1.2.3-rc.1"
PREDICATE = "https://github.com/stanimirivanov/edge-agent/attestations/gateway-deployment-handoff/v2"


class GatewayHandoffTests(unittest.TestCase):
    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.directory = Path(temporary.name)
        self.output = self.directory / "gateway-deployment-handoff.json"

    def run_script(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, str(SCRIPT), *args],
            cwd=ROOT, capture_output=True, text=True, check=False, timeout=10,
        )

    def generate(self, *, root: Path = ROOT, image: str = IMAGE, digest: str = DIGEST):
        return self.run_script(
            "write", "--root", str(root), "--image", image, "--digest", digest, "--tag", TAG,
            "--source-revision", REVISION, "--repository", "stanimirivanov/edge-agent",
            "--output", str(self.output),
        )

    def test_gateway_handoff_binds_runtime_and_both_schema_pins_to_one_digest(self) -> None:
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        handoff = json.loads(self.output.read_text(encoding="utf-8"))
        self.assertEqual(handoff["schemaVersion"], 2)
        self.assertEqual(handoff["databaseCompatibility"], {
            "fingerprintVersion": 1,
            "supportedPair": {
                "research": "sha256:56bb03d4e3f20f7e80baa2def2f91377e270efcaf8c73b623bf32c56b213a9e1",
                "marketData": "sha256:de9bcc64b50bca73c618a66577e23459c1c022d30d816c38d16cfeb3514f357b",
            },
        })
        self.assertEqual(handoff["component"], "edgeagent.gateway")
        self.assertEqual(handoff["image"], {
            "repository": IMAGE, "digest": DIGEST, "platform": "linux/amd64",
        })
        self.assertEqual(handoff["source"], {
            "repository": "https://github.com/stanimirivanov/edge-agent",
            "revision": REVISION, "tag": TAG,
        })
        self.assertEqual(handoff["runtime"]["command"], ["/edgeagent-service", "serve-browser"])
        self.assertEqual(handoff["runtime"]["runAsUser"], 65532)
        self.assertEqual(handoff["runtime"]["listener"]["bind"], "loopback")
        self.assertEqual(handoff["runtime"]["proxy"]["placement"], "gateway-pod")
        self.assertEqual(
            handoff["runtime"]["configuration"]["fixed"]["EDGEAGENT_GATEWAY_BROWSER_RESEARCH_BINARY"],
            "/edgeagent-owner/edgeagent-research",
        )
        self.assertEqual(
            [(pin["contract"], pin["version"], pin["sha256"]) for pin in handoff["browserApiContracts"]],
            [
                ("edgeagent.gateway.browser.research-outcome", "1.0.0",
                 "834a3eb812d0f631b9a8503a27d34f7268d06e83fd2f6b070adcbd1f61c514f0"),
                ("edgeagent.gateway.browser.session", "1.0.0",
                 "bc6ffe4232dbfeda02151dafd5e07aa58cd6313d92142c94a07b1d901bfb2458"),
            ],
        )


    def copy_release_inputs(self, root: Path) -> None:
        for directory in (
            "crates/contracts/browser", "crates/inbox-postgres/migrations",
            "crates/outbox-postgres/migrations", "crates/research-postgres/migrations",
            "crates/market-data-postgres/migrations", "deploy", "supply-chain",
        ):
            shutil.copytree(ROOT / directory, root / directory)

    def test_incomplete_runtime_requirements_are_refused(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            self.copy_release_inputs(root)
            runtime = root / "deploy/gateway-browser.toml"
            text = runtime.read_text(encoding="utf-8").split("[lifecycle]", 1)[0]
            runtime.write_text(text, encoding="utf-8")
            result = self.generate(root=root)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("complete Gateway browser runtime requirements", result.stderr)
            self.assertFalse(self.output.exists())

    def test_refuses_missing_or_changed_schema_bytes(self) -> None:
        for contract in ("research-outcome", "session"):
            for mutation in ("missing", "changed"):
                with self.subTest(contract=contract, mutation=mutation), tempfile.TemporaryDirectory() as temp:
                    root = Path(temp)
                    self.copy_release_inputs(root)
                    schema = root / "crates/contracts/browser" / contract / "1.0.0/openapi.json"
                    if mutation == "missing":
                        schema.unlink()
                    else:
                        schema.write_bytes(schema.read_bytes() + b"\n")
                    result = self.generate(root=root)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(contract, result.stderr)
                    self.assertFalse(self.output.exists())

    def test_refuses_other_service_or_mutable_image_identity(self) -> None:
        for image, digest in [(IMAGE + ":latest", DIGEST), (IMAGE.replace("gateway", "research"), DIGEST),
                              (IMAGE, "latest")]:
            with self.subTest(image=image, digest=digest):
                result = self.generate(image=image, digest=digest)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(self.output.exists())

    def test_verified_predicate_and_attested_subject_must_match(self) -> None:
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        verified = self.directory / "verified.json"
        for mutation in (
            "none", "payload", "research", "marketData", "missing-compatibility",
            "subject", "image", "revision", "predicate-type", "conflicting",
        ):
            with self.subTest(mutation=mutation):
                handoff = json.loads(self.output.read_text(encoding="utf-8"))
                statement = {
                    "predicate": handoff,
                    "predicateType": PREDICATE,
                    "subject": [{"name": IMAGE, "digest": {"sha256": DIGEST.split(":")[1]}}],
                }
                if mutation == "payload":
                    handoff["runtime"]["listener"]["bind"] = "all-interfaces"
                elif mutation in ("research", "marketData"):
                    handoff["databaseCompatibility"]["supportedPair"][mutation] = "sha256:" + "ef" * 32
                elif mutation == "missing-compatibility":
                    del handoff["databaseCompatibility"]
                elif mutation == "image":
                    handoff["image"]["digest"] = "sha256:" + "ef" * 32
                elif mutation == "revision":
                    handoff["source"]["revision"] = "ef" * 20
                elif mutation == "subject":
                    statement["subject"][0]["digest"] = {"sha256": "ef" * 32}
                elif mutation == "predicate-type":
                    statement["predicateType"] = "https://slsa.dev/provenance/v1"
                results = [{"verificationResult": {"statement": statement}}]
                if mutation == "conflicting":
                    conflicting = copy.deepcopy(results[0])
                    conflicting["verificationResult"]["statement"]["predicate"]["runtime"]["proxy"]["sameOrigin"] = False
                    results.append(conflicting)
                verified.write_text(json.dumps(results), encoding="utf-8")
                result = self.run_script("verify", "--handoff", str(self.output),
                                         "--verification", str(verified))
                if mutation == "none":
                    self.assertEqual(result.returncode, 0, result.stderr)
                else:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("verified attestation does not match", result.stderr)

    def test_verify_preserves_v1_without_granting_a_database_compatibility_claim(self) -> None:
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        handoff = json.loads(self.output.read_text(encoding="utf-8"))
        handoff["schemaVersion"] = 1
        del handoff["databaseCompatibility"]
        self.output.write_text(json.dumps(handoff), encoding="utf-8")
        verified = self.directory / "verified.json"
        statement = {
            "predicate": handoff,
            "predicateType": PREDICATE.removesuffix("/v2") + "/v1",
            "subject": [{"name": IMAGE, "digest": {"sha256": DIGEST.removeprefix("sha256:")}}],
        }
        verified.write_text(json.dumps([{"verificationResult": {"statement": statement}}]), encoding="utf-8")
        result = self.run_script("verify", "--handoff", str(self.output), "--verification", str(verified))
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_verify_refuses_a_v2_handoff_without_a_complete_declaration(self) -> None:
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        expected = json.loads(self.output.read_text(encoding="utf-8"))
        verified = self.directory / "verified.json"
        for mutation in ("missing", "unknown-version", "missing-research", "missing-market-data"):
            with self.subTest(mutation=mutation):
                handoff = copy.deepcopy(expected)
                if mutation == "missing":
                    del handoff["databaseCompatibility"]
                elif mutation == "unknown-version":
                    handoff["databaseCompatibility"]["fingerprintVersion"] = 99
                else:
                    owner = "research" if mutation == "missing-research" else "marketData"
                    del handoff["databaseCompatibility"]["supportedPair"][owner]
                self.output.write_text(json.dumps(handoff), encoding="utf-8")
                statement = {
                    "predicate": handoff,
                    "predicateType": PREDICATE,
                    "subject": [{"name": IMAGE, "digest": {"sha256": DIGEST.removeprefix("sha256:")}}],
                }
                verified.write_text(json.dumps([{"verificationResult": {"statement": statement}}]), encoding="utf-8")
                result = self.run_script("verify", "--handoff", str(self.output), "--verification", str(verified))
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("invalid Gateway database compatibility declaration", result.stderr)

    def test_refuses_oversized_evidence_before_decoding_json(self) -> None:
        verified = self.directory / "verified.json"
        observation = self.directory / "observation.json"
        for evidence, command, argument in (
            (self.output, "verify", ("--verification", str(verified))),
            (verified, "verify", ("--verification", str(verified))),
            (observation, "check-database", ("--observation", str(observation))),
        ):
            with self.subTest(evidence=evidence.name):
                generated = self.generate()
                self.assertEqual(generated.returncode, 0, generated.stderr)
                evidence.write_bytes(b"!" + b" " * (2 * 1024 * 1024))
                result = self.run_script(command, "--handoff", str(self.output), *argument)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("Gateway evidence exceeds the 2 MiB input limit", result.stderr)

    def test_database_observation_requires_the_exact_ordered_histories_for_both_owners(self) -> None:
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        observed = {"fingerprintVersion": 1, "owners": {}}
        for owner, directory in (("research", "research-postgres"), ("marketData", "market-data-postgres")):
            observed["owners"][owner] = [
                {"identity": f"{scope}/{path.name}", "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}
                for scope in ("inbox-postgres", "outbox-postgres", directory)
                for path in sorted((ROOT / "crates" / scope / "migrations").glob("*.sql"))
            ]
        observation = self.directory / "observation.json"

        def check(value: dict) -> subprocess.CompletedProcess[str]:
            observation.write_text(json.dumps(value), encoding="utf-8")
            return self.run_script("check-database", "--handoff", str(self.output), "--observation", str(observation))

        result = check(observed)
        self.assertEqual(result.returncode, 0, result.stderr)
        for owner in observed["owners"]:
            for mismatch in ("absent", "incomplete", "unknown-checksum", "changed-checksum", "extra", "out-of-order"):
                with self.subTest(owner=owner, mismatch=mismatch):
                    changed = copy.deepcopy(observed)
                    entries = changed["owners"][owner]
                    if mismatch == "absent":
                        del changed["owners"][owner]
                    elif mismatch == "incomplete":
                        entries.pop()
                    elif mismatch == "unknown-checksum":
                        del entries[-1]["sha256"]
                    elif mismatch == "changed-checksum":
                        entries[-1]["sha256"] = "ef" * 32
                    elif mismatch == "extra":
                        scope = entries[-1]["identity"].split("/", 1)[0]
                        entries.append({"identity": f"{scope}/0015_extra.sql", "sha256": "ef" * 32})
                    elif mismatch == "out-of-order":
                        entries[-1], entries[-2] = entries[-2], entries[-1]
                    result = check(changed)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(owner, result.stderr)


if __name__ == "__main__":
    unittest.main()
