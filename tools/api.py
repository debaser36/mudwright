#!/usr/bin/env python3
"""Print a crate's public items, one line each, without bodies.

Usage: api.py <crate directory name under crates/ or games/>

Shows `pub` items (fn, struct, enum, trait, type, const, static, mod, use, macro) with
their file and line, and the `impl` line they sit in. Use it to learn a lower crate's API
without reading its source.
"""

from __future__ import annotations

import re
import sys

from check_docs import ROOT

PUB_RE = re.compile(r"^\s*pub(?:\((?!crate|super|self|in)[^)]*\))? +(?:(?:unsafe|async|const|extern \"C\") +)*(fn|struct|enum|trait|type|const|static|mod|use|macro)\b")
IMPL_RE = re.compile(r"^(?:unsafe )?impl\b")


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    name = sys.argv[1]
    src = next((p / "src" for p in (ROOT / "crates" / name, ROOT / "games" / name) if p.exists()), None)
    if src is None:
        sys.exit(f"no crate directory crates/{name} or games/{name}")
    for path in sorted(src.rglob("*.rs")):
        printed_file = False
        impl_line: str | None = None
        for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
            if IMPL_RE.match(line):
                impl_line = line.rstrip(" {")
                continue
            if line.startswith("}"):
                impl_line = None
            if not PUB_RE.match(line):
                continue
            if not printed_file:
                print(f"{path.relative_to(ROOT)}")
                printed_file = True
            if impl_line:
                print(f"  {impl_line}")
                impl_line = ""  # print each impl header once
            sig = line.strip().rstrip("{").rstrip()
            print(f"  {n:>4} {sig}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
