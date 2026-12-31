use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use ansa_file_search::{
    FileCategory, FileIndex, FileKind, FileQuery, IndexReport, Indexer, MAX_RESULTS, Scope,
    unix_seconds,
};

const HELP: &str = "\
  ansa files index <root>... [--exclude <path>]... [--data-dir <dir>]
  ansa files watch [<root>...] [--exclude <path>]... [--data-dir <dir>]
  ansa files search [<query>] [--ext <extension>] [--kind file|dir]
                    [--category images|documents|media|archives]
                    [--modified-within <days>] [--limit N] [--data-dir <dir>]

Use `watch` to keep the index current while the command runs (Ctrl+C to stop).
Without roots, `watch` resumes the scope from the last index. In a separate
terminal, `search` queries the saved index. Use `--` before literal arguments
that start with `--`.";

pub fn run(args: &[OsString]) -> Result<(), String> {
    let command = match args.first().and_then(|arg| arg.to_str()) {
        None | Some("help" | "--help" | "-h") => {
            println!("{HELP}");
            return Ok(());
        }
        Some(command @ ("index" | "watch" | "search")) => command,
        Some(command) => return Err(format!("unknown files command: {command}")),
    };
    let mut args = args[1..].iter();
    let mut data_dir = None;
    let mut positional = Vec::new();
    let mut exclusions = Vec::new();
    let mut filters = FileQuery::new("");
    while let Some(argument) = args.next() {
        let missing = || format!("missing value for {}", argument.to_string_lossy());
        match argument.to_str() {
            Some("--") => {
                positional.extend(args);
                break;
            }
            Some("--data-dir") => data_dir = Some(PathBuf::from(args.next().ok_or_else(missing)?)),
            Some("--exclude") if command != "search" => {
                exclusions.push(PathBuf::from(args.next().ok_or_else(missing)?));
            }
            Some("--ext") if command == "search" => {
                filters.extension = Some(text(args.next().ok_or_else(missing)?)?);
            }
            Some("--kind") if command == "search" => {
                filters.kind = match text(args.next().ok_or_else(missing)?)? {
                    "file" => Some(FileKind::File),
                    "dir" => Some(FileKind::Directory),
                    _ => return Err("--kind must be file or dir".into()),
                };
            }
            Some("--category") if command == "search" => {
                let name = text(args.next().ok_or_else(missing)?)?;
                filters.category = Some(
                    FileCategory::ALL
                        .into_iter()
                        .find(|category| category.name().eq_ignore_ascii_case(name))
                        .ok_or("--category must be images, documents, media, or archives")?,
                );
            }
            Some("--modified-within") if command == "search" => {
                let days = text(args.next().ok_or_else(missing)?)?
                    .parse::<u32>()
                    .ok()
                    .filter(|days| *days > 0)
                    .ok_or("--modified-within must be a positive number of days")?;
                filters.modified_since =
                    Some(unix_seconds(std::time::SystemTime::now()) - i64::from(days) * 86_400);
            }
            Some("--limit") if command == "search" => {
                filters.limit = text(args.next().ok_or_else(missing)?)?
                    .parse::<usize>()
                    .ok()
                    .filter(|limit| *limit <= MAX_RESULTS)
                    .ok_or_else(|| format!("--limit must be between 0 and {MAX_RESULTS}"))?;
            }
            Some("--help" | "-h") => {
                println!("{HELP}");
                return Ok(());
            }
            Some(arg) if arg.starts_with("--") => {
                return Err(format!("unknown {command} option: {arg}"));
            }
            _ => positional.push(argument),
        }
    }
    let data_dir = data_dir.unwrap_or_else(ansa_platform_api::default_data_dir);
    if command == "search" {
        let query = positional
            .into_iter()
            .map(|arg| text(arg))
            .collect::<Result<Vec<_>, _>>()?
            .join(" ");
        filters.text = &query;
        let index = FileIndex::open(&data_dir).map_err(|error| error.to_string())?;
        for hit in index.search(&filters).map_err(|error| error.to_string())? {
            println!("{}", hit.path.display());
        }
        return Ok(());
    }
    let roots: Vec<_> = positional.into_iter().map(PathBuf::from).collect();
    let scope = if command == "watch" && roots.is_empty() && exclusions.is_empty() {
        None
    } else {
        Some(Scope::new(&roots, &exclusions).map_err(|error| error.to_string())?)
    };
    let mut indexer = Indexer::open(&data_dir).map_err(|error| error.to_string())?;
    let cancel = AtomicBool::new(false);
    match scope {
        Some(scope) if command == "index" => {
            print_report(
                indexer
                    .rebuild(&scope, &cancel)
                    .map_err(|error| error.to_string())?,
            );
            Ok(())
        }
        scope => indexer
            .watch(scope.as_ref(), &cancel, |report| {
                print_report(report.index);
                if report.unwatched_roots != 0 {
                    eprintln!(
                        "Live notifications unavailable for {} root(s); using periodic scans.",
                        report.unwatched_roots
                    );
                }
            })
            .map_err(|error| error.to_string()),
    }
}

fn text(value: &OsStr) -> Result<&str, String> {
    value
        .to_str()
        .ok_or_else(|| "search text and filters must be valid Unicode".into())
}

fn print_report(report: IndexReport) {
    eprintln!(
        "Indexed {} files and directories ({} filesystem errors).",
        report.indexed, report.skipped
    );
}
