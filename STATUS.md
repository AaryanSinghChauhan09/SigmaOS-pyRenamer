# STATUS — SigmaOS-pyRenamer

**State:** Implemented (Beta)

## Implemented

- Directory scanner: non-recursive + `-r` recursive (dirs included when
  `--dirs`), deterministic sorted order.
- Rename rules engine (`RenameRules` → `transform_name`):
  - include/exclude globs (comma-separated; `*` does not cross `/`, `?` one char)
  - literal find/replace, prefix, suffix
  - `--lower`/`--upper`, `--tidy-spaces`, `--spaces-to-dashes`, `--trim`
  - sequence numbering (start/pad/sep/prefix|suffix-of-stem)
  - template mode `{name}{stem}{ext}{i}{pad:N}{dir}{parent}`
- `plan()` — pure, returns `Vec<RenamePlan>`; duplicate-target detection,
  name validation (empty/separator/>255B).
- `apply()` — conflict check per file, deepest-path-first ordering,
  JSON-lines journal (hand-rolled escape, no serde dep), partial-progress
  semantics documented.
- `undo()` — newest-first replay, journal truncation on success, bad-line
  errors.
- Descendant-of-renamed-dir skip in recursive `--dirs` mode.
- CLI: `plan`, `apply`, `undo`, `--help`; journal auto-excluded from scans.

## Tests

- 11 integration tests on real temp dirs: glob semantics, plan purity,
  apply+undo roundtrip, conflict abort, suffix numbering order, template
  vars, whitespace cleanup, invalid-name rejection, duplicate-target
  rejection, recursive/dirs behavior, missing-dir error.
- `cargo clippy --all-targets --all-features -- -D warnings` clean;
  `cargo fmt --check` clean.

## Known limits

- `{pattern}` is accepted but not yet used for capture-group expansion —
  template mode applies to all scanned files.
- No dry-run confirmation prompt (plan output is the preview; apply is
  explicit).
- Journal is per-directory default `.pyrenamer-journal`; cross-run merges
  append to the same file.
- Undo of a partially-failed apply restores what was journaled; files
  renamed before the conflict stay renamed until undo.
