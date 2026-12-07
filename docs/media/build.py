# Builds the README's animations as GIFs (GitHub's app does not play animated SVG, and Safari plays them slowly):
# - the light and dark variants of each drawing in src/ (README.md shows them with <picture>, which follows the
#   reader's GitHub theme), drawn at twice the size shown, so they stay sharp on high-density screens;
# - terminal.gif, the harness race in a terminal, from race.cast through svg-term;
# - doom-1337.gif, the wall of 1337 Doom screens, from a video of github.com/jb41/ooz-doom (only when asked for).
# Each frame is the animation frozen at its exact time in headless Chrome; ffmpeg turns the frames into a GIF.
# Needs Google Chrome, ffmpeg and svg-term (npm install -g svg-term-cli).
# Run: python3 docs/media/build.py [fork-judge agent-life terminal]   (no names: all three)
#      DOOM_MP4=~/ooz-doom/media/doom-1337-agents.mp4 python3 docs/media/build.py doom
import math, os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).parent
CHROME = os.environ.get("CHROME", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
# GitHub's page colours, and the colours the dark variant swaps in (the light ones are the drawings' own).
BG = {"light": "#ffffff", "dark": "#0d1117"}
DARK = {"--ink": "#e6edf3", "--soft": "#9198a1", "--line": "#6e7681", "--node": "#0d1117", "--run": "#4493f8",
        "--sleep": "#ab7df8", "--best": "#3fb950", "--badge": "#161b22"}


def frames(svg: str, out: Path, w: int, h: int, bg: str, fps: float, secs: float, scale: int):
    """PNG frames of an animated SVG, each frozen at its time (paused animations with a negative delay), shown in an
    <img> on a page of colour bg, as GitHub shows a README image."""
    def one(i):
        d = Path(tempfile.mkdtemp())
        try:
            pause = f"* {{ animation-play-state: paused !important; animation-delay: -{i / fps:.4f}s !important; }}"
            (d / "f.svg").write_text(svg.replace("</style>", pause + "</style>", 1))
            (d / "p.html").write_text(f'<html><body style="margin:0;background:{bg}">'
                                      f'<img src="f.svg" width="{w}" height="{h}"></body></html>')
            png = out / f"{i:04d}.png"
            for _ in range(3):  # a headless Chrome now and then exits without a screenshot; try that frame again
                subprocess.run([CHROME, "--headless", "--disable-gpu", "--hide-scrollbars", f"--user-data-dir={d}/u",
                                f"--force-device-scale-factor={scale}", f"--window-size={w},{h}",
                                f"--screenshot={png}", f"file://{d}/p.html"],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=60)
                if png.exists():
                    break
            else:
                raise RuntimeError(f"Chrome made no screenshot for frame {i} of {out.name}")
        finally:
            shutil.rmtree(d, ignore_errors=True)
    out.mkdir(parents=True, exist_ok=True)
    with ThreadPoolExecutor(8) as ex:
        list(ex.map(one, range(round(fps * secs))))


def gif(frame_dir: Path, fps: float, colors: int, out: Path):
    """Flat colours need no dithering; only the changed rectangle of each frame is stored."""
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-framerate", str(fps), "-i", f"{frame_dir}/%04d.png",
                    "-vf", f"split[a][b];[a]palettegen=stats_mode=diff:max_colors={colors}[p];"
                    "[b][p]paletteuse=dither=none:diff_mode=rectangle", "-loop", "0", str(out)], check=True)
    print(f"{out.name}: {out.stat().st_size // 1024} KB")


def size_and_loop(svg: str):
    w, h = (float(x) for x in re.search(r'<svg[^>]*?width="([\d.]+)"[^>]*?height="([\d.]+)"', svg).groups())
    secs = float(re.search(r"animation-duration:\s*([\d.]+)s", svg).group(1))
    return math.ceil(w), math.ceil(h), secs


def drawing(name: str, tmp: Path):
    text = (HERE / "src" / f"{name}.svg").read_text()
    w, h, secs = size_and_loop(text)
    root = "; ".join(f"{k}: {v}" for k, v in DARK.items())
    for theme, svg in [("light", text.replace("    /* dark */\n", "")),
                       ("dark", text.replace("    /* dark */\n", f"    :root {{ {root}; }}\n"))]:
        frames(svg, tmp / f"{name}-{theme}", w, h, BG[theme], 15, secs, 2)
        gif(tmp / f"{name}-{theme}", 15, 64, HERE / f"{name}-{theme}.gif")


def terminal(tmp: Path):
    # One variant for both themes: the page around the window has the window's own colour, so its corners vanish.
    svg_path = tmp / "terminal.svg"
    subprocess.run(["svg-term", "--in", str(HERE / "race.cast"), "--out", str(svg_path), "--window",
                    "--width", "124", "--height", "30", "--padding", "14"], check=True)
    svg = svg_path.read_text()
    w, h, secs = size_and_loop(svg)
    window = re.search(r"\.a\{fill:(#[0-9a-fA-F]+)\}", svg).group(1)
    frames(svg, tmp / "terminal", w, h, window, 10, secs, 1)
    gif(tmp / "terminal", 10, 32, HERE / "terminal.gif")


def doom(tmp: Path):
    """The wall of 1337 Doom screens spelling DOOM (media/doom-1337-agents.mp4 of github.com/jb41/ooz-doom, its path
    in DOOM_MP4): 16 moments of the 68 s video, most from the seconds in which the word appears, the first and the
    last held longer. Small and in 32 colours, because every pixel of the wall changes and the file must stay under
    400 KB."""
    src = os.environ.get("DOOM_MP4")
    if not src or not Path(src).expanduser().is_file():
        sys.exit("doom: set DOOM_MP4 to media/doom-1337-agents.mp4 of github.com/jb41/ooz-doom")
    d = tmp / "doom"
    d.mkdir()
    moments = [0, 4, 5, 6, 7, 8, 9, 10, 12, 14, 17, 21, 27, 36, 48, 67.8]  # seconds of the video
    holds = [0.7] + [0.16] * (len(moments) - 2) + [3]  # seconds each one stays on screen
    for i, t in enumerate(moments):
        subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-ss", str(t), "-i", str(Path(src).expanduser()),
                        "-frames:v", "1", "-vf", "scale=480:116:flags=area", str(d / f"{i:04d}.png")], check=True)
    last = len(moments) - 1  # the concat list names the last frame twice, or its hold is dropped
    (d / "list.txt").write_text("".join(f"file '{i:04d}.png'\nduration {h}\n" for i, h in enumerate(holds))
                                + f"file '{last:04d}.png'\n")
    out = HERE / "doom-1337.gif"
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-f", "concat", "-i", str(d / "list.txt"), "-vf",
                    "split[a][b];[a]palettegen=stats_mode=full:max_colors=32[p];[b][p]paletteuse=dither=none",
                    "-fps_mode", "vfr", "-loop", "0", str(out)], check=True)
    print(f"{out.name}: {out.stat().st_size // 1024} KB")


if __name__ == "__main__":
    names = sys.argv[1:] or [p.stem for p in sorted((HERE / "src").glob("*.svg"))] + ["terminal"]
    with tempfile.TemporaryDirectory() as tmp:
        for name in names:
            {"terminal": terminal, "doom": doom}.get(name, lambda t: drawing(name, t))(Path(tmp))
