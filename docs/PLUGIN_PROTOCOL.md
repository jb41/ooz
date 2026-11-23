# World plugin protocol (`ooz-world-*`)

The protocol now lives in the binary, next to a complete minimal plugin and the steps to add a backend:
`ooz help backends` (source: [crates/ooz/help/backends.md](../crates/ooz/help/backends.md), the plugin:
[crates/ooz/help/my-world.py](../crates/ooz/help/my-world.py)). The conformance check is
[plugins/conformance.py](../plugins/conformance.py); `ooz up` also writes it to `.ooz/plugins/conformance.py`.
