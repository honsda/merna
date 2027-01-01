mod args;
mod cmd_export;
mod cmd_info;
mod cmd_script;
mod install;
mod report;
mod serve;

use args::*;
use clap::{Args, CommandFactory, Parser, Subcommand};
use clap_complete::Shell;
use cmd_export::*;
use cmd_info::*;
use cmd_script::*;
use indicatif::{ProgressBar, ProgressStyle};
use merna_core::{
    export, verify, ExportOptions, ExportReport, Progress, SceneMeta, VerifyOptions, VerifyReport,
    VERSION,
};
use report::*;
use serde_json::json;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn main() {
    let mut argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if argv.len() == 1 {
        let mut cmd = Cli::command();
        let _ = cmd.print_help();
        println!(
            "\nRun `merna <command> --help` for a command's options; `merna gui` opens the desktop \
             world editor.\nTip: `merna install` copies the CLI and desktop app into \
             %LOCALAPPDATA%\\Programs\\merna and adds it to your user PATH."
        );
        pause_if_double_clicked();
        return;
    }
    // Backwards-compatible shorthand: `merna --maps DIR --out DIR ...` == `merna export ...`.
    if argv.len() > 1 {
        let first = argv[1].to_string_lossy().to_string();
        if first.starts_with('-') && !matches!(first.as_str(), "-h" | "--help" | "-V" | "--version")
        {
            argv.insert(1, "export".into());
        }
    }
    let cli = Cli::parse_from(argv);
    let result = match cli.command {
        Command::Export(a) => cmd_export(a),
        Command::Build(a) => cmd_build(a),
        Command::Verify(a) => cmd_verify(a),
        Command::Bench(a) => cmd_bench(a),
        Command::Info(a) => cmd_info(a),
        Command::Datapack(a) => cmd_datapack(a),
        Command::Schem(a) => cmd_schem(a),
        Command::Serve(a) => serve::serve(&a.addr),
        Command::Script(a) => cmd_script(a),
        Command::Gui(a) => cmd_gui(a),
        Command::Install(a) => install::cmd_install(a),
        Command::Uninstall(a) => install::cmd_uninstall(a),
        Command::Completions(a) => cmd_completions(a),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        pause_if_double_clicked();
        std::process::exit(1);
    }
}
