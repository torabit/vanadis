//! `vanadis check`, driven as the user drives it.
//!
//! The golden tree is assembled rather than checked in: `tests/fixtures/check/config.toml`
//! points at `tests/fixtures/templates/` and `tests/fixtures/expected/`, and the helper
//! below copies both in beside it. Golden data is written in one place only.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use vanadis::{Host, Platform};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_owned()
}

fn fixtures() -> PathBuf {
    root().join("tests/fixtures")
}

/// An empty directory to build a workspace in, and an empty state directory beside it.
fn workspace(test: &str) -> (PathBuf, PathBuf) {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    let _ = fs::remove_dir_all(&base);

    let state = base.join("state");
    fs::create_dir_all(&state).unwrap();
    (base.join("config"), state)
}

/// A copy of `fixture`, and an empty state directory beside it.
fn tree(test: &str, fixture: &str) -> (PathBuf, PathBuf) {
    let (config, state) = workspace(test);
    copy(&fixtures().join(fixture), &config);
    (config, state)
}

/// This machine's own platform, or `None` when its OS is outside the four vanadis knows.
///
/// `platforms` is a closed vocabulary and every machine is exactly one of the four, so a
/// fixture naming a platform statically is right on one machine and wrong on the other
/// three. Every test below asks this instead, and builds its `platforms` value from the
/// answer, which is what makes the assertion right everywhere rather than only on CI.
fn host_platform() -> Option<Platform> {
    Host::detect().platform()
}

/// A platform that is not `host`, so a target naming it is always passed over here.
fn foreign(host: Platform) -> Platform {
    [
        Platform::MacOs,
        Platform::Linux,
        Platform::Wsl,
        Platform::Windows,
    ]
    .into_iter()
    .find(|&platform| platform != host)
    .unwrap()
}

/// One `[[targets]]` entry per `(name, platform)` pair, each writing to `out/{name}.conf`.
/// `None` omits the `platforms` key, so the target runs everywhere; `Some` writes it as that
/// one platform.
fn platforms_config(targets: &[(&str, Option<Platform>)]) -> String {
    targets
        .iter()
        .copied()
        .map(|(name, platform)| {
            let mut entry = format!(
                "[[targets]]\nname = \"{name}\"\ntemplate = \"templates/simple.in\"\noutput = \"out/{name}.conf\"\n"
            );
            if let Some(platform) = platform {
                let _ = writeln!(entry, "platforms = [\"{platform}\"]");
            }
            entry
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A copy of `tests/fixtures/platforms` (a template and a theme, no checked-in
/// `config.toml`), with `toml` written in as the config this test needs.
fn platforms_tree(test: &str, toml: &str) -> (PathBuf, PathBuf) {
    let (config, state) = tree(test, "platforms");
    fs::write(config.join("config.toml"), toml).unwrap();
    (config, state)
}

/// The eleven golden templates, their golden outputs, and the theme they were rendered from.
fn golden(test: &str) -> (PathBuf, PathBuf) {
    let (config, state) = tree(test, "check");
    copy(&fixtures().join("templates"), &config.join("templates"));
    copy(&fixtures().join("expected"), &config.join("expected"));

    let themes = config.join("themes");
    fs::create_dir_all(&themes).unwrap();
    fs::copy(
        root().join("docs/examples/papercolor-light.toml"),
        themes.join("papercolor-light.toml"),
    )
    .unwrap();
    (config, state)
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

fn vanadis(config: &Path, state: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_vanadis"))
        .args(args)
        .env("VANADIS_CONFIG", config)
        .env("XDG_STATE_HOME", state)
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

#[test]
fn finds_nothing_wrong_with_the_golden_outputs() {
    let (config, state) = golden("check-golden");
    let output = vanadis(&config, &state, &["check", "papercolor-light"]);
    assert!(output.status.success(), "{}", stdout(&output));
    assert_eq!(stdout(&output), "checked 11 targets\n");
}

#[test]
fn reports_an_output_that_was_edited_by_hand() {
    let (config, state) = golden("check-edited");
    let edited = config.join("expected/hunk/config.toml");
    let text = fs::read_to_string(&edited).unwrap();
    fs::write(&edited, text.replace("#eeeeee", "#ffffff")).unwrap();

    let output = vanadis(&config, &state, &["check", "papercolor-light"]);
    assert!(!output.status.success());
    assert!(stdout(&output).contains("hunk"), "{}", stdout(&output));
}

#[test]
fn leaves_every_other_target_alone_when_one_has_drifted() {
    let (config, state) = golden("check-edited-only");
    let edited = config.join("expected/hunk/config.toml");
    let text = fs::read_to_string(&edited).unwrap();
    fs::write(&edited, text.replace("#eeeeee", "#ffffff")).unwrap();

    let output = vanadis(&config, &state, &["check", "papercolor-light"]);
    assert_eq!(stdout(&output).lines().count(), 1, "{}", stdout(&output));
}

#[test]
fn reports_an_output_that_does_not_exist() {
    let (config, state) = golden("check-missing");
    fs::remove_file(config.join("expected/zsh/palette.zsh")).unwrap();

    let output = vanadis(&config, &state, &["check", "papercolor-light"]);
    assert!(!output.status.success());
    assert!(stdout(&output).contains("zsh"), "{}", stdout(&output));
}

#[test]
fn reports_every_token_the_assigned_theme_does_not_define() {
    let (config, state) = tree("check-undefined", "apply-broken");
    let output = vanadis(&config, &state, &["check", "paper-light"]);
    assert!(!output.status.success());
    assert!(
        stdout(&output).contains("colors.nope"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn checks_only_the_target_that_was_named() {
    let (config, state) = tree("check-only", "apply-broken");
    let output = vanadis(
        &config,
        &state,
        &["check", "paper-light", "--only", "first"],
    );
    assert!(!output.status.success());
    assert!(stdout(&output).contains("first"), "{}", stdout(&output));
    assert!(
        !stdout(&output).contains("colors.nope"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn checks_the_theme_the_state_file_records() {
    let (config, state) = tree("check-state", "apply");
    let applied = vanadis(&config, &state, &["apply", "paper-light"]);
    assert!(applied.status.success(), "{}", stderr(&applied));

    let output = vanadis(&config, &state, &["check"]);
    assert!(output.status.success(), "{}", stdout(&output));
}

#[test]
fn reports_a_target_edited_since_it_was_applied() {
    let (config, state) = tree("check-state-drift", "apply");
    vanadis(&config, &state, &["apply", "paper-light"]);
    fs::write(config.join("out/one.conf"), "bg=#ffffff\n").unwrap();

    let output = vanadis(&config, &state, &["check"]);
    assert!(!output.status.success());
    assert!(stdout(&output).contains("one"), "{}", stdout(&output));
}

#[test]
fn follows_the_theme_a_partial_apply_moved_a_target_to() {
    let (config, state) = tree("check-state-only", "apply");
    vanadis(&config, &state, &["apply", "paper-light"]);
    vanadis(&config, &state, &["apply", "nord", "--only", "two"]);

    let output = vanadis(&config, &state, &["check"]);
    assert!(output.status.success(), "{}", stdout(&output));
}

#[test]
fn refuses_a_check_that_names_no_theme_before_one_is_applied() {
    let (config, state) = tree("check-unapplied", "apply");
    let output = vanadis(&config, &state, &["check"]);
    assert!(!output.status.success());
    assert!(!stderr(&output).is_empty());
}

#[test]
fn resolves_a_theme_through_the_auto_table() {
    let (config, state) = tree("check-auto", "apply");
    vanadis(&config, &state, &["apply", "--variant", "dark"]);

    let output = vanadis(&config, &state, &["check", "--variant", "dark"]);
    assert!(output.status.success(), "{}", stdout(&output));
}

#[test]
fn refuses_an_only_that_names_no_target() {
    let (config, state) = tree("check-unknown-target", "apply");
    let output = vanadis(&config, &state, &["check", "paper-light", "--only", "nope"]);
    assert!(!output.status.success());
    assert!(!stderr(&output).is_empty());
}

/// Removes `token` from the theme `id` in `config`, leaving the theme otherwise as written.
fn undefine(config: &Path, id: &str, token: &str) {
    let path = config.join("themes").join(format!("{id}.toml"));
    let text = fs::read_to_string(&path).unwrap();
    let kept: Vec<&str> = text
        .lines()
        .filter(|line| !line.starts_with(&format!("{token} = ")))
        .collect();
    fs::write(&path, kept.join("\n") + "\n").unwrap();
}

/// An applied tree, so the only thing left for `check` to find is what a test puts there.
fn applied(test: &str) -> (PathBuf, PathBuf) {
    let (config, state) = tree(test, "apply");
    let output = vanadis(&config, &state, &["apply", "paper-light"]);
    assert!(output.status.success(), "{}", stderr(&output));
    (config, state)
}

#[test]
fn reports_a_core_role_the_theme_does_not_define() {
    let (config, state) = applied("check-core-role");
    undefine(&config, "paper-light", "linenr");

    let output = vanadis(&config, &state, &["check", "paper-light"]);
    assert!(!output.status.success());
    assert!(
        stdout(&output).contains("role.linenr"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn reports_a_core_ansi_slot_the_theme_does_not_define() {
    let (config, state) = applied("check-core-ansi");
    undefine(&config, "paper-light", "7");

    let output = vanadis(&config, &state, &["check", "paper-light"]);
    assert!(!output.status.success());
    assert!(stdout(&output).contains("ansi.7"), "{}", stdout(&output));
}

#[test]
fn passes_a_theme_that_defines_the_whole_core() {
    let (config, state) = applied("check-core-whole");
    let output = vanadis(&config, &state, &["check", "paper-light"]);
    assert!(output.status.success(), "{}", stdout(&output));
}

#[test]
fn names_the_incomplete_theme_once_however_many_targets_are_on_it() {
    let (config, state) = applied("check-core-once");
    undefine(&config, "paper-light", "linenr");

    let output = vanadis(&config, &state, &["check", "paper-light"]);
    let named = stdout(&output)
        .lines()
        .filter(|line| line.starts_with("paper-light:"))
        .count();
    assert_eq!(named, 1, "{}", stdout(&output));
}

#[test]
fn says_nothing_about_a_theme_no_target_in_the_run_is_on() {
    let (config, state) = applied("check-core-unused");
    undefine(&config, "sea-light", "linenr");

    // Only `pinned` is on sea-light, and `--only two` leaves it out of the run.
    let output = vanadis(&config, &state, &["check", "paper-light", "--only", "two"]);
    assert!(output.status.success(), "{}", stdout(&output));
}

#[test]
fn reports_the_theme_a_pinned_target_is_on() {
    let (config, state) = applied("check-core-pinned");
    undefine(&config, "sea-light", "linenr");

    let output = vanadis(&config, &state, &["check", "paper-light"]);
    assert!(!output.status.success());
    assert!(stdout(&output).contains("sea-light"), "{}", stdout(&output));
}

/// A target named for this machine's own platform, and one named for a platform that is
/// not: the first is always kept here, the second is always passed over.
fn off_and_kept(host: Platform) -> String {
    platforms_config(&[("ghostty", Some(foreign(host))), ("nvim", Some(host))])
}

#[test]
fn check_passes_over_a_target_this_machine_does_not_run() {
    // A target off on this machine is not a `missing` finding, and the count says so.
    let Some(host) = host_platform() else {
        eprintln!(
            "SKIPPED check_passes_over_a_target_this_machine_does_not_run: this machine's \
             OS is outside the four platforms vanadis knows"
        );
        return;
    };
    let (config, state) = platforms_tree("check-platforms-off", &off_and_kept(host));
    let applied = vanadis(&config, &state, &["apply", "paper-light"]);
    assert!(applied.status.success(), "{}", stderr(&applied));

    let output = vanadis(&config, &state, &["check", "paper-light"]);
    assert!(output.status.success(), "{}", stdout(&output));
    assert_eq!(
        stdout(&output),
        format!("checked 1 target, 1 off on {host}\n")
    );
    assert!(!stdout(&output).contains("missing"), "{}", stdout(&output));
}

#[test]
fn check_says_nothing_extra_when_it_passes_over_nothing() {
    let (config, state) = tree("check-platforms-none-off", "platforms-plain");
    let applied = vanadis(&config, &state, &["apply", "paper-light"]);
    assert!(applied.status.success(), "{}", stderr(&applied));

    let output = vanadis(&config, &state, &["check", "paper-light"]);
    assert!(output.status.success(), "{}", stdout(&output));
    assert_eq!(stdout(&output), "checked 2 targets\n");
}

#[test]
fn check_on_a_config_of_only_foreign_targets_is_clean() {
    // Review Focus: "checked 0 targets, N off on {host}", exit 0.
    let Some(host) = host_platform() else {
        eprintln!(
            "SKIPPED check_on_a_config_of_only_foreign_targets_is_clean: this machine's OS \
             is outside the four platforms vanadis knows"
        );
        return;
    };
    let elsewhere = foreign(host);
    let toml = platforms_config(&[("one", Some(elsewhere)), ("two", Some(elsewhere))]);
    let (config, state) = platforms_tree("check-platforms-foreign", &toml);

    let output = vanadis(&config, &state, &["check", "paper-light"]);
    assert!(output.status.success(), "{}", stdout(&output));
    assert_eq!(
        stdout(&output),
        format!("checked 0 targets, 2 off on {host}\n")
    );
}

#[test]
fn check_only_naming_an_off_target_fails_and_names_the_platform() {
    let Some(host) = host_platform() else {
        eprintln!(
            "SKIPPED check_only_naming_an_off_target_fails_and_names_the_platform: this \
             machine's OS is outside the four platforms vanadis knows"
        );
        return;
    };
    let (config, state) = platforms_tree("check-platforms-only-off", &off_and_kept(host));
    let output = vanadis(
        &config,
        &state,
        &["check", "paper-light", "--only", "ghostty"],
    );
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains(&format!("ghostty is off on {host}")),
        "{}",
        stderr(&output)
    );
}
