# Media for the README

- `src/fork-judge.svg`, `src/agent-life.svg`: the animations, drawn by hand with CSS keyframes. `python3 build.py`
  writes their `-light` and `-dark` variants, which the README shows with `<picture>` so they follow the reader's
  GitHub theme. The numbers in them come from real runs: the harness race in examples/c4 and `demo/m2.sh`.
- `terminal.svg`: the harness race in a terminal, from an asciicast of the real outputs (typed commands, waits sped
  up), rendered with [svg-term](https://github.com/marionebl/svg-term-cli):
  `svg-term --in race.cast --out terminal.svg --window --width 120 --height 30 --padding 14`.
