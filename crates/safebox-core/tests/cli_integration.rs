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

fn ensure_bwrap_available() -> bool {
    let require_bwrap = std::env::var_os("SAFEBOX_REQUIRE_SECCOMP_BWRAP").is_some();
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
    match probe {
        Ok(out) if out.status.success() => true,
        Ok(out) => {
            eprintln!(
                "SKIPPED: Bubblewrap/namespace probe unavailable: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                !require_bwrap,
                "CI requires working user namespaces and Bubblewrap"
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
           [ -f \"{rt}/safebox-state.json\" ] && [ -f \"{rt}/safebox-imported-file\" ] && break\n\
           sleep 0.1\n\
         done\n\
         \"{bin}\" --mode host --share-dir \"{share}\" --import-file \"$IMP2\" 2 1 1280x720 0 0 0 1 || SECOND_RC=$?\n\
         SECOND_RC=${{SECOND_RC:-0}}\n\
         STAGED_CHECK=$(cat \"{rt}/safebox-imported-file\")\n\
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
  for _ in $(seq 1 60); do
    if [ -f "$RT/safebox-state.json" ] && [ -f "$RT/safebox-bwrap.json" ] && grep -q child-pid "$RT/safebox-bwrap.json"; then
      return 0
    fi
    sleep 0.1
  done
  echo "Timed out waiting for session state" >&2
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
test ! -d "/proc/$XPID"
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
test ! -d "/proc/$XPID"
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
test ! -d "/proc/$XPID"
test ! -d "/proc/$BPID"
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
