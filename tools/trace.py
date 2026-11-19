#!/usr/bin/env python3
"""Requirement coverage: specs vs. `req:` tags in Rust code, impl/deferred.toml, and impl/plan.md.

Usage:
  trace.py                 One line per milestone, plus totals.
  trace.py next            What /implement works on next: open requirements of the first unfinished
                           milestone (at most 80), or `CLOSE M<n>` for a finished milestone that has
                           no git tag m<n> yet, or `nothing left`. During a parallel batch it leaves
                           out what units in other slots claimed, and prints `WAIT M<n>` when they
                           claimed every open requirement.
  trace.py claim <IDs>     In a slot of a parallel batch (tools/auto.sh): claim the unit's
                           requirements, so units in other slots pick others; exit 1 if another
                           unit holds one of them. A new claim replaces the slot's earlier one.
  trace.py milestone M<n>  Status of one milestone, with its open requirements.
  trace.py <doc ID>        Status of one spec: open, partly covered, and deferred requirements.
  trace.py deferred [R]    Partial and deferred requirements, grouped by reason, or only reason R
                           (e.g. `hardware` lists what waits for a session on a real machine).
  trace.py check           Validate tags, deferrals, and the plan; exit 1 on errors.

Status of a requirement (retired ones are ignored):
  covered   a test carries its tag, and it has no deferral
  partial   a test carries its tag, and a deferral names what can't be checked yet
  deferred  no test yet, and a deferral that isn't `later:` or `after:` (blocked, ref-machine,
            windows, hardware, optional)
  open      everything else, including `later:M<n>` deferrals, which move it to milestone M<n>, and
            `after:<ID>` deferrals, which keep it open in its milestone until it is finished with or
            after requirement <ID>
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
import tomllib
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path

from check_docs import ROOT, load_questions
from spec import Requirement, docs_by_id, requirements

PLAN = ROOT / "impl" / "plan.md"
DEFERRED = ROOT / "impl" / "deferred.toml"
CODE_DIRS = [ROOT / "crates", ROOT / "games", ROOT / "tools"]

REQ_ID = r"(?:ENG|GAME)-[A-Z]{2,5}-\d{3}"
TAG_RE = re.compile(rf"\breq:\s*({REQ_ID}(?:\s*,\s*{REQ_ID})*)")
MILESTONE_RE = re.compile(r"^## (M\d+): (\S.*)$")
LIST_RE = re.compile(r"^(Specs|Requirements):\s*(.*)$")
REASON_RE = re.compile(
    r"^(later:M\d+|after:[A-Z]+(?:-[A-Z]+)*-\d{3}|blocked:Q-\d{3}|ref-machine|windows|hardware|optional)$"
)
OPEN_REASONS = ("later:", "after:")  # deferrals that leave a requirement open
TEXT_WIDTH = 110
NEXT_LIMIT = 80

errors: list[str] = []


def err(where: str, msg: str) -> None:
    errors.append(f"{where}: {msg}")


@dataclass
class Milestone:
    id: str
    title: str
    line: int
    specs: list[str] = field(default_factory=list)
    reqs: list[str] = field(default_factory=list)


@dataclass
class Deferral:
    reason: str
    note: str


def load_plan() -> list[Milestone]:
    if not PLAN.exists():
        err("impl/plan.md", "missing")
        return []
    plan: list[Milestone] = []
    for n, line in enumerate(PLAN.read_text(encoding="utf-8").splitlines(), start=1):
        if m := MILESTONE_RE.match(line):
            if any(p.id == m.group(1) for p in plan):
                err(f"impl/plan.md:{n}", f"duplicate milestone {m.group(1)}")
            plan.append(Milestone(m.group(1), m.group(2), n))
        elif plan and (m := LIST_RE.match(line)):
            items = [x.strip() for x in m.group(2).split(",") if x.strip()]
            (plan[-1].specs if m.group(1) == "Specs" else plan[-1].reqs).extend(items)
    return plan


def load_deferred() -> dict[str, Deferral]:
    if not DEFERRED.exists():
        return {}
    try:
        data = tomllib.loads(DEFERRED.read_text(encoding="utf-8"))
    except tomllib.TOMLDecodeError as e:
        err("impl/deferred.toml", f"invalid TOML: {e}")
        return {}
    out: dict[str, Deferral] = {}
    for rid, entry in data.items():
        if not isinstance(entry, dict) or set(entry) != {"reason", "note"}:
            err("impl/deferred.toml", f"{rid}: entry must be {{ reason = \"…\", note = \"…\" }}")
            continue
        out[rid] = Deferral(str(entry["reason"]), str(entry["note"]))
    return out


def load_tags() -> dict[str, list[str]]:
    """Requirement ID -> locations (path:line) of `req:` tags."""
    tags: dict[str, list[str]] = {}
    for base in CODE_DIRS:
        if not base.exists():
            continue
        for path in sorted(base.rglob("*.rs")):
            if "target" in path.relative_to(ROOT).parts:
                continue
            for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
                for m in TAG_RE.finditer(line):
                    for rid in re.split(r"\s*,\s*", m.group(1)):
                        tags.setdefault(rid, []).append(f"{path.relative_to(ROOT)}:{n}")
    return tags


def git_tags() -> set[str]:
    try:
        out = subprocess.run(["git", "tag", "-l", "m*"], cwd=ROOT, capture_output=True, text=True, check=True)
    except (OSError, subprocess.CalledProcessError):
        return set()
    return set(out.stdout.split())


def claims_dir() -> Path | None:
    """Where units of a parallel batch claim requirements, shared by every worktree of the repository."""
    try:
        out = subprocess.run(
            ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=True,
        )
    except (OSError, subprocess.CalledProcessError):
        return None
    return Path(out.stdout.strip()) / "mudwright" / "claims"


def batch_alive(pid: int) -> bool:
    try:
        os.kill(pid, 0)
    except PermissionError:
        return True
    except OSError:
        return False
    return True


def load_claims(skip: str | None) -> dict[str, str]:
    """Requirement ID -> slot, for the claims of other slots whose batch still runs.

    A claim file is named after its slot and holds `batch <PID of tools/auto.sh>`, then the IDs."""
    d = claims_dir()
    out: dict[str, str] = {}
    if d is None or not d.is_dir():
        return out
    for f in sorted(d.iterdir()):
        if f.name == skip:
            continue
        words = f.read_text(encoding="utf-8").split()
        if len(words) < 2 or words[0] != "batch" or not words[1].isdigit() or not batch_alive(int(words[1])):
            continue
        for rid in words[2:]:
            out[rid] = f.name
    return out


class Trace:
    def __init__(self) -> None:
        self.docs = docs_by_id()
        self.reqs = {k: r for k, r in requirements(self.docs).items() if r.keyword != "RETIRED"}
        self.retired = {k for k, r in requirements(self.docs).items() if r.keyword == "RETIRED"}
        self.plan = load_plan()
        self.deferred = load_deferred()
        self.tags = load_tags()
        self.order = [m.id for m in self.plan]
        self.base: dict[str, str] = {}  # requirement -> milestone from the plan alone
        self.validate_plan()
        self.home = dict(self.base)  # requirement -> milestone after `later:` deferrals
        for rid, d in self.deferred.items():
            if d.reason.startswith("later:") and rid in self.home:
                self.home[rid] = d.reason.removeprefix("later:")

    def validate_plan(self) -> None:
        by_spec: dict[str, str] = {}
        for m in self.plan:
            for s in m.specs:
                if s not in self.docs:
                    err(f"impl/plan.md:{m.line}", f"{m.id} lists unknown spec {s}")
                elif s in by_spec:
                    err(f"impl/plan.md:{m.line}", f"spec {s} is in {by_spec[s]} and {m.id}")
                else:
                    by_spec[s] = m.id
        for rid, r in self.reqs.items():
            if r.doc.id in by_spec:
                self.base[rid] = by_spec[r.doc.id]
        explicit: dict[str, str] = {}
        for m in self.plan:
            for rid in m.reqs:
                if rid not in self.reqs:
                    err(f"impl/plan.md:{m.line}", f"{m.id} lists unknown or retired requirement {rid}")
                elif rid in explicit:
                    err(f"impl/plan.md:{m.line}", f"{rid} is listed in {explicit[rid]} and {m.id}")
                else:
                    explicit[rid] = m.id
                    self.base[rid] = m.id

    def status(self, rid: str) -> str:
        d = self.deferred.get(rid)
        tagged = rid in self.tags
        if d and not d.reason.startswith(OPEN_REASONS):
            return "partial" if tagged else "deferred"
        if d or not tagged:
            return "open"
        return "covered"

    def in_milestone(self, mid: str) -> list[str]:
        """The milestone's requirements: its Specs in their listed order, then other specs by ID."""
        m = next(p for p in self.plan if p.id == mid)

        def key(rid: str) -> tuple[int, str, str]:
            spec = self.reqs[rid].doc.id
            return (m.specs.index(spec) if spec in m.specs else len(m.specs), spec, rid)

        return sorted((rid for rid, home in self.home.items() if home == mid), key=key)

    def counts(self, rids: list[str]) -> Counter:
        return Counter(self.status(r) for r in rids)

    # Output helpers

    def line(self, rid: str) -> str:
        r: Requirement = self.reqs[rid]
        extra = ""
        d = self.deferred.get(rid)
        if d:
            extra = f" [{d.reason}: {d.note}]"
        elif rid in self.tags and self.status(rid) == "open":
            extra = " [tagged]"
        text = r.text if len(r.text) <= TEXT_WIDTH else r.text[: TEXT_WIDTH - 1] + "…"
        return f"{rid} ({r.keyword}) {text}{extra}"


def fmt_counts(c: Counter) -> str:
    return " ".join(f"{k} {c[k]}" for k in ("covered", "partial", "deferred", "open") if c[k])


def cmd_summary(t: Trace) -> None:
    tags = git_tags()
    total: Counter = Counter()
    for m in t.plan:
        rids = t.in_milestone(m.id)
        c = t.counts(rids)
        total += c
        state = "closed" if m.id.lower() in tags else ("done, not closed" if not c["open"] else "in progress")
        if not rids:
            state = "empty"
        print(f"{m.id} {m.title}: {len(rids)} reqs, {fmt_counts(c) or '-'} ({state})")
    print(f"total: {sum(total.values())} reqs, {fmt_counts(total)}")


def cmd_next(t: Trace) -> None:
    tags = git_tags()
    slot = os.environ.get("MUDWRIGHT_SLOT")
    claims = load_claims(skip=slot)
    if slot:
        print(f"slot {slot} of a parallel batch")
    for m in t.plan:
        rids = t.in_milestone(m.id)
        open_ = [r for r in rids if t.status(r) == "open"]
        if open_:
            claimed = [r for r in open_ if r in claims]
            free = [r for r in open_ if r not in claims]
            if not free:
                print(f"WAIT {m.id} {m.title}: units in other slots claimed all {len(open_)} open requirements")
                return
            if claimed:
                print(f"{m.id} {m.title}: {len(free)} open, {len(claimed)} more claimed by units in other slots")
                print(f"Claimed (being built in other slots, not on main yet): {', '.join(claimed)}")
            else:
                print(f"{m.id} {m.title}: {len(open_)} open")
            for r in free[:NEXT_LIMIT]:
                print(t.line(r))
            if len(free) > NEXT_LIMIT:
                print(f"… {len(free) - NEXT_LIMIT} more; `just trace milestone {m.id}` lists all")
            return
        if rids and m.id.lower() not in tags:
            print(f"CLOSE {m.id} {m.title}")
            return
    print("nothing left")


def cmd_claim(t: Trace, ids: list[str]) -> int:
    slot, batch = os.environ.get("MUDWRIGHT_SLOT"), os.environ.get("MUDWRIGHT_BATCH")
    if not slot or not batch:
        print("claim: only units in a slot of a parallel batch claim requirements (MUDWRIGHT_SLOT is unset)")
        return 1
    unknown = [r for r in ids if r not in t.reqs]
    if unknown:
        print(f"claim: unknown or retired requirement {', '.join(unknown)}")
        return 1
    d = claims_dir()
    if d is None:
        print("claim: not in a git repository")
        return 1
    d.mkdir(parents=True, exist_ok=True)
    import fcntl  # Unix only, like the batches; imported here so the other commands run anywhere

    with open(d.parent / "claims.lock", "w", encoding="utf-8") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        taken = load_claims(skip=slot)
        clash = [f"{r} (slot {taken[r]})" for r in ids if r in taken]
        if clash:
            print(f"claim: units in other slots hold {', '.join(clash)}; pick requirements without them")
            return 1
        (d / slot).write_text(f"batch {batch}\n" + "\n".join(ids) + "\n", encoding="utf-8")
    print(f"claim: slot {slot} holds {', '.join(ids)}")
    return 0


def cmd_milestone(t: Trace, mid: str) -> None:
    m = next((m for m in t.plan if m.id == mid), None)
    if not m:
        sys.exit(f"unknown milestone {mid}")
    rids = t.in_milestone(mid)
    print(f"{m.id} {m.title}: {len(rids)} reqs, {fmt_counts(t.counts(rids)) or '-'}")
    for r in rids:
        if t.status(r) == "open":
            print(t.line(r))


def cmd_spec(t: Trace, doc_id: str) -> None:
    rids = sorted(r for r, req in t.reqs.items() if req.doc.id == doc_id)
    if not rids:
        sys.exit(f"no requirements for {doc_id}")
    print(f"{doc_id}: {len(rids)} reqs, {fmt_counts(t.counts(rids))}")
    for state in ("open", "partial", "deferred"):
        for r in rids:
            if t.status(r) == state:
                print(f"{state:8} {t.home.get(r, '--'):4} {t.line(r)}")


def cmd_deferred(t: Trace, reason: str | None) -> None:
    groups: dict[str, list[str]] = {}
    for rid, d in sorted(t.deferred.items()):
        if rid in t.reqs and not d.reason.startswith(OPEN_REASONS):
            key = d.reason.split(":")[0] if d.reason.startswith("blocked:") else d.reason
            groups.setdefault(key, []).append(rid)
    for key in sorted(groups):
        if reason and key != reason:
            continue
        print(f"{key} ({len(groups[key])}):")
        for rid in groups[key]:
            print(f"  {t.status(rid):8} {t.line(rid)}")
    if reason and reason not in groups:
        print(f"nothing deferred as {reason}")


def cmd_check(t: Trace) -> None:
    questions = load_questions()
    milestone_index = {m: i for i, m in enumerate(t.order)}
    for rid, locs in t.tags.items():
        if rid in t.retired:
            err(locs[0], f"tag names retired requirement {rid}")
        elif rid not in t.reqs:
            err(locs[0], f"tag names unknown requirement {rid}")
    for rid, d in t.deferred.items():
        where = f"impl/deferred.toml ({rid})"
        if rid not in t.reqs:
            err(where, "unknown or retired requirement")
            continue
        if not REASON_RE.match(d.reason):
            err(where, f"invalid reason {d.reason!r}")
            continue
        if not d.note.strip():
            err(where, "note is empty")
        if d.reason.startswith("later:"):
            target = d.reason.removeprefix("later:")
            if target not in milestone_index:
                err(where, f"unknown milestone {target}")
            elif rid in t.base and milestone_index[target] <= milestone_index[t.base[rid]]:
                err(where, f"{target} is not after {t.base[rid]}, where the plan puts it")
        elif d.reason.startswith("after:"):
            other = d.reason.removeprefix("after:")
            if other == rid or other not in t.reqs:
                err(where, f"{other} is not another requirement in force")
            else:
                mine, theirs = t.home.get(rid), t.home.get(other)
                if milestone_index.get(theirs, -1) > milestone_index.get(mine, len(t.order)):
                    err(where, f"{other} is built in {theirs}, after {mine}: use later:{theirs}")
        elif d.reason.startswith("blocked:") and d.reason.removeprefix("blocked:") not in questions:
            err(where, f"question {d.reason.removeprefix('blocked:')} is not in docs/open-questions.md")
        elif d.reason == "optional" and t.reqs[rid].keyword != "MAY":
            err(where, "only MAY requirements can be deferred as optional")
    for rid, r in t.reqs.items():
        if r.doc.kind == "engine" and rid not in t.base:
            err(rid, "engine requirement is in no milestone of impl/plan.md")
    if errors:
        print("\n".join(errors), file=sys.stderr)
        sys.exit(1)
    print(f"trace: OK ({len(t.reqs)} reqs, {sum(len(v) for v in t.tags.values())} tags, {len(t.deferred)} deferrals)")


def main() -> int:
    args = sys.argv[1:]
    t = Trace()
    if args == ["check"]:
        cmd_check(t)
        return 0
    if errors:
        print("\n".join(errors) + "\n(run `just trace check`)", file=sys.stderr)
        return 1
    if not args:
        cmd_summary(t)
    elif args == ["next"]:
        cmd_next(t)
    elif len(args) >= 2 and args[0] == "claim":
        return cmd_claim(t, [x for a in args[1:] for x in a.replace(",", " ").split()])
    elif args and args[0] == "deferred" and len(args) <= 2:
        cmd_deferred(t, args[1] if len(args) == 2 else None)
    elif len(args) == 2 and args[0] == "milestone":
        cmd_milestone(t, args[1])
    elif len(args) == 1 and args[0] in t.docs:
        cmd_spec(t, args[0])
    else:
        print(__doc__, file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
