pub mod dto;

use std::collections::BTreeMap;

pub use dto::*;

pub const APP_VERSION: &str = "2.1.0-rs";
pub const GPU_NAME_DEFAULT: &str = "NVIDIA GeForce RTX 3050";
pub const GPU_TOTAL_MB_DEFAULT: i64 = 8192;

/// Parse common boolean environment strings (`1`/`true`/`yes`/`on` vs `0`/`false`/`no`/`off`).
pub fn parse_env_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VariantSpec {
    pub class_id: usize,
    pub id: &'static str,
    pub name: &'static str,
    pub sku: &'static str,
    pub is_crate: bool,
    pub volume_l: f64,
    pub price_rs: f64,
    pub color_bgr: [u8; 3],
    pub color_hex: &'static str,
    pub expected_crate_pkts: i64,
}

pub const VARIANTS: [VariantSpec; 7] = [
    VariantSpec {
        class_id: 0,
        id: "blue_crater",
        name: "Blue Crate (Outer)",
        sku: "Blue_Crater",
        is_crate: true,
        volume_l: 0.0,
        price_rs: 0.0,
        color_bgr: [255, 120, 0],
        color_hex: "#0284c7",
        expected_crate_pkts: 24,
    },
    VariantSpec {
        class_id: 1,
        id: "orange_crater",
        name: "Orange Crate (Outer)",
        sku: "Orange_Crater",
        is_crate: true,
        volume_l: 0.0,
        price_rs: 0.0,
        color_bgr: [0, 140, 255],
        color_hex: "#f97316",
        expected_crate_pkts: 24,
    },
    VariantSpec {
        class_id: 2,
        id: "blue_500",
        name: "Aavin Delite 500ml",
        sku: "Purple_Packet",
        is_crate: false,
        volume_l: 0.5,
        price_rs: 22.0,
        color_bgr: [210, 80, 160],
        color_hex: "#2563eb",
        expected_crate_pkts: 24,
    },
    VariantSpec {
        class_id: 3,
        id: "blue_200",
        name: "Aavin Delite 200ml",
        sku: "Purple_Packet_200",
        is_crate: false,
        volume_l: 0.2,
        price_rs: 10.0,
        color_bgr: [255, 100, 200],
        color_hex: "#c084fc",
        expected_crate_pkts: 60,
    },
    VariantSpec {
        class_id: 4,
        id: "red_1000",
        name: "Aavin TeaMate 1000ml",
        sku: "Red_Packet",
        is_crate: false,
        volume_l: 1.0,
        price_rs: 68.0,
        color_bgr: [40, 40, 220],
        color_hex: "#dc2626",
        expected_crate_pkts: 12,
    },
    VariantSpec {
        class_id: 5,
        id: "red_500",
        name: "Aavin TeaMate 500ml",
        sku: "Red_Packet_500",
        is_crate: false,
        volume_l: 0.5,
        price_rs: 34.0,
        color_bgr: [0, 140, 255],
        color_hex: "#ea580c",
        expected_crate_pkts: 24,
    },
    VariantSpec {
        class_id: 6,
        id: "gold_500",
        name: "Aavin Gold 500ml",
        sku: "Yellow_Packet",
        is_crate: false,
        volume_l: 0.5,
        price_rs: 28.0,
        color_bgr: [20, 210, 240],
        color_hex: "#eab308",
        expected_crate_pkts: 24,
    },
];

pub const PACKET_VARIANT_IDS: [&str; 5] =
    ["blue_500", "blue_200", "red_1000", "red_500", "gold_500"];

#[inline]
pub fn is_crate_class(class_id: i32) -> bool {
    class_id == 0 || class_id == 1
}

#[inline]
pub fn variant_by_class(class_id: i32) -> Option<&'static VariantSpec> {
    if (0..VARIANTS.len() as i32).contains(&class_id) {
        Some(&VARIANTS[class_id as usize])
    } else {
        None
    }
}

#[inline]
pub fn canonical_sku_id(id: &str) -> &str {
    match id {
        "Purple_Packet" => "blue_500",
        "Purple_Packet_200" => "blue_200",
        "Red_Packet" => "red_1000",
        "Red_Packet_500" => "red_500",
        "Yellow_Packet" => "gold_500",
        _ => id,
    }
}

#[inline]
pub fn variant_by_id(id: &str) -> Option<&'static VariantSpec> {
    let canon = canonical_sku_id(id);
    VARIANTS.iter().find(|v| v.id == canon)
}

#[inline]
pub fn class_id_from_name(name: &str) -> Option<usize> {
    VARIANTS.iter().find(|v| v.sku == name).map(|v| v.class_id)
}

#[inline]
pub fn expected_crate_pkts(dominant_id: &str) -> i64 {
    match canonical_sku_id(dominant_id) {
        "blue_200" => 60,
        "red_1000" => 12,
        "blue_500" | "gold_500" | "red_500" => 24,
        canon => variant_by_id(canon)
            .map(|v| v.expected_crate_pkts)
            .unwrap_or(24),
    }
}

pub fn default_variant_counts() -> BTreeMap<String, i64> {
    PACKET_VARIANT_IDS
        .iter()
        .map(|k| ((*k).to_string(), 0))
        .collect()
}

pub fn default_booth_state() -> BoothState {
    BoothState {
        booth_id: "BOOTH-01".to_string(),
        name: "Booth 01".to_string(),
        vehicle_no: "TN-01-AA-0001".to_string(),
        requirements: default_variant_counts(),
        loaded: default_variant_counts(),
    }
}

/// Match Python's round-half-to-even semantics for decimal display fields.
#[inline]
pub fn py_round(value: f64, decimals: u32) -> f64 {
    if decimals == 0 {
        return value.round_ties_even();
    }
    let factor = 10f64.powi(decimals as i32);
    let scaled = (value * factor).round_ties_even();
    let res = scaled / factor;
    if res == 0.0 { 0.0 } else { res }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapacityResolution {
    pub verified: i64,
    pub expected: i64,
    pub is_compensated: bool,
    pub note: String,
}

/// Exact port of `web_dashboard/app.py:resolve_crate_capacity`.
pub fn resolve_crate_capacity(
    dominant_id: &str,
    raw_count: i64,
    strict_mode: bool,
    error_correction: bool,
) -> CapacityResolution {
    let canon = canonical_sku_id(dominant_id);
    let expected = expected_crate_pkts(canon);

    if canon == "blue_200" {
        if raw_count > 0 {
            let is_comp = raw_count != 60;
            let note = if is_comp {
                format!("Layer Stack: {raw_count} visible -> 60 Packets (Full Crate)")
            } else {
                "Exact 60 Packets (Full Crate)".to_string()
            };
            return CapacityResolution {
                verified: 60,
                expected,
                is_compensated: is_comp,
                note,
            };
        }
        return CapacityResolution {
            verified: 0,
            expected,
            is_compensated: false,
            note: "Empty 200ml Crate (0 Packets)".to_string(),
        };
    }

    if raw_count == expected {
        CapacityResolution {
            verified: raw_count,
            expected,
            is_compensated: false,
            note: format!("Exact {expected} Packets (Direct Optical)"),
        }
    } else if error_correction && !strict_mode && raw_count > 0 && (raw_count - expected).abs() == 1
    {
        CapacityResolution {
            verified: expected,
            expected,
            is_compensated: true,
            note: format!("±1 Precision Pass: {raw_count} optical -> {expected} Packets"),
        }
    } else if raw_count > expected {
        CapacityResolution {
            verified: raw_count,
            expected,
            is_compensated: false,
            note: format!("Overfilled (+{} extra pkts)", raw_count - expected),
        }
    } else {
        CapacityResolution {
            verified: raw_count,
            expected,
            is_compensated: false,
            note: format!("Underfilled (-{} missing pkts)", expected - raw_count),
        }
    }
}

/// Exact port of `web_dashboard/app.py:is_crate_sized_packet_box`.
#[inline]
pub fn is_crate_sized_packet_box(pkt_box: [f32; 4], crate_box: [f32; 4]) -> bool {
    let pw = (pkt_box[2] - pkt_box[0]).max(0.0) as f64;
    let ph = (pkt_box[3] - pkt_box[1]).max(0.0) as f64;
    let cw = (crate_box[2] - crate_box[0]).max(1.0) as f64;
    let ch = (crate_box[3] - crate_box[1]).max(1.0) as f64;
    if (pw * ph) > 0.32 * (cw * ch) {
        return true;
    }
    if pw > 0.62 * cw && ph > 0.50 * ch {
        return true;
    }
    false
}

/// Owned tightly-packed BGR24 image frame matching OpenCV layout `(H, W, 3)`.
#[derive(Debug, Clone)]
pub struct BgrImage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl BgrImage {
    pub fn new(width: usize, height: usize, fill: u8) -> Self {
        Self {
            width,
            height,
            data: vec![fill; width * height * 3],
        }
    }

    pub fn from_raw(width: usize, height: usize, data: Vec<u8>) -> Option<Self> {
        if data.len() == width.checked_mul(height)?.checked_mul(3)? {
            Some(Self {
                width,
                height,
                data,
            })
        } else {
            None
        }
    }

    #[inline]
    pub fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.width + x) * 3;
        [self.data[i], self.data[i + 1], self.data[i + 2]]
    }

    #[inline]
    pub fn set_pixel(&mut self, x: usize, y: usize, bgr: [u8; 3]) {
        let i = (y * self.width + x) * 3;
        self.data[i] = bgr[0];
        self.data[i + 1] = bgr[1];
        self.data[i + 2] = bgr[2];
    }

    pub fn crop(&self, x1: usize, y1: usize, x2: usize, y2: usize) -> Self {
        let x1 = x1.min(self.width);
        let y1 = y1.min(self.height);
        let x2 = x2.clamp(x1, self.width);
        let y2 = y2.clamp(y1, self.height);
        let cw = x2 - x1;
        let ch = y2 - y1;
        let mut out = vec![0u8; cw * ch * 3];
        for r in 0..ch {
            let src_start = ((y1 + r) * self.width + x1) * 3;
            let dst_start = r * cw * 3;
            out[dst_start..dst_start + cw * 3]
                .copy_from_slice(&self.data[src_start..src_start + cw * 3]);
        }
        Self {
            width: cw,
            height: ch,
            data: out,
        }
    }
}

/// Evaluation fields populated by `evaluate_crate_fields` (port of `_evaluate_crate_dict`).
#[derive(Debug, Clone)]
pub struct CrateEvaluation {
    pub dominant_id: String,
    pub dominant_name: String,
    pub dominant_sku: String,
    pub verified_packets: i64,
    pub expected_packets: i64,
    pub total_liters: f64,
    pub total_value_rs: f64,
    pub is_compensated: bool,
    pub overlap_note: String,
    pub verdict: String,
    pub verdict_level: String,
    pub color_bgr: [u8; 3],
}

pub fn evaluate_crate_fields(
    variant_counts: &BTreeMap<String, i64>,
    dominant_id_hint: Option<&str>,
    verified_packets: i64,
    expected_packets: i64,
    is_compensated: bool,
    regulation_note: &str,
    is_scanning: bool,
) -> CrateEvaluation {
    if is_scanning {
        let dom_id = canonical_sku_id(dominant_id_hint.unwrap_or("blue_500"));
        let dom_info = variant_by_id(dom_id).unwrap_or(&VARIANTS[2]);
        return CrateEvaluation {
            dominant_id: dom_id.to_string(),
            dominant_name: dom_info.name.to_string(),
            dominant_sku: dom_info.sku.to_string(),
            verified_packets,
            expected_packets,
            total_liters: py_round(verified_packets as f64 * dom_info.volume_l, 1),
            total_value_rs: py_round(verified_packets as f64 * dom_info.price_rs, 2),
            is_compensated: false,
            overlap_note: regulation_note.to_string(),
            verdict: format!("SCANNING ENTRY ({verified_packets} pkts visible)"),
            verdict_level: "normal".to_string(),
            color_bgr: [200, 130, 30],
        };
    }

    if verified_packets > 0 {
        let dom_id = dominant_id_hint
            .filter(|s| !s.is_empty())
            .map(|s| canonical_sku_id(s).to_string())
            .unwrap_or_else(|| {
                variant_counts
                    .iter()
                    .max_by(|(ka, va), (kb, vb)| va.cmp(vb).then_with(|| kb.cmp(ka)))
                    .map(|(k, _)| canonical_sku_id(k).to_string())
                    .unwrap_or_else(|| "blue_500".to_string())
            });
        let dom_info = variant_by_id(&dom_id).unwrap_or(&VARIANTS[2]);
        let crate_liters = verified_packets as f64 * dom_info.volume_l;
        let crate_val = verified_packets as f64 * dom_info.price_rs;

        let sig_vars: Vec<(&str, i64)> = variant_counts
            .iter()
            .filter(|(k, v)| **v >= 2 || k.as_str() == dom_id)
            .map(|(k, v)| (k.as_str(), *v))
            .collect();
        let is_pure = sig_vars.len() <= 1;

        let (verdict, level, color_bgr) = if verified_packets == expected_packets {
            if is_pure {
                (
                    format!("PASSED ({crate_liters:.1}L / {verified_packets} Pkts)"),
                    "pass",
                    [16, 180, 20],
                )
            } else {
                let mixed_desc = sig_vars
                    .iter()
                    .map(|(k, v)| {
                        let prefix = k.split('_').next().unwrap_or(k).to_ascii_uppercase();
                        format!("{v} {prefix}")
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                (format!("MIXED CRATE ({mixed_desc})"), "warn", [0, 140, 255])
            }
        } else if verified_packets < expected_packets {
            let shortage = expected_packets - verified_packets;
            (
                format!(
                    "UNDERFILLED ({verified_packets}/{expected_packets}) - Missing {shortage} Pkts"
                ),
                "defect",
                [20, 20, 220],
            )
        } else {
            let excess = verified_packets - expected_packets;
            (
                format!(
                    "OVERFILLED ({verified_packets}/{expected_packets}) - Excess +{excess} Pkts"
                ),
                "warn",
                [0, 140, 255],
            )
        };

        return CrateEvaluation {
            dominant_id: dom_id,
            dominant_name: dom_info.name.to_string(),
            dominant_sku: dom_info.sku.to_string(),
            verified_packets,
            expected_packets,
            total_liters: py_round(crate_liters, 1),
            total_value_rs: py_round(crate_val, 2),
            is_compensated,
            overlap_note: regulation_note.to_string(),
            verdict,
            verdict_level: level.to_string(),
            color_bgr,
        };
    }

    CrateEvaluation {
        dominant_id: "empty_crate".to_string(),
        dominant_name: "Empty Crate".to_string(),
        dominant_sku: "Crate_Empty".to_string(),
        verified_packets: 0,
        expected_packets: 24,
        total_liters: 0.0,
        total_value_rs: 0.0,
        is_compensated: false,
        overlap_note: "Empty Container".to_string(),
        verdict: "EMPTY CRATE DETECTED (0 Packets)".to_string(),
        verdict_level: "warn".to_string(),
        color_bgr: [0, 140, 255],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_aliases_and_tie_break_are_consistent() {
        let aliases = [
            ("Purple_Packet", "blue_500", 24),
            ("Purple_Packet_200", "blue_200", 60),
            ("Red_Packet", "red_1000", 12),
            ("Red_Packet_500", "red_500", 24),
            ("Yellow_Packet", "gold_500", 24),
        ];
        for (raw_sku, canon, expected) in aliases {
            assert_eq!(canonical_sku_id(raw_sku), canon);
            assert_eq!(expected_crate_pkts(raw_sku), expected);
            assert_eq!(expected_crate_pkts(canon), expected);
            for raw in 0..=62 {
                for strict in [false, true] {
                    for ec in [false, true] {
                        assert_eq!(
                            resolve_crate_capacity(raw_sku, raw, strict, ec),
                            resolve_crate_capacity(canon, raw, strict, ec),
                        );
                    }
                }
            }
        }
        let mut tied = BTreeMap::new();
        tied.insert("red_1000".to_string(), 12);
        tied.insert("blue_500".to_string(), 12);
        let eval = evaluate_crate_fields(&tied, None, 24, 24, false, "tie", false);
        assert_eq!(eval.dominant_id, "blue_500");
    }
}
