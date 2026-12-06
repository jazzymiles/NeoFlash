#!/usr/bin/env python3
"""Report the largest Rust source files across crates/ for maintainability tracking.

Non-blocking by default (`--fail-over <lines>` fails if any production source file exceeds
the given threshold). Locked NF2/NF3 design-system files (`crates/neoflash-ui`) and
dedicated `*tests*.rs` test suites are categorized separately.
"""
from __future__ import annotations

import argparse
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
CRATES = ROOT / "crates"


def is_test_file(rel: str) -> bool:
    parts = rel.split("/")
    if "tests" in parts:
        return True
    name = parts[-1]
    return name == "tests.rs" or name.endswith("_tests.rs") or name.startswith("tests_")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--limit", type=int, default=20, help="number of largest files to list")
    parser.add_argument(
        "--fail-over",
        type=int,
        default=0,
        help="if > 0, exit non-zero when an unlocked production .rs file exceeds this line count",
    )
    args = parser.parse_args()

    prod_files: list[tuple[int, str]] = []
    test_files: list[tuple[int, str]] = []
    locked_files: list[tuple[int, str]] = []

    for path in sorted(CRATES.rglob("*.rs")):
        rel = path.relative_to(ROOT).as_posix()
        line_count = sum(1 for _ in path.open("rb"))
        if rel.startswith("crates/neoflash-ui/"):
            locked_files.append((line_count, rel))
        elif is_test_file(rel):
            test_files.append((line_count, rel))
        else:
            prod_files.append((line_count, rel))

    prod_files.sort(reverse=True)
    test_files.sort(reverse=True)

    print(
        f"Rust module size summary: {len(prod_files)} unlocked production files, "
        f"{len(test_files)} test files, {len(locked_files)} locked UI files"
    )
    print(f"\nTop {min(args.limit, len(prod_files))} unlocked production Rust modules:")
    for count, rel in prod_files[: args.limit]:
        print(f"  {count:5d}  {rel}")

    if args.fail_over > 0:
        over = [(c, r) for c, r in prod_files if c > args.fail_over]
        if over:
            print(
                f"\nERROR: {len(over)} unlocked production file(s) exceed {args.fail_over} lines:",
                file=sys.stderr,
            )
            for count, rel in over:
                print(f"  {count:5d}  {rel}", file=sys.stderr)
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
