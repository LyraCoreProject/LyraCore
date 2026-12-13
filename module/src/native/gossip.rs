use lyracore_protocol::{
    codec,
    messages::{
        vanilla::{
            opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
            BuyResult, MSG_TABARDVENDOR_ACTIVATE,
        },
        Guid,
    },
    world::Packet,
};
use lyracore_shared::constants::{gossip_option, npc_flags, player_flags};
use spacetimedb::{ConnectionId, ReducerContext, SpacetimeType};

use super::{game_native_player, Rollback, Unhandled};
use crate::gossip::OptionSource;
use crate::talent::ResetOutcome;
use crate::{game_gossip_menu_profile_option, game_gossip_option, Refusal};

#[derive(SpacetimeType)]
pub struct NativeGossipMenu {
    npc_guid: u64,
    source_menu_id: u32,
    options: Vec<NativeGossipOption>,
}

#[derive(SpacetimeType)]
struct NativeGossipOption {
    row_id: u32,
    action: u32,
}

fn complete(ctx: &ReducerContext, connection: ConnectionId) -> Result<(), String> {
    super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_GOSSIP_COMPLETE,
        false,
    )
}

fn hello(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    npc: u64,
) -> Result<(), Refusal> {
    let character = super::actor(ctx, guid)?;
    let spirit_healer = (character.player_flags & player_flags::GHOST != 0)
        .then(|| crate::ghost::spirit_healer_gate(ctx, guid, npc))
        .and_then(Result::ok);
    let (actor, mut npc) = match spirit_healer {
        Some(pair) => pair,
        None => crate::npc_interaction::gate(
            ctx,
            guid,
            npc,
            crate::npc_interaction::NpcService::Gossip,
        )?,
    };
    // GossipHello_npc_AQwar_collector handles this hello before ordinary menu preparation.
    if let Some((item, texts)) = lyracore_shared::gossip::collector(npc.entry) {
        use lyracore_shared::faction::{team_for_race, TEAM_HORDE};
        let (state, stock, goal) =
            crate::game_events::war_effort::collector_stock(ctx, item, npc.faction_template)
                .ok_or("missing War Effort collector objective")?;
        crate::spell::interrupt_on_npc_interaction(ctx, guid);
        clear_menu(ctx, connection)?;
        let reached = stock >= goal;
        let quests = if reached {
            if npc.npc_flags & npc_flags::QUESTGIVER != 0 {
                npc.npc_flags &= !npc_flags::QUESTGIVER;
                npc = npc.update(ctx);
            }
            Vec::new()
        } else {
            let (opcode, body) = codec::build_update_world_state(state, stock as i32);
            super::send_raw(ctx, connection, opcode, body, false);
            if npc.npc_flags & npc_flags::QUESTGIVER == 0 {
                return Ok(());
            }
            codec::quest_menu_items(&super::quest::evaluations(ctx, npc.guid, guid))
        };
        let horde = team_for_race(actor.race()) == TEAM_HORDE;
        let text = texts[2 * usize::from(reached) + usize::from(horde)];
        let message =
            codec::build_gossip_message(npc.guid, if text == 0 { 2 } else { text }, quests, &[]);
        super::send(
            ctx,
            connection,
            ServerOpcodeMessage::SMSG_GOSSIP_MESSAGE(Box::new(message)),
            false,
        )?;
        if reached {
            const EMOTE_ONESHOT_BOW: u32 = 2;
            crate::creatures::rest::play_emote(ctx, npc, EMOTE_ONESHOT_BOW, 0)?;
        }
        return Ok(());
    }
    prepare(ctx, connection, &actor, &npc)
}

pub(super) fn prepare(
    ctx: &ReducerContext,
    connection: ConnectionId,
    actor: &crate::WorldEntity,
    npc: &crate::WorldEntity,
) -> Result<(), Refusal> {
    let guid = actor.guid;
    crate::spell::interrupt_on_npc_interaction(ctx, guid);
    let menu = crate::gossip::active_menu(ctx, npc);
    let source = menu.as_ref().map_or(0, |menu| menu.menu_id);
    let greeting = || match &menu {
        Some(menu) => crate::gossip::open_menu_greeting(ctx, actor, npc, menu),
        None => crate::gossip::open_entry_greeting(ctx, actor, npc),
    };
    send_menu(ctx, connection, guid, npc, source, source, greeting)
}

fn send_menu(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    npc: &crate::WorldEntity,
    source: u32,
    root: u32,
    greeting: impl FnOnce() -> u32,
) -> Result<(), Refusal> {
    let mut options: Vec<_> = if source == 0 {
        ctx.db
            .game_gossip_option()
            .by_entry()
            .filter(npc.entry)
            .map(|row| {
                (
                    row.option_index,
                    codec::GossipOptionView {
                        row_id: row.row_id,
                        icon: row.icon,
                        text: row.text,
                        action: row.action,
                        action_menu_id: row.action_menu_id,
                        cond_type: row.cond_type,
                        cond_value1: row.cond_value1,
                        cond_value2: row.cond_value2,
                    },
                )
            })
            .collect()
    } else {
        ctx.db
            .game_gossip_menu_profile_option()
            .by_menu()
            .filter(source)
            .map(|row| {
                (
                    row.option_index,
                    codec::GossipOptionView {
                        row_id: row.row_id,
                        icon: row.icon,
                        text: row.text,
                        action: row.action,
                        action_menu_id: row.action_menu_id,
                        cond_type: row.cond_type,
                        cond_value1: row.cond_value1,
                        cond_value2: row.cond_value2,
                    },
                )
            })
            .collect()
    };
    options.sort_by_key(|(index, option)| (*index, option.row_id));
    // Quests and the synthesized service options belong to the menu the creature opens with.
    let opening = source == root;
    let mut show_quests = opening && npc.npc_flags & npc_flags::QUESTGIVER != 0;
    let options: Vec<_> = codec::gossip_menu_options(
        options.into_iter().map(|(_, option)| option).collect(),
        opening && npc.npc_flags & npc_flags::VENDOR != 0,
        opening && npc.npc_flags & npc_flags::INNKEEPER != 0,
    )
    .into_iter()
    .filter(|option| {
        let Ok((actor, target)) = crate::gossip::interaction(ctx, guid, npc.guid, option.action)
        else {
            return false;
        };
        if option.action == gossip_option::QUESTGIVER {
            // PrepareGossipMenu suppresses the list if any quest-giver condition fails.
            show_quests = show_quests
                && crate::gossip::condition_gate(
                    ctx,
                    &actor,
                    &target,
                    (option.cond_type, option.cond_value1, option.cond_value2),
                )
                .is_ok();
            return false;
        }
        crate::gossip::select_gate(
            ctx,
            &actor,
            &target,
            &crate::gossip::Selection {
                option_id: 0,
                row_id: option.row_id,
                menu_id: source,
                root_menu_id: root,
                action: option.action,
            },
            OptionSource::Unchecked,
        )
        .is_ok()
    })
    .collect();
    let evals = if show_quests {
        super::quest::evaluations(ctx, npc.guid, guid)
    } else {
        Vec::new()
    };
    let quests = codec::quest_menu_items(&evals);
    // vmangos SendLearnNewTaxiNode returns true even when no node serves this team.
    if options
        .iter()
        .any(|option| option.action == gossip_option::TAXI)
    {
        use crate::taxi::GossipTaxiNode;
        let node = crate::taxi::learn_nearest_node(ctx, guid, npc);
        if matches!(node, GossipTaxiNode::Learned) {
            super::taxi::announce_new_path(ctx, connection, npc.guid)?;
        }
        if quests.is_empty() && !matches!(node, GossipTaxiNode::Known) {
            return clear_menu(ctx, connection);
        }
    }
    // SendPreparedQuest looks up the greeting only for a list, never a single quest.
    if !quests.is_empty() && npc.npc_flags & (npc_flags::GOSSIP | npc_flags::VENDOR) == 0 {
        clear_menu(ctx, connection)?;
        let text = if quests.len() > 1 { greeting() } else { 0 };
        for packet in super::quest::menu(ctx, npc.guid, guid, &evals, text)? {
            super::send_raw(ctx, connection, packet.opcode, packet.body, false);
        }
        return Ok(());
    }
    let text = greeting();
    let mut message = codec::build_gossip_message(npc.guid, text, quests, &options);
    let female =
        crate::helpers::character_by_guid(ctx, guid).is_some_and(|character| character.gender == 1);
    for (item, option) in message.gossips.iter_mut().zip(&options) {
        if let Some(detail) = crate::gossip::option_detail(ctx, source, option.row_id) {
            item.coded = detail.coded;
            if female && !detail.female_text.is_empty() && detail.male_text == item.message {
                item.message = detail.female_text;
            }
        }
    }
    let mut player = ctx
        .db
        .game_native_player()
        .connection_id()
        .find(connection)
        .ok_or("gossip Character is unavailable")?;
    // A filtered list position must retain its meaning until the next menu.
    player.gossip_root_menu_id = root;
    player.gossip_menu = Some(NativeGossipMenu {
        npc_guid: npc.guid,
        source_menu_id: source,
        options: options
            .iter()
            .map(|option| NativeGossipOption {
                row_id: option.row_id,
                action: option.action,
            })
            .collect(),
    });
    ctx.db.game_native_player().connection_id().update(player);
    Ok(super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_GOSSIP_MESSAGE(Box::new(message)),
        false,
    )?)
}

fn clear_menu(ctx: &ReducerContext, connection: ConnectionId) -> Result<(), Refusal> {
    let mut player = ctx
        .db
        .game_native_player()
        .connection_id()
        .find(connection)
        .ok_or("gossip Character is unavailable")?;
    if player.gossip_menu.take().is_some() {
        player.gossip_root_menu_id = 0;
        ctx.db.game_native_player().connection_id().update(player);
    }
    Ok(())
}

fn mark_point_of_interest(
    ctx: &ReducerContext,
    connection: ConnectionId,
    source: u32,
    row_id: u32,
) -> Result<(), String> {
    let Some(point) = crate::gossip::option_point_of_interest(ctx, source, row_id) else {
        return Ok(());
    };
    super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_GOSSIP_POI(Box::new(codec::build_gossip_poi(
            (point.x, point.y),
            point.icon,
            point.flags,
            point.data,
            point.name,
        ))),
        false,
    )
}

fn select(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    npc: u64,
    index: u32,
    code: String,
) -> Result<(), String> {
    let player = ctx
        .db
        .game_native_player()
        .connection_id()
        .find(connection)
        .ok_or("gossip Character is unavailable")?;
    let clicked = player
        .gossip_menu
        .as_ref()
        .filter(|menu| menu.npc_guid == npc)
        .and_then(|menu| {
            menu.options
                .get(index as usize)
                .map(|option| (option.row_id, option.action, menu.source_menu_id))
        });
    // HandleGossipSelectOptionOpcode rejects an empty answer before interrupting auras.
    let coded = clicked.is_some_and(|(row, _, source)| {
        crate::gossip::option_detail(ctx, source, row).is_some_and(|detail| detail.coded)
    });
    if coded && code.is_empty() {
        return Ok(());
    }
    crate::spell::interrupt_on_npc_interaction(ctx, guid);
    // An index the shown menu does not hold gets no packet (vmangos `Player::OnGossipSelect`).
    let Some((row_id, action, source)) = clicked else {
        return Ok(());
    };
    super::actor(ctx, guid)?;
    // A failed interaction leaves the displayed menu alone. Keep the aura interruption
    // above, which HandleGossipSelectOptionOpcode performs before checking the creature.
    let Ok((actor, target)) = crate::gossip::interaction(ctx, guid, npc, action) else {
        return Ok(());
    };
    let target_menu = crate::gossip::apply_selection(
        ctx,
        &actor,
        &target,
        crate::gossip::Selection {
            option_id: index,
            row_id,
            menu_id: source,
            root_menu_id: player.gossip_root_menu_id,
            action,
        },
        OptionSource::Displayed,
        if coded { code } else { String::new() },
    )?;
    // vmangos `Player::OnGossipSelect` marks the point before the next menu, for this action only.
    if action == gossip_option::GOSSIP {
        mark_point_of_interest(ctx, connection, source, row_id)?;
    }
    match action {
        gossip_option::GOSSIP if target_menu == 0 => Ok(()),
        gossip_option::GOSSIP if target_menu == gossip_option::CLOSE_MENU => {
            complete(ctx, connection)?;
            crate::quest::on_creature_talk(ctx, guid, &target);
            Ok(())
        }
        gossip_option::GOSSIP => {
            use crate::game_gossip_menu_profile;
            // Classic-db options can name a submenu it never imported; those close the window.
            let Some(menu) = ctx
                .db
                .game_gossip_menu_profile()
                .menu_id()
                .find(target_menu)
            else {
                return complete(ctx, connection);
            };
            let npc = crate::helpers::acting_entity_by_guid(ctx, npc)
                .ok_or("gossip creature is unavailable")?;
            send_menu(
                ctx,
                connection,
                guid,
                &npc,
                menu.menu_id,
                player.gossip_root_menu_id,
                || crate::gossip::open_menu_greeting(ctx, &actor, &npc, &menu),
            )
            .map_err(|reason| reason.to_string())
        }
        gossip_option::VENDOR | gossip_option::ARMORER => Ok(super::economy::vendor(
            ctx,
            connection,
            guid,
            npc,
            target_menu,
        )?),
        gossip_option::TRAINER => Ok(super::trainer::list(ctx, connection, guid, npc)?),
        gossip_option::BANKER => Ok(super::economy::bank(ctx, connection, guid, npc)?),
        gossip_option::TAXI => Ok(super::taxi::open_menu(ctx, connection, guid, npc)?),
        gossip_option::INNKEEPER => {
            complete(ctx, connection)?;
            super::send_raw(
                ctx,
                connection,
                codec::SMSG_BINDER_CONFIRM_OPCODE,
                npc.to_le_bytes().to_vec(),
                false,
            );
            Ok(())
        }
        gossip_option::UNLEARNTALENTS => {
            complete(ctx, connection)?;
            let packet = wipe_confirm(npc, crate::talent::reset_offer(ctx, guid)?);
            super::send_raw(ctx, connection, packet.opcode, packet.body, false);
            Ok(())
        }
        gossip_option::UNLEARNPETSKILLS => {
            complete(ctx, connection)?;
            super::pet::untrain_confirm(ctx, connection, guid)
        }
        gossip_option::SPIRITHEALER => {
            complete(ctx, connection)?;
            super::death::confirm_spirit_healer(ctx, connection, npc)
        }
        gossip_option::SPIRITGUIDE => hello(ctx, connection, guid, npc).map_err(Into::into),
        gossip_option::BATTLEFIELD => super::battleground::hello(ctx, connection, guid, npc),
        gossip_option::AUCTIONEER => super::auction::hello(ctx, connection, guid, npc),
        gossip_option::STABLEPET => {
            let pets = crate::creatures::stable::list_stabled_pets(ctx, guid, npc)
                .map_err(|reason| reason.to_string())?;
            super::send(ctx, connection, super::stable::listing(npc, pets), false)
        }
        gossip_option::TABARDDESIGNER => {
            complete(ctx, connection)?;
            super::send(
                ctx,
                connection,
                ServerOpcodeMessage::MSG_TABARDVENDOR_ACTIVATE(MSG_TABARDVENDOR_ACTIVATE {
                    guid: Guid::new(npc),
                }),
                false,
            )
        }
        gossip_option::PETITIONER => {
            complete(ctx, connection)?;
            super::send(
                ctx,
                connection,
                ServerOpcodeMessage::SMSG_PETITION_SHOWLIST(Box::new(
                    codec::build_petition_showlist(npc),
                )),
                false,
            )
        }
        _ => complete(ctx, connection),
    }
}

fn wipe_confirm(trainer: u64, cost: u32) -> Packet {
    let mut body = trainer.to_le_bytes().to_vec();
    body.extend_from_slice(&cost.to_le_bytes());
    Packet {
        opcode: codec::MSG_TALENT_WIPE_CONFIRM_OPCODE,
        body,
    }
}

fn wipe_replies(
    outcome: ResetOutcome,
    quote: impl FnOnce() -> Result<u32, String>,
) -> Result<Vec<Packet>, String> {
    let mut replies = Vec::new();
    match outcome {
        ResetOutcome::Paid(_) => return Ok(replies),
        ResetOutcome::NothingSpent => {}
        ResetOutcome::NotEnoughMoney(_) => {
            let failure = ServerOpcodeMessage::SMSG_BUY_FAILED(Box::new(codec::build_buy_failed(
                0,
                0,
                BuyResult::NotEnoughMoney,
            )));
            replies.push(lyracore_protocol::world::encode(&failure).map_err(|e| e.to_string())?);
        }
    }
    replies.push(wipe_confirm(0, quote()?));
    Ok(replies)
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let handled: Result<(), Rollback> = match message {
        ClientOpcodeMessage::CMSG_GOSSIP_HELLO(c) => {
            Ok(hello(ctx, connection, guid, c.guid.guid())?)
        }
        ClientOpcodeMessage::CMSG_GOSSIP_SELECT_OPTION(c) => select(
            ctx,
            connection,
            guid,
            c.guid.guid(),
            c.gossip_list_id,
            c.unknown.map(|answer| answer.code).unwrap_or_default(),
        )
        .map_err(|reason| Rollback::reply(ServerOpcodeMessage::SMSG_GOSSIP_COMPLETE, reason)),
        ClientOpcodeMessage::CMSG_BINDER_ACTIVATE(c) => {
            let Ok(actor) = super::actor(ctx, guid) else {
                return Ok(());
            };
            let binder = c.guid.guid();
            if actor.dead
                || actor.health == 0
                || crate::npc_interaction::serving_npc(
                    ctx,
                    &actor,
                    binder,
                    crate::npc_interaction::NpcService::Innkeeper,
                )
                .is_err()
            {
                return Ok(());
            }
            crate::spell::interrupt_on_npc_interaction(ctx, guid);
            let Ok(home) = crate::character::set_home(ctx, guid) else {
                return Ok(());
            };
            // EffectBind sends the local area. Recall still needs the enclosing zone.
            let area = crate::terrain::area_id_at(ctx, home.home_map, home.home_x, home.home_y)
                .unwrap_or_default();
            let (opcode, body) = codec::build_bind_point_update(
                [home.home_x, home.home_y, home.home_z],
                home.home_map,
                area,
            );
            super::send_raw(ctx, connection, opcode, body, false);
            let (opcode, body) = codec::build_player_bound(binder, area);
            super::send_raw(ctx, connection, opcode, body, false);
            Ok(complete(ctx, connection)?)
        }
        ClientOpcodeMessage::MSG_TALENT_WIPE_CONFIRM(c) => {
            super::actor(ctx, guid)?;
            let outcome = crate::talent::do_reset_talents(ctx, guid, c.wiping_npc.guid())
                .map_err(Rollback::silent)?;
            if matches!(outcome, ResetOutcome::Paid(_)) {
                // WorldSession::HandleTalentWipeConfirmOpcode casts the visual from the trainer.
                let trainer_guid = c.wiping_npc.guid();
                if let Ok(trainer) = crate::helpers::live_entity(ctx, trainer_guid) {
                    if let Err(reason) = crate::spell::cast_triggered(
                        ctx,
                        trainer_guid,
                        14_867,
                        trainer.level as u8,
                        guid,
                    ) {
                        spacetimedb::log::info!("talent wipe visual on {guid} refused: {reason}");
                    }
                }
            }
            // Refusals commit Feign Death removal and any price decay.
            for packet in wipe_replies(outcome, || crate::talent::reset_offer(ctx, guid))? {
                super::send_raw(ctx, connection, packet.opcode, packet.body, false);
            }
            Ok(())
        }
        other => return Err(Unhandled::Declined(other)),
    };
    Ok(handled?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wipe_refusals_quote_the_price_with_an_empty_guid_after_any_buy_error() {
        let confirm = Packet {
            opcode: 0x02aa,
            body: vec![0, 0, 0, 0, 0, 0, 0, 0, 0x50, 0xc3, 0, 0],
        };
        let nothing = wipe_replies(ResetOutcome::NothingSpent, || Ok(50_000)).unwrap();
        assert_eq!(nothing.as_slice(), std::slice::from_ref(&confirm));
        let short = wipe_replies(ResetOutcome::NotEnoughMoney(50_000), || Ok(50_000)).unwrap();
        let failure = Packet {
            opcode: 0x01a5,
            body: vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2],
        };
        assert_eq!(short, [failure, confirm]);
        assert!(wipe_replies(ResetOutcome::Paid(50_000), || panic!())
            .unwrap()
            .is_empty());
    }
}
