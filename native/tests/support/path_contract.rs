//! Inventories the parsers, so that a path option, positional input or request field cannot be added
//! without the release binary's path check covering it.
//!
//! A hand-kept list of path options kept missing ones. This module finds the options and request
//! fields in the source instead, and fails until each one is either a checked path or listed here
//! as a value that is not a path. The installed tests take their option list from the production
//! table (`path_flags`), never from a copy.
use super::process::LockedLaunch;
use std::{collections::BTreeSet, path::Path};

/// The string literals of `source`: the pieces between an opening and a closing quote.
fn quoted(source: &str) -> impl Iterator<Item = &str> {
    source.split('"').skip(1).step_by(2)
}

/// The text of a source file without its unit test modules, which spell options that no parser accepts.
fn without_tests(source: &str) -> String {
    // Each `#[cfg(test)]` module is left out where it stands, and what follows it is kept: a file may hold a test
    // module above production code (the engine's record/run.rs has one above its parsers). A `#[cfg(test)]` on one
    // item (a helper the tests use) leaves the item in. A parser below either would go unchecked otherwise.
    const ATTRIBUTE: &str = "#[cfg(test)]";
    let mut kept = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(found) = rest.find(ATTRIBUTE) {
        let item = rest[found + ATTRIBUTE.len()..].trim_start();
        if ["mod ", "pub mod ", "pub(crate) mod "].iter().any(|start| item.starts_with(start)) {
            kept.push_str(&rest[..found]);
            rest = &item[module_end(item)..];
        } else {
            kept.push_str(&rest[..found + ATTRIBUTE.len()]);
            rest = &rest[found + ATTRIBUTE.len()..];
        }
    }
    kept.push_str(rest);
    kept
}

/// Where the module that `item` starts with ends: after the `;` of a declaration without a body, or after the brace
/// that closes its body. A brace in a string, a character or a comment is not the body's. The end of `item` when
/// the body never closes.
fn module_end(item: &str) -> usize {
    let bytes = item.as_bytes();
    let identifier = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let (mut at, mut depth) = (0, 0usize);
    while at < bytes.len() {
        match bytes[at] {
            b';' if depth == 0 => return at + 1,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return at + 1;
                }
            }
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                at += item[at..].find('\n').unwrap_or(item.len() - at);
                continue;
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                // (block comments nest)
                let mut open = 1;
                at += 2;
                while at < bytes.len() && open > 0 {
                    if bytes[at] == b'/' && bytes.get(at + 1) == Some(&b'*') {
                        open += 1;
                        at += 2;
                    } else if bytes[at] == b'*' && bytes.get(at + 1) == Some(&b'/') {
                        open -= 1;
                        at += 2;
                    } else {
                        at += 1;
                    }
                }
                continue;
            }
            // A raw string, `r"..."` or `r#"..."#` (also `br`): it ends at its quote and as many `#`
            b'r' if at == 0 || !identifier(bytes[at - 1]) || (bytes[at - 1] == b'b' && (at == 1 || !identifier(bytes[at - 2]))) => {
                let hashes = bytes[at + 1..].iter().take_while(|&&byte| byte == b'#').count();
                if bytes.get(at + 1 + hashes) == Some(&b'"') {
                    let body = at + 2 + hashes;
                    let close = format!("\"{}", "#".repeat(hashes));
                    at = item[body..].find(&close).map_or(item.len(), |end| body + end + close.len());
                    continue;
                }
            }
            b'"' => {
                at += 1;
                while at < bytes.len() && bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
            }
            // A character (`'{'`, `'\\''`), not a lifetime (`'a`)
            b'\'' => {
                if bytes.get(at + 1) == Some(&b'\\') {
                    at += 3;
                    while at < bytes.len() && bytes[at] != b'\'' {
                        at += 1;
                    }
                } else if let Some(character) = item[at + 1..].chars().next() {
                    if bytes.get(at + 1 + character.len_utf8()) == Some(&b'\'') {
                        at += 1 + character.len_utf8();
                    }
                }
            }
            _ => {}
        }
        at += 1;
    }
    item.len()
}

/// The production table of path options, read from the source that checks them.
pub fn path_flags() -> Vec<&'static str> {
    let source = include_str!("../../src/paths.rs");
    let table = source
        .split_once("const PATH_OPTIONS:")
        .unwrap()
        .1
        .split_once("];")
        .unwrap()
        .0;
    quoted(table).collect()
}

/// One profile command's positional inputs: its name, the names of its inputs in order, and how
/// many of them are required.
type PositionalPaths<'a> = (&'a str, Vec<&'a str>, usize);

/// The production table of positional profile paths, read from the source that checks them. Each
/// entry is one line, for example `("diff", &["before", "after"], 2),`.
pub fn positional_paths() -> Vec<PositionalPaths<'static>> {
    read_positional_paths(include_str!("../../src/profile_cli.rs"))
}

/// The table of positional paths in `source`, which may have either kind of line ending: GitHub's
/// Windows runners check the source out with CRLF.
fn read_positional_paths(source: &str) -> Vec<PositionalPaths<'_>> {
    let table = source
        .split_once("const POSITIONAL_PATHS:")
        .unwrap()
        .1
        .split_once("];")
        .unwrap()
        .0;
    // End the table at `];` and let `lines` take the line endings off. Ending it at `\n];` would
    // leave a `\r` after the last entry on a CRLF checkout, and the count would not parse.
    let entries = table
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('('));
    entries
        .map(|entry| {
            // The command comes first among the strings, then the input names
            let mut strings = quoted(entry);
            let command = strings.next().unwrap();
            let names = strings.collect();
            // The required count follows the names: `&["before", "after"], 2),`
            let required = entry
                .rsplit_once("], ")
                .unwrap()
                .1
                .trim_end_matches("),")
                .parse()
                .unwrap();
            (command, names, required)
        })
        .collect()
}

/// A parser's body, through its closing brace at the same indentation as its declaration.
/// These are ordinary Rust functions; nested blocks close at a deeper indentation.
fn parser_body<'a>(source: &'a str, declaration: &str) -> &'a str {
    let start = source
        .find(declaration)
        .unwrap_or_else(|| panic!("missing parser: {declaration}"));
    let indentation = source[..start].rsplit('\n').next().unwrap();
    assert!(
        indentation.trim().is_empty(),
        "parser declaration must start a line"
    );
    let body = &source[start..];
    let closing = format!("\n{indentation}}}");
    let end = body.find(&closing).expect("parser closing brace") + closing.len();
    &body[..end]
}

/// A fingerprint of `source` that ignores whitespace, so that reformatting a parser does not change
/// it. This is FNV-1a, written out because the standard library's hashers do not promise the same
/// values from one Rust version to the next.
fn parser_fingerprint(source: &str) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;
    source
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .fold(OFFSET_BASIS, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(PRIME)
        })
}

/// Which crate a reviewed parser's file is in.
enum Crate {
    /// `rur-native`
    Native,
    /// The pinned engine, which `rur-native` hands the command line on to
    Engine,
}

/// The parsers and dispatchers whose positional inputs were reviewed, as `(crate, file,
/// declaration, fingerprint of the body)`. Positional reads have no option name to discover, so
/// a change to any of these fails the inventory until someone reviews it again. That includes a
/// new command, and a positional read in a parser that used to accept only options.
const REVIEWED_PARSERS: &[(Crate, &str, &str, u64)] = &[
    // Every command it dispatches before the storybook's parser must be in paths.rs COMMANDS
    // (`assert_dispatched_commands_skip_the_project_check`); `cost` hands its arguments to cost.rs. It
    // reads the command's name once more, for the allocator's settings of a batch runner, and first hands
    // C++'s operator new and delete to the allocator (mimalloc_cpp_new.cpp), which reads no argument
    (
        Crate::Native,
        "src/main.rs",
        "fn main()",
        0x2c6745cde8bc4fbe,
    ),
    // `rur-native cost`: its positionals are `compare <before> <after>`, the two reports it reads, which
    // startup checks (`cost::validate_arguments`); any other word is collected and never read. Its other
    // paths are options in PATH_OPTIONS, `--compare` (a report it reads) and `--out` among them
    (
        Crate::Native,
        "src/cost.rs",
        "pub fn cli(",
        0x78f69d95975d2c97,
    ),
    (
        Crate::Native,
        "src/cost.rs",
        "fn run_cli(",
        0xa4d6c002a4af612f,
    ),
    // `rur-native assets`: its positionals are content URIs, read and never written; it writes only into
    // the state directory, and its one path option, `--repo`, is in PATH_OPTIONS
    (
        Crate::Native,
        "src/download.rs",
        "pub fn cli(",
        0x1ed200b0d92e770c,
    ),
    // `rur-native doctor`: no positionals and no path options; it reads the state directory, the Studio
    // install and the worker it finds, and writes nothing
    (
        Crate::Native,
        "src/doctor.rs",
        "pub fn cli(",
        0x28fa199d1d5edf89,
    ),
    // `rur-native debug-report`: its positionals are story files, each checked to be a file and passed to a child
    // `render --story`; `--out` (the report it writes) and the project options it passes on are in PATH_OPTIONS
    (
        Crate::Native,
        "src/report.rs",
        "fn parse(",
        0xc6448c36900b2250,
    ),
    // `rur-native engine-batch` takes no positionals: `--describe` and `--frozen` are flags and `--threads`
    // a count. Its jobs' command lines are checked as `engine` ones are, in both runners (cli.rs `batch`,
    // engine/batch.rs `run_job`)
    (
        Crate::Native,
        "src/engine/cli.rs",
        "pub fn dispatch()",
        0x7e791c1e7997d6f1,
    ),
    (
        Crate::Native,
        "src/engine/cli.rs",
        "pub fn parse(",
        0x4a67882a0a6830a1,
    ),
    (
        Crate::Native,
        "src/serve.rs",
        "pub fn cli(",
        0xc3f2a2311e9c7dd0,
    ),
    // `rur-native render --worker` (a flag) reads its renders from stdin, each the words of a render's command
    // line: story_render.rs `worker` checks them with `validate_arguments` before any of it runs, as startup
    // checks a render's own, and has no positionals either. A render's own command line always writes its output
    // folder (`write_outputs` with `write_files` true); only a service request can leave it unwritten (`files`)
    (
        Crate::Native,
        "src/story_render.rs",
        "pub fn cli(",
        0x448031f23299a947,
    ),
    (
        Crate::Native,
        "src/story_render.rs",
        "pub fn sequence_cli(",
        0xbd9e8dc26096982d,
    ),
    (
        Crate::Native,
        "src/story_render.rs",
        "fn profile_options(",
        0x7ae20c86eff1512,
    ),
    (
        Crate::Native,
        "src/paths.rs",
        "pub fn record_arguments(",
        0x3fb3894075e89463,
    ),
    // `rur-native sweep`, `diff` and `git-ref` read their command line with story_args.rs's parser (cli/rur.mjs's
    // rules): words that are no option's value are collected and never read; every path is an option in PATH_OPTIONS
    (
        Crate::Native,
        "src/story_args.rs",
        "pub fn parse(",
        0x8667d47e3059c0c5,
    ),
    (
        Crate::Native,
        "src/sweep.rs",
        "pub fn cli(",
        0xa1d1f2513b8d0d56,
    ),
    (
        Crate::Native,
        "src/diff.rs",
        "pub fn cli(",
        0x3edf1f12411b4ac,
    ),
    (
        Crate::Native,
        "src/gitref.rs",
        "pub fn cli(",
        0x23046879e71c0038,
    ),
    (
        Crate::Native,
        "src/profile_cli.rs",
        "pub fn diff(",
        0x315b2700a4d46ad,
    ),
    (
        Crate::Native,
        "src/profile_cli.rs",
        "pub fn report(",
        0x1c651aebf155a92d,
    ),
    (
        Crate::Native,
        "src/profile_cli.rs",
        "fn report_arguments(",
        0x2b9dc3541d2284e1,
    ),
    (
        Crate::Engine,
        "src/launch.rs",
        "pub fn parse(",
        0x73d661f9db8ad9ac,
    ),
    (
        Crate::Engine,
        "src/launch.rs",
        "pub fn accept(",
        0x2c016210d2cbb5dd,
    ),
    // (options alone: `--max-output-bytes` among them, a byte count)
    (
        Crate::Engine,
        "src/record/run.rs",
        "pub fn parse(",
        0x26601053b5371ea4,
    ),
    (
        Crate::Engine,
        "src/profiler/diff.rs",
        "pub fn cli(",
        0xa7ed00a48958209,
    ),
    (
        Crate::Engine,
        "src/profiler/diff.rs",
        "pub fn report_cli(",
        0x644c530ada719982,
    ),
    (
        Crate::Engine,
        "profile-view/src/lib.rs",
        "pub fn main(",
        0x579bd64fad9d3b67,
    ),
    (
        Crate::Engine,
        "profile-view/src/cli.rs",
        "pub fn parse(",
        0x94f13f9205e7b0a4,
    ),
];

/// The profile commands' inputs are the only positional paths in the reviewed parsers.
fn assert_profile_commands_are_the_positional_paths() {
    assert_eq!(
        positional_paths(),
        vec![
            ("report", vec!["input"], 1),
            ("diff", vec!["before", "after"], 2),
            ("view", vec!["input", "after"], 1),
            ("render", vec!["input", "after"], 1),
        ]
    );
}

/// The desktop command line is parsed by Clap, which generates its positionals from the
/// declaration. Its one positional is the project folder, which startup checks
/// (`validate_storybook_project`); a new one needs a path check.
fn assert_clap_declares_only_the_project_positional() {
    use clap::CommandFactory;
    let command = rur_native::NativeOptions::command();
    let positionals: Vec<&str> = command.get_positionals().map(|arg| arg.get_id().as_str()).collect();
    assert_eq!(positionals, ["path"], "classify new desktop positional arguments");
    let startup = include_str!("../../src/paths.rs");
    assert!(startup.contains("validate_storybook_project(&argv).map_err(anyhow::Error::msg)?;"));
}

/// Every reviewed parser still has the body that was reviewed. All that changed are named at once: an engine pin
/// moves several, and a run that named only the first hid the rest until it was updated.
fn assert_reviewed_parsers_are_unchanged() {
    let native = Path::new(env!("CARGO_MANIFEST_DIR"));
    let engine = engine_dir(native);
    let mut changed = Vec::new();
    for (location, file, declaration, expected) in REVIEWED_PARSERS {
        let root = match location {
            Crate::Native => native,
            Crate::Engine => engine.as_path(),
        };
        let source = std::fs::read_to_string(root.join(file)).unwrap();
        let actual = parser_fingerprint(parser_body(&source, declaration));
        if actual != *expected {
            changed.push(format!("{file}: {declaration} changed; review its positional paths and update their validation and inventory (fingerprint {actual:#018x})"));
        }
    }
    assert!(changed.is_empty(), "{}", changed.join("\n"));
}

/// The table above only protects anything if startup runs the check.
fn assert_startup_checks_the_profile_commands() {
    let startup = include_str!("../../src/paths.rs");
    assert!(startup.contains("crate::profile_cli::validate_arguments(command, &argv[3..])"));
}

/// `cost compare`'s two reports are its only positional paths, and startup checks them.
fn assert_startup_checks_the_cost_compare_inputs() {
    let cost = include_str!("../../src/cost.rs");
    assert!(cost.contains("const COMPARE_INPUTS: [&str; 2] = [\"before\", \"after\"];"));
    let startup = include_str!("../../src/paths.rs");
    assert!(startup.contains("crate::cost::validate_arguments(&argv[2..])"));
}

/// The commands `main` dispatches read their own command lines, so the storybook's project check
/// (`validate_storybook_project`) must leave them alone: for a command missing from its list, a
/// blank word such as `--tag ""` is refused as an empty project folder.
fn assert_dispatched_commands_skip_the_project_check() {
    let main = include_str!("../../src/main.rs");
    // The arms of main's command match, one level in from the function body
    let dispatched: Vec<&str> = parser_body(main, "fn main()")
        .lines()
        .filter(|line| line.starts_with("        Some(\""))
        .flat_map(|line| quoted(line.split_once("=>").unwrap().0))
        .collect();
    assert!(dispatched.contains(&"render") && dispatched.contains(&"cost"), "{dispatched:?}");
    let paths = include_str!("../../src/paths.rs");
    let commands: Vec<&str> = quoted(
        paths
            .split_once("const COMMANDS:")
            .unwrap()
            .1
            .split_once("];")
            .unwrap()
            .0,
    )
    .collect();
    for command in dispatched {
        assert!(
            commands.contains(&command),
            "src/paths.rs: COMMANDS lacks {command}, which main dispatches"
        );
    }
}

#[test]
fn every_parser_positional_has_a_path_classification() {
    // The profile and cost compare paths are the only positional paths. Every other reviewed
    // parser ignores unknown words, rejects them (Clap), or passes them to one of the inventoried
    // parsers.
    assert_profile_commands_are_the_positional_paths();
    assert_clap_declares_only_the_project_positional();
    assert_reviewed_parsers_are_unchanged();
    assert_startup_checks_the_profile_commands();
    assert_startup_checks_the_cost_compare_inputs();
    assert_dispatched_commands_skip_the_project_check();
}

/// Every `--option` spelled as a word between quotes in `source`.
fn flags(source: &str) -> BTreeSet<String> {
    let is_option = |word: &&str| {
        word.starts_with("--")
            && word.len() > 2
            && word[2..]
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    };
    source
        .split('"')
        .filter(is_option)
        .map(str::to_string)
        .collect()
}

/// The options spelled in every `.rs` file below `dir`, outside unit tests.
fn source_flags(dir: &Path, options: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            source_flags(&path, options);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let mut source = std::fs::read_to_string(&path).unwrap();
            // The path table cannot count as evidence that a parser accepts an option, or the
            // check could never find an option the table has but the parsers lack.
            if let Some((before, table)) = source.split_once("const PATH_OPTIONS:") {
                source = format!("{before}{}", table.split_once("];").unwrap().1);
            }
            options.extend(flags(&without_tests(&source)));
        }
    }
}

/// The options of `NativeOptions`. Clap's derive can add options without spelling their flags
/// anywhere in the source.
fn clap_flags(options: &mut BTreeSet<String>) {
    use clap::CommandFactory;
    for arg in rur_native::NativeOptions::command().get_arguments() {
        if let Some(long) = arg.get_long() {
            options.insert(format!("--{long}"));
        }
        for alias in arg.get_all_aliases().into_iter().flatten() {
            options.insert(format!("--{alias}"));
        }
    }
}

/// The folder of the pinned engine's source. Cargo says where the dependency it resolved is, so
/// a pin update also updates this inventory.
fn engine_dir(native: &Path) -> std::path::PathBuf {
    let output = std::process::Command::new(env!("CARGO"))
        .current_dir(native)
        .args(["metadata", "--locked", "--format-version", "1"])
        .output_locked()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let engine = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|package| package["name"] == "roblox-engine-emulator")
        .unwrap();
    Path::new(engine["manifest_path"].as_str().unwrap())
        .parent()
        .unwrap()
        .to_path_buf()
}

/// The options that the pinned engine's launch, recorder and profile commands parse. `rur-native`
/// hands the command line on to them, so they take paths from it too.
fn engine_flags(engine: &Path, options: &mut BTreeSet<String>) {
    let parsers = [
        "src/launch.rs",
        "src/record/run.rs",
        "src/profiler/mod.rs",
        "src/profiler/diff.rs",
    ];
    for file in parsers {
        let source = std::fs::read_to_string(engine.join(file)).unwrap();
        options.extend(flags(&without_tests(&source)));
    }
    source_flags(&engine.join("src/record"), options);
    // The profile viewer strips the dashes before it matches an option's name, so its names are
    // read from the arms of that match.
    let viewer = std::fs::read_to_string(engine.join("profile-view/src/cli.rs")).unwrap();
    let arms = viewer
        .split_once("match name {")
        .unwrap()
        .1
        .split_once("_ =>")
        .unwrap()
        .0;
    for line in arms.lines() {
        if let Some((arm, _)) = line.split_once("=>") {
            options.extend(quoted(arm).map(|name| format!("--{name}")));
        }
    }
}

/// Parsed options whose value is not a path: numbers, booleans, selectors and labels. The
/// file-or-JSON options (`--controls`, `--context`) are paths, so they are in the production table
/// instead.
const NON_PATH_OPTIONS: &[&str] = &[
    "--all-layers",
    "--assets",
    "--assets-at",
    "--background",
    "--benchmark",
    "--camera",
    "--client-hz",
    "--code",
    "--cost",
    "--crop",
    "--cursor",
    "--describe",
    "--device",
    "--dt",
    "--duration",
    "--failed",
    "--filter",
    "--fonts",
    "--format",
    "--fps",
    "--frame-hashes",
    "--frames",
    "--from",
    "--frozen",
    "--git-ref",
    "--glyph-scale",
    "--headless",
    "--help",
    "--identity",
    "--idle",
    "--isolated",
    "--jobs",
    "--json",
    "--keep",
    "--keys",
    "--latency",
    "--limit",
    "--load-module",
    "--load-string",
    "--margin",
    "--max-output-bytes",
    "--max-script-timeouts",
    "--max-wall-seconds",
    "--metric",
    "--mode",
    "--native",
    "--no-parent-watch",
    "--no-png",
    "--no-service",
    "--no-snapshots",
    "--no-studio",
    "--no-video",
    "--offline",
    "--pad",
    "--place-id",
    "--place-name",
    "--placeholders",
    "--player",
    "--port",
    "--prints",
    "--profile",
    "--profile-alloc-step",
    "--profile-counters",
    "--profile-phase",
    "--profile-top",
    "--quiet",
    "--retries",
    "--rojo-at",
    "--record-side",
    "--rotation-clipping",
    "--run-context",
    "--save-frames",
    "--scale",
    "--scenes",
    "--script-timeout",
    "--seconds",
    "--select",
    "--session",
    "--show-toplevel",
    "--size",
    "--source",
    "--stdin",
    "--streaming",
    "--strict-assets",
    "--studio",
    "--summarize",
    "--tag",
    "--test-hooks",
    "--text-subpixel",
    "--theme",
    "--threads",
    "--time",
    "--timeout",
    "--timing-check",
    "--to",
    "--top",
    "--topbar-inset",
    "--verbose",
    "--verify",
    "--version",
    "--view",
    "--viewport",
    "--views",
    "--vsync",
    "--warmup",
    "--worker",
];

#[test]
fn every_parser_option_has_a_path_classification() {
    let native = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut options = BTreeSet::new();
    source_flags(&native.join("src"), &mut options);
    clap_flags(&mut options);
    engine_flags(&engine_dir(native), &mut options);

    let paths = path_flags();
    let unclassified: Vec<_> = options
        .iter()
        .filter(|option| {
            !paths.contains(&option.as_str()) && !NON_PATH_OPTIONS.contains(&option.as_str())
        })
        .collect();
    assert!(
        unclassified.is_empty(),
        "unclassified parser options: {unclassified:?}"
    );
    assert!(
        paths.iter().all(|option| options.contains(*option)),
        "path check has an option absent from the parsers"
    );
}

/// How one source file reads the fields of a request or entry.
struct FieldReads {
    file: &'static str,
    /// The text before a field's name: `input["` for `input["out"]`.
    readers: &'static [&'static str],
    /// Fields that are not paths. `argv` is checked as command-line options, `env` is applied by
    /// the startup and child-process defaults (and, for a render request, its request-scoped variables
    /// by the thread that renders: `a_render_request_sets_only_reviewed_variables`), and `sequence` holds
    /// only numbers and flags. `files` is a flag: `false` beside `pixels` leaves the request's `out`, which
    /// is required and checked all the same, unwritten. A batch job's `digest` holds the golden check's
    /// folder names and placeholder texts, which rewrite the strings of the job's scene and are never
    /// opened (engine/golden.rs), and its `timeout` is seconds.
    non_paths: &'static [&'static str],
}

const FIELD_READS: &[FieldReads] = &[
    FieldReads {
        file: "serve.rs",
        readers: &["input[\"", "input.get(\"", "request.query.get(\""],
        non_paths: &[
            "env",
            "argv",
            "png",
            "offline",
            "placeholders",
            "pixels",
            "files",
            "sequence",
            "collect",
        ],
    },
    FieldReads {
        file: "engine/cli.rs",
        readers: &["job[\"", "job.get(\""],
        non_paths: &["argv", "env", "id", "inline", "commands", "dedupScenes", "digest"],
    },
    // The threaded runner reads the same job (its `argv` through cli.rs `job_arguments`, checked there
    // as a serial job's is) and a time limit
    FieldReads {
        file: "engine/batch.rs",
        readers: &["job[\"", "job.get(\""],
        non_paths: &["env", "id", "inline", "commands", "dedupScenes", "digest", "timeout"],
    },
    FieldReads {
        file: "headless.rs",
        readers: &["entry[\"", "entry.get(\""],
        non_paths: &[],
    },
    FieldReads {
        file: "sequence.rs",
        readers: &["value.get(\"", "number(\"", "flag(\""],
        non_paths: &[
            "fps", "from", "frames", "to", "duration", "crop", "pad", "png", "scenes", "video",
            "cost", "cursor",
        ],
    },
];

/// Whether `source` checks the path field `field` before it is used. These are the only path
/// fields: the two work endpoints' `out` are counted separately in the test below.
fn is_checked_path_field(file: &str, source: &str, field: &str) -> bool {
    match (file, field) {
        ("serve.rs", "project") => source.contains("validate_path_value(\"project\", project)"),
        ("headless.rs", "scene" | "out") => {
            source.contains("request_path(entry, field)")
                && source.contains("for field in [\"scene\", \"out\"]")
        }
        _ => false,
    }
}

/// The service's endpoints: the `("METHOD", "/path")` arms of its request match.
fn service_endpoints(service: &str) -> BTreeSet<&str> {
    let mut endpoints = BTreeSet::new();
    for (arm, _) in service.lines().filter_map(|line| line.split_once("=>")) {
        let literals: Vec<_> = quoted(arm).collect();
        if let [method, path] = literals[..] {
            if method.bytes().all(|byte| byte.is_ascii_uppercase()) && path.starts_with('/') {
                endpoints.insert(path);
            }
        }
    }
    endpoints
}

/// A test module is left out wherever it stands, and the production source around it is read: a parser below a
/// test module is inventoried, whatever braces the module's strings, characters and comments hold.
#[test]
fn source_inventory_leaves_out_test_modules_wherever_they_stand() {
    const SOURCE: &str = concat!(
        "fn first() { let flag = \"--above\"; }\n",
        "#[cfg(test)]\n",
        "mod early_tests {\n",
        "    // a brace in a comment: }\n",
        "    /* and in a block comment: } /* nested } */ } */\n",
        "    const OPEN: char = '{';\n",
        "    const QUOTE: char = '\\'';\n",
        "    fn held<'a>(text: &'a str) -> &'a str { text }\n",
        "    const TEXT: &str = \"--test-only } \\\" }\";\n",
        "    const RAW: &str = r#\"--raw-test-only \" } \"#;\n",
        "    mod inner { const FLAG: &str = \"--inner-test-only\"; }\n",
        "}\n",
        "fn parse() { let flag = \"--below\"; }\n",
        "#[cfg(test)]\n",
        "pub(crate) fn helper() { let flag = \"--helper\"; }\n",
        "#[cfg(test)]\n",
        "mod declared;\n",
        "fn last() { let flag = \"--last\"; }\n",
        "#[cfg(test)]\n",
        "mod tests { const FLAG: &str = \"--late-test-only\"; }\n",
    );
    let expected: BTreeSet<String> = ["--above", "--below", "--helper", "--last"].into_iter().map(str::to_string).collect();
    for ending in ["\n", "\r\n"] {
        let source = SOURCE.replace('\n', ending);
        assert_eq!(flags(&without_tests(&source)), expected);
    }
    // (a module that never closes takes the rest, as the end of a file's test module does)
    assert_eq!(without_tests("fn a() {}\n#[cfg(test)]\nmod tests { fn b() {"), "fn a() {}\n");
    assert_eq!(without_tests("fn a() {}"), "fn a() {}");
}

/// The inventories read production source, and a checkout may give that source either line
/// ending, so each of them must read the same from LF and from CRLF text.
#[test]
fn source_inventory_ignores_line_endings() {
    // A small service with one flag, one endpoint, a parser and a test module to leave out
    const SERVICE: &str = concat!(
        "fn dispatch() {\n",
        "    let flag = \"--offline\";\n",
        "    match request {\n",
        "        (\"GET\", \"/health\") => (),\n",
        "    }\n",
        "}\n",
        "#[cfg(test)]\n",
        "mod tests { const FLAG: &str = \"--test-only\"; }"
    );
    let profile_source = include_str!("../../src/profile_cli.rs").replace("\r\n", "\n");
    let expected_paths = read_positional_paths(&profile_source);
    for ending in ["\n", "\r\n"] {
        // A file may or may not end with a line ending
        for final_ending in [false, true] {
            let mut profile = profile_source.trim_end().replace('\n', ending);
            if final_ending {
                profile.push_str(ending);
            }
            assert_eq!(read_positional_paths(&profile), expected_paths);
        }
        let service = SERVICE.replace('\n', ending);
        assert_eq!(
            flags(&without_tests(&service)),
            flags(&without_tests(SERVICE))
        );
        assert_eq!(service_endpoints(&service), service_endpoints(SERVICE));
        assert_eq!(
            parser_fingerprint(parser_body(&service, "fn dispatch()")),
            parser_fingerprint(parser_body(SERVICE, "fn dispatch()"))
        );
    }
}

/// Inventories the fields that are read, not a second list of path fields: an added field fails
/// until its classification is reviewed. A path field must be read through `request_path`, or
/// validated before it is converted to a path.
#[test]
fn every_request_field_has_a_path_classification() {
    let native = Path::new(env!("CARGO_MANIFEST_DIR"));
    for reads in FIELD_READS {
        let source = std::fs::read_to_string(native.join("src").join(reads.file)).unwrap();
        let source = without_tests(&source);
        let source = source.as_str();
        for reader in reads.readers {
            for after_reader in source.split(reader).skip(1) {
                let field = after_reader.split('"').next().unwrap();
                if reads.non_paths.contains(&field) {
                    continue;
                }
                assert!(
                    is_checked_path_field(reads.file, source, field),
                    "{}: unchecked request field {field}",
                    reads.file
                );
            }
        }
    }

    // Both work endpoints must read their required output through the checked path reader.
    let service = include_str!("../../src/serve.rs");
    assert_eq!(service.matches("request_path(input, \"out\")").count(), 2);
    // A new endpoint needs its fields classified above before it can be added here.
    assert_eq!(
        service_endpoints(service),
        BTreeSet::from([
            "/health",
            "/memory",
            "/stories",
            "/render",
            "/sequence",
            "/shutdown"
        ])
    );
}

/// The names in the list `declaration` of `source` (`const NAMES: [&str; 2] = ["A", "B"];`, in Rust or JavaScript).
fn name_list<'a>(source: &'a str, declaration: &str) -> Vec<&'a str> {
    let list = source.split_once(declaration).unwrap_or_else(|| panic!("missing list: {declaration}")).1;
    quoted(list.split_once("];").unwrap().0).collect()
}

/// A render request's `env` may differ from the service's only in variables this crate can hold for the thread that
/// renders (engine/env.rs). Any other name, a state directory or an output file of the engine's (`RUR_ENGINE_DUMP`,
/// `RUR_LUAU_PROFILE`) among them, is refused before work (409). Two of the reviewed ones name a file, which is read and never
/// written: `RUR_CLOCK` (a recorded clock) and `RUR_ORDER` (a sibling order), both as the process's own are: an empty one is
/// unset, and one that cannot be read is reported and leaves the run as without it.
#[test]
fn a_render_request_sets_only_reviewed_variables() {
    const REVIEWED: &[&str] = &[
        "RUR_CLOCK",
        "RUR_LAYOUT_STATS",
        "RUR_ORDER",
        "RUR_PLAYER",
        "RUR_PLAYER_DISPLAY",
        "RUR_PLAYER_ID",
        "RUR_ROTATION_CLIPPING",
        "RUR_VERBOSE",
    ];
    let service = include_str!("../../src/serve.rs");
    assert_eq!(name_list(service, "const REQUEST_SCOPED_ENV:"), REVIEWED, "classify a request's new variable");
    // The request is refused unless the variables that differ are all of that list
    let request = parser_body(service, "fn render(self: &Arc<Self>");
    assert!(request.contains(".all(|key| REQUEST_SCOPED_ENV.contains(&key.as_str()));"));
    assert!(request.contains("if !only_scoped {"));
    // and the service asks whether this thread can have their values
    assert!(request.contains("if !job_env.unmet().is_empty() {"));
    // Each is one that a thread can have, not one the process alone has
    let env = include_str!("../../src/engine/env.rs");
    let held: Vec<&str> = [name_list(env, "pub const JOB_SCOPED: &[&str] = &["), name_list(env, "pub const GIVEN: &[&str] = &[")].concat();
    for name in REVIEWED {
        assert!(held.contains(name), "src/engine/env.rs cannot hold {name} for a thread");
    }
    // A sequence takes none of them: its environment is the service's, or it is refused
    assert!(parser_body(service, "fn sequence(self: &Arc<Self>").contains("if env != self.env {"));
    // The Node CLI starts the service without them (cli/client.mjs), so that one request's are not every request's
    let client = include_str!("../../../cli/client.mjs");
    assert_eq!(name_list(client, "const REQUEST_SCOPED_ENV = ["), REVIEWED);
}
