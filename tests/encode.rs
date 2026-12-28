//! Every design in `tests/designs`, decoded, and encoded again from the
//! JSON alone.

#[path = "support/designs.rs"]
mod designs;

use designs::{Routed, all, directory, read};
use serde_json::{Value, json};
use xc3000_tools::design::Design;
use xc3000_tools::encode::{EncodeError, encode};

fn decode(routed: &Routed) -> Value {
    let design =
        Design::decode(&routed.bitstream, routed.part, routed.package).expect("a sound bitstream");
    serde_json::to_value(design).expect("JSON")
}

fn read_json(design: &Value) -> Design {
    serde_json::from_value(design.clone()).expect("a design")
}

#[test]
fn every_file_is_made_again_from_its_json() {
    let tied = directory().join("tied");
    for routed in all(&directory()).iter().chain(&all(&tied)) {
        let encoded = encode(&read_json(&decode(routed))).expect("an encoding");
        assert_eq!(encoded.unexplained, 0, "{}", routed.name);
        assert!(encoded.bytes == routed.bitstream, "{} differs", routed.name);
    }
}

/// The bytes from the configuration's dummy ones to its end, and some of
/// fill.
fn raw(routed: &Routed) -> Vec<u8> {
    const HEADER: [u8; 2] = [0xff, 0x20];
    const BYTES: usize = 3870;
    let start = routed
        .bitstream
        .windows(HEADER.len())
        .position(|bytes| bytes == HEADER)
        .expect("a header");
    routed.bitstream[start..start + BYTES].to_vec()
}

#[test]
fn raw_bytes_are_made_again_in_either_order() {
    let routed = read(&directory().join("ff"));
    let bytes = raw(&routed);
    let reversed = bytes.iter().map(|byte| byte.reverse_bits()).collect();
    for bitstream in [bytes, reversed] {
        let design = Design::decode(&bitstream, routed.part, routed.package).expect("a decode");
        assert!(encode(&design).expect("an encoding").bytes == bitstream);
    }
}

#[test]
fn a_file_this_crate_cannot_write_is_refused() {
    let routed = read(&directory().join("ff"));
    let bitstream = [&[0x55][..], &raw(&routed)].concat();
    let design = Design::decode(&bitstream, routed.part, routed.package).expect("a decode");
    assert_eq!(design.file, None);
    assert_eq!(encode(&design), Err(EncodeError::NoFile));
}

/// Bits on for no known reason are kept.
#[test]
fn unexplained_bits_are_encoded() {
    let mut design = decode(&read(&directory().join("ff")));
    design["unexplained"] = json!([{"bits": ["3.5"], "near": []}]);
    let encoded = encode(&read_json(&design)).expect("an encoding");
    assert_eq!(encoded.unexplained, 1);
}

/// Each change to a design's JSON is what is then decoded.
#[test]
fn a_changed_design_is_another_file() {
    let routed = read(&directory().join("t2"));
    let original = decode(&routed);
    let changed = |change: &dyn Fn(&mut Value)| {
        let mut design = original.clone();
        change(&mut design);
        let bitstream = encode(&read_json(&design)).expect("an encoding").bytes;
        assert!(bitstream != routed.bitstream);
        decode(&Routed {
            bitstream,
            name: routed.name.clone(),
            lca: String::new(),
            ..routed
        })
    };
    let table = changed(&|design| design["clbs"]["AA"]["lut"]["F"] = "8000".into());
    assert_eq!(table["clbs"]["AA"]["lut"]["F"], "8000");
    assert_eq!(table["nets"], original["nets"]);
    let option = changed(&|design| design["options"]["input"] = "CMOS".into());
    assert_eq!(option["options"]["input"], "CMOS");
    let net = changed(&|design| {
        let connections = design["nets"][0]["connections"].as_array_mut();
        connections.expect("connections").pop();
    });
    assert_ne!(net["nets"], original["nets"]);
}

/// What is wrong with a design is said, and nothing is encoded.
#[test]
fn a_wrong_design_is_refused() {
    let original = decode(&read(&directory().join("tied/ff")));
    let refused = |change: &dyn Fn(&mut Value)| {
        let mut design = original.clone();
        change(&mut design);
        encode(&read_json(&design)).expect_err("a refusal")
    };
    let connect = |name: &'static str| {
        move |design: &mut Value| {
            let connections = design["nets"][0]["connections"].as_array_mut();
            connections.expect("connections").push(name.into());
        }
    };
    assert_eq!(
        refused(&connect("row.Z.local.1:AA.A")),
        EncodeError::Connection("row.Z.local.1:AA.A".to_owned())
    );
    assert!(matches!(
        refused(&|design| {
            connect("col.A.local.1:AA.B")(design);
            connect("col.A.local.3:AA.B")(design);
        }),
        EncodeError::Contention { pin, .. } if pin == "AA.B"
    ));
    assert_eq!(
        refused(&|design| design["options"]["input"] = "ECL".into()),
        EncodeError::Option {
            element: "input".to_owned(),
            value: "ECL".to_owned()
        }
    );
    assert!(matches!(
        refused(&|design| design["directions"] = json!({})),
        EncodeError::Direction(_)
    ));
    for bit in ["285.0", "0.108", "7"] {
        assert_eq!(
            refused(&|design| {
                design["unexplained"] = json!([{"bits": [bit], "near": []}]);
            }),
            EncodeError::Bit(bit.to_owned())
        );
    }
    assert_eq!(
        refused(&|design| design["file"] = Value::Null),
        EncodeError::NoFile
    );
    assert!(matches!(
        refused(&|design| design["file"]["design"] = "x".repeat(78).into()),
        EncodeError::File(_)
    ));
    assert!(matches!(
        refused(&|design| design["file"] = json!({"format": "raw", "bytes": 100})),
        EncodeError::File(_)
    ));
}

/// JSON that is no design's is not read.
#[test]
fn json_of_no_design_is_refused() {
    let original = decode(&read(&directory().join("ff")));
    let changes: [fn(&mut Value); 3] = [
        |design| design["part"] = "XC3090".into(),
        |design| {
            design.as_object_mut().expect("an object").remove("hidden");
        },
        |design| {
            let blocks = design["clbs"].as_object_mut().expect("blocks");
            blocks.values_mut().next().expect("a block")["lut"]["F"] = "12".into();
        },
    ];
    for change in changes {
        let mut design = original.clone();
        change(&mut design);
        assert!(serde_json::from_value::<Design>(design).is_err());
    }
}
