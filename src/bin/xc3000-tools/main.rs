//! `xc3000-tools`: from designs to bitstreams.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use xc3000_tools::VERSION;
use xc3000_tools::design::Design;
use xc3000_tools::encode::encode;

const NAME: &str = "xc3000-tools";

/// Build configuration bitstreams for Xilinx's XC3042 and XC3042A.
#[derive(Debug, Parser)]
#[command(name = NAME, version = VERSION)]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Write the bitstream of a design's JSON.
    ///
    /// The JSON is xc3000-decode's, and the file is the one it was decoded
    /// from, byte for byte, but for what was changed in the JSON.
    Encode {
        /// The design, as xc3000-decode writes it.
        design: PathBuf,
        /// The bitstream to write.
        bitstream: PathBuf,
    },
}

fn main() -> ExitCode {
    let result = match &Arguments::parse().command {
        Command::Encode { design, bitstream } => encode_design(design, bitstream),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{NAME}: {message}");
            ExitCode::FAILURE
        }
    }
}

/// What went wrong with a file.
fn about(path: &Path, error: impl std::fmt::Display) -> String {
    format!("{}: {error}", path.display())
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| about(path, error))
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(path, bytes).map_err(|error| about(path, error))
}

fn encode_design(design: &Path, bitstream: &Path) -> Result<(), String> {
    let read: Design =
        serde_json::from_str(&read(design)?).map_err(|error| about(design, error))?;
    let encoded = encode(&read).map_err(|error| about(design, error))?;
    if encoded.unexplained > 0 {
        eprintln!(
            "{NAME}: {} bits are on that nothing explains",
            encoded.unexplained
        );
    }
    write(bitstream, &encoded.bytes)
}
