#!/usr/bin/env python3
"""Reference implementation of the csvsum task (judge side only, never given to agents)."""
import argparse
import csv
import re
import sys

p = argparse.ArgumentParser()
p.add_argument("-d", default=",")
p.add_argument("file")
a = p.parse_args()
with open(a.file, newline="", encoding="utf-8-sig") as f:
    rows = list(csv.reader(f, delimiter=a.d))
if not rows:
    sys.exit(0)
header, data = rows[0], rows[1:]
number = re.compile(r"^-?[0-9]+(\.[0-9]+)?$")
for i, name in enumerate(header):
    values = [r[i] if i < len(r) else "" for r in data]
    if all(v == "" or number.match(v) for v in values):
        s = sum(float(v) for v in values if v != "")
        print(f"{name}\t{int(s) if s == int(s) else '%.6g' % s}")
