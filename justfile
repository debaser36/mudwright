set shell := ["bash", "-uo", "pipefail", "-c"]

quiet := "tools/quiet.sh"
# Workspace builds and tests turn edit mode on; release builds of a game don't (ENG-ARCH-046).
editor := "--features testgame/editor"
# TEST_SLICE=1/2 runs every second test, from the first; CI spreads the slices over runners.
slice := if env("TEST_SLICE", "") == "" { "" } else { "--partition slice:" + env("TEST_SLICE") }

# List recipes
default:
    @just --list

# --- Docs ---

# Docs checks: Markdown lint, spelling, doc consistency
check: lint spell docs

# Lint Markdown
lint:
    rumdl check .

# Spellcheck
spell:
    typos

# Doc consistency: front matter, IDs, references, links, engine/game boundary, index freshness
docs:
    python3 tools/check_docs.py check

# Regenerate the doc index in docs/README.md from front matter
index:
    python3 tools/check_docs.py index

# Auto-fix lint issues and regenerate the index
fix:
    rumdl check --fix .
    python3 tools/check_docs.py index

# Check external links (needs network)
links:
    lychee --no-progress README.md docs

# --- Reading specs ---

# Headings of a spec with line ranges
outline doc:
    @python3 tools/spec.py outline {{ doc }}

# One section of a spec, e.g. `just section ENG-CORE Command buffer`
section doc +heading:
    @python3 tools/spec.py section {{ doc }} {{ heading }}

# Requirement blocks: IDs, ranges (ENG-CORE-010..015), or a doc ID for all
req +ids:
    @python3 tools/spec.py req {{ ids }}

# Public items of a crate, without bodies
api crate:
    @python3 tools/api.py {{ crate }}

# --- Rust (quiet: nothing on success, at most 60 lines on failure) ---

# Build every crate and target, with the editor
build:
    @{{ quiet }} cargo build --workspace {{ editor }} --all-targets --message-format short

# Type-check every crate and target, or one package's, without building: seconds after an edit
typecheck package="":
    @{{ quiet }} cargo check {{ if package == "" { "--workspace " + editor } else if package == "mudwright" { "-p mudwright --features editor" } else { "-p " + package } }} --all-targets --message-format short

# Run tests: all, or one package's (`just test mudwright-core`)
test package="":
    @{{ quiet }} cargo nextest run {{ if package == "" { "--workspace " + editor } else if package == "mudwright" { "-p mudwright --features editor" } else { "-p " + package } }} {{ slice }} --cargo-quiet --cargo-message-format short --no-fail-fast --no-tests pass --status-level fail --final-status-level fail --failure-output final --success-output never --hide-progress-bar

# Run only the tests that need a display, GPU, or audio device (marked #[ignore = "device: …"]),
# on the simulated GPU and displays of tools/devices.sh; DEVICES=host uses the real ones
test-devices:
    @{{ quiet }} tools/devices.sh cargo nextest run --workspace {{ editor }} --run-ignored only {{ slice }} --cargo-quiet --cargo-message-format short --no-fail-fast --no-tests pass --status-level fail --final-status-level fail --failure-output final --success-output never --hide-progress-bar

# Run any command on the simulated GPU and displays, e.g. `just devices vkcube --c 30`
devices +cmd:
    tools/devices.sh {{ cmd }}

# Fuzz what mods hand the engine for SECONDS per target (ENG-DATA-021, ENG-MOD-024); another
# SEED makes other inputs. TARGETS is `parsers` (TOML, dialogue, conditions and effects),
# `mods` (archives, messages, and asset cooks), or `all`. A failure names the directory that
# keeps its input.
fuzz seconds="600" seed="1" targets="all":
    MUDWRIGHT_FUZZ_SECONDS={{ seconds }} MUDWRIGHT_FUZZ_SEED={{ seed }} cargo nextest run -p mudwright -E 'binary_id(mudwright::fuzz) & {{ if targets == "parsers" { "test(/^parsers::/)" } else if targets == "mods" { "not test(/^parsers::/)" } else if targets == "all" { "all()" } else { error("targets: parsers, mods, or all") } }}' --cargo-quiet --no-fail-fast --success-output final --hide-progress-bar

# Clippy over every crate and target, warnings denied
clippy:
    @{{ quiet }} cargo clippy --workspace {{ editor }} --all-targets --message-format short -- -D warnings

# Format all Rust code
fmt:
    cargo fmt --all

# Free disk space when the disk is over DISK_LIMIT percent used (default 80): delete the
# incremental caches, then `cargo clean` if still over (tools/disk-clean.sh)
disk-clean:
    @tools/disk-clean.sh

# Everything that must pass before a commit (the commit hook runs it); CI runs its two halves
# as jobs of their own
gate: static test
    @echo "gate: ok"

# The gate without the tests: formatting, Clippy, licenses, requirement coverage, and docs
static:
    @{{ quiet }} cargo fmt --all --check
    @just clippy
    @{{ quiet }} cargo deny --log-level error check licenses
    @{{ quiet }} tools/notices.sh --check
    @{{ quiet }} python3 tools/trace.py check
    @{{ quiet }} just check

# Check that every dependency's license is on deny.toml's list
licenses:
    @{{ quiet }} cargo deny --log-level error check licenses

# Rewrite THIRD-PARTY-NOTICES.txt after a dependency or a vendored part changed (tools/notices.sh)
notices:
    @tools/notices.sh

# --- Implementation progress ---

# Requirement coverage: summary, `next`, `milestone M<n>`, a spec ID, `deferred [reason]`, or `check`
trace *args:
    @python3 tools/trace.py {{ args }}

# Wait for the GitHub CI run of a commit (default HEAD); prints failed steps' logs on failure
ci-wait commit="HEAD":
    @tools/ci-wait.sh {{ commit }}

# Run up to N work units headless, each in a fresh Claude session (tools/auto.sh);
# jobs > 1 runs that many at once, each in its own worktree
auto n="1" budget="10" mode="auto" jobs="1":
    tools/auto.sh {{ n }} {{ budget }} {{ mode }} {{ jobs }}

# In a slot of a parallel batch: claim a unit's requirements, so units in other slots pick others
claim +ids:
    @python3 tools/trace.py claim {{ ids }}

# In a slot of a parallel batch: put the slot's commits on top of main, gate them, move main (tools/land.sh)
land *args:
    @tools/land.sh {{ args }}
