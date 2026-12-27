//! Integration tests for SigmaOS-pyRenamer — real filesystem round-trips.

// Rule-building in tests intentionally uses field-by-field assignment.
#![allow(clippy::field_reassign_with_default)]

use sigmaos_pyrenamer_lib::{self as pr, glob_match, NumberPos, RenameRules};
use std::fs;
use std::path::{Path, PathBuf};

fn tmpdir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "sigmaos-pyrenamer-test-{}-{}",
        std::process::id(),
        tag
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn touch(dir: &Path, name: &str) {
    fs::write(dir.join(name), b"x").unwrap();
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    v.sort();
    v
}

#[test]
fn glob_matcher() {
    assert!(glob_match("*.txt", "a.txt"));
    assert!(!glob_match("*.txt", "dir/a.txt"));
    assert!(glob_match("a?c", "abc"));
    assert!(!glob_match("a?c", "ac"));
    assert!(glob_match("*", "anything"));
    assert!(glob_match("img-??.png", "img-01.png"));
    assert!(!glob_match("*.png", "a.jpg"));
}

#[test]
fn find_replace_plan() {
    let dir = tmpdir("find");
    touch(&dir, "report-final.txt");
    touch(&dir, "report-draft.txt");
    let mut rules = RenameRules::default();
    rules.find = "draft".into();
    rules.replace = "final".into();
    rules.include_glob = "*.txt".into();
    let plans = pr::plan(&dir, &rules).unwrap();
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].old_name, "report-draft.txt");
    assert_eq!(plans[0].new_name, "report-final.txt");
    // plan is pure — nothing renamed yet
    assert!(dir.join("report-draft.txt").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn apply_and_undo_roundtrip() {
    let dir = tmpdir("roundtrip");
    touch(&dir, "IMG_0001.jpg");
    touch(&dir, "IMG_0002.jpg");
    touch(&dir, "notes.txt");
    let mut rules = RenameRules::default();
    rules.find = "IMG_".into();
    rules.replace = "photo-".into();
    rules.lower = true;
    rules.include_glob = "*.jpg".into();
    let plans = pr::plan(&dir, &rules).unwrap();
    assert_eq!(plans.len(), 2);
    let journal = dir.join("journal.jsonl");
    let n = pr::apply(&plans, &journal).unwrap();
    assert_eq!(n, 2);
    assert_eq!(
        names(&dir),
        vec![
            "journal.jsonl".to_string(),
            "notes.txt".to_string(),
            "photo-0001.jpg".to_string(),
            "photo-0002.jpg".to_string(),
        ]
    );
    let undone = pr::undo(&journal).unwrap();
    assert_eq!(undone, 2);
    assert!(dir.join("IMG_0001.jpg").exists());
    assert!(dir.join("IMG_0002.jpg").exists());
    assert!(!dir.join("photo-0001.jpg").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn conflict_detected() {
    let dir = tmpdir("conflict");
    touch(&dir, "a.txt");
    touch(&dir, "b.txt");
    // rename a.txt -> b.txt would conflict
    let mut rules = RenameRules::default();
    rules.pattern = "a.txt".into();
    rules.template = "b.txt".into();
    let plans = pr::plan(&dir, &rules).unwrap();
    assert_eq!(plans.len(), 1);
    let journal = dir.join("j.jsonl");
    let err = pr::apply(&plans, &journal).unwrap_err();
    assert!(matches!(err, pr::RenameError::Conflict { .. }));
    // a.txt untouched
    assert!(dir.join("a.txt").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn numbering_suffix() {
    let dir = tmpdir("number");
    touch(&dir, "one.txt");
    touch(&dir, "two.txt");
    touch(&dir, "three.txt");
    let mut rules = RenameRules::default();
    rules.number_start = Some(1);
    rules.number_pad = 2;
    rules.number_sep = "-".into();
    rules.number_pos = NumberPos::Suffix;
    rules.template = String::new();
    // pattern/template empty -> normal path; numbering applies
    let plans = pr::plan(&dir, &rules).unwrap();
    assert_eq!(plans.len(), 3);
    let news: Vec<_> = plans.iter().map(|p| p.new_name.clone()).collect();
    assert_eq!(news, vec!["one-01.txt", "three-02.txt", "two-03.txt"]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn template_mode() {
    let dir = tmpdir("template");
    touch(&dir, "vacation photo.jpg");
    touch(&dir, "vacation beach.png");
    let mut rules = RenameRules::default();
    rules.pattern = "vacation *".into();
    rules.template = "{dir}-{i}-{stem}.{ext}".into();
    let plans = pr::plan(&dir, &rules).unwrap();
    assert_eq!(plans.len(), 2);
    // sorted order: beach.png first? names sorted by path: "vacation beach.png" < "vacation photo.jpg"
    let news: Vec<_> = plans.iter().map(|p| p.new_name.clone()).collect();
    assert!(news.iter().any(|n| n.contains("-1-vacation beach")));
    assert!(news.iter().any(|n| n.contains("-2-vacation photo")));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn whitespace_cleanup() {
    let dir = tmpdir("spaces");
    touch(&dir, "my  messy   file name.txt");
    let mut rules = RenameRules::default();
    rules.tidy_spaces = true;
    rules.spaces_to_dashes = true;
    let plans = pr::plan(&dir, &rules).unwrap();
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].new_name, "my-messy-file-name.txt");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn invalid_name_rejected() {
    // find produces a name with '/' -> validate rejects
    let dir = tmpdir("invalid");
    touch(&dir, "normal.txt");
    let mut rules = RenameRules::default();
    rules.prefix = "sub/".into();
    let err = pr::plan(&dir, &rules).unwrap_err();
    assert!(matches!(err, pr::RenameError::InvalidName { .. }));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn duplicate_target_rejected() {
    let dir = tmpdir("dupe2");
    touch(&dir, "b.txt");
    touch(&dir, "a.txt");
    let mut r2 = RenameRules::default();
    r2.template = "same.txt".into();
    r2.pattern = "?.txt".into();
    let err = pr::plan(&dir, &r2).unwrap_err();
    assert!(matches!(err, pr::RenameError::DuplicateTarget { .. }));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn recursive_and_dirs() {
    let dir = tmpdir("rec");
    fs::create_dir_all(dir.join("sub/deep")).unwrap();
    touch(&dir, "top.txt");
    touch(&dir.join("sub"), "mid.txt");
    touch(&dir.join("sub/deep"), "low.txt");
    let mut rules = RenameRules::default();
    rules.files_only = true;
    rules.prefix = "pre-".into();
    rules.recursive = true;
    let plans = pr::plan(&dir, &rules).unwrap();
    assert_eq!(plans.len(), 3); // files only
                                // --dirs: "sub" is renamed -> its descendants are skipped (they move
                                // with the parent); top.txt and sub itself are planned.
    let mut rules2 = rules.clone();
    rules2.files_only = false;
    let plans2 = pr::plan(&dir, &rules2).unwrap();
    assert_eq!(plans2.len(), 2);
    assert!(plans2.iter().any(|p| p.old_name == "sub"));
    assert!(plans2.iter().any(|p| p.old_name == "top.txt"));
    assert!(!plans2.iter().any(|p| p.old_name == "mid.txt"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn missing_dir_errors() {
    let rules = RenameRules::default();
    assert!(pr::plan(Path::new("/nonexistent/dir"), &rules).is_err());
}
