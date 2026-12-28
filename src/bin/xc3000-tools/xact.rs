//! Running XACT's APR and `MakeBits` in DOSBox-X.

use std::env;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

use xc3000_tools::reroute::Plan;

const DOSBOX: &str = "dosbox-x";
const TREE: &str = "XACT_TREE";
const PROGRAMS: [&str; 2] = ["APR.EXE", "MAKEBITS.EXE"];
const SETTINGS: &str = include_str!("../../../derive/dosbox-x.conf");
/// The most of a program's output that is shown.
const SHOWN_LINES: usize = 20;

/// The bitstreams of a routed design.
pub(crate) struct Routed {
    pub(crate) plain: Vec<u8>,
    /// Tied down, if it was to be.
    pub(crate) tied: Option<Vec<u8>>,
}

/// Has APR route a design, and `MakeBits` build it.
pub(crate) fn route(plan: &Plan, work: Option<&Path>) -> Result<Routed, String> {
    let tree = tree()?;
    // Removed when it is dropped.
    let temporary;
    let work = if let Some(work) = work {
        fs::create_dir_all(work).map_err(|error| format!("{}: {error}", work.display()))?;
        work
    } else {
        temporary = tempfile::tempdir().map_err(|error| error.to_string())?;
        temporary.path()
    };
    let path = |name: &str| work.join(name);
    for name in ["ROUTED.LCA", "ROUTED.BIT", "TIED.BIT"] {
        let _ = fs::remove_file(path(name));
    }
    for (name, text) in [("GIVEN.LCA", plan.lca()), ("GIVEN.CST", plan.constraints())] {
        fs::write(path(name), text).map_err(|error| error.to_string())?;
    }
    let mut commands = vec![
        // -l locks the blocks, and -p the routes; -w writes over a file.
        "apr -l -p -w -c GIVEN.CST -o APR.OUT GIVEN.LCA ROUTED.LCA",
        "makebits ROUTED.LCA > ROUTED.OUT",
    ];
    if plan.is_tied() {
        commands.extend([
            "copy ROUTED.LCA TIED.LCA",
            "makebits -t TIED.LCA > TIED.OUT",
        ]);
    }
    session(&tree, work, &commands)?;
    let built = |name: &str, reports: &[&str]| {
        fs::read(path(name)).map_err(|_| {
            let reports = reports.iter().map(|report| tail(&path(report)));
            format!("XACT built nothing:\n{}", reports.collect::<String>())
        })
    };
    let plain = built("ROUTED.BIT", &["APR.OUT", "ROUTED.OUT"])?;
    let tied = plan
        .is_tied()
        .then(|| built("TIED.BIT", &["TIED.OUT"]))
        .transpose()?;
    Ok(Routed { plain, tied })
}

/// The directory of XACT's programs.
fn tree() -> Result<PathBuf, String> {
    let tree = env::var_os(TREE).map(PathBuf::from);
    let has_all = |tree: &PathBuf| PROGRAMS.iter().all(|program| tree.join(program).is_file());
    let tree = tree.filter(has_all).ok_or_else(|| {
        format!(
            "set {TREE} to the XACT 6.0.1 tree, the directory of {}",
            PROGRAMS.join(" and ")
        )
    })?;
    tree.canonicalize()
        .map_err(|error| format!("{}: {error}", tree.display()))
}

/// Runs DOS commands with the tree on C:, read only, and `work` on D:.
fn session(tree: &Path, work: &Path, commands: &[&str]) -> Result<(), String> {
    let work = work.canonicalize().map_err(|error| error.to_string())?;
    let start = [
        "[autoexec]".to_owned(),
        format!("mount c \"{}\" -ro", tree.display()),
        format!("mount d \"{}\"", work.display()),
        "set XACT=C:\\".to_owned(),
        "set PATH=C:\\;Z:\\".to_owned(),
        "d:".to_owned(),
    ];
    let commands = commands.iter().map(|&command| command.to_owned());
    let lines: Vec<String> = start
        .into_iter()
        .chain(commands)
        .chain(["exit".to_owned()])
        .collect();
    let settings = work.join("session.conf");
    fs::write(&settings, format!("{SETTINGS}{}\n", lines.join("\n")))
        .map_err(|error| error.to_string())?;
    let log = File::create(work.join("dosbox.log")).map_err(|error| error.to_string())?;
    let errors = log.try_clone().map_err(|error| error.to_string())?;
    let status = Command::new(DOSBOX)
        .arg("-conf")
        .arg(&settings)
        .args(["-nogui", "-nomenu", "-silent", "-exit", "-fastlaunch"])
        .envs([("SDL_VIDEODRIVER", "dummy"), ("SDL_AUDIODRIVER", "dummy")])
        .stdout(log)
        .stderr(errors)
        .status()
        .map_err(|error| format!("cannot run {DOSBOX}, which runs XACT: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{DOSBOX}: {status}"))
    }
}

/// The last lines of a report, if there is one.
fn tail(path: &Path) -> String {
    let text = fs::read(path).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let shown = lines.len().saturating_sub(SHOWN_LINES);
    lines[shown..]
        .iter()
        .map(|line| format!("  {line}\n"))
        .collect()
}
