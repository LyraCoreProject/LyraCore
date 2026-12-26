# `.kick`, `.ban`, `.unban` and `.announce` in chat

`docs/commands.md` says that 0.1 has no chat command for these, and `docs/native-operations.md` shows the SQL
that an Operator writes instead. Add them to the staff commands beside `.kill` and `.heal`, with the levels in
`module/src/native/chat/help/commands.rs`.

- `.ban` and `.unban` take an Account name and write `game_account.banned`. `.ban` also ends the Session.
- `.kick` takes a Character name or the selection and ends the World Session.
- `.announce TEXT` sends a system message to everyone who is online.
- Nobody can use `.kick` or `.ban` on an Account of their own level or a higher one.

Parser tests like those of the other commands, and one durable test for `.ban`. Update both documents.

Files: `module/src/gm.rs` (the parser and the four handlers only), the two documents.
