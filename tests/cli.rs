use std::process::Command;

fn rmonitor() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rmonitor"))
}

#[test]
fn json_snapshot_has_core_sections() {
    let output = rmonitor().arg("--json").output().expect("run rmonitor");
    assert!(output.status.success());

    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("stdout is valid JSON");

    assert!(value["cpu"]["logical_cores"].as_u64().unwrap() >= 1);
    assert!(value["memory"]["total"].as_u64().unwrap() > 0);
    assert!(value["processes"]["total"].as_u64().unwrap() > 0);
    assert!(value["host"]["hostname"].as_str().is_some());
    assert!(value["disks"].is_array());
    assert!(value["networks"].is_array());
}

#[test]
fn plain_output_has_no_ansi_escapes() {
    let output = rmonitor().output().expect("run rmonitor");
    assert!(output.status.success());

    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("rmonitor"));
    assert!(text.contains("CPU"));
    assert!(text.contains("PROCESSES"));
    assert!(!text.contains('\x1b'));
}

#[test]
fn json_is_rejected_in_watch_mode() {
    let output = rmonitor()
        .args(["watch", "--json"])
        .output()
        .expect("run rmonitor");

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--json"));
}
