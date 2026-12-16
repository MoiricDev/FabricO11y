use fabric_core::calendar::{CivilDate, days_in_month, format_rfc3339_ns, is_leap_year};
use fabric_core::conventions::{
    ACUMEN_ELASTIC_T0_FASTPATH_RATIO_PPM, ACUMEN_L2_PERSIST_BYTES, ACUMEN_QUEST_KV_RATIO_PPM,
    ACUMEN_SPEC_ACCEPT_LEN, ENERGY_JOULES_PER_TOKEN, ENERGY_JOULES_PER_TOKEN_UJ,
    ENERGY_JOULES_PER_WARRANT, ENERGY_JOULES_PER_WARRANT_UJ, HARDWARE_ACCOMMODATION,
    HARDWARE_COMPONENT, HARDWARE_QUARANTINED_PAGES, HARDWARE_SMID_OR_CORE, HARDWARE_SYMPTOM,
    IMPRINT_LORA_SHA256, MESH_FALLBACK_T2_COUNT, MESH_RTT_US, MESH_TOPLOC_VERDICT, NUMERIC,
    SILICON_PHASE,
};
use std::path::Path;

#[test]
fn wave9_conventions_are_complete_and_numeric_membership_is_exact() {
    let all_keys = [
        (SILICON_PHASE, "silicon.phase", false),
        (ENERGY_JOULES_PER_TOKEN, "energy.joules_per_token", true),
        (ENERGY_JOULES_PER_WARRANT, "energy.joules_per_warrant", true),
        (
            ENERGY_JOULES_PER_TOKEN_UJ,
            "energy.joules_per_token_uj",
            true,
        ),
        (
            ENERGY_JOULES_PER_WARRANT_UJ,
            "energy.joules_per_warrant_uj",
            true,
        ),
        (IMPRINT_LORA_SHA256, "imprint.lora_sha256", false),
        (ACUMEN_L2_PERSIST_BYTES, "acumen.l2_persist_bytes", true),
        (
            ACUMEN_ELASTIC_T0_FASTPATH_RATIO_PPM,
            "acumen.elastic_t0_fastpath_ratio_ppm",
            true,
        ),
        (ACUMEN_SPEC_ACCEPT_LEN, "acumen.spec_accept_len", true),
        (ACUMEN_QUEST_KV_RATIO_PPM, "acumen.quest_kv_ratio_ppm", true),
        (MESH_RTT_US, "mesh.rtt_us", true),
        (MESH_TOPLOC_VERDICT, "mesh.toploc_verdict", false),
        (MESH_FALLBACK_T2_COUNT, "mesh.fallback_t2_count", true),
        (HARDWARE_COMPONENT, "hardware.component", false),
        (HARDWARE_SYMPTOM, "hardware.symptom", false),
        (HARDWARE_SMID_OR_CORE, "hardware.smid_or_core", false),
        (HARDWARE_ACCOMMODATION, "hardware.accommodation", false),
        (
            HARDWARE_QUARANTINED_PAGES,
            "hardware.quarantined_pages",
            true,
        ),
    ];
    for (constant, expected, expect_numeric) in all_keys {
        assert_eq!(constant, expected);
        assert_eq!(
            NUMERIC.contains(&constant),
            expect_numeric,
            "unexpected NUMERIC classification for {constant}"
        );
    }
}

#[test]
fn civil_date_leap_years_boundaries_parsing_and_serde_are_exact() {
    assert!(is_leap_year(1600));
    assert!(!is_leap_year(1900));
    assert!(is_leap_year(2000));
    assert!(is_leap_year(2024));
    assert!(!is_leap_year(2100));
    assert!(is_leap_year(2400));
    assert_eq!(days_in_month(2024, 2), 29);
    assert_eq!(days_in_month(2025, 2), 28);
    assert_eq!(days_in_month(2025, 13), 0);

    // Pre-epoch & midnight boundaries.
    assert_eq!(
        CivilDate::from_timestamp_ms_opt(0),
        CivilDate::from_ymd_opt(1970, 1, 1)
    );
    assert_eq!(
        CivilDate::from_timestamp_ms_opt(-1),
        CivilDate::from_ymd_opt(1969, 12, 31)
    );
    assert_eq!(CivilDate::from_timestamp_ms_opt(i64::MIN), None);
    assert_eq!(CivilDate::from_timestamp_ms_opt(i64::MAX), None);

    // Strict YYYY-MM-DD parser rejects non-canonical dates.
    for bad in [
        "2023-02-29",
        "2024-13-01",
        "2024-00-10",
        "2024-1-01",
        "2024-01-1",
        "2024/01/01",
        "",
    ] {
        assert_eq!(CivilDate::parse_ymd(bad), None, "must reject '{bad}'");
    }

    let d = CivilDate::parse_ymd("2024-02-29").unwrap();
    assert_eq!(d.checked_add_days(1), CivilDate::from_ymd_opt(2024, 3, 1));
    assert_eq!(d.checked_sub_days(1), CivilDate::from_ymd_opt(2024, 2, 28));
    assert_eq!(
        CivilDate::from_ymd_opt(2024, 3, 1)
            .unwrap()
            .signed_days_since(CivilDate::from_ymd_opt(2024, 2, 28).unwrap()),
        2
    );

    let json = serde_json::to_string(&d).unwrap();
    assert_eq!(json, "\"2024-02-29\"");
    let decoded: CivilDate = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, d);

    assert_eq!(
        format_rfc3339_ns(0).as_deref(),
        Some("1970-01-01T00:00:00.000000000Z")
    );
    assert_eq!(
        format_rfc3339_ns(-1).as_deref(),
        Some("1969-12-31T23:59:59.999999999Z")
    );
}

#[test]
fn calendar_module_is_strictly_sans_io_and_chrono_free() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let code: String = std::fs::read_to_string(manifest_dir.join("src/calendar.rs"))
        .unwrap()
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    for forbidden in [
        "std::fs",
        "std::net",
        "std::env",
        "std::time",
        "SystemTime",
        "chrono::",
        "tokio::",
    ] {
        assert!(
            !code.contains(forbidden),
            "fabric-core/src/calendar.rs must remain strictly Sans-I/O (found {forbidden})"
        );
    }
}
