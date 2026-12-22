// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! `stnu-cli.exe`: STNU's console commands (`run`, `detect`, `probe`, `held`,
//! `access`, `roots`, `config`, `startup`, and `tray` with console logging).
//! Run `stnu-cli --help` for usage.

use std::process::ExitCode;

use stnu::cli;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print!("{}", cli::USAGE);
        return ExitCode::SUCCESS;
    }
    let cli = match cli::parse(args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}\n\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };
    if cli.command == cli::Command::Help {
        print!("{}", cli::USAGE);
        return ExitCode::SUCCESS;
    }

    #[cfg(windows)]
    {
        match stnu::app::run(&cli) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e:#}");
                ExitCode::FAILURE
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = cli;
        eprintln!("STNU only runs on Windows.");
        ExitCode::FAILURE
    }
}
