# List recipes
default:
    @just --list

# All offline checks: Markdown lint, spelling, doc consistency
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
