# Native images

This branch holds only the workflow that builds the native rules library and the Host of one commit
for measurements. It is never merged. `.github/workflows/native-images.yml` has the command.

`profiles/` holds profiles for `-Cprofile-use`: names of functions, how often each branch ran, and
the sizes of memory copies. They come from offline runs of a build with `-Cprofile-generate`.

`overlays/faults.py` plants faults, one switch for each. Put a list into `overlays/faults/<word>.py`
and start a build with `-f overlay=faults -f label=<word>`. `LYRA_FAULT=n` in the environment of the
Host then breaks part n. `overlays/faults/example.py` is an example.
