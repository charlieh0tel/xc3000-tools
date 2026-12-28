//! `xc3000-tools`: from designs to bitstreams.

mod xact;
mod yosys;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use xc3000_tools::VERSION;
use xc3000_tools::build::build;
use xc3000_tools::design::Design;
use xc3000_tools::encode::{Encoded, encode};
use xc3000_tools::netlist::Netlist;
use xc3000_tools::reroute::{Change, Plan};
use xc3000_tools::routing::Routing;
use xc3000_tools::verilog;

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
    /// Write a design's JSON as structural Verilog, on standard output.
    Verilog {
        /// The design, as xc3000-decode writes it.
        design: PathBuf,
        /// The Verilog module's name.
        #[arg(long, default_value = "xc3000_design")]
        module: String,
        /// Write what the Verilog leaves out, which `build` needs, to this
        /// file.
        #[arg(long)]
        routing: Option<PathBuf>,
    },
    /// Write the Verilog models that a design's Verilog instantiates, on
    /// standard output.
    Models,
    /// Build a bitstream from structural Verilog and its routing.
    ///
    /// Yosys reads the Verilog.  What is built is decoded again, and if it
    /// is not the design in the Verilog nothing is written.
    Build {
        /// The design, as `verilog` writes it.
        verilog: PathBuf,
        /// The routing, as `verilog --routing` writes it.
        routing: PathBuf,
        /// The bitstream to write.
        bitstream: PathBuf,
    },
    /// Route what changed in a design's Verilog, and build it.
    ///
    /// XACT's APR routes the nets whose pins changed, with every other as it
    /// was, and `MakeBits` ties down again what a design so built does not
    /// use.  This needs XACT 6.0.1, in the directory `XACT_TREE` names, and
    /// DOSBox-X to run it.  If the result is not the design in the Verilog,
    /// or another net moved, nothing is written.
    Reroute {
        /// The changed design.
        verilog: PathBuf,
        /// The routing of the design before the change.
        routing: PathBuf,
        /// The routing file to write.
        new_routing: PathBuf,
        /// The bitstream to write.
        bitstream: PathBuf,
        /// Keep what XACT is given and writes in this directory.
        #[arg(long)]
        work: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    let result = match &Arguments::parse().command {
        Command::Encode { design, bitstream } => encode_design(design, bitstream),
        Command::Verilog {
            design,
            module,
            routing,
        } => write_verilog(design, module, routing.as_deref()),
        Command::Models => {
            print!("{}", verilog::MODELS);
            Ok(())
        }
        Command::Build {
            verilog,
            routing,
            bitstream,
        } => build_bitstream(verilog, routing, bitstream),
        Command::Reroute {
            verilog,
            routing,
            new_routing,
            bitstream,
            work,
        } => reroute(verilog, routing, new_routing, bitstream, work.as_deref()),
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

fn read_design(path: &Path) -> Result<Design, String> {
    serde_json::from_str(&read(path)?).map_err(|error| about(path, error))
}

fn write_encoded(path: &Path, encoded: &Encoded) -> Result<(), String> {
    if encoded.unexplained > 0 {
        eprintln!(
            "{NAME}: {} bits are on that nothing explains",
            encoded.unexplained
        );
    }
    write(path, &encoded.bytes)
}

fn encode_design(design: &Path, bitstream: &Path) -> Result<(), String> {
    let encoded = encode(&read_design(design)?).map_err(|error| about(design, error))?;
    write_encoded(bitstream, &encoded)
}

fn write_verilog(path: &Path, module: &str, routing: Option<&Path>) -> Result<(), String> {
    let design = read_design(path)?;
    let text = verilog::write(&design, module).map_err(|error| about(path, error))?;
    if let Some(routing) = routing {
        let made = Routing::of(&design).and_then(|made| made.write());
        write(
            routing,
            made.map_err(|error| about(path, error))?.as_bytes(),
        )?;
    }
    print!("{text}");
    Ok(())
}

fn read_built(verilog: &Path, routing: &Path) -> Result<(Netlist, Routing), String> {
    let netlist = Netlist::read(&yosys::read(verilog)?).map_err(|error| about(verilog, error))?;
    let routes = Routing::read(&read(routing)?).map_err(|error| about(routing, error))?;
    Ok((netlist, routes))
}

fn build_bitstream(verilog: &Path, routing: &Path, bitstream: &Path) -> Result<(), String> {
    let (netlist, routes) = read_built(verilog, routing)?;
    let encoded = build(&netlist, &routes).map_err(|error| about(verilog, error))?;
    write_encoded(bitstream, &encoded)
}

fn reroute(
    verilog: &Path,
    routing: &Path,
    new_routing: &Path,
    bitstream: &Path,
    work: Option<&Path>,
) -> Result<(), String> {
    let (netlist, routes) = read_built(verilog, routing)?;
    let plan = Plan::new(netlist, routes).map_err(|error| about(verilog, error))?;
    if plan.changes().is_empty() {
        return Err(about(verilog, "no net's pins changed: build it"));
    }
    plan.changes().iter().for_each(report);
    let routed = xact::route(&plan, work)?;
    let made = plan
        .finish(&routed.plain, routed.tied.as_deref())
        .map_err(|error| about(verilog, error))?;
    let text = made
        .routing
        .write()
        .map_err(|error| about(new_routing, error))?;
    write(new_routing, text.as_bytes())?;
    write(bitstream, &made.bitstream)?;
    eprintln!("{NAME}: {} bits changed for the routing", made.bits);
    Ok(())
}

fn report(change: &Change) {
    let pins = |what: &str, pins: &[String]| match pins {
        [] => String::new(),
        pins => format!(" {what} {}", pins.join(", ")),
    };
    eprintln!(
        "{NAME}: {}:{}{}",
        change.net,
        pins("to", &change.added),
        pins("no longer to", &change.removed)
    );
}
