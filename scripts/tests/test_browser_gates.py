"""Regression tests for HTML5 browser verification gates (B-16 and B-18)."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
AS_GATE = ROOT / "scripts" / "verify-as-publish-gate.mjs"
FIREFOX_GATE = ROOT / "scripts" / "verify-firefox-html5-gate.mjs"
BETA_MATRIX = ROOT / "scripts" / "verify-beta1-browser-matrix.mjs"


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


class BrowserGateTests(unittest.TestCase):
    def run_node_cli(
        self,
        script: Path,
        args: list[str],
        extra_env: dict[str, str] | None = None,
    ) -> subprocess.CompletedProcess[str]:
        env = os.environ.copy()
        if extra_env:
            env.update(extra_env)
        return subprocess.run(
            ["node", str(script), *args],
            cwd=ROOT,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )

    def run_node_eval(self, script_source: str) -> dict[str, object]:
        res = subprocess.run(
            ["node", "--input-type=module", "-e", script_source],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=True,
        )
        return json.loads(res.stdout.strip().splitlines()[-1])

    def test_b16_as_publish_gate_rejects_contradictory_flags_and_bad_concurrency(self):
        both = self.run_node_cli(AS_GATE, ["--http-only", "--file-only"])
        self.assertNotEqual(both.returncode, 0)
        self.assertIn("Cannot combine --http-only and --file-only", both.stderr)

        for bad_value in ("abc", "0", "-2", "1.5", "", "NaN"):
            proc = self.run_node_cli(
                AS_GATE,
                ["--http-only"],
                extra_env={"NEOFLASH_GATE_CONCURRENCY": bad_value},
            )
            self.assertNotEqual(proc.returncode, 0, bad_value)
            self.assertIn("NEOFLASH_GATE_CONCURRENCY", proc.stderr)

        bad_cli = self.run_node_cli(AS_GATE, ["--concurrency=0"])
        self.assertNotEqual(bad_cli.returncode, 0)
        self.assertIn("--concurrency", bad_cli.stderr)

    def test_b16_as_publish_gate_zero_jobs_and_empty_safari_cases(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fake_repo = root / "repo"
            (fake_repo / "scripts").mkdir(parents=True)
            (fake_repo / "target" / "web-runtime").mkdir(parents=True)
            (fake_repo / "target" / "web-runtime" / "neoflash_web.js").write_text(
                "// mock runtime\n", encoding="utf-8"
            )
            fake_script = fake_repo / "scripts" / "verify-as-publish-gate.mjs"
            fake_script.write_text(AS_GATE.read_text(encoding="utf-8"), encoding="utf-8")

            gate_dir = root / "gate-input"
            gate_dir.mkdir()
            (gate_dir / "manifest.json").write_text(
                json.dumps(
                    {
                        "tier": "test",
                        "cases": [
                            {
                                "id": "shared-only-case",
                                "group": "as3",
                                "language": "as3",
                                "levels": ["shared"],
                                "allowFileProtocol": False,
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )
            res = subprocess.run(
                [
                    "node",
                    str(fake_script),
                    f"--input-dir={gate_dir}",
                    "--file-only",
                ],
                cwd=fake_repo,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(res.returncode, 0)
            self.assertIn("0 browser jobs", res.stderr)

        payload = self.run_node_eval(
            f"""
            import {{
              parseArgs,
              resolveGateConcurrency,
              probeAndRunSafari,
            }} from {json.dumps(AS_GATE.as_uri())};
            const safari = await probeAndRunSafari('http://127.0.0.1:0', []);
            const concDefault = resolveGateConcurrency({{}});
            const concExplicit = resolveGateConcurrency({{ NEOFLASH_GATE_CONCURRENCY: '6' }});
            const parsed = parseArgs(['--http-only', '--concurrency=3']);
            console.log(JSON.stringify({{ safari, concDefault, concExplicit, parsed }}));
            """
        )
        self.assertEqual(
            payload["safari"],
            {"status": "skipped", "reason": "no Safari cases selected", "runs": []},
        )
        self.assertEqual(payload["concDefault"], 4)
        self.assertEqual(payload["concExplicit"], 6)
        self.assertEqual(payload["parsed"]["concurrency"], 3)

    def test_b16_firefox_gate_rejects_unmatched_filter_and_contradictory_flags(self):
        unmatched = self.run_node_cli(
            FIREFOX_GATE,
            ["--quiet", "--filter=definitely-no-such-scenario"],
            extra_env={"NEOFLASH_ALLOW_MISSING_FIREFOX": "1"},
        )
        self.assertNotEqual(unmatched.returncode, 0)
        self.assertIn("No Firefox HTML5 scenarios matched filter", unmatched.stderr)

        both = self.run_node_cli(FIREFOX_GATE, ["--http-only", "--file-only"])
        self.assertNotEqual(both.returncode, 0)
        self.assertIn("Cannot combine --http-only and --file-only", both.stderr)

        bad_conc = self.run_node_cli(
            FIREFOX_GATE,
            ["--quiet"],
            extra_env={
                "NEOFLASH_GATE_CONCURRENCY": "not-a-number",
                "NEOFLASH_ALLOW_MISSING_FIREFOX": "1",
            },
        )
        self.assertNotEqual(bad_conc.returncode, 0)
        self.assertIn("NEOFLASH_GATE_CONCURRENCY", bad_conc.stderr)

    def test_b18_wasm_freshness_tracks_core_manifests_lockfile_and_records_digests(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = [
                "Cargo.toml",
                "Cargo.lock",
                "scripts/build-web.sh",
                "web/runtime.js",
                "crates/neoflash-web/Cargo.toml",
                "crates/neoflash-web/src/lib.rs",
                "crates/neoflash-core/Cargo.toml",
                "crates/neoflash-core/src/lib.rs",
            ]
            base_mtime = 1_700_000_000
            for rel in files:
                p = root / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(f"// {rel}\n", encoding="utf-8")
                os.utime(p, (base_mtime, base_mtime))

            runtime_dir = root / "target" / "web-runtime"
            runtime_dir.mkdir(parents=True, exist_ok=True)
            js_bytes = b"// neoflash_web.js fixture\n"
            wasm_bytes = b"\x00asm\x01\x00\x00\x00fixture"
            intrinsics_bytes = b"// as-intrinsics.js\n"
            (runtime_dir / "neoflash_web.js").write_bytes(js_bytes)
            (runtime_dir / "neoflash_web_bg.wasm").write_bytes(wasm_bytes)
            (runtime_dir / "as-intrinsics.js").write_bytes(intrinsics_bytes)
            for out_file in runtime_dir.iterdir():
                os.utime(out_file, (base_mtime + 10, base_mtime + 10))
            os.utime(root, (base_mtime, base_mtime))
            os.utime(root / "crates" / "neoflash-core" / "src", (base_mtime, base_mtime))
            os.utime(root / "crates" / "neoflash-web" / "src", (base_mtime, base_mtime))
            os.utime(root / "web", (base_mtime, base_mtime))

            result = self.run_node_eval(
                f"""
                import fs from 'node:fs';
                import path from 'node:path';
                import * as ff from {json.dumps(FIREFOX_GATE.as_uri())};
                import * as mx from {json.dumps(BETA_MATRIX.as_uri())};

                const root = {json.dumps(str(root))};
                const runtimeDir = path.join(root, 'target', 'web-runtime');
                const initialFreshFf = ff.isWebRuntimeFresh(root, runtimeDir);
                const initialFreshMx = mx.isWebRuntimeFresh(root, runtimeDir);

                const staleTriggers = [
                  'crates/neoflash-core/src/lib.rs',
                  'crates/neoflash-web/Cargo.toml',
                  'crates/neoflash-core/Cargo.toml',
                  'Cargo.lock',
                ];
                const triggerChecks = {{}};
                let tick = {base_mtime + 20};
                for (const rel of staleTriggers) {{
                  const target = path.join(root, rel);
                  fs.utimesSync(target, tick, tick);
                  triggerChecks[rel] = {{
                    firefoxFresh: ff.isWebRuntimeFresh(root, runtimeDir),
                    matrixFresh: mx.isWebRuntimeFresh(root, runtimeDir),
                  }};
                  // Restore runtime newer than this input before testing the next input
                  tick += 10;
                  for (const name of ['neoflash_web.js', 'neoflash_web_bg.wasm', 'as-intrinsics.js']) {{
                    const out = path.join(runtimeDir, name);
                    fs.utimesSync(out, tick, tick);
                  }}
                  tick += 10;
                }}

                // Touch Cargo.lock so runtime is stale, and verify ensureWebRuntime rebuilds even though files exist!
                let buildCount = 0;
                fs.utimesSync(path.join(root, 'Cargo.lock'), tick + 50, tick + 50);
                const digestsAfterRebuild = mx.ensureWebRuntime({{
                  rootDir: root,
                  runtimeDir,
                  runBuild: () => {{
                    buildCount += 1;
                    const rebuiltAt = tick + 100;
                    for (const name of ['neoflash_web.js', 'neoflash_web_bg.wasm', 'as-intrinsics.js']) {{
                      fs.utimesSync(path.join(runtimeDir, name), rebuiltAt, rebuiltAt);
                    }}
                    return {{ status: 0 }};
                  }},
                }});
                // Second call with fresh outputs must NOT rebuild.
                mx.ensureWebRuntime({{
                  rootDir: root,
                  runtimeDir,
                  runBuild: () => {{
                    buildCount += 1;
                    return {{ status: 0 }};
                  }},
                }});
                const matrixReport = mx.buildMatrixReport({{
                  chromeResults: [],
                  safariReport: {{ automationStatus: 'safari_not_installed' }},
                  webRuntime: ff.readWebRuntimeDigests(runtimeDir),
                }});

                console.log(JSON.stringify({{
                  initialFreshFf,
                  initialFreshMx,
                  triggerChecks,
                  buildCount,
                  digestsAfterRebuild,
                  matrixReport,
                }}));
                """
            )
            self.assertTrue(result["initialFreshFf"])
            self.assertTrue(result["initialFreshMx"])
            for rel, status in result["triggerChecks"].items():
                self.assertEqual(
                    status,
                    {"firefoxFresh": False, "matrixFresh": False},
                    rel,
                )
            self.assertEqual(result["buildCount"], 1)
            expected_digests = {
                "neoflash_web_js_sha256": sha256_bytes(js_bytes),
                "neoflash_web_bg_wasm_sha256": sha256_bytes(wasm_bytes),
            }
            self.assertEqual(result["digestsAfterRebuild"], expected_digests)
            self.assertEqual(
                result["matrixReport"]["neoflash_web_js_sha256"],
                expected_digests["neoflash_web_js_sha256"],
            )
            self.assertEqual(
                result["matrixReport"]["neoflash_web_bg_wasm_sha256"],
                expected_digests["neoflash_web_bg_wasm_sha256"],
            )
            self.assertEqual(result["matrixReport"]["webRuntime"], expected_digests)


if __name__ == "__main__":
    unittest.main()
