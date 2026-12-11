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

    assert_eq!(value["schema_version"], 1);
    assert!(value["cpu"]["logical_cores"].as_u64().unwrap() >= 1);
    assert!(value["memory"]["total"].as_u64().unwrap() > 0);
    assert!(value["processes"]["total"].as_u64().unwrap() > 0);
    assert!(value["host"]["hostname"].as_str().is_some());
    assert!(value["disks"].is_array());
    assert!(value["networks"].is_array());

    if let Some(disk) = value["disks"].as_array().and_then(|disks| disks.first()) {
        assert!(disk["kind"].is_string());
        assert!(disk["removable"].is_boolean());
        assert!(disk["read_total"].is_number());
        assert!(disk["written_total"].is_number());
    }

    if let Some(network) = value["networks"].as_array().and_then(|nets| nets.first()) {
        assert!(network["mac"].is_string());
        assert!(network["mtu"].is_number());
        assert!(network["addresses"].is_array());
        assert!(network["packets_rx"].is_number());
        assert!(network["errors_tx"].is_number());
    }

    if let Some(process) = value["processes"]["by_cpu"]
        .as_array()
        .and_then(|procs| procs.first())
    {
        assert!(process["disk_read"].is_number());
        assert!(process["disk_written"].is_number());
    }
}

#[test]
fn plain_snapshot_has_no_ansi_escapes() {
    let output = rmonitor()
        .args(["--snapshot"])
        .output()
        .expect("run rmonitor");
    assert!(output.status.success());

    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("rmonitor"));
    assert!(text.contains("CPU"));
    assert!(text.contains("PROCESSES"));
    assert!(!text.contains('\x1b'));
}

#[test]
fn short_snapshot_flag_works() {
    let output = rmonitor().arg("-s").output().expect("run rmonitor");
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("PROCESSES"));
}
