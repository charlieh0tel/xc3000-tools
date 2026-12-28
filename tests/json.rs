//! A design's JSON is all of the design.

#[path = "support/designs.rs"]
mod designs;

use xc3000_tools::design::Design;

#[test]
fn a_design_is_read_as_it_was_written() {
    for routed in designs::all(&designs::directory()) {
        let design = Design::decode(&routed.bitstream, routed.part, routed.package)
            .expect("a sound bitstream");
        let json = serde_json::to_string(&design).expect("JSON");
        let read: Design = serde_json::from_str(&json).expect("the design");
        assert_eq!(read, design, "{}", routed.name);
    }
}
