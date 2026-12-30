use std::path::Path;

use aavin_core::resolve_crate_capacity;
use serde::Deserialize;

#[derive(Deserialize)]
struct CapacityFixture {
    capacity_cases: Vec<CapacityCase>,
}

#[derive(Deserialize)]
struct CapacityCase {
    dominant_id: String,
    raw_count: i64,
    strict_mode: bool,
    error_correction: bool,
    verified: i64,
    expected: i64,
    is_compensated: bool,
    note: String,
}

#[test]
fn golden_capacity_resolution_240_cases() {
    let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("fixtures/capacity_and_dedup.json");
    let raw = std::fs::read_to_string(&fixture_path).expect("read capacity_and_dedup.json");
    let data: CapacityFixture = serde_json::from_str(&raw).expect("parse fixture");
    assert_eq!(data.capacity_cases.len(), 240);

    for (idx, c) in data.capacity_cases.iter().enumerate() {
        let got = resolve_crate_capacity(
            &c.dominant_id,
            c.raw_count,
            c.strict_mode,
            c.error_correction,
        );
        assert_eq!(
            got.verified, c.verified,
            "case {idx} verified ({})",
            c.dominant_id
        );
        assert_eq!(got.expected, c.expected, "case {idx} expected");
        assert_eq!(
            got.is_compensated, c.is_compensated,
            "case {idx} is_compensated"
        );
        assert_eq!(got.note, c.note, "case {idx} note");

        let raw_alias = match c.dominant_id.as_str() {
            "blue_500" => Some("Purple_Packet"),
            "blue_200" => Some("Purple_Packet_200"),
            "red_1000" => Some("Red_Packet"),
            "red_500" => Some("Red_Packet_500"),
            "gold_500" => Some("Yellow_Packet"),
            _ => None,
        };
        if let Some(alias) = raw_alias {
            let got_alias =
                resolve_crate_capacity(alias, c.raw_count, c.strict_mode, c.error_correction);
            assert_eq!(got_alias, got, "case {idx} raw alias {alias} parity");
        }
    }
}
