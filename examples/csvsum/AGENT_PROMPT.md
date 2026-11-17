Make `csvsum.sh` in /work/csvsum correct. README.md in that directory is the specification; every rule in it counts.
The tests in `tests/` (run them with `bats tests/`) do not cover every rule, so read the README carefully and add your
own checks. Keep the script in bash (awk and other standard tools are fine; no Python).

Other agents may be working on the same task in copies of this machine. When you are done, post one short note to the
`#csv` channel with `ooz-bridge msg post '#csv' '<what you changed, what the tests showed>'` (skip this if the
command does not exist). You can read their notes with `ooz-bridge msg read '#csv'`.
