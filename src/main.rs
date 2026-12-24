//! Process entry point and composition root.
//!
//! Startup arguments and configuration select and construct the Git adapter,
//! application state, and interactive or debug frontend. Application behavior
//! belongs in the library modules rather than here.

use std::process::ExitCode;

use clap::Parser;
use gitlsd::app::App;
use gitlsd::cli::Cli;
use gitlsd::config::{Config, CreateDefaultConfig};
use gitlsd::git::{GitError, GitHistory, current_directory};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("gitlsd: error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let created_config = if cli.create_config {
        Some(Config::create_default()?)
    } else if cli.create_config_delta {
        Some(Config::create_delta()?)
    } else {
        None
    };
    if let Some(created_config) = created_config {
        match created_config {
            CreateDefaultConfig::Created(path) => {
                println!("Created configuration at {}", path.display());
            }
            CreateDefaultConfig::Exists(path) => {
                println!("Configuration already exists at {}", path.display());
            }
        }
        return Ok(());
    }
    let config = Config::load(cli.config.as_deref())?;
    let directory = current_directory()?;
    let mut source = GitHistory::new(
        directory,
        config.log_command.clone(),
        config.preview_command.clone(),
        config.show_commit_command.clone(),
        config.show_command.clone(),
        config.status_diff_command.clone(),
        config.diff_filter.clone(),
    )
    .with_branch(cli.branch.as_deref());
    let mut app = App::new(config);
    match app.initialize(&mut source) {
        Err(error @ GitError::OutsideRepository) => {
            println!("gitlsd: {error}");
            return Ok(());
        }
        result => result?,
    }

    #[cfg(debug_assertions)]
    if let Some(script) = cli.debug {
        let snapshot = gitlsd::debug::run_script(&mut app, &mut source, &script)?;
        print!("{snapshot}");
        return Ok(());
    }

    gitlsd::ui::run(&mut app, &mut source)?;
    Ok(())
}
