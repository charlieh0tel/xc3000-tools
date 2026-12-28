//! A design as structural Verilog has it: instances of the models in
//! `verilog/xc3000.v`, and what is on each of their pins.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use thiserror::Error;

use crate::cell::{IoCell, LogicCell};
use crate::design::{Design, Net};
use crate::encode::Settings;
use crate::io_block::IoBlock;
use crate::part::{Package, Part};

/// The net on every storage element's reset, and the port it is the
/// inverse of.
pub(crate) const GLOBAL_RESET: &str = "GR";
pub(crate) const RESET: &str = "RESET";
pub(crate) const PAD: &str = "PAD";
/// The attributes of the module.
pub(crate) const PART: &str = "PART";
pub(crate) const PACKAGE: &str = "PACKAGE";
const OPTION: &str = "OPTION_";
/// What Yosys calls an inverter.
const INVERTER: &str = "$not";
const OSCILLATOR: &str = "OSC.O";
/// How it writes what is on a pin tied Low.
const LOW: &str = "0";

/// Why there is no netlist.
#[derive(Debug, Error)]
pub enum NetlistError {
    #[error("not what Yosys writes: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0} modules have the attribute PART, not one")]
    Modules(usize),
    #[error("the attribute {name} is {value:?}")]
    Attribute { name: &'static str, value: String },
    #[error("{place}: {kind} is no block of the part: the Verilog is to be structural")]
    Kind { place: String, kind: String },
    #[error("{block}: {problem}")]
    Block {
        block: String,
        problem: serde_json::Error,
    },
    #[error("{pin}: {problem}")]
    Pin { pin: String, problem: &'static str },
    #[error("the oscillator drives a net, and has no model")]
    Oscillator,
}

/// A module's ports, instances, and attributes.
#[derive(Debug, Clone)]
pub struct Netlist {
    pub(crate) part: Part,
    pub(crate) package: Package,
    pub(crate) options: Settings,
    pub(crate) ports: BTreeMap<String, Direction>,
    /// The nets that are the inverse of [`RESET`].
    pub(crate) resets: BTreeSet<String>,
    /// The blocks, by the names the decoder has for them.
    pub(crate) blocks: Vec<(String, Block)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Direction {
    Input,
    Output,
    Inout,
}

impl fmt::Display for Direction {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Input => "input",
            Self::Output => "output",
            Self::Inout => "inout",
        })
    }
}

/// A block, and what is on its pins, in the order of the model's ports.
#[derive(Debug, Clone)]
pub(crate) struct Block {
    pub(crate) cell: Cell,
    pub(crate) pins: Vec<(&'static str, Connection)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Cell {
    Logic(LogicCell),
    Io(IoCell),
    Buffer,
    ThreeState,
    PullUp,
}

/// What a port of a model is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Input,
    Output,
    Pad,
    Reset,
}

/// What is on a pin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Connection {
    /// A net, by its name in Verilog.
    Net(String),
    /// Nothing, of an input: it is written as Low.
    Low,
    /// Nothing, of an input the block uses: the pin, by its name.
    Unrouted(String),
    /// Nothing, of an output.
    Open,
}

const LOGIC_PORTS: [(&str, Role); 12] = [
    ("A", Role::Input),
    ("B", Role::Input),
    ("C", Role::Input),
    ("D", Role::Input),
    ("E", Role::Input),
    ("DI", Role::Input),
    ("EC", Role::Input),
    ("K", Role::Input),
    ("RD", Role::Input),
    (GLOBAL_RESET, Role::Reset),
    ("X", Role::Output),
    ("Y", Role::Output),
];
const IO_PORTS: [(&str, Role); 8] = [
    (PAD, Role::Pad),
    ("O", Role::Input),
    ("T", Role::Input),
    ("OK", Role::Input),
    ("IK", Role::Input),
    (GLOBAL_RESET, Role::Reset),
    ("I", Role::Output),
    ("Q", Role::Output),
];
const BUFFER_PORTS: [(&str, Role); 2] = [("I", Role::Input), ("O", Role::Output)];
const THREE_STATE_PORTS: [(&str, Role); 3] =
    [("I", Role::Input), ("T", Role::Input), ("O", Role::Output)];
const PULL_UP_PORTS: [(&str, Role); 1] = [("O", Role::Output)];

/// A model in `verilog/xc3000.v`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Model {
    Logic,
    Io,
    Buffer,
    ThreeState,
    PullUp,
}

impl Model {
    const ALL: [Self; 5] = [
        Self::Logic,
        Self::Io,
        Self::Buffer,
        Self::ThreeState,
        Self::PullUp,
    ];

    fn module(self) -> &'static str {
        match self {
            Self::Logic => "xc3000_clb",
            Self::Io => "xc3000_iob",
            Self::Buffer => "xc3000_buffer",
            Self::ThreeState => "xc3000_tbuf",
            Self::PullUp => "xc3000_pullup",
        }
    }

    fn ports(self) -> &'static [(&'static str, Role)] {
        match self {
            Self::Logic => &LOGIC_PORTS,
            Self::Io => &IO_PORTS,
            Self::Buffer => &BUFFER_PORTS,
            Self::ThreeState => &THREE_STATE_PORTS,
            Self::PullUp => &PULL_UP_PORTS,
        }
    }
}

impl Cell {
    fn model(&self) -> Model {
        match self {
            Self::Logic(_) => Model::Logic,
            Self::Io(_) => Model::Io,
            Self::Buffer => Model::Buffer,
            Self::ThreeState => Model::ThreeState,
            Self::PullUp => Model::PullUp,
        }
    }

    /// The model's module.
    pub(crate) fn module(&self) -> &'static str {
        self.model().module()
    }

    pub(crate) fn parameters(&self) -> Vec<(&'static str, String)> {
        match self {
            Self::Logic(cell) => cell.parameters(),
            Self::Io(cell) => cell.parameters(),
            Self::Buffer | Self::ThreeState | Self::PullUp => Vec::new(),
        }
    }

    pub(crate) fn attributes(&self) -> Vec<(&'static str, String)> {
        match self {
            Self::Io(cell) => cell.attributes(),
            Self::Logic(_) | Self::Buffer | Self::ThreeState | Self::PullUp => Vec::new(),
        }
    }

    fn settings(&self, name: &str) -> Vec<(String, String)> {
        match self {
            Self::Logic(cell) => cell.settings(name),
            Self::Io(cell) => cell.settings(name),
            Self::Buffer | Self::ThreeState | Self::PullUp => Vec::new(),
        }
    }

    fn read(model: Model, cell: &YosysCell) -> Result<Self, serde_json::Error> {
        let mut options = cell.parameters.clone();
        let plain = |options: Map<String, Value>, cell| {
            serde_json::from_value::<NoParameters>(options.into()).map(|NoParameters {}| cell)
        };
        Ok(match model {
            Model::Logic => Self::Logic(serde_json::from_value(options.into())?),
            Model::Io => {
                for name in IoCell::ATTRIBUTES {
                    if let Some(value) = cell.attributes.get(name) {
                        options.insert(name.to_owned(), value.clone());
                    }
                }
                Self::Io(serde_json::from_value(options.into())?)
            }
            Model::Buffer => plain(options, Self::Buffer)?,
            Model::ThreeState => plain(options, Self::ThreeState)?,
            Model::PullUp => plain(options, Self::PullUp)?,
        })
    }
}

/// The parameters of a model that has none.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoParameters {}

impl Block {
    /// A decoded block, by the nets on its pins in use.
    fn of(
        name: &str,
        cell: Cell,
        pad: Option<String>,
        pins: &BTreeMap<String, Option<usize>>,
        design: &Design,
    ) -> Self {
        let net = |id: usize| Connection::Net(identifier(&design.nets[id].name));
        let ports = cell.model().ports().iter();
        let pins = ports
            .map(|&(pin, role)| {
                let connection = match (role, pins.get(pin)) {
                    (Role::Pad, _) => pad.clone().map_or(Connection::Open, Connection::Net),
                    (Role::Reset, _) => Connection::Net(GLOBAL_RESET.to_owned()),
                    (_, Some(&Some(id))) => net(id),
                    (Role::Input, Some(None)) => Connection::Unrouted(format!("{name}.{pin}")),
                    (Role::Input, None) => Connection::Low,
                    (Role::Output, _) => Connection::Open,
                };
                (pin, connection)
            })
            .collect();
        Self { cell, pins }
    }

    /// The pins, with what each is.
    pub(crate) fn pins(&self) -> impl Iterator<Item = (&'static str, Role, &Connection)> {
        let roles = self.cell.model().ports().iter().map(|&(_, role)| role);
        self.pins
            .iter()
            .zip(roles)
            .map(|((pin, connection), role)| (*pin, role, connection))
    }
}

/// A name in Verilog, of a pin or a block.
pub(crate) fn identifier(name: &str) -> String {
    name.replace('.', "_")
}

/// The net a pad drives by its dedicated clock input, if one does.
pub(crate) fn dedicated_net(design: &Design, block: &IoBlock) -> Option<String> {
    let input = format!("{}.I", block.dedicated_clock.as_ref()?);
    let is_there = design.nets.iter().any(|net| net.name == input);
    is_there.then_some(input)
}

/// The net on a pad: the package pin's port, or for a pad with no pin a
/// wire.
pub(crate) fn pad_net(pad: &str, block: &IoBlock) -> String {
    if block.bonded {
        block.pin.clone()
    } else {
        format!("{pad}_{PAD}")
    }
}

/// The decoder's name for an option of the part, and the attribute that
/// has it.
pub(crate) fn option_attribute(option: &str) -> String {
    format!("{OPTION}{}", option.replace('-', "_").to_uppercase())
}

fn attribute_option(attribute: &str) -> Option<String> {
    let option = attribute.strip_prefix(OPTION)?;
    Some(option.replace('_', "-").to_lowercase())
}

impl Netlist {
    /// A decoded design's, as Yosys would read it from the Verilog.
    ///
    /// # Errors
    ///
    /// When the design uses what has no model.
    pub fn of(design: &Design) -> Result<Self, NetlistError> {
        let mut netlist = Self::written(design)?;
        // A dedicated clock input is one net with its pad.
        for (pad, block) in &design.iobs {
            let Some(input) = dedicated_net(design, block) else {
                continue;
            };
            let input = Connection::Net(identifier(&input));
            let blocks = netlist.blocks.iter_mut();
            let pins = blocks.flat_map(|(_, block)| &mut block.pins);
            for (_, connection) in pins.filter(|(_, connection)| *connection == input) {
                *connection = Connection::Net(pad_net(pad, block));
            }
        }
        Ok(netlist)
    }

    /// A decoded design's, with the nets' names in the Verilog, where an
    /// assignment gives a net a second one.  A block that is configured and connected to
    /// nothing, as `MakeBits`'s tie option leaves those not in use, is not
    /// in it.
    ///
    /// # Errors
    ///
    /// When the design uses what has no model.
    pub(crate) fn written(design: &Design) -> Result<Self, NetlistError> {
        let oscillator = |net: &Net| net.sources.iter().any(|pin| pin == OSCILLATOR);
        if design.nets.iter().any(oscillator) {
            return Err(NetlistError::Oscillator);
        }
        let mut ports = BTreeMap::from([(RESET.to_owned(), Direction::Input)]);
        let mut blocks = Vec::new();
        for (name, buffer) in &design.clocks {
            blocks.push((
                name,
                Block::of(name, Cell::Buffer, None, &buffer.pins, design),
            ));
        }
        for (pad, block) in &design.iobs {
            if block.pins.is_empty() && dedicated_net(design, block).is_none() {
                continue;
            }
            if block.bonded {
                let is_read = block.input.direct || block.input.registered;
                let direction = match (block.output.enabled, is_read) {
                    (true, true) => Direction::Inout,
                    (true, false) => Direction::Output,
                    (false, _) => Direction::Input,
                };
                ports.insert(block.pin.clone(), direction);
            }
            let cell = Cell::Io(IoCell::of(block));
            let net = pad_net(pad, block);
            blocks.push((pad, Block::of(pad, cell, Some(net), &block.pins, design)));
        }
        for (tile, block) in design
            .clbs
            .iter()
            .filter(|(_, block)| !block.pins.is_empty())
        {
            let cell = Cell::Logic(LogicCell::of(block));
            blocks.push((tile, Block::of(tile, cell, None, &block.pins, design)));
        }
        for (named, cell) in [
            (&design.tribufs, Cell::ThreeState),
            (&design.pullups, Cell::PullUp),
        ] {
            for (name, block) in named {
                blocks.push((
                    name,
                    Block::of(name, cell.clone(), None, &block.pins, design),
                ));
            }
        }
        Ok(Self {
            part: design.part,
            package: design.package,
            options: design.options.clone(),
            ports,
            resets: BTreeSet::from([GLOBAL_RESET.to_owned()]),
            blocks: blocks
                .into_iter()
                .map(|(name, block)| (name.clone(), block))
                .collect(),
        })
    }

    /// The module that Yosys read, as its `write_json` has it: the one with
    /// the attribute PART.
    ///
    /// # Errors
    ///
    /// When it is not structural Verilog over the models, as
    /// [`write`](crate::verilog::write) writes it.
    pub fn read(json: &str) -> Result<Self, NetlistError> {
        let file: YosysFile = serde_json::from_str(json)?;
        let modules: Vec<YosysModule> = file
            .modules
            .into_values()
            .filter(|module| module.attributes.contains_key(PART))
            .collect();
        let count = modules.len();
        let [module] =
            <[YosysModule; 1]>::try_from(modules).map_err(|_| NetlistError::Modules(count))?;
        let names = module.net_names();
        let mut resets = BTreeSet::new();
        let mut blocks = Vec::new();
        for (name, cell) in &module.cells {
            let on = |port: &str| cell.connection(port).map(|bit| names.of(bit));
            if cell.kind == INVERTER && on("A").as_deref() == Some(RESET) {
                resets.extend(on("Y"));
                continue;
            }
            let model = Model::ALL
                .into_iter()
                .find(|model| model.module() == cell.kind);
            let model = model.ok_or_else(|| NetlistError::Kind {
                place: cell.place(name),
                kind: cell.kind.clone(),
            })?;
            blocks.push(cell.block(name, model, &names)?);
        }
        let attribute = |name: &'static str| {
            let value = module.attributes.get(name).and_then(Value::as_str);
            value.unwrap_or_default().trim_end().to_owned()
        };
        Ok(Self {
            part: known(PART, attribute(PART))?,
            package: known(PACKAGE, attribute(PACKAGE))?,
            options: module
                .attributes
                .iter()
                .filter_map(|(name, value)| {
                    Some((attribute_option(name)?, value.as_str()?.to_owned()))
                })
                .collect(),
            ports: module
                .ports
                .into_iter()
                .map(|(name, port)| (name, port.direction))
                .collect(),
            resets,
            blocks,
        })
    }

    /// The options as the Verilog has them.
    pub(crate) fn settings(&self) -> Settings {
        let mut settings = self.options.clone();
        settings.extend(
            self.blocks
                .iter()
                .flat_map(|(name, block)| block.cell.settings(name)),
        );
        settings
    }
}

fn known<T: DeserializeOwned>(name: &'static str, value: String) -> Result<T, NetlistError> {
    serde_json::from_value(Value::String(value.clone()))
        .map_err(|_| NetlistError::Attribute { name, value })
}

/// What Yosys's `write_json` writes, as far as it is read here.
#[derive(Debug, Deserialize)]
struct YosysFile {
    modules: BTreeMap<String, YosysModule>,
}

#[derive(Debug, Deserialize)]
struct YosysModule {
    #[serde(default)]
    attributes: BTreeMap<String, Value>,
    ports: BTreeMap<String, YosysPort>,
    cells: BTreeMap<String, YosysCell>,
    netnames: BTreeMap<String, YosysNet>,
}

#[derive(Debug, Deserialize)]
struct YosysPort {
    direction: Direction,
    bits: Vec<Bit>,
}

#[derive(Debug, Deserialize)]
struct YosysCell {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    parameters: Map<String, Value>,
    #[serde(default)]
    attributes: Map<String, Value>,
    connections: BTreeMap<String, Vec<Bit>>,
}

#[derive(Debug, Deserialize)]
struct YosysNet {
    bits: Vec<Bit>,
}

/// A net's number, or a constant.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
enum Bit {
    Net(u64),
    Constant(String),
}

/// The name of each net: a port's, or else the first it was given.
struct NetNames(BTreeMap<u64, String>);

impl NetNames {
    fn of(&self, bit: &Bit) -> String {
        match bit {
            Bit::Net(number) => self
                .0
                .get(number)
                .cloned()
                .unwrap_or_else(|| format!("net {number}")),
            Bit::Constant(value) => format!("1'b{value}"),
        }
    }
}

impl YosysModule {
    fn net_names(&self) -> NetNames {
        let ports = self.ports.iter().map(|(name, port)| (name, &port.bits));
        let nets = self.netnames.iter().map(|(name, net)| (name, &net.bits));
        let mut names = BTreeMap::new();
        // Yosys's own names start with a dollar sign.
        for (name, bits) in ports.chain(nets).filter(|(name, _)| !name.starts_with('$')) {
            if let [Bit::Net(number)] = bits[..] {
                names.entry(number).or_insert_with(|| name.clone());
            }
        }
        NetNames(names)
    }
}

impl YosysCell {
    /// What is on a port one bit wide.
    fn connection(&self, port: &str) -> Option<&Bit> {
        match self.connections.get(port).map(Vec::as_slice) {
            Some([bit]) => Some(bit),
            _ => None,
        }
    }

    /// Where the Verilog has it.
    fn place(&self, name: &str) -> String {
        let source = self.attributes.get("src").and_then(Value::as_str);
        source.unwrap_or(name).to_owned()
    }

    fn block(
        &self,
        name: &str,
        model: Model,
        names: &NetNames,
    ) -> Result<(String, Block), NetlistError> {
        let block = name.replace('_', ".");
        let cell = Cell::read(model, self).map_err(|problem| NetlistError::Block {
            block: format!("{}: {name}", self.place(name)),
            problem,
        })?;
        let wrong = |pin: &str, problem| NetlistError::Pin {
            pin: format!("{}: {block}.{pin}", self.place(name)),
            problem,
        };
        let is_port = |port: &&String| model.ports().iter().any(|(pin, _)| pin == port);
        if let Some(port) = self.connections.keys().find(|port| !is_port(port)) {
            return Err(wrong(port, "the model has no such port"));
        }
        let mut pins = Vec::new();
        for &(pin, role) in model.ports() {
            let bits = self.connections.get(pin).map_or(&[][..], Vec::as_slice);
            let connection = match (role, bits) {
                (_, [Bit::Net(_)]) => Connection::Net(names.of(&bits[0])),
                (Role::Input, [Bit::Constant(value)]) if value == LOW => Connection::Low,
                (Role::Output, []) => Connection::Open,
                (Role::Input, _) => return Err(wrong(pin, "an input is on a net, or on 1'b0")),
                (_, _) => return Err(wrong(pin, "not on one net")),
            };
            pins.push((pin, connection));
        }
        Ok((block, Block { cell, pins }))
    }
}
