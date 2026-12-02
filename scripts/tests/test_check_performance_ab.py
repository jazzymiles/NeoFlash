import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock


SCRIPT = Path(__file__).resolve().parents[1] / "check-performance-ab.py"
SPEC = importlib.util.spec_from_file_location("check_performance_ab", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class PerformanceAbTests(unittest.TestCase):
    def write_report(
        self,
        root: Path,
        name: str,
        values: dict[str, float],
        *,
        platform: str = "linux",
    ) -> Path:
        path = root / f"{name}.json"
        results = [
            {
                "suite": suite,
                "frames": MODULE.EXPECTED_FRAMES,
                "rawCpuMsPerFrame": value,
                "snapshotsPerFrame": 1.0,
                "draws": 500,
                "node": MODULE.EXPECTED_NODE,
                "platform": platform,
                "arch": "x64",
            }
            for suite, value in sorted(values.items())
        ]
        path.write_text(
            json.dumps(
                {
                    "schema": 1,
                    "mode": "report",
                    "node": MODULE.EXPECTED_NODE,
                    "platform": platform,
                    "arch": "x64",
                    "sample_count": MODULE.EXPECTED_SAMPLE_COUNT,
                    "frames_per_sample": MODULE.EXPECTED_FRAMES,
                    "warmup_frames": MODULE.EXPECTED_WARMUP_FRAMES,
                    "results": results,
                }
            ),
            encoding="utf-8",
        )
        return path

    def reports(self, root: Path, ratios: list[float]):
        baseline = []
        current = []
        baseline_values = {
            suite: 1.0 + index / 10.0
            for index, suite in enumerate(sorted(MODULE.EXPECTED_SUITES))
        }
        for index, ratio in enumerate(ratios):
            baseline.append(
                self.write_report(root, f"baseline-{index}", baseline_values)
            )
            current.append(
                self.write_report(
                    root,
                    f"current-{index}",
                    {suite: value * ratio for suite, value in baseline_values.items()},
                )
            )
        return current, baseline

    def test_six_balanced_pairs_pass_below_five_percent(self):
        with tempfile.TemporaryDirectory() as temp:
            current, baseline = self.reports(
                Path(temp), [1.01, 1.02, 1.00, 1.03, 1.01, 1.00]
            )
            summary = MODULE.compare_reports(current, baseline)
        self.assertEqual(summary["pair_count"], MODULE.PAIR_COUNT)
        self.assertFalse(summary["failures"])
        self.assertLess(summary["suites"][0]["geometric_mean"], 1.05)

    def test_sustained_regression_fails_without_dropping_a_pair(self):
        with tempfile.TemporaryDirectory() as temp:
            current, baseline = self.reports(Path(temp), [1.08] * MODULE.PAIR_COUNT)
            with self.assertRaisesRegex(MODULE.PerformanceGateError, "sustained regression"):
                MODULE.compare_reports(current, baseline)

    def test_excessive_ratio_dispersion_is_inconclusive_failure(self):
        with tempfile.TemporaryDirectory() as temp:
            current, baseline = self.reports(
                Path(temp), [0.8, 1.2, 0.8, 1.2, 1.0, 1.0]
            )
            with self.assertRaisesRegex(MODULE.PerformanceGateError, "inconclusive dispersion"):
                MODULE.compare_reports(current, baseline)

    def test_suite_inventory_mismatch_fails_closed(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            current, baseline = self.reports(root, [1.0] * MODULE.PAIR_COUNT)
            mismatched = json.loads(current[2].read_text(encoding="utf-8"))
            mismatched["results"].pop()
            current[2].write_text(json.dumps(mismatched), encoding="utf-8")
            with self.assertRaisesRegex(MODULE.PerformanceGateError, "suite inventory changed"):
                MODULE.compare_reports(current, baseline)

    def test_shared_suite_omission_still_fails_required_inventory(self):
        with tempfile.TemporaryDirectory() as temp:
            current, baseline = self.reports(Path(temp), [1.0] * MODULE.PAIR_COUNT)
            for path in current + baseline:
                report = json.loads(path.read_text(encoding="utf-8"))
                report["results"].pop()
                path.write_text(json.dumps(report), encoding="utf-8")
            with self.assertRaisesRegex(MODULE.PerformanceGateError, "required 14 suites"):
                MODULE.compare_reports(current, baseline)

    def test_report_mode_mismatch_fails_closed(self):
        with tempfile.TemporaryDirectory() as temp:
            current, baseline = self.reports(Path(temp), [1.0] * MODULE.PAIR_COUNT)
            mismatched = json.loads(current[0].read_text(encoding="utf-8"))
            mismatched["mode"] = "functional"
            current[0].write_text(json.dumps(mismatched), encoding="utf-8")
            with self.assertRaisesRegex(MODULE.PerformanceGateError, "report mode"):
                MODULE.compare_reports(current, baseline)

    def test_functional_counter_mismatch_fails_closed(self):
        with tempfile.TemporaryDirectory() as temp:
            current, baseline = self.reports(Path(temp), [1.0] * MODULE.PAIR_COUNT)
            mismatched = json.loads(current[1].read_text(encoding="utf-8"))
            mismatched["results"][0]["draws"] += 1
            current[1].write_text(json.dumps(mismatched), encoding="utf-8")
            with self.assertRaisesRegex(MODULE.PerformanceGateError, "draw coverage changed"):
                MODULE.compare_reports(current, baseline)

    def test_pair_sequence_is_symmetric_and_complete(self):
        self.assertEqual(MODULE.PAIR_COUNT % 2, 0)
        self.assertEqual(len(MODULE.PAIR_SEQUENCE), 2 * MODULE.PAIR_COUNT)
        first_slots = {"current": 0, "baseline": 0}
        seen = set()
        for pair_index in range(MODULE.PAIR_COUNT):
            pair_entries = [
                label for label, idx in MODULE.PAIR_SEQUENCE if idx == pair_index
            ]
            self.assertEqual(sorted(pair_entries), ["baseline", "current"])
            first_slots[pair_entries[0]] += 1
            for label in pair_entries:
                seen.add((label, pair_index))
        self.assertEqual(len(seen), 2 * MODULE.PAIR_COUNT)
        self.assertEqual(first_slots["current"], MODULE.PAIR_COUNT // 2)
        self.assertEqual(first_slots["baseline"], MODULE.PAIR_COUNT // 2)

    def test_single_suite_validation_and_pair_assembly_fail_closed(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            per_suite = []
            for suite in sorted(MODULE.EXPECTED_SUITES):
                p = self.write_report(root, f"one-{suite}", {suite: 1.5})
                per_suite.append(
                    MODULE._load_report(p, expected_suites=frozenset({suite}))
                )
            with self.assertRaisesRegex(MODULE.PerformanceGateError, "suite inventory"):
                MODULE._load_report(
                    root / "one-snake-as2.json",
                    expected_suites=frozenset({"tetris-as2"}),
                )
            assembled = root / "assembled.json"
            MODULE._write_assembled_pair_report(
                assembled, label="current-pair-1", suite_reports=per_suite
            )
            loaded = MODULE._load_report(assembled)
            self.assertEqual(set(MODULE._suite_map(loaded, assembled)), MODULE.EXPECTED_SUITES)

            mismatch_p = self.write_report(
                root, "mismatch", {"tetris-as2": 1.5}, platform="darwin"
            )
            bad_reports = per_suite[:-1] + [
                MODULE._load_report(mismatch_p, expected_suites=frozenset({"tetris-as2"}))
            ]
            with self.assertRaisesRegex(MODULE.PerformanceGateError, "host identity changed"):
                MODULE._write_assembled_pair_report(
                    root / "bad.json", label="current-pair-1", suite_reports=bad_reports
                )

    def test_dispersion_predicate_distinguishes_noisy_host_from_sustained_regression(self):
        # Clean sustained regression (e.g. 1.08x across all 6 pairs) is NOT inconclusive dispersion
        # and therefore never triggers a dispersion re-run.
        gmean, gstd, spread, _ = MODULE._suite_dispersion_stats(
            [{"rawCpuMsPerFrame": 1.08}] * MODULE.PAIR_COUNT,
            [{"rawCpuMsPerFrame": 1.00}] * MODULE.PAIR_COUNT,
        )
        self.assertAlmostEqual(gmean, 1.08)
        self.assertFalse(MODULE._is_inconclusive_dispersion(gstd, spread))

        # Single hosted-VM co-tenant / E-core spike (1.42x on one pair) IS inconclusive dispersion.
        _, noisy_gstd, noisy_spread, _ = MODULE._suite_dispersion_stats(
            [{"rawCpuMsPerFrame": v} for v in (1.00, 0.99, 1.42, 1.01, 1.00, 1.00)],
            [{"rawCpuMsPerFrame": 1.00}] * MODULE.PAIR_COUNT,
        )
        self.assertTrue(MODULE._is_inconclusive_dispersion(noisy_gstd, noisy_spread))

    def test_pair_first_labels_preserve_abba_balance_and_slice_divisibility(self):
        first_labels = MODULE._pair_first_labels()
        self.assertEqual(len(first_labels), MODULE.PAIR_COUNT)
        self.assertEqual(first_labels.count("current"), MODULE.PAIR_COUNT // 2)
        self.assertEqual(first_labels.count("baseline"), MODULE.PAIR_COUNT // 2)
        self.assertEqual(MODULE.EXPECTED_FRAMES % MODULE.INTERLEAVE_SLICE_FRAMES, 0)
        self.assertEqual(MODULE.EXPECTED_WARMUP_FRAMES % MODULE.INTERLEAVE_SLICE_FRAMES, 0)

    def _init_perf_fixture_repo(self, root: Path) -> tuple[str, str]:
        subprocess.run(["git", "init", "--quiet", str(root)], check=True)
        subprocess.run(
            ["git", "-C", str(root), "config", "user.email", "perf@neoflash.invalid"],
            check=True,
        )
        subprocess.run(
            ["git", "-C", str(root), "config", "user.name", "Perf Test"],
            check=True,
        )
        harness = root / "crates" / "neoflash-export" / "tests" / "games_script_export.rs"
        harness.parent.mkdir(parents=True, exist_ok=True)
        harness.write_text("// baseline harness\n", encoding="utf-8")
        (root / "web").mkdir(parents=True, exist_ok=True)
        (root / "web" / "as-intrinsics.js").write_text("// intrinsics\n", encoding="utf-8")
        for rel in MODULE.GAME_FIXTURES:
            path = root / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(json.dumps({"fixture": rel, "rev": 1}), encoding="utf-8")
        subprocess.run(["git", "-C", str(root), "add", "."], check=True)
        subprocess.run(
            ["git", "-C", str(root), "commit", "--quiet", "-m", "baseline"],
            check=True,
        )
        baseline_rev = subprocess.check_output(
            ["git", "-C", str(root), "rev-parse", "HEAD"], text=True
        ).strip()

        harness.write_text("// current committed harness\n", encoding="utf-8")
        subprocess.run(["git", "-C", str(root), "add", "."], check=True)
        subprocess.run(
            ["git", "-C", str(root), "commit", "--quiet", "-m", "current"],
            check=True,
        )
        current_rev = subprocess.check_output(
            ["git", "-C", str(root), "rev-parse", "HEAD"], text=True
        ).strip()
        return baseline_rev, current_rev

    def test_b17_capture_pre_run_inputs_tracks_dirty_tracked_files_and_hashes(self):
        with tempfile.TemporaryDirectory() as temp:
            repo = Path(temp) / "repo"
            repo.mkdir()
            _, current_rev = self._init_perf_fixture_repo(repo)
            (repo / "untracked-scratch.txt").write_text("ignored\n", encoding="utf-8")

            clean = MODULE._capture_pre_run_inputs(repo, git="git", env=os.environ.copy())
            self.assertEqual(clean["current_revision"], current_rev)
            self.assertFalse(clean["worktree_dirty"])
            self.assertEqual(len(clean["fixtures_sha256"]), len(MODULE.GAME_FIXTURES))

            # Modify a tracked fixture without committing -> worktree_dirty becomes True.
            snake = repo / "examples/games/snake-as2.nflash"
            snake.write_text('{"fixture":"dirty-snake"}\n', encoding="utf-8")
            dirty = MODULE._capture_pre_run_inputs(repo, git="git", env=os.environ.copy())
            self.assertEqual(dirty["current_revision"], current_rev)
            self.assertTrue(dirty["worktree_dirty"])
            self.assertEqual(
                dirty["fixtures_sha256"]["examples/games/snake-as2.nflash"],
                hashlib.sha256(b'{"fixture":"dirty-snake"}\n').hexdigest(),
            )

    def test_b17_compare_reports_validates_provenance_consistency(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            current, baseline = self.reports(root, [1.01] * MODULE.PAIR_COUNT)
            prov = {
                "current_revision": "a" * 40,
                "worktree_dirty": True,
                "harness_sha256": "b" * 64,
                "current_wasm_sha256": "c" * 64,
                "baseline_wasm_sha256": "d" * 64,
                "fixtures_sha256": {rel: "e" * 64 for rel in sorted(MODULE.GAME_FIXTURES)},
            }
            for path in current + baseline:
                payload = json.loads(path.read_text(encoding="utf-8"))
                payload.update(prov)
                path.write_text(json.dumps(payload), encoding="utf-8")

            summary = MODULE.compare_reports(current, baseline)
            for key, expected in prov.items():
                self.assertEqual(summary[key], expected)

            bad = json.loads(baseline[-1].read_text(encoding="utf-8"))
            bad["current_wasm_sha256"] = "f" * 64
            baseline[-1].write_text(json.dumps(bad), encoding="utf-8")
            with self.assertRaisesRegex(
                MODULE.PerformanceGateError, "provenance identity \\(current_wasm_sha256\\) changed"
            ):
                MODULE.compare_reports(current, baseline)

    def test_b17_run_gate_rebuilds_current_wasm_and_records_pre_run_provenance(self):
        with tempfile.TemporaryDirectory() as temp:
            repo = Path(temp) / "repo"
            repo.mkdir()
            baseline_rev, current_rev = self._init_perf_fixture_repo(repo)
            # Dirty a tracked file BEFORE run_gate so worktree_dirty=True is captured upfront.
            harness = repo / "crates/neoflash-export/tests/games_script_export.rs"
            dirty_harness_bytes = b"// dirty local harness under measurement\n"
            harness.write_bytes(dirty_harness_bytes)

            # Seed a STALE target/web-runtime that must NOT survive or be reused silently.
            stale_rt = repo / "target" / "web-runtime"
            stale_rt.mkdir(parents=True, exist_ok=True)
            stale_wasm = b"\x00asmSTALE_CURRENT_WASM"
            (stale_rt / "neoflash_web_bg.wasm").write_bytes(stale_wasm)
            (stale_rt / "neoflash_web.js").write_bytes(b"// stale js\n")

            fresh_current_wasm = b"\x00asmFRESH_CURRENT_WASM"
            fresh_baseline_wasm = b"\x00asmFRESH_BASELINE_WASM"
            events: list[str] = []
            real_check_output = subprocess.check_output
            real_run = MODULE._run

            def fake_tool(name: str) -> str:
                if name == "git":
                    return "git"
                return f"/mock/bin/{name}"

            def fake_check_output(cmd, *args, **kwargs):
                if cmd[0] == "/mock/bin/node" and cmd[1:] == ["--version"]:
                    return MODULE.EXPECTED_NODE + "\n"
                if cmd[0] == "git" and "rev-parse" in cmd:
                    events.append("git-rev-parse")
                if cmd[0] == "git" and "status" in cmd:
                    events.append("git-status")
                return real_check_output(cmd, *args, **kwargs)

            fixture_roots_seen: list[str] = []

            def fake_run(command, *, cwd, env, log_path, timeout_seconds=1200):
                exe = command[0]
                if exe == "git":
                    events.append(f"git-{command[1]}")
                    return real_run(
                        command,
                        cwd=cwd,
                        env=env,
                        log_path=log_path,
                        timeout_seconds=timeout_seconds,
                    )
                log_path.parent.mkdir(parents=True, exist_ok=True)
                log_path.write_text("mocked: " + " ".join(command) + "\n", encoding="utf-8")
                if exe == "/mock/bin/cargo" and command[1] == "build":
                    is_current = Path(cwd).resolve() == repo.resolve()
                    events.append(f"cargo-build-{'current' if is_current else 'baseline'}")
                    target_dir = Path(env["CARGO_TARGET_DIR"])
                    out_wasm = (
                        target_dir / "wasm32-unknown-unknown" / "release" / "neoflash_web.wasm"
                    )
                    out_wasm.parent.mkdir(parents=True, exist_ok=True)
                    out_wasm.write_bytes(
                        fresh_current_wasm if is_current else fresh_baseline_wasm
                    )
                    return
                if exe == "/mock/bin/wasm-bindgen":
                    out_dir = Path(command[command.index("--out-dir") + 1])
                    in_wasm = Path(command[-1])
                    raw = in_wasm.read_bytes()
                    (out_dir / "neoflash_web_bg.wasm").write_bytes(raw)
                    (out_dir / "neoflash_web.js").write_bytes(b"// fresh bindgen\n" + raw)
                    return
                if exe == "/mock/bin/cargo" and command[1] == "test":
                    fixture_roots_seen.append(env["NEOFLASH_PERF_FIXTURE_ROOT"])
                    prep_dir = Path(env["NEOFLASH_PERF_PREPARE_DIR"])
                    prep_dir.mkdir(parents=True, exist_ok=True)
                    (prep_dir / "run-perf-suite.mjs").write_text(
                        "// mock prepared suite\n", encoding="utf-8"
                    )
                    return
                if exe == "/mock/bin/node":
                    if "NEOFLASH_PERF_SUITE" in env:
                        slug = env["NEOFLASH_PERF_SUITE"]
                        for env_key, label_key in (
                            ("NEOFLASH_PERF_CURRENT_REPORT", "NEOFLASH_PERF_CURRENT_LABEL"),
                            ("NEOFLASH_PERF_BASELINE_REPORT", "NEOFLASH_PERF_BASELINE_LABEL"),
                        ):
                            out_path = Path(env[env_key])
                            payload = {
                                "schema": 1,
                                "mode": "report",
                                "label": env[label_key],
                                "node": MODULE.EXPECTED_NODE,
                                "platform": "darwin",
                                "arch": "arm64",
                                "sample_count": 1,
                                "frames_per_sample": MODULE.EXPECTED_FRAMES,
                                "warmup_frames": MODULE.EXPECTED_WARMUP_FRAMES,
                                "results": [
                                    {
                                        "suite": slug,
                                        "frames": MODULE.EXPECTED_FRAMES,
                                        "rawCpuMsPerFrame": 1.0,
                                        "snapshotsPerFrame": 1.0,
                                        "draws": 200,
                                        "node": MODULE.EXPECTED_NODE,
                                        "platform": "darwin",
                                        "arch": "arm64",
                                    }
                                ],
                            }
                            out_path.write_text(json.dumps(payload), encoding="utf-8")
                    return
                raise AssertionError(f"Unexpected command: {command}")

            with (
                mock.patch.object(MODULE, "BASELINE_REVISION", baseline_rev),
                mock.patch.object(MODULE, "_tool", side_effect=fake_tool),
                mock.patch.object(MODULE.subprocess, "check_output", side_effect=fake_check_output),
                mock.patch.object(MODULE, "_run", side_effect=fake_run),
            ):
                summary = MODULE.run_gate(repo)

            # Pre-run git capture happened strictly BEFORE git worktree creation & builds!
            self.assertEqual(events[:2], ["git-rev-parse", "git-status"])
            self.assertIn("cargo-build-current", events)
            self.assertIn("cargo-build-baseline", events)
            self.assertEqual(len(fixture_roots_seen), 2)
            self.assertEqual(fixture_roots_seen[0], fixture_roots_seen[1])
            self.assertNotEqual(Path(fixture_roots_seen[0]).resolve(), repo.resolve())

            expected_current_wasm_sha = hashlib.sha256(fresh_current_wasm).hexdigest()
            expected_baseline_wasm_sha = hashlib.sha256(fresh_baseline_wasm).hexdigest()
            self.assertNotEqual(
                expected_current_wasm_sha, hashlib.sha256(stale_wasm).hexdigest()
            )

            artifact_dir = repo / "target" / "artifacts" / "perf-ab"
            written_summary = json.loads(
                (artifact_dir / "summary.json").read_text(encoding="utf-8")
            )
            self.assertEqual(written_summary, summary)
            self.assertEqual(written_summary["current_revision"], current_rev)
            self.assertTrue(written_summary["worktree_dirty"])
            self.assertEqual(
                written_summary["harness_sha256"],
                hashlib.sha256(dirty_harness_bytes).hexdigest(),
            )
            self.assertEqual(written_summary["current_wasm_sha256"], expected_current_wasm_sha)
            self.assertEqual(written_summary["baseline_wasm_sha256"], expected_baseline_wasm_sha)
            self.assertEqual(len(written_summary["fixtures_sha256"]), len(MODULE.GAME_FIXTURES))

            pair_files = sorted(artifact_dir.glob("*-pair-*.json"))
            self.assertEqual(len(pair_files), 2 * MODULE.PAIR_COUNT)
            for pair_file in pair_files:
                pair_doc = json.loads(pair_file.read_text(encoding="utf-8"))
                for key in MODULE.PROVENANCE_KEYS:
                    self.assertEqual(pair_doc[key], written_summary[key], pair_file.name)


if __name__ == "__main__":
    unittest.main()
