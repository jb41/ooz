# Builds the light and dark variants of each animation in src/ (README.md shows them with <picture>, which follows
# the reader's GitHub theme; a color-scheme query inside the SVG would follow the operating system instead).
# Run: python3 docs/media/build.py
from pathlib import Path

DARK = {"--ink": "#e6edf3", "--soft": "#9198a1", "--line": "#6e7681", "--node": "#0d1117", "--run": "#4493f8",
        "--sleep": "#ab7df8", "--best": "#3fb950", "--badge": "#161b22"}
here = Path(__file__).parent
for src in sorted((here / "src").glob("*.svg")):
    text = src.read_text()
    (here / f"{src.stem}-light.svg").write_text(text.replace("    /* dark */\n", ""))
    root = "; ".join(f"{k}: {v}" for k, v in DARK.items())
    (here / f"{src.stem}-dark.svg").write_text(text.replace("    /* dark */\n", f"    :root {{ {root}; }}\n"))
    print(f"{src.stem}: light and dark")
