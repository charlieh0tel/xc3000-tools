//! The logic blocks and I/O blocks by what configures them, each option as
//! the parameter of the model in `verilog/xc3000.v` that has it.

use serde::de::Error;
use serde::{Deserialize, Deserializer};

use crate::io_block::{IoBlock, Storage};
use crate::logic_block::{FunctionTable, LogicBlock, Mode};

const FLIP_FLOP: &str = "flip-flop";
const LATCH: &str = "latch";
const ON: &str = "on";
/// The values of the attribute SLEW.
const FAST: &str = "FAST";
const SLOW: &str = "SLOW";

/// A logic block.  Its fields are the parameters of `xc3000_clb`, and are
/// read as Yosys writes those in JSON: a number in binary, and a string of
/// zeros and ones, or of nothing, with a space after it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", deny_unknown_fields)]
pub(crate) struct LogicCell {
    #[serde(deserialize_with = "table")]
    pub(crate) f_table: FunctionTable,
    #[serde(deserialize_with = "table")]
    pub(crate) g_table: FunctionTable,
    /// What each function's second, third, and fourth inputs are; the
    /// first is A.
    pub(crate) f_input1: String,
    pub(crate) f_input2: String,
    pub(crate) f_input3: String,
    pub(crate) g_input1: String,
    pub(crate) g_input2: String,
    pub(crate) g_input3: String,
    /// Whether E chooses between the functions.
    #[serde(deserialize_with = "flag")]
    pub(crate) fg_mux: bool,
    /// What each flip-flop takes.
    pub(crate) x_data: String,
    pub(crate) y_data: String,
    /// What each output is.
    pub(crate) x_output: String,
    pub(crate) y_output: String,
    #[serde(deserialize_with = "flag")]
    pub(crate) use_ec: bool,
    #[serde(deserialize_with = "flag")]
    pub(crate) use_rd: bool,
    #[serde(deserialize_with = "flag")]
    pub(crate) k_invert: bool,
}

impl LogicCell {
    pub(crate) fn of(block: &LogicBlock) -> Self {
        let input = |inputs: &[String], slot: usize| inputs.get(slot).cloned().unwrap_or_default();
        let (f, g) = (&block.lut_inputs.f, &block.lut_inputs.g);
        Self {
            f_table: block.lut.f,
            g_table: block.lut.g,
            f_input1: input(f, 1),
            f_input2: input(f, 2),
            f_input3: input(f, 3),
            g_input1: input(g, 1),
            g_input2: input(g, 2),
            g_input3: input(g, 3),
            fg_mux: block.mode != Mode::Two,
            x_data: block.data.x.clone(),
            y_data: block.data.y.clone(),
            x_output: block.outputs.x.clone(),
            y_output: block.outputs.y.clone(),
            use_ec: block.enable_clock,
            use_rd: block.direct_reset,
            k_invert: block.clock_invert,
        }
    }

    /// The parameters, in Verilog.
    pub(crate) fn parameters(&self) -> Vec<(&'static str, String)> {
        vec![
            ("F_TABLE", format!("16'h{}", self.f_table)),
            ("G_TABLE", format!("16'h{}", self.g_table)),
            ("F_INPUT1", quoted(&self.f_input1)),
            ("F_INPUT2", quoted(&self.f_input2)),
            ("F_INPUT3", quoted(&self.f_input3)),
            ("G_INPUT1", quoted(&self.g_input1)),
            ("G_INPUT2", quoted(&self.g_input2)),
            ("G_INPUT3", quoted(&self.g_input3)),
            ("FG_MUX", digit(self.fg_mux)),
            ("X_DATA", quoted(&self.x_data)),
            ("Y_DATA", quoted(&self.y_data)),
            ("X_OUTPUT", quoted(&self.x_output)),
            ("Y_OUTPUT", quoted(&self.y_output)),
            ("USE_EC", digit(self.use_ec)),
            ("USE_RD", digit(self.use_rd)),
            ("K_INVERT", digit(self.k_invert)),
        ]
    }

    /// The options that make the block, by the table's elements.
    pub(crate) fn settings(&self, tile: &str) -> Vec<(String, String)> {
        let functions = [("F", self.f_table), ("G", self.g_table)];
        let table = functions.into_iter().flat_map(|(name, table)| {
            let ones = (0..u16::BITS).filter(move |index| table.0 >> index & 1 == 1);
            ones.map(move |index| (format!("{name}[{index}]"), ON.to_owned()))
        });
        // Merged, the functions have one result, by whatever name.
        let data = |own: &str, data: &String| match data.as_str() {
            "DI" => "DI".to_owned(),
            _ if self.fg_mux => own.to_owned(),
            _ => data.clone(),
        };
        let output = |own: &str, register: &str, output: &str| {
            if output == register { register } else { own }.to_owned()
        };
        let mode = if self.fg_mux { "merged" } else { "FG" };
        let chosen = [
            ("F1", self.f_input1.clone()),
            ("F2", self.f_input2.clone()),
            ("F3", self.f_input3.clone()),
            ("G1", self.g_input1.clone()),
            ("G2", self.g_input2.clone()),
            ("G3", self.g_input3.clone()),
            ("mode", mode.to_owned()),
            ("DX", data("F", &self.x_data)),
            ("DY", data("G", &self.y_data)),
            ("X", output("F", "QX", &self.x_output)),
            ("Y", output("G", "QY", &self.y_output)),
        ]
        .map(|(element, value)| (element.to_owned(), value));
        let on = [
            ("EC", self.use_ec),
            ("RD", self.use_rd),
            ("K.not", self.k_invert),
        ]
        .into_iter()
        .filter(|&(_, on)| on)
        .map(|(element, _)| (element.to_owned(), ON.to_owned()));
        table
            .chain(chosen)
            .chain(on)
            .map(|(element, value)| (format!("{tile}.{element}"), value))
            .collect()
    }
}

/// An I/O block, likewise of `xc3000_iob`; its last three fields are
/// attributes, as the model does nothing with them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is an option of the block"
)]
pub(crate) struct IoCell {
    #[serde(deserialize_with = "flag")]
    pub(crate) out_enable: bool,
    #[serde(deserialize_with = "flag")]
    pub(crate) out_registered: bool,
    #[serde(deserialize_with = "flag")]
    pub(crate) out_invert: bool,
    #[serde(deserialize_with = "flag")]
    pub(crate) ok_invert: bool,
    /// Whether T turns the output on and off, which its connection makes
    /// so.
    #[serde(deserialize_with = "flag")]
    pub(crate) three_state: bool,
    #[serde(deserialize_with = "flag")]
    pub(crate) three_state_invert: bool,
    #[serde(deserialize_with = "flag")]
    pub(crate) in_registered: bool,
    #[serde(deserialize_with = "flag")]
    pub(crate) in_latch: bool,
    #[serde(deserialize_with = "flag")]
    pub(crate) ik_invert: bool,
    #[serde(deserialize_with = "flag")]
    pub(crate) pullup: bool,
    #[serde(rename = "SLEW", default, deserialize_with = "slew")]
    pub(crate) fast: bool,
    /// The die-edge lines on the block's clocks, whose senses are options
    /// of the lines.
    pub(crate) ok_line: Option<String>,
    pub(crate) ik_line: Option<String>,
}

impl IoCell {
    /// The options that are attributes.
    pub(crate) const ATTRIBUTES: [&str; 3] = ["OK_LINE", "IK_LINE", "SLEW"];

    pub(crate) fn of(block: &IoBlock) -> Self {
        let (input, output) = (&block.input, &block.output);
        Self {
            out_enable: output.enabled,
            out_registered: output.registered,
            out_invert: output.invert,
            ok_invert: output.clock_invert == Some(true),
            three_state: output.three_state,
            three_state_invert: output.three_state_invert,
            in_registered: input.registered,
            in_latch: input.storage == Storage::Latch,
            ik_invert: input.clock_invert == Some(true),
            pullup: block.pullup,
            fast: output.fast,
            ok_line: output.clock_line.clone(),
            ik_line: input.clock_line.clone(),
        }
    }

    /// The parameters, in Verilog.
    pub(crate) fn parameters(&self) -> Vec<(&'static str, String)> {
        vec![
            ("OUT_ENABLE", digit(self.out_enable)),
            ("OUT_REGISTERED", digit(self.out_registered)),
            ("OUT_INVERT", digit(self.out_invert)),
            ("OK_INVERT", digit(self.ok_invert)),
            ("THREE_STATE", digit(self.three_state)),
            ("THREE_STATE_INVERT", digit(self.three_state_invert)),
            ("IN_REGISTERED", digit(self.in_registered)),
            ("IN_LATCH", digit(self.in_latch)),
            ("IK_INVERT", digit(self.ik_invert)),
            ("PULLUP", digit(self.pullup)),
        ]
    }

    /// The attributes that are set, in Verilog.
    pub(crate) fn attributes(&self) -> Vec<(&'static str, String)> {
        let line = |line: &Option<String>| line.as_deref().map(quoted);
        let values = [
            line(&self.ok_line),
            line(&self.ik_line),
            self.fast.then(|| quoted(FAST)),
        ];
        Self::ATTRIBUTES
            .into_iter()
            .zip(values)
            .filter_map(|(name, value)| Some((name, value?)))
            .collect()
    }

    /// The options that make the block, by the table's elements.
    pub(crate) fn settings(&self, pad: &str) -> Vec<(String, String)> {
        let control = match (self.out_enable, self.pullup) {
            (true, _) => "output",
            (false, true) => "pullup",
            (false, false) => "input",
        };
        let register = if self.out_registered { ON } else { "off" };
        let storage = if self.in_latch { LATCH } else { FLIP_FLOP };
        let chosen = [
            ("control", control),
            ("O.register", register),
            ("input", storage),
        ];
        let of_block = [
            ("O.not", self.out_invert),
            ("T.not", self.three_state_invert),
            ("fast", self.fast),
        ];
        let of_lines = [
            (&self.ok_line, self.ok_invert),
            (&self.ik_line, self.ik_invert),
        ];
        let lines = of_lines.into_iter().filter_map(|(line, is_inverted)| {
            let line = line.as_ref().filter(|_| is_inverted)?;
            Some((format!("{line}.not"), ON.to_owned()))
        });
        let on = of_block.into_iter().filter(|&(_, on)| on);
        chosen
            .into_iter()
            .chain(on.map(|(element, _)| (element, ON)))
            .map(|(element, value)| (format!("{pad}.{element}"), value.to_owned()))
            .chain(lines)
            .collect()
    }
}

pub(crate) fn quoted(text: &str) -> String {
    format!("\"{text}\"")
}

fn digit(on: bool) -> String {
    u8::from(on).to_string()
}

fn number<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    let text = String::deserialize(deserializer)?;
    u64::from_str_radix(&text, 2).map_err(|_| D::Error::custom(format!("not a number: {text:?}")))
}

fn table<'de, D: Deserializer<'de>>(deserializer: D) -> Result<FunctionTable, D::Error> {
    let value = number(deserializer)?;
    u16::try_from(value)
        .map(FunctionTable)
        .map_err(|_| D::Error::custom(format!("not a table of 16 bits: {value:#x}")))
}

fn flag<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    match number(deserializer)? {
        0 => Ok(false),
        1 => Ok(true),
        value => Err(D::Error::custom(format!("not 0 or 1: {value}"))),
    }
}

fn slew<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    match String::deserialize(deserializer)?.as_str() {
        FAST => Ok(true),
        SLOW => Ok(false),
        value => Err(D::Error::custom(format!(
            "SLEW is {FAST} or {SLOW}, not {value:?}"
        ))),
    }
}
