use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::Command as Proc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::backend::emit_c;
use crate::diag::Diagnostics;
use crate::ir::display::dump;
use crate::ir::types::lower_program;
use crate::sem::check::check;
use crate::sem::types::Target;
use crate::source::SourceMap;

const OCRT_H: &str = include_str!("../runtime/ocrt.h");
const OCRT_C: &str = include_str!("../runtime/ocrt.c");
const OCPAL_H: &str = include_str!("../runtime/ocpal.h");
const OCPAL_LINUX_C: &str = include_str!("../runtime/ocpal_linux.c");
const OCPAL_NONE_C: &str = include_str!("../runtime/ocpal_none.c");
const OC_ATOMIC_H: &str = include_str!("../runtime/oc_atomic.h");
const TCC_STDATOMIC_H: &str = include_str!("../runtime/tcc_stdatomic.h");
const OCNET_C: &str = include_str!("../runtime/ocnet.c");
const OCOS_C: &str = include_str!("../runtime/ocos.c");
const OCHTTP_C: &str = include_str!("../runtime/ochttp.c");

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
    Doctor,
}

struct Options {
    cmd: Cmd,
    file: Option<PathBuf>,
    explain: Option<String>,
    output: Option<PathBuf>,
    cc: String,
    target: Target,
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
}

impl Default for Options {
    fn default() -> Self {
        Self {
            cmd: Cmd::Jit,
            file: None,
            explain: None,
            output: None,
            cc: std::env::var("CC").unwrap_or_else(|_| "cc".into()),
            target: Target::host(),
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
        "doctor" => {
            opts.cmd = Cmd::Doctor;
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
        if arg.starts_with('-') {
            match arg.as_str() {
                "-o" => {
                    i += 1;
                    opts.output = Some(PathBuf::from(value(args, i, "-o")?));
                }
                "-cc" => {
                    i += 1;
                    opts.cc = value(args, i, "-cc")?;
                }
                "-l" => {
                    i += 1;
                    opts.libs.push(value(args, i, "-l")?);
                }
                "-target" => {
                    i += 1;
                    opts.target = Target::parse(&value(args, i, "-target")?);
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
    compile(&opts, &file)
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
            collect_source_files(&path, files)?;
        } else if file_type.is_file() && path.extension().and_then(|s| s.to_str()) == Some("oc") {
            files.push(path);
        }
    }
    Ok(())
}

fn format_file(opts: &Options, file: &Path) -> Result<i32, String> {
    let text =
        fs::read_to_string(file).map_err(|e| format!("cannot read {}: {}", file.display(), e))?;
    let formatted = crate::format::format_source(&text);
    if let Some(output) = &opts.output {
        fs::write(output, formatted)
            .map_err(|e| format!("cannot write {}: {}", output.display(), e))?;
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
        Ok(code)
    } else {
        lint_file(opts, path)
    }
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
    println!(
        "{{\"file\":\"{}\",\"line\":{},\"column\":{},\"severity\":\"warning\",\"code\":\"{}\",\"message\":\"{}\",\"fixed\":{}}}",
        escape_json(&file.display().to_string()),
        finding.line,
        finding.column,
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
    vstage(opts, "load", "begin", Some(file.display().to_string()));
    let start = Instant::now();
    let ast = crate::loader::load(file, &mut sources, &mut diags, target.clone());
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
            opts.cmd == Cmd::Test,
            color_enabled(opts),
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
    match opts.cmd {
        Cmd::EmitIr => {
            print!("{}", dump(&ir));
            Ok(0)
        }
        Cmd::EmitC => {
            print!("{}", emit_c(&program, &ir, opts.profile, &sources));
            Ok(0)
        }
        Cmd::Jit => build(opts, &program, &ir, true, &sources),
        Cmd::Run => build(opts, &program, &ir, true, &sources),
        Cmd::Build => build(opts, &program, &ir, false, &sources),
        Cmd::Test => {
            let code = build(opts, &program, &ir, true, &sources)?;
            test_note(color_enabled(opts), code == 0);
            Ok(code)
        }
        Cmd::Prof => build(opts, &program, &ir, true, &sources),
        Cmd::Ast | Cmd::Explain | Cmd::Fmt | Cmd::Lint | Cmd::Doc | Cmd::Ref | Cmd::Doctor => Ok(0),
    }
}

fn build(
    opts: &Options,
    program: &crate::sem::program::Program,
    ir: &crate::ir::types::IrModule,
    run: bool,
    sources: &SourceMap,
) -> Result<i32, String> {
    let dir = temp_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {}", dir.display(), e))?;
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
            if jit_needs_threads && opts.target.os == "linux" {
                "linux".into()
            } else {
                "none".into()
            }
        } else if opts.target.os == "linux" {
            "linux".into()
        } else {
            "none".into()
        }
    });
    let pal_file = if threads == "none" || opts.target.os != "linux" {
        fs::write(dir.join("ocpal_none.c"), OCPAL_NONE_C).map_err(|e| e.to_string())?;
        "ocpal_none.c"
    } else {
        fs::write(dir.join("ocpal_linux.c"), OCPAL_LINUX_C).map_err(|e| e.to_string())?;
        "ocpal_linux.c"
    };

    let output = match &opts.output {
        Some(p) => absolute(p),
        None => dir.join("ocelot-out"),
    };

    if opts.cmd == Cmd::Jit && threads == "none" {
        if let Some(tcc) = find_tcc() {
            vstage(opts, "tcc", "begin", Some(tcc.clone()));
            let start = Instant::now();
            match jit_compile(&tcc, &dir, pal_file, &output, opts, program) {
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
                        opts.cc
                    );
                }
                Err(e) => {
                    vstage(opts, "tcc", "failed", Some(e.clone()));
                    let _ = fs::remove_file(dir.join("stdatomic.h"));
                    eprintln!("ocelot: tcc failed ({}); falling back to {}", e, opts.cc);
                }
            }
        }
    }

    let needs_http = uses_http(program);
    let objects = runtime_objects(opts, &threads, pal_file, &dir, needs_http)?;
    let mut cmd = Proc::new(&opts.cc);
    cmd.current_dir(&dir)
        .arg("-std=c11")
        .arg("-O2")
        .arg("-fno-strict-aliasing")
        .arg("-Wno-builtin-declaration-mismatch")
        .arg("-o")
        .arg(&output)
        .arg("program.c");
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
    for lib in extern_libs(program) {
        cmd.arg(lib);
    }
    for lib in user_libs(opts) {
        cmd.arg(lib);
    }
    vstage(opts, "cc", "begin", Some(opts.cc.clone()));
    let start = Instant::now();
    let status = cmd
        .status()
        .map_err(|e| format!("failed to run C compiler `{}`: {}", opts.cc, e))?;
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
) -> Result<bool, String> {
    fs::write(dir.join("stdatomic.h"), TCC_STDATOMIC_H).map_err(|e| e.to_string())?;
    let mut cmd = Proc::new(tcc);
    cmd.current_dir(dir)
        .arg("-std=c11")
        .arg("-I")
        .arg(dir)
        .arg("-include")
        .arg("stdatomic.h")
        .arg("-o")
        .arg(output)
        .arg("program.c")
        .arg("ocrt.c")
        .arg(pal_file)
        .arg("ocnet.c")
        .arg("ocos.c");
    if uses_http(program) {
        cmd.arg("ochttp.c");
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
    for lib in extern_libs(program) {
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

fn write_runtime(dir: &Path) -> Result<(), String> {
    fs::write(dir.join("ocrt.h"), OCRT_H).map_err(|e| e.to_string())?;
    fs::write(dir.join("ocrt.c"), OCRT_C).map_err(|e| e.to_string())?;
    fs::write(dir.join("ocpal.h"), OCPAL_H).map_err(|e| e.to_string())?;
    fs::write(dir.join("oc_atomic.h"), OC_ATOMIC_H).map_err(|e| e.to_string())?;
    fs::write(dir.join("ocnet.c"), OCNET_C).map_err(|e| e.to_string())?;
    fs::write(dir.join("ocos.c"), OCOS_C).map_err(|e| e.to_string())?;
    fs::write(dir.join("ochttp.c"), OCHTTP_C).map_err(|e| e.to_string())?;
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
    threads: &str,
    pal_file: &str,
    src_dir: &Path,
    needs_http: bool,
) -> Result<Vec<PathBuf>, String> {
    let key = runtime_cache_key(opts, threads, pal_file, needs_http);
    let cache = cache_root().join(format!("runtime-{:016x}", key));
    fs::create_dir_all(&cache).map_err(|e| format!("cannot create {}: {}", cache.display(), e))?;
    let mut sources = vec![
        ("ocrt.c", "ocrt.o"),
        (pal_file, "ocpal.o"),
        ("ocnet.c", "ocnet.o"),
        ("ocos.c", "ocos.o"),
    ];
    if needs_http {
        sources.push(("ochttp.c", "ochttp.o"));
    }
    let mut objects = Vec::new();
    for (src, name) in sources {
        let object = cache.join(name);
        if !object.exists() {
            let tmp = cache.join(format!(".{}.{}.tmp", name, std::process::id()));
            let mut cmd = Proc::new(&opts.cc);
            cmd.current_dir(src_dir)
                .arg("-std=c11")
                .arg("-O2")
                .arg("-fno-strict-aliasing")
                .arg("-I")
                .arg(src_dir)
                .arg("-c")
                .arg(src)
                .arg("-o")
                .arg(&tmp);
            if opts.gc_verify {
                cmd.arg("-DOC_GC_VERIFY=1");
            }
            if opts.deterministic {
                cmd.arg("-DOC_DETERMINISTIC=1");
            }
            let status = cmd
                .status()
                .map_err(|e| format!("failed to run C compiler `{}`: {}", opts.cc, e))?;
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

fn runtime_cache_key(opts: &Options, threads: &str, pal_file: &str, needs_http: bool) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for part in [
        OCRT_H,
        OCRT_C,
        OCPAL_H,
        OC_ATOMIC_H,
        OCNET_C,
        OCOS_C,
        if needs_http { OCHTTP_C } else { "" },
        if pal_file == "ocpal_linux.c" {
            OCPAL_LINUX_C
        } else {
            OCPAL_NONE_C
        },
        &opts.cc,
        threads,
    ] {
        hash = fnv1a(hash, part.as_bytes());
        hash = fnv1a(hash, &[0]);
    }
    hash = fnv1a(
        hash,
        &[opts.gc_verify as u8, opts.deterministic as u8, needs_http as u8],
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
    if uses_http(program) && !libs.iter().any(|flag| flag == "-lcurl") {
        libs.push("-lcurl".into());
    }
    libs
}

fn temp_dir() -> PathBuf {
    let base = PathBuf::from("/tmp/opencode");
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
    let base = PathBuf::from("/tmp/opencode");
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

fn print_diagnostics_impl(
    opts: &Options,
    diags: &Diagnostics,
    sources: &SourceMap,
    stderr: bool,
) {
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
        _ => format!("No long-form explanation is available for {}.", code),
    }
}

fn usage() {
    eprintln!(
        r#"usage: ocelot [command] [flags] file.oc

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
     fmt             format a source file, or a directory in place
     lint            report non-critical lint findings as JSON
     doc             write HTML documentation for a file or directory
     ref             write the Ocelot language reference to the current directory
     doctor          show detailed environment and toolchain information

 flags:
     -o  file        the output file
     -cc compiler    the compiler to use for the generated code
     -l  library     link an extra system library (for example `-l curl`)
     -target os/arch the target os/architecture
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
