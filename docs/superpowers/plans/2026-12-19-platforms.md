# `platforms` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A `[[targets]]` entry names the machines it runs on, so one `config.toml` serves a
Mac, a native Linux box and WSL.

**Architecture:** A new `src/platform.rs` holds the closed vocabulary and the detection.
`src/apply.rs::select` is the single place `apply` and `check` agree on which targets a run
touches, so the filter goes there and nothing else changes shape. Consulting the platform is
lazy: a config whose every target runs everywhere never calls `host.platform()`. Detecting the
host is not lazy — `main.rs` calls `Host::detect()` unconditionally, and `detect` always reads
`/proc/sys/kernel/osrelease`.

**Tech Stack:** Rust, `toml_edit` for parsing, `thiserror` for errors, `assert_cmd` for the
integration tests.

**Spec:** [docs/config.md](../../config.md), the `### platforms` section. Read it first; every
message and every rejected alternative below is decided there.

## Global Constraints

- The platform vocabulary is exactly `macos`, `linux`, `wsl`, `windows`, matched case-sensitively.
- Rustfmt and `cargo clippy --all-targets -- -D warnings` are CI gates. Run both before committing.
- `clippy::pedantic = "warn"` plus CI's `-D warnings` makes `# Errors` and `# Panics` sections
  mandatory on the public functions that need them. A doc comment on every public item is this
  crate's house convention, observed throughout `src/`, and not a lint: `missing_docs` is not
  denied anywhere (`Cargo.toml:35` forbids `unsafe_code` and nothing else under `[lints.rust]`).
- `config.toml has no target named `{name}`` must stay byte-identical, including the backticks.
- MSRV is whatever `rust-version` in `Cargo.toml` says; no new dependency.

## Review Focus

- `platforms = "macos"`, a string where the format wants an array: `Problem::Type`, the way
  `reload` reports it, not a panic. Test in Task 2.
- `platforms = [1]`, an array holding a non-string: `Problem::Type` naming `targets.platforms`,
  one per offending element, the way `reload` does. Test in Task 2.
- `--only` naming a target `config.toml` does not define at all, on a machine where some other
  target is off: still `config.toml has no target named ...`, never the off message. Test in Task 3.
- `vanadis render --target <off target>`: renders and prints, because it writes nothing. Test in Task 4.
- Every target off on this machine: `apply` prints `applied <theme>` and no `wrote` line, and
  writes the state file. `check` prints `checked 0 targets, 11 off on linux` and exits zero.
  This already follows from `main.rs:333` guarding the `wrote` line on a non-empty list; the
  test pins it. Test in Task 4.

---

### Task 1: The platform vocabulary and the machine it runs on

**Files:**
- Create: `src/platform.rs`
- Modify: `src/lib.rs` (add `pub mod platform;` and re-export)

**Interfaces:**
- Produces: `Platform` (`MacOs`, `Linux`, `Wsl`, `Windows`), `Platform::parse(&str) -> Option<Platform>`,
  `Platform::as_str(&self) -> &'static str`, `Host`, `Host::detect() -> Host`,
  `Host::of(os: &str, osrelease: Option<&str>) -> Host` (named `Host::reading` in an earlier
  draft of this plan; renamed because `reading` names the I/O `Host::detect` does, not this
  constructor, which only receives values already read),
  `Host::platform(&self) -> Option<Platform>`, `Host::os(&self) -> &str`.
  `Platform` derives `Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash` so it can sit in
  a `BTreeSet`, and `Display` through `as_str`.

- [ ] **Step 1: Write the failing tests** in `src/platform.rs`

```rust
#[test]
fn parses_the_four_names() {
    for name in ["macos", "linux", "wsl", "windows"] {
        assert_eq!(Platform::parse(name).unwrap().as_str(), name);
    }
}

#[test]
fn rejects_a_name_outside_the_vocabulary() {
    assert!(Platform::parse("MacOS").is_none());
    assert!(Platform::parse("freebsd").is_none());
    assert!(Platform::parse("").is_none());
}

#[test]
fn a_microsoft_kernel_release_is_wsl() {
    // WSL 2, then WSL 1: `docs/config.md` names both.
    for release in ["6.6.87.2-microsoft-standard-WSL2", "4.4.0-19041-Microsoft"] {
        let host = Host::reading("linux", Some(release));
        assert_eq!(host.platform(), Some(Platform::Wsl));
    }
}

#[test]
fn anything_else_is_the_os_itself() {
    // A plain release, an unreadable one, and the two platforms that never read it at all.
    assert_eq!(Host::reading("linux", Some("6.12.0-generic")).platform(), Some(Platform::Linux));
    assert_eq!(Host::reading("linux", None).platform(), Some(Platform::Linux));
    assert_eq!(Host::reading("macos", None).platform(), Some(Platform::MacOs));
    assert_eq!(Host::reading("windows", None).platform(), Some(Platform::Windows));
}

#[test]
fn an_os_outside_the_vocabulary_has_no_platform_and_keeps_its_name() {
    let host = Host::reading("freebsd", None);
    assert_eq!(host.platform(), None);
    assert_eq!(host.os(), "freebsd");
}
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test --lib platform`
Expected: FAIL, `Platform` and `Host` are not defined.

- [ ] **Step 3: Implement `src/platform.rs`**

`Host` holds `platform: Option<Platform>` and `os: String`. `Host::reading` is the whole rule
and `Host::detect` is `Self::reading(std::env::consts::OS, std::fs::read_to_string("/proc/sys/kernel/osrelease").ok().as_deref())`.
`reading` maps `os` through `Platform::parse`, then, when the result is `Platform::Linux` and the
release contains `microsoft` case-insensitively, replaces it with `Platform::Wsl`. Match the
substring with `to_ascii_lowercase().contains("microsoft")`; WSL 1 writes it capitalised.

The module doc states what `docs/config.md` decided: four disjoint names, `wsl` not nested under
`linux`, and `$WSL_DISTRO_NAME` not used because it is absent inside a systemd unit or a cron job.

- [ ] **Step 4: Run tests and clippy**

Run: `cargo test --lib platform && cargo clippy --all-targets -- -D warnings`
Expected: PASS, no warnings.

- [ ] **Step 5: Commit**

```bash
git add src/platform.rs src/lib.rs
git commit -m "feat(platform): name the four platforms and detect the machine"
```

---

### Task 2: The `platforms` key parses and is validated

**Files:**
- Modify: `src/config.rs` (`Target`, `Problem`, `Parse::target`, unit tests at the bottom)
- Test: `tests/config.rs`

**Interfaces:**
- Consumes: `Platform`, `Platform::parse` from Task 1.
- Produces: `Platforms(BTreeSet<Platform>)` with `Platforms::has(&self, platform: Platform) -> bool`,
  and `Target::platforms(&self) -> Option<&Platforms>` returning `None` when the key is absent.
  `Some` always holds a non-empty set, since an empty array is a load error.
  Two `Problem` variants: `Problem::Platform { name: String, line: usize }` and
  `Problem::Nowhere { line: usize }`.

- [ ] **Step 1: Write the failing tests** in `src/config.rs`'s test module

```rust
#[test]
fn a_target_without_platforms_runs_everywhere() {
    assert!(target(TARGET).platforms().is_none());
}

#[test]
fn reads_the_platforms_a_target_names() {
    let target = target(&format!("{TARGET}platforms = [\"macos\", \"wsl\"]\n"));
    let platforms = target.platforms().unwrap();
    assert!(platforms.has(Platform::MacOs));
    assert!(platforms.has(Platform::Wsl));
    assert!(!platforms.has(Platform::Linux));
}

#[test]
fn a_platform_written_twice_is_the_platform_written_once() {
    // `platforms` is a membership test, so a repeat changes no answer. This is where it
    // differs from `[cycle]`, which rejects a repeated theme.
    let target = target(&format!("{TARGET}platforms = [\"wsl\", \"wsl\"]\n"));
    assert!(target.platforms().unwrap().has(Platform::Wsl));
}

#[test]
fn rejects_a_platform_outside_the_vocabulary() {
    let problems = problems(&format!("{TARGET}platforms = [\"MacOS\"]\n"));
    assert!(matches!(&problems[..], [Problem::Platform { name, .. }] if name == "MacOS"));
}

#[test]
fn rejects_an_empty_platforms() {
    let problems = problems(&format!("{TARGET}platforms = []\n"));
    assert!(matches!(&problems[..], [Problem::Nowhere { .. }]));
}

#[test]
fn rejects_platforms_that_is_not_an_array() {
    let problems = problems(&format!("{TARGET}platforms = \"macos\"\n"));
    assert!(matches!(&problems[..], [Problem::Type { key, .. }] if key == "targets.platforms"));
}

#[test]
fn rejects_a_platforms_entry_that_is_not_a_string() {
    let problems = problems(&format!("{TARGET}platforms = [1]\n"));
    assert!(matches!(&problems[..], [Problem::Type { key, .. }] if key == "targets.platforms"));
}

#[test]
fn a_target_that_is_off_everywhere_but_one_platform_is_still_validated() {
    // `docs/config.md`: validation is about the file, not the machine. `Config::parse` takes
    // no host, and this is the regression guard for that staying true.
    let problems = problems(&format!(
        "{TARGET}platforms = [\"macos\"]\nthemes = {{ light = \"Not An Id\" }}\n"
    ));
    assert!(matches!(&problems[..], [Problem::Theme { .. }]));
}
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test --lib config::tests`
Expected: FAIL, `platforms` is an unknown key and `Problem::Platform` is not defined.

- [ ] **Step 3: Implement the key**

Add `platforms: Option<Platforms>` to `Target` and the accessor. In `Parse::target`, add
`"platforms"` to the no-op group `"name" | "template" | "output" | "reload"` at
`src/config.rs:533`, **not** an arm of its own beside `"themes"`: `themes` is read inline in
that loop, while `reload` is read afterwards by `Parse::reload` and so is listed as a no-op.
A `platforms` arm that type-checked in the loop would report the problem twice, and
`rejects_platforms_that_is_not_an_array` asserts exactly one. Read it afterwards through a new
`Parse::platforms(&mut self, table: &Table) -> Option<Platforms>` modelled on `Parse::reload`
(`src/config.rs:577`): a non-array is `self.wrong_type("targets.platforms", at, item)`, a
non-string element is `Problem::Type` with the same key, a string that `Platform::parse`
rejects is `Problem::Platform`, and a set that ends up empty with no other problem on the key
is `Problem::Nowhere`. Add both variants to `Problem::line`'s match.

Messages, in the document's voice:

```rust
#[error("line {line}: `{name}` is not a platform: macos, linux, wsl, windows")]
#[error("line {line}: targets.platforms is empty, so the target runs nowhere")]
```

- [ ] **Step 4: Add the end-to-end message test** to `tests/config.rs`

One test, matching how that file already asserts on an invalid config. `tests/config.rs` is a
library-level test (`use vanadis::{Config, ConfigError, ...}`) with no CLI process harness, so
the assertion is on `ConfigError`'s rendered `Display` text, which is exactly what `main.rs`
prints to stderr: a config whose target carries `platforms = ["MacOS"]` fails and the message
names the platform.

- [ ] **Step 5: Run tests and clippy**

Run: `cargo test config && cargo clippy --all-targets -- -D warnings`
Expected: PASS, no warnings.

- [ ] **Step 6: Commit**

```bash
git add src/config.rs tests/config.rs
git commit -m "feat(config): read and validate a target's platforms"
```

---

### Task 3: `select` passes over a target this machine does not run

**Files:**
- Modify: `src/apply.rs` (`select`, `ApplyError`, `plan`, `apply`), `src/check.rs` (`check`,
  `CheckError`, `Report`), `src/lib.rs` (re-exports)

**Interfaces:**
- Consumes: `Host`, `Platform` from Task 1; `Target::platforms`, `Platforms::has` from Task 2.
- Produces:
  - `Selection<'a>` with `targets(&self) -> &[&'a Target]` and `off(&self) -> usize`.
  - `SelectError` with `UnknownTarget { name: TargetName }` (message moved verbatim from
    `ApplyError`), `Off { name: TargetName, platform: Platform }`, and `UnknownHost { os: String }`.
  - `select(config: &'a Config, host: &Host, only: &[TargetName]) -> Result<Selection<'a>, SelectError>`.
  - `plan(config, catalog, theme, host, only, state) -> Result<Plan, ApplyError>` and
    `apply(config, catalog, theme, host, only, state) -> Result<Applied, ApplyError>`, with
    `host: &Host` inserted after `theme`.
  - `check(config, catalog, theme, state, host, only) -> Result<Report, CheckError>`, with
    `host: &Host` inserted after `state`.
  - `Report::off(&self) -> usize`.
  - `ApplyError::UnknownTarget` and `CheckError::UnknownTarget` are replaced by
    `#[error(transparent)] Select(#[from] SelectError)` in both enums.

- [ ] **Step 1: Write the failing tests** in `src/apply.rs`'s test module

That module has no config helper (`src/apply.rs:508` holds only `directory`). Add
`fn config(source: &str) -> Config`, calling `Config::parse` with the same four arguments
`src/config.rs:738` passes, and build each fixture below from a `&str` of `[[targets]]`
entries. `plain` in the last test is a config whose single target names no platform.

```rust
#[test]
fn a_target_without_platforms_is_selected_everywhere() {
    // config holds one target with no `platforms`
    for os in ["macos", "linux", "windows"] {
        let selection = select(&config, &Host::reading(os, None), &[]).unwrap();
        assert_eq!(selection.targets().len(), 1);
        assert_eq!(selection.off(), 0);
    }
}

#[test]
fn a_target_is_selected_on_a_platform_it_names_and_passed_over_elsewhere() {
    // config holds `ghostty` with platforms = ["macos"] and `nvim` with none
    let mac = select(&config, &Host::reading("macos", None), &[]).unwrap();
    assert_eq!(mac.targets().len(), 2);
    assert_eq!(mac.off(), 0);

    let linux = select(&config, &Host::reading("linux", None), &[]).unwrap();
    assert_eq!(linux.targets().len(), 1);
    assert_eq!(linux.targets()[0].name().as_str(), "nvim");
    assert_eq!(linux.off(), 1);
}

#[test]
fn wsl_is_not_linux_in_either_direction() {
    // config holds `rio` with platforms = ["wsl"] and `btop` with platforms = ["linux"]
    let wsl = Host::reading("linux", Some("6.6-microsoft-standard-WSL2"));
    let selection = select(&config, &wsl, &[]).unwrap();
    assert_eq!(selection.targets().len(), 1);
    assert_eq!(selection.targets()[0].name().as_str(), "rio");
}

#[test]
fn only_naming_a_target_that_is_off_names_the_platform() {
    let error = select(&config, &Host::reading("linux", None), &[name("ghostty")]).unwrap_err();
    assert_eq!(error.to_string(), "ghostty is off on linux");
}

#[test]
fn only_naming_a_target_the_config_does_not_define_is_still_unknown() {
    // Review Focus: the off message must never stand in for this one, on a machine where
    // some other target is off.
    let error = select(&config, &Host::reading("linux", None), &[name("nope")]).unwrap_err();
    assert_eq!(error.to_string(), "config.toml has no target named `nope`");
}

#[test]
fn an_unknown_host_is_only_an_error_when_a_target_names_a_platform() {
    let freebsd = Host::reading("freebsd", None);
    // No target names a platform: the question is never asked.
    assert_eq!(select(&plain, &freebsd, &[]).unwrap().targets().len(), 1);
    // One does: the machine is named rather than quietly matching nothing.
    let error = select(&config, &freebsd, &[]).unwrap_err();
    assert_eq!(error.to_string(), "freebsd is not a platform vanadis knows, and config.toml names one");
}
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test --lib apply::tests`
Expected: FAIL, `select` takes two arguments and `Selection` is not defined.

- [ ] **Step 3: Implement the filter**

`select` walks `config.targets()` once. A target whose `platforms()` is `None` is always kept.
A target that names platforms needs the host's platform, so the first such target is where
`host.platform()` being `None` becomes `SelectError::UnknownHost`. With `only` non-empty, the
name is looked up first, so an undefined name reports `UnknownTarget` before anything asks
about the platform, and a defined name that is off reports `Off`. `off()` counts the targets
the platform passed over; with `only` given it is zero, because a named off target errored.

Messages:

```rust
#[error("{name} is off on {platform}")]
#[error("{os} is not a platform vanadis knows, and config.toml names one")]
```

- [ ] **Step 4: Thread `host` through `plan`, `apply` and `check`**

Each already calls `select`; they gain the parameter and map `SelectError` through `#[from]`.
`check` carries `selection.off()` into `Report`. Delete `ApplyError::UnknownTarget` and
`CheckError::UnknownTarget`, whose message now lives in `SelectError`. Update `src/lib.rs` to
export `SelectError`. `Selection` stays `pub(crate)`: `select` itself is `pub(crate)`, so a
public `Selection` would be a type no caller outside the crate could obtain.

- [ ] **Step 5: Run the whole suite and clippy**

Run: `cargo test && cargo clippy --all-targets -- -D warnings`
Expected: PASS. Existing callers in `src/main.rs` will not compile until Task 4; fix them
minimally here with `Host::detect()` so the gate is green, and Task 4 settles the output.

- [ ] **Step 6: Commit**

```bash
git add src/apply.rs src/check.rs src/lib.rs src/main.rs
git commit -m "feat(apply): pass over a target this machine does not run"
```

---

### Task 4: The commands say what they passed over

**Files:**
- Modify: `src/main.rs` (`check`, and the `Host::detect()` call sites)
- Test: `tests/check.rs`, `tests/apply.rs`, `tests/render.rs`

**Interfaces:**
- Consumes: `Host::detect`, `Report::off` from Tasks 1 and 3.

- [ ] **Step 1: Write the failing integration tests**

`tests/check.rs`, using the harness that file already has:

```rust
// A target off on this machine is not a `missing` finding, and the count says so.
// The fixture config carries one target with platforms = ["macos"]; CI runs linux.
#[test]
fn check_passes_over_a_target_this_machine_does_not_run() { /* stdout holds
    "checked 1 target, 1 off on linux", exit 0, and no "missing" line */ }

#[test]
fn check_says_nothing_extra_when_it_passes_over_nothing() { /* stdout is
    "checked 2 targets\n" exactly */ }

#[test]
fn check_on_a_config_of_only_foreign_targets_is_clean() { /* Review Focus:
    "checked 0 targets, 2 off on linux", exit 0 */ }

#[test]
fn check_only_naming_an_off_target_fails_and_names_the_platform() { /* stderr holds
    "ghostty is off on linux", non-zero */ }
```

`tests/apply.rs`:

```rust
#[test]
fn apply_writes_nothing_for_a_target_this_machine_does_not_run() { /* the mac target's
    output does not exist afterwards, the linux one does */ }

#[test]
fn apply_on_a_config_of_only_foreign_targets_writes_the_state_file() { /* Review Focus:
    stdout is "applied <theme>" with no "wrote" line, and the state file holds the theme */ }
```

`tests/render.rs`:

```rust
#[test]
fn render_target_is_not_filtered_by_platform() { /* Review Focus: `render --target ghostty`
    on linux prints the rendered template and exits zero */ }
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test --test check --test apply --test render`
Expected: FAIL on the new tests; the fixture configs do not carry `platforms` yet.

- [ ] **Step 3: Add the clause to `check`'s clean line**

`src/main.rs:433-435` prints `checked {checked} target{plural}`. Append
`, {off} off on {platform}` when `report.off()` is not zero. The platform is the one
`Host::detect()` found; a non-zero `off` is only reachable when the host has one.

- [ ] **Step 4: Run the whole suite and clippy**

Run: `cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --check`
Expected: PASS, no warnings, no diff.

- [ ] **Step 5: Commit**

```bash
git add src/main.rs tests/
git commit -m "feat(check): count the targets the platform passed over"
```

---

### Task 5: The shipped skill carries the key

**Files:**
- Modify: `skills/vanadis/SKILL.md`

The skill documents a user's `config.toml` and carries nothing about this codebase
(`CLAUDE.md`). It needs the `platforms` row in whatever table lists the `[[targets]]` keys, the
four names, and the one sentence that matters to a user writing the file: a target without the
key runs everywhere, and `wsl` is not `linux`. Nothing about `select`, `Host`, or the rejected
alternatives.

- [ ] **Step 1: Read `skills/vanadis/SKILL.md` and find how it presents the other keys**
- [ ] **Step 2: Add `platforms` in that shape**
- [ ] **Step 3: Commit**

```bash
git add skills/vanadis/SKILL.md
git commit -m "docs(skill): document the platforms key"
```
