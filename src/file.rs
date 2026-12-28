//! What is around a configuration in a file: nothing, or what `MakeBits`
//! writes in a `.bit`.
//!
//! `MakeBits`'s file is a header of text, the configuration, and a record
//! for each block of the die, with its name and which of its storage a
//! readback shows.  None of the last configures the part.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::encode::EncodeError;

/// The blocks, in the order `MakeBits` writes their records: a line each,
/// `-` for one with no name here (`derive/block_order.py`).
const BLOCK_ORDER: &str = include_str!("../tables/block_order.txt");

const MAGIC: [u8; 9] = [0xf0, 0x0f, 0xf0, 0x0f, 0xf0, 0x0f, 0xf0, 0x0f, 0];
const DEVICE_BYTES: usize = 13;
const DATE_BYTES: usize = 9;
const TIME_BYTES: usize = 9;
const DESIGN_BYTES: usize = 77;
/// The last of the header, the same in every file seen of these parts.
const HEADER_END: u8 = 0x79;
/// The bytes `MakeBits` makes a configuration up to, with ones.
const CONFIGURATION_BYTES: usize = 3871;
/// What starts the blocks' records, before their count.
const BLOCKS: u8 = b'B';
const FILL: u8 = 0xff;

/// Which of a block's two flip-flops, or of an I/O block's input and
/// output storage, the design uses.
const FIRST_STATE: u8 = 1;
const SECOND_STATE: u8 = 2;

/// What a file has besides the configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "format", rename_all = "camelCase")]
pub enum File {
    /// The configuration alone, made up to a size with ones.
    Raw { bytes: usize },
    /// `MakeBits`'s `.bit`.
    #[serde(rename = "makebits")]
    MakeBits {
        device: String,
        date: String,
        time: String,
        design: String,
        /// The blocks the design names.
        names: BTreeMap<String, String>,
        /// The storage in use, where it is not what the configuration
        /// shows: 1 the first, 2 the second, 3 both.
        states: BTreeMap<String, u8>,
    },
}

/// The storage a design uses, by block.
pub(crate) type States = BTreeMap<String, u8>;

pub(crate) fn state(first: bool, second: bool) -> u8 {
    (u8::from(first) * FIRST_STATE) | (u8::from(second) * SECOND_STATE)
}

fn block_order() -> impl Iterator<Item = &'static str> {
    BLOCK_ORDER.lines().filter(|line| !line.starts_with('#'))
}

/// Text in a field made up with zeros.
fn text(field: &[u8]) -> Option<String> {
    let end = field.iter().position(|&byte| byte == 0);
    let (text, rest) = field.split_at(end.unwrap_or(field.len()));
    if rest.iter().any(|&byte| byte != 0) {
        return None;
    }
    String::from_utf8(text.to_vec()).ok()
}

/// Text made up to a field with zeros, if it fits.
fn field(text: &str, size: usize) -> Option<Vec<u8>> {
    let mut field = text.as_bytes().to_vec();
    (field.len() <= size && !field.contains(&0)).then(|| field.resize(size, 0))?;
    Some(field)
}

impl File {
    /// What `bytes` have besides `configuration`, if that is what makes
    /// them; `states` is the storage the configuration shows.
    pub(crate) fn read(bytes: &[u8], configuration: Vec<u8>, states: &States) -> Option<Self> {
        Self::parse(bytes, states).filter(|file| {
            file.write(configuration, states)
                .is_ok_and(|made| made == bytes)
        })
    }

    fn parse(bytes: &[u8], states: &States) -> Option<Self> {
        if !bytes.starts_with(&MAGIC) {
            return Some(Self::Raw { bytes: bytes.len() });
        }
        let mut rest = bytes.get(MAGIC.len()..)?;
        let mut take = |size: usize| {
            let (taken, after) = rest.split_at_checked(size)?;
            rest = after;
            Some(taken)
        };
        let device = text(take(DEVICE_BYTES)?)?;
        let date = text(take(DATE_BYTES)?)?;
        let time = text(take(TIME_BYTES)?)?;
        let design = text(take(DESIGN_BYTES)?)?;
        take(1 + CONFIGURATION_BYTES)?;
        // The records' letter and count.
        take(3)?;
        let (mut names, mut found) = (BTreeMap::new(), States::new());
        for block in block_order() {
            let &[_, state, _, length] = take(4)? else {
                return None;
            };
            if state != 0 {
                found.insert(block.to_owned(), state);
            }
            if length != 0 {
                names.insert(block.to_owned(), text(take(length.into())?)?);
            }
        }
        let blocks = states.keys().chain(found.keys());
        let state_of = |states: &States, block| states.get(block).copied().unwrap_or(0);
        let states = blocks
            .filter(|&block| state_of(states, block) != state_of(&found, block))
            .map(|block| (block.clone(), state_of(&found, block)))
            .collect();
        Some(Self::MakeBits {
            device,
            date,
            time,
            design,
            names,
            states,
        })
    }

    /// The file with `configuration` in it, its header's dummy ones first,
    /// or what does not fit its place.
    pub(crate) fn write(
        &self,
        mut configuration: Vec<u8>,
        shown: &States,
    ) -> Result<Vec<u8>, EncodeError> {
        match self {
            &Self::Raw { bytes } => {
                if configuration.len() > bytes {
                    return Err(EncodeError::File("too few bytes"));
                }
                configuration.resize(bytes, FILL);
                Ok(configuration)
            }
            Self::MakeBits {
                device,
                date,
                time,
                design,
                names,
                states,
            } => {
                let count = u16::try_from(block_order().count())
                    .map_err(|_| EncodeError::File("too many blocks"))?;
                let mut file = MAGIC.to_vec();
                for (text, size) in [
                    (device, DEVICE_BYTES),
                    (date, DATE_BYTES),
                    (time, TIME_BYTES),
                    (design, DESIGN_BYTES),
                ] {
                    file.extend(
                        field(text, size)
                            .ok_or(EncodeError::File("a text too long for the header"))?,
                    );
                }
                file.push(HEADER_END);
                configuration.resize(CONFIGURATION_BYTES, FILL);
                file.extend(configuration);
                file.push(BLOCKS);
                file.extend(count.to_be_bytes());
                for block in block_order() {
                    let state = states.get(block).or_else(|| shown.get(block)).copied();
                    let name = names
                        .get(block)
                        .map(|name| [name.as_bytes(), &[0]].concat())
                        .unwrap_or_default();
                    let length = u8::try_from(name.len())
                        .map_err(|_| EncodeError::File("a block's name is too long"))?;
                    file.extend([0, state.unwrap_or(0), 0, length]);
                    file.extend(name);
                }
                Ok(file)
            }
        }
    }
}
