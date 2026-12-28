//! Where the user's files live: each from its environment variable, else
//! the default.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::policy::ensure_outside_repo;

#[derive(Debug, Default, Clone)]
pub struct Config {
    /// The user's dump of the title (`CMAC_GAME_DIR`).
    pub game_dir: Option<PathBuf>,
    /// Root for all derived data (`CMAC_CACHE_DIR`). Always outside the
    /// repository.
    pub cache_dir: PathBuf,
    /// What titles write and must keep, persistent local storage
    /// (`CMAC_DATA_DIR`). Never inside the cache, which may be deleted at
    /// any time.
    pub data_dir: PathBuf,
}

impl Config {
    /// Loads configuration from the environment.
    pub fn load() -> Result<Self> {
        let cache_dir = env_path("CMAC_CACHE_DIR").map_or_else(|| default_dir("cache"), Ok)?;
        let data_dir = env_path("CMAC_DATA_DIR").map_or_else(|| default_dir("data"), Ok)?;
        Ok(Config { game_dir: env_path("CMAC_GAME_DIR"), cache_dir, data_dir })
    }

    /// Returns `<cache>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn cache_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.cache_dir, sub)
    }

    /// Returns `<data>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn data_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.data_dir, sub)
    }
}

fn subdir(root: &Path, sub: &str) -> Result<PathBuf> {
    let dir = root.join(sub);
    ensure_outside_repo(&dir)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

/// Which cache folder [`Config::load`] took, by kind (2026-12-27, the cold-cache flights: the
/// start line and the black box's `cache.from` say it; the path itself is never a meta). The
/// launcher always sets `CMAC_CACHE_DIR`, so the kind is worked out from the folder, not from
/// whether the variable is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheFrom {
    /// The launcher's own, `<user base>\mudskipper\cmac\cache` (or under the old user folder
    /// name, `revictory`): what the launcher hands every run unless a folder is typed.
    LauncherDefault,
    /// `CMAC_CACHE_DIR` not set (or empty once its spaces and quotes are gone): the engine's
    /// default folder.
    EngineDefault,
    /// Any other folder: typed in the launcher's Extra, or set by hand.
    Elsewhere,
}

impl CacheFrom {
    /// The word for the start line and the black box.
    pub fn word(self) -> &'static str {
        match self {
            CacheFrom::LauncherDefault => "launcher-default",
            CacheFrom::EngineDefault => "engine-default",
            CacheFrom::Elsewhere => "elsewhere",
        }
    }
}

/// The launcher's user folder names under its user base (`mudskipper_core::config`'s
/// `USER_DIR` and `OLD_USER_DIR`).
const LAUNCHER_USER_DIRS: [&str; 2] = ["mudskipper", "revictory"];

/// The kind of the cache folder `dir` that [`Config::load`] took, for the value `env` of
/// `CMAC_CACHE_DIR` (read as [`env_path_value`] reads it) and the launcher's user base `base`
/// ([`launcher_base`]). Folders are compared without case, as Windows does. Pure.
pub fn cache_from(env: Option<&OsStr>, dir: &Path, base: Option<&Path>) -> CacheFrom {
    if env.and_then(env_path_value).is_none() {
        return CacheFrom::EngineDefault;
    }
    let folded = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    let dir = folded(dir);
    let launcher = base.is_some_and(|base| {
        LAUNCHER_USER_DIRS.iter().any(|name| folded(&base.join(name).join("cmac").join("cache")) == dir)
    });
    if launcher { CacheFrom::LauncherDefault } else { CacheFrom::Elsewhere }
}

/// The launcher's user base, found as the launcher finds it (`mudskipper_core::config`'s
/// `user_base`): `LOCALAPPDATA`, else `XDG_CACHE_HOME`, else `.cache` in `HOME`.
pub fn launcher_base() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_CACHE_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
}

/// What asked for a pipelines folder other than `<cache>/pipelines`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelinesFrom {
    /// `CMAC_PIPELINE_CACHE_DIR`.
    Env,
    /// `pipeline_cache_dir` in the title's settings file.
    Settings,
}

/// The pipelines folder asked for and what asked: the environment's
/// (`CMAC_PIPELINE_CACHE_DIR`) before the settings file's
/// (`pipeline_cache_dir`). An empty value, or `default` in the file, asks
/// for none: `<cache>/pipelines` is then the folder.
pub fn pipelines_override(env: Option<&OsStr>, setting: Option<&str>) -> Option<(PathBuf, PipelinesFrom)> {
    // Surrounding spaces and quotes go, as cmd keeps them (`set X="D:\a b"`);
    // a value that is no Unicode is taken as it is.
    let env = env.map(|v| v.to_str().map_or(v, |s| OsStr::new(unquoted(s))));
    if let Some(dir) = env.filter(|v| !v.is_empty()) {
        return Some((PathBuf::from(dir), PipelinesFrom::Env));
    }
    let dir = setting
        .map(unquoted)
        .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("default"))?;
    Some((PathBuf::from(dir), PipelinesFrom::Settings))
}

fn unquoted(value: &str) -> &str {
    value.trim().trim_matches('"').trim()
}

/// The path variable `name` as [`Config::load`] reads it ([`env_path_value`]):
/// `None` when unset, or empty once its spaces and quotes are gone.
pub fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).and_then(|v| env_path_value(&v))
}

/// An environment value as a path: surrounding spaces and quotes go, as cmd
/// keeps them (`set CMAC_CACHE_DIR="D:\my cache"`); a value that is no
/// Unicode is taken as it is. Empty after that, as unset.
pub fn env_path_value(v: &OsStr) -> Option<PathBuf> {
    let v = v.to_str().map_or(v, |s| OsStr::new(unquoted(s)));
    if v.is_empty() { None } else { Some(PathBuf::from(v)) }
}

/// Returns `dir` as an absolute path, creating it, after checking that it is
/// outside the source tree: a cache folder kept elsewhere than under the
/// cache's root.
pub fn cache_dir_at(dir: &Path) -> Result<PathBuf> {
    let dir = std::path::absolute(dir).with_context(|| format!("resolving {}", dir.display()))?;
    ensure_outside_repo(&dir)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

/// `%LOCALAPPDATA%/cmac/<name>` (elsewhere the XDG or home cache).
fn default_dir(name: &str) -> Result<PathBuf> {
    let base = default_base(
        std::env::var_os("LOCALAPPDATA").as_deref(),
        std::env::var_os("XDG_CACHE_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
    .context("cannot determine a user directory; set CMAC_CACHE_DIR and CMAC_DATA_DIR")?;
    Ok(base.join("cmac").join(name))
}

/// The folder [`default_dir`] is under: `LOCALAPPDATA`, else
/// `XDG_CACHE_HOME`, else `.cache` in `HOME`. A value that is empty or not
/// absolute is as unset (the XDG base directory rule), so the folders are
/// never made relative to whatever folder cmac was started in.
fn default_base(
    local: Option<&OsStr>,
    xdg: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Option<PathBuf> {
    let absolute = |v: Option<&OsStr>| v.map(PathBuf::from).filter(|p| p.is_absolute());
    absolute(local)
        .or_else(|| absolute(xdg))
        .or_else(|| absolute(home).map(|h| h.join(".cache")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(v: &str) -> Option<&OsStr> {
        Some(OsStr::new(v))
    }

    #[test]
    fn the_cache_folder_says_which_kind_it_is() {
        let base = Path::new(r"C:\base\Local");
        let own = base.join("mudskipper").join("cmac").join("cache");
        let own_s = own.to_string_lossy().into_owned();
        let engine = Path::new(r"C:\base\Local\cmac\cache");
        assert_eq!(cache_from(None, engine, Some(base)), CacheFrom::EngineDefault);
        assert_eq!(cache_from(env(""), engine, Some(base)), CacheFrom::EngineDefault);
        assert_eq!(cache_from(env("  \"\"  "), engine, Some(base)), CacheFrom::EngineDefault, "only spaces and quotes");
        assert_eq!(cache_from(env(&own_s), &own, Some(base)), CacheFrom::LauncherDefault);
        let upper = PathBuf::from(own_s.to_uppercase());
        assert_eq!(cache_from(env(&own_s), &upper, Some(base)), CacheFrom::LauncherDefault, "no case, as Windows");
        let old = base.join("revictory").join("cmac").join("cache");
        assert_eq!(cache_from(env("x"), &old, Some(base)), CacheFrom::LauncherDefault, "the old user folder");
        assert_eq!(cache_from(env(r"D:\cold"), Path::new(r"D:\cold"), Some(base)), CacheFrom::Elsewhere);
        assert_eq!(cache_from(env(&own_s), &own, None), CacheFrom::Elsewhere, "no base known");
        assert_eq!(CacheFrom::LauncherDefault.word(), "launcher-default");
        assert_eq!(CacheFrom::EngineDefault.word(), "engine-default");
        assert_eq!(CacheFrom::Elsewhere.word(), "elsewhere");
    }

    #[test]
    fn neither_asks_for_no_pipelines_folder() {
        assert_eq!(pipelines_override(None, None), None);
    }

    #[test]
    fn the_environment_names_the_pipelines_folder() {
        assert_eq!(
            pipelines_override(env(r"D:\pso"), None),
            Some((PathBuf::from(r"D:\pso"), PipelinesFrom::Env))
        );
    }

    #[test]
    fn the_settings_file_names_the_pipelines_folder() {
        assert_eq!(
            pipelines_override(None, Some(r"E:\cmac\pipelines")),
            Some((PathBuf::from(r"E:\cmac\pipelines"), PipelinesFrom::Settings))
        );
    }

    #[test]
    fn the_environment_wins_over_the_settings_file() {
        assert_eq!(
            pipelines_override(env(r"D:\pso"), Some(r"E:\cmac\pipelines")),
            Some((PathBuf::from(r"D:\pso"), PipelinesFrom::Env))
        );
    }

    #[test]
    fn an_empty_environment_value_is_as_unset() {
        assert_eq!(pipelines_override(env(""), None), None);
        assert_eq!(
            pipelines_override(env(""), Some(r"E:\cmac\pipelines")),
            Some((PathBuf::from(r"E:\cmac\pipelines"), PipelinesFrom::Settings))
        );
    }

    #[test]
    fn default_or_nothing_in_the_settings_file_is_as_unset() {
        for nothing in ["", "   ", "default", "Default", " default ", "\"\""] {
            assert_eq!(pipelines_override(None, Some(nothing)), None, "{nothing:?}");
        }
        assert_eq!(
            pipelines_override(env(r"D:\pso"), Some("default")),
            Some((PathBuf::from(r"D:\pso"), PipelinesFrom::Env))
        );
    }

    #[test]
    fn the_settings_file_value_is_trimmed_and_unquoted() {
        assert_eq!(
            pipelines_override(None, Some("  \"E:\\my cache\\pipelines\" ")),
            Some((PathBuf::from(r"E:\my cache\pipelines"), PipelinesFrom::Settings))
        );
    }

    /// cmd keeps the quotes of `set CMAC_PIPELINE_CACHE_DIR="D:\my pso"` and
    /// the space before `&&`; the variable is read as the file's value is.
    #[test]
    fn the_environment_value_is_trimmed_and_unquoted() {
        for value in ["\"D:\\my pso\"", "D:\\my pso ", " \"D:\\my pso\" "] {
            assert_eq!(
                pipelines_override(env(value), None),
                Some((PathBuf::from(r"D:\my pso"), PipelinesFrom::Env)),
                "{value:?}"
            );
        }
        // Quotes alone are as unset.
        assert_eq!(pipelines_override(env("\"\""), None), None);
    }

    /// A plain, unquoted value passes through byte-identical.
    #[test]
    fn a_plain_environment_value_is_taken_as_it_is() {
        assert_eq!(env_path_value(OsStr::new(r"D:\pso")), Some(PathBuf::from(r"D:\pso")));
    }

    /// cmd keeps the quotes of `set CMAC_CACHE_DIR="D:\my pso"`; the value is
    /// read as `pipelines_override` reads it, and quotes alone are as unset.
    #[test]
    fn an_environment_path_value_is_trimmed_and_unquoted() {
        assert_eq!(
            env_path_value(OsStr::new("\"D:\\my pso\"")),
            Some(PathBuf::from(r"D:\my pso"))
        );
        assert_eq!(env_path_value(OsStr::new("\"\"")), None);
    }

    /// A folder of this test's own under the system's temporary folder.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cmac-core-config-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_cache_folder_elsewhere_is_created_and_absolute() {
        let root = scratch("made");
        let made = cache_dir_at(&root.join("a").join("pipelines")).expect("a folder under the temporary folder");
        assert!(made.is_absolute());
        assert!(made.is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cache_folder_that_cannot_be_made_is_refused() {
        let root = scratch("refused");
        std::fs::create_dir_all(&root).expect("the scratch folder");
        let file = root.join("a-file");
        std::fs::write(&file, b"").expect("the scratch file");
        assert!(cache_dir_at(&file.join("pipelines")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An empty `XDG_CACHE_HOME` (exported blank by some session scripts)
    /// or `LOCALAPPDATA` is as unset, and a relative one is ignored, as the
    /// XDG base directory rule asks: the folders must not land relative to
    /// the current folder.
    #[cfg(unix)]
    #[test]
    fn an_empty_or_relative_base_folder_is_as_unset() {
        let home = env("/home/u");
        let cache = Some(PathBuf::from("/home/u/.cache"));
        assert_eq!(default_base(None, env(""), home), cache);
        assert_eq!(default_base(env(""), None, home), cache);
        assert_eq!(default_base(env(""), env(""), home), cache);
        assert_eq!(default_base(None, env("cache"), home), cache);
        assert_eq!(default_base(None, None, env("")), None);
        assert_eq!(
            default_base(None, env("/xdg"), home),
            Some(PathBuf::from("/xdg"))
        );
        assert_eq!(
            default_base(env("/local"), env("/xdg"), home),
            Some(PathBuf::from("/local"))
        );
    }

    /// Relative and drive-relative Windows paths are as unset, so defaults
    /// never depend on the current folder.
    #[cfg(windows)]
    #[test]
    fn windows_default_base_ignores_relative_paths_and_uses_priority_order() {
        let home = env(r"C:\Users\u");
        let home_cache = Some(PathBuf::from(r"C:\Users\u\.cache"));
        assert_eq!(default_base(None, env("cache"), home), home_cache);
        assert_eq!(default_base(None, env(r"E:xdg"), home), home_cache);
        assert_eq!(
            default_base(env("cache"), env(r"E:\xdg"), home),
            Some(PathBuf::from(r"E:\xdg"))
        );
        assert_eq!(
            default_base(None, env(r"E:\xdg"), home),
            Some(PathBuf::from(r"E:\xdg"))
        );
        assert_eq!(
            default_base(env(r"D:\local"), env(r"E:\xdg"), home),
            Some(PathBuf::from(r"D:\local"))
        );
    }

    #[test]
    fn a_cache_folder_inside_the_source_tree_is_refused() {
        let inside = Path::new(env!("CARGO_MANIFEST_DIR")).join("pipelines-never-made");
        assert!(cache_dir_at(&inside).is_err());
        assert!(!inside.exists());
    }
}
