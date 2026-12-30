#!/usr/bin/env python3
"""Standalone benchmark harness for Tarkik Engine CLI across real repositories.

Measures cold scan, warm scan (verifying dirty=0 when reported), `tarkik symbols --limit 5`,
and `tarkik audit --no-tests` across one or more repositories, comparing an optional
baseline binary against a candidate binary.

Safety guarantee:
- NEVER deletes an existing user `<repo>/.tarkik/` cache directory.
- If the target binary does not advertise a cache-dir flag in `--help`, cold/warm
  `--persist` scans run against an isolated temporary copy of the repository
  (excluding any existing `.tarkik/` directory) and clean up only that temp copy.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import platform
import re
import resource
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from dataclasses import asdict, dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any


@dataclass
class BinaryMetadata:
    role: str
    path: str
    resolved_path: str
    version: str
    sha256: str
    supports_cache_dir_flag: bool
    cache_dir_flag: str | None
    build_info: dict[str, Any] | None = None


@dataclass
class RepoMetadata:
    name: str
    path: str
    resolved_path: str
    commit_sha: str | None
    has_existing_cache: bool
    cache_isolation_mode: str


@dataclass
class ReferenceResolutionStats:
    confirmed: int = 0
    inferred: int = 0
    ambiguous: int = 0
    unresolved: int = 0
    external: int | None = None
    total_reported: int | None = None
    applicable: int = 0
    r_strict_pct: float | None = None
    r_inclusive_pct: float | None = None
    source: str = "scan_output"


@dataclass
class CommandSample:
    elapsed_ms: float
    exit_code: int
    peak_rss_kb: int | None
    rss_method: str
    dirty_count: int | None = None
    warm_dirty_zero: bool | None = None
    ref_resolution: ReferenceResolutionStats | None = None
    error: str | None = None


@dataclass
class MetricSummary:
    metric: str
    runs: int
    ok_runs: int
    median_ms: float | None
    p95_ms: float | None
    min_ms: float | None
    max_ms: float | None
    max_peak_rss_kb: int | None
    rss_method: str
    warm_dirty_zero_all: bool | None = None
    dirty_counts: list[int] = field(default_factory=list)
    ref_resolution: ReferenceResolutionStats | None = None
    samples: list[CommandSample] = field(default_factory=list)


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def run_quick_output(cmd: list[str], cwd: Path | None = None, timeout: float = 30.0) -> tuple[int, str]:
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(cwd) if cwd else None,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            timeout=timeout,
            check=False,
        )
        return proc.returncode, proc.stdout.strip()
    except (OSError, subprocess.SubprocessError) as exc:
        return -1, str(exc)


def detect_cache_dir_flag(bin_path: Path) -> str | None:
    rc, help_text = run_quick_output([str(bin_path), "--help"])
    if rc != 0:
        return None
    for flag in ("--cache-dir", "--db-path", "--tarkik-dir"):
        if re.search(rf"(^|\s){re.escape(flag)}(\s|=|<|$)", help_text):
            return flag
    return None


def collect_binary_metadata(role: str, raw_path: str) -> BinaryMetadata:
    bin_path = Path(raw_path)
    if not bin_path.exists():
        resolved_which = shutil.which(raw_path)
        if resolved_which:
            bin_path = Path(resolved_which)
        else:
            raise FileNotFoundError(f"{role} binary not found: {raw_path}")

    resolved = bin_path.resolve()
    rc_ver, ver_out = run_quick_output([str(resolved), "--version"])
    version = ver_out.splitlines()[0].strip() if rc_ver == 0 and ver_out else "unknown"

    build_info: dict[str, Any] | None = None
    rc_bi, bi_out = run_quick_output([str(resolved), "--build-info"])
    if rc_bi == 0 and bi_out:
        try:
            parsed = json.loads(bi_out)
            if isinstance(parsed, dict):
                build_info = parsed
        except json.JSONDecodeError:
            build_info = None

    cache_flag = detect_cache_dir_flag(resolved)
    return BinaryMetadata(
        role=role,
        path=raw_path,
        resolved_path=str(resolved),
        version=version,
        sha256=sha256_file(resolved),
        supports_cache_dir_flag=cache_flag is not None,
        cache_dir_flag=cache_flag,
        build_info=build_info,
    )


def collect_repo_metadata(raw_path: str, supports_cache_flag: bool) -> RepoMetadata:
    repo_path = Path(raw_path).resolve()
    if not repo_path.is_dir():
        raise FileNotFoundError(f"Repository directory not found: {raw_path}")

    rc, sha_out = run_quick_output(["git", "-C", str(repo_path), "rev-parse", "HEAD"])
    commit_sha = sha_out.strip() if rc == 0 and re.fullmatch(r"[0-9a-f]{40}", sha_out.strip()) else None
    has_cache = (repo_path / ".tarkik").exists()

    if supports_cache_flag:
        mode = "cache_dir_flag_temp"
    else:
        mode = "isolated_temp_copy"

    return RepoMetadata(
        name=repo_path.name,
        path=raw_path,
        resolved_path=str(repo_path),
        commit_sha=commit_sha,
        has_existing_cache=has_cache,
        cache_isolation_mode=mode,
    )


def get_system_metadata() -> dict[str, Any]:
    cpu_model = None
    cpuinfo = Path("/proc/cpuinfo")
    if cpuinfo.exists():
        for line in cpuinfo.read_text(encoding="utf-8", errors="replace").splitlines():
            if line.lower().startswith("model name") and ":" in line:
                cpu_model = line.split(":", 1)[1].strip()
                break

    total_ram_mib = None
    meminfo = Path("/proc/meminfo")
    if meminfo.exists():
        for line in meminfo.read_text(encoding="utf-8", errors="replace").splitlines():
            if line.startswith("MemTotal:"):
                parts = line.split()
                if len(parts) >= 2 and parts[1].isdigit():
                    total_ram_mib = round(int(parts[1]) / 1024.0, 1)
                break

    gnu_time_path = shutil.which("/usr/bin/time") or shutil.which("time")
    has_gnu_time = False
    if gnu_time_path:
        rc, _ = run_quick_output([gnu_time_path, "-v", "true"])
        has_gnu_time = rc == 0

    return {
        "os": platform.platform(),
        "system": platform.system(),
        "release": platform.release(),
        "machine": platform.machine(),
        "python_version": sys.version.split()[0],
        "cpu_count": os.cpu_count(),
        "cpu_model": cpu_model,
        "total_ram_mib": total_ram_mib,
        "rss_probe": "gnu_time" if has_gnu_time else "rusage_children_cumulative",
        "gnu_time_path": gnu_time_path if has_gnu_time else None,
    }


def parse_dirty_count(output: str) -> int | None:
    patterns = (
        r"\bdirty\s*=\s*(\d+)\b",
        r"\b(\d+)\s+dirty\b",
    )
    for pat in patterns:
        match = re.search(pat, output, flags=re.IGNORECASE)
        if match:
            return int(match.group(1))
    return None


def compute_ref_accuracy(
    confirmed: int,
    inferred: int,
    ambiguous: int,
    unresolved: int,
    external: int | None,
    total_reported: int | None,
) -> ReferenceResolutionStats:
    applicable = confirmed + inferred + ambiguous + unresolved
    if applicable == 0 and total_reported is not None:
        applicable = max(0, total_reported - (external or 0))
    r_strict = round((confirmed / applicable) * 100.0, 2) if applicable > 0 else None
    r_inclusive = round(((confirmed + inferred) / applicable) * 100.0, 2) if applicable > 0 else None
    return ReferenceResolutionStats(
        confirmed=confirmed,
        inferred=inferred,
        ambiguous=ambiguous,
        unresolved=unresolved,
        external=external,
        total_reported=total_reported,
        applicable=applicable,
        r_strict_pct=r_strict,
        r_inclusive_pct=r_inclusive,
    )


def parse_reference_resolution(output: str) -> ReferenceResolutionStats | None:
    """Parse reference resolution counts from scan output if present."""
    # First check if output contains a JSON object with resolution metrics.
    stripped = output.strip()
    if stripped.startswith("{"):
        try:
            data = json.loads(stripped)
            if isinstance(data, dict):
                container = data.get("reference_resolution", data)
                if isinstance(container, dict) and any(
                    k in container for k in ("confirmed", "inferred", "ambiguous", "unresolved")
                ):
                    return compute_ref_accuracy(
                        confirmed=int(container.get("confirmed", 0)),
                        inferred=int(container.get("inferred", 0)),
                        ambiguous=int(container.get("ambiguous", 0)),
                        unresolved=int(container.get("unresolved", 0)),
                        external=int(container["external"]) if "external" in container and container["external"] is not None else None,
                        total_reported=int(container["total"]) if "total" in container and container["total"] is not None else None,
                    )
        except (json.JSONDecodeError, ValueError, TypeError):
            pass

    def find_int(patterns: tuple[str, ...]) -> int | None:
        for pat in patterns:
            m = re.search(pat, output, flags=re.IGNORECASE)
            if m:
                return int(m.group(1).replace(",", ""))
        return None

    confirmed = find_int((
        r"-\s*Confirmed:\s*([\d,]+)",
        r"\bconfirmed(?:_refs|_references)?\s*[:=]\s*([\d,]+)",
    ))
    inferred = find_int((
        r"-\s*Inferred:\s*([\d,]+)",
        r"\binferred(?:_refs|_references)?\s*[:=]\s*([\d,]+)",
    ))
    ambiguous = find_int((
        r"-\s*Ambiguous:\s*([\d,]+)",
        r"\bambiguous(?:_refs|_references)?\s*[:=]\s*([\d,]+)",
    ))
    unresolved = find_int((
        r"-\s*Unresolved:\s*([\d,]+)",
        r"\bunresolved(?:_refs|_references)?\s*[:=]\s*([\d,]+)",
    ))
    external = find_int((
        r"-\s*External:\s*([\d,]+)",
        r"\bexternal(?:_refs|_references)?\s*[:=]\s*([\d,]+)",
    ))
    total_reported = find_int((
        r"-\s*Total\s+References?:\s*([\d,]+)",
        r"\btotal_references\s*[:=]\s*([\d,]+)",
    ))

    if confirmed is None and inferred is None and ambiguous is None and unresolved is None:
        return None

    return compute_ref_accuracy(
        confirmed=confirmed or 0,
        inferred=inferred or 0,
        ambiguous=ambiguous or 0,
        unresolved=unresolved or 0,
        external=external,
        total_reported=total_reported,
    )


def parse_gnu_time_rss_kb(stderr_text: str) -> int | None:
    match = re.search(r"Maximum resident set size \(kbytes\):\s*(\d+)", stderr_text)
    if match:
        return int(match.group(1))
    return None


def rusage_maxrss_kb() -> int:
    raw = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
    if platform.system() == "Darwin":
        return int(raw / 1024)
    return int(raw)


def run_measured(
    cmd: list[str],
    gnu_time_path: str | None,
    timeout: float,
    parse_dirty: bool = False,
    parse_refs: bool = False,
) -> CommandSample:
    wrapped_cmd = [gnu_time_path, "-v", *cmd] if gnu_time_path else cmd
    rss_method = "gnu_time" if gnu_time_path else "rusage_children_cumulative"

    t0 = time.perf_counter()
    try:
        proc = subprocess.run(
            wrapped_cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            timeout=timeout,
            check=False,
        )
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
    except subprocess.TimeoutExpired:
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        return CommandSample(
            elapsed_ms=round(elapsed_ms, 2),
            exit_code=-1,
            peak_rss_kb=None,
            rss_method=rss_method,
            error=f"timeout after {timeout:.1f}s",
        )
    except OSError as exc:
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        return CommandSample(
            elapsed_ms=round(elapsed_ms, 2),
            exit_code=-1,
            peak_rss_kb=None,
            rss_method=rss_method,
            error=str(exc),
        )

    peak_rss_kb: int | None
    if gnu_time_path:
        peak_rss_kb = parse_gnu_time_rss_kb(proc.stderr)
    else:
        peak_rss_kb = rusage_maxrss_kb()

    combined = f"{proc.stdout}\n{proc.stderr}"
    dirty_count = parse_dirty_count(combined) if parse_dirty else None
    warm_dirty_zero = (dirty_count == 0) if (parse_dirty and dirty_count is not None) else None
    ref_stats = parse_reference_resolution(combined) if parse_refs else None

    err_msg = None
    if proc.returncode != 0:
        tail = (proc.stderr or proc.stdout).strip().splitlines()[-3:]
        err_msg = " | ".join(tail) if tail else f"exit code {proc.returncode}"

    return CommandSample(
        elapsed_ms=round(elapsed_ms, 2),
        exit_code=proc.returncode,
        peak_rss_kb=peak_rss_kb,
        rss_method=rss_method,
        dirty_count=dirty_count,
        warm_dirty_zero=warm_dirty_zero,
        ref_resolution=ref_stats,
        error=err_msg,
    )


def percentile_p95(values: list[float]) -> float | None:
    if not values:
        return None
    s = sorted(values)
    if len(s) == 1:
        return round(s[0], 2)
    pos = 0.95 * (len(s) - 1)
    lo = math.floor(pos)
    hi = math.ceil(pos)
    if lo == hi:
        return round(s[lo], 2)
    frac = pos - lo
    return round(s[lo] + (s[hi] - s[lo]) * frac, 2)


def summarize_metric(metric: str, samples: list[CommandSample], check_warm_dirty: bool = False) -> MetricSummary:
    ok_samples = [s for s in samples if s.exit_code == 0]
    ok_times = [s.elapsed_ms for s in ok_samples]
    rss_vals = [s.peak_rss_kb for s in ok_samples if s.peak_rss_kb is not None]
    dirty_counts = [s.dirty_count for s in ok_samples if s.dirty_count is not None]
    warm_dirty_zero_all: bool | None = None
    if check_warm_dirty and dirty_counts:
        warm_dirty_zero_all = all(d == 0 for d in dirty_counts)

    ref_res = None
    for s in ok_samples:
        if s.ref_resolution is not None:
            ref_res = s.ref_resolution
            break

    return MetricSummary(
        metric=metric,
        runs=len(samples),
        ok_runs=len(ok_samples),
        median_ms=round(statistics.median(ok_times), 2) if ok_times else None,
        p95_ms=percentile_p95(ok_times),
        min_ms=round(min(ok_times), 2) if ok_times else None,
        max_ms=round(max(ok_times), 2) if ok_times else None,
        max_peak_rss_kb=max(rss_vals) if rss_vals else None,
        rss_method=samples[0].rss_method if samples else "unknown",
        warm_dirty_zero_all=warm_dirty_zero_all,
        dirty_counts=dirty_counts,
        ref_resolution=ref_res,
        samples=samples,
    )


def copy_repo_without_cache(src: Path, dst: Path) -> None:
    """Copy a repository to an isolated temp directory, excluding any existing .tarkik cache."""
    shutil.copytree(
        src,
        dst,
        symlinks=True,
        ignore=shutil.ignore_patterns(".tarkik"),
    )


def benchmark_repo_for_binary(
    bin_meta: BinaryMetadata,
    repo_meta: RepoMetadata,
    runs: int,
    timeout: float,
    gnu_time_path: str | None,
) -> dict[str, MetricSummary]:
    bin_path = bin_meta.resolved_path
    orig_repo = Path(repo_meta.resolved_path)

    cold_samples: list[CommandSample] = []
    warm_samples: list[CommandSample] = []
    symbols_samples: list[CommandSample] = []
    audit_samples: list[CommandSample] = []

    for run_idx in range(1, runs + 1):
        with tempfile.TemporaryDirectory(prefix=f"tarkik_bench_{repo_meta.name}_{run_idx}_") as tmp_dir_str:
            tmp_dir = Path(tmp_dir_str)
            if bin_meta.supports_cache_dir_flag and bin_meta.cache_dir_flag:
                cache_dir = tmp_dir / "cache"
                cache_dir.mkdir(parents=True, exist_ok=True)
                scan_cmd = [bin_path, str(orig_repo), "--persist", bin_meta.cache_dir_flag, str(cache_dir)]
            else:
                isolated_repo = tmp_dir / repo_meta.name
                copy_repo_without_cache(orig_repo, isolated_repo)
                scan_cmd = [bin_path, str(isolated_repo), "--persist"]

            # Cold scan (guaranteed empty .tarkik cache in isolated temp dir)
            cold_samples.append(
                run_measured(scan_cmd, gnu_time_path=gnu_time_path, timeout=timeout, parse_dirty=True, parse_refs=True)
            )
            # Warm scan (reuses the cache populated by cold scan immediately above)
            warm_samples.append(
                run_measured(scan_cmd, gnu_time_path=gnu_time_path, timeout=timeout, parse_dirty=True, parse_refs=True)
            )

        # Read-only commands run against original repo path without mutating .tarkik/
        symbols_samples.append(
            run_measured(
                [bin_path, "symbols", str(orig_repo), "--limit", "5"],
                gnu_time_path=gnu_time_path,
                timeout=timeout,
            )
        )
        audit_samples.append(
            run_measured(
                [bin_path, "audit", str(orig_repo), "--no-tests"],
                gnu_time_path=gnu_time_path,
                timeout=timeout,
            )
        )

    return {
        "cold_scan": summarize_metric("cold_scan", cold_samples),
        "warm_scan": summarize_metric("warm_scan", warm_samples, check_warm_dirty=True),
        "symbols_limit_5": summarize_metric("symbols_limit_5", symbols_samples),
        "audit_no_tests": summarize_metric("audit_no_tests", audit_samples),
    }


def fmt_ms(val: float | None) -> str:
    return f"{val:.2f}" if val is not None else "n/a"


def fmt_rss_mib(kb: int | None) -> str:
    return f"{kb / 1024.0:.1f}" if kb is not None else "n/a"


def fmt_delta(base_ms: float | None, cand_ms: float | None) -> str:
    if base_ms is None or cand_ms is None:
        return "n/a"
    diff = cand_ms - base_ms
    if base_ms > 0:
        pct = (diff / base_ms) * 100.0
        sign = "+" if diff >= 0 else ""
        return f"{sign}{diff:.2f} ms ({sign}{pct:.1f}%)"
    sign = "+" if diff >= 0 else ""
    return f"{sign}{diff:.2f} ms"


def build_markdown(report: dict[str, Any]) -> str:
    lines: list[str] = []
    lines.append("# Tarkik Benchmark Report")
    lines.append("")
    lines.append(f"- **Timestamp (UTC):** `{report['timestamp_utc']}`")
    lines.append(f"- **Runs per metric:** `{report['runs']}`")
    sys_info = report["system"]
    lines.append(f"- **OS:** `{sys_info['os']}`")
    lines.append(f"- **CPU:** `{sys_info.get('cpu_model') or 'unknown'}` ({sys_info.get('cpu_count')} logical cores)")
    lines.append(f"- **RAM:** `{sys_info.get('total_ram_mib')}` MiB")
    lines.append(f"- **RSS Probe:** `{sys_info['rss_probe']}`")
    lines.append(f"- **Cache Policy:** {report['cache_policy']}")
    lines.append("")

    lines.append("## Binaries")
    lines.append("")
    lines.append("| Role | Path | Version | SHA-256 | Cache-Dir Flag |")
    lines.append("| --- | --- | --- | --- | --- |")
    for role in ("baseline", "candidate"):
        b = report["binaries"].get(role)
        if not b:
            continue
        flag = b["cache_dir_flag"] or "none (isolated temp copy)"
        lines.append(
            f"| `{role}` | `{b['path']}` | `{b['version']}` | `{b['sha256'][:12]}...` | `{flag}` |"
        )
    lines.append("")

    has_baseline = "baseline" in report["binaries"]
    metrics_order = ("cold_scan", "warm_scan", "symbols_limit_5", "audit_no_tests")

    for repo_entry in report["repos"]:
        rm = repo_entry["repo"]
        sha_short = rm["commit_sha"][:12] if rm["commit_sha"] else "unknown"
        lines.append(f"## Repository: `{rm['name']}`")
        lines.append("")
        lines.append(f"- **Path:** `{rm['resolved_path']}`")
        lines.append(f"- **Commit SHA:** `{sha_short}`")
        lines.append(f"- **Existing `.tarkik/`:** `{rm['has_existing_cache']}` (untouched)")
        lines.append(f"- **Cache Isolation:** `{rm['cache_isolation_mode']}`")
        lines.append("")

        if has_baseline:
            lines.append("| Metric | Baseline Median (ms) | Baseline p95 (ms) | Candidate Median (ms) | Candidate p95 (ms) | Delta (Median) | Cand Peak RSS (MiB) | Warm `dirty=0` |")
            lines.append("| --- | ---: | ---: | ---: | ---: | ---: | ---: | :---: |")
            base_m = repo_entry["results"]["baseline"]
            cand_m = repo_entry["results"]["candidate"]
            for m in metrics_order:
                bm = base_m[m]
                cm = cand_m[m]
                dirty_str = "—"
                if m == "warm_scan":
                    if cm["warm_dirty_zero_all"] is True:
                        dirty_str = "yes"
                    elif cm["warm_dirty_zero_all"] is False:
                        dirty_str = f"NO ({cm['dirty_counts']})"
                    else:
                        dirty_str = "n/a"
                lines.append(
                    f"| `{m}` | {fmt_ms(bm['median_ms'])} | {fmt_ms(bm['p95_ms'])} | "
                    f"{fmt_ms(cm['median_ms'])} | {fmt_ms(cm['p95_ms'])} | "
                    f"{fmt_delta(bm['median_ms'], cm['median_ms'])} | "
                    f"{fmt_rss_mib(cm['max_peak_rss_kb'])} | {dirty_str} |"
                )
        else:
            lines.append("| Metric | Median (ms) | p95 (ms) | Min (ms) | Max (ms) | Peak RSS (MiB) | OK/Runs | Warm `dirty=0` |")
            lines.append("| --- | ---: | ---: | ---: | ---: | ---: | :---: | :---: |")
            cand_m = repo_entry["results"]["candidate"]
            for m in metrics_order:
                cm = cand_m[m]
                dirty_str = "—"
                if m == "warm_scan":
                    if cm["warm_dirty_zero_all"] is True:
                        dirty_str = "yes"
                    elif cm["warm_dirty_zero_all"] is False:
                        dirty_str = f"NO ({cm['dirty_counts']})"
                    else:
                        dirty_str = "n/a"
                lines.append(
                    f"| `{m}` | {fmt_ms(cm['median_ms'])} | {fmt_ms(cm['p95_ms'])} | "
                    f"{fmt_ms(cm['min_ms'])} | {fmt_ms(cm['max_ms'])} | "
                    f"{fmt_rss_mib(cm['max_peak_rss_kb'])} | {cm['ok_runs']}/{cm['runs']} | {dirty_str} |"
                )
        lines.append("")

        # Reference resolution accuracy section (when reported in scan output)
        ref_rows: list[tuple[str, dict[str, Any]]] = []
        for role in ("baseline", "candidate"):
            if role not in repo_entry["results"]:
                continue
            ref = repo_entry["results"][role]["cold_scan"].get("ref_resolution")
            if ref is not None:
                ref_rows.append((role, ref))

        if ref_rows:
            lines.append("### Reference Resolution Accuracy")
            lines.append("")
            lines.append("| Role | Confirmed | Inferred | Ambiguous | Unresolved | External (excl.) | Applicable | `R_strict` (%) | `R_inclusive` (%) |")
            lines.append("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
            for role, ref in ref_rows:
                ext_str = str(ref["external"]) if ref["external"] is not None else "n/a"
                rs = f"{ref['r_strict_pct']:.2f}" if ref["r_strict_pct"] is not None else "n/a"
                ri = f"{ref['r_inclusive_pct']:.2f}" if ref["r_inclusive_pct"] is not None else "n/a"
                lines.append(
                    f"| `{role}` | {ref['confirmed']} | {ref['inferred']} | {ref['ambiguous']} | "
                    f"{ref['unresolved']} | {ext_str} | {ref['applicable']} | {rs} | {ri} |"
                )
            lines.append("")

    return "\n".join(lines).rstrip() + "\n"


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Benchmark Tarkik CLI across repositories without mutating existing .tarkik caches.",
    )
    parser.add_argument("--baseline-bin", default=None, help="Optional path to baseline tarkik binary.")
    parser.add_argument("--candidate-bin", required=True, help="Path to candidate tarkik binary.")
    parser.add_argument("--repos", required=True, help="Comma-separated list of repository paths.")
    parser.add_argument("--runs", type=int, default=3, help="Number of iterations per metric (default: 3).")
    parser.add_argument("--timeout", type=float, default=300.0, help="Per-command timeout in seconds (default: 300).")
    parser.add_argument("--output-json", default=None, help="Optional path to write JSON benchmark report.")
    parser.add_argument("--output-md", default=None, help="Optional path to write Markdown benchmark report.")
    args = parser.parse_args(argv)
    if args.runs < 1:
        parser.error("--runs must be >= 1")
    return args


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    repo_paths = [p.strip() for p in args.repos.split(",") if p.strip()]
    if not repo_paths:
        print("Error: --repos must contain at least one repository path.", file=sys.stderr)
        return 2

    sys_info = get_system_metadata()
    gnu_time_path: str | None = sys_info["gnu_time_path"]

    binaries: dict[str, BinaryMetadata] = {}
    if args.baseline_bin:
        binaries["baseline"] = collect_binary_metadata("baseline", args.baseline_bin)
    binaries["candidate"] = collect_binary_metadata("candidate", args.candidate_bin)

    any_cache_flag = any(b.supports_cache_dir_flag for b in binaries.values())
    cache_policy = (
        "Isolated temp cache directory per cold/warm run; existing user `.tarkik/` caches are never deleted or modified."
        if any_cache_flag
        else "Target binary lacks a `--cache-dir` flag; cold/warm `--persist` scans run on isolated temp repo copies (excluding existing `.tarkik/`). Existing user `.tarkik/` caches are never deleted or modified."
    )

    repo_reports: list[dict[str, Any]] = []
    for rp in repo_paths:
        repo_meta = collect_repo_metadata(rp, binaries["candidate"].supports_cache_dir_flag)
        results_by_role: dict[str, dict[str, Any]] = {}
        for role in ("baseline", "candidate"):
            if role not in binaries:
                continue
            b_meta = binaries[role]
            role_metrics = benchmark_repo_for_binary(
                bin_meta=b_meta,
                repo_meta=repo_meta,
                runs=args.runs,
                timeout=args.timeout,
                gnu_time_path=gnu_time_path,
            )
            results_by_role[role] = {k: asdict(v) for k, v in role_metrics.items()}

        repo_reports.append({
            "repo": asdict(repo_meta),
            "results": results_by_role,
        })

    report: dict[str, Any] = {
        "schema_version": 1,
        "timestamp_utc": datetime.now(timezone.utc).isoformat(),
        "runs": args.runs,
        "cache_policy": cache_policy,
        "system": {k: v for k, v in sys_info.items() if k != "gnu_time_path"},
        "binaries": {k: asdict(v) for k, v in binaries.items()},
        "repos": repo_reports,
    }

    md_text = build_markdown(report)

    if args.output_json:
        out_json = Path(args.output_json)
        out_json.parent.mkdir(parents=True, exist_ok=True)
        out_json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")

    if args.output_md:
        out_md = Path(args.output_md)
        out_md.parent.mkdir(parents=True, exist_ok=True)
        out_md.write_text(md_text, encoding="utf-8")

    if not args.output_json and not args.output_md:
        print(md_text)

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
