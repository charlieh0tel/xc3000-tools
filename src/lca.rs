//! A design as an LCA file, XACT's text of one, for APR to route and
//! `MakeBits` to tie down.  `DESIGN.md` has what is known of the format.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::cell::{IoCell, LogicCell};
use crate::design::Design;
use crate::equation::names;
use crate::logic_block::{LogicBlock, Mode};
use crate::netlist::{Cell, Netlist};
use crate::part::{Package, Part};
use crate::table::{Entry, Record, Table, is_line};

/// `MakeBits` cuts a line of 1023 characters, and an `NProgram` record of
/// many names goes wrong sooner.
const LINE_LENGTH: usize = 400;
const LINE_END: &str = "\r\n";

/// A net: the pins on it, and the connections between them that are there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Net {
    pub(crate) pins: BTreeSet<String>,
    pub(crate) connections: BTreeSet<String>,
}

/// The connections of a part, by what they join.
pub(crate) struct Wiring<'table> {
    records: HashMap<&'table str, Vec<&'table Entry>>,
    /// The connections that no bit says are on: what each goes from and to,
    /// and its name.
    unseen: Vec<[&'table str; 3]>,
    /// What takes one connection, and has one of those.
    choosers: HashSet<&'table str>,
}

impl<'table> Wiring<'table> {
    pub(crate) fn of(table: &'table Table) -> Self {
        let defaults = table.defaults.values().map(|&index| &table.entries[index]);
        let defaults = defaults.filter_map(|entry| match &entry.record {
            Record::Wire { from, to, name } => Some([from.as_str(), to, name]),
            Record::Pass { .. } | Record::Set { .. } => None,
        });
        let choosers = defaults.clone().map(|[_, to, _]| to).collect();
        let fixed = table.fixed.iter();
        let fixed = fixed.map(|fixed| [fixed.from.as_str(), &fixed.to, &fixed.name]);
        let mut unseen: Vec<[&str; 3]> = defaults.chain(fixed).collect();
        unseen.sort_unstable();
        Self {
            records: table.connections(),
            unseen,
            choosers,
        }
    }

    /// The nodes a connection joins.
    pub(crate) fn nodes(&self, connection: &str) -> BTreeSet<&'table str> {
        let entries = self.records.get(connection).into_iter().flatten();
        entries
            .filter_map(|entry| entry.record.nodes())
            .flatten()
            .collect()
    }

    /// What takes one connection, and has one of these.
    fn driven<'a>(&self, connections: impl Iterator<Item = &'a String>) -> HashSet<&'table str> {
        connections
            .flat_map(|name| self.records.get(name.as_str()).into_iter().flatten())
            .filter_map(|entry| match &entry.record {
                Record::Wire { to, .. } => Some(to.as_str()),
                Record::Pass { .. } | Record::Set { .. } => None,
            })
            .filter(|to| self.choosers.contains(to))
            .collect()
    }

    /// The connections that a net has and no bit shows: those that are
    /// always there, and a multiplexer's default where nothing else drives
    /// it, by name, with what each joins.
    fn unseen(&self, net: &Net, driven: &HashSet<&str>) -> BTreeMap<&'table str, [&'table str; 2]> {
        let mut nodes: HashSet<&str> = net.pins.iter().map(String::as_str).collect();
        nodes.extend(net.connections.iter().flat_map(|name| self.nodes(name)));
        let mut found = BTreeMap::new();
        loop {
            let before = found.len();
            for &[from, to, name] in &self.unseen {
                // A clock line's multiplexer has its default only if the
                // line is in use.
                let is_on = !to.starts_with("mux.") || nodes.contains(to);
                let is_reached = nodes.contains(from) && !driven.contains(to);
                if is_reached && (net.pins.contains(to) || is_line(to) && is_on) {
                    nodes.insert(to);
                    found.insert(name, [from, to]);
                }
            }
            if found.len() == before {
                return found;
            }
        }
    }

    /// Takes a pin off a net, with the connections that then lead nowhere.
    pub(crate) fn remove(&self, net: &mut Net, pin: &str) {
        let had = self.unseen(net, &self.driven(net.connections.iter()));
        net.pins.remove(pin);
        let mut ends: Vec<&str> = Vec::new();
        ends.extend(had.values().filter(|ends| ends.contains(&pin)).flatten());
        net.connections.retain(|name| {
            let nodes = self.nodes(name);
            let is_pins = nodes.contains(pin);
            if is_pins {
                ends.extend(nodes);
            }
            !is_pins
        });
        while let Some(end) = ends.pop() {
            if net.pins.contains(end) {
                continue;
            }
            let unseen = self.unseen(net, &self.driven(net.connections.iter()));
            if unseen.values().any(|joined| joined.contains(&end)) {
                continue;
            }
            let mut at_end = net
                .connections
                .iter()
                .filter(|name| self.nodes(name).contains(end));
            if let (Some(last), None) = (at_end.next().cloned(), at_end.next()) {
                net.connections.remove(&last);
                ends.extend(self.nodes(&last));
            }
        }
    }
}

/// XACT's name for the part in a package, and the speed a design has when
/// none is asked for.
fn target(part: Part, package: Package) -> (String, &'static str) {
    let (part, speed) = match part {
        Part::Xc3042 => ("3042", "-70"),
        Part::Xc3042A => ("3042A", "-7"),
    };
    (format!("{part}{package}"), speed)
}

/// The LCA of some nets among the blocks of a netlist; `design` is a decode
/// with those blocks' options.
pub(crate) fn write(
    netlist: &Netlist,
    design: &Design,
    nets: &[Net],
    wiring: &Wiring<'_>,
) -> String {
    let (part, speed) = target(netlist.part, netlist.package);
    let mut lines = vec![
        "Version 2".to_owned(),
        format!("Design {part}"),
        format!("Speed {speed}"),
    ];
    let driven = wiring.driven(nets.iter().flat_map(|net| &net.connections));
    for (number, net) in nets.iter().enumerate() {
        let name = format!("N{number}");
        records(
            &mut lines,
            ["Addnet", "Addpin"],
            &name,
            net.pins.iter().cloned(),
        );
        let unseen = wiring.unseen(net, &driven);
        let seen = net.connections.iter().map(String::as_str);
        let connections: BTreeSet<&str> = seen.chain(unseen.into_keys()).collect();
        let connections = connections.into_iter().map(connection);
        records(&mut lines, ["NProgram"; 2], &name, connections);
    }
    // An output that loads nothing is on no net here, whatever the Verilog
    // calls it.
    let mut on_nets: HashMap<&str, BTreeSet<&str>> = HashMap::new();
    for pin in nets.iter().flat_map(|net| &net.pins) {
        if let Some((block, pin)) = pin.rsplit_once('.') {
            on_nets.entry(block).or_default().insert(pin);
        }
    }
    let none = BTreeSet::new();
    for (name, block) in &netlist.blocks {
        let pins = on_nets.get(name.as_str()).unwrap_or(&none);
        match &block.cell {
            Cell::Logic(cell) => {
                if let Some(logic) = design.clbs.get(name) {
                    lines.extend(logic_block(name, cell, logic, pins));
                }
            }
            Cell::Io(cell) => lines.extend(io_block(name, cell)),
            Cell::Buffer | Cell::ThreeState | Cell::PullUp => {}
        }
    }
    lines
        .iter()
        .flat_map(|line| [line.as_str(), LINE_END])
        .collect()
}

/// A connection as XACT writes it: a switch matrix's `BC.20.1.4-9` is
/// `BC.20.1.4 BC.20.1.9`.
fn connection(name: &str) -> String {
    let pair = || {
        let (first, second) = name.split_once('-').filter(|_| !name.contains(':'))?;
        let (tile, _) = first.rsplit_once('.')?;
        Some(format!("{first} {tile}.{second}"))
    };
    pair().unwrap_or_else(|| name.to_owned())
}

/// A record of a net's words, and as many more as its length needs.
fn records(
    lines: &mut Vec<String>,
    [first, more]: [&str; 2],
    net: &str,
    words: impl Iterator<Item = String>,
) {
    let mut line = format!("{first} {net}");
    let mut is_empty = true;
    for word in words {
        if line.len() + 1 + word.len() > LINE_LENGTH {
            lines.push(std::mem::replace(&mut line, format!("{more} {net}")));
        }
        line.push(' ');
        line += &word;
        is_empty = false;
    }
    if !is_empty {
        lines.push(line);
    }
}

/// A logic block by what it uses alone: `MakeBits` ties nothing in a design
/// with an input that a block names and no net is on.
fn logic_block(
    tile: &str,
    cell: &LogicCell,
    block: &LogicBlock,
    pins: &BTreeSet<&str>,
) -> Vec<String> {
    let when = |on: bool, option: &'static str| if on { option } else { "" };
    let mode = match block.mode {
        Mode::Two => "FG",
        Mode::One => "F",
        Mode::Merged => "FGM",
    };
    let equations: Vec<(&str, &String)> = [("F", &block.equations.f), ("G", &block.equations.g)]
        .into_iter()
        .filter_map(|(name, equation)| Some((name, equation.as_ref()?)))
        .collect();
    let read: BTreeSet<&str> = equations
        .iter()
        .flat_map(|(_, equation)| names(equation))
        .collect();
    let output = |pin: &str, output: &str| if pins.contains(pin) { output } else { "" }.to_owned();
    let outputs = [output("X", &cell.x_output), output("Y", &cell.y_output)];
    let data = |register: &str, output: &String, data: &str| {
        let is_used = output == register || read.contains(register);
        if is_used { data } else { "" }.to_owned()
    };
    let data = [
        data("QX", &outputs[0], &cell.x_data),
        data("QY", &outputs[1], &cell.y_data),
    ];
    let is_taken = |function: &str| outputs.iter().chain(&data).any(|taken| taken == function);
    let used: Vec<&(&str, &String)> = equations
        .iter()
        .filter(|(name, equation)| !names(equation).is_empty() || is_taken(name))
        .collect();
    let inputs = used.iter().map(|(name, equation)| {
        let names: Vec<&str> = names(equation).into_iter().collect();
        [&[*name], names.as_slice()].concat().join(":")
    });
    let clock = match (pins.contains("K"), cell.k_invert) {
        (false, _) => "",
        (true, false) => "K",
        (true, true) => "K:NOT",
    };
    let mut lines = vec![
        format!("Editblk {tile}"),
        format!("Base {mode}"),
        format!(
            "Config X:{} Y:{} {} DX:{} DY:{} CLK:{clock} RSTDIR:{} ENCLK:{}",
            outputs[0],
            outputs[1],
            inputs.collect::<Vec<String>>().join(" "),
            data[0],
            data[1],
            when(pins.contains("RD"), "RD"),
            when(pins.contains("EC"), "EC"),
        ),
    ];
    lines.extend(
        used.iter()
            .map(|(name, equation)| format!("Equate {name} = {equation}")),
    );
    lines.push("Endblk".to_owned());
    lines
}

fn io_block(pad: &str, cell: &IoCell) -> Vec<String> {
    let options = |options: &[(bool, &str)]| -> String {
        let on = options.iter().filter(|(on, _)| *on);
        on.map(|&(_, option)| option)
            .collect::<Vec<&str>>()
            .join(":")
    };
    let storage = if cell.in_latch { "LATCH" } else { "FF" };
    let input = options(&[
        (cell.pullup, "PULLUP"),
        (true, "I"),
        (cell.in_registered, "IQ"),
        (cell.in_registered, storage),
        // XACT names a latch's sense the other way about from a flip-flop's.
        (
            cell.in_registered && cell.ik_invert != cell.in_latch,
            "IKNOT",
        ),
    ]);
    let output = options(&[
        (cell.out_enable && !cell.out_registered, "O"),
        (cell.out_enable && cell.out_registered, "OQ"),
        (cell.out_enable && cell.out_invert, "NOT"),
        (cell.out_enable && cell.fast, "FAST"),
        (cell.out_registered && cell.ok_invert, "OKNOT"),
    ]);
    let control = options(&[
        (cell.three_state, "T"),
        (cell.three_state && cell.three_state_invert, "NOT"),
    ]);
    vec![
        format!("Editblk {pad}"),
        "Base IO".to_owned(),
        format!("Config IN:{input} OUT:{output} TRI:{control}"),
        "Endblk".to_owned(),
    ]
}

/// APR's constraints, which keep it from swapping the inputs of the logic
/// blocks on these pins.
pub(crate) fn constraints<'a>(netlist: &Netlist, pins: impl Iterator<Item = &'a String>) -> String {
    let is_logic = |pin: &&String| {
        let mut blocks = netlist.blocks.iter();
        pin.split_once('.').is_some_and(|(tile, _)| {
            blocks.any(|(name, block)| name == tile && matches!(block.cell, Cell::Logic(_)))
        })
    };
    pins.filter(is_logic)
        .map(|pin| format!("Lock pin {pin} ;{LINE_END}"))
        .collect()
}
