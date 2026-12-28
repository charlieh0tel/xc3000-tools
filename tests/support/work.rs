//! Running `xc3000-tools` on a design, and changing its Verilog.
#![allow(dead_code, reason = "no one test uses all of it")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use xc3000_tools::design::Design;

use crate::designs::Routed;

pub(crate) const TOOLS: &str = env!("CARGO_BIN_EXE_xc3000-tools");

/// A directory of a test's own, with a design's files in it.
pub(crate) struct Work {
    pub(crate) directory: PathBuf,
    pub(crate) routed: Routed,
}

impl Work {
    /// A design as JSON, Verilog, and routing.
    pub(crate) fn new(test: &str, routed: Routed) -> Self {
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

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name)
    }

    pub(crate) fn text(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).expect("a file")
    }

    pub(crate) fn run(&self, arguments: &[&str]) -> Output {
        let mut command = Command::new(TOOLS);
        command.current_dir(&self.directory).args(arguments);
        command.output().expect("xc3000-tools")
    }

    pub(crate) fn decode(&self, bitstream: &[u8]) -> Design {
        Design::decode(bitstream, self.routed.part, self.routed.package).expect("a decode")
    }

    /// What a Verilog and a routing build, or why nothing is.
    pub(crate) fn build(&self, verilog: &str, routing: &str) -> Result<Vec<u8>, String> {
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
    pub(crate) fn refusal(&self, from: &str, to: &str) -> String {
        let verilog = replace(&self.text("design.v"), from, to);
        self.build(&verilog, &self.text("routing.json"))
            .expect_err("a refusal")
    }
}

pub(crate) fn errors(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Replaces the first of what must be there.
pub(crate) fn replace(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "{from:?} is not in the text");
    text.replacen(from, to, 1)
}

/// An instance's text, from its model's name to its end.
pub(crate) fn instance<'a>(verilog: &'a str, model: &str, name: &str) -> &'a str {
    let named = verilog.find(&format!(") {name} (")).expect("the block");
    let start = verilog[..named].rfind(model).expect("its model");
    let end = named + verilog[named..].find(");").expect("its end");
    &verilog[start..end]
}
