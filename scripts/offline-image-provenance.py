#!/usr/bin/env python3
"""Verify and capture immutable offline builder images."""

from __future__ import annotations

import argparse
import base64
import ctypes
import errno
import gzip
import hashlib
import io
import json
import os
import re
import stat
import subprocess
import sys
import tarfile
from dataclasses import dataclass, replace
from datetime import datetime, timezone
from pathlib import Path
from typing import BinaryIO, Callable, Union


CONTRACT = "rustdesk-build-image-v1"
LABEL_PREFIX = "org.rustdesk.build-input."
BUILDER_CERTIFICATION_CONTRACT = "rustdesk-builder-certification-v1"
BUILDER_CERTIFICATION_LABEL_PREFIX = (
    "org.rustdesk.builder-certification."
)
ANDROID_BUILDER_CERTIFICATION_EXPORT_NAME = (
    "rd-android-builder-certified:authenticated-v1"
)
ANDROID_BUILDER_CERTIFICATION_EXPORT_OCI_NAME = (
    "docker.io/library/" + ANDROID_BUILDER_CERTIFICATION_EXPORT_NAME
)
DEB_BUILDER_CERTIFICATION_EXPORT_NAME = (
    "rd-deb-builder-certified:authenticated-v1"
)
DEB_BUILDER_CERTIFICATION_EXPORT_OCI_NAME = (
    "docker.io/library/" + DEB_BUILDER_CERTIFICATION_EXPORT_NAME
)
WIN_HELPER_CERTIFICATION_EXPORT_NAME = (
    "rd-win-helper-certified:authenticated-v1"
)
WIN_HELPER_CERTIFICATION_EXPORT_OCI_NAME = (
    "docker.io/library/" + WIN_HELPER_CERTIFICATION_EXPORT_NAME
)
ANDROID_BUILDER_ENV = [
    "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    "DEBIAN_FRONTEND=noninteractive",
]
DEB_BUILDER_ENV = [
    "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    "DEBIAN_FRONTEND=noninteractive",
]
WIN_HELPER_ENV = [
    "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    "DEBIAN_FRONTEND=noninteractive",
]
HEX256 = re.compile(r"[0-9a-f]{64}\Z")
IMAGE_ID = re.compile(r"sha256:[0-9a-f]{64}\Z")
PACKAGE = re.compile(rb"[a-z0-9][a-z0-9+.-]*(?::[a-z0-9][a-z0-9-]*)?\Z")
DOCKER = "/usr/bin/docker"
RENAME_NOREPLACE = 1
CAPTURE_ARCHIVE_BYTE_LIMIT = 2_147_483_648
BOOTSTRAP_UNCOMPRESSED_BYTE_LIMIT = 16 * 1024 * 1024 * 1024
DEV_CHECK_ENV = [
    "PATH=/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    "RUSTUP_HOME=/usr/local/rustup",
    "CARGO_HOME=/usr/local/cargo",
    "RUST_VERSION=1.75.0",
    "SODIUM_USE_PKG_CONFIG=1",
]
APPLE_CHECK_LABEL_PREFIX = "org.rustdesk.apple-check."
APPLE_TOOLCHAIN_ROOT = (
    "/usr/local/rustup/toolchains/1.81.0-x86_64-unknown-linux-gnu"
)
APPLE_CHECK_ENV = [
    (
        f"PATH={APPLE_TOOLCHAIN_ROOT}/bin:/usr/local/cargo/bin:"
        "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
    ),
    "RUSTUP_HOME=/usr/local/rustup",
    "CARGO_HOME=/usr/local/cargo",
    "RUST_VERSION=1.81.0",
    "SODIUM_USE_PKG_CONFIG=1",
    "HOME=/tmp",
]
class ProvenanceError(RuntimeError):
    pass


def dockerfile_run_contract(dockerfile: bytes) -> list[tuple[str, str]]:
    """Return exact RUN network directives and frontend-normalized commands."""
    try:
        lines = dockerfile.decode("utf-8").splitlines()
    except UnicodeDecodeError as exc:
        fail(f"Docker archive provenance Dockerfile is not UTF-8: {exc}")
    runs: list[tuple[str, str]] = []
    position = 0
    while position < len(lines):
        match = re.fullmatch(
            r"RUN --network=(none|default) (.*)",
            lines[position],
        )
        if match is None:
            position += 1
            continue
        network = match.group(1)
        command = match.group(2)
        while command.endswith("\\"):
            command = command[:-1]
            position += 1
            if position >= len(lines):
                fail("Docker archive provenance Dockerfile has a truncated RUN")
            command += lines[position]
        runs.append((network, command))
        position += 1
    return runs


@dataclass(frozen=True)
class Spec:
    role: str
    image_id: str
    base: str
    dockerfile_sha256: str
    dpkg_sha256: str
    config_id: str | None = None
    manifest_id: str | None = None

    @property
    def capture_tag(self) -> str:
        return f"rustdesk-offline/{self.role}:provenance-v1"

    @property
    def labels(self) -> dict[str, str]:
        return {
            LABEL_PREFIX + "contract": CONTRACT,
            LABEL_PREFIX + "role": self.role,
            LABEL_PREFIX + "base": self.base,
            LABEL_PREFIX + "dockerfile-sha256": self.dockerfile_sha256,
            LABEL_PREFIX + "dpkg-manifest-sha256": self.dpkg_sha256,
        }

    def contract_bytes(self) -> bytes:
        return (
            f"contract={CONTRACT}\n"
            f"role={self.role}\n"
            f"base={self.base}\n"
            f"dockerfile_sha256={self.dockerfile_sha256}\n"
            f"dpkg_manifest_sha256={self.dpkg_sha256}\n"
        ).encode("ascii")


@dataclass(frozen=True)
class BootstrapDiscoverySpec:
    role: str
    image_id: str
    base: str
    dockerfile_sha256: str

    @property
    def labels(self) -> dict[str, str]:
        return {
            LABEL_PREFIX + "contract": CONTRACT,
            LABEL_PREFIX + "role": self.role,
            LABEL_PREFIX + "base": self.base,
            LABEL_PREFIX + "dockerfile-sha256": self.dockerfile_sha256,
        }

    def contract_bytes(self, dpkg_sha256: str) -> bytes:
        return (
            f"contract={CONTRACT}\n"
            f"role={self.role}\n"
            f"base={self.base}\n"
            f"dockerfile_sha256={self.dockerfile_sha256}\n"
            f"dpkg_manifest_sha256={dpkg_sha256}\n"
        ).encode("ascii")


@dataclass(frozen=True)
class ArchiveIdentity:
    image_id: str
    manifest_id: str
    config_id: str


@dataclass(frozen=True)
class CertifiedBuilderInputSpec:
    role: str
    base: str
    dockerfile_sha256: str
    recipe_sha256: str
    dpkg_sha256: str
    bootstrap_image_id: str
    bootstrap_manifest_id: str
    source_date_epoch: int

    @property
    def display_name(self) -> str:
        if self.role == "android-builder":
            return "Android builder"
        if self.role == "deb-builder":
            return "Debian builder"
        if self.role == "win-helper":
            return "Windows helper"
        raise ProvenanceError(
            f"unsupported certified builder role: {self.role}"
        )

    @property
    def bootstrap_context_name(self) -> str:
        if self.role == "android-builder":
            return "android-builder-bootstrap"
        if self.role == "deb-builder":
            return "deb-builder-bootstrap"
        if self.role == "win-helper":
            return "win-helper-bootstrap"
        raise ProvenanceError(
            f"unsupported certified builder role: {self.role}"
        )

    @property
    def argument_prefix(self) -> str:
        if self.role == "android-builder":
            return "ANDROID_BUILDER"
        if self.role == "deb-builder":
            return "DEB_BUILDER"
        if self.role == "win-helper":
            return "WIN_HELPER"
        raise ProvenanceError(
            f"unsupported certified builder role: {self.role}"
        )

    @property
    def export_name(self) -> str:
        if self.role == "android-builder":
            return ANDROID_BUILDER_CERTIFICATION_EXPORT_NAME
        if self.role == "deb-builder":
            return DEB_BUILDER_CERTIFICATION_EXPORT_NAME
        if self.role == "win-helper":
            return WIN_HELPER_CERTIFICATION_EXPORT_NAME
        raise ProvenanceError(
            f"unsupported certified builder role: {self.role}"
        )

    @property
    def export_oci_name(self) -> str:
        if self.role == "android-builder":
            return ANDROID_BUILDER_CERTIFICATION_EXPORT_OCI_NAME
        if self.role == "deb-builder":
            return DEB_BUILDER_CERTIFICATION_EXPORT_OCI_NAME
        if self.role == "win-helper":
            return WIN_HELPER_CERTIFICATION_EXPORT_OCI_NAME
        raise ProvenanceError(
            f"unsupported certified builder role: {self.role}"
        )

    @property
    def runtime_environment(self) -> list[str]:
        if self.role == "android-builder":
            return ANDROID_BUILDER_ENV
        if self.role == "deb-builder":
            return DEB_BUILDER_ENV
        if self.role == "win-helper":
            return WIN_HELPER_ENV
        raise ProvenanceError(
            f"unsupported certified builder role: {self.role}"
        )

    @property
    def source_location_lines(self) -> range:
        return range(20, 45) if self.role == "win-helper" else range(20, 44)

    @property
    def history_count(self) -> int:
        return self.bootstrap_history_count + 8

    @property
    def bootstrap_history_count(self) -> int:
        if self.role in {"android-builder", "win-helper"}:
            return 13
        if self.role == "deb-builder":
            return 14
        raise ProvenanceError(
            f"unsupported certified builder role: {self.role}"
        )

    @property
    def bootstrap_layer_count(self) -> int:
        return 3

    @property
    def cat_path(self) -> str:
        return "/bin/cat" if self.role == "deb-builder" else "/usr/bin/cat"

    @property
    def runtime_tools(self) -> tuple[str, ...]:
        if self.role == "android-builder":
            return (
                "clang",
                "cmake",
                "git",
                "java",
                "javac",
                "nasm",
                "ninja",
                "pkg-config",
                "python3",
                "unzip",
                "wget",
                "xz",
                "yasm",
                "zip",
            )
        if self.role == "deb-builder":
            return (
                "ar",
                "bash",
                "cc",
                "clang",
                "cmake",
                "curl",
                "dpkg-deb",
                "g++",
                "gcc",
                "git",
                "make",
                "nasm",
                "ninja",
                "pkg-config",
                "python3",
                "tar",
                "unzip",
                "wget",
                "xz",
                "yasm",
                "zip",
            )
        if self.role == "win-helper":
            return (
                "bash",
                "genisoimage",
                "grep",
                "guestfish",
                "head",
                "python3",
                "sha256sum",
                "sort",
                "tail",
                "tar",
                "virt-cat",
                "virt-ls",
            )
        raise ProvenanceError(
            f"unsupported certified builder role: {self.role}"
        )

    @property
    def runtime_python_modules(self) -> tuple[str, ...]:
        return ("olefile",) if self.role == "win-helper" else ()

    @property
    def archive_tags(self) -> None:
        return None

    @property
    def root_annotations(self) -> None:
        return None

    @property
    def labels(self) -> dict[str, str]:
        labels = {
            "org.opencontainers.image.version": (
                "18.04" if self.role == "deb-builder" else "24.04"
            ),
            LABEL_PREFIX + "contract": CONTRACT,
            LABEL_PREFIX + "role": self.role,
            LABEL_PREFIX + "base": self.base,
            LABEL_PREFIX + "dockerfile-sha256": self.recipe_sha256,
            LABEL_PREFIX + "dpkg-manifest-sha256": self.dpkg_sha256,
            (
                BUILDER_CERTIFICATION_LABEL_PREFIX + "contract"
            ): BUILDER_CERTIFICATION_CONTRACT,
            (
                BUILDER_CERTIFICATION_LABEL_PREFIX + "role"
            ): self.role,
            (
                BUILDER_CERTIFICATION_LABEL_PREFIX
                + "bootstrap-image-id"
            ): self.bootstrap_image_id,
            (
                BUILDER_CERTIFICATION_LABEL_PREFIX
                + "bootstrap-manifest-id"
            ): self.bootstrap_manifest_id,
            (
                BUILDER_CERTIFICATION_LABEL_PREFIX
                + "recipe-sha256"
            ): self.recipe_sha256,
            (
                BUILDER_CERTIFICATION_LABEL_PREFIX
                + "dpkg-manifest-sha256"
            ): self.dpkg_sha256,
            (
                BUILDER_CERTIFICATION_LABEL_PREFIX
                + "source-date-epoch"
            ): str(self.source_date_epoch),
        }
        if self.role == "deb-builder":
            labels["org.opencontainers.image.ref.name"] = "ubuntu"
        return labels

    @property
    def runtime_config(self) -> dict[str, object]:
        return {
            "User": "1000:1000",
            "Env": self.runtime_environment,
            "Cmd": ["/bin/bash"],
            "Labels": self.labels,
        }

    @property
    def runtime_inspect_config(self) -> dict[str, object]:
        return {
            "Hostname": "",
            "Domainname": "",
            "User": "1000:1000",
            "AttachStdin": False,
            "AttachStdout": False,
            "AttachStderr": False,
            "Tty": False,
            "OpenStdin": False,
            "StdinOnce": False,
            "Env": self.runtime_environment,
            "Cmd": ["/bin/bash"],
            "Image": "",
            "Volumes": None,
            "WorkingDir": "",
            "Entrypoint": None,
            "OnBuild": None,
            "Labels": self.labels,
        }

    def bootstrap_contract_bytes(self) -> bytes:
        return (
            f"contract={CONTRACT}\n"
            f"role={self.role}\n"
            f"base={self.base}\n"
            f"dockerfile_sha256={self.recipe_sha256}\n"
            f"dpkg_manifest_sha256={self.dpkg_sha256}\n"
        ).encode("ascii")

    @property
    def input_contract(self) -> CertifiedBuilderInputSpec:
        return CertifiedBuilderInputSpec(
            role=self.role,
            base=self.base,
            dockerfile_sha256=self.dockerfile_sha256,
            recipe_sha256=self.recipe_sha256,
            dpkg_sha256=self.dpkg_sha256,
            bootstrap_image_id=self.bootstrap_image_id,
            bootstrap_manifest_id=self.bootstrap_manifest_id,
            source_date_epoch=self.source_date_epoch,
        )

    def with_identity(
        self,
        identity: ArchiveIdentity,
    ) -> CertifiedBuilderSpec:
        return CertifiedBuilderSpec(
            role=self.role,
            base=self.base,
            dockerfile_sha256=self.dockerfile_sha256,
            recipe_sha256=self.recipe_sha256,
            dpkg_sha256=self.dpkg_sha256,
            bootstrap_image_id=self.bootstrap_image_id,
            bootstrap_manifest_id=self.bootstrap_manifest_id,
            source_date_epoch=self.source_date_epoch,
            image_id=identity.image_id,
            config_id=identity.config_id,
            manifest_id=identity.manifest_id,
        )


@dataclass(frozen=True)
class CertifiedBuilderSpec(CertifiedBuilderInputSpec):
    image_id: str
    config_id: str
    manifest_id: str


@dataclass(frozen=True)
class VerifierSpec:
    role: str
    image_id: str
    base: str
    dockerfile_sha256: str
    dpkg_sha256: str
    cargo_sha256: str
    rustc_sha256: str
    debian_snapshot: str
    security_snapshot: str
    source_date_epoch: int
    config_id: str | None
    manifest_id: str | None

    @property
    def archive_tags(self) -> None:
        return None

    @property
    def root_annotations(self) -> dict[str, str]:
        created = datetime.fromtimestamp(
            self.source_date_epoch,
            timezone.utc,
        ).strftime("%Y-%m-%dT%H:%M:%SZ")
        return {"org.opencontainers.image.created": created}

    @property
    def labels(self) -> dict[str, str]:
        return {
            "org.rustdesk.devcheck.contract": "rustdesk-devcheck-image-v2",
            "org.rustdesk.devcheck.base": self.base,
            "org.rustdesk.devcheck.debian-snapshot": self.debian_snapshot,
            "org.rustdesk.devcheck.security-snapshot": self.security_snapshot,
            "org.rustdesk.devcheck.source-date-epoch": str(self.source_date_epoch),
            "org.rustdesk.devcheck.dockerfile-sha256": self.dockerfile_sha256,
            "org.rustdesk.devcheck.dpkg-manifest-sha256": self.dpkg_sha256,
        }


@dataclass(frozen=True)
class AppleCheckSpec:
    role: str
    image_id: str
    base: str
    base_manifest_id: str
    devcheck_base: str
    devcheck_dockerfile_sha256: str
    devcheck_debian_snapshot: str
    devcheck_security_snapshot: str
    devcheck_source_date_epoch: int
    dockerfile_sha256: str
    source_date_epoch: int
    release_helper_sha256: str
    provenance_helper_sha256: str
    rust_version: str
    release_date: str
    signing_fingerprint: str
    release_public_key_sha256: str
    release_manifest_sha256: str
    release_manifest_signature_sha256: str
    rustc_host_sha256: str
    cargo_host_sha256: str
    rust_std_host_sha256: str
    rust_std_aarch64_darwin_sha256: str
    rust_std_x86_64_darwin_sha256: str
    rust_std_aarch64_ios_sha256: str
    cargo_sha256: str
    rustc_sha256: str
    dpkg_sha256: str
    toolchain_tree_sha256: str
    toolchain_files: int
    toolchain_directories: int
    toolchain_content_bytes: int
    config_id: str | None
    manifest_id: str | None

    @property
    def base_image_id(self) -> str:
        return self.base.rsplit("@", 1)[1]

    @property
    def archive_tags(self) -> None:
        return None

    @property
    def root_annotations(self) -> dict[str, str]:
        created = datetime.fromtimestamp(
            self.source_date_epoch,
            timezone.utc,
        ).strftime("%Y-%m-%dT%H:%M:%SZ")
        return {"org.opencontainers.image.created": created}

    @property
    def labels(self) -> dict[str, str]:
        return {
            "org.rustdesk.devcheck.contract": "rustdesk-devcheck-image-v2",
            "org.rustdesk.devcheck.base": self.devcheck_base,
            "org.rustdesk.devcheck.debian-snapshot": (
                self.devcheck_debian_snapshot
            ),
            "org.rustdesk.devcheck.security-snapshot": (
                self.devcheck_security_snapshot
            ),
            "org.rustdesk.devcheck.source-date-epoch": str(
                self.devcheck_source_date_epoch
            ),
            "org.rustdesk.devcheck.dockerfile-sha256": (
                self.devcheck_dockerfile_sha256
            ),
            "org.rustdesk.devcheck.dpkg-manifest-sha256": self.dpkg_sha256,
            APPLE_CHECK_LABEL_PREFIX + "contract": (
                "rustdesk-apple-check-image-v1"
            ),
            APPLE_CHECK_LABEL_PREFIX + "base-reference": self.base,
            APPLE_CHECK_LABEL_PREFIX + "base-index": self.base_image_id,
            APPLE_CHECK_LABEL_PREFIX + "base-manifest": self.base_manifest_id,
            APPLE_CHECK_LABEL_PREFIX
            + "dockerfile-sha256": self.dockerfile_sha256,
            APPLE_CHECK_LABEL_PREFIX
            + "dpkg-manifest-sha256": self.dpkg_sha256,
            APPLE_CHECK_LABEL_PREFIX
            + "source-date-epoch": str(self.source_date_epoch),
            APPLE_CHECK_LABEL_PREFIX
            + "release-helper-sha256": self.release_helper_sha256,
            APPLE_CHECK_LABEL_PREFIX
            + "provenance-helper-sha256": self.provenance_helper_sha256,
            APPLE_CHECK_LABEL_PREFIX + "rust": self.rust_version,
            APPLE_CHECK_LABEL_PREFIX + "release-date": self.release_date,
            APPLE_CHECK_LABEL_PREFIX
            + "signing-fingerprint": self.signing_fingerprint,
            APPLE_CHECK_LABEL_PREFIX
            + "release-public-key-sha256": self.release_public_key_sha256,
            APPLE_CHECK_LABEL_PREFIX
            + "manifest-sha256": self.release_manifest_sha256,
            APPLE_CHECK_LABEL_PREFIX
            + "manifest-signature-sha256": (
                self.release_manifest_signature_sha256
            ),
            APPLE_CHECK_LABEL_PREFIX
            + "rustc-host-sha256": self.rustc_host_sha256,
            APPLE_CHECK_LABEL_PREFIX
            + "cargo-host-sha256": self.cargo_host_sha256,
            APPLE_CHECK_LABEL_PREFIX
            + "rust-std-host-sha256": self.rust_std_host_sha256,
            APPLE_CHECK_LABEL_PREFIX
            + "rust-std-aarch64-darwin-sha256": (
                self.rust_std_aarch64_darwin_sha256
            ),
            APPLE_CHECK_LABEL_PREFIX
            + "rust-std-x86-64-darwin-sha256": (
                self.rust_std_x86_64_darwin_sha256
            ),
            APPLE_CHECK_LABEL_PREFIX
            + "rust-std-aarch64-ios-sha256": (
                self.rust_std_aarch64_ios_sha256
            ),
            APPLE_CHECK_LABEL_PREFIX
            + "toolchain-tree-sha256": self.toolchain_tree_sha256,
            APPLE_CHECK_LABEL_PREFIX
            + "toolchain-files": str(self.toolchain_files),
            APPLE_CHECK_LABEL_PREFIX
            + "toolchain-directories": str(self.toolchain_directories),
            APPLE_CHECK_LABEL_PREFIX
            + "toolchain-content-bytes": str(self.toolchain_content_bytes),
            APPLE_CHECK_LABEL_PREFIX + "run-user": "1000:1000",
        }

    @property
    def runtime_config(self) -> dict[str, object]:
        return {
            "User": "1000:1000",
            "Env": APPLE_CHECK_ENV,
            "Cmd": ["bash"],
            "Labels": self.labels,
            "Shell": [
                "/bin/bash",
                "--noprofile",
                "--norc",
                "-euo",
                "pipefail",
                "-c",
            ],
        }

    @property
    def runtime_inspect_config(self) -> dict[str, object]:
        return {
            "Hostname": "",
            "Domainname": "",
            "User": "1000:1000",
            "AttachStdin": False,
            "AttachStdout": False,
            "AttachStderr": False,
            "Tty": False,
            "OpenStdin": False,
            "StdinOnce": False,
            "Env": APPLE_CHECK_ENV,
            "Cmd": ["bash"],
            "Image": "",
            "Volumes": None,
            "WorkingDir": "",
            "Entrypoint": None,
            "OnBuild": None,
            "Labels": self.labels,
            "Shell": [
                "/bin/bash",
                "--noprofile",
                "--norc",
                "-euo",
                "pipefail",
                "-c",
            ],
        }


ImageSpec = Union[
    Spec,
    BootstrapDiscoverySpec,
    CertifiedBuilderSpec,
    VerifierSpec,
    AppleCheckSpec,
]


@dataclass(frozen=True)
class DirectOciExport:
    before: os.stat_result
    archive_sha256: str
    files: frozenset[str]
    directories: frozenset[str]
    metadata: dict[str, bytes]
    member_sizes: dict[str, int]
    member_hashes: dict[str, str]
    sequence: tuple[str, ...]
    blob_names: tuple[str, ...]


@dataclass(frozen=True)
class ArchiveScan:
    identity: ArchiveIdentity | None
    files: frozenset[str]
    directories: frozenset[str]
    metadata: dict[str, bytes]
    member_sizes: dict[str, int]
    member_hashes: dict[str, str]


def requires_private_archive(spec: ImageSpec) -> bool:
    return isinstance(
        spec,
        (
            CertifiedBuilderSpec,
            VerifierSpec,
            AppleCheckSpec,
        ),
    ) or (isinstance(spec, Spec) and spec.config_id is not None)


def validate_apple_check_identity_contract(spec: ImageSpec) -> None:
    if not isinstance(spec, AppleCheckSpec):
        return
    has_config = spec.config_id is not None
    has_manifest = spec.manifest_id is not None
    if has_config != has_manifest:
        fail("Apple check config and manifest pins must be supplied together")
    if spec.role == "apple-check":
        if not has_config:
            fail("final Apple check config and manifest pins are required")
    elif spec.role == "apple-check-candidate":
        if has_config:
            fail("Apple check candidate identities must be derived from its archive")
    else:
        fail(f"unsupported Apple check role: {spec.role}")


def runtime_image_id(spec: ImageSpec) -> str:
    """Return the immutable ID that a Docker daemon uses to run the image."""
    validate_apple_check_identity_contract(spec)
    config_id = getattr(spec, "config_id", None)
    if config_id is not None:
        return config_id
    return spec.image_id


def selected_runtime_image_id(
    spec: ImageSpec,
    publication_index_runtime: bool = False,
) -> str:
    """Select one exact daemon-store identity for runtime inspection/use."""
    validate_apple_check_identity_contract(spec)
    if publication_index_runtime:
        candidate_index = (
            isinstance(spec, AppleCheckSpec)
            and spec.role == "apple-check-candidate"
        )
        if not candidate_index and (
            not isinstance(
                spec,
                (
                    CertifiedBuilderSpec,
                    VerifierSpec,
                    AppleCheckSpec,
                ),
            )
            or getattr(spec, "config_id", None) is None
        ):
            fail(
                "publication-index runtime selection requires a final "
                "provenance-bearing image with a separate config identity"
            )
        return spec.image_id
    return runtime_image_id(spec)


def fail(message: str) -> None:
    raise ProvenanceError(message)


def require_sha(value: str, label: str) -> str:
    if not HEX256.fullmatch(value):
        fail(f"{label} must be exactly 64 lowercase hexadecimal characters")
    return value


def require_image_id(value: str, label: str) -> str:
    if not IMAGE_ID.fullmatch(value):
        fail(f"{label} must be sha256: followed by 64 lowercase hexadecimal characters")
    return value


def certified_builder_input_from_args(
    args: argparse.Namespace,
) -> CertifiedBuilderInputSpec:
    if args.role not in {"android-builder", "deb-builder", "win-helper"}:
        fail(f"unsupported certified builder role: {args.role}")
    expected_release = (
        "18[.]04" if args.role == "deb-builder" else "24[.]04"
    )
    if not re.fullmatch(
        rf"ubuntu:{expected_release}@sha256:[0-9a-f]{{64}}",
        args.base,
    ):
        fail(f"certified {args.role} base identity is malformed")
    if args.source_date_epoch is None or args.source_date_epoch < 0:
        fail(f"certified {args.role} source-date epoch is malformed")
    return CertifiedBuilderInputSpec(
        role=args.role,
        base=args.base,
        dockerfile_sha256=require_sha(
            args.dockerfile_sha,
            "certification Dockerfile SHA-256",
        ),
        recipe_sha256=require_sha(
            args.recipe_sha or "",
            f"{args.role} bootstrap recipe SHA-256",
        ),
        dpkg_sha256=require_sha(
            args.dpkg_sha or "",
            f"{args.role} package-manifest SHA-256",
        ),
        bootstrap_image_id=require_image_id(
            args.bootstrap_image_id or "",
            f"{args.role} bootstrap image ID",
        ),
        bootstrap_manifest_id=require_image_id(
            args.bootstrap_manifest_id or "",
            f"{args.role} bootstrap manifest ID",
        ),
        source_date_epoch=args.source_date_epoch,
    )


def spec_from_args(args: argparse.Namespace) -> ImageSpec:
    if args.role in {"apple-check", "apple-check-candidate"}:
        if not re.fullmatch(
            r"rd-devcheck@sha256:[0-9a-f]{64}",
            args.base,
        ):
            fail("Apple check base image identity is malformed or unsupported")
        if args.rust_version != "1.81.0":
            fail("Apple check Rust release version is unsupported")
        if args.release_date != "2024-09-05":
            fail("Apple check Rust release date is unsupported")
        if args.signing_fingerprint != (
            "108F66205EAEB0AAA8DD5E1C85AB96E6FA1BE5FE"
        ):
            fail("Apple check Rust signing fingerprint is unsupported")
        if args.source_date_epoch != 1725550767:
            fail("Apple check source-date epoch is unsupported")
        if not re.fullmatch(
            r"rust:1[.]75-slim@sha256:[0-9a-f]{64}",
            args.devcheck_base or "",
        ):
            fail("Apple check inherited devcheck base identity is malformed")
        for value, label in (
            (args.devcheck_debian_snapshot, "Debian snapshot"),
            (args.devcheck_security_snapshot, "security snapshot"),
        ):
            if not re.fullmatch(r"[0-9]{8}T[0-9]{6}Z", value or ""):
                fail(f"Apple check inherited devcheck {label} is malformed")
        if args.devcheck_source_date_epoch is None \
           or args.devcheck_source_date_epoch <= 0:
            fail(
                "Apple check inherited devcheck source-date epoch is malformed"
            )
        for value, label in (
            (args.toolchain_files, "toolchain file count"),
            (args.toolchain_directories, "toolchain directory count"),
            (args.toolchain_content_bytes, "toolchain content size"),
        ):
            if value is None or value <= 0:
                fail(f"Apple check {label} must be positive")
        config_id = (
            require_image_id(args.config_id, "Apple check config ID")
            if args.config_id
            else None
        )
        manifest_id = (
            require_image_id(args.manifest_id, "Apple check manifest ID")
            if args.manifest_id
            else None
        )
        spec = AppleCheckSpec(
            role=args.role,
            image_id=require_image_id(args.expected_id, "expected image ID"),
            base=args.base,
            base_manifest_id=require_image_id(
                args.base_manifest_id or "",
                "Apple check base manifest ID",
            ),
            devcheck_base=args.devcheck_base,
            devcheck_dockerfile_sha256=require_sha(
                args.devcheck_dockerfile_sha or "",
                "Apple check inherited devcheck Dockerfile SHA-256",
            ),
            devcheck_debian_snapshot=args.devcheck_debian_snapshot,
            devcheck_security_snapshot=args.devcheck_security_snapshot,
            devcheck_source_date_epoch=args.devcheck_source_date_epoch,
            dockerfile_sha256=require_sha(
                args.dockerfile_sha,
                "Dockerfile SHA-256",
            ),
            source_date_epoch=args.source_date_epoch,
            release_helper_sha256=require_sha(
                args.release_helper_sha or "",
                "Apple release helper SHA-256",
            ),
            provenance_helper_sha256=require_sha(
                args.provenance_helper_sha or "",
                "Apple provenance helper SHA-256",
            ),
            rust_version=args.rust_version,
            release_date=args.release_date,
            signing_fingerprint=args.signing_fingerprint,
            release_public_key_sha256=require_sha(
                args.release_public_key_sha or "",
                "Rust release public key SHA-256",
            ),
            release_manifest_sha256=require_sha(
                args.release_manifest_sha or "",
                "Rust release manifest SHA-256",
            ),
            release_manifest_signature_sha256=require_sha(
                args.release_manifest_signature_sha or "",
                "Rust release manifest signature SHA-256",
            ),
            rustc_host_sha256=require_sha(
                args.rustc_host_sha or "",
                "Rust host compiler component SHA-256",
            ),
            cargo_host_sha256=require_sha(
                args.cargo_host_sha or "",
                "Rust host Cargo component SHA-256",
            ),
            rust_std_host_sha256=require_sha(
                args.rust_std_host_sha or "",
                "Rust host standard-library component SHA-256",
            ),
            rust_std_aarch64_darwin_sha256=require_sha(
                args.rust_std_aarch64_darwin_sha or "",
                "Rust aarch64 macOS standard-library component SHA-256",
            ),
            rust_std_x86_64_darwin_sha256=require_sha(
                args.rust_std_x86_64_darwin_sha or "",
                "Rust x86_64 macOS standard-library component SHA-256",
            ),
            rust_std_aarch64_ios_sha256=require_sha(
                args.rust_std_aarch64_ios_sha or "",
                "Rust aarch64 iOS standard-library component SHA-256",
            ),
            cargo_sha256=require_sha(
                args.cargo_sha or "",
                "Apple check Cargo SHA-256",
            ),
            rustc_sha256=require_sha(
                args.rustc_sha or "",
                "Apple check rustc SHA-256",
            ),
            dpkg_sha256=require_sha(
                args.dpkg_sha or "",
                "Apple check dpkg manifest SHA-256",
            ),
            toolchain_tree_sha256=require_sha(
                args.toolchain_tree_sha or "",
                "Apple toolchain tree SHA-256",
            ),
            toolchain_files=args.toolchain_files,
            toolchain_directories=args.toolchain_directories,
            toolchain_content_bytes=args.toolchain_content_bytes,
            config_id=config_id,
            manifest_id=manifest_id,
        )
        validate_apple_check_identity_contract(spec)
        return spec
    if args.role in {"devcheck", "devcheck-candidate"}:
        if not re.fullmatch(r"rust:1[.]75-slim@sha256:[0-9a-f]{64}", args.base):
            fail("devcheck base image identity is malformed or unsupported")
        timestamp = r"[0-9]{8}T[0-9]{6}Z"
        if re.fullmatch(timestamp, args.debian_snapshot or "") is None \
           or re.fullmatch(timestamp, args.security_snapshot or "") is None:
            fail("devcheck Debian snapshot timestamps are malformed")
        if args.source_date_epoch is None or args.source_date_epoch <= 0:
            fail("devcheck source-date epoch is malformed")
        config_id = (
            require_image_id(args.config_id, "devcheck config ID")
            if args.config_id
            else None
        )
        manifest_id = (
            require_image_id(args.manifest_id, "devcheck manifest ID")
            if args.manifest_id
            else None
        )
        if args.role == "devcheck" and (config_id is None or manifest_id is None):
            fail("final devcheck config and manifest pins are required")
        if args.role == "devcheck-candidate" \
           and (config_id is not None or manifest_id is not None):
            fail("devcheck candidate identities must be derived from its archive")
        return VerifierSpec(
            role=args.role,
            image_id=require_image_id(args.expected_id, "expected image ID"),
            base=args.base,
            dockerfile_sha256=require_sha(args.dockerfile_sha, "Dockerfile SHA-256"),
            dpkg_sha256=require_sha(args.dpkg_sha or "", "dpkg manifest SHA-256"),
            cargo_sha256=require_sha(args.cargo_sha or "", "Cargo SHA-256"),
            rustc_sha256=require_sha(args.rustc_sha or "", "rustc SHA-256"),
            debian_snapshot=args.debian_snapshot,
            security_snapshot=args.security_snapshot,
            source_date_epoch=args.source_date_epoch,
            config_id=config_id,
            manifest_id=manifest_id,
        )
    if args.role in {"android-builder", "deb-builder", "win-helper"}:
        contract = certified_builder_input_from_args(args)
        return CertifiedBuilderSpec(
            role=contract.role,
            base=contract.base,
            dockerfile_sha256=contract.dockerfile_sha256,
            recipe_sha256=contract.recipe_sha256,
            dpkg_sha256=contract.dpkg_sha256,
            bootstrap_image_id=contract.bootstrap_image_id,
            bootstrap_manifest_id=contract.bootstrap_manifest_id,
            source_date_epoch=contract.source_date_epoch,
            image_id=require_image_id(
                args.expected_id,
                "expected image ID",
            ),
            config_id=require_image_id(
                args.config_id or "",
                f"certified {args.role} config ID",
            ),
            manifest_id=require_image_id(
                args.manifest_id or "",
                f"certified {args.role} manifest ID",
            ),
        )
    if not re.fullmatch(
        (
            r"(?:android|deb)-builder-bootstrap(?:-candidate)?"
            r"|win-helper-bootstrap(?:-candidate)?"
        ),
        args.role,
    ):
        fail(f"unsupported builder image role: {args.role}")
    if not re.fullmatch(r"ubuntu:(?:18[.]04|24[.]04)@sha256:[0-9a-f]{64}", args.base):
        fail("base image identity is malformed or unsupported")
    is_bootstrap = args.role in {
        "android-builder-bootstrap",
        "deb-builder-bootstrap",
        "win-helper-bootstrap",
    }
    is_bootstrap_role = args.role.startswith(
        (
            "android-builder-bootstrap",
            "deb-builder-bootstrap",
            "win-helper-bootstrap",
        )
    )
    bootstrap_role = args.role.removesuffix("-candidate").removesuffix(
        "-bootstrap"
    )
    return Spec(
        role=(
            bootstrap_role
            if is_bootstrap_role
            else args.role
        ),
        image_id=require_image_id(args.expected_id, "expected image ID"),
        base=args.base,
        dockerfile_sha256=require_sha(args.dockerfile_sha, "Dockerfile SHA-256"),
        dpkg_sha256=require_sha(args.dpkg_sha or "", "dpkg manifest SHA-256"),
        config_id=(
            require_image_id(
                args.config_id or "",
                f"{bootstrap_role} bootstrap config ID",
            )
            if is_bootstrap
            else None
        ),
        manifest_id=(
            require_image_id(
                args.manifest_id or "",
                f"{bootstrap_role} bootstrap manifest ID",
            )
            if is_bootstrap
            else None
        ),
    )


def bootstrap_discovery_spec_from_args(
    args: argparse.Namespace,
) -> BootstrapDiscoverySpec:
    roles = {
        "android-builder-bootstrap-candidate": "android-builder",
        "deb-builder-bootstrap-candidate": "deb-builder",
        "win-helper-bootstrap-candidate": "win-helper",
    }
    role = roles.get(args.role)
    if role is None:
        fail(
            "bootstrap discovery accepts only an explicit "
            "builder-bootstrap-candidate role"
        )
    expected_release = "18[.]04" if role == "deb-builder" else "24[.]04"
    if not re.fullmatch(
        rf"ubuntu:{expected_release}@sha256:[0-9a-f]{{64}}",
        args.base,
    ):
        fail(f"{role} bootstrap discovery base identity is malformed")
    return BootstrapDiscoverySpec(
        role=role,
        image_id=require_image_id(
            args.discovery_id
            if getattr(args, "discovery_id", None)
            else args.expected_id,
            "bootstrap discovery image ID",
        ),
        base=args.base,
        dockerfile_sha256=require_sha(
            args.dockerfile_sha,
            "bootstrap discovery Dockerfile SHA-256",
        ),
    )


def run(command: list[str], *, input_stream: BinaryIO | None = None) -> subprocess.CompletedProcess[bytes]:
    try:
        return subprocess.run(
            command,
            stdin=input_stream,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
    except OSError as exc:
        fail(f"cannot execute {command[0]}: {exc}")


def inspect_image(image_ref: str) -> dict[str, object]:
    result = run([DOCKER, "image", "inspect", image_ref])
    if result.returncode != 0:
        fail(f"docker image inspect failed for {image_ref}: {result.stderr.decode(errors='replace').strip()}")
    try:
        payload = json.loads(result.stdout)
    except json.JSONDecodeError as exc:
        fail(f"docker image inspect returned malformed JSON: {exc}")
    if not isinstance(payload, list) or len(payload) != 1 or not isinstance(payload[0], dict):
        fail("docker image inspect must return exactly one image object")
    return payload[0]


def validate_inspect(
    payload: dict[str, object],
    image_ref: str,
    spec: ImageSpec,
    publication_index_runtime: bool = False,
) -> None:
    expected_runtime_id = selected_runtime_image_id(
        spec,
        publication_index_runtime,
    )
    if isinstance(spec, CertifiedBuilderSpec) and image_ref != expected_runtime_id:
        fail(
            f"image reference must be the immutable runtime ID "
            f"{expected_runtime_id}, got {image_ref}"
        )
    if payload.get("Id") != expected_runtime_id:
        fail(
            f"image reference {image_ref} resolves to {payload.get('Id')!r}, "
            f"expected {expected_runtime_id}"
        )
    config = payload.get("Config")
    if not isinstance(config, dict):
        fail("image inspect Config is absent or malformed")
    if isinstance(spec, CertifiedBuilderSpec):
        if payload.get("Os") != "linux" or payload.get("Architecture") != "amd64":
            fail(
                f"certified {spec.display_name} platform must be exactly "
                "linux/amd64"
            )
        if config != spec.runtime_inspect_config:
            expected = canonical_json(
                spec.runtime_inspect_config
            ).decode("utf-8")
            actual = canonical_json(config).decode("utf-8")
            fail(
                f"certified {spec.display_name} runtime config differs from "
                f"the reviewed contract: expected={expected[:4096]}, "
                f"actual={actual[:4096]}"
            )
        return
    if isinstance(spec, AppleCheckSpec):
        if payload.get("Os") != "linux" or payload.get("Architecture") != "amd64":
            fail("Apple check image platform must be exactly linux/amd64")
        if config != spec.runtime_inspect_config:
            expected = canonical_json(spec.runtime_inspect_config).decode("utf-8")
            actual = canonical_json(config).decode("utf-8")
            fail(
                "Apple check image runtime config differs from the reviewed "
                f"contract: expected={expected[:4096]}, actual={actual[:4096]}"
            )
        return
    if isinstance(spec, VerifierSpec):
        if payload.get("Os") != "linux" or payload.get("Architecture") != "amd64":
            fail("devcheck image platform must be exactly linux/amd64")
        if config.get("User") not in (None, ""):
            fail("devcheck image has an unexpected default user")
        if config.get("Env") != DEV_CHECK_ENV:
            fail("devcheck image environment differs from the reviewed contract")
        if config.get("Cmd") != ["bash"]:
            fail("devcheck image command differs from the reviewed contract")
        if config.get("Labels") != spec.labels:
            fail("devcheck image labels differ from the exact acquisition contract")
        return
    labels = config.get("Labels")
    if not isinstance(labels, dict):
        fail("image provenance labels are absent")
    for name, expected in spec.labels.items():
        if labels.get(name) != expected:
            fail(f"image label {name} mismatch: expected {expected!r}, got {labels.get(name)!r}")


def validate_bootstrap_discovery_inspect(
    payload: dict[str, object],
    image_ref: str,
    spec: BootstrapDiscoverySpec,
) -> None:
    if payload.get("Id") != spec.image_id:
        fail(
            f"bootstrap discovery reference {image_ref} resolves to "
            f"{payload.get('Id')!r}, expected {spec.image_id}"
        )
    if payload.get("Os") != "linux" or payload.get("Architecture") != "amd64":
        fail("bootstrap discovery platform must be exactly linux/amd64")
    config = payload.get("Config")
    labels = config.get("Labels") if isinstance(config, dict) else None
    if not isinstance(labels, dict):
        fail("bootstrap discovery provenance labels are absent")
    for name, expected in spec.labels.items():
        if labels.get(name) != expected:
            fail(
                f"bootstrap discovery label {name} mismatch: "
                f"expected {expected!r}, got {labels.get(name)!r}"
            )
    if LABEL_PREFIX + "dpkg-manifest-sha256" in labels:
        fail("bootstrap discovery image prematurely asserts a package-manifest pin")


def validate_bootstrap_seal_inspects(
    discovery: dict[str, object],
    candidate: dict[str, object],
    discovery_ref: str,
    candidate_ref: str,
    discovery_spec: BootstrapDiscoverySpec,
    candidate_spec: Spec,
) -> None:
    validate_bootstrap_discovery_inspect(
        discovery,
        discovery_ref,
        discovery_spec,
    )
    validate_inspect(candidate, candidate_ref, candidate_spec)
    if discovery_spec.image_id == candidate_spec.image_id:
        fail("bootstrap metadata seal did not produce a distinct image identity")
    discovery_rootfs = discovery.get("RootFS")
    candidate_rootfs = candidate.get("RootFS")
    if not isinstance(discovery_rootfs, dict) \
       or discovery_rootfs.get("Type") != "layers" \
       or not isinstance(discovery_rootfs.get("Layers"), list) \
       or not discovery_rootfs["Layers"]:
        fail("bootstrap discovery rootfs identity is malformed")
    if candidate_rootfs != discovery_rootfs:
        fail("bootstrap metadata seal changed the discovery rootfs")
    discovery_config = discovery.get("Config")
    candidate_config = candidate.get("Config")
    if not isinstance(discovery_config, dict) \
       or not isinstance(candidate_config, dict):
        fail("bootstrap metadata seal image configuration is malformed")
    discovery_labels = discovery_config.get("Labels")
    if not isinstance(discovery_labels, dict):
        fail("bootstrap discovery labels are malformed")
    expected_labels = dict(discovery_labels)
    expected_labels[LABEL_PREFIX + "dpkg-manifest-sha256"] = (
        candidate_spec.dpkg_sha256
    )
    expected_config = dict(discovery_config)
    expected_config["Labels"] = expected_labels
    # Moby's classic builder rewrites container.Config.Image on each commit.
    # That field records the operator-supplied source image and is not an OCI
    # image execution parameter.  Every other Config field remains exact.
    expected_runtime_config = dict(expected_config)
    candidate_runtime_config = dict(candidate_config)
    expected_runtime_config.pop("Image", None)
    candidate_runtime_config.pop("Image", None)
    if candidate_runtime_config != expected_runtime_config:
        changed_keys = sorted(
            key
            for key in set(expected_runtime_config)
            | set(candidate_runtime_config)
            if candidate_runtime_config.get(key)
            != expected_runtime_config.get(key)
        )
        details = []
        for key in changed_keys:
            before = json.dumps(
                expected_runtime_config.get(key),
                sort_keys=True,
                separators=(",", ":"),
            )
            after = json.dumps(
                candidate_runtime_config.get(key),
                sort_keys=True,
                separators=(",", ":"),
            )
            details.append(
                f"{key}: expected={before[:512]!r}, observed={after[:512]!r}"
            )
        fail(
            "bootstrap metadata seal changed configuration other than the "
            "review-candidate package-manifest label: "
            + "; ".join(details)
        )


def validate_package_manifest(manifest: bytes) -> str:
    if not manifest or not manifest.endswith(b"\n") or b"\r" in manifest or b"\0" in manifest:
        fail("installed-package manifest is empty or not canonical LF-terminated text")
    lines = manifest.splitlines(keepends=True)
    if b"".join(lines) != manifest:
        fail("installed-package manifest has non-canonical line structure")
    previous: bytes | None = None
    packages: set[bytes] = set()
    for raw_line in lines:
        line = raw_line[:-1]
        fields = line.split(b"\t")
        if len(fields) != 2 or not PACKAGE.fullmatch(fields[0]):
            fail(f"malformed installed-package manifest line: {line!r}")
        version = fields[1]
        if not version or any(byte < 0x21 or byte > 0x7E for byte in version):
            fail(f"malformed package version in installed-package manifest: {line!r}")
        if fields[0] in packages:
            fail(f"duplicate installed package: {fields[0].decode('ascii')}")
        if previous is not None and previous >= line:
            fail("installed-package manifest is not sorted bytewise")
        previous = line
        packages.add(fields[0])
    return hashlib.sha256(manifest).hexdigest()


def read_bootstrap_provenance(
    image_id: str,
) -> tuple[bytes, bytes, bytes, bytes]:
    command = (
        "set -eu; "
        "p=/usr/local/share/rustdesk-build-provenance; "
        "cat \"$p/contract-v1\"; printf '\\0'; "
        "cat \"$p/dpkg-manifest.tsv\"; printf '\\0'; "
        "dpkg-query -W -f='${binary:Package}\\t${Version}\\n' | LC_ALL=C sort; printf '\\0'; "
        "cat \"$p/Dockerfile\""
    )
    result = run(
        [
            DOCKER,
            "run",
            "--rm",
            "--pull=never",
            "--network=none",
            "--read-only",
            "--user",
            f"{os.getuid()}:{os.getgid()}",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--pids-limit=64",
            "--memory=512m",
            "--memory-swap=512m",
            "--cpus=1",
            "--tmpfs",
            "/tmp:rw,noexec,nosuid,nodev,mode=1777,size=32m",
            "--entrypoint",
            "/bin/sh",
            image_id,
            "-c",
            command,
        ]
    )
    if result.returncode != 0:
        fail(
            f"cannot read embedded provenance from {image_id}: "
            + result.stderr.decode(errors="replace").strip()
        )
    parts = result.stdout.split(b"\0")
    if len(parts) != 4:
        fail("embedded image provenance output is malformed")
    return parts[0], parts[1], parts[2], parts[3]


def validate_bootstrap_provenance(
    provenance: tuple[bytes, bytes, bytes, bytes],
    *,
    role: str,
    base: str,
    dockerfile_sha256: str,
    expected_dpkg_sha256: str | None,
) -> str:
    contract, stored_manifest, live_manifest, dockerfile = provenance
    stored_sha = validate_package_manifest(stored_manifest)
    live_sha = validate_package_manifest(live_manifest)
    if stored_manifest != live_manifest or stored_sha != live_sha:
        fail("embedded and live installed-package manifests differ")
    if expected_dpkg_sha256 is not None \
       and stored_sha != expected_dpkg_sha256:
        fail("embedded and live installed-package manifests do not equal the audited pin")
    expected_contract = (
        f"contract={CONTRACT}\n"
        f"role={role}\n"
        f"base={base}\n"
        f"dockerfile_sha256={dockerfile_sha256}\n"
        f"dpkg_manifest_sha256={stored_sha}\n"
    ).encode("ascii")
    if contract != expected_contract:
        fail("embedded image provenance contract is absent, malformed, or stale")
    if hashlib.sha256(dockerfile).hexdigest() != dockerfile_sha256:
        fail("embedded Dockerfile bytes do not equal the audited pin")
    return stored_sha


def inspect_bootstrap_discovery(
    image_ref: str,
    spec: BootstrapDiscoverySpec,
) -> str:
    if os.getuid() == 0 or os.getgid() == 0:
        fail("bootstrap discovery inspection refuses root execution")
    validate_bootstrap_discovery_inspect(
        inspect_image(image_ref),
        image_ref,
        spec,
    )
    return validate_bootstrap_provenance(
        read_bootstrap_provenance(spec.image_id),
        role=spec.role,
        base=spec.base,
        dockerfile_sha256=spec.dockerfile_sha256,
        expected_dpkg_sha256=None,
    )


def verify_bootstrap_seal(
    discovery_ref: str,
    candidate_ref: str,
    discovery_spec: BootstrapDiscoverySpec,
    candidate_spec: Spec,
) -> None:
    observed_dpkg_sha256 = inspect_bootstrap_discovery(
        discovery_ref,
        discovery_spec,
    )
    if observed_dpkg_sha256 != candidate_spec.dpkg_sha256:
        fail("bootstrap metadata seal uses a different package-manifest identity")
    validate_bootstrap_seal_inspects(
        inspect_image(discovery_ref),
        inspect_image(candidate_ref),
        discovery_ref,
        candidate_ref,
        discovery_spec,
        candidate_spec,
    )
    verify_local(candidate_ref, candidate_spec)


def verify_local(
    image_ref: str,
    spec: ImageSpec,
    publication_index_runtime: bool = False,
) -> None:
    if os.getuid() == 0 or os.getgid() == 0:
        fail("local image provenance verification refuses root execution")
    validate_inspect(
        inspect_image(image_ref),
        image_ref,
        spec,
        publication_index_runtime,
    )
    if isinstance(spec, CertifiedBuilderSpec):
        tools = " ".join(spec.runtime_tools)
        modules = " ".join(spec.runtime_python_modules)
        marker = f"{spec.role}-certified=ok\n".encode("ascii")
        command = (
            "set -eu; "
            "[ \"$(/usr/bin/id -u):$(/usr/bin/id -g)\" = 1000:1000 ]; "
            "p=/usr/local/share/rustdesk-build-provenance; "
            f"[ \"$(/usr/bin/sha256sum \"$p/Dockerfile\" "
            "| /usr/bin/cut -d' ' -f1)\" = "
            f"{spec.recipe_sha256} ]; "
            "[ \"$(LC_ALL=C /usr/bin/dpkg-query -W "
            "-f='${binary:Package}\\t${Version}\\n' "
            "| LC_ALL=C /usr/bin/sort | /usr/bin/sha256sum "
            f"| /usr/bin/cut -d' ' -f1)\" = {spec.dpkg_sha256} ]; "
            f"[ \"$(/usr/bin/sha256sum \"$p/dpkg-manifest.tsv\" "
            "| /usr/bin/cut -d' ' -f1)\" = "
            f"{spec.dpkg_sha256} ]; "
            f"[ \"$({spec.cat_path} \"$p/contract-v1\")\" = "
            "\"$(/usr/bin/printf '%s\\n' "
            "'contract=rustdesk-build-image-v1' "
            f"'role={spec.role}' "
            f"'base={spec.base}' "
            f"'dockerfile_sha256={spec.recipe_sha256}' "
            f"'dpkg_manifest_sha256={spec.dpkg_sha256}')\" ]; "
            f"for tool in {tools}; do "
            "command -v \"$tool\" >/dev/null; done; "
            f"for module in {modules}; do "
            "/usr/bin/python3 -c \"import $module\"; done; "
            f"printf '{spec.role}-certified=ok\\n'"
        )
        result = run(
            [
                DOCKER,
                "run",
                "--rm",
                "--pull=never",
                "--network=none",
                "--read-only",
                "--user",
                "1000:1000",
                "--cap-drop=ALL",
                "--security-opt=no-new-privileges",
                "--pids-limit=32",
                "--memory=256m",
                "--memory-swap=256m",
                "--cpus=1",
                "--tmpfs",
                "/tmp:rw,noexec,nosuid,nodev,mode=1777,size=16m",
                "--entrypoint",
                "/bin/sh",
                image_ref,
                "-c",
                command,
            ]
        )
        if result.returncode != 0:
            fail(
                f"cannot verify certified {spec.display_name} runtime "
                "contents: "
                + result.stderr.decode(errors="replace").strip()
            )
        if result.stdout != marker or result.stderr:
            fail(
                f"certified {spec.display_name} runtime fingerprint differs "
                "from the reviewed pins"
            )
        return
    if isinstance(spec, AppleCheckSpec):
        command = (
            "set -euo pipefail; "
            "[ \"$(id -u)\" = 1000 ] && [ \"$(id -g)\" = 1000 ]; "
            f"toolchain={APPLE_TOOLCHAIN_ROOT}; "
            "[ \"$(command -v cargo)\" = \"$toolchain/bin/cargo\" ]; "
            "[ \"$(command -v rustc)\" = \"$toolchain/bin/rustc\" ]; "
            "printf 'cargo-path=%s\\n' \"$(command -v cargo)\"; "
            "printf 'rustc-path=%s\\n' \"$(command -v rustc)\"; "
            "printf 'cargo=%s\\n' \"$(cargo --version)\"; "
            "printf 'rustc=%s\\n' \"$(rustc --version)\"; "
            "printf 'cargo-sha=%s\\n' "
            "\"$(sha256sum \"$toolchain/bin/cargo\" | cut -d' ' -f1)\"; "
            "printf 'rustc-sha=%s\\n' "
            "\"$(sha256sum \"$toolchain/bin/rustc\" | cut -d' ' -f1)\"; "
            "printf 'release-helper-sha=%s\\n' "
            "\"$(sha256sum /usr/local/libexec/apple-toolchain-release.py "
            "| cut -d' ' -f1)\"; "
            "printf 'provenance-helper-sha=%s\\n' "
            "\"$(sha256sum /usr/local/libexec/apple-toolchain-provenance.py "
            "| cut -d' ' -f1)\"; "
            "printf 'dpkg-sha=%s\\n' "
            "\"$(dpkg-query -W -f='${binary:Package}\\t${Version}\\n' "
            "| LC_ALL=C sort | sha256sum | cut -d' ' -f1)\"; "
            "printf 'embedded-dpkg-sha=%s\\n' "
            "\"$(sha256sum /usr/local/share/"
            "rustdesk-devcheck-provenance/dpkg-manifest.tsv "
            "| cut -d' ' -f1)\"; "
            "printf 'targets=%s\\n' "
            "\"$(find \"$toolchain/lib/rustlib\" -mindepth 2 -maxdepth 2 "
            "-type d -name lib -printf '%h\\n' "
            "| sed 's#^.*/rustlib/##' | LC_ALL=C sort | paste -sd, -)\"; "
            "python3 /usr/local/libexec/apple-toolchain-provenance.py "
            "--root \"$toolchain\" --owner 1000 --group 1000 "
            f"--sha256 {spec.toolchain_tree_sha256} "
            f"--files {spec.toolchain_files} "
            f"--directories {spec.toolchain_directories} "
            f"--content-bytes {spec.toolchain_content_bytes}"
        )
        result = run(
            [
                DOCKER,
                "run",
                "--rm",
                "--pull=never",
                "--network=none",
                "--read-only",
                "--user",
                "1000:1000",
                "--cap-drop=ALL",
                "--security-opt=no-new-privileges",
                "--pids-limit=32",
                "--memory=256m",
                "--memory-swap=256m",
                "--cpus=1",
                "--tmpfs",
                "/tmp:rw,noexec,nosuid,nodev,mode=1777,size=16m",
                image_ref,
                "/bin/bash",
                "--noprofile",
                "--norc",
                "-c",
                command,
            ]
        )
        if result.returncode != 0:
            fail(
                "cannot verify Apple check runtime contents: "
                + result.stderr.decode(errors="replace").strip()
            )
        expected = (
            f"cargo-path={APPLE_TOOLCHAIN_ROOT}/bin/cargo\n"
            f"rustc-path={APPLE_TOOLCHAIN_ROOT}/bin/rustc\n"
            "cargo=cargo 1.81.0 (2dbb1af80 2024-08-20)\n"
            "rustc=rustc 1.81.0 (eeb90cda1 2024-09-04)\n"
            f"cargo-sha={spec.cargo_sha256}\n"
            f"rustc-sha={spec.rustc_sha256}\n"
            f"release-helper-sha={spec.release_helper_sha256}\n"
            f"provenance-helper-sha={spec.provenance_helper_sha256}\n"
            f"dpkg-sha={spec.dpkg_sha256}\n"
            f"embedded-dpkg-sha={spec.dpkg_sha256}\n"
            "targets=aarch64-apple-darwin,aarch64-apple-ios,"
            "x86_64-apple-darwin,x86_64-unknown-linux-gnu\n"
            f'{{"content_bytes":{spec.toolchain_content_bytes},'
            '"contract":"rustdesk-apple-toolchain-tree-v1",'
            f'"directories":{spec.toolchain_directories},'
            f'"files":{spec.toolchain_files},'
            f'"sha256":"{spec.toolchain_tree_sha256}"}}\n'
        ).encode("ascii")
        if result.stdout != expected or result.stderr:
            fail("Apple check runtime fingerprint differs from the reviewed pins")
        return
    if isinstance(spec, VerifierSpec):
        command = (
            "set -euo pipefail; "
            "[ \"$(id -u)\" -ne 0 ] && [ \"$(id -g)\" -ne 0 ]; "
            "[ \"$(cat /usr/local/share/rustdesk-devcheck-provenance/contract-v2)\" = "
            "\"$(printf '%s\\n' "
            "'contract=rustdesk-devcheck-image-v2' "
            f"'base={spec.base}' "
            f"'debian_snapshot={spec.debian_snapshot}' "
            f"'security_snapshot={spec.security_snapshot}' "
            f"'source_date_epoch={spec.source_date_epoch}' "
            f"'dockerfile_sha256={spec.dockerfile_sha256}' "
            f"'dpkg_manifest_sha256={spec.dpkg_sha256}')\" ]; "
            "printf 'rustc=%s\\n' \"$(rustc --version)\"; "
            "printf 'cargo=%s\\n' \"$(cargo --version)\"; "
            "cargo_sha=\"$(sha256sum /usr/local/cargo/bin/cargo)\"; cargo_sha=\"${cargo_sha%% *}\"; "
            "rustc_sha=\"$(sha256sum /usr/local/rustup/toolchains/1.75.0-x86_64-unknown-linux-gnu/bin/rustc)\"; "
            "rustc_sha=\"${rustc_sha%% *}\"; "
            "dpkg_sha=\"$(dpkg-query -W -f='${binary:Package}\\t${Version}\\n' | LC_ALL=C sort | sha256sum)\"; "
            "dpkg_sha=\"${dpkg_sha%% *}\"; "
            "embedded_dpkg_sha=\"$(sha256sum /usr/local/share/rustdesk-devcheck-provenance/dpkg-manifest.tsv)\"; "
            "embedded_dpkg_sha=\"${embedded_dpkg_sha%% *}\"; "
            "printf 'cargo-sha=%s\\n' \"$cargo_sha\"; "
            "printf 'rustc-sha=%s\\n' \"$rustc_sha\"; "
            "printf 'dpkg-sha=%s\\n' \"$dpkg_sha\"; "
            "printf 'embedded-dpkg-sha=%s\\n' \"$embedded_dpkg_sha\"; "
            "printf 'sodium=%s\\n' \"${SODIUM_USE_PKG_CONFIG-}\""
        )
        result = run(
            [
                DOCKER,
                "run",
                "--rm",
                "--pull=never",
                "--network=none",
                "--read-only",
                "--user",
                f"{os.getuid()}:{os.getgid()}",
                "--cap-drop=ALL",
                "--security-opt=no-new-privileges",
                "--pids-limit=32",
                "--memory=256m",
                "--memory-swap=256m",
                "--cpus=1",
                "--tmpfs",
                "/tmp:rw,noexec,nosuid,nodev,mode=1777,size=16m",
                "--env",
                "RUSTUP_TOOLCHAIN=1.75.0",
                image_ref,
                "/bin/bash",
                "-c",
                command,
            ]
        )
        if result.returncode != 0:
            fail(
                "cannot verify devcheck runtime contents: "
                + result.stderr.decode(errors="replace").strip()
            )
        expected = (
            "rustc=rustc 1.75.0 (82e1608df 2023-12-21)\n"
            "cargo=cargo 1.75.0 (1d8b05cdd 2023-11-20)\n"
            f"cargo-sha={spec.cargo_sha256}\n"
            f"rustc-sha={spec.rustc_sha256}\n"
            f"dpkg-sha={spec.dpkg_sha256}\n"
            f"embedded-dpkg-sha={spec.dpkg_sha256}\n"
            "sodium=1\n"
        ).encode("ascii")
        if result.stdout != expected or result.stderr:
            fail("devcheck runtime fingerprint differs from the reviewed pins")
        return
    if isinstance(spec, BootstrapDiscoverySpec):
        fail("bootstrap discovery must use its dedicated inspection operation")
    validate_bootstrap_provenance(
        read_bootstrap_provenance(image_ref),
        role=spec.role,
        base=spec.base,
        dockerfile_sha256=spec.dockerfile_sha256,
        expected_dpkg_sha256=spec.dpkg_sha256,
    )


class HashingReader:
    def __init__(self, stream: BinaryIO):
        self.stream = stream
        self.digest = hashlib.sha256()

    def read(self, size: int = -1) -> bytes:
        data = self.stream.read(size)
        self.digest.update(data)
        return data

    def readable(self) -> bool:
        return True


class BoundedDigestingWriter:
    def __init__(self, stream: BinaryIO, limit: int, label: str):
        if limit <= 0:
            fail(f"{label} byte limit must be positive")
        self.stream = stream
        self.limit = limit
        self.label = label
        self.digest = hashlib.sha256()
        self.byte_count = 0
        self.failure: str | None = None

    def write(self, data: bytes) -> int:
        if self.failure is not None:
            fail(self.failure)
        if len(data) > self.limit - self.byte_count:
            self.failure = (
                f"{self.label} exceeds its {self.limit}-byte ceiling"
            )
            fail(self.failure)
        written = self.stream.write(data)
        if written != len(data):
            self.failure = f"short write while producing {self.label}"
            fail(self.failure)
        self.digest.update(data)
        self.byte_count += written
        return written

    def flush(self) -> None:
        self.stream.flush()

    def hexdigest(self) -> str:
        return self.digest.hexdigest()


def validate_archive_name(name: str, seen: set[str], folded: set[str]) -> None:
    try:
        encoded = name.encode("ascii")
    except UnicodeEncodeError:
        fail(f"Docker archive has a non-ASCII member: {name!r}")
    if not encoded or encoded.startswith(b"/") or b"\\" in encoded or b":" in encoded:
        fail(f"Docker archive has an unsafe member: {name!r}")
    components = encoded.rstrip(b"/").split(b"/")
    if any(component in (b"", b".", b"..") for component in components):
        fail(f"Docker archive has an ambiguous or traversing member: {name!r}")
    if any(any(byte < 0x20 or byte > 0x7E for byte in component) for component in components):
        fail(f"Docker archive has unsupported path bytes: {name!r}")
    canonical = encoded.rstrip(b"/").decode("ascii")
    if canonical in seen:
        fail(f"Docker archive has a duplicate member: {canonical}")
    case_key = canonical.lower()
    if case_key in folded:
        fail(f"Docker archive has a case-colliding member: {canonical}")
    seen.add(canonical)
    folded.add(case_key)


def parse_json(data: bytes | None, label: str) -> object:
    if data is None:
        fail(f"Docker archive has no {label}")
    try:
        return json.loads(data)
    except json.JSONDecodeError as exc:
        fail(f"Docker archive {label} is malformed: {exc}")


def canonical_json(value: object) -> bytes:
    return json.dumps(
        value,
        sort_keys=True,
        separators=(",", ":"),
    ).encode("ascii")


def validate_config(config_json: object, layers: list[str], spec: ImageSpec) -> None:
    if isinstance(spec, CertifiedBuilderSpec):
        if not isinstance(config_json, dict) \
           or config_json.get("architecture") != "amd64" \
           or config_json.get("os") != "linux" \
           or config_json.get("created") != "2023-11-14T22:13:20Z":
            fail(
                f"Docker archive certified {spec.display_name} config platform "
                "or epoch is malformed"
            )
        if config_json.get("config") != spec.runtime_config:
            fail(
                f"Docker archive certified {spec.display_name} runtime config "
                "differs from the reviewed contract"
            )
        rootfs = config_json.get("rootfs")
        diff_ids = rootfs.get("diff_ids") if isinstance(rootfs, dict) else None
        if not isinstance(rootfs, dict) \
           or rootfs.get("type") != "layers" \
           or not isinstance(diff_ids, list) \
           or len(diff_ids) != len(layers) \
           or len(diff_ids) != spec.bootstrap_layer_count + 1 \
           or any(
               not isinstance(value, str) or not IMAGE_ID.fullmatch(value)
               for value in diff_ids
           ):
            fail(
                f"Docker archive certified {spec.display_name} layer "
                "identities differ from the certification contract"
            )
        history = config_json.get("history")
        expected_created = "2023-11-14T22:13:20Z"
        if not isinstance(history, list):
            fail(
                f"Docker archive certified {spec.display_name} history is "
                "not a list"
            )
        if len(history) != spec.history_count:
            fail(
                f"Docker archive certified {spec.display_name} history has "
                f"{len(history)} entries, expected {spec.history_count}"
            )
        malformed_history = [
            str(position)
            for position, item in enumerate(history)
            if not isinstance(item, dict)
        ]
        if malformed_history:
            fail(
                f"Docker archive certified {spec.display_name} history has "
                "non-object entries at positions "
                + ", ".join(malformed_history)
            )
        wrong_created = [
            f"{position}={item.get('created')!r}"
            for position, item in enumerate(
                history[-8:],
                start=len(history) - 8,
            )
            if item.get("created") != expected_created
        ]
        if wrong_created:
            fail(
                f"Docker archive certified {spec.display_name} final history "
                f"epochs differ from {expected_created}: "
                + ", ".join(wrong_created)
            )
        return
    if isinstance(spec, AppleCheckSpec):
        if not isinstance(config_json, dict) \
           or config_json.get("architecture") != "amd64" \
           or config_json.get("os") != "linux" \
           or config_json.get("created") != "2024-09-05T15:39:27Z":
            fail("Docker archive Apple check config platform or epoch is malformed")
        if config_json.get("config") != spec.runtime_config:
            expected = canonical_json(spec.runtime_config).decode("utf-8")
            actual = canonical_json(config_json.get("config")).decode("utf-8")
            fail(
                "Docker archive Apple check runtime config differs from "
                f"the reviewed contract: expected={expected[:4096]}, "
                f"actual={actual[:4096]}"
            )
        rootfs = config_json.get("rootfs")
        if not isinstance(rootfs, dict) or rootfs.get("type") != "layers":
            fail("Docker archive Apple check rootfs metadata is malformed")
        diff_ids = rootfs.get("diff_ids")
        if not isinstance(diff_ids, list) \
           or len(diff_ids) != len(layers) \
           or len(diff_ids) != 8 \
           or any(
               not isinstance(value, str) or not IMAGE_ID.fullmatch(value)
               for value in diff_ids
           ):
            fail(
                "Docker archive Apple check layer identities differ from "
                "the eight-layer contract"
            )
        history = config_json.get("history")
        if not isinstance(history, list):
            fail(
                "Docker archive Apple check history is not a list"
            )
        if len(history) != 47:
            fail(
                "Docker archive Apple check history has "
                f"{len(history)} entries, expected 47"
            )
        malformed_history = [
            str(position)
            for position, item in enumerate(history)
            if not isinstance(item, dict)
        ]
        if malformed_history:
            fail(
                "Docker archive Apple check history has non-object entries "
                "at positions " + ", ".join(malformed_history)
            )
        expected_created = "2024-09-05T15:39:27Z"
        wrong_created = [
            f"{position}={item.get('created')!r}"
            for position, item in enumerate(history[4:], start=4)
            if item.get("created") != expected_created
        ]
        if wrong_created:
            fail(
                "Docker archive Apple check rewritten history epochs differ "
                f"from {expected_created}: " + ", ".join(wrong_created)
            )
        return
    if isinstance(spec, VerifierSpec):
        if not isinstance(config_json, dict) \
           or config_json.get("architecture") != "amd64" \
           or config_json.get("os") != "linux":
            fail("Docker archive devcheck config platform is malformed")
        config = config_json.get("config")
        if not isinstance(config, dict) \
           or config.get("Env") != DEV_CHECK_ENV \
           or config.get("Cmd") != ["bash"] \
           or config.get("User") not in (None, "") \
           or config.get("Labels") != spec.labels:
            fail("Docker archive devcheck runtime config differs from the reviewed contract")
        rootfs = config_json.get("rootfs")
        if not isinstance(rootfs, dict) or rootfs.get("type") != "layers":
            fail("Docker archive devcheck rootfs metadata is malformed")
        diff_ids = rootfs.get("diff_ids")
        if not isinstance(diff_ids, list) or len(diff_ids) != len(layers) \
           or any(not isinstance(value, str) or not IMAGE_ID.fullmatch(value) for value in diff_ids):
            fail("Docker archive devcheck layer identities are malformed")
        return
    labels = config_json.get("config", {}).get("Labels") if isinstance(config_json, dict) else None
    if not isinstance(labels, dict):
        fail("Docker archive image config has no provenance labels")
    for name, expected in spec.labels.items():
        if labels.get(name) != expected:
            fail(f"Docker archive image label {name} mismatch")
    rootfs = config_json.get("rootfs") if isinstance(config_json, dict) else None
    if not isinstance(rootfs, dict) or rootfs.get("type") != "layers":
        fail("Docker archive image config has malformed rootfs metadata")
    diff_ids = rootfs.get("diff_ids")
    if not isinstance(diff_ids, list) or len(diff_ids) != len(layers) or any(
        not isinstance(value, str) or not IMAGE_ID.fullmatch(value) for value in diff_ids
    ):
        fail("Docker archive image config layer identities do not match the manifest layer count")


def descriptor_blob(
    descriptor: object,
    metadata: dict[str, bytes],
    member_sizes: dict[str, int],
    member_hashes: dict[str, str],
    label: str,
    require_metadata: bool = True,
) -> tuple[str, bytes]:
    if not isinstance(descriptor, dict):
        fail(f"Docker archive {label} descriptor is malformed")
    digest_value = descriptor.get("digest")
    size = descriptor.get("size")
    if not isinstance(digest_value, str) or not IMAGE_ID.fullmatch(digest_value) or not isinstance(size, int) or size < 0:
        fail(f"Docker archive {label} descriptor identity is malformed")
    name = "blobs/sha256/" + digest_value.removeprefix("sha256:")
    if member_sizes.get(name) != size or member_hashes.get(name) != digest_value.removeprefix("sha256:"):
        fail(f"Docker archive {label} descriptor does not match its blob")
    value = metadata.get(name)
    if value is None and require_metadata:
        fail(f"Docker archive {label} metadata blob is absent or too large")
    return name, value or b""


def validate_certified_builder_attestation(
    statement: object,
    image_manifest_id: object,
    image_layers: list[object],
    spec: CertifiedBuilderSpec,
    expected_bootstrap_layers: list[dict[str, object]] | None = None,
) -> None:
    def contains_vcs_authority(value: object) -> bool:
        if isinstance(value, dict):
            return any(
                (
                    isinstance(key, str)
                    and (key == "vcs" or key.startswith("vcs:"))
                )
                or contains_vcs_authority(item)
                for key, item in value.items()
            )
        if isinstance(value, list):
            return any(contains_vcs_authority(item) for item in value)
        return False

    expected_digest = str(image_manifest_id).removeprefix("sha256:")
    subject_name = spec.export_name.rsplit(":", 1)[0]
    if not isinstance(statement, dict) \
       or set(statement) != {"_type", "predicateType", "subject", "predicate"} \
       or statement.get("subject") != [
           {
               "name": (
                   f"pkg:docker/{subject_name}@"
                   "authenticated-v1?platform=linux%2Famd64"
               ),
               "digest": {"sha256": expected_digest},
           }
       ]:
        fail(
            f"Docker archive certified {spec.display_name} provenance subject "
            "differs from the image manifest"
        )
    if contains_vcs_authority(statement):
        fail(
            f"Docker archive certified {spec.display_name} provenance contains "
            "undeclared VCS authority"
        )
    predicate = statement.get("predicate")
    if not isinstance(predicate, dict) \
       or set(predicate) != {
           "builder",
           "buildConfig",
           "buildType",
           "invocation",
           "materials",
           "metadata",
       } \
       or predicate.get("builder") != {"id": ""} \
       or predicate.get("buildType") != (
           "https://mobyproject.org/buildkit@v1"
       ) \
       or predicate.get("materials") != [
           {
               "uri": (
                   f"pkg:oci/{spec.bootstrap_context_name}?"
                   f"digest={spec.bootstrap_manifest_id}"
                   "&platform=linux%2Famd64"
               ),
               "digest": {
                   "sha256": spec.bootstrap_manifest_id.removeprefix(
                       "sha256:"
                   )
               },
           }
       ]:
        fail(
            f"Docker archive certified {spec.display_name} provenance does "
            "not bind the exact v0.2 builder and bootstrap material"
        )

    invocation = predicate.get("invocation")
    parameters = (
        invocation.get("parameters")
        if isinstance(invocation, dict)
        else None
    )
    arguments = (
        parameters.get("args")
        if isinstance(parameters, dict)
        else None
    )
    context_key = "context:" + spec.bootstrap_context_name
    context_argument = (
        arguments.get(context_key)
        if isinstance(arguments, dict)
        else None
    )
    context_match = re.fullmatch(
        r"oci-layout://([a-z0-9]{20,64}):latest@"
        + re.escape(spec.bootstrap_manifest_id),
        context_argument or "",
    )
    if context_match is None:
        fail(
            f"Docker archive certified {spec.display_name} provenance has an "
            "unbound bootstrap OCI-layout context: "
            f"{context_argument!r}"
        )
    oci_store = context_match.group(1)
    prefix = spec.argument_prefix
    expected_args = {
        f"build-arg:{prefix}_BOOTSTRAP_IMAGE_ID": (
            spec.bootstrap_image_id
        ),
        f"build-arg:{prefix}_BOOTSTRAP_MANIFEST_ID": (
            spec.bootstrap_manifest_id
        ),
        f"build-arg:{prefix}_DPKG_MANIFEST_SHA256": spec.dpkg_sha256,
        f"build-arg:{prefix}_RECIPE_SHA256": spec.recipe_sha256,
        "build-arg:SOURCE_DATE_EPOCH": str(spec.source_date_epoch),
        context_key: context_argument,
        "force-network-mode": "none",
        "frontend.caps": "moby.buildkit.frontend.contexts+forward",
        "no-cache": "",
    }
    expected_parameters = {
        "frontend": "dockerfile.v0",
        "args": expected_args,
        "locals": [{"name": "context"}, {"name": "dockerfile"}],
    }
    if invocation != {
        "configSource": {"entryPoint": "Dockerfile"},
        "parameters": expected_parameters,
        "environment": {"platform": "linux/amd64"},
    }:
        fail(
            f"Docker archive certified {spec.display_name} provenance does not "
            "bind the reviewed private recipe"
        )

    metadata = predicate.get("metadata")
    buildkit_metadata = (
        metadata.get("https://mobyproject.org/buildkit@v1#metadata")
        if isinstance(metadata, dict)
        else None
    )
    source = (
        buildkit_metadata.get("source")
        if isinstance(buildkit_metadata, dict)
        else None
    )
    infos = source.get("infos") if isinstance(source, dict) else None
    attested_layers = [
        {
            "mediaType": layer.get("mediaType"),
            "digest": layer.get("digest"),
            "size": layer.get("size"),
        }
        if isinstance(layer, dict)
        else None
        for layer in image_layers
    ]
    expected_locations = {
        "step0": {},
        "step1": {
            "locations": [
                {
                    "ranges": [
                        {
                            "start": {"line": line},
                            "end": {"line": line},
                        }
                        for line in spec.source_location_lines
                    ]
                }
            ]
        },
    }
    def metadata_fail(detail: str) -> None:
        fail(
            f"Docker archive certified {spec.display_name} provenance runtime "
            f"metadata differs: {detail}"
        )

    def diagnostic_value(value: object) -> str:
        rendered = canonical_json(value).decode("utf-8")
        if len(rendered) > 4096:
            return rendered[:4096] + "...<truncated>"
        return rendered

    if not isinstance(metadata, dict):
        metadata_fail(f"metadata is {type(metadata).__name__}, not an object")
    expected_metadata_keys = {
        "buildFinishedOn",
        "buildInvocationID",
        "buildStartedOn",
        "completeness",
        "https://mobyproject.org/buildkit@v1#metadata",
        "reproducible",
    }
    if set(metadata) != expected_metadata_keys:
        metadata_fail(
            "top-level keys differ; expected="
            f"{sorted(expected_metadata_keys)!r}, actual={sorted(metadata)!r}"
        )
    invalid_dynamic_fields = [
        name
        for name in (
            "buildFinishedOn",
            "buildInvocationID",
            "buildStartedOn",
        )
        if not isinstance(metadata.get(name), str) or not metadata.get(name)
    ]
    if invalid_dynamic_fields:
        metadata_fail(
            "empty or non-string dynamic fields: "
            f"{invalid_dynamic_fields!r}"
        )
    expected_completeness = {
        "parameters": True,
        "environment": True,
        "materials": False,
    }
    if metadata.get("completeness") != expected_completeness:
        metadata_fail(
            "completeness differs; expected="
            f"{diagnostic_value(expected_completeness)}, actual="
            f"{diagnostic_value(metadata.get('completeness'))}"
        )
    if metadata.get("reproducible") is not False:
        metadata_fail(
            "reproducible differs; expected=false, actual="
            f"{diagnostic_value(metadata.get('reproducible'))}"
        )
    if not isinstance(buildkit_metadata, dict):
        metadata_fail(
            "BuildKit metadata is "
            f"{type(buildkit_metadata).__name__}, not an object"
        )
    if set(buildkit_metadata) != {"layers", "source"}:
        metadata_fail(
            "BuildKit metadata keys differ; expected=['layers', 'source'], "
            f"actual={sorted(buildkit_metadata)!r}"
        )
    layer_map = buildkit_metadata.get("layers")
    step0_layers = (
        layer_map.get("step0:0")
        if isinstance(layer_map, dict)
        else None
    )
    bootstrap_layers = (
        step0_layers[0]
        if isinstance(step0_layers, list) and len(step0_layers) == 1
        else None
    )
    if expected_bootstrap_layers is None:
        if not isinstance(bootstrap_layers, list) \
           or len(bootstrap_layers) != spec.bootstrap_layer_count \
           or any(
               not isinstance(layer, dict)
               or set(layer) != {"digest", "mediaType", "size"}
               or layer.get("mediaType") != (
                   "application/vnd.oci.image.layer.v1.tar"
               )
               or not isinstance(layer.get("digest"), str)
               or not IMAGE_ID.fullmatch(layer["digest"])
               or not isinstance(layer.get("size"), int)
               or layer["size"] <= 0
               for layer in bootstrap_layers or []
           ):
            metadata_fail(
                "bootstrap layer map is not exactly three uncompressed "
                "content-addressed descriptors"
            )
    elif bootstrap_layers != expected_bootstrap_layers:
        metadata_fail(
            "bootstrap layer map differs from the exact pinned material; "
            f"expected={diagnostic_value(expected_bootstrap_layers)}, "
            f"actual={diagnostic_value(bootstrap_layers)}"
        )
    expected_layers = {
        "step0:0": [bootstrap_layers],
        "step1:0": [bootstrap_layers + [attested_layers[-1]]],
    }
    if layer_map != expected_layers:
        metadata_fail(
            "layer map differs; expected="
            f"{diagnostic_value(expected_layers)}, actual="
            f"{diagnostic_value(layer_map)}"
        )
    if not isinstance(source, dict):
        metadata_fail(
            f"source is {type(source).__name__}, not an object"
        )
    if set(source) != {"infos", "locations"}:
        metadata_fail(
            "source keys differ; expected=['infos', 'locations'], "
            f"actual={sorted(source)!r}"
        )
    if source.get("locations") != expected_locations:
        metadata_fail(
            "source locations differ; expected="
            f"{diagnostic_value(expected_locations)}, actual="
            f"{diagnostic_value(source.get('locations'))}"
        )
    if not isinstance(infos, list) or len(infos) != 1:
        metadata_fail(
            "source infos cardinality differs; expected=1, actual="
            f"{len(infos) if isinstance(infos, list) else type(infos).__name__}"
        )

    source_info = infos[0]
    source_digest_mapping = (
        source_info.get("digestMapping")
        if isinstance(source_info, dict)
        else None
    )
    expected_source_llb = [
        {
            "id": "step0",
            "op": {
                "Op": {
                    "source": {
                        "identifier": "local://dockerfile",
                        "attrs": {
                            "local.differ": "none",
                            "local.followpaths": (
                                '["Dockerfile","Dockerfile.dockerignore",'
                                '"dockerfile"]'
                            ),
                            "local.sharedkeyhint": "dockerfile",
                        },
                    }
                },
                "constraints": {},
            },
        },
        {
            "id": "step1",
            "op": {"Op": {}},
            "inputs": ["step0:0"],
        },
    ]
    if not isinstance(source_info, dict) \
       or set(source_info) != {
           "data",
           "digestMapping",
           "filename",
           "language",
           "llbDefinition",
       } \
       or source_info.get("filename") != "Dockerfile" \
       or source_info.get("language") != "Dockerfile" \
       or not isinstance(source_info.get("data"), str) \
       or not isinstance(source_digest_mapping, dict) \
       or len(source_digest_mapping) != 2 \
       or any(
           not isinstance(key, str) or not IMAGE_ID.fullmatch(key)
           for key in source_digest_mapping
       ) \
       or set(source_digest_mapping.values()) != {"step0", "step1"} \
       or source_info.get("llbDefinition") != expected_source_llb:
        fail(
            f"Docker archive certified {spec.display_name} provenance source "
            "record differs"
        )
    try:
        dockerfile = base64.b64decode(source_info["data"], validate=True)
    except (ValueError, TypeError) as exc:
        fail(
            f"Docker archive certified {spec.display_name} Dockerfile is "
            "malformed: "
            f"{exc}"
        )
    if hashlib.sha256(dockerfile).hexdigest() != spec.dockerfile_sha256:
        fail(
            f"Docker archive certified {spec.display_name} Dockerfile differs "
            "from its pin"
        )
    source_runs = dockerfile_run_contract(dockerfile)
    if len(source_runs) != 1 or source_runs[0][0] != "none":
        fail(
            f"Docker archive certified {spec.display_name} Dockerfile must "
            "have "
            "one networkless execution"
        )

    build_config = predicate.get("buildConfig")
    digest_mapping = (
        build_config.get("digestMapping")
        if isinstance(build_config, dict)
        else None
    )
    llb = (
        build_config.get("llbDefinition")
        if isinstance(build_config, dict)
        else None
    )
    if not isinstance(build_config, dict) \
       or set(build_config) != {"digestMapping", "llbDefinition"} \
       or not isinstance(digest_mapping, dict) \
       or len(digest_mapping) != 3 \
       or any(
           not isinstance(key, str) or not IMAGE_ID.fullmatch(key)
           for key in digest_mapping
       ) \
       or set(digest_mapping.values()) != {"step0", "step1", "step2"} \
       or not isinstance(llb, list) \
       or len(llb) != 3:
        fail(
            f"Docker archive certified {spec.display_name} provenance builder "
            "contract differs"
        )
    platform = {"Architecture": "amd64", "OS": "linux"}
    source_wrapper = llb[0].get("op") if isinstance(llb[0], dict) else None
    source_operation = (
        source_wrapper.get("Op")
        if isinstance(source_wrapper, dict)
        else None
    )
    source_descriptor = (
        source_operation.get("source")
        if isinstance(source_operation, dict)
        else None
    )
    source_attributes = (
        source_descriptor.get("attrs")
        if isinstance(source_descriptor, dict)
        else None
    )
    oci_session = (
        source_attributes.get("oci.session")
        if isinstance(source_attributes, dict)
        else None
    )
    if llb[0] != {
        "id": "step0",
        "op": {
            "Op": {
                "source": {
                    "attrs": {
                        "oci.session": oci_session,
                        "oci.store": oci_store,
                    },
                    "identifier": (
                        "oci-layout://docker.io/library/"
                        f"{spec.bootstrap_context_name}@"
                        f"{spec.bootstrap_manifest_id}"
                    ),
                }
            },
            "constraints": {},
            "platform": platform,
        },
    }:
        fail(
            f"Docker archive certified {spec.display_name} provenance "
            "bootstrap "
            "source operation differs"
        )
    if not isinstance(oci_session, str) \
       or re.fullmatch(r"[a-z0-9]{20,64}", oci_session) is None:
        fail(
            f"Docker archive certified {spec.display_name} provenance OCI "
            "session is malformed"
        )
    expected_environment = spec.runtime_environment + [
        f"{prefix}_BOOTSTRAP_IMAGE_ID={spec.bootstrap_image_id}",
        (
            f"{prefix}_BOOTSTRAP_MANIFEST_ID="
            f"{spec.bootstrap_manifest_id}"
        ),
        f"{prefix}_RECIPE_SHA256={spec.recipe_sha256}",
        (
            f"{prefix}_DPKG_MANIFEST_SHA256="
            f"{spec.dpkg_sha256}"
        ),
        f"SOURCE_DATE_EPOCH={spec.source_date_epoch}",
    ]
    if llb[1] != {
        "id": "step1",
        "inputs": ["step0:0"],
        "op": {
            "Op": {
                "exec": {
                    "meta": {
                        "args": ["/bin/sh", "-c", source_runs[0][1]],
                        "cwd": "/",
                        "env": expected_environment,
                        "removeMountStubsRecursive": True,
                        "user": "1000:1000",
                    },
                    "mounts": [{"dest": "/"}],
                    "network": 2,
                }
            },
            "constraints": {},
            "platform": platform,
        },
    } \
       or llb[2] != {
           "id": "step2",
           "inputs": ["step1:0"],
           "op": {"Op": {}},
       }:
        fail(
            f"Docker archive certified {spec.display_name} provenance is not "
            "the exact one-step numeric-nonroot networkless graph"
        )


def validate_verifier_attestation(
    statement: object,
    image_manifest_id: object,
    spec: VerifierSpec,
) -> None:
    def contains_vcs_authority(value: object) -> bool:
        if isinstance(value, dict):
            return any(
                (
                    isinstance(key, str)
                    and (key == "vcs" or key.startswith("vcs:"))
                )
                or contains_vcs_authority(item)
                for key, item in value.items()
            )
        if isinstance(value, list):
            return any(contains_vcs_authority(item) for item in value)
        return False

    def diagnostic_value(value: object) -> str:
        rendered = canonical_json(value).decode("utf-8")
        if len(rendered) > 4096:
            return rendered[:4096] + "...<truncated>"
        return rendered

    expected_digest = str(image_manifest_id).removeprefix("sha256:")
    if not isinstance(statement, dict) \
       or set(statement) != {"_type", "predicateType", "subject", "predicate"} \
       or statement.get("subject") != [{
           "name": (
               "pkg:docker/rd-devcheck@authenticated-v2"
               "?platform=linux%2Famd64"
           ),
           "digest": {"sha256": expected_digest},
       }]:
        fail("Docker archive devcheck provenance subject differs from the image manifest")
    if contains_vcs_authority(statement):
        fail("Docker archive devcheck provenance contains undeclared VCS authority")
    predicate = statement.get("predicate")
    expected_predicate_keys = {
        "builder",
        "buildConfig",
        "buildType",
        "invocation",
        "materials",
        "metadata",
    }
    expected_materials = [
        {
            "uri": (
                "pkg:docker/rust@1.75-slim?digest=sha256:"
                f"{spec.base.rsplit('sha256:', 1)[1]}"
                "&platform=linux%2Famd64"
            ),
            "digest": {"sha256": spec.base.rsplit("sha256:", 1)[1]},
        }
    ]
    if not isinstance(predicate, dict) or (
        set(predicate) != expected_predicate_keys
        or predicate.get("builder") != {"id": ""}
        or predicate.get("buildType")
        != "https://mobyproject.org/buildkit@v1"
        or predicate.get("materials") != expected_materials
    ):
        actual_summary = (
            {
                "keys": sorted(predicate),
                "builder": predicate.get("builder"),
                "buildType": predicate.get("buildType"),
                "materials": predicate.get("materials"),
            }
            if isinstance(predicate, dict)
            else {"type": type(predicate).__name__}
        )
        fail(
            "Docker archive devcheck provenance predicate differs: "
            f"expected keys={sorted(expected_predicate_keys)!r} "
            "builder={'id': ''} "
            "buildType='https://mobyproject.org/buildkit@v1' "
            f"materials={diagnostic_value(expected_materials)}; "
            f"actual={diagnostic_value(actual_summary)}"
        )
    expected_args = {
        "build-arg:BASE_IMAGE_REF": spec.base,
        "build-arg:DEV_CHECK_DEBIAN_SNAPSHOT": spec.debian_snapshot,
        "build-arg:DEV_CHECK_DOCKERFILE_SHA256": spec.dockerfile_sha256,
        "build-arg:DEV_CHECK_DPKG_MANIFEST_SHA256": spec.dpkg_sha256,
        "build-arg:DEV_CHECK_SECURITY_SNAPSHOT": spec.security_snapshot,
        "build-arg:SOURCE_DATE_EPOCH": str(spec.source_date_epoch),
        "no-cache": "",
    }
    expected_parameters = {
        "args": expected_args,
        "frontend": "dockerfile.v0",
        "locals": [{"name": "context"}, {"name": "dockerfile"}],
    }
    if predicate.get("invocation") != {
        "configSource": {"entryPoint": "Dockerfile"},
        "parameters": expected_parameters,
        "environment": {"platform": "linux/amd64"},
    }:
        fail(
            "Docker archive devcheck provenance does not bind the private "
            "recipe inputs: "
            f"{diagnostic_value(predicate.get('invocation'))}"
        )
    build_config = predicate.get("buildConfig")
    digest_mapping = (
        build_config.get("digestMapping")
        if isinstance(build_config, dict)
        else None
    )
    llb = (
        build_config.get("llbDefinition")
        if isinstance(build_config, dict)
        else None
    )
    if not isinstance(build_config, dict) \
       or set(build_config) != {"digestMapping", "llbDefinition"} \
       or not isinstance(digest_mapping, dict) \
       or len(digest_mapping) != 4 \
       or any(
           not isinstance(key, str) or not IMAGE_ID.fullmatch(key)
           for key in digest_mapping
       ) \
       or set(digest_mapping.values()) != {
           "step0",
           "step1",
           "step2",
           "step3",
       } \
       or not isinstance(llb, list) \
       or len(llb) != 4:
        fail(
            "Docker archive devcheck provenance builder contract differs: "
            f"{diagnostic_value(build_config)}"
        )
    metadata = predicate.get("metadata")
    buildkit_metadata = (
        metadata.get("https://mobyproject.org/buildkit@v1#metadata")
        if isinstance(metadata, dict)
        else None
    )
    source = (
        buildkit_metadata.get("source")
        if isinstance(buildkit_metadata, dict)
        else None
    )
    infos = source.get("infos") if isinstance(source, dict) else None
    if not isinstance(metadata, dict) \
       or set(metadata) != {
           "buildFinishedOn",
           "buildInvocationID",
           "buildStartedOn",
           "completeness",
           "https://mobyproject.org/buildkit@v1#metadata",
           "reproducible",
       } \
       or any(
           not isinstance(metadata.get(name), str) or not metadata.get(name)
           for name in (
               "buildFinishedOn",
               "buildInvocationID",
               "buildStartedOn",
           )
       ) \
       or metadata.get("completeness") != {
           "parameters": True,
           "environment": True,
           "materials": False,
       } \
       or metadata.get("reproducible") is not False \
       or not isinstance(buildkit_metadata, dict) \
       or set(buildkit_metadata) != {"layers", "source"} \
       or not isinstance(buildkit_metadata.get("layers"), dict) \
       or not isinstance(source, dict) \
       or set(source) != {"infos", "locations"} \
       or not isinstance(source.get("locations"), dict) \
       or not isinstance(infos, list) \
       or len(infos) != 1:
        fail(
            "Docker archive devcheck provenance metadata differs from the "
            "reviewed statement: "
            f"{diagnostic_value(metadata)}"
        )
    source_info = infos[0]
    source_digest_mapping = (
        source_info.get("digestMapping")
        if isinstance(source_info, dict)
        else None
    )
    expected_source_llb = [
        {
            "id": "step0",
            "op": {
                "Op": {
                    "source": {
                        "identifier": "local://dockerfile",
                        "attrs": {
                            "local.differ": "none",
                            "local.followpaths": (
                                '["Dockerfile","Dockerfile.dockerignore",'
                                '"dockerfile"]'
                            ),
                            "local.sharedkeyhint": "dockerfile",
                        },
                    }
                },
                "constraints": {},
            },
        },
        {
            "id": "step1",
            "op": {"Op": {}},
            "inputs": ["step0:0"],
        },
    ]
    if not isinstance(source_info, dict) \
       or set(source_info) != {
           "data",
           "digestMapping",
           "filename",
           "language",
           "llbDefinition",
       } \
       or source_info.get("filename") != "Dockerfile" \
       or source_info.get("language") != "Dockerfile" \
       or not isinstance(source_info.get("data"), str) \
       or not isinstance(source_digest_mapping, dict) \
       or len(source_digest_mapping) != 2 \
       or any(
           not isinstance(key, str) or not IMAGE_ID.fullmatch(key)
           for key in source_digest_mapping
       ) \
       or set(source_digest_mapping.values()) != {"step0", "step1"} \
       or source_info.get("llbDefinition") != expected_source_llb:
        fail(
            "Docker archive devcheck provenance source record differs: "
            f"{diagnostic_value(source_info)}"
        )
    try:
        dockerfile = base64.b64decode(source_info["data"], validate=True)
    except (ValueError, TypeError) as exc:
        fail(f"Docker archive devcheck provenance Dockerfile is malformed: {exc}")
    if hashlib.sha256(dockerfile).hexdigest() != spec.dockerfile_sha256:
        fail("Docker archive devcheck provenance Dockerfile differs from its pin")
    source_runs = [
        network for network, _ in dockerfile_run_contract(dockerfile)
    ]
    if source_runs != ["default", "none"]:
        fail("Docker archive devcheck Dockerfile RUN network contract differs")
    expected_inputs: list[list[str] | None] = [
        None,
        ["step0:0"],
        ["step1:0"],
        ["step2:0"],
    ]
    expected_kinds = [{"source"}, {"exec"}, {"exec"}, set()]
    exec_networks: list[int | None] = []
    for position, item in enumerate(llb):
        wrapper = item.get("op") if isinstance(item, dict) else None
        operation = wrapper.get("Op") if isinstance(wrapper, dict) else None
        if not isinstance(item, dict) \
           or item.get("id") != f"step{position}" \
           or item.get("inputs") != expected_inputs[position] \
           or not isinstance(operation, dict) \
           or set(operation) != expected_kinds[position]:
            fail(
                "Docker archive devcheck provenance input graph differs at "
                f"step {position}: {diagnostic_value(item)}"
            )
        execution = operation.get("exec") if isinstance(operation, dict) else None
        if isinstance(execution, dict):
            exec_networks.append(execution.get("network"))
    if exec_networks != [None, 2]:
        fail("Docker archive devcheck execution graph network contract differs")


def validate_apple_check_attestation(
    statement: object,
    image_manifest_id: object,
    spec: AppleCheckSpec,
) -> None:
    def contains_vcs_authority(value: object) -> bool:
        if isinstance(value, dict):
            return any(
                (
                    isinstance(key, str)
                    and (key == "vcs" or key.startswith("vcs:"))
                )
                or contains_vcs_authority(item)
                for key, item in value.items()
            )
        if isinstance(value, list):
            return any(contains_vcs_authority(item) for item in value)
        return False

    def diagnostic_value(value: object) -> str:
        rendered = canonical_json(value).decode("utf-8")
        if len(rendered) > 4096:
            return rendered[:4096] + "...<truncated>"
        return rendered

    expected_digest = str(image_manifest_id).removeprefix("sha256:")
    if not isinstance(statement, dict) \
       or set(statement) != {"_type", "predicateType", "subject", "predicate"} \
       or statement.get("subject") != [
           {
               "name": (
                   "pkg:docker/rd-apple-check@authenticated-v1"
                   "?platform=linux%2Famd64"
               ),
               "digest": {"sha256": expected_digest},
           }
       ]:
        fail(
            "Docker archive Apple check provenance subject differs from "
            "the image manifest"
        )
    if contains_vcs_authority(statement):
        fail(
            "Docker archive Apple check provenance contains undeclared "
            "VCS authority"
        )
    predicate = statement.get("predicate")
    expected_predicate_keys = {
        "builder",
        "buildConfig",
        "buildType",
        "invocation",
        "materials",
        "metadata",
    }
    base_digest = spec.base_image_id
    base_manifest_digest = spec.base_manifest_id.removeprefix("sha256:")
    expected_materials = [
        {
            "uri": (
                "pkg:oci/rd-devcheck?"
                f"digest={spec.base_manifest_id}&platform=linux%2Famd64"
            ),
            "digest": {
                "sha256": base_manifest_digest
            },
        }
    ]
    if not isinstance(predicate, dict) \
       or set(predicate) != expected_predicate_keys \
       or predicate.get("builder") != {"id": ""} \
       or predicate.get("buildType") != (
           "https://mobyproject.org/buildkit@v1"
       ) \
       or predicate.get("materials") != expected_materials:
        actual_summary = (
            {
                "keys": sorted(predicate),
                "builder": predicate.get("builder"),
                "buildType": predicate.get("buildType"),
                "materials": predicate.get("materials"),
            }
            if isinstance(predicate, dict)
            else {"type": type(predicate).__name__}
        )
        fail(
            "Docker archive Apple check provenance does not bind the exact "
            "v0.2 builder and devcheck base: "
            f"expected keys={sorted(expected_predicate_keys)!r} "
            "builder={'id': ''} "
            "buildType='https://mobyproject.org/buildkit@v1' "
            f"materials={diagnostic_value(expected_materials)}; "
            f"actual={diagnostic_value(actual_summary)}"
        )
    invocation = predicate.get("invocation")
    parameters = (
        invocation.get("parameters")
        if isinstance(invocation, dict)
        else None
    )
    arguments = (
        parameters.get("args")
        if isinstance(parameters, dict)
        else None
    )
    context_key = "context:" + spec.base
    context_argument = (
        arguments.get(context_key)
        if isinstance(arguments, dict)
        else None
    )
    context_match = re.fullmatch(
        r"oci-layout://([a-z0-9]{20,64}):latest@"
        + re.escape(spec.base_manifest_id),
        context_argument or "",
    )
    if context_match is None:
        fail(
            "Docker archive Apple check provenance has an unbound devcheck "
            f"OCI-layout context: {context_argument!r}"
        )
    expected_args = {
        "build-arg:APPLE_CHECK_DOCKERFILE_SHA256": spec.dockerfile_sha256,
        "build-arg:APPLE_CHECK_DPKG_MANIFEST_SHA256": spec.dpkg_sha256,
        "build-arg:APPLE_TOOLCHAIN_CONTENT_BYTES": (
            str(spec.toolchain_content_bytes)
        ),
        "build-arg:APPLE_TOOLCHAIN_DIRECTORIES": (
            str(spec.toolchain_directories)
        ),
        "build-arg:APPLE_TOOLCHAIN_FILES": str(spec.toolchain_files),
        "build-arg:APPLE_TOOLCHAIN_PROVENANCE_HELPER_SHA256": (
            spec.provenance_helper_sha256
        ),
        "build-arg:APPLE_TOOLCHAIN_RELEASE_HELPER_SHA256": (
            spec.release_helper_sha256
        ),
        "build-arg:APPLE_TOOLCHAIN_TREE_SHA256": (
            spec.toolchain_tree_sha256
        ),
        "build-arg:DEV_CHECK_IMAGE_ID": base_digest,
        "build-arg:DEV_CHECK_IMAGE_MANIFEST_ID": spec.base_manifest_id,
        "build-arg:DEV_CHECK_IMAGE_REF": spec.base,
        "build-arg:SOURCE_DATE_EPOCH": str(spec.source_date_epoch),
        context_key: context_argument,
        "frontend.caps": "moby.buildkit.frontend.contexts+forward",
        "no-cache": "",
    }
    expected_parameters = {
        "args": expected_args,
        "frontend": "dockerfile.v0",
        "locals": [{"name": "context"}, {"name": "dockerfile"}],
    }
    expected_invocation = {
        "configSource": {"entryPoint": "Dockerfile"},
        "parameters": expected_parameters,
        "environment": {"platform": "linux/amd64"},
    }
    if invocation != expected_invocation:
        fail(
            "Docker archive Apple check provenance does not bind the "
            "reviewed private recipe: expected="
            f"{diagnostic_value(expected_invocation)}, actual="
            f"{diagnostic_value(invocation)}"
        )
    build_config = predicate.get("buildConfig")
    digest_mapping = (
        build_config.get("digestMapping")
        if isinstance(build_config, dict)
        else None
    )
    llb = (
        build_config.get("llbDefinition")
        if isinstance(build_config, dict)
        else None
    )
    if not isinstance(build_config, dict) \
       or set(build_config) != {"digestMapping", "llbDefinition"} \
       or not isinstance(digest_mapping, dict) \
       or len(digest_mapping) != 9 \
       or any(
           not isinstance(key, str) or not IMAGE_ID.fullmatch(key)
           for key in digest_mapping
       ) \
       or set(digest_mapping.values()) != {
           f"step{position}" for position in range(9)
       } \
       or not isinstance(llb, list) \
       or len(llb) != 9:
        fail(
            "Docker archive Apple check provenance builder contract differs: "
            f"{diagnostic_value(build_config)}"
        )

    expected_inputs: list[list[str] | None] = [
        None,
        None,
        ["step0:0", "step1:0"],
        ["step2:0", "step1:0"],
        ["step3:0"],
        ["step4:0"],
        ["step3:0", "step5:0"],
        ["step6:0"],
        ["step7:0"],
    ]
    expected_kinds = [
        {"source"},
        {"source"},
        {"file"},
        {"file"},
        {"exec"},
        {"exec"},
        {"file"},
        {"exec"},
        set(),
    ]
    platform = {"Architecture": "amd64", "OS": "linux"}
    operations: list[dict[str, object]] = []
    for position, item in enumerate(llb):
        expected_item_keys = (
            {"id", "op"}
            if position in (0, 1)
            else {"id", "inputs", "op"}
        )
        op_wrapper = item.get("op") if isinstance(item, dict) else None
        operation = (
            op_wrapper.get("Op") if isinstance(op_wrapper, dict) else None
        )
        if position == 8:
            expected_wrapper_keys = {"Op"}
        elif position in (1, 2, 3, 6):
            expected_wrapper_keys = {"Op", "constraints"}
        else:
            expected_wrapper_keys = {"Op", "constraints", "platform"}
        if not isinstance(item, dict) \
           or set(item) != expected_item_keys \
           or item.get("id") != f"step{position}" \
           or item.get("inputs") != expected_inputs[position] \
           or not isinstance(op_wrapper, dict) \
           or set(op_wrapper) != expected_wrapper_keys \
           or op_wrapper.get("constraints") not in (None, {}) \
           or (
               position not in (1, 2, 3, 6, 8)
               and op_wrapper.get("platform") != platform
           ) \
           or not isinstance(operation, dict) \
           or set(operation) != expected_kinds[position]:
            fail(
                "Docker archive Apple check provenance input graph differs at "
                f"step {position}: {diagnostic_value(item)}"
            )
        operations.append(operation)
    base_source = operations[0].get("source")
    base_source_attributes = (
        base_source.get("attrs")
        if isinstance(base_source, dict)
        else None
    )
    oci_session = (
        base_source_attributes.get("oci.session")
        if isinstance(base_source_attributes, dict)
        else None
    )
    expected_base_source = {
        "attrs": {
            "oci.session": oci_session,
            "oci.store": context_match.group(1),
        },
        "identifier": (
            "oci-layout://docker.io/library/"
            f"rd-devcheck@{spec.base_manifest_id}"
        ),
    }
    expected_context_source = {
        "attrs": {
            "local.followpaths": (
                '["apple-toolchain-provenance.py",'
                '"apple-toolchain-release.py"]'
            ),
            "local.sharedkeyhint": "context",
        },
        "identifier": "local://context",
    }
    if base_source != expected_base_source \
       or not isinstance(oci_session, str) \
       or re.fullmatch(r"[a-z0-9]{20,64}", oci_session) is None \
       or operations[1].get("source") != expected_context_source:
        fail(
            "Docker archive Apple check provenance source operations differ: "
            f"expected base={diagnostic_value(expected_base_source)} "
            f"context={diagnostic_value(expected_context_source)}, actual "
            f"base={diagnostic_value(base_source)} context="
            f"{diagnostic_value(operations[1].get('source'))}"
        )

    copy_owner = {
        "group": {"User": {"byId": 1000}},
        "user": {"User": {"byId": 1000}},
    }

    def expected_copy(source: str, destination: str, mode: int) -> object:
        return {
            "actions": [
                {
                    "Action": {
                        "copy": {
                            "allowEmptyWildcard": True,
                            "allowWildcard": True,
                            "createDestPath": True,
                            "dest": destination,
                            "dirCopyContents": True,
                            "followSymlink": True,
                            "mode": mode,
                            "owner": copy_owner,
                            "src": source,
                            "timestamp": -1,
                        }
                    },
                    "input": 0,
                    "output": 0,
                    "secondaryInput": 1,
                }
            ]
        }

    if operations[2].get("file") != expected_copy(
        "/apple-toolchain-release.py",
        "/usr/local/libexec/apple-toolchain-release.py",
        0o555,
    ) \
       or operations[3].get("file") != expected_copy(
           "/apple-toolchain-provenance.py",
           "/usr/local/libexec/apple-toolchain-provenance.py",
           0o555,
       ) \
       or operations[6].get("file") != expected_copy(
           APPLE_TOOLCHAIN_ROOT,
           APPLE_TOOLCHAIN_ROOT,
           -1,
       ):
        fail(
            "Docker archive Apple check provenance stage-copy graph differs"
        )

    metadata = predicate.get("metadata")
    buildkit_metadata = (
        metadata.get("https://mobyproject.org/buildkit@v1#metadata")
        if isinstance(metadata, dict)
        else None
    )
    source = (
        buildkit_metadata.get("source")
        if isinstance(buildkit_metadata, dict)
        else None
    )
    infos = source.get("infos") if isinstance(source, dict) else None
    if not isinstance(metadata, dict) \
       or set(metadata) != {
           "buildFinishedOn",
           "buildInvocationID",
           "buildStartedOn",
           "completeness",
           "https://mobyproject.org/buildkit@v1#metadata",
           "reproducible",
       } \
       or any(
           not isinstance(metadata.get(name), str) or not metadata.get(name)
           for name in (
               "buildFinishedOn",
               "buildInvocationID",
               "buildStartedOn",
           )
       ) \
       or metadata.get("completeness") != {
           "parameters": True,
           "environment": True,
           "materials": False,
       } \
       or metadata.get("reproducible") is not False \
       or not isinstance(buildkit_metadata, dict) \
       or set(buildkit_metadata) != {"layers", "source"} \
       or not isinstance(buildkit_metadata.get("layers"), dict) \
       or set(buildkit_metadata["layers"]) != {
           "step0:0",
           "step2:0",
           "step3:0",
           "step6:0",
           "step7:0",
       } \
       or not isinstance(source, dict) \
       or set(source) != {"infos", "locations"} \
       or not isinstance(source.get("locations"), dict) \
       or set(source["locations"]) != {
           f"step{position}" for position in range(8)
       } \
       or not isinstance(infos, list) \
       or len(infos) != 1:
        fail(
            "Docker archive Apple check provenance run metadata differs: "
            f"{diagnostic_value(metadata)}"
        )
    source_info = infos[0]
    source_digest_mapping = (
        source_info.get("digestMapping")
        if isinstance(source_info, dict)
        else None
    )
    if not isinstance(source_info, dict) \
       or set(source_info) != {
           "data",
           "digestMapping",
           "filename",
           "language",
           "llbDefinition",
       } \
       or source_info.get("filename") != "Dockerfile" \
       or source_info.get("language") != "Dockerfile" \
       or not isinstance(source_info.get("data"), str) \
       or not isinstance(source_digest_mapping, dict) \
       or len(source_digest_mapping) != 2 \
       or any(
           not isinstance(key, str) or not IMAGE_ID.fullmatch(key)
           for key in source_digest_mapping
       ) \
       or set(source_digest_mapping.values()) != {"step0", "step1"} \
       or source_info.get("llbDefinition") != [
           {
               "id": "step0",
               "op": {
                   "Op": {
                       "source": {
                           "identifier": "local://dockerfile",
                           "attrs": {
                               "local.differ": "none",
                               "local.followpaths": (
                                   '["Dockerfile","Dockerfile.dockerignore",'
                                   '"dockerfile"]'
                               ),
                               "local.sharedkeyhint": "dockerfile",
                           },
                       }
                   },
                   "constraints": {},
               },
           },
           {
               "id": "step1",
               "op": {"Op": {}},
               "inputs": ["step0:0"],
           },
       ]:
        fail(
            "Docker archive Apple check provenance does not prove the "
            "three-file private source graph"
        )
    try:
        dockerfile = base64.b64decode(source_info["data"], validate=True)
    except (ValueError, TypeError) as exc:
        fail(
            "Docker archive Apple check provenance Dockerfile is malformed: "
            f"{exc}"
        )
    if hashlib.sha256(dockerfile).hexdigest() != spec.dockerfile_sha256:
        fail(
            "Docker archive Apple check provenance Dockerfile differs "
            "from its pin"
        )
    source_runs = [
        (network, command.lstrip())
        for network, command in dockerfile_run_contract(dockerfile)
    ]
    if [network for network, _ in source_runs] != [
        "default",
        "none",
        "none",
    ]:
        fail("Docker archive Apple check Dockerfile RUN network contract differs")

    common_environment = [
        (
            "PATH=/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:"
            "/usr/sbin:/usr/bin:/sbin:/bin"
        ),
        "RUST_VERSION=1.75.0",
        "SODIUM_USE_PKG_CONFIG=1",
        f"DEV_CHECK_IMAGE_REF={spec.base}",
        f"DEV_CHECK_IMAGE_ID={base_digest}",
        f"DEV_CHECK_IMAGE_MANIFEST_ID={spec.base_manifest_id}",
        f"SOURCE_DATE_EPOCH={spec.source_date_epoch}",
        f"APPLE_CHECK_DOCKERFILE_SHA256={spec.dockerfile_sha256}",
        f"APPLE_CHECK_DPKG_MANIFEST_SHA256={spec.dpkg_sha256}",
        (
            "APPLE_TOOLCHAIN_RELEASE_HELPER_SHA256="
            f"{spec.release_helper_sha256}"
        ),
        (
            "APPLE_TOOLCHAIN_PROVENANCE_HELPER_SHA256="
            f"{spec.provenance_helper_sha256}"
        ),
        f"RUST_RELEASE_VERSION={spec.rust_version}",
        f"RUST_RELEASE_DATE={spec.release_date}",
        f"RUST_RELEASE_SIGNING_FINGERPRINT={spec.signing_fingerprint}",
        (
            "RUST_RELEASE_PUBLIC_KEY_SHA256="
            f"{spec.release_public_key_sha256}"
        ),
        f"RUST_RELEASE_MANIFEST_SHA256={spec.release_manifest_sha256}",
        (
            "RUST_RELEASE_MANIFEST_SIGNATURE_SHA256="
            f"{spec.release_manifest_signature_sha256}"
        ),
        f"RUSTC_HOST_SHA256={spec.rustc_host_sha256}",
        f"CARGO_HOST_SHA256={spec.cargo_host_sha256}",
        f"RUST_STD_HOST_SHA256={spec.rust_std_host_sha256}",
        (
            "RUST_STD_AARCH64_DARWIN_SHA256="
            f"{spec.rust_std_aarch64_darwin_sha256}"
        ),
        (
            "RUST_STD_X86_64_DARWIN_SHA256="
            f"{spec.rust_std_x86_64_darwin_sha256}"
        ),
        (
            "RUST_STD_AARCH64_IOS_SHA256="
            f"{spec.rust_std_aarch64_ios_sha256}"
        ),
        f"APPLE_TOOLCHAIN_TREE_SHA256={spec.toolchain_tree_sha256}",
        f"APPLE_TOOLCHAIN_FILES={spec.toolchain_files}",
        f"APPLE_TOOLCHAIN_DIRECTORIES={spec.toolchain_directories}",
        f"APPLE_TOOLCHAIN_CONTENT_BYTES={spec.toolchain_content_bytes}",
    ]
    builder_environment = common_environment + [
        "APPLE_BUILD_ROOT=/var/tmp/rustdesk-apple-toolchain-build",
        f"APPLE_TOOLCHAIN={APPLE_TOOLCHAIN_ROOT}",
        "HOME=/var/tmp/rustdesk-apple-toolchain-build/home",
        "RUSTUP_HOME=/usr/local/rustup",
        "CARGO_HOME=/usr/local/cargo",
    ]
    runtime_environment = common_environment[2:] + [
        "RUSTUP_HOME=/usr/local/rustup",
        "CARGO_HOME=/usr/local/cargo",
        "RUST_VERSION=1.81.0",
        "HOME=/tmp",
        APPLE_CHECK_ENV[0],
    ]
    for position, command, environment, network in (
        (4, source_runs[0][1], builder_environment, None),
        (5, source_runs[1][1], builder_environment, 2),
        (7, source_runs[2][1], runtime_environment, 2),
    ):
        expected_execution: dict[str, object] = {
            "meta": {
                "args": [
                    "/bin/bash",
                    "--noprofile",
                    "--norc",
                    "-euo",
                    "pipefail",
                    "-c",
                    command,
                ],
                "cwd": "/",
                "env": environment,
                "removeMountStubsRecursive": True,
                "user": "1000:1000",
            },
            "mounts": [{"dest": "/"}],
        }
        if network is not None:
            expected_execution["network"] = network
        if operations[position].get("exec") != expected_execution:
            fail(
                "Docker archive Apple check execution graph is not the "
                "exact one-networked/two-networkless nonroot contract"
            )


def validate_modern_archive(
    item: dict[str, object],
    files: set[str],
    directories: set[str],
    metadata: dict[str, bytes],
    member_sizes: dict[str, int],
    member_hashes: dict[str, str],
    spec: ImageSpec,
    *,
    private_archive: bool,
    allow_unreferenced_blobs: bool = False,
    expected_bootstrap_layers: list[dict[str, object]] | None = None,
) -> ArchiveIdentity:
    validate_apple_check_identity_contract(spec)
    if "repositories" in files:
        fail("content-addressed Docker archive must not contain legacy repositories metadata")
    layout = parse_json(metadata.get("oci-layout"), "oci-layout")
    if layout != {"imageLayoutVersion": "1.0.0"}:
        fail("Docker archive OCI layout version is unsupported")
    root_index = parse_json(metadata.get("index.json"), "index.json")
    expected_digest = spec.image_id
    if not isinstance(root_index, dict) or root_index.get("schemaVersion") != 2 \
       or root_index.get("mediaType") != "application/vnd.oci.image.index.v1+json":
        fail("Docker archive root OCI index is malformed")
    root_descriptors = root_index.get("manifests")
    if not isinstance(root_descriptors, list) or len(root_descriptors) != 1:
        fail("Docker archive root OCI index must name exactly one captured image")
    root_descriptor = root_descriptors[0]
    raw_bootstrap_index = (
        private_archive
        and isinstance(spec, Spec)
        and allow_unreferenced_blobs
    )
    direct_bootstrap_manifest = (
        private_archive
        and isinstance(spec, Spec)
        and not raw_bootstrap_index
    )
    if private_archive:
        expected_annotations = (
            None if isinstance(spec, Spec) else spec.root_annotations
        )
    else:
        repository_name = spec.capture_tag.rsplit(":", 1)[0]
        expected_name = (
            f"docker.io/{spec.capture_tag}"
            if "/" in repository_name
            else f"docker.io/library/{spec.capture_tag}"
        )
        expected_annotations = {
            "io.containerd.image.name": expected_name,
            "org.opencontainers.image.ref.name": spec.capture_tag.rsplit(":", 1)[1],
        }
    expected_root_keys = {"digest", "mediaType", "size"}
    if expected_annotations is not None:
        expected_root_keys.add("annotations")
    expected_root_media_type = (
        "application/vnd.oci.image.manifest.v1+json"
        if direct_bootstrap_manifest
        else "application/vnd.oci.image.index.v1+json"
    )
    if not isinstance(root_descriptor, dict) \
       or set(root_descriptor) != expected_root_keys \
       or root_descriptor.get("mediaType") != expected_root_media_type \
       or (
           not direct_bootstrap_manifest
           and root_descriptor.get("digest") != expected_digest
       ) \
       or root_descriptor.get("annotations") != expected_annotations:
        fail(
            "Docker archive root OCI descriptor does not bind the expected "
            "image identity: "
            f"expected keys={sorted(expected_root_keys)!r} "
            f"mediaType={expected_root_media_type!r} "
            f"digest={expected_digest!r} annotations={expected_annotations!r}; "
            f"actual={root_descriptor!r}"
        )
    if direct_bootstrap_manifest:
        expected_index_name = None
        descriptors = [root_descriptor]
        image_descriptors = descriptors
    else:
        expected_index_name, image_index_bytes = descriptor_blob(
            root_descriptor, metadata, member_sizes, member_hashes, "image index"
        )
        image_index = parse_json(image_index_bytes, "image index blob")
        if not isinstance(image_index, dict) or image_index.get("schemaVersion") != 2 \
           or image_index.get("mediaType") != "application/vnd.oci.image.index.v1+json":
            fail("Docker archive image index blob is malformed")
        descriptors = image_index.get("manifests")
        if not isinstance(descriptors, list) or not descriptors:
            fail("Docker archive image index has no manifests")
        image_descriptors = [
            descriptor for descriptor in descriptors
            if isinstance(descriptor, dict) and descriptor.get("platform") == {"architecture": "amd64", "os": "linux"}
        ]
    if len(image_descriptors) != 1:
        fail("Docker archive must contain exactly one linux/amd64 image manifest")
    image_descriptor = image_descriptors[0]
    if image_descriptor.get("mediaType") != "application/vnd.oci.image.manifest.v1+json":
        fail("Docker archive image manifest media type is unsupported")
    if isinstance(spec, CertifiedBuilderSpec) \
       or (isinstance(spec, AppleCheckSpec) and spec.manifest_id is not None) \
       or (isinstance(spec, VerifierSpec) and spec.manifest_id is not None) \
       or (isinstance(spec, Spec) and spec.manifest_id is not None):
        if spec.manifest_id is None:
            fail(f"Docker archive {spec.role} manifest pin is absent")
        if image_descriptor.get("digest") != spec.manifest_id:
            fail(f"Docker archive {spec.role} image manifest differs from its pin")
    image_manifest_name, image_manifest_bytes = descriptor_blob(
        image_descriptor, metadata, member_sizes, member_hashes, "image manifest"
    )
    image_manifest = parse_json(image_manifest_bytes, "image manifest blob")
    if not isinstance(image_manifest, dict) or image_manifest.get("schemaVersion") != 2 \
       or image_manifest.get("mediaType") != "application/vnd.oci.image.manifest.v1+json":
        fail("Docker archive image manifest blob is malformed")
    config_descriptor = image_manifest.get("config")
    config_name, config_bytes = descriptor_blob(
        config_descriptor, metadata, member_sizes, member_hashes, "image config"
    )
    config_json = parse_json(config_bytes, "image config blob")
    if not isinstance(config_descriptor, dict) \
       or config_descriptor.get("mediaType") != "application/vnd.oci.image.config.v1+json":
        fail("Docker archive image config media type is unsupported")
    if direct_bootstrap_manifest \
       and config_descriptor.get("digest") != spec.image_id:
        fail("Docker archive bootstrap image config differs from its immutable image ID")
    if isinstance(spec, CertifiedBuilderSpec) \
       or (isinstance(spec, AppleCheckSpec) and spec.config_id is not None) \
       or (isinstance(spec, VerifierSpec) and spec.config_id is not None) \
       or (isinstance(spec, Spec) and spec.config_id is not None):
        if spec.config_id is None:
            fail(f"Docker archive {spec.role} config pin is absent")
        if config_descriptor.get("digest") != spec.config_id:
            fail(f"Docker archive {spec.role} image config differs from its pin")
    layer_descriptors = image_manifest.get("layers")
    if not isinstance(layer_descriptors, list) or not layer_descriptors:
        fail("Docker archive image manifest has no layers")
    actual_layers: list[str] = []
    expected_blobs = {image_manifest_name, config_name}
    if expected_index_name is not None:
        expected_blobs.add(expected_index_name)
    expected_layer_media_type = (
        "application/vnd.oci.image.layer.v1.tar"
        if direct_bootstrap_manifest
        else "application/vnd.oci.image.layer.v1.tar+gzip"
    )
    for position, descriptor in enumerate(layer_descriptors):
        if not isinstance(descriptor, dict) \
           or descriptor.get("mediaType") != expected_layer_media_type:
            fail("Docker archive image layer media type is unsupported")
        if direct_bootstrap_manifest \
           and set(descriptor) != {"digest", "mediaType", "size"}:
            fail("Docker archive bootstrap image layer descriptor is malformed")
        if isinstance(spec, AppleCheckSpec):
            expected_annotations = {
                "buildkit/rewritten-timestamp": str(spec.source_date_epoch)
            }
            expected_keys = {"annotations", "digest", "mediaType", "size"}
            if set(descriptor) != expected_keys \
               or descriptor.get("annotations") != expected_annotations:
                fail(
                    "Docker archive Apple check layer timestamp-rewrite "
                    f"annotations differ at layer {position}: expected "
                    f"keys={sorted(expected_keys)!r} annotations="
                    f"{expected_annotations!r}, got keys="
                    f"{sorted(descriptor)!r} annotations="
                    f"{descriptor.get('annotations')!r}"
                )
        elif isinstance(spec, CertifiedBuilderSpec):
            expected_annotations = {
                "buildkit/rewritten-timestamp": str(spec.source_date_epoch)
            }
            expected_keys = {
                "annotations",
                "digest",
                "mediaType",
                "size",
            }
            if set(descriptor) != expected_keys \
               or descriptor.get("annotations") != expected_annotations:
                fail(
                    f"Docker archive certified {spec.display_name} layer "
                    f"timestamp-rewrite annotations differ at layer "
                    f"{position}: expected keys={sorted(expected_keys)!r} "
                    f"annotations={expected_annotations!r}, got keys="
                    f"{sorted(descriptor)!r} annotations="
                    f"{descriptor.get('annotations')!r}"
                )
        name, _ = descriptor_blob(
            descriptor,
            metadata,
            member_sizes,
            member_hashes,
            f"image layer {position}",
            require_metadata=False,
        )
        actual_layers.append(name)
        expected_blobs.add(name)
    if direct_bootstrap_manifest:
        rootfs = (
            config_json.get("rootfs")
            if isinstance(config_json, dict)
            else None
        )
        diff_ids = rootfs.get("diff_ids") if isinstance(rootfs, dict) else None
        if diff_ids != [descriptor["digest"] for descriptor in layer_descriptors]:
            fail("Docker archive bootstrap layer digests differ from config diff IDs")
    if item.get("Config") != config_name or item.get("Layers") != actual_layers:
        fail("Docker archive compatibility manifest disagrees with the OCI image manifest")
    validate_config(config_json, actual_layers, spec)

    actual_digest = image_descriptor.get("digest")
    attestations = [descriptor for descriptor in descriptors if descriptor is not image_descriptor]
    if len(attestations) > 1:
        fail("Docker archive has more than one provenance attestation manifest")
    for attestation in attestations:
        if not isinstance(attestation, dict) or attestation.get("mediaType") != "application/vnd.oci.image.manifest.v1+json" \
           or attestation.get("platform") != {"architecture": "unknown", "os": "unknown"} \
           or attestation.get("annotations") != {
               "vnd.docker.reference.digest": actual_digest,
               "vnd.docker.reference.type": "attestation-manifest",
           }:
            fail("Docker archive has an undeclared non-image manifest")
        attestation_name, attestation_bytes = descriptor_blob(
            attestation, metadata, member_sizes, member_hashes, "attestation manifest"
        )
        expected_blobs.add(attestation_name)
        attestation_manifest = parse_json(attestation_bytes, "attestation manifest blob")
        if not isinstance(attestation_manifest, dict) or attestation_manifest.get("schemaVersion") != 2 \
           or attestation_manifest.get("mediaType") != "application/vnd.oci.image.manifest.v1+json":
            fail("Docker archive attestation manifest blob is malformed")
        attestation_config_name, attestation_config = descriptor_blob(
            attestation_manifest.get("config"), metadata, member_sizes, member_hashes, "attestation config"
        )
        attestation_config_descriptor = attestation_manifest.get("config")
        if not isinstance(attestation_config_descriptor, dict) \
           or attestation_config_descriptor.get("mediaType") != "application/vnd.oci.image.config.v1+json":
            fail("Docker archive attestation config media type is unsupported")
        expected_blobs.add(attestation_config_name)
        attestation_config_json = parse_json(attestation_config, "attestation config blob")
        attestation_layers = attestation_manifest.get("layers")
        if not isinstance(attestation_config_json, dict) or attestation_config_json.get("architecture") != "unknown" \
           or attestation_config_json.get("os") != "unknown" \
           or not isinstance(attestation_layers, list) or len(attestation_layers) != 1:
            fail("Docker archive attestation config or layer set is malformed")
        attestation_rootfs = attestation_config_json.get("rootfs")
        if not isinstance(attestation_rootfs, dict) or attestation_rootfs.get("type") != "layers" \
           or not isinstance(attestation_rootfs.get("diff_ids"), list) \
           or len(attestation_rootfs["diff_ids"]) != 1 \
           or not isinstance(attestation_rootfs["diff_ids"][0], str) \
           or not IMAGE_ID.fullmatch(attestation_rootfs["diff_ids"][0]):
            fail("Docker archive attestation rootfs metadata is malformed")
        attestation_layer_name, statement_bytes = descriptor_blob(
            attestation_layers[0], metadata, member_sizes, member_hashes, "attestation statement"
        )
        attestation_layer = attestation_layers[0]
        predicate_type = (
            "https://slsa.dev/provenance/v0.2"
            if isinstance(
                spec,
                (
                    CertifiedBuilderSpec,
                    VerifierSpec,
                    AppleCheckSpec,
                ),
            )
            or raw_bootstrap_index
            else "https://slsa.dev/provenance/v1"
        )
        statement_type = (
            "https://in-toto.io/Statement/v0.1"
            if isinstance(
                spec,
                (
                    CertifiedBuilderSpec,
                    VerifierSpec,
                    AppleCheckSpec,
                ),
            )
            or raw_bootstrap_index
            else "https://in-toto.io/Statement/v1"
        )
        if not isinstance(attestation_layer, dict) \
           or attestation_layer.get("mediaType") != "application/vnd.in-toto+json" \
           or attestation_layer.get("annotations") != {
               "in-toto.io/predicate-type": predicate_type
           }:
            fail(
                "Docker archive attestation statement descriptor differs: "
                "expected mediaType='application/vnd.in-toto+json' "
                f"annotations={{'in-toto.io/predicate-type': "
                f"{predicate_type!r}}}, got mediaType="
                f"{attestation_layer.get('mediaType')!r} annotations="
                f"{attestation_layer.get('annotations')!r}"
                if isinstance(attestation_layer, dict)
                else "Docker archive attestation statement is not an object"
            )
        expected_blobs.add(attestation_layer_name)
        statement = parse_json(statement_bytes, "attestation statement blob")
        subjects = statement.get("subject") if isinstance(statement, dict) else None
        if not isinstance(statement, dict) or statement.get("_type") != statement_type \
           or statement.get("predicateType") != predicate_type \
           or not isinstance(subjects, list) \
           or not any(isinstance(subject, dict) and subject.get("digest") == {"sha256": str(actual_digest).removeprefix("sha256:")} for subject in subjects):
            fail(
                "Docker archive provenance attestation does not name the "
                f"image manifest: expected type={statement_type!r} "
                f"predicateType={predicate_type!r} digest="
                f"{str(actual_digest).removeprefix('sha256:')!r}, got "
                f"type={statement.get('_type')!r} predicateType="
                f"{statement.get('predicateType')!r} subjects={subjects!r}"
                if isinstance(statement, dict)
                else "Docker archive provenance statement is not an object"
            )
        if isinstance(spec, CertifiedBuilderSpec):
            validate_certified_builder_attestation(
                statement,
                actual_digest,
                layer_descriptors,
                spec,
                expected_bootstrap_layers,
            )
        elif isinstance(spec, VerifierSpec):
            validate_verifier_attestation(statement, actual_digest, spec)
        elif isinstance(spec, AppleCheckSpec):
            validate_apple_check_attestation(statement, actual_digest, spec)
    if isinstance(
        spec,
        (
            CertifiedBuilderSpec,
            VerifierSpec,
            AppleCheckSpec,
        ),
    ) and len(attestations) != 1:
        fail(f"Docker archive {spec.role} image must contain exactly one provenance attestation")
    if raw_bootstrap_index and len(attestations) != 1:
        fail(
            "raw bootstrap acquisition index must contain exactly one "
            "provenance attestation"
        )
    blob_files = {name for name in files if name.startswith("blobs/sha256/")}
    if not expected_blobs.issubset(blob_files) \
       or (
           not allow_unreferenced_blobs
           and blob_files != expected_blobs
       ):
        fail("Docker archive contains an absent, duplicate, or unreferenced OCI blob")
    if allow_unreferenced_blobs and any(
        member_hashes.get(name) != name.rsplit("/", 1)[1]
        for name in blob_files - expected_blobs
    ):
        fail("Docker archive discard-only blob does not match its content address")
    if files != blob_files | {"index.json", "manifest.json", "oci-layout"}:
        fail("Docker archive contains an unreferenced non-blob file")
    if not directories.issubset({"blobs", "blobs/sha256"}):
        fail("Docker archive contains an unreferenced directory")
    manifest_id = image_descriptor.get("digest")
    config_id = config_descriptor.get("digest")
    if not isinstance(manifest_id, str) or not IMAGE_ID.fullmatch(manifest_id) \
       or not isinstance(config_id, str) or not IMAGE_ID.fullmatch(config_id):
        fail("Docker archive runtime identity is malformed")
    return ArchiveIdentity(
        image_id=spec.image_id,
        manifest_id=manifest_id,
        config_id=config_id,
    )


def validate_legacy_archive(
    item: dict[str, object],
    files: set[str],
    directories: set[str],
    metadata: dict[str, bytes],
    member_hashes: dict[str, str],
    spec: ImageSpec,
) -> None:
    if requires_private_archive(spec):
        fail(f"{spec.role} recovery requires the content-addressed OCI archive layout")
    expected_config = spec.image_id.removeprefix("sha256:") + ".json"
    layers = item.get("Layers")
    if item.get("Config") != expected_config or expected_config not in files:
        fail(f"Docker archive config does not identify {spec.image_id}")
    if not isinstance(layers, list) or not layers or len(layers) != len(set(layers)) \
       or any(not isinstance(layer, str) or layer not in files for layer in layers):
        fail("Docker archive layer list is absent, duplicated, or references an absent file")
    layer_directories: set[str] = set()
    expected_files = {"manifest.json", "repositories", expected_config}
    for layer in layers:
        match = re.fullmatch(r"([0-9a-f]{64})/layer[.]tar", layer)
        if match is None:
            fail("legacy Docker archive has a non-canonical layer path")
        layer_directory = match.group(1)
        layer_directories.add(layer_directory)
        expected_files.update({layer, f"{layer_directory}/VERSION", f"{layer_directory}/json"})
    if files != expected_files or not directories.issubset(layer_directories):
        fail("legacy Docker archive contains an absent or unreferenced file/directory")
    repository, tag = spec.capture_tag.rsplit(":", 1)
    top_layer = layers[-1].split("/", 1)[0]
    repositories = parse_json(metadata.get("repositories"), "repositories metadata")
    if repositories != {repository: {tag: top_layer}}:
        fail("Docker archive repositories metadata creates an undeclared tag or wrong top layer")
    if member_hashes.get(expected_config) != spec.image_id.removeprefix("sha256:"):
        fail("Docker archive config bytes do not equal the expected immutable image ID")
    validate_config(parse_json(metadata.get(expected_config), "image config"), layers, spec)


def scan_archive_stream(
    stream: BinaryIO,
    spec: ImageSpec,
    *,
    require_private: bool = False,
    allow_unreferenced_blobs: bool = False,
) -> ArchiveScan:
    seen: set[str] = set()
    folded: set[str] = set()
    files: set[str] = set()
    directories: set[str] = set()
    metadata: dict[str, bytes] = {}
    member_sizes: dict[str, int] = {}
    member_hashes: dict[str, str] = {}
    metadata_bytes = 0
    try:
        archive = tarfile.open(fileobj=stream, mode="r|gz")
        with archive:
            for member in archive:
                validate_archive_name(member.name, seen, folded)
                canonical = member.name.rstrip("/")
                if member.isdir():
                    directories.add(canonical)
                    continue
                if not member.isfile():
                    fail(f"Docker archive member is not a regular file/directory: {member.name}")
                files.add(canonical)
                member_sizes[canonical] = member.size
                extracted = archive.extractfile(member)
                if extracted is None:
                    fail(f"cannot read Docker archive member: {member.name}")
                content_hash = hashlib.sha256()
                keep = member.size <= 16 * 1024 * 1024 and (
                    canonical in {"manifest.json", "repositories", "index.json", "oci-layout"}
                    or canonical.endswith(".json")
                    or canonical.startswith("blobs/sha256/")
                )
                value = bytearray() if keep else None
                while True:
                    block = extracted.read(1024 * 1024)
                    if not block:
                        break
                    content_hash.update(block)
                    if value is not None:
                        value += block
                member_hashes[canonical] = content_hash.hexdigest()
                if value is not None:
                    metadata_bytes += len(value)
                    if metadata_bytes > 64 * 1024 * 1024:
                        fail("Docker archive metadata exceeds the bounded parser budget")
                    metadata[canonical] = bytes(value)
    except (tarfile.TarError, EOFError, OSError) as exc:
        fail(f"malformed Docker image archive: {exc}")
    manifest = parse_json(metadata.get("manifest.json"), "manifest.json")
    if not isinstance(manifest, list) or len(manifest) != 1 or not isinstance(manifest[0], dict):
        fail("Docker archive must contain exactly one compatibility image manifest")
    item = manifest[0]
    private_archive = requires_private_archive(spec) or require_private
    if private_archive:
        expected_tags = None if isinstance(spec, Spec) else spec.archive_tags
    else:
        expected_tags = [spec.capture_tag]
    if item.get("RepoTags") != expected_tags:
        fail(f"Docker archive tags differ from the exact contract: {expected_tags!r}")
    modern_markers = {"index.json", "oci-layout"} & files
    if modern_markers:
        if modern_markers != {"index.json", "oci-layout"}:
            fail("Docker archive has an incomplete content-addressed layout")
        identity = validate_modern_archive(
            item,
            files,
            directories,
            metadata,
            member_sizes,
            member_hashes,
            spec,
            private_archive=private_archive,
            allow_unreferenced_blobs=allow_unreferenced_blobs,
        )
    else:
        if allow_unreferenced_blobs:
            fail("discard-only blob normalization requires an OCI archive")
        validate_legacy_archive(item, files, directories, metadata, member_hashes, spec)
        identity = None
    return ArchiveScan(
        identity=identity,
        files=frozenset(files),
        directories=frozenset(directories),
        metadata=metadata,
        member_sizes=member_sizes,
        member_hashes=member_hashes,
    )


def validate_archive_stream(
    stream: BinaryIO,
    spec: ImageSpec,
    *,
    require_private: bool = False,
) -> ArchiveIdentity | None:
    return scan_archive_stream(
        stream,
        spec,
        require_private=require_private,
    ).identity


def hash_open_file(stream: BinaryIO) -> str:
    digest = hashlib.sha256()
    while True:
        block = stream.read(1024 * 1024)
        if not block:
            break
        digest.update(block)
    return digest.hexdigest()


def stable_file(before: os.stat_result, after: os.stat_result, path: Path) -> None:
    fields = ("st_dev", "st_ino", "st_mode", "st_nlink", "st_size", "st_mtime_ns", "st_ctime_ns")
    if any(getattr(before, field) != getattr(after, field) for field in fields):
        fail(f"image archive mutated while being verified: {path}")


def verify_archive_fd(
    fd: int,
    archive_path: Path,
    expected_archive_sha: str,
    spec: ImageSpec,
    expected_archive_size: int | None = None,
    *,
    require_private: bool = False,
) -> tuple[os.stat_result, ArchiveIdentity | None]:
    expected_archive_sha = require_sha(expected_archive_sha, "image archive SHA-256")
    before = os.fstat(fd)
    if not stat.S_ISREG(before.st_mode) or before.st_nlink != 1:
        fail("image archive must be one non-hardlinked regular file")
    private_archive = requires_private_archive(spec) or require_private
    if private_archive:
        if before.st_uid != os.getuid() or before.st_gid != os.getgid():
            fail(f"{spec.role} image archive must be owned by the invoking identity")
        if stat.S_IMODE(before.st_mode) != 0o400:
            fail(f"{spec.role} image archive must be mode 0400")
        if expected_archive_size is None or expected_archive_size <= 0:
            fail(f"{spec.role} image archive requires a positive exact size")
        if before.st_size != expected_archive_size:
            fail(
                f"{spec.role} image archive size mismatch: "
                f"expected {expected_archive_size}, got {before.st_size}"
            )
    os.lseek(fd, 0, os.SEEK_SET)
    with os.fdopen(os.dup(fd), "rb") as stream:
        first_sha = hash_open_file(stream)
    stable_file(before, os.fstat(fd), archive_path)
    if first_sha != expected_archive_sha:
        fail(f"image archive SHA-256 mismatch: expected {expected_archive_sha}, got {first_sha}")
    os.lseek(fd, 0, os.SEEK_SET)
    hashing = HashingReader(os.fdopen(os.dup(fd), "rb"))
    try:
        identity = validate_archive_stream(
            hashing,
            spec,
            require_private=private_archive,
        )
    finally:
        hashing.stream.close()
    if hashing.digest.hexdigest() != expected_archive_sha:
        fail("image archive changed between byte verification and structure verification")
    stable_file(before, os.fstat(fd), archive_path)
    if require_private and identity is None:
        fail("bootstrap candidate capture requires a content-addressed OCI archive")
    return before, identity


def open_archive(archive_path: Path) -> int:
    flags = os.O_RDONLY | os.O_CLOEXEC
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    try:
        return os.open(archive_path, flags)
    except OSError as exc:
        fail(f"cannot open image archive {archive_path}: {exc}")


def verify_archive(
    archive_path: Path,
    expected_archive_sha: str,
    spec: ImageSpec,
    expected_archive_size: int | None = None,
    *,
    require_private: bool = False,
) -> ArchiveIdentity | None:
    fd = open_archive(archive_path)
    try:
        _, identity = verify_archive_fd(
            fd,
            archive_path,
            expected_archive_sha,
            spec,
            expected_archive_size,
            require_private=require_private,
        )
        return identity
    finally:
        os.close(fd)


def open_private_directory(
    path: Path,
    expected_mode: int,
    label: str,
) -> int:
    try:
        before = os.lstat(path)
    except OSError as exc:
        fail(f"cannot inspect {label} {path}: {exc}")
    if not stat.S_ISDIR(before.st_mode) or stat.S_ISLNK(before.st_mode):
        fail(f"{label} must be one real directory")
    if before.st_uid != os.getuid() or before.st_gid != os.getgid() \
       or stat.S_IMODE(before.st_mode) != expected_mode:
        fail(
            f"{label} must be current-user-owned mode "
            f"{expected_mode:04o}"
        )
    flags = os.O_RDONLY | os.O_CLOEXEC
    if hasattr(os, "O_DIRECTORY"):
        flags |= os.O_DIRECTORY
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    try:
        fd = os.open(path, flags)
    except OSError as exc:
        fail(f"cannot open {label} {path}: {exc}")
    after = os.fstat(fd)
    if (before.st_dev, before.st_ino) != (after.st_dev, after.st_ino):
        os.close(fd)
        fail(f"{label} identity changed while it was opened")
    return fd


def open_layout_directory(
    parent_fd: int,
    name: str,
    expected_mode: int,
    label: str,
) -> int:
    try:
        before = os.stat(name, dir_fd=parent_fd, follow_symlinks=False)
    except OSError as exc:
        fail(f"cannot inspect {label}: {exc}")
    if not stat.S_ISDIR(before.st_mode) or stat.S_ISLNK(before.st_mode):
        fail(f"{label} must be one real directory")
    if before.st_uid != os.getuid() or before.st_gid != os.getgid() \
       or stat.S_IMODE(before.st_mode) != expected_mode:
        fail(
            f"{label} must be current-user-owned mode "
            f"{expected_mode:04o}"
        )
    flags = os.O_RDONLY | os.O_CLOEXEC
    if hasattr(os, "O_DIRECTORY"):
        flags |= os.O_DIRECTORY
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    try:
        fd = os.open(name, flags, dir_fd=parent_fd)
    except OSError as exc:
        fail(f"cannot open {label}: {exc}")
    after = os.fstat(fd)
    if (before.st_dev, before.st_ino) != (after.st_dev, after.st_ino):
        os.close(fd)
        fail(f"{label} identity changed while it was opened")
    return fd


def read_layout_file(
    parent_fd: int,
    name: str,
    label: str,
    *,
    retain: bool,
) -> tuple[str, int, bytes | None]:
    flags = os.O_RDONLY | os.O_CLOEXEC
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    try:
        fd = os.open(name, flags, dir_fd=parent_fd)
    except OSError as exc:
        fail(f"cannot open {label}: {exc}")
    try:
        before = os.fstat(fd)
        if not stat.S_ISREG(before.st_mode) or before.st_nlink != 1:
            fail(f"{label} must be one non-hardlinked regular file")
        if before.st_uid != os.getuid() or before.st_gid != os.getgid() \
           or stat.S_IMODE(before.st_mode) != 0o400:
            fail(f"{label} must be current-user-owned mode 0400")
        digest = hashlib.sha256()
        retained = bytearray() if retain else None
        with os.fdopen(os.dup(fd), "rb") as stream:
            while True:
                block = stream.read(1024 * 1024)
                if not block:
                    break
                digest.update(block)
                if retained is not None:
                    retained += block
                    if len(retained) > 16 * 1024 * 1024:
                        fail(f"{label} exceeds the metadata parser budget")
        stable_file(before, os.fstat(fd), Path(label))
        return (
            digest.hexdigest(),
            before.st_size,
            bytes(retained) if retained is not None else None,
        )
    finally:
        os.close(fd)


def verify_oci_layout(
    layout: Path,
    expected_layout_sha: str | None = None,
) -> str:
    root_fd = open_private_directory(layout, 0o700, "OCI layout root")
    blobs_fd = -1
    sha_fd = -1
    try:
        if set(os.listdir(root_fd)) != {
            "blobs",
            "index.json",
            "manifest.json",
            "oci-layout",
        }:
            fail("OCI layout root inventory differs from the exact contract")
        blobs_fd = open_layout_directory(
            root_fd,
            "blobs",
            0o500,
            "OCI layout blobs directory",
        )
        if set(os.listdir(blobs_fd)) != {"sha256"}:
            fail("OCI layout blobs inventory differs from the exact contract")
        sha_fd = open_layout_directory(
            blobs_fd,
            "sha256",
            0o500,
            "OCI layout SHA-256 directory",
        )
        blob_names = os.listdir(sha_fd)
        if not blob_names or any(
            HEX256.fullmatch(name) is None for name in blob_names
        ):
            fail("OCI layout has an absent or malformed SHA-256 blob")
        records = [
            "directory\t0500\tblobs\n",
            "directory\t0500\tblobs/sha256\n",
        ]
        metadata: dict[str, bytes] = {}
        for name in ("index.json", "manifest.json", "oci-layout"):
            digest, size, value = read_layout_file(
                root_fd,
                name,
                f"OCI layout {name}",
                retain=True,
            )
            if value is None:
                fail(f"OCI layout {name} was not retained")
            metadata[name] = value
            records.append(
                f"file\t0400\t{name}\t{size}\t{digest}\n"
            )
        for name in sorted(blob_names):
            digest, size, _ = read_layout_file(
                sha_fd,
                name,
                f"OCI layout blob {name}",
                retain=False,
            )
            if digest != name:
                fail(f"OCI layout blob {name} does not match its name")
            records.append(
                f"file\t0400\tblobs/sha256/{name}\t{size}\t{digest}\n"
            )
        if parse_json(metadata["oci-layout"], "OCI layout marker") != {
            "imageLayoutVersion": "1.0.0"
        }:
            fail("OCI layout marker version is unsupported")
        index = parse_json(metadata["index.json"], "OCI layout index")
        descriptors = index.get("manifests") if isinstance(index, dict) else None
        root_digest = (
            descriptors[0].get("digest")
            if isinstance(descriptors, list)
            and len(descriptors) == 1
            and isinstance(descriptors[0], dict)
            else None
        )
        if not isinstance(index, dict) \
           or index.get("schemaVersion") != 2 \
           or index.get("mediaType") != (
               "application/vnd.oci.image.index.v1+json"
           ) \
           or not isinstance(descriptors, list) \
           or len(descriptors) != 1 \
           or not isinstance(descriptors[0], dict) \
           or not isinstance(root_digest, str) \
           or root_digest.removeprefix("sha256:") \
               not in blob_names:
            fail("OCI layout index does not bind one retained root descriptor")
        manifest = parse_json(
            metadata["manifest.json"],
            "OCI compatibility manifest",
        )
        if not isinstance(manifest, list) \
           or len(manifest) != 1 \
           or not isinstance(manifest[0], dict):
            fail("OCI compatibility manifest is malformed")
        layout_sha = hashlib.sha256(
            "".join(sorted(records)).encode("ascii")
        ).hexdigest()
        if expected_layout_sha is not None \
           and layout_sha != require_sha(
               expected_layout_sha,
               "OCI layout SHA-256",
           ):
            fail(
                "OCI layout identity mismatch: expected "
                f"{expected_layout_sha}, got {layout_sha}"
            )
        return layout_sha
    finally:
        if sha_fd >= 0:
            os.close(sha_fd)
        if blobs_fd >= 0:
            os.close(blobs_fd)
        os.close(root_fd)


def certified_bootstrap_layer_descriptors(
    layout: Path,
    contract: CertifiedBuilderInputSpec,
) -> list[dict[str, object]]:
    root_fd = open_private_directory(
        layout,
        0o700,
        "certified builder bootstrap OCI layout root",
    )
    blobs_fd = -1
    sha_fd = -1
    try:
        if set(os.listdir(root_fd)) != {
            "blobs",
            "index.json",
            "manifest.json",
            "oci-layout",
        }:
            fail(
                "certified builder bootstrap OCI layout inventory differs"
            )
        blobs_fd = open_layout_directory(
            root_fd,
            "blobs",
            0o500,
            "certified builder bootstrap OCI blobs directory",
        )
        if set(os.listdir(blobs_fd)) != {"sha256"}:
            fail(
                "certified builder bootstrap OCI blobs inventory differs"
            )
        sha_fd = open_layout_directory(
            blobs_fd,
            "sha256",
            0o500,
            "certified builder bootstrap OCI SHA-256 directory",
        )
        manifest_name = contract.bootstrap_manifest_id.removeprefix(
            "sha256:"
        )
        manifest_digest, _, manifest_bytes = read_layout_file(
            sha_fd,
            manifest_name,
            "certified builder bootstrap OCI manifest",
            retain=True,
        )
        if manifest_digest != manifest_name or manifest_bytes is None:
            fail(
                "certified builder bootstrap OCI manifest differs from "
                "its pin"
            )
        manifest = parse_json(
            manifest_bytes,
            "certified builder bootstrap OCI manifest",
        )
        layers = manifest.get("layers") if isinstance(manifest, dict) else None
        if not isinstance(manifest, dict) \
           or set(manifest) != {
               "config",
               "layers",
               "mediaType",
               "schemaVersion",
           } \
           or manifest.get("schemaVersion") != 2 \
           or manifest.get("mediaType") != (
               "application/vnd.oci.image.manifest.v1+json"
           ) \
           or not isinstance(layers, list) \
           or len(layers) != contract.bootstrap_layer_count:
            fail(
                "certified builder bootstrap OCI manifest topology differs"
            )
        result: list[dict[str, object]] = []
        for position, descriptor in enumerate(layers):
            if not isinstance(descriptor, dict) \
               or set(descriptor) != {"digest", "mediaType", "size"} \
               or descriptor.get("mediaType") != (
                   "application/vnd.oci.image.layer.v1.tar"
               ) \
               or not isinstance(descriptor.get("digest"), str) \
               or not IMAGE_ID.fullmatch(descriptor["digest"]) \
               or not isinstance(descriptor.get("size"), int) \
               or descriptor["size"] <= 0:
                fail(
                    "certified builder bootstrap OCI layer descriptor "
                    f"{position} is malformed"
                )
            layer_name = descriptor["digest"].removeprefix("sha256:")
            layer_digest, layer_size, _ = read_layout_file(
                sha_fd,
                layer_name,
                f"certified builder bootstrap OCI layer {position}",
                retain=False,
            )
            if layer_digest != layer_name \
               or layer_size != descriptor["size"]:
                fail(
                    "certified builder bootstrap OCI layer descriptor "
                    f"{position} differs from its blob"
                )
            result.append(dict(descriptor))
        return result
    finally:
        if sha_fd >= 0:
            os.close(sha_fd)
        if blobs_fd >= 0:
            os.close(blobs_fd)
        os.close(root_fd)


def materialize_oci_layout(
    archive_path: Path,
    expected_archive_sha: str,
    expected_archive_size: int,
    spec: ImageSpec,
    output: Path,
) -> str:
    materializable = isinstance(spec, Spec) or (
        isinstance(spec, VerifierSpec)
        and spec.role == "devcheck"
        and spec.config_id is not None
        and spec.manifest_id is not None
    )
    if not materializable:
        fail(
            "OCI layout materialization accepts only a bootstrap image or "
            "the fully pinned final devcheck image"
        )
    output_fd = open_private_directory(
        output,
        0o700,
        "OCI layout output root",
    )
    try:
        if os.listdir(output_fd):
            fail("OCI layout output root must be empty")
    finally:
        os.close(output_fd)
    fd = open_archive(archive_path)
    root_fd = -1
    blobs_fd = -1
    sha_fd = -1
    try:
        before, _ = verify_archive_fd(
            fd,
            archive_path,
            expected_archive_sha,
            spec,
            expected_archive_size,
            require_private=True,
        )
        if before.st_uid != os.getuid() or before.st_gid != os.getgid() \
           or stat.S_IMODE(before.st_mode) != 0o400 \
           or before.st_size != expected_archive_size:
            fail(
                "OCI source image archive must be current-user-owned mode "
                "0400 at its exact pinned size"
            )
        root_fd = open_private_directory(
            output,
            0o700,
            "OCI layout output root",
        )
        os.mkdir("blobs", 0o700, dir_fd=root_fd)
        blobs_fd = open_layout_directory(
            root_fd,
            "blobs",
            0o700,
            "OCI layout staging blobs directory",
        )
        os.mkdir("sha256", 0o700, dir_fd=blobs_fd)
        sha_fd = open_layout_directory(
            blobs_fd,
            "sha256",
            0o700,
            "OCI layout staging SHA-256 directory",
        )
        seen: set[str] = set()
        folded: set[str] = set()
        files: set[str] = set()
        directories: set[str] = set()
        extracted_bytes = 0
        os.lseek(fd, 0, os.SEEK_SET)
        hashing = HashingReader(os.fdopen(os.dup(fd), "rb"))
        try:
            archive = tarfile.open(fileobj=hashing, mode="r|gz")
            with archive:
                for position, member in enumerate(archive):
                    if position >= 4096:
                        fail("OCI layout archive exceeds the member bound")
                    validate_archive_name(member.name, seen, folded)
                    canonical = member.name.rstrip("/")
                    if member.isdir():
                        if canonical not in {"blobs", "blobs/sha256"}:
                            fail(
                                "OCI layout archive has an undeclared "
                                f"directory: {canonical}"
                            )
                        directories.add(canonical)
                        continue
                    if not member.isfile():
                        fail(
                            "OCI layout archive member is not a regular "
                            f"file/directory: {canonical}"
                        )
                    if canonical in {
                        "index.json",
                        "manifest.json",
                        "oci-layout",
                    }:
                        target_fd = root_fd
                        target_name = canonical
                        if member.size > 16 * 1024 * 1024:
                            fail(
                                f"OCI layout metadata is oversized: {canonical}"
                            )
                    else:
                        match = re.fullmatch(
                            r"blobs/sha256/([0-9a-f]{64})",
                            canonical,
                        )
                        if match is None:
                            fail(
                                "OCI layout archive has an undeclared file: "
                                f"{canonical}"
                            )
                        target_fd = sha_fd
                        target_name = match.group(1)
                    extracted_bytes += member.size
                    if extracted_bytes > 8 * 1024 * 1024 * 1024:
                        fail("OCI layout archive exceeds the content bound")
                    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_CLOEXEC
                    if hasattr(os, "O_NOFOLLOW"):
                        flags |= os.O_NOFOLLOW
                    try:
                        output_file_fd = os.open(
                            target_name,
                            flags,
                            0o400,
                            dir_fd=target_fd,
                        )
                    except OSError as exc:
                        fail(
                            f"cannot create OCI layout file {canonical}: {exc}"
                        )
                    try:
                        extracted = archive.extractfile(member)
                        if extracted is None:
                            fail(
                                f"cannot read OCI layout member {canonical}"
                            )
                        digest = hashlib.sha256()
                        count = 0
                        while True:
                            block = extracted.read(1024 * 1024)
                            if not block:
                                break
                            count += len(block)
                            digest.update(block)
                            view = memoryview(block)
                            while view:
                                written = os.write(output_file_fd, view)
                                if written <= 0:
                                    fail(
                                        "short write while materializing "
                                        f"{canonical}"
                                    )
                                view = view[written:]
                        if count != member.size:
                            fail(
                                f"OCI layout member size changed: {canonical}"
                            )
                        if canonical.startswith("blobs/sha256/") \
                           and digest.hexdigest() != target_name:
                            fail(
                                "OCI layout blob does not match its name: "
                                f"{canonical}"
                            )
                        os.fchmod(output_file_fd, 0o400)
                        os.fsync(output_file_fd)
                    finally:
                        os.close(output_file_fd)
                    files.add(canonical)
            while hashing.read(1024 * 1024):
                pass
        except (tarfile.TarError, EOFError, OSError) as exc:
            fail(f"cannot materialize OCI layout archive: {exc}")
        finally:
            hashing.stream.close()
        if hashing.digest.hexdigest() != expected_archive_sha:
            fail(
                "image archive changed between verification and OCI "
                "materialization"
            )
        stable_file(before, os.fstat(fd), archive_path)
        if directories != {"blobs", "blobs/sha256"} \
           or not {
               "index.json",
               "manifest.json",
               "oci-layout",
           }.issubset(files) \
           or not any(name.startswith("blobs/sha256/") for name in files):
            fail("materialized OCI layout inventory is incomplete")
        os.fchmod(sha_fd, 0o500)
        os.fsync(sha_fd)
        os.fchmod(blobs_fd, 0o500)
        os.fsync(blobs_fd)
        os.fsync(root_fd)
    finally:
        if sha_fd >= 0:
            os.close(sha_fd)
        if blobs_fd >= 0:
            os.close(blobs_fd)
        if root_fd >= 0:
            os.close(root_fd)
        os.close(fd)
    return verify_oci_layout(output)


def load_archive(
    archive_path: Path,
    expected_archive_sha: str,
    spec: ImageSpec,
    expected_archive_size: int | None = None,
    publication_index_runtime: bool = False,
) -> None:
    fd = open_archive(archive_path)
    try:
        before, _ = verify_archive_fd(
            fd,
            archive_path,
            expected_archive_sha,
            spec,
            expected_archive_size,
        )
        os.lseek(fd, 0, os.SEEK_SET)
        hashing = HashingReader(os.fdopen(os.dup(fd), "rb"))
        try:
            process = subprocess.Popen(
                [DOCKER, "load"],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
        except OSError as exc:
            hashing.stream.close()
            fail(f"cannot execute docker load: {exc}")
        try:
            if process.stdin is None:
                fail("docker load stdin is unavailable")
            with gzip.GzipFile(fileobj=hashing, mode="rb") as decompressed:
                while True:
                    block = decompressed.read(1024 * 1024)
                    if not block:
                        break
                    process.stdin.write(block)
            process.stdin.close()
            process.stdin = None
            _, stderr = process.communicate()
        except BaseException:
            if process.stdin is not None:
                process.stdin.close()
                process.stdin = None
            process.kill()
            process.communicate()
            raise
        finally:
            hashing.stream.close()
        if process.returncode != 0:
            fail(f"docker load failed: {stderr.decode(errors='replace').strip()}")
        if hashing.digest.hexdigest() != expected_archive_sha:
            fail("image archive changed between verification and docker load")
        stable_file(before, os.fstat(fd), archive_path)
    finally:
        os.close(fd)
    runtime_id = selected_runtime_image_id(spec, publication_index_runtime)
    verify_local(runtime_id, spec, publication_index_runtime)


def rename_noreplace(source: Path, destination: Path) -> None:
    if source.parent != destination.parent:
        fail("image archive publication must remain within one private directory")
    parent_fd = open_private_directory(
        source.parent,
        0o700,
        "image archive publication directory",
    )
    try:
        function = getattr(ctypes.CDLL(None, use_errno=True), "renameat2", None)
        if function is None:
            fail("libc does not expose renameat2(RENAME_NOREPLACE)")
        function.argtypes = [
            ctypes.c_int,
            ctypes.c_char_p,
            ctypes.c_int,
            ctypes.c_char_p,
            ctypes.c_uint,
        ]
        function.restype = ctypes.c_int
        if function(
            parent_fd,
            os.fsencode(source.name),
            parent_fd,
            os.fsencode(destination.name),
            RENAME_NOREPLACE,
        ) != 0:
            error = ctypes.get_errno()
            if error == errno.EEXIST:
                fail(f"refusing to replace existing image archive: {destination}")
            fail(f"cannot publish image archive without replacement: {os.strerror(error)}")
        os.fsync(parent_fd)
    finally:
        os.close(parent_fd)


def publish_existing_archive_noreplace(
    source: Path,
    destination: Path,
) -> None:
    if source.parent != destination.parent:
        fail("image archive publication must remain within one directory")
    validate_private_output_parent(source.parent)
    try:
        before = os.lstat(source)
    except OSError as exc:
        fail(f"cannot inspect image archive publication source: {exc}")
    if not stat.S_ISREG(before.st_mode) or before.st_nlink != 1 \
       or before.st_uid != os.getuid() or before.st_gid != os.getgid() \
       or stat.S_IMODE(before.st_mode) != 0o400:
        fail(
            "image archive publication source must be one current-user-owned "
            "mode-0400 non-hardlinked regular file"
        )
    rename_noreplace(source, destination)
    try:
        after = os.lstat(destination)
    except OSError as exc:
        fail(f"cannot inspect published image archive: {exc}")
    if (before.st_dev, before.st_ino) != (after.st_dev, after.st_ino) \
       or source.exists() or source.is_symlink():
        fail("image archive no-replace publication postcondition failed")


def validate_private_output_parent(parent: Path) -> None:
    try:
        metadata = os.lstat(parent)
    except OSError as exc:
        fail(f"cannot inspect image archive output directory {parent}: {exc}")
    if not stat.S_ISDIR(metadata.st_mode) or stat.S_ISLNK(metadata.st_mode):
        fail("image archive output parent must be one real directory")
    if metadata.st_uid != os.getuid() or metadata.st_gid != os.getgid() \
       or stat.S_IMODE(metadata.st_mode) != 0o700:
        fail("image archive output parent must be current-user-owned mode 0700")


def validate_direct_oci_export_member(
    member: tarfile.TarInfo,
    canonical: str,
) -> None:
    if member.uid != 0 or member.gid != 0 or member.mtime != 0:
        fail(
            "direct certified builder OCI export has "
            "noncanonical tar ownership or time"
        )
    if member.pax_headers:
        fail(
            "direct certified builder OCI export has "
            "undeclared extended tar headers"
        )
    if canonical in {"blobs", "blobs/sha256"}:
        if not member.isdir() or stat.S_IMODE(member.mode) != 0o755:
            fail(
                "direct certified builder OCI export directory "
                "metadata differs"
            )
        return
    if not member.isfile():
        fail(
            "direct certified builder OCI export member is not "
            f"a regular file/directory: {member.name}"
        )
    expected_mode = 0o644 if canonical == "index.json" else 0o444
    if stat.S_IMODE(member.mode) != expected_mode:
        fail(
            "direct certified builder OCI export file mode differs: "
            f"{canonical}"
        )


def scan_direct_oci_export(archive_path: Path) -> DirectOciExport:
    if os.getuid() == 0 or os.getgid() == 0:
        fail(
            "direct certified builder OCI export verification "
            "refuses root execution"
        )
    validate_private_output_parent(archive_path.parent)
    fd = open_archive(archive_path)
    try:
        before = os.fstat(fd)
        if not stat.S_ISREG(before.st_mode) or before.st_nlink != 1:
            fail(
                "direct certified builder OCI export must be one "
                "non-hardlinked regular file"
            )
        if before.st_uid != os.getuid() or before.st_gid != os.getgid() \
           or stat.S_IMODE(before.st_mode) != 0o600:
            fail(
                "direct certified builder OCI export must be "
                "current-user-owned mode 0600"
            )
        if before.st_size <= 0 \
           or before.st_size > 8 * 1024 * 1024 * 1024 \
           or before.st_size % 512 != 0:
            fail(
                "direct certified builder OCI export size is "
                "empty, oversized, or not tar-block aligned"
            )

        seen: set[str] = set()
        folded: set[str] = set()
        files: set[str] = set()
        directories: set[str] = set()
        metadata: dict[str, bytes] = {}
        member_sizes: dict[str, int] = {}
        member_hashes: dict[str, str] = {}
        sequence: list[str] = []
        metadata_bytes = 0
        expanded_bytes = 0
        os.lseek(fd, 0, os.SEEK_SET)
        hashing = HashingReader(os.fdopen(os.dup(fd), "rb"))
        try:
            archive = tarfile.open(fileobj=hashing, mode="r|")
            with archive:
                if archive.pax_headers:
                    fail(
                        "direct certified builder OCI export has "
                        "undeclared global extended headers"
                    )
                for position, member in enumerate(archive):
                    if position >= 4096:
                        fail(
                            "direct certified builder OCI export "
                            "exceeds the member bound"
                        )
                    validate_archive_name(member.name, seen, folded)
                    canonical = member.name.rstrip("/")
                    sequence.append(canonical)
                    validate_direct_oci_export_member(member, canonical)
                    if member.isdir():
                        directories.add(canonical)
                        continue
                    if canonical not in {"index.json", "oci-layout"} \
                       and re.fullmatch(
                           r"blobs/sha256/[0-9a-f]{64}",
                           canonical,
                       ) is None:
                        fail(
                            "direct certified builder OCI export "
                            f"has an undeclared file: {canonical}"
                        )
                    files.add(canonical)
                    member_sizes[canonical] = member.size
                    expanded_bytes += member.size
                    if expanded_bytes > 8 * 1024 * 1024 * 1024:
                        fail(
                            "direct certified builder OCI export "
                            "exceeds the expanded-content bound"
                        )
                    extracted = archive.extractfile(member)
                    if extracted is None:
                        fail(
                            "cannot read direct certified builder "
                            f"OCI export member: {canonical}"
                        )
                    content_hash = hashlib.sha256()
                    retained = (
                        bytearray()
                        if member.size <= 16 * 1024 * 1024
                        else None
                    )
                    count = 0
                    while True:
                        block = extracted.read(1024 * 1024)
                        if not block:
                            break
                        count += len(block)
                        content_hash.update(block)
                        if retained is not None:
                            retained += block
                    if count != member.size:
                        fail(
                            "direct certified builder OCI export "
                            f"member size changed: {canonical}"
                        )
                    member_hashes[canonical] = content_hash.hexdigest()
                    if retained is not None:
                        metadata_bytes += len(retained)
                        if metadata_bytes > 64 * 1024 * 1024:
                            fail(
                                "direct certified builder OCI export "
                                "metadata exceeds the parser budget"
                            )
                        metadata[canonical] = bytes(retained)
            while True:
                trailing = hashing.read(1024 * 1024)
                if not trailing:
                    break
                if any(trailing):
                    fail(
                        "direct certified builder OCI export has "
                        "nonzero trailing tar data"
                    )
        except (tarfile.TarError, EOFError, OSError) as exc:
            fail(
                "malformed direct certified builder OCI export: "
                f"{exc}"
            )
        finally:
            hashing.stream.close()

        stable_file(before, os.fstat(fd), archive_path)
        blob_names = sorted(
            name for name in files if name.startswith("blobs/sha256/")
        )
        expected_sequence = (
            ["blobs", "blobs/sha256"]
            + blob_names
            + ["index.json", "oci-layout"]
        )
        if sequence != expected_sequence:
            fail(
                "direct certified builder OCI export member order "
                "or inventory differs"
            )
        if directories != {"blobs", "blobs/sha256"} \
           or files != set(blob_names) | {"index.json", "oci-layout"} \
           or not blob_names:
            fail(
                "direct certified builder OCI export inventory "
                "differs"
            )
        if metadata.get("oci-layout") != canonical_json(
            {"imageLayoutVersion": "1.0.0"}
        ):
            fail(
                "direct certified builder OCI export layout marker "
                "differs"
            )
        for name in blob_names:
            if member_hashes.get(name) != name.rsplit("/", 1)[1]:
                fail(
                    "direct certified builder OCI export blob does "
                    f"not match its name: {name}"
                )
        if "index.json" not in metadata:
            fail(
                "direct certified builder OCI export root index "
                "exceeds the metadata budget"
            )
        return DirectOciExport(
            before=before,
            archive_sha256=hashing.digest.hexdigest(),
            files=frozenset(files),
            directories=frozenset(directories),
            metadata=metadata,
            member_sizes=member_sizes,
            member_hashes=member_hashes,
            sequence=tuple(sequence),
            blob_names=tuple(blob_names),
        )
    finally:
        os.close(fd)


def prepare_certified_builder_oci_export(
    scanned: DirectOciExport,
    contract: CertifiedBuilderInputSpec,
    expected_bootstrap_layers: list[dict[str, object]] | None = None,
) -> tuple[
    CertifiedBuilderSpec,
    bytes,
    bytes,
]:
    root_index = parse_json(
        scanned.metadata.get("index.json"),
        "direct OCI export index.json",
    )
    descriptors = (
        root_index.get("manifests")
        if isinstance(root_index, dict)
        else None
    )
    if not isinstance(root_index, dict) \
       or set(root_index) != {"schemaVersion", "mediaType", "manifests"} \
       or root_index.get("schemaVersion") != 2 \
       or root_index.get("mediaType") != (
           "application/vnd.oci.image.index.v1+json"
       ) \
       or not isinstance(descriptors, list) \
       or len(descriptors) != 1 \
       or not isinstance(descriptors[0], dict):
        fail(
            "direct certified builder OCI export must name exactly "
            "one image index"
        )
    root_descriptor = descriptors[0]
    try:
        created = datetime.fromtimestamp(
            contract.source_date_epoch,
            timezone.utc,
        ).strftime("%Y-%m-%dT%H:%M:%SZ")
    except (OSError, OverflowError, ValueError) as exc:
        fail(f"certified builder source-date epoch is invalid: {exc}")
    expected_annotations = {
        "io.containerd.image.name": (
            contract.export_oci_name
        ),
        "org.opencontainers.image.created": created,
        "org.opencontainers.image.ref.name": (
            contract.export_name.rsplit(":", 1)[1]
        ),
    }
    if set(root_descriptor) != {
        "mediaType",
        "digest",
        "size",
        "annotations",
    } \
       or root_descriptor.get("mediaType") != (
           "application/vnd.oci.image.index.v1+json"
       ) \
       or root_descriptor.get("annotations") != expected_annotations:
        fail(
            "direct certified builder OCI export root descriptor "
            "does not match the named private exporter contract"
        )
    image_index_name, image_index_bytes = descriptor_blob(
        root_descriptor,
        scanned.metadata,
        scanned.member_sizes,
        scanned.member_hashes,
        "direct OCI export image index",
    )
    image_id = root_descriptor.get("digest")
    if not isinstance(image_id, str) or not IMAGE_ID.fullmatch(image_id):
        fail(
            "direct certified builder OCI export image identity "
            "is malformed"
        )
    image_index = parse_json(
        image_index_bytes,
        "direct OCI export image index blob",
    )
    image_descriptors = (
        image_index.get("manifests")
        if isinstance(image_index, dict)
        else None
    )
    runtime_descriptors = [
        descriptor
        for descriptor in image_descriptors
        if isinstance(descriptor, dict)
        and descriptor.get("platform")
        == {"architecture": "amd64", "os": "linux"}
    ] if isinstance(image_descriptors, list) else []
    if len(runtime_descriptors) != 1:
        fail(
            "direct certified builder OCI export must name exactly one "
            "linux/amd64 runtime manifest"
        )
    runtime_manifest_id = runtime_descriptors[0].get("digest")
    if not isinstance(runtime_manifest_id, str) \
       or not IMAGE_ID.fullmatch(runtime_manifest_id):
        fail(
            "direct certified builder OCI export runtime manifest "
            "identity is malformed"
        )
    image_manifest_name, image_manifest_bytes = descriptor_blob(
        runtime_descriptors[0],
        scanned.metadata,
        scanned.member_sizes,
        scanned.member_hashes,
        "direct OCI export runtime manifest",
    )
    image_manifest = parse_json(
        image_manifest_bytes,
        "direct OCI export runtime manifest blob",
    )
    config_descriptor = (
        image_manifest.get("config")
        if isinstance(image_manifest, dict)
        else None
    )
    runtime_config_id = (
        config_descriptor.get("digest")
        if isinstance(config_descriptor, dict)
        else None
    )
    if not isinstance(runtime_config_id, str) \
       or not IMAGE_ID.fullmatch(runtime_config_id):
        fail(
            "direct certified builder OCI export runtime config "
            "identity is malformed"
        )
    spec = contract.with_identity(
        ArchiveIdentity(
            image_id=image_id,
            manifest_id=runtime_manifest_id,
            config_id=runtime_config_id,
        )
    )
    config_name, _ = descriptor_blob(
        config_descriptor,
        scanned.metadata,
        scanned.member_sizes,
        scanned.member_hashes,
        "direct OCI export runtime config",
    )
    layer_descriptors = (
        image_manifest.get("layers")
        if isinstance(image_manifest, dict)
        else None
    )
    if not isinstance(layer_descriptors, list) or not layer_descriptors:
        fail(
            "direct certified builder OCI export has no runtime "
            "layers"
        )
    layer_names: list[str] = []
    for position, descriptor in enumerate(layer_descriptors):
        name, _ = descriptor_blob(
            descriptor,
            scanned.metadata,
            scanned.member_sizes,
            scanned.member_hashes,
            f"direct OCI export runtime layer {position}",
            require_metadata=False,
        )
        layer_names.append(name)

    compatibility_item = {
        "Config": config_name,
        "RepoTags": None,
        "Layers": layer_names,
    }
    compatibility_manifest = canonical_json([compatibility_item])
    canonical_root_index = canonical_json(
        {
            "schemaVersion": 2,
            "mediaType": "application/vnd.oci.image.index.v1+json",
            "manifests": [
                {
                    "mediaType": (
                        "application/vnd.oci.image.index.v1+json"
                    ),
                    "digest": spec.image_id,
                    "size": len(image_index_bytes),
                }
            ],
        }
    )
    canonical_metadata = dict(scanned.metadata)
    canonical_sizes = dict(scanned.member_sizes)
    canonical_hashes = dict(scanned.member_hashes)
    canonical_files = set(scanned.files)
    canonical_metadata["index.json"] = canonical_root_index
    canonical_sizes["index.json"] = len(canonical_root_index)
    canonical_hashes["index.json"] = hashlib.sha256(
        canonical_root_index
    ).hexdigest()
    canonical_metadata["manifest.json"] = compatibility_manifest
    canonical_sizes["manifest.json"] = len(compatibility_manifest)
    canonical_hashes["manifest.json"] = hashlib.sha256(
        compatibility_manifest
    ).hexdigest()
    canonical_files.add("manifest.json")
    validate_modern_archive(
        compatibility_item,
        canonical_files,
        set(scanned.directories),
        canonical_metadata,
        canonical_sizes,
        canonical_hashes,
        spec,
        private_archive=True,
        expected_bootstrap_layers=expected_bootstrap_layers,
    )
    if image_index_name not in scanned.blob_names \
       or image_manifest_name not in scanned.blob_names:
        fail(
            "direct certified builder OCI export omits a reachable "
            "index or manifest blob"
        )
    return spec, canonical_root_index, compatibility_manifest


def deterministic_tar_info(
    name: str,
    *,
    size: int = 0,
    mode: int,
    directory: bool = False,
) -> tarfile.TarInfo:
    info = tarfile.TarInfo(name)
    info.size = size
    info.mode = mode
    info.uid = 0
    info.gid = 0
    info.mtime = 0
    if directory:
        info.type = tarfile.DIRTYPE
    return info


def canonicalize_certified_builder_oci_export(
    source: Path,
    output: Path,
    contract: CertifiedBuilderInputSpec,
    bootstrap_layout: Path | None = None,
) -> tuple[CertifiedBuilderSpec, str, int, str, int]:
    validate_private_output_parent(source.parent)
    if output.parent != source.parent:
        validate_private_output_parent(output.parent)
    if output.exists() or output.is_symlink():
        fail(f"refusing to replace existing image archive: {output}")
    temporary = output.with_name(output.name + ".part")
    if temporary.exists() or temporary.is_symlink():
        fail(
            "stale certified builder normalization temporary exists: "
            f"{temporary}"
        )

    scanned = scan_direct_oci_export(source)
    expected_bootstrap_layers = (
        certified_bootstrap_layer_descriptors(bootstrap_layout, contract)
        if bootstrap_layout is not None
        else None
    )
    spec, root_index, compatibility_manifest = (
        prepare_certified_builder_oci_export(
            scanned,
            contract,
            expected_bootstrap_layers,
        )
    )
    source_fd = open_archive(source)
    output_fd = -1
    temporary_identity: tuple[int, int] | None = None
    try:
        stable_file(scanned.before, os.fstat(source_fd), source)
        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_CLOEXEC
        if hasattr(os, "O_NOFOLLOW"):
            flags |= os.O_NOFOLLOW
        try:
            output_fd = os.open(temporary, flags, 0o600)
        except OSError as exc:
            fail(
                "cannot create certified builder normalization "
                f"temporary: {exc}"
            )
        output_before = os.fstat(output_fd)
        temporary_identity = (output_before.st_dev, output_before.st_ino)
        with os.fdopen(output_fd, "wb") as raw:
            output_fd = -1
            writer = BoundedDigestingWriter(
                raw,
                CAPTURE_ARCHIVE_BYTE_LIMIT,
                "certified builder normalized archive",
            )

            os.lseek(source_fd, 0, os.SEEK_SET)
            hashing = HashingReader(os.fdopen(os.dup(source_fd), "rb"))
            try:
                with gzip.GzipFile(
                    filename="",
                    mode="wb",
                    fileobj=writer,
                    compresslevel=9,
                    mtime=0,
                ) as compressed:
                    with tarfile.open(
                        fileobj=compressed,
                        mode="w|",
                        format=tarfile.USTAR_FORMAT,
                    ) as destination:
                        for name in ("blobs", "blobs/sha256"):
                            destination.addfile(
                                deterministic_tar_info(
                                    name,
                                    mode=0o755,
                                    directory=True,
                                )
                            )
                        archive = tarfile.open(fileobj=hashing, mode="r|")
                        with archive:
                            sequence: list[str] = []
                            for member in archive:
                                canonical = member.name.rstrip("/")
                                sequence.append(canonical)
                                validate_direct_oci_export_member(
                                    member,
                                    canonical,
                                )
                                if member.isdir():
                                    continue
                                extracted = archive.extractfile(member)
                                if extracted is None:
                                    fail(
                                        "cannot reread direct certified "
                                        "builder OCI export member: "
                                        f"{canonical}"
                                    )
                                if canonical.startswith("blobs/sha256/"):
                                    destination.addfile(
                                        deterministic_tar_info(
                                            canonical,
                                            size=member.size,
                                            mode=0o444,
                                        ),
                                        extracted,
                                    )
                                else:
                                    value = extracted.read()
                                    if value != scanned.metadata.get(canonical):
                                        fail(
                                            "direct certified builder "
                                            "OCI metadata changed during "
                                            f"normalization: {canonical}"
                                        )
                            if tuple(sequence) != scanned.sequence:
                                fail(
                                    "direct certified builder OCI "
                                    "export inventory changed during "
                                    "normalization"
                                )
                        while hashing.read(1024 * 1024):
                            pass
                        for name, value, mode in (
                            ("index.json", root_index, 0o644),
                            (
                                "manifest.json",
                                compatibility_manifest,
                                0o644,
                            ),
                            (
                                "oci-layout",
                                canonical_json(
                                    {"imageLayoutVersion": "1.0.0"}
                                ),
                                0o444,
                            ),
                        ):
                            destination.addfile(
                                deterministic_tar_info(
                                    name,
                                    size=len(value),
                                    mode=mode,
                                ),
                                io.BytesIO(value),
                            )
            except (tarfile.TarError, EOFError, OSError) as exc:
                fail(
                    "cannot normalize direct certified builder OCI "
                    f"export: {exc}"
                )
            finally:
                hashing.stream.close()
            if hashing.digest.hexdigest() != scanned.archive_sha256:
                fail(
                    "direct certified builder OCI export changed "
                    "between validation and normalization"
                )
            stable_file(scanned.before, os.fstat(source_fd), source)
            os.fchmod(raw.fileno(), 0o400)
            raw.flush()
            os.fsync(raw.fileno())
            if os.fstat(raw.fileno()).st_size != writer.byte_count:
                fail(
                    "certified builder normalized archive size "
                    "accounting differs"
                )
            count = writer.byte_count
            archive_sha = writer.hexdigest()

        verify_archive(temporary, archive_sha, spec, count)
        normalized_before = os.lstat(temporary)
        rename_noreplace(temporary, output)
        normalized_after = os.lstat(output)
        if (normalized_before.st_dev, normalized_before.st_ino) != (
            normalized_after.st_dev,
            normalized_after.st_ino,
        ) \
           or temporary.exists() or temporary.is_symlink():
            fail(
                "certified builder normalized archive publication "
                "postcondition failed"
            )
        verify_archive(output, archive_sha, spec, count)
        return (
            spec,
            archive_sha,
            count,
            scanned.archive_sha256,
            scanned.before.st_size,
        )
    except BaseException:
        if temporary_identity is not None:
            try:
                current = os.lstat(temporary)
            except FileNotFoundError:
                current = None
            except OSError as exc:
                fail(
                    "cannot inspect failed certified builder "
                    f"normalization temporary: {exc}"
                )
            if current is not None:
                if (current.st_dev, current.st_ino) != temporary_identity \
                   or not stat.S_ISREG(current.st_mode):
                    fail(
                        "failed certified builder normalization "
                        "temporary identity changed"
                    )
                try:
                    os.unlink(temporary)
                except OSError as exc:
                    fail(
                        "cannot remove failed certified builder "
                        f"normalization temporary: {exc}"
                    )
        raise
    finally:
        if output_fd >= 0:
            os.close(output_fd)
        os.close(source_fd)


def canonicalize_bootstrap_capture_archive(
    source: Path,
    output: Path,
    expected_source_sha: str,
    expected_source_size: int,
    spec: Spec,
) -> tuple[str, int, ArchiveIdentity]:
    expected_source_sha = require_sha(
        expected_source_sha,
        "bootstrap Docker-save source SHA-256",
    )
    if expected_source_size <= 0 \
       or expected_source_size > CAPTURE_ARCHIVE_BYTE_LIMIT:
        fail("bootstrap Docker-save source size is outside its bound")
    if source.parent != output.parent:
        fail("bootstrap archive normalization must remain in one directory")
    validate_private_output_parent(source.parent)
    if output.exists() or output.is_symlink():
        fail(f"refusing to replace existing image archive: {output}")

    source_fd = open_archive(source)
    output_fd = -1
    output_identity: tuple[int, int] | None = None
    try:
        source_before = os.fstat(source_fd)
        if not stat.S_ISREG(source_before.st_mode) \
           or source_before.st_nlink != 1 \
           or source_before.st_uid != os.getuid() \
           or source_before.st_gid != os.getgid() \
           or stat.S_IMODE(source_before.st_mode) != 0o400 \
           or source_before.st_size != expected_source_size:
            fail(
                "bootstrap Docker-save source must be one exact-size, "
                "current-user-owned mode-0400 non-hardlinked file"
            )

        os.lseek(source_fd, 0, os.SEEK_SET)
        source_hashing = HashingReader(os.fdopen(os.dup(source_fd), "rb"))
        try:
            scanned = scan_archive_stream(
                source_hashing,
                spec,
                require_private=True,
                allow_unreferenced_blobs=True,
            )
            while source_hashing.read(1024 * 1024):
                pass
        finally:
            source_hashing.stream.close()
        if source_hashing.digest.hexdigest() != expected_source_sha:
            fail("bootstrap Docker-save source differs from its captured hash")
        stable_file(source_before, os.fstat(source_fd), source)
        raw_identity = scanned.identity
        if raw_identity is None:
            fail("bootstrap Docker-save source has no OCI image identity")

        manifest = parse_json(
            scanned.metadata.get("manifest.json"),
            "bootstrap Docker-save compatibility manifest",
        )
        if not isinstance(manifest, list) \
           or len(manifest) != 1 \
           or not isinstance(manifest[0], dict):
            fail("bootstrap Docker-save compatibility manifest is malformed")
        item = manifest[0]
        config_name = item.get("Config")
        layer_names = item.get("Layers")
        if not isinstance(config_name, str) \
           or not isinstance(layer_names, list) \
           or not layer_names \
           or any(not isinstance(name, str) for name in layer_names) \
           or len(layer_names) != len(set(layer_names)):
            fail("bootstrap Docker-save reachable blob set is malformed")
        config_bytes = scanned.metadata.get(config_name)
        config_json = parse_json(
            config_bytes,
            "bootstrap Docker-save runtime config",
        )
        rootfs = (
            config_json.get("rootfs")
            if isinstance(config_json, dict)
            else None
        )
        diff_ids = rootfs.get("diff_ids") if isinstance(rootfs, dict) else None
        if config_bytes is None \
           or not isinstance(rootfs, dict) \
           or rootfs.get("type") != "layers" \
           or not isinstance(diff_ids, list) \
           or len(diff_ids) != len(layer_names) \
           or len(diff_ids) != len(set(diff_ids)) \
           or any(
               not isinstance(value, str) or not IMAGE_ID.fullmatch(value)
               for value in diff_ids
           ) \
           or raw_identity.config_id \
               != "sha256:" + hashlib.sha256(config_bytes).hexdigest():
            fail(
                "bootstrap Docker-save runtime config does not bind one "
                "exact diff ID per layer"
            )
        raw_root_metadata = {
            name: scanned.metadata.get(name)
            for name in ("index.json", "manifest.json", "oci-layout")
        }
        if any(value is None for value in raw_root_metadata.values()):
            fail("bootstrap Docker-save root metadata was not retained")

        expected_layers = dict(zip(layer_names, diff_ids, strict=True))
        measured_layers: dict[str, tuple[str, int]] = {}
        uncompressed_total = 0
        os.lseek(source_fd, 0, os.SEEK_SET)
        source_hashing = HashingReader(os.fdopen(os.dup(source_fd), "rb"))
        seen = set()
        folded = set()
        try:
            archive = tarfile.open(fileobj=source_hashing, mode="r|gz")
            with archive:
                for member in archive:
                    validate_archive_name(member.name, seen, folded)
                    canonical = member.name.rstrip("/")
                    if member.isdir():
                        continue
                    if not member.isfile():
                        fail(
                            "bootstrap Docker-save member is not a regular "
                            f"file: {canonical}"
                        )
                    extracted = archive.extractfile(member)
                    if extracted is None:
                        fail(
                            "cannot measure bootstrap Docker-save member: "
                            f"{canonical}"
                        )
                    if canonical not in expected_layers:
                        while extracted.read(1024 * 1024):
                            pass
                        continue
                    digest = hashlib.sha256()
                    size = 0
                    with gzip.GzipFile(fileobj=extracted, mode="rb") as layer:
                        while True:
                            block = layer.read(1024 * 1024)
                            if not block:
                                break
                            size += len(block)
                            uncompressed_total += len(block)
                            if uncompressed_total \
                               > BOOTSTRAP_UNCOMPRESSED_BYTE_LIMIT:
                                fail(
                                    "bootstrap Docker-save uncompressed "
                                    "layers exceed their bound"
                                )
                            digest.update(block)
                    expected_diff_id = expected_layers[canonical]
                    if digest.hexdigest() \
                       != expected_diff_id.removeprefix("sha256:"):
                        fail(
                            "bootstrap Docker-save layer differs from its "
                            "runtime diff ID"
                        )
                    measured_layers[canonical] = (
                        "blobs/sha256/"
                        + expected_diff_id.removeprefix("sha256:"),
                        size,
                    )
            while source_hashing.read(1024 * 1024):
                pass
        except (tarfile.TarError, EOFError, OSError) as exc:
            fail(f"cannot measure bootstrap Docker-save layers: {exc}")
        finally:
            source_hashing.stream.close()
        if set(measured_layers) != set(expected_layers):
            fail(
                "bootstrap Docker-save compressed layers are absent or "
                "duplicated"
            )
        if source_hashing.digest.hexdigest() != expected_source_sha:
            fail(
                "bootstrap Docker-save source changed during layer "
                "measurement"
            )
        stable_file(source_before, os.fstat(source_fd), source)

        canonical_layer_names = [
            measured_layers[name][0] for name in layer_names
        ]
        canonical_layer_descriptors = [
            {
                "mediaType": "application/vnd.oci.image.layer.v1.tar",
                "digest": diff_id,
                "size": measured_layers[name][1],
            }
            for name, diff_id in zip(layer_names, diff_ids, strict=True)
        ]
        canonical_image_manifest = canonical_json(
            {
                "schemaVersion": 2,
                "mediaType": "application/vnd.oci.image.manifest.v1+json",
                "config": {
                    "mediaType": "application/vnd.oci.image.config.v1+json",
                    "digest": raw_identity.config_id,
                    "size": len(config_bytes),
                },
                "layers": canonical_layer_descriptors,
            }
        )
        canonical_manifest_id = (
            "sha256:" + hashlib.sha256(canonical_image_manifest).hexdigest()
        )
        canonical_manifest_name = (
            "blobs/sha256/"
            + canonical_manifest_id.removeprefix("sha256:")
        )
        canonical_identity = ArchiveIdentity(
            image_id=raw_identity.config_id,
            manifest_id=canonical_manifest_id,
            config_id=raw_identity.config_id,
        )
        canonical_spec = replace(
            spec,
            image_id=canonical_identity.image_id,
            manifest_id=canonical_identity.manifest_id,
            config_id=canonical_identity.config_id,
        )
        canonical_metadata = {
            "index.json": canonical_json(
                {
                    "schemaVersion": 2,
                    "mediaType": "application/vnd.oci.image.index.v1+json",
                    "manifests": [
                        {
                            "mediaType": (
                                "application/vnd.oci.image.manifest.v1+json"
                            ),
                            "digest": canonical_manifest_id,
                            "size": len(canonical_image_manifest),
                        }
                    ],
                }
            ),
            "manifest.json": canonical_json(
                [
                    {
                        "Config": config_name,
                        "RepoTags": None,
                        "Layers": canonical_layer_names,
                    }
                ]
            ),
            "oci-layout": canonical_json({"imageLayoutVersion": "1.0.0"}),
        }
        if canonical_manifest_name in {config_name, *canonical_layer_names}:
            fail("canonical bootstrap manifest collides with runtime content")

        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_CLOEXEC
        if hasattr(os, "O_NOFOLLOW"):
            flags |= os.O_NOFOLLOW
        try:
            output_fd = os.open(output, flags, 0o600)
        except OSError as exc:
            fail(f"cannot create normalized bootstrap archive: {exc}")
        output_before = os.fstat(output_fd)
        output_identity = (output_before.st_dev, output_before.st_ino)
        with os.fdopen(output_fd, "wb") as raw:
            output_fd = -1
            writer = BoundedDigestingWriter(
                raw,
                CAPTURE_ARCHIVE_BYTE_LIMIT,
                "normalized bootstrap image archive",
            )
            os.lseek(source_fd, 0, os.SEEK_SET)
            source_hashing = HashingReader(
                os.fdopen(os.dup(source_fd), "rb")
            )
            copied: set[str] = set()
            seen: set[str] = set()
            folded: set[str] = set()
            try:
                with gzip.GzipFile(
                    filename="",
                    mode="wb",
                    fileobj=writer,
                    compresslevel=9,
                    mtime=0,
                ) as compressed:
                    with tarfile.open(
                        fileobj=compressed,
                        mode="w|",
                        format=tarfile.USTAR_FORMAT,
                    ) as destination:
                        for name in ("blobs", "blobs/sha256"):
                            destination.addfile(
                                deterministic_tar_info(
                                    name,
                                    mode=0o755,
                                    directory=True,
                                )
                            )
                        archive = tarfile.open(
                            fileobj=source_hashing,
                            mode="r|gz",
                        )
                        with archive:
                            for member in archive:
                                validate_archive_name(
                                    member.name,
                                    seen,
                                    folded,
                                )
                                canonical = member.name.rstrip("/")
                                if member.isdir():
                                    continue
                                if not member.isfile():
                                    fail(
                                        "bootstrap Docker-save member is "
                                        f"not a regular file: {canonical}"
                                    )
                                extracted = archive.extractfile(member)
                                if extracted is None:
                                    fail(
                                        "cannot reread bootstrap Docker-save "
                                        f"member: {canonical}"
                                    )
                                if canonical == config_name:
                                    destination.addfile(
                                        deterministic_tar_info(
                                            canonical,
                                            size=member.size,
                                            mode=0o444,
                                        ),
                                        extracted,
                                    )
                                    copied.add(canonical)
                                elif canonical in measured_layers:
                                    output_name, output_size = measured_layers[
                                        canonical
                                    ]
                                    with gzip.GzipFile(
                                        fileobj=extracted,
                                        mode="rb",
                                    ) as layer:
                                        destination.addfile(
                                            deterministic_tar_info(
                                                output_name,
                                                size=output_size,
                                                mode=0o444,
                                            ),
                                            layer,
                                        )
                                        if layer.read(1):
                                            fail(
                                                "bootstrap Docker-save layer "
                                                "grew after measurement"
                                            )
                                    copied.add(canonical)
                                elif canonical in raw_root_metadata:
                                    if extracted.read() \
                                       != raw_root_metadata[canonical]:
                                        fail(
                                            "bootstrap Docker-save root metadata "
                                            f"changed: {canonical}"
                                        )
                                else:
                                    while extracted.read(1024 * 1024):
                                        pass
                        while source_hashing.read(1024 * 1024):
                            pass
                        if copied != {config_name, *layer_names}:
                            fail(
                                "bootstrap Docker-save reachable blobs are "
                                "absent or duplicated during normalization"
                            )
                        destination.addfile(
                            deterministic_tar_info(
                                canonical_manifest_name,
                                size=len(canonical_image_manifest),
                                mode=0o444,
                            ),
                            io.BytesIO(canonical_image_manifest),
                        )
                        for name, mode in (
                            ("index.json", 0o644),
                            ("manifest.json", 0o644),
                            ("oci-layout", 0o444),
                        ):
                            value = canonical_metadata[name]
                            destination.addfile(
                                deterministic_tar_info(
                                    name,
                                    size=len(value),
                                    mode=mode,
                                ),
                                io.BytesIO(value),
                            )
            except (tarfile.TarError, EOFError, OSError) as exc:
                fail(f"cannot normalize bootstrap Docker-save archive: {exc}")
            finally:
                source_hashing.stream.close()
            if source_hashing.digest.hexdigest() != expected_source_sha:
                fail(
                    "bootstrap Docker-save source changed during "
                    "normalization"
                )
            stable_file(source_before, os.fstat(source_fd), source)
            os.fchmod(raw.fileno(), 0o400)
            raw.flush()
            os.fsync(raw.fileno())
            if os.fstat(raw.fileno()).st_size != writer.byte_count:
                fail("normalized bootstrap archive size accounting differs")
            archive_size = writer.byte_count
            archive_sha = writer.hexdigest()

        verified_identity = verify_archive(
            output,
            archive_sha,
            canonical_spec,
            archive_size,
            require_private=True,
        )
        if verified_identity != canonical_identity:
            fail("normalized bootstrap archive identity changed")
        return archive_sha, archive_size, canonical_identity
    except BaseException:
        if output_identity is not None:
            try:
                current = os.lstat(output)
            except FileNotFoundError:
                current = None
            except OSError as exc:
                fail(f"cannot inspect failed bootstrap archive output: {exc}")
            if current is not None:
                if (current.st_dev, current.st_ino) != output_identity \
                   or not stat.S_ISREG(current.st_mode):
                    fail("failed bootstrap archive output identity changed")
                try:
                    os.unlink(output)
                except OSError as exc:
                    fail(f"cannot remove failed bootstrap archive output: {exc}")
        raise
    finally:
        if output_fd >= 0:
            os.close(output_fd)
        os.close(source_fd)


def capture(
    output: Path,
    spec: ImageSpec,
    *,
    require_private: bool = False,
    layout_output: Path | None = None,
    publication_index_runtime: bool = False,
) -> tuple[str, int, ArchiveIdentity | None, str | None]:
    runtime_id = selected_runtime_image_id(
        spec,
        publication_index_runtime,
    )
    verify_local(runtime_id, spec, publication_index_runtime)
    if output.exists() or output.is_symlink():
        fail(f"refusing to replace existing image archive: {output}")
    private_archive = requires_private_archive(spec) or require_private
    normalize_bootstrap = require_private and isinstance(spec, Spec)
    archive_spec = spec
    if private_archive:
        validate_private_output_parent(output.parent)
        save_ref = runtime_id
    else:
        output.parent.mkdir(parents=True, exist_ok=True)
        result = run([DOCKER, "tag", runtime_id, spec.capture_tag])
        if result.returncode != 0:
            fail(f"cannot create fixed capture tag: {result.stderr.decode(errors='replace').strip()}")
        validate_inspect(inspect_image(spec.capture_tag), spec.capture_tag, spec)
        save_ref = spec.capture_tag
    temporary = output.with_name(output.name + ".part")
    if temporary.exists() or temporary.is_symlink():
        fail(f"stale image archive capture temporary exists: {temporary}")
    docker_save_temporary = (
        output.with_name(output.name + ".docker-save")
        if normalize_bootstrap
        else temporary
    )
    if docker_save_temporary != temporary \
       and (
           docker_save_temporary.exists()
           or docker_save_temporary.is_symlink()
       ):
        fail(
            "stale bootstrap Docker-save temporary exists: "
            f"{docker_save_temporary}"
        )
    layout_sha: str | None = None
    docker_save_identity: tuple[int, int] | None = None
    normalized_identity: tuple[int, int] | None = None
    process = subprocess.Popen([DOCKER, "save", save_ref], stdout=subprocess.PIPE)
    try:
        if process.stdout is None:
            fail("docker save stdout is unavailable")
        with process.stdout:
            with docker_save_temporary.open("xb") as raw:
                created = os.fstat(raw.fileno())
                docker_save_identity = (created.st_dev, created.st_ino)
                writer = BoundedDigestingWriter(
                    raw,
                    CAPTURE_ARCHIVE_BYTE_LIMIT,
                    "image archive capture",
                )
                with gzip.GzipFile(
                    filename="",
                    mode="wb",
                    fileobj=writer,
                    mtime=0,
                ) as compressed:
                    while True:
                        block = process.stdout.read(1024 * 1024)
                        if not block:
                            break
                        compressed.write(block)
                raw.flush()
                os.fsync(raw.fileno())
                docker_save_size = writer.byte_count
                docker_save_sha = writer.hexdigest()
        process_status = process.wait()
        if process_status != 0:
            fail(f"docker save failed with status {process_status}")
        if normalize_bootstrap:
            docker_save_temporary.chmod(0o400)
            (
                archive_sha,
                count,
                canonical_identity,
            ) = canonicalize_bootstrap_capture_archive(
                docker_save_temporary,
                temporary,
                docker_save_sha,
                docker_save_size,
                spec,
            )
            archive_spec = replace(
                spec,
                image_id=canonical_identity.image_id,
                manifest_id=canonical_identity.manifest_id,
                config_id=canonical_identity.config_id,
            )
            normalized = os.lstat(temporary)
            normalized_identity = (normalized.st_dev, normalized.st_ino)
            source_after = os.lstat(docker_save_temporary)
            if (source_after.st_dev, source_after.st_ino) \
               != docker_save_identity \
               or not stat.S_ISREG(source_after.st_mode):
                fail("bootstrap Docker-save temporary identity changed")
            os.unlink(docker_save_temporary)
            if docker_save_temporary.exists() \
               or docker_save_temporary.is_symlink():
                fail("bootstrap Docker-save temporary removal failed")
            docker_save_identity = None
        else:
            archive_sha = docker_save_sha
            count = docker_save_size
        if private_archive:
            if not normalize_bootstrap:
                temporary.chmod(0o400)
            verify_archive(
                temporary,
                archive_sha,
                archive_spec,
                count,
                require_private=require_private,
            )
            if layout_output is not None:
                if not require_private or not isinstance(spec, Spec):
                    fail(
                        "pre-publication OCI materialization is restricted "
                        "to a private bootstrap candidate capture"
                    )
                layout_sha = materialize_oci_layout(
                    temporary,
                    archive_sha,
                    count,
                    archive_spec,
                    layout_output,
                )
            rename_noreplace(temporary, output)
            normalized_identity = None
        else:
            os.replace(temporary, output)
            docker_save_identity = None
    except BaseException:
        if process.poll() is None:
            process.kill()
            process.wait()
        for path, identity, label in (
            (
                docker_save_temporary,
                docker_save_identity,
                "Docker-save capture temporary",
            ),
            (
                temporary,
                normalized_identity,
                "normalized bootstrap capture temporary",
            ),
        ):
            if identity is None:
                continue
            try:
                current = os.lstat(path)
            except FileNotFoundError:
                continue
            except OSError as exc:
                fail(f"cannot inspect failed {label}: {exc}")
            if (current.st_dev, current.st_ino) != identity \
               or not stat.S_ISREG(current.st_mode):
                fail(f"failed {label} identity changed")
            try:
                os.unlink(path)
            except OSError as exc:
                fail(f"cannot remove failed {label}: {exc}")
        raise
    identity = verify_archive(
        output,
        archive_sha,
        archive_spec,
        count
        if private_archive
        else None,
        require_private=require_private,
    )
    return archive_sha, count, identity, layout_sha


def add_spec_arguments(
    parser: argparse.ArgumentParser,
    *,
    expected_id_required: bool = True,
) -> None:
    parser.add_argument("--role", required=True)
    parser.add_argument("--expected-id", required=expected_id_required)
    parser.add_argument("--base", required=True)
    parser.add_argument("--dockerfile-sha", required=True)
    parser.add_argument("--recipe-sha")
    parser.add_argument("--dpkg-sha")
    parser.add_argument("--cargo-sha")
    parser.add_argument("--rustc-sha")
    parser.add_argument("--debian-snapshot")
    parser.add_argument("--security-snapshot")
    parser.add_argument("--config-id")
    parser.add_argument("--manifest-id")
    parser.add_argument("--base-manifest-id")
    parser.add_argument("--devcheck-base")
    parser.add_argument("--devcheck-dockerfile-sha")
    parser.add_argument("--devcheck-debian-snapshot")
    parser.add_argument("--devcheck-security-snapshot")
    parser.add_argument("--devcheck-source-date-epoch", type=int)
    parser.add_argument("--bootstrap-image-id")
    parser.add_argument("--bootstrap-manifest-id")
    parser.add_argument("--source-date-epoch", type=int)
    parser.add_argument("--release-helper-sha")
    parser.add_argument("--provenance-helper-sha")
    parser.add_argument("--release-date")
    parser.add_argument("--signing-fingerprint")
    parser.add_argument("--release-public-key-sha")
    parser.add_argument("--release-manifest-sha")
    parser.add_argument("--release-manifest-signature-sha")
    parser.add_argument("--rustc-host-sha")
    parser.add_argument("--cargo-host-sha")
    parser.add_argument("--rust-std-host-sha")
    parser.add_argument("--rust-std-aarch64-darwin-sha")
    parser.add_argument("--rust-std-x86-64-darwin-sha")
    parser.add_argument("--rust-std-aarch64-ios-sha")
    parser.add_argument("--toolchain-tree-sha")
    parser.add_argument("--toolchain-files", type=int)
    parser.add_argument("--toolchain-directories", type=int)
    parser.add_argument("--toolchain-content-bytes", type=int)
    parser.add_argument("--rust-version")


def argument_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)
    local = subparsers.add_parser("verify-local")
    add_spec_arguments(local)
    local.add_argument("--image-ref")
    local.add_argument("--publication-index-runtime", action="store_true")
    discovery = subparsers.add_parser(
        "maintenance-inspect-bootstrap-discovery"
    )
    add_spec_arguments(discovery)
    discovery.add_argument("--image-ref")
    seal = subparsers.add_parser("maintenance-verify-bootstrap-seal")
    add_spec_arguments(seal)
    seal.add_argument("--image-ref")
    seal.add_argument("--discovery-id", required=True)
    seal.add_argument("--discovery-image-ref", required=True)
    load = subparsers.add_parser("verify-load")
    add_spec_arguments(load)
    load.add_argument("--archive", type=Path, required=True)
    load.add_argument("--archive-sha", required=True)
    load.add_argument("--archive-size", type=int)
    load.add_argument("--publication-index-runtime", action="store_true")
    verify = subparsers.add_parser("verify-archive")
    add_spec_arguments(verify)
    verify.add_argument("--archive", type=Path, required=True)
    verify.add_argument("--archive-sha", required=True)
    verify.add_argument("--archive-size", type=int)
    materialize = subparsers.add_parser("materialize-oci-layout")
    add_spec_arguments(materialize)
    materialize.add_argument("--archive", type=Path, required=True)
    materialize.add_argument("--archive-sha", required=True)
    materialize.add_argument("--archive-size", type=int, required=True)
    materialize.add_argument("--output", type=Path, required=True)
    layout_verify = subparsers.add_parser("verify-oci-layout")
    layout_verify.add_argument("--layout", type=Path, required=True)
    layout_verify.add_argument("--layout-sha", required=True)
    normalize = subparsers.add_parser(
        "maintenance-normalize-certified-oci"
    )
    add_spec_arguments(normalize, expected_id_required=False)
    normalize.add_argument("--input", type=Path, required=True)
    normalize.add_argument("--output", type=Path, required=True)
    normalize.add_argument(
        "--bootstrap-layout",
        type=Path,
        required=True,
    )
    publish = subparsers.add_parser("maintenance-rename-noreplace")
    publish.add_argument("--source", type=Path, required=True)
    publish.add_argument("--destination", type=Path, required=True)
    capture_parser = subparsers.add_parser("maintenance-capture")
    add_spec_arguments(capture_parser)
    capture_parser.add_argument("--output", type=Path, required=True)
    capture_parser.add_argument(
        "--publication-index-runtime",
        action="store_true",
    )
    bootstrap_capture = subparsers.add_parser(
        "maintenance-capture-bootstrap-candidate"
    )
    add_spec_arguments(bootstrap_capture)
    bootstrap_capture.add_argument("--output", type=Path, required=True)
    bootstrap_capture.add_argument(
        "--layout-output",
        type=Path,
        required=True,
    )
    estimate = subparsers.add_parser("maintenance-estimate")
    add_spec_arguments(estimate)
    estimate.add_argument("--publication-index-runtime", action="store_true")
    return parser


def main() -> int:
    args = argument_parser().parse_args()
    if args.command == "verify-oci-layout":
        layout_sha = verify_oci_layout(args.layout, args.layout_sha)
        print(f"layout_sha256={layout_sha}")
        return 0
    if args.command == "maintenance-rename-noreplace":
        publish_existing_archive_noreplace(
            args.source,
            args.destination,
        )
        print(f"published={args.destination}")
        return 0
    if args.command == "maintenance-normalize-certified-oci":
        if args.role not in {
            "android-builder",
            "deb-builder",
            "win-helper",
        } \
           or args.expected_id is not None \
           or args.config_id is not None \
           or args.manifest_id is not None:
            fail(
                "certified OCI normalization derives the builder image, "
                "config, and manifest identities from the exact direct export"
            )
        contract = certified_builder_input_from_args(args)
        (
            spec,
            archive_sha,
            archive_size,
            raw_sha,
            raw_size,
        ) = canonicalize_certified_builder_oci_export(
            args.input,
            args.output,
            contract,
            args.bootstrap_layout,
        )
        print(f"image_id={spec.image_id}")
        print(f"manifest_id={spec.manifest_id}")
        print(f"config_id={spec.config_id}")
        print(f"raw_oci_sha256={raw_sha}")
        print(f"raw_oci_bytes={raw_size}")
        print(f"archive={args.output}")
        print(f"sha256={archive_sha}")
        print(f"bytes={archive_size}")
        return 0
    if args.command == "maintenance-inspect-bootstrap-discovery":
        if args.dpkg_sha is not None:
            fail("bootstrap discovery inspection derives rather than accepts a package pin")
        discovery_spec = bootstrap_discovery_spec_from_args(args)
        dpkg_sha256 = inspect_bootstrap_discovery(
            args.image_ref or discovery_spec.image_id,
            discovery_spec,
        )
        print(f"discovery_image_id={discovery_spec.image_id}")
        print(f"dpkg_sha256={dpkg_sha256}")
        return 0
    if args.command == "maintenance-verify-bootstrap-seal":
        discovery_spec = bootstrap_discovery_spec_from_args(args)
        candidate_spec = spec_from_args(args)
        if not isinstance(candidate_spec, Spec):
            fail("bootstrap metadata seal requires a bootstrap candidate specification")
        verify_bootstrap_seal(
            args.discovery_image_ref,
            args.image_ref or candidate_spec.image_id,
            discovery_spec,
            candidate_spec,
        )
        print(
            f"verified bootstrap seal {discovery_spec.image_id} "
            f"-> {candidate_spec.image_id}"
        )
        return 0
    spec = spec_from_args(args)
    if args.command == "verify-local":
        runtime_id = selected_runtime_image_id(
            spec,
            args.publication_index_runtime,
        )
        verify_local(
            args.image_ref or runtime_id,
            spec,
            args.publication_index_runtime,
        )
        print(f"verified {spec.role} {spec.image_id}")
    elif args.command == "verify-load":
        load_archive(
            args.archive,
            args.archive_sha,
            spec,
            args.archive_size,
            args.publication_index_runtime,
        )
        print(f"loaded and verified {spec.role} {spec.image_id}")
    elif args.command == "verify-archive":
        verify_archive(args.archive, args.archive_sha, spec, args.archive_size)
        print(f"verified archive for {spec.role} {spec.image_id}")
    elif args.command == "materialize-oci-layout":
        layout_sha = materialize_oci_layout(
            args.archive,
            args.archive_sha,
            args.archive_size,
            spec,
            args.output,
        )
        print(f"layout_sha256={layout_sha}")
    elif args.command in {
        "maintenance-capture",
        "maintenance-capture-bootstrap-candidate",
    }:
        is_bootstrap_candidate = args.role in {
            "android-builder-bootstrap-candidate",
            "deb-builder-bootstrap-candidate",
            "win-helper-bootstrap-candidate",
        }
        if args.command == "maintenance-capture" and is_bootstrap_candidate:
            fail(
                "bootstrap candidates require their dedicated private "
                "capture operation"
            )
        if args.command == "maintenance-capture-bootstrap-candidate" \
           and not is_bootstrap_candidate:
            fail(
                "bootstrap candidate capture accepts only an explicit "
                "builder-bootstrap-candidate role"
            )
        archive_sha, size, identity, layout_sha = capture(
            args.output,
            spec,
            require_private=(
                args.command
                == "maintenance-capture-bootstrap-candidate"
            ),
            layout_output=(
                args.layout_output
                if args.command
                == "maintenance-capture-bootstrap-candidate"
                else None
            ),
            publication_index_runtime=(
                args.publication_index_runtime
                if args.command == "maintenance-capture"
                else False
            ),
        )
        if args.command == "maintenance-capture-bootstrap-candidate" \
           and identity is None:
            fail("bootstrap candidate archive identity is unavailable")
        if identity is not None:
            print(f"image_id={identity.image_id}")
            print(f"manifest_id={identity.manifest_id}")
            print(f"config_id={identity.config_id}")
        if layout_sha is not None:
            print(f"layout_sha256={layout_sha}")
        print(f"archive={args.output}")
        print(f"sha256={archive_sha}")
        print(f"bytes={size}")
    elif args.command == "maintenance-estimate":
        runtime_id = selected_runtime_image_id(
            spec,
            args.publication_index_runtime,
        )
        payload = inspect_image(runtime_id)
        validate_inspect(
            payload,
            runtime_id,
            spec,
            args.publication_index_runtime,
        )
        size = payload.get("Size")
        if not isinstance(size, int) or size < 0:
            fail("docker inspect returned an invalid image size")
        print(f"image_id={spec.image_id}")
        print(f"uncompressed_content_bytes={size}")
    else:
        fail(f"unsupported command: {args.command}")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except ProvenanceError as exc:
        print(f"offline-image-provenance: {exc}", file=sys.stderr)
        raise SystemExit(1)
