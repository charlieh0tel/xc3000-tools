//! A design as structural Verilog over the models in `verilog/xc3000.v`.
//!
//! The names are the decoder's: a logic block is its tile (`AB`), an I/O
//! block its pad (`PAD7`), and a net the pin that drives it with `.` as
//! `_` (`AB_X`, `PAD7_I`).  Each bonded I/O block in use is a port named
//! for its package pin (`P7`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;

use thiserror::Error;

use crate::cell::quoted;
use crate::design::{Design, natural};
use crate::io_block::IoBlock;
use crate::logic_block::{LogicBlock, Mode};
use crate::netlist::{
    Block, Connection, GLOBAL_RESET, Netlist, NetlistError, PACKAGE, PART, RESET, dedicated_net,
    identifier, option_attribute, pad_net,
};

/// The models the Verilog instantiates.
pub const MODELS: &str = include_str!("../verilog/xc3000.v");

const INDENT: &str = "    ";

/// Why a design cannot be written.
#[derive(Debug, Error)]
pub enum VerilogError {
    #[error("not a Verilog module's name: {0:?}")]
    Module(String),
    #[error(transparent)]
    Netlist(#[from] NetlistError),
}

/// The design as a module of a name.
///
/// # Errors
///
/// When the name is no Verilog identifier, or the design uses what has no
/// model.
pub fn write(design: &Design, module: &str) -> Result<String, VerilogError> {
    if !is_identifier(module) {
        return Err(VerilogError::Module(module.to_owned()));
    }
    let netlist = Netlist::written(design)?;
    let iobs: BTreeMap<&String, &IoBlock> = design
        .iobs
        .iter()
        .map(|(pad, block)| (pad, block))
        .collect();
    let mut text = comment(&header(design, module));
    text += "`timescale 1ns / 1ps\n\n";
    text += &attributes(&module_attributes(design));
    text += &format!("module {module} (\n{}\n);\n", ports(&netlist));
    text += &format!("{INDENT}wire {GLOBAL_RESET} = ~{RESET};\n");
    text += &nets(design, &netlist, &iobs);
    let blocks: Vec<String> = netlist
        .blocks
        .iter()
        .map(|(name, block)| {
            let (notes, after) = if let Some(logic) = design.clbs.get(name) {
                (logic_notes(name, logic), String::new())
            } else if let Some(io) = iobs.get(name) {
                (vec![io_note(name, io)], dedicated(design, name, io))
            } else {
                (Vec::new(), String::new())
            };
            indent(&(comment(&notes) + &instance(name, block) + &after))
        })
        .collect();
    text += "\n";
    text += &blocks.join("\n");
    text += "endmodule\n";
    Ok(text)
}

fn is_identifier(name: &str) -> bool {
    let is_first = |character: char| character.is_ascii_alphabetic() || character == '_';
    name.starts_with(is_first)
        && name
            .chars()
            .all(|character| is_first(character) || character.is_ascii_digit())
}

fn comment(lines: &[String]) -> String {
    lines.iter().map(|line| format!("// {line}\n")).collect()
}

fn attributes(pairs: &[(impl Display, String)]) -> String {
    if pairs.is_empty() {
        return String::new();
    }
    let pairs: Vec<String> = pairs
        .iter()
        .map(|(name, value)| format!("{name} = {value}"))
        .collect();
    format!("(* {} *)\n", pairs.join(", "))
}

fn indent(text: &str) -> String {
    text.split_inclusive('\n')
        .map(|line| format!("{INDENT}{line}"))
        .collect()
}

fn header(design: &Design, module: &str) -> Vec<String> {
    let options: Vec<String> = design
        .options
        .iter()
        .map(|(option, value)| format!("{option} {value}"))
        .collect();
    let mut lines = vec![
        format!(
            "{module}: the {} design xc3000-decode decoded, as structural Verilog",
            design.part
        ),
        "written by xc3000-tools.  Derived from a bitstream;".to_owned(),
        format!(
            "decoded by {} at {}.",
            design.decoder.url, design.decoder.commit
        ),
        format!(
            "Package {}; options: {}.",
            design.package,
            options.join(", ")
        ),
        "Models: xc3000.v, which `xc3000-tools models` writes.".to_owned(),
    ];
    let unrouted = design.unrouted.iter();
    lines.extend(unrouted.map(|note| format!("Unrouted: {}.", note.pin)));
    let unloaded = design.unloaded.iter();
    lines
        .extend(unloaded.map(|output| format!("Unloaded: {} reaches no enabled pin.", output.pin)));
    let messages = design.messages.iter();
    lines.extend(messages.map(|message| format!("Decoder: {message}")));
    lines
}

fn module_attributes(design: &Design) -> Vec<(String, String)> {
    let named = [
        (PART.to_owned(), quoted(&design.part.to_string())),
        (PACKAGE.to_owned(), quoted(&design.package.to_string())),
    ];
    let options = design
        .options
        .iter()
        .map(|(option, value)| (option_attribute(option), quoted(value)));
    named.into_iter().chain(options).collect()
}

fn ports(netlist: &Netlist) -> String {
    let mut ports: Vec<_> = netlist.ports.iter().collect();
    ports.sort_by_cached_key(|&(name, _)| (name == RESET, natural(name)));
    let ports: Vec<String> = ports
        .iter()
        .map(|(name, direction)| format!("{INDENT}{direction} {name}"))
        .collect();
    ports.join(",\n")
}

fn nets(design: &Design, netlist: &Netlist, iobs: &BTreeMap<&String, &IoBlock>) -> String {
    let unbonded = netlist.blocks.iter().filter_map(|(name, _)| {
        let block = iobs.get(name).filter(|block| !block.bonded)?;
        Some(format!("{INDENT}wire {};\n", pad_net(name, block)))
    });
    // The nets on Longlines that 3-state buffers drive.
    let shared: BTreeSet<usize> = design
        .tribufs
        .values()
        .filter_map(|buffer| *buffer.pins.get("O")?)
        .collect();
    let nets = design.nets.iter().map(|net| {
        let kind = if shared.contains(&net.id) {
            "tri"
        } else {
            "wire"
        };
        format!("{INDENT}{kind} {};\n", identifier(&net.name))
    });
    unbonded.chain(nets).collect()
}

fn logic_notes(tile: &str, block: &LogicBlock) -> Vec<String> {
    let mode = match block.mode {
        Mode::Two => "FG",
        Mode::One => "F",
        Mode::Merged => "FGM",
    };
    let f = block.equations.f.iter();
    let g = block.equations.g.iter();
    f.map(|equation| format!("{tile}: mode {mode}, F = {equation}"))
        .chain(g.map(|equation| format!("{}  G = {equation}", " ".repeat(tile.len()))))
        .collect()
}

fn io_note(pad: &str, block: &IoBlock) -> String {
    let clocks = [
        ("OK", &block.output.clock_line),
        ("IK", &block.input.clock_line),
    ];
    let clocks = clocks
        .into_iter()
        .filter_map(|(pin, line)| Some(format!(", {pin} on {}", line.as_ref()?)));
    let clocks: String = clocks.collect();
    format!("{pad}: pin {}{clocks}", block.pin)
}

/// The pad's dedicated clock input, joined to the pad.
fn dedicated(design: &Design, pad: &str, block: &IoBlock) -> String {
    dedicated_net(design, block).map_or_else(String::new, |net| {
        format!("assign {} = {};\n", identifier(&net), pad_net(pad, block))
    })
}

fn instance(name: &str, block: &Block) -> String {
    let parameters: Vec<String> = block
        .cell
        .parameters()
        .iter()
        .map(|(parameter, value)| format!("{INDENT}.{parameter}({value})"))
        .collect();
    let parameters = if parameters.is_empty() {
        String::new()
    } else {
        format!("#(\n{}\n) ", parameters.join(",\n"))
    };
    let ports: Vec<String> = block
        .pins
        .iter()
        .map(|(pin, connection)| {
            let net = match connection {
                Connection::Net(net) => net.clone(),
                Connection::Low => "1'b0".to_owned(),
                Connection::Unrouted(pin) => format!("1'b0 /* unrouted {pin} */"),
                Connection::Open => String::new(),
            };
            format!("{INDENT}.{pin}({net})")
        })
        .collect();
    format!(
        "{}{} {parameters}{} (\n{}\n);\n",
        attributes(&block.cell.attributes()),
        block.cell.module(),
        identifier(name),
        ports.join(",\n")
    )
}
