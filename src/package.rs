use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::manifest::{
    self, BuildSettings, Dependency, ExternalDependency, LockDep, Lockfile, Manifest, PackageKind,
};
use crate::sem::types::Target;

pub struct Project {
    pub root: PathBuf,
    pub manifest: Manifest,
    pub lock: Lockfile,
}

impl Project {
    pub fn discover(start: &Path) -> Result<Option<Self>, String> {
        let Some(root) = find_root(start) else {
            return Ok(None);
        };
        let manifest_path = root.join("ocelot.toml");
        let text = fs::read_to_string(&manifest_path)
            .map_err(|error| format!("cannot read {}: {}", manifest_path.display(), error))?;
        let mut manifest = Manifest::parse(&text)
            .map_err(|error| format!("{}: {}", manifest_path.display(), error))?;
        if manifest.package.name.is_empty() {
            if let Some(name) = root.file_name().and_then(|name| name.to_str()) {
                manifest.package.name = name.to_string();
            }
        }
        let lock_path = root.join("ocelot.lock");
        let lock = match fs::read_to_string(&lock_path) {
            Ok(text) => Lockfile::parse(&text)
                .map_err(|error| format!("{}: {}", lock_path.display(), error))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Lockfile::default(),
            Err(error) => {
                return Err(format!("cannot read {}: {}", lock_path.display(), error));
            }
        };
        Ok(Some(Self {
            root,
            manifest,
            lock,
        }))
    }

    pub fn entry_path(&self) -> Option<PathBuf> {
        self.manifest.entry_path(&self.root)
    }

    pub fn dep_roots(&self) -> Vec<crate::loader::DepRoot> {
        let mut names = HashSet::new();
        for name in self.lock.dependencies.keys() {
            names.insert(name.clone());
        }
        for name in self.manifest.dependencies.keys() {
            names.insert(name.clone());
        }
        let mut roots = Vec::new();
        for name in names {
            let dir = dep_dir(&self.root, DepKind::Native, &name);
            if !dir.is_dir() {
                continue;
            }
            let (root, entry) = dep_module_root(&dir);
            roots.push(crate::loader::DepRoot {
                name: manifest::sanitize_name(&name),
                root,
                entry,
            });
        }
        roots.sort_by(|left, right| left.name.cmp(&right.name));
        roots
    }

    pub fn external_configs(&self) -> Result<BTreeMap<String, ExternalDependency>, String> {
        let mut configs = self.manifest.external.clone();
        for name in self.lock.dependencies.keys() {
            let dir = dep_dir(&self.root, DepKind::Native, name);
            let Some(dep_manifest) = read_dep_manifest(&dir)? else {
                continue;
            };
            for (external_name, external) in dep_manifest.external {
                match configs.get_mut(&external_name) {
                    Some(existing) => {
                        merge_external_config(&external_name, existing, &external)?;
                    }
                    None => {
                        configs.insert(external_name, external);
                    }
                }
            }
        }
        Ok(configs)
    }
}

pub fn find_root(start: &Path) -> Option<PathBuf> {
    let mut current = if start.is_dir() {
        start.to_path_buf()
    } else {
        start.parent()?.to_path_buf()
    };
    if !current.is_absolute() {
        current = std::env::current_dir().ok()?.join(current);
    }
    for _ in 0..64 {
        if current.join("ocelot.toml").is_file() {
            return Some(current);
        }
        if !current.pop() {
            break;
        }
    }
    None
}

fn dep_module_root(dir: &Path) -> (PathBuf, Option<PathBuf>) {
    if let Ok(Some(manifest)) = read_dep_manifest(dir) {
        if let Some(entry) = &manifest.package.entry {
            let entry_path = dir.join(entry);
            if entry_path.is_file() {
                let root = entry_path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| dir.to_path_buf());
                return (root, Some(entry_path));
            }
        }
    }
    if dir.join("mod.oc").is_file() {
        return (dir.to_path_buf(), None);
    }
    if dir.join("lib.oc").is_file() {
        let entry = dir.join("lib.oc");
        return (dir.to_path_buf(), Some(entry));
    }
    if dir.join("src/mod.oc").is_file() {
        return (dir.join("src"), None);
    }
    if dir.join("src/lib.oc").is_file() {
        let entry = dir.join("src/lib.oc");
        return (dir.join("src"), Some(entry));
    }
    (dir.to_path_buf(), None)
}

fn read_dep_manifest(dir: &Path) -> Result<Option<Manifest>, String> {
    let path = dir.join("ocelot.toml");
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("cannot read {}: {}", path.display(), error))?;
    Manifest::parse(&text)
        .map(Some)
        .map_err(|error| format!("{}: {}", path.display(), error))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DepKind {
    Native,
    External,
}

impl DepKind {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Native => "dependency",
            Self::External => "external dependency",
        }
    }
}

fn dep_dir(root: &Path, kind: DepKind, name: &str) -> PathBuf {
    match kind {
        DepKind::Native => root.join("lib").join(name),
        DepKind::External => root.join("lib").join("ext").join(name),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vcs {
    Git,
    Mercurial,
    Subversion,
    Veins,
}

impl Vcs {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Mercurial => "hg",
            Self::Subversion => "svn",
            Self::Veins => "veins",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value.to_ascii_lowercase().as_str() {
            "git" => Ok(Self::Git),
            "hg" | "mercurial" => Ok(Self::Mercurial),
            "svn" | "subversion" => Ok(Self::Subversion),
            "veins" | "vn" => Ok(Self::Veins),
            other => Err(format!(
                "unknown VCS `{}`; expected git, hg, svn, or veins",
                other
            )),
        }
    }

    pub fn detect(url: &str, hint: Option<&str>) -> Result<Self, String> {
        if let Some(hint) = hint {
            return Self::parse(hint);
        }
        let lower = url.to_ascii_lowercase();
        if lower.starts_with("veins://") {
            return Ok(Self::Veins);
        }
        if lower.starts_with("svn://") || lower.starts_with("svn+") {
            return Ok(Self::Subversion);
        }
        if lower.starts_with("hg://") || lower.starts_with("hg+") {
            return Ok(Self::Mercurial);
        }
        if lower.starts_with("git://") || lower.starts_with("git+") {
            return Ok(Self::Git);
        }
        if lower.ends_with(".git") || lower.ends_with(".git/") {
            return Ok(Self::Git);
        }
        if let Some(path) = local_path(url) {
            if path.join(".git").exists()
                || (path.join("HEAD").is_file() && path.join("objects").is_dir())
            {
                return Ok(Self::Git);
            }
            if path.join(".hg").exists() {
                return Ok(Self::Mercurial);
            }
            if path.join(".svn").exists() {
                return Ok(Self::Subversion);
            }
            if path.join(".vn").exists() {
                return Ok(Self::Veins);
            }
        }
        Err(format!(
            "cannot determine the VCS for `{}`; pass `-vcs git|hg|svn|veins`",
            url
        ))
    }

    pub fn normalize_url(&self, url: &str) -> String {
        let url = match self {
            Self::Git => url
                .strip_prefix("git+")
                .map(str::to_string)
                .unwrap_or_else(|| url.to_string()),
            Self::Mercurial => url
                .strip_prefix("hg+")
                .map(str::to_string)
                .unwrap_or_else(|| url.to_string()),
            Self::Subversion => url
                .strip_prefix("svn+")
                .map(str::to_string)
                .unwrap_or_else(|| url.to_string()),
            Self::Veins => url.to_string(),
        };
        url
    }
}

fn resolve_local_url(root: &Path, url: &str) -> String {
    normalize_declared_url(root, url)
}

fn normalize_declared_url(base: &Path, url: &str) -> String {
    if url.contains("://") || url.contains('@') {
        return url.to_string();
    }
    let path = Path::new(url);
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    };
    if candidate.exists() {
        std::fs::canonicalize(&candidate)
            .unwrap_or(candidate)
            .to_string_lossy()
            .into_owned()
    } else {
        url.to_string()
    }
}

fn local_path(url: &str) -> Option<PathBuf> {
    if let Some(rest) = url.strip_prefix("file://") {
        return Some(PathBuf::from(rest));
    }
    let path = PathBuf::from(url);
    if path.exists() { Some(path) } else { None }
}

#[derive(Clone)]
struct DepSpec {
    name: String,
    url: String,
    rev: Option<String>,
    tag: Option<String>,
    vcs: Option<String>,
    kind: DepKind,
}

impl DepSpec {
    fn from_dependency(name: &str, dependency: &Dependency, base: &Path) -> Self {
        Self {
            name: name.to_string(),
            url: normalize_declared_url(base, &dependency.url),
            rev: dependency.rev.clone(),
            tag: dependency.tag.clone(),
            vcs: dependency.vcs.clone(),
            kind: DepKind::Native,
        }
    }

    fn from_external(name: &str, dependency: &ExternalDependency, base: &Path) -> Self {
        Self {
            name: name.to_string(),
            url: normalize_declared_url(base, &dependency.url),
            rev: dependency.rev.clone(),
            tag: dependency.tag.clone(),
            vcs: dependency.vcs.clone(),
            kind: DepKind::External,
        }
    }

    fn matches_lock(&self, lock: &LockDep) -> bool {
        self.url == lock.url
            && self.rev == lock.rev
            && self.tag == lock.tag
            && self
                .vcs
                .as_deref()
                .map(|vcs| vcs == lock.vcs)
                .unwrap_or(true)
    }

    fn same_as(&self, other: &Self) -> bool {
        let vcs_matches = match (&self.vcs, &other.vcs) {
            (Some(left), Some(right)) => left == right,
            _ => true,
        };
        self.url == other.url && self.rev == other.rev && self.tag == other.tag && vcs_matches
    }

    fn describe(&self) -> String {
        let mut text = self.url.clone();
        if let Some(rev) = &self.rev {
            text.push_str(&format!(" (rev {})", rev));
        }
        if let Some(tag) = &self.tag {
            text.push_str(&format!(" (tag {})", tag));
        }
        text
    }
}

struct SyncOptions<'a> {
    force: &'a HashSet<String>,
    quiet: bool,
}

pub fn init(request: &InitRequest) -> Result<i32, String> {
    let root = match &request.dir {
        Some(dir) => dir.clone(),
        None => std::env::current_dir()
            .map_err(|error| format!("cannot determine the current directory: {}", error))?,
    };
    if root.join("ocelot.toml").exists() {
        return Err(format!(
            "{} already exists",
            root.join("ocelot.toml").display()
        ));
    }
    fs::create_dir_all(&root)
        .map_err(|error| format!("cannot create {}: {}", root.display(), error))?;

    let name = match &request.name {
        Some(name) => name.clone(),
        None => default_package_name(&root),
    };
    manifest::validate_package_name(&name)?;
    let version = request.version.clone().unwrap_or_else(|| "0.1.0".into());
    if !manifest::version_is_valid(&version) {
        return Err(format!(
            "version `{}` must look like `major.minor.patch`",
            version
        ));
    }
    let kind = PackageKind::parse(request.kind.as_deref().unwrap_or("binary"))
        .ok_or_else(|| "`-type` must be `binary` or `library`".to_string())?;
    let license = request.license.clone().unwrap_or_else(|| "MIT".into());
    match manifest::check_spdx(&license) {
        manifest::SpdxCheck::Valid => {}
        manifest::SpdxCheck::Unknown(identifier) => {
            eprintln!(
                "ocelot: warning: `{}` is not a known SPDX license identifier",
                identifier
            );
        }
        manifest::SpdxCheck::Invalid(message) => {
            return Err(format!("invalid SPDX license expression: {}", message));
        }
    }
    if request.ocelot.is_some() && request.ocelot_min.is_some() {
        return Err("`-ocelot` and `-ocelot-min` cannot both be set".into());
    }
    let authors = if request.authors.is_empty() {
        detect_author()
    } else {
        request.authors.clone()
    };
    let ocelot = request
        .ocelot
        .clone()
        .unwrap_or_else(|| crate::version::VERSION.to_string());
    let entry = request
        .entry
        .clone()
        .unwrap_or_else(|| default_entry(&root, kind));
    manifest::validate_entry_path(&entry)?;

    let text = manifest::template(
        &name,
        &version,
        kind,
        &authors,
        &license,
        &ocelot,
        request.ocelot_min.as_deref(),
        &entry,
    );
    fs::write(root.join("ocelot.toml"), text)
        .map_err(|error| format!("cannot write ocelot.toml: {}", error))?;

    let entry_path = root.join(&entry);
    if !entry_path.exists() {
        if let Some(parent) = entry_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {}", parent.display(), error))?;
        }
        fs::write(&entry_path, starter_source(kind))
            .map_err(|error| format!("cannot write {}: {}", entry_path.display(), error))?;
    }

    let ignores = ensure_ignores(&root)?;
    println!("created {}", root.join("ocelot.toml").display());
    if entry_path.is_file() {
        println!("entry     {}", entry_path.display());
    }
    for ignore in ignores {
        println!("ignore    {}", root.join(ignore).display());
    }
    Ok(0)
}

fn default_package_name(root: &Path) -> String {
    let raw = root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("project");
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('-');
        }
    }
    if out.is_empty() {
        out.push_str("project");
    }
    out
}

fn default_entry(root: &Path, kind: PackageKind) -> String {
    if root.join("src/main.oc").is_file() {
        return "src/main.oc".into();
    }
    if root.join("main.oc").is_file() {
        return "main.oc".into();
    }
    match kind {
        PackageKind::Binary => "src/main.oc".into(),
        PackageKind::Library => "src/lib.oc".into(),
    }
}

fn starter_source(kind: PackageKind) -> &'static str {
    match kind {
        PackageKind::Binary => "fn main():\n    print(\"hello, world\")\n",
        PackageKind::Library => "export fn hello() str:\n    return \"hello, world\"\n",
    }
}

fn detect_author() -> Vec<String> {
    let name = command_stdout("git", &["config", "user.name"]);
    let email = command_stdout("git", &["config", "user.email"]);
    if let Some(name) = name {
        let name = name.trim();
        if !name.is_empty() {
            return match email {
                Some(email) if !email.trim().is_empty() => {
                    vec![format!("{} <{}>", name, email.trim())]
                }
                _ => vec![name.to_string()],
            };
        }
    }
    if let Ok(user) = std::env::var("USER") {
        if !user.trim().is_empty() {
            return vec![user];
        }
    }
    vec!["unknown".into()]
}

fn command_stdout(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

fn ensure_ignores(root: &Path) -> Result<Vec<&'static str>, String> {
    let has_git = root.join(".git").exists();
    let has_vn = root.join(".vn").exists();
    let mut files = Vec::new();
    if has_git || !has_vn {
        files.push(".gitignore");
    }
    if has_vn || !has_git {
        files.push(".vnexclude");
    }
    for file in &files {
        ensure_ignored_lines(root, file)?;
    }
    Ok(files)
}

pub fn ensure_ignored_lines(root: &Path, file: &str) -> Result<(), String> {
    let path = root.join(file);
    let mut text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("cannot read {}: {}", path.display(), error)),
    };
    let existing: HashSet<String> = text
        .lines()
        .map(|line| {
            line.trim()
                .trim_start_matches('/')
                .trim_end_matches('/')
                .to_string()
        })
        .collect();
    let mut additions = Vec::new();
    for wanted in ["lib", "target"] {
        if !existing.contains(wanted) {
            additions.push(wanted);
        }
    }
    if additions.is_empty() {
        return Ok(());
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for addition in additions {
        text.push_str(addition);
        text.push_str("/\n");
    }
    fs::write(&path, text).map_err(|error| format!("cannot write {}: {}", path.display(), error))
}

#[derive(Default)]
pub struct InitRequest {
    pub dir: Option<PathBuf>,
    pub name: Option<String>,
    pub version: Option<String>,
    pub kind: Option<String>,
    pub license: Option<String>,
    pub authors: Vec<String>,
    pub entry: Option<String>,
    pub ocelot: Option<String>,
    pub ocelot_min: Option<String>,
}

#[derive(Default)]
pub struct AddRequest {
    pub url: String,
    pub external: bool,
    pub rev: Option<String>,
    pub tag: Option<String>,
    pub vcs: Option<String>,
}

pub fn add(request: &AddRequest) -> Result<i32, String> {
    let project = discover_cwd()?.ok_or_else(|| {
        "no ocelot.toml found; run `ocelot init` in the project directory first".to_string()
    })?;
    if request.url.trim().is_empty() {
        return Err("`add` needs a URL".into());
    }
    if request.rev.is_some() && request.tag.is_some() {
        return Err("`-rev` and `-tag` cannot be used together".into());
    }
    let cwd = std::env::current_dir()
        .map_err(|error| format!("cannot determine the current directory: {}", error))?;
    let url = normalize_declared_url(&cwd, &request.url);
    let name = sanitize_package_name(&dependency_name(&url)?);
    if project.manifest.dependencies.contains_key(&name)
        || project.manifest.external.contains_key(&name)
    {
        return Err(format!(
            "`{}` is already a dependency; use `ocelot upgrade {}` instead",
            name, name
        ));
    }
    let vcs = Vcs::detect(&url, request.vcs.as_deref())?;
    let kind = if request.external {
        DepKind::External
    } else {
        DepKind::Native
    };

    let mut manifest_text = project.manifest.source.clone();
    let mut manifest = project.manifest.clone();
    if request.external {
        let dependency = ExternalDependency {
            url: url.clone(),
            rev: request.rev.clone(),
            tag: request.tag.clone(),
            vcs: Some(vcs.as_str().into()),
            ..Default::default()
        };
        manifest.external.insert(name.clone(), dependency.clone());
        manifest_text = manifest::insert_external(&manifest_text, &name, &dependency)?;
    } else {
        let dependency = Dependency {
            url: url.clone(),
            rev: request.rev.clone(),
            tag: request.tag.clone(),
            vcs: Some(vcs.as_str().into()),
        };
        manifest
            .dependencies
            .insert(name.clone(), dependency.clone());
        manifest_text = manifest::insert_dependency(&manifest_text, &name, &dependency)?;
    }
    let manifest = Manifest::parse(&manifest_text)
        .map_err(|error| format!("updated ocelot.toml is invalid: {}", error))?;
    manifest.check_ocelot_version()?;

    let force = HashSet::new();
    let (lock, _) = sync(
        &project.root,
        &manifest,
        &project.lock,
        &SyncOptions {
            force: &force,
            quiet: true,
        },
    )?;
    save_manifest(&project.root, &manifest_text)?;

    let commit = lookup_lock(&lock, kind, &name)
        .map(|entry| entry.commit.clone())
        .unwrap_or_default();
    println!(
        "added {} `{}` at {}",
        kind.as_str(),
        name,
        short_commit(&commit)
    );
    if kind == DepKind::Native {
        let module = manifest::sanitize_name(&name);
        if module != name {
            println!("import as `{}`", module);
        }
    }
    Ok(0)
}

pub fn remove(target: &str) -> Result<i32, String> {
    let project = discover_cwd()?
        .ok_or_else(|| "no ocelot.toml found in this directory or its parents".to_string())?;
    let Some((name, kind)) = find_dependency(&project.manifest, target)? else {
        return Err(format!(
            "`{}` is not a dependency; known dependencies: {}",
            target,
            dependency_names(&project.manifest).join(", ")
        ));
    };
    let mut manifest = project.manifest.clone();
    let manifest_text = match kind {
        DepKind::Native => {
            manifest.dependencies.remove(&name);
            manifest::remove_dependency(&project.manifest.source, &name)?
        }
        DepKind::External => {
            manifest.external.remove(&name);
            manifest::remove_external(&project.manifest.source, &name)?
        }
    };
    let manifest = Manifest::parse(&manifest_text)
        .map_err(|error| format!("updated ocelot.toml is invalid: {}", error))?;
    manifest.check_ocelot_version()?;
    let force = HashSet::new();
    sync(
        &project.root,
        &manifest,
        &project.lock,
        &SyncOptions {
            force: &force,
            quiet: true,
        },
    )?;
    save_manifest(&project.root, &manifest_text)?;
    println!("removed {} `{}`", kind.as_str(), name);
    Ok(0)
}

pub fn restore() -> Result<i32, String> {
    let project = discover_cwd()?
        .ok_or_else(|| "no ocelot.toml found in this directory or its parents".to_string())?;
    if project.manifest.dependencies.is_empty()
        && project.manifest.external.is_empty()
        && project.lock.is_empty()
    {
        println!("no dependencies");
        return Ok(0);
    }
    let force = HashSet::new();
    let (lock, count) = sync(
        &project.root,
        &project.manifest,
        &project.lock,
        &SyncOptions {
            force: &force,
            quiet: false,
        },
    )?;
    if count == 0 {
        println!("no dependencies");
    } else {
        println!(
            "restored {} {}",
            count,
            if count == 1 {
                "dependency"
            } else {
                "dependencies"
            }
        );
    }
    let _ = lock;
    Ok(0)
}

pub fn upgrade(target: &str) -> Result<i32, String> {
    let project = discover_cwd()?
        .ok_or_else(|| "no ocelot.toml found in this directory or its parents".to_string())?;
    let Some((name, kind)) = find_dependency_or_lock(&project, target)? else {
        return Err(format!(
            "`{}` is not a dependency; known dependencies: {}",
            target,
            dependency_names(&project.manifest).join(", ")
        ));
    };
    let old_commit = lookup_lock(&project.lock, kind, &name)
        .map(|entry| entry.commit.clone())
        .unwrap_or_default();
    let mut force = HashSet::new();
    force.insert(name.clone());
    let (lock, _) = sync(
        &project.root,
        &project.manifest,
        &project.lock,
        &SyncOptions {
            force: &force,
            quiet: true,
        },
    )?;
    let new_commit = lookup_lock(&lock, kind, &name)
        .map(|entry| entry.commit.clone())
        .unwrap_or_default();
    if new_commit.is_empty() {
        println!(
            "{} `{}` is no longer required and was removed",
            kind.as_str(),
            name
        );
    } else if old_commit.is_empty() {
        println!(
            "upgraded {} `{}` to {}",
            kind.as_str(),
            name,
            short_commit(&new_commit)
        );
    } else if old_commit == new_commit {
        println!(
            "{} `{}` is already at {}",
            kind.as_str(),
            name,
            short_commit(&new_commit)
        );
    } else {
        println!(
            "upgraded {} `{}` {} -> {}",
            kind.as_str(),
            name,
            short_commit(&old_commit),
            short_commit(&new_commit)
        );
    }
    Ok(0)
}

pub fn ensure_project_dependencies(project: &Project) -> Result<(), String> {
    if project.manifest.dependencies.is_empty()
        && project.manifest.external.is_empty()
        && project.lock.is_empty()
    {
        return Ok(());
    }
    let missing = project.lock.is_empty()
        || project
            .manifest
            .dependencies
            .keys()
            .any(|name| !dep_dir(&project.root, DepKind::Native, name).is_dir())
        || project
            .manifest
            .external
            .keys()
            .any(|name| !dep_dir(&project.root, DepKind::External, name).is_dir());
    if missing {
        eprintln!("ocelot: restoring dependencies");
    }
    let force = HashSet::new();
    sync(
        &project.root,
        &project.manifest,
        &project.lock,
        &SyncOptions {
            force: &force,
            quiet: true,
        },
    )?;
    Ok(())
}

fn discover_cwd() -> Result<Option<Project>, String> {
    let cwd = std::env::current_dir()
        .map_err(|error| format!("cannot determine the current directory: {}", error))?;
    Project::discover(&cwd)
}

fn save_manifest(root: &Path, text: &str) -> Result<(), String> {
    let path = root.join("ocelot.toml");
    fs::write(&path, text).map_err(|error| format!("cannot write {}: {}", path.display(), error))
}

fn sync(
    root: &Path,
    manifest: &Manifest,
    old_lock: &Lockfile,
    options: &SyncOptions<'_>,
) -> Result<(Lockfile, usize), String> {
    manifest.check_ocelot_version()?;
    if !manifest.dependencies.is_empty() || !manifest.external.is_empty() {
        let _ = ensure_ignores(root)?;
    }

    let mut desired: BTreeMap<(DepKind, String), DepSpec> = BTreeMap::new();
    let mut queue: Vec<DepSpec> = Vec::new();
    for (name, dependency) in &manifest.dependencies {
        insert_spec(
            &mut desired,
            &mut queue,
            DepSpec::from_dependency(name, dependency, root),
        )?;
    }
    for (name, dependency) in &manifest.external {
        insert_spec(
            &mut desired,
            &mut queue,
            DepSpec::from_external(name, dependency, root),
        )?;
    }

    let mut new_lock = Lockfile {
        version: 1,
        ocelot: manifest
            .package
            .ocelot
            .clone()
            .or_else(|| manifest.package.ocelot_min.clone()),
        ..Default::default()
    };
    let mut index = 0;
    let mut count = 0;
    while index < queue.len() {
        let spec = queue[index].clone();
        index += 1;
        let old =
            lookup_lock(old_lock, spec.kind, &spec.name).filter(|entry| spec.matches_lock(entry));
        let forced = force_contains(options.force, &spec.name);
        let pinned = if forced {
            None
        } else {
            old.map(|entry| entry.commit.clone())
        };
        let vcs = resolve_vcs(&spec, old)?;
        let commit = ensure_installed(root, &spec, vcs, pinned, forced)?;
        insert_lock_entry(&mut new_lock, &spec, vcs, &commit);
        count += 1;
        if !options.quiet {
            println!(
                "  {} {} {}",
                spec.kind.as_str(),
                spec.name,
                short_commit(&commit)
            );
        }

        if spec.kind == DepKind::Native {
            let dir = dep_dir(root, spec.kind, &spec.name);
            if let Some(dep_manifest) = read_dep_manifest(&dir)? {
                dep_manifest
                    .check_ocelot_version()
                    .map_err(|error| format!("{}/ocelot.toml: {}", dir.display(), error))?;
                for (name, dependency) in &dep_manifest.dependencies {
                    insert_spec(
                        &mut desired,
                        &mut queue,
                        DepSpec::from_dependency(name, dependency, &dir),
                    )?;
                }
                for (name, dependency) in &dep_manifest.external {
                    insert_spec(
                        &mut desired,
                        &mut queue,
                        DepSpec::from_external(name, dependency, &dir),
                    )?;
                }
            }
        }
    }

    prune_dependencies(root, old_lock, &new_lock);
    let path = root.join("ocelot.lock");
    let rendered = new_lock.render();
    if fs::read_to_string(&path).ok().as_deref() != Some(rendered.as_str()) {
        fs::write(&path, rendered)
            .map_err(|error| format!("cannot write {}: {}", path.display(), error))?;
    }
    Ok((new_lock, count))
}

fn insert_spec(
    desired: &mut BTreeMap<(DepKind, String), DepSpec>,
    queue: &mut Vec<DepSpec>,
    spec: DepSpec,
) -> Result<(), String> {
    let key = (spec.kind, spec.name.clone());
    if let Some(existing) = desired.get(&key) {
        if !existing.same_as(&spec) {
            return Err(format!(
                "`{}` is required with conflicting sources:\n  {}\n  {}",
                spec.name,
                existing.describe(),
                spec.describe()
            ));
        }
        return Ok(());
    }
    if spec.kind == DepKind::Native && spec.name == "ext" {
        return Err(
            "the native dependency name `ext` is reserved for `lib/ext`; rename it in ocelot.toml"
                .into(),
        );
    }
    let other_kind = match spec.kind {
        DepKind::Native => DepKind::External,
        DepKind::External => DepKind::Native,
    };
    if desired.contains_key(&(other_kind, spec.name.clone())) {
        return Err(format!(
            "`{}` is listed as both a native and an external dependency",
            spec.name
        ));
    }
    let sanitized = manifest::sanitize_name(&spec.name);
    if let Some(existing) = desired.values().find(|existing| {
        existing.name != spec.name && manifest::sanitize_name(&existing.name) == sanitized
    }) {
        return Err(format!(
            "dependency names `{}` and `{}` both map to the module name `{}`",
            existing.name, spec.name, sanitized
        ));
    }
    desired.insert(key, spec.clone());
    queue.push(spec);
    Ok(())
}

fn resolve_vcs(spec: &DepSpec, old: Option<&LockDep>) -> Result<Vcs, String> {
    if let Some(vcs) = &spec.vcs {
        return Vcs::parse(vcs);
    }
    if let Some(old) = old {
        if let Ok(vcs) = Vcs::parse(&old.vcs) {
            return Ok(vcs);
        }
    }
    Vcs::detect(&spec.url, None)
}

fn insert_lock_entry(lock: &mut Lockfile, spec: &DepSpec, vcs: Vcs, commit: &str) {
    let entry = LockDep {
        url: spec.url.clone(),
        vcs: vcs.as_str().to_string(),
        rev: spec.rev.clone(),
        tag: spec.tag.clone(),
        commit: commit.to_string(),
    };
    match spec.kind {
        DepKind::Native => {
            lock.dependencies.insert(spec.name.clone(), entry);
        }
        DepKind::External => {
            lock.external.insert(spec.name.clone(), entry);
        }
    }
}

fn prune_dependencies(root: &Path, old: &Lockfile, new: &Lockfile) {
    for name in old.dependencies.keys() {
        if !new.dependencies.contains_key(name) {
            let _ = fs::remove_dir_all(dep_dir(root, DepKind::Native, name));
        }
    }
    for name in old.external.keys() {
        if !new.external.contains_key(name) {
            let _ = fs::remove_dir_all(dep_dir(root, DepKind::External, name));
        }
    }
}

fn lookup_lock<'a>(lock: &'a Lockfile, kind: DepKind, name: &str) -> Option<&'a LockDep> {
    match kind {
        DepKind::Native => lock.dependencies.get(name),
        DepKind::External => lock.external.get(name),
    }
}

fn ensure_installed(
    root: &Path,
    spec: &DepSpec,
    vcs: Vcs,
    pinned: Option<String>,
    forced: bool,
) -> Result<String, String> {
    let dest = dep_dir(root, spec.kind, &spec.name);
    if !forced {
        if let Some(commit) = &pinned {
            if is_at_commit(vcs, &dest, commit) {
                return Ok(commit.clone());
            }
            let (temp, actual) = install_temp(root, vcs, &spec.url, Some(commit), None)?;
            replace_dir(&temp, &dest)?;
            return Ok(actual);
        }
    }
    let (temp, commit) = install_temp(
        root,
        vcs,
        &spec.url,
        spec.rev.as_deref(),
        spec.tag.as_deref(),
    )?;
    replace_dir(&temp, &dest)?;
    Ok(commit)
}

fn install_temp(
    root: &Path,
    vcs: Vcs,
    url: &str,
    rev: Option<&str>,
    tag: Option<&str>,
) -> Result<(PathBuf, String), String> {
    let lib = root.join("lib");
    fs::create_dir_all(&lib)
        .map_err(|error| format!("cannot create {}: {}", lib.display(), error))?;
    let temp = unique_path(&lib, ".ocelot-tmp");
    let url = resolve_local_url(root, &vcs.normalize_url(url));
    let revspec = tag.or(rev);
    if let Some(revspec) = revspec {
        if revspec.starts_with('-') {
            return Err(format!("invalid revision `{}`", revspec));
        }
    }

    let result = match vcs {
        Vcs::Git => install_git(&url, &temp, revspec),
        Vcs::Mercurial => install_mercurial(&url, &temp, revspec),
        Vcs::Subversion => install_subversion(&url, &temp, revspec),
        Vcs::Veins => install_veins(&url, &temp, revspec),
    };
    match result {
        Ok(commit) => Ok((temp, commit)),
        Err(error) => {
            let _ = fs::remove_dir_all(&temp);
            Err(error)
        }
    }
}

fn install_git(url: &str, dest: &Path, revspec: Option<&str>) -> Result<String, String> {
    let mut clone = Command::new("git");
    clone.args(["clone", "--quiet", url]).arg(dest);
    run_checked(&mut clone, "git clone")?;
    if let Some(revspec) = revspec {
        if !git_checkout(dest, revspec) {
            let _ = run_status(
                Command::new("git")
                    .arg("-C")
                    .arg(dest)
                    .args(["fetch", "--quiet", "origin", revspec]),
            );
            if !git_checkout(dest, revspec) && !git_checkout(dest, "FETCH_HEAD") {
                return Err(format!(
                    "git could not check out `{}` in {}",
                    revspec,
                    dest.display()
                ));
            }
        }
    }
    if dest.join(".gitmodules").is_file() {
        let mut submodules = Command::new("git");
        submodules.arg("-C").arg(dest).args([
            "submodule",
            "update",
            "--init",
            "--recursive",
            "--quiet",
        ]);
        run_checked(&mut submodules, "git submodule update")?;
    }
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dest).args(["rev-parse", "HEAD"]);
    Ok(capture(&mut cmd, "git rev-parse")?.trim().to_string())
}

fn git_checkout(dest: &Path, revspec: &str) -> bool {
    run_status(
        Command::new("git")
            .arg("-C")
            .arg(dest)
            .args(["checkout", "--quiet", revspec]),
    )
}

fn install_mercurial(url: &str, dest: &Path, revspec: Option<&str>) -> Result<String, String> {
    let mut clone = Command::new("hg");
    clone.args(["clone", "--quiet", url]).arg(dest);
    run_checked(&mut clone, "hg clone")?;
    if let Some(revspec) = revspec {
        let mut update = Command::new("hg");
        update.arg("-R").arg(dest).args(["update", "-C", revspec]);
        run_checked(&mut update, "hg update")?;
    }
    let mut cmd = Command::new("hg");
    cmd.arg("-R")
        .arg(dest)
        .args(["log", "-r", ".", "-T", "{node}"]);
    Ok(capture(&mut cmd, "hg log")?.trim().to_string())
}

fn install_subversion(url: &str, dest: &Path, revspec: Option<&str>) -> Result<String, String> {
    let mut checkout = Command::new("svn");
    checkout.args(["checkout", "--quiet"]);
    if let Some(revspec) = revspec {
        checkout.arg("-r").arg(revspec);
    }
    checkout.arg(url).arg(dest);
    run_checked(&mut checkout, "svn checkout")?;
    let mut cmd = Command::new("svn");
    cmd.args(["info", "--show-item", "revision"]).arg(dest);
    Ok(capture(&mut cmd, "svn info")?.trim().to_string())
}

fn install_veins(url: &str, dest: &Path, revspec: Option<&str>) -> Result<String, String> {
    let mut clone = Command::new("vn");
    clone.args(["clone", url]).arg(dest);
    run_checked(&mut clone, "vn clone")?;
    if let Some(revspec) = revspec {
        let mut checkout = Command::new("vn");
        checkout.current_dir(dest).args(["co", revspec]);
        run_checked(&mut checkout, "vn co")?;
    }
    let mut cmd = Command::new("vn");
    cmd.current_dir(dest).args(["hash", "@", "-long"]);
    Ok(capture(&mut cmd, "vn hash")?.trim().to_string())
}

fn is_at_commit(vcs: Vcs, dest: &Path, commit: &str) -> bool {
    if !dest.is_dir() || commit.is_empty() {
        return false;
    }
    let current = match vcs {
        Vcs::Git => {
            let mut cmd = Command::new("git");
            cmd.arg("-C").arg(dest).args(["rev-parse", "HEAD"]);
            capture(&mut cmd, "git rev-parse").ok()
        }
        Vcs::Mercurial => {
            let mut cmd = Command::new("hg");
            cmd.arg("-R")
                .arg(dest)
                .args(["log", "-r", ".", "-T", "{node}"]);
            capture(&mut cmd, "hg log").ok()
        }
        Vcs::Subversion => {
            let mut cmd = Command::new("svn");
            cmd.args(["info", "--show-item", "revision"]).arg(dest);
            capture(&mut cmd, "svn info").ok()
        }
        Vcs::Veins => {
            let mut cmd = Command::new("vn");
            cmd.current_dir(dest).args(["hash", "@", "-long"]);
            capture(&mut cmd, "vn hash").ok()
        }
    };
    current
        .map(|value| value.trim() == commit.trim())
        .unwrap_or(false)
}

fn replace_dir(temp: &Path, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {}", parent.display(), error))?;
    }
    if dest.exists() {
        let old = unique_path(dest.parent().unwrap_or(Path::new(".")), ".ocelot-old");
        fs::rename(dest, &old)
            .map_err(|error| format!("cannot move {} aside: {}", dest.display(), error))?;
        match fs::rename(temp, dest) {
            Ok(()) => {
                let _ = fs::remove_dir_all(&old);
                Ok(())
            }
            Err(error) => {
                let _ = fs::rename(&old, dest);
                Err(format!("cannot install {}: {}", dest.display(), error))
            }
        }
    } else {
        fs::rename(temp, dest)
            .map_err(|error| format!("cannot install {}: {}", dest.display(), error))
    }
}

fn unique_path(parent: &Path, prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let mut path = parent.join(format!("{}-{}-{}", prefix, std::process::id(), nanos));
    let mut suffix = 0;
    while path.exists() {
        suffix += 1;
        path = parent.join(format!(
            "{}-{}-{}-{}",
            prefix,
            std::process::id(),
            nanos,
            suffix
        ));
    }
    path
}

fn run_checked(command: &mut Command, what: &str) -> Result<(), String> {
    let output = command
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("failed to run {}: {}", what, error))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = first_nonempty(&stderr, &stdout);
    Err(format!("{} failed: {}", what, detail))
}

fn capture(command: &mut Command, what: &str) -> Result<String, String> {
    let output = command
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("failed to run {}: {}", what, error))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "{} failed: {}",
            what,
            first_nonempty(&stderr, &stdout)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run_status(command: &mut Command) -> bool {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn first_nonempty<'a>(first: &'a str, second: &'a str) -> &'a str {
    if !first.trim().is_empty() {
        first.trim()
    } else if !second.trim().is_empty() {
        second.trim()
    } else {
        "unknown error"
    }
}

fn dependency_name(url: &str) -> Result<String, String> {
    let mut url = url.trim();
    if let Some((before, _)) = url.split_once('#') {
        url = before;
    }
    if let Some((before, _)) = url.split_once('?') {
        url = before;
    }
    let url = url.trim_end_matches(['/', '\\']);
    let name = url.rsplit(['/', '\\']).next().unwrap_or("");
    let name = name.strip_suffix(".git").unwrap_or(name);
    if name.is_empty() || name == "." || name == ".." {
        return Err(format!("cannot derive a dependency name from `{}`", url));
    }
    Ok(name.to_string())
}

fn sanitize_package_name(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('-');
        }
    }
    if !out
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        out.insert(0, '_');
    }
    out
}

fn force_contains(force: &HashSet<String>, name: &str) -> bool {
    force.contains(name)
        || force
            .iter()
            .any(|item| manifest::sanitize_name(item) == manifest::sanitize_name(name))
}

fn find_dependency(manifest: &Manifest, target: &str) -> Result<Option<(String, DepKind)>, String> {
    let sanitized = manifest::sanitize_name(target);
    let mut found = Vec::new();
    for name in manifest.dependencies.keys() {
        if name == target || manifest::sanitize_name(name) == sanitized {
            found.push((name.clone(), DepKind::Native));
        }
    }
    for name in manifest.external.keys() {
        if name == target || manifest::sanitize_name(name) == sanitized {
            found.push((name.clone(), DepKind::External));
        }
    }
    match found.len() {
        0 => Ok(None),
        1 => Ok(found.pop()),
        _ => Err(format!(
            "`{}` is ambiguous; use the exact dependency name",
            target
        )),
    }
}

fn find_dependency_or_lock(
    project: &Project,
    target: &str,
) -> Result<Option<(String, DepKind)>, String> {
    if let Some(found) = find_dependency(&project.manifest, target)? {
        return Ok(Some(found));
    }
    let sanitized = manifest::sanitize_name(target);
    let mut found = Vec::new();
    for name in project.lock.dependencies.keys() {
        if name == target || manifest::sanitize_name(name) == sanitized {
            found.push((name.clone(), DepKind::Native));
        }
    }
    for name in project.lock.external.keys() {
        if name == target || manifest::sanitize_name(name) == sanitized {
            found.push((name.clone(), DepKind::External));
        }
    }
    match found.len() {
        0 => Ok(None),
        1 => Ok(found.pop()),
        _ => Err(format!(
            "`{}` is ambiguous; use the exact dependency name",
            target
        )),
    }
}

fn dependency_names(manifest: &Manifest) -> Vec<String> {
    let mut names = Vec::new();
    names.extend(manifest.dependencies.keys().cloned());
    names.extend(manifest.external.keys().cloned());
    if names.is_empty() {
        names.push("(none)".into());
    }
    names
}

fn short_commit(commit: &str) -> String {
    if commit.is_empty() {
        return "(unresolved)".into();
    }
    commit.chars().take(8).collect()
}

pub fn target_dir_name(target: &Target) -> String {
    format!(
        "{}-{}",
        safe_component(&target.os),
        safe_component(&target.arch)
    )
}

fn safe_component(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

pub fn external_link_args(
    project: &Project,
    profile: &str,
    target: &Target,
    settings: &BuildSettings,
) -> Result<Vec<String>, String> {
    if project.lock.external.is_empty() {
        return Ok(Vec::new());
    }
    let configs = project.external_configs()?;
    let mut args = Vec::new();
    for name in project.lock.external.keys() {
        let config = configs.get(name).ok_or_else(|| {
            format!(
                "external dependency `{}` has no build configuration in any ocelot.toml",
                name
            )
        })?;
        build_external(project, name, config, profile, target, settings, &mut args)?;
    }
    Ok(args)
}

fn build_external(
    project: &Project,
    name: &str,
    dependency: &ExternalDependency,
    profile: &str,
    target: &Target,
    settings: &BuildSettings,
    args: &mut Vec<String>,
) -> Result<(), String> {
    let dir = dep_dir(&project.root, DepKind::External, name);
    if !dir.is_dir() {
        return Err(format!(
            "external dependency `{}` is not restored; run `ocelot restore`",
            name
        ));
    }
    eprintln!("ocelot: building external dependency `{}`", name);
    let build_dir = project
        .root
        .join("target")
        .join(profile)
        .join(target_dir_name(target))
        .join("ext")
        .join(name);
    fs::create_dir_all(&build_dir)
        .map_err(|error| format!("cannot create {}: {}", build_dir.display(), error))?;

    let cc = dependency.cc.clone().unwrap_or_else(|| settings.cc.clone());
    let cxx = dependency
        .cxx
        .clone()
        .unwrap_or_else(|| settings.cxx.clone());
    let objc = dependency
        .objc
        .clone()
        .unwrap_or_else(|| settings.objc.clone());
    let objcxx = dependency
        .objcxx
        .clone()
        .unwrap_or_else(|| settings.objcxx.clone());
    let mut cflags = dependency.cflags.clone();
    if !cflags.iter().any(|flag| flag.starts_with("-O")) {
        if let Some(opt) = settings.opt {
            cflags.push(format!("-O{}", opt));
        }
    }
    if settings.native && !cflags.iter().any(|flag| flag.starts_with("-march=")) {
        cflags.push("-march=native".into());
    }
    let include_dirs: Vec<PathBuf> = dependency
        .include
        .iter()
        .map(|include| dir.join(include))
        .collect();
    let ldflags: Vec<String> = dependency
        .ldflags
        .iter()
        .map(|flag| transform_link_flag(flag, &dir))
        .collect();

    if let Some(build) = &dependency.build {
        let mut command = shell_command(build);
        command.current_dir(&dir);
        command.env("CC", &cc);
        command.env("CXX", &cxx);
        command.env("OBJC", &objc);
        command.env("OBJCXX", &objcxx);
        command.env("CFLAGS", cflags.join(" "));
        command.env(
            "CPPFLAGS",
            include_dirs
                .iter()
                .map(|include| format!("-I{}", include.display()))
                .collect::<Vec<_>>()
                .join(" "),
        );
        command.env("LDFLAGS", ldflags.join(" "));
        command.env("OCELOT_PROFILE", profile);
        command.env("OCELOT_TARGET", target_dir_name(target));
        run_checked(
            &mut command,
            &format!("build command for external dependency `{}`", name),
        )?;
        args.extend(ldflags);
        return Ok(());
    }

    if dependency.sources.is_empty() {
        return Err(format!(
            "external dependency `{}` needs `sources` or a `build` command in ocelot.toml",
            name
        ));
    }
    let sources = collect_sources(&dir, &dependency.sources)?;
    if sources.is_empty() {
        return Err(format!(
            "external dependency `{}` has no source files matching {:?}",
            name, dependency.sources
        ));
    }
    let mut objects = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        let compiler = compiler_for(source, dependency, &cc, &cxx, &objc, &objcxx)?;
        let stem = source
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("source");
        let object = build_dir.join(format!("{}-{}.o", index, stem));
        let mut command = Command::new(&compiler);
        command.current_dir(&dir);
        command.arg("-c").arg(source).arg("-o").arg(&object);
        for flag in &cflags {
            command.arg(flag);
        }
        for include in &include_dirs {
            command.arg(format!("-I{}", include.display()));
        }
        command.arg("-w");
        run_checked(
            &mut command,
            &format!(
                "compile {} for external dependency `{}`",
                source.display(),
                name
            ),
        )?;
        objects.push(object);
    }

    let libname = dependency.link_name(name);
    let archive = build_dir.join(format!("lib{}.a", libname));
    let _ = fs::remove_file(&archive);
    let mut archive_cmd = Command::new("ar");
    archive_cmd.arg("rcs").arg(&archive);
    for object in &objects {
        archive_cmd.arg(object);
    }
    if run_checked(&mut archive_cmd, "ar").is_ok() {
        args.push(format!("-L{}", build_dir.display()));
        args.push(format!("-l{}", libname));
    } else {
        for object in objects {
            args.push(object.display().to_string());
        }
    }
    args.extend(ldflags);
    Ok(())
}

fn compiler_for(
    source: &Path,
    dependency: &ExternalDependency,
    default_cc: &str,
    default_cxx: &str,
    default_objc: &str,
    default_objcxx: &str,
) -> Result<String, String> {
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("");
    match extension {
        "c" => Ok(dependency
            .cc
            .clone()
            .unwrap_or_else(|| default_cc.to_string())),
        "cc" | "cpp" | "cxx" | "c++" => Ok(dependency
            .cxx
            .clone()
            .unwrap_or_else(|| default_cxx.to_string())),
        "m" => Ok(dependency
            .objc
            .clone()
            .unwrap_or_else(|| default_objc.to_string())),
        "mm" => Ok(dependency
            .objcxx
            .clone()
            .unwrap_or_else(|| default_objcxx.to_string())),
        other => Err(format!(
            "external dependency source {} has unsupported extension `{}`",
            source.display(),
            other
        )),
    }
}

fn transform_link_flag(flag: &str, dir: &Path) -> String {
    if let Some(path) = flag.strip_prefix("-L") {
        if !path.is_empty() && !Path::new(path).is_absolute() {
            return format!("-L{}", dir.join(path).display());
        }
    }
    flag.to_string()
}

fn shell_command(line: &str) -> Command {
    #[cfg(windows)]
    {
        let mut command = Command::new("cmd");
        command.arg("/C").arg(line);
        command
    }
    #[cfg(not(windows))]
    {
        let mut command = Command::new("sh");
        command.arg("-c").arg(line);
        command
    }
}

fn collect_sources(dir: &Path, patterns: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    for pattern in patterns {
        if pattern.contains('*') || pattern.contains('?') || pattern.contains('[') {
            let components: Vec<&str> =
                pattern.split('/').filter(|part| !part.is_empty()).collect();
            walk_pattern(dir, &components, &mut out)?;
        } else {
            let path = dir.join(pattern);
            if path.is_file() {
                out.push(path);
            } else if path.is_dir() {
                walk_all(&path, &mut out)?;
            } else {
                return Err(format!(
                    "external dependency source `{}` does not exist in {}",
                    pattern,
                    dir.display()
                ));
            }
        }
    }
    out.retain(|path| is_source_file(path));
    out.sort();
    out.dedup();
    Ok(out)
}

fn is_source_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("c" | "cc" | "cpp" | "cxx" | "c++" | "m" | "mm")
    )
}

fn walk_all(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|error| format!("cannot read {}: {}", dir.display(), error))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot read {}: {}", dir.display(), error))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| format!("cannot read {}: {}", path.display(), error))?;
        if file_type.is_dir() {
            walk_all(&path, out)?;
        } else if file_type.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn walk_pattern(base: &Path, components: &[&str], out: &mut Vec<PathBuf>) -> Result<(), String> {
    let Some((first, rest)) = components.split_first() else {
        if base.is_file() {
            out.push(base.to_path_buf());
        }
        return Ok(());
    };
    if *first == "**" {
        walk_pattern(base, rest, out)?;
        if base.is_dir() {
            let entries = fs::read_dir(base)
                .map_err(|error| format!("cannot read {}: {}", base.display(), error))?;
            for entry in entries {
                let entry =
                    entry.map_err(|error| format!("cannot read {}: {}", base.display(), error))?;
                let path = entry.path();
                if path.is_dir() {
                    walk_pattern(&path, components, out)?;
                }
            }
        }
        return Ok(());
    }
    if first.contains('*') || first.contains('?') || first.contains('[') {
        if base.is_dir() {
            let entries = fs::read_dir(base)
                .map_err(|error| format!("cannot read {}: {}", base.display(), error))?;
            for entry in entries {
                let entry =
                    entry.map_err(|error| format!("cannot read {}: {}", base.display(), error))?;
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    continue;
                };
                if wildcard_match(first, name) {
                    walk_pattern(&entry.path(), rest, out)?;
                }
            }
        }
        return Ok(());
    }
    walk_pattern(&base.join(first), rest, out)
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    wildcard_match_at(&pattern, 0, &text, 0)
}

fn wildcard_match_at(pattern: &[char], mut p: usize, text: &[char], mut t: usize) -> bool {
    while p < pattern.len() {
        match pattern[p] {
            '*' => {
                let mut next = p + 1;
                while next < pattern.len() && pattern[next] == '*' {
                    next += 1;
                }
                if next == pattern.len() {
                    return true;
                }
                for index in t..=text.len() {
                    if wildcard_match_at(pattern, next, text, index) {
                        return true;
                    }
                }
                return false;
            }
            '?' => {
                if t >= text.len() {
                    return false;
                }
                p += 1;
                t += 1;
            }
            '[' => {
                if t >= text.len() {
                    return false;
                }
                let mut index = p + 1;
                let mut negated = false;
                if index < pattern.len() && (pattern[index] == '!' || pattern[index] == '^') {
                    negated = true;
                    index += 1;
                }
                let mut matched = false;
                while index < pattern.len() && pattern[index] != ']' {
                    if index + 2 < pattern.len() && pattern[index + 1] == '-' {
                        if text[t] >= pattern[index] && text[t] <= pattern[index + 2] {
                            matched = true;
                        }
                        index += 3;
                    } else {
                        if text[t] == pattern[index] {
                            matched = true;
                        }
                        index += 1;
                    }
                }
                if index >= pattern.len() {
                    return false;
                }
                if matched == negated {
                    return false;
                }
                p = index + 1;
                t += 1;
            }
            other => {
                if t >= text.len() || text[t] != other {
                    return false;
                }
                p += 1;
                t += 1;
            }
        }
    }
    t == text.len()
}

fn merge_external_config(
    name: &str,
    existing: &mut ExternalDependency,
    other: &ExternalDependency,
) -> Result<(), String> {
    if existing.url != other.url {
        return Err(format!(
            "external dependency `{}` has conflicting URLs:\n  {}\n  {}",
            name, existing.url, other.url
        ));
    }
    merge_optional(name, "rev", &mut existing.rev, &other.rev)?;
    merge_optional(name, "tag", &mut existing.tag, &other.tag)?;
    merge_optional(name, "cc", &mut existing.cc, &other.cc)?;
    merge_optional(name, "cxx", &mut existing.cxx, &other.cxx)?;
    merge_optional(name, "objc", &mut existing.objc, &other.objc)?;
    merge_optional(name, "objcxx", &mut existing.objcxx, &other.objcxx)?;
    merge_optional(name, "build", &mut existing.build, &other.build)?;
    merge_optional(name, "lib", &mut existing.lib, &other.lib)?;
    merge_list(name, "cflags", &mut existing.cflags, &other.cflags)?;
    merge_list(name, "sources", &mut existing.sources, &other.sources)?;
    merge_list(name, "include", &mut existing.include, &other.include)?;
    merge_list(name, "ldflags", &mut existing.ldflags, &other.ldflags)?;
    Ok(())
}

fn merge_optional(
    name: &str,
    field: &str,
    existing: &mut Option<String>,
    other: &Option<String>,
) -> Result<(), String> {
    match (existing.as_ref(), other.as_ref()) {
        (None, Some(value)) => {
            *existing = Some(value.clone());
            Ok(())
        }
        (Some(left), Some(right)) if left != right => Err(format!(
            "external dependency `{}` has conflicting `{}` values: `{}` and `{}`",
            name, field, left, right
        )),
        _ => Ok(()),
    }
}

fn merge_list(
    name: &str,
    field: &str,
    existing: &mut Vec<String>,
    other: &[String],
) -> Result<(), String> {
    if existing.is_empty() {
        existing.extend_from_slice(other);
        return Ok(());
    }
    if other.is_empty() || existing == other {
        return Ok(());
    }
    Err(format!(
        "external dependency `{}` has conflicting `{}` values: {:?} and {:?}",
        name, field, existing, other
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_names() {
        assert_eq!(
            dependency_name("https://github.com/asdf/tiny-json.git").unwrap(),
            "tiny-json"
        );
        assert_eq!(
            dependency_name("veins://veinsforge.top/asdf/prettymarkdown").unwrap(),
            "prettymarkdown"
        );
        assert_eq!(
            dependency_name("https://example.com/repo.git/").unwrap(),
            "repo"
        );
    }

    #[test]
    fn sanitizes_dependency_names() {
        assert_eq!(sanitize_package_name("foo.js"), "foo-js");
        assert_eq!(sanitize_package_name("tiny-json"), "tiny-json");
        assert_eq!(sanitize_package_name("-foo"), "_-foo");
    }

    #[test]
    fn detects_vcs() {
        assert_eq!(
            Vcs::detect("https://github.com/a/b.git", None).unwrap(),
            Vcs::Git
        );
        assert_eq!(Vcs::detect("veins://host/a/b", None).unwrap(), Vcs::Veins);
        assert_eq!(
            Vcs::detect("https://example.com/a", Some("hg")).unwrap(),
            Vcs::Mercurial
        );
        assert!(Vcs::detect("https://example.com/a", None).is_err());
    }

    #[test]
    fn wildcard_matching() {
        assert!(wildcard_match("*.c", "main.c"));
        assert!(!wildcard_match("*.c", "main.cpp"));
        assert!(wildcard_match("a?c", "abc"));
        assert!(wildcard_match("[ab]x", "ax"));
    }
}
