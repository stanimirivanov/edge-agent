#!/usr/bin/env python3
"""Verify the Gateway browser session against isolated Keycloak and Chromium."""

import argparse
from contextlib import ExitStack, contextmanager
import hashlib
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import tempfile
from threading import Thread
import time
from urllib.parse import urlsplit

from fixture import free_port, start, stop


HERE = Path(__file__).resolve().parent
SCOPE = "configured"
REQUEST = "browser-1"
AUDIENCE = "11111111111111111111111111111111"
RESULT = f"/internal/v1/research-requests/{SCOPE}/{REQUEST}/outcome"


def canonical(value):
    return (json.dumps(value, sort_keys=True, separators=(",", ":")) + "\n").encode()


def stage_artifact(repo, scratch):
    artifact = json.loads(
        (repo / "crates/contracts/fixtures/research/v1/artifact.json").read_bytes()
    )
    manifest = json.loads(
        (repo / "crates/contracts/browser/research-outcome/1.0.0/manifest.json").read_bytes()
    )
    now_ms = int(time.time() * 1000)
    artifact["data"]["request"].update(
        scope=SCOPE, request_id=REQUEST, decision_at_ms=now_ms
    )
    artifact["data"]["evidence"][0]["available_at_ms"] = now_ms - 1000
    artifact["data"]["expires_at_ms"] = now_ms + 300_000
    record = canonical(artifact)
    expected = {
        "audience": AUDIENCE,
        "browser_contract": manifest["sha256"],
        "scope": SCOPE,
        "subject": {
            "kind": "artifact", "request_id": REQUEST,
            "digest": hashlib.sha256(record).hexdigest(),
        },
    }
    (scratch / "subject.json").write_bytes(canonical(expected))
    owner = scratch / "owner"
    owner.write_text(
        "#!/usr/bin/env python3\n"
        "from pathlib import Path\n"
        "import json, sys\n"
        "root = Path(__file__).parent\n"
        "expected = json.loads((root / 'subject.json').read_bytes())\n"
        "request = json.load(sys.stdin)\n"
        "raise SystemExit(77 if (root / 'deny').exists() or request != expected else 0)\n",
        encoding="utf-8",
    )
    owner.chmod(0o700)
    return record, owner


class FixtureHandler(BaseHTTPRequestHandler):
    def log_message(self, _format, *_args):
        return

    def send(self, status, content_type, body):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)


def projector(artifact):
    class Projector(FixtureHandler):
        def do_GET(self):
            if self.path != RESULT:
                self.send(404, "application/json", b'{"status":"not_observed"}')
            elif any(key in self.headers for key in ["Authorization", "Cookie", "X-Caller-Scope"]):
                self.send(500, "application/json", b'{"status":"fixture_failure"}')
            else:
                self.send(200, "application/json", artifact)

    return ThreadingHTTPServer(("127.0.0.1", 0), Projector)


class BrowserEdgeServer(ThreadingHTTPServer):
    def __init__(self, address, handler):
        self.tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        super().__init__(address, handler)

    def process_request_thread(self, request, client_address):
        try:
            request.settimeout(5)
            connection = self.tls.wrap_socket(request, server_side=True)
        except OSError:
            self.shutdown_request(request)
            return
        super().process_request_thread(connection, client_address)


def browser_edge(gateway_address):
    class Edge(FixtureHandler):
        def do_GET(self):
            if self.path == "/research":
                self.send(
                    200,
                    "text/html",
                    b'<!doctype html><title>Research fixture</title><h1>Research</h1>'
                    b'<a href="/browser/v1/session/sign-in">Sign in</a>',
                )
            else:
                self.proxy()

        def do_POST(self):
            self.proxy()

        def proxy(self):
            if not self.path.startswith("/browser/v1/"):
                return self.send(404, "text/plain", b"Missing fixture route")
            headers = {
                name: self.headers[name]
                for name in ("Origin", "Cookie", "Authorization", "Sec-Fetch-Site")
                if name in self.headers
            }
            client = http.client.HTTPConnection(*gateway_address, timeout=35)
            try:
                client.request(self.command, self.path, headers=headers)
                reply = client.getresponse()
                body = reply.read()
                self.send_response(reply.status)
                for name, value in reply.getheaders():
                    if name.lower() in {
                        "cache-control", "location", "set-cookie", "content-type",
                        "www-authenticate", "referrer-policy",
                    }:
                        self.send_header(name, value)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            finally:
                client.close()

    return BrowserEdgeServer(("127.0.0.1", 0), Edge)


@contextmanager
def serving(server):
    worker = Thread(target=server.serve_forever)
    worker.start()
    try:
        yield
    finally:
        server.shutdown()
        server.server_close()
        worker.join(timeout=5)


@contextmanager
def provider_fixture(front_port):
    directory = start("127.0.0.1", front_port, free_port(), 45)
    primary = None
    try:
        yield directory / "fixture.json"
    except BaseException as error:
        primary = error
        raise
    finally:
        try:
            stop(directory)
            for name in ("ca.pem", "localhost.pem", ".gateway631-fixture"):
                (directory / name).unlink(missing_ok=True)
            directory.rmdir()
        except (Exception, KeyboardInterrupt) as error:
            if primary is None:
                raise
            primary.add_note(f"Fixture teardown failed: {error}")


@contextmanager
def gateway(command, address, environment, directory):
    log = directory / "gateway.log"
    with log.open("wb") as stream:
        process = subprocess.Popen(
            command, env=environment,
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=stream,
        )
        try:
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                if process.poll() is not None:
                    break
                try:
                    with socket.create_connection(address, timeout=0.5):
                        break
                except OSError:
                    time.sleep(0.1)
            else:
                raise RuntimeError("Gateway did not start on the isolated listener")
            if process.poll() is not None:
                raise RuntimeError(log.read_text(encoding="utf-8"))
            yield
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=5)


def profile(fixture, address, projection_url, owner_settings):
    issuer = fixture["issuer"]
    public = urlsplit(fixture["redirect_uri"])
    return {
        "PATH": os.defpath,
        "EDGEAGENT_GATEWAY_PROJECTOR_URL": projection_url,
        **{
            f"EDGEAGENT_GATEWAY_BROWSER_{k}": str(v)
            for k, v in {
                "LISTEN": f"{address[0]}:{address[1]}",
                "ORIGIN": f"{public.scheme}://{public.netloc}",
                "AUTH_MODE": "session",
                "SCOPE": SCOPE,
                "AUDIENCE": AUDIENCE,
                "ISSUER": issuer,
                "API_AUDIENCE": fixture["audience"],
                "INTROSPECTION_URL": issuer + "/protocol/openid-connect/token/introspect",
                "INTROSPECTION_CA_PEM": Path(fixture["ca_file"]).read_text(encoding="utf-8"),
                "INTROSPECTION_CLIENT_ID": fixture["introspection_client"],
                "INTROSPECTION_CLIENT_SECRET": fixture["introspection_secret"],
                "LOGIN_CLIENT_ID": fixture["login_client"],
                "LOGIN_CLIENT_SECRET": fixture["login_secret"],
                "SUBJECTS": json.dumps([fixture["subject"]]),
                **owner_settings,
            }.items()
        },
    }


@contextmanager
def packaged_gateway(image, address, environment, scratch, owner_root):
    uid, gid = os.getuid(), os.getgid()
    if uid == 0:
        raise ValueError("The packaged Gateway proof requires a non-root fixture owner")
    name = f"edgeagent-gateway-{scratch.name}"
    command = [
        "docker", "run", "--rm", "--name", name, "--network=host", "--read-only",
        "--cap-drop=ALL", "--security-opt=no-new-privileges=true", "--user", f"{uid}:{gid}",
        "--mount", f"type=bind,src={owner_root},dst={owner_root}",
    ]
    for key in environment:
        if key.startswith("EDGEAGENT_"):
            command.extend(["--env", key])
    try:
        with gateway([*command, image, "serve-browser"], address, environment, scratch):
            yield
    finally:
        subprocess.run(["docker", "rm", "-f", "-v", name], capture_output=True,
                       check=False, timeout=15)


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--gateway-binary", type=Path)
    source.add_argument("--gateway-image")
    parser.add_argument("--prepared-profile", type=Path)
    parser.add_argument("--playwright-module", type=Path, required=True)
    args = parser.parse_args()
    if bool(args.gateway_image) != bool(args.prepared_profile):
        parser.error("--gateway-image requires an owner-prepared profile")
    prepared = json.loads(args.prepared_profile.read_bytes()) if args.prepared_profile else None
    with ExitStack() as stack:
        scratch = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="edgeagent-keycloak-")))
        if prepared:
            projection_url = prepared["projector_url"]
            owner_settings = {
                "RESEARCH_BINARY": "/edgeagent-owner/edgeagent-research",
                "RESEARCH_SCHEMA": prepared["research_schema"],
                "RESEARCH_DATABASE_URL": prepared["database_url"],
                "MARKET_DATA_BINARY": "/edgeagent-owner/edgeagent-market-data",
                "MARKET_DATA_ROOT": prepared["market_root"],
                "MARKET_DATA_DATABASE_URL": prepared["database_url"],
            }
        else:
            record, owner = stage_artifact(HERE.parent.parent, scratch)
            projection = stack.enter_context(projector(record))
            stack.enter_context(serving(projection))
            projection_url = f"http://127.0.0.1:{projection.server_port}"
            database = "postgresql://test@127.0.0.1/test"
            owner_settings = {
                "RESEARCH_BINARY": owner,
                "RESEARCH_SCHEMA": "research_browser",
                "RESEARCH_DATABASE_URL": database,
                "MARKET_DATA_BINARY": owner,
                "MARKET_DATA_ROOT": scratch,
                "MARKET_DATA_DATABASE_URL": database,
            }
        gateway_addr = ("127.0.0.1", free_port())
        edge = stack.enter_context(browser_edge(gateway_addr))
        fixture_file = stack.enter_context(provider_fixture(edge.server_port))
        fixture = json.loads(fixture_file.read_bytes())
        edge.tls.load_cert_chain(fixture["tls_cert_file"], fixture["tls_key_file"])
        env = profile(fixture, gateway_addr, projection_url, owner_settings)
        if prepared:
            env["EDGEAGENT_GATEWAY_BROWSER_SCOPE"] = prepared["scope"]
            env["EDGEAGENT_GATEWAY_BROWSER_AUDIENCE"] = prepared["review"]["audience"]
            fixture["outcome"] = prepared["outcome"]
            fixture["market_review"] = prepared["review"]
            fixture_file.write_bytes(canonical(fixture))
            stack.enter_context(packaged_gateway(
                args.gateway_image, gateway_addr, env, scratch, prepared["market_root"],
            ))
        else:
            stack.enter_context(gateway(
                [str(args.gateway_binary.resolve()), "serve-browser"], gateway_addr, env, scratch,
            ))
        stack.enter_context(serving(edge))
        return subprocess.run(
            ["node", HERE / "browser.mjs", args.playwright_module.resolve(), fixture_file, scratch],
            env={**os.environ, "TMPDIR": str(scratch)},
            timeout=125, check=False,
        ).returncode


if __name__ == "__main__":
    raise SystemExit(main())
