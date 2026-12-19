//! The golden test the renderer exists to pass.
//!
//! Every template in `tests/fixtures/templates/`, rendered against the reference theme, must
//! be byte-identical to its counterpart in `tests/fixtures/expected/`. A diff means the
//! renderer is wrong, not the fixture.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use vanadis::{Template, Theme};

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
    // Review Focus: `render --target ghostty` on linux prints the rendered template and
    // exits zero. `ghostty` carries platforms = ["macos"]; `render --target` writes nothing,
    // so it is the harmless half of inspecting a target from a machine that does not run it.
    let (config, state) = workspace("render-platforms-off", "platforms");
    let output = vanadis(
        &config,
        &state,
        &["render", "--target", "ghostty", "--theme", "paper-light"],
    );
    assert!(output.status.success());
    assert_eq!(stdout(&output), "bg=#eeeeee\n");
}
