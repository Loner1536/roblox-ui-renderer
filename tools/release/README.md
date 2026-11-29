# Release scripts

The release workflow (`.github/workflows/release.yml`) runs these scripts. They use Node's standard
library only. Run them from the repository root:

```sh
node tools/release/version.mjs                  # the version, if every manifest agrees
node tools/release/version.mjs --tag v0.15.2     # also fails unless the tag is v<version>
node tools/release/licenses.mjs --target x86_64-pc-windows-msvc --freetype .cache/native-app/source/freetype-2.14.2 --out release/THIRD_PARTY_LICENSES.txt
node tools/release/package.mjs --binary native/target/x86_64-pc-windows-msvc/dist/rur-native.exe --os windows --arch x86_64 --licenses release/THIRD_PARTY_LICENSES.txt --out release
node tools/release/notes.mjs --tag v0.15.2 --out release-notes.md
node tools/release/notes.mjs --tag canary --run <run id> --run-date <run start time> --out release-notes.md
node tools/release/dry-run.mjs --repository <owner/name> --sha <commit> --artifacts <name,...> [--required]
node tools/release/nightly.mjs --repository <owner/name> --sha <main's head> --artifacts <name,...>
node tools/release/build-cache.mjs native/Cargo.toml native/Cargo.lock native/.cargo/config.toml
node tools/release/build-cache.mjs --prune native/target/dist native/target/<triple>/dist --names rur-native,standalone
node --test tools/release/test.mjs
```

- `version.mjs` reads `package.json`, `package-lock.json`, `native/Cargo.toml` and `native/Cargo.lock`.
- `licenses.mjs` writes the license texts of the crates the target compiles in, with the vendored C and
  C++ notices, the embedded fonts and FreeType.
- `package.mjs` writes `SOURCE.md` and the zip. `SOURCE.md` links the exact commit and its source archive,
  and names the version as text: a canary is a build of a later commit than its version's tag.
- `notes.mjs` writes the release notes, or the canary's.
- `dry-run.mjs` finds the passing dry run of a commit whose zips a tag publishes (see below).
- `nightly.mjs` decides whether the nightly run builds main's head (see below).
- `build-cache.mjs` gives the build cache its key and leaves rur-native's own files out of it (see below).

## Dry runs, the nightly build and the canary

A push to main that touches the release files, a manual run and the nightly run (scheduled for 01:51
UTC; GitHub may start it later) are dry runs: they build, test and smoke-test every platform and keep the zips and the FreeType source as
workflow artifacts. The nightly run first asks `nightly.mjs` whether there is anything new to build. It
takes the newest commit of main's first-parent history with a passing dry run that kept its artifacts
(as `dry-run.mjs` chooses one), and builds nothing when that commit is the head or when no path that
ships changed since it (`git diff --name-only`, a renamed file counted under both names). Otherwise, or
with no such commit among the newest passing runs, it builds. A nightly run that builds nothing uploads
nothing, and its summary names the run that built that commit; one that builds names the changed paths
that ship. Any failure to decide builds, with a warning.

A path ships unless it is under `.github/`, a dot-file or in a dot-folder, Markdown, or under `docs/`,
`notes/`, `tools/` or a `tests`, `benches`, `examples`, `fixtures` or `goldens` folder. The paths a push
to main starts a dry run for (`on.push.paths` in the workflow, such as `tools/release/**`,
`tools/native-host/**` and `native/tests/standalone.rs`) always ship, except the workflow itself. This
is the same rule that decides when a release is due.

A version tag (`vMAJOR.MINOR.PATCH`) publishes a release from the passing dry run of its commit, or
builds first when there is none. The `canary` tag, moved by the export to the newest commit of main
with a passing run, refreshes the
[canary prerelease](https://github.com/Anime-Vanguards/roblox-ui-renderer/releases/tag/canary): a
build of main between releases, never marked latest. A canary run never builds. `dry-run.mjs
--required` fails it when the commit has no passing dry run whose artifacts are still kept, and the
release then stays as it was until the tag moves again.

The canary's assets keep their names, so links to them never change: `rur-native-canary-<os>-<arch>.zip`
for each platform (the dry run's zips, renamed), `freetype-2.14.2.tar.gz` and `SHA256SUMS`. The `canary`
job uploads them over the old ones first and only then deletes assets the new set no longer has. It
creates the release for the existing tag when there is none, and otherwise edits its title
(`Canary (main <commit>)`) and notes: the commit, when the zips were built, and the commits since the
latest version release. Version releases, their notes and the version check skip the `canary` tag.

For `linux x86_64` or `macos aarch64`, use that platform's target triple and binary path. `package.mjs`
checks that the binary is the first entry with mode 0755 and that no other file is executable, because
installers pick the executable from the zip. The tests also open each zip with the platform's own archive
reader.

## Build cache

Each build of a run on main (a dry run, a manual run or the nightly build) starts from the dependencies
an earlier run on main compiled for the same build: GitHub's Actions cache, one entry per Windows build
(`dist`, `tests`) and one each for Linux and macOS, which holds both the dist and the release
profile's. rur-native itself is compiled from its source in
every run, so a cache holds only the dependencies, and `build-cache.mjs --prune` leaves rur-native's
crate, binaries and test program out before one is stored.

The key names the target, the C runtime, the runner image, the toolchain, the build and
`build-cache.mjs`'s hash of `native/Cargo.toml`, `native/Cargo.lock` and `native/.cargo/config.toml` with
rur-native's own version left out. A version bump changes nothing else in them, so the release commit finds the cache its dry
runs before it stored. When the key is not stored (a new engine pin, a changed dependency), the newest
cache of the same build is restored and Cargo compiles what changed, by the same checks of each crate's
inputs as in any local build; the run then stores its own. A run that found its key stores nothing.
The runner image (`ImageOS` and `ImageVersion`) is in the key and in the prefix restored from, because
the cached C and C++ objects were compiled by that image's compilers and the build links them with its
C runtime: a build never mixes two images' toolchains, and the first run on a new image compiles
everything. Linux and macOS zips built from a cache are byte for byte those of a clean build on the same
image; a Windows binary differs from a clean build on another image (the C runtime and compiler change).

Only runs on main restore or store a cache. A pull request's runs keep their caches apart (GitHub scopes
them to the pull request), so they cannot reach a binary. A tag run that builds, because its commit has
no passing dry run, starts from nothing. To build without the cache, start a run by hand with
`clean-build` (`gh workflow run release.yml -f clean-build=true`), or set the repository variable
`RELEASE_BUILD_CACHE` to `off` for every run.

## Checking the real license graph

The test above uses a small made-up graph. To check this repository's real one, which needs Cargo's
metadata but no build:

1. Save the output of `cargo metadata --locked --format-version 1 --filter-platform <target>` from `native/`
   as a JSON file.
2. Set `RUR_RELEASE_METADATA` to that file and `RUR_FREETYPE_SRC` to the prepared FreeType source.
3. Run `node --test tools/release/test.mjs`.

That run covers the VM, the embedded fonts and FreeType. `licenses.mjs --metadata <json>` can use the
same saved metadata instead of running Cargo. Without the environment variable, the test uses a made-up
graph that checks the exclusion of dev and build dependencies, normal transitive dependencies, the
appendix of standard license texts, and the failure when a required text cannot be found.

## Smoke test

`smoke.mjs --zip <zip> --version <version> --png true|false` unpacks a zip into a temporary folder
outside the checkout and runs it as an installed copy would run. The workflow uses it on fresh runners.
`--png false` still runs the story, lays it out and exports the scene and local assets, but skips GPU
drawing, which the Windows runners cannot do.

Before and after the commands, the smoke inventories the checkout, `GITHUB_WORKSPACE`, the extracted
binary's folder and the copied project recursively. These are the input checks used by the other
release smoke scripts too. It excludes the sandbox when walking an outside root, while still checking
the binary and project explicitly inside it.

To catch leaked redirection, it also watches the real user's `.cache/rur`, `Library/Caches/rur`,
`$XDG_CACHE_HOME/rur` and `%LOCALAPPDATA%/rur` recursively. Home means `os.homedir()`, `HOME` and
`USERPROFILE` before redirection, with duplicates removed. Their top-level files and directory names
are checked without descending into unrelated folders. Finally, entries whose names start with `rur`
(case insensitive) in the real temporary folders (`os.tmpdir()`, `TMPDIR`, `TMP`, `TEMP`) are checked
recursively, except this smoke's sandbox. The list is rebuilt after the run to catch newly created
cache and temp entries, including empty directories. Directory timestamps are not compared.

On Windows only, the shallow home listings skip `NTUSER.DAT` (the user registry hive),
`ntuser.dat.LOG`, `ntuser.dat.LOG1` and `ntuser.dat.LOG2` (hive recovery logs), `ntuser.ini`
(profile metadata), and the hive's transaction files: `NTUSER.DAT{GUID}.TM.blf` and
`NTUSER.DAT{GUID}.TMContainer<20 digits>.regtrans-ms`. These names are case insensitive; Windows
updates these files itself. Other home entries, including similarly named files and directories,
remain watched. The exclusions do not apply to recursive input, cache or temporary roots.

An entry removed while a snapshot resolves its path, reads its metadata or lists it is absent from
that snapshot.
Only `ENOENT` is ignored; permission, I/O and other errors still stop the smoke.

This catches writes to rur's fallback locations and new home dotfiles or folders without walking the
runner's diagnostic logs under `~/runners/<version>/_diag` or other unrelated user data. It does not
claim to monitor every arbitrary path on the runner.

## Installed release validation

`native/tests/standalone.rs` has two kinds of tests:

- The `checkout_*` tests use Cargo's ordinary build, so they run in `cargo test --release` and in
  `npm run native:check` with no extra setup.
- The `installed_*` tests need a binary built with `RUR_RELEASE_BUILD=1`, which Cargo cannot build
  in the same test run. They are ignored by default. Run explicitly without
  `RUR_TEST_STANDALONE_BINARY`, they fail.

### Running the installed tests

Prepare FreeType with `node tools/native-app/build.mjs --prepare`, then, from `native/` (Bash), build
the marked binary and run the ignored tests against it:

```sh
RUR_RELEASE_BUILD=1 cargo build --profile dist --locked --bin rur-native --target <target>
RUR_TEST_STANDALONE_BINARY="<absolute path to the marked binary>" cargo test --release --locked --test standalone -- --ignored
```

The variable can also name the executable extracted from a release zip. Keep `RUR_RELEASE_BUILD`
unset when you build and run the ordinary checkout tests.

The installed tests check cache and project defaults, place selection through project links, local
assets, saved frames, single and batch workers, asset helpers and the service. A batch job runs in
the runner when its variables match the runner's and in a child process otherwise; the tests cover
both, including job errors and a child that stops when its runner is killed. A threaded runner
(`engine-batch --threads N`) starts no child: it answers a job it cannot run on a thread with the
variables the job needs, which is covered too. The headless tests need a GPU or software Vulkan.

### Path validation

A release binary refuses an unusable path before it starts any work. Without that check an empty
value would become the current directory and a flag in a value position would become a path, so a
command could write outside the state directory and the paths the user named, and a profiler
started from the arguments would already be writing there.

These options take a path, and each must be followed by a value:

- Inputs: `--repo`, `--project`, `--place`, `--story`, `--scene`, `--compare`, `--batch`,
  `--fixture`, `--module`, `--model`, `--harness`, `--actions`, `--plugin`, `--load`,
  `--animations`, `--frame-times`, `--snapshot`, `--snapshot-dir`, `--mount` and `--instance`.
- Outputs: `--out`, `--dir`, `--profile-out`, `--dump-scene` and `--dependencies`.
- File or inline JSON: `--controls` and `--context`. Inline JSON stays accepted, because the same
  value can be a file name or the JSON itself.
- `--roots`, where an empty value is valid. Leaving `--roots` out takes the roots of the project's
  place, while `--roots ""` means no roots at all, with or without explicit mounts.

A missing, empty, blank, flag-like or NUL-containing value is refused with a plain error such as
`--out needs a nonempty value`.

Positional paths follow the same rule: the input of `profile report`, both inputs of `profile diff`,
the first and optional second input of `profile view` and `profile render`, and both inputs of
`cost compare`. A required input must be present. An empty profile input is refused because it
would select the `profile.json` in the current folder, a profile the user never named. Ordinary
checkout builds keep their earlier handling of these arguments.

The same check runs on every route into the binary that does not come through the command line
parser:

- The arguments of engine batch jobs, both for jobs that run in the runner and for jobs that run in
  a child process.
- The `argv` of render and sequence service requests.
- The required `out` of each service request, and the optional `project` of `/stories?project=`.
- The `scene` and `out` of each headless batch entry. The whole manifest is checked before the first
  entry runs, so a bad later entry cannot leave the outputs of the earlier ones.

Starting the service may already have created its own state and log. A refused request creates no
render outputs.

### Keeping the path check complete

A hand-kept list of path options kept missing ones, so the ordinary standalone test target
(`native/tests/support/path_contract.rs`) finds them in the source instead. It reads the real CLI
parsers, Clap's generated options, and the launch, recorder and profile parsers of the pinned engine,
which it finds through locked Cargo metadata. Every option it finds must be in the production path
table or in a short list of values that are not paths (numbers, booleans, selectors and labels). It
also reads the request and entry fields that the service, the engine batch, the headless batch and
the sequence options use, and the service's endpoints, so that a new field or endpoint fails the
test until someone classifies it.

A positional input has no option name to search for. The inventory instead lists the profile
commands' inputs and fingerprints the bodies of the argument parsers and command dispatchers it
reviewed, the pinned engine's included. A change to one fails the test until someone reviews its
positional inputs and updates their validation, the inventory and the fingerprint. This catches a
new positional path even in a parser that used to accept only named options. Clap's generated
positional arguments are checked separately.

The installed tests take their option list from the production table, never from a copy. They try
incomplete values through commands, batch jobs and both work endpoints, and the service and the
profiled recording and render tests assert that nothing was written. These rejection tests also run
in the Windows workflow subset, because they stop before GPU startup. The release workflow runs the
inventory explicitly (`path_contract::`) before the installed tests.

### Where the workflow runs them

The Linux and macOS `build` jobs package the marked `dist` binary they just built, then build the
unmarked comparison binary and the test program with the release profile and run the inventory and the
installed tests against the binary in the zip.

On Windows the two builds run on separate runners, so the installed tests run in a third job.
`windows-build` is a matrix of the two profiles. The `dist` job builds the marked binary and
packages it. The `tests` job builds the unmarked comparison binary and the test program
(`standalone-*.exe`) with the release profile, runs the inventory with the cargo command the other platforms use, and
uploads those two files with a record of its workspace path.

`windows-validation` then starts on a fresh runner. It checks out the same commit, downloads the
two files back to the paths they were built at, and unpacks the zip that `dist` made. It starts the
test program directly instead of through cargo, against the `rur-native.exe` from that zip, so the
installed tests exercise the file that will be published. It runs every installed test except the
five that need a GPU. The test program has two absolute paths compiled in, the checkout
(`CARGO_MANIFEST_DIR`) and the comparison binary (`CARGO_BIN_EXE_rur-native`). The job compares the
recorded workspace path with its own and fails if they differ, and it fails if there is not exactly
one test program. `smoke` and `publish` wait for it.

`windows-validation` installs neither Rust nor npm packages. None of the installed tests runs Cargo;
only the inventory does, to find the pinned engine's sources through `cargo metadata`. One test
starts the runner's Node as a stand-in ViewportFrame worker it writes itself, which takes Node's
standard library only.

The project comparison tests also run a checkout binary, which `cargo test --release` builds for the
target without `RUR_RELEASE_BUILD`. It has to be unmarked: if both binaries were standalone, the
comparison would prove nothing. The `release` profile keeps it apart from the `dist` binary that
gets packaged. The tests first check that each binary is in the mode its name says, by looking at
where it writes its cache. They then compare the two binaries on roots in both orders, linked roots,
data roots, place names and recordings with a client GUI.

- Linux uses software Vulkan and macOS uses Metal.
- Windows skips the headless capture and sequence tests because the runner has no GPU. The
  project comparisons and render-service place checks run on every platform.
- The `smoke` job then checks the packaged executable on a fresh runner of each platform: scene
  export on Windows, PNG drawing on Linux and macOS.
- No runner has Studio's fonts or textures.
