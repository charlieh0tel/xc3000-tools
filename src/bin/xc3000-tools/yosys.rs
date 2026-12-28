//! Reading Verilog with Yosys.

use std::path::Path;
use std::process::{Command, Stdio};

const YOSYS: &str = "yosys";

/// The modules in a Verilog file, as Yosys writes them in JSON.
pub(crate) fn read(path: &Path) -> Result<String, String> {
    let output = Command::new(YOSYS)
        .args(["-q", "-f", "verilog", "-b", "json", "-o", "-"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run {YOSYS}, which reads the Verilog: {error}"))?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    if !output.status.success() {
        return Err(format!(
            "{YOSYS} cannot read {}:\n{}",
            path.display(),
            text(&output.stderr)
        ));
    }
    Ok(text(&output.stdout))
}
