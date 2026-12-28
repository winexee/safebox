//! SafeBox Enterprise Hardened Engine (Rust implementation).

mod config;
mod display;
mod import_file;
mod lifecycle;
mod mock;
mod mounts;
mod quarantine;
mod rootfs_mgmt;
mod seccomp;
mod sys;
mod telemetry;

use std::env;
use std::process;

use config::{parse_args, CliAction, RuntimePaths, VERSION};
use lifecycle::{
    ensure_runtime_dirs, exec_bwrap_bridge, log_early_error, run_engine, stop_active_sandbox,
};
use rootfs_mgmt::run_rootfs_command;
use telemetry::run_status;

fn print_help() {
    safe_println!(
        "SafeBox Engine v{VERSION}\n\
         Kullanım:\n\
         \x20 safebox-core [SEÇENEKLER] [RAM_GB] [CPU_CORES] [RESOLUTION] [SHARE] [AUDIO] [NET] [SECCOMP]\n\
         \x20 safebox-core status [--json] [--rootfs <YOL>]\n\
         \x20 safebox-core rootfs <info|verify|clean-cache|rollback> [--json] [--rootfs <YOL>]\n\
         \x20 safebox-core stop     Çalışan SafeBox oturumunu durdur\n\
         Seçenekler:\n\
         \x20 --mode <host|rootfs> Varsayılan host modu veya izole RootFS modu\n\
         \x20 --desktop <ad>      auto, openbox, icewm veya xfce (varsayılan: xfce)\n\
         \x20 --display-backend <x11|wayland> Görüntüleme arka ucu (varsayılan: x11 / Xephyr)\n\
         \x20 --ram-mb <MB>       Bellek sınırı (MB cinsinden, 256-1048576)\n\
         \x20 --fullscreen        Xephyr penceresini tam ekran başlat\n\
         \x20 --import-file <yol> Bir veya daha fazla dosyanın salt okunur, geçici kopyasını aktar (tekrarlanabilir, dosya başına en fazla 256 MiB)\n\
         \x20 --experimental-writable Geçici yazılabilir sistem katmanı (OverlayFS, yalnızca rootfs modu, kapanınca sıfırlanır)\n\
         \x20 --experimental-sudo Deneysel yükseltilmiş yetki / uid=0 (yalnızca rootfs modu)\n\
         \x20 --pids-max <N>      Cgroup v2 süreç sınırı (64-65536, varsayılan: 1536)\n\
         \x20 --disable-swap      Cgroup v2 swap kullanımını kapat (MemorySwapMax=0, varsayılan)\n\
         \x20 --allow-swap        Cgroup v2 swap kısıtını kaldır\n\
         \x20 --strict-seccomp    Ağ kapalıyken AF_INET/AF_INET6 (localhost dahil) soketlerini de engelle\n\
         \x20 --identity-mask     Rastgele hostname (safebox-<hex>), TZ=UTC ve C.UTF-8 uygula\n\
         \x20 --quarantine-export Kontrollü çıkış/karantina klasörü (/home/safebox/Karantina-Cikis -> ~/SafeBox-Karantina, 0600/non-exec)\n\
         \x20 --landlock          Guest tarafında isteğe bağlı Landlock LSM kilidi (zarif geri düşüşlü)\n\
         \x20 --non-dumpable      Guest oturumunda PR_SET_DUMPABLE=0 uygula (ptrace/core dump koruması)\n\
         \x20 --rootfs <YOL>      Varsayılan /var/lib/safebox/rootfs yerine özel RootFS yolu kullan (test amaçlı)\n\
         \x20 --share-dir <YOL>   Varsayılan paylaşım/varlık dizini yerine özel dizin kullan\n\
         \x20 -h, --help          Yardım metnini göster\n\
         \x20 -V, --version       Sürüm bilgisini göster"
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let exit_code = match parse_args(&args) {
        Ok(CliAction::Help) => {
            print_help();
            sys::EXIT_OK
        }
        Ok(CliAction::Version) => {
            safe_println!("safebox-core {VERSION}");
            sys::EXIT_OK
        }
        Ok(CliAction::Status { json, rootfs }) => run_status(json, &rootfs),
        Ok(CliAction::Rootfs {
            action,
            json,
            rootfs,
        }) => run_rootfs_command(action, json, &rootfs),
        Ok(CliAction::Stop) => stop_active_sandbox(&RuntimePaths::from_env()),
        Ok(CliAction::ExecBwrap {
            bwrap_json,
            seccomp_bpf,
            multi_uid,
            cmd,
            fallback_cmd,
        }) => exec_bwrap_bridge(
            &bwrap_json,
            seccomp_bpf.as_deref(),
            multi_uid,
            &cmd,
            fallback_cmd.as_deref(),
        ),
        Ok(CliAction::Run(cfg)) => run_engine(cfg),
        Err(err_msg) => {
            let paths = RuntimePaths::from_env();
            if let Err(dir_err) = ensure_runtime_dirs(&paths) {
                safe_eprintln!("{err_msg}");
                safe_eprintln!("[HATA] Çalışma dizinleri hazırlanamadı: {dir_err}");
            } else {
                log_early_error(&paths.engine_log, &err_msg);
            }
            sys::EXIT_INVALID_ARGS
        }
    };
    process::exit(exit_code);
}
