# Agent fork store: visualization sources

Visualization: https://claude.ai/artifact/WRHqWLAw9vaeXmcdbfb3hn (version 7, 2026-11-24: current names: daemon, proxy, `OOZ_*`).

- `gen.py` generates an example store (part A: Claude Code in a box, fork ×3, judge; part B: Hermes with an alarm
  and a doorbell) and fills the template with that data.
- `template.html` is the page: graph, record inspector, history, files on disk, channels, alarm, blobs.

```sh
python3 -I gen.py template.html explorer.html
```

The output is a self-contained HTML file (fonts from Google Fonts, everything else inline). IDs, hashes, contents and amounts are made up.
