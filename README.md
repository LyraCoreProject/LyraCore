# Native images

This branch holds only the workflow that builds the native rules library and the Host of one commit
for measurements. It is never merged. `.github/workflows/native-images.yml` has the command.

`profiles/` holds profiles for `-Cprofile-use`: names of functions, how often each branch ran, and
the sizes of memory copies. They come from offline runs of a build with `-Cprofile-generate`.
