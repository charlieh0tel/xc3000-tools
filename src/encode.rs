//! From a design to the file it was decoded from, by the same tables.
//!
//! The bits come from the options, the blocks, and the nets'
//! `connections`, and from what [`Design::hidden`], [`Design::directions`],
//! and [`Design::file`] say of what those do not show.  What follows from
//! these, such as a net's pins or a block's equations, is not read.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use thiserror::Error;

use crate::bitstream::Bitstream;
use crate::cell::{IoCell, LogicCell};
use crate::decode::Unexplained;
use crate::design::{Design, Header};
use crate::file::{States, state};
use crate::io_block::IoBlock;
use crate::logic_block::LogicBlock;
use crate::part::{Format, Part};
use crate::table::{Entry, Record, Table, TableError};

/// The value of an option with none of its values' bits on.
const NONE: &str = "-";

/// The values of options, by element.
pub(crate) type Settings = BTreeMap<String, String>;

/// For each connection whose name is of either way of two, the nodes it
/// goes from.
pub(crate) type Directions = BTreeMap<String, Vec<String>>;

/// Why a design cannot be encoded.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EncodeError {
    /// A fault of this crate's, not of the design's.
    #[error(transparent)]
    Table(#[from] TableError),
    #[error("no such option: {element} {value}")]
    Option { element: String, value: String },
    #[error("no such connection: {0}")]
    Connection(String),
    #[error("{0} goes either way, and `directions` does not say from where")]
    Direction(String),
    #[error("{pin} takes both {first} and {second}")]
    Contention {
        pin: String,
        first: String,
        second: String,
    },
    #[error("not a bit of the frames: {0}")]
    Bit(String),
    #[error("the file was of no kind this crate writes: `file` is null")]
    NoFile,
    #[error("`file` does not hold the design: {0}")]
    File(&'static str),
}

/// An encoded file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoded {
    pub bytes: Vec<u8>,
    /// Bits that are on for no reason but that the design lists them, in
    /// [`Design::unexplained`].
    pub unexplained: usize,
}

/// The file a design is of.
///
/// # Errors
///
/// When the design names what its part has not, has two connections to one
/// pin, or lacks what its bits need.
pub fn encode(design: &Design) -> Result<Encoded, EncodeError> {
    let nets = design.nets.iter().map(|net| &net.connections);
    let unloaded = design.unloaded.iter().map(|output| &output.connections);
    let undriven = design.undriven.iter().map(|note| &note.connections);
    let (configuration, unexplained) = Source {
        part: design.part,
        header: &design.header,
        settings: shown(design),
        hidden: &design.hidden,
        connections: nets.chain(unloaded).chain(undriven).flatten().collect(),
        directions: &design.directions,
        unexplained: &design.unexplained,
    }
    .configuration()?;
    let file = design.file.as_ref().ok_or(EncodeError::NoFile)?;
    Ok(Encoded {
        bytes: file.write(configuration, &states_of(design))?,
        unexplained,
    })
}

/// What a configuration is made of.
pub(crate) struct Source<'a> {
    pub(crate) part: Part,
    pub(crate) header: &'a Header,
    pub(crate) settings: Settings,
    /// What takes the place of `settings`.
    pub(crate) hidden: &'a Settings,
    pub(crate) connections: BTreeSet<&'a String>,
    pub(crate) directions: &'a Directions,
    pub(crate) unexplained: &'a [Unexplained],
}

impl Source<'_> {
    /// The configuration's bytes, its header's dummy ones first, and how
    /// many of its bits nothing explains.
    pub(crate) fn configuration(&self) -> Result<(Vec<u8>, usize), EncodeError> {
        let (table, format) = (Table::of(self.part)?, self.part.format());
        let mut data = table.blank.clone();
        for entry in self.options(table)?.into_iter().chain(self.routes(table)?) {
            for &bit in &entry.bits {
                data[bit] = !table.blank[bit];
            }
        }
        let mut unexplained = 0;
        for bit in self.unexplained.iter().flat_map(|found| &found.bits) {
            let place = place(bit, format).ok_or_else(|| EncodeError::Bit(bit.clone()))?;
            data[place] = !table.blank[place];
            unexplained += 1;
        }
        let Header {
            bit_order,
            length_count,
            ..
        } = *self.header;
        let bitstream = Bitstream::of_data(data, format, bit_order, length_count);
        Ok((bitstream.to_bytes(), unexplained))
    }

    /// The records of the options.
    fn options<'table>(&self, table: &'table Table) -> Result<Vec<&'table Entry>, EncodeError> {
        let mut records: HashMap<(&str, &str), &Entry> = HashMap::new();
        for entry in &table.entries {
            if let Record::Set { element, value } = &entry.record {
                records.insert((element, value), entry);
            }
        }
        let shown = self
            .settings
            .iter()
            .filter(|(element, _)| !self.hidden.contains_key(*element));
        shown
            .chain(self.hidden)
            .filter(|(_, value)| *value != NONE)
            .map(|(element, value)| {
                records
                    .get(&(element.as_str(), value.as_str()))
                    .copied()
                    .ok_or_else(|| EncodeError::Option {
                        element: element.clone(),
                        value: value.clone(),
                    })
            })
            .collect()
    }

    /// The records of the connections.
    fn routes<'table>(&self, table: &'table Table) -> Result<Vec<&'table Entry>, EncodeError> {
        let mut records: HashMap<&str, Vec<&Entry>> = HashMap::new();
        for entry in &table.entries {
            if let Record::Wire { name, .. } | Record::Pass { name, .. } = &entry.record {
                records.entry(name).or_default().push(entry);
            }
        }
        let mut chosen = Vec::new();
        let mut taken: HashMap<&str, &String> = HashMap::new();
        for &name in &self.connections {
            let entries = records
                .get(name.as_str())
                .ok_or_else(|| EncodeError::Connection(name.clone()))?;
            let ways = match (entries.as_slice(), self.directions.get(name)) {
                (&[entry], _) => vec![entry],
                (entries, Some(from)) if !from.is_empty() => from
                    .iter()
                    .map(|node| entries.iter().copied().find(|entry| goes_from(entry, node)))
                    .collect::<Option<_>>()
                    .ok_or_else(|| EncodeError::Direction(name.clone()))?,
                _ => return Err(EncodeError::Direction(name.clone())),
            };
            for entry in &ways {
                if let Some(pin) = entry.record.exclusive()
                    && let Some(first) = taken.insert(pin, name)
                {
                    return Err(EncodeError::Contention {
                        pin: pin.to_owned(),
                        first: first.clone(),
                        second: name.clone(),
                    });
                }
            }
            chosen.extend(ways);
        }
        Ok(chosen)
    }
}

fn goes_from(entry: &Entry, node: &str) -> bool {
    matches!(&entry.record, Record::Wire { from, .. } if from == node)
}

/// The place of a bit written `frame.position` in the frames end to end.
fn place(bit: &str, format: Format) -> Option<usize> {
    let (frame, position) = bit.split_once('.')?;
    let (frame, position): (usize, usize) = (frame.parse().ok()?, position.parse().ok()?);
    (frame < format.frames && position < format.frame_bits)
        .then_some(frame * format.frame_bits + position)
}

/// The options as the part's and its blocks have them.
pub(crate) fn settings<'a>(
    options: &Settings,
    clbs: impl Iterator<Item = (&'a String, &'a LogicBlock)>,
    iobs: impl Iterator<Item = (&'a String, &'a IoBlock)>,
) -> Settings {
    let mut settings = options.clone();
    settings.extend(clbs.flat_map(|(tile, block)| LogicCell::of(block).settings(tile)));
    settings.extend(iobs.flat_map(|(pad, block)| IoCell::of(block).settings(pad)));
    settings
}

fn shown(design: &Design) -> Settings {
    let iobs = design.iobs.iter().map(|(pad, block)| (pad, block));
    settings(&design.options, design.clbs.iter(), iobs)
}

/// Every option of a design that some bit of it shows, or that is what its
/// blocks have.
pub(crate) fn all_settings(design: &Design) -> Settings {
    let mut settings = shown(design);
    settings.extend(design.hidden.clone());
    settings.retain(|_, value| value != NONE);
    settings
}

/// Those of a design's options that are not at their default.
pub(crate) fn changes<'a>(
    table: &'a Table,
    settings: &'a Settings,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    settings
        .iter()
        .map(|(element, value)| (element.as_str(), value.as_str()))
        .filter(|&(element, value)| default(table, element) != Some(value))
}

/// The storage in use, as `MakeBits` records it.
pub(crate) fn states<'a>(
    clbs: impl Iterator<Item = (&'a String, &'a LogicBlock)>,
    iobs: impl Iterator<Item = (&'a String, &'a IoBlock)>,
) -> States {
    let logic = clbs.map(|(tile, block)| (tile, state(block.flip_flops.x, block.flip_flops.y)));
    let io = iobs.map(|(pad, block)| (pad, state(block.input.registered, block.output.registered)));
    logic
        .chain(io)
        .filter(|&(_, state)| state != 0)
        .map(|(block, state)| (block.clone(), state))
        .collect()
}

/// The storage a design has in use.
pub(crate) fn states_of(design: &Design) -> States {
    let iobs = design.iobs.iter().map(|(pad, block)| (pad, block));
    states(design.clbs.iter(), iobs)
}

/// An option's value when none of its values' bits are on.
fn default<'a>(table: &'a Table, element: &str) -> Option<&'a str> {
    let &index = table.defaults.get(element)?;
    match &table.entries[index].record {
        Record::Set { value, .. } => Some(value),
        Record::Wire { .. } | Record::Pass { .. } => None,
    }
}

/// Those of the options not at their default, `changes`, that `shown` does
/// not have, or has otherwise.
pub(crate) fn hidden<'a>(
    table: &Table,
    shown: &Settings,
    changes: impl Iterator<Item = (&'a str, &'a str)>,
) -> Settings {
    let default = |element: &str| default(table, element);
    let mut hidden: Settings = shown
        .iter()
        .filter(|&(element, value)| default(element) != Some(value))
        .map(|(element, _)| (element.clone(), default(element).unwrap_or(NONE).to_owned()))
        .collect();
    for (element, value) in changes {
        if shown.get(element).is_some_and(|shown| shown == value) {
            hidden.remove(element);
        } else {
            hidden.insert(element.to_owned(), value.to_owned());
        }
    }
    hidden
}

/// The nodes the connections go from, for each that shares its name with
/// one the other way.
pub(crate) fn directions(table: &Table, connections: &[&Entry]) -> Directions {
    let mut ways: HashMap<&str, usize> = HashMap::new();
    for entry in &table.entries {
        if let Record::Wire { name, .. } = &entry.record {
            *ways.entry(name).or_default() += 1;
        }
    }
    let mut found = Directions::new();
    for entry in connections {
        if let Record::Wire { from, name, .. } = &entry.record
            && ways[name.as_str()] > 1
        {
            found.entry(name.clone()).or_default().push(from.clone());
        }
    }
    found.values_mut().for_each(|nodes| nodes.sort_unstable());
    found
}
