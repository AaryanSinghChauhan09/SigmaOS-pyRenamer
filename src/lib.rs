//! SigmaOS-pyRenamer — bulk file rename engine.
//!
//! Scans a directory (optionally recursive), computes rename plans via
//! find/replace, prefix/suffix, glob+template, case transforms, whitespace
//! cleanup, and sequence numbering, then applies them with conflict
//! detection and a JSON-lines undo journal.
//!
//! Safety model:
//! - `plan()` is pure — no filesystem mutation.
//! - `apply()` refuses to overwrite existing files and writes a journal.
//! - `undo()` replays the journal in reverse.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Errors raised by the renamer.
#[derive(Debug, Clone, PartialEq)]
pub enum RenameError {
    /// I/O failure.
    Io(String),
    /// Computed name is invalid (empty, too long, contains separator).
    InvalidName {
        /// Offending file name.
        name: String,
        /// Why it was rejected.
        reason: &'static str,
    },
    /// Target path already exists.
    Conflict {
        /// Source path.
        from: PathBuf,
        /// Existing target path.
        to: PathBuf,
    },
    /// Two planned renames target the same destination.
    DuplicateTarget {
        /// Conflicting destination.
        to: PathBuf,
    },
    /// Journal line could not be parsed.
    BadJournal {
        /// Line number (1-based).
        line: usize,
        /// Parse error.
        msg: String,
    },
}

impl fmt::Display for RenameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RenameError::Io(m) => write!(f, "io: {m}"),
            RenameError::InvalidName { name, reason } => {
                write!(f, "invalid name {name:?}: {reason}")
            }
            RenameError::Conflict { from, to } => {
                write!(f, "conflict: {} -> {} exists", from.display(), to.display())
            }
            RenameError::DuplicateTarget { to } => {
                write!(f, "duplicate target: {}", to.display())
            }
            RenameError::BadJournal { line, msg } => {
                write!(f, "journal line {line}: {msg}")
            }
        }
    }
}

impl std::error::Error for RenameError {}

/// A single planned rename.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamePlan {
    /// Source path (file or directory).
    pub from: PathBuf,
    /// Destination path.
    pub to: PathBuf,
    /// Old file name for display.
    pub old_name: String,
    /// New file name for display.
    pub new_name: String,
}

/// Rename rules applied in order to each candidate name.
#[derive(Debug, Clone, Default)]
pub struct RenameRules {
    /// Only process names matching this glob (`*` `?`); empty = all.
    pub include_glob: String,
    /// Skip names matching this glob.
    pub exclude_glob: String,
    /// Literal find substring (case-sensitive).
    pub find: String,
    /// Replacement for `find`.
    pub replace: String,
    /// Prefix to prepend.
    pub prefix: String,
    /// Suffix to append (before extension handling? after — applied last).
    pub suffix: String,
    /// Glob pattern matched against the full file name.
    pub pattern: String,
    /// Template for pattern mode: `{name}` `{ext}` `{dir}` `{i}` `{parent}`.
    pub template: String,
    /// Lowercase the result.
    pub lower: bool,
    /// Uppercase the result.
    pub upper: bool,
    /// Collapse whitespace runs to single spaces and trim.
    pub tidy_spaces: bool,
    /// Replace spaces with dashes.
    pub spaces_to_dashes: bool,
    /// Strip leading/trailing whitespace and dots.
    pub trim: bool,
    /// Sequence numbering: start value.
    pub number_start: Option<u64>,
    /// Sequence numbering: zero-pad width.
    pub number_pad: usize,
    /// Sequence numbering: separator before number (default `_`).
    pub number_sep: String,
    /// Sequence numbering: insert position — "prefix" or "suffix".
    pub number_pos: NumberPos,
    /// Recurse into subdirectories.
    pub recursive: bool,
    /// Only process files (skip directories) — default true.
    pub files_only: bool,
    /// Parent directory name used by `{dir}`/`{parent}` template vars.
    pub current_dir_name: Option<String>,
}

/// Where the sequence number goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NumberPos {
    /// Before the base name: `001-name`.
    #[default]
    Prefix,
    /// After the base name, before extension: `name-001`.
    Suffix,
}

impl RenameRules {
    /// True if any transformation rule is active.
    pub fn has_transform(&self) -> bool {
        !(self.find.is_empty()
            && self.replace.is_empty()
            && self.prefix.is_empty()
            && self.suffix.is_empty()
            && self.pattern.is_empty()
            && !self.lower
            && !self.upper
            && !self.tidy_spaces
            && !self.spaces_to_dashes
            && !self.trim
            && self.number_start.is_none()
            && (self.pattern.is_empty() || self.template.is_empty()))
    }
}

// ── glob matching ─────────────────────────────────────────────────────────

/// Minimal glob matcher: `*` (any run), `?` (one char). Case-sensitive.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    glob_rec(&p, &t)
}

fn glob_rec(p: &[char], t: &[char]) -> bool {
    if p.is_empty() {
        return t.is_empty();
    }
    match p[0] {
        '*' => {
            // collapse consecutive stars
            let mut i = 0;
            while i < p.len() && p[i] == '*' {
                i += 1;
            }
            if i == p.len() {
                return true;
            }
            // '*' does not cross '/'
            let limit = t.iter().position(|&c| c == '/').unwrap_or(t.len());
            for k in 0..=limit {
                if glob_rec(&p[i..], &t[k..]) {
                    return true;
                }
            }
            false
        }
        '?' => !t.is_empty() && glob_rec(&p[1..], &t[1..]),
        c => !t.is_empty() && t[0] == c && glob_rec(&p[1..], &t[1..]),
    }
}

// ── name transformation ───────────────────────────────────────────────────

/// Split a file name into (stem, extension). `.hidden` files have no ext.
fn split_ext(name: &str) -> (&str, &str) {
    if let Some(dot) = name.rfind('.') {
        if dot > 0 {
            return (&name[..dot], &name[dot..]);
        }
    }
    (name, "")
}

/// Apply all `RenameRules` to a single file name.
/// `index` is the 0-based sequence position for numbering.
pub fn transform_name(name: &str, rules: &RenameRules, index: usize) -> String {
    let mut base = name.to_string();

    // include/exclude globs apply to the *original* name, handled by caller.

    // pattern + template mode
    if !rules.pattern.is_empty() && !rules.template.is_empty() {
        base = apply_template(name, &rules.pattern, &rules.template, index, rules);
    } else {
        // literal find/replace on full name
        if !rules.find.is_empty() {
            base = base.replace(&rules.find, &rules.replace);
        }
        // prefix/suffix on the whole name (before case ops)
        if !rules.prefix.is_empty() {
            base = format!("{}{}", rules.prefix, base);
        }
        if !rules.suffix.is_empty() {
            base = format!("{}{}", base, rules.suffix);
        }
        // case transforms
        if rules.lower {
            base = base.to_lowercase();
        }
        if rules.upper {
            base = base.to_uppercase();
        }
        // whitespace tidy
        if rules.tidy_spaces {
            base = base.split_whitespace().collect::<Vec<_>>().join(" ");
        }
        if rules.spaces_to_dashes {
            base = base.replace(' ', "-");
        }
        if rules.trim {
            base = base.trim().trim_start_matches('.').trim_end().to_string();
        }
    }

    // sequence numbering applies to the stem
    if let Some(start) = rules.number_start {
        let n = start + index as u64;
        let num = format!("{:0width$}", n, width = rules.number_pad.max(1));
        let sep = if rules.number_sep.is_empty() {
            "_".to_string()
        } else {
            rules.number_sep.clone()
        };
        let (stem, ext) = split_ext(&base);
        base = match rules.number_pos {
            NumberPos::Prefix => format!("{num}{sep}{stem}{ext}"),
            NumberPos::Suffix => format!("{stem}{sep}{num}{ext}"),
        };
    }

    base
}

/// Template expansion for pattern mode.
/// `{name}` = full name, `{stem}` = name without ext, `{ext}` = extension
/// without dot, `{i}` = 1-based index, `{pad:N}` = zero-padded index,
/// `{dir}` = parent dir name, `{parent}` = same as `{dir}`.
fn apply_template(
    name: &str,
    pattern: &str,
    template: &str,
    index: usize,
    rules: &RenameRules,
) -> String {
    let _ = pattern; // pattern reserved for future capture groups
    let (stem, ext_with_dot) = split_ext(name);
    let ext = ext_with_dot.trim_start_matches('.');
    let dir = rules.current_dir_name.clone().unwrap_or_default();
    let mut out = template.to_string();
    out = out.replace("{name}", name);
    out = out.replace("{stem}", stem);
    out = out.replace("{ext}", ext);
    out = out.replace("{i}", &(index + 1).to_string());
    out = out.replace("{dir}", &dir);
    out = out.replace("{parent}", &dir);
    // {pad:N}
    if let Some(pos) = out.find("{pad:") {
        if let Some(end) = out[pos..].find('}') {
            let width: usize = out[pos + 5..pos + end].parse().unwrap_or(3);
            let padded = format!("{:0width$}", index + 1, width = width);
            out.replace_range(pos..pos + end + 1, &padded);
        }
    }
    out
}

// ── planning ──────────────────────────────────────────────────────────────

/// Collect candidate paths under `dir` per `rules` (sorted, deterministic).
pub fn collect_candidates(dir: &Path, rules: &RenameRules) -> Result<Vec<PathBuf>, RenameError> {
    let mut out = Vec::new();
    if rules.recursive {
        collect_recursive(dir, &mut out)?;
    } else {
        let rd =
            fs::read_dir(dir).map_err(|e| RenameError::Io(format!("{}: {e}", dir.display())))?;
        for e in rd {
            let e = e.map_err(|e| RenameError::Io(e.to_string()))?;
            out.push(e.path());
        }
    }
    out.sort();
    Ok(out)
}

fn collect_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), RenameError> {
    let rd = fs::read_dir(dir).map_err(|e| RenameError::Io(format!("{}: {e}", dir.display())))?;
    for e in rd {
        let e = e.map_err(|e| RenameError::Io(e.to_string()))?;
        let p = e.path();
        out.push(p.clone());
        if p.is_dir() {
            collect_recursive(&p, out)?;
        }
    }
    Ok(())
}

/// A name passes the include/exclude globs (comma-separated lists allowed).
fn passes_globs(name: &str, rules: &RenameRules) -> bool {
    if !rules.include_glob.is_empty() && !rules.include_glob.split(',').any(|g| glob_match(g, name))
    {
        return false;
    }
    if !rules.exclude_glob.is_empty() && rules.exclude_glob.split(',').any(|g| glob_match(g, name))
    {
        return false;
    }
    true
}

/// Validate a computed file name.
fn validate_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("empty name");
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err("contains path separator");
    }
    if name.len() > 255 {
        return Err("exceeds 255 bytes");
    }
    Ok(())
}

/// Build a rename plan for `dir` — pure, no mutation.
pub fn plan(dir: &Path, rules: &RenameRules) -> Result<Vec<RenamePlan>, RenameError> {
    let mut rules = rules.clone();
    rules.current_dir_name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_string());
    let candidates = collect_candidates(dir, &rules)?;
    let mut plans = Vec::new();
    let mut seq = 0usize;
    // Directories that are themselves being renamed; their descendants are
    // skipped — a renamed directory carries its contents with it, and
    // per-child plans would record stale paths.
    let mut renamed_dirs: Vec<PathBuf> = Vec::new();
    for path in candidates {
        let is_dir = path.is_dir();
        if rules.files_only && is_dir {
            continue;
        }
        // Skip anything inside an already-planned directory rename.
        if renamed_dirs
            .iter()
            .any(|d| path.starts_with(d) && path != *d)
        {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !passes_globs(name, &rules) {
            continue;
        }
        let new_name = transform_name(name, &rules, seq);
        seq += 1;
        validate_name(&new_name).map_err(|reason| RenameError::InvalidName {
            name: name.to_string(),
            reason,
        })?;
        if new_name == name {
            continue; // no-op
        }
        if is_dir {
            renamed_dirs.push(path.clone());
        }
        plans.push(RenamePlan {
            from: path.clone(),
            to: path.with_file_name(&new_name),
            old_name: name.to_string(),
            new_name,
        });
    }
    // duplicate target check
    let mut seen: BTreeMap<PathBuf, ()> = BTreeMap::new();
    for p in &plans {
        if seen.insert(p.to.clone(), ()).is_some() {
            return Err(RenameError::DuplicateTarget { to: p.to.clone() });
        }
    }
    Ok(plans)
}

// ── apply / undo ──────────────────────────────────────────────────────────

/// Minimal JSON string escaping for journal paths.
fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Extract a JSON string field value (no nested structures in journal).
fn json_unescape(s: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                let cp = u32::from_str_radix(&hex, 16).map_err(|e| e.to_string())?;
                out.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
            }
            _ => return Err("bad escape".into()),
        }
    }
    Ok(out)
}

fn journal_line(from: &str, to: &str) -> String {
    format!(
        "{{\"from\":\"{}\",\"to\":\"{}\"}}",
        json_escape(from),
        json_escape(to)
    )
}

/// Parse one journal line `{"from":"...","to":"..."}`.
fn parse_journal_line(line: &str) -> Result<(String, String), String> {
    let get = |key: &str| -> Result<String, String> {
        let pat = format!("\"{key}\":\"");
        let start = line.find(&pat).ok_or("missing field")? + pat.len();
        // find unescaped closing quote
        let bytes = line.as_bytes();
        let mut i = start;
        let mut escaped = false;
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                escaped = !escaped;
                i += 1;
                continue;
            }
            if bytes[i] == b'"' && !escaped {
                return json_unescape(&line[start..i]);
            }
            escaped = false;
            i += 1;
        }
        Err("unterminated string".into())
    };
    Ok((get("from")?, get("to")?))
}

/// Apply a plan. Writes `journal_path` (JSON lines) as renames succeed.
/// Stops on first conflict; already-applied renames stay applied and are
/// recorded in the journal.
pub fn apply(plans: &[RenamePlan], journal_path: &Path) -> Result<usize, RenameError> {
    // Deepest paths first: renaming a directory must not invalidate the
    // recorded paths of its children.
    let mut ordered: Vec<&RenamePlan> = plans.iter().collect();
    ordered.sort_by_key(|p| std::cmp::Reverse(p.from.components().count()));
    let mut journal = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(journal_path)
        .map_err(|e| RenameError::Io(format!("{}: {e}", journal_path.display())))?;
    let mut done = 0usize;
    for p in ordered {
        if p.to.exists() {
            return Err(RenameError::Conflict {
                from: p.from.clone(),
                to: p.to.clone(),
            });
        }
        fs::rename(&p.from, &p.to).map_err(|e| {
            RenameError::Io(format!("{} -> {}: {e}", p.from.display(), p.to.display()))
        })?;
        writeln!(
            journal,
            "{}",
            journal_line(&p.from.display().to_string(), &p.to.display().to_string())
        )
        .map_err(|e| RenameError::Io(format!("journal: {e}")))?;
        done += 1;
    }
    Ok(done)
}

/// Reverse a journal file. Entries are undone newest-first.
pub fn undo(journal_path: &Path) -> Result<usize, RenameError> {
    let text = fs::read_to_string(journal_path)
        .map_err(|e| RenameError::Io(format!("{}: {e}", journal_path.display())))?;
    let mut entries = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let (from, to) =
            parse_journal_line(line).map_err(|msg| RenameError::BadJournal { line: i + 1, msg })?;
        entries.push((from, to));
    }
    let mut undone = 0usize;
    for (from_s, to_s) in entries.iter().rev() {
        let to = PathBuf::from(to_s);
        let from = PathBuf::from(from_s);
        if to.exists() {
            fs::rename(&to, &from).map_err(|err| {
                RenameError::Io(format!(
                    "undo {} -> {}: {err}",
                    to.display(),
                    from.display()
                ))
            })?;
            undone += 1;
        }
    }
    // truncate journal on success
    fs::write(journal_path, "").map_err(|e| RenameError::Io(e.to_string()))?;
    Ok(undone)
}
