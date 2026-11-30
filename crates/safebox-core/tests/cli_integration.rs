//! End-to-end CLI and mocked lifecycle tests for the Rust safebox-core binary.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_safebox-core"))
}

fn repo_share_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../usr/share/safebox")
        .canonicalize()
        .expect("repo share dir")
}

fn make_executable(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn create_fake_rootfs(rootfs: &Path) {
    fs::create_dir_all(rootfs.join("bin")).unwrap();
    fs::create_dir_all(rootfs.join("usr/bin")).unwrap();
    fs::write(rootfs.join(".safebox-rootfs-complete"), b"").unwrap();
    make_executable(&rootfs.join("bin/bash"), "#!/bin/sh\nexit 0\n");
    make_executable(&rootfs.join("usr/bin/cinnamon"), "#!/bin/sh\nexit 0\n");
}

#[test]
fn cli_help_version_and_invalid_inputs() {
    let bin = bin_path();

    let help = Command::new(&bin).arg("--help").output().unwrap();
    assert_eq!(help.status.code(), Some(0));

    let ver = Command::new(&bin).arg("--version").output().unwrap();
    assert_eq!(ver.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&ver.stdout).contains("safebox-core"));

    let tmp = std::env::temp_dir().join(format!("safebox_cli_invalid_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let home = tmp.join("home");
    let xdg = tmp.join("xdg");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&xdg).unwrap();

    for bad_args in [
        vec!["abc", "2", "1366x768", "1", "1", "1", "1"],
        vec!["4", "0", "1366x768", "1", "1", "1", "1"],
        vec!["4", "2", "invalid_res", "1", "1", "1", "1"],
        vec!["4", "2", "1366x768", "2", "1", "1", "1"],
        vec!["4", "2", "1366x768", "1", "1", "1", "9"],
        vec!["--unknown-flag"],
    ] {
        let out = Command::new(&bin)
            .args(&bad_args)
            .env("HOME", &home)
            .env("XDG_RUNTIME_DIR", &xdg)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(108),
            "expected 108 for {bad_args:?}, got {:?}",
            out.status.code()
        );
    }

    let missing_rootfs = tmp.join("missing_rootfs");
    let out_rootfs = Command::new(&bin)
        .args([
            "--mode",
            "rootfs",
            "--rootfs",
            missing_rootfs.to_str().unwrap(),
            "4",
            "2",
            "1366x768",
            "1",
            "1",
            "1",
            "1",
        ])
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &xdg)
        .output()
        .unwrap();
    assert_eq!(out_rootfs.status.code(), Some(105));
    assert!(
        String::from_utf8_lossy(&out_rootfs.stderr).contains("[HATA]"),
        "missing RootFS failure should be written to stderr"
    );

    let status_out = Command::new(&bin)
        .args([
            "status",
            "--json",
            "--rootfs",
            missing_rootfs.to_str().unwrap(),
        ])
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &xdg)
        .output()
        .unwrap();
    assert_eq!(status_out.status.code(), Some(0));
    let status_json = String::from_utf8_lossy(&status_out.stdout);
    assert!(status_json.contains("\"running\": false"));
    assert!(status_json.contains("\"rootfs_ok\": false"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn mocked_full_lifecycle_seccomp_flock_and_xephyr_close() {
    // Run inside bwrap user+mount namespace with tmpfs /tmp so mock Xephyr sockets
    // never collide with host /tmp/.X11-unix.
    let probe = Command::new("bwrap")
        .args([
            "--unshare-user",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "/bin/true",
        ])
        .output();
    let Ok(probe_out) = probe else {
        eprintln!("SKIPPED: bubblewrap unavailable");
        return;
    };
    if !probe_out.status.success() {
        eprintln!(
            "SKIPPED: Bubblewrap/namespace probe unavailable: {}",
            String::from_utf8_lossy(&probe_out.stderr)
        );
        return;
    }

    let tmp = std::env::temp_dir().join(format!("safebox_rust_e2e_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let home = tmp.join("home");
    let xdg = tmp.join("xdg");
    let rootfs = tmp.join("fake_rootfs");
    let mock_bin = tmp.join("mock_bin");
    let trace_dir = tmp.join("trace");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&xdg).unwrap();
    fs::create_dir_all(&trace_dir).unwrap();
    create_fake_rootfs(&rootfs);

    make_executable(
        &mock_bin.join("Xephyr"),
        &format!(
            "#!/usr/bin/env bash\n\
             echo \"$*\" > \"{}\"\n\
             disp=\"${{1#:}}\"\n\
             touch \"/tmp/.X${{disp}}-lock\" \"/tmp/.X11-unix/X${{disp}}\"\n\
             trap \"exit 0\" TERM INT\n\
             if [ \"${{MOCK_XEPHYR_CRASH:-0}}\" = \"1\" ]; then echo 'mock Xephyr startup failure' >&2; sleep 0.6; exit 23; fi\n\
             if [ \"${{MOCK_XEPHYR_AUTO_CLOSE:-0}}\" = \"1\" ]; then sleep 0.6; exit 0; fi\n\
             while true; do sleep 0.1; done\n",
            trace_dir.join("xephyr_args").display()
        ),
    );
    make_executable(
        &mock_bin.join("xlsclients"),
        "#!/usr/bin/env bash\nexit 0\n",
    );
    make_executable(&mock_bin.join("systemctl"), "#!/usr/bin/env bash\nexit 0\n");
    make_executable(
        &mock_bin.join("systemd-run"),
        &format!(
            "#!/usr/bin/env bash\n\
             echo \"$*\" > \"{}\"\n\
             while [ \"$#\" -gt 0 ] && [ \"$1\" != \"--exec-bwrap\" ] && [[ \"$1\" != *\"safebox-core\" ]]; do shift; done\n\
             exec \"$@\"\n",
            trace_dir.join("systemd_args").display()
        ),
    );
    make_executable(
        &mock_bin.join("bwrap"),
        &format!(
            "#!/usr/bin/env bash\n\
             echo \"$*\" > \"{}\"\n\
             echo \"FD7_BYTES=$(wc -c <&7 2>/dev/null || echo ERR)\" > \"{}\"\n\
             echo '{{\"child-pid\": 99999}}' >&8 2>/dev/null || echo 'FD8=ERR' >> \"{}\"\n\
             if [ \"${{MOCK_BWRAP_FAIL:-0}}\" = \"1\" ]; then echo 'mock bwrap mount failed' >&2; exit 42; fi\n\
             if [ \"${{MOCK_BWRAP_SLEEP:-0}}\" = \"1\" ]; then sleep 3; fi\n\
             exit 0\n",
            trace_dir.join("bwrap_args").display(),
            trace_dir.join("fd_check").display(),
            trace_dir.join("fd_check").display(),
        ),
    );

    let bin = bin_path();
    let share = repo_share_dir();
    let base_cmd = format!(
        "\"{}\" --mode rootfs --rootfs \"{}\" --share-dir \"{}\" 2 2 1280x720 1 0 0 1",
        bin.display(),
        rootfs.display(),
        share.display()
    );

    let run_in_bwrap = |extra_env: &[(&str, &str)], script: &str| {
        let mut cmd = Command::new("bwrap");
        cmd.args([
            "--unshare-user",
            "--unshare-pid",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--dir",
            "/tmp/.X11-unix",
            "--bind",
            tmp.to_str().unwrap(),
            tmp.to_str().unwrap(),
            "--bind",
            bin.parent().unwrap().to_str().unwrap(),
            bin.parent().unwrap().to_str().unwrap(),
            "--setenv",
            "HOME",
            home.to_str().unwrap(),
            "--setenv",
            "XDG_RUNTIME_DIR",
            xdg.to_str().unwrap(),
            "--setenv",
            "PATH",
            &format!("{}:/usr/bin:/bin", mock_bin.display()),
        ]);
        for (k, v) in extra_env {
            cmd.args(["--setenv", k, v]);
        }
        cmd.args(["/bin/bash", "-c", script]);
        cmd.output().unwrap()
    };

    // Missing guest assets fail before Xephyr starts and explain the missing entry.
    let missing_share_cmd = format!(
        "\"{}\" --mode host --share-dir \"{}\" 2 2 1280x720 0 0 0 1",
        bin.display(),
        tmp.join("missing_share").display()
    );
    let missing_share_out = run_in_bwrap(&[], &missing_share_cmd);
    assert_eq!(missing_share_out.status.code(), Some(103));
    let missing_share_stderr = String::from_utf8_lossy(&missing_share_out.stderr);
    assert!(missing_share_stderr.contains("[HATA]"));
    assert!(missing_share_stderr.contains("guest-init"));

    // 1. Happy path with Seccomp=1, NET=0, FD 7/8 transfer, and cleanup verification
    let out1 = run_in_bwrap(&[], &base_cmd);
    assert_eq!(
        out1.status.code(),
        Some(0),
        "happy path failed: stderr={} log={}",
        String::from_utf8_lossy(&out1.stderr),
        fs::read_to_string(home.join(".local/share/safebox/safebox-engine.log"))
            .unwrap_or_default()
    );
    let fd_check = fs::read_to_string(trace_dir.join("fd_check")).unwrap();
    assert!(
        !fd_check.contains("ERR") && !fd_check.contains("FD7_BYTES=0"),
        "fd_check={fd_check}"
    );
    let xephyr_args = fs::read_to_string(trace_dir.join("xephyr_args")).unwrap();
    assert!(xephyr_args.contains("-nolisten tcp"));
    let bwrap_args = fs::read_to_string(trace_dir.join("bwrap_args")).unwrap();
    assert!(bwrap_args.contains("--unshare-cgroup-try"));
    assert!(bwrap_args.contains("--unshare-net"));
    assert!(bwrap_args.contains("--seccomp 7"));
    assert!(bwrap_args.contains("--info-fd 8"));
    assert!(!xdg.join("safebox/safebox-core.pid").exists());
    assert!(!xdg.join("safebox/safebox-seccomp.bpf").exists());

    // 2. Child bwrap stderr is forwarded live to safebox-core stderr.
    let out_bwrap_error = run_in_bwrap(&[("MOCK_BWRAP_FAIL", "1")], &base_cmd);
    assert_eq!(out_bwrap_error.status.code(), Some(107));
    assert!(
        String::from_utf8_lossy(&out_bwrap_error.stderr).contains("mock bwrap mount failed"),
        "child diagnostic missing from stderr: {}",
        String::from_utf8_lossy(&out_bwrap_error.stderr)
    );

    // 3. Xephyr crash -> explicit failure and forwarded diagnostics.
    let out_xephyr_error = run_in_bwrap(
        &[("MOCK_XEPHYR_CRASH", "1"), ("MOCK_BWRAP_SLEEP", "1")],
        &base_cmd,
    );
    assert_eq!(out_xephyr_error.status.code(), Some(102));
    let xephyr_stderr = String::from_utf8_lossy(&out_xephyr_error.stderr);
    assert!(xephyr_stderr.contains("mock Xephyr startup failure"));
    assert!(xephyr_stderr.contains("Xephyr beklenmedik biçimde kapandı"));

    // 4. Xephyr window close -> clean exit 0
    let out2 = run_in_bwrap(
        &[("MOCK_XEPHYR_AUTO_CLOSE", "1"), ("MOCK_BWRAP_SLEEP", "1")],
        &base_cmd,
    );
    assert_eq!(out2.status.code(), Some(0));

    // 5. Concurrent flock collision -> exit 106
    let flock_script = format!(
        "mkdir -p \"{rt}\"; (exec 9>\"{rt}/safebox.lock\"; flock -x 9; sleep 1.5) & LPID=$!; \
         sleep 0.2; {cmd}; RC=$?; wait $LPID 2>/dev/null || true; exit $RC",
        rt = xdg.join("safebox").display(),
        cmd = base_cmd
    );
    let out3 = run_in_bwrap(&[], &flock_script);
    assert_eq!(out3.status.code(), Some(106));

    let _ = fs::remove_dir_all(&tmp);
}
