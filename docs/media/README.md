# Media for the README

GIFs, because GitHub's app does not play animated SVG and Safari plays them slowly. `python3 build.py` makes all of
them again (it needs Google Chrome, ffmpeg and svg-term); `python3 build.py terminal` makes one.

- `src/fork-judge.svg`, `src/agent-life.svg`: the drawings, by hand, animated with CSS keyframes. The build makes a
  light and a dark GIF of each at twice the size shown, and the README picks one with `<picture>`, which follows the
  reader's GitHub theme. The numbers in them come from real runs: the harness race in examples/c4 and `demo/m2.sh`.
- `race.cast`: the harness race in a terminal, an asciicast of the real outputs (typed commands, waits sped up). The
  build renders it with [svg-term](https://github.com/marionebl/svg-term-cli) and makes `terminal.gif`, one for both
  themes.
- `doom-1337.gif`: 1337 agents whose Doom screens spell DOOM, from `media/doom-1337-agents.mp4` of
  [ooz-doom](https://github.com/jb41/ooz-doom). The video is not in this repo, so the build makes it only when asked:
  `DOOM_MP4=PATH python3 build.py doom`. 16 moments of the 68 s video at 480x116 in 32 colours, to stay under 400 KB.
