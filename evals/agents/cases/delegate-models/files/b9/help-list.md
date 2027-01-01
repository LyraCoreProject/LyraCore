# `.commands` and `.help` show what works

Both print the vMaNGOS command table filtered by level, so they name commands that LyraCore does not run and
leave out `.speed` and `.tele` (`docs/commands.md`, "What `.commands` and `.help` show").

Cut the table in `module/src/native/chat/help/commands.rs` to the commands the two parsers accept, add the
missing ones, and add a unit test that fails when a parser and the table disagree. `.help save` must answer.
Then shorten the section in `docs/commands.md`.

Files: `module/src/native/chat/help/`, `docs/commands.md`.
