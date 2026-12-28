//! Routing a changed design again: what is found to have changed, and what
//! is made of XACT's answer.  Running XACT is for a test by hand.

#[path = "support/designs.rs"]
mod designs;
#[path = "support/lca.rs"]
mod lca;
#[path = "support/work.rs"]
mod work;

use std::collections::BTreeSet;
use std::fs;
use std::process::Command;

use designs::{Routed, directory, read};
use lca::Lca;
use serde_json::Value;
use work::{TOOLS, Work, errors, instance, replace};
use xc3000_tools::build::build;
use xc3000_tools::design::{Design, Net};
use xc3000_tools::encode::encode;
use xc3000_tools::netlist::Netlist;
use xc3000_tools::reroute::{Change, Plan, RerouteError};
use xc3000_tools::routing::Routing;

const NET: &str = "PAD12.I";
const PIN: &str = "BB.A";

fn design(routed: &Routed) -> Design {
    Design::decode(&routed.bitstream, routed.part, routed.package).expect("a decode")
}

/// The routing of a design without its connections to a pin.
fn without(design: &Design, pin: &str) -> Routing {
    let text = Routing::of(design)
        .and_then(|routing| routing.write())
        .expect("the routing");
    let mut json: Value = serde_json::from_str(&text).expect("JSON");
    for net in json["nets"].as_object_mut().expect("the nets").values_mut() {
        let connections = net.as_array_mut().expect("connections");
        connections.retain(|name| !name.as_str().expect("a name").ends_with(&format!(":{pin}")));
    }
    Routing::read(&json.to_string()).expect("the routing")
}

/// The plan for a design whose routing lacks a pin.
fn plan(design: &Design, pin: &str) -> Result<Plan, RerouteError> {
    let netlist = Netlist::of(design).expect("a netlist");
    Plan::new(netlist, without(design, pin))
}

#[test]
fn what_the_routing_lacks_is_to_be_routed() {
    let design = design(&read(&directory().join("ff")));
    let plan = plan(&design, PIN).expect("a plan");
    assert_eq!(
        plan.changes(),
        [Change {
            net: NET.to_owned(),
            added: vec![PIN.to_owned()],
            removed: Vec::new(),
        }]
    );
    assert!(!plan.is_tied());
    assert!(plan.constraints().contains("Lock pin BB.A ;\r\n"));
    let lca = Lca::parse(plan.lca());
    let given: BTreeSet<BTreeSet<String>> = lca.nets.into_values().collect();
    let wanted = design.nets.iter().map(|net| {
        net.sources
            .iter()
            .chain(&net.destinations)
            .cloned()
            .collect()
    });
    assert_eq!(given, wanted.collect());
    assert_eq!(lca.blocks.len(), design.clbs.len() + design.iobs.len());
}

#[test]
fn the_same_design_has_nothing_to_route() {
    let design = design(&read(&directory().join("dense")));
    let netlist = Netlist::of(&design).expect("a netlist");
    let plan = Plan::new(netlist, Routing::of(&design).expect("the routing")).expect("a plan");
    assert_eq!(plan.changes(), []);
}

/// XACT's answer is the design as it was before its routing lost a pin.
#[test]
fn the_routing_found_is_built() {
    let routed = read(&directory().join("ff"));
    let whole = design(&routed);
    let made = plan(&whole, PIN)
        .expect("a plan")
        .finish(&routed.bitstream, None)
        .expect("a bitstream");
    assert!(made.bitstream == routed.bitstream);
    assert!(made.bits > 0);
    let netlist = Netlist::of(&whole).expect("a netlist");
    assert!(build(&netlist, &made.routing).expect("a bitstream").bytes == routed.bitstream);
}

#[test]
fn an_answer_that_is_not_the_design_is_refused() {
    let routed = read(&directory().join("ff"));
    let whole = design(&routed);
    let plan = plan(&whole, PIN).expect("a plan");
    // Another design.
    let other = read(&directory().join("small")).bitstream;
    assert!(matches!(
        plan.finish(&other, None),
        Err(RerouteError::NotRouted { .. })
    ));
    // The design, with more on a net that was to stay as it was.
    let mut moved = whole.clone();
    let mut nets = moved.nets.iter_mut();
    let net = nets.find(|net| net.name == "BC.X").expect("the net");
    net.connections.push("BD.20.1.2-13".to_owned());
    let moved = encode(&moved).expect("a bitstream").bytes;
    let refusal = plan.finish(&moved, None);
    assert!(
        matches!(&refusal, Err(RerouteError::Moved { net, .. }) if net == "BC.X"),
        "{refusal:?}"
    );
}

/// APR does not take an XC3042A.
#[test]
fn an_xc3042a_is_refused() {
    let whole = design(&read(&directory().join("aparts")));
    let net = &whole.nets[0];
    let refusal = plan(&whole, &net.destinations[0]);
    assert!(matches!(refusal, Err(RerouteError::Part(_))), "{refusal:?}");
}

/// Moves a load of the design's to another net, in its Verilog.
fn moved(test: &str, routed: Routed) -> (Work, String) {
    let work = Work::new(test, routed);
    let verilog = work.text("design.v");
    let pad = instance(&verilog, "xc3000_iob", "PAD1");
    let changed = replace(&verilog, pad, &replace(pad, ".O(BE_X)", ".O(BE_Y)"));
    (work, changed)
}

const REROUTE: [&str; 5] = [
    "reroute",
    "changed.v",
    "routing.json",
    "new.json",
    "out.bit",
];

#[test]
fn no_xact_is_said() {
    let (work, changed) = moved("no_xact", read(&directory().join("ff")));
    fs::write(work.path("changed.v"), changed).expect("the Verilog");
    let refused = Command::new(TOOLS)
        .current_dir(&work.directory)
        .env_remove("XACT_TREE")
        .args(REROUTE)
        .output()
        .expect("xc3000-tools");
    assert!(!refused.status.success());
    let said = errors(&refused);
    assert!(said.contains("BE.X: no longer to PAD1.O"), "{said}");
    assert!(said.contains("BE.Y: to PAD1.O"), "{said}");
    assert!(
        said.contains("set XACT_TREE to the XACT 6.0.1 tree"),
        "{said}"
    );
    assert!(!work.path("out.bit").exists() && !work.path("new.json").exists());
}

#[test]
#[ignore = "needs XACT, in XACT_TREE, and DOSBox-X"]
fn xact_routes_a_moved_load() {
    for (test, name) in [("xact", "ff"), ("xact_tied", "tied/ff")] {
        let (work, changed) = moved(test, read(&directory().join(name)));
        let refusal = work.build(&changed, &work.text("routing.json"));
        assert!(refusal.expect_err("a refusal").contains("PAD1.O"));
        let routed = work.run(&REROUTE);
        assert!(routed.status.success(), "{}", errors(&routed));
        let bitstream = fs::read(work.path("out.bit")).expect("the bitstream");
        let built = work.build(&changed, &work.text("new.json"));
        assert!(built.expect("a bitstream") == bitstream);
        let net_of = |bitstream: &[u8]| {
            let nets = work.decode(bitstream).nets;
            let on = |net: &Net| net.destinations.iter().any(|pin| pin == "PAD1.O");
            nets.into_iter().find(on).expect("the net").name
        };
        assert_eq!(net_of(&work.routed.bitstream), "BE.X");
        assert_eq!(net_of(&bitstream), "BE.Y");
    }
}
