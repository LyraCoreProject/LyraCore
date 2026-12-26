# Every client request has a limit

Only logons and chat have one, so a single client can slow the Realm for everyone
(`docs/release-notes-0.1.md`). `module/src/native/chat_flood.rs` holds the chat limit: a window per
Connection, limits from the Realm settings, and a refusal the client understands.

Give the other request opcodes a limit of the same shape. Group them by cost, for example item and mail
queries, inventory moves, casts, movement. Measure nothing on a live Realm: take the first numbers from the
rate at which a client can send the request by hand, times five. Over the limit the request is dropped, and
a Connection that stays over it is closed. No table write per request.

Files: `module/src/native/`, except `chat.rs` and `chat/`.
