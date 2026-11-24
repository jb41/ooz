# Agent fork store: visualization sources

Visualization: [explorer.html](explorer.html), a self-contained page (fonts inlined, nothing loaded from the network):
open the file in a browser.

- `gen.py` generates an example store (part A: Claude Code in a box, fork ×3, judge; part B: Hermes with an alarm
  and a doorbell) and fills the template with that data.
- `template.html` is the page: graph, record inspector, history, files on disk, channels, alarm, blobs.

After a change to either file, rebuild the page and commit it with them:

```sh
python3 -I gen.py template.html explorer.html
```

IDs, hashes, contents and amounts are made up.
