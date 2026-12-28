//! The routing file: what of a design its Verilog does not have.
//!
//! JSON, of the connections that make the nets, and what else the
//! bitstream is made of.  `DESIGN.md` has its keys.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::decode::Unexplained;
use crate::design::{Design, Header};
use crate::encode::{self, Directions, Settings};
use crate::file::File;
use crate::netlist::{Netlist, NetlistError};
use crate::table::{Table, TableError};

/// What `format` is.
const FORMAT: &str = "xc3000-routing";
/// The version this crate reads and writes.
const VERSION: u32 = 1;

/// Why there is no routing.
#[derive(Debug, Error)]
pub enum RoutingError {
    #[error("not a routing file: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not a routing file: its format is {0:?}, not {FORMAT:?}")]
    Format(String),
    #[error("a routing file of version {0}, and this reads version {VERSION}")]
    Version(u32),
    /// A fault of this crate's, not of the file's.
    #[error(transparent)]
    Table(#[from] TableError),
    #[error(transparent)]
    Netlist(#[from] NetlistError),
    #[error("the bitstream was in a file of no kind this crate writes")]
    NoFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Routing {
    format: String,
    version: u32,
    pub(crate) header: Header,
    pub(crate) file: File,
    /// The options that are not at their default and not what the Verilog
    /// says, and those the other way about.
    pub(crate) options: Settings,
    /// Whether `MakeBits`'s tie option tied down what the design does not
    /// use.
    pub(crate) tied_down: bool,
    /// As [`Design::directions`].
    pub(crate) directions: Directions,
    /// The connections of each net, by the decoder's name for it.
    pub(crate) nets: BTreeMap<String, Vec<String>>,
    /// The connections that join no output to a pin in use, such as
    /// `MakeBits`'s tie option makes.
    pub(crate) unused: Vec<String>,
    /// The pins in use that nothing drives.
    pub(crate) unrouted: Vec<String>,
    /// As [`Design::unexplained`].
    pub(crate) unexplained: Vec<Unexplained>,
}

/// What says how the rest is to be read.
#[derive(Debug, Deserialize)]
struct Preface {
    format: String,
    version: u32,
}

impl Routing {
    /// What the Verilog of a design leaves out.
    ///
    /// # Errors
    ///
    /// When the design has no Verilog, or its file is of no kind this crate
    /// writes.
    pub fn of(design: &Design) -> Result<Self, RoutingError> {
        let table = Table::of(design.part)?;
        let all = encode::all_settings(design);
        let changes = encode::changes(table, &all);
        let shown = Netlist::of(design)?.settings();
        let unloaded = design.unloaded.iter().map(|output| &output.connections);
        let undriven = design.undriven.iter().map(|note| &note.connections);
        let mut unused: Vec<String> = unloaded.chain(undriven).flatten().cloned().collect();
        unused.sort_unstable();
        // Outputs on one net each have its connections.
        unused.dedup();
        Ok(Self {
            format: FORMAT.to_owned(),
            version: VERSION,
            header: design.header.clone(),
            file: design.file.clone().ok_or(RoutingError::NoFile)?,
            options: encode::hidden(table, &shown, changes),
            tied_down: is_tied_down(design),
            directions: design.directions.clone(),
            nets: design
                .nets
                .iter()
                .map(|net| (net.name.clone(), net.connections.clone()))
                .collect(),
            unused,
            unrouted: design
                .unrouted
                .iter()
                .map(|note| note.pin.clone())
                .collect(),
            unexplained: design.unexplained.clone(),
        })
    }

    /// Reads a routing file.
    ///
    /// # Errors
    ///
    /// When it is not one, or is of another version.
    pub fn read(json: &str) -> Result<Self, RoutingError> {
        let Preface { format, version } = serde_json::from_str(json)?;
        if format != FORMAT {
            return Err(RoutingError::Format(format));
        }
        if version != VERSION {
            return Err(RoutingError::Version(version));
        }
        Ok(serde_json::from_str(json)?)
    }

    /// Writes one.
    ///
    /// # Errors
    ///
    /// None that it is known to have.
    pub fn write(&self) -> Result<String, RoutingError> {
        Ok(serde_json::to_string_pretty(self)? + "\n")
    }

    pub(crate) fn connections(&self) -> impl Iterator<Item = &String> {
        self.nets.values().flatten().chain(&self.unused)
    }
}

/// The tie option configures every logic block, and joins pins that no
/// block uses.
fn is_tied_down(design: &Design) -> bool {
    let mut tied = design.nets.iter().map(|net| &net.tied);
    let is_joined = !design.unloaded.is_empty() || tied.any(|pins| !pins.is_empty());
    is_joined && design.clbs.len() == design.rows * design.columns
}
