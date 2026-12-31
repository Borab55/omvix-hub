use crate::models::{
    BoardProfile, BoardQuirks, BoardVerificationTier, KeyboardType, ThermalProfilePayloadFormat,
    ThermalProfileScheme,
};
use std::borrow::Cow;

/// Curated HP Victus & OMEN motherboard profiles with live-verified or community quirk metadata.
const KNOWN_BOARDS: &[BoardProfile] = &[
    BoardProfile {
        board_id: Cow::Borrowed("8C99"),
        marketing_name: Cow::Borrowed("HP Victus 16-r1xxx (Intel 14th Gen HX)"),
        thermal_scheme: ThermalProfileScheme::VictusS,
        expected_has_mux: true,
        expected_keyboard: KeyboardType::SingleZoneRgb,
        expected_charge_limit: true,
        notes: Cow::Borrowed("Primary reference test platform (i7-14700HX + RTX 4070)."),
        verification_tier: BoardVerificationTier::Verified,
        quirks: BoardQuirks {
            thermal_0x1a_payload: ThermalProfilePayloadFormat::FourByteWithByBios,
            has_chassis_sensor_0x23: Some(true),
            keyboard_white_only_stub: false,
        },
    },
    BoardProfile {
        board_id: Cow::Borrowed("8A3E"),
        marketing_name: Cow::Borrowed("HP Victus 15-fb0xxx (AMD Ryzen 5000H)"),
        thermal_scheme: ThermalProfileScheme::Victus,
        expected_has_mux: false,
        expected_keyboard: KeyboardType::WhiteBacklight,
        expected_charge_limit: true,
        notes: Cow::Borrowed(
            "Support-bundle verified (Ryzen 5 5600H + GTX 1650, BIOS F.22): uses 2-byte 0x1A, no MUX (0x52 rc=3), no 0x23 chassis sensor, white backlight with stub RGB ColorTable (0x06 0x32).",
        ),
        verification_tier: BoardVerificationTier::Verified,
        quirks: BoardQuirks {
            thermal_0x1a_payload: ThermalProfilePayloadFormat::TwoByte,
            has_chassis_sensor_0x23: Some(false),
            keyboard_white_only_stub: true,
        },
    },
    BoardProfile {
        board_id: Cow::Borrowed("8A3D"),
        marketing_name: Cow::Borrowed("HP Victus 15-fb0xxx (Sibling)"),
        thermal_scheme: ThermalProfileScheme::Victus,
        expected_has_mux: false,
        expected_keyboard: KeyboardType::WhiteBacklight,
        expected_charge_limit: true,
        notes: Cow::Borrowed("Sibling Victus 15-fb0xxx board (Linux hp-wmi.c)."),
        verification_tier: BoardVerificationTier::Community,
        quirks: BoardQuirks {
            thermal_0x1a_payload: ThermalProfilePayloadFormat::TwoByte,
            has_chassis_sensor_0x23: None,
            keyboard_white_only_stub: false,
        },
    },
    BoardProfile {
        board_id: Cow::Borrowed("8C9C"),
        marketing_name: Cow::Borrowed("HP Victus 16-s1xxx / OMEN Transcend (AMD)"),
        thermal_scheme: ThermalProfileScheme::VictusS,
        expected_has_mux: true,
        expected_keyboard: KeyboardType::SingleZoneRgb,
        expected_charge_limit: true,
        notes: Cow::Borrowed("Victus-S thermal table family."),
        verification_tier: BoardVerificationTier::Community,
        quirks: BoardQuirks {
            thermal_0x1a_payload: ThermalProfilePayloadFormat::Auto,
            has_chassis_sensor_0x23: None,
            keyboard_white_only_stub: false,
        },
    },
    BoardProfile {
        board_id: Cow::Borrowed("8BBE"),
        marketing_name: Cow::Borrowed("HP Victus 16-r0xxx (Intel 13th Gen)"),
        thermal_scheme: ThermalProfileScheme::VictusS,
        expected_has_mux: true,
        expected_keyboard: KeyboardType::SingleZoneRgb,
        expected_charge_limit: true,
        notes: Cow::Borrowed("2023 Victus 16 Intel series."),
        verification_tier: BoardVerificationTier::Community,
        quirks: BoardQuirks {
            thermal_0x1a_payload: ThermalProfilePayloadFormat::Auto,
            has_chassis_sensor_0x23: None,
            keyboard_white_only_stub: false,
        },
    },
    BoardProfile {
        board_id: Cow::Borrowed("8BD5"),
        marketing_name: Cow::Borrowed("HP Victus 16-s0xxx (AMD Ryzen 7040)"),
        thermal_scheme: ThermalProfileScheme::VictusS,
        expected_has_mux: true,
        expected_keyboard: KeyboardType::SingleZoneRgb,
        expected_charge_limit: true,
        notes: Cow::Borrowed("2023 Victus 16 AMD series."),
        verification_tier: BoardVerificationTier::Community,
        quirks: BoardQuirks {
            thermal_0x1a_payload: ThermalProfilePayloadFormat::Auto,
            has_chassis_sensor_0x23: None,
            keyboard_white_only_stub: false,
        },
    },
    BoardProfile {
        board_id: Cow::Borrowed("8A25"),
        marketing_name: Cow::Borrowed("HP Victus 16-d1xxx / e1xxx"),
        thermal_scheme: ThermalProfileScheme::Victus,
        expected_has_mux: false,
        expected_keyboard: KeyboardType::WhiteBacklight,
        expected_charge_limit: true,
        notes: Cow::Borrowed(
            "2022 Victus 16 series (0x00 Balanced / 0x01 Performance / 0x03 Quiet).",
        ),
        verification_tier: BoardVerificationTier::Community,
        quirks: BoardQuirks {
            thermal_0x1a_payload: ThermalProfilePayloadFormat::TwoByte,
            has_chassis_sensor_0x23: None,
            keyboard_white_only_stub: false,
        },
    },
    BoardProfile {
        board_id: Cow::Borrowed("8A4F"),
        marketing_name: Cow::Borrowed("HP Victus 15-fa0xxx"),
        thermal_scheme: ThermalProfileScheme::Victus,
        expected_has_mux: false,
        expected_keyboard: KeyboardType::WhiteBacklight,
        expected_charge_limit: true,
        notes: Cow::Borrowed("Victus 15 series."),
        verification_tier: BoardVerificationTier::Community,
        quirks: BoardQuirks {
            thermal_0x1a_payload: ThermalProfilePayloadFormat::TwoByte,
            has_chassis_sensor_0x23: None,
            keyboard_white_only_stub: false,
        },
    },
    BoardProfile {
        board_id: Cow::Borrowed("8A15"),
        marketing_name: Cow::Borrowed("HP OMEN 16-k0xxx / b1xxx"),
        thermal_scheme: ThermalProfileScheme::OmenV1,
        expected_has_mux: true,
        expected_keyboard: KeyboardType::FourZoneRgb,
        expected_charge_limit: true,
        notes: Cow::Borrowed("OMEN 16 2022 Intel series."),
        verification_tier: BoardVerificationTier::Community,
        quirks: BoardQuirks {
            thermal_0x1a_payload: ThermalProfilePayloadFormat::Auto,
            has_chassis_sensor_0x23: None,
            keyboard_white_only_stub: false,
        },
    },
    BoardProfile {
        board_id: Cow::Borrowed("8BAB"),
        marketing_name: Cow::Borrowed("HP OMEN 16-wf0xxx / xd0xxx"),
        thermal_scheme: ThermalProfileScheme::OmenV1,
        expected_has_mux: true,
        expected_keyboard: KeyboardType::FourZoneRgb,
        expected_charge_limit: true,
        notes: Cow::Borrowed("OMEN 16 2023/2024 series."),
        verification_tier: BoardVerificationTier::Community,
        quirks: BoardQuirks {
            thermal_0x1a_payload: ThermalProfilePayloadFormat::Auto,
            has_chassis_sensor_0x23: None,
            keyboard_white_only_stub: false,
        },
    },
    BoardProfile {
        board_id: Cow::Borrowed("8A16"),
        marketing_name: Cow::Borrowed("HP OMEN 17-ck1xxx"),
        thermal_scheme: ThermalProfileScheme::OmenV1,
        expected_has_mux: true,
        expected_keyboard: KeyboardType::FourZoneRgb,
        expected_charge_limit: true,
        notes: Cow::Borrowed("OMEN 17 series."),
        verification_tier: BoardVerificationTier::Community,
        quirks: BoardQuirks {
            thermal_0x1a_payload: ThermalProfilePayloadFormat::Auto,
            has_chassis_sensor_0x23: None,
            keyboard_white_only_stub: false,
        },
    },
];

/// Upstream Linux `drivers/platform/x86/hp/hp-wmi.c` board ID registries.
pub const UPSTREAM_OMEN_V0_BOARDS: &[&str] = &[
    "84DA", "84DB", "84DC", "8572", "8573", "8574", "8575", "8600", "8601", "8602", "8603", "8604",
    "8605", "8606", "8607", "860A", "8746", "8747", "8748", "8749", "874A", "8786", "8787", "8788",
    "878A", "878B", "878C", "87B5", "886B", "886C", "88C8", "88CB", "88D1", "88F4", "88F5", "88F6",
    "88F7", "88FD", "88FE", "88FF", "8900", "8901", "8902", "8912", "8917", "8918", "8949", "894A",
    "89EB", "8A17", "8A18", "8A42", "8A43", "8BAD", "8C58",
];

pub const UPSTREAM_OMEN_V1_BOARDS: &[&str] = &[
    "88D2", "8A44", "8A4D", "8BAA", "8BA9", "8BB3", "8BC2", "8BCA", "8BCD", "8C76", "8C77", "8C78",
    "8CC0", "8D24", "8D26", "8D3F", "8D40", "8D41", "8D42", "8D87", "8D88", "8DD0", "8DD6", "8E35",
    "8E41", "8F06", "8F1C", "8F21",
];

pub const UPSTREAM_VICTUS_BOARDS: &[&str] = &["88EE", "88F8", "8A26"];

pub const UPSTREAM_VICTUS_S_BOARDS: &[&str] = &["8B2F", "8BD4", "8C30", "8C9A", "8DE1"];

fn synthesize_upstream_board(
    board_id: &'static str,
    family_label: &'static str,
    scheme: ThermalProfileScheme,
    expected_has_mux: bool,
    expected_keyboard: KeyboardType,
    thermal_0x1a_payload: ThermalProfilePayloadFormat,
) -> BoardProfile {
    BoardProfile {
        board_id: Cow::Borrowed(board_id),
        marketing_name: Cow::Borrowed(family_label),
        thermal_scheme: scheme,
        expected_has_mux,
        expected_keyboard,
        expected_charge_limit: true,
        notes: Cow::Borrowed("Matched from upstream Linux hp-wmi.c board registry."),
        verification_tier: BoardVerificationTier::UpstreamHpWmi,
        quirks: BoardQuirks {
            thermal_0x1a_payload,
            has_chassis_sensor_0x23: None,
            keyboard_white_only_stub: false,
        },
    }
}

pub fn lookup_board(board_id: &str) -> Option<BoardProfile> {
    let normalized = board_id.trim().to_ascii_uppercase();
    if let Some(curated) = KNOWN_BOARDS
        .iter()
        .find(|b| b.board_id.eq_ignore_ascii_case(&normalized))
    {
        return Some(curated.clone());
    }
    if let Some(&id) = UPSTREAM_VICTUS_S_BOARDS
        .iter()
        .find(|&&id| id.eq_ignore_ascii_case(&normalized))
    {
        return Some(synthesize_upstream_board(
            id,
            "HP Victus-S series (hp-wmi.c)",
            ThermalProfileScheme::VictusS,
            true,
            KeyboardType::Unknown,
            ThermalProfilePayloadFormat::Auto,
        ));
    }
    if let Some(&id) = UPSTREAM_VICTUS_BOARDS
        .iter()
        .find(|&&id| id.eq_ignore_ascii_case(&normalized))
    {
        return Some(synthesize_upstream_board(
            id,
            "HP Victus series (hp-wmi.c)",
            ThermalProfileScheme::Victus,
            false,
            KeyboardType::Unknown,
            ThermalProfilePayloadFormat::TwoByte,
        ));
    }
    if let Some(&id) = UPSTREAM_OMEN_V1_BOARDS
        .iter()
        .find(|&&id| id.eq_ignore_ascii_case(&normalized))
    {
        return Some(synthesize_upstream_board(
            id,
            "HP OMEN v1 series (hp-wmi.c)",
            ThermalProfileScheme::OmenV1,
            true,
            KeyboardType::Unknown,
            ThermalProfilePayloadFormat::Auto,
        ));
    }
    if let Some(&id) = UPSTREAM_OMEN_V0_BOARDS
        .iter()
        .find(|&&id| id.eq_ignore_ascii_case(&normalized))
    {
        return Some(synthesize_upstream_board(
            id,
            "HP OMEN v0 series (hp-wmi.c)",
            ThermalProfileScheme::OmenV0,
            false,
            KeyboardType::Unknown,
            ThermalProfilePayloadFormat::TwoByte,
        ));
    }
    None
}

/// Returns the preferred HP WMI `0x20008 / 0x1A` payload format for a board ID & scheme.
pub fn preferred_0x1a_payload_format(
    board_id: &str,
    scheme: ThermalProfileScheme,
) -> ThermalProfilePayloadFormat {
    if let Some(board) = lookup_board(board_id) {
        if board.quirks.thermal_0x1a_payload != ThermalProfilePayloadFormat::Auto {
            return board.quirks.thermal_0x1a_payload;
        }
    }
    match scheme {
        ThermalProfileScheme::Victus | ThermalProfileScheme::OmenV0 => {
            ThermalProfilePayloadFormat::TwoByte
        }
        ThermalProfileScheme::VictusS | ThermalProfileScheme::OmenV1 => {
            ThermalProfilePayloadFormat::FourByteWithByBios
        }
        ThermalProfileScheme::Unknown => ThermalProfilePayloadFormat::TwoByte,
    }
}

/// Decodes HP WMI `0x20008 / 0x2C` (`FanTypeGet`) packed nibble byte into fan role names.
pub fn decode_fan_type_byte(byte: u8) -> Vec<String> {
    fn nibble_name(n: u8) -> Option<&'static str> {
        match n {
            1 => Some("CPU"),
            2 => Some("GPU"),
            3 => Some("Exhaust"),
            4 => Some("Pump"),
            5 => Some("Intake"),
            _ => None,
        }
    }
    let mut out = Vec::new();
    if let Some(low) = nibble_name(byte & 0x0F) {
        out.push(low.to_string());
    }
    if let Some(high) = nibble_name((byte >> 4) & 0x0F) {
        out.push(high.to_string());
    }
    out
}

/// Extracts `(byte0, thermal_policy_version_byte3)` from `SystemDesignData` (`0x20008 / 0x28`).
pub fn decode_system_design_data(data: &[u8]) -> (Option<u8>, Option<u8>) {
    (data.first().copied(), data.get(3).copied())
}

/// Returns `true` when BIOS WMI writes are authorized either because `board_id` is in the
/// verified/upstream board table or because the user explicitly approved Experimental Mode for this board.
pub fn is_bios_write_allowed(board_id: &str, experimental_approved_board: Option<&str>) -> bool {
    let trimmed = board_id.trim();
    if trimmed.is_empty() {
        return false;
    }
    if lookup_board(trimmed).is_some() {
        return true;
    }
    experimental_approved_board
        .map(|approved| approved.trim().eq_ignore_ascii_case(trimmed))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_8c99_returns_victus_s_profile() {
        let board = lookup_board("8c99").expect("8C99 must exist in board DB");
        assert_eq!(board.board_id, "8C99");
        assert_eq!(board.thermal_scheme, ThermalProfileScheme::VictusS);
        assert_eq!(board.verification_tier, BoardVerificationTier::Verified);
        assert_eq!(
            board.quirks.thermal_0x1a_payload,
            ThermalProfilePayloadFormat::FourByteWithByBios
        );
        assert!(board.expected_has_mux);
        assert!(board.expected_charge_limit);
    }

    #[test]
    fn lookup_8a3e_returns_verified_victus_with_quirks() {
        let board = lookup_board("8a3e").expect("8A3E must exist in board DB");
        assert_eq!(board.board_id, "8A3E");
        assert_eq!(board.thermal_scheme, ThermalProfileScheme::Victus);
        assert_eq!(board.verification_tier, BoardVerificationTier::Verified);
        assert!(!board.expected_has_mux);
        assert_eq!(board.expected_keyboard, KeyboardType::WhiteBacklight);
        assert!(board.quirks.keyboard_white_only_stub);
        assert_eq!(board.quirks.has_chassis_sensor_0x23, Some(false));
        assert_eq!(
            board.quirks.thermal_0x1a_payload,
            ThermalProfilePayloadFormat::TwoByte
        );
    }

    #[test]
    fn upstream_hp_wmi_registries_resolve_expected_schemes() {
        let v = lookup_board("8A26").expect("8A26 Victus");
        assert_eq!(v.thermal_scheme, ThermalProfileScheme::Victus);
        assert_eq!(v.verification_tier, BoardVerificationTier::UpstreamHpWmi);
        assert_eq!(
            preferred_0x1a_payload_format("8A26", v.thermal_scheme),
            ThermalProfilePayloadFormat::TwoByte
        );

        let vs = lookup_board("8C9A").expect("8C9A VictusS");
        assert_eq!(vs.thermal_scheme, ThermalProfileScheme::VictusS);
        assert_eq!(vs.verification_tier, BoardVerificationTier::UpstreamHpWmi);

        let o1 = lookup_board("8BAA").expect("8BAA OmenV1");
        assert_eq!(o1.thermal_scheme, ThermalProfileScheme::OmenV1);
        assert_eq!(o1.verification_tier, BoardVerificationTier::UpstreamHpWmi);

        let o0 = lookup_board("8746").expect("8746 OmenV0");
        assert_eq!(o0.thermal_scheme, ThermalProfileScheme::OmenV0);
        assert_eq!(o0.verification_tier, BoardVerificationTier::UpstreamHpWmi);
    }

    #[test]
    fn decodes_fan_type_and_system_design_data() {
        assert_eq!(decode_fan_type_byte(0x21), vec!["CPU", "GPU"]);
        assert_eq!(decode_fan_type_byte(0x01), vec!["CPU"]);
        assert!(decode_fan_type_byte(0x00).is_empty());
        assert_eq!(
            decode_system_design_data(&[0x96, 0x00, 0x00, 0x00]),
            (Some(0x96), Some(0x00))
        );
        assert_eq!(decode_system_design_data(&[0x96]), (Some(0x96), None));
    }

    #[test]
    fn bios_write_gate_blocks_unapproved_unknown_boards() {
        assert!(is_bios_write_allowed("8C99", None));
        assert!(is_bios_write_allowed("8A3E", None));
        assert!(is_bios_write_allowed("8BAA", None));
        assert!(!is_bios_write_allowed("ZZZZ", None));
        assert!(!is_bios_write_allowed("", Some("")));
        assert!(is_bios_write_allowed("ZZZZ", Some("zzzz")));
        assert!(!is_bios_write_allowed("ZZZZ", Some("YYYY")));
    }
}
