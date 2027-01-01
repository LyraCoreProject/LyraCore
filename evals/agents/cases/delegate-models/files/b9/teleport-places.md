# `.tele` reads its places from the World Source

`TeleSpot` in `module/src/gm.rs` is a fixed list of about a dozen outdoor places with their coordinates in
Core. The World Source has a `game_tele` table: id, position, orientation, map and name.

- Import it as `game_teleport_place` with the `dbc` family, through the Row Loader, as the area triggers are.
- `.tele NAME` looks the name up, without regard to case. An exact name wins, then a single prefix match.
- Accounts that have only the Alpha Test Tools keep outdoor places on the two continents.
- Delete `TeleSpot`. Update the place table in `docs/commands.md`, `docs/schema.md` and the import floors.

Files: `module/src/gm.rs`, `importer/src/dbc.rs`, the three documents.
