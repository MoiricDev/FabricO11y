//! `fabric tui` must never present illustrative values as measurements.

use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn tui(data_dir: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_fabric"))
        .arg("--data-dir")
        .arg(data_dir)
        .arg("tui")
        .args(args)
        .output()
        .expect("run fabric tui");
    assert!(output.status.success(), "{args:?}: {output:?}");
    assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn tui_shows_this_host_and_labels_the_demo() {
    let base = std::env::var("TMPDIR").unwrap_or_else(|_| "/data/tmp".into());
    let dir = Path::new(&base).join(format!("fabric-tui-measured-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let host = fabric_collect::host::read_hostname();
    let demo_only = [
        "us-central1",
        "g15-01",
        "spot-02",
        "nvidia-uvm: 1350MHz nominal",
        "tr-9f4a21c8",
        "rel-4821",
        "demo-box",
    ];
    let views: [&[&str]; 10] = [
        &[],
        &["--tier", "0"],
        &["--tier", "1", "--perspective", "reliability"],
        &["--tier", "1", "--perspective", "ai-ml"],
        &["--tier", "1", "--perspective", "infra"],
        &["--tier", "2", "--drilldown", "trace"],
        &["--tier", "2", "--drilldown", "ai-trajectory"],
        &["--tier", "2", "--drilldown", "host-gpu"],
        &["--tier", "2", "--drilldown", "release-diff"],
        &["--format", "json"],
    ];
    for view in views {
        let live = tui(&dir, view);
        for fake in demo_only.into_iter().filter(|&fake| fake != host) {
            assert!(!live.contains(fake), "{view:?} shows demo value {fake}");
        }
        assert!(!live.contains("DEMO DATA"), "{view:?}");
    }
    assert!(tui(&dir, &["--demo"]).contains("DEMO DATA"));
    for tier in ["0", "1", "2"] {
        assert!(tui(&dir, &["--demo", "--tier", tier]).contains("DEMO DATA"));
    }

    let json: Value = serde_json::from_str(&tui(&dir, &["--format", "json"])).unwrap();
    let snapshot = &json["data"]["snapshot"];
    assert_eq!(snapshot["source"], "sampled");
    let memory = snapshot["panels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["panel_id"] == "t0-r4-c1")
        .unwrap();
    assert_eq!(memory["no_data"], false, "{memory}");
    std::fs::remove_dir_all(&dir).unwrap();
}
