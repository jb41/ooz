#!/usr/bin/env python3
"""Join the wrapped lines of a release's notes (stdin to stdout).

CHANGELOG.md is wrapped at 120 columns, and GitHub shows every newline in a release's notes as a line break, so the
release workflow (.github/workflows/release-notes.yml) joins each paragraph and list item back into one line. Code
blocks, tables, headings and blank lines stay as they are.
"""
import re
import sys

BLOCK = re.compile(r"\s*([-*>|#]|\d+\.\s|```)")


def join(text: str) -> str:
    out: list[str] = []
    fence = False
    for line in text.splitlines():
        if line.lstrip().startswith("```"):
            fence = not fence
            out.append(line)
            continue
        prev = out[-1] if out else ""
        continues = (
            not fence
            and line.strip()
            and not BLOCK.match(line)
            and prev.strip()
            and not re.match(r"\s*(#|\||```)", prev)
        )
        if continues:
            out[-1] = prev.rstrip() + " " + line.strip()
        else:
            out.append(line)
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    sys.stdout.write(join(sys.stdin.read()))
