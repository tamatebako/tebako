#!/usr/bin/env python3
"""wasi-bootstrap-gate.py — the wasi-wasm32 leg's module gate (spec 17 §1a, tebako#1466).

Usage:
  wasi-bootstrap-gate.py <module>
  wasi-bootstrap-gate.py --self-test

Runs on the STAGED release asset
`tebako-bootstrap-<version>-wasi-wasm32` before any upload — the exact
shipped bytes. A wasm module cannot be launched natively on the runner,
so the leg's smoke is this byte-level gate plus the crate's host-side
unit tests:

  1. the file is a wasm module (the `\\0asm` magic);
  2. it carries the bootstrap's artifact-info card (spec 18 §2.2,
     spec 19 §7) — the marked block `tebako inspect` and a press read
     straight from the bytes;
  3. the card's fields are the bootstrap's contract values: schema
     `artifact-info` 1, artifact `tebako-bootstrap`, era 2, launcher ABI
     1, contract version 2, and a non-empty version.

A missing or malformed card is a NAMED failure (stderr + exit 65).
"""

from __future__ import annotations

import sys

EX_MANIFEST = 65
EX_USAGE = 2

BEGIN = b"--- tebako-artifact-info-v1 ---"
END = b"--- /tebako-artifact-info-v1 ---"
WASM_MAGIC = b"\x00asm"

# The bootstrap's contract values (spec 18; the native loader's
# artifact-info card declares the same set).
WANT = {
    "schema": "artifact-info",
    "schema_version": "1",
    "era": "2",
    "artifact": "tebako-bootstrap",
    "launcher_abi": "1",
    "contract_version": "2",
}


def fail(message: str) -> None:
    print(f"wasi-bootstrap-gate: NAMED FAILURE: {message}", file=sys.stderr)
    sys.exit(EX_MANIFEST)


def card_of(data: bytes) -> dict[str, str]:
    if not data.startswith(WASM_MAGIC):
        fail("the module does not start with the wasm magic (\\0asm)")
    i = data.find(BEGIN)
    if i < 0:
        fail("no artifact-info begin marker — the bootstrap card is missing")
    j = data.find(END, i + len(BEGIN))
    if j < 0:
        fail("no artifact-info end marker — the bootstrap card is torn")
    raw = data[i + len(BEGIN) : j]
    try:
        text = raw.decode("utf-8", "strict")
    except UnicodeDecodeError as e:
        fail(f"the artifact-info card is not UTF-8: {e}")
    fields: dict[str, str] = {}
    for line in text.strip().splitlines():
        if ": " not in line:
            fail(f"malformed artifact-info line: {line!r}")
        key, value = line.split(": ", 1)
        fields[key.strip()] = value.strip().strip('"')
    return fields


def check(data: bytes) -> dict[str, str]:
    fields = card_of(data)
    for key, want in WANT.items():
        got = fields.get(key)
        if got != want:
            fail(f"artifact-info {key} is {got!r}, want {want!r}")
    if not fields.get("version"):
        fail("artifact-info version is empty")
    return fields


def built_card(
    era: str = "2",
    artifact: str = "tebako-bootstrap",
    version: str = "2.8.114",
    launcher_abi: str = "1",
    contract_version: str = "2",
) -> bytes:
    """A module-shaped blob with the card, as the crate embeds it."""
    card = (
        f"\n{BEGIN.decode()}\n"
        "schema: artifact-info\n"
        "schema_version: 1\n"
        f"era: {era}\n"
        f"artifact: {artifact}\n"
        f'version: "{version}"\n'
        f"launcher_abi: {launcher_abi}\n"
        f"contract_version: {contract_version}\n"
        f"\n{END.decode()}\n"
    )
    return b"\x00asm\x01\x00\x00\x00" + b"\x00\x01" + card.encode() + b"\x00" * 16


def self_test() -> int:
    import subprocess
    import tempfile
    from pathlib import Path

    script = str(Path(__file__).resolve())
    bad_cases: list[tuple[str, bytes]] = [
        ("not a wasm module", b"#!/bin/sh\necho hi\n" + built_card()),
        ("no begin marker", b"\x00asm\x01\x00\x00\x00" + b"plain bytes"),
        ("no end marker", b"\x00asm\x01\x00\x00\x00\n" + BEGIN + b"\nschema: artifact-info\n"),
        ("era 1", built_card(era="1")),
        ("wrong artifact", built_card(artifact="tebako-shim")),
        ("wrong contract", built_card(contract_version="1")),
        ("wrong launcher abi", built_card(launcher_abi="9")),
        ("empty version", built_card(version="")),
    ]
    with tempfile.TemporaryDirectory(prefix="wasi-gate-") as tmp:
        good = Path(tmp) / "good.wasm"
        good.write_bytes(built_card())
        r = subprocess.run([sys.executable, script, str(good)], capture_output=True, text=True)
        if r.returncode != 0:
            print(f"wasi-bootstrap-gate: self-test FAIL — a good module was refused: {r.stderr}")
            return 1
        for label, data in bad_cases:
            p = Path(tmp) / "bad.wasm"
            p.write_bytes(data)
            r = subprocess.run([sys.executable, script, str(p)], capture_output=True, text=True)
            if r.returncode != EX_MANIFEST:
                print(
                    f"wasi-bootstrap-gate: self-test FAIL — case '{label}' exited {r.returncode} "
                    f"(want {EX_MANIFEST}): {r.stderr}"
                )
                return 1
            if "NAMED FAILURE" not in r.stderr:
                print(f"wasi-bootstrap-gate: self-test FAIL — case '{label}' did not name its refusal")
                return 1
    print(f"wasi-bootstrap-gate: self-test OK — 1 accepted, {len(bad_cases)} refused by name")
    return 0


def main(argv: list[str]) -> int:
    if len(argv) == 2 and argv[1] == "--self-test":
        return self_test()
    if len(argv) != 2:
        print("usage: wasi-bootstrap-gate.py <module> | --self-test", file=sys.stderr)
        return EX_USAGE
    path = argv[1]
    try:
        with open(path, "rb") as f:
            data = f.read()
    except OSError as e:
        fail(f"cannot read {path}: {e}")
    fields = check(data)
    print(
        "wasi-bootstrap-gate: OK — wasm module carrying the bootstrap artifact-info card "
        f"(version {fields['version']}, era {fields['era']}, contract {fields['contract_version']})"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
