# Split the script importer

`importer/src/eventai_vmangos_scripts.rs` has over 7,500 lines: the source reader, the command compiler, the
starters, the findings and their tests. Move each part to its own file under
`importer/src/eventai_vmangos_scripts/`, tests beside the code they test. Moves only: no renames, no changed
output, no changed findings, and visibility no wider than `pub(super)` where that is enough.

Files: `importer/src/eventai_vmangos_scripts.rs` and the new folder.
