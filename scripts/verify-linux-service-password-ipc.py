#!/usr/bin/env python3
"""A small parser for Rust, with which the test harnesses take single items out of the source."""

from dataclasses import dataclass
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
