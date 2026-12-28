//! Designs to Verilog and a routing file, and those two to bitstreams, by
//! the command.  These need Yosys.

#[path = "support/designs.rs"]
mod designs;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use designs::{Routed, all, directory, read};
use serde_json::{Value, json};
use xc3000_tools::design::Design;

const TOOLS: &str = env!("CARGO_BIN_EXE_xc3000-tools");

/// A directory of a test's own, with a design's files in it.
struct Work {
    directory: PathBuf,
    routed: Routed,
}

impl Work {
    /// A design as JSON, Verilog, and routing.
    fn new(test: &str, routed: Routed) -> Self {
        let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
        fs::create_dir_all(&directory).expect("a directory");
        let work = Self { directory, routed };
        let _ = fs::remove_file(work.path("out.bit"));
        let json = serde_json::to_string(&work.decode(&work.routed.bitstream)).expect("JSON");
        fs::write(work.path("design.json"), json).expect("the JSON");
        let written = work.run(&["verilog", "design.json", "--routing", "routing.json"]);
        assert!(written.status.success(), "{}", errors(&written));
        fs::write(work.path("design.v"), written.stdout).expect("the Verilog");
        work
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name)
    }

    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).expect("a file")
    }

    fn run(&self, arguments: &[&str]) -> Output {
        let mut command = Command::new(TOOLS);
        command.current_dir(&self.directory).args(arguments);
        command.output().expect("xc3000-tools")
    }

    fn decode(&self, bitstream: &[u8]) -> Design {
        Design::decode(bitstream, self.routed.part, self.routed.package).expect("a decode")
    }

    /// What a Verilog and a routing build, or why nothing is.
    fn build(&self, verilog: &str, routing: &str) -> Result<Vec<u8>, String> {
        fs::write(self.path("changed.v"), verilog).expect("the Verilog");
        fs::write(self.path("changed.json"), routing).expect("the routing");
        let built = self.run(&["build", "changed.v", "changed.json", "out.bit"]);
        let bitstream = fs::read(self.path("out.bit"));
        let _ = fs::remove_file(self.path("out.bit"));
        if built.status.success() {
            Ok(bitstream.expect("a bitstream"))
        } else {
            assert!(bitstream.is_err(), "refused, and written");
            Err(errors(&built))
        }
    }

    /// Why a changed Verilog is refused.
    fn refusal(&self, from: &str, to: &str) -> String {
        let verilog = replace(&self.text("design.v"), from, to);
        self.build(&verilog, &self.text("routing.json"))
            .expect_err("a refusal")
    }
}

fn errors(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Replaces the first of what must be there.
fn replace(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "{from:?} is not in the text");
    text.replacen(from, to, 1)
}

/// An instance's text, from its model's name to its end.
fn instance<'a>(verilog: &'a str, model: &str, name: &str) -> &'a str {
    let named = verilog.find(&format!(") {name} (")).expect("the block");
    let start = verilog[..named].rfind(model).expect("its model");
    let end = named + verilog[named..].find(");").expect("its end");
    &verilog[start..end]
}

fn ff(test: &str) -> Work {
    Work::new(test, read(&directory().join("ff")))
}

#[test]
fn every_design_is_built_again_from_its_verilog() {
    let tied = read(&directory().join("tied/ff"));
    for routed in all(&directory()).into_iter().chain([tied]) {
        let name = routed.name.clone();
        let work = Work::new("every", routed);
        let built = work
            .build(&work.text("design.v"), &work.text("routing.json"))
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(built == work.routed.bitstream, "{name} differs");
    }
}

/// The models have every port and parameter that the Verilog gives them.
#[test]
fn the_verilog_is_of_the_models() {
    for name in ["buses", "clocks", "iobin", "tbuf"] {
        let work = Work::new("models", read(&directory().join(name)));
        fs::write(work.path("xc3000.v"), work.run(&["models"]).stdout).expect("the models");
        let checked = Command::new("yosys")
            .current_dir(&work.directory)
            .args(["-q", "-p"])
            .arg("read_verilog xc3000.v design.v; hierarchy -top xc3000_design; proc")
            .output()
            .expect("yosys");
        assert!(checked.status.success(), "{name}: {}", errors(&checked));
    }
}

/// The pads of the dedicated clock inputs (data sheet, 7-67) are ports
/// that drive the clock buffers.
#[test]
fn dedicated_clock_pads_are_ports() {
    let work = Work::new("pads", read(&directory().join("clocks")));
    let verilog = work.text("design.v");
    for (clock, pin) in [("TCLKIN", "P13"), ("BCLKIN", "P57")] {
        assert!(verilog.contains(&format!("    input {pin},\n")));
        assert!(verilog.contains(&format!("    assign {clock}_I = {pin};\n")));
    }
}

/// Changes a bit of a block's F table: what it then is, and what is built.
fn with_table_bit(work: &Work, block: &str) -> (u16, Result<Vec<u8>, String>) {
    const TABLE: &str = "F_TABLE(16'h";
    let verilog = work.text("design.v");
    let text = instance(&verilog, "xc3000_clb", block);
    let start = text.find(TABLE).expect("a table") + TABLE.len();
    let (before, rest) = text.split_at(start);
    let (table, after) = rest.split_at(4);
    let table = u16::from_str_radix(table, 16).expect("a table") ^ 1;
    let changed = replace(&verilog, text, &format!("{before}{table:04x}{after}"));
    (table, work.build(&changed, &work.text("routing.json")))
}

#[test]
fn a_table_edit_changes_its_bit_alone() {
    // Its function depends on every input it has, before and after.
    const BLOCK: &str = "CA";
    let work = Work::new("table", read(&directory().join("small")));
    let (table, built) = with_table_bit(&work, BLOCK);
    let built = built.expect("a bitstream");
    let differ: u32 = built
        .iter()
        .zip(&work.routed.bitstream)
        .map(|(one, other)| (one ^ other).count_ones())
        .sum();
    assert_eq!((built.len(), differ), (work.routed.bitstream.len(), 1));
    let (before, after) = (work.decode(&work.routed.bitstream), work.decode(&built));
    assert_eq!(after.clbs[BLOCK].lut.f.0, table);
    assert_eq!(after.nets, before.nets);
}

/// An input that the Verilog ties Low is not Low in the part.
#[test]
fn a_table_of_an_input_not_connected_is_refused() {
    let (_, built) = with_table_bit(&ff("input"), "BC");
    let refusal = built.expect_err("a refusal");
    assert!(
        refusal.contains("BC.D: in use, and nothing drives it"),
        "{refusal}"
    );
}

/// What the routing does not make is refused, by the name of the pin.
#[test]
fn verilog_the_routing_does_not_make_is_refused() {
    let work = ff("nets");
    let verilog = work.text("design.v");
    let pin = |block: &str, from: &str, to: &str| {
        let text = instance(&verilog, "xc3000_", block);
        work.refusal(text, &replace(text, from, to))
    };
    for (refusal, said) in [
        (
            pin("PAD1", ".O(BE_X)", ".O(BE_Y)"),
            "PAD1.O: on BE_Y in the Verilog, and on BE.X's net by the routing",
        ),
        (
            pin("PAD1", ".O(BE_X)", ".O(1'b0)"),
            "PAD1.O: on BE_X by the routing, and on nothing in the Verilog",
        ),
        (
            pin("PAD1", ".T(1'b0)", ".T(BE_X)"),
            "PAD1.T: on BE_X in the Verilog, and not routed",
        ),
        (
            pin("BE", ".X(BE_X)", ".X()"),
            "BE.X: on BE_X by the routing, and on nothing in the Verilog",
        ),
        (
            pin("PAD1", ".PAD(P11)", ".PAD(P10)"),
            "PAD1.PAD: P10 in the Verilog, P11 as built",
        ),
        (
            pin("PAD1", ".GR(GR)", ".GR(BE_X)"),
            "PAD1.GR: BE_X in the Verilog, the inverse of RESET as built",
        ),
        (
            pin("PAD1", ".THREE_STATE(0)", ".THREE_STATE(1)"),
            "PAD1 THREE_STATE: 1 in the Verilog, 0 as built",
        ),
        (
            work.refusal("endmodule", "assign BE_X = BE_Y;\nendmodule"),
            "by the routing",
        ),
        (
            work.refusal("    output P11", "    input P11"),
            "port P11: input in the Verilog, output as built",
        ),
        (
            work.refusal("OPTION_READBACK = \"command\", ", ""),
            "readback: nothing in the Verilog, command as built",
        ),
        (
            work.refusal(
                "endmodule",
                "xc3000_buffer ACLK (.I(BE_X), .O());\nendmodule",
            ),
            "ACLK: in the Verilog, and not as built",
        ),
        (
            work.refusal(
                instance(&verilog, "xc3000_clb", "BE"),
                "wire unused = (1'b0",
            ),
            "BE: as built, and not in the Verilog",
        ),
    ] {
        assert!(refusal.contains(said), "{said:?} is not in:\n{refusal}");
    }
}

/// What is not structural Verilog over the models is refused, and where.
#[test]
fn verilog_of_no_blocks_is_refused() {
    let work = ff("structure");
    for (from, to, said) in [
        (
            "endmodule",
            "assign P11 = BE_X & BE_Y;\nendmodule",
            "$and is no block",
        ),
        (
            "endmodule",
            "reg q; always @(posedge P7) q <= BE_X;\nendmodule",
            "yosys cannot read",
        ),
        ("endmodule", "", "yosys cannot read"),
        (
            "PART = \"XC3042\"",
            "PART = \"XC3090\"",
            "PART is \"XC3090\"",
        ),
        (
            "PART = \"XC3042\", ",
            "",
            "0 modules have the attribute PART",
        ),
        ("        .FG_MUX(0),\n", "", "missing field `FG_MUX`"),
        (".FG_MUX(0)", ".FG_MUX(2)", "not 0 or 1"),
        (
            ".FG_MUX(0)",
            ".FG_MUX(0), .SPEED(1)",
            "unknown field `SPEED`",
        ),
        (".T(1'b0)", ".T(1'b1)", "an input is on a net, or on 1'b0"),
        (".T(1'b0)", ".T()", "an input is on a net, or on 1'b0"),
        (".T(1'b0)", ".T(1'b0), .Z(BE_X)", "no such port"),
        (".X_DATA(\"F\")", ".X_DATA(\"Z\")", "no such option"),
    ] {
        let refusal = work.refusal(from, to);
        assert!(refusal.contains(said), "{said:?} is not in:\n{refusal}");
    }
}

#[test]
fn a_changed_routing_is_refused() {
    let work = ff("routing");
    let verilog = work.text("design.v");
    let original: Value = serde_json::from_str(&work.text("routing.json")).expect("JSON");
    let refused = |change: &dyn Fn(&mut Value), said: &str| {
        let mut routing = original.clone();
        change(&mut routing);
        let refusal = work
            .build(&verilog, &routing.to_string())
            .expect_err("a refusal");
        assert!(refusal.contains(said), "{said:?} is not in:\n{refusal}");
    };
    refused(&|routing| routing["version"] = json!(2), "of version 2");
    refused(
        &|routing| routing["format"] = json!("other"),
        "its format is \"other\"",
    );
    refused(
        &|routing| routing["more"] = json!(1),
        "unknown field `more`",
    );
    refused(
        &|routing| {
            routing
                .as_object_mut()
                .expect("an object")
                .remove("version");
        },
        "missing field `version`",
    );
    refused(
        &|routing| routing["nets"]["PAD8.I"] = json!([]),
        "BD.RD: on PAD8_I in the Verilog, and not routed",
    );
    refused(
        &|routing| routing["nets"]["BC.X"] = json!(["row.Z.local.1:AA.A"]),
        "no such connection: row.Z.local.1:AA.A",
    );
    refused(
        &|routing| routing["options"]["PAD1.fast"] = json!("on"),
        "PAD1 SLEW: nothing in the Verilog, \"FAST\" as built",
    );
}

/// The design's own Verilog and routing, with no Yosys to read it.
#[test]
fn no_yosys_is_said() {
    let work = ff("yosys");
    let built = Command::new(TOOLS)
        .current_dir(&work.directory)
        .env("PATH", "")
        .args(["build", "design.v", "routing.json", "out.bit"])
        .output()
        .expect("xc3000-tools");
    assert!(errors(&built).contains("cannot run yosys"));
    assert!(!work.path("out.bit").exists());
}
