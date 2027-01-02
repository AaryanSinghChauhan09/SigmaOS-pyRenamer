#![forbid(unsafe_code)]

//! SigmaOS-pyRenamer — CLI entry point.
//!
//! Commands:
//!   sigmaos-pyrenamer plan DIR [opts]     preview rename plan (no changes)
//!   sigmaos-pyrenamer apply DIR [opts]    apply renames + write journal
//!   sigmaos-pyrenamer undo JOURNAL        reverse a journal
//!   sigmaos-pyrenamer --help
//!
//! Options (plan/apply):
//!   --include GLOB     only names matching glob
//!   --exclude GLOB     skip names matching glob
//!   --find STR         literal find
//!   --replace STR      replacement for --find
//!   --prefix STR       prepend to name
//!   --suffix STR       append to name
//!   --pattern GLOB     pattern mode (reserved for captures)
//!   --template TPL     template: {name}{stem}{ext}{i}{pad:N}{dir}{parent}
//!   --lower|--upper    case transform
//!   --tidy-spaces      collapse whitespace
//!   --spaces-to-dashes spaces -> dashes
//!   --trim             strip edge whitespace/dots
//!   --number N         start sequence number
//!   --pad W            zero-pad width (default 3? uses N width)
//!   --sep S            number separator (default _)
//!   --number-pos pre|suf   number before/after stem (default pre)
//!   --recursive|-r     recurse into subdirs
//!   --dirs             include directories (default: files only)
//!   --journal PATH     journal file (default DIR/.pyrenamer-journal)

use sigmaos_pyrenamer_lib::{self as pr, NumberPos, RenameRules};
use std::path::PathBuf;
use std::process::ExitCode;

fn usage() -> &'static str {
    "usage:\n\
     \x20 sigmaos-pyrenamer plan DIR [opts]\n\
     \x20 sigmaos-pyrenamer apply DIR [opts]\n\
     \x20 sigmaos-pyrenamer undo JOURNAL\n\
     \x20 sigmaos-pyrenamer --help\n\
     \x20 opts: --include G --exclude G --find S --replace S --prefix S\n\
     \x20       --suffix S --template T --lower --upper --tidy-spaces\n\
     \x20       --spaces-to-dashes --trim --number N --pad W --sep S\n\
     \x20       --number-pos pre|suf -r --dirs --journal PATH"
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-pyrenamer: {msg}");
    ExitCode::FAILURE
}

struct Args {
    cmd: String,
    dir: PathBuf,
    rules: RenameRules,
    journal: Option<PathBuf>,
}

fn parse_args(argv: &[String]) -> Result<Args, String> {
    if argv.is_empty() {
        return Err("no command".into());
    }
    let cmd = argv[0].clone();
    if cmd == "undo" {
        let j = argv.get(1).ok_or("undo requires JOURNAL")?;
        return Ok(Args {
            cmd,
            dir: PathBuf::from(j),
            rules: RenameRules::default(),
            journal: Some(PathBuf::from(j)),
        });
    }
    if cmd != "plan" && cmd != "apply" {
        return Err(format!("unknown command: {cmd}"));
    }
    let dir = argv.get(1).ok_or("missing DIR")?;
    let mut rules = RenameRules {
        files_only: true,
        ..Default::default()
    };
    let mut journal = None;
    let mut i = 2;
    let take = |i: &mut usize| -> Result<String, String> {
        *i += 1;
        argv.get(*i).cloned().ok_or("missing option value".into())
    };
    while i < argv.len() {
        match argv[i].as_str() {
            "--include" => rules.include_glob = take(&mut i)?,
            "--exclude" => rules.exclude_glob = take(&mut i)?,
            "--find" => rules.find = take(&mut i)?,
            "--replace" => rules.replace = take(&mut i)?,
            "--prefix" => rules.prefix = take(&mut i)?,
            "--suffix" => rules.suffix = take(&mut i)?,
            "--pattern" => rules.pattern = take(&mut i)?,
            "--template" => rules.template = take(&mut i)?,
            "--lower" => rules.lower = true,
            "--upper" => rules.upper = true,
            "--tidy-spaces" => rules.tidy_spaces = true,
            "--spaces-to-dashes" => rules.spaces_to_dashes = true,
            "--trim" => rules.trim = true,
            "--number" => {
                rules.number_start = Some(
                    take(&mut i)?
                        .parse()
                        .map_err(|_| "bad --number".to_string())?,
                );
            }
            "--pad" => {
                rules.number_pad = take(&mut i)?.parse().map_err(|_| "bad --pad".to_string())?;
            }
            "--sep" => rules.number_sep = take(&mut i)?,
            "--number-pos" => {
                rules.number_pos = match take(&mut i)?.as_str() {
                    "pre" | "prefix" => NumberPos::Prefix,
                    "suf" | "suffix" => NumberPos::Suffix,
                    other => return Err(format!("bad --number-pos: {other}")),
                };
            }
            "-r" | "--recursive" => rules.recursive = true,
            "--dirs" => rules.files_only = false,
            "--journal" => journal = Some(PathBuf::from(take(&mut i)?)),
            other => return Err(format!("unknown option: {other}")),
        }
        i += 1;
    }
    // pattern mode requires both
    if rules.pattern.is_empty() != rules.template.is_empty() {
        return Err("--pattern and --template must be used together".into());
    }
    Ok(Args {
        cmd,
        dir: PathBuf::from(dir),
        rules,
        journal,
    })
}

fn print_plan(plans: &[pr::RenamePlan]) {
    if plans.is_empty() {
        println!("no renames");
        return;
    }
    for p in plans {
        println!("{} -> {}", p.old_name, p.new_name);
    }
    println!("{} rename(s)", plans.len());
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" || args[0] == "help" {
        eprintln!("{}", usage());
        return if args.is_empty() {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        };
    }
    let parsed = match parse_args(&args) {
        Ok(a) => a,
        Err(e) => return fail(format!("{e}\n{}", usage())),
    };
    match parsed.cmd.as_str() {
        "plan" | "apply" => {
            // journal defaults inside target dir; auto-exclude it from scans
            let journal = parsed
                .journal
                .clone()
                .unwrap_or_else(|| parsed.dir.join(".pyrenamer-journal"));
            let jname = journal
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(".pyrenamer-journal")
                .to_string();
            let mut rules = parsed.rules.clone();
            if !rules.exclude_glob.is_empty() {
                rules.exclude_glob = format!("{},{}", rules.exclude_glob, jname);
            } else {
                rules.exclude_glob = jname;
            }
            if parsed.cmd == "plan" {
                return match pr::plan(&parsed.dir, &rules) {
                    Ok(plans) => {
                        print_plan(&plans);
                        ExitCode::SUCCESS
                    }
                    Err(e) => fail(e),
                };
            }
            match pr::plan(&parsed.dir, &rules) {
                Ok(plans) => {
                    if plans.is_empty() {
                        println!("no renames");
                        return ExitCode::SUCCESS;
                    }
                    print_plan(&plans);
                    match pr::apply(&plans, &journal) {
                        Ok(n) => {
                            println!("applied {n} rename(s); journal: {}", journal.display());
                            ExitCode::SUCCESS
                        }
                        Err(e) => fail(format!(
                            "{e} (journal: {}, partial progress possible)",
                            journal.display()
                        )),
                    }
                }
                Err(e) => fail(e),
            }
        }
        "undo" => {
            let j = parsed.journal.unwrap();
            match pr::undo(&j) {
                Ok(n) => {
                    println!("undid {n} rename(s) from {}", j.display());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        _ => unreachable!(),
    }
}
