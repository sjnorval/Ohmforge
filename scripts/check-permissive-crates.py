#!/usr/bin/env python3
"""Fail if a MIT OR Apache-2.0 interop crate depends on an AGPL workspace crate.

Checks cargo metadata for slabvolt-netlist, slabvolt-parts, slabvolt-bom, slabvolt-kicad and slabvolt-circuit-format: each must
be licensed MIT OR Apache-2.0, and none of their normal, optional, build or
dev dependencies may be a workspace crate licensed AGPL-3.0-or-later.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys

PERMISSIVE = ("slabvolt-netlist", "slabvolt-parts", "slabvolt-bom", "slabvolt-kicad", "slabvolt-circuit-format")
EXPECTED = "MIT OR Apache-2.0"


def main() -> int:
    root = os.path.abspath(os.path.join(os.path.dirname(__file__), os.pardir))
    cmd = [
        "cargo",
        "metadata",
        "--format-version",
        "1",
        "--no-deps",
        "--locked",
        "--manifest-path",
        os.path.join(root, "Cargo.toml"),
    ]
    # Prefer the workspace cargo if CARGO is set (as rust-toolchain wrappers do).
    env = os.environ.copy()
    proc = subprocess.run(cmd, check=False, capture_output=True, text=True, cwd=root, env=env)
    if proc.returncode != 0:
        sys.stderr.write(proc.stdout)
        sys.stderr.write(proc.stderr)
        sys.stderr.write(f"check-permissive-crates: cargo metadata failed ({proc.returncode})\n")
        return proc.returncode
    meta = json.loads(proc.stdout)
    packages = {p["name"]: p for p in meta["packages"]}
    members = set()
    for mid in meta["workspace_members"]:
        # "slabvolt-parts 0.0.1 (path+file://...)"
        members.add(mid.split(" ", 1)[0])

    errors: list[str] = []
    for name in PERMISSIVE:
        pkg = packages.get(name)
        if pkg is None:
            errors.append(f"{name}: not in cargo metadata")
            continue
        license_ = pkg.get("license") or ""
        if license_ != EXPECTED:
            errors.append(f"{name}: license is {license_!r}, expected {EXPECTED!r}")
        for dep in pkg.get("dependencies", []):
            dep_name = dep["name"]
            if dep_name not in members:
                continue
            dep_pkg = packages[dep_name]
            dep_license = dep_pkg.get("license") or ""
            if "AGPL" in dep_license.upper():
                kind = dep.get("kind") or "normal"
                optional = " optional" if dep.get("optional") else ""
                errors.append(
                    f"{name}: {kind}{optional} dependency {dep_name} is licensed {dep_license}"
                )

    if errors:
        sys.stderr.write("check-permissive-crates: failed\n")
        for e in errors:
            sys.stderr.write(f"  {e}\n")
        sys.stderr.write(
            "Interop crates (slabvolt-netlist, slabvolt-parts, slabvolt-bom, slabvolt-kicad, slabvolt-circuit-format) are MIT OR "
            "Apache-2.0 and must not depend on an AGPL workspace crate, including "
            "optional and dev dependencies.\n"
        )
        return 1
    print(
        "check-permissive-crates: ok "
        "(slabvolt-netlist, slabvolt-parts, slabvolt-bom, slabvolt-kicad, slabvolt-circuit-format are MIT OR Apache-2.0 "
        "with no AGPL workspace deps)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
