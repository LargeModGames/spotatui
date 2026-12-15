//! `spotatui plugin` subcommand: a thin git-based installer for Lua plugins.
//!
//! Plugins are git repositories cloned into the app config directory's
//! `plugins/<name>/`, where the
//! engine loads `main.lua` (or `init.lua`) at startup. Installed plugins are tracked in a
//! `plugins.lock` file next to the `plugins/` directory so they can be listed and updated.

use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;

use anyhow::{anyhow, bail, Context, Result};
use clap::{Arg, ArgAction, ArgMatches, Command};
use serde::{Deserialize, Serialize};

/// Build the `plugin` subcommand tree.
pub fn plugin_subcommand() -> Command {
  Command::new("plugin")
    .version(env!("CARGO_PKG_VERSION"))
    .author(env!("CARGO_PKG_AUTHORS"))
    .about("Install and manage Lua plugins")
    .long_about(
      "Manage Lua plugins installed from git repositories. Plugins are cloned into \
the spotatui config directory's plugins/<name>/ and loaded at startup (main.lua, or init.lua). \
Requires `git` on your PATH.",
    )
    .subcommand_required(true)
    .arg_required_else_help(true)
    .subcommand(
      Command::new("add")
        .about("Install a plugin from a git repository")
        .long_about(
          "Install a plugin by cloning a git repository. Accepts a GitHub shorthand \
(owner/repo) or any git URL (https://..., git@...).",
        )
        .arg(
          Arg::new("repo")
            .required(true)
            .value_name("REPO")
            .help("owner/repo (GitHub) or a full git URL"),
        )
        .arg(
          Arg::new("force")
            .short('f')
            .long("force")
            .action(ArgAction::SetTrue)
            .help("Reinstall if the plugin is already present"),
        ),
    )
    .subcommand(
      Command::new("list")
        .visible_alias("ls")
        .about("List installed plugins"),
    )
    .subcommand(
      Command::new("remove")
        .visible_alias("rm")
        .about("Remove an installed plugin")
        .arg(
          Arg::new("name")
            .required(true)
            .value_name("NAME")
            .help("Name of the plugin to remove"),
        ),
    )
    .subcommand(
      Command::new("update")
        .about("Update installed plugins to their latest commit")
        .arg(
          Arg::new("name")
            .value_name("NAME")
            .help("Plugin to update (updates all plugins if omitted)"),
        ),
    )
    .subcommand(
      Command::new("new")
        .about("Scaffold a new plugin to start from")
        .long_about(
          "Create a new directory plugin in the spotatui config directory's plugins/<name>/ with a working \
main.lua and a README.md to edit and publish.",
        )
        .arg(
          Arg::new("name")
            .required(true)
            .value_name("NAME")
            .help("Name of the plugin to create"),
        )
        .arg(
          Arg::new("force")
            .short('f')
            .long("force")
            .action(ArgAction::SetTrue)
            .help("Overwrite an existing plugin directory of the same name"),
        ),
    )
}

/// Entry point dispatched from `runtime/`. Resolves the config dir and runs the chosen action.
pub fn handle_plugin_command(matches: &ArgMatches) -> Result<()> {
  let config_dir = crate::core::user_config::default_app_config_dir()
    .context("could not determine the spotatui config directory (no home directory found)")?;

  match matches.subcommand() {
    Some(("add", m)) => {
      let repo = m.get_one::<String>("repo").expect("repo is required");
      add_plugin(&config_dir, repo, m.get_flag("force"))
    }
    Some(("list", _)) => list_plugins(&config_dir),
    Some(("remove", m)) => {
      let name = m.get_one::<String>("name").expect("name is required");
      remove_plugin(&config_dir, name)
    }
    Some(("update", m)) => update_plugins(&config_dir, m.get_one::<String>("name")),
    Some(("new", m)) => {
      let name = m.get_one::<String>("name").expect("name is required");
      new_plugin(&config_dir, name, m.get_flag("force"))
    }
    _ => unreachable!("clap enforces a subcommand"),
  }
}

// --- actions ---

fn add_plugin(config_dir: &Path, spec: &str, force: bool) -> Result<()> {
  let spec = parse_repo_spec(spec)?;
  ensure_git()?;

  let plugins_dir = config_dir.join("plugins");
  std::fs::create_dir_all(&plugins_dir)
    .with_context(|| format!("creating {}", plugins_dir.display()))?;
  let dest = plugins_dir.join(&spec.name);

  if dest.exists() && !force {
    bail!(
      "plugin '{}' is already installed. Use `--force` to reinstall.",
      spec.name
    );
  }

  // Clone next to the installed plugin and swap it in only once the clone
  // worked, so a failed reinstall leaves the old one in place. Dot folders are
  // never plugin names, never listed and never loaded.
  let staged = plugins_dir.join(format!(".{}.new", spec.name));
  remove_dir_if_present(&staged)?;
  println!("Cloning {} into {} ...", spec.url, dest.display());
  if let Err(error) = git_clone(&spec.url, &staged) {
    let _ = remove_dir_if_present(&staged);
    return Err(error);
  }
  // Windows cannot rename onto a folder that exists, so the old one goes first.
  remove_dir_if_present(&dest)?;
  std::fs::rename(&staged, &dest)
    .with_context(|| format!("moving {} to {}", staged.display(), dest.display()))?;
  let rev = git_head_rev(&dest).unwrap_or_default();

  let lock_path = lock_path(config_dir);
  let mut lock = load_lock(&lock_path)?;
  lock.upsert(LockedPlugin {
    name: spec.name.clone(),
    repo: spec.repo.clone(),
    url: spec.url.clone(),
    rev: rev.clone(),
  });
  save_lock(&lock_path, &lock)?;

  println!("Installed plugin '{}' ({})", spec.name, short_rev(&rev));
  println!(
    "Restart spotatui to load it. Bind any commands it registers via the `plugin_commands` map \
in config.yml."
  );
  Ok(())
}

fn remove_dir_if_present(dir: &Path) -> Result<()> {
  match std::fs::remove_dir_all(dir) {
    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
      Err(error).with_context(|| format!("removing {}", dir.display()))
    }
    _ => Ok(()),
  }
}

fn list_plugins(config_dir: &Path) -> Result<()> {
  let lock = load_lock(&lock_path(config_dir))?;
  let plugins_dir = config_dir.join("plugins");

  if lock.plugins.is_empty() {
    println!("No plugins installed.");
    println!("Install one with: spotatui plugin add owner/repo");
  } else {
    println!("Installed plugins:");
    for p in &lock.plugins {
      let present = plugins_dir.join(&p.name).is_dir();
      let marker = if present { "" } else { "  (missing on disk)" };
      println!(
        "  {:<20} {:<24} {}{}",
        p.name,
        p.repo,
        short_rev(&p.rev),
        marker
      );
    }
  }

  // Surface plugins on disk that the lockfile doesn't track (hand-installed or single-file).
  let tracked: Vec<&str> = lock.plugins.iter().map(|p| p.name.as_str()).collect();
  let mut untracked = untracked_plugins(&plugins_dir, &tracked);
  untracked.sort();
  if !untracked.is_empty() {
    println!("\nUntracked plugins (not managed by `spotatui plugin`):");
    for name in untracked {
      println!("  {name}");
    }
  }
  Ok(())
}

fn remove_plugin(config_dir: &Path, name: &str) -> Result<()> {
  if !valid_plugin_name(name) {
    bail!("invalid plugin name '{name}'");
  }
  let lock_path = lock_path(config_dir);
  let mut lock = load_lock(&lock_path)?;
  let dest = config_dir.join("plugins").join(name);

  let was_tracked = lock.remove(name);
  let is_dir = dest.is_dir();
  let is_lua_file = dest.is_file() && dest.extension().and_then(|x| x.to_str()) == Some("lua");

  if !was_tracked && !is_dir && !is_lua_file {
    bail!("no plugin named '{name}' is installed");
  }
  if is_dir {
    std::fs::remove_dir_all(&dest).with_context(|| format!("removing {}", dest.display()))?;
  } else if is_lua_file {
    std::fs::remove_file(&dest).with_context(|| format!("removing {}", dest.display()))?;
  }
  if was_tracked {
    save_lock(&lock_path, &lock)?;
  }

  println!("Removed plugin '{name}'.");
  Ok(())
}

fn update_plugins(config_dir: &Path, name: Option<&String>) -> Result<()> {
  ensure_git()?;
  let lock_path = lock_path(config_dir);
  let mut lock = load_lock(&lock_path)?;
  let plugins_dir = config_dir.join("plugins");

  let targets: Vec<LockedPlugin> = match name {
    Some(name) => {
      let found = lock
        .plugins
        .iter()
        .find(|p| p.name == *name)
        .cloned()
        .ok_or_else(|| anyhow!("no plugin named '{name}' is installed"))?;
      vec![found]
    }
    None => lock.plugins.clone(),
  };

  if targets.is_empty() {
    println!("No plugins to update.");
    return Ok(());
  }

  let mut changed = false;
  let mut failed = 0;
  for target in targets {
    let dir = plugins_dir.join(&target.name);
    if !dir.is_dir() {
      let source = reinstall_repo_arg(&target.url);
      let reinstall = format!("reinstall with `spotatui plugin add {source}`");
      if name.is_some() {
        bail!("plugin '{}' is missing on disk ({reinstall})", target.name);
      }
      println!("  {}: missing on disk, skipping ({reinstall})", target.name);
      continue;
    }
    match git_update(&dir) {
      Ok(()) => {
        let new_rev = git_head_rev(&dir).unwrap_or_default();
        if new_rev != target.rev {
          println!(
            "  {}: {} -> {}",
            target.name,
            short_rev(&target.rev),
            short_rev(&new_rev)
          );
          if let Some(entry) = lock.plugins.iter_mut().find(|p| p.name == target.name) {
            entry.rev = new_rev;
            changed = true;
          }
        } else {
          println!(
            "  {}: already up to date ({})",
            target.name,
            short_rev(&new_rev)
          );
        }
      }
      Err(e) => {
        eprintln!("  {}: update failed: {e}", target.name);
        failed += 1;
      }
    }
  }

  // Record the plugins that did update even when others failed.
  if changed {
    save_lock(&lock_path, &lock)?;
  }
  if failed > 0 {
    bail!("{failed} plugin(s) failed to update");
  }
  Ok(())
}

fn reinstall_repo_arg(source: &str) -> &str {
  if source.contains(['?', '#']) {
    return "<repo-url>";
  }
  // Git's scp syntax uses a fixed SSH user here and has no password field.
  let scp_remote = !source.contains("://")
    && source
      .strip_prefix("git@")
      .and_then(|rest| rest.split_once(':'))
      .is_some_and(|(host, _)| !host.contains('@'));
  if scp_remote
    || url::Url::parse(source).is_ok_and(|url| {
      let ssh_git_user = matches!(url.scheme(), "ssh" | "git+ssh") && url.username() == "git";
      !url.cannot_be_a_base()
        && url.password().is_none()
        && (url.username().is_empty() || ssh_git_user)
    })
  {
    source
  } else {
    "<repo-url>"
  }
}

fn new_plugin(config_dir: &Path, name: &str, force: bool) -> Result<()> {
  if !valid_plugin_name(name) {
    bail!(
      "invalid plugin name '{name}'. Use letters, digits, '.', '_', '-', and don't start with '.'."
    );
  }

  let plugins_dir = config_dir.join("plugins");
  let dest = plugins_dir.join(name);
  if dest.exists() {
    if !force {
      bail!(
        "'{}' already exists. Use `--force` to overwrite.",
        dest.display()
      );
    }
    std::fs::remove_dir_all(&dest)
      .with_context(|| format!("removing existing {}", dest.display()))?;
  }

  std::fs::create_dir_all(&dest).with_context(|| format!("creating {}", dest.display()))?;

  let main_lua = scaffold_main_lua(name);
  let readme = scaffold_readme(name);
  std::fs::write(dest.join("main.lua"), main_lua)
    .with_context(|| format!("writing {}", dest.join("main.lua").display()))?;
  std::fs::write(dest.join("README.md"), readme)
    .with_context(|| format!("writing {}", dest.join("README.md").display()))?;

  println!("Created plugin '{name}' at {}", dest.display());
  println!("Next steps:");
  println!("  1. Edit {}", dest.join("main.lua").display());
  println!(
    "  2. Bind its command in config.yml under `plugin_commands` (e.g. {name}_hello: \"ctrl-h\")"
  );
  println!("  3. Restart spotatui to load it");
  println!("  4. To publish: `git init` in the directory and push to a git host");
  Ok(())
}

fn scaffold_main_lua(name: &str) -> String {
  let api_version = crate::core::plugin_api::API_VERSION;
  format!(
    r#"-- {name}: a spotatui plugin.
-- Suggested key binding (add to config.yml under `plugin_commands`):
--   {name}_hello: "ctrl-h"

spotatui.require_api({api_version})

spotatui.register_command("{name}_hello", function()
  spotatui.notify("hello from {name}", 3)
end)

-- Uncomment to react to track changes:
-- spotatui.on("track_change", function(pb)
--   if pb and pb.track then
--     spotatui.set_playbar(pb.track.name)
--   end
-- end)
"#
  )
}

fn scaffold_readme(name: &str) -> String {
  format!(
    r#"# {name}

A spotatui plugin.

## What it does

Registers a `{name}_hello` command that shows a notification. Edit `main.lua` to make it your own.

## Install

```bash
spotatui plugin add owner/{name}
```

Or copy this directory into the spotatui config directory's `plugins/`.

## Key binding

This plugin registers the `{name}_hello` command. Bind it in `config.yml`:

```yaml
plugin_commands:
  {name}_hello: "ctrl-h"
```
"#
  )
}

// --- repo spec parsing ---

struct RepoSpec {
  /// Local plugin directory name (the repo's last path segment, minus `.git`).
  name: String,
  /// Human-facing source label (e.g. `owner/repo` or the raw URL).
  repo: String,
  /// Git clone URL.
  url: String,
}

/// Parse a plugin spec into a clone URL and a local name.
///
/// Accepts `owner/repo` (GitHub shorthand), `https://host/owner/repo(.git)`, and
/// `git@host:owner/repo(.git)`.
fn parse_repo_spec(spec: &str) -> Result<RepoSpec> {
  let spec = spec.trim();
  if spec.is_empty() {
    bail!("empty plugin spec");
  }

  let is_url = spec.contains("://") || spec.starts_with("git@");
  let (url, repo) = if is_url {
    (spec.to_string(), repo_label_from_url(spec))
  } else {
    // GitHub shorthand: exactly owner/repo.
    let parts: Vec<&str> = spec.split('/').collect();
    if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
      bail!("expected `owner/repo` or a git URL, got '{spec}'");
    }
    let repo = format!("{}/{}", parts[0], strip_git_suffix(parts[1]));
    (format!("https://github.com/{repo}.git"), repo)
  };

  let name = name_from_repo_path(spec);
  if !valid_plugin_name(&name) {
    bail!("could not derive a valid plugin name from '{spec}'");
  }

  Ok(RepoSpec { name, repo, url })
}

/// Last path segment of a repo spec/URL, minus any `.git` suffix.
fn name_from_repo_path(spec: &str) -> String {
  let tail = spec
    .trim_end_matches('/')
    .rsplit(['/', ':'])
    .next()
    .unwrap_or(spec);
  strip_git_suffix(tail).to_string()
}

/// Best-effort `owner/repo` label from a URL, falling back to the full URL.
fn repo_label_from_url(url: &str) -> String {
  let trimmed = url.trim_end_matches('/');
  // Take the path after the host. For scp-like git@host:owner/repo and https://host/owner/repo.
  let path = trimmed
    .rsplit_once("://")
    .map(|(_, rest)| rest)
    .unwrap_or(trimmed);
  let path = path
    .split_once(['/', ':'])
    .map(|(_, rest)| rest)
    .unwrap_or(path);
  let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
  if segments.len() >= 2 {
    let owner = segments[segments.len() - 2];
    let repo = strip_git_suffix(segments[segments.len() - 1]);
    format!("{owner}/{repo}")
  } else {
    url.to_string()
  }
}

fn strip_git_suffix(s: &str) -> &str {
  s.strip_suffix(".git").unwrap_or(s)
}

/// A plugin name must be a single safe path component.
fn valid_plugin_name(name: &str) -> bool {
  // Reject leading dots: covers `.`, `..`, and hidden names like `.foo` that the engine loader
  // skips (so the installer never reports a dead install the runtime ignores).
  !name.is_empty()
    && !name.starts_with('.')
    && !name.contains('/')
    && !name.contains('\\')
    && name
      .chars()
      .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

// --- lockfile ---

fn lock_version() -> u32 {
  1
}

#[derive(Serialize, Deserialize)]
struct PluginLock {
  #[serde(default = "lock_version")]
  version: u32,
  #[serde(default)]
  plugins: Vec<LockedPlugin>,
}

impl Default for PluginLock {
  fn default() -> Self {
    PluginLock {
      version: lock_version(),
      plugins: Vec::new(),
    }
  }
}

#[derive(Serialize, Deserialize, Clone)]
struct LockedPlugin {
  name: String,
  repo: String,
  url: String,
  #[serde(default)]
  rev: String,
}

impl PluginLock {
  /// Insert a plugin, replacing any existing entry with the same name.
  fn upsert(&mut self, plugin: LockedPlugin) {
    if let Some(existing) = self.plugins.iter_mut().find(|p| p.name == plugin.name) {
      *existing = plugin;
    } else {
      self.plugins.push(plugin);
    }
    self.plugins.sort_by(|a, b| a.name.cmp(&b.name));
  }

  /// Remove a plugin by name. Returns whether an entry was removed.
  fn remove(&mut self, name: &str) -> bool {
    let before = self.plugins.len();
    self.plugins.retain(|p| p.name != name);
    self.plugins.len() != before
  }
}

fn lock_path(config_dir: &Path) -> PathBuf {
  config_dir.join("plugins.lock")
}

/// Read the lockfile. A missing file yields an empty lock; a malformed file is an error so we
/// never silently clobber a user's record.
fn load_lock(path: &Path) -> Result<PluginLock> {
  match std::fs::read_to_string(path) {
    Ok(contents) if contents.trim().is_empty() => Ok(PluginLock::default()),
    Ok(contents) => serde_json::from_str(&contents)
      .with_context(|| format!("parsing lockfile {}", path.display())),
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PluginLock::default()),
    Err(e) => Err(e).with_context(|| format!("reading lockfile {}", path.display())),
  }
}

fn save_lock(path: &Path, lock: &PluginLock) -> Result<()> {
  let mut json = serde_json::to_string_pretty(lock).context("serializing lockfile")?;
  json.push('\n');
  // Write to a sibling temp file and atomically rename, so a crash or full disk mid-write can't
  // leave a truncated lockfile (which load_lock would then treat as a hard parse error).
  let tmp = path.with_extension("lock.tmp");
  std::fs::write(&tmp, json).with_context(|| format!("writing lockfile {}", tmp.display()))?;
  std::fs::rename(&tmp, path).with_context(|| format!("replacing lockfile {}", path.display()))
}

/// Plugin entries on disk the lockfile doesn't track: directory plugins not in `tracked`, plus
/// any loose single-file `*.lua` plugins (which are never lockfile-tracked). Hidden entries are
/// ignored.
fn untracked_plugins(plugins_dir: &Path, tracked: &[&str]) -> Vec<String> {
  let Ok(entries) = std::fs::read_dir(plugins_dir) else {
    return Vec::new();
  };
  entries
    .flatten()
    .filter_map(|e| {
      let path = e.path();
      let name = e.file_name().into_string().ok()?;
      if name.starts_with('.') {
        None
      } else if path.is_dir() {
        (!tracked.contains(&name.as_str())).then_some(name)
      } else if path.extension().and_then(|x| x.to_str()) == Some("lua") {
        Some(name)
      } else {
        None
      }
    })
    .collect()
}

fn short_rev(rev: &str) -> &str {
  if rev.len() >= 7 {
    &rev[..7]
  } else if rev.is_empty() {
    "unknown"
  } else {
    rev
  }
}

// --- git (thin wrappers over the system `git`) ---

/// Repository, namespace and discovery overrides. Keep transport, credentials
/// and user config, including settings supplied through the environment.
fn repository_git_override(key: &std::ffi::OsStr) -> bool {
  let key = key.to_string_lossy().to_ascii_uppercase();
  matches!(
    key.as_str(),
    "GIT_DIR"
      | "GIT_WORK_TREE"
      | "GIT_INDEX_FILE"
      | "GIT_OBJECT_DIRECTORY"
      | "GIT_ALTERNATE_OBJECT_DIRECTORIES"
      | "GIT_COMMON_DIR"
      | "GIT_NAMESPACE"
      | "GIT_CEILING_DIRECTORIES"
      | "GIT_DISCOVERY_ACROSS_FILESYSTEM"
      | "GIT_IMPLICIT_WORK_TREE"
      | "GIT_GRAFT_FILE"
      | "GIT_NO_REPLACE_OBJECTS"
      | "GIT_REPLACE_REF_BASE"
      | "GIT_PREFIX"
      | "GIT_SHALLOW_FILE"
      | "GIT_CONFIG"
  )
}

/// Do not inherit a hook's or dotfiles alias's repository or index overrides.
fn git_command(dir: &Path) -> ProcessCommand {
  let mut command = ProcessCommand::new("git");
  for (key, _) in std::env::vars_os() {
    if repository_git_override(&key) {
      command.env_remove(key);
    }
  }
  command
    .args(["-c", "protocol.ext.allow=never"])
    .arg("-C")
    .arg(dir);
  command
}

/// Resolve and pin both paths, including a linked worktree's `.git` file.
fn plugin_git_command(dir: &Path) -> Result<ProcessCommand> {
  let invalid = || {
    anyhow!(
    "plugin directory {} is not its own git checkout; reinstall with `spotatui plugin add <repo> --force`",
    dir.display()
  )
  };
  // Canonical paths are for comparison only: on Windows they use the `\\?\` prefix.
  let canonical_dir = std::fs::canonicalize(dir)?;
  let dir = std::path::absolute(dir)?;
  if !dir.join(".git").exists() {
    return Err(invalid());
  }
  let out = git_command(&dir)
    .args(["rev-parse", "--show-toplevel", "--absolute-git-dir"])
    .output()
    .context("checking plugin git checkout")?;
  if !out.status.success() {
    return Err(invalid());
  }
  let paths = String::from_utf8(out.stdout).context("reading plugin git paths")?;
  let mut paths = paths.lines();
  let top = paths.next().ok_or_else(invalid)?;
  let git_dir = paths.next().ok_or_else(invalid)?;
  if std::fs::canonicalize(top)? != canonical_dir {
    return Err(invalid());
  }
  let mut command = git_command(&dir);
  let mut git_arg = std::ffi::OsString::from("--git-dir=");
  git_arg.push(git_dir);
  let mut work_arg = std::ffi::OsString::from("--work-tree=");
  work_arg.push(&dir);
  command.arg(git_arg).arg(work_arg);
  Ok(command)
}

fn ensure_git() -> Result<()> {
  let out = git_command(Path::new("."))
    .arg("--version")
    .output()
    .map_err(|_| anyhow!("`git` was not found on your PATH. Install git to manage plugins."))?;
  if !out.status.success() {
    bail!("`git --version` failed; check your git installation.");
  }
  Ok(())
}

fn git_clone(url: &str, dest: &Path) -> Result<()> {
  let parent = std::path::absolute(
    dest
      .parent()
      .context("plugin clone has no parent directory")?,
  )?;
  let dest = parent.join(
    dest
      .file_name()
      .context("plugin clone has no directory name")?,
  );
  let mut command = git_command(&parent);
  if let Some(global) = std::env::var_os("GIT_CONFIG_GLOBAL").filter(|path| !path.is_empty()) {
    command.env("GIT_CONFIG_GLOBAL", std::path::absolute(global)?);
  }
  // `--` separates options from positionals so a URL is never mistaken for a flag.
  // An `ext::` URL runs a command; git blocks it by default, but a user config can permit it.
  let status = command
    .args(["clone", "--depth", "1", "--"])
    .arg(url)
    .arg(dest)
    .status()
    .context("running `git clone`")?;
  if !status.success() {
    bail!("git clone failed for {url}");
  }
  Ok(())
}

fn git_head_rev(dir: &Path) -> Result<String> {
  let out = plugin_git_command(dir)?
    .args(["rev-parse", "HEAD"])
    .output()
    .context("running `git rev-parse`")?;
  if !out.status.success() {
    bail!("git rev-parse failed in {}", dir.display());
  }
  Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Fast-forward a shallow clone to the remote default branch's latest commit.
fn git_update(dir: &Path) -> Result<()> {
  run_git(dir, &["fetch", "--depth", "1", "origin", "HEAD"])?;
  run_git(dir, &["reset", "--hard", "FETCH_HEAD"])?;
  Ok(())
}

fn run_git(dir: &Path, args: &[&str]) -> Result<()> {
  let out = plugin_git_command(dir)?
    .args(args)
    .output()
    .with_context(|| format!("running `git {}`", args.join(" ")))?;
  if !out.status.success() {
    let stderr = String::from_utf8_lossy(&out.stderr);
    bail!("git {} failed: {}", args.join(" "), stderr.trim());
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  fn fixture_git(dir: &Path, args: &[&str]) -> String {
    let mut command = ProcessCommand::new("git");
    for (key, _) in std::env::vars_os() {
      if key
        .to_string_lossy()
        .to_ascii_uppercase()
        .starts_with("GIT_")
      {
        command.env_remove(key);
      }
    }
    let out = command
      .arg("-C")
      .arg(dir)
      .args([
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "-c",
        "core.hooksPath=",
      ])
      .args(args)
      .output()
      .unwrap();
    assert!(
      out.status.success(),
      "git {args:?}: {}",
      String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
  }

  /// A local bare origin and a seed checkout; no remote service is contacted.
  fn fixture_origin(root: &Path, name: &str, entry: &str) -> (PathBuf, PathBuf) {
    let seed = root.join(format!("{name}-seed"));
    let origin = root.join(format!("{name}.git"));
    fixture_git(
      root,
      &[
        "init",
        "-q",
        "--bare",
        "--initial-branch=main",
        origin.to_str().unwrap(),
      ],
    );
    fixture_git(
      root,
      &[
        "init",
        "-q",
        "--initial-branch=main",
        seed.to_str().unwrap(),
      ],
    );
    std::fs::write(seed.join(entry), "original\n").unwrap();
    fixture_git(&seed, &["add", "."]);
    fixture_git(&seed, &["commit", "-qm", "Initial"]);
    fixture_git(
      &seed,
      &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    fixture_git(&seed, &["push", "-q", "origin", "main"]);
    (seed, origin)
  }

  fn origin_url(origin: &Path) -> String {
    url::Url::from_file_path(origin).unwrap().to_string()
  }

  #[test]
  fn failed_force_reinstall_keeps_the_installed_plugin() {
    if ensure_git().is_err() {
      return;
    }
    let temp = tempfile::tempdir().unwrap();
    let plugin = temp.path().join("plugins").join("foo");
    std::fs::create_dir_all(&plugin).unwrap();
    std::fs::write(plugin.join("main.lua"), "-- installed\n").unwrap();

    assert!(add_plugin(temp.path(), "file:///nonexistent/foo", true).is_err());

    assert_eq!(
      std::fs::read_to_string(plugin.join("main.lua")).unwrap(),
      "-- installed\n"
    );
    assert!(!temp.path().join("plugins").join(".foo.new").exists());
  }

  #[test]
  fn force_reinstall_replaces_the_installed_plugin_and_records_it() {
    if ensure_git().is_err() {
      return;
    }
    let temp = tempfile::tempdir().unwrap();
    let (_, origin) = fixture_origin(temp.path(), "foo", "main.lua");
    let config = temp.path().join("config");
    let plugin = config.join("plugins").join("foo");
    std::fs::create_dir_all(&plugin).unwrap();
    std::fs::write(plugin.join("stale.lua"), "-- old copy\n").unwrap();

    add_plugin(&config, &origin_url(&origin), true).unwrap();

    let main = std::fs::read_to_string(plugin.join("main.lua")).unwrap();
    assert_eq!(main.trim_end(), "original");
    assert!(!plugin.join("stale.lua").exists());
    assert!(!config.join("plugins").join(".foo.new").exists());
    let lock = load_lock(&lock_path(&config)).unwrap();
    assert!(lock.plugins.iter().any(|p| p.name == "foo"));
  }

  #[test]
  fn plugin_update_leaves_the_enclosing_dotfiles_repository_untouched() {
    if ensure_git().is_err() {
      return;
    }
    let temp = tempfile::tempdir().unwrap();
    let (_, origin) = fixture_origin(temp.path(), "dotfiles", "config.yml");
    let dotfiles = temp.path().join("dotfiles");
    fixture_git(
      temp.path(),
      &[
        "clone",
        "-q",
        origin.to_str().unwrap(),
        dotfiles.to_str().unwrap(),
      ],
    );
    let config = dotfiles.join("spotatui");
    let (_, plugin_origin) = fixture_origin(temp.path(), "example", "main.lua");
    add_plugin(&config, &origin_url(&plugin_origin), false).unwrap();
    let plugin_dir = config.join("plugins/example");
    // A restored config directory has the plugin and lock, but no nested repository.
    std::fs::remove_dir_all(plugin_dir.join(".git")).unwrap();
    std::fs::write(dotfiles.join("local.txt"), "unpushed commit").unwrap();
    fixture_git(&dotfiles, &["add", "local.txt"]);
    fixture_git(&dotfiles, &["commit", "-qm", "Local"]);
    std::fs::write(dotfiles.join("config.yml"), "uncommitted settings\n").unwrap();
    let head = fixture_git(&dotfiles, &["rev-parse", "HEAD"]);
    let lock = std::fs::read(lock_path(&config)).unwrap();

    let _ = update_plugins(&config, None);

    assert_eq!(
      std::fs::read_to_string(dotfiles.join("config.yml")).unwrap(),
      "uncommitted settings\n"
    );
    assert_eq!(fixture_git(&dotfiles, &["rev-parse", "HEAD"]), head);
    assert!(!dotfiles.join(".git/shallow").exists());
    assert!(!dotfiles.join(".git/FETCH_HEAD").exists());
    assert_eq!(std::fs::read(lock_path(&config)).unwrap(), lock);
    let error = git_update(&plugin_dir).unwrap_err().to_string();
    assert!(error.contains("not its own git checkout"), "{error}");
  }

  #[test]
  fn plugin_git_environment_child() {
    let Some(config) = std::env::var_os("SPOTATUI_PLUGIN_TEST_CONFIG") else {
      return;
    };
    let config = PathBuf::from(config);
    // The assertion below matches Git's English diagnostic.
    let blocked = git_command(Path::new("."))
      .env("LC_ALL", "C")
      .env("LANGUAGE", "en")
      .args(["ls-remote", "ext::git --version"])
      .output()
      .unwrap();
    assert!(!blocked.status.success());
    assert!(
      String::from_utf8_lossy(&blocked.stderr).contains("transport 'ext' not allowed"),
      "{}",
      String::from_utf8_lossy(&blocked.stderr)
    );
    if std::env::var_os("SPOTATUI_PLUGIN_TEST_TRANSPORT").is_some() {
      let command = git_command(Path::new("."));
      for key in [
        "GIT_SSL_CAINFO",
        "GIT_SSL_NO_VERIFY",
        "GIT_SSH_COMMAND",
        "GIT_SSH",
        "GIT_SSH_VARIANT",
        "GIT_ASKPASS",
        "GIT_TERMINAL_PROMPT",
        "GIT_EXEC_PATH",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_NOSYSTEM",
        "GIT_PROXY_COMMAND",
        "http_proxy",
        "https_proxy",
        "ALL_PROXY",
        "NO_PROXY",
      ] {
        assert!(std::env::var_os(key).is_some(), "missing fixture {key}");
        assert!(
          !command
            .get_envs()
            .any(|(name, value)| name == key && value.is_none()),
          "removed transport setting {key}"
        );
      }
    }
    if let Some(url) = std::env::var_os("SPOTATUI_PLUGIN_TEST_ADD") {
      add_plugin(&config, url.to_str().unwrap(), false).unwrap();
    } else {
      update_plugins(&config, None).unwrap();
    }
  }

  #[test]
  fn plugin_git_preserves_transport_settings_and_custom_global_config() {
    if ensure_git().is_err() {
      return;
    }
    let temp = tempfile::tempdir().unwrap();
    let (seed, origin) = fixture_origin(temp.path(), "example", "main.lua");
    let config = temp.path().join("config");
    let global = temp.path().join("gitconfig");
    let system = temp.path().join("system-gitconfig");
    std::fs::write(&system, "").unwrap();
    // This nonexistent local URL can work only if Git reads the custom global file.
    let url = "file:///spotatui-plugin-transport-fixture/example.git";
    fixture_git(
      temp.path(),
      &[
        "config",
        "--file",
        global.to_str().unwrap(),
        &format!("url.{}.insteadOf", origin_url(&origin)),
        url,
      ],
    );
    for installing in [true, false] {
      if !installing {
        std::fs::write(seed.join("main.lua"), "-- updated\n").unwrap();
        fixture_git(&seed, &["commit", "-qam", "Update"]);
        fixture_git(&seed, &["push", "-q", "origin", "main"]);
      }
      let mut child = ProcessCommand::new(std::env::current_exe().unwrap());
      child
        .args([
          "--exact",
          "cli::plugin::tests::plugin_git_environment_child",
          "--nocapture",
        ])
        .env("SPOTATUI_PLUGIN_TEST_CONFIG", &config)
        .env("SPOTATUI_PLUGIN_TEST_TRANSPORT", "1")
        .env("GIT_SSL_CAINFO", temp.path().join("ca.pem"))
        .env("GIT_SSL_NO_VERIFY", "0")
        .env("GIT_SSH_COMMAND", "ssh -oBatchMode=yes")
        .env("GIT_SSH", "ssh")
        .env("GIT_SSH_VARIANT", "ssh")
        .env("GIT_ASKPASS", "spotatui-fixture-askpass")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EXEC_PATH", fixture_git(temp.path(), &["--exec-path"]))
        .env("GIT_CONFIG_GLOBAL", &global)
        .env("GIT_CONFIG_SYSTEM", &system)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_PROXY_COMMAND", "spotatui-fixture-proxy")
        .env("http_proxy", "http://127.0.0.1:9")
        .env("https_proxy", "http://127.0.0.1:9")
        .env("ALL_PROXY", "http://127.0.0.1:9")
        .env("NO_PROXY", "localhost,127.0.0.1");
      if installing {
        child.env("SPOTATUI_PLUGIN_TEST_ADD", url);
      } else {
        child.env_remove("SPOTATUI_PLUGIN_TEST_ADD");
      }
      let out = child.output().unwrap();
      assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
      );
      assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
      let saved = load_lock(&lock_path(&config)).unwrap();
      assert_eq!(
        saved.plugins[0].rev,
        fixture_git(&seed, &["rev-parse", "HEAD"])
      );
      assert_eq!(
        git_head_rev(&config.join("plugins/example")).unwrap(),
        saved.plugins[0].rev
      );
    }
  }

  fn assert_environment_transport_config(installing: bool) {
    if ensure_git().is_err() {
      return;
    }
    for parameters in [false, true] {
      let temp = tempfile::tempdir().unwrap();
      let (seed, origin) = fixture_origin(temp.path(), "example", "main.lua");
      let config = temp.path().join("config");
      let plugin = config.join("plugins/example");
      let url = "file:///spotatui-plugin-environment-fixture/example.git";
      if !installing {
        add_plugin(&config, &origin_url(&origin), false).unwrap();
        fixture_git(&plugin, &["remote", "set-url", "origin", url]);
        std::fs::write(seed.join("main.lua"), "-- updated\n").unwrap();
        fixture_git(&seed, &["commit", "-qam", "Update"]);
        fixture_git(&seed, &["push", "-q", "origin", "main"]);
      }
      let mut child = ProcessCommand::new(std::env::current_exe().unwrap());
      child
        .current_dir(temp.path())
        .args([
          "--exact",
          "cli::plugin::tests::plugin_git_environment_child",
          "--nocapture",
        ])
        .env("SPOTATUI_PLUGIN_TEST_CONFIG", &config);
      let rewrite = format!("url.{}.insteadOf", origin_url(&origin));
      if parameters {
        child.env("GIT_CONFIG_COUNT", "0").env(
          "GIT_CONFIG_PARAMETERS",
          format!("'{rewrite}={url}' 'protocol.ext.allow=always'"),
        );
      } else {
        child
          .env_remove("GIT_CONFIG_PARAMETERS")
          .env("GIT_CONFIG_COUNT", "2")
          .env("GIT_CONFIG_KEY_0", &rewrite)
          .env("GIT_CONFIG_VALUE_0", url)
          .env("GIT_CONFIG_KEY_1", "protocol.ext.allow")
          .env("GIT_CONFIG_VALUE_1", "always");
      }
      if installing {
        child.env("SPOTATUI_PLUGIN_TEST_ADD", url);
      } else {
        child.env_remove("SPOTATUI_PLUGIN_TEST_ADD");
      }
      let out = child.output().unwrap();
      assert!(
        out.status.success(),
        "parameters={parameters}:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
      );
      assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
      let saved = load_lock(&lock_path(&config)).unwrap();
      let expected = fixture_git(&seed, &["rev-parse", "HEAD"]);
      assert_eq!(saved.plugins[0].rev, expected);
      assert_eq!(git_head_rev(&plugin).unwrap(), expected);
      assert_eq!(
        std::fs::read_to_string(plugin.join("main.lua")).unwrap(),
        if installing {
          "original\n"
        } else {
          "-- updated\n"
        }
      );
    }
  }

  #[test]
  fn plugin_clone_preserves_environment_transport_config() {
    assert_environment_transport_config(true);
  }

  #[test]
  fn plugin_fetch_preserves_environment_transport_config() {
    assert_environment_transport_config(false);
  }

  #[test]
  fn plugin_clone_resolves_relative_global_config_from_the_callers_directory() {
    if ensure_git().is_err() {
      return;
    }
    let temp = tempfile::tempdir().unwrap();
    let (seed, origin) = fixture_origin(temp.path(), "example", "main.lua");
    let config = temp.path().join("config");
    let url = "file:///spotatui-plugin-relative-config-fixture/example.git";
    fixture_git(
      temp.path(),
      &[
        "config",
        "--file",
        "gitconfig",
        &format!("url.{}.insteadOf", origin_url(&origin)),
        url,
      ],
    );
    let out = ProcessCommand::new(std::env::current_exe().unwrap())
      .current_dir(temp.path())
      .args([
        "--exact",
        "cli::plugin::tests::plugin_git_environment_child",
        "--nocapture",
      ])
      .env("SPOTATUI_PLUGIN_TEST_CONFIG", &config)
      .env("SPOTATUI_PLUGIN_TEST_ADD", url)
      .env("GIT_CONFIG_GLOBAL", "gitconfig")
      .output()
      .unwrap();
    assert!(
      out.status.success(),
      "{}\n{}",
      String::from_utf8_lossy(&out.stdout),
      String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
    let expected = fixture_git(&seed, &["rev-parse", "HEAD"]);
    assert_eq!(
      load_lock(&lock_path(&config)).unwrap().plugins[0].rev,
      expected
    );
    assert_eq!(
      git_head_rev(&config.join("plugins/example")).unwrap(),
      expected
    );
  }

  #[test]
  fn plugin_git_ignores_inherited_repository_and_worktree_overrides() {
    if ensure_git().is_err() {
      return;
    }
    for extra_overrides in [false, true] {
      let temp = tempfile::tempdir().unwrap();
      let (_, other_origin) = fixture_origin(temp.path(), "other", "notes.txt");
      let other = temp.path().join("other");
      fixture_git(
        temp.path(),
        &[
          "clone",
          "-q",
          other_origin.to_str().unwrap(),
          other.to_str().unwrap(),
        ],
      );
      fixture_git(&other, &["commit", "-qm", "Local", "--allow-empty"]);
      std::fs::write(other.join("notes.txt"), "uncommitted notes\n").unwrap();
      let other_head = fixture_git(&other, &["rev-parse", "HEAD"]);
      let other_index = std::fs::read(other.join(".git/index")).unwrap();
      let (seed, origin) = fixture_origin(temp.path(), "example", "main.lua");
      for installing in [false, true] {
        let config = temp
          .path()
          .join(if installing { "install" } else { "update" });
        if !installing {
          add_plugin(&config, &origin_url(&origin), false).unwrap();
          std::fs::write(seed.join("main.lua"), "-- updated\n").unwrap();
          fixture_git(&seed, &["commit", "-qam", "Update"]);
          fixture_git(&seed, &["push", "-q", "origin", "main"]);
        }
        let mut child = ProcessCommand::new(std::env::current_exe().unwrap());
        child
          .args([
            "--exact",
            "cli::plugin::tests::plugin_git_environment_child",
            "--nocapture",
          ])
          .env("SPOTATUI_PLUGIN_TEST_CONFIG", &config)
          .env("GIT_DIR", other.join(".git"));
        if installing {
          child.env("SPOTATUI_PLUGIN_TEST_ADD", origin_url(&origin));
        } else {
          child.env_remove("SPOTATUI_PLUGIN_TEST_ADD");
        }
        if extra_overrides {
          child
            .env("GIT_WORK_TREE", &other)
            .env("GIT_COMMON_DIR", other.join(".git"))
            .env("GIT_INDEX_FILE", other.join(".git/index"))
            .env("GIT_OBJECT_DIRECTORY", other.join(".git/objects"))
            .env(
              "GIT_ALTERNATE_OBJECT_DIRECTORIES",
              other.join(".git/objects"),
            )
            .env("GIT_NAMESPACE", "other")
            .env("GIT_PREFIX", "other/")
            .env("GIT_IMPLICIT_WORK_TREE", "0")
            .env("GIT_CEILING_DIRECTORIES", temp.path())
            .env("GIT_DISCOVERY_ACROSS_FILESYSTEM", "1")
            .env("GIT_CONFIG_PARAMETERS", "'protocol.ext.allow=always'")
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "core.worktree")
            .env("GIT_CONFIG_VALUE_0", &other);
        }
        let out = child.output().unwrap();
        assert!(
          out.status.success(),
          "{}\n{}",
          String::from_utf8_lossy(&out.stdout),
          String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
        assert_eq!(
          std::fs::read_to_string(other.join("notes.txt")).unwrap(),
          "uncommitted notes\n"
        );
        assert_eq!(fixture_git(&other, &["rev-parse", "HEAD"]), other_head);
        assert_eq!(
          std::fs::read(other.join(".git/index")).unwrap(),
          other_index
        );
        assert!(!other.join(".git/FETCH_HEAD").exists());
        let saved = load_lock(&lock_path(&config)).unwrap();
        assert_eq!(
          saved.plugins[0].rev,
          fixture_git(&seed, &["rev-parse", "HEAD"])
        );
        assert_eq!(
          fixture_git(&config.join("plugins/example"), &["rev-parse", "HEAD"]),
          saved.plugins[0].rev
        );
        assert!(!config.join("plugins/example/notes.txt").exists());
      }
    }
  }

  #[test]
  fn plugin_git_uses_absolute_paths_without_canonicalizing_git_arguments() {
    if ensure_git().is_err() {
      return;
    }
    let temp = tempfile::tempdir().unwrap();
    let (seed, origin) = fixture_origin(temp.path(), "example", "main.lua");
    let parent = seed.join("..");
    let checkout = parent.join("checkout");
    git_clone(&origin_url(&origin), &checkout).unwrap();
    let command = plugin_git_command(&checkout).unwrap();
    let args: Vec<_> = command.get_args().collect();
    let absolute = std::path::absolute(&checkout).unwrap();
    assert!(args
      .windows(2)
      .any(|pair| pair[0] == "-C" && pair[1] == absolute.as_os_str()));
    let mut work_tree = std::ffi::OsString::from("--work-tree=");
    work_tree.push(&absolute);
    assert!(args.contains(&work_tree.as_os_str()));
    #[cfg(windows)]
    for arg in &args {
      assert!(!arg.to_string_lossy().contains(r"\\?\"), "{arg:?}");
    }
    assert_eq!(
      git_head_rev(&checkout).unwrap(),
      fixture_git(&seed, &["rev-parse", "HEAD"])
    );
  }

  #[test]
  fn plugin_update_accepts_its_own_linked_worktree() {
    if ensure_git().is_err() {
      return;
    }
    let temp = tempfile::tempdir().unwrap();
    let (seed, _) = fixture_origin(temp.path(), "example", "main.lua");
    let checkout = temp.path().join("checkout");
    fixture_git(
      &seed,
      &[
        "worktree",
        "add",
        "-qb",
        "plugin",
        checkout.to_str().unwrap(),
      ],
    );
    assert!(checkout.join(".git").is_file());
    std::fs::write(seed.join("main.lua"), "-- updated\n").unwrap();
    fixture_git(&seed, &["commit", "-qam", "Update"]);
    fixture_git(&seed, &["push", "-q", "origin", "main"]);
    git_update(&checkout).unwrap();
    assert_eq!(
      git_head_rev(&checkout).unwrap(),
      fixture_git(&seed, &["rev-parse", "HEAD"])
    );
    assert_eq!(
      std::fs::read_to_string(checkout.join("main.lua")).unwrap(),
      "-- updated\n"
    );
  }

  #[test]
  fn parse_github_shorthand() {
    let s = parse_repo_spec("owner/cool-plugin").unwrap();
    assert_eq!(s.name, "cool-plugin");
    assert_eq!(s.repo, "owner/cool-plugin");
    assert_eq!(s.url, "https://github.com/owner/cool-plugin.git");
  }

  #[test]
  fn parse_github_shorthand_strips_git_suffix() {
    let s = parse_repo_spec("owner/repo.git").unwrap();
    assert_eq!(s.name, "repo");
    assert_eq!(s.repo, "owner/repo");
    assert_eq!(s.url, "https://github.com/owner/repo.git");
  }

  #[test]
  fn parse_https_url() {
    let s = parse_repo_spec("https://gitlab.com/owner/repo.git").unwrap();
    assert_eq!(s.name, "repo");
    assert_eq!(s.repo, "owner/repo");
    assert_eq!(s.url, "https://gitlab.com/owner/repo.git");
  }

  #[test]
  fn parse_scp_style_url() {
    let s = parse_repo_spec("git@github.com:owner/repo.git").unwrap();
    assert_eq!(s.name, "repo");
    assert_eq!(s.repo, "owner/repo");
    assert_eq!(s.url, "git@github.com:owner/repo.git");
  }

  #[test]
  fn parse_rejects_garbage() {
    assert!(parse_repo_spec("").is_err());
    assert!(parse_repo_spec("just-a-name").is_err());
    assert!(parse_repo_spec("a/b/c").is_err());
  }

  #[test]
  fn parse_rejects_path_traversal_name() {
    // A spec whose tail would be `..` must be rejected.
    assert!(parse_repo_spec("owner/..").is_err());
  }

  #[test]
  fn parse_rejects_dotfile_name() {
    // A leading-dot name would be cloned but silently ignored by the loader; reject it.
    assert!(parse_repo_spec("owner/.hidden").is_err());
    assert!(parse_repo_spec("https://example.com/owner/.foo").is_err());
  }

  #[test]
  fn valid_names() {
    assert!(valid_plugin_name("lyrics"));
    assert!(valid_plugin_name("my-plugin_2.0"));
    assert!(!valid_plugin_name(""));
    assert!(!valid_plugin_name(".."));
    assert!(!valid_plugin_name("."));
    assert!(!valid_plugin_name(".hidden"));
    assert!(!valid_plugin_name("a/b"));
    assert!(!valid_plugin_name("a\\b"));
    assert!(!valid_plugin_name("space name"));
  }

  #[test]
  fn lock_roundtrip_and_mutations() {
    let mut lock = PluginLock::default();
    lock.upsert(LockedPlugin {
      name: "b".into(),
      repo: "o/b".into(),
      url: "u".into(),
      rev: "1".into(),
    });
    lock.upsert(LockedPlugin {
      name: "a".into(),
      repo: "o/a".into(),
      url: "u".into(),
      rev: "2".into(),
    });
    // Sorted by name.
    assert_eq!(lock.plugins[0].name, "a");
    assert_eq!(lock.plugins[1].name, "b");

    // Upsert replaces in place.
    lock.upsert(LockedPlugin {
      name: "a".into(),
      repo: "o/a".into(),
      url: "u".into(),
      rev: "99".into(),
    });
    assert_eq!(lock.plugins.len(), 2);
    assert_eq!(lock.plugins[0].rev, "99");

    let json = serde_json::to_string(&lock).unwrap();
    let back: PluginLock = serde_json::from_str(&json).unwrap();
    assert_eq!(back.plugins.len(), 2);
    assert_eq!(back.version, 1);

    assert!(lock.remove("a"));
    assert!(!lock.remove("a"));
    assert_eq!(lock.plugins.len(), 1);
  }

  #[test]
  fn load_lock_missing_is_empty() {
    let path =
      std::env::temp_dir().join(format!("spotatui_lock_missing_{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let lock = load_lock(&path).unwrap();
    assert!(lock.plugins.is_empty());
  }

  #[test]
  fn save_then_load_lock() {
    let path = std::env::temp_dir().join(format!("spotatui_lock_rt_{}.json", std::process::id()));
    let mut lock = PluginLock::default();
    lock.upsert(LockedPlugin {
      name: "lyrics".into(),
      repo: "owner/lyrics".into(),
      url: "https://github.com/owner/lyrics.git".into(),
      rev: "abcdef1234567890".into(),
    });
    save_lock(&path, &lock).unwrap();
    let back = load_lock(&path).unwrap();
    assert_eq!(back.plugins.len(), 1);
    assert_eq!(back.plugins[0].name, "lyrics");
    let _ = std::fs::remove_file(&path);
  }

  #[test]
  fn short_rev_handling() {
    assert_eq!(short_rev("abcdef1234"), "abcdef1");
    assert_eq!(short_rev("abc"), "abc");
    assert_eq!(short_rev(""), "unknown");
  }

  #[test]
  fn untracked_lists_loose_files_and_untracked_dirs() {
    let dir = std::env::temp_dir().join(format!("spotatui_untracked_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("tracked-plugin")).unwrap();
    std::fs::create_dir_all(dir.join("hand-installed")).unwrap();
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::write(dir.join("loose.lua"), "-- loose").unwrap();
    std::fs::write(dir.join("notes.txt"), "ignore me").unwrap();

    let mut got = untracked_plugins(&dir, &["tracked-plugin"]);
    got.sort();
    assert_eq!(
      got,
      vec!["hand-installed".to_string(), "loose.lua".to_string()]
    );

    let _ = std::fs::remove_dir_all(&dir);
  }

  #[test]
  fn plugin_remove_deletes_a_single_file_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let plugins_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    let file = plugins_dir.join("flat.lua");
    std::fs::write(&file, "-- single-file plugin").unwrap();

    let listed = untracked_plugins(&plugins_dir, &[]);
    assert_eq!(listed, vec!["flat.lua"]);
    remove_plugin(dir.path(), &listed[0]).unwrap();

    assert!(!file.exists());
  }

  #[test]
  fn plugin_remove_keeps_a_loose_file_that_is_not_lua() {
    let dir = tempfile::tempdir().unwrap();
    let plugins_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    let file = plugins_dir.join("notes.txt");
    std::fs::write(&file, "keep this file").unwrap();

    let error = remove_plugin(dir.path(), "notes.txt").unwrap_err();

    assert_eq!(
      error.to_string(),
      "no plugin named 'notes.txt' is installed"
    );
    assert_eq!(std::fs::read_to_string(file).unwrap(), "keep this file");
  }

  #[test]
  fn plugin_remove_deletes_a_tracked_directory_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins").join("folder");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(plugin_dir.join("main.lua"), "-- directory plugin").unwrap();
    let mut lock = PluginLock::default();
    lock.upsert(LockedPlugin {
      name: "folder".into(),
      repo: "owner/folder".into(),
      url: "https://example.invalid/folder.git".into(),
      rev: "abcdef1".into(),
    });
    save_lock(&lock_path(dir.path()), &lock).unwrap();

    remove_plugin(dir.path(), "folder").unwrap();

    assert!(!plugin_dir.exists());
    assert!(load_lock(&lock_path(dir.path()))
      .unwrap()
      .plugins
      .is_empty());
  }

  #[test]
  fn plugin_remove_reports_a_missing_plugin() {
    let dir = tempfile::tempdir().unwrap();

    let error = remove_plugin(dir.path(), "missing").unwrap_err();

    assert_eq!(error.to_string(), "no plugin named 'missing' is installed");
  }

  /// Whether the git fixture tests can run. The Nix build runs the tests without
  /// git, so they are skipped there. A GIT_DIR, GIT_WORK_TREE or GIT_INDEX_FILE
  /// from the caller (git sets them inside hooks) would make `update_plugins`
  /// fetch and reset the caller's repository, so the tests stop before any git
  /// command runs.
  fn can_run_git_fixtures() -> bool {
    if ensure_git().is_err() {
      return false;
    }
    let inherited: Vec<&str> = ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"]
      .into_iter()
      .filter(|name| std::env::var_os(name).is_some())
      .collect();
    assert!(
      inherited.is_empty(),
      "unset {inherited:?} to run the plugin update tests: git would act on the caller's repository"
    );
    true
  }

  /// Runs git on a fixture repo, ignoring a global commit signing setting and
  /// the caller's hooks (a global commit-msg hook can reject the fixture
  /// commits), by pointing core.hooksPath at an empty directory.
  fn git(dir: &Path, args: &[&str]) -> String {
    static NO_HOOKS: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    let no_hooks = NO_HOOKS.get_or_init(|| tempfile::tempdir().unwrap());
    let out = ProcessCommand::new("git")
      .args([
        "-c",
        "user.name=test",
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "commit.gpgSign=false",
      ])
      .arg("-c")
      .arg(format!("core.hooksPath={}", no_hooks.path().display()))
      .arg("-C")
      .arg(dir)
      .args(args)
      .output()
      .unwrap();
    assert!(out.status.success(), "git {args:?} failed");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
  }

  fn locked(name: &str, rev: &str) -> LockedPlugin {
    LockedPlugin {
      name: name.into(),
      repo: format!("owner/{name}"),
      url: format!("https://example.invalid/{name}.git"),
      rev: rev.into(),
    }
  }

  #[test]
  fn plugin_update_with_a_failed_git_update_returns_an_error() {
    if !can_run_git_fixtures() {
      return;
    }
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins").join("broken");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    // No `origin` remote, so `git fetch origin HEAD` fails without the network.
    git(&plugin_dir, &["init", "-q"]);
    let mut lock = PluginLock::default();
    lock.upsert(locked("broken", "abcdef1"));
    save_lock(&lock_path(dir.path()), &lock).unwrap();

    let all = update_plugins(dir.path(), None).unwrap_err();
    let one = update_plugins(dir.path(), Some(&"broken".to_string())).unwrap_err();

    assert_eq!(all.to_string(), "1 plugin(s) failed to update");
    assert_eq!(one.to_string(), "1 plugin(s) failed to update");
  }

  #[test]
  fn plugin_update_records_the_plugins_that_updated_when_another_fails() {
    if !can_run_git_fixtures() {
      return;
    }
    let dir = tempfile::tempdir().unwrap();
    let origin = dir.path().join("origin");
    std::fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "-q"]);
    git(&origin, &["commit", "-q", "--allow-empty", "-m", "one"]);
    let plugins_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    git(
      &plugins_dir,
      &["clone", "-q", origin.to_str().unwrap(), "good"],
    );
    let old_rev = git(&plugins_dir.join("good"), &["rev-parse", "HEAD"]);
    git(&origin, &["commit", "-q", "--allow-empty", "-m", "two"]);
    let new_rev = git(&origin, &["rev-parse", "HEAD"]);
    std::fs::create_dir_all(plugins_dir.join("broken")).unwrap();
    git(&plugins_dir.join("broken"), &["init", "-q"]);
    let mut lock = PluginLock::default();
    lock.upsert(locked("good", &old_rev));
    lock.upsert(locked("broken", "abcdef1"));
    save_lock(&lock_path(dir.path()), &lock).unwrap();

    let error = update_plugins(dir.path(), None).unwrap_err();

    assert_eq!(error.to_string(), "1 plugin(s) failed to update");
    let saved = load_lock(&lock_path(dir.path())).unwrap();
    let good = saved.plugins.iter().find(|p| p.name == "good").unwrap();
    assert_eq!(good.rev, new_rev);
  }

  #[test]
  fn plugin_update_skips_a_plugin_missing_on_disk_without_failing() {
    // Only `git --version` runs here: the plugin folder is missing.
    if ensure_git().is_err() {
      return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut lock = PluginLock::default();
    lock.upsert(locked("gone", "abcdef1"));
    save_lock(&lock_path(dir.path()), &lock).unwrap();

    assert!(update_plugins(dir.path(), None).is_ok());
  }

  #[test]
  fn updating_a_named_plugin_missing_on_disk_reports_how_to_reinstall() {
    if ensure_git().is_err() {
      return;
    }
    let dir = tempfile::tempdir().unwrap();
    let name = "gone".to_string();
    for url in [
      "https://gitlab.com/owner/gone.git",
      "git@gitlab.com:owner/gone.git",
      "ssh://git@github.com/owner/repo.git",
      "git+ssh://git@github.com/owner/repo.git",
    ] {
      let mut lock = PluginLock::default();
      lock.upsert(LockedPlugin {
        url: url.into(),
        ..locked(&name, "abcdef1")
      });
      save_lock(&lock_path(dir.path()), &lock).unwrap();

      let error = update_plugins(dir.path(), Some(&name)).unwrap_err();
      let message = error.to_string();
      assert!(
        message.contains("plugin 'gone' is missing on disk"),
        "{error}"
      );
      assert!(
        message.contains(&format!("`spotatui plugin add {url}`")),
        "{error}"
      );
    }
  }

  #[test]
  fn updating_a_missing_plugin_keeps_url_credentials_out_of_the_hint() {
    if ensure_git().is_err() {
      return;
    }
    let dir = tempfile::tempdir().unwrap();
    let name = "gone".to_string();
    for url in [
      "https://fixture-user:fixture-token@gitlab.com/owner/gone.git",
      "https://fixture-token@gitlab.com/owner/gone.git",
      "https://fixture-user:fixture-token@[invalid]/owner/gone.git",
      "ssh://git:secret@host/owner/repo.git",
      "ssh://deploy@host/owner/repo.git",
    ] {
      let mut lock = PluginLock::default();
      lock.upsert(LockedPlugin {
        url: url.into(),
        ..locked(&name, "abcdef1")
      });
      save_lock(&lock_path(dir.path()), &lock).unwrap();

      let error = update_plugins(dir.path(), Some(&name)).unwrap_err();
      let message = error.to_string();
      assert!(
        message.contains("`spotatui plugin add <repo-url>`"),
        "{message}"
      );
      for credential in ["fixture-user", "fixture-token", "secret", "deploy"] {
        assert!(!message.contains(credential), "{message}");
      }
      assert!(update_plugins(dir.path(), None).is_ok());
    }
  }

  #[test]
  fn updating_a_missing_plugin_hides_urls_with_queries_or_fragments() {
    if ensure_git().is_err() {
      return;
    }
    let dir = tempfile::tempdir().unwrap();
    let name = "gone".to_string();
    for url in [
      "https://example.com/owner/gone.git?token=fixture",
      "https://example.com/owner/gone.git#fixture",
      "https://example.com/owner/gone.git?",
      "https://example.com/owner/gone.git#",
      "ssh://git@example.com/owner/gone.git?token=fixture",
      "git@example.com:owner/gone.git#fixture",
    ] {
      let mut lock = PluginLock::default();
      lock.upsert(LockedPlugin {
        url: url.into(),
        ..locked(&name, "abcdef1")
      });
      save_lock(&lock_path(dir.path()), &lock).unwrap();

      let error = update_plugins(dir.path(), Some(&name)).unwrap_err();
      assert_eq!(
        error.to_string(),
        "plugin 'gone' is missing on disk (reinstall with `spotatui plugin add <repo-url>`)"
      );
      assert!(update_plugins(dir.path(), None).is_ok());
    }
  }
}
