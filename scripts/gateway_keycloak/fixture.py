#!/usr/bin/env python3
"""Start or stop a private Keycloak fixture for gateway #631."""

import argparse
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import tempfile
import time
from urllib.request import urlopen


RUN_PREFIX = "gateway631-keycloak-run-"
MARKER = ".gateway631-fixture"
IMAGE = (
    "quay.io/keycloak/keycloak@"
    "sha256:7e66a96e4739239070aeaf72e4c5decf0f7f682cfc725b9f7ea2b336eaba38b3"
)
REALM = "gateway-631"
SUBJECT = "63100000-0000-4000-8000-000000000001"
LOGIN = "gateway-login"
API = "gateway-introspection"


def run(*args, **kwargs):
    kwargs.setdefault("timeout", 90)
    return subprocess.run(args, check=True, text=True, **kwargs)


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def make_tls(directory):
    def openssl(*args):
        run("openssl", *args, cwd=directory, capture_output=True)

    openssl(
        "req", "-new", "-x509", "-nodes", "-newkey", "rsa:2048",
        "-keyout", "ca.key", "-out", "ca.pem", "-days", "1",
        "-subj", "/CN=Gateway 631 Test CA",
        "-addext", "basicConstraints=critical,CA:TRUE,pathlen:0",
        "-addext", "keyUsage=critical,keyCertSign,cRLSign",
    )
    openssl(
        "req", "-new", "-nodes", "-newkey", "rsa:2048", "-keyout", "localhost.key",
        "-out", "localhost.csr", "-subj", "/CN=localhost",
    )
    (directory / "localhost.ext").write_text(
        "basicConstraints=critical,CA:FALSE\n"
        "keyUsage=critical,digitalSignature,keyEncipherment\n"
        "extendedKeyUsage=serverAuth\n"
        "subjectAltName=DNS:localhost,IP:127.0.0.1,IP:::1\n"
    )
    openssl(
        "x509", "-req", "-in", "localhost.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
        "-CAcreateserial", "-out", "localhost.pem", "-days", "1",
        "-extfile", "localhost.ext",
    )
    (directory / "ca.key").unlink()
    (directory / "localhost.csr").unlink()
    (directory / "localhost.ext").unlink()
    (directory / "ca.srl").unlink()


def make_realm(fixture, access_token_seconds):
    def client(name, secret):
        return {
            "clientId": name,
            "secret": secret,
            "enabled": True,
            "publicClient": False,
            "clientAuthenticatorType": "client-secret",
            "protocol": "openid-connect",
            "standardFlowEnabled": False,
            "implicitFlowEnabled": False,
            "directAccessGrantsEnabled": False,
            "serviceAccountsEnabled": False,
            "fullScopeAllowed": False,
        }

    # https://www.keycloak.org/admin-api/protocol-mappers
    access_only = {
        "access.token.claim": "true",
        "id.token.claim": "false",
        "userinfo.token.claim": "false",
        "introspection.token.claim": "true",
    }
    audience = {
        "name": "gateway API access audience",
        "protocol": "openid-connect",
        "protocolMapper": "oidc-audience-mapper",
        "config": {**access_only, "included.client.audience": API},
    }
    token_use = {
        "name": "gateway access token use",
        "protocol": "openid-connect",
        "protocolMapper": "oidc-hardcoded-claim-mapper",
        "config": {
            **access_only,
            "claim.name": "token_use",
            "claim.value": "access",
            "jsonType.label": "String",
            "access.tokenResponse.claim": "false",
        },
    }
    login = {
        **client(LOGIN, fixture["login_secret"]),
        "standardFlowEnabled": True,
        "redirectUris": [fixture["redirect_uri"]],
        # https://github.com/keycloak/keycloak/blob/26.8.2/server-spi-private/src/main/java/org/keycloak/protocol/oidc/OIDCConfigAttributes.java
        "attributes": {
            "pkce.code.challenge.method": "S256",
            "id.token.signed.response.alg": "RS256",
        },
        "defaultClientScopes": ["basic", "profile", "email"],
        "optionalClientScopes": ["offline_access"],
        "protocolMappers": [audience, token_use],
    }
    return {
        "realm": REALM,
        "enabled": True,
        "sslRequired": "all",
        "accessTokenLifespan": access_token_seconds,
        "revokeRefreshToken": True,
        "clients": [login, client(API, fixture["introspection_secret"])],
        "users": [{
            "id": SUBJECT,
            "username": fixture["username"],
            "firstName": "Gateway",
            "lastName": "Fixture",
            "email": "gateway-fixture@example.invalid",
            "emailVerified": True,
            "enabled": True,
            "realmRoles": ["offline_access"],
            "credentials": [{"type": "password", "value": fixture["password"], "temporary": False}],
        }],
    }


def record_startup_logs(directory, container_id):
    try:
        logs = run("docker", "logs", container_id, capture_output=True, timeout=15)
        (directory / "startup.log").write_text(logs.stdout + logs.stderr)
    except (OSError, subprocess.SubprocessError, UnicodeError):
        pass


def stop(directory, *, retain_startup_logs=False):
    marker = directory / MARKER
    if not directory.name.startswith(RUN_PREFIX) or not marker.is_file():
        raise ValueError("Choose a run directory created by this fixture script")
    if marker.read_text().strip() != str(directory):
        raise ValueError("Fixture directory does not match its marker")
    primary = None
    try:
        id_path = directory / "container-id"
        if id_path.is_file():
            container_id = id_path.read_text().strip()
            label = run(
                "docker", "inspect", "--format", '{{index .Config.Labels "gateway631-fixture"}}',
                container_id, capture_output=True,
            ).stdout.strip()
            if label != str(directory):
                raise RuntimeError("Container does not belong to this fixture directory")
            try:
                if retain_startup_logs:
                    record_startup_logs(directory, container_id)
            finally:
                run("docker", "rm", "-f", "-v", container_id, capture_output=True)
                id_path.unlink()
    except BaseException as error:
        primary = error
        raise
    finally:
        errors = []
        for item in (
            f"{REALM}-realm.json", "localhost.key", "fixture.json",
            "ca.key", "localhost.csr", "localhost.ext", "ca.srl",
        ):
            try:
                (directory / item).unlink(missing_ok=True)
            except OSError as error:
                errors.append(error)
        if errors:
            if primary is None:
                raise ExceptionGroup("Could not remove fixture credentials", errors)
            for error in errors:
                primary.add_note(f"Could not remove fixture credential file: {error}")


def start(front_host, front_port, keycloak_port, access_token_seconds):
    local_scratch = Path("/var/tmp")
    parent = local_scratch if local_scratch.is_dir() else None
    directory = Path(tempfile.mkdtemp(prefix=RUN_PREFIX, dir=parent)).resolve()
    (directory / MARKER).write_text(str(directory) + "\n")
    issuer = f"https://localhost:{keycloak_port}/realms/{REALM}"
    fixture = {
        "issuer": issuer,
        "redirect_uri": f"https://{front_host}:{front_port}/browser/v1/session/callback",
        "login_client": LOGIN,
        "login_secret": secrets.token_hex(24),
        "introspection_client": API,
        "introspection_secret": secrets.token_hex(24),
        "audience": API,
        "access_token_seconds": access_token_seconds,
        "subject": SUBJECT,
        "username": "gateway-fixture",
        "password": secrets.token_urlsafe(24),
        "ca_file": str(directory / "ca.pem"),
        "tls_cert_file": str(directory / "localhost.pem"),
        "tls_key_file": str(directory / "localhost.key"),
    }
    realm_file = directory / f"{REALM}-realm.json"
    container_name = directory.name.lower()
    try:
        (directory / "fixture.json").write_text(json.dumps(fixture, indent=2) + "\n")
        realm_file.write_text(json.dumps(make_realm(fixture, access_token_seconds)) + "\n")
        make_tls(directory)
        # https://www.keycloak.org/server/enabletls
        # https://www.keycloak.org/server/importExport#_importing_a_realm_during_startup
        run(
            "docker", "run", "--detach",
            "--cidfile", str(directory / "container-id"),
            "--user", f"{os.getuid()}:0",
            "--name", container_name,
            "--label", f"gateway631-fixture={directory}",
            "--publish", f"127.0.0.1:{keycloak_port}:8443",
            "--mount", f"type=bind,src={realm_file},dst=/opt/keycloak/data/import/{REALM}-realm.json,readonly",
            "--mount", f'type=bind,src={fixture["tls_cert_file"]},dst=/opt/keycloak/conf/fixture.pem,readonly',
            "--mount", f'type=bind,src={fixture["tls_key_file"]},dst=/opt/keycloak/conf/fixture.key,readonly',
            IMAGE, "start-dev", "--import-realm", "--http-enabled=false",
            f"--hostname=https://localhost:{keycloak_port}", "--hostname-strict=true",
            "--https-certificate-file=/opt/keycloak/conf/fixture.pem",
            "--https-certificate-key-file=/opt/keycloak/conf/fixture.key",
            stdout=subprocess.PIPE,
        )
        deadline = time.monotonic() + 90
        tls = ssl.create_default_context(cafile=fixture["ca_file"])
        while time.monotonic() < deadline:
            try:
                with urlopen(issuer + "/.well-known/openid-configuration", context=tls, timeout=2) as response:
                    discovery = json.load(response)
                if discovery["issuer"] != issuer:
                    raise RuntimeError("Discovery returned an unexpected issuer")
                for name in ("authorization_endpoint", "token_endpoint", "introspection_endpoint", "jwks_uri"):
                    if not discovery[name].startswith(issuer + "/"):
                        raise RuntimeError("Discovery returned an unexpected endpoint")
                return directory
            except OSError:
                time.sleep(1)
        raise RuntimeError("Keycloak did not become ready in 90 seconds")
    except (Exception, KeyboardInterrupt) as primary:
        try:
            stop(directory, retain_startup_logs=True)
        except (Exception, KeyboardInterrupt) as error:
            primary.add_note(f"Fixture cleanup failed: {error}")
        if isinstance(primary, KeyboardInterrupt):
            raise
        raise RuntimeError(f"Fixture startup failed. Local run directory is {directory}") from primary


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="command", required=True)
    spin_up = modes.add_parser("start")
    spin_up.add_argument("--front-host", choices=("localhost", "127.0.0.1"), default="localhost")
    spin_up.add_argument("--front-port", type=int, required=True)
    spin_up.add_argument("--keycloak-port", type=int)
    spin_up.add_argument("--access-token-seconds", type=int, default=900)
    shut_down = modes.add_parser("stop")
    shut_down.add_argument("run_directory", type=Path)
    args = parser.parse_args()
    if args.command == "start":
        if not 0 < args.access_token_seconds < 2**31:
            parser.error("Choose a positive access token lifespan")
        if not 0 < args.front_port < 65536 or (
            args.keycloak_port is not None and not 0 < args.keycloak_port < 65536
        ):
            parser.error("Choose valid loopback ports")
        port = args.keycloak_port or free_port()
        while args.keycloak_port is None and port == args.front_port:
            port = free_port()
        if port == args.front_port:
            parser.error("Choose different Keycloak and front-end ports")
        print(start(args.front_host, args.front_port, port, args.access_token_seconds))
    else:
        try:
            stop(args.run_directory.resolve())
        except ValueError as error:
            parser.error(str(error))


if __name__ == "__main__":
    main()
