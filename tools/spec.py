#!/usr/bin/env python3
"""Read slices of specs instead of whole docs.

Usage:
  spec.py outline <doc ID>             Headings with line ranges, for Read with offset/limit.
  spec.py section <doc ID> <heading>   One section, up to the next heading of the same or higher level.
  spec.py req <ID|range|doc ID>...     Requirement blocks: ENG-CORE-003, ENG-CORE-010..015, or ENG-CORE for all.
"""

from __future__ import annotations

import re
import sys
from dataclasses import dataclass

from check_docs import REQ_DEF_RE, ROOT, Doc, load_docs

HEADING_RE = re.compile(r"^(#{1,6}) (.+)$")
RANGE_RE = re.compile(r"^((?:ENG|GAME)-[A-Z]{2,5})-(\d{3})\.\.(?:(?:ENG|GAME)-[A-Z]{2,5}-)?(\d{3})$")


@dataclass
class Requirement:
    id: str
    keyword: str  # MUST, SHOULD, MAY, RETIRED
    doc: Doc
    line: int  # 1-based line of the definition
    lines: list[str]  # definition line plus its indented sub-bullets

    @property
    def text(self) -> str:
        """The requirement statement without its ID and keyword."""
        return self.lines[0].split("): ", 1)[1]


def docs_by_id() -> dict[str, Doc]:
    return {d.id: d for d in load_docs()}


def requirements(docs: dict[str, Doc] | None = None) -> dict[str, Requirement]:
    reqs: dict[str, Requirement] = {}
    for d in (docs or docs_by_id()).values():
        current: Requirement | None = None
        for n, line in enumerate(d.lines[d.body_start :], start=d.body_start + 1):
            m = REQ_DEF_RE.match(line)
            if m:
                current = Requirement(m.group(1), m.group(2), d, n, [line])
                reqs[current.id] = current
            elif current and line.startswith("  "):
                current.lines.append(line)
            elif current and line.strip():
                current = None
    return reqs


def headings(d: Doc) -> list[tuple[int, int, str]]:
    """(1-based line, level, title) of every heading outside code fences."""
    out, fenced = [], False
    for n, line in enumerate(d.lines, start=1):
        if line.startswith("```"):
            fenced = not fenced
        elif not fenced and n > d.body_start and (m := HEADING_RE.match(line)):
            out.append((n, len(m.group(1)), m.group(2).strip()))
    return out


def section_end(d: Doc, hs: list[tuple[int, int, str]], i: int) -> int:
    level = hs[i][1]
    for n, lvl, _ in hs[i + 1 :]:
        if lvl <= level:
            return n - 1
    return len(d.lines)


def need_doc(docs: dict[str, Doc], doc_id: str) -> Doc:
    if doc_id not in docs:
        sys.exit(f"unknown doc ID {doc_id}")
    return docs[doc_id]


def cmd_outline(doc_id: str) -> None:
    docs = docs_by_id()
    d = need_doc(docs, doc_id)
    hs = headings(d)
    print(f"{d.path.relative_to(ROOT)} ({len(d.lines)} lines)")
    for i, (n, level, title) in enumerate(hs):
        print(f"{n:>4}-{section_end(d, hs, i):<4} {'  ' * (level - 2)}{title}")


def cmd_section(doc_id: str, title: str) -> None:
    d = need_doc(docs_by_id(), doc_id)
    hs = headings(d)
    matches = [i for i, h in enumerate(hs) if h[2].lower() == title.lower()]
    if not matches:
        matches = [i for i, h in enumerate(hs) if title.lower() in h[2].lower()]
    if len(matches) != 1:
        found = ", ".join(hs[i][2] for i in matches) or "none"
        sys.exit(f"heading {title!r} must match exactly one heading in {doc_id}; matches: {found}")
    i = matches[0]
    print("\n".join(d.lines[hs[i][0] - 1 : section_end(d, hs, i)]).rstrip())


def expand(args: list[str], reqs: dict[str, Requirement]) -> list[str]:
    ids: list[str] = []
    for a in args:
        if m := RANGE_RE.match(a):
            prefix, lo, hi = m.group(1), int(m.group(2)), int(m.group(3))
            ids += [f"{prefix}-{k:03d}" for k in range(lo, hi + 1) if f"{prefix}-{k:03d}" in reqs]
        elif a in reqs:
            ids.append(a)
        elif any(r.doc.id == a for r in reqs.values()):
            ids += sorted(r.id for r in reqs.values() if r.doc.id == a)
        else:
            sys.exit(f"unknown requirement, range, or doc ID: {a}")
    return ids


def cmd_req(args: list[str]) -> None:
    reqs = requirements()
    for rid in expand(args, reqs):
        print("\n".join(reqs[rid].lines))


def main() -> int:
    args = sys.argv[1:]
    if len(args) == 2 and args[0] == "outline":
        cmd_outline(args[1])
    elif len(args) >= 3 and args[0] == "section":
        cmd_section(args[1], " ".join(args[2:]))
    elif len(args) >= 2 and args[0] == "req":
        cmd_req(args[1:])
    else:
        print(__doc__, file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
