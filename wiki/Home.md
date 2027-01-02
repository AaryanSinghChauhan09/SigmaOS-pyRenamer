# SigmaOS-pyRenamer

pyRenamer-style bulk file rename tool for SigmaOS

**Status:** Beta · stability `beta` · rust · GPL-3.0-or-later

## Component Contract

- **Provides:** `bulk-renamer`, `rename-journal`, `sigmaos-pyrenamer`
- **Depends on:** none declared
- **Test evidence:** `11 integration tests green on real temp dirs; clippy --all-targets --all-features -D warnings clean; fmt clean; CLI e2e verified (plan/apply/undo roundtrip)`
- **Next milestone:** Pattern capture groups, preview diff UI, case-insensitive matching

## Overview

A bulk file rename tool — part of the SigmaOS component fleet.

## What it does

- **Pure planning** — `plan` computes renames without touching the filesystem.
- **Rich rename rules** — literal find/replace, prefix/suffix, glob
  include/exclude (comma-separated, `*`/`?`), case transforms
  (`--lower`/`--upper`), whitespace tidy, spaces-to-dashes, trim, sequence
  numbering (`--number`/`--pad`/`--sep`/`--number-pos`), and template mode
  (`{name}` `{stem}` `{ext}` `{i}` `{pad:N}` `{dir}` `{parent}`).
- **Safe apply** — refuses to overwrite existing files, detects duplicate
  targets up front, validates names (no separators, ≤255 bytes), applies
  deepest-path-first, writes a JSON-lines undo journal.
- **Undo** — `undo JOURNAL` reverses every recorded rename newest-first.
- **Recursive mode** — `-r` descends into subdirectories; with `--dirs`,
  descendants of a renamed directory are skipped (they move with the parent,
  so per-child plans would record stale paths).

## CLI

```sh
sigmaos-pyrenamer plan DIR [opts]    # preview renames (no changes)
sigmaos-pyrenamer apply DIR [opts]   # apply + write .pyrenamer-journal
sigmaos-pyrenamer undo JOURNAL       # reverse a journal
```

Options: `--include GLOB --exclude GLOB --find S --replace S --prefix S
--suffix S --pattern G --template T --lower --upper --tidy-spaces
--spaces-to-dashes --trim --number N --pad W --sep S --number-pos pre|suf
-r --dirs --journal PATH`

The journal file is auto-excluded from scans in the target directory.

## Examples

```sh
# photos: IMG_0001.jpg -> holiday-0001.jpg
sigmaos-pyrenamer apply . -r --find "IMG_" --replace "holiday-" --lower --include "*.jpg"

# number all PDFs
sigmaos-pyrenamer apply docs/ --include "*.pdf" --number 1 --pad 3 --number-pos suf

# template rename
sigmaos-pyrenamer apply . --pattern "*.jpg" --template "{dir}-{i}-{stem}.{ext}"

# undo everything
sigmaos-pyrenamer undo .pyrenamer-journal
```

## Development

```sh
cargo build
cargo test
cargo clippy --all-targets --all-features -- -D warnings
cargo fmt --all -- --check
```

## See Also

- `COMPONENT.toml` — component manifest
- `STATUS.md` — implementation status
- SigmaOS fleet registry: `SigmaOS/COMPONENTS.toml`

## Links

- [Repository](https://github.com/AaryanSinghChauhan09/SigmaOS-pyRenamer)
- [README](../README.md) · [AGENTS](../AGENTS.md) · [COMPONENT.toml](../COMPONENT.toml)
- [SigmaOS Fleet Registry](https://github.com/AaryanSinghChauhan09/SigmaOS)
- [SigmaOS Documentation](https://github.com/AaryanSinghChauhan09/SigmaOS/wiki)
