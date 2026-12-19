//! The golden test the renderer exists to pass.
//!
//! Every template in `tests/fixtures/templates/`, rendered against the reference theme, must
//! be byte-identical to its counterpart in `tests/fixtures/expected/`. A diff means the
//! renderer is wrong, not the fixture.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use vanadis::{Host, Platform, Template, Theme};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_owned()
}

fn fixtures() -> PathBuf {
    root().join("tests/fixtures")
}

/// A copy of `fixture`, and an empty state directory beside it.
///
/// Mirrors the harness `tests/check.rs` and `tests/apply.rs` already have, for the one test
/// here that drives the binary instead of the library directly.
fn workspace(test: &str, fixture: &str) -> (PathBuf, PathBuf) {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    let _ = fs::remove_dir_all(&base);

    let config = base.join("config");
    copy(&fixtures().join(fixture), &config);

    let state = base.join("state");
    fs::create_dir_all(&state).unwrap();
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

/// This machine's own platform, or `None` when its OS is outside the four vanadis knows.
///
/// `platforms` is a closed vocabulary and every machine is exactly one of the four, so a
/// fixture naming a platform statically is right on one machine and wrong on the other
/// three. The one test below asks this instead, and builds its `platforms` value from the
/// answer.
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
    let (config, state) = workspace(test, "platforms");
    fs::write(config.join("config.toml"), toml).unwrap();
    (config, state)
}

/// The fixture templates, as `MANIFEST.tsv` lists them.
fn manifest() -> Vec<PathBuf> {
    let text = fs::read_to_string(fixtures().join("MANIFEST.tsv")).unwrap();
    text.lines()
        .skip(1)
        .filter(|line| !line.is_empty())
        .map(|line| fixtures().join(line.split('\t').next().unwrap()))
        .collect()
}

/// The reference theme: `tests/fixtures/palette.json` in the format themes are written in.
///
/// `tests/theme.rs` is what proves the two carry the same colours.
fn palette() -> Theme {
    Theme::load(&root().join("docs/examples/papercolor-light.toml")).unwrap()
}

#[test]
fn renders_every_fixture_template_byte_for_byte() {
    let palette = palette();
    let templates = manifest();
    assert_eq!(
        templates.len(),
        11,
        "MANIFEST.tsv should list eleven templates"
    );

    for template in templates {
        let relative = template
            .strip_prefix(fixtures().join("templates"))
            .unwrap()
            .to_owned();
        let expected_path = fixtures()
            .join("expected")
            .join(relative.with_extension(""));

        let source = fs::read_to_string(&template).unwrap();
        let rendered = Template::new(&template, source)
            .render(palette.tokens())
            .unwrap();
        let expected = fs::read_to_string(&expected_path).unwrap();

        assert_eq!(
            rendered,
            expected,
            "{} does not match {}",
            template.display(),
            expected_path.display()
        );
    }
}

#[test]
fn render_target_is_not_filtered_by_platform() {
    // Review Focus: `render --target ghostty` on a machine `ghostty` is off on still prints
    // the rendered template and exits zero. `render --target` writes nothing, so it is the
    // harmless half of inspecting a target from a machine that does not run it.
    let Some(host) = host_platform() else {
        eprintln!(
            "SKIPPED render_target_is_not_filtered_by_platform: this machine's OS is \
             outside the four platforms vanadis knows"
        );
        return;
    };
    let toml = platforms_config(&[("ghostty", Some(foreign(host)))]);
    let (config, state) = platforms_tree("render-platforms-off", &toml);

    let output = vanadis(
        &config,
        &state,
        &["render", "--target", "ghostty", "--theme", "paper-light"],
    );
    assert!(output.status.success());
    assert_eq!(stdout(&output), "bg=#eeeeee\n");
}
