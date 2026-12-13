mod comments;

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

const SKIPPED_DIRS: &[&str] = &[
    "target",
    "node_modules",
    ".git",
    "docs",
    "dist",
    "bin",
    "logs",
];

const FORBIDDEN_IMPORTS: &[&str] = &["vcruntime", "msvcp", "api-ms-win-crt", "ucrtbase"];

fn main() -> Result<()> {
    let command = std::env::args().nth(1).unwrap_or_default();
    match command.as_str() {
        "check-comments" => check_comments(),
        "check-deps" => check_deps(),
        "dist" => dist(),
        _ => {
            eprintln!("usage: cargo xtask <check-comments|check-deps|dist>");
            bail!("unknown command {command:?}")
        }
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn check_comments() -> Result<()> {
    let mut files = Vec::new();
    collect_files(&repo_root(), &mut files)?;
    let mut total = 0;
    for file in &files {
        let Some(lang) = comments::lang_for(file) else {
            continue;
        };
        let source = std::fs::read_to_string(file)
            .with_context(|| format!("reading {}", file.display()))?;
        for finding in comments::scan(&source, lang) {
            println!("{}:{}: {}", file.display(), finding.line, finding.marker);
            total += 1;
        }
    }
    if total > 0 {
        bail!("{total} comment marker(s) found");
    }
    println!("no comment markers in {} files", files.len());
    Ok(())
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| format!("listing {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if entry.file_type()?.is_dir() {
            if !SKIPPED_DIRS.contains(&name.as_ref()) {
                collect_files(&path, out)?;
            }
        } else if name != "package-lock.json" {
            out.push(path);
        }
    }
    Ok(())
}

fn dist() -> Result<()> {
    let root = repo_root();
    let plugin_dir = root.join("streamdeck-plugin");
    let plugin_version = format!("{}.0", env!("CARGO_PKG_VERSION"));
    run(&plugin_dir, "npm.cmd", &["ci"])?;
    run(&plugin_dir, "npm.cmd", &["run", "build"])?;
    run(&plugin_dir, "npm.cmd", &["test"])?;
    run(
        &plugin_dir,
        "npx.cmd",
        &[
            "streamdeck",
            "pack",
            "com.hindsight.replay.sdPlugin",
            "--output",
            "dist",
            "--force",
            "--no-update-check",
            "--version",
            &plugin_version,
        ],
    )?;
    run(&root, "cargo", &["build", "--release", "--package", "hindsight"])?;
    check_deps()
}

fn run(dir: &Path, program: &str, args: &[&str]) -> Result<()> {
    println!("> {program} {}", args.join(" "));
    let status = Command::new(program)
        .args(args)
        .current_dir(dir)
        .status()
        .with_context(|| format!("starting {program}"))?;
    if !status.success() {
        bail!("{program} {} failed with {status}", args.join(" "));
    }
    Ok(())
}

fn check_deps() -> Result<()> {
    let exe = repo_root().join("target/release/hindsight.exe");
    if !exe.exists() {
        bail!("{} not found, run cargo build --release first", exe.display());
    }
    let dumpbin = find_dumpbin()?;
    let output = Command::new(&dumpbin)
        .arg("/nologo")
        .arg("/dependents")
        .arg(&exe)
        .output()
        .context("running dumpbin")?;
    let text = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
    let dlls: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| l.ends_with(".dll"))
        .collect();
    for dll in &dlls {
        println!("{dll}");
    }
    let bad: Vec<&&str> = dlls
        .iter()
        .filter(|d| FORBIDDEN_IMPORTS.iter().any(|f| d.starts_with(f)))
        .collect();
    if !bad.is_empty() {
        bail!("exe imports runtime DLLs: {bad:?}");
    }
    let size = std::fs::metadata(&exe)?.len();
    println!("ok: {} system DLLs, exe size {} bytes", dlls.len(), size);
    Ok(())
}

fn find_dumpbin() -> Result<PathBuf> {
    let vswhere = PathBuf::from(r"C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe");
    let output = Command::new(vswhere)
        .args([
            "-latest",
            "-products",
            "*",
            "-find",
            r"VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe",
        ])
        .output()
        .context("running vswhere")?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(PathBuf::from)
        .context("dumpbin.exe not found via vswhere")
}
