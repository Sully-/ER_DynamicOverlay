#!/usr/bin/env python3
"""Offline verification: companion boss_swaps.toml [slots] vs randomizer spoiler log.

Dev-only. Never used by the overlay at runtime.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
import tempfile
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CHECKS = ROOT / "crates/er_game_state/tables/en/checks.toml"
SLOTS_CSV = ROOT / "crates/er_game_state/tables/boss_slots.csv"
SLOT_NAMES_EN = ROOT / "crates/er_game_state/tables/en/boss_slots.toml"

REPLACING_RE = re.compile(
    r"Replacing .+ \(#(?P<slot>\d+)\).+: .+ \(#(?P<source>\d+)\)"
)
SEED_RE = re.compile(r"\bseed:(\d+)\b")
LOG_TS_RE = re.compile(r"(\d{4}-\d{2}-\d{2})_(\d{2})\.(\d{2})\.(\d{2})_log_")


def parse_slots_toml(path: Path) -> dict[int, int | str]:
    """entity -> source entity (int) or model (str)."""
    text = path.read_text(encoding="utf-8")
    in_slots = False
    out: dict[int, int | str] = {}
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("["):
            in_slots = line == "[slots]"
            continue
        if not in_slots:
            continue
        m = re.match(
            r'(?P<ent>\d+)\s*=\s*\{\s*(?:boss\s*=\s*(?P<boss>\d+)|model\s*=\s*"(?P<model>[^"]+)")',
            line,
        )
        if not m:
            continue
        ent = int(m.group("ent"))
        if m.group("boss"):
            out[ent] = int(m.group("boss"))
        else:
            out[ent] = m.group("model")
    return out


def parse_spoiler_boss_placements(path: Path) -> dict[int, int]:
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    start = None
    end = None
    for i, line in enumerate(lines):
        if line.strip() == "-- Boss placements":
            start = i + 1
        elif start is not None and line.startswith("-- ") and "Boss placements" not in line:
            end = i
            break
    if start is None:
        raise SystemExit(f"no '-- Boss placements' section in {path}")
    section = lines[start:end]
    result: dict[int, int] = {}
    for line in section:
        m = REPLACING_RE.search(line)
        if not m:
            continue
        result[int(m.group("slot"))] = int(m.group("source"))
    return result


def spoiler_seed(path: Path) -> str | None:
    text = path.read_text(encoding="utf-8", errors="replace")
    m = SEED_RE.search(text)
    return m.group(1) if m else None


def log_timestamp(path: Path) -> datetime | None:
    m = LOG_TS_RE.search(path.name)
    if not m:
        return None
    ymd, hh, mm, ss = m.groups()
    return datetime.strptime(f"{ymd} {hh}:{mm}:{ss}", "%Y-%m-%d %H:%M:%S")


def pick_spoiler_log(rando_dir: Path, regulation: Path) -> Path | None:
    logs_dir = rando_dir / "spoiler_logs"
    if not logs_dir.is_dir():
        return None
    reg_mtime = datetime.fromtimestamp(regulation.stat().st_mtime)
    candidates: list[tuple[float, Path]] = []
    for p in logs_dir.iterdir():
        if not p.is_file():
            continue
        ts = log_timestamp(p)
        if ts is None:
            continue
        # Skip incomplete / aborted runs (no boss section).
        try:
            head = p.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        if "-- Boss placements" not in head:
            continue
        # Prefer logs written within a few minutes of regulation.bin.
        delta = abs((ts - reg_mtime).total_seconds())
        candidates.append((delta, p))
    if not candidates:
        return None
    candidates.sort(key=lambda x: x[0])
    best_delta, best = candidates[0]
    if best_delta > 600:
        print(f"warn: closest spoiler log is {best_delta:.0f}s from regulation mtime: {best.name}")
    return best


def run_companion(exe: Path, regulation: Path, out_toml: Path, oodle_dir: Path | None) -> None:
    with tempfile.TemporaryDirectory() as tmp:
        lot_out = Path(tmp) / "lot_flags.toml"
        cmd = [
            str(exe),
            str(regulation),
            str(CHECKS),
            str(lot_out),
            "--boss-swaps-out",
            str(out_toml),
        ]
        if oodle_dir:
            cmd.insert(4, str(oodle_dir))
        print("running:", " ".join(cmd))
        proc = subprocess.run(cmd, capture_output=True, text=True)
        sys.stdout.write(proc.stdout)
        sys.stderr.write(proc.stderr)
        if proc.returncode != 0:
            raise SystemExit(f"companion failed with exit {proc.returncode}")
        if not out_toml.is_file():
            raise SystemExit(f"companion did not write {out_toml}")


def load_slots_meta() -> tuple[set[int], dict[int, str]]:
    """Return (known entity ids, entity -> English name)."""
    ents: set[int] = set()
    for line in SLOTS_CSV.read_text(encoding="utf-8").splitlines()[1:]:
        if not line.strip():
            continue
        ents.add(int(line.split(";", 1)[0]))

    names: dict[int, str] = {}
    cur_id: int | None = None
    for raw in SLOT_NAMES_EN.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if line.startswith("id ="):
            cur_id = int(line.split("=", 1)[1].strip())
        elif line.startswith("name =") and cur_id is not None:
            val = line.split("=", 1)[1].strip()
            if val.startswith('"""') and val.endswith('"""'):
                val = val[3:-3]
            elif val.startswith('"') and val.endswith('"'):
                val = val[1:-1]
            names[cur_id] = val
            cur_id = None
    return ents, names


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("randomizer_dir", type=Path, help="Seed randomizer/ folder")
    ap.add_argument(
        "--extractor",
        type=Path,
        default=None,
        help="Path to er_checks_extractor.exe (default: companion publish or TEMP build)",
    )
    ap.add_argument("--log", type=Path, default=None, help="Explicit spoiler log path")
    ap.add_argument("--oodle", type=Path, default=None, help="Directory containing oo2core_*.dll")
    ap.add_argument(
        "--keep",
        type=Path,
        default=None,
        help="Keep boss_swaps.toml at this path (default: temp)",
    )
    args = ap.parse_args()

    rando = args.randomizer_dir.resolve()
    regulation = rando / "regulation.bin"
    if not regulation.is_file():
        raise SystemExit(f"missing {regulation}")

    exe = args.extractor
    if exe is None:
        candidates = [
            ROOT / "companion" / "er_checks_extractor" / "bin" / "Release" / "net9.0" / "win-x64" / "er_checks_extractor.exe",
            Path(tempfile.gettempdir()) / "er_checks_slots" / "er_checks_extractor.exe",
        ]
        exe = next((c for c in candidates if c.is_file()), None)
        if exe is None:
            raise SystemExit("pass --extractor path to er_checks_extractor.exe")
    exe = exe.resolve()

    oodle = args.oodle
    if oodle is None:
        for d in (rando, rando.parent):
            if list(d.glob("oo2core_*.dll")):
                oodle = d
                break

    with tempfile.TemporaryDirectory() as tmp:
        out_toml = args.keep.resolve() if args.keep else Path(tmp) / "boss_swaps.toml"
        if args.keep:
            out_toml.parent.mkdir(parents=True, exist_ok=True)
        run_companion(exe, regulation, out_toml, oodle)
        ours = parse_slots_toml(out_toml)

        log_path = args.log
        if log_path is None:
            log_path = pick_spoiler_log(rando, regulation)
        if log_path is None:
            print(f"OK companion wrote {len(ours)} changed slots (no spoiler log to compare)")
            return 0

        log_path = log_path.resolve()
        seed = spoiler_seed(log_path)
        print(f"spoiler: {log_path.name}" + (f" seed={seed}" if seed else ""))
        expected = parse_spoiler_boss_placements(log_path)
        known, names = load_slots_meta()

        mismatches: list[str] = []
        missing: list[str] = []
        extra: list[str] = []
        matched = 0
        same_name = 0

        def same_boss(a: int, b: int) -> bool:
            na, nb = names.get(a), names.get(b)
            return bool(na) and na == nb

        for slot, source in sorted(expected.items()):
            if slot not in known:
                continue
            if slot == source:
                # Identity: companion omits unchanged slots.
                if slot in ours and ours[slot] != slot:
                    mismatches.append(f"slot {slot}: expected self, got {ours[slot]}")
                else:
                    matched += 1
                continue
            got = ours.get(slot)
            if got is None:
                missing.append(f"slot {slot}: expected source {source}, missing from toml")
            elif got == source:
                matched += 1
            elif isinstance(got, int) and same_boss(got, source):
                # Homonyms sharing an NPCParam: name OK if source ids were swapped.
                matched += 1
                same_name += 1
            else:
                mismatches.append(f"slot {slot}: expected source {source}, got {got}")

        for slot, got in sorted(ours.items()):
            if slot not in expected and slot in known:
                # Fixed slots like Patches are never in the Boss placements section.
                if isinstance(got, int) and got == slot:
                    continue
                extra.append(f"slot {slot}: companion has {got}, not in spoiler Boss placements")

        print(
            f"matched {matched}/{len(expected)} spoiler placements"
            + (f" (incl. {same_name} same-name homonyms)" if same_name else "")
            + f"; companion changed slots={len(ours)}; "
            f"mismatches={len(mismatches)} missing={len(missing)} extra={len(extra)}"
        )
        for line in mismatches[:40]:
            print("  MISMATCH", line)
        for line in missing[:40]:
            print("  MISSING", line)
        for line in extra[:40]:
            print("  EXTRA", line)

        if mismatches or missing:
            return 2
        return 0


if __name__ == "__main__":
    raise SystemExit(main())
