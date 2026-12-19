#!/usr/bin/env python3
"""Compare HTML5 runtime performance with a blessed source revision on one host.

Hosted runners are intentionally heterogeneous, so absolute CPU milliseconds are
not a portable CI verdict. This script builds the blessed and current revisions
once, drives both with the current test harness in an ABBA-balanced sequence, and
checks the ratio of every measured suite. Raw reports and command logs stay under
``target/artifacts/perf-ab``.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
from typing import Any


# Pre-v0.1.0-beta.3 release baseline (build 701, post-T-529 snapshot_delta runtime).
BASELINE_REVISION = "556236e4b27d2d0061bb110090b12a8de6650e26"
EXPECTED_NODE = "v22.23.5"
PERF_TEST = "exported_games_and_stress_suites_meet_html5_frame_time_budgets"
PAIR_COUNT = 6
MAX_DISPERSION_ATTEMPTS = 3
EXPECTED_SAMPLE_COUNT = 1
EXPECTED_FRAMES = 480
EXPECTED_WARMUP_FRAMES = 480
INTERLEAVE_SLICE_FRAMES = 40
RATIO_LIMIT = 1.05
GEOMETRIC_STDDEV_LIMIT = 1.12
RATIO_SPREAD_LIMIT = 1.35
EXPECTED_SUITES = frozenset(
    {
        "arkanoid-as2",
        "arkanoid-as3",
        "snake-as2",
        "snake-as3",
        "stress-collision-as2",
        "stress-collision-as3",
        "stress-graphics-as2",
        "stress-graphics-as3",
        "stress-hud-physics-as2",
        "stress-hud-physics-as3",
        "stress-particles-as2",
        "stress-particles-as3",
        "tetris-as2",
        "tetris-as3",
    }
)
GAME_FIXTURES = (
    "examples/games/arkanoid-as2.nflash",
    "examples/games/arkanoid-as3.nflash",
    "examples/games/snake-as2.nflash",
    "examples/games/snake-as3.nflash",
    "examples/games/tetris-as2.nflash",
    "examples/games/tetris-as3.nflash",
)
PROVENANCE_KEYS = (
    "current_revision",
    "worktree_dirty",
    "harness_sha256",
    "current_wasm_sha256",
    "baseline_wasm_sha256",
    "fixtures_sha256",
)
PAIR_SEQUENCE = (
    ("current", 0),
    ("baseline", 0),
    ("baseline", 1),
    ("current", 1),
    ("baseline", 2),
    ("current", 2),
    ("current", 3),
    ("baseline", 3),
    ("current", 4),
    ("baseline", 4),
    ("baseline", 5),
    ("current", 5),
)


class PerformanceGateError(RuntimeError):
    """The benchmark or its measurement integrity failed closed."""


def _run(
    command: list[str],
    *,
    cwd: Path,
    env: dict[str, str],
    log_path: Path,
    timeout_seconds: int = 1200,
) -> None:
    log_path.parent.mkdir(parents=True, exist_ok=True)
    with log_path.open("w", encoding="utf-8") as log:
        log.write("command: " + " ".join(command) + "\n")
        log.flush()
        try:
            result = subprocess.run(
                command,
                cwd=cwd,
                env=env,
                stdout=log,
                stderr=subprocess.STDOUT,
                text=True,
                check=False,
                timeout=timeout_seconds,
            )
        except subprocess.TimeoutExpired as error:
            raise PerformanceGateError(
                f"command exceeded {timeout_seconds}s; see {log_path}"
            ) from error
    if result.returncode != 0:
        raise PerformanceGateError(
            f"command failed with exit code {result.returncode}; see {log_path}"
        )


def _tool(name: str) -> str:
    found = shutil.which(name)
    if found is None:
        raise PerformanceGateError(f"required tool is unavailable: {name}")
    return found


def _sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _resolve_fixture_path(base: Path, rel_path: str) -> Path:
    candidate = base / rel_path
    if candidate.is_file():
        return candidate
    legacy = base / "examples" / Path(rel_path).name
    if legacy.is_file():
        return legacy
    raise PerformanceGateError(f"missing performance fixture {rel_path} under {base}")


def _capture_pre_run_inputs(
    root: Path, *, git: str, env: dict[str, str]
) -> dict[str, Any]:
    try:
        current_revision = subprocess.check_output(
            [git, "rev-parse", "--verify", "HEAD"],
            cwd=root,
            env=env,
            text=True,
            timeout=30,
        ).strip()
        porcelain = subprocess.check_output(
            [git, "status", "--porcelain", "--untracked-files=no"],
            cwd=root,
            env=env,
            text=True,
            timeout=30,
        )
    except (OSError, subprocess.SubprocessError) as error:
        raise PerformanceGateError(
            f"could not inspect Git HEAD and worktree state before A/B run: {error}"
        ) from error
    if not current_revision:
        raise PerformanceGateError("git rev-parse HEAD returned an empty revision")
    worktree_dirty = bool(porcelain.strip())

    harness = root / "crates" / "neoflash-export" / "tests" / "games_script_export.rs"
    if not harness.is_file():
        raise PerformanceGateError(f"missing performance harness: {harness}")
    harness_bytes = harness.read_bytes()
    harness_sha256 = _sha256_bytes(harness_bytes)

    fixture_payloads: dict[str, bytes] = {}
    fixtures_sha256: dict[str, str] = {}
    for rel_path in sorted(GAME_FIXTURES):
        resolved = _resolve_fixture_path(root, rel_path)
        raw = resolved.read_bytes()
        fixture_payloads[rel_path] = raw
        fixtures_sha256[rel_path] = _sha256_bytes(raw)

    return {
        "current_revision": current_revision,
        "worktree_dirty": worktree_dirty,
        "harness_path": harness,
        "harness_bytes": harness_bytes,
        "harness_sha256": harness_sha256,
        "fixture_payloads": fixture_payloads,
        "fixtures_sha256": fixtures_sha256,
    }


def _load_report(
    path: Path, *, expected_suites: frozenset[str] = EXPECTED_SUITES
) -> dict[str, Any]:
    try:
        report = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise PerformanceGateError(f"invalid performance report {path}: {error}") from error
    if report.get("schema") != 1:
        raise PerformanceGateError(f"unsupported performance report schema in {path}")
    if report.get("mode") != "report":
        raise PerformanceGateError(f"{path} was not produced in report mode")
    if report.get("node") != EXPECTED_NODE:
        raise PerformanceGateError(
            f"{path} used {report.get('node')!r}; expected exact Node {EXPECTED_NODE}"
        )
    if (
        report.get("sample_count") != EXPECTED_SAMPLE_COUNT
        or report.get("frames_per_sample") != EXPECTED_FRAMES
    ):
        raise PerformanceGateError(
            f"{path} did not contain {EXPECTED_SAMPLE_COUNT} {EXPECTED_FRAMES}-frame measurement"
        )
    if report.get("warmup_frames") != EXPECTED_WARMUP_FRAMES:
        raise PerformanceGateError(
            f"{path} did not contain the {EXPECTED_WARMUP_FRAMES}-frame warmup"
        )
    if not isinstance(report.get("platform"), str) or not report["platform"]:
        raise PerformanceGateError(f"{path} has no platform identity")
    if not isinstance(report.get("arch"), str) or not report["arch"]:
        raise PerformanceGateError(f"{path} has no architecture identity")
    results = report.get("results")
    if not isinstance(results, list) or not results:
        raise PerformanceGateError(f"{path} has no suite results")
    if expected_suites is not EXPECTED_SUITES:
        suites = _suite_map(report, path)
        if set(suites) != expected_suites:
            raise PerformanceGateError(
                f"{path} suite inventory {sorted(suites)} != {sorted(expected_suites)}"
            )
    return report


def _extract_report_provenance(report: dict[str, Any]) -> dict[str, Any] | None:
    present = [key for key in PROVENANCE_KEYS if key in report]
    if not present:
        return None
    if len(present) != len(PROVENANCE_KEYS):
        missing = [key for key in PROVENANCE_KEYS if key not in report]
        raise PerformanceGateError(
            f"incomplete provenance metadata in report; missing={missing}"
        )
    extracted = {key: report[key] for key in PROVENANCE_KEYS}
    for extra in ("current_web_js_sha256", "baseline_web_js_sha256"):
        if extra in report:
            extracted[extra] = report[extra]
    return extracted


def _write_assembled_pair_report(
    path: Path,
    *,
    label: str,
    suite_reports: list[dict[str, Any]],
    provenance: dict[str, Any] | None = None,
) -> None:
    if not suite_reports:
        raise PerformanceGateError(f"{path}: no per-suite reports collected for {label}")
    first = suite_reports[0]
    host = (first["node"], first["platform"], first["arch"])
    results: list[dict[str, Any]] = []
    for suite_report in suite_reports:
        if (suite_report["node"], suite_report["platform"], suite_report["arch"]) != host:
            raise PerformanceGateError(f"{path}: host identity changed during {label}")
        results.extend(suite_report["results"])
    results.sort(key=lambda row: row["suite"])
    payload: dict[str, Any] = {
        "schema": 1,
        "mode": "report",
        "label": label,
        "baseline_revision": BASELINE_REVISION,
        "node": first["node"],
        "platform": first["platform"],
        "arch": first["arch"],
        "sample_count": EXPECTED_SAMPLE_COUNT,
        "frames_per_sample": EXPECTED_FRAMES,
        "warmup_frames": EXPECTED_WARMUP_FRAMES,
    }
    if provenance is not None:
        for key in PROVENANCE_KEYS:
            payload[key] = provenance[key]
        for extra in ("current_web_js_sha256", "baseline_web_js_sha256"):
            if extra in provenance:
                payload[extra] = provenance[extra]
    payload["results"] = results
    path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")


def _suite_map(report: dict[str, Any], path: Path) -> dict[str, dict[str, Any]]:
    suites: dict[str, dict[str, Any]] = {}
    for result in report["results"]:
        if not isinstance(result, dict) or not isinstance(result.get("suite"), str):
            raise PerformanceGateError(f"{path} contains an invalid suite row")
        name = result["suite"]
        if name in suites:
            raise PerformanceGateError(f"{path} repeats suite {name}")
        value = result.get("rawCpuMsPerFrame")
        if not isinstance(value, (int, float)) or not math.isfinite(value) or value <= 0:
            raise PerformanceGateError(f"{path} has invalid CPU time for {name}: {value!r}")
        if result.get("frames") != EXPECTED_FRAMES:
            raise PerformanceGateError(f"{path} has an invalid frame count for {name}")
        snapshots = result.get("snapshotsPerFrame")
        draws = result.get("draws")
        if (
            not isinstance(snapshots, (int, float))
            or not math.isfinite(snapshots)
            or snapshots < 0
            or snapshots > 1.05
        ):
            raise PerformanceGateError(f"{path} has invalid snapshot coverage for {name}")
        if not isinstance(draws, int) or draws <= 0:
            raise PerformanceGateError(f"{path} has invalid draw coverage for {name}")
        if result.get("node") != report["node"]:
            raise PerformanceGateError(f"{path} has inconsistent Node identity for {name}")
        if result.get("platform") != report["platform"]:
            raise PerformanceGateError(f"{path} has inconsistent platform identity for {name}")
        if result.get("arch") != report["arch"]:
            raise PerformanceGateError(f"{path} has inconsistent architecture identity for {name}")
        suites[name] = result
    return suites


def _suite_dispersion_stats(
    current_results: list[dict[str, Any]], baseline_results: list[dict[str, Any]]
) -> tuple[float, float, float, list[float]]:
    ratios = [
        current_result["rawCpuMsPerFrame"] / baseline_result["rawCpuMsPerFrame"]
        for current_result, baseline_result in zip(current_results, baseline_results)
    ]
    logs = [math.log(ratio) for ratio in ratios]
    mean_log = sum(logs) / len(logs)
    geometric_mean = math.exp(mean_log)
    geometric_stddev = math.exp(
        math.sqrt(sum((value - mean_log) ** 2 for value in logs) / len(logs))
    )
    spread = max(ratios) / min(ratios)
    return geometric_mean, geometric_stddev, spread, ratios


def _is_inconclusive_dispersion(geometric_stddev: float, spread: float) -> bool:
    return geometric_stddev > GEOMETRIC_STDDEV_LIMIT or spread > RATIO_SPREAD_LIMIT


def compare_reports(
    current_paths: list[Path],
    baseline_paths: list[Path],
    *,
    provenance: dict[str, Any] | None = None,
) -> dict[str, Any]:
    if len(current_paths) != PAIR_COUNT or len(baseline_paths) != PAIR_COUNT:
        raise PerformanceGateError(
            f"the hosted gate requires exactly {PAIR_COUNT} A/B pairs"
        )
    current_reports = [_load_report(path) for path in current_paths]
    baseline_reports = [_load_report(path) for path in baseline_paths]

    host = (
        current_reports[0].get("platform"),
        current_reports[0].get("arch"),
    )
    all_reports = list(
        zip(current_reports + baseline_reports, current_paths + baseline_paths)
    )
    resolved_provenance: dict[str, Any] | None = (
        dict(provenance) if provenance is not None else None
    )
    seen_report_provenance = False
    for report, path in all_reports:
        if (report.get("platform"), report.get("arch")) != host:
            raise PerformanceGateError(f"host identity changed within A/B run: {path}")
        report_prov = _extract_report_provenance(report)
        if report_prov is not None:
            seen_report_provenance = True
            if resolved_provenance is None:
                resolved_provenance = report_prov
            else:
                for key in PROVENANCE_KEYS:
                    if report_prov.get(key) != resolved_provenance.get(key):
                        raise PerformanceGateError(
                            f"provenance identity ({key}) changed within A/B run: {path}"
                        )
        elif seen_report_provenance:
            raise PerformanceGateError(
                f"inconsistent provenance metadata across A/B pair reports: {path}"
            )
    if seen_report_provenance:
        for report, path in all_reports:
            if _extract_report_provenance(report) is None:
                raise PerformanceGateError(
                    f"inconsistent provenance metadata across A/B pair reports: {path}"
                )

    current_suites = [
        _suite_map(report, path) for report, path in zip(current_reports, current_paths)
    ]
    baseline_suites = [
        _suite_map(report, path)
        for report, path in zip(baseline_reports, baseline_paths)
    ]
    expected_names = set(current_suites[0])
    if expected_names != EXPECTED_SUITES:
        missing = sorted(EXPECTED_SUITES - expected_names)
        unexpected = sorted(expected_names - EXPECTED_SUITES)
        raise PerformanceGateError(
            "performance suite inventory differs from the required 14 suites: "
            f"missing={missing}, unexpected={unexpected}"
        )
    for suites, path in zip(current_suites + baseline_suites, current_paths + baseline_paths):
        if set(suites) != expected_names:
            raise PerformanceGateError(f"suite inventory changed within A/B run: {path}")

    rows = []
    failures = []
    for name in sorted(expected_names):
        for index in range(PAIR_COUNT):
            current_result = current_suites[index][name]
            baseline_result = baseline_suites[index][name]
            if current_result["draws"] != baseline_result["draws"]:
                raise PerformanceGateError(
                    f"{name}: draw coverage changed in pair {index + 1} "
                    f"({current_result['draws']} != {baseline_result['draws']})"
                )
            if not math.isclose(
                current_result["snapshotsPerFrame"],
                baseline_result["snapshotsPerFrame"],
                rel_tol=0.0,
                abs_tol=1e-12,
            ):
                raise PerformanceGateError(
                    f"{name}: snapshot coverage changed in pair {index + 1}"
                )
        geometric_mean, geometric_stddev, spread, ratios = _suite_dispersion_stats(
            [current_suites[index][name] for index in range(PAIR_COUNT)],
            [baseline_suites[index][name] for index in range(PAIR_COUNT)],
        )
        row = {
            "suite": name,
            "ratios": ratios,
            "geometric_mean": geometric_mean,
            "geometric_stddev": geometric_stddev,
            "spread": spread,
        }
        rows.append(row)
        if _is_inconclusive_dispersion(geometric_stddev, spread):
            failures.append(
                f"{name}: inconclusive dispersion (gstd={geometric_stddev:.3f}, "
                f"spread={spread:.3f}, ratios={','.join(f'{ratio:.3f}' for ratio in ratios)})"
            )
        elif geometric_mean > RATIO_LIMIT:
            failures.append(
                f"{name}: sustained regression {geometric_mean:.3f} > {RATIO_LIMIT:.3f} "
                f"(ratios={','.join(f'{ratio:.3f}' for ratio in ratios)})"
            )

    summary: dict[str, Any] = {
        "schema": 1,
        "baseline_revision": BASELINE_REVISION,
    }
    if resolved_provenance is not None:
        for key in PROVENANCE_KEYS:
            summary[key] = resolved_provenance[key]
        for extra in ("current_web_js_sha256", "baseline_web_js_sha256"):
            if extra in resolved_provenance:
                summary[extra] = resolved_provenance[extra]
    summary.update(
        {
            "node": EXPECTED_NODE,
            "platform": host[0],
            "arch": host[1],
            "pair_count": PAIR_COUNT,
            "ratio_limit": RATIO_LIMIT,
            "geometric_stddev_limit": GEOMETRIC_STDDEV_LIMIT,
            "ratio_spread_limit": RATIO_SPREAD_LIMIT,
            "suites": rows,
            "failures": failures,
        }
    )
    if failures:
        raise PerformanceGateError("performance A/B gate failed:\n" + "\n".join(failures))
    return summary


def _pair_first_labels() -> tuple[str, ...]:
    first_labels: list[str] = []
    for pair_index in range(PAIR_COUNT):
        entries = [label for label, idx in PAIR_SEQUENCE if idx == pair_index]
        if len(entries) != 2 or set(entries) != {"current", "baseline"}:
            raise PerformanceGateError(f"invalid PAIR_SEQUENCE for pair {pair_index}")
        first_labels.append(entries[0])
    return tuple(first_labels)


def _write_paired_runner(
    path: Path,
    *,
    current_runner: Path,
    baseline_runner: Path,
    provenance: dict[str, Any] | None = None,
) -> Path:
    current_url = current_runner.resolve().as_uri()
    baseline_url = baseline_runner.resolve().as_uri()
    provenance_json = json.dumps(provenance or {})
    source = f"""import assert from 'node:assert/strict';
import fs from 'node:fs';

const slug = process.env.NEOFLASH_PERF_SUITE;
const firstLabel = process.env.NEOFLASH_PERF_FIRST_LABEL;
const frames = Number(process.env.NEOFLASH_PERF_FRAMES);
const warmupFrames = Number(process.env.NEOFLASH_PERF_WARMUP_FRAMES);
const sliceFrames = Number(process.env.NEOFLASH_PERF_SLICE_FRAMES);
const currentReportPath = process.env.NEOFLASH_PERF_CURRENT_REPORT;
const baselineReportPath = process.env.NEOFLASH_PERF_BASELINE_REPORT;
const currentLabel = process.env.NEOFLASH_PERF_CURRENT_LABEL || 'current';
const baselineLabel = process.env.NEOFLASH_PERF_BASELINE_LABEL || 'baseline';
const provenanceMeta = {provenance_json};

assert.ok(slug, 'NEOFLASH_PERF_SUITE is required');
assert.ok(firstLabel === 'current' || firstLabel === 'baseline', 'invalid NEOFLASH_PERF_FIRST_LABEL');
assert.ok(Number.isInteger(frames) && frames >= 60 && frames % sliceFrames === 0, 'invalid frame/slice count');
assert.ok(Number.isInteger(warmupFrames) && warmupFrames >= 0, 'invalid warmupFrames');
assert.ok(currentReportPath && baselineReportPath, 'both report paths are required');
assert.equal(typeof globalThis.gc, 'function', 'paired runner requires Node --expose-gc');

const currentUrl = {json.dumps(current_url)};
const baselineUrl = {json.dumps(baseline_url)};

// Load and instantiate in pair-first order so AB and BA pairs have symmetric V8 heap placement.
let currentMod, baselineMod, currentSession, baselineSession;
if (firstLabel === 'current') {{
  currentMod = await import(currentUrl);
  baselineMod = await import(baselineUrl);
  currentSession = currentMod.createSuiteSession(slug);
  baselineSession = baselineMod.createSuiteSession(slug);
}} else {{
  baselineMod = await import(baselineUrl);
  currentMod = await import(currentUrl);
  baselineSession = baselineMod.createSuiteSession(slug);
  currentSession = currentMod.createSuiteSession(slug);
}}

const order = firstLabel === 'current'
  ? [['current', currentSession], ['baseline', baselineSession]]
  : [['baseline', baselineSession], ['current', currentSession]];

// Interleave warmup slices on the same OS thread so V8/WASM tier-up completes symmetrically.
for (let base = 0; base < warmupFrames; base += sliceFrames) {{
  const end = Math.min(warmupFrames, base + sliceFrames);
  for (const [, session] of order) {{
    for (let w = base; w < end; w++) session.warmupFrame();
  }}
}}

currentSession.resetSnapshotCalls();
baselineSession.resetSnapshotCalls();
globalThis.gc();

const minorGc = () => {{
  try {{
    globalThis.gc({{ type: 'minor' }});
  }} catch {{
    globalThis.gc();
  }}
}};

const readCpuUsage = typeof process.threadCpuUsage === 'function'
  ? process.threadCpuUsage.bind(process)
  : process.cpuUsage.bind(process);

const totals = {{
  current: {{ wallMs: 0, cpuUs: 0 }},
  baseline: {{ wallMs: 0, cpuUs: 0 }},
}};

// Interleave measured micro-slices on one OS thread so heterogeneous Apple Silicon P/E-core
// scheduling, DVFS frequency shifts, and co-tenant VM contention affect both sides equally.
for (let base = 0; base < frames; base += sliceFrames) {{
  const end = Math.min(frames, base + sliceFrames);
  for (const [label, session] of order) {{
    minorGc();
    const wallStart = performance.now();
    const cpuStart = readCpuUsage();
    for (let f = base; f < end; f++) {{
      session.runFrame(f);
    }}
    const cpuElapsed = readCpuUsage(cpuStart);
    const wallElapsed = performance.now() - wallStart;
    totals[label].wallMs += wallElapsed;
    totals[label].cpuUs += cpuElapsed.user + cpuElapsed.system;
  }}
}}

function writeReport(label, session, reportPath, reportLabel) {{
  const wallMs = totals[label].wallMs;
  const rawCpuMsPerFrame = process.platform === 'win32'
    ? wallMs / frames
    : totals[label].cpuUs / 1000 / frames;
  assert.ok(
    Number.isFinite(wallMs) && wallMs > 0 &&
      Number.isFinite(rawCpuMsPerFrame) && rawCpuMsPerFrame > 0,
    `${{slug}} (${{label}}) produced invalid timing data`
  );
  const benchmark = {{
    frames,
    totalMs: wallMs,
    avgMsPerFrame: wallMs / frames,
    rawCpuMsPerFrame,
    wallSamples: [wallMs],
    rawCpuSamples: [rawCpuMsPerFrame],
  }};
  const {{ result }} = session.finalize(benchmark, warmupFrames);
  fs.writeFileSync(reportPath, JSON.stringify({{
    schema: 1,
    mode: 'report',
    label: reportLabel,
    ...provenanceMeta,
    node: process.version,
    platform: process.platform,
    arch: process.arch,
    sample_count: 1,
    frames_per_sample: frames,
    warmup_frames: warmupFrames,
    results: [result],
  }}, null, 2));
}}

writeReport('current', currentSession, currentReportPath, currentLabel);
writeReport('baseline', baselineSession, baselineReportPath, baselineLabel);
"""
    path.write_text(source, encoding="utf-8")
    return path


def _prepare_runner(
    source_root: Path,
    fixture_root: Path,
    prepared_dir: Path,
    *,
    env: dict[str, str],
    artifact_dir: Path,
    label: str,
) -> Path:
    prepared_dir.mkdir(parents=True, exist_ok=False)
    command_env = env.copy()
    command_env.update(
        {
            "NEOFLASH_PERF_MODE": "prepare",
            "NEOFLASH_PERF_PREPARE_DIR": str(prepared_dir),
            "NEOFLASH_PERF_FIXTURE_ROOT": str(fixture_root),
        }
    )
    _run(
        [
            _tool("cargo"),
            "test",
            "--locked",
            "-p",
            "neoflash-export",
            "--test",
            "games_script_export",
            PERF_TEST,
            "--",
            "--exact",
            "--nocapture",
        ],
        cwd=source_root,
        env=command_env,
        log_path=artifact_dir / f"prepare-{label}.log",
    )
    runner = prepared_dir / "run-perf-suite.mjs"
    if not runner.is_file():
        raise PerformanceGateError(f"{label} did not prepare {runner}")
    return runner


def _build_web_runtime(
    source_root: Path,
    target_dir: Path,
    *,
    env: dict[str, str],
    artifact_dir: Path,
    label: str,
) -> dict[str, str]:
    _run(
        [
            _tool("cargo"),
            "build",
            "--locked",
            "--release",
            "-p",
            "neoflash-web",
            "--target",
             "wasm32-unknown-unknown",
        ],
        cwd=source_root,
        env=env,
        log_path=artifact_dir / f"build-{label}-web.log",
    )
    wasm = target_dir / "wasm32-unknown-unknown" / "release" / "neoflash_web.wasm"
    if not wasm.is_file():
        raise PerformanceGateError(f"{label} did not produce {wasm}")
    out_dir = source_root / "target" / "web-runtime"
    out_dir.mkdir(parents=True, exist_ok=True)
    js_out = out_dir / "neoflash_web.js"
    bg_wasm_out = out_dir / "neoflash_web_bg.wasm"
    js_out.unlink(missing_ok=True)
    bg_wasm_out.unlink(missing_ok=True)
    _run(
        [
            _tool("wasm-bindgen"),
            "--target",
            "no-modules",
            "--no-modules-global",
            "NeoFlashWasm",
            "--out-name",
            "neoflash_web",
            "--out-dir",
            str(out_dir),
            str(wasm),
        ],
        cwd=source_root,
        env=env,
        log_path=artifact_dir / f"bindgen-{label}-web.log",
    )
    intrinsics_src = source_root / "web" / "as-intrinsics.js"
    if intrinsics_src.is_file():
        shutil.copy2(intrinsics_src, out_dir / "as-intrinsics.js")
    if not js_out.is_file() or not bg_wasm_out.is_file():
        raise PerformanceGateError(
            f"{label} web-runtime outputs are missing under {out_dir}"
        )
    return {
        "wasm_sha256": _sha256_file(bg_wasm_out),
        "js_sha256": _sha256_file(js_out),
    }


def _build_baseline_web_runtime(
    baseline_root: Path,
    baseline_target: Path,
    *,
    env: dict[str, str],
    artifact_dir: Path,
) -> dict[str, str]:
    return _build_web_runtime(
        baseline_root,
        baseline_target,
        env=env,
        artifact_dir=artifact_dir,
        label="baseline",
    )


def run_gate(root: Path) -> dict[str, Any]:
    node = _tool("node")
    node_version = subprocess.check_output(
        [node, "--version"], text=True, timeout=30
    ).strip()
    if node_version != EXPECTED_NODE:
        raise PerformanceGateError(f"expected exact Node {EXPECTED_NODE}, got {node_version}")

    git = _tool("git")
    work_root = root / "target" / "perf-ab"
    baseline_root = work_root / "baseline-source"
    baseline_target = work_root / "baseline-target"
    prepared_root = work_root / "prepared"
    measured_fixture_root = work_root / "measured-fixtures"
    artifact_dir = root / "target" / "artifacts" / "perf-ab"
    if work_root.exists():
        raise PerformanceGateError(
            "target/perf-ab already exists; remove the stale explicit A/B workspace first"
        )
    artifact_dir.mkdir(parents=True, exist_ok=True)

    current_env = os.environ.copy()
    current_env.update(
        {
            "CARGO_INCREMENTAL": "0",
            "CARGO_TARGET_DIR": str(root / "target"),
        }
    )
    baseline_env = current_env.copy()
    baseline_env["CARGO_TARGET_DIR"] = str(baseline_target)

    # Capture HEAD, worktree dirty status, harness SHA-256, and fixture SHA-256s BEFORE
    # preparing worktrees, building runtimes, or running measurements.
    preflight = _capture_pre_run_inputs(root, git=git, env=current_env)
    harness = preflight["harness_path"]

    _run(
        [git, "cat-file", "-e", f"{BASELINE_REVISION}^{{commit}}"],
        cwd=root,
        env=current_env,
        log_path=artifact_dir / "verify-baseline.log",
    )
    _run(
        [git, "worktree", "add", "--detach", str(baseline_root), BASELINE_REVISION],
        cwd=root,
        env=current_env,
        log_path=artifact_dir / "create-baseline-worktree.log",
    )

    try:
        for rel_path, raw_bytes in preflight["fixture_payloads"].items():
            staged_fixture = measured_fixture_root / rel_path
            staged_fixture.parent.mkdir(parents=True, exist_ok=True)
            staged_fixture.write_bytes(raw_bytes)

        baseline_harness = (
            baseline_root / "crates" / "neoflash-export" / "tests" / "games_script_export.rs"
        )
        baseline_harness.write_bytes(preflight["harness_bytes"])
        if _sha256_file(harness) != preflight["harness_sha256"]:
            raise PerformanceGateError(
                "games_script_export.rs changed during A/B preparation"
            )

        current_runtime = _build_web_runtime(
            root,
            root / "target",
            env=current_env,
            artifact_dir=artifact_dir,
            label="current",
        )
        baseline_runtime = _build_baseline_web_runtime(
            baseline_root,
            baseline_target,
            env=baseline_env,
            artifact_dir=artifact_dir,
        )
        provenance = {
            "current_revision": preflight["current_revision"],
            "worktree_dirty": preflight["worktree_dirty"],
            "harness_sha256": preflight["harness_sha256"],
            "current_wasm_sha256": current_runtime["wasm_sha256"],
            "baseline_wasm_sha256": baseline_runtime["wasm_sha256"],
            "current_web_js_sha256": current_runtime["js_sha256"],
            "baseline_web_js_sha256": baseline_runtime["js_sha256"],
            "fixtures_sha256": preflight["fixtures_sha256"],
        }

        current_runner = _prepare_runner(
            root,
            measured_fixture_root,
            prepared_root / "current",
            env=current_env,
            artifact_dir=artifact_dir,
            label="current",
        )
        baseline_runner = _prepare_runner(
            baseline_root,
            measured_fixture_root,
            prepared_root / "baseline",
            env=baseline_env,
            artifact_dir=artifact_dir,
            label="baseline",
        )

        report_paths: dict[str, list[Path]] = {"current": [], "baseline": []}
        prime_reports = artifact_dir / "prime"
        prime_reports.mkdir(parents=True, exist_ok=True)
        for prime_index, (label, runner, cwd) in enumerate(
            (
                ("current", current_runner, root),
                ("baseline", baseline_runner, baseline_root),
            )
        ):
            prime_env = current_env.copy()
            prime_env.update(
                {
                    "NEOFLASH_PERF_MODE": "report",
                    "NEOFLASH_PERF_REPORT": str(prime_reports / f"prime-{prime_index:02d}-{label}.json"),
                    "NEOFLASH_PERF_LABEL": f"prime-{label}",
                    "NEOFLASH_PERF_SAMPLE_COUNT": "1",
                    "NEOFLASH_PERF_FRAMES": "240",
                    "NEOFLASH_PERF_WARMUP_FRAMES": "240",
                }
            )
            _run(
                [node, "--expose-gc", str(runner)],
                cwd=cwd,
                env=prime_env,
                log_path=prime_reports / f"prime-{prime_index:02d}-{label}.log",
            )

        paired_runner = _write_paired_runner(
            prepared_root / "run-paired-suite.mjs",
            current_runner=current_runner,
            baseline_runner=baseline_runner,
            provenance=provenance,
        )
        pair_first_labels = _pair_first_labels()

        per_suite_dir = artifact_dir / "per-suite"
        per_suite_dir.mkdir(parents=True, exist_ok=True)
        assembled: dict[tuple[str, int], list[dict[str, Any]]] = {
            (label, pair_index): []
            for label in ("current", "baseline")
            for pair_index in range(PAIR_COUNT)
        }
        for slug in sorted(EXPECTED_SUITES):
            accepted_pairs: dict[tuple[str, int], dict[str, Any]] | None = None
            for attempt in range(1, MAX_DISPERSION_ATTEMPTS + 1):
                attempt_pairs: dict[tuple[str, int], dict[str, Any]] = {}
                attempt_suffix = "" if attempt == 1 else f"-retry{attempt - 1}"
                for pair_index, first_label in enumerate(pair_first_labels):
                    current_report_path = (
                        per_suite_dir
                        / f"{slug}-p{pair_index + 1}-current{attempt_suffix}.json"
                    )
                    baseline_report_path = (
                        per_suite_dir
                        / f"{slug}-p{pair_index + 1}-baseline{attempt_suffix}.json"
                    )
                    run_env = current_env.copy()
                    run_env.update(
                        {
                            "NEOFLASH_PERF_MODE": "report",
                            "NEOFLASH_PERF_SUITE": slug,
                            "NEOFLASH_PERF_FIRST_LABEL": first_label,
                            "NEOFLASH_PERF_FRAMES": str(EXPECTED_FRAMES),
                            "NEOFLASH_PERF_WARMUP_FRAMES": str(EXPECTED_WARMUP_FRAMES),
                            "NEOFLASH_PERF_SLICE_FRAMES": str(INTERLEAVE_SLICE_FRAMES),
                            "NEOFLASH_PERF_CURRENT_REPORT": str(current_report_path),
                            "NEOFLASH_PERF_BASELINE_REPORT": str(baseline_report_path),
                            "NEOFLASH_PERF_CURRENT_LABEL": f"current-pair-{pair_index + 1}-{slug}{attempt_suffix}",
                            "NEOFLASH_PERF_BASELINE_LABEL": f"baseline-pair-{pair_index + 1}-{slug}{attempt_suffix}",
                        }
                    )
                    _run(
                        [node, "--expose-gc", str(paired_runner)],
                        cwd=root,
                        env=run_env,
                        log_path=per_suite_dir
                        / f"{slug}-p{pair_index + 1}-paired{attempt_suffix}.log",
                    )
                    attempt_pairs[("current", pair_index)] = _load_report(
                        current_report_path, expected_suites=frozenset({slug})
                    )
                    attempt_pairs[("baseline", pair_index)] = _load_report(
                        baseline_report_path, expected_suites=frozenset({slug})
                    )

                _, gstd, spread, ratios = _suite_dispersion_stats(
                    [attempt_pairs[("current", i)]["results"][0] for i in range(PAIR_COUNT)],
                    [attempt_pairs[("baseline", i)]["results"][0] for i in range(PAIR_COUNT)],
                )
                if not _is_inconclusive_dispersion(gstd, spread) or attempt == MAX_DISPERSION_ATTEMPTS:
                    accepted_pairs = attempt_pairs
                    break
                print(
                    f"{slug}: transient host dispersion on attempt {attempt}/{MAX_DISPERSION_ATTEMPTS} "
                    f"(gstd={gstd:.3f}, spread={spread:.3f}, "
                    f"ratios={','.join(f'{r:.3f}' for r in ratios)}); re-running full ABBA sequence",
                    file=sys.stderr,
                )

            assert accepted_pairs is not None
            for (label, pair_index), suite_report in accepted_pairs.items():
                assembled[(label, pair_index)].append(suite_report)

        if (
            _sha256_file(root / "target" / "web-runtime" / "neoflash_web_bg.wasm")
            != provenance["current_wasm_sha256"]
            or _sha256_file(
                baseline_root / "target" / "web-runtime" / "neoflash_web_bg.wasm"
            )
            != provenance["baseline_wasm_sha256"]
        ):
            raise PerformanceGateError(
                "measured web-runtime WASM binary changed while A/B suites were running"
            )

        for pair_index in range(PAIR_COUNT):
            for offset, label in enumerate(("current", "baseline")):
                sequence_index = pair_index * 2 + offset
                report_path = (
                    artifact_dir / f"{sequence_index:02d}-{label}-pair-{pair_index + 1}.json"
                )
                _write_assembled_pair_report(
                    report_path,
                    label=f"{label}-pair-{pair_index + 1}",
                    suite_reports=assembled[(label, pair_index)],
                    provenance=provenance,
                )
                report_paths[label].append(report_path)

        summary = compare_reports(
            report_paths["current"],
            report_paths["baseline"],
            provenance=provenance,
        )
        (artifact_dir / "summary.json").write_text(
            json.dumps(summary, indent=2) + "\n", encoding="utf-8"
        )
        for row in summary["suites"]:
            print(
                f"{row['suite']}: {row['geometric_mean']:.3f}x "
                f"(gstd {row['geometric_stddev']:.3f}, spread {row['spread']:.3f})"
            )
        return summary
    finally:
        removed = subprocess.run(
            [git, "worktree", "remove", "--force", str(baseline_root)],
            cwd=root,
            env=current_env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
        if measured_fixture_root.exists():
            shutil.rmtree(measured_fixture_root)
        if prepared_root.exists():
            shutil.rmtree(prepared_root)
        if baseline_target.exists():
            shutil.rmtree(baseline_target)
        if removed.returncode == 0:
            try:
                work_root.rmdir()
            except OSError:
                # Preserve any unexpected entry for inspection instead of deleting it.
                pass


def _parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--project-root",
        type=Path,
        default=Path(__file__).resolve().parent.parent,
    )
    parser.add_argument(
        "--compare-only",
        nargs=2 * PAIR_COUNT,
        type=Path,
        metavar="REPORT",
        help=f"compare {PAIR_COUNT} current reports followed by {PAIR_COUNT} baseline reports",
    )
    return parser.parse_args()


def main() -> int:
    args = _parse_args()
    try:
        if args.compare_only:
            summary = compare_reports(
                args.compare_only[:PAIR_COUNT], args.compare_only[PAIR_COUNT:]
            )
            print(json.dumps(summary, indent=2))
        else:
            run_gate(args.project_root.resolve())
    except PerformanceGateError as error:
        print(error, file=sys.stderr)
        if os.environ.get("GITHUB_ACTIONS") == "true":
            escaped = (
                str(error)
                .replace("%", "%25")
                .replace("\r", "%0D")
                .replace("\n", " | ")
            )
            print(f"::error title=Performance A/B failure::{escaped[-3500:]}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
