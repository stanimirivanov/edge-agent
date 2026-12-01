#!/usr/bin/env python3
"""Verify and optionally smoke-test EdgeAgent OCI image contracts."""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib


EXPECTED_SERVICES = {
    "audit-projector",
    "execution-simulator",
    "gateway",
    "market-data",
    "research",
}
EXPLANATION_INPUTS = (
    "run_explanation_owned.py", "qualify_explanation_model.py",
    "qualify_daily.py", "explanation_cuda.py",
)
TOKEN = re.compile(r"^[a-z0-9]+(?:-[a-z0-9]+)*$")


@dataclass(frozen=True, order=True)
class Problem:
    """A stable image-contract verification failure."""

    path: str
    message: str

    def render(self) -> str:
        """Return a compiler-style failure description."""

        return f"{self.path}: {self.message}"


@dataclass(frozen=True)
class ImageSpec:
    """One service image declared by the checked-in manifest."""

    service: str
    package: str
    binary: str
    component: str
    capabilities: tuple[str, ...]


@dataclass(frozen=True)
class BuildContract:
    """Shared OCI build and runtime properties."""

    repository: str
    dockerfile_frontend: str
    builder_image: str
    runtime_image: str
    runtime_user: str
    entrypoint: str


def _load_toml(path: Path) -> dict[str, object]:
    with path.open("rb") as source:
        return tomllib.load(source)


def load_manifest(path: Path) -> tuple[BuildContract | None, list[ImageSpec], list[Problem]]:
    """Parse and validate the image manifest without contacting a registry."""

    relative = path.as_posix()
    if not path.is_file():
        return None, [], [Problem(relative, "image manifest is missing")]

    manifest = _load_toml(path)
    problems: list[Problem] = []
    if manifest.get("schema_version") != 1:
        problems.append(Problem(relative, "schema_version must be 1"))

    repository = manifest.get("repository")
    build = manifest.get("build")
    if not isinstance(repository, str) or not repository:
        problems.append(Problem(relative, "repository must be a non-empty string"))
    if not isinstance(build, dict):
        problems.append(Problem(relative, "build table is missing"))
        return None, [], problems

    build_fields = {
        field: build.get(field)
        for field in (
            "dockerfile_frontend",
            "builder_image",
            "runtime_image",
            "runtime_user",
            "entrypoint",
        )
    }
    for field, value in build_fields.items():
        if not isinstance(value, str) or not value:
            problems.append(Problem(relative, f"build.{field} must be a non-empty string"))
    if problems or not isinstance(repository, str):
        return None, [], problems

    contract = BuildContract(repository=repository, **build_fields)  # type: ignore[arg-type]
    raw_images = manifest.get("images")
    if not isinstance(raw_images, dict):
        return contract, [], problems + [Problem(relative, "images table is missing")]

    services = set(raw_images)
    for service in sorted(services - EXPECTED_SERVICES):
        problems.append(Problem(relative, f"unexpected image service: {service}"))
    for service in sorted(EXPECTED_SERVICES - services):
        problems.append(Problem(relative, f"required image service is missing: {service}"))

    specs = []
    for service, raw_spec in sorted(raw_images.items()):
        if not isinstance(service, str) or not isinstance(raw_spec, dict):
            problems.append(Problem(relative, f"invalid image entry: {service}"))
            continue
        values = {
            field: raw_spec.get(field)
            for field in ("package", "binary", "component")
        }
        if not all(isinstance(value, str) and value for value in values.values()):
            problems.append(Problem(relative, f"image {service} has invalid identity fields"))
            continue
        capabilities = raw_spec.get("capabilities")
        if not isinstance(capabilities, list) or not all(
            isinstance(capability, str) for capability in capabilities
        ):
            problems.append(Problem(relative, f"image {service} capabilities must be strings"))
            continue

        expected_package = f"edgeagent-{service}"
        if values["package"] != expected_package or values["binary"] != expected_package:
            problems.append(
                Problem(relative, f"image {service} package and binary must be {expected_package}")
            )
        expected_component = f"edgeagent.{service}"
        if values["component"] != expected_component:
            problems.append(
                Problem(relative, f"image {service} component must be {expected_component}")
            )
        if not capabilities or capabilities != sorted(set(capabilities)):
            problems.append(
                Problem(relative, f"image {service} capabilities must be unique and sorted")
            )
        for capability in capabilities:
            if TOKEN.fullmatch(capability) is None:
                problems.append(
                    Problem(relative, f"image {service} has invalid capability: {capability}")
                )

        specs.append(
            ImageSpec(
                service=service,
                package=values["package"],  # type: ignore[arg-type]
                binary=values["binary"],  # type: ignore[arg-type]
                component=values["component"],  # type: ignore[arg-type]
                capabilities=tuple(capabilities),
            )
        )

    return contract, specs, problems


def check_descriptor(spec: ImageSpec, output: str) -> list[Problem]:
    """Validate the descriptor emitted from a built container image."""

    values: dict[str, str] = {}
    problems: list[Problem] = []
    for line in output.splitlines():
        key, separator, value = line.partition("=")
        if not separator or not key or key in values:
            problems.append(Problem(spec.service, f"invalid descriptor line: {line!r}"))
            continue
        values[key] = value

    expected = {
        "contract": "edgeagent.component.v1",
        "component": spec.component,
        "capabilities": ",".join(spec.capabilities),
    }
    for key, value in expected.items():
        if values.get(key) != value:
            problems.append(
                Problem(spec.service, f"descriptor {key} must be {value!r}")
            )
    if not values.get("summary"):
        problems.append(Problem(spec.service, "descriptor summary must not be empty"))
    if set(values) != {"contract", "component", "summary", "capabilities"}:
        problems.append(Problem(spec.service, "descriptor fields do not match the contract"))
    return problems


def check_build_inputs(dockerfile: str) -> list[Problem]:
    """Protect the canonical builder recipe, not arbitrary Dockerfile semantics.

    A comment or a COPY in the final stage cannot supply a compiler input.
    Actual Docker smoke tests remain the authority for build-context semantics.
    """
    instructions = []
    pending = ""
    for line in dockerfile.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        if line.endswith("\\"):
            pending += line[:-1] + " "
        else:
            instructions.append(pending + line)
            pending = ""
    builder = []
    active = False
    for instruction in instructions:
        if instruction.startswith("FROM "):
            active = instruction == "FROM ${RUST_IMAGE} AS builder"
        elif active:
            if instruction.startswith("RUN cargo build "):
                break
            builder.append(instruction)
    else:
        builder = []  # No recognized compilation boundary: fail closed.
    required = {
        "COPY .cargo/config.toml ./.cargo/config.toml": "Cargo config",
        "COPY .sqlx ./.sqlx": "SQLx query cache",
        "ENV SQLX_OFFLINE=true": "SQLx offline mode",
        "COPY " + " ".join("scripts/" + name for name in EXPLANATION_INPUTS) + " ./scripts/": "embedded explanation sources",
    }
    problems = [
        Problem("Dockerfile", f"{purpose} must be supplied in the builder before compilation: {instruction}")
        for instruction, purpose in required.items()
        if instruction not in builder
    ]
    modes = [
        mode
        for instruction in builder if instruction.startswith("ENV ")
        for mode in re.findall(r"(?:^|\s)SQLX_OFFLINE(?:=|\s+)(\S*)", instruction[4:])
    ]
    if modes and modes[-1] != "true":
        problems.append(Problem("Dockerfile", "SQLx offline mode must not be overridden before compilation"))
    return problems


def verify(root: Path) -> tuple[BuildContract | None, list[ImageSpec], list[Problem]]:
    """Verify manifest, Docker build policy, and package mappings."""

    manifest_path = root / "deploy" / "images.toml"
    contract, specs, problems = load_manifest(manifest_path)
    dockerfile_path = root / "Dockerfile"
    if not dockerfile_path.is_file():
        return contract, specs, problems + [Problem("Dockerfile", "file is missing")]

    dockerfile = dockerfile_path.read_text(encoding="utf-8")
    problems.extend(check_build_inputs(dockerfile))
    runtime_lines: set[str] = set()
    in_runtime = False
    for line in dockerfile.splitlines():
        line = line.strip()
        if line.startswith("FROM "):
            in_runtime = line == "FROM scratch AS runtime"
        elif in_runtime:
            runtime_lines.add(line)
    for instruction, label in [
        ("COPY --from=builder /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt", "native CA bundle"),
        ("COPY supply-chain/licenses/ /usr/share/licenses/ca-certificates/", "CA redistribution notices"),
        ("COPY --from=builder --chown=65532:65532 /out/owners/ /edgeagent-owner/", "packaged owner"),

    ]:
        if instruction not in runtime_lines:
            problems.append(Problem("Dockerfile", f"missing runtime {label}"))
    if contract is not None:
        required_fragments = {
            f"# syntax={contract.dockerfile_frontend}": "pinned Dockerfile frontend",
            f"ARG RUST_IMAGE={contract.builder_image}": "pinned builder default",
            f"FROM {contract.runtime_image} AS runtime": "minimal runtime stage",
            f"USER {contract.runtime_user}": "non-root runtime user",
            f'ENTRYPOINT ["{contract.entrypoint}"]': "fixed service entrypoint",
            "cargo build --locked --release --workspace --bins": "locked release build",
            "org.opencontainers.image.source": "OCI source label",
            "org.opencontainers.image.revision": "OCI revision label",
            "org.opencontainers.image.licenses": "OCI license label",
        }
        for fragment, purpose in required_fragments.items():
            if fragment not in dockerfile:
                problems.append(Problem("Dockerfile", f"missing {purpose}: {fragment}"))

        for field, image in {
            "build.dockerfile_frontend": contract.dockerfile_frontend,
            "build.builder_image": contract.builder_image,
        }.items():
            if re.fullmatch(r".+@sha256:[0-9a-f]{64}", image) is None:
                problems.append(
                    Problem("deploy/images.toml", f"{field} must use an immutable SHA-256 digest")
                )

        toolchain = _load_toml(root / "rust-toolchain.toml").get("toolchain")
        channel = toolchain.get("channel") if isinstance(toolchain, dict) else None
        if not isinstance(channel, str) or not contract.builder_image.startswith(
            f"rust:{channel}-"
        ):
            problems.append(
                Problem(
                    "deploy/images.toml",
                    "builder image must use the Rust version pinned by rust-toolchain.toml",
                )
            )

    dockerignore_path = root / ".dockerignore"
    if not dockerignore_path.is_file():
        problems.append(Problem(".dockerignore", "file is missing"))
    else:
        ordered_patterns = [
            line.strip() for line in dockerignore_path.read_text(encoding="utf-8").splitlines()
            if line.strip() and not line.lstrip().startswith("#")
        ]
        patterns = set(ordered_patterns)
        required_patterns = {
            "*",
            "!Cargo.lock",
            "!Cargo.toml",
            "!Dockerfile",
            "!rust-toolchain.toml",
            "!.cargo/",
            ".cargo/*",
            "!.cargo/config.toml",
            "!.sqlx/",
            ".sqlx/*",
            "!.sqlx/query-*.json",
            "!crates/",
            "!crates/**",
            "!services/",
            "!services/**",
        }
        required_patterns.update({"!scripts/", "scripts/*", *("!scripts/" + name for name in EXPLANATION_INPUTS)})
        for pattern in sorted(required_patterns - patterns):
            problems.append(
                Problem(".dockerignore", f"required build-context pattern is missing: {pattern}")
            )

        # Re-including a parent directory re-includes its children in Docker.
        # Exclude those children again before the exact compiler-input exception.
        for directory, filenames in [(".cargo", ("config.toml",)), (".sqlx", ("query-*.json",)), ("scripts", EXPLANATION_INPUTS)]:
            rules = [f"!{directory}/", f"{directory}/*", *(f"!{directory}/{name}" for name in filenames)]
            actual = [pattern for pattern in ordered_patterns if pattern in rules]
            if actual != rules:
                problems.append(Problem(".dockerignore", f"{directory} compiler-input exclusions must appear once in parent/exclude/allow order"))
            if any(pattern.startswith(f"!{directory}/") and pattern not in rules for pattern in patterns):
                problems.append(Problem(".dockerignore", f"{directory} must allow only its declared compiler inputs"))

    for spec in specs:
        manifest_path = root / "services" / spec.service / "Cargo.toml"
        if not manifest_path.is_file():
            problems.append(Problem(spec.service, "service Cargo manifest is missing"))
            continue
        package = _load_toml(manifest_path).get("package")
        if not isinstance(package, dict) or package.get("name") != spec.package:
            problems.append(Problem(spec.service, "image package does not match Cargo package"))
        if spec.service not in dockerfile:
            problems.append(Problem("Dockerfile", f"service allowlist omits {spec.service}"))

    return contract, specs, sorted(set(problems))


def _run(command: list[str], *, root: Path, capture: bool = False) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        command,
        cwd=root,
        check=False,
        text=True,
        capture_output=capture,
    )


def smoke_native_tls(root: Path) -> list[Problem]:
    """Run the real HTTP adapter in the shipped MarketData filesystem."""
    compiler = "edgeagent-ci/tls-builder:test"
    proof = "edgeagent-ci/tls-proof:test"
    recipe = r"""FROM edgeagent-ci/tls-builder:test AS compiler
RUN cargo test --locked --release -p edgeagent-market-data-http --lib --no-run \
    && find target/release/deps -maxdepth 1 -type f -name 'edgeagent_market_data_http-*' -perm -111 -exec cp {} /tls-proof \;
FROM edgeagent-ci/market-data:test
COPY --from=compiler /tls-proof /tls-proof
ENTRYPOINT ["/tls-proof"]
"""
    try:
        commands = [
            ["docker", "build", "--target", "builder", "--build-arg", "SERVICE=market-data", "--tag", compiler, "."],
        ]
        with tempfile.TemporaryDirectory(prefix="edgeagent-image-tls-") as temporary:
            dockerfile = Path(temporary) / "Dockerfile"
            dockerfile.write_text(recipe, encoding="utf-8")
            commands.extend([
                ["docker", "build", "--file", str(dockerfile), "--tag", proof, "."],
                ["docker", "run", "--rm", "--network=none", "--read-only",
                 "--tmpfs", "/tmp:rw,nosuid,nodev,size=4m,mode=1777",
                 "--cap-drop=ALL", "--security-opt=no-new-privileges=true",
                 proof, "--exact", "tests::image_tls::native_roots_and_isolated_tls_peers",
                 "--nocapture"],
            ])
            for command in commands:
                is_probe = command[1] == "run"
                result = subprocess.run(
                    command, cwd=root, check=False, timeout=60 if is_probe else 1800,
                    capture_output=is_probe, text=True,
                )
                if is_probe:
                    print(result.stdout)
                    print(result.stderr, file=sys.stderr)
                    if "1 passed; 0 failed" not in result.stdout:
                        return [Problem("market-data", "native TLS test was not executed")]
                if result.returncode != 0:
                    return [Problem("market-data", "native TLS image qualification failed")]
        return []
    finally:
        for tag in [proof, compiler]:
            _run(["docker", "image", "rm", "--force", tag], root=root, capture=True)


def smoke_descriptor(
    root: Path, tag: str, spec: ImageSpec, entrypoint: str | None = None,
) -> list[Problem]:
    command = [
        "docker", "run", "--rm", "--network=none", "--read-only", "--cap-drop=ALL",
        "--security-opt=no-new-privileges=true",
    ]
    if entrypoint is not None:
        command.extend(["--entrypoint", entrypoint])
    result = _run([*command, tag, "describe"], root=root, capture=True)
    if result.returncode != 0:
        return [Problem(tag, f"locked-down descriptor smoke failed for {entrypoint or spec.binary}")]
    return check_descriptor(spec, result.stdout)


def smoke_images(
    root: Path,
    contract: BuildContract,
    specs: list[ImageSpec],
) -> list[Problem]:
    """Build and execute every image with a locked-down Docker runtime."""

    problems: list[Problem] = []
    revision = os.environ.get("GITHUB_SHA", "local")
    tags: list[str] = []
    try:
        available = _run(["docker", "version"], root=root, capture=True)
    except FileNotFoundError:
        return [Problem("docker", "Docker CLI is unavailable; image smoke tests cannot run")]
    if available.returncode != 0:
        return [Problem("docker", "Docker daemon is unavailable; image smoke tests cannot run")]

    try:
        for spec in specs:
            tag = f"edgeagent-ci/{spec.service}:test"
            tags.append(tag)
            build = _run(
                [
                    "docker",
                    "build",
                    "--file",
                    "Dockerfile",
                    "--build-arg",
                    f"SERVICE={spec.service}",
                    "--build-arg",
                    f"SOURCE_REVISION={revision}",
                    "--tag",
                    tag,
                    ".",
                ],
                root=root,
            )
            if build.returncode != 0:
                problems.append(Problem(spec.service, "container image build failed"))
                break

            inspect_user = _run(
                ["docker", "image", "inspect", "--format={{.Config.User}}", tag],
                root=root,
                capture=True,
            )
            if inspect_user.returncode != 0 or inspect_user.stdout.strip() != contract.runtime_user:
                problems.append(Problem(spec.service, "image runtime user is not the declared non-root user"))

            inspect_entrypoint = _run(
                ["docker", "image", "inspect", "--format={{json .Config.Entrypoint}}", tag],
                root=root,
                capture=True,
            )
            expected_entrypoint = f'["{contract.entrypoint}"]'
            if (
                inspect_entrypoint.returncode != 0
                or inspect_entrypoint.stdout.strip() != expected_entrypoint
            ):
                problems.append(Problem(spec.service, "image entrypoint does not match the contract"))

            problems.extend(smoke_descriptor(root, tag, spec))
            if spec.service == "gateway":
                for owner in specs:
                    if owner.service in {"research", "market-data"}:
                        problems.extend(smoke_descriptor(
                            root, tag, owner, f"/edgeagent-owner/{owner.binary}",
                        ))

        if not problems:
            problems.extend(smoke_native_tls(root))
            owner = subprocess.run(
                [sys.executable, "scripts/verify_research_image.py"], cwd=root,
                check=False, timeout=420,
            )
            if owner.returncode != 0:
                service = "gateway/research" if os.environ.get("EDGEAGENT_GATEWAY_PROOF_PLAYWRIGHT") else "research"
                problems.append(Problem(service, "packaged owner qualification failed"))

        invalid = _run(
            [
                "docker",
                "build",
                "--file",
                "Dockerfile",
                "--build-arg",
                "SERVICE=not-a-service",
                "--tag",
                "edgeagent-ci/invalid:test",
                ".",
            ],
            root=root,
            capture=True,
        )
        if invalid.returncode == 0:
            problems.append(Problem("Dockerfile", "unsupported service build unexpectedly succeeded"))
            tags.append("edgeagent-ci/invalid:test")
    finally:
        for tag in tags:
            _run(["docker", "image", "rm", "--force", tag], root=root, capture=True)

    return sorted(set(problems))


def main(argv: list[str] | None = None) -> int:
    """Run structural verification and optional Docker smoke tests."""

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build", action="store_true", help="build and smoke-test every image")
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="repository root to validate",
    )
    arguments = parser.parse_args(argv)
    root = arguments.root.resolve()
    contract, specs, problems = verify(root)
    if arguments.build and contract is not None and not problems:
        problems.extend(smoke_images(root, contract, specs))
    if problems:
        for problem in sorted(set(problems)):
            print(problem.render(), file=sys.stderr)
        print(f"FAILED: {len(set(problems))} image problem(s)", file=sys.stderr)
        return 1
    mode = "image build and smoke" if arguments.build else "image contract"
    print(f"OK: {mode} verification passed for {root}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
