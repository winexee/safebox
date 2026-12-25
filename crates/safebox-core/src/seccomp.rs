//! Pure-Rust classic BPF (cBPF) seccomp program generator for Bubblewrap (--seccomp FD).
//! Produces `struct sock_filter[]` bytecode offline without C headers or FFI dependencies.

use std::path::Path;

use crate::sys;

const SCMP_ACT_ALLOW: u32 = 0x7FFF_0000;
const SCMP_ACT_KILL: u32 = 0x8000_0000; // SECCOMP_RET_KILL_PROCESS
const SCMP_ACT_ERRNO_EPERM: u32 = 0x0005_0001; // EPERM = 1
const SCMP_ACT_ERRNO_ENOSYS: u32 = 0x0005_0026; // ENOSYS = 38

const BPF_LD_W_ABS: u16 = 0x20;
const BPF_JMP_JEQ_K: u16 = 0x15;
const BPF_JMP_JGE_K: u16 = 0x35;
const BPF_JMP_JSET_K: u16 = 0x45;
const BPF_RET_K: u16 = 0x06;
const SECCOMP_DATA_ARGS_OFFSET: u32 = 16;
const SECCOMP_DATA_ARG1_OFFSET: u32 = 24;
const IOCTL_TIOCSTI: u32 = 0x5412;
const IOCTL_TIOCLINUX: u32 = 0x541C;
const CLONE_NAMESPACE_FLAGS: u32 = 0x0000_0080 // CLONE_NEWTIME
    | 0x0002_0000 // CLONE_NEWNS
    | 0x0200_0000 // CLONE_NEWCGROUP
    | 0x0400_0000 // CLONE_NEWUTS
    | 0x0800_0000 // CLONE_NEWIPC
    | 0x1000_0000 // CLONE_NEWUSER
    | 0x2000_0000 // CLONE_NEWPID
    | 0x4000_0000; // CLONE_NEWNET

const AF_UNIX: u32 = 1;
const AF_INET: u32 = 2;
const AF_INET6: u32 = 10;
const AF_NETLINK: u32 = 16;

const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
const AUDIT_ARCH_AARCH64: u32 = 0xC000_00B7;
const X32_SYSCALL_BIT: u32 = 0x4000_0000;
const SYSCALL_SKIP_NR: u32 = 0xFFFF_FFFF;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SeccompOptions {
    /// When true (opt-in strict Seccomp with network disabled), also deny AF_INET and AF_INET6
    /// sockets with EPERM (including loopback 127.0.0.1 / ::1).
    pub block_inet_sockets: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetArch {
    X86_64,
    Aarch64,
}

impl TargetArch {
    pub fn current() -> Result<Self, String> {
        match std::env::consts::ARCH {
            "x86_64" => Ok(Self::X86_64),
            "aarch64" => Ok(Self::Aarch64),
            other => Err(format!("Unsupported architecture for Seccomp BPF: {other}")),
        }
    }

    fn audit_arch(self) -> u32 {
        match self {
            Self::X86_64 => AUDIT_ARCH_X86_64,
            Self::Aarch64 => AUDIT_ARCH_AARCH64,
        }
    }

    fn denied_syscalls(self) -> &'static [u32] {
        match self {
            Self::X86_64 => &X86_64_DENIED_NRS,
            Self::Aarch64 => &AARCH64_DENIED_NRS,
        }
    }

    fn clone_syscall(self) -> u32 {
        match self {
            Self::X86_64 => 56,
            Self::Aarch64 => 220,
        }
    }

    fn ioctl_syscall(self) -> u32 {
        match self {
            Self::X86_64 => 16,
            Self::Aarch64 => 29,
        }
    }

    fn socket_syscall(self) -> u32 {
        match self {
            Self::X86_64 => 41,
            Self::Aarch64 => 198,
        }
    }
}

// Sorted unique syscall numbers matching the hardened denylist:
// Namespace creation through clone flags is denied; clone3 returns ENOSYS so
// libc can fall back to clone, where the namespace flags are inspectable.
// socket() is restricted to AF_UNIX, AF_INET, AF_INET6, and AF_NETLINK.
// Nested namespaces/mounts: unshare, setns, mount, umount2, pivot_root, chroot,
//   move_mount, open_tree, fsopen, fsconfig, fsmount, fspick, mount_setattr
// Kernel/module/hw/reboot/time/hostname: kexec_load, kexec_file_load, init_module,
//   finit_module, delete_module, reboot, swapon, swapoff, acct, quotactl, quotactl_fd,
//   syslog, vhangup, ioperm, iopl, modify_ldt, personality, adjtimex, settimeofday,
//   sethostname, setdomainname, clock_settime, clock_adjtime
// High-risk attack surface & NUMA/cross-process: bpf, userfaultfd,
//   io_uring_setup/enter/register, perf_event_open, lookup_dcookie,
//   open_by_handle_at, name_to_handle_at, add_key, request_key, keyctl,
//   ptrace, process_vm_readv, process_vm_writev, pidfd_getfd, process_madvise,
//   process_mrelease, kcmp, mbind, set_mempolicy, migrate_pages, move_pages
const X86_64_DENIED_NRS: [u32; 59] = [
    101, // ptrace
    103, // syslog
    135, // personality
    153, // vhangup
    154, // modify_ldt
    155, // pivot_root
    159, // adjtimex
    161, // chroot
    163, // acct
    164, // settimeofday
    165, // mount
    166, // umount2
    167, // swapon
    168, // swapoff
    169, // reboot
    170, // sethostname
    171, // setdomainname
    172, // iopl
    173, // ioperm
    175, // init_module
    176, // delete_module
    179, // quotactl
    212, // lookup_dcookie
    227, // clock_settime
    237, // mbind
    238, // set_mempolicy
    246, // kexec_load
    248, // add_key
    249, // request_key
    250, // keyctl
    256, // migrate_pages
    272, // unshare
    279, // move_pages
    298, // perf_event_open
    303, // name_to_handle_at
    304, // open_by_handle_at
    305, // clock_adjtime
    308, // setns
    310, // process_vm_readv
    311, // process_vm_writev
    312, // kcmp
    313, // finit_module
    320, // kexec_file_load
    321, // bpf
    323, // userfaultfd
    425, // io_uring_setup
    426, // io_uring_enter
    427, // io_uring_register
    428, // open_tree
    429, // move_mount
    430, // fsopen
    431, // fsconfig
    432, // fsmount
    433, // fspick
    438, // pidfd_getfd
    440, // process_madvise
    442, // mount_setattr
    443, // quotactl_fd
    448, // process_mrelease
];

const AARCH64_DENIED_NRS: [u32; 56] = [
    18,  // lookup_dcookie
    39,  // umount2
    40,  // mount
    41,  // pivot_root
    51,  // chroot
    58,  // vhangup
    60,  // quotactl
    89,  // acct
    92,  // personality
    97,  // unshare
    104, // kexec_load
    105, // init_module
    106, // delete_module
    112, // clock_settime
    116, // syslog
    117, // ptrace
    142, // reboot
    161, // sethostname
    162, // setdomainname
    170, // settimeofday
    171, // adjtimex
    217, // add_key
    218, // request_key
    219, // keyctl
    224, // swapon
    225, // swapoff
    235, // mbind
    237, // set_mempolicy
    238, // migrate_pages
    239, // move_pages
    241, // perf_event_open
    264, // name_to_handle_at
    265, // open_by_handle_at
    266, // clock_adjtime
    268, // setns
    270, // process_vm_readv
    271, // process_vm_writev
    272, // kcmp
    273, // finit_module
    280, // bpf
    282, // userfaultfd
    294, // kexec_file_load
    425, // io_uring_setup
    426, // io_uring_enter
    427, // io_uring_register
    428, // open_tree
    429, // move_mount
    430, // fsopen
    431, // fsconfig
    432, // fsmount
    433, // fspick
    438, // pidfd_getfd
    440, // process_madvise
    442, // mount_setattr
    443, // quotactl_fd
    448, // process_mrelease
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SockFilter {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

impl SockFilter {
    const fn new(code: u16, jt: u8, jf: u8, k: u32) -> Self {
        Self { code, jt, jf, k }
    }

    fn to_le_bytes(self) -> [u8; 8] {
        let mut out = [0u8; 8];
        out[0..2].copy_from_slice(&self.code.to_le_bytes());
        out[2] = self.jt;
        out[3] = self.jf;
        out[4..8].copy_from_slice(&self.k.to_le_bytes());
        out
    }
}

#[cfg(test)]
pub fn build_bpf_for_arch(arch: TargetArch) -> Result<Vec<u8>, String> {
    build_bpf_for_arch_with_options(arch, SeccompOptions::default())
}

pub fn build_bpf_for_arch_with_options(
    arch: TargetArch,
    opts: SeccompOptions,
) -> Result<Vec<u8>, String> {
    let denied = arch.denied_syscalls();
    if denied.len() > 245 {
        return Err("Too many syscalls for single-byte BPF jump offsets".into());
    }

    let mut insns = vec![
        SockFilter::new(BPF_LD_W_ABS, 0, 0, 4), // A = seccomp_data.arch
        SockFilter::new(BPF_JMP_JEQ_K, 1, 0, arch.audit_arch()),
        SockFilter::new(BPF_RET_K, 0, 0, SCMP_ACT_KILL),
        SockFilter::new(BPF_LD_W_ABS, 0, 0, 0), // A = seccomp_data.nr
    ];

    let mut checks: Vec<(u16, u32)> = Vec::with_capacity(denied.len() + 1);

    // Inspect clone's flags so ordinary fork/thread creation remains available.
    // Return ALLOW immediately for non-namespace clone so A = args[0] never
    // leaks into subsequent syscall-number checks (clone3, ioctl, socket, x32, denied table).
    // clone3's flags are behind a userspace pointer, so ENOSYS deliberately
    // asks libc to use the inspectable clone fallback.
    // Block terminal injection ioctls (TIOCSTI / TIOCLINUX) with EPERM.
    // Restrict socket() domains to AF_UNIX, AF_INET, AF_INET6, and AF_NETLINK
    // (or AF_UNIX and AF_NETLINK only when opts.block_inet_sockets is enabled).
    let mut special_insns = vec![
        SockFilter::new(BPF_JMP_JEQ_K, 0, 4, arch.clone_syscall()),
        SockFilter::new(BPF_LD_W_ABS, 0, 0, SECCOMP_DATA_ARGS_OFFSET),
        SockFilter::new(BPF_JMP_JSET_K, 0, 1, CLONE_NAMESPACE_FLAGS),
        SockFilter::new(BPF_RET_K, 0, 0, SCMP_ACT_ERRNO_EPERM),
        SockFilter::new(BPF_RET_K, 0, 0, SCMP_ACT_ALLOW),
        SockFilter::new(BPF_JMP_JEQ_K, 0, 1, 435), // clone3 on x86_64 and aarch64
        SockFilter::new(BPF_RET_K, 0, 0, SCMP_ACT_ERRNO_ENOSYS),
        SockFilter::new(BPF_JMP_JEQ_K, 0, 5, arch.ioctl_syscall()),
        SockFilter::new(BPF_LD_W_ABS, 0, 0, SECCOMP_DATA_ARG1_OFFSET),
        SockFilter::new(BPF_JMP_JEQ_K, 1, 0, IOCTL_TIOCSTI),
        SockFilter::new(BPF_JMP_JEQ_K, 0, 1, IOCTL_TIOCLINUX),
        SockFilter::new(BPF_RET_K, 0, 0, SCMP_ACT_ERRNO_EPERM),
        SockFilter::new(BPF_RET_K, 0, 0, SCMP_ACT_ALLOW),
    ];
    if opts.block_inet_sockets {
        special_insns.extend_from_slice(&[
            SockFilter::new(BPF_JMP_JEQ_K, 0, 5, arch.socket_syscall()),
            SockFilter::new(BPF_LD_W_ABS, 0, 0, SECCOMP_DATA_ARGS_OFFSET),
            SockFilter::new(BPF_JMP_JEQ_K, 2, 0, AF_UNIX),
            SockFilter::new(BPF_JMP_JEQ_K, 1, 0, AF_NETLINK),
            SockFilter::new(BPF_RET_K, 0, 0, SCMP_ACT_ERRNO_EPERM),
            SockFilter::new(BPF_RET_K, 0, 0, SCMP_ACT_ALLOW),
        ]);
    } else {
        special_insns.extend_from_slice(&[
            SockFilter::new(BPF_JMP_JEQ_K, 0, 7, arch.socket_syscall()),
            SockFilter::new(BPF_LD_W_ABS, 0, 0, SECCOMP_DATA_ARGS_OFFSET),
            SockFilter::new(BPF_JMP_JEQ_K, 4, 0, AF_UNIX),
            SockFilter::new(BPF_JMP_JEQ_K, 3, 0, AF_INET),
            SockFilter::new(BPF_JMP_JEQ_K, 2, 0, AF_INET6),
            SockFilter::new(BPF_JMP_JEQ_K, 1, 0, AF_NETLINK),
            SockFilter::new(BPF_RET_K, 0, 0, SCMP_ACT_ERRNO_EPERM),
            SockFilter::new(BPF_RET_K, 0, 0, SCMP_ACT_ALLOW),
        ]);
    }

    if arch == TargetArch::X86_64 {
        // Allow the syscall-skip sentinel and block the x32 ABI.
        let skip_to_allow = u8::try_from(special_insns.len() + denied.len() + 1)
            .map_err(|_| "Jump offset overflow in Seccomp BPF".to_string())?;
        insns.push(SockFilter::new(
            BPF_JMP_JEQ_K,
            skip_to_allow,
            0,
            SYSCALL_SKIP_NR,
        ));
        checks.push((BPF_JMP_JGE_K, X32_SYSCALL_BIT));
    }

    insns.extend_from_slice(&special_insns);

    for &nr in denied {
        checks.push((BPF_JMP_JEQ_K, nr));
    }

    let total_checks = checks.len();
    for (idx, (op, val)) in checks.into_iter().enumerate() {
        let remaining_checks = total_checks - idx - 1;
        let jt_to_deny = u8::try_from(remaining_checks + 1)
            .map_err(|_| "Jump offset overflow in Seccomp BPF".to_string())?;
        insns.push(SockFilter::new(op, jt_to_deny, 0, val));
    }

    insns.push(SockFilter::new(BPF_RET_K, 0, 0, SCMP_ACT_ALLOW));
    insns.push(SockFilter::new(BPF_RET_K, 0, 0, SCMP_ACT_ERRNO_EPERM));
    insns.push(SockFilter::new(BPF_RET_K, 0, 0, SCMP_ACT_ERRNO_ENOSYS));

    let mut bytes = Vec::with_capacity(insns.len() * 8);
    for insn in insns {
        bytes.extend_from_slice(&insn.to_le_bytes());
    }
    Ok(bytes)
}

#[cfg(test)]
pub fn write_current_arch_bpf(output_path: &Path) -> Result<(), String> {
    write_current_arch_bpf_with_options(output_path, SeccompOptions::default())
}

pub fn write_current_arch_bpf_with_options(
    output_path: &Path,
    opts: SeccompOptions,
) -> Result<(), String> {
    let arch = TargetArch::current()?;
    let bytes = build_bpf_for_arch_with_options(arch, opts)?;
    let parent = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            format!(
                "Seccomp BPF çıktısı geçerli bir üst dizin içermelidir: {}",
                output_path.display()
            )
        })?;
    sys::ensure_secure_dir(parent)
        .map_err(|e| format!("Seccomp dizini güvenli biçimde hazırlanamadı: {e}"))?;
    sys::write_secure_file(output_path, &bytes)
        .map_err(|e| format!("Seccomp BPF yazılamadı ({}): {e}", output_path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    fn decode_insns(bytes: &[u8]) -> Vec<SockFilter> {
        assert_eq!(bytes.len() % 8, 0);
        (0..bytes.len())
            .step_by(8)
            .map(|i| {
                let c = &bytes[i..i + 8];
                SockFilter {
                    code: u16::from_le_bytes([c[0], c[1]]),
                    jt: c[2],
                    jf: c[3],
                    k: u32::from_le_bytes([c[4], c[5], c[6], c[7]]),
                }
            })
            .collect()
    }

    fn eval_bpf(insns: &[SockFilter], arch_val: u32, nr: u32, arg0: u32, arg1: u32) -> u32 {
        let mut pc = 0usize;
        let mut acc = 0u32;
        for _step in 0..512 {
            let insn = insns[pc];
            match insn.code {
                BPF_LD_W_ABS => {
                    acc = match insn.k {
                        0 => nr,
                        4 => arch_val,
                        SECCOMP_DATA_ARGS_OFFSET => arg0,
                        SECCOMP_DATA_ARG1_OFFSET => arg1,
                        other => panic!("unexpected seccomp_data offset {other}"),
                    };
                    pc += 1;
                }
                BPF_JMP_JEQ_K => {
                    let jump = if acc == insn.k { insn.jt } else { insn.jf };
                    pc += 1 + usize::from(jump);
                }
                BPF_JMP_JGE_K => {
                    let jump = if acc >= insn.k { insn.jt } else { insn.jf };
                    pc += 1 + usize::from(jump);
                }
                BPF_JMP_JSET_K => {
                    let jump = if (acc & insn.k) != 0 {
                        insn.jt
                    } else {
                        insn.jf
                    };
                    pc += 1 + usize::from(jump);
                }
                BPF_RET_K => return insn.k,
                other => panic!("unexpected BPF opcode {other:#x}"),
            }
        }
        panic!("BPF program exceeded step budget");
    }

    #[test]
    fn builds_valid_bpf_for_both_arches() {
        for arch in [TargetArch::X86_64, TargetArch::Aarch64] {
            let bytes = build_bpf_for_arch(arch).expect("valid bpf");
            let insns = decode_insns(&bytes);
            assert!(insns.len() > 40);
            assert_eq!(insns[2].k, SCMP_ACT_KILL);
            assert_eq!(insns[insns.len() - 3].k, SCMP_ACT_ALLOW);
            assert_eq!(insns[insns.len() - 2].k, SCMP_ACT_ERRNO_EPERM);
            assert_eq!(insns[insns.len() - 1].k, SCMP_ACT_ERRNO_ENOSYS);

            for (pc, insn) in insns.iter().enumerate() {
                if matches!(insn.code, BPF_JMP_JEQ_K | BPF_JMP_JGE_K | BPF_JMP_JSET_K) {
                    let t = pc + 1 + usize::from(insn.jt);
                    assert!(t < insns.len(), "pc={pc} jump out of bounds ({t})");
                    let f = pc + 1 + usize::from(insn.jf);
                    assert!(f < insns.len(), "pc={pc} jump out of bounds ({f})");
                }
            }
        }
    }

    #[test]
    fn bpf_simulator_enforces_arch_clone_and_denylist_invariants() {
        const AUDIT_ARCH_I386: u32 = 0x4000_0003;
        const CLONE_IO_FLAG: u32 = 0x8000_0000;
        const CLONE_VM_THREAD_FLAGS: u32 = 0x003D_0F00;

        for (target, opposite_arch) in [
            (TargetArch::X86_64, AUDIT_ARCH_AARCH64),
            (TargetArch::Aarch64, AUDIT_ARCH_X86_64),
        ] {
            let insns = decode_insns(&build_bpf_for_arch(target).unwrap());
            let audit = target.audit_arch();
            let clone_nr = target.clone_syscall();

            // Fail-closed on mismatched architecture or 32-bit compat ABI
            assert_eq!(eval_bpf(&insns, opposite_arch, 0, 0, 0), SCMP_ACT_KILL);
            assert_eq!(eval_bpf(&insns, AUDIT_ARCH_I386, 1, 0, 0), SCMP_ACT_KILL);

            // clone with ordinary fork/thread flags or CLONE_IO (0x8000_0000) or flag values equal to denied nrs stays allowed
            assert_eq!(eval_bpf(&insns, audit, clone_nr, 17, 0), SCMP_ACT_ALLOW);
            assert_eq!(
                eval_bpf(&insns, audit, clone_nr, CLONE_VM_THREAD_FLAGS, 0),
                SCMP_ACT_ALLOW
            );
            assert_eq!(
                eval_bpf(&insns, audit, clone_nr, CLONE_IO_FLAG, 0),
                SCMP_ACT_ALLOW
            );
            assert_eq!(eval_bpf(&insns, audit, clone_nr, 272, 0), SCMP_ACT_ALLOW);

            // clone with any namespace flag fails with EPERM
            for shift in [7u32, 17, 25, 26, 27, 28, 29, 30] {
                assert_eq!(
                    eval_bpf(&insns, audit, clone_nr, 1u32 << shift, 0),
                    SCMP_ACT_ERRNO_EPERM
                );
            }

            // clone3 returns ENOSYS so libc falls back to inspectable clone()
            assert_eq!(eval_bpf(&insns, audit, 435, 0, 0), SCMP_ACT_ERRNO_ENOSYS);

            // ioctl blocks TIOCSTI and TIOCLINUX with EPERM while allowing normal ioctls (e.g. TCGETS)
            let ioctl_nr = target.ioctl_syscall();
            assert_eq!(
                eval_bpf(&insns, audit, ioctl_nr, 0, IOCTL_TIOCSTI),
                SCMP_ACT_ERRNO_EPERM
            );
            assert_eq!(
                eval_bpf(&insns, audit, ioctl_nr, 0, IOCTL_TIOCLINUX),
                SCMP_ACT_ERRNO_EPERM
            );
            assert_eq!(
                eval_bpf(&insns, audit, ioctl_nr, 0, 0x5401), // TCGETS
                SCMP_ACT_ALLOW
            );

            // socket() allows AF_UNIX, AF_INET, AF_INET6, AF_NETLINK and denies exotic domains
            let socket_nr = target.socket_syscall();
            for allowed_domain in [AF_UNIX, AF_INET, AF_INET6, AF_NETLINK] {
                assert_eq!(
                    eval_bpf(&insns, audit, socket_nr, allowed_domain, 0),
                    SCMP_ACT_ALLOW
                );
            }
            for denied_domain in [0u32, 17, 29, 30, 31, 39, 40] {
                // AF_UNSPEC, AF_PACKET, AF_CAN, AF_TIPC, AF_BLUETOOTH, AF_NFC, AF_VSOCK
                assert_eq!(
                    eval_bpf(&insns, audit, socket_nr, denied_domain, 0),
                    SCMP_ACT_ERRNO_EPERM
                );
            }

            // Every denied syscall fails with EPERM; regular syscalls succeed
            for &denied_nr in target.denied_syscalls() {
                assert_eq!(
                    eval_bpf(&insns, audit, denied_nr, 0, 0),
                    SCMP_ACT_ERRNO_EPERM
                );
            }
            for normal_nr in [0u32, 1, 3, 9, 39, 60] {
                if !target.denied_syscalls().contains(&normal_nr) {
                    assert_eq!(eval_bpf(&insns, audit, normal_nr, 0, 0), SCMP_ACT_ALLOW);
                }
            }
        }

        let x86_insns = decode_insns(&build_bpf_for_arch(TargetArch::X86_64).unwrap());
        assert_eq!(
            eval_bpf(&x86_insns, AUDIT_ARCH_X86_64, SYSCALL_SKIP_NR, 0, 0),
            SCMP_ACT_ALLOW
        );
        assert_eq!(
            eval_bpf(&x86_insns, AUDIT_ARCH_X86_64, X32_SYSCALL_BIT | 1, 0, 0),
            SCMP_ACT_ERRNO_EPERM
        );
    }

    #[test]
    fn no_duplicate_syscalls_in_tables() {
        for table in [&X86_64_DENIED_NRS[..], &AARCH64_DENIED_NRS[..]] {
            for win in table.windows(2) {
                assert!(win[0] < win[1], "unsorted or duplicate syscall: {win:?}");
            }
        }
        assert!(!X86_64_DENIED_NRS.contains(&41));
        assert!(!X86_64_DENIED_NRS.contains(&56));
        assert!(!X86_64_DENIED_NRS.contains(&435));
        assert!(!AARCH64_DENIED_NRS.contains(&198));
        assert!(!AARCH64_DENIED_NRS.contains(&220));
        assert!(!AARCH64_DENIED_NRS.contains(&435));
    }

    #[test]
    fn bwrap_enforces_rust_seccomp_bpf() {
        use std::os::unix::process::CommandExt;

        let require_bwrap = std::env::var_os("SAFEBOX_REQUIRE_SECCOMP_BWRAP").is_some();
        let Ok(probe) = Command::new("bwrap")
            .args([
                "--unshare-user",
                "--ro-bind",
                "/",
                "/",
                "--dev",
                "/dev",
                "--tmpfs",
                "/tmp",
                "--proc",
                "/proc",
                "/bin/true",
            ])
            .output()
        else {
            eprintln!("SKIPPED: bubblewrap unavailable");
            assert!(!require_bwrap, "CI requires a real Bubblewrap seccomp test");
            return;
        };
        if !probe.status.success() {
            eprintln!("SKIPPED: Bubblewrap/namespace probe unavailable");
            assert!(
                !require_bwrap,
                "CI requires working user namespaces and Bubblewrap"
            );
            return;
        }
        eprintln!(
            "SECURITY_TEST_EXECUTION: real Bubblewrap seccomp on {}",
            std::env::consts::ARCH
        );

        let dir = std::env::temp_dir().join(format!("safebox_rust_seccomp_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let bpf_path = dir.join("filter.bpf");
        write_current_arch_bpf(&bpf_path).unwrap();

        let bpf_file = fs::File::open(&bpf_path).unwrap();
        let bpf_raw_fd = std::os::unix::io::AsRawFd::as_raw_fd(&bpf_file);

        let guest_py = concat!(
            "import ctypes, errno, os, platform, shutil, subprocess, threading\n",
            "st = dict(line.split(':', 1) for line in open('/proc/self/status') if ':' in line)\n",
            "assert st['NoNewPrivs'].strip() == '1'\n",
            "assert st['Seccomp'].strip() == '2'\n",
            "pid = os.fork()\n",
            "if pid == 0: os._exit(0)\n",
            "assert os.waitpid(pid, 0)[1] == 0\n",
            "thread_done = []\n",
            "thread = threading.Thread(target=lambda: thread_done.append(True))\n",
            "thread.start(); thread.join(); assert thread_done == [True]\n",
            "subprocess.run(['/bin/true'], check=True)\n",
            "dbus_runner = shutil.which('dbus-run-session')\n",
            "assert dbus_runner, 'dbus-run-session is required for the seccomp integration test'\n",
            "subprocess.run([dbus_runner, '--', '/bin/sh', '-c', 'test -n \"$DBUS_SESSION_BUS_ADDRESS\"'], check=True)\n",
            "libc = ctypes.CDLL(None, use_errno=True)\n",
            "clone_nr = {'x86_64': 56, 'aarch64': 220}[platform.machine().lower()]\n",
            "for flag in (0x80, 0x20000, 0x02000000, 0x04000000, 0x08000000, 0x10000000, 0x20000000, 0x40000000):\n",
            "    ctypes.set_errno(0)\n",
            "    r = libc.syscall(clone_nr, flag, 0, 0, 0, 0, 0)\n",
            "    assert r == -1 and ctypes.get_errno() == errno.EPERM, ('clone namespace', hex(flag), r, ctypes.get_errno())\n",
            "ctypes.set_errno(0)\n",
            "r = libc.syscall(435, 0, 0)\n",
            "assert r == -1 and ctypes.get_errno() == errno.ENOSYS, ('clone3 fallback', r, ctypes.get_errno())\n",
            "ctypes.set_errno(0)\n",
            "r = libc.syscall(clone_nr, 0x80010100, 0, 0, 0, 0, 0)\n",
            "assert r == -1 and ctypes.get_errno() == errno.EINVAL, ('CLONE_IO non-ns clone reached kernel', r, ctypes.get_errno())\n",
            "nrs = {'x86_64': [135, 272, 312, 321, 323, 246, 250, 425, 438, 448, 101], 'aarch64': [92, 97, 272, 280, 282, 104, 219, 425, 438, 448, 117]}[platform.machine().lower()]\n",
            "for nr in nrs:\n",
            "    ctypes.set_errno(0)\n",
            "    r = libc.syscall(nr, 0, 0, 0, 0, 0, 0)\n",
            "    assert r == -1 and ctypes.get_errno() == errno.EPERM, (nr, r, ctypes.get_errno())\n",
            "import socket\n",
            "for allowed_fam in (socket.AF_UNIX, socket.AF_INET, socket.AF_INET6, socket.AF_NETLINK):\n",
            "    s = socket.socket(allowed_fam, socket.SOCK_DGRAM)\n",
            "    s.close()\n",
            "sock_nr = {'x86_64': 41, 'aarch64': 198}[platform.machine().lower()]\n",
            "for fam in (17, 29, 30, 31, 40):\n",
            "    ctypes.set_errno(0)\n",
            "    r = libc.syscall(sock_nr, fam, 1, 0)\n",
            "    assert r == -1 and ctypes.get_errno() == errno.EPERM, ('socket domain', fam, r, ctypes.get_errno())\n",
            "ioctl_nr = {'x86_64': 16, 'aarch64': 29}[platform.machine().lower()]\n",
            "for req in (0x5412, 0x541C):\n",
            "    ctypes.set_errno(0)\n",
            "    r = libc.syscall(ioctl_nr, 0, req, 0)\n",
            "    assert r == -1 and ctypes.get_errno() == errno.EPERM, ('ioctl terminal injection', hex(req), r, ctypes.get_errno())\n",
            "print('RUST_SECCOMP_OK: fork, thread, subprocess, clone flags, clone3 fallback, ioctl, socket domains')\n"
        );

        let mut cmd = Command::new("bwrap");
        cmd.args([
            "--unshare-user",
            "--unshare-pid",
            "--unshare-uts",
            "--unshare-ipc",
            "--unshare-net",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--proc",
            "/proc",
            "--seccomp",
            "7",
            "python3",
            "-c",
            guest_py,
        ]);
        unsafe {
            cmd.pre_exec(move || crate::sys::place_inheritable_fd(bpf_raw_fd, 7));
        }

        let out = cmd.output().unwrap();
        drop(bpf_file);
        let _ = fs::remove_dir_all(&dir);
        assert!(
            out.status.success(),
            "bwrap failed: stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("RUST_SECCOMP_OK"));
    }

    #[test]
    fn write_current_arch_bpf_enforces_0600_and_rejects_symlinks_and_fifos() {
        use std::os::unix::fs::symlink;

        let tmp = std::env::temp_dir().join(format!("safebox_core_sec_bpf_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let rt_dir = tmp.join("safebox");
        fs::create_dir_all(&rt_dir).unwrap();
        fs::set_permissions(&rt_dir, fs::Permissions::from_mode(0o755)).unwrap();

        let bpf_path = rt_dir.join("safebox-seccomp.bpf");
        write_current_arch_bpf(&bpf_path).unwrap();
        assert_eq!(
            fs::symlink_metadata(&rt_dir).unwrap().permissions().mode() & 0o7777,
            0o700
        );
        assert_eq!(
            fs::symlink_metadata(&bpf_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o600
        );

        // Pre-existing permissive 0644 BPF file is tightened back to 0600
        fs::set_permissions(&bpf_path, fs::Permissions::from_mode(0o644)).unwrap();
        write_current_arch_bpf(&bpf_path).unwrap();
        assert_eq!(
            fs::symlink_metadata(&bpf_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o600
        );

        // Symlink BPF target is rejected without overwriting target
        let target = tmp.join("victim.bpf");
        fs::write(&target, b"victim").unwrap();
        fs::remove_file(&bpf_path).unwrap();
        symlink(&target, &bpf_path).unwrap();
        assert!(write_current_arch_bpf(&bpf_path).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"victim");

        // Symlink parent directory is rejected
        let sym_parent = tmp.join("sym_parent");
        symlink(&rt_dir, &sym_parent).unwrap();
        assert!(write_current_arch_bpf(&sym_parent.join("filter.bpf")).is_err());

        // FIFO target is rejected without blocking
        fs::remove_file(&bpf_path).unwrap();
        let st = Command::new("mkfifo")
            .arg(&bpf_path)
            .status()
            .expect("mkfifo runs");
        assert!(st.success());
        assert!(write_current_arch_bpf(&bpf_path).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn strict_seccomp_blocks_inet_sockets_while_keeping_unix_netlink_and_sudo_syscalls() {
        for arch in [TargetArch::X86_64, TargetArch::Aarch64] {
            let bytes = build_bpf_for_arch_with_options(
                arch,
                SeccompOptions {
                    block_inet_sockets: true,
                },
            )
            .expect("valid strict bpf");
            let insns = decode_insns(&bytes);
            let audit = arch.audit_arch();
            let sock_nr = arch.socket_syscall();

            // AF_UNIX and AF_NETLINK remain allowed
            assert_eq!(eval_bpf(&insns, audit, sock_nr, AF_UNIX, 0), SCMP_ACT_ALLOW);
            assert_eq!(
                eval_bpf(&insns, audit, sock_nr, AF_NETLINK, 0),
                SCMP_ACT_ALLOW
            );
            // AF_INET and AF_INET6 are denied with EPERM (including localhost/127.0.0.1)
            assert_eq!(
                eval_bpf(&insns, audit, sock_nr, AF_INET, 0),
                SCMP_ACT_ERRNO_EPERM
            );
            assert_eq!(
                eval_bpf(&insns, audit, sock_nr, AF_INET6, 0),
                SCMP_ACT_ERRNO_EPERM
            );
            // setuid/setgid/chown remain allowed for experimental_sudo / Dev profile
            let sudo_syscalls: &[u32] = match arch {
                TargetArch::X86_64 => &[92, 105, 106, 117, 119], // chown, setuid, setgid, setresuid, setresgid
                TargetArch::Aarch64 => &[54, 144, 146, 147, 149], // fchownat, setgid, setuid, setresuid, setresgid
            };
            for &nr in sudo_syscalls {
                assert_eq!(
                    eval_bpf(&insns, audit, nr, 0, 0),
                    SCMP_ACT_ALLOW,
                    "syscall {nr} must remain allowed in strict seccomp"
                );
            }
        }
    }
}
