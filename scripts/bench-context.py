"""Measure end-to-end CLI latency, including startup, with warm filesystem caches."""
import argparse
import json
from pathlib import Path
import statistics
import subprocess
import tempfile
import time


def measure(root, count, executables, budget=None):
    timings = {exe: [] for exe in executables}
    expected = None
    for iteration in range(17):
        for exe in executables[:: -1 if iteration % 2 else 1]:
            start = time.perf_counter()
            result = subprocess.check_output([exe, "context", root, "--json"])
            timings[exe].append((time.perf_counter() - start) * 1000)
            if expected is None:
                expected = result
                assert json.loads(result)["data"]["files"] == count
            if expected != result:
                raise RuntimeError(f"{exe} returned different context for identical files")
    for exe, times in timings.items():
        if budget and statistics.median(times) > budget:
            raise RuntimeError(f"{exe} exceeded {budget} ms median latency")
        if len(expected) > 4096:
            raise RuntimeError("compact context exceeded 4 KiB")
        print(f"{exe}  {count:,} files  {statistics.median(times):.2f} ms median  {len(expected)} bytes")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executables", nargs="+", type=Path)
    parser.add_argument("--max-ms", type=float, help="Median latency limit for 10,001 files")
    args = parser.parse_args()
    executables = [p.resolve(strict=True) for p in args.executables]
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "pyproject.toml").write_text(
            "[project]\nname='example'\nversion='0.1.0'\ndependencies=[]\n"
        )
        measure(root, 1, executables)
        for index in range(10000):
            folder = root / str(index // 100)
            if index % 100 == 0:
                folder.mkdir()
            (folder / f"mod{index}.py").write_text(f"# {index}\nimport os\n")
        measure(root, 10001, executables, args.max_ms)


if __name__ == "__main__":
    main()
