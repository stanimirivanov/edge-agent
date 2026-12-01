"""Exercise the tagged Gateway handoff and release verification command boundaries."""

from __future__ import annotations

import copy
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
PREDICATE = "https://github.com/stanimirivanov/edge-agent/attestations/gateway-deployment-handoff/v1"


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
        self.assertEqual(handoff["schemaVersion"], 1)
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
        for directory in ("crates/contracts/browser", "deploy", "supply-chain"):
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
        for mutation in ("none", "payload", "subject", "predicate-type", "conflicting"):
            with self.subTest(mutation=mutation):
                handoff = json.loads(self.output.read_text(encoding="utf-8"))
                statement = {
                    "predicate": handoff,
                    "predicateType": PREDICATE,
                    "subject": [{"name": IMAGE, "digest": {"sha256": DIGEST.split(":")[1]}}],
                }
                if mutation == "payload":
                    handoff["runtime"]["listener"]["bind"] = "all-interfaces"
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


if __name__ == "__main__":
    unittest.main()
