use std::fs;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::Command as Proc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::backend::emit_c;
use crate::build::BuildEnv;
use crate::diag::Diagnostics;
use crate::ir::display::dump;
use crate::ir::types::lower_program;
use crate::manifest::BuildSettings;
use crate::package::{self, Project};
use crate::sem::check::check;
use crate::sem::types::Target;
use crate::source::SourceMap;

const OCRT_H: &str = include_str!("../../runtime/ocrt.h");
const OCRT_C: &str = include_str!("../../runtime/ocrt.c");
const OCPAL_H: &str = include_str!("../../runtime/ocpal.h");
const OCPAL_LINUX_C: &str = include_str!("../../runtime/ocpal_linux.c");
const OCPAL_DARWIN_C: &str = include_str!("../../runtime/ocpal_darwin.c");
const OCPAL_NONE_C: &str = include_str!("../../runtime/ocpal_none.c");
const OC_ATOMIC_H: &str = include_str!("../../runtime/oc_atomic.h");
const TCC_STDATOMIC_H: &str = include_str!("../../runtime/tcc_stdatomic.h");
const OCNET_C: &str = include_str!("../../runtime/ocnet.c");
const OCOS_C: &str = include_str!("../../runtime/ocos.c");
const OCHTTP_C: &str = include_str!("../../runtime/ochttp.c");
const OCENC_C: &str = include_str!("../../runtime/ocenc.c");
const OCTERM_C: &str = include_str!("../../runtime/octerm.c");
const OCTLS_C: &str = include_str!("../../runtime/octls.c");

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cmd {
    Jit,
    Run,
    Build,
    Test,
    Prof,
    EmitC,
    EmitIr,
    Ast,
    Explain,
    Fmt,
    Lint,
    Doc,
    Ref,
    Lsp,
    Doctor,
    Init,
    Add,
    Remove,
    Restore,
    Upgrade,
}

struct Options {
    cmd: Cmd,
    file: Option<PathBuf>,
    explain: Option<String>,
    output: Option<PathBuf>,
    cc: String,
    cc_set: bool,
    target: Target,
    src_target: bool,
    libs: Vec<String>,
    threads: Option<String>,
    deterministic: bool,
    gc_verify: bool,
    diag: String,
    ascii: bool,
    color: String,
    errtrace: bool,
    werror: bool,
    keep: bool,
    profile: bool,
    write: bool,
    fix: bool,
    markdown: bool,
    version: bool,
    verbose: u8,
    build_profile: String,
    profile_set: bool,
    opt: Option<u8>,
    native: bool,
    rev: Option<String>,
    tag: Option<String>,
    vcs: Option<String>,
    external: bool,
    init_name: Option<String>,
    init_version: Option<String>,
    init_type: Option<String>,
    init_license: Option<String>,
    init_authors: Vec<String>,
    init_entry: Option<String>,
    ocelot: Option<String>,
    ocelot_min: Option<String>,
    project: Option<Project>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            cmd: Cmd::Jit,
            file: None,
            explain: None,
            output: None,
            cc: std::env::var("CC").unwrap_or_else(|_| "cc".into()),
            cc_set: false,
            target: Target::host(),
            src_target: false,
            libs: Vec::new(),
            threads: None,
            deterministic: false,
            gc_verify: false,
            diag: "pretty".into(),
            ascii: false,
            color: "auto".into(),
            errtrace: false,
            werror: false,
            keep: false,
            profile: false,
            write: false,
            fix: false,
            markdown: false,
            version: false,
            verbose: 0,
            build_profile: "release".into(),
            profile_set: false,
            opt: None,
            native: false,
            rev: None,
            tag: None,
            vcs: None,
            external: false,
            init_name: None,
            init_version: None,
            init_type: None,
            init_license: None,
            init_authors: Vec::new(),
            init_entry: None,
            ocelot: None,
            ocelot_min: None,
            project: None,
        }
    }
}

pub fn main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match execute(&args) {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("ocelot: {}", msg);
            2
        }
    }
}

fn execute(args: &[String]) -> Result<i32, String> {
    if args.is_empty() {
        usage();
        return Ok(0);
    }
    let mut opts = Options::default();
    let mut start = 0;
    match args[0].as_str() {
        "jit" => {
            opts.cmd = Cmd::Jit;
            start = 1;
        }
        "run" => {
            opts.cmd = Cmd::Run;
            start = 1;
        }
        "build" => {
            opts.cmd = Cmd::Build;
            start = 1;
        }
        "test" => {
            opts.cmd = Cmd::Test;
            start = 1;
        }
        "prof" => {
            opts.cmd = Cmd::Prof;
            opts.profile = true;
            start = 1;
        }
        "emit-c" => {
            opts.cmd = Cmd::EmitC;
            start = 1;
        }
        "emit-ir" => {
            opts.cmd = Cmd::EmitIr;
            start = 1;
        }
        "ast" => {
            opts.cmd = Cmd::Ast;
            start = 1;
        }
        "explain" => {
            opts.cmd = Cmd::Explain;
            start = 1;
        }
        "fmt" => {
            opts.cmd = Cmd::Fmt;
            start = 1;
        }
        "lint" => {
            opts.cmd = Cmd::Lint;
            start = 1;
        }
        "doc" => {
            opts.cmd = Cmd::Doc;
            start = 1;
        }
        "ref" => {
            opts.cmd = Cmd::Ref;
            start = 1;
        }
        "lsp" => {
            opts.cmd = Cmd::Lsp;
            start = 1;
        }
        "doctor" => {
            opts.cmd = Cmd::Doctor;
            start = 1;
        }
        "init" => {
            opts.cmd = Cmd::Init;
            start = 1;
        }
        "add" => {
            opts.cmd = Cmd::Add;
            start = 1;
            if args.get(1).map(String::as_str) == Some("ext") {
                opts.external = true;
                start = 2;
            }
        }
        "remove" => {
            opts.cmd = Cmd::Remove;
            start = 1;
        }
        "restore" => {
            opts.cmd = Cmd::Restore;
            start = 1;
        }
        "upgrade" => {
            opts.cmd = Cmd::Upgrade;
            start = 1;
        }
        "-h" | "-help" | "help" => {
            usage();
            return Ok(0);
        }
        _ => {}
    }
    let mut i = start;
    while i < args.len() {
        let arg = &args[i];
        if arg == "-" && opts.cmd == Cmd::Fmt {
            if opts.file.is_some() {
                return Err("unexpected argument `-`".into());
            }
            opts.file = Some(PathBuf::from("-"));
        } else if arg.starts_with('-') {
            match arg.as_str() {
                "-o" => {
                    i += 1;
                    opts.output = Some(PathBuf::from(value(args, i, "-o")?));
                }
                "-cc" => {
                    i += 1;
                    opts.cc = value(args, i, "-cc")?;
                    opts.cc_set = true;
                }
                "-l" => {
                    i += 1;
                    opts.libs.push(value(args, i, "-l")?);
                }
                "-target" => {
                    i += 1;
                    opts.target = Target::parse(&value(args, i, "-target")?);
                }
                "-src-target" => {
                    i += 1;
                    opts.target = Target::parse(&value(args, i, "-src-target")?);
                    opts.src_target = true;
                }
                "-threads" => {
                    i += 1;
                    opts.threads = Some(value(args, i, "-threads")?);
                }
                "-diag" => {
                    i += 1;
                    opts.diag = value(args, i, "-diag")?;
                }
                "-color" => {
                    i += 1;
                    opts.color = value(args, i, "-color")?;
                }
                "-deterministic" => opts.deterministic = true,
                "-gc-verify" => opts.gc_verify = true,
                "-prof" => opts.profile = true,
                "-ascii" => opts.ascii = true,
                "-errtrace" => opts.errtrace = true,
                "-werror" => opts.werror = true,
                "-keep" => opts.keep = true,
                "-w" => opts.write = true,
                "-fix" => opts.fix = true,
                "-md" => opts.markdown = true,
                "-profile" => {
                    i += 1;
                    opts.build_profile = value(args, i, "-profile")?;
                    opts.profile_set = true;
                }
                "-opt" => {
                    opts.opt = Some(2);
                    if let Some(next) = args.get(i + 1) {
                        if next.len() == 1 && next.as_bytes()[0].is_ascii_digit() {
                            i += 1;
                            let level: u8 = next
                                .parse()
                                .map_err(|_| "invalid optimization level".to_string())?;
                            if level > 3 {
                                return Err("`-opt` level must be between 0 and 3".to_string());
                            }
                            opts.opt = Some(level);
                        }
                    }
                }
                "-native" => opts.native = true,
                "-rev" => {
                    i += 1;
                    opts.rev = Some(value(args, i, "-rev")?);
                }
                "-tag" => {
                    i += 1;
                    opts.tag = Some(value(args, i, "-tag")?);
                }
                "-vcs" => {
                    i += 1;
                    opts.vcs = Some(value(args, i, "-vcs")?);
                }
                "-name" => {
                    i += 1;
                    opts.init_name = Some(value(args, i, "-name")?);
                }
                "-version" if opts.cmd == Cmd::Init => {
                    i += 1;
                    opts.init_version = Some(value(args, i, "-version")?);
                }
                "-type" => {
                    i += 1;
                    opts.init_type = Some(value(args, i, "-type")?);
                }
                "-license" => {
                    i += 1;
                    opts.init_license = Some(value(args, i, "-license")?);
                }
                "-author" => {
                    i += 1;
                    opts.init_authors.push(value(args, i, "-author")?);
                }
                "-entry" => {
                    i += 1;
                    opts.init_entry = Some(value(args, i, "-entry")?);
                }
                "-ocelot" => {
                    i += 1;
                    opts.ocelot = Some(value(args, i, "-ocelot")?);
                }
                "-ocelot-min" => {
                    i += 1;
                    opts.ocelot_min = Some(value(args, i, "-ocelot-min")?);
                }
                "-v" | "-version" => opts.version = true,
                "-vv" => opts.verbose = opts.verbose.max(1),
                "-vvv" => opts.verbose = opts.verbose.max(2),
                other => return Err(format!("unknown flag `{}`", other)),
            }
        } else if opts.cmd == Cmd::Explain && opts.explain.is_none() {
            opts.explain = Some(arg.clone());
        } else if opts.file.is_none() {
            opts.file = Some(PathBuf::from(arg));
        } else {
            return Err(format!("unexpected argument `{}`", arg));
        }
        i += 1;
    }
    if opts.version {
        crate::version::print();
        return Ok(0);
    }
    if opts.cmd == Cmd::Explain {
        let code = opts.explain.unwrap_or_default();
        println!("{}", explain(&code));
        return Ok(0);
    }
    if opts.cmd == Cmd::Doctor {
        if opts.file.is_some() {
            return Err("`doctor` does not take an input file".into());
        }
        return Ok(crate::doctor::run());
    }
    if opts.cmd == Cmd::Ref {
        if opts.file.is_some() {
            return Err("`ref` does not take an input file".into());
        }
        return reference_path();
    }
    if opts.cmd == Cmd::Lsp {
        if opts.file.is_some() {
            return Err("`lsp` does not take an input file".into());
        }
        return crate::lsp::run();
    }
    if !opts.profile_set {
        opts.build_profile = match opts.cmd {
            Cmd::Build | Cmd::Prof => "release",
            _ => "dev",
        }
        .into();
    }

    match opts.cmd {
        Cmd::Init => {
            let request = package::InitRequest {
                dir: opts.file.clone(),
                name: opts.init_name.clone(),
                version: opts.init_version.clone(),
                kind: opts.init_type.clone(),
                license: opts.init_license.clone(),
                authors: opts.init_authors.clone(),
                entry: opts.init_entry.clone(),
                ocelot: opts.ocelot.clone(),
                ocelot_min: opts.ocelot_min.clone(),
            };
            return package::init(&request);
        }
        Cmd::Add => {
            let url = opts
                .file
                .as_ref()
                .and_then(|path| path.to_str())
                .ok_or_else(|| "`add` needs a URL".to_string())?
                .to_string();
            let request = package::AddRequest {
                url,
                external: opts.external,
                rev: opts.rev.clone(),
                tag: opts.tag.clone(),
                vcs: opts.vcs.clone(),
            };
            return package::add(&request);
        }
        Cmd::Remove => {
            let name = positional_text(&opts, "remove")?;
            return package::remove(name);
        }
        Cmd::Upgrade => {
            let name = positional_text(&opts, "upgrade")?;
            return package::upgrade(name);
        }
        Cmd::Restore => {
            if opts.file.is_some() {
                return Err("`restore` does not take an input file".into());
            }
            return package::restore();
        }
        _ => {}
    }

    let needs_project = matches!(
        opts.cmd,
        Cmd::Jit | Cmd::Run | Cmd::Build | Cmd::Test | Cmd::Prof | Cmd::EmitC | Cmd::EmitIr
    );
    if needs_project {
        load_project(&mut opts)?;
    }

    if opts.cmd == Cmd::Lint {
        if let Some(path) = &opts.file {
            if path.file_name().and_then(|name| name.to_str()) == Some("ocelot.toml") {
                return lint_manifest_file(&opts, path);
            }
        } else {
            let cwd = std::env::current_dir()
                .map_err(|error| format!("cannot determine current directory: {}", error))?;
            if let Some(project) = Project::discover(&cwd)? {
                return lint_manifest_file(&opts, &project.root.join("ocelot.toml"));
            }
        }
    }

    if needs_project {
        if let Some(project) = &opts.project {
            if opts.file.is_none() {
                opts.file = project.entry_path();
                if opts.file.is_none() {
                    return Err(format!(
                        "no entry file found in {}; set `[package] entry` or create src/main.oc",
                        project.root.display()
                    ));
                }
            }
            if opts.cmd == Cmd::Build && !opts.src_target && opts.output.is_none() {
                let name = project.manifest.executable_name(&opts.target);
                opts.output = Some(
                    project
                        .root
                        .join("target")
                        .join(&opts.build_profile)
                        .join(package::target_dir_name(&opts.target))
                        .join(name),
                );
            }
        }
    }

    let file = match &opts.file {
        Some(f) => f.clone(),
        None => {
            usage();
            return Err("no input file".into());
        }
    };
    if opts.cmd == Cmd::Fmt {
        return format_path(&opts, &file);
    }
    if opts.cmd == Cmd::Ast {
        return ast_path(&opts, &file);
    }
    if opts.cmd == Cmd::Lint {
        return lint_path(&opts, &file);
    }
    if opts.cmd == Cmd::Doc {
        return doc_path(&opts, &file);
    }
    if opts.cmd == Cmd::Build && !opts.src_target && opts.output.is_none() {
        opts.output = Some(default_build_output(&file, &opts.target));
    }
    compile(&opts, &file)
}

fn default_build_output(file: &Path, target: &Target) -> PathBuf {
    let mut name = file
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("ocelot-out")
        .to_string();
    if target.os == "windows" && !name.ends_with(".exe") {
        name.push_str(".exe");
    }
    file.with_file_name(name)
}

fn positional_text<'a>(opts: &'a Options, command: &str) -> Result<&'a str, String> {
    opts.file
        .as_ref()
        .and_then(|path| path.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| format!("`{}` needs a dependency name", command))
}

fn load_project(opts: &mut Options) -> Result<(), String> {
    let cwd = std::env::current_dir()
        .map_err(|error| format!("cannot determine current directory: {}", error))?;
    let Some(project) = Project::discover(&cwd)? else {
        return Ok(());
    };
    if let Some(file) = &opts.file {
        let file = fs::canonicalize(file).unwrap_or_else(|_| absolute(file));
        let root = fs::canonicalize(&project.root).unwrap_or_else(|_| project.root.clone());
        if !file.starts_with(&root) {
            return Ok(());
        }
    }
    project.manifest.check_ocelot_version()?;
    package::ensure_project_dependencies(&project)?;
    let project = Project::discover(&cwd)?.unwrap_or(project);
    opts.project = Some(project);
    Ok(())
}

fn doc_path(opts: &Options, path: &Path) -> Result<i32, String> {
    let output = crate::doc::generate(path, opts.markdown)?;
    println!("wrote documentation to {}", output.display());
    Ok(0)
}

fn reference_path() -> Result<i32, String> {
    let cwd = std::env::current_dir()
        .map_err(|e| format!("cannot determine current directory: {}", e))?;
    let output = crate::reference::generate(&cwd)?;
    println!("Generated OLR.");
    match output.std_root {
        Some(path) => println!("Active Standard Library: {}", path.display()),
        None => println!("Active Standard Library: not found"),
    }
    Ok(0)
}

fn ast_path(opts: &Options, file: &Path) -> Result<i32, String> {
    let text =
        fs::read_to_string(file).map_err(|e| format!("cannot read {}: {}", file.display(), e))?;
    let mut sources = SourceMap::default();
    let mut diags = Diagnostics::default();
    let fid = sources.add(file, text.clone());
    let tokens = crate::lex::lex(fid, &text, &mut diags);
    let module = crate::parse::parse(tokens, &mut diags);
    let failed = diags.has_errors();
    print_diagnostics(opts, &diags, &sources);
    print!(
        "{}",
        crate::ast::display::dump(&module, &file.display().to_string(), color_enabled(opts))
    );
    Ok(if failed { 1 } else { 0 })
}

fn format_path(opts: &Options, path: &Path) -> Result<i32, String> {
    if path.is_dir() {
        if opts.output.is_some() {
            return Err("`-o` cannot be used when formatting a directory".into());
        }
        format_tree(path)
    } else {
        format_file(opts, path)
    }
}

fn format_tree(dir: &Path) -> Result<i32, String> {
    let mut files = Vec::new();
    collect_source_files(dir, &mut files)?;
    files.sort();
    let mut failed = false;
    for file in &files {
        match fs::read_to_string(file) {
            Ok(text) => {
                let formatted = crate::format::format_source(&text);
                if formatted != text {
                    if let Err(e) = fs::write(file, formatted) {
                        eprintln!("oce: cannot write {}: {}", file.display(), e);
                        failed = true;
                    }
                }
            }
            Err(e) => {
                eprintln!("oce: cannot read {}: {}", file.display(), e);
                failed = true;
            }
        }
    }
    Ok(if failed { 1 } else { 0 })
}

fn collect_source_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("cannot read {}: {}", dir.display(), e))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot read {}: {}", dir.display(), e))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
        if file_type.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == "lib" || name == "target" || name.starts_with('.') {
                continue;
            }
            collect_source_files(&path, files)?;
        } else if file_type.is_file() && path.extension().and_then(|s| s.to_str()) == Some("oc") {
            files.push(path);
        }
    }
    Ok(())
}

fn format_file(opts: &Options, file: &Path) -> Result<i32, String> {
    let from_stdin = file == Path::new("-");
    let text = if from_stdin {
        let mut text = String::new();
        std::io::stdin()
            .lock()
            .read_to_string(&mut text)
            .map_err(|e| format!("cannot read stdin: {}", e))?;
        text
    } else {
        fs::read_to_string(file).map_err(|e| format!("cannot read {}: {}", file.display(), e))?
    };
    let formatted = crate::format::format_source(&text);
    let to_stdout = opts
        .output
        .as_deref()
        .is_some_and(|output| output == Path::new("-"));
    if to_stdout {
        print!("{}", formatted);
    } else if let Some(output) = &opts.output {
        fs::write(output, formatted)
            .map_err(|e| format!("cannot write {}: {}", output.display(), e))?;
    } else if from_stdin {
        if opts.write {
            return Err(
                "`-w` cannot be used with stdin; formatted output is written to stdout".into(),
            );
        }
        print!("{}", formatted);
    } else if opts.write {
        fs::write(file, formatted)
            .map_err(|e| format!("cannot write {}: {}", file.display(), e))?;
    } else {
        print!("{}", formatted);
    }
    Ok(0)
}

fn lint_path(opts: &Options, path: &Path) -> Result<i32, String> {
    if path.is_dir() {
        let mut files = Vec::new();
        collect_source_files(path, &mut files)?;
        files.sort();
        let mut code = 0;
        for file in &files {
            code = code.max(lint_file(opts, file)?);
        }
        let manifest = path.join("ocelot.toml");
        if manifest.is_file() {
            code = code.max(lint_manifest_file(opts, &manifest)?);
        }
        Ok(code)
    } else if path.file_name().and_then(|name| name.to_str()) == Some("ocelot.toml") {
        lint_manifest_file(opts, path)
    } else {
        lint_file(opts, path)
    }
}

fn lint_manifest_file(_opts: &Options, file: &Path) -> Result<i32, String> {
    let text =
        fs::read_to_string(file).map_err(|e| format!("cannot read {}: {}", file.display(), e))?;
    let findings = crate::manifest::lint_manifest(&text);
    let mut failed = false;
    for finding in &findings {
        failed |= matches!(finding.code, "L010" | "L016");
        let finding = crate::lint::Finding {
            code: finding.code,
            message: finding.message.clone(),
            line: finding.line,
            column: finding.column,
        };
        print_lint_json(file, &finding, false);
    }
    Ok(if failed { 1 } else { 0 })
}

fn lint_file(opts: &Options, file: &Path) -> Result<i32, String> {
    let text =
        fs::read_to_string(file).map_err(|e| format!("cannot read {}: {}", file.display(), e))?;
    let mut sources = SourceMap::default();
    let fid = sources.add(file, text.clone());
    if opts.fix {
        match crate::lint::fix(fid, &text) {
            Ok((fixed, findings)) => {
                if fixed != text {
                    fs::write(file, fixed)
                        .map_err(|e| format!("cannot write {}: {}", file.display(), e))?;
                }
                for finding in &findings {
                    print_lint_json(file, finding, true);
                }
                Ok(0)
            }
            Err(diags) => {
                print_diagnostics_stderr(opts, &diags, &sources);
                Ok(1)
            }
        }
    } else {
        match crate::lint::check(fid, &text) {
            Ok(findings) => {
                for finding in &findings {
                    print_lint_json(file, finding, false);
                }
                Ok(0)
            }
            Err(diags) => {
                print_diagnostics_stderr(opts, &diags, &sources);
                Ok(1)
            }
        }
    }
}

fn print_lint_json(file: &Path, finding: &crate::lint::Finding, fixed: bool) {
    let severity = if matches!(finding.code, "L010" | "L016") {
        "error"
    } else {
        "warning"
    };
    println!(
        "{{\"file\":\"{}\",\"line\":{},\"column\":{},\"severity\":\"{}\",\"code\":\"{}\",\"message\":\"{}\",\"fixed\":{}}}",
        escape_json(&file.display().to_string()),
        finding.line,
        finding.column,
        severity,
        finding.code,
        escape_json(&finding.message),
        fixed
    );
}

fn value(args: &[String], i: usize, flag: &str) -> Result<String, String> {
    args.get(i)
        .cloned()
        .ok_or_else(|| format!("`{}` needs a value", flag))
}

fn color_enabled(opts: &Options) -> bool {
    match opts.color.as_str() {
        "always" => true,
        "never" => false,
        _ => std::io::stdout().is_terminal(),
    }
}

fn vstage(opts: &Options, stage: &str, status: &str, detail: Option<String>) {
    if opts.verbose == 0 {
        return;
    }
    if opts.verbose >= 2 {
        let mut line = format!(
            "{{\"stage\":\"{}\",\"status\":\"{}\"",
            escape_json(stage),
            escape_json(status)
        );
        if let Some(detail) = detail {
            line.push_str(&format!(",\"detail\":\"{}\"", escape_json(&detail)));
        }
        line.push('}');
        eprintln!("{}", line);
    } else {
        match detail {
            Some(detail) => eprintln!("[ocelot] {:<10} {} ({})", stage, status, detail),
            None => eprintln!("[ocelot] {:<10} {}", stage, status),
        }
    }
}

fn compile(opts: &Options, file: &Path) -> Result<i32, String> {
    let mut sources = SourceMap::default();
    let mut diags = Diagnostics::default();
    let target = opts.target.clone();
    let build_env = opts
        .project
        .as_ref()
        .map(|project| BuildEnv::new(&project.manifest, &project.root, &target));
    let dep_roots = opts
        .project
        .as_ref()
        .map(Project::dep_roots)
        .unwrap_or_default();
    vstage(opts, "load", "begin", Some(file.display().to_string()));
    let start = Instant::now();
    let ast = crate::loader::load(file, &mut sources, &mut diags, target.clone(), &dep_roots);
    vstage(
        opts,
        "load",
        "end",
        Some(format!(
            "{} file(s), {} ms",
            sources.files.len(),
            start.elapsed().as_millis()
        )),
    );
    let module = sanitize(
        file.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("program"),
    );
    vstage(opts, "check", "begin", None);
    let start = Instant::now();
    let mut program = match ast {
        Some(ast) => check(
            ast,
            &module,
            target,
            &mut diags,
            Some(&sources),
            opts.cmd == Cmd::Test,
            color_enabled(opts),
            build_env,
        ),
        None => crate::sem::program::Program {
            module: module.clone(),
            ..Default::default()
        },
    };
    vstage(
        opts,
        "check",
        "end",
        Some(format!(
            "{} diagnostic(s), {} ms",
            diags.items.len(),
            start.elapsed().as_millis()
        )),
    );

    if !diags.items.is_empty() {
        print_diagnostics(opts, &diags, &sources);
    }
    let has_warnings = diags
        .items
        .iter()
        .any(|d| d.severity == crate::diag::Severity::Warning);
    if diags.has_errors() || (opts.werror && has_warnings) {
        return Ok(1);
    }

    vstage(opts, "lower", "begin", None);
    let start = Instant::now();
    let ir = lower_program(&mut program);
    vstage(
        opts,
        "lower",
        "end",
        Some(format!(
            "{} function(s), {} ms",
            ir.funcs.len(),
            start.elapsed().as_millis()
        )),
    );
    let settings = crate::manifest::resolve_build_settings(
        opts.project.as_ref().map(|project| &project.manifest),
        &opts.build_profile,
        opts.cc_set.then_some(opts.cc.as_str()),
        opts.opt,
        opts.native,
        opts.profile_set,
    )?;
    if opts.src_target && opts.cmd != Cmd::EmitIr {
        let source = emit_source_bundle(opts, &program, &ir, &sources);
        write_source_output(opts, &source)?;
        return Ok(0);
    }
    match opts.cmd {
        Cmd::EmitIr => {
            print!("{}", dump(&ir));
            Ok(0)
        }
        Cmd::EmitC => {
            let source = emit_c(&program, &ir, opts.profile, &sources);
            write_source_output(opts, &source)?;
            Ok(0)
        }
        Cmd::Jit => build(opts, &program, &ir, true, &sources, &settings),
        Cmd::Run => build(opts, &program, &ir, true, &sources, &settings),
        Cmd::Build => build(opts, &program, &ir, false, &sources, &settings),
        Cmd::Test => {
            let code = build(opts, &program, &ir, true, &sources, &settings)?;
            test_note(color_enabled(opts), code == 0);
            Ok(code)
        }
        Cmd::Prof => build(opts, &program, &ir, true, &sources, &settings),
        Cmd::Ast
        | Cmd::Explain
        | Cmd::Fmt
        | Cmd::Lint
        | Cmd::Doc
        | Cmd::Ref
        | Cmd::Lsp
        | Cmd::Doctor
        | Cmd::Init
        | Cmd::Add
        | Cmd::Remove
        | Cmd::Restore
        | Cmd::Upgrade => Ok(0),
    }
}

fn default_threads(os: &str) -> String {
    if os == "linux" {
        "linux".into()
    } else if os == "darwin" || os == "macos" {
        "darwin".into()
    } else {
        "none".into()
    }
}

fn is_darwin_os(os: &str) -> bool {
    os == "darwin" || os == "macos"
}

fn pal_source(opts: &Options, threads: &str) -> &'static str {
    if threads == "linux" && opts.target.os == "linux" {
        OCPAL_LINUX_C
    } else if threads == "darwin" && is_darwin_os(&opts.target.os) {
        OCPAL_DARWIN_C
    } else {
        OCPAL_NONE_C
    }
}

fn pal_file_name(opts: &Options, threads: &str) -> &'static str {
    if threads == "linux" && opts.target.os == "linux" {
        "ocpal_linux.c"
    } else if threads == "darwin" && is_darwin_os(&opts.target.os) {
        "ocpal_darwin.c"
    } else {
        "ocpal_none.c"
    }
}

fn build(
    opts: &Options,
    program: &crate::sem::program::Program,
    ir: &crate::ir::types::IrModule,
    run: bool,
    sources: &SourceMap,
    settings: &BuildSettings,
) -> Result<i32, String> {
    let dir = temp_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {}", dir.display(), e))?;
    let work_dir = opts
        .project
        .as_ref()
        .map(|project| project.root.clone())
        .unwrap_or_else(|| dir.clone());
    vstage(opts, "emit", "begin", Some(dir.display().to_string()));
    let start = Instant::now();
    let program_c = emit_c(program, ir, opts.profile, sources);
    fs::write(dir.join("program.c"), &program_c)
        .map_err(|e| format!("cannot write program.c: {}", e))?;
    write_runtime(&dir)?;
    vstage(
        opts,
        "emit",
        "end",
        Some(format!(
            "{} bytes, {} ms",
            program_c.len(),
            start.elapsed().as_millis()
        )),
    );

    let jit_needs_threads = ir.funcs.iter().any(|f| {
        f.blocks.iter().any(|b| {
            b.insts
                .iter()
                .any(|i| matches!(i, crate::ir::types::Inst::Spawn { .. }))
        })
    });
    let threads = opts.threads.clone().unwrap_or_else(|| {
        if opts.cmd == Cmd::Jit {
            if jit_needs_threads {
                default_threads(&opts.target.os)
            } else {
                "none".into()
            }
        } else {
            default_threads(&opts.target.os)
        }
    });
    let pal_name = pal_file_name(opts, &threads);
    let pal_source = pal_source(opts, &threads);
    fs::write(dir.join(pal_name), pal_source).map_err(|e| e.to_string())?;
    let pal_file = pal_name;

    let (dep_cflags, dep_libs) = dependency_flags(program, &opts.target.os);
    let mut effective = settings.clone();
    for flag in dep_cflags {
        if !effective.cflags.contains(&flag) {
            effective.cflags.push(flag);
        }
    }
    let settings = &effective;

    let output = match &opts.output {
        Some(p) => absolute(p),
        None => dir.join(if opts.target.os == "windows" {
            "ocelot-out.exe"
        } else {
            "ocelot-out"
        }),
    };
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {}", parent.display(), error))?;
    }
    let external_args = match &opts.project {
        Some(project) => {
            package::external_link_args(project, &opts.build_profile, &opts.target, settings)?
        }
        None => Vec::new(),
    };

    if opts.cmd == Cmd::Jit && threads == "none" {
        if let Some(tcc) = find_tcc() {
            vstage(opts, "tcc", "begin", Some(tcc.clone()));
            let start = Instant::now();
            match jit_compile(
                &tcc,
                &dir,
                pal_file,
                &output,
                opts,
                program,
                settings,
                &external_args,
                &dep_libs,
                &work_dir,
            ) {
                Ok(true) => {
                    vstage(
                        opts,
                        "tcc",
                        "end",
                        Some(format!("{} ms", start.elapsed().as_millis())),
                    );
                    let code = if run { run_stage(opts, &output)? } else { 0 };
                    cleanup(opts, &dir);
                    return Ok(code);
                }
                Ok(false) => {
                    vstage(opts, "tcc", "fallback", None);
                    let _ = fs::remove_file(dir.join("stdatomic.h"));
                    eprintln!(
                        "ocelot: tcc compilation failed; falling back to {}",
                        settings.cc
                    );
                }
                Err(e) => {
                    vstage(opts, "tcc", "failed", Some(e.clone()));
                    let _ = fs::remove_file(dir.join("stdatomic.h"));
                    eprintln!(
                        "ocelot: tcc failed ({}); falling back to {}",
                        e, settings.cc
                    );
                }
            }
        }
    }

    let needs_http = uses_http(program);
    let needs_tls = uses_tls(program);
    let needs_term = uses_term(program);
    let objects = runtime_objects(
        opts, settings, &threads, pal_file, &dir, needs_http, needs_tls, needs_term, &work_dir,
    )?;
    let mut cmd = Proc::new(&settings.cc);
    cmd.current_dir(&work_dir)
        .arg("-std=c11")
        .arg("-fno-strict-aliasing")
        .arg("-o")
        .arg(&output)
        .arg(dir.join("program.c"));
    for flag in &settings.cflags {
        cmd.arg(flag);
    }
    cmd.arg("-w");
    for object in &objects {
        cmd.arg(object);
    }
    if opts.gc_verify {
        cmd.arg("-DOC_GC_VERIFY=1");
    }
    if opts.deterministic {
        cmd.arg("-DOC_DETERMINISTIC=1");
    }
    if opts.target.os == "linux" {
        cmd.arg("-lpthread");
    }
    if opts.target.os == "windows" {
        cmd.arg("-lws2_32");
    }
    cmd.arg("-lm");
    for arg in &external_args {
        cmd.arg(arg);
    }
    for flag in &settings.ldflags {
        cmd.arg(flag);
    }
    for lib in &dep_libs {
        cmd.arg(lib);
    }
    for lib in user_libs(opts) {
        cmd.arg(lib);
    }
    vstage(opts, "cc", "begin", Some(settings.cc.clone()));
    let start = Instant::now();
    let status = cmd
        .status()
        .map_err(|e| format!("failed to run C compiler `{}`: {}", settings.cc, e))?;
    vstage(
        opts,
        "cc",
        "end",
        Some(format!("{} ms", start.elapsed().as_millis())),
    );
    if !status.success() {
        eprintln!(
            "ocelot: C compilation failed; generated sources kept in {}",
            dir.display()
        );
        return Ok(1);
    }

    let code = if run { run_stage(opts, &output)? } else { 0 };
    cleanup(opts, &dir);
    Ok(code)
}

fn jit_compile(
    tcc: &str,
    dir: &Path,
    pal_file: &str,
    output: &Path,
    opts: &Options,
    program: &crate::sem::program::Program,
    settings: &BuildSettings,
    external_args: &[String],
    dep_libs: &[String],
    work_dir: &Path,
) -> Result<bool, String> {
    fs::write(dir.join("stdatomic.h"), TCC_STDATOMIC_H).map_err(|e| e.to_string())?;
    let mut cmd = Proc::new(tcc);
    cmd.current_dir(work_dir)
        .arg("-std=c11")
        .arg("-I")
        .arg(dir)
        .arg("-include")
        .arg(dir.join("stdatomic.h"))
        .arg("-o")
        .arg(output)
        .arg(dir.join("program.c"))
        .arg(dir.join("ocrt.c"))
        .arg(dir.join(pal_file))
        .arg(dir.join("ocnet.c"))
        .arg(dir.join("ocos.c"))
        .arg(dir.join("ocenc.c"));
    for flag in &settings.cflags {
        cmd.arg(flag);
    }
    cmd.arg("-w");
    if uses_http(program) {
        cmd.arg(dir.join("ochttp.c"));
    }
    if uses_term(program) {
        cmd.arg(dir.join("octerm.c"));
    }
    if uses_tls(program) {
        cmd.arg(dir.join("octls.c"));
    }
    cmd.arg("-lm");
    if opts.target.os == "linux" {
        cmd.arg("-lpthread");
    }
    if opts.target.os == "windows" {
        cmd.arg("-lws2_32");
    }
    if opts.gc_verify {
        cmd.arg("-DOC_GC_VERIFY=1");
    }
    if opts.deterministic {
        cmd.arg("-DOC_DETERMINISTIC=1");
    }
    for arg in external_args {
        cmd.arg(arg);
    }
    for flag in &settings.ldflags {
        cmd.arg(flag);
    }
    for lib in dep_libs {
        cmd.arg(lib);
    }
    for lib in user_libs(opts) {
        cmd.arg(lib);
    }
    let status = cmd
        .status()
        .map_err(|e| format!("failed to run `{}`: {}", tcc, e))?;
    Ok(status.success())
}

fn run_program(output: &Path) -> Result<i32, String> {
    let status = Proc::new(output)
        .status()
        .map_err(|e| format!("failed to run {}: {}", output.display(), e))?;
    Ok(status.code().unwrap_or(1))
}

fn run_stage(opts: &Options, output: &Path) -> Result<i32, String> {
    vstage(opts, "run", "begin", Some(output.display().to_string()));
    let start = Instant::now();
    let code = run_program(output)?;
    vstage(
        opts,
        "run",
        "end",
        Some(format!("exit {}, {} ms", code, start.elapsed().as_millis())),
    );
    Ok(code)
}

fn test_note(color: bool, passed: bool) {
    let text = if passed {
        "all tests passed"
    } else {
        "some tests failed"
    };
    if color {
        println!("\x1b[36m[NOTE]\x1b[0m {}", text);
    } else {
        println!("[NOTE] {}", text);
    }
}

fn cleanup(opts: &Options, dir: &Path) {
    if opts.keep {
        eprintln!("ocelot: kept build directory {}", dir.display());
    } else {
        let _ = fs::remove_dir_all(dir);
    }
}

const SOURCE_PRELUDE: &str = "#if defined(_WIN32)\n#define _CRT_RAND_S\n#endif\n#if !defined(_WIN32)\n#ifndef _POSIX_C_SOURCE\n#define _POSIX_C_SOURCE 200809L\n#endif\n#ifndef _DEFAULT_SOURCE\n#define _DEFAULT_SOURCE 1\n#endif\n#if defined(__linux__)\n#ifndef _GNU_SOURCE\n#define _GNU_SOURCE 1\n#endif\n#endif\n#if defined(__APPLE__)\n#ifndef _DARWIN_C_SOURCE\n#define _DARWIN_C_SOURCE 1\n#endif\n#endif\n#endif\n#include <stdio.h>\n#include <stdlib.h>\n#if defined(_WIN32) && defined(_MSC_VER)\n#include <io.h>\n#define isatty _isatty\n#else\n#include <unistd.h>\n#endif\n";

const BUNDLE_LIBC_EXTERNS: &[&str] = &[
    "snprintf",
    "strtod",
    "strtof",
    "strtold",
    "getchar",
    "putchar",
    "isatty",
];

fn strip_local_includes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if matches!(
            trimmed,
            "#include \"ocrt.h\"" | "#include \"ocpal.h\"" | "#include \"oc_atomic.h\""
        ) {
            continue;
        }
        out.push_str(line);
    }
    out
}

fn is_bundle_libc_extern(trimmed: &str) -> bool {
    if !trimmed.starts_with("extern ") {
        return false;
    }
    BUNDLE_LIBC_EXTERNS
        .iter()
        .any(|name| trimmed.contains(&format!(" {}(", name)))
}

fn strip_bundle_program(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        let local_include = matches!(
            trimmed,
            "#include \"ocrt.h\"" | "#include \"ocpal.h\"" | "#include \"oc_atomic.h\""
        );
        if local_include || is_bundle_libc_extern(trimmed) {
            continue;
        }
        out.push_str(line);
    }
    out
}

fn emit_source_bundle(
    opts: &Options,
    program: &crate::sem::program::Program,
    ir: &crate::ir::types::IrModule,
    sources: &SourceMap,
) -> String {
    let program_c = emit_c(program, ir, opts.profile, sources);
    let mut out = String::new();
    out.push_str(SOURCE_PRELUDE);
    if opts.gc_verify {
        out.push_str("#define OC_GC_VERIFY 1\n");
    }
    if opts.deterministic {
        out.push_str("#define OC_DETERMINISTIC 1\n");
    }
    for header in [OC_ATOMIC_H, OCPAL_H, OCRT_H] {
        out.push_str(&strip_local_includes(header));
        out.push('\n');
    }
    out.push_str(&strip_bundle_program(&program_c));
    out.push('\n');

    let threads = opts
        .threads
        .clone()
        .unwrap_or_else(|| default_threads(&opts.target.os));
    let pal = pal_source(opts, &threads);
    let mut runtime = vec![OCRT_C, pal, OCNET_C, OCOS_C, OCENC_C];
    if uses_http(program) {
        runtime.push(OCHTTP_C);
    }
    if uses_tls(program) {
        runtime.push(OCTLS_C);
    }
    if uses_term(program) {
        runtime.push(OCTERM_C);
    }
    for source in runtime {
        out.push_str(&strip_local_includes(source));
        out.push('\n');
    }
    out
}

fn write_source_output(opts: &Options, source: &str) -> Result<(), String> {
    let Some(path) = &opts.output else {
        print!("{}", source);
        return Ok(());
    };
    if path == Path::new("-") {
        print!("{}", source);
        return Ok(());
    }
    let output = absolute(path);
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {}", parent.display(), error))?;
    }
    fs::write(&output, source)
        .map_err(|error| format!("cannot write {}: {}", output.display(), error))
}

fn write_runtime(dir: &Path) -> Result<(), String> {
    fs::write(dir.join("ocrt.h"), OCRT_H).map_err(|e| e.to_string())?;
    fs::write(dir.join("ocrt.c"), OCRT_C).map_err(|e| e.to_string())?;
    fs::write(dir.join("ocpal.h"), OCPAL_H).map_err(|e| e.to_string())?;
    fs::write(dir.join("oc_atomic.h"), OC_ATOMIC_H).map_err(|e| e.to_string())?;
    fs::write(dir.join("ocnet.c"), OCNET_C).map_err(|e| e.to_string())?;
    fs::write(dir.join("ocos.c"), OCOS_C).map_err(|e| e.to_string())?;
    fs::write(dir.join("ochttp.c"), OCHTTP_C).map_err(|e| e.to_string())?;
    fs::write(dir.join("ocenc.c"), OCENC_C).map_err(|e| e.to_string())?;
    fs::write(dir.join("octerm.c"), OCTERM_C).map_err(|e| e.to_string())?;
    fs::write(dir.join("octls.c"), OCTLS_C).map_err(|e| e.to_string())?;
    Ok(())
}

fn find_tcc() -> Option<String> {
    let candidate = std::env::var("TCC").unwrap_or_else(|_| "tcc".into());
    let status = Proc::new(&candidate)
        .arg("-v")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;
    status.success().then_some(candidate)
}

fn runtime_objects(
    opts: &Options,
    settings: &BuildSettings,
    threads: &str,
    pal_file: &str,
    src_dir: &Path,
    needs_http: bool,
    needs_tls: bool,
    needs_term: bool,
    work_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    let key = runtime_cache_key(
        opts, settings, threads, pal_file, needs_http, needs_tls, needs_term,
    );
    let cache = cache_root().join(format!("runtime-{:016x}", key));
    fs::create_dir_all(&cache).map_err(|e| format!("cannot create {}: {}", cache.display(), e))?;
    let mut sources = vec![
        ("ocrt.c", "ocrt.o"),
        (pal_file, "ocpal.o"),
        ("ocnet.c", "ocnet.o"),
        ("ocos.c", "ocos.o"),
        ("ocenc.c", "ocenc.o"),
    ];
    if needs_http {
        sources.push(("ochttp.c", "ochttp.o"));
    }
    if needs_tls {
        sources.push(("octls.c", "octls.o"));
    }
    if needs_term {
        sources.push(("octerm.c", "octerm.o"));
    }
    let mut objects = Vec::new();
    for (src, name) in sources {
        let object = cache.join(name);
        if !object.exists() {
            let tmp = cache.join(format!(".{}.{}.tmp", name, std::process::id()));
            let mut cmd = Proc::new(&settings.cc);
            cmd.current_dir(work_dir)
                .arg("-std=c11")
                .arg("-fno-strict-aliasing")
                .arg("-I")
                .arg(src_dir)
                .arg("-c")
                .arg(src_dir.join(src))
                .arg("-o")
                .arg(&tmp);
            for flag in &settings.cflags {
                cmd.arg(flag);
            }
            cmd.arg("-w");
            if opts.gc_verify {
                cmd.arg("-DOC_GC_VERIFY=1");
            }
            if opts.deterministic {
                cmd.arg("-DOC_DETERMINISTIC=1");
            }
            let status = cmd
                .status()
                .map_err(|e| format!("failed to run C compiler `{}`: {}", settings.cc, e))?;
            if !status.success() {
                let _ = fs::remove_file(&tmp);
                return Err("runtime compilation failed".into());
            }
            fs::rename(&tmp, &object).map_err(|e| e.to_string())?;
        }
        objects.push(object);
    }
    Ok(objects)
}

fn runtime_cache_key(
    opts: &Options,
    settings: &BuildSettings,
    threads: &str,
    pal_file: &str,
    needs_http: bool,
    needs_tls: bool,
    needs_term: bool,
) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for part in [
        OCRT_H,
        OCRT_C,
        OCPAL_H,
        OC_ATOMIC_H,
        OCNET_C,
        OCOS_C,
        OCENC_C,
        if needs_http { OCHTTP_C } else { "" },
        if needs_tls { OCTLS_C } else { "" },
        if needs_term { OCTERM_C } else { "" },
        if pal_file == "ocpal_linux.c" {
            OCPAL_LINUX_C
        } else if pal_file == "ocpal_darwin.c" {
            OCPAL_DARWIN_C
        } else {
            OCPAL_NONE_C
        },
        &settings.cc,
        threads,
    ] {
        hash = fnv1a(hash, part.as_bytes());
        hash = fnv1a(hash, &[0]);
    }
    for flag in &settings.cflags {
        hash = fnv1a(hash, flag.as_bytes());
        hash = fnv1a(hash, &[0]);
    }
    if let Some(project) = &opts.project {
        hash = fnv1a(hash, project.root.to_string_lossy().as_bytes());
        hash = fnv1a(hash, &[0]);
    }
    hash = fnv1a(
        hash,
        &[
            opts.gc_verify as u8,
            opts.deterministic as u8,
            needs_http as u8,
            needs_tls as u8,
            needs_term as u8,
        ],
    );
    hash
}

fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn user_libs(opts: &Options) -> Vec<String> {
    let mut out = Vec::new();
    for lib in &opts.libs {
        let name = lib.strip_prefix("-l").unwrap_or(lib);
        if name.is_empty() {
            continue;
        }
        let flag = format!("-l{}", name);
        if !out.contains(&flag) {
            out.push(flag);
        }
    }
    out
}

fn uses_http(program: &crate::sem::program::Program) -> bool {
    program
        .externs
        .iter()
        .any(|ext| ext.symbol.starts_with("oc_http_"))
}

fn uses_tls(program: &crate::sem::program::Program) -> bool {
    program
        .externs
        .iter()
        .any(|ext| ext.symbol.starts_with("oc_tls_"))
}

fn uses_term(program: &crate::sem::program::Program) -> bool {
    program
        .externs
        .iter()
        .any(|ext| ext.symbol.starts_with("oc_term_"))
}

fn extern_libs(program: &crate::sem::program::Program) -> Vec<String> {
    let mut libs = Vec::new();
    for ext in &program.externs {
        let Some(library) = &ext.library else {
            continue;
        };
        let name = library.strip_prefix("lib").unwrap_or(library);
        if name.is_empty() || name == "c" || name == "m" || name == "libc" {
            continue;
        }
        let flag = format!("-l{}", name);
        if !libs.contains(&flag) {
            libs.push(flag);
        }
    }
    libs
}

fn pkg_config_flags(package: &str, mode: &str) -> Vec<String> {
    let output = match std::process::Command::new("pkg-config")
        .arg(mode)
        .arg(package)
        .output()
    {
        Ok(output) if output.status.success() => output,
        _ => return Vec::new(),
    };
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .map(String::from)
        .collect()
}

fn dependency_flags(
    program: &crate::sem::program::Program,
    target_os: &str,
) -> (Vec<String>, Vec<String>) {
    let mut cflags = Vec::new();
    let mut libs = extern_libs(program);
    let host = crate::sem::types::Target::host().os;
    let can_pkg = target_os == host || (target_os == "macos" && host == "darwin");
    if uses_http(program) {
        let mut added = false;
        if can_pkg && is_darwin_os(target_os) && is_darwin_os(&host) {
            if let Ok(output) = std::process::Command::new("xcrun")
                .args(["--show-sdk-path"])
                .output()
            {
                if output.status.success() {
                    let sdk = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    if !sdk.is_empty()
                        && std::path::Path::new(&sdk)
                            .join("usr/lib/libcurl.tbd")
                            .is_file()
                    {
                        let flag = format!("-L{}/usr/lib", sdk);
                        if !libs.contains(&flag) {
                            libs.push(flag);
                        }
                        if !libs.iter().any(|flag| flag == "-lcurl") {
                            libs.push("-lcurl".into());
                        }
                        added = true;
                    }
                }
            }
        }
        if !added && can_pkg {
            let pkg_cflags = pkg_config_flags("libcurl", "--cflags");
            let pkg_libs = pkg_config_flags("libcurl", "--libs");
            if !pkg_libs.is_empty() {
                for flag in pkg_cflags {
                    if !cflags.contains(&flag) {
                        cflags.push(flag);
                    }
                }
                for flag in pkg_libs {
                    if !libs.contains(&flag) {
                        libs.push(flag);
                    }
                }
                added = true;
            }
        }
        if !added && !libs.iter().any(|flag| flag == "-lcurl") {
            libs.push("-lcurl".into());
        }
    }
    if uses_tls(program) {
        let mut added = false;
        if can_pkg {
            let pkg_cflags = pkg_config_flags("openssl", "--cflags");
            let pkg_libs = pkg_config_flags("openssl", "--libs");
            if !pkg_libs.is_empty() {
                for flag in pkg_cflags {
                    if !cflags.contains(&flag) {
                        cflags.push(flag);
                    }
                }
                for flag in pkg_libs {
                    if !libs.contains(&flag) {
                        libs.push(flag);
                    }
                }
                added = true;
            }
        }
        if !added {
            if !libs.iter().any(|flag| flag == "-lssl") {
                libs.push("-lssl".into());
            }
            if !libs.iter().any(|flag| flag == "-lcrypto") {
                libs.push("-lcrypto".into());
            }
        }
    }
    (cflags, libs)
}

fn temp_dir() -> PathBuf {
    let base = PathBuf::from("/tmp/ocelot");
    if base.exists() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        base.join(format!("ocelot-{}-{}", std::process::id(), nanos))
    } else {
        std::env::temp_dir().join(format!("ocelot-{}", std::process::id()))
    }
}

pub(crate) fn cache_root() -> PathBuf {
    let base = PathBuf::from("/tmp/ocelot");
    if base.exists() {
        base.join("ocelot-cache")
    } else {
        std::env::temp_dir().join("ocelot-cache")
    }
}

fn absolute(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|c| c.join(p))
            .unwrap_or_else(|_| p.to_path_buf())
    }
}

fn sanitize(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push_str("program");
    }
    out
}

fn print_diagnostics(opts: &Options, diags: &Diagnostics, sources: &SourceMap) {
    print_diagnostics_impl(opts, diags, sources, false);
}

fn print_diagnostics_stderr(opts: &Options, diags: &Diagnostics, sources: &SourceMap) {
    print_diagnostics_impl(opts, diags, sources, true);
}

fn print_diagnostics_impl(opts: &Options, diags: &Diagnostics, sources: &SourceMap, stderr: bool) {
    if diags.items.is_empty() {
        return;
    }
    match opts.diag.as_str() {
        "short" => {
            for diag in &diags.items {
                print_short(diag, sources);
            }
        }
        "json" => {
            for diag in &diags.items {
                let line = format!(
                    "{{\"code\":\"{}\",\"message\":\"{}\"}}",
                    diag.code,
                    escape_json(&diag.message)
                );
                if stderr {
                    eprintln!("{}", line);
                } else {
                    println!("{}", line);
                }
            }
        }
        _ => {
            let text = diags.render_all(sources, opts.ascii, color_enabled(opts));
            if stderr {
                eprint!("{}", text);
            } else {
                print!("{}", text);
            }
        }
    }
}

fn print_short(diag: &crate::diag::Diagnostic, sources: &SourceMap) {
    if let Some(span) = diag.primary {
        let file = sources.file(span.file);
        let (line, col) = file.line_col(span.start);
        eprintln!(
            "{}:{}:{}: {}[{}]: {}",
            file.path.display(),
            line,
            col,
            match diag.severity {
                crate::diag::Severity::Error => "error",
                crate::diag::Severity::Warning => "warning",
                crate::diag::Severity::Note => "note",
            },
            diag.code,
            diag.message
        );
    } else {
        eprintln!("error[{}]: {}", diag.code, diag.message);
    }
}

fn escape_json(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

fn explain(code: &str) -> String {
    match code {
        "E0412" => "E0412: par for body writes to shared state.\nA parallel loop may only write through the loop index, to a reduce variable, or through atomic/lock.".into(),
        "E0414" => "E0414: spawn is not allowed inside a par for body.\nMove the spawn outside the loop so the task graph stays bounded.".into(),
        "E0415" => "E0415: join is not allowed inside a par for body.\nA future must be joined once, outside the loop.".into(),
        "E0416" => "E0416: nested parallel constructs are not supported.\nA par for or par block cannot contain another parallel loop or block.".into(),
        "E0417" => "E0417: runtime or external call in a par for body.\nThe compiler cannot prove that the call is free of shared writes.".into(),
        "E0421" => "E0421: a pure function performs an effect.\nA pure fn may only call other pure functions and may not mutate shared state, use I/O, spawn, or join.".into(),
        "E0423" => "E0423: a future was joined more than once or used after join.\njoin() consumes the future; join each future exactly once.".into(),
        "E0424" => "E0424: with expects a lock value.".into(),
        "E0425" => "E0425: control flow cannot escape a with block.\nA with block holds its lock until the end of the block.".into(),
        "E0426" => "E0426: control flow cannot escape a defer block.\nDeferred statements run when the enclosing block exits, so they cannot return, break, or continue.".into(),
        "E0277" => "E0277: a type does not satisfy a trait bound required by a where clause.".into(),
        "E0308" => "E0308: type mismatch. The expected and found types are shown in the labels.".into(),
        "E0401" => "E0401: a module could not be read.\n`use some/module` loads `some/module.oc` relative to the importing file.".into(),
        "E0402" => "E0402: a qualified name did not resolve in another module.\nOnly exported items (`export fn`, `export type`, `export enum`, `export trait`) are visible outside their module.".into(),
        "E0403" => "E0403: a module was imported twice in one file. Remove the duplicate `use`.".into(),
        "E0404" => "E0404: module imports form a cycle. Break the cycle by moving shared items into a third module.".into(),
        "E0405" => "E0405: two different files were imported under the same module name.".into(),
        "E0901" => "E0901: compile-time evaluation failed.".into(),
        "E0904" => "E0904: an embedded file could not be resolved or read.\n`:embed(\"path\")` reads a file at compile time relative to the source file that contains the call.".into(),
        "E0905" => "E0905: build information is unavailable.\n`:build` reads the package version, target platform, VCS hash, and [computed.attribs] entries from ocelot.toml during compilation. Computed commands may not use redirection or `rm`.".into(),
        _ => format!("No long-form explanation is available for {}.", code),
    }
}

fn usage() {
    eprintln!(
        r#"usage: ocelot [command] [flags] [file.oc]

 commands:
     jit             compile quickly and run the ocelot program (default)
     run             compile and run the ocelot program
     build           build the program into an executable
     test            compile and run all `test` blocks
     prof            compile, run and profile every function
     emit-c          emit the generated code for the program
     emit-ir         emit the generated IR code for the program
     ast             show the parsed syntax tree of the program
     explain         explain a given error message
     fmt             format a source file, a directory in place, or stdin with `-`
     lint            report non-critical lint findings as JSON
     doc             write HTML documentation for a file or directory
     ref             write the Ocelot language reference to the current directory
     lsp             run the language server over stdin/stdout
     doctor          show detailed environment and toolchain information
     init [dir]      create ocelot.toml and a starter source file
     add <url>       add a dependency, or `add ext <url>` for a C/C++/Obj-C package
     remove <name>   remove a dependency by its base name
     restore         restore every dependency from its VCS
     upgrade <name>  re-resolve a dependency and update ocelot.lock

 package flags:
     -rev <rev>      pin a dependency to a revision, branch, or commit
     -tag <tag>      pin a dependency to a tag
     -vcs <name>     VCS for an add: git, hg, svn, or veins
     -profile name   build profile: dev or release (release for build, dev for run/jit/test)
     -opt [0-3]      optimization level; default 0, bare `-opt` means 2
     -native         add -march=native to the C compiler
     -name name      package name for `init`
     -version ver    package version for `init`
     -type kind      package type for `init`: binary or library
     -license spdx   package license for `init`
     -author text    package author for `init` (repeatable)
     -entry path     entry source file for `init`
     -ocelot ver     exact Ocelot version pin for `init`
     -ocelot-min ver minimum Ocelot version for `init`

 flags:
     -o  file        the output file; `-o -` writes to stdout
     -cc compiler    the compiler to use for the generated code
     -l  library     link an extra system library (for example `-l curl`)
     -target os/arch the target os/architecture
     -src-target t   cross-compile via C source for target os.arch
     -threads b/e    the threading backend
     -deterministic  static chunking and ordered combination
     -gc-verify      enable gc verification
     -prof           instrument functions for profiling
     -diag fmt       format of the diagnostics
     -ascii          force non-unicode, ascii output of diagnostics
     -color          enable color or not
     -errtrace       show error traces or not
     -werror         promote warnings to errors
     -keep           keep the generated code
     -w              write fmt output back to the source file
     -fix            apply lint fixes in place
     -md             also write Markdown documentation
     -v              show the Ocelot version and git commit
     -vv, -vvv       show compiler stage progress
        "#
    );
}
