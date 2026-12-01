import http.client
from pathlib import Path
import socket
import ssl
import subprocess
import tempfile
import time
import unittest
from unittest.mock import patch

import fixture
import verify


class FixtureTests(unittest.TestCase):
    def test_stalled_https_handshake_allows_requests_and_teardown(self):
        with tempfile.TemporaryDirectory() as scratch, socket.socket() as stalled:
            directory = Path(scratch)
            fixture.make_tls(directory)
            trust = ssl.create_default_context(cafile=directory / "ca.pem")
            with verify.browser_edge(("127.0.0.1", 1)) as edge:
                edge.tls.load_cert_chain(directory / "localhost.pem", directory / "localhost.key")
                with verify.serving(edge):
                    stalled.connect(edge.server_address)
                    stalled.sendall(b"\x16")
                    try:
                        browser = http.client.HTTPSConnection(
                            "127.0.0.1", edge.server_port, timeout=2, context=trust,
                        )
                        try:
                            browser.request("GET", "/research")
                            reply = browser.getresponse()
                            self.assertEqual(reply.status, 200)
                            self.assertIn(b"Research fixture", reply.read())
                        finally:
                            browser.close()
                    except BaseException:
                        stalled.close()
                        raise
                    teardown_started = time.monotonic()
                self.assertLess(time.monotonic() - teardown_started, 2)

    def test_startup_keeps_primary_failure_when_docker_logs_are_unavailable(self):
        failure = RuntimeError("synthetic startup failure")
        with tempfile.TemporaryDirectory() as scratch:
            directory = Path(scratch) / f"{fixture.RUN_PREFIX}test"
            directory.mkdir()

            def docker(_command, action, *_args, **_kwargs):
                if action == "run":
                    (directory / "container-id").write_text("owned-container\n")
                    (directory / "localhost.key").touch()
                    raise failure
                if action == "logs":
                    raise subprocess.TimeoutExpired("docker logs", 15)
                return subprocess.CompletedProcess([], 0, stdout=str(directory))

            with (
                patch.object(fixture.tempfile, "mkdtemp", return_value=str(directory)),
                patch.object(fixture, "make_tls"),
                patch.object(fixture, "run", side_effect=docker) as run,
            ):
                with self.assertRaises(RuntimeError) as caught:
                    fixture.start("127.0.0.1", 10000, 10001, 45)

            self.assertIs(caught.exception.__cause__, failure)
            self.assertEqual([call.args[1] for call in run.call_args_list],
                             ["run", "inspect", "logs", "rm"])
            self.assertEqual(list(directory.iterdir()), [directory / fixture.MARKER])

    def test_docker_cleanup_failure_still_removes_only_owned_credentials(self):
        for action in ("inspect", "rm"):
            with self.subTest(action=action), tempfile.TemporaryDirectory() as scratch:
                directory = Path(scratch) / f"{fixture.RUN_PREFIX}test"
                directory.mkdir()
                (directory / fixture.MARKER).write_text(str(directory) + "\n")
                (directory / "container-id").write_text("owned-container\n")
                (directory / "status.txt").touch()
                credentials = [
                    directory / "fixture.json",
                    directory / "localhost.key",
                    directory / f"{fixture.REALM}-realm.json",
                ]
                for path in credentials:
                    path.touch()
                failure = subprocess.CalledProcessError(1, ["docker", action])

                def docker(_command, operation, *_args, **_kwargs):
                    if operation == action:
                        raise failure
                    return subprocess.CompletedProcess([], 0, stdout=str(directory))

                with patch.object(fixture, "run", side_effect=docker):
                    with self.assertRaises(subprocess.CalledProcessError) as caught:
                        fixture.stop(directory)
                self.assertIs(caught.exception, failure)
                self.assertEqual(set(directory.iterdir()), {
                    directory / fixture.MARKER, directory / "container-id", directory / "status.txt",
                })


if __name__ == "__main__":
    unittest.main()
