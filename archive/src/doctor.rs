use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

const FIELD_WIDTH: usize = 20;

pub fn run() -> i32 {
    row("ocelot", &format!("v{}", crate::version::VERSION));
    row("ocelot commit", crate::version::commit());
    row(
        "build",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
    );
    let target = crate::sem::types::Target::host();
    row("target", &format!("{}/{}", target.os, target.arch));
    row("rustc", &tool_version("rustc"));
    row("cargo", &tool_version("cargo"));
    blank();

    row("os", &format!("{}, {}", std::env::consts::OS, os_name()));
    row(
        "kernel",
        &command_line("uname", &["-sr"]).unwrap_or_else(|| "unknown".into()),
    );
    row(
        "arch",
        &format!(
            "{}, {}bit, {} endian",
            std::env::consts::ARCH,
            usize::BITS,
            if cfg!(target_endian = "little") {
                "little"
            } else {
                "big"
            }
        ),
    );
    row("hostname", &hostname());
    row("cwd", &cwd().display().to_string());
    row("shell", &env_value("SHELL"));
    blank();

    row("cpu", &cpu_model());
    row("cpus", &cpu_count());
    row("load", &load_average());
    row("memory", &memory());
    row("swap", &swap());
    blank();

    match std::env::current_exe() {
        Ok(exe) => {
            row("executable", &exe.display().to_string());
            row("modified", &file_modified(&exe));
            row(
                "binary size",
                &fs::metadata(&exe)
                    .map(|meta| human_size(meta.len()))
                    .unwrap_or_else(|_| "unknown".into()),
            );
        }
        Err(_) => {
            row("executable", "unknown");
            row("modified", "unknown");
            row("binary size", "unknown");
        }
    }
    let home = Path::new(env!("CARGO_MANIFEST_DIR"));
    row("ocelot home", &status_path(home));
    match crate::loader::std_root_with_source() {
        Some((path, source)) => {
            row("ocelib", &status_path(&path));
            row("ocelib source", source);
            row("ocelib modules", &format!("{}", count_modules(&path)));
        }
        None => {
            row("ocelib", "not found");
            row("ocelib source", "n/a");
            row("ocelib modules", "n/a");
        }
    }
    row("temp", &status_path(&std::env::temp_dir()));
    row("cache", &status_path(&crate::driver::cache_root()));
    row(
        "runtime",
        "embedded (ocrt.h, ocrt.c, ocpal.h, oc_atomic.h, tcc_stdatomic.h)",
    );
    blank();

    row("cc", &cc_version());
    row("gcc", &tool_version("gcc"));
    row("clang", &tool_version("clang"));
    row("tcc", &tool_version_args("tcc", &["-v"]));
    row("emcc", &tool_version("emcc"));
    row("make", &tool_version("make"));
    row("ld", &tool_version("ld"));
    row("lld", &tool_version("ld.lld"));
    row("lld-link", &tool_version("lld-link"));
    row("glibc", &libc_version());
    row("pkg-config", &tool_version("pkg-config"));
    blank();

    row("git", &tool_version("git"));
    row("git root", &git_root().unwrap_or_else(|| "N/A".into()));
    row("git commit", &git_commit().unwrap_or_else(|| "N/A".into()));
    row("git branch", &git_branch().unwrap_or_else(|| "N/A".into()));
    row("git status", &git_status());
    row(
        ".git/config",
        if cwd().join(".git/config").is_file() {
            "present"
        } else {
            "absent"
        },
    );
    row("OCELIB", &env_value("OCELIB"));
    row("CC", &env_value("CC"));
    row("TCC", &env_value("TCC"));
    row("RUSTFLAGS", &env_value("RUSTFLAGS"));
    0
}

fn row(field: &str, value: &str) {
    let padding = FIELD_WIDTH.saturating_sub(field.chars().count());
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let _ = writeln!(out, "{}{}{}", field, " ".repeat(padding), value);
}

fn blank() {
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let _ = writeln!(out);
}

fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn env_value(name: &str) -> String {
    match std::env::var(name) {
        Ok(value) if !value.is_empty() => value,
        _ => "not set".into(),
    }
}

fn status_path(path: &Path) -> String {
    if path.exists() {
        format!("OK, value: {}", path.display())
    } else {
        format!("MISSING, expected: {}", path.display())
    }
}

fn command_line(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let bytes = if output.stdout.is_empty() {
        output.stderr
    } else {
        output.stdout
    };
    first_line(&String::from_utf8_lossy(&bytes))
}

fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

fn tool_version(program: &str) -> String {
    tool_version_args(program, &["--version"])
}

fn tool_version_args(program: &str, args: &[&str]) -> String {
    command_line(program, args).unwrap_or_else(|| "not found".into())
}

fn cc_version() -> String {
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    tool_version(&cc)
}

fn libc_version() -> String {
    command_line("ldd", &["--version"]).unwrap_or_else(|| "not found".into())
}

fn os_name() -> String {
    if let Ok(text) = fs::read_to_string("/etc/os-release") {
        for line in text.lines() {
            if let Some(value) = line.strip_prefix("PRETTY_NAME=") {
                return value.trim_matches('"').to_string();
            }
        }
    }
    command_line("uname", &["-s"]).unwrap_or_else(|| std::env::consts::OS.into())
}

fn hostname() -> String {
    if let Ok(text) = fs::read_to_string("/etc/hostname") {
        let name = text.trim();
        if !name.is_empty() {
            return name.to_string();
        }
    }
    env_value("HOSTNAME")
}

fn cpu_model() -> String {
    if let Some(model) = cpuinfo_value("model name") {
        return model;
    }
    command_line("uname", &["-p"]).unwrap_or_else(|| "unknown".into())
}

fn cpu_count() -> String {
    let logical = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(0);
    match physical_cpus() {
        Some(physical) if physical > 0 && physical != logical => {
            format!("{} logical, {} physical", logical, physical)
        }
        Some(physical) if physical > 0 => format!("{} ({})", logical, physical),
        _ => format!("{}", logical),
    }
}

fn physical_cpus() -> Option<usize> {
    let text = fs::read_to_string("/proc/cpuinfo").ok()?;
    let mut pairs = HashSet::new();
    let mut physical = String::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key.trim() {
            "physical id" => physical = value.trim().to_string(),
            "core id" => {
                pairs.insert((physical.clone(), value.trim().to_string()));
            }
            _ => {}
        }
    }
    (!pairs.is_empty()).then_some(pairs.len())
}

fn cpuinfo_value(key: &str) -> Option<String> {
    let text = fs::read_to_string("/proc/cpuinfo").ok()?;
    for line in text.lines() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim() == key {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn meminfo_value(key: &str) -> Option<u64> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        if name == key {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

fn memory() -> String {
    let Some(total) = meminfo_value("MemTotal") else {
        return "unknown".into();
    };
    let available = meminfo_value("MemAvailable").unwrap_or(total);
    format!(
        "{} used / {} total",
        format_kb(total.saturating_sub(available)),
        format_kb(total)
    )
}

fn swap() -> String {
    let Some(total) = meminfo_value("SwapTotal") else {
        return "unknown".into();
    };
    if total == 0 {
        return "none".into();
    }
    let free = meminfo_value("SwapFree").unwrap_or(total);
    format!(
        "{} used / {} total",
        format_kb(total.saturating_sub(free)),
        format_kb(total)
    )
}

fn format_kb(kb: u64) -> String {
    format!("{:.2}GB", kb as f64 / 1024.0 / 1024.0)
}

fn load_average() -> String {
    match fs::read_to_string("/proc/loadavg") {
        Ok(text) => text
            .split_whitespace()
            .take(3)
            .collect::<Vec<_>>()
            .join(" "),
        Err(_) => "unknown".into(),
    }
}

fn file_modified(path: &Path) -> String {
    let display = path.display().to_string();
    if let Some(date) = command_line("date", &["-r", &display, "+%Y-%m-%d %H:%M:%S %Z"]) {
        return date;
    }
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| format!("{} (unix)", duration.as_secs()))
        .unwrap_or_else(|| "unknown".into())
}

fn human_size(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < units.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, units[unit])
    } else {
        format!("{:.2} {}", value, units[unit])
    }
}

fn count_modules(root: &Path) -> usize {
    let mut count = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                stack.push(path);
            } else if file_type.is_file()
                && path.extension().and_then(|ext| ext.to_str()) == Some("oc")
            {
                count += 1;
            }
        }
    }
    count
}

fn git_root() -> Option<String> {
    command_line("git", &["rev-parse", "--show-toplevel"])
}

fn git_commit() -> Option<String> {
    command_line("git", &["rev-parse", "--short", "HEAD"])
}

fn git_branch() -> Option<String> {
    command_line("git", &["branch", "--show-current"])
}

fn git_status() -> String {
    match Command::new("git").args(["status", "--porcelain"]).output() {
        Ok(output) if output.status.success() => {
            let changes = String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count();
            if changes == 0 {
                "clean".into()
            } else {
                format!("{} change(s)", changes)
            }
        }
        _ => "N/A".into(),
    }
}
