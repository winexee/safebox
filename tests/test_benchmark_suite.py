import json
import os
import re
import sys
import tempfile
import unittest

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
BENCH_DIR = os.path.join(REPO_ROOT, "scripts/benchmark")
if BENCH_DIR not in sys.path:
    sys.path.insert(0, BENCH_DIR)

import bench_common  # noqa: E402
import compare_versions  # noqa: E402


class TestBenchmarkSuite(unittest.TestCase):
    def test_sanitize_masks_home_repo_and_tmp_paths(self):
        raw = {
            "path": "/home/alice/safebox/target/release/safebox-core",
            "nested": ["/home/bob/.config/safebox", "/tmp/sb_iso_123/run"],
            "rootfs": "/var/lib/safebox/rootfs",
            "keys": {"/home/charlie/file": "ok"},
        }
        cleaned = bench_common.sanitize_json(
            raw,
            repo_root="/home/alice/safebox",
            tmp_root="/tmp/sb_iso_123",
        )
        encoded = json.dumps(cleaned)
        self.assertIsNone(re.search(r"/home/[A-Za-z0-9._-]+", encoded))
        self.assertIn("<REPO>/target/release/safebox-core", cleaned["path"])
        self.assertIn("<HOME>/.config/safebox", cleaned["nested"][0])
        self.assertIn("<TMP_BENCH>/run", cleaned["nested"][1])
        self.assertEqual(cleaned["rootfs"], "/var/lib/safebox/rootfs")
        self.assertIn("<HOME>/file", cleaned["keys"])

    def test_read_mem_kib_and_cpu_ticks_return_none_for_invalid_pid(self):
        self.assertEqual(bench_common.read_mem_kib(999999999), (None, None))
        self.assertIsNone(bench_common.read_cpu_ticks(999999999))
        rss, _pss = bench_common.read_mem_kib(os.getpid())
        self.assertIsNotNone(rss)
        self.assertGreater(rss, 0)

    def test_build_isolated_env_does_not_use_real_home(self):
        with tempfile.TemporaryDirectory() as td:
            env = bench_common.build_isolated_env(td, bin_dir="/tmp", share_dir=REPO_ROOT)
            self.assertEqual(env["HOME"], td)
            self.assertEqual(env["XDG_CONFIG_HOME"], os.path.join(td, "config"))
            self.assertEqual(env["XDG_DATA_HOME"], os.path.join(td, "data"))
            self.assertEqual(env["XDG_RUNTIME_DIR"], os.path.join(td, "run"))
            self.assertTrue(os.path.isdir(env["XDG_RUNTIME_DIR"]))

    def test_find_free_display_returns_display_string(self):
        disp = bench_common.find_free_display(70, 99)
        self.assertRegex(disp, r"^:\d+$")

    def test_summarize_samples_stats_never_fabricate_zero(self):
        empty = bench_common.summarize_samples([])
        self.assertEqual(empty["count"], 0)
        for key in ("mean", "median", "p95", "min", "max"):
            self.assertIsNone(empty[key])

        single = bench_common.summarize_samples([42.0, None])
        self.assertEqual(single["count"], 1)
        self.assertEqual(single["mean"], 42.0)
        self.assertEqual(single["median"], 42.0)
        self.assertIsNone(single["p95"])

        five = bench_common.summarize_samples([10, 20, 30, 40, 50])
        self.assertEqual(five["count"], 5)
        self.assertEqual(five["mean"], 30.0)
        self.assertEqual(five["median"], 30.0)
        self.assertEqual(five["p95"], 48.0)
        self.assertEqual(five["min"], 10.0)
        self.assertEqual(five["max"], 50.0)

    def test_compare_missing_old_baseline_never_uses_zero(self):
        new_summary = {
            "metadata": {
                "ubuntu_version": "Ubuntu 24.04 LTS",
                "resolution": "1280x800",
                "duration_s": 6.0,
                "desktop": "cinnamon",
                "mode": "rootfs",
                "net": False,
            },
            "disk_live": {
                "measured": True,
                "total_allocated_bytes": 1249 * 1048576,
                "package_count": 650,
            },
            "heartbeat_check": {
                "engine_heartbeat_exists": True,
                "engine_heartbeat_advanced": True,
                "desktop_heartbeat_exists": True,
                "desktop_heartbeat_advanced": True,
            },
            "scenarios": {
                "gui_idle": {
                    "scenario": "gui_idle",
                    "measured": True,
                    "rss_kib": 81920,
                    "pss_kib": 40960,
                    "cpu_percent": 0.25,
                    "polling": {
                        "active_poll_interval_s": 2,
                        "idle_poll_interval_s": 10,
                        "adaptive_verified": True,
                    },
                },
                "cinnamon_boot": {
                    "scenario": "cinnamon_boot",
                    "measured": True,
                    "session_ready_ms": 2100.0,
                },
                "cinnamon_idle": {
                    "scenario": "cinnamon_idle",
                    "measured": True,
                    "cgroup": {"memory_current_bytes": 320 * 1048576, "cpu_percent": 1.2},
                },
                "nemo_open": {"scenario": "nemo_open", "measured": False, "reason": "skipped"},
            },
        }
        payload, md = compare_versions.build_comparison(
            old_summary=None,
            new_summary=new_summary,
            old_label="Önceki sürüm",
            new_label="Yeni sürüm",
            old_missing_reason="gerçek ölçüm yok",
        )
        self.assertFalse(payload["old_measured"])
        for row in payload["summary"]:
            self.assertIsNone(row["old"])
            self.assertIsNone(row["delta"])
        for required_row in [
            "| RootFS boyutu |",
            "| Paket sayısı |",
            "| Boşta RAM |",
            "| Cinnamon RAM |",
            "| Boşta CPU |",
            "| Açılış süresi |",
        ]:
            self.assertIn(required_row, md)
        self.assertIn("Ölçülmedi (gerçek ölçüm yok)", md)
        self.assertIsNone(re.search(r"(?<![0-9])0\.00 MiB", md))
        self.assertIn("hazır 2100.0 ms", md)
        self.assertIsNone(re.search(r"/home/[A-Za-z0-9._-]+", md))

    def test_compare_both_versions_computes_exact_deltas_and_warns_mismatch(self):
        old_s = {
            "metadata": {"ubuntu_version": "Ubuntu 24.04 LTS", "resolution": "1024x768", "duration_s": 6.0, "desktop": "cinnamon", "mode": "rootfs", "net": False},
            "disk_live": {"measured": True, "total_allocated_bytes": 1400 * 1048576, "package_count": 700},
            "scenarios": {
                "gui_idle": {"scenario": "gui_idle", "measured": True, "rss_kib": 102400, "cpu_percent": 0.5},
                "cinnamon_boot": {"scenario": "cinnamon_boot", "measured": True, "session_ready_ms": 3000.0},
                "cinnamon_idle": {"scenario": "cinnamon_idle", "measured": True, "cgroup": {"memory_current_bytes": 400 * 1048576, "cpu_percent": 2.0}},
            },
        }
        new_s = {
            "metadata": {"ubuntu_version": "Ubuntu 24.04 LTS", "resolution": "1280x800", "duration_s": 6.0, "desktop": "cinnamon", "mode": "rootfs", "net": False},
            "disk_live": {"measured": True, "total_allocated_bytes": 1200 * 1048576, "package_count": 660},
            "scenarios": {
                "gui_idle": {"scenario": "gui_idle", "measured": True, "rss_kib": 81920, "cpu_percent": 0.2},
                "cinnamon_boot": {"scenario": "cinnamon_boot", "measured": True, "session_ready_ms": 2000.0},
                "cinnamon_idle": {"scenario": "cinnamon_idle", "measured": True, "cgroup": {"memory_current_bytes": 300 * 1048576, "cpu_percent": 1.0}},
            },
        }
        payload, md = compare_versions.build_comparison(old_s, new_s, "Old", "New")
        self.assertTrue(payload["old_measured"])
        self.assertTrue(any("Ekran çözünürlüğü" in w for w in payload["condition_warnings"]))
        by_key = {row["key"]: row for row in payload["summary"]}
        self.assertEqual(by_key["rootfs_size_mib"]["delta"], -200.0)
        self.assertEqual(by_key["package_count"]["delta"], -40)
        self.assertEqual(by_key["gui_idle_rss_mib"]["delta"], -20.0)
        self.assertEqual(by_key["cinnamon_idle_mem_mib"]["delta"], -100.0)
        self.assertEqual(by_key["idle_cpu_percent"]["delta"], -1.0)
        self.assertEqual(by_key["session_ready_ms"]["delta"], -1000.0)
        self.assertIn("-200.00 MiB", md)
        self.assertIn("-40", md)


if __name__ == "__main__":
    unittest.main()
