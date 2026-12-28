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
    make_executable(&rootfs.join("usr/bin/xfce4-session"), "#!/bin/sh\nexit 0\n");
}

fn ensure_bwrap_available() -> bool {
    let require_bwrap = std::env::var_os("SAFEBOX_REQUIRE_SECCOMP_BWRAP").is_some();
    let bwrap = find_in_host_path("bwrap").unwrap_or_else(|| PathBuf::from("/usr/bin/bwrap"));
    let probe = Command::new(&bwrap)
        .args([
            "--unshare-user",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
        ])
        .arg(&bwrap)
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
    match probe {
        Ok(out) if out.status.success() => true,
        Ok(out) => {
            eprintln!(
                "SKIPPED: nested Bubblewrap/user-namespace probe unavailable: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                !require_bwrap,
                "CI requires nested Bubblewrap user namespaces and seccomp"
            );
            false
        }
        Err(_) => {
            eprintln!("SKIPPED: bubblewrap unavailable");
            assert!(!require_bwrap, "CI requires bubblewrap");
            false
        }
    }
}

fn compile_mock_xephyr(dest: &Path) {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let src = dest.with_extension("rs");
    fs::write(
        &src,
        r#"
use std::env;
use std::fs;
use std::thread;
use std::time::Duration;

extern "C" {
    fn signal(sig: i32, handler: usize) -> usize;
}

fn main() {
    if env::var_os("MOCK_XEPHYR_IGNORE_TERM").is_some_and(|v| v == "1") {
        unsafe { signal(15, 1); } // SIG_IGN for SIGTERM
    }
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "-help" || a == "--help") {
        println!("-resizeable");
        return;
    }
    if let Some(disp) = args.first().and_then(|s| s.strip_prefix(':')) {
        let _ = fs::write(format!("/tmp/.X{disp}-lock"), format!("{}\n", std::process::id()));
        let _ = fs::create_dir_all("/tmp/.X11-unix");
        let _ = fs::write(format!("/tmp/.X11-unix/X{disp}"), b"");
    }
    loop {
        thread::sleep(Duration::from_millis(50));
    }
}
"#,
    )
    .unwrap();
    let out = Command::new("rustc")
        .args([src.to_str().unwrap(), "-o", dest.to_str().unwrap()])
        .output()
        .expect("invoke rustc for mock Xephyr");
    assert!(
        out.status.success(),
        "rustc mock Xephyr failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_file(src);
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_recursive(&src_path, &dst_path);
        } else {
            fs::copy(&src_path, &dst_path).unwrap();
            let perms = fs::metadata(&src_path).unwrap().permissions();
            fs::set_permissions(&dst_path, perms).unwrap();
        }
    }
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
        vec!["status", "--rootfs", "--json"],
        vec!["--rootfs", "--fullscreen"],
        vec!["--share-dir", "--landlock"],
        vec!["--import-file", "--fullscreen"],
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

    // Closed stdout/stderr pipe (EPIPE) must never panic --help, --version, status --json, or stop.
    for epipe_args in [
        &["--help"][..],
        &["--version"][..],
        &["status", "--json"][..],
        &["stop"][..],
    ] {
        let mut child = Command::new(&bin)
            .args(epipe_args)
            .env("HOME", &home)
            .env("XDG_RUNTIME_DIR", &xdg)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        drop(child.stdout.take());
        drop(child.stderr.take());
        let st = child.wait().unwrap();
        assert_eq!(
            st.code(),
            Some(0),
            "closed pipe must exit 0 without panic for {epipe_args:?}, got {st:?}"
        );
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_invalid_flag_prints_error_once_and_exits_108() {
    let bin = bin_path();
    let tmp = std::env::temp_dir().join(format!("safebox_cli_once_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let home = tmp.join("home");
    let xdg = tmp.join("xdg");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&xdg).unwrap();

    let out = Command::new(&bin)
        .arg("--unknown-flag")
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &xdg)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(108));

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stderr.matches("[HATA]").count(),
        1,
        "expected single [HATA] line on stderr, got: {stderr:?}"
    );

    let engine_log =
        fs::read_to_string(home.join(".local/share/safebox/safebox-engine.log")).unwrap();
    assert_eq!(engine_log.matches("[HATA]").count(), 1);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn mocked_full_lifecycle_seccomp_flock_and_xephyr_close() {
    // Run inside bwrap user+mount namespace with tmpfs /tmp so mock Xephyr sockets
    // never collide with host /tmp/.X11-unix.
    if !ensure_bwrap_available() {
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
             if [ \"${{1:-}}\" = \"-help\" ] || [ \"${{1:-}}\" = \"--help\" ]; then echo '-resizeable'; exit 0; fi\n\
             echo \"$*\" > \"{}\"\n\
             disp=\"${{1#:}}\"\n\
             printf '%10d\\n' \"$$\" > \"/tmp/.X${{disp}}-lock\"\n\
             touch \"/tmp/.X11-unix/X${{disp}}\"\n\
             trap \"exit 0\" TERM INT\n\
             if [ \"${{MOCK_XEPHYR_CRASH:-0}}\" = \"1\" ]; then echo 'mock Xephyr startup failure' >&2; sleep 0.6; exit 23; fi\n\
             if [ \"${{MOCK_XEPHYR_FATAL_CODE1:-0}}\" = \"1\" ]; then echo 'Fatal server error: simulated crash' >&2; sleep 0.6; exit 1; fi\n\
             if [ \"${{MOCK_XEPHYR_CLOSE_CODE1:-0}}\" = \"1\" ]; then sleep 0.6; exit 1; fi\n\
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
             while [ \"$#\" -gt 0 ] && [ \"$1\" != \"--exec-bwrap\" ] && [[ \"$1\" != *\"safebox-core\" ]]; do\n\
                 if [ \"$1\" = \"-p\" ]; then\n\
                     shift\n\
                     case \"${{1:-}}\" in [A-Za-z0-9]*=*) ;; *) echo \"systemd-run: invalid property: ${{1:-}}\" >&2; exit 1 ;; esac\n\
                 fi\n\
                 shift\n\
             done\n\
             exec \"$@\"\n",
            trace_dir.join("systemd_args").display()
        ),
    );
    make_executable(
        &mock_bin.join("bwrap"),
        &format!(
            "#!/usr/bin/env bash\n\
             if [ \"${{1:-}}\" = \"--version\" ]; then echo 'bubblewrap 0.12.0'; exit 0; fi\n\
             if [ \"${{1:-}}\" = \"--help\" ]; then printf '%s\\n' '--disable-userns' '--assert-userns-disabled' '--overlay-src SRC' '--overlay R W D' '--tmp-overlay D'; exit 0; fi\n\
             echo \"$*\" > \"{}\"\n\
             echo \"FD7_BYTES=$(wc -c <&7 2>/dev/null || echo ERR)\" > \"{}\"\n\
             echo '{{\"child-pid\": 99999}}' >&8 2>/dev/null || echo 'FD8=ERR' >> \"{}\"\n\
             if [ \"${{MOCK_BWRAP_FAIL:-0}}\" = \"1\" ]; then echo 'bwrap: mock bwrap mount failed' >&2; exit 42; fi\n\
             if [ \"${{MOCK_BWRAP_MISSING_DBUS:-0}}\" = \"1\" ]; then echo '[ERROR] Required D-Bus tool is missing: dbus-daemon.' >&2; exit 127; fi\n\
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
            "SAFEBOX_ALLOW_PATH_OVERRIDE",
            "1",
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
    assert!(xephyr_args.contains("-noreset"));
    assert!(xephyr_args.contains("-tst"));
    assert!(xephyr_args.contains("-resizeable"));
    assert!(
        xephyr_args.contains("-auth "),
        "Xephyr must receive per-session -auth file: {xephyr_args}"
    );
    let systemd_args = fs::read_to_string(trace_dir.join("systemd_args")).unwrap();
    assert!(
        systemd_args.contains("MemorySwapMax=0"),
        "systemd_args={systemd_args}"
    );
    assert!(
        systemd_args.contains("TasksMax=1536"),
        "systemd_args={systemd_args}"
    );
    let bwrap_args = fs::read_to_string(trace_dir.join("bwrap_args")).unwrap();
    // Single-UID path uses --unshare-all (which implies user/ipc/pid/net/uts/cgroup-try)
    // plus explicit --unshare-user and --cap-drop ALL, and must NOT emit --share-net when NET=0.
    assert!(
        bwrap_args.contains("--unshare-all"),
        "single-UID NET=0 must use --unshare-all: {bwrap_args}"
    );
    assert!(
        bwrap_args.contains("--unshare-user"),
        "single-UID must pass --unshare-user: {bwrap_args}"
    );
    assert!(
        bwrap_args.contains("--cap-drop ALL"),
        "single-UID must drop all capabilities: {bwrap_args}"
    );
    assert!(
        !bwrap_args.contains("--share-net"),
        "NET=0 must not share network namespace: {bwrap_args}"
    );
    assert!(
        !bwrap_args.contains("SAFEBOX_MULTI_UID"),
        "normal single-UID run must not mix in multi-UID env: {bwrap_args}"
    );
    assert!(bwrap_args.contains("--seccomp 7"));
    assert!(bwrap_args.contains("--info-fd 8"));
    assert!(
        bwrap_args.contains("--setenv XAUTHORITY /run/user/1000/Xauthority"),
        "bwrap must receive XAUTHORITY: {bwrap_args}"
    );
    assert!(!xdg.join("safebox/safebox-core.pid").exists());
    assert!(!xdg.join("safebox/safebox-seccomp.bpf").exists());
    assert!(!xdg.join("safebox/Xauthority").exists());

    // 1b. Verify NET=1 uses --unshare-all + --share-net (not --unshare-net)
    let net_cmd = format!(
        "\"{}\" --mode rootfs --rootfs \"{}\" --share-dir \"{}\" 2 2 1280x720 0 0 1 1",
        bin.display(),
        rootfs.display(),
        share.display()
    );
    let out_net = run_in_bwrap(&[], &net_cmd);
    assert_eq!(out_net.status.code(), Some(0));
    let bwrap_net_args = fs::read_to_string(trace_dir.join("bwrap_args")).unwrap();
    assert!(
        bwrap_net_args.contains("--unshare-all") && bwrap_net_args.contains("--share-net"),
        "NET=1 must use --unshare-all + --share-net: {bwrap_net_args}"
    );
    assert!(
        !bwrap_net_args.contains("--unshare-net"),
        "NET=1 must not emit --unshare-net: {bwrap_net_args}"
    );

    // 2. Child bwrap stderr is forwarded live to safebox-core stderr with accurate bwrap exit code (not 107).
    let out_bwrap_error = run_in_bwrap(&[("MOCK_BWRAP_FAIL", "1")], &base_cmd);
    assert_eq!(out_bwrap_error.status.code(), Some(42));
    let bwrap_err_stderr = String::from_utf8_lossy(&out_bwrap_error.stderr);
    assert!(
        bwrap_err_stderr.contains("bwrap: mock bwrap mount failed"),
        "child diagnostic missing from stderr: {bwrap_err_stderr}"
    );
    assert!(
        !bwrap_err_stderr.contains("Cgroup/systemd-run"),
        "bwrap failure must not be misreported as Cgroup/systemd-run error: {bwrap_err_stderr}"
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

    // 4. Xephyr window close (exit 0 and exit 1 without fatal error) -> clean exit 0
    let out2 = run_in_bwrap(
        &[("MOCK_XEPHYR_AUTO_CLOSE", "1"), ("MOCK_BWRAP_SLEEP", "1")],
        &base_cmd,
    );
    assert_eq!(out2.status.code(), Some(0));

    let out2_code1 = run_in_bwrap(
        &[("MOCK_XEPHYR_CLOSE_CODE1", "1"), ("MOCK_BWRAP_SLEEP", "1")],
        &base_cmd,
    );
    assert_eq!(out2_code1.status.code(), Some(0));

    // 4b. Xephyr exit 1 WITH fatal error -> exit 102
    let out_fatal_code1 = run_in_bwrap(
        &[("MOCK_XEPHYR_FATAL_CODE1", "1"), ("MOCK_BWRAP_SLEEP", "1")],
        &base_cmd,
    );
    assert_eq!(out_fatal_code1.status.code(), Some(102));

    // 4c. Exit 127 from missing dbus-daemon reports missing tool (102), not Cgroup failure (107)
    let out_127 = run_in_bwrap(&[("MOCK_BWRAP_MISSING_DBUS", "1")], &base_cmd);
    assert_eq!(out_127.status.code(), Some(102));
    let out_127_stderr = String::from_utf8_lossy(&out_127.stderr);
    assert!(
        out_127_stderr.contains("dbus-daemon"),
        "expected missing tool name in stderr: {out_127_stderr}"
    );
    assert!(
        !out_127_stderr.contains("Cgroup/systemd-run"),
        "should not emit misleading Cgroup policy error on 127: {out_127_stderr}"
    );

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

#[test]
fn real_host_ro_seccomp_import_and_concurrent_session_isolation() {
    // Real kernel Bubblewrap + Host Read-Only + Seccomp BPF + --import-file integration test.
    if !ensure_bwrap_available() {
        return;
    }
    let tmp = std::env::temp_dir().join(format!("safebox_real_host_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let home = tmp.join("home");
    let xdg = tmp.join("xdg");
    let mock_bin = tmp.join("mock_bin");
    let share_dir = tmp.join("share");
    fs::create_dir_all(home.join("SafeBox-Paylasim")).unwrap();
    fs::create_dir_all(&xdg).unwrap();
    fs::write(home.join("host_secret.txt"), b"DO_NOT_LEAK").unwrap();
    fs::write(
        home.join("SafeBox-Paylasim/shared_secret.txt"),
        b"SHARE_OFF_MUST_HIDE",
    )
    .unwrap();

    let import_name = "odd 'name\" $(id) & üğşçö.txt";
    let import_src = tmp.join(import_name);
    let second_import = tmp.join("second_import.txt");
    fs::write(&import_src, b"IMPORTED_SAFEBOX_PAYLOAD").unwrap();
    fs::write(&second_import, b"SECOND_SHOULD_NOT_OVERWRITE").unwrap();

    copy_dir_recursive(&repo_share_dir(), &share_dir);
    make_executable(
        &share_dir.join("guest-init"),
        &format!(
            r#"#!/usr/bin/env python3
import ctypes, errno, os, platform, socket, subprocess, time

# 1. Host home, /root, and /etc/shadow must be absent/inaccessible
assert os.listdir("/home") == ["safebox"], os.listdir("/home")
assert not os.path.exists({host_secret:?}), "host HOME leaked into guest"
assert not os.path.exists("/root") or os.listdir("/root") == []
for secret in ("/etc/shadow", "/etc/gshadow", "/etc/sudoers", "/etc/ssh"):
    assert not os.path.exists(secret), f"sensitive file exposed: {{secret}}"
assert not os.path.exists("/home/safebox/Paylasim/shared_secret.txt")
assert os.environ.get("SAFEBOX_SHARE") == "0"

# 2. Read-only system enforcement (/usr)
try:
    with open("/usr/bin/safebox-ro-write-test", "w") as f:
        f.write("bad")
    raise AssertionError("/usr must be read-only")
except OSError:
    pass

# 3. Imported file readability, special-character filename, and read-only enforcement
imp_path = os.path.join("/home/safebox/Imported", "odd 'name\" $(id) & üğşçö.txt")
assert open(imp_path, "rb").read() == b"IMPORTED_SAFEBOX_PAYLOAD"
try:
    with open(imp_path, "ab") as f:
        f.write(b"mutated")
    raise AssertionError("imported file must be mounted read-only")
except OSError as err:
    assert err.errno in (errno.EROFS, errno.EACCES, errno.EPERM), err

# 4. Network and audio isolation when disabled
assert not os.path.exists("/etc/resolv.conf")
assert "PULSE_SERVER" not in os.environ
assert "PIPEWIRE_REMOTE" not in os.environ
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
try:
    sock.connect(("198.51.100.1", 53))
    raise AssertionError("external UDP connect should fail under --unshare-net")
except OSError as err:
    assert err.errno in (errno.ENETUNREACH, errno.EACCES, errno.EPERM), err
finally:
    sock.close()

# 5. Kernel Seccomp BPF enforcement (NoNewPrivs=1, Seccomp=2, unshare/mount denied, fork ok)
st = dict(line.split(":", 1) for line in open("/proc/self/status") if ":" in line)
assert st["NoNewPrivs"].strip() == "1"
assert st["Seccomp"].strip() == "2"
libc = ctypes.CDLL(None, use_errno=True)
unshare_nr = {{"x86_64": 272, "aarch64": 97}}[platform.machine().lower()]
mount_nr = {{"x86_64": 165, "aarch64": 40}}[platform.machine().lower()]
for nr in (unshare_nr, mount_nr):
    ctypes.set_errno(0)
    rc = libc.syscall(nr, 0, 0, 0, 0, 0, 0)
    assert rc == -1 and ctypes.get_errno() == errno.EPERM, (nr, rc, ctypes.get_errno())

subprocess.run(["/bin/true"], check=True)
time.sleep(1.5)
print("REAL_HOST_RO_SECCOMP_IMPORT_OK", flush=True)
"#,
            host_secret = home.join("host_secret.txt").to_string_lossy()
        ),
    );

    compile_mock_xephyr(&mock_bin.join("Xephyr"));
    make_executable(
        &mock_bin.join("xlsclients"),
        "#!/usr/bin/env bash\nexit 0\n",
    );
    make_executable(&mock_bin.join("systemctl"), "#!/usr/bin/env bash\nexit 0\n");
    make_executable(
        &mock_bin.join("systemd-run"),
        "#!/usr/bin/env bash\n\
         while [ \"$#\" -gt 0 ] && [ \"$1\" != \"--exec-bwrap\" ] && [[ \"$1\" != *\"safebox-core\" ]]; do shift; done\n\
         exec \"$@\"\n",
    );

    let bin = bin_path();
    let script = format!(
        "\"{bin}\" --mode host --share-dir \"{share}\" --import-file \"$IMP1\" 2 1 1280x720 0 0 0 1 &\n\
         FIRST_PID=$!\n\
         for _ in $(seq 1 40); do\n\
           [ -f \"{rt}/safebox-state.json\" ] && [ -f \"{rt}/imported-files/item-0\" ] && break\n\
           sleep 0.1\n\
         done\n\
         \"{bin}\" --mode host --share-dir \"{share}\" --import-file \"$IMP2\" 2 1 1280x720 0 0 0 1 || SECOND_RC=$?\n\
         SECOND_RC=${{SECOND_RC:-0}}\n\
         STAGED_CHECK=$(cat \"{rt}/imported-files/item-0\")\n\
         wait $FIRST_PID\n\
         FIRST_RC=$?\n\
         echo \"SECOND_RC=$SECOND_RC FIRST_RC=$FIRST_RC STAGED=$STAGED_CHECK\"\n\
         test \"$SECOND_RC\" -eq 106\n\
         test \"$FIRST_RC\" -eq 0\n\
         test \"$STAGED_CHECK\" = \"IMPORTED_SAFEBOX_PAYLOAD\"\n",
        bin = bin.display(),
        share = share_dir.display(),
        rt = xdg.join("safebox").display(),
    );

    let out = Command::new("bwrap")
        .args([
            "--die-with-parent",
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
            "IMP1",
            import_src.to_str().unwrap(),
            "--setenv",
            "IMP2",
            second_import.to_str().unwrap(),
            "--setenv",
            "SAFEBOX_ALLOW_PATH_OVERRIDE",
            "1",
            "--setenv",
            "PATH",
            &format!("{}:/usr/bin:/bin", mock_bin.display()),
            "/bin/bash",
            "-ec",
            &script,
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let log = fs::read_to_string(home.join(".local/share/safebox/safebox-engine.log"))
        .unwrap_or_default();
    assert!(
        out.status.success(),
        "real host RO test failed ({:?}): stdout={stdout}\nstderr={stderr}\nlog={log}",
        out.status.code()
    );
    assert!(log.contains("REAL_HOST_RO_SECCOMP_IMPORT_OK"), "log={log}");
    assert!(!xdg.join("safebox/safebox-imported-file").exists());
    assert!(!xdg.join("safebox/.safebox-imported-file.tmp").exists());
    assert!(!xdg.join("safebox/imported-files").exists());
    assert!(!xdg.join("safebox/safebox-state.json").exists());
    assert!(!xdg.join("safebox/safebox-heartbeat").exists());
    assert!(!xdg.join("safebox/safebox-desktop-heartbeat").exists());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn emergency_kill_switch_end_to_end_matrix() {
    if !ensure_bwrap_available() {
        return;
    }
    let tmp = std::env::temp_dir().join(format!("safebox_kill_matrix_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let home = tmp.join("home");
    let xdg = tmp.join("xdg");
    let mock_bin = tmp.join("mock_bin");
    let share_dir = repo_share_dir();
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&xdg).unwrap();
    fs::create_dir_all(tmp.join("rootfs/bin")).unwrap();

    compile_mock_xephyr(&mock_bin.join("Xephyr"));
    make_executable(
        &mock_bin.join("xlsclients"),
        "#!/usr/bin/env bash\nexit 0\n",
    );
    make_executable(&mock_bin.join("systemctl"), "#!/usr/bin/env bash\nexit 0\n");
    make_executable(
        &mock_bin.join("systemd-run"),
        "#!/usr/bin/env bash\n\
         while [ \"$#\" -gt 0 ] && [ \"$1\" != \"--exec-bwrap\" ] && [[ \"$1\" != *\"safebox-core\" ]]; do shift; done\n\
         exec \"$@\"\n",
    );
    // Real executable `bwrap` stub? Keep real `/usr/bin/bwrap` OR a custom compiled/copied sleep?
    // Real `/usr/bin/bwrap` runs `/bin/sh` sleeping inside a real user+pid namespace so `/proc/<pid>/exe` is real `bwrap`!
    let custom_share = tmp.join("share");
    copy_dir_recursive(&share_dir, &custom_share);
    make_executable(
        &custom_share.join("guest-init"),
        "#!/bin/sh\n\
         if [ \"${MOCK_IGNORE_TERM:-0}\" = \"1\" ]; then trap '' TERM; fi\n\
         while true; do sleep 0.1; done\n",
    );

    let bin = bin_path();
    let rt = xdg.join("safebox");
    let script = format!(
        r#"
set -euo pipefail
BIN="{bin}"
SHARE="{share}"
RT="{rt}"

wait_ready() {{
  for _ in $(seq 1 100); do
    if [ -f "$RT/safebox-state.json" ] && [ -f "$RT/safebox-bwrap.json" ] && grep -q child-pid "$RT/safebox-bwrap.json"; then
      return 0
    fi
    sleep 0.1
  done
  echo "Timed out waiting for session state" >&2
  return 1
}}

assert_dead() {{
  local pid="$1"
  [ -n "$pid" ] || return 0
  # Allow PID 1 (outer bwrap subreaper) a brief window to reap a killed/zombie child.
  for _ in $(seq 1 40); do
    if [ ! -d "/proc/$pid" ]; then
      return 0
    fi
    if grep -q '^State:[[:space:]]*Z' "/proc/$pid/status" 2>/dev/null; then
      sleep 0.05
      continue
    fi
    sleep 0.05
  done
  if [ ! -d "/proc/$pid" ] || grep -q '^State:[[:space:]]*Z' "/proc/$pid/status" 2>/dev/null; then
    return 0
  fi
  echo "Process $pid is still alive: $(grep '^State:' "/proc/$pid/status" 2>/dev/null || true)" >&2
  return 1
}}

assert_cleaned() {{
  test ! -f "$RT/safebox-core.pid"
  test ! -f "$RT/safebox-state.json"
  test ! -f "$RT/safebox-bwrap.json"
  test ! -f "$RT/safebox-heartbeat"
  test ! -f "$RT/safebox-desktop-heartbeat"
}}

# 1. Stop with no active session
"$BIN" stop

# 2. Normal stop
"$BIN" --mode host --share-dir "$SHARE" 2 1 1280x720 0 0 0 1 >/dev/null 2>&1 &
EPID=$!
wait_ready
"$BIN" stop
wait "$EPID" || true
assert_cleaned

# 3. Unresponsive stop (SIGTERM ignored -> SIGKILL escalation)
MOCK_XEPHYR_IGNORE_TERM=1 MOCK_IGNORE_TERM=1 "$BIN" --mode host --share-dir "$SHARE" 2 1 1280x720 0 0 0 1 >/dev/null 2>&1 &
EPID=$!
wait_ready
XPID=$(sed -n 's/.*"xephyr_pid": \([0-9]*\).*/\1/p' "$RT/safebox-state.json")
"$BIN" stop
wait "$EPID" || true
assert_dead "$XPID"
assert_cleaned

# 4. Xephyr-dead / engine-alive (pause engine with SIGSTOP, kill Xephyr, stop kills engine)
"$BIN" --mode host --share-dir "$SHARE" 2 1 1280x720 0 0 0 1 >/dev/null 2>&1 &
EPID=$!
wait_ready
XPID=$(sed -n 's/.*"xephyr_pid": \([0-9]*\).*/\1/p' "$RT/safebox-state.json")
kill -STOP "$EPID"
kill -KILL "$XPID"
"$BIN" stop
wait "$EPID" || true
assert_cleaned

# 5. bwrap-dead / engine-alive (pause engine with SIGSTOP, kill bwrap, stop cleans engine + Xephyr)
"$BIN" --mode host --share-dir "$SHARE" 2 1 1280x720 0 0 0 1 >/dev/null 2>&1 &
EPID=$!
wait_ready
BPID=$(sed -n 's/.*"child-pid":[[:space:]]*\([0-9]*\).*/\1/p' "$RT/safebox-bwrap.json")
XPID=$(sed -n 's/.*"xephyr_pid": \([0-9]*\).*/\1/p' "$RT/safebox-state.json")
kill -STOP "$EPID"
kill -KILL "$BPID"
"$BIN" stop
wait "$EPID" || true
assert_dead "$XPID"
assert_cleaned

# 6. engine-dead / orphan-children (SIGKILL engine, verify stop kills orphan Xephyr & bwrap)
"$BIN" --mode host --share-dir "$SHARE" 2 1 1280x720 0 0 0 1 >/dev/null 2>&1 &
EPID=$!
wait_ready
XPID=$(sed -n 's/.*"xephyr_pid": \([0-9]*\).*/\1/p' "$RT/safebox-state.json")
BPID=$(sed -n 's/.*"child-pid":[[:space:]]*\([0-9]*\).*/\1/p' "$RT/safebox-bwrap.json")
kill -KILL "$EPID"
wait "$EPID" || true
"$BIN" stop
assert_dead "$XPID"
assert_dead "$BPID"
assert_cleaned

# 7. Concurrent duplicate stop calls
"$BIN" --mode host --share-dir "$SHARE" 2 1 1280x720 0 0 0 1 >/dev/null 2>&1 &
EPID=$!
wait_ready
"$BIN" stop &
SP1=$!
"$BIN" stop &
SP2=$!
wait "$SP1"
wait "$SP2"
wait "$EPID" || true
assert_cleaned

# 8. Clean restart after emergency stop (verify lock released and new session runs)
"$BIN" --mode host --share-dir "$SHARE" 2 1 1280x720 0 0 0 1 >/dev/null 2>&1 &
EPID=$!
wait_ready
"$BIN" stop
wait "$EPID" || true
assert_cleaned
echo "KILL_SWITCH_MATRIX_OK"
"#,
        bin = bin.display(),
        share = custom_share.display(),
        rt = rt.display(),
    );

    let out = Command::new("bwrap")
        .args([
            "--die-with-parent",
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
            "SAFEBOX_ALLOW_PATH_OVERRIDE",
            "1",
            "--setenv",
            "PATH",
            &format!("{}:/usr/bin:/bin", mock_bin.display()),
            "/bin/bash",
            "-ec",
            &script,
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("KILL_SWITCH_MATRIX_OK"),
        "kill switch matrix failed ({:?}): stdout={stdout}\nstderr={stderr}",
        out.status.code()
    );

    let _ = fs::remove_dir_all(&tmp);
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ScopeGuard;

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        let _ = Command::new("systemctl")
            .args(["--user", "stop", "safebox-app.scope"])
            .output();
        let _ = Command::new("systemctl")
            .args(["--user", "reset-failed", "safebox-app.scope"])
            .output();
    }
}

fn find_in_host_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if fs::metadata(&candidate)
            .is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
        {
            return Some(candidate);
        }
    }
    None
}

fn can_write_dir(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    let probe = path.join(format!(".safebox_write_probe_{}", std::process::id()));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn probe_host_xephyr_direct() -> Result<(), String> {
    if find_in_host_path("Xephyr").is_none() {
        return Err("Xephyr binary not found in PATH".into());
    }
    if std::env::var_os("DISPLAY").is_none_or(|v| v.is_empty()) {
        return Err("DISPLAY is unset".into());
    }
    let x11_dir = Path::new("/tmp/.X11-unix");
    if !can_write_dir(x11_dir) {
        return Err("/tmp/.X11-unix is read-only on host (e.g. WSLg)".into());
    }
    Ok(())
}

fn probe_outer_x11_socket() -> Option<(String, PathBuf)> {
    let display = std::env::var("DISPLAY").ok()?;
    let disp_num = display.strip_prefix(':')?.split('.').next()?;
    if disp_num.is_empty() || !disp_num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let sock = PathBuf::from(format!("/tmp/.X11-unix/X{disp_num}"));
    if sock.exists() {
        Some((format!(":{disp_num}"), sock))
    } else {
        None
    }
}

fn probe_systemd_user_scope() -> Result<(), String> {
    if find_in_host_path("systemd-run").is_none() || find_in_host_path("systemctl").is_none() {
        return Err("systemd-run or systemctl missing".into());
    }
    let unit = format!("safebox-probe-it-{}.scope", std::process::id());
    let out = Command::new("systemd-run")
        .args([
            "--user",
            "--scope",
            &format!("--unit={unit}"),
            "-p",
            "MemoryMax=64M",
            "/bin/true",
        ])
        .output();
    let _ = Command::new("systemctl")
        .args(["--user", "stop", &unit])
        .output();
    let _ = Command::new("systemctl")
        .args(["--user", "reset-failed", &unit])
        .output();
    match out {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(format!(
            "systemd-run --user --scope exited {:?}: {}",
            o.status.code(),
            String::from_utf8_lossy(&o.stderr).trim()
        )),
        Err(e) => Err(format!("systemd-run failed to spawn: {e}")),
    }
}

fn copy_elf_with_ldd_deps(rootfs: &Path, host_bin: &Path, guest_rel: &str) {
    let dest = rootfs.join(guest_rel.trim_start_matches('/'));
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::copy(host_bin, &dest).unwrap();
    fs::set_permissions(&dest, fs::Permissions::from_mode(0o755)).unwrap();

    let ldd = Command::new("ldd").arg(host_bin).output().unwrap();
    let stdout = String::from_utf8_lossy(&ldd.stdout);
    for token in stdout.split_whitespace() {
        if token.starts_with('/') && Path::new(token).exists() {
            let lib_dst = rootfs.join(token.trim_start_matches('/'));
            if !lib_dst.exists() {
                if let Some(parent) = lib_dst.parent() {
                    fs::create_dir_all(parent).unwrap();
                }
                fs::copy(token, &lib_dst).unwrap();
                fs::set_permissions(&lib_dst, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
    }
}

fn create_executable_minimal_rootfs(rootfs: &Path) {
    for dir in [
        "bin",
        "usr/bin",
        "usr/share/dbus-1/session.d",
        "usr/share/dbus-1/services",
        "etc/dbus-1/session.d",
        "tmp",
        "var",
        "run",
        "proc",
        "sys",
        "dev",
        "home",
    ] {
        fs::create_dir_all(rootfs.join(dir)).unwrap();
    }
    fs::write(rootfs.join(".safebox-rootfs-complete"), b"").unwrap();
    for stub in [
        "etc/passwd",
        "etc/group",
        "etc/shadow",
        "etc/nsswitch.conf",
        "etc/hostname",
        "etc/hosts",
        "etc/machine-id",
        "etc/os-release",
    ] {
        fs::write(rootfs.join(stub), b"").unwrap();
    }
    fs::write(rootfs.join("etc/resolv.conf"), b"nameserver 9.9.9.9\n").unwrap();
    let host_session_conf = Path::new("/usr/share/dbus-1/session.conf");
    if host_session_conf.is_file() {
        fs::copy(
            host_session_conf,
            rootfs.join("usr/share/dbus-1/session.conf"),
        )
        .unwrap();
    }
    make_executable(&rootfs.join("usr/bin/xfce4-session"), "#!/bin/sh\nexit 0\n");

    let bash_src = find_in_host_path("bash").expect("bash present");
    copy_elf_with_ldd_deps(rootfs, &bash_src, "/bin/bash");
    let _ = fs::remove_file(rootfs.join("bin/sh"));
    std::os::unix::fs::symlink("/bin/bash", rootfs.join("bin/sh")).unwrap();

    for tool in [
        "env",
        "mkdir",
        "cp",
        "chmod",
        "cat",
        "sed",
        "head",
        "ln",
        "mktemp",
        "rm",
        "sleep",
        "dbus-daemon",
        "dbus-run-session",
    ] {
        if let Some(src) = find_in_host_path(tool) {
            let target_rel = if matches!(tool, "env" | "dbus-daemon" | "dbus-run-session") {
                format!("/usr/bin/{tool}")
            } else {
                format!("/bin/{tool}")
            };
            copy_elf_with_ldd_deps(rootfs, &src, &target_rel);
        }
    }
}

fn compile_guest_isolation_probe(dest: &Path) {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let src = dest.with_extension("rs");
    fs::write(
        &src,
        r#"
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::UdpSocket;
use std::os::unix::fs::FileTypeExt;
use std::path::Path;
use std::process::Command;

extern "C" {
    fn syscall(num: i64, ...) -> i64;
    fn __errno_location() -> *mut i32;
}

fn errno_val() -> i32 {
    unsafe { *__errno_location() }
}

fn main() {
    let mut cfg = std::collections::BTreeMap::new();
    if let Ok(raw) = fs::read_to_string("/tmp/guest-apps/probe.env") {
        for line in raw.lines() {
            if let Some((k, v)) = line.split_once('=') {
                cfg.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }
    let check_mode = cfg.get("PROBE_MODE").cloned().unwrap_or_else(|| "host".into());
    let expect_net = cfg.get("PROBE_NET").is_some_and(|v| v == "1");
    let expect_share = cfg.get("PROBE_SHARE").is_some_and(|v| v == "1");
    let expect_audio = cfg.get("PROBE_AUDIO").cloned().unwrap_or_default();
    let expect_seccomp = cfg.get("PROBE_SECCOMP").is_none_or(|v| v != "0");

    // 1. /home & /root exclusion
    let home_entries: Vec<String> = fs::read_dir("/home")
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(home_entries, vec!["safebox".to_string()], "home={home_entries:?}");
    if Path::new("/root").exists() {
        let root_entries: Vec<_> = fs::read_dir("/root").unwrap().collect();
        assert!(root_entries.is_empty(), "/root must be empty");
    }

    // 2. Host X11 :0 & GPU nodes absent
    assert!(!Path::new("/tmp/.X11-unix/X0").exists(), "host :0 leaked");
    assert!(!Path::new("/dev/dri").exists(), "/dev/dri leaked");
    for entry in fs::read_dir("/dev").unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.starts_with("nvidia"), "nvidia dev leaked: {name}");
    }

    // 3. Read-only system tree
    let ro_target = if check_mode == "host" {
        "/usr/bin/safebox-ro-probe"
    } else {
        "/usr/bin/safebox-rootfs-ro-probe"
    };
    let ro_err = OpenOptions::new().write(true).create_new(true).open(ro_target).unwrap_err();
    assert_eq!(ro_err.raw_os_error(), Some(30), "expected EROFS, got {ro_err:?}");

    // 4. Network isolation check
    if !expect_net {
        if check_mode == "host" {
            assert!(!Path::new("/etc/resolv.conf").exists(), "Host NET=0 leaked resolv.conf");
        } else {
            let resolv = fs::read("/etc/resolv.conf").unwrap_or_default();
            assert!(resolv.is_empty(), "RootFS NET=0 resolv.conf must be masked: {resolv:?}");
        }
        let net_dev = fs::read_to_string("/proc/net/dev").unwrap();
        let ifaces: Vec<&str> = net_dev
            .lines()
            .skip(2)
            .filter_map(|l| l.split(':').next().map(str::trim))
            .filter(|n| !n.is_empty())
            .collect();
        assert_eq!(ifaces, vec!["lo"], "NET=0 should only have loopback, got {ifaces:?}");
        let sock = UdpSocket::bind("0.0.0.0:0").unwrap();
        let err = sock.connect("198.51.100.1:53").unwrap_err();
        assert!(
            matches!(err.raw_os_error(), Some(101 | 13 | 1)),
            "expected ENETUNREACH/EACCES/EPERM, got {err:?}"
        );
    } else if check_mode == "rootfs" {
        let _ = fs::metadata("/etc/resolv.conf");
    }

    // 5. Audio socket isolation
    match expect_audio.as_str() {
        "pulse" => {
            assert_eq!(
                env::var("PULSE_SERVER").ok().as_deref(),
                Some("unix:/run/user/1000/pulse/native")
            );
            assert!(fs::metadata("/run/user/1000/pulse/native").unwrap().file_type().is_socket());
        }
        "pipewire" => {
            assert_eq!(
                env::var("PIPEWIRE_REMOTE").ok().as_deref(),
                Some("/run/user/1000/pipewire-0")
            );
            assert!(fs::metadata("/run/user/1000/pipewire-0").unwrap().file_type().is_socket());
        }
        _ => {
            assert!(env::var_os("PULSE_SERVER").is_none());
            assert!(env::var_os("PIPEWIRE_REMOTE").is_none());
        }
    }

    // 6. Share enforcement
    if expect_share {
        assert_eq!(env::var("SAFEBOX_SHARE").ok().as_deref(), Some("1"));
        assert_eq!(fs::read_to_string("/home/safebox/Paylasim/host_note.txt").unwrap(), "HOST_SHARED");
        let mut f = fs::File::create("/home/safebox/Paylasim/guest_wrote.txt").unwrap();
        f.write_all(b"GUEST_OK").unwrap();
    } else {
        assert_eq!(env::var("SAFEBOX_SHARE").ok().as_deref(), Some("0"));
        assert!(!Path::new("/home/safebox/Paylasim/host_note.txt").exists());
    }

    // 7. NoNewPrivs & Seccomp cBPF enforcement (clone3 -> ENOSYS, unshare/clone-ns/mount/bpf/ptrace -> EPERM)
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let nnp = status
        .lines()
        .find_map(|l| l.strip_prefix("NoNewPrivs:"))
        .map(str::trim)
        .unwrap();
    let seccomp_val = status
        .lines()
        .find_map(|l| l.strip_prefix("Seccomp:"))
        .map(str::trim)
        .unwrap();
    assert_eq!(nnp, "1");
    if expect_seccomp {
        assert_eq!(seccomp_val, "2");
        #[cfg(target_arch = "x86_64")]
        let (clone3_nr, clone_nr, unshare_nr, mount_nr, bpf_nr, ptrace_nr) =
            (435_i64, 56_i64, 272_i64, 165_i64, 321_i64, 101_i64);
        #[cfg(target_arch = "aarch64")]
        let (clone3_nr, clone_nr, unshare_nr, mount_nr, bpf_nr, ptrace_nr) =
            (435_i64, 220_i64, 97_i64, 40_i64, 280_i64, 117_i64);

        let rc_clone3 = unsafe { syscall(clone3_nr, 0_usize, 0_usize) };
        assert_eq!((rc_clone3, errno_val()), (-1, 38), "clone3 must return ENOSYS");

        for (name, nr) in [
            ("unshare", unshare_nr),
            ("mount", mount_nr),
            ("bpf", bpf_nr),
            ("ptrace", ptrace_nr),
        ] {
            let rc = unsafe { syscall(nr, 0_usize, 0_usize, 0_usize, 0_usize, 0_usize) };
            assert_eq!((name, rc, errno_val()), (name, -1, 1), "{name} must return EPERM");
        }
        let rc_clone_ns = unsafe { syscall(clone_nr, 0x1000_0000_usize, 0_usize, 0_usize, 0_usize, 0_usize) };
        assert_eq!((rc_clone_ns, errno_val()), (-1, 1), "clone(CLONE_NEWUSER) must return EPERM");
    } else {
        assert_eq!(seccomp_val, "0");
    }

    assert!(Command::new("/bin/sh").args(["-c", "exit 0"]).status().unwrap().success());
    println!("GUEST_ISOLATION_PROBE_OK");
}
"#,
    )
    .unwrap();
    let out = Command::new("rustc")
        .args([src.to_str().unwrap(), "-o", dest.to_str().unwrap()])
        .output()
        .expect("compile guest probe");
    assert!(
        out.status.success(),
        "rustc guest probe failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_file(src);
}

#[test]
fn real_desktop_session_openbox_dbus_and_exit_propagation() {
    if !ensure_bwrap_available() {
        return;
    }

    // Transparent host Xephyr probe (never fake a live host display pass when /tmp/.X11-unix is RO)
    match probe_host_xephyr_direct() {
        Ok(()) => {
            eprintln!("Host direct Xephyr probe: /tmp/.X11-unix writable and DISPLAY present")
        }
        Err(reason) => eprintln!("SKIPPED (host-direct unmocked Xephyr): {reason}"),
    }

    let tmp = std::env::temp_dir().join(format!("safebox_it_desktop_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let _guard = TempDirGuard(tmp.clone());

    let home = tmp.join("home");
    let xdg = tmp.join("xdg");
    let mock_bin = tmp.join("mock_bin");
    let rootfs = tmp.join("rootfs");
    let share_dir = tmp.join("share");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&xdg).unwrap();
    copy_dir_recursive(&repo_share_dir(), &share_dir);

    let bin = bin_path();

    // Part A: Headless real bwrap + unmodified guest-init + real dbus-daemon + real dbus-run-session
    // verifying clean exit (0) and non-zero exit propagation (42 -> safebox-core 107)
    if find_in_host_path("dbus-daemon").is_some() && find_in_host_path("dbus-run-session").is_some()
    {
        create_executable_minimal_rootfs(&rootfs);
        compile_mock_xephyr(&mock_bin.join("Xephyr"));
        make_executable(
            &mock_bin.join("xlsclients"),
            "#!/usr/bin/env bash\nexit 0\n",
        );
        make_executable(&mock_bin.join("systemctl"), "#!/usr/bin/env bash\nexit 0\n");
        make_executable(
            &mock_bin.join("systemd-run"),
            "#!/usr/bin/env bash\n\
             while [ \"$#\" -gt 0 ] && [ \"$1\" != \"--exec-bwrap\" ] && [[ \"$1\" != *\"safebox-core\" ]]; do shift; done\n\
             exec \"$@\"\n",
        );

        let openbox_stub = rootfs.join("usr/bin/openbox-session");
        make_executable(
            &openbox_stub,
            "#!/bin/sh\n\
             [ -n \"$DBUS_SESSION_BUS_ADDRESS\" ] || exit 11\n\
             [ \"$XDG_CURRENT_DESKTOP\" = \"Openbox\" ] || exit 12\n\
             [ -f \"$HOME/.config/openbox/menu.xml\" ] || exit 13\n\
             [ ! -e \"$HOME/Desktop/share.desktop\" ] || exit 14\n\
             echo \"GUEST_OPENBOX_SESSION_OK\"\n\
             exit 0\n",
        );

        let run_in_tmp_ns = |cmd_line: &str| {
            Command::new("bwrap")
                .args([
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
                    "SAFEBOX_ALLOW_PATH_OVERRIDE",
                    "1",
                    "--setenv",
                    "PATH",
                    &format!("{}:/usr/bin:/bin", mock_bin.display()),
                    "/bin/bash",
                    "-c",
                    cmd_line,
                ])
                .output()
                .unwrap()
        };

        let ok_cmd = format!(
            "\"{}\" --mode rootfs --desktop openbox --rootfs \"{}\" --share-dir \"{}\" 2 1 1280x720 0 0 0 1",
            bin.display(),
            rootfs.display(),
            share_dir.display()
        );
        let ok_out = run_in_tmp_ns(&ok_cmd);
        let log_ok = fs::read_to_string(home.join(".local/share/safebox/safebox-engine.log"))
            .unwrap_or_default();
        assert_eq!(
            ok_out.status.code(),
            Some(0),
            "guest-init + dbus-run-session clean exit failed: stderr={} log={log_ok}",
            String::from_utf8_lossy(&ok_out.stderr)
        );
        assert!(
            log_ok.contains("GUEST_OPENBOX_SESSION_OK"),
            "missing guest output in log={log_ok}\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&ok_out.stdout),
            String::from_utf8_lossy(&ok_out.stderr)
        );

        // Non-zero exit code propagation from openbox-session -> guest-init -> bwrap -> safebox-core (107)
        make_executable(
            &openbox_stub,
            "#!/bin/sh\necho \"GUEST_FORCED_EXIT_42\"\nexit 42\n",
        );
        let fail_out = run_in_tmp_ns(&ok_cmd);
        assert_eq!(fail_out.status.code(), Some(107));
        let log_fail = fs::read_to_string(home.join(".local/share/safebox/safebox-engine.log"))
            .unwrap_or_default();
        assert!(
            log_fail.contains("exit code 42") || log_fail.contains("Hata Kodu: 42"),
            "expected exit code 42 propagation in log={log_fail}"
        );

        // Plain `openbox` path avoids openbox-session/autostart and configures #1e1e2e background
        let xsetroot_stub = rootfs.join("usr/bin/xsetroot");
        make_executable(&xsetroot_stub, "#!/bin/sh\nexit 0\n");
        let plain_openbox_stub = rootfs.join("usr/bin/openbox");
        make_executable(
            &plain_openbox_stub,
            "#!/bin/sh\n\
             [ \"$1\" = \"--sm-disable\" ] || exit 21\n\
             [ \"$2\" = \"--startup\" ] || exit 22\n\
             [ -x \"$3\" ] || exit 23\n\
             case \"$(cat \"$3\")\" in\n\
               *'xsetroot -solid \"#1e1e2e\"'*) ;;\n\
               *) exit 24 ;;\n\
             esac\n\
             echo \"GUEST_PLAIN_OPENBOX_OK\"\n\
             exit 0\n",
        );
        let plain_out = run_in_tmp_ns(&ok_cmd);
        let log_plain = fs::read_to_string(home.join(".local/share/safebox/safebox-engine.log"))
            .unwrap_or_default();
        assert_eq!(
            plain_out.status.code(),
            Some(0),
            "plain openbox path failed: stderr={} log={log_plain}",
            String::from_utf8_lossy(&plain_out.stderr)
        );
        assert!(log_plain.contains("GUEST_PLAIN_OPENBOX_OK"), "{log_plain}");
    } else {
        eprintln!("SKIPPED: dbus-daemon/dbus-run-session missing for guest-init dbus test");
    }

    // Part B: Real unmocked Xephyr + openbox-session inside isolated bwrap tmpfs when outer DISPLAY exists
    if let (Some((outer_disp, outer_sock)), Some(_), Some(_), Some(_)) = (
        probe_outer_x11_socket(),
        find_in_host_path("Xephyr"),
        find_in_host_path("openbox-session"),
        find_in_host_path("openbox"),
    ) {
        let real_mock_bin = tmp.join("real_xephyr_wrappers");
        make_executable(
            &real_mock_bin.join("systemctl"),
            "#!/usr/bin/env bash\nexit 0\n",
        );
        make_executable(
            &real_mock_bin.join("systemd-run"),
            "#!/usr/bin/env bash\n\
             while [ \"$#\" -gt 0 ] && [ \"$1\" != \"--exec-bwrap\" ] && [[ \"$1\" != *\"safebox-core\" ]]; do shift; done\n\
             exec \"$@\"\n",
        );

        let rt = xdg.join("safebox");
        let script = format!(
            r#"
set -euo pipefail
chmod 1777 /tmp/.X11-unix
"{bin}" --mode host --desktop openbox --share-dir "{share}" 2 1 800x600 0 0 0 1 >/tmp/core.out 2>/tmp/core.err &
CPID=$!
for _ in $(seq 1 80); do
  if [ -f "{rt}/safebox-state.json" ] && [ -f "{rt}/safebox-bwrap.json" ] && [ -f "{rt}/safebox-desktop-heartbeat" ]; then
    STATUS_JSON=$("{bin}" status --json)
    if echo "$STATUS_JSON" | grep -q '"health_state": "healthy"'; then
      break
    fi
  fi
  sleep 0.1
done
STATUS_JSON=$("{bin}" status --json)
echo "$STATUS_JSON"
echo "$STATUS_JSON" | grep -q '"running": true'
echo "$STATUS_JSON" | grep -q '"xephyr_alive": true'
echo "$STATUS_JSON" | grep -q '"bwrap_alive": true'
echo "$STATUS_JSON" | grep -q '"desktop_responsive": true'
echo "$STATUS_JSON" | grep -q '"health_state": "healthy"'
NESTED_DISP=$(sed -n 's/.*"display": "\(:[0-9]*\)".*/\1/p' "{rt}/safebox-state.json")
for _ in $(seq 1 40); do
  DISPLAY="$NESTED_DISP" openbox --exit >/dev/null 2>&1 || true
  if ! kill -0 "$CPID" 2>/dev/null; then
    break
  fi
  sleep 0.2
done
wait "$CPID"
RC=$?
test "$RC" -eq 0
echo "REAL_XEPHYR_OPENBOX_LIFECYCLE_OK"
"#,
            bin = bin.display(),
            share = repo_share_dir().display(),
            rt = rt.display(),
        );

        let out = Command::new("bwrap")
            .args([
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
                "--ro-bind",
                outer_sock.to_str().unwrap(),
                outer_sock.to_str().unwrap(),
                "--bind",
                tmp.to_str().unwrap(),
                tmp.to_str().unwrap(),
                "--bind",
                bin.parent().unwrap().to_str().unwrap(),
                bin.parent().unwrap().to_str().unwrap(),
                "--setenv",
                "DISPLAY",
                &outer_disp,
                "--setenv",
                "HOME",
                home.to_str().unwrap(),
                "--setenv",
                "XDG_RUNTIME_DIR",
                xdg.to_str().unwrap(),
                "--setenv",
                "SAFEBOX_ALLOW_PATH_OVERRIDE",
                "1",
                "--setenv",
                "PATH",
                &format!("{}:/usr/bin:/bin", real_mock_bin.display()),
                "/bin/bash",
                "-ec",
                &script,
            ])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout.contains("REAL_XEPHYR_OPENBOX_LIFECYCLE_OK"),
            "real Xephyr + openbox lifecycle failed ({:?}): stdout={stdout}\nstderr={stderr}",
            out.status.code()
        );
        assert!(!rt.join("safebox-core.pid").exists());
        assert!(!rt.join("safebox-state.json").exists());
    } else {
        eprintln!("SKIPPED: outer X11 display/openbox unavailable for live nested Xephyr run");
    }
}

#[test]
fn real_isolation_seccomp_rootfs_net_audio_share_matrix() {
    if !ensure_bwrap_available() {
        return;
    }

    let tmp = std::env::temp_dir().join(format!("safebox_it_iso_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let _guard = TempDirGuard(tmp.clone());

    let home = tmp.join("home");
    let xdg = tmp.join("xdg");
    let mock_bin = tmp.join("mock_bin");
    let share_dir = tmp.join("share");
    let rootfs = tmp.join("rootfs");
    fs::create_dir_all(home.join("SafeBox-Paylasim")).unwrap();
    fs::create_dir_all(&xdg).unwrap();
    fs::write(home.join("SafeBox-Paylasim/host_note.txt"), b"HOST_SHARED").unwrap();

    compile_mock_xephyr(&mock_bin.join("Xephyr"));
    make_executable(
        &mock_bin.join("xlsclients"),
        "#!/usr/bin/env bash\nexit 0\n",
    );
    make_executable(&mock_bin.join("systemctl"), "#!/usr/bin/env bash\nexit 0\n");
    make_executable(
        &mock_bin.join("systemd-run"),
        "#!/usr/bin/env bash\n\
         while [ \"$#\" -gt 0 ] && [ \"$1\" != \"--exec-bwrap\" ] && [[ \"$1\" != *\"safebox-core\" ]]; do shift; done\n\
         exec \"$@\"\n",
    );

    create_executable_minimal_rootfs(&rootfs);
    let probe_bin = tmp.join("guest_probe");
    compile_guest_isolation_probe(&probe_bin);

    // Put compiled probe inside both custom share_dir/guest-init (for Host RO) and RootFS /usr/bin/guest-probe
    copy_dir_recursive(&repo_share_dir(), &share_dir);
    copy_elf_with_ldd_deps(&rootfs, &probe_bin, "/usr/bin/guest-probe");
    fs::copy(&probe_bin, share_dir.join("guest-init")).unwrap();
    fs::set_permissions(
        share_dir.join("guest-init"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();

    let bin = bin_path();

    let run_case = |extra_env: &[(&str, &str)], args: &[&str]| {
        let probe_cfg: String = extra_env
            .iter()
            .map(|(k, v)| format!("{k}={v}\n"))
            .collect();
        fs::write(share_dir.join("guest-apps/probe.env"), probe_cfg).unwrap();
        let joined_args = args
            .iter()
            .map(|a| format!("'{a}'"))
            .collect::<Vec<_>>()
            .join(" ");
        let script = format!("\"{}\" {joined_args}", bin.display());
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
            "SAFEBOX_ALLOW_PATH_OVERRIDE",
            "1",
            "--setenv",
            "PATH",
            &format!("{}:/usr/bin:/bin", mock_bin.display()),
            "/bin/bash",
            "-c",
            &script,
        ]);
        cmd.output().unwrap()
    };

    // 1. Host RO with SHARE=1 requested (must be forced to 0), AUDIO=0, NET=0, SECCOMP=1
    let host_out = run_case(
        &[
            ("PROBE_MODE", "host"),
            ("PROBE_NET", "0"),
            ("PROBE_SHARE", "0"),
            ("PROBE_AUDIO", ""),
            ("PROBE_SECCOMP", "1"),
        ],
        &[
            "--mode",
            "host",
            "--share-dir",
            share_dir.to_str().unwrap(),
            "2",
            "1",
            "1280x720",
            "1",
            "0",
            "0",
            "1",
        ],
    );
    let host_log = fs::read_to_string(home.join(".local/share/safebox/safebox-engine.log"))
        .unwrap_or_default();
    assert_eq!(
        host_out.status.code(),
        Some(0),
        "Host RO isolation probe failed: stderr={} log={host_log}",
        String::from_utf8_lossy(&host_out.stderr)
    );
    assert!(
        host_log.contains("GUEST_ISOLATION_PROBE_OK"),
        "host_log={host_log}"
    );

    // 2. RootFS Strict (SHARE=0, AUDIO=0, NET=0, SECCOMP=1) -> /etc/resolv.conf masked /dev/null
    fs::copy(&probe_bin, share_dir.join("guest-init")).unwrap();
    let rootfs_strict = run_case(
        &[
            ("PROBE_MODE", "rootfs"),
            ("PROBE_NET", "0"),
            ("PROBE_SHARE", "0"),
            ("PROBE_AUDIO", ""),
            ("PROBE_SECCOMP", "1"),
        ],
        &[
            "--mode",
            "rootfs",
            "--rootfs",
            rootfs.to_str().unwrap(),
            "--share-dir",
            share_dir.to_str().unwrap(),
            "2",
            "1",
            "1280x720",
            "0",
            "0",
            "0",
            "1",
        ],
    );
    let strict_log = fs::read_to_string(home.join(".local/share/safebox/safebox-engine.log"))
        .unwrap_or_default();
    assert_eq!(
        rootfs_strict.status.code(),
        Some(0),
        "RootFS Strict failed: stderr={} log={strict_log}",
        String::from_utf8_lossy(&rootfs_strict.stderr)
    );
    assert!(strict_log.contains("GUEST_ISOLATION_PROBE_OK"));

    // 3. RootFS Dev + PulseAudio socket (SHARE=1, AUDIO=1, NET=1, SECCOMP=1)
    let pulse_dir = xdg.join("pulse");
    fs::create_dir_all(&pulse_dir).unwrap();
    let pulse_sock = pulse_dir.join("native");
    let _pulse_listener = std::os::unix::net::UnixListener::bind(&pulse_sock).unwrap();
    let rootfs_dev = run_case(
        &[
            ("PROBE_MODE", "rootfs"),
            ("PROBE_NET", "1"),
            ("PROBE_SHARE", "1"),
            ("PROBE_AUDIO", "pulse"),
            ("PROBE_SECCOMP", "1"),
        ],
        &[
            "--mode",
            "rootfs",
            "--rootfs",
            rootfs.to_str().unwrap(),
            "--share-dir",
            share_dir.to_str().unwrap(),
            "2",
            "1",
            "1280x720",
            "1",
            "1",
            "1",
            "1",
        ],
    );
    let dev_log = fs::read_to_string(home.join(".local/share/safebox/safebox-engine.log"))
        .unwrap_or_default();
    assert_eq!(
        rootfs_dev.status.code(),
        Some(0),
        "RootFS Dev failed: stderr={} log={dev_log}",
        String::from_utf8_lossy(&rootfs_dev.stderr)
    );
    assert!(dev_log.contains("GUEST_ISOLATION_PROBE_OK"));
    assert_eq!(
        fs::read_to_string(home.join("SafeBox-Paylasim/guest_wrote.txt")).unwrap(),
        "GUEST_OK"
    );
    drop(_pulse_listener);
    let _ = fs::remove_dir_all(&pulse_dir);

    // 4. PipeWire socket fallback + SECCOMP=0 verification
    let pipewire_sock = xdg.join("pipewire-0");
    let _pw_listener = std::os::unix::net::UnixListener::bind(&pipewire_sock).unwrap();
    let rootfs_pw = run_case(
        &[
            ("PROBE_MODE", "rootfs"),
            ("PROBE_NET", "0"),
            ("PROBE_SHARE", "0"),
            ("PROBE_AUDIO", "pipewire"),
            ("PROBE_SECCOMP", "0"),
        ],
        &[
            "--mode",
            "rootfs",
            "--rootfs",
            rootfs.to_str().unwrap(),
            "--share-dir",
            share_dir.to_str().unwrap(),
            "2",
            "1",
            "1280x720",
            "0",
            "1",
            "0",
            "0",
        ],
    );
    let pw_log = fs::read_to_string(home.join(".local/share/safebox/safebox-engine.log"))
        .unwrap_or_default();
    assert_eq!(
        rootfs_pw.status.code(),
        Some(0),
        "PipeWire/Seccomp-off failed: stderr={} log={pw_log}",
        String::from_utf8_lossy(&rootfs_pw.stderr)
    );
    assert!(pw_log.contains("GUEST_ISOLATION_PROBE_OK"));
}

#[test]
fn real_systemd_cgroup_limits_and_status_telemetry_integration() {
    if !ensure_bwrap_available() {
        return;
    }

    let tmp = std::env::temp_dir().join(format!("safebox_it_cgroup_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let _guard = TempDirGuard(tmp.clone());

    let home = tmp.join("home");
    let xdg = tmp.join("xdg");
    let rt = xdg.join("safebox");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&rt).unwrap();
    fs::set_permissions(&rt, fs::Permissions::from_mode(0o700)).unwrap();

    let bin = bin_path();

    // Verify status --json cgroup_error fallback when bwrap runs without safebox-app.scope
    let mut non_scope_child = Command::new("bwrap")
        .args([
            "--unshare-user",
            "--unshare-pid",
            "--unshare-uts",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--hostname",
            "safebox-sandbox",
            "/bin/sleep",
            "5",
        ])
        .spawn()
        .unwrap();
    let ns_pid = non_scope_child.id();
    fs::write(
        rt.join("safebox-bwrap.json"),
        format!("{{\"child-pid\": {ns_pid}}}\n"),
    )
    .unwrap();
    fs::set_permissions(
        rt.join("safebox-bwrap.json"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    fs::write(
        rt.join("safebox-state.json"),
        "{\"mode\": \"host\", \"desktop\": \"Openbox\", \"ram_gb\": 2, \"cpu_cores\": 1}\n",
    )
    .unwrap();
    fs::set_permissions(
        rt.join("safebox-state.json"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();

    let fallback_status = Command::new(&bin)
        .args(["status", "--json"])
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &xdg)
        .output()
        .unwrap();
    let _ = non_scope_child.kill();
    let _ = non_scope_child.wait();
    assert_eq!(fallback_status.status.code(), Some(0));
    let fallback_json = String::from_utf8_lossy(&fallback_status.stdout);
    assert!(
        fallback_json.contains("\"running\": true"),
        "json={fallback_json}"
    );
    assert!(
        fallback_json.contains("\"cgroup_ok\": false"),
        "json={fallback_json}"
    );
    let _ = fs::remove_file(rt.join("safebox-bwrap.json"));
    let _ = fs::remove_file(rt.join("safebox-state.json"));

    if let Err(reason) = probe_systemd_user_scope() {
        eprintln!("SKIPPED (live systemd-run --user --scope): {reason}");
        return;
    }

    let _scope_guard = ScopeGuard;
    let _ = Command::new("systemctl")
        .args(["--user", "stop", "safebox-app.scope"])
        .output();
    let _ = Command::new("systemctl")
        .args(["--user", "reset-failed", "safebox-app.scope"])
        .output();

    // Generate genuine safebox-seccomp.bpf and mock /proc/meminfo & /sys/.../online via safebox-core,
    // or verify real systemd-run --user --scope + taskset + --exec-bwrap + bwrap + status --json.
    let probe_bin = tmp.join("cgroup_guest_probe");
    compile_guest_isolation_probe(&probe_bin);
    let bwrap_json = rt.join("safebox-bwrap.json");
    let state_json = rt.join("safebox-state.json");
    let heartbeat = rt.join("safebox-heartbeat");
    let meminfo = tmp.join("mock_meminfo");
    let cpu_online = tmp.join("mock_online");
    fs::write(
        &meminfo,
        "MemTotal:       1048576 kB\nMemFree:        800000 kB\n",
    )
    .unwrap();
    fs::write(&cpu_online, "0-0\n").unwrap();

    // Stage a real seccomp BPF using safebox-core itself or obtain it by running a quick mock helper?
    // Even simpler: run safebox-core with mock Xephyr? Wait: host /tmp/.X11-unix may be RO.
    // Instead use `taskset -c 0 systemd-run --user --scope --unit=safebox-app.scope` with `--exec-bwrap`!
    // To verify live seccomp + cgroup together, check `/proc/self/status` inside `bwrap` without requiring seccomp file generation,
    // OR check live `systemd-run` MemoryMax=1G, CPUQuota=100%, taskset -c 0, mock meminfo/online, and status --json live cgroup v2!
    let mut scoped_child = Command::new("taskset")
        .args([
            "-c",
            "0",
            "systemd-run",
            "--user",
            "--scope",
            "--unit=safebox-app.scope",
            "-p",
            "MemoryMax=1G",
            "-p",
            "CPUQuota=100%",
        ])
        .arg(&bin)
        .args(["--exec-bwrap", bwrap_json.to_str().unwrap(), "--", "bwrap"])
        .args([
            "--unshare-user",
            "--unshare-pid",
            "--unshare-uts",
            "--unshare-net",
            "--unshare-cgroup-try",
            "--hostname",
            "safebox-sandbox",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--ro-bind",
            meminfo.to_str().unwrap(),
            "/proc/meminfo",
            "--tmpfs",
            "/sys",
            "--ro-bind",
            cpu_online.to_str().unwrap(),
            "/sys/devices/system/cpu/online",
            "--info-fd",
            "8",
            "/bin/bash",
            "-c",
            "grep -q 'MemTotal:       1048576 kB' /proc/meminfo && \
             grep -q '^0-0$' /sys/devices/system/cpu/online && \
             grep -q 'Cpus_allowed_list:[[:space:]]*0$' /proc/self/status && \
             sleep 2.5",
        ])
        .spawn()
        .unwrap();

    fs::write(
        &state_json,
        "{\"mode\": \"host\", \"desktop\": \"Openbox\", \"ram_gb\": 1, \"cpu_cores\": 1}\n",
    )
    .unwrap();
    fs::set_permissions(&state_json, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&heartbeat, b"alive\n").unwrap();
    fs::set_permissions(&heartbeat, fs::Permissions::from_mode(0o600)).unwrap();

    let mut observed_live_cgroup = false;
    for _ in 0..40 {
        if fs::read_to_string(&bwrap_json)
            .unwrap_or_default()
            .contains("child-pid")
        {
            let st_out = Command::new(&bin)
                .args(["status", "--json"])
                .env("HOME", &home)
                .env("XDG_RUNTIME_DIR", &xdg)
                .output()
                .unwrap();
            assert_eq!(st_out.status.code(), Some(0));
            let s = String::from_utf8_lossy(&st_out.stdout);
            if s.contains("\"cgroup_ok\": true") && s.contains("\"cgroup_error\": null") {
                assert!(s.contains("\"cpus_allowed\": \"0\""), "status={s}");
                assert!(s.contains("\"no_new_privs\": \"1\""), "status={s}");
                assert!(!s.contains("\"memory_usage_bytes\": null"), "status={s}");
                assert!(!s.contains("\"cpu_usage_usec\": null"), "status={s}");
                observed_live_cgroup = true;
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    // Verify MemoryMax (1073741824) and CPUQuota (100000 100000) in actual cgroup v2 directory if readable
    if let Ok(raw_bwrap) = fs::read_to_string(&bwrap_json) {
        if let Some(pid_line) = raw_bwrap.split("\"child-pid\":").nth(1) {
            let pid_str: String = pid_line
                .trim()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(cg) = fs::read_to_string(format!("/proc/{pid_str}/cgroup")) {
                if let Some(rel) = cg.lines().find_map(|l| l.strip_prefix("0::")) {
                    let cg_dir = Path::new("/sys/fs/cgroup").join(rel.trim_start_matches('/'));
                    if let Ok(mem_max) = fs::read_to_string(cg_dir.join("memory.max")) {
                        assert_eq!(mem_max.trim(), "1073741824");
                    }
                    if let Ok(cpu_max) = fs::read_to_string(cg_dir.join("cpu.max")) {
                        assert_eq!(cpu_max.trim(), "100000 100000");
                    }
                }
            }
        }
    }

    let child_rc = scoped_child.wait().unwrap();
    assert!(child_rc.success(), "scoped bwrap exited with {child_rc:?}");
    assert!(
        observed_live_cgroup,
        "did not observe live cgroup_ok=true in status --json"
    );
}

#[test]
fn security_hardening_log_runtime_artifacts_and_import_cli() {
    use std::os::unix::fs::symlink;

    let tmp = std::env::temp_dir().join(format!("safebox_it_sec_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let _guard = TempDirGuard(tmp.clone());

    let home = tmp.join("home");
    let xdg = tmp.join("xdg");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&xdg).unwrap();
    fs::set_permissions(&xdg, fs::Permissions::from_mode(0o755)).unwrap();

    let bin = bin_path();

    // 1. Symlinked log_dir fails closed without touching target
    let victim_dir = tmp.join("victim_dir");
    fs::create_dir_all(&victim_dir).unwrap();
    fs::create_dir_all(home.join(".local/share")).unwrap();
    symlink(&victim_dir, home.join(".local/share/safebox")).unwrap();
    let sym_logdir_out = Command::new(&bin)
        .args(["--mode", "host", "2", "1", "1280x720", "0", "0", "0", "1"])
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &xdg)
        .output()
        .unwrap();
    assert_eq!(sym_logdir_out.status.code(), Some(1));
    assert!(fs::read_dir(&victim_dir).unwrap().next().is_none());
    fs::remove_file(home.join(".local/share/safebox")).unwrap();

    // 2. Symlinked safebox-engine.log fails closed without overwriting victim
    let log_dir = home.join(".local/share/safebox");
    fs::create_dir_all(&log_dir).unwrap();
    fs::set_permissions(&log_dir, fs::Permissions::from_mode(0o755)).unwrap();
    let victim_log = tmp.join("victim.log");
    fs::write(&victim_log, b"DO_NOT_OVERWRITE").unwrap();
    symlink(&victim_log, log_dir.join("safebox-engine.log")).unwrap();
    let sym_log_out = Command::new(&bin)
        .args(["--mode", "host", "2", "1", "1280x720", "0", "0", "0", "1"])
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &xdg)
        .output()
        .unwrap();
    assert_eq!(sym_log_out.status.code(), Some(1));
    assert_eq!(fs::read(&victim_log).unwrap(), b"DO_NOT_OVERWRITE");
    fs::remove_file(log_dir.join("safebox-engine.log")).unwrap();

    // 3. Real run tightens log_dir 0700, engine.log 0600, runtime_dir 0700 and leaves XDG parent 0755 untouched
    let ok_prep = Command::new(&bin)
        .args([
            "--mode",
            "host",
            "--share-dir",
            tmp.join("missing_share").to_str().unwrap(),
            "2",
            "1",
            "1280x720",
            "0",
            "0",
            "0",
            "1",
        ])
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &xdg)
        .output()
        .unwrap();
    assert_eq!(ok_prep.status.code(), Some(103));
    assert_eq!(
        fs::symlink_metadata(&xdg).unwrap().permissions().mode() & 0o7777,
        0o755
    );
    assert_eq!(
        fs::symlink_metadata(&log_dir).unwrap().permissions().mode() & 0o7777,
        0o700
    );
    assert_eq!(
        fs::symlink_metadata(log_dir.join("safebox-engine.log"))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o600
    );
    let rt = xdg.join("safebox");
    assert_eq!(
        fs::symlink_metadata(&rt).unwrap().permissions().mode() & 0o7777,
        0o700
    );

    // 4. Symlinked runtime artifacts fail closed across run, status, stop, and --exec-bwrap
    let victim_art = tmp.join("victim_artifact");
    fs::write(&victim_art, b"KEEP_ME").unwrap();
    for artifact in [
        "safebox.lock",
        "safebox-core.pid",
        "safebox-state.json",
        "safebox-bwrap.json",
        "safebox-seccomp.bpf",
        "safebox-heartbeat",
        "safebox-desktop-heartbeat",
    ] {
        let p = rt.join(artifact);
        let _ = fs::remove_file(&p);
        symlink(&victim_art, &p).unwrap();

        match artifact {
            "safebox.lock" => {
                let r = Command::new(&bin)
                    .args(["--mode", "host", "2", "1", "1280x720", "0", "0", "0", "1"])
                    .env("HOME", &home)
                    .env("XDG_RUNTIME_DIR", &xdg)
                    .output()
                    .unwrap();
                assert_eq!(r.status.code(), Some(1), "symlinked lock must fail");
            }
            "safebox-core.pid" | "safebox-state.json" | "safebox-bwrap.json" => {
                let s = Command::new(&bin)
                    .arg("stop")
                    .env("HOME", &home)
                    .env("XDG_RUNTIME_DIR", &xdg)
                    .output()
                    .unwrap();
                assert_eq!(
                    s.status.code(),
                    Some(1),
                    "stop on symlinked {artifact} must fail"
                );
                if artifact != "safebox-core.pid" {
                    let st = Command::new(&bin)
                        .args(["status", "--json"])
                        .env("HOME", &home)
                        .env("XDG_RUNTIME_DIR", &xdg)
                        .output()
                        .unwrap();
                    assert_eq!(
                        st.status.code(),
                        Some(1),
                        "status on symlinked {artifact} must fail"
                    );
                }
            }
            "safebox-seccomp.bpf" => {
                let b = Command::new(&bin)
                    .args([
                        "--exec-bwrap",
                        rt.join("probe-bwrap.json").to_str().unwrap(),
                        "--seccomp-bpf",
                        p.to_str().unwrap(),
                        "--",
                        "/bin/true",
                    ])
                    .output()
                    .unwrap();
                assert_eq!(
                    b.status.code(),
                    Some(1),
                    "exec-bwrap on symlinked bpf must fail"
                );
            }
            "safebox-heartbeat" | "safebox-desktop-heartbeat" => {
                fs::write(rt.join("safebox-state.json"), "{}").unwrap();
                let st = Command::new(&bin)
                    .args(["status", "--json"])
                    .env("HOME", &home)
                    .env("XDG_RUNTIME_DIR", &xdg)
                    .output()
                    .unwrap();
                assert_eq!(st.status.code(), Some(0));
                let js = String::from_utf8_lossy(&st.stdout);
                if artifact == "safebox-heartbeat" {
                    assert!(js.contains("\"watchdog_age_secs\": null"), "js={js}");
                } else {
                    assert!(js.contains("\"desktop_age_secs\": null"), "js={js}");
                }
                let _ = fs::remove_file(rt.join("safebox-state.json"));
            }
            _ => {}
        }
        assert_eq!(fs::read(&victim_art).unwrap(), b"KEEP_ME");
        let _ = fs::remove_file(&p);
    }

    // 5. --import-file CLI rejects symlink-to-regular-file, FIFO, and oversized >256 MiB
    let real_src = tmp.join("real.txt");
    fs::write(&real_src, b"payload").unwrap();
    let sym_src = tmp.join("link_to_real.txt");
    symlink(&real_src, &sym_src).unwrap();
    let sym_imp = Command::new(&bin)
        .args(["--mode", "host", "--import-file", sym_src.to_str().unwrap()])
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &xdg)
        .output()
        .unwrap();
    assert_eq!(sym_imp.status.code(), Some(1));
    assert!(!rt.join("safebox-imported-file").exists());

    let fifo_src = tmp.join("pipe.fifo");
    assert!(Command::new("mkfifo")
        .arg(&fifo_src)
        .status()
        .unwrap()
        .success());
    let fifo_imp = Command::new(&bin)
        .args([
            "--mode",
            "host",
            "--import-file",
            fifo_src.to_str().unwrap(),
        ])
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &xdg)
        .output()
        .unwrap();
    assert_eq!(fifo_imp.status.code(), Some(1));
    assert!(!rt.join("safebox-imported-file").exists());
}

#[test]
fn watchdog_stale_desktop_and_engine_without_autokill_and_recovery() {
    if !ensure_bwrap_available() {
        return;
    }

    let tmp = std::env::temp_dir().join(format!("safebox_it_wd_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let _guard = TempDirGuard(tmp.clone());

    let home = tmp.join("home");
    let xdg = tmp.join("xdg");
    let mock_bin = tmp.join("mock_bin");
    let share_dir = tmp.join("share");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&xdg).unwrap();
    copy_dir_recursive(&repo_share_dir(), &share_dir);

    let freeze_flag = tmp.join("freeze_desktop");
    compile_mock_xephyr(&mock_bin.join("Xephyr"));
    make_executable(
        &mock_bin.join("xlsclients"),
        &format!(
            "#!/usr/bin/env bash\nif [ -f \"{}\" ]; then exit 1; fi\nexit 0\n",
            freeze_flag.display()
        ),
    );
    make_executable(&mock_bin.join("systemctl"), "#!/usr/bin/env bash\nexit 0\n");
    make_executable(
        &mock_bin.join("systemd-run"),
        "#!/usr/bin/env bash\n\
         while [ \"$#\" -gt 0 ] && [ \"$1\" != \"--exec-bwrap\" ] && [[ \"$1\" != *\"safebox-core\" ]]; do shift; done\n\
         exec \"$@\"\n",
    );
    make_executable(
        &share_dir.join("guest-init"),
        "#!/bin/sh\nwhile true; do sleep 0.1; done\n",
    );

    let bin = bin_path();
    let rt = xdg.join("safebox");
    let script = format!(
        r#"
set -euo pipefail
BIN="{bin}"
SHARE="{share}"
RT="{rt}"
FREEZE="{freeze}"

"$BIN" --mode host --share-dir "$SHARE" 2 1 1280x720 0 0 0 1 >/tmp/wd.out 2>/tmp/wd.err &
EPID=$!
for _ in $(seq 1 60); do
  if [ -f "$RT/safebox-state.json" ] && [ -f "$RT/safebox-bwrap.json" ] && [ -f "$RT/safebox-desktop-heartbeat" ]; then
    break
  fi
  sleep 0.1
done
HEALTHY=$("$BIN" status --json)
echo "$HEALTHY" | grep -q '"health_state": "healthy"'
echo "$HEALTHY" | grep -q '"desktop_responsive": true'

# Simulate frozen desktop (xlsclients returns 1, heartbeat ages >= 20s) -> must NOT auto-kill!
touch "$FREEZE"
touch -d "25 seconds ago" "$RT/safebox-desktop-heartbeat"
sleep 2.2
STALE_DESK=$("$BIN" status --json)
echo "$STALE_DESK" | grep -q '"running": true'
echo "$STALE_DESK" | grep -q '"health_state": "desktop_unresponsive"'
echo "$STALE_DESK" | grep -q '"desktop_responsive": false'
kill -0 "$EPID"

# Simulate stalled engine (SIGSTOP engine + heartbeat >= 15s) -> must NOT auto-kill!
kill -STOP "$EPID"
touch -d "20 seconds ago" "$RT/safebox-heartbeat"
STALE_ENG=$("$BIN" status --json)
echo "$STALE_ENG" | grep -q '"running": true'
echo "$STALE_ENG" | grep -q '"health_state": "engine_unresponsive"'

# Explicit operator/GUI recovery stop terminates cleanly
"$BIN" stop
wait "$EPID" || true
test ! -f "$RT/safebox-state.json"
echo "WATCHDOG_NO_AUTOKILL_RECOVERY_OK"
"#,
        bin = bin.display(),
        share = share_dir.display(),
        rt = rt.display(),
        freeze = freeze_flag.display(),
    );

    let out = Command::new("bwrap")
        .args([
            "--die-with-parent",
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
            "SAFEBOX_ALLOW_PATH_OVERRIDE",
            "1",
            "--setenv",
            "PATH",
            &format!("{}:/usr/bin:/bin", mock_bin.display()),
            "/bin/bash",
            "-ec",
            &script,
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("WATCHDOG_NO_AUTOKILL_RECOVERY_OK"),
        "watchdog recovery test failed ({:?}): stdout={stdout}\nstderr={stderr}",
        out.status.code()
    );
}

#[test]
fn multi_uid_bridge_fallback_and_fail_closed_matrix() {
    let bin = bin_path();
    let tmp = std::env::temp_dir().join(format!("safebox_multi_uid_mat_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let rt = tmp.join("rt");
    let mock_bin = tmp.join("mock_bin");
    fs::create_dir_all(&rt).unwrap();
    fs::set_permissions(&rt, fs::Permissions::from_mode(0o700)).unwrap();
    fs::create_dir_all(&mock_bin).unwrap();

    let bwrap_json = rt.join("bwrap.json");
    let fb_marker = tmp.join("fallback_ran");
    let primary_marker = tmp.join("primary_ran");
    let fb_script = tmp.join("fb.sh");
    let primary_script = tmp.join("primary.sh");
    make_executable(
        &fb_script,
        &format!(
            "#!/bin/sh\necho FALLBACK_OK > \"{}\"\nexit 0\n",
            fb_marker.display()
        ),
    );
    make_executable(
        &primary_script,
        &format!(
            "#!/bin/sh\necho PRIMARY_RAN > \"{}\"\nexit 42\n",
            primary_marker.display()
        ),
    );

    // Case A: Missing newuidmap/newgidmap -> SetupFallback invokes fallback command cleanly.
    let _ = fs::remove_file(&fb_marker);
    let out_missing = Command::new(&bin)
        .args([
            "--exec-bwrap",
            bwrap_json.to_str().unwrap(),
            "--multi-uid",
            "100000:65536:100000:65536",
            "--",
            primary_script.to_str().unwrap(),
            "--safebox-fallback",
            fb_script.to_str().unwrap(),
        ])
        .env("SAFEBOX_ALLOW_PATH_OVERRIDE", "1")
        .env("PATH", &mock_bin)
        .output()
        .unwrap();
    // Note: if host has /usr/bin/newuidmap, SAFEBOX_ALLOW_PATH_OVERRIDE=1 checks PATH first,
    // then falls back to /usr/bin. Only assert missing-tool text when /usr/bin/newuidmap is absent.
    if !Path::new("/usr/bin/newuidmap").is_file() {
        assert_eq!(out_missing.status.code(), Some(0));
        assert!(
            fb_marker.is_file(),
            "fallback must run when newuidmap is missing"
        );
        let stderr = String::from_utf8_lossy(&out_missing.stderr);
        assert!(stderr.contains("[UYARI]"), "stderr={stderr}");
    }

    // Case B: Failing newuidmap -> SetupFallback invokes fallback command and reaps child.
    let _ = fs::remove_file(&fb_marker);
    make_executable(
        &mock_bin.join("newuidmap"),
        "#!/bin/sh\necho 'uidmap denied' >&2\nexit 1\n",
    );
    make_executable(&mock_bin.join("newgidmap"), "#!/bin/sh\nexit 0\n");
    let out_uid_fail = Command::new(&bin)
        .args([
            "--exec-bwrap",
            bwrap_json.to_str().unwrap(),
            "--multi-uid",
            "100000:65536:100000:65536",
            "--",
            primary_script.to_str().unwrap(),
            "--safebox-fallback",
            fb_script.to_str().unwrap(),
        ])
        .env("SAFEBOX_ALLOW_PATH_OVERRIDE", "1")
        .env("PATH", format!("{}:/usr/bin:/bin", mock_bin.display()))
        .output()
        .unwrap();
    assert_eq!(
        out_uid_fail.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&out_uid_fail.stderr)
    );
    assert!(
        fb_marker.is_file(),
        "fallback must run when newuidmap or unshare fails"
    );

    // Case C: Failing newgidmap -> SetupFallback invokes fallback command.
    let _ = fs::remove_file(&fb_marker);
    make_executable(&mock_bin.join("newuidmap"), "#!/bin/sh\nexit 0\n");
    make_executable(
        &mock_bin.join("newgidmap"),
        "#!/bin/sh\necho 'gidmap denied' >&2\nexit 1\n",
    );
    let out_gid_fail = Command::new(&bin)
        .args([
            "--exec-bwrap",
            bwrap_json.to_str().unwrap(),
            "--multi-uid",
            "100000:65536:100000:65536",
            "--",
            primary_script.to_str().unwrap(),
            "--safebox-fallback",
            fb_script.to_str().unwrap(),
        ])
        .env("SAFEBOX_ALLOW_PATH_OVERRIDE", "1")
        .env("PATH", format!("{}:/usr/bin:/bin", mock_bin.display()))
        .output()
        .unwrap();
    assert_eq!(out_gid_fail.status.code(), Some(0));
    assert!(
        fb_marker.is_file(),
        "fallback must run when newgidmap or unshare fails"
    );

    // Case D: Security violation (symlinked bwrap_json) -> FatalNoFallback; fallback MUST NOT run!
    let _ = fs::remove_file(&fb_marker);
    let _ = fs::remove_file(&bwrap_json);
    let victim = tmp.join("victim.json");
    fs::write(&victim, b"KEEP_INTACT").unwrap();
    std::os::unix::fs::symlink(&victim, &bwrap_json).unwrap();
    let out_sym = Command::new(&bin)
        .args([
            "--exec-bwrap",
            bwrap_json.to_str().unwrap(),
            "--multi-uid",
            "100000:65536:100000:65536",
            "--",
            primary_script.to_str().unwrap(),
            "--safebox-fallback",
            fb_script.to_str().unwrap(),
        ])
        .env("SAFEBOX_ALLOW_PATH_OVERRIDE", "1")
        .env("PATH", format!("{}:/usr/bin:/bin", mock_bin.display()))
        .output()
        .unwrap();
    assert_eq!(out_sym.status.code(), Some(1));
    assert!(
        !fb_marker.is_file(),
        "security violation (symlinked bwrap_json) must NOT fall back"
    );
    assert_eq!(fs::read(&victim).unwrap(), b"KEEP_INTACT");

    // Case E: Security violation (0644 loose seccomp_bpf) -> FatalNoFallback; fallback MUST NOT run!
    let _ = fs::remove_file(&bwrap_json);
    let _ = fs::remove_file(&fb_marker);
    let loose_bpf = rt.join("loose.bpf");
    fs::write(&loose_bpf, b"dummy").unwrap();
    fs::set_permissions(&loose_bpf, fs::Permissions::from_mode(0o644)).unwrap();
    let out_loose = Command::new(&bin)
        .args([
            "--exec-bwrap",
            bwrap_json.to_str().unwrap(),
            "--seccomp-bpf",
            loose_bpf.to_str().unwrap(),
            "--multi-uid",
            "100000:65536:100000:65536",
            "--",
            primary_script.to_str().unwrap(),
            "--safebox-fallback",
            fb_script.to_str().unwrap(),
        ])
        .env("SAFEBOX_ALLOW_PATH_OVERRIDE", "1")
        .env("PATH", format!("{}:/usr/bin:/bin", mock_bin.display()))
        .output()
        .unwrap();
    assert_eq!(out_loose.status.code(), Some(1));
    assert!(
        !fb_marker.is_file(),
        "security violation (0644 seccomp_bpf) must NOT fall back"
    );

    // Case F: Live multi-UID userns + real bwrap failure propagation (must NOT trigger fallback)
    // when host actually provides newuidmap/newgidmap + /etc/subuid + /etc/subgid.
    let has_real_uidmap =
        Path::new("/usr/bin/newuidmap").is_file() && Path::new("/usr/bin/newgidmap").is_file();
    if has_real_uidmap {
        let _ = fs::remove_file(&fb_marker);
        let _ = fs::remove_file(&primary_marker);
        let out_live = Command::new(&bin)
            .args([
                "--exec-bwrap",
                bwrap_json.to_str().unwrap(),
                "--multi-uid",
                "100000:65536:100000:65536",
                "--",
                primary_script.to_str().unwrap(),
                "--safebox-fallback",
                fb_script.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        if primary_marker.is_file() {
            assert_eq!(
                out_live.status.code(),
                Some(42),
                "real child exit code must propagate without fallback"
            );
            assert!(
                !fb_marker.is_file(),
                "real child failure must NOT trigger single-UID fallback"
            );
        } else {
            eprintln!(
                "SKIPPED: live multi-UID execution fell back (likely subuid/AppArmor restriction): {}",
                String::from_utf8_lossy(&out_live.stderr)
            );
        }
    } else {
        eprintln!("SKIPPED: live newuidmap/newgidmap test (uidmap package not installed on host)");
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn real_bwrap_namespaces_cgroup_net_and_socket_domains() {
    let require_bwrap = std::env::var_os("SAFEBOX_REQUIRE_SECCOMP_BWRAP").is_some();
    let bwrap = find_in_host_path("bwrap").unwrap_or_else(|| PathBuf::from("/usr/bin/bwrap"));
    let probe = Command::new(&bwrap)
        .args([
            "--unshare-all",
            "--unshare-user",
            "--cap-drop",
            "ALL",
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
    match probe {
        Ok(out) if out.status.success() => {}
        Ok(out) => {
            eprintln!(
                "SKIPPED: single-level bwrap probe unavailable: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(!require_bwrap, "CI requires working bwrap --unshare-all");
            return;
        }
        Err(_) => {
            eprintln!("SKIPPED: bwrap binary unavailable");
            assert!(!require_bwrap, "CI requires bwrap");
            return;
        }
    }

    let host_net_ns = fs::read_link("/proc/self/ns/net").unwrap();
    let host_pid_ns = fs::read_link("/proc/self/ns/pid").unwrap();
    let host_cgroup_ns = fs::read_link("/proc/self/ns/cgroup").ok();

    let inspect_py = concat!(
        "import os, socket\n",
        "st = dict(line.split(':', 1) for line in open('/proc/self/status') if ':' in line)\n",
        "print('NET_NS=' + os.readlink('/proc/self/ns/net'))\n",
        "print('PID_NS=' + os.readlink('/proc/self/ns/pid'))\n",
        "print('CGROUP_NS=' + (os.readlink('/proc/self/ns/cgroup') if os.path.exists('/proc/self/ns/cgroup') else 'NONE'))\n",
        "print('CAPEFF=' + st['CapEff'].strip())\n",
        "for fam in (socket.AF_UNIX, socket.AF_INET, socket.AF_INET6, socket.AF_NETLINK):\n",
        "    s = socket.socket(fam, socket.SOCK_DGRAM)\n",
        "    s.close()\n",
        "print('SOCKETS_OK=1')\n",
    );

    // 1. NET=0: --unshare-all --unshare-user --cap-drop ALL isolates net, pid, and cgroup namespaces.
    let out_net_off = Command::new(&bwrap)
        .args([
            "--unshare-all",
            "--unshare-user",
            "--cap-drop",
            "ALL",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "python3",
            "-c",
            inspect_py,
        ])
        .output()
        .unwrap();
    assert!(
        out_net_off.status.success(),
        "bwrap NET=0 failed: {}",
        String::from_utf8_lossy(&out_net_off.stderr)
    );
    let net_off_str = String::from_utf8_lossy(&out_net_off.stdout);
    assert!(
        net_off_str.contains("CAPEFF=0000000000000000"),
        "{net_off_str}"
    );
    assert!(net_off_str.contains("SOCKETS_OK=1"), "{net_off_str}");
    assert!(
        !net_off_str.contains(&format!("NET_NS={}", host_net_ns.display())),
        "NET=0 must isolate network namespace: {net_off_str}"
    );
    assert!(
        !net_off_str.contains(&format!("PID_NS={}", host_pid_ns.display())),
        "PID namespace must be isolated: {net_off_str}"
    );
    if let Some(host_cg) = &host_cgroup_ns {
        assert!(
            !net_off_str.contains(&format!("CGROUP_NS={}", host_cg.display())),
            "--unshare-all must isolate cgroup namespace when supported: {net_off_str}"
        );
    }

    // 2. NET=1: --unshare-all --unshare-user --share-net shares host net ns while still isolating pid/cgroup.
    let out_net_on = Command::new(&bwrap)
        .args([
            "--unshare-all",
            "--unshare-user",
            "--share-net",
            "--cap-drop",
            "ALL",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "python3",
            "-c",
            inspect_py,
        ])
        .output()
        .unwrap();
    assert!(
        out_net_on.status.success(),
        "bwrap NET=1 failed: {}",
        String::from_utf8_lossy(&out_net_on.stderr)
    );
    let net_on_str = String::from_utf8_lossy(&out_net_on.stdout);
    assert!(
        net_on_str.contains(&format!("NET_NS={}", host_net_ns.display())),
        "NET=1 (--share-net) must share host network namespace: {net_on_str}"
    );
    assert!(
        !net_on_str.contains(&format!("PID_NS={}", host_pid_ns.display())),
        "PID namespace must remain isolated under NET=1: {net_on_str}"
    );
}

#[test]
fn real_multi_uid_userns_chown_tmp_overlay_and_zero_host_artifacts() {
    let require_multi_uid = std::env::var_os("SAFEBOX_REQUIRE_MULTI_UID").is_some();
    let has_uidmap =
        Path::new("/usr/bin/newuidmap").is_file() && Path::new("/usr/bin/newgidmap").is_file();
    if !has_uidmap {
        eprintln!("SKIPPED: real Multi-UID test requires newuidmap/newgidmap (uidmap package)");
        assert!(
            !require_multi_uid,
            "SAFEBOX_REQUIRE_MULTI_UID=1 but uidmap is missing"
        );
        return;
    }

    let uid = unsafe {
        extern "C" {
            fn getuid() -> u32;
        }
        getuid()
    };
    let user_name = std::env::var("USER").ok();
    let parse_first = |path: &str| -> Option<(u32, u32)> {
        let raw = fs::read_to_string(path).ok()?;
        let uid_s = uid.to_string();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let mut parts = trimmed.split(':');
            let (Some(o), Some(s), Some(c), None) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let (Ok(start), Ok(count)) = (s.trim().parse::<u32>(), c.trim().parse::<u32>()) else {
                continue;
            };
            if start > 0
                && count >= 1000
                && start.checked_add(count).is_some()
                && (user_name.as_deref() == Some(o.trim()) || o.trim() == uid_s)
            {
                return Some((start, count));
            }
        }
        None
    };

    let (Some((su_start, su_count)), Some((sg_start, sg_count))) =
        (parse_first("/etc/subuid"), parse_first("/etc/subgid"))
    else {
        eprintln!("SKIPPED: real Multi-UID test requires valid /etc/subuid and /etc/subgid ranges");
        assert!(
            !require_multi_uid,
            "SAFEBOX_REQUIRE_MULTI_UID=1 but /etc/subuid or /etc/subgid range missing"
        );
        return;
    };

    let Some(bwrap) = find_in_host_path("bwrap") else {
        eprintln!("SKIPPED: real Multi-UID test requires bwrap");
        assert!(
            !require_multi_uid,
            "SAFEBOX_REQUIRE_MULTI_UID=1 but bwrap is not installed"
        );
        return;
    };
    let help = Command::new(&bwrap)
        .arg("--help")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let has_tmp_overlay = help.contains("--overlay-src") && help.contains("--tmp-overlay");

    let tmp = std::env::temp_dir().join(format!("safebox_real_multiuid_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let rt = tmp.join("rt");
    fs::create_dir_all(&rt).unwrap();
    fs::set_permissions(&rt, fs::Permissions::from_mode(0o700)).unwrap();
    let bwrap_json = rt.join("bwrap.json");
    let spec = format!("{su_start}:{su_count}:{sg_start}:{sg_count}");

    let probe_py = concat!(
        "import os, tempfile\n",
        "assert os.geteuid() == 0, f'expected uid=0, got {os.geteuid()}'\n",
        "uid_lines = [l.strip() for l in open('/proc/self/uid_map') if l.strip()]\n",
        "gid_lines = [l.strip() for l in open('/proc/self/gid_map') if l.strip()]\n",
        "assert len(uid_lines) >= 2, f'expected multi-UID uid_map, got {uid_lines}'\n",
        "assert len(gid_lines) >= 2, f'expected multi-GID gid_map, got {gid_lines}'\n",
        "p = '/tmp/multi_uid_chown_probe'\n",
        "open(p, 'w').write('ok')\n",
        "os.chown(p, 1000, 1000)\n",
        "st = os.stat(p)\n",
        "assert (st.st_uid, st.st_gid) == (1000, 1000), (st.st_uid, st.st_gid)\n",
        "os.chown(p, 42, 42)\n",
        "st2 = os.stat(p)\n",
        "assert (st2.st_uid, st2.st_gid) == (42, 42), (st2.st_uid, st2.st_gid)\n",
        "if os.environ.get('EXPECT_TMP_OVERLAY') == '1':\n",
        "    probe_etc = '/etc/safebox-tmp-overlay-probe'\n",
        "    open(probe_etc, 'w').write('ephemeral')\n",
        "    os.chown(probe_etc, 1000, 1000)\n",
        "    assert os.stat(probe_etc).st_uid == 1000\n",
        "os.setresgid(1000, 1000, 1000)\n",
        "os.setresuid(1000, 1000, 1000)\n",
        "assert (os.geteuid(), os.getegid()) == (1000, 1000)\n",
        "print('REAL_MULTI_UID_OK')\n",
    );

    let mut args: Vec<String> = vec![
        "--exec-bwrap".into(),
        bwrap_json.to_string_lossy().into_owned(),
        "--multi-uid".into(),
        spec,
        "--".into(),
        bwrap.to_string_lossy().into_owned(),
        "--unshare-ipc".into(),
        "--unshare-pid".into(),
        "--unshare-uts".into(),
        "--unshare-cgroup-try".into(),
        "--unshare-net".into(),
        "--cap-drop".into(),
        "ALL".into(),
        "--cap-add".into(),
        "CAP_DAC_OVERRIDE".into(),
        "--cap-add".into(),
        "CAP_FOWNER".into(),
        "--cap-add".into(),
        "CAP_CHOWN".into(),
        "--cap-add".into(),
        "CAP_SETUID".into(),
        "--cap-add".into(),
        "CAP_SETGID".into(),
        "--cap-add".into(),
        "CAP_FSETID".into(),
    ];
    if has_tmp_overlay {
        args.extend([
            "--overlay-src".into(),
            "/".into(),
            "--tmp-overlay".into(),
            "/".into(),
            "--setenv".into(),
            "EXPECT_TMP_OVERLAY".into(),
            "1".into(),
        ]);
    } else {
        args.extend(["--ro-bind".into(), "/".into(), "/".into()]);
    }
    args.extend([
        "--dev".into(),
        "/dev".into(),
        "--proc".into(),
        "/proc".into(),
        "--tmpfs".into(),
        "/tmp".into(),
        "--info-fd".into(),
        "8".into(),
        "python3".into(),
        "-c".into(),
        probe_py.into(),
    ]);

    let out = Command::new(bin_path()).args(&args).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success()
        && (stderr.contains("unshare(CLONE_NEWUSER)")
            || stderr.contains("Creating new namespace failed: Operation not permitted"))
        && !require_multi_uid
    {
        eprintln!("SKIPPED: real Multi-UID test blocked by host userns policy: {stderr}");
        let _ = fs::remove_dir_all(&tmp);
        return;
    }
    assert!(
        out.status.success() && stdout.contains("REAL_MULTI_UID_OK"),
        "real Multi-UID test failed ({:?}): stdout={stdout}\nstderr={stderr}",
        out.status.code()
    );
    // Verify no host-side /etc artifact leaked from --tmp-overlay
    assert!(!Path::new("/etc/safebox-tmp-overlay-probe").exists());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn missing_or_corrupt_squashfs_fails_closed_without_host_fallback() {
    let bin = bin_path();
    let tmp = std::env::temp_dir().join(format!("safebox_fail_closed_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let home = tmp.join("home");
    let xdg = tmp.join("xdg");
    let empty_share = tmp.join("empty_share");
    let corrupt_share = tmp.join("corrupt_share");
    let missing_rootfs = tmp.join("missing_rootfs");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&xdg).unwrap();
    fs::create_dir_all(&empty_share).unwrap();
    fs::create_dir_all(&corrupt_share).unwrap();
    // Corrupt squashfs image (invalid magic header)
    fs::write(corrupt_share.join("rootfs.squashfs"), b"NOT_SQUASHFS_DATA_000000000000000000000000000000000000000000000000000000000000000000000000000000000000").unwrap();

    for (label, share) in [("missing", &empty_share), ("corrupt", &corrupt_share)] {
        let out = Command::new(&bin)
            .args([
                "--rootfs",
                missing_rootfs.to_str().unwrap(),
                "--share-dir",
                share.to_str().unwrap(),
                "2",
                "1",
                "1280x720",
                "0",
                "0",
                "0",
                "1",
            ])
            .env("HOME", &home)
            .env("XDG_RUNTIME_DIR", &xdg)
            .env_remove("SAFEBOX_MODE")
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(105),
            "[{label}] missing/corrupt squashfs must fail closed with EXIT_MISSING_ROOTFS (105), never fall back to host mode; stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn real_isolated_rootfs_blocks_host_apps_env_hostname_and_sockets() {
    if !ensure_bwrap_available() {
        return;
    }

    let tmp = std::env::temp_dir().join(format!("safebox_live_rootfs_iso_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let home = tmp.join("home");
    let xdg = tmp.join("xdg");
    let mock_bin = tmp.join("mock_bin");
    let share_dir = tmp.join("share");
    let rootfs = tmp.join("rootfs");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&xdg).unwrap();
    copy_dir_recursive(&repo_share_dir(), &share_dir);

    // Build a minimal self-contained RootFS with ONLY /bin/bash + shared libs (no host /opt, /snap, /usr/share/applications)
    for rel in [
        "bin", "usr/bin", "etc", "tmp", "var", "run", "proc", "sys", "dev", "home",
    ] {
        fs::create_dir_all(rootfs.join(rel)).unwrap();
    }
    fs::write(rootfs.join(".safebox-rootfs-complete"), b"").unwrap();
    for stub in [
        "etc/passwd",
        "etc/group",
        "etc/shadow",
        "etc/nsswitch.conf",
        "etc/hostname",
        "etc/hosts",
        "etc/machine-id",
        "etc/os-release",
        "etc/resolv.conf",
    ] {
        fs::write(rootfs.join(stub), b"").unwrap();
    }
    make_executable(&rootfs.join("usr/bin/xfce4-session"), "#!/bin/sh\nexit 0\n");

    let copy_elf = |host_bin: &Path, guest_rel: &str| {
        let dst = rootfs.join(guest_rel.trim_start_matches('/'));
        if let Some(p) = dst.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::copy(host_bin, &dst).unwrap();
        fs::set_permissions(&dst, fs::Permissions::from_mode(0o755)).unwrap();
        let ldd = Command::new("ldd").arg(host_bin).output().unwrap();
        let text = String::from_utf8_lossy(&ldd.stdout);
        for tok in text.split_whitespace() {
            if tok.starts_with('/') && Path::new(tok).exists() {
                let lib_dst = rootfs.join(tok.trim_start_matches('/'));
                if !lib_dst.exists() {
                    if let Some(p) = lib_dst.parent() {
                        fs::create_dir_all(p).unwrap();
                    }
                    fs::copy(tok, &lib_dst).unwrap();
                    fs::set_permissions(&lib_dst, fs::Permissions::from_mode(0o755)).unwrap();
                }
            }
        }
    };
    let bash_bin = find_in_host_path("bash").expect("host bash");
    copy_elf(&bash_bin, "/bin/bash");
    let _ = std::os::unix::fs::symlink("/bin/bash", rootfs.join("bin/sh"));

    // Read host machine-id and hostname to verify zero identity leakage inside guest
    let host_hostname = fs::read_to_string("/proc/sys/kernel/hostname")
        .unwrap_or_default()
        .trim()
        .to_string();
    let host_machine_id = fs::read_to_string("/etc/machine-id")
        .unwrap_or_default()
        .trim()
        .to_string();

    make_executable(
        &share_dir.join("guest-init"),
        &format!(
            r#"#!/bin/bash
set -euo pipefail
# 1. Host application & data paths must not exist in Isolated RootFS
for p in /opt /snap /var/lib/snapd /var/lib/flatpak /usr/share/applications /root /media /mnt /srv /run/systemd/resolve /tmp/.X11-unix/X0 /dev/dri; do
    if [ -e "$p" ]; then
        echo "LEAK_PATH:$p" >&2
        exit 11
    fi
done
# 2. Hostname & machine-id must be isolated (use bash builtins since minimal rootfs has only bash)
IFS= read -r guest_host < /proc/sys/kernel/hostname
[ "$guest_host" = "safebox-sandbox" ] || {{ echo "LEAK_HOSTNAME:$guest_host" >&2; exit 12; }}
if [ -n "{host_hostname}" ] && [ "{host_hostname}" != "safebox-sandbox" ]; then
    [ "$guest_host" != "{host_hostname}" ] || {{ echo "HOST_HOSTNAME_MATCH" >&2; exit 13; }}
fi
IFS= read -r guest_mid < /etc/machine-id
[ -n "$guest_mid" ] || {{ echo "EMPTY_MACHINE_ID" >&2; exit 14; }}
if [ -n "{host_machine_id}" ]; then
    [ "$guest_mid" != "{host_machine_id}" ] || {{ echo "LEAK_MACHINE_ID" >&2; exit 15; }}
fi
# 3. Polluted host secrets and package-manager env vars must be absent
for v in GITHUB_TOKEN AWS_SECRET_ACCESS_KEY OPENAI_API_KEY SSH_AUTH_SOCK DBUS_SESSION_BUS_ADDRESS WAYLAND_DISPLAY KRB5CCNAME HISTFILE SNAP SNAP_NAME FLATPAK_ID LD_PRELOAD LD_LIBRARY_PATH PYTHONPATH PULSE_SERVER PIPEWIRE_REMOTE; do
    if [ -n "${{!v:-}}" ]; then
        echo "LEAK_ENV:$v" >&2
        exit 16
    fi
done
[ "$DISPLAY" != ":0" ] || {{ echo "LEAK_DISPLAY_0" >&2; exit 17; }}
[ "$SAFEBOX_SHARE" = "0" ] || {{ echo "BAD_SHARE" >&2; exit 18; }}
[ ! -e /home/safebox/Paylasim ] || {{ echo "LEAK_SHARE_DIR" >&2; exit 19; }}
echo "LIVE_ROOTFS_ISOLATION_OK"
"#,
            host_hostname = host_hostname,
            host_machine_id = host_machine_id,
        ),
    );

    compile_mock_xephyr(&mock_bin.join("Xephyr"));
    make_executable(
        &mock_bin.join("xlsclients"),
        "#!/usr/bin/env bash\nexit 0\n",
    );
    make_executable(&mock_bin.join("systemctl"), "#!/usr/bin/env bash\nexit 0\n");
    make_executable(
        &mock_bin.join("systemd-run"),
        "#!/usr/bin/env bash\n\
         while [ \"$#\" -gt 0 ] && [ \"$1\" != \"--exec-bwrap\" ] && [[ \"$1\" != *\"safebox-core\" ]]; do shift; done\n\
         exec \"$@\"\n",
    );

    let bin = bin_path();
    let script = format!(
        "\"{bin}\" --mode rootfs --rootfs \"{rootfs}\" --share-dir \"{share}\" 2 1 1280x720 0 0 0 1",
        bin = bin.display(),
        rootfs = rootfs.display(),
        share = share_dir.display(),
    );

    let out = Command::new("bwrap")
        .args([
            "--die-with-parent",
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
            "SAFEBOX_ALLOW_PATH_OVERRIDE",
            "1",
            "--setenv",
            "PATH",
            &format!("{}:/usr/bin:/bin", mock_bin.display()),
            "--setenv",
            "GITHUB_TOKEN",
            "ghp_live_secret",
            "--setenv",
            "AWS_SECRET_ACCESS_KEY",
            "aws_live_secret",
            "--setenv",
            "SSH_AUTH_SOCK",
            "/run/user/1000/ssh",
            "--setenv",
            "DBUS_SESSION_BUS_ADDRESS",
            "unix:path=/run/user/1000/bus",
            "--setenv",
            "WAYLAND_DISPLAY",
            "wayland-0",
            "--setenv",
            "DISPLAY",
            ":0",
            "--setenv",
            "SNAP",
            "/snap/safebox/1",
            "--setenv",
            "FLATPAK_ID",
            "org.host.App",
            "--setenv",
            "LD_LIBRARY_PATH",
            "/opt/host/lib",
            "--setenv",
            "PYTHONPATH",
            "/opt/host/py",
            "/bin/bash",
            "-ec",
            &script,
        ])
        .output()
        .unwrap();

    let log = fs::read_to_string(home.join(".local/share/safebox/safebox-engine.log"))
        .unwrap_or_default();
    assert!(
        out.status.success(),
        "live Isolated RootFS isolation test failed ({:?}): stderr={}\nlog={log}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(log.contains("LIVE_ROOTFS_ISOLATION_OK"), "log={log}");
    let _ = fs::remove_dir_all(&tmp);
}
