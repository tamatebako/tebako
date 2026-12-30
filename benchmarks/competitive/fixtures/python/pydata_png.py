#!/usr/bin/env python3
"""Shared pydata-png fixture: deterministic computation + PNG output.

Pure standard library (no wheels, no network): computes a small table and
writes a deterministic 64x64 PNG to argv[1] via zlib + struct.
"""
import hashlib
import struct
import sys
import zlib


def chunk(tag: bytes, data: bytes) -> bytes:
    return (
        struct.pack(">I", len(data))
        + tag
        + data
        + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
    )


def main() -> int:
    out = sys.argv[1]
    rows = []
    acc = 0
    for y in range(64):
        row = bytearray([0])
        for x in range(64):
            v = (x * x + y * y + acc) % 251
            acc = (acc * 31 + v) % 65537
            row.extend((v, (v * 3) % 256, (255 - v) % 256))
        rows.append(bytes(row))
    raw = b"".join(rows)
    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", 64, 64, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )
    with open(out, "wb") as f:
        f.write(png)
    digest = hashlib.sha256(png).hexdigest()
    print(f"png bytes={len(png)} sha256={digest} acc={acc}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
