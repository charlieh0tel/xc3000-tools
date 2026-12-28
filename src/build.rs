//! A bitstream from Verilog and its routing, and the check that the two
//! agree.
//!
//! The Verilog says what the blocks do and which pins are joined; the
//! routing alone puts the connections in the bitstream.  So what is built
//! is decoded, and must be the Verilog's design: a net changed in only one
//! of the two is refused.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

use thiserror::Error;

use crate::design::Design;
use crate::encode::{self, EncodeError, Encoded, Source};
use crate::netlist::{Block, Connection, Netlist, NetlistError, PAD, Role, dedicated_net};
use crate::routing::Routing;

/// Why there is no bitstream.
#[derive(Debug, Error)]
pub enum BuildError {
    #[error(transparent)]
    Encode(#[from] EncodeError),
    /// What was built does not decode.
    #[error(transparent)]
    Decode(#[from] crate::Error),
    #[error(transparent)]
    Netlist(#[from] NetlistError),
    #[error("the Verilog and the routing disagree:{}", lines(.0))]
    Disagree(Vec<Problem>),
}

fn lines(problems: &[Problem]) -> String {
    problems
        .iter()
        .map(|problem| format!("\n  {problem}"))
        .collect()
}

/// A place where what the routing makes is not what the Verilog says.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Problem {
    #[error("{what}: {verilog} in the Verilog, {built} as built")]
    Differs {
        what: String,
        verilog: String,
        built: String,
    },
    #[error("{0}: in the Verilog, and not as built")]
    NotBuilt(String),
    #[error("{0}: as built, and not in the Verilog")]
    NotInVerilog(String),
    #[error("{pin}: on {net} in the Verilog, and not routed")]
    NotRouted { pin: String, net: String },
    #[error("{pin}: on {net} by the routing, and on nothing in the Verilog")]
    RoutedAlone { pin: String, net: String },
    #[error("{0}: in use, and nothing drives it")]
    Undriven(String),
    #[error("{pin}: on {net} in the Verilog, and on {routed}'s net by the routing")]
    OtherNet {
        pin: String,
        net: String,
        routed: String,
    },
    #[error("bits {0} are on, and nothing explains them")]
    Unexplained(String),
}

/// Builds the bitstream, and checks it.
///
/// # Errors
///
/// When the two do not make a bitstream, or disagree.
pub fn build(netlist: &Netlist, routing: &Routing) -> Result<Encoded, BuildError> {
    let (configuration, unexplained) = configuration(netlist, routing)?;
    let design = Design::decode(&configuration, netlist.part, netlist.package)?;
    let problems = problems(netlist, routing, &design)?;
    if !problems.is_empty() {
        return Err(BuildError::Disagree(problems));
    }
    Ok(Encoded {
        bytes: routing
            .file
            .write(configuration, &encode::states_of(&design))?,
        unexplained,
    })
}

/// The configuration that the two make, whether or not they agree.
pub(crate) fn configuration(
    netlist: &Netlist,
    routing: &Routing,
) -> Result<(Vec<u8>, usize), EncodeError> {
    Source {
        part: netlist.part,
        header: &routing.header,
        settings: netlist.settings(),
        hidden: &routing.options,
        connections: routing.connections().collect(),
        directions: &routing.directions,
        unexplained: &routing.unexplained,
    }
    .configuration()
}

/// Where a decode is not what the Verilog says.
pub(crate) fn problems(
    netlist: &Netlist,
    routing: &Routing,
    design: &Design,
) -> Result<Vec<Problem>, NetlistError> {
    let built = Netlist::of(design)?;
    let mut problems = Vec::new();
    differ("", &netlist.options, &built.options, &mut problems);
    differ("port ", &netlist.ports, &built.ports, &mut problems);
    let index = |netlist: &'_ Netlist| -> BTreeMap<String, Block> {
        netlist.blocks.iter().cloned().collect()
    };
    let (wanted, found) = (index(netlist), index(&built));
    let missing = found.keys().filter(|name| !wanted.contains_key(*name));
    problems.extend(missing.cloned().map(Problem::NotInVerilog));
    for (name, block) in &wanted {
        let Some(built) = found.get(name) else {
            problems.push(Problem::NotBuilt(name.clone()));
            continue;
        };
        let options = |block: &Block| -> BTreeMap<&str, String> {
            let parameters = block.cell.parameters().into_iter();
            parameters.chain(block.cell.attributes()).collect()
        };
        let what = format!("{name} ");
        if block.cell.module() == built.cell.module() {
            differ(&what, &options(block), &options(built), &mut problems);
        } else {
            problems.push(Problem::Differs {
                what: name.clone(),
                verilog: block.cell.module().to_owned(),
                built: built.cell.module().to_owned(),
            });
        }
    }
    problems.extend(pins(netlist, routing, design, &wanted, &found));
    let given: BTreeSet<&String> = routing
        .unexplained
        .iter()
        .flat_map(|found| &found.bits)
        .collect();
    let bits = design.unexplained.iter().flat_map(|found| &found.bits);
    let bits: Vec<&str> = bits
        .filter(|bit| !given.contains(bit))
        .map(String::as_str)
        .collect();
    if !bits.is_empty() {
        problems.push(Problem::Unexplained(bits.join(" ")));
    }
    Ok(problems)
}

/// Each key whose value is not the same in both.
fn differ<K: fmt::Display + Ord, V: fmt::Display + PartialEq>(
    what: &str,
    verilog: &BTreeMap<K, V>,
    built: &BTreeMap<K, V>,
    problems: &mut Vec<Problem>,
) {
    let show = |value: Option<&V>| value.map_or_else(|| "nothing".to_owned(), V::to_string);
    let keys: BTreeSet<&K> = verilog.keys().chain(built.keys()).collect();
    for key in keys {
        let (wanted, found) = (verilog.get(key), built.get(key));
        if wanted != found {
            problems.push(Problem::Differs {
                what: format!("{what}{key}"),
                verilog: show(wanted),
                built: show(found),
            });
        }
    }
}

/// The net each pin is on by the routing, whether or not its block uses it,
/// by the name of what drives the net.
pub(crate) fn routed(design: &Design) -> HashMap<String, String> {
    let mut nets = HashMap::new();
    let mut join = |name: &str, pins: &mut dyn Iterator<Item = &String>| {
        nets.extend(pins.map(|pin| (pin.clone(), name.to_owned())));
    };
    for net in &design.nets {
        let pins = [&net.sources, &net.destinations, &net.tied];
        join(&net.name, &mut pins.into_iter().flatten());
    }
    // Outputs on one net each have its connections.
    let mut names: HashMap<&[String], &str> = HashMap::new();
    for output in &design.unloaded {
        let name = names.entry(&output.connections).or_insert(&output.pin);
        join(name, &mut output.tied.iter().chain([&output.pin]));
    }
    for note in &design.undriven {
        if let Some(name) = note.pins.first() {
            join(name, &mut note.pins.iter());
        }
    }
    for (pad, block) in &design.iobs {
        if let Some(net) = dedicated_net(design, block) {
            nets.insert(format!("{pad}.{PAD}"), net);
        }
    }
    nets
}

/// Where the pins are not joined as the Verilog has them.
fn pins(
    netlist: &Netlist,
    routing: &Routing,
    design: &Design,
    wanted: &BTreeMap<String, Block>,
    found: &BTreeMap<String, Block>,
) -> Vec<Problem> {
    let routed = routed(design);
    let mut problems = Vec::new();
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    for (name, block) in wanted {
        let Some(built) = found.get(name) else {
            continue;
        };
        for ((port, role, connection), (_, _, as_built)) in block.pins().zip(built.pins()) {
            let pin = format!("{name}.{port}");
            match (role, connection, as_built) {
                (Role::Reset, Connection::Net(net), _) => {
                    if !netlist.resets.contains(net) {
                        problems.push(Problem::Differs {
                            what: pin,
                            verilog: net.clone(),
                            built: "the inverse of RESET".to_owned(),
                        });
                    }
                }
                (Role::Input, Connection::Net(net), _) => inputs.push((pin, net)),
                (Role::Output, Connection::Net(net), _) => outputs.push((pin, net)),
                (Role::Pad, Connection::Net(net), Connection::Net(port)) => {
                    if net != port && netlist.ports.contains_key(port) {
                        problems.push(Problem::Differs {
                            what: pin.clone(),
                            verilog: net.clone(),
                            built: port.clone(),
                        });
                    }
                    outputs.push((pin, net));
                }
                (_, _, Connection::Net(net)) => problems.push(Problem::RoutedAlone {
                    pin,
                    net: net.clone(),
                }),
                (_, _, Connection::Unrouted(_)) if !routing.unrouted.contains(&pin) => {
                    problems.push(Problem::Undriven(pin));
                }
                _ => {}
            }
        }
    }
    // The outputs first, so that it is an input that is on the wrong net.
    let outputs = outputs.into_iter().map(|(pin, net)| {
        // An output or a pad that is not routed is a net of its own.
        let routed = routed.get(&pin).unwrap_or(&pin).clone();
        (pin, net, Some(routed))
    });
    let inputs = inputs.into_iter().map(|(pin, net)| {
        let routed = routed.get(&pin).cloned();
        (pin, net, routed)
    });
    let mut routed_of: HashMap<&String, String> = HashMap::new();
    let mut net_of: HashMap<String, &String> = HashMap::new();
    for (pin, net, routed) in outputs.chain(inputs) {
        let Some(routed) = routed else {
            problems.push(Problem::NotRouted {
                pin,
                net: net.clone(),
            });
            continue;
        };
        let is_same = *routed_of.entry(net).or_insert_with(|| routed.clone()) == routed
            && *net_of.entry(routed.clone()).or_insert(net) == net;
        if !is_same {
            problems.push(Problem::OtherNet {
                pin,
                net: net.clone(),
                routed,
            });
        }
    }
    problems
}
