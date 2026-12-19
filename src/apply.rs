//! Applying a theme: render every target, then write, then reload.
//!
//! `docs/config.md` decides the order. Every target renders before anything is written, and
//! every write is staged before any of them replaces the file it is going to, so a failure
//! anywhere leaves the machine on the theme it already had.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use thiserror::Error;

use crate::catalog::Catalog;
use crate::config::{Config, Target, TargetName};
use crate::platform::{Host, Platform};
use crate::state::{State, StateError};
use crate::template::{Template, TemplateError};
use crate::theme::{ThemeId, Variant};

/// What an apply did.
#[derive(Debug)]
pub struct Applied {
    theme: ThemeId,
    written: Vec<TargetName>,
    reloaded: Vec<TargetName>,
    failures: Vec<ReloadError>,
}

impl Applied {
    /// The theme that was applied.
    #[must_use]
    pub fn theme(&self) -> &ThemeId {
        &self.theme
    }

    /// The targets that were written, in the order the config writes them.
    #[must_use]
    pub fn written(&self) -> &[TargetName] {
        &self.written
    }

    /// The targets whose reload ran and succeeded.
    #[must_use]
    pub fn reloaded(&self) -> &[TargetName] {
        &self.reloaded
    }

    /// Every reload that did not succeed. The files it would have reloaded are written.
    #[must_use]
    pub fn failures(&self) -> &[ReloadError] {
        &self.failures
    }
}

/// A reload that did not run, or ran and failed.
#[derive(Debug, Error)]
pub enum ReloadError {
    /// The command could not be started.
    #[error("{name}: cannot run `{command}`: {source}")]
    Start {
        /// The target the command belongs to.
        name: TargetName,
        /// The command, as the config writes it.
        command: String,
        /// The IO error.
        source: std::io::Error,
    },
    /// The command ran and exited non-zero.
    #[error("{name}: `{command}` {status}")]
    Status {
        /// The target the command belongs to.
        name: TargetName,
        /// The command, as the config writes it.
        command: String,
        /// How it exited.
        status: ExitStatus,
    },
}

/// Applying a theme failed, before anything was written.
#[derive(Debug, Error)]
pub enum ApplyError {
    /// The theme is not in `themes/`.
    #[error("themes/ holds no theme named `{theme}`")]
    UnknownTheme {
        /// The theme that was asked for.
        theme: ThemeId,
    },
    /// A target's own themes name none for the mode being applied.
    #[error("target `{target}` names no theme for {variant}")]
    NoTheme {
        /// The target whose themes are short one mode.
        target: TargetName,
        /// The mode that was being applied.
        variant: Variant,
    },
    /// Selecting the targets to apply failed.
    #[error(transparent)]
    Select(#[from] SelectError),
    /// `--only` was used to write before any theme was applied to every target.
    #[error("--only needs a theme applied to every target first: run `vanadis apply <theme>` once")]
    NoWholeApply,
    /// A template could not be read.
    #[error("{}: {source}", .path.display())]
    Template {
        /// The template the read failed on.
        path: PathBuf,
        /// The IO error.
        source: std::io::Error,
    },
    /// A template could not be rendered.
    #[error(transparent)]
    Render(#[from] TemplateError),
    /// An output could not be written.
    #[error("{}: {source}", .path.display())]
    Write {
        /// The file the write failed on.
        path: PathBuf,
        /// The IO error.
        source: std::io::Error,
    },
    /// The state file could not be read or written.
    #[error(transparent)]
    State(#[from] StateError),
}

/// One target rendered, waiting to be written.
///
/// It carries its target's `reload` so that everything an apply still has to do is reachable
/// from the render alone, and nothing downstream has to hold the config open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    name: TargetName,
    template: PathBuf,
    output: PathBuf,
    reload: Vec<String>,
    contents: String,
}

impl Rendered {
    /// The target this was rendered from.
    #[must_use]
    pub fn name(&self) -> &TargetName {
        &self.name
    }

    /// The template it was rendered from.
    #[must_use]
    pub fn template(&self) -> &Path {
        &self.template
    }

    /// The file it would be written to.
    #[must_use]
    pub fn output(&self) -> &Path {
        &self.output
    }

    /// What runs after the write, empty when nothing runs.
    #[must_use]
    pub fn reload(&self) -> &[String] {
        &self.reload
    }

    /// The rendered output.
    #[must_use]
    pub fn contents(&self) -> &str {
        &self.contents
    }
}

/// Every target rendered, and what it takes to record the apply.
///
/// Holding one is the point at which an apply is known to succeed as far as rendering goes.
/// [`Plan::commit`] is what reads the state file and writes; dropping the plan reads nothing
/// and writes nothing, which is what lets a preview run before any theme has been applied.
#[derive(Debug)]
pub struct Plan {
    theme: ThemeId,
    state: PathBuf,
    whole: bool,
    renders: Vec<Rendered>,
}

impl Plan {
    /// The theme being applied.
    #[must_use]
    pub fn theme(&self) -> &ThemeId {
        &self.theme
    }

    /// Every target, rendered, in the order the config writes them.
    #[must_use]
    pub fn renders(&self) -> &[Rendered] {
        &self.renders
    }

    /// Writes every render, records the theme, and runs each reload.
    ///
    /// The state the apply leaves behind is worked out first, so a partial apply with nothing
    /// to diverge from fails before the first byte is written.
    ///
    /// # Errors
    ///
    /// Returns what stopped the write. A failed reload is reported in [`Applied::failures`]
    /// rather than here: the files are written by then.
    pub fn commit(self) -> Result<Applied, ApplyError> {
        let next = advance(
            State::load(&self.state)?,
            &self.theme,
            &self.renders,
            self.whole,
        )?;

        write(&self.renders)?;
        next.store(&self.state)?;

        let (reloaded, failures) = reload(&self.renders);
        Ok(Applied {
            theme: self.theme,
            written: self.renders.into_iter().map(|render| render.name).collect(),
            reloaded,
            failures,
        })
    }
}

/// Applies `theme`, or applies it to the targets `only` names.
///
/// The state file at `state` records what was applied, and is written after every output is
/// in place and before any reload runs.
///
/// # Errors
///
/// Returns what stopped the apply. Nothing is written unless every target renders.
pub fn apply(
    config: &Config,
    catalog: &Catalog,
    theme: &ThemeId,
    host: &Host,
    only: &[TargetName],
    state: &Path,
) -> Result<Applied, ApplyError> {
    plan(config, catalog, theme, host, only, state)?.commit()
}

/// Renders what applying `theme` would write, without writing any of it.
///
/// This is the whole of an apply up to the first byte hitting disk, so a caller that wants to
/// show a diff runs exactly what a caller that wants to write runs. The state file is not
/// read here: `--only` changes which targets render and nothing about what one renders to.
///
/// # Errors
///
/// Returns what would stop the apply, before anything is written.
pub fn plan(
    config: &Config,
    catalog: &Catalog,
    theme: &ThemeId,
    host: &Host,
    only: &[TargetName],
    state: &Path,
) -> Result<Plan, ApplyError> {
    let selection = select(config, host, only)?;
    let renders = selection
        .targets()
        .iter()
        .map(|target| render(catalog, target, theme))
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Plan {
        theme: theme.clone(),
        state: state.to_owned(),
        whole: only.is_empty(),
        renders,
    })
}

/// Renders `target` from `theme`, resolving the target's own themes first.
///
/// # Errors
///
/// Returns the theme that is missing, the template that could not be read, or every token
/// the theme does not define.
pub fn render(catalog: &Catalog, target: &Target, theme: &ThemeId) -> Result<Rendered, ApplyError> {
    let applied = catalog.get(theme).ok_or_else(|| ApplyError::UnknownTheme {
        theme: theme.clone(),
    })?;
    let id = pinned(target, theme, applied.variant())?;
    let source = catalog
        .get(&id)
        .ok_or_else(|| ApplyError::UnknownTheme { theme: id.clone() })?;
    let text =
        std::fs::read_to_string(target.template()).map_err(|source| ApplyError::Template {
            path: target.template().to_owned(),
            source,
        })?;

    Ok(Rendered {
        name: target.name().clone(),
        template: target.template().to_owned(),
        output: target.output().to_owned(),
        reload: target.reload().to_vec(),
        contents: Template::new(target.template(), text).render(source.tokens())?,
    })
}

/// The targets a `select` call keeps, and how many it passed over.
///
/// `off()` is the count of targets this machine's [`Platform`] passed over. With `only` given
/// it is always zero: a named target that is off is [`SelectError::Off`] rather than a count,
/// because `--only` is a request about one target rather than a question about the whole set.
#[derive(Debug)]
pub(crate) struct Selection<'a> {
    targets: Vec<&'a Target>,
    off: usize,
}

impl<'a> Selection<'a> {
    /// The targets to act on, in the order `config.toml` writes them.
    pub(crate) fn targets(&self) -> &[&'a Target] {
        &self.targets
    }

    /// How many targets this machine's platform passed over.
    pub(crate) fn off(&self) -> usize {
        self.off
    }
}

/// `select` could not settle which targets this run touches.
#[derive(Debug, Error)]
pub enum SelectError {
    /// `--only` named a target the config does not have.
    #[error("config.toml has no target named `{name}`")]
    UnknownTarget {
        /// The name that was asked for.
        name: TargetName,
    },
    /// `--only` named a target this machine's platform passes over.
    #[error("{name} is off on {platform}")]
    Off {
        /// The target that was named.
        name: TargetName,
        /// The platform it is off on.
        platform: Platform,
    },
    /// A target names a platform, and this machine's OS is outside the vocabulary.
    #[error("{os} is not a platform vanadis knows, and config.toml names one")]
    UnknownHost {
        /// The OS `host` was read from.
        os: String,
    },
}

/// The platform `target` is off on, or `None` when it runs on `host`.
///
/// A target with no `platforms` always runs, so `host` is never consulted for it. One that
/// names platforms needs `host`'s own, which is where a machine outside the vocabulary becomes
/// [`SelectError::UnknownHost`] rather than a quiet non-match.
fn off_on(target: &Target, host: &Host) -> Result<Option<Platform>, SelectError> {
    let Some(platforms) = target.platforms() else {
        return Ok(None);
    };
    let platform = host.platform().ok_or_else(|| SelectError::UnknownHost {
        os: host.os().to_owned(),
    })?;
    Ok((!platforms.has(platform)).then_some(platform))
}

/// The targets this run touches: every one this machine's platform keeps, or the ones `only`
/// names.
///
/// With `only` empty, every target is walked once: one with no `platforms` is always kept, and
/// one that names platforms is kept or counted off depending on `host`. With `only` non-empty,
/// each name is looked up first, so an undefined name is [`SelectError::UnknownTarget`] before
/// the platform is ever asked about, and a defined name this machine's platform passes over is
/// [`SelectError::Off`].
///
/// # Errors
///
/// Returns the name `only` gave that the config does not have, the target `only` named that
/// this machine's platform is off on, or the OS this machine reports when a target needs its
/// platform and it is outside the vocabulary.
pub(crate) fn select<'a>(
    config: &'a Config,
    host: &Host,
    only: &[TargetName],
) -> Result<Selection<'a>, SelectError> {
    if only.is_empty() {
        let mut targets = Vec::new();
        let mut off = 0;
        for target in config.targets() {
            if off_on(target, host)?.is_none() {
                targets.push(target);
            } else {
                off += 1;
            }
        }
        return Ok(Selection { targets, off });
    }

    let mut seen = BTreeSet::new();
    let mut targets = Vec::new();
    for name in only {
        let target = config
            .targets()
            .iter()
            .find(|target| target.name() == name)
            .ok_or_else(|| SelectError::UnknownTarget { name: name.clone() })?;
        if let Some(platform) = off_on(target, host)? {
            return Err(SelectError::Off {
                name: name.clone(),
                platform,
            });
        }
        if seen.insert(name.clone()) {
            targets.push(target);
        }
    }
    Ok(Selection { targets, off: 0 })
}

/// The theme `target` takes: its own for this mode, or the one being applied.
pub(crate) fn pinned(
    target: &Target,
    applied: &ThemeId,
    variant: Variant,
) -> Result<ThemeId, ApplyError> {
    let Some(themes) = target.themes() else {
        return Ok(applied.clone());
    };
    themes
        .theme(variant)
        .cloned()
        .ok_or_else(|| ApplyError::NoTheme {
            target: target.name().clone(),
            variant,
        })
}

/// The state after this apply.
///
/// A whole apply replaces it. A partial one moves the targets it writes off a theme that is
/// already recorded, so there has to be one.
fn advance(
    previous: Option<State>,
    theme: &ThemeId,
    renders: &[Rendered],
    whole: bool,
) -> Result<State, ApplyError> {
    if whole {
        return Ok(State::new(theme.clone()));
    }

    let mut state = previous.ok_or(ApplyError::NoWholeApply)?;
    for render in renders {
        state.record(render.name.clone(), theme.clone());
    }
    Ok(state)
}

/// Writes every render, staging all of them before any replaces the file it is going to.
fn write(renders: &[Rendered]) -> Result<(), ApplyError> {
    let mut staged = Vec::new();
    for render in renders {
        match stage(render) {
            Ok(path) => staged.push((path, &render.output)),
            Err(error) => {
                for (path, _) in &staged {
                    let _ = std::fs::remove_file(path);
                }
                return Err(error);
            }
        }
    }

    for (path, output) in staged {
        std::fs::rename(&path, output).map_err(|source| ApplyError::Write {
            path: output.clone(),
            source,
        })?;
    }
    Ok(())
}

/// The file a write to `output` would replace, when that is not `output` itself.
///
/// [`stage`] creates the directories on the way, writes beside the output and renames onto
/// it, so what a write lands on is `output`'s directory resolved and `output`'s own name. The
/// final component is not followed: `docs/config.md` decides that an output which is a symlink
/// is replaced rather than written through, so the file that changes is the link.
///
/// The directory need not exist yet, since an apply creates it. The deepest ancestor that does
/// exist is what resolves, which is what catches a linked `~/.config/bat` under a `themes/`
/// nothing has created.
///
/// `None` when nothing on the way resolves elsewhere, which is every output on a machine with
/// no links between it and the config, and `None` when no ancestor exists to resolve at all.
#[must_use]
pub fn landing(output: &Path) -> Option<PathBuf> {
    let mut tail = vec![output.file_name()?];
    let mut directory = output.parent()?;

    let resolved = loop {
        if let Ok(resolved) = std::fs::canonicalize(directory) {
            break resolved;
        }
        tail.push(directory.file_name()?);
        directory = directory.parent()?;
    };

    let landing = tail
        .iter()
        .rev()
        .fold(resolved, |path, name| path.join(name));
    (landing != output).then_some(landing)
}

/// Writes one render beside the file it is going to, and returns where it put it.
fn stage(render: &Rendered) -> Result<PathBuf, ApplyError> {
    let failed = |path: &Path, source: std::io::Error| ApplyError::Write {
        path: path.to_owned(),
        source,
    };

    if let Some(parent) = render.output.parent() {
        std::fs::create_dir_all(parent).map_err(|source| failed(parent, source))?;
    }

    let Some(name) = render.output.file_name() else {
        return Err(failed(
            &render.output,
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a file path"),
        ));
    };
    let mut staged = name.to_owned();
    staged.push(".vanadis-new");
    let staged = render.output.with_file_name(staged);

    std::fs::write(&staged, &render.contents).map_err(|source| failed(&staged, source))?;
    keep_mode(&staged, &render.output, &render.template)
        .map_err(|source| failed(&staged, source))?;
    Ok(staged)
}

/// Gives `staged` the mode `output` already has, or the one `template` has when it is new.
#[cfg(unix)]
fn keep_mode(staged: &Path, output: &Path, template: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let mode = std::fs::metadata(output)
        .or_else(|_| std::fs::metadata(template))
        .map(|metadata| metadata.permissions().mode());
    match mode {
        Ok(mode) => std::fs::set_permissions(staged, std::fs::Permissions::from_mode(mode)),
        Err(_) => Ok(()),
    }
}

/// The filesystem records no mode to keep.
#[cfg(not(unix))]
fn keep_mode(_staged: &Path, _output: &Path, _template: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Runs each target's reload, in order. A failure stops nothing.
fn reload(renders: &[Rendered]) -> (Vec<TargetName>, Vec<ReloadError>) {
    let mut reloaded = Vec::new();
    let mut failures = Vec::new();

    for render in renders {
        let Some((program, arguments)) = render.reload.split_first() else {
            continue;
        };
        let name = render.name.clone();
        let command = render.reload.join(" ");

        match Command::new(program).args(arguments).status() {
            Ok(status) if status.success() => reloaded.push(name),
            Ok(status) => failures.push(ReloadError::Status {
                name,
                command,
                status,
            }),
            Err(source) => failures.push(ReloadError::Start {
                name,
                command,
                source,
            }),
        }
    }

    (reloaded, failures)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parses `source` as a config, the same four arguments `src/config.rs`'s own test helper
    /// passes.
    fn config(source: &str) -> Config {
        Config::parse(
            Path::new("/cfg/config.toml"),
            source,
            Path::new("/cfg"),
            Some(Path::new("/home/ada")),
        )
        .unwrap()
    }

    /// A target name, for `only`.
    fn name(text: &str) -> TargetName {
        TargetName::parse(text).unwrap()
    }

    /// One `[[targets]]` entry, pinned to `platform` when it names one.
    ///
    /// `src/config.rs`'s test module composes its fixtures from a short reusable `TARGET`
    /// constant; this does the same thing for a fixture that needs more than one target.
    fn entry(name: &str, platform: Option<&str>) -> String {
        let base = format!(
            "[[targets]]\nname = \"{name}\"\ntemplate = \"{name}.in\"\noutput = \"{name}.out\"\n"
        );
        match platform {
            Some(platform) => base + &format!("platforms = [\"{platform}\"]\n"),
            None => base,
        }
    }

    const PLAIN: &str =
        "[[targets]]\nname = \"nvim\"\ntemplate = \"nvim.in\"\noutput = \"nvim.out\"\n";

    /// `ghostty`, macOS-only, then `nvim`, which runs everywhere.
    fn ghostty_and_nvim() -> String {
        entry("ghostty", Some("macos")) + &entry("nvim", None)
    }

    /// `nvim`, which runs everywhere, then `ghostty`, macOS-only: the platform-naming target is
    /// not first, unlike every other fixture here.
    fn nvim_and_ghostty() -> String {
        entry("nvim", None) + &entry("ghostty", Some("macos"))
    }

    /// `rio`, WSL-only, then `btop`, Linux-only.
    fn rio_and_btop() -> String {
        entry("rio", Some("wsl")) + &entry("btop", Some("linux"))
    }

    #[test]
    fn a_target_without_platforms_is_selected_everywhere() {
        let config = config(PLAIN);
        for os in ["macos", "linux", "windows"] {
            let selection = select(&config, &Host::of(os, None), &[]).unwrap();
            assert_eq!(selection.targets().len(), 1);
            assert_eq!(selection.off(), 0);
        }
    }

    #[test]
    fn a_target_is_selected_on_a_platform_it_names_and_passed_over_elsewhere() {
        let config = config(&ghostty_and_nvim());

        let mac = select(&config, &Host::of("macos", None), &[]).unwrap();
        assert_eq!(mac.targets().len(), 2);
        assert_eq!(mac.off(), 0);

        let linux = select(&config, &Host::of("linux", None), &[]).unwrap();
        assert_eq!(linux.targets().len(), 1);
        assert_eq!(linux.targets()[0].name().as_str(), "nvim");
        assert_eq!(linux.off(), 1);
    }

    #[test]
    fn wsl_is_not_linux_in_either_direction() {
        let config = config(&rio_and_btop());

        let wsl = Host::of("linux", Some("6.6-microsoft-standard-WSL2"));
        let selection = select(&config, &wsl, &[]).unwrap();
        assert_eq!(selection.targets().len(), 1);
        assert_eq!(selection.targets()[0].name().as_str(), "rio");

        let linux = Host::of("linux", None);
        let selection = select(&config, &linux, &[]).unwrap();
        assert_eq!(selection.targets().len(), 1);
        assert_eq!(selection.targets()[0].name().as_str(), "btop");
    }

    #[test]
    fn only_naming_a_target_that_is_off_names_the_platform() {
        let config = config(&ghostty_and_nvim());

        // A name `only` gives that runs here costs nothing off, unlike a whole run that passes
        // some target over.
        let mac = select(&config, &Host::of("macos", None), &[name("ghostty")]).unwrap();
        assert_eq!(mac.off(), 0);

        let error = select(&config, &Host::of("linux", None), &[name("ghostty")]).unwrap_err();
        assert_eq!(error.to_string(), "ghostty is off on linux");
    }

    #[test]
    fn only_naming_a_target_the_config_does_not_define_is_still_unknown() {
        // Review Focus: the off message must never stand in for this one, on a machine where
        // some other target is off.
        let config = config(&ghostty_and_nvim());
        let error = select(&config, &Host::of("linux", None), &[name("nope")]).unwrap_err();
        assert_eq!(error.to_string(), "config.toml has no target named `nope`");
    }

    #[test]
    fn an_unknown_host_is_only_an_error_when_a_target_names_a_platform() {
        let plain = config(PLAIN);
        let config = config(&ghostty_and_nvim());
        let freebsd = Host::of("freebsd", None);
        // No target names a platform: the question is never asked.
        assert_eq!(select(&plain, &freebsd, &[]).unwrap().targets().len(), 1);
        // One does: the machine is named rather than quietly matching nothing.
        let error = select(&config, &freebsd, &[]).unwrap_err();
        assert_eq!(
            error.to_string(),
            "freebsd is not a platform vanadis knows, and config.toml names one"
        );
    }

    #[test]
    fn only_naming_a_target_that_runs_everywhere_is_fine_on_an_unknown_host() {
        let config = config(&ghostty_and_nvim());
        let selection = select(&config, &Host::of("freebsd", None), &[name("nvim")]).unwrap();
        assert_eq!(selection.targets().len(), 1);
    }

    #[test]
    fn an_unknown_host_is_an_error_even_when_the_platform_naming_target_is_not_first() {
        let config = config(&nvim_and_ghostty());
        let error = select(&config, &Host::of("freebsd", None), &[]).unwrap_err();
        assert_eq!(
            error.to_string(),
            "freebsd is not a platform vanadis knows, and config.toml names one"
        );
    }

    /// An empty directory to build paths in, named after the test.
    ///
    /// `CARGO_TARGET_TMPDIR` is set only for integration and bench targets, so a unit test has
    /// to find its own. The process id is in the path because two `cargo test` runs at once
    /// would otherwise share it, and the first thing this does is delete it.
    fn directory(test: &str) -> PathBuf {
        let directory = std::env::temp_dir()
            .join(format!("vanadis-apply-{}", std::process::id()))
            .join(test);
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();

        // The temporary directory is itself reached through a link on some machines, and this
        // is testing what links under it do.
        std::fs::canonicalize(&directory).unwrap()
    }

    #[test]
    fn resolves_nothing_for_an_output_with_no_link_on_the_way() {
        let root = directory("plain");
        assert_eq!(landing(&root.join("themes/one.conf")), None);
    }

    #[test]
    fn resolves_nothing_for_a_path_with_no_ancestor_at_all() {
        assert_eq!(landing(Path::new("/")), None);
    }

    #[cfg(unix)]
    #[test]
    fn resolves_an_output_under_a_linked_directory() {
        let root = directory("linked-parent");
        std::fs::create_dir_all(root.join("dotfiles/bat")).unwrap();
        std::os::unix::fs::symlink(root.join("dotfiles/bat"), root.join("bat")).unwrap();

        assert_eq!(
            landing(&root.join("bat/one.conf")),
            Some(root.join("dotfiles/bat/one.conf"))
        );
    }

    /// The write replaces the link, so the file that changes is the link and not what it
    /// points at.
    #[cfg(unix)]
    #[test]
    fn does_not_follow_an_output_that_is_itself_a_link() {
        let root = directory("linked-output");
        std::fs::create_dir_all(root.join("dotfiles")).unwrap();
        std::fs::write(root.join("dotfiles/one.conf"), "bg=#000000\n").unwrap();
        std::os::unix::fs::symlink(root.join("dotfiles/one.conf"), root.join("one.conf")).unwrap();

        assert_eq!(landing(&root.join("one.conf")), None);
    }

    /// The case the linked parent hides: an apply creates the directory, so there is nothing
    /// to canonicalize below the link.
    #[cfg(unix)]
    #[test]
    fn resolves_through_a_directory_that_does_not_exist_yet() {
        let root = directory("missing-directory");
        std::fs::create_dir_all(root.join("dotfiles/bat")).unwrap();
        std::os::unix::fs::symlink(root.join("dotfiles/bat"), root.join("bat")).unwrap();

        assert_eq!(
            landing(&root.join("bat/themes/one.conf")),
            Some(root.join("dotfiles/bat/themes/one.conf"))
        );
    }
}
