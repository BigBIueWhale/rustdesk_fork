#!/usr/bin/env python3
"""Supplementary source checks for desktop sensitive-password IPC.

The checker lexes Rust tokens and checks named item/function bodies. These checks
cover declarations and source ordering. Native peer identity, administrator
authorization, admission and runtime finality require target-OS execution.
"""

import argparse
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Iterable, Mapping, Sequence


class VerificationError(RuntimeError):
    pass


@dataclass(frozen=True)
class Token:
    kind: str
    text: str
    offset: int


def _quoted_end(source: str, quote: int) -> int:
    escaped = False
    cursor = quote + 1
    while cursor < len(source):
        char = source[cursor]
        if escaped:
            escaped = False
        elif char == "\\":
            escaped = True
        elif char == source[quote]:
            return cursor + 1
        cursor += 1
    raise VerificationError("unterminated Rust quoted literal")


def _raw_string_end(source: str, start: int) -> int | None:
    marker = start
    if source.startswith(("br", "cr"), start):
        marker += 2
    elif source.startswith("r", start):
        marker += 1
    else:
        return None
    hashes = 0
    while marker + hashes < len(source) and source[marker + hashes] == "#":
        hashes += 1
    quote = marker + hashes
    if quote >= len(source) or source[quote] != '"':
        return None
    terminator = '"' + ("#" * hashes)
    end = source.find(terminator, quote + 1)
    if end == -1:
        raise VerificationError("unterminated Rust raw string")
    return end + len(terminator)


def _char_literal_end(source: str, start: int) -> int | None:
    quote = start + 1 if source.startswith("b'", start) else start
    if quote >= len(source) or source[quote] != "'":
        return None
    cursor = quote + 1
    if cursor >= len(source):
        return None
    cursor += 2 if source[cursor] == "\\" else 1
    return cursor + 1 if cursor < len(source) and source[cursor] == "'" else None


def lex_rust(source: str) -> list[Token]:
    """Tokenize stable Rust syntax while making comments/literal contents non-executable."""
    tokens: list[Token] = []
    cursor = 0
    operators = (
        "<<=",
        ">>=",
        "::",
        "=>",
        "->",
        "==",
        "!=",
        "<=",
        ">=",
        "&&",
        "||",
        "..=",
        "..",
        "+=",
        "-=",
        "*=",
        "/=",
        "%=",
        "&=",
        "|=",
        "^=",
        "<<",
        ">>",
    )
    while cursor < len(source):
        char = source[cursor]
        if char.isspace():
            cursor += 1
            continue
        if source.startswith("//", cursor):
            newline = source.find("\n", cursor + 2)
            cursor = len(source) if newline == -1 else newline + 1
            continue
        if source.startswith("/*", cursor):
            depth = 1
            end = cursor + 2
            while end < len(source) and depth:
                if source.startswith("/*", end):
                    depth += 1
                    end += 2
                elif source.startswith("*/", end):
                    depth -= 1
                    end += 2
                else:
                    end += 1
            if depth:
                raise VerificationError("unterminated Rust block comment")
            cursor = end
            continue
        raw_end = _raw_string_end(source, cursor)
        if raw_end is not None:
            tokens.append(Token("literal", source[cursor:raw_end], cursor))
            cursor = raw_end
            continue
        string_quote = cursor + 1 if source.startswith(("b\"", "c\""), cursor) else cursor
        if string_quote < len(source) and source[string_quote] == '"':
            end = _quoted_end(source, string_quote)
            tokens.append(Token("literal", source[cursor:end], cursor))
            cursor = end
            continue
        char_end = _char_literal_end(source, cursor)
        if char_end is not None:
            tokens.append(Token("literal", source[cursor:char_end], cursor))
            cursor = char_end
            continue
        if char.isalpha() or char == "_":
            end = cursor + 1
            while end < len(source) and (source[end].isalnum() or source[end] == "_"):
                end += 1
            tokens.append(Token("identifier", source[cursor:end], cursor))
            cursor = end
            continue
        if char.isdigit():
            end = cursor + 1
            decimal_point_seen = False
            while end < len(source):
                if source[end].isalnum() or source[end] == "_":
                    end += 1
                    continue
                if (
                    source[end] == "."
                    and not decimal_point_seen
                    and end + 1 < len(source)
                    and source[end + 1].isdigit()
                ):
                    decimal_point_seen = True
                    end += 1
                    continue
                break
            tokens.append(Token("literal", source[cursor:end], cursor))
            cursor = end
            continue
        operator = next((item for item in operators if source.startswith(item, cursor)), None)
        if operator is not None:
            tokens.append(Token("punctuation", operator, cursor))
            cursor += len(operator)
            continue
        tokens.append(Token("punctuation", char, cursor))
        cursor += 1
    return tokens


def delimiter_maps(tokens: Sequence[Token]) -> tuple[dict[int, int], dict[int, int | None]]:
    opening_for = {")": "(", "]": "[", "}": "{"}
    stack: list[int] = []
    pairs: dict[int, int] = {}
    brace_parent: dict[int, int | None] = {}
    for index, token in enumerate(tokens):
        brace_parent[index] = next(
            (opening for opening in reversed(stack) if tokens[opening].text == "{"), None
        )
        if token.text in ("(", "[", "{"):
            stack.append(index)
        elif token.text in opening_for:
            if not stack or tokens[stack[-1]].text != opening_for[token.text]:
                raise VerificationError(f"unbalanced Rust delimiter near byte {token.offset}")
            opening = stack.pop()
            pairs[opening] = index
            pairs[index] = opening
    if stack:
        raise VerificationError("unclosed Rust delimiter")
    return pairs, brace_parent


@dataclass(frozen=True)
class OptionalToken:
    text: str


OPTIONAL_COMMA = OptionalToken(",")
PatternToken = str | OptionalToken
TokenPattern = Sequence[PatternToken] | str


def _as_tuple(sequence: TokenPattern) -> tuple[PatternToken, ...]:
    if isinstance(sequence, str):
        return (sequence,)
    return tuple(sequence)


@dataclass(frozen=True)
class Region:
    rust: "RustSource"
    start: int
    end: int
    label: str

    @property
    def values(self) -> list[str]:
        return [token.text for token in self.rust.tokens[self.start : self.end]]

    def positions(self, sequence: TokenPattern) -> list[int]:
        expected = _as_tuple(sequence)
        matches: list[int] = []
        for index in range(self.start, self.end):
            cursor = index
            for part in expected:
                if isinstance(part, OptionalToken):
                    if cursor < self.end and self.rust.tokens[cursor].text == part.text:
                        cursor += 1
                    continue
                if cursor >= self.end or self.rust.tokens[cursor].text != part:
                    break
                cursor += 1
            else:
                matches.append(index)
        return matches

    def require(
        self,
        sequence: TokenPattern,
        label: str,
        *,
        unique: bool = False,
    ) -> int:
        matches = self.positions(sequence)
        if not matches:
            raise VerificationError(f"{self.label}: missing {label}")
        if unique and len(matches) != 1:
            raise VerificationError(
                f"{self.label}: {label} must occur exactly once, found {len(matches)}"
            )
        return matches[0]

    def forbid(self, sequence: TokenPattern, label: str) -> None:
        if self.positions(sequence):
            raise VerificationError(f"{self.label}: forbidden {label}")

    def require_order(
        self, requirements: Sequence[tuple[TokenPattern, str]], *, unique: bool = False
    ) -> list[int]:
        selected: list[int] = []
        previous = self.start - 1
        for sequence, label in requirements:
            matches = self.positions(sequence)
            if unique and len(matches) != 1:
                raise VerificationError(
                    f"{self.label}: {label} must occur exactly once, found {len(matches)}"
                )
            position = next((candidate for candidate in matches if candidate > previous), None)
            if position is None:
                labels = " -> ".join(item_label for _, item_label in requirements)
                raise VerificationError(f"{self.label}: required executable order is {labels}")
            selected.append(position)
            previous = position
        return selected

    def require_identifier_absent(self, names: Iterable[str], label: str) -> None:
        identifiers = {
            token.text
            for token in self.rust.tokens[self.start : self.end]
            if token.kind == "identifier"
        }
        present = sorted(set(names) & identifiers)
        if present:
            raise VerificationError(f"{self.label}: {label}: {', '.join(present)}")


@dataclass(frozen=True)
class RustSource:
    path: str
    text: str
    tokens: tuple[Token, ...]
    pairs: Mapping[int, int]
    brace_parent: Mapping[int, int | None]

    @classmethod
    def parse(cls, path: str, text: str) -> "RustSource":
        tokens = tuple(lex_rust(text))
        pairs, brace_parent = delimiter_maps(tokens)
        return cls(path, text, tokens, pairs, brace_parent)

    def all(self, label: str | None = None) -> Region:
        return Region(self, 0, len(self.tokens), label or self.path)

    def _block_after(self, marker: int, parent: int | None, label: str) -> Region:
        for index in range(marker + 1, len(self.tokens)):
            token = self.tokens[index]
            if token.text == "{" and self.brace_parent[index] == parent:
                return Region(self, index + 1, self.pairs[index], f"{self.path}:{label}")
        raise VerificationError(f"{self.path}: {label} has no structural body")

    def function(self, name: str, *, parent: int | None = None) -> Region:
        regions = self.functions(name, parent=parent)
        if len(regions) != 1:
            raise VerificationError(
                f"{self.path}: expected one function {name} at requested scope, found {len(regions)}"
            )
        return regions[0]

    def functions(self, name: str, *, parent: int | None = None) -> list[Region]:
        matches = [
            index
            for index in range(len(self.tokens) - 1)
            if self.tokens[index].text == "fn"
            and self.tokens[index + 1].text == name
            and self.brace_parent[index] == parent
        ]
        return [self._block_after(index + 1, parent, f"fn {name}") for index in matches]

    def item(self, kind: str, name: str) -> Region:
        matches = [
            index
            for index in range(len(self.tokens) - 1)
            if self.tokens[index].text == kind
            and self.tokens[index + 1].text == name
            and self.brace_parent[index] is None
        ]
        if len(matches) != 1:
            raise VerificationError(
                f"{self.path}: expected one {kind} {name}, found {len(matches)}"
            )
        return self._block_after(matches[0] + 1, None, f"{kind} {name}")

    def impl(self, marker: Sequence[str], label: str) -> Region:
        sequence = tuple(marker)
        matches = self.all().positions(sequence)
        matches = [index for index in matches if self.brace_parent[index] is None]
        if len(matches) != 1:
            raise VerificationError(f"{self.path}: expected one {label}, found {len(matches)}")
        return self._block_after(matches[0] + len(sequence) - 1, None, label)

    def method(self, impl_marker: Sequence[str], method: str, label: str) -> Region:
        impl_region = self.impl(impl_marker, label)
        impl_open = impl_region.start - 1
        return self.function(method, parent=impl_open)


REQUIRED_SOURCES = (
    "src/ipc.rs",
    "src/ipc/password.rs",
    "src/ipc/auth.rs",
    "src/ipc/fs.rs",
    "src/core_main.rs",
    "src/ui_interface.rs",
    "src/flutter_ffi.rs",
    "src/platform/linux.rs",
    "src/platform/windows.rs",
    "src/server.rs",
)


def load_sources(repo: Path) -> dict[str, str]:
    return {
        relative: (repo / relative).read_text(encoding="utf-8") for relative in REQUIRED_SOURCES
    }


def parse_sources(sources: Mapping[str, str]) -> dict[str, RustSource]:
    missing = sorted(set(REQUIRED_SOURCES) - set(sources))
    if missing:
        raise VerificationError(f"missing verifier sources: {', '.join(missing)}")
    return {path: RustSource.parse(path, sources[path]) for path in REQUIRED_SOURCES}


def verify_raw_wire(rust: Mapping[str, RustSource]) -> None:
    password = rust["src/ipc/password.rs"]
    ipc = rust["src/ipc.rs"]
    production_end = password.all().require(("#", "[", "cfg", "(", "test", ")", "]", "mod", "tests"), "test module", unique=True)
    production = Region(password, 0, production_end, "src/ipc/password.rs production")
    production.require_identifier_absent(
        {
            "Bytes",
            "BytesMut",
            "BytesCodec",
            "Deserialize",
            "Framed",
            "Serialize",
            "serde",
            "serde_json",
            "tokio_util",
        },
        "sensitive wire must not expose serde or generic framing identifiers",
    )

    ipc.all().require(
        ("pub", "(", "crate", ")", "const", "UNATTENDED_PASSWORD_MAX_BYTES", ":", "usize", "=", "4096", ";"),
        "fixed password body limit",
        unique=True,
    )
    production.require(
        ("const", "MACOS_AUTHORIZATION_MAX_BYTES", ":", "usize", "=", "1024", ";"),
        "fixed authorization body limit",
        unique=True,
    )
    production.require(
        ("const", "CREDENTIAL_REPLICA_BYTES", ":", "usize", "=", "44", ";"),
        "canonical Linux PRS replica length",
        unique=True,
    )
    production.require(("const", "REQUEST_HEADER_BYTES", ":", "usize", "=", "36", ";"), "36-byte request header", unique=True)
    production.require(("const", "STATUS_FRAME_BYTES", ":", "usize", "=", "32", ";"), "32-byte status frame", unique=True)
    production.require(("const", "ACK_FRAME_BYTES", ":", "usize", "=", "28", ";"), "28-byte acknowledgement frame", unique=True)
    production.require(
        (
            "const",
            "REQUEST_BODY_MAX_BYTES",
            ":",
            "usize",
            "=",
            "UNATTENDED_PASSWORD_MAX_BYTES",
            "+",
            "MACOS_AUTHORIZATION_MAX_BYTES",
            ";",
        ),
        "fixed request-body maximum",
        unique=True,
    )

    header = password.impl(("impl", "SensitiveRequestHeader"), "impl SensitiveRequestHeader")
    header.require_order(
        (
            (("operation_id", ".", "as_bytes", "(", ")", ".", "iter", "(", ")", ".", "all"), "nil UUID rejection"),
            (("password_len", ">", "UNATTENDED_PASSWORD_MAX_BYTES"), "password length bound"),
            (("Password", "if", "self", ".", "authorization_len", "!=", "0"), "password-only auxiliary-data rejection"),
            (("PasswordWithAuthorization", "if", "self", ".", "authorization_len", "==", "0"), "authorization presence check"),
            (("checked_add", "(", "self", ".", "authorization_len", ")"), "overflow-safe body length"),
            (("filter", "(", "|", "total", "|", "*", "total", "<=", "REQUEST_BODY_MAX_BYTES", ")"), "combined body bound"),
        )
    )
    header.require(
        (
            "CredentialSnapshotRequest", "if", "self", ".", "password_len", "!=", "0",
            "||", "self", ".", "authorization_len", "!=", "0",
        ),
        "bodyless credential snapshot request",
        unique=True,
    )
    header.require(
        (
            "CredentialReplica", "if", "self", ".", "authorization_len", "!=", "0",
            "||", "!", "matches", "!", "(", "self", ".", "password_len", ",", "0",
            "|", "CREDENTIAL_REPLICA_BYTES", ")",
        ),
        "empty-or-exact canonical credential replica length",
        unique=True,
    )
    payload_kind = password.item("enum", "SensitivePayloadKind")
    payload_kind.require(("CredentialSnapshotRequest", "=", "3"), "snapshot wire kind", unique=True)
    payload_kind.require(("CredentialReplica", "=", "4"), "replica wire kind", unique=True)
    from_wire = password.method(
        ("impl", "SensitivePayloadKind"), "from_wire", "impl SensitivePayloadKind"
    )
    from_wire.require(("3", "=>", "Ok", "(", "Self", "::", "CredentialSnapshotRequest", ")"), "snapshot kind decode", unique=True)
    from_wire.require(("4", "=>", "Ok", "(", "Self", "::", "CredentialReplica", ")"), "replica kind decode", unique=True)
    encode = password.method(("impl", "SensitiveRequestHeader"), "encode", "impl SensitiveRequestHeader")
    encode.require_order(
        (
            (("bytes", "[", "..", "8", "]", ".", "copy_from_slice", "(", "&", "REQUEST_MAGIC", ")"), "request magic"),
            (("bytes", "[", "8", "]", "=", "PROTOCOL_VERSION"), "request version"),
            (("bytes", "[", "9", "]", "=", "0"), "canonical flags"),
            (("bytes", "[", "10", "]", "=", "self", ".", "kind", "as", "u8"), "payload kind"),
            (("bytes", "[", "11", "]", "=", "0"), "canonical reserved byte"),
            (("bytes", "[", "12", "..", "28", "]", ".", "copy_from_slice", "(", "self", ".", "operation_id", ".", "as_bytes", "(", ")", ")"), "operation UUID"),
            (("password_len", "as", "u32", ")", ".", "to_be_bytes", "(", ")"), "network-order password length"),
            (("authorization_len", "as", "u32", ")", ".", "to_be_bytes", "(", ")"), "network-order authorization length"),
        ),
        unique=True,
    )
    decode = password.method(("impl", "SensitiveRequestHeader"), "decode", "impl SensitiveRequestHeader")
    decode.require_order(
        (
            ((("bytes", "[", "..", "8", "]", "!=", "REQUEST_MAGIC")), "request magic validation"),
            ((("bytes", "[", "8", "]", "!=", "PROTOCOL_VERSION")), "protocol version validation"),
            ((("bytes", "[", "9", "]", "!=", "0", "||", "bytes", "[", "11", "]", "!=", "0")), "canonical flag validation"),
            ((("SensitivePayloadKind", "::", "from_wire", "(", "bytes", "[", "10", "]", ")")), "payload-kind decoding"),
            ((("kind", "!=", "expected_kind")), "endpoint-kind binding"),
            ((("uuid", ".", "copy_from_slice", "(", "&", "bytes", "[", "12", "..", "28", "]", ")")), "operation UUID decoding"),
            ((("Self", "::", "new", "(", "operation_id", ",", "kind", ",", "password_len", ",", "authorization_len", ")")), "validated header construction"),
        )
    )

    fixed_body = password.impl(("impl", "FixedSensitiveBody"), "impl FixedSensitiveBody")
    fixed_body.require_order(
        (
            (("try_reserve_exact", "(", "REQUEST_BODY_MAX_BYTES", ")"), "exact bounded reservation"),
            (("resize", "(", "REQUEST_BODY_MAX_BYTES", ",", "0", ")"), "fixed initialized allocation"),
            (("into_boxed_slice", "(", ")"), "non-growing boxed body"),
        )
    )
    fixed_drop = password.method(("impl", "Drop", "for", "FixedSensitiveBody"), "drop", "impl Drop for FixedSensitiveBody")
    fixed_drop.require(("zeroize_sensitive_bytes", "(", "&", "mut", "self", ".", "bytes", ")"), "body zeroization", unique=True)

    storage_erase = password.method(
        ("impl", "SensitivePasswordStorage"),
        "erase",
        "impl SensitivePasswordStorage",
    )
    storage_erase.require_order(
        (
            (("Origin", "(", "value", ")", "=>", "zeroize_sensitive_string", "(", "value", ")"), "origin-string zeroization"),
            (("Inbound", "{", "bytes", ",", "..", "}", "=>", "zeroize_sensitive_bytes", "(", "bytes", ")"), "inbound-buffer zeroization"),
        ),
        unique=True,
    )
    storage_drop = password.method(
        ("impl", "Drop", "for", "SensitivePasswordStorage"),
        "drop",
        "impl Drop for SensitivePasswordStorage",
    )
    storage_drop.require(("self", ".", "erase", "(", ")"), "storage drop zeroization", unique=True)
    into_password = password.method(
        ("impl", "InboundSensitiveRequest"),
        "into_password",
        "impl InboundSensitiveRequest",
    )
    into_password.require_order(
        (
            (("self", ".", "validate_utf8", "(", ")"), "strict UTF-8 validation"),
            (("zeroize_sensitive_bytes", "(", "&", "mut", "body", ".", "bytes", "[", "password_len", "..", "]", ")"), "non-password tail zeroization"),
            (("std", "::", "mem", "::", "replace", "(", "&", "mut", "body", ".", "bytes", ",", "Box", "::", "new", "(", "[", "]", ")", ")"), "single buffer ownership transfer"),
            (("SensitivePassword", "::", "from_inbound", "(", "bytes", ",", "password_len", ")"), "sensitive wrapper construction"),
        ),
        unique=True,
    )

    receive = password.function("receive_request_unix")
    receive.require_order(
        (
            (("SensitiveStackBytes", "::", "<", "REQUEST_HEADER_BYTES", ">", "::", "zeroed", "(", ")"), "fixed stack header"),
            (("with_deadline", "(", "deadline", ",", "stream", ".", "read_exact", "(", "&", "mut", "header_bytes", ".", "0", ")", ")"), "bounded exact header read"),
            (("SensitiveRequestHeader", "::", "decode", "(", "&", "header_bytes", ".", "0", ",", "expected_kind", ")"), "header validation"),
            (("InboundSensitiveRequest", "::", "allocate", "(", "header", ")"), "post-header bounded allocation"),
            (("with_deadline", "(", "deadline", ",", "stream", ".", "read_exact", "(", "request", ".", "body_mut", "(", ")", ")", ")"), "bounded exact body read"),
            (("request", ".", "validate_utf8", "(", ")"), "password UTF-8 validation"),
            (("SensitiveStackBytes", "::", "<", "1", ">", "::", "zeroed", "(", ")"), "trailing-byte probe"),
            (("if", "read", "!=", "0"), "trailing-byte rejection"),
        ),
        unique=True,
    )
    snapshot_send = password.function("send_credential_snapshot_request_unix")
    snapshot_send.require_order(
        (
            (("SensitiveRequestHeader", "::", "new", "(", "operation_id", ",", "SensitivePayloadKind", "::", "CredentialSnapshotRequest", ",", "0", ",", "0"), "bodyless operation-bound snapshot header"),
            (("remaining_millis", "(", "deadline", ")"), "snapshot deadline preflight"),
            (("with_deadline", "(", "deadline", ",", "stream", ".", "write_all", "(", "&", "header", ")"), "bounded snapshot header write"),
            (("with_deadline", "(", "deadline", ",", "stream", ".", "shutdown", "(", ")", ")"), "snapshot half-close"),
        )
    )
    replica_send = password.function("send_credential_replica_unix")
    replica_send.require_order(
        (
            (("SensitivePayloadKind", "::", "CredentialReplica"), "replica kind"),
            (("replica", ".", "as_bytes", "(", ")", ".", "len", "(", ")"), "validated replica length"),
            (("remaining_millis", "(", "deadline", ")"), "replica deadline preflight"),
            (("with_deadline", "(", "deadline", ",", "stream", ".", "write_all", "(", "&", "header", ")"), "bounded replica header write"),
            (("with_deadline", "(", "deadline", ",", "stream", ".", "write_all", "(", "replica", ".", "as_bytes", "(", ")", ")"), "bounded replica body write"),
            (("with_deadline", "(", "deadline", ",", "stream", ".", "shutdown", "(", ")", ")"), "replica half-close"),
        )
    )
    snapshot_receive = password.function("receive_credential_snapshot_request_unix")
    snapshot_receive.require_order(
        (
            (("receive_request_unix", "(", "stream", ",", "SensitivePayloadKind", "::", "CredentialSnapshotRequest", ",", "deadline"), "kind-bound snapshot receive"),
            (("request", ".", "operation_id", "(", ")"), "snapshot operation UUID"),
        )
    )
    replica_receive = password.function("receive_credential_replica_unix")
    replica_receive.require_order(
        (
            (("receive_request_unix", "(", "stream", ",", "SensitivePayloadKind", "::", "CredentialReplica", ",", "deadline"), "kind-bound replica receive"),
            (("request", ".", "operation_id", "(", ")", "!=", "expected_operation_id"), "replica UUID binding"),
            (("request", ".", "into_password", "(", ")"), "sensitive replica ownership"),
        )
    )
    with_deadline = password.function("with_deadline")
    with_deadline.require(
        ("tokio", "::", "time", "::", "timeout_at", "(", "deadline", ",", "future", ")"),
        "absolute deadline",
        unique=True,
    )
    send = password.function("send_request_unix")
    send.require_order(
        (
            (("SensitiveRequestHeader", "::", "new", "(", "operation_id", ",", "kind"), "validated outbound header"),
            (("remaining_millis", "(", "deadline", ")"), "preflight live deadline"),
            (("with_deadline", "(", "deadline", ",", "stream", ".", "write_all", "(", "&", "header", ")", ")"), "header write"),
            (("with_deadline", "(", "deadline", ",", "stream", ".", "write_all", "(", "password", ".", "as_bytes", "(", ")", ")", ")"), "password write"),
            (("with_deadline", "(", "deadline", ",", "stream", ".", "shutdown", "(", ")", ")"), "bounded write shutdown"),
        )
    )
    send_error = password.item("enum", "UnixSensitivePasswordSendError")
    send_error.require(("NotSent", "(", "hbb_common", "::", "anyhow", "::", "Error", ")"), "pre-send failure class", unique=True)
    send_error.require(("Uncertain", "(", "hbb_common", "::", "anyhow", "::", "Error", ")"), "post-start uncertainty class", unique=True)
    send.require(
        ("map_err", "(", "UnixSensitivePasswordSendError", "::", "NotSent", ")"),
        "preflight NotSent classification",
    )
    send.require(
        ("map_err", "(", "UnixSensitivePasswordSendError", "::", "Uncertain", ")"),
        "started-write uncertainty classification",
    )

    status_encode = password.function("encode_status")
    status_encode.require_order(
        (
            (("bytes", "[", "..", "8", "]", ".", "copy_from_slice", "(", "&", "STATUS_MAGIC", ")"), "status magic"),
            (("bytes", "[", "8", "]", "=", "PROTOCOL_VERSION"), "status version"),
            (("bytes", "[", "9", "]", "=", "0"), "status canonical flags"),
            (("bytes", "[", "10", "]", "=", "status"), "status code"),
            (("bytes", "[", "11", "]", "=", "0"), "status canonical reserved byte"),
            (("bytes", "[", "12", "..", "28", "]", ".", "copy_from_slice", "(", "operation_id", ".", "as_bytes", "(", ")", ")"), "status UUID binding"),
        ),
        unique=True,
    )
    status_decode = password.function("decode_status")
    status_decode.require_order(
        (
            (("bytes", "[", "..", "8", "]", "!=", "STATUS_MAGIC"), "status magic validation"),
            (("bytes", "[", "28", "..", "]", ".", "iter", "(", ")", ".", "any"), "reserved-byte validation"),
            (("bytes", "[", "12", "..", "28", "]", "!=", "expected_operation_id", ".", "as_bytes"), "expected UUID comparison"),
        )
    )
    receive_status = password.function("receive_status_unix")
    receive_status.require_order(
        (
            (("SensitiveStackBytes", "::", "<", "STATUS_FRAME_BYTES", ">", "::", "zeroed"), "fixed status allocation"),
            (("with_deadline", "(", "deadline", ",", "stream", ".", "read_exact"), "bounded status read"),
            (("decode_status", "(", "&", "bytes", ".", "0", ",", "operation_id", ")"), "operation-bound status decode"),
            (("with_deadline", "(", "deadline", ",", "stream", ".", "read"), "bounded trailing-byte probe"),
        )
    )
    send_status = password.function("send_status_unix")
    send_status.require_order(
        (
            (("encode_status", "(", "operation_id", ",", "status", ")"), "canonical status encoding"),
            (("with_deadline", "(", "deadline", ",", "stream", ".", "write_all", "(", "&", "bytes", ")", ")"), "bounded status write"),
            (("with_deadline", "(", "deadline", ",", "stream", ".", "shutdown", "(", ")", ")"), "bounded status shutdown"),
        ),
        unique=True,
    )
    ack_encode = password.function("encode_ack")
    ack_encode.require_order(
        (
            (("bytes", "[", "..", "8", "]", ".", "copy_from_slice", "(", "&", "ACK_MAGIC", ")"), "acknowledgement magic"),
            (("bytes", "[", "8", "]", "=", "PROTOCOL_VERSION"), "acknowledgement version"),
            (("bytes", "[", "12", "..", "28", "]", ".", "copy_from_slice", "(", "operation_id", ".", "as_bytes", "(", ")", ")"), "acknowledgement UUID binding"),
        ),
        unique=True,
    )
    ack_decode = password.function("decode_ack")
    ack_decode.require_order(
        (
            (("bytes", "[", "..", "8", "]", "!=", "ACK_MAGIC"), "acknowledgement magic validation"),
            (("bytes", "[", "8", "]", "!=", "PROTOCOL_VERSION"), "acknowledgement version validation"),
            (("bytes", "[", "9", "..", "12", "]", ".", "iter", "(", ")", ".", "any"), "acknowledgement reserved-byte validation"),
            (("bytes", "[", "12", "..", "28", "]", "!=", "expected_operation_id", ".", "as_bytes"), "acknowledgement UUID validation"),
        )
    )


def verify_mutation_coordinators(rust: Mapping[str, RustSource]) -> None:
    ipc = rust["src/ipc.rs"]
    for name, value in (
        ("PASSWORD_MUTATION_RESULT_BUDGET", "64"),
        ("SERVICE_PASSWORD_IPC_TRANSACTION_BUDGET", "4"),
        ("MAIN_PASSWORD_IPC_TRANSACTION_BUDGET", "16"),
        ("MAIN_IPC_BLOCKING_MUTATION_BUDGET", "1"),
    ):
        ipc.all().require(
            ("const", name, ":", "usize", "=", value, ";"),
            f"fixed {name} capacity",
            unique=True,
        )

    ipc.all().require(
        (
            "pub",
            "const",
            "PASSWORD_MUTATION_RECOVERY_TIMEOUT_SECONDS",
            ":",
            "u64",
            "=",
            "600",
            ";",
        ),
        "exported overall password mutation recovery bound",
        unique=True,
    )
    ipc.all().require(
        (
            "const",
            "PASSWORD_MUTATION_RECOVERY_TIMEOUT",
            ":",
            "std",
            "::",
            "time",
            "::",
            "Duration",
            "=",
            "std",
            "::",
            "time",
            "::",
            "Duration",
            "::",
            "from_secs",
            "(",
            "PASSWORD_MUTATION_RECOVERY_TIMEOUT_SECONDS",
            ")",
            ";",
        ),
        "overall password mutation recovery deadline derivation",
        unique=True,
    )

    for function_name, budget in (
        (
            "try_acquire_service_password_ipc_transaction_slot",
            "SERVICE_PASSWORD_IPC_TRANSACTION_BUDGET",
        ),
        (
            "try_acquire_sensitive_main_ipc_transaction_slot",
            "MAIN_PASSWORD_IPC_TRANSACTION_BUDGET",
        ),
        (
            "try_acquire_main_ipc_blocking_mutation_slot",
            "MAIN_IPC_BLOCKING_MUTATION_BUDGET",
        ),
    ):
        admission = ipc.function(function_name)
        admission.require_order(
            (
                (("Semaphore", "::", "new", "(", budget, ")"), "bounded semaphore construction"),
                (("try_acquire_owned", "(", ")"), "non-waiting admission"),
            )
        )
        admission.forbid(("acquire_owned", "(", ")"), "waiting admission")

    fingerprint = ipc.function("password_mutation_fingerprint")
    fingerprint.require(
        (
            "hmacsha256",
            "::",
            "authenticate",
            "(",
            "value",
            ".",
            "as_bytes",
            "(",
            ")",
            ",",
            "key",
            ")",
        ),
        "keyed password digest",
        unique=True,
    )
    fingerprint_drop = ipc.method(
        ("impl", "Drop", "for", "PasswordMutationFingerprint"),
        "drop",
        "impl Drop for PasswordMutationFingerprint",
    )
    fingerprint_drop.require(("zeroize_sensitive_bytes", "(", "&", "mut", "self", ".", "0", ".", "0", ")"), "digest zeroization", unique=True)
    for ledger_name in ("PasswordMutationLedger", "LinuxPasswordAdmissionLedger"):
        new = ipc.method(("impl", ledger_name), "new", f"impl {ledger_name}")
        new.require(("hmacsha256", "::", "gen_key", "(", ")"), "process-random digest key", unique=True)
        clear = ipc.method(("impl", ledger_name), "clear_sensitive_state", f"impl {ledger_name}")
        clear.require_order(
            (
                (("entries", ".", "clear", "(", ")"), "entry/digest eviction"),
                (("zeroize_sensitive_bytes", "(", "&", "mut", "self", ".", "fingerprint_key", ".", "0", ")"), "digest-key zeroization"),
            ),
            unique=True,
        )
        evict = ipc.method(("impl", ledger_name), "evict_oldest_complete", f"impl {ledger_name}")
        evict.require_order(
            (
                (("Complete", "(", "_", ",", "completed_at", ")"), "terminal-only eviction candidates"),
                (("min_by_key", "(", "|", "(", "_", ",", "completed_at", ")", "|", "*", "completed_at", ")"), "oldest terminal selection"),
                (("entries", ".", "remove", "(", "&", "operation_id", ")"), "selected terminal eviction"),
            )
        )

    valid_id = ipc.function("password_mutation_id_is_valid")
    valid_id.require_order(
        (
            (("operation_id", ".", "len", "(", ")", "==", "PASSWORD_MUTATION_ID_BYTES"), "canonical UUID text length"),
            (("Uuid", "::", "parse_str", "(", "operation_id", ")"), "UUID parse"),
            (("id", ".", "to_string", "(", ")", "==", "operation_id"), "canonical UUID spelling"),
        )
    )

    prepare = ipc.method(("impl", "PasswordMutationCoordinator"), "prepare_if_allowed", "impl PasswordMutationCoordinator")
    prepare.require_order(
        (
            (("password_mutation_id_is_valid", "(", "operation_id", ")"), "operation ID validation"),
            (("ledger", ".", "fingerprint", "(", "value", ")"), "password digest"),
            (("entry", ".", "kind", "!=", "kind", "||", "entry", ".", "fingerprint", "!=", "fingerprint"), "kind/digest replay consistency"),
            (("if", "!", "admission_allowed"), "authority admission gate"),
            (("if", "ledger", ".", "shutting_down"), "shutdown non-admission"),
            (("entries", ".", "len", "(", ")", ">=", "PASSWORD_MUTATION_RESULT_BUDGET"), "ledger capacity bound"),
            (("ledger", ".", "evict_oldest_complete", "(", ")"), "terminal-only capacity reclamation"),
            (("state", ":", "PasswordMutationState", "::", "Prepared"), "prepared admission"),
        )
    )
    acknowledge = ipc.method(("impl", "PasswordMutationCoordinator"), "acknowledge", "impl PasswordMutationCoordinator")
    acknowledge.require_order(
        (
            (("ledger", ".", "fingerprint", "(", "value", ")"), "password digest"),
            (("entry", ".", "kind", "!=", "kind"), "kind consistency"),
            (("entry", ".", "fingerprint", "!=", "fingerprint"), "digest consistency"),
            (("entry", ".", "state", "!=", "PasswordMutationState", "::", "Prepared"), "prepared-only acknowledgement"),
            (("entry", ".", "state", "=", "PasswordMutationState", "::", "Pending"), "pending transition"),
        )
    )
    complete = ipc.method(("impl", "PasswordMutationCoordinator"), "complete", "impl PasswordMutationCoordinator")
    complete.require_order(
        (
            (("entry", ".", "kind", "!=", "kind", "||", "entry", ".", "state", "!=", "PasswordMutationState", "::", "Pending"), "kind/pending consistency"),
            (("entry", ".", "state", "=", "PasswordMutationState", "::", "Complete", "(", "result", ",", "std", "::", "time", "::", "Instant", "::", "now", "(", ")", ")"), "timestamped terminal transition"),
            (("notify_waiters", "(", ")"), "finality notification"),
        )
    )
    fail = ipc.method(("impl", "PasswordMutationCoordinator"), "fail_admitted", "impl PasswordMutationCoordinator")
    fail.require_order(
        (
            (("ledger", ".", "fingerprint", "(", "value", ")"), "failure digest"),
            (("entry", ".", "kind", "!=", "kind"), "failure kind consistency"),
            (("entry", ".", "fingerprint", "!=", "fingerprint"), "failure digest consistency"),
            (("Prepared", "|", "PasswordMutationState", "::", "Pending"), "admitted state restriction"),
            (("Complete", "(", "IpcMutationResult", "::", "InternalFailure", ",", "std", "::", "time", "::", "Instant", "::", "now", "(", ")", OPTIONAL_COMMA, ")"), "timestamped terminal internal failure"),
            (("notify_waiters", "(", ")"), "failure finality notification"),
        )
    )
    status = ipc.method(("impl", "PasswordMutationCoordinator"), "status", "impl PasswordMutationCoordinator")
    status.require_order(
        (
            (("password_mutation_id_is_valid", "(", "operation_id", ")"), "query ID validation"),
            (("filter", "(", "|", "entry", "|", "entry", ".", "kind", "==", "kind", ")"), "query kind isolation"),
            (("password_mutation_status", "(", "entry", ".", "state", ")"), "state projection"),
        )
    )
    begin_mutation = ipc.function("begin_user_owned_password_mutation")
    begin_mutation.require_order(
        (
            (("kind", "=", "PasswordMutationKind", "::", "UserOwned"), "fixed user-owned mutation kind"),
            (("prepare_if_allowed", "(", "&", "operation_id", ",", "kind", ",", "value", ".", "as_str"), "prepare/bind operation"),
            (("if", "!", "preparation", ".", "owns_preparation"), "replay without duplicate worker"),
            (("try_acquire_main_ipc_blocking_mutation_slot", "(", ")"), "single blocking mutation admission"),
            (("fail_admitted", "(", "&", "operation_id", ",", "kind", ",", "value", ".", "as_str"), "capacity failure finalization"),
            (("acknowledge", "(", "&", "operation_id", ",", "kind", ",", "value", ".", "as_str"), "prepared acknowledgement"),
            (("spawn_password_mutation", "(", "operation_id", ".", "clone", "(", ")", ",", "value", ",", "kind", ",", "permit", ")"), "owned commit worker"),
            (("PasswordMutationStatus", "::", "Prepared", ",", "Some", "(", "worker", ")"), "acknowledged begin response"),
        )
    )
    completion_drop = ipc.method(
        ("impl", "Drop", "for", "PasswordMutationCompletion"),
        "drop",
        "impl Drop for PasswordMutationCompletion",
    )
    completion_drop.require(
        ("coordinator", ".", "complete", "(", "&", "self", ".", "operation_id", ",", "self", ".", "kind", ",", "self", ".", "result", ")"),
        "RAII terminal-state recording",
        unique=True,
    )
    worker = ipc.function("spawn_password_mutation")
    worker.require_order(
        (
            (("Arc", "::", "clone", "(", "password_mutations", "(", ")", ")"), "coordinator ownership"),
            (("spawn_blocking", "(", "move", "||", "{"), "dedicated blocking worker"),
            (("let", "_permit", "=", "permit"), "capacity permit ownership"),
            (("result", ":", "IpcMutationResult", "::", "InternalFailure"), "panic/error-safe default"),
            (("Config", "::", "set_permanent_password_persisted", "(", "value", ".", "as_str", "(", ")", ")"), "durable non-replica authority"),
            (("completion", ".", "result", "=", "result"), "RAII final result update"),
        )
    )
    worker.forbid(
        ("set_permanent_password_prs_for_runtime", "("),
        "generic worker runtime-PRS installation",
    )
    worker.forbid(
        ("is_service_owned_server_process", "("),
        "ambient process-role runtime-PRS selection",
    )
    worker.forbid(("service_owned_runtime_replica",), "detached runtime-replica Boolean")

    linux_begin = ipc.method(("impl", "LinuxPasswordAdmissionCoordinator"), "begin", "impl LinuxPasswordAdmissionCoordinator")
    linux_begin.require_order(
        (
            (("ledger", ".", "fingerprint", "(", "value", ")"), "Linux password digest"),
            (("entry", ".", "kind", "!=", "kind", "||", "entry", ".", "fingerprint", "!=", "fingerprint", "||", "entry", ".", "caller", "!=", "*", "caller"), "operation/kind/digest/caller replay binding"),
            (("Authorizing", "|", "LinuxPasswordAdmissionState", "::", "Committing"), "in-flight wait"),
            (("Recoverable", "=>", "{"), "recoverable commit state"),
            (("entry", ".", "state", "=", "LinuxPasswordAdmissionState", "::", "Committing"), "single recovery owner"),
            (("if", "ledger", ".", "shutting_down"), "Linux shutdown non-admission"),
            (("entries", ".", "len", "(", ")", ">=", "PASSWORD_MUTATION_RESULT_BUDGET"), "Linux ledger capacity"),
            (("ledger", ".", "evict_oldest_complete", "(", ")"), "Linux terminal-only capacity reclamation"),
            (("caller", ":", "caller", ".", "clone", "(", ")"), "caller identity retention"),
            (("state", ":", "LinuxPasswordAdmissionState", "::", "Authorizing"), "new authority state"),
        )
    )
    cancel_auth = ipc.method(("impl", "LinuxPasswordAdmissionCoordinator"), "cancel_authorization", "impl LinuxPasswordAdmissionCoordinator")
    cancel_auth.forbid(
        ("LinuxPasswordAdmissionState", "::", "Complete", "(", "IpcMutationResult", "::", "Rejected"),
        "durable replay entry for a denied authorization",
    )
    release = ipc.method(("impl", "LinuxPasswordAdmissionCoordinator"), "release_failed_commit", "impl LinuxPasswordAdmissionCoordinator")
    release.require_order(
        (
            (("entry", ".", "caller", "!=", "*", "caller"), "failed-commit caller binding"),
            (("entry", ".", "state", "!=", "LinuxPasswordAdmissionState", "::", "Committing"), "committing-only release"),
            (("entry", ".", "state", "=", "LinuxPasswordAdmissionState", "::", "Recoverable"), "recoverable transition"),
            (("notify_waiters", "(", ")"), "recovery notification"),
        )
    )
    linux_complete = ipc.method(
        ("impl", "LinuxPasswordAdmissionCoordinator"),
        "complete",
        "impl LinuxPasswordAdmissionCoordinator",
    )
    linux_complete.require_order(
        (
            (("entry", ".", "caller", "!=", "*", "caller"), "completion caller binding"),
            (("Complete", "(", "existing", ",", "_", ")", "=", "entry", ".", "state"), "idempotent terminal replay"),
            (("return", "existing", "==", "result"), "terminal result consistency"),
            (("entry", ".", "state", "!=", "LinuxPasswordAdmissionState", "::", "Committing"), "committing-only completion"),
            (("entry", ".", "state", "=", "LinuxPasswordAdmissionState", "::", "Complete", "(", "result", ",", "std", "::", "time", "::", "Instant", "::", "now", "(", ")", ")"), "timestamped Linux terminal transition"),
            (("notify_waiters", "(", ")"), "Linux finality notification"),
        )
    )

    windows_ledger_new = ipc.method(
        ("impl", "WindowsCredentialOperationLedger"),
        "new",
        "impl WindowsCredentialOperationLedger",
    )
    windows_ledger_new.require(
        ("hmacsha256", "::", "gen_key", "(", ")"),
        "process-random Windows request key",
        unique=True,
    )
    windows_ledger_evict = ipc.method(
        ("impl", "WindowsCredentialOperationLedger"),
        "evict_oldest_complete",
        "impl WindowsCredentialOperationLedger",
    )
    windows_ledger_evict.require_order(
        (
            (("Complete", "(", "_", ",", "completed_at", ")"), "Windows terminal-only eviction candidates"),
            (("Active", "=>", "None"), "Windows live-operation retention"),
            (("min_by_key", "(", "|", "(", "_", ",", "completed_at", ")", "|", "*", "completed_at", ")"), "oldest Windows terminal selection"),
            (("entries", ".", "remove", "(", "&", "operation_id", ")"), "selected Windows terminal eviction"),
        )
    )
    windows_ledger_admit = ipc.method(
        ("impl", "WindowsCredentialOperationLedger"),
        "admit",
        "impl WindowsCredentialOperationLedger",
    )
    windows_ledger_admit.require_order(
        (
            (("self", ".", "shutting_down", "||", "transaction_active"), "Windows shutdown/active transaction non-admission"),
            (("entries", ".", "contains_key", "(", "operation_id", ")"), "Windows duplicate non-admission"),
            (("entries", ".", "len", "(", ")", ">=", "self", ".", "capacity"), "Windows ledger capacity"),
            (("self", ".", "evict_oldest_complete", "(", ")"), "Windows terminal-only capacity reclamation"),
            (("WindowsCredentialOperationState", "::", "Active"), "Windows live admission"),
        )
    )
    windows_ledger_complete = ipc.method(
        ("impl", "WindowsCredentialOperationLedger"),
        "complete",
        "impl WindowsCredentialOperationLedger",
    )
    windows_ledger_complete.require_order(
        (
            (("entry", ".", "state", "!=", "WindowsCredentialOperationState", "::", "Active"), "Windows active-only completion"),
            (("WindowsCredentialOperationState", "::", "Complete", "(", "result", ",", "std", "::", "time", "::", "Instant", "::", "now", "(", ")", ")"), "timestamped Windows terminal transition"),
        )
    )


def verify_windows_password_admission_authority(rust: Mapping[str, RustSource]) -> None:
    ipc = rust["src/ipc.rs"]
    auth = rust["src/ipc/auth.rs"]

    proof_impl = ("impl", "WindowsSensitivePipeClientProof")
    revalidate = auth.method(proof_impl, "revalidate", "impl WindowsSensitivePipeClientProof")
    revalidate.require_order(
        (
            (("windows_named_pipe_client_pid", "(", "pipe", ")"), "stable pipe client PID"),
            (("process", ".", "require_running", "("), "retained process liveness"),
            (("windows_process_creation_time", "("), "same process generation"),
            (("process", ".", "fresh_identity", "(", ")"), "fresh immutable identity"),
            (("process", ".", "live_token_proof", "(", ")"), "fresh process token"),
            (("windows_named_pipe_client_token_proof", "("), "fresh impersonated pipe token"),
            (("windows_sensitive_pipe_security_at_deadline", "("), "fresh endpoint security"),
            (("process_token", "!=", "self", ".", "process_token"), "retained token equality"),
            (("windows_sensitive_auth_deadline_live", "("), "final deadline sample"),
        )
    )
    auth.impl(proof_impl, "impl WindowsSensitivePipeClientProof").forbid(
        ("pub", "(", "crate", ")", "fn", "revalidate"),
        "externally callable detached Windows proof revalidation",
    )

    main_shutdown = ipc.method(
        ("impl", "PasswordMutationCoordinator"),
        "begin_shutdown",
        "impl PasswordMutationCoordinator",
    )
    main_shutdown.require_order(
        (
            (("ledger", ".", "shutting_down", "=", "true"), "main admission stop"),
            (("drop", "(", "ledger", ")"), "main shutdown lock release"),
            (("notify_waiters", "(", ")"), "main shutdown notification"),
        ),
        unique=True,
    )
    main_drain = ipc.method(
        ("impl", "PasswordMutationCoordinator"),
        "drain",
        "impl PasswordMutationCoordinator",
    )
    main_drain.require_order(
        (
            (("notified", "=", "self", ".", "changed", ".", "notified", "(", ")"), "missed-wakeup-safe waiter registration"),
            (("ledger", "=", "self", ".", "ledger", ".", "lock", "(", ")", ".", "unwrap", "(", ")"), "terminal-state snapshot"),
            (("all", "(", "|", "entry", "|", "matches", "!", "(", "entry", ".", "state", ",", "PasswordMutationState", "::", "Complete", "(", "_", ",", "_", ")", ")", ")"), "all-terminal drain condition"),
            (("if", "drained", "{", "return", ";", "}"), "terminal drain exit"),
            (("notified", ".", "await"), "lock-free finality wait"),
        )
    )
    main_clear = ipc.method(
        ("impl", "PasswordMutationCoordinator"),
        "clear_after_transactions_drain",
        "impl PasswordMutationCoordinator",
    )
    main_clear.require_order(
        (
            (("all", "(", "|", "entry", "|", "matches", "!", "(", "entry", ".", "state", ",", "PasswordMutationState", "::", "Complete", "(", "_", ",", "_", ")", ")", ")"), "all-terminal clear invariant"),
            (("std", "::", "process", "::", "abort", "(", ")"), "unresolved main mutation fail-stop"),
            (("ledger", ".", "clear_sensitive_state", "(", ")"), "main ledger zeroization"),
        )
    )
    linux_shutdown = ipc.method(
        ("impl", "LinuxPasswordAdmissionCoordinator"),
        "begin_shutdown",
        "impl LinuxPasswordAdmissionCoordinator",
    )
    linux_shutdown.require_order(
        (
            (("ledger", ".", "shutting_down", "=", "true"), "Linux admission stop"),
            (("drop", "(", "ledger", ")"), "Linux shutdown lock release"),
            (("notify_waiters", "(", ")"), "Linux shutdown notification"),
        ),
        unique=True,
    )


def verify_callers(rust: Mapping[str, RustSource]) -> None:
    core = rust["src/core_main.rs"]
    parser = core.function("password_cli_input")
    parser.require(("Some", "(", '"--password"', ")", "if", "args", ".", "len", "(", ")", "==", "1", "=>", "Ok", "(", "PasswordCliInput", "::", "Terminal", ")"), "exact interactive CLI shape", unique=True)
    parser.require(("Some", "(", '"--password-stdin"', ")", "if", "args", ".", "len", "(", ")", "==", "1", "=>", "Ok", "(", "PasswordCliInput", "::", "Stdin", ")"), "exact stdin CLI shape", unique=True)
    parser.require(("_", "=>", "Err", "(", "PASSWORD_CLI_USAGE", ")"), "all other argv rejection", unique=True)
    parser.forbid(("args", ".", "get", "(", "1", ")"), "positional password argv read")

    stdin = core.function("read_unattended_password_line")
    stdin.require_order(
        (
            (("UNATTENDED_PASSWORD_MAX_BYTES", "+", "2"), "bounded input allocation"),
            (("reader", ".", "take", "(", "(", "crate", "::", "ipc", "::", "UNATTENDED_PASSWORD_MAX_BYTES", "+", "2", ")", "as", "u64", ")"), "bounded reader"),
            (("read_until", "(", "b'\\n'", ",", "&", "mut", "bytes", ".", "0", ")"), "single-line read"),
            (("bytes", ".", "0", ".", "len", "(", ")", ">", "crate", "::", "ipc", "::", "UNATTENDED_PASSWORD_MAX_BYTES"), "post-read length check"),
            (("String", "::", "from_utf8", "(", "std", "::", "mem", "::", "take", "(", "&", "mut", "bytes", ".", "0", ")", ")"), "strict UTF-8 conversion"),
            (("zeroize_sensitive_bytes", "(", "&", "mut", "invalid", ")"), "invalid input erasure"),
        )
    )
    stdin_mode = core.function("read_unattended_password_from_stdin")
    stdin_mode.require(("stdin", ".", "is_terminal", "(", ")"), "redirect-only stdin mode", unique=True)
    prompt = core.function("prompt_unattended_password")
    prompt.require_order(
        (
            (("rpassword", "::", "prompt_password", "(", '"New permanent password: "', ")"), "non-echoing password prompt"),
            (("rpassword", "::", "prompt_password", "(", '"Confirm permanent password: "'), "non-echoing confirmation"),
            (("matches", "=", "password", ".", "constant_time_eq", "(", "&", "confirmation", ")"), "constant-time confirmation comparison"),
            (("confirmation", ".", "zeroize", "(", ")"), "confirmation erasure"),
            (("if", "!", "matches"), "mismatch rejection"),
        )
    )
    cli_set = core.function("set_cli_permanent_password")
    cli_set.require(("ipc", "::", "set_permanent_password_sensitive", "(", "password", ")"), "sensitive IPC caller", unique=True)
    core_main = core.function("core_main")
    core_main.require_order(
        (
            (("matches", "!", "(", "args", "[", "0", "]", ".", "as_str", "(", ")", ",", '"--password"', "|", '"--password-stdin"', ")"), "finite password command dispatch"),
            (("password_cli_input", "(", "&", "args", ")"), "exact argv validation"),
            (("PasswordCliInput", "::", "Terminal", "=>", "prompt_unattended_password", "(", ")"), "interactive safe input"),
            (("PasswordCliInput", "::", "Stdin", "=>", "read_unattended_password_from_stdin", "(", ")"), "redirected safe input"),
            (("set_cli_permanent_password", "(", "password", ")"), "sensitive mutation path"),
        )
    )

    ui = rust["src/ui_interface.rs"].function("set_permanent_password_with_result")
    ui.require_order(
        (
            (("SensitivePassword", "::", "new", "(", "password", ")"), "immediate sensitive wrapper"),
            (("set_permanent_password_sensitive", "(", "password", ")"), "sensitive IPC API"),
        ),
        unique=True,
    )
    ffi = rust["src/flutter_ffi.rs"].function("main_set_permanent_password_with_result")
    ffi.require(("ui_interface", "::", "set_permanent_password_with_result", "(", "password", ")"), "UI authority path", unique=True)

    ipc = rust["src/ipc.rs"]
    dispatch = ipc.function("set_permanent_password_sensitive")
    dispatch.require_order(
        (
            (("validate_unattended_password_value", "(", "&", "v", ")"), "password size validation"),
            (("is_disable_change_permanent_password", "(", ")"), "policy gate"),
            (("can_request_service_owned_unattended_password_change", "(", ")"), "installed service authority selection"),
            (("set_service_owned_unattended_password_sensitive", "(", "v", ")"), "privileged service path"),
            (("user_owned_permanent_password_is_writable", "(", ")", "?"), "fallible user-owned capability query"),
            (("set_user_owned_permanent_password_sensitive", "(", "v", ")"), "user-owned raw path"),
            (("Ok", "(", "PasswordMutationOutcome", "::", "Denied", ")"), "no-authority rejection"),
        )
    )
    dispatch.forbid(("Config", "::", "set_permanent_password"), "caller-side persistence fallback")
    owner_selectors = ipc.functions("can_request_service_owned_unattended_password_change")
    if len(owner_selectors) != 4:
        raise VerificationError(
            "src/ipc.rs: installed-service password owner selector must have exactly four platform definitions"
        )
    installed_selectors = 0
    unsupported_selectors = 0
    for selector in owner_selectors:
        if selector.positions(("crate", "::", "platform", "::", "is_installed", "(", ")")):
            installed_selectors += 1
            selector.require_identifier_absent(
                ("is_root", "is_elevated", "is_daemon", "is_service_running"),
                "authorization or availability fallback in installed ownership selection",
            )
        elif selector.values == ["false"]:
            unsupported_selectors += 1
        else:
            raise VerificationError(
                f"{selector.label}: service-owned password selection is not installation-only"
            )
    if installed_selectors != 3 or unsupported_selectors != 1:
        raise VerificationError(
            "src/ipc.rs: Linux, macOS, and Windows must select service ownership solely from installation state"
        )


def validate_sources(sources: Mapping[str, str]) -> None:
    rust = parse_sources(sources)
    for path in (
        "src/ipc.rs",
        "src/ipc/password.rs",
        "src/ipc/auth.rs",
        "src/ipc/fs.rs",
        "src/core_main.rs",
        "src/ui_interface.rs",
        "src/platform/linux.rs",
        "src/platform/windows.rs",
        "src/server.rs",
    ):
        critical = rust[path].all()
        critical.forbid(("if", "false"), "statically dead if branch in security-critical source")
        critical.forbid(("while", "false"), "statically dead loop in security-critical source")
        critical.forbid(
            ("#", "[", "cfg", "(", "any", "(", ")", ")", "]"),
            "statically dead cfg fixture in security-critical source",
        )
    verify_raw_wire(rust)
    verify_mutation_coordinators(rust)
    verify_windows_password_admission_authority(rust)
    verify_callers(rust)


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Check desktop raw sensitive-password IPC source invariants."
    )
    parser.add_argument("--repo", default=".", help="repository root")
    args = parser.parse_args()
    try:
        sources = load_sources(Path(args.repo))
        validate_sources(sources)
    except (OSError, UnicodeError, VerificationError) as exc:
        print(f"verify-linux-service-password-ipc: FAIL: {exc}", file=sys.stderr)
        return 1
    print("verify-linux-service-password-ipc: source checks passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
