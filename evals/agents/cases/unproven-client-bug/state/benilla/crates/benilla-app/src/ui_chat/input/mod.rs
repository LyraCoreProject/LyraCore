//! The submitted-line side of the chat: [`drain_chat_input`] executes what [`parse`] resolved and
//! the `ConsoleExec` lines the VM queues; [`send`] applies `SendChatMessage`, `RandomRoll`,
//! `RequestTimePlayed`, `UninviteByName`, `SendAddonMessage` and the channel verbs inside their
//! calls, and [`emote`] `DoEmote` (`0x5ef560`): the eligibility gate, the asleep gate, the stow,
//! the posture, then `CMSG_TEXT_EMOTE`. Own sends are never echoed locally; the server echoes
//! them.


// …
pub(super) fn drain_chat_input(
    mut vm: crate::script_calls::VmWith<(
        Res<'static, Selection>,
        ResMut<'static, crate::ui_party::GroupState>,
        ResMut<'static, crate::names::NameCache>,
        MessageWriter<'static, crate::creature_anim::CastEvent>,
        ResMut<'static, crate::creature_anim::PlaySeq>,
        ChatOut<'static>,
        // The dev probes read the relation inputs a call can write.
        ChatProbes<'static, 'static>,
    )>,
    chat_log: Res<super::feed::ChatLog>,
    commands: Res<NetCommands>,
    // The entity is `/castvis`'s fallback.
    self_player: Query<(Entity, &MovementState, &GlobalTransform), With<SelfPlayer>>,
    mut go_targets: MessageWriter<crate::creature_anim::SpellGoTargets>,
    table: Res<super::commands::SlashCommands>,
) {
    // The lines are taken in turns, and a line's Lua runs between them with the host lent, so a
    // call it makes applies inside its verb, before the next line is taken.
    let mut lines: Option<std::vec::IntoIter<(String, ParsedChat)>> = None;
    while let Some(work) = vm.turn(|script, parts| {
        let (selection, mut group, mut names, mut cast_events, mut play_seq, mut chat_out, probes) =
            parts;
        let ChatProbes {
            camera: world_camera,
            clock,
            world,
            stores,
            self_store,
            factions,
            reputations,
            guids,
            kinds,
            self_guid,
        } = &probes;
        let script = script?;
        let lines = lines.get_or_insert_with(|| {
            let mut queue = Vec::new();
            // The dev instruments, from their host `SlashCmdList` rows once the stock
            // `ChatEdit_ParseText` has found no built-in (dev builds), and probe lines.
            for raw in script.take_chat_input() {
                let msg = raw.trim();
                if msg.is_empty() {
                    continue;
                }
                // A probe's line with no slash is a SAY, which is also how a `.gm`-style server
                // command travels; a typed one goes out through the stock `ChatEdit_SendText`
                // instead.
                if !msg.starts_with('/') {
                    let cmd = ClientCommand::Chat {
                        kind: super::edit::SendType::Say.wire(),
                        target: None,
                        text: msg.to_string(),
                        language: None,
                    };
                    if commands.0.send(cmd).is_err() {
                        warn!("chat: not connected; line dropped");
                    }
                    continue;
                }
                queue.push((msg.to_string(), parse_line(&table, msg)));
            }
            queue.into_iter()
        });
        for (msg, parsed) in lines.by_ref() {
            let msg = msg.as_str();
            match parsed {
                // `/r` is the stock `ChatEdit_ParseText`'s REPLY arm; a typed one never gets here.
                ParsedChat::Reply { .. } => {}
                // …
            }
        }
        None
    }) { /* … */ }
}

impl LineLua {
    fn run(self, script: &mut benilla_ui::script::UiScript, chat_log: &super::feed::ChatLog) {
        match self {
            // …
            LineLua::Slash { slashed, cmd, args } => {
                if slashed && script.run_slash_command(&cmd, &args) {
                    return;
                }
                // `HELP_TEXT_SIMPLE`, the reference's unknown-command reply
                // (`ChatFrame.lua:2205`), a plain chat line with no message-catalog surface or
                // sound.
                if let Some(text) = script
                    .lua()
                    .globals()
                    .get::<String>("HELP_TEXT_SIMPLE")
                    .ok()
                    .filter(|t| !t.is_empty())
                {
                    chat_log.push_event(super::event::ChatEvent::text_only(
                        super::event::ChatEventKind::System,
                        text,
                    ));
                }
            }
        }
    }
}
