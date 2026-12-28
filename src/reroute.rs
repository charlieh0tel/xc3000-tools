//! Routing the connections that a changed Verilog asks for and a routing
//! file does not have, by XACT's APR, with all else as it was.
//!
//! [`Plan::new`] finds the nets whose pins changed, and gives the design to
//! route: every net without what `MakeBits`'s tie option added, which takes
//! the interconnect that a route needs, and the changed nets without the
//! connections to the pins they lost.  The caller has APR route it, and
//! `MakeBits` build the result, and tie it down again if it was tied.
//! [`Plan::finish`] takes the routing of the two bitstreams, and nothing
//! else, and builds the Verilog's bitstream with it.

use std::collections::{BTreeMap, BTreeSet};

use thiserror::Error;

use crate::build::{self, BuildError};
use crate::cell::LogicCell;
use crate::design::{self, Design, dedicated_input};
use crate::encode::{self, EncodeError};
use crate::lca::{self, Net, Wiring};
use crate::netlist::{Cell, Connection, Netlist, NetlistError, Role};
use crate::part::Part;
use crate::routing::{Routing, RoutingError};
use crate::table::{Table, TableError};

/// Why a design cannot be routed.
#[derive(Debug, Error)]
pub enum RerouteError {
    #[error("APR routes the XC3042, and not the {0}")]
    Part(Part),
    #[error("{pin}: on {net} in the Verilog, which nothing drives")]
    Undriven { pin: String, net: String },
    #[error("{pin} is to be on {net} with another output that it is not on a net with now")]
    Output { pin: String, net: String },
    #[error("{pin}: the pad has the net {net}, which no block's pin can be on")]
    Pad { pin: String, net: String },
    #[error("APR did not route {net} to {}", .pins.join(", "))]
    NotRouted { net: String, pins: Vec<String> },
    #[error("{net} did not change, and was routed again: without {}, with {}", .gone.join(" "), .new.join(" "))]
    Moved {
        net: String,
        gone: Vec<String>,
        new: Vec<String>,
    },
    #[error(transparent)]
    Encode(#[from] EncodeError),
    #[error(transparent)]
    Decode(#[from] crate::Error),
    #[error(transparent)]
    Netlist(#[from] NetlistError),
    #[error(transparent)]
    Routing(#[from] RoutingError),
    #[error("as routed: {0}")]
    Build(#[from] BuildError),
    #[error(transparent)]
    Table(#[from] TableError),
}

/// A net whose pins changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The pin that drives it.
    pub net: String,
    /// The pins it is to be routed to.
    pub added: Vec<String>,
    /// The pins it is no longer on.
    pub removed: Vec<String>,
}

/// What is to be routed.
#[derive(Debug)]
pub struct Plan {
    netlist: Netlist,
    /// As given, without the options of the blocks that are now otherwise.
    routing: Routing,
    /// The configuration of the Verilog's blocks and the routing as given.
    before: Vec<u8>,
    changes: Vec<Change>,
    /// The nets given to APR, by the pins that drive them.
    nets: BTreeMap<String, Net>,
    lca: String,
    constraints: String,
}

/// A design routed again.
#[derive(Debug)]
pub struct Rerouted {
    pub bitstream: Vec<u8>,
    pub routing: Routing,
    /// How many of the configuration's bits the new routing changed.
    pub bits: usize,
}

/// The pins of a net in the Verilog.
#[derive(Debug, Default)]
struct Pins {
    drivers: Vec<String>,
    loads: BTreeSet<String>,
}

impl Plan {
    /// What of the Verilog the routing does not have.
    ///
    /// # Errors
    ///
    /// When APR cannot route the part, or the Verilog asks for what no
    /// routing makes.
    pub fn new(netlist: Netlist, mut routing: Routing) -> Result<Self, RerouteError> {
        let table = Table::of(netlist.part)?;
        let mut before = decode(&netlist, &routing)?;
        let stale = stale(&netlist, &routing, &before.1);
        if !stale.is_empty() {
            routing.options.retain(|element, _| {
                !element
                    .split_once('.')
                    .is_some_and(|(block, _)| stale.contains(block))
            });
            before = decode(&netlist, &routing)?;
        }
        let (before, design) = before;
        let wiring = Wiring::of(table);
        let mut nets = BTreeMap::new();
        let mut changes = Vec::new();
        let mut kept = BTreeSet::new();
        for (name, pins) in wanted(&netlist, table)? {
            let existing = design
                .nets
                .iter()
                .find(|net| net.sources.contains(&pins.drivers[0]));
            let pin = pins
                .drivers
                .iter()
                .find(|pin| existing.is_some_and(|net| !net.sources.contains(pin)));
            if let Some(pin) = pin {
                return Err(RerouteError::Output {
                    pin: pin.clone(),
                    net: name,
                });
            }
            let driver = existing.map_or_else(|| pins.drivers[0].clone(), |net| net.name.clone());
            let (net, change) = changed(&driver, &pins, existing, &wiring);
            kept.insert(driver.clone());
            nets.insert(driver, net);
            changes.extend(change);
        }
        let gone = design.nets.iter().filter(|net| !kept.contains(&net.name));
        changes.extend(gone.map(|net| Change {
            net: net.name.clone(),
            added: Vec::new(),
            removed: net.destinations.clone(),
        }));
        if netlist.part != Part::Xc3042 && !changes.is_empty() {
            return Err(RerouteError::Part(netlist.part));
        }
        let given: Vec<Net> = nets.values().cloned().collect();
        let is_changed = |net: &&String| changes.iter().any(|change| change.net == **net);
        let moved = nets
            .keys()
            .filter(is_changed)
            .flat_map(|net| &nets[net].pins);
        Ok(Self {
            constraints: lca::constraints(&netlist, moved),
            lca: lca::write(&netlist, &design, &given, &wiring),
            netlist,
            routing,
            before,
            changes,
            nets,
        })
    }

    /// The nets that changed; if none did, there is nothing to route.
    #[must_use]
    pub fn changes(&self) -> &[Change] {
        &self.changes
    }

    /// The design for APR, as an LCA file.
    #[must_use]
    pub fn lca(&self) -> &str {
        &self.lca
    }

    /// The constraints for APR, as a CST file.
    #[must_use]
    pub fn constraints(&self) -> &str {
        &self.constraints
    }

    /// Whether what the design does not use was tied down, and is to be
    /// again.
    #[must_use]
    pub fn is_tied(&self) -> bool {
        self.routing.tied_down
    }

    /// The Verilog's bitstream with the routing of the one that `MakeBits`
    /// built of what APR routed, and of that tied down, if it is to be.
    ///
    /// # Errors
    ///
    /// When a pin is not routed, a net that did not change is routed
    /// otherwise, or the routing does not make the Verilog's design.
    pub fn finish(&self, routed: &[u8], tied: Option<&[u8]>) -> Result<Rerouted, RerouteError> {
        let (part, package) = (self.netlist.part, self.netlist.package);
        let routed = Design::decode(routed, part, package)?;
        for (driver, wanted) in &self.nets {
            let found = routed.nets.iter().find(|net| net.sources.contains(driver));
            self.check(driver, wanted, found)?;
        }
        let last = tied
            .map(|bytes| Design::decode(bytes, part, package))
            .transpose()?;
        // Tying down only adds.
        if let Some(tied) = &last {
            for net in &routed.nets {
                let found = tied
                    .nets
                    .iter()
                    .find(|other| other.sources.contains(&net.name));
                let has = |name: &&String| found.is_some_and(|net| net.connections.contains(name));
                let gone: Vec<String> = net
                    .connections
                    .iter()
                    .filter(|name| !has(name))
                    .cloned()
                    .collect();
                if !gone.is_empty() {
                    return Err(RerouteError::Moved {
                        net: net.name.clone(),
                        gone,
                        new: Vec::new(),
                    });
                }
            }
        }
        self.build(last.as_ref().unwrap_or(&routed))
    }

    /// Holds a net as APR routed it to the net as given.
    fn check(
        &self,
        driver: &String,
        given: &Net,
        found: Option<&design::Net>,
    ) -> Result<(), RerouteError> {
        let joined: BTreeSet<&String> = found
            .into_iter()
            .flat_map(|net| [&net.sources, &net.destinations, &net.tied])
            .flatten()
            .collect();
        let missing: Vec<String> = given
            .pins
            .iter()
            .filter(|pin| !joined.contains(pin))
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(RerouteError::NotRouted {
                net: driver.clone(),
                pins: missing,
            });
        }
        let found: BTreeSet<String> = found
            .iter()
            .flat_map(|net| &net.connections)
            .cloned()
            .collect();
        let is_changed = self.changes.iter().any(|change| change.net == *driver);
        if !is_changed && found != given.connections {
            return Err(RerouteError::Moved {
                net: driver.clone(),
                gone: given.connections.difference(&found).cloned().collect(),
                new: found.difference(&given.connections).cloned().collect(),
            });
        }
        Ok(())
    }

    /// The Verilog's bitstream with a design's routing.
    fn build(&self, routed: &Design) -> Result<Rerouted, RerouteError> {
        let nets = routed.nets.iter().map(|net| &net.connections);
        let unloaded = routed.unloaded.iter().map(|output| &output.connections);
        let undriven = routed.undriven.iter().map(|note| &note.connections);
        let mut routing = self.routing.clone();
        routing.options = self.options(routed)?;
        routing.directions.clone_from(&routed.directions);
        routing.nets.clear();
        routing.unused = nets
            .chain(unloaded)
            .chain(undriven)
            .flatten()
            .cloned()
            .collect();
        let bitstream = build::build(&self.netlist, &routing)?.bytes;
        let (after, _) = build::configuration(&self.netlist, &routing)?;
        let differ = self
            .before
            .iter()
            .zip(&after)
            .map(|(before, after)| (before ^ after).count_ones());
        let design = Design::decode(&bitstream, self.netlist.part, self.netlist.package)?;
        Ok(Rerouted {
            bits: differ.sum::<u32>() as usize,
            routing: Routing::of(&design)?,
            bitstream,
        })
    }

    /// The options that the Verilog does not have: of its blocks and the
    /// pads, those there were, and of the other logic blocks, those that
    /// tying them down gave them.
    fn options(&self, routed: &Design) -> Result<encode::Settings, RerouteError> {
        let blocks: BTreeSet<&str> = self
            .netlist
            .blocks
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        let is_kept = |element: &str| {
            let block = element.split_once('.').map_or(element, |(block, _)| block);
            blocks.contains(block) || block.starts_with("PAD")
        };
        let shown = self.netlist.settings();
        let all = encode::all_settings(routed);
        let others = encode::changes(Table::of(self.netlist.part)?, &all)
            .filter(|&(element, value)| {
                !is_kept(element) && shown.get(element).is_none_or(|shown| shown != value)
            })
            .map(|(element, value)| (element.to_owned(), value.to_owned()));
        let kept = self
            .routing
            .options
            .iter()
            .filter(|(element, _)| is_kept(element));
        Ok(kept
            .map(|(element, value)| (element.clone(), value.clone()))
            .chain(others)
            .collect())
    }
}

/// The configuration of a Verilog's blocks and a routing, and its decode.
fn decode(netlist: &Netlist, routing: &Routing) -> Result<(Vec<u8>, Design), RerouteError> {
    let (configuration, _) = build::configuration(netlist, routing)?;
    let design = Design::decode(&configuration, netlist.part, netlist.package)?;
    Ok((configuration, design))
}

/// The logic blocks that the routing file's options make other than the
/// Verilog has them, as when they were not in the Verilog it was made with.
fn stale(netlist: &Netlist, routing: &Routing, design: &Design) -> BTreeSet<String> {
    let has_options = |tile: &str| {
        let mut elements = routing.options.keys();
        elements.any(|element| {
            element
                .split_once('.')
                .is_some_and(|(block, _)| block == tile)
        })
    };
    netlist
        .blocks
        .iter()
        .filter(|(tile, block)| match &block.cell {
            Cell::Logic(cell) => design
                .clbs
                .get(tile)
                .is_none_or(|built| LogicCell::of(built) != *cell),
            _ => false,
        })
        .map(|(tile, _)| tile.clone())
        .filter(|tile| has_options(tile))
        .collect()
}

/// Each net of the Verilog that something loads, by its name there.
fn wanted(netlist: &Netlist, table: &Table) -> Result<BTreeMap<String, Pins>, RerouteError> {
    let mut nets: BTreeMap<String, Pins> = BTreeMap::new();
    let mut pads = BTreeMap::new();
    for (name, block) in &netlist.blocks {
        for (port, role, connection) in block.pins() {
            let Connection::Net(net) = connection else {
                continue;
            };
            let pin = format!("{name}.{port}");
            match role {
                Role::Reset => {}
                Role::Input => {
                    nets.entry(net.clone()).or_default().loads.insert(pin);
                }
                Role::Output => nets.entry(net.clone()).or_default().drivers.push(pin),
                Role::Pad => {
                    if let Some(input) = dedicated_input(table, name) {
                        let drivers = &mut nets.entry(net.clone()).or_default().drivers;
                        drivers.push(format!("{input}.I"));
                    }
                    pads.insert(net, pin);
                }
            }
        }
    }
    nets.retain(|_, pins| !pins.loads.is_empty());
    for (net, pins) in &nets {
        if pins.drivers.is_empty() {
            let net = net.clone();
            return Err(match (pads.get(&net), pins.loads.first()) {
                (Some(pin), _) => RerouteError::Pad {
                    pin: pin.clone(),
                    net,
                },
                (None, pin) => RerouteError::Undriven {
                    pin: pin.cloned().unwrap_or_default(),
                    net,
                },
            });
        }
    }
    Ok(nets)
}

/// A net as APR is to be given it, and how its pins changed, if they did.
fn changed(
    driver: &str,
    pins: &Pins,
    existing: Option<&design::Net>,
    wiring: &Wiring<'_>,
) -> (Net, Option<Change>) {
    let mut net = Net::default();
    let mut removed = Vec::new();
    if let Some(existing) = existing {
        net.pins.extend(
            existing
                .sources
                .iter()
                .chain(&existing.destinations)
                .cloned(),
        );
        net.connections.extend(existing.connections.iter().cloned());
        for pin in existing
            .tied
            .iter()
            .filter(|pin| !pins.loads.contains(*pin))
        {
            net.connections
                .retain(|name| !wiring.nodes(name).contains(pin.as_str()));
        }
        net.pins.extend(
            existing
                .tied
                .iter()
                .filter(|pin| pins.loads.contains(*pin))
                .cloned(),
        );
        for pin in existing
            .destinations
            .iter()
            .filter(|pin| !pins.loads.contains(*pin))
        {
            wiring.remove(&mut net, pin);
            removed.push(pin.clone());
        }
    }
    let added: Vec<String> = pins
        .loads
        .iter()
        .filter(|pin| !net.pins.contains(*pin))
        .cloned()
        .collect();
    net.pins.extend(pins.drivers.iter().cloned());
    net.pins.extend(added.iter().cloned());
    let is_changed = !added.is_empty() || !removed.is_empty();
    let change = is_changed.then(|| Change {
        net: driver.to_owned(),
        added,
        removed,
    });
    (net, change)
}
