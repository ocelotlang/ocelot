use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::manifest::Manifest;
use crate::sem::types::Target;

#[derive(Clone, Debug, Default)]
pub struct BuildEnv {
    pub version: String,
    pub platform: String,
    pub root: PathBuf,
    pub computed: BTreeMap<String, String>,
}

impl BuildEnv {
    pub fn new(manifest: &Manifest, root: &Path, target: &Target) -> Self {
        let version = if manifest.package.version.is_empty() {
            "unknown".to_string()
        } else {
            manifest.package.version.clone()
        };
        Self {
            version,
            platform: platform(target),
            root: root.to_path_buf(),
            computed: manifest.computed.clone(),
        }
    }
}

pub fn platform(target: &Target) -> String {
    format!("{}-{}", target.os, target.arch)
}

pub fn vcs_hash(root: &Path) -> String {
    let mut dir = root.to_path_buf();
    for _ in 0..64 {
        if dir.join(".git").exists() {
            if let Some(hash) = command_output(&dir, "git", &["rev-parse", "--short", "HEAD"]) {
                return hash;
            }
        }
        if dir.join(".veins").exists() {
            if let Some(hash) = command_output(&dir, "vn", &["hash", "-short"]) {
                return hash;
            }
        }
        if dir.join(".hg").exists() {
            if let Some(hash) = command_output(
                &dir,
                "hg",
                &["log", "-r", ".", "--template", "{node|short}"],
            ) {
                return hash;
            }
        }
        if dir.join(".svn").exists() {
            if let Some(revision) = svn_revision(&dir) {
                return revision;
            }
        }
        if !dir.pop() {
            break;
        }
    }
    "unknown".to_string()
}

fn svn_revision(dir: &Path) -> Option<String> {
    if let Some(revision) = command_output(
        dir,
        "svn",
        &["info", "--show-item", "revision", "--non-interactive"],
    ) {
        return Some(revision);
    }
    let text = command_output(dir, "svn", &["info", "--non-interactive"])?;
    text.lines().find_map(|line| {
        line.strip_prefix("Revision:")
            .map(|revision| revision.trim().to_string())
    })
}

fn command_output(dir: &Path, program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

pub fn run_computed(root: &Path, command: &str) -> Result<String, String> {
    let argv = tokenize_command(command)?;
    let Some((program, args)) = argv.split_first() else {
        return Err("computed command is empty".into());
    };
    if is_forbidden_program(program) {
        return Err(format!(
            "`{}` is not allowed in a computed command",
            program
        ));
    }
    for arg in args {
        if is_forbidden_program(arg) {
            return Err(format!("`{}` is not allowed in a computed command", arg));
        }
    }
    let output = Command::new(program)
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|error| format!("cannot run computed command `{}`: {}", command, error))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        if stderr.is_empty() {
            return Err(format!(
                "computed command `{}` failed with {}",
                command, output.status
            ));
        }
        return Err(format!("computed command `{}` failed: {}", command, stderr));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(stdout
        .trim_end_matches(|ch| ch == '\r' || ch == '\n')
        .to_string())
}

fn is_forbidden_program(text: &str) -> bool {
    let base = Path::new(text)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(text);
    matches!(
        base,
        "rm" | "rm.exe" | "sh" | "bash" | "zsh" | "dash" | "cmd" | "cmd.exe"
    )
}

fn tokenize_command(command: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut chars = command.chars();
    let mut quote = None;
    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' {
                    match chars.next() {
                        Some(next @ ('"' | '\\' | '$' | '`')) => current.push(next),
                        Some('\n') => {}
                        Some(next) => {
                            current.push('\\');
                            current.push(next);
                        }
                        None => current.push('\\'),
                    }
                } else {
                    current.push(ch);
                }
            }
            _ => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    has_token = true;
                }
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                        has_token = true;
                    }
                }
                ch if ch.is_whitespace() => {
                    if has_token {
                        args.push(std::mem::take(&mut current));
                        has_token = false;
                    }
                }
                '>' | '<' => {
                    return Err("redirection is not allowed in computed commands".into());
                }
                '|' | '&' | ';' => {
                    return Err(format!("`{}` is not allowed in computed commands", ch));
                }
                ch => {
                    current.push(ch);
                    has_token = true;
                }
            },
        }
    }
    if let Some(quote) = quote {
        let kind = if quote == '\'' { "single" } else { "double" };
        return Err(format!("unterminated {} quote in computed command", kind));
    }
    if has_token {
        args.push(current);
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_quoted_arguments() {
        let args = tokenize_command(r#"jj log -T 'commit_id ++ "\n"'"#).unwrap();
        assert_eq!(args, vec!["jj", "log", "-T", "commit_id ++ \"\\n\""]);
    }

    #[test]
    fn rejects_redirection() {
        assert!(tokenize_command("echo hi > out.txt").is_err());
        assert!(tokenize_command("echo hi < in.txt").is_err());
    }

    #[test]
    fn rejects_rm() {
        assert!(run_computed(Path::new("."), "rm -rf build").is_err());
    }

    #[test]
    fn formats_the_platform() {
        let target = Target {
            os: "linux".into(),
            arch: "x86_64".into(),
        };
        assert_eq!(platform(&target), "linux-x86_64");
    }
}
