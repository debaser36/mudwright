#!/usr/bin/env python3
"""Doc consistency checker and index generator. Rules: docs/conventions.md.

Usage:
  check_docs.py check   Validate all docs; print errors and exit 1 if any.
  check_docs.py index   Regenerate the index table in docs/README.md.
"""

from __future__ import annotations

import re
import sys
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DOCS = ROOT / "docs"
INDEX_FILE = DOCS / "README.md"
QUESTIONS_FILE = DOCS / "open-questions.md"
TEMPLATES = DOCS / "templates"
CONVENTIONS = DOCS / "conventions.md"  # contains example IDs; skipped for reference checks
INDEX_START, INDEX_END = "<!-- index:start -->", "<!-- index:end -->"

SPEC_STATUSES = ("draft", "review", "accepted", "superseded")
ADR_STATUSES = ("proposed", "accepted", "rejected", "superseded")
REQUIRED_KEYS = ("id", "title", "status", "summary", "depends")

# Managed doc directory -> (doc ID pattern, allowed statuses, index heading)
KINDS = {
    "engine": (re.compile(r"ENG-[A-Z]{2,5}"), SPEC_STATUSES, "Engine"),
    "game": (re.compile(r"GAME-[A-Z]{2,5}"), SPEC_STATUSES, "Game"),
    "decisions": (re.compile(r"ADR-\d{4}"), ADR_STATUSES, "Decisions"),
}

REF_RE = re.compile(r"\b(?:(?:ENG|GAME)-[A-Z]{2,5}(?:-\d{3})?|ADR-\d{4}|Q-\d{3})\b")
REQ_START_RE = re.compile(r"^- \*\*(?:ENG|GAME)-")
REQ_DEF_RE = re.compile(
    r"^- \*\*((?:ENG|GAME)-[A-Z]{2,5}-\d{3})\*\* \((MUST|SHOULD|MAY|RETIRED)\): \S"
)
Q_DEF_RE = re.compile(r"^## (Q-\d{3}): \S")
LINK_RE = re.compile(r"\]\(([^)\s]+)")
SCHEME_RE = re.compile(r"^[a-zA-Z][a-zA-Z0-9+.-]*:")

errors: list[str] = []


def err(path: Path, line: int, msg: str) -> None:
    errors.append(f"{path.relative_to(ROOT)}:{line}: {msg}")


@dataclass
class Doc:
    path: Path
    kind: str
    meta: dict[str, str | list[str]]
    lines: list[str]
    body_start: int  # index into lines of the first line after the front matter

    @property
    def id(self) -> str:
        value = self.meta.get("id", "")
        return value if isinstance(value, str) else ""

    def get(self, key: str) -> str:
        value = self.meta.get(key, "")
        return value if isinstance(value, str) else ", ".join(value)


def parse_front_matter(path: Path, lines: list[str]):
    """Parse the restricted front matter format: `key: value` and `key: [a, b]`."""
    if not lines or lines[0].strip() != "---":
        return None, 0
    meta: dict[str, str | list[str]] = {}
    for i, line in enumerate(lines[1:], start=1):
        if line.strip() == "---":
            return meta, i + 1
        m = re.match(r"^([a-z_]+):\s*(.*)$", line)
        if not m:
            err(path, i + 1, f"unparsable front matter line: {line!r}")
            continue
        key, value = m.group(1), m.group(2).strip()
        if value.startswith("[") and value.endswith("]"):
            meta[key] = [v.strip() for v in value[1:-1].split(",") if v.strip()]
        else:
            meta[key] = value.strip("\"'")
    err(path, 1, "front matter is not closed with ---")
    return None, 0


def load_docs() -> list[Doc]:
    docs = []
    for kind in KINDS:
        for path in sorted((DOCS / kind).rglob("*.md")):
            lines = path.read_text(encoding="utf-8").splitlines()
            meta, body_start = parse_front_matter(path, lines)
            if meta is None:
                err(path, 1, "missing front matter (see docs/conventions.md)")
                continue
            docs.append(Doc(path, kind, meta, lines, body_start))
    return docs


def check_metadata(docs: list[Doc]) -> dict[str, Doc]:
    by_id: dict[str, Doc] = {}
    for d in docs:
        id_re, statuses, _ = KINDS[d.kind]
        for key in REQUIRED_KEYS:
            if key not in d.meta:
                err(d.path, 1, f"front matter is missing '{key}'")
        if not id_re.fullmatch(d.id):
            err(d.path, 1, f"id '{d.id}' must match {id_re.pattern} in docs/{d.kind}/")
        elif d.id in by_id:
            err(d.path, 1, f"duplicate doc id {d.id} (also {by_id[d.id].path.relative_to(ROOT)})")
        else:
            by_id[d.id] = d
        if d.kind == "decisions" and d.id and not d.path.name.startswith(f"{d.id}-"):
            err(d.path, 1, f"ADR filename must start with '{d.id}-'")
        status = d.meta.get("status")
        if status not in statuses:
            err(d.path, 1, f"status '{status}' must be one of: {', '.join(statuses)}")
        if status == "superseded" and "superseded_by" not in d.meta:
            err(d.path, 1, "superseded doc needs 'superseded_by'")
        if not isinstance(d.meta.get("depends", []), list):
            err(d.path, 1, "'depends' must be a list, e.g. [ENG-ARCH, ADR-0001] or []")
    return by_id


def check_depends(docs: list[Doc], by_id: dict[str, Doc]) -> None:
    for d in docs:
        depends = d.meta.get("depends", [])
        if not isinstance(depends, list):
            continue
        for dep in depends:
            target = by_id.get(dep)
            if target is None:
                err(d.path, 1, f"depends on unknown doc {dep}")
            elif target.meta.get("status") == "superseded":
                err(d.path, 1, f"depends on superseded {dep}; use {target.get('superseded_by')}")
            elif d.meta.get("status") == "accepted":
                # An accepted ADR may also build on specs in review: its decision stays settled.
                is_adr = str(d.meta.get("id", "")).startswith("ADR-")
                allowed = ("accepted", "review") if is_adr else ("accepted",)
                if target.meta.get("status") not in allowed:
                    err(d.path, 1, f"accepted doc depends on {dep}, which is {target.get('status')}")


def check_requirements(docs: list[Doc]) -> set[str]:
    reqs: dict[str, Path] = {}
    for d in docs:
        strict = d.meta.get("status") in ("review", "accepted")
        current: list | None = None  # [req_id, line, keyword, has_accept]

        def close() -> None:
            if current and strict and current[2] != "RETIRED" and not current[3]:
                err(d.path, current[1], f"{current[0]} has no 'Accept:' criterion")

        for n, line in enumerate(d.lines[d.body_start :], start=d.body_start + 1):
            m = REQ_DEF_RE.match(line)
            if m:
                close()
                req_id, keyword = m.groups()
                current = [req_id, n, keyword, False]
                if d.kind == "decisions":
                    err(d.path, n, "requirements belong in specs, not ADRs")
                elif not req_id.startswith(f"{d.id}-"):
                    err(d.path, n, f"{req_id} must use this doc's prefix {d.id}-")
                if req_id in reqs:
                    err(d.path, n, f"duplicate requirement {req_id} (also {reqs[req_id].relative_to(ROOT)})")
                reqs[req_id] = d.path
            elif REQ_START_RE.match(line):
                err(d.path, n, "malformed requirement; expected '- **ID** (MUST|SHOULD|MAY|RETIRED): text'")
            elif current:
                if line.startswith("  ") and "Accept:" in line:
                    current[3] = True
                elif line.strip() and not line.startswith("  "):
                    close()
                    current = None
        close()
    return set(reqs)


def load_questions() -> set[str]:
    questions: set[str] = set()
    if not QUESTIONS_FILE.exists():
        return questions
    for n, line in enumerate(QUESTIONS_FILE.read_text(encoding="utf-8").splitlines(), start=1):
        m = Q_DEF_RE.match(line)
        if m:
            if m.group(1) in questions:
                err(QUESTIONS_FILE, n, f"duplicate question {m.group(1)}")
            questions.add(m.group(1))
    return questions


def check_references_and_links(known: set[str]) -> None:
    for path in sorted(DOCS.rglob("*.md")):
        if path.is_relative_to(TEMPLATES):
            continue
        in_engine = path.is_relative_to(DOCS / "engine")
        for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
            if path != CONVENTIONS:
                for ref in REF_RE.findall(line):
                    if ref not in known:
                        err(path, n, f"unknown reference {ref}")
                    elif in_engine and ref.startswith("GAME-"):
                        err(path, n, f"engine docs must not reference game docs ({ref})")
            for target in LINK_RE.findall(line):
                if SCHEME_RE.match(target) or target.startswith("#"):
                    continue
                resolved = (path.parent / target.split("#", 1)[0]).resolve()
                if not resolved.exists():
                    err(path, n, f"broken link {target}")
                elif in_engine and resolved.is_relative_to(DOCS / "game"):
                    err(path, n, f"engine docs must not link to game docs ({target})")


def cell(text: str) -> str:
    return text.replace("|", "\\|")


def render_index(docs: list[Doc]) -> str:
    out: list[str] = []
    for kind, (_, _, heading) in KINDS.items():
        group = sorted((d for d in docs if d.kind == kind), key=lambda d: d.id)
        out += ["", f"### {heading}", ""]
        if not group:
            out.append("_None yet._")
            continue
        out += ["| ID | Doc | Status | Summary |", "| --- | --- | --- | --- |"]
        for d in group:
            link = f"[{cell(d.get('title'))}]({d.path.relative_to(DOCS).as_posix()})"
            out.append(f"| {d.id} | {link} | {d.get('status')} | {cell(d.get('summary'))} |")
    return f"{INDEX_START}\n" + "\n".join(out) + f"\n\n{INDEX_END}"


def spliced_index(docs: list[Doc]) -> tuple[str, str]:
    text = INDEX_FILE.read_text(encoding="utf-8")
    start, end = text.find(INDEX_START), text.find(INDEX_END)
    if start < 0 or end < start:
        print(f"{INDEX_FILE.relative_to(ROOT)}: index markers missing", file=sys.stderr)
        sys.exit(1)
    return text, text[:start] + render_index(docs) + text[end + len(INDEX_END) :]


def main() -> int:
    command = sys.argv[1] if len(sys.argv) > 1 else ""
    docs = load_docs()

    if command == "index":
        current, updated = spliced_index(docs)
        if updated != current:
            INDEX_FILE.write_text(updated, encoding="utf-8")
        return 0

    if command != "check":
        print(__doc__, file=sys.stderr)
        return 2

    by_id = check_metadata(docs)
    check_depends(docs, by_id)
    reqs = check_requirements(docs)
    check_references_and_links(set(by_id) | reqs | load_questions())
    current, updated = spliced_index(docs)
    if updated != current:
        err(INDEX_FILE, 1, "index is out of date; run `just index`")

    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"check_docs: OK ({len(docs)} docs, {len(reqs)} requirements)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
