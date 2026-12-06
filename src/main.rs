mod cli;
mod library_cli;
mod output_lock;

use clap::Parser;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args = cli::Args::parse();
    let json = args.json;
    match cli::run(args) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({"schema_version":2,"ok":false,"error":format!("{error:#}")})
                );
            } else {
                eprintln!("error: {error:#}");
            }
            ExitCode::FAILURE
        }
    }
}
