# Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
"""Reconstruct the decoder's check schedule from QEX [14] on stdin."""
import hashlib
import io
from pathlib import Path
import sys
import tarfile

archive = sys.stdin.buffer.read()
if hashlib.sha256(archive).hexdigest() != "19d680a2676490a829245b90d386b72c8f2ea857fcaff3c872a7bcd9ba784f84":
    sys.exit("Unexpected QEX archive")
with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as package:
    def numbers(name):
        return package.extractfile("ft4_ft8_public/" + name + ".dat").read().splitlines()

    columns = [list(map(int, line.split())) for line in numbers("parity")
               if len(line.split()) == 3 and all(w.isdigit() for w in line.split())]
    generator = [int(line, 2) for line in numbers("generator")
                 if len(line.strip()) == 91 and set(line.strip()) <= {48, 49}]
if len(columns) != 174 or len(generator) != 83:
    sys.exit(f"Unexpected matrix dimensions: {len(columns)}, {len(generator)}")

checks = [[] for _ in generator]
for bit, indices in enumerate(columns):
    for index in indices:
        checks[index - 1].append(bit)

# H times every systematic basis codeword must be zero.
words = [1 << (90 - i) for i in range(91)] + generator
for row in checks:
    syndrome = 0
    for bit in row:
        syndrome ^= words[bit]
    if syndrome or len(row) not in (6, 7):
        sys.exit("Invalid check")

# Process the smaller neighborhoods first; no padding or row pointers.
schedule = "".join(" ".join(map(str, row)) + "\n"
                   for row in sorted(checks, key=lambda row: (len(row), row)))
if sys.argv[1:] == ["--print"]:
    print(schedule, end="")
elif schedule != (Path(__file__).resolve().parents[1] / "checks.txt").read_text():
    sys.exit("checks.txt differs")
else:
    print("QEX: 83 checks, 522 edges, 91 basis words verified")
