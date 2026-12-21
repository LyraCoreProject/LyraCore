use lyracore_protocol::{
    codec,
    messages::{
        vanilla::{
            opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
            BuyResult, QuestItem, MSG_TABARDVENDOR_ACTIVATE,
        },
        Guid,
    },
    world::Packet,
};
use lyracore_shared::constants::{go_type, gossip_option, localized_text, npc_flags, player_flags};
use spacetimedb::{ConnectionId, ReducerContext, SpacetimeType};

use super::{game_native_player, Rollback, Unhandled};
use crate::creatures::windsor;
use crate::creatures::{artorius, simone};
use crate::creatures::{darkshore_follow, obsidion, omarion, plucky, redpath, regional_ai};
use crate::encounter::dungeons::zulfarrak;
use crate::encounter::krug;
use crate::gameobject::{game_gameobject_query, GameObject};
use crate::gossip::{OptionSource, Visibility};
use crate::npc_interaction::NpcService;
use crate::talent::ResetOutcome;
use crate::{game_gossip_menu_profile_option, game_gossip_option, Refusal};

mod emissary;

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
    crate::creatures::eventai::movement::pause_for_interaction(ctx, &npc);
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

pub(crate) fn reopen(ctx: &ReducerContext, actor: &crate::WorldEntity, npc: &crate::WorldEntity) {
    if let Some(player) = super::world_session(ctx, actor.guid) {
        let _ = prepare(ctx, player.connection_id, actor, npc);
    }
}

// GossipHello_npc_res_fixer, broadcast text 8995.
fn res_fixer(entry: u32) -> Option<&'static str> {
    matches!(entry, 13856 | 13857).then_some("Click here to remove res effects and repair all gear")
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep menu preparation branches together with shared visibility checks"
)]
pub(super) fn prepare(
    ctx: &ReducerContext,
    connection: ConnectionId,
    actor: &crate::WorldEntity,
    npc: &crate::WorldEntity,
) -> Result<(), Refusal> {
    let guid = actor.guid;
    crate::spell::interrupt_on_npc_interaction(ctx, guid);
    if let Some((text, _, lines)) = crate::battleground::armor_menu(ctx, guid, npc) {
        let options: Vec<_> = lines
            .into_iter()
            .map(|text| codec::GossipOptionView {
                row_id: codec::SYNTHESIZED_ROW_ID,
                icon: 0,
                text,
                action: gossip_option::GOSSIP,
                action_menu_id: gossip_option::CLOSE_MENU,
                cond_type: 0,
                cond_value1: 0,
                cond_value2: 0,
            })
            .collect();
        let quests = codec::quest_menu_items(&super::quest::evaluations(ctx, npc.guid, guid));
        return publish(
            ctx,
            connection,
            guid,
            Menu {
                guid: npc.guid,
                root: 0,
                source: text,
            },
            text,
            quests,
            &options,
        );
    }
    if let Some(line) = res_fixer(npc.entry) {
        return broadcast_menu(ctx, connection, npc.guid, 0, 6440, [(8995, line)]);
    }
    if npc.entry == redpath::JOSEPH {
        scripted_menu(ctx, connection, npc.guid, 0, 3861, std::iter::empty())?;
        redpath::hello(ctx, guid, npc);
        return Ok(());
    }
    if npc.entry == regional_ai::JAINA {
        let complete = |entry| {
            crate::quest::character_quest_row(ctx, guid, entry)
                .is_some_and(|q| q.is_active() && crate::quest::quest_is_complete(ctx, &q))
        };
        let evals = if npc.npc_flags & npc_flags::QUESTGIVER != 0 {
            super::quest::evaluations(ctx, npc.guid, guid)
        } else {
            Vec::new()
        };
        let text = if complete(1267) {
            3158
        } else if complete(1324) {
            clear_menu(ctx, connection)?;
            let greeting = if evals.len() > 1 {
                crate::gossip::open_entry_greeting(ctx, actor, npc)
            } else {
                0
            };
            for packet in super::quest::menu(ctx, npc.guid, guid, &evals, greeting)? {
                super::send_raw(ctx, connection, packet.opcode, packet.body, false);
            }
            return Ok(());
        } else {
            3157
        };
        let autograph = crate::quest::quest_is_incomplete(ctx, guid, 558).then_some(
            "I know this is rather silly but i have a young ward who is a bit shy and would like your autograph."
        );
        return publish(
            ctx,
            connection,
            guid,
            Menu {
                guid: npc.guid,
                root: 0,
                source: 0,
            },
            text,
            codec::quest_menu_items(&evals),
            &scripted_options(autograph),
        );
    }
    if npc.entry == 14325
        && npc.map_id == 429
        && npc.instance_id != 0
        && npc.npc_flags & npc_flags::GOSSIP != 0
    {
        let (text, line) = crate::creatures::dire_maul_reactions::captain_menu(ctx, npc, false);
        let quests = if npc.npc_flags & npc_flags::QUESTGIVER != 0 {
            codec::quest_menu_items(&super::quest::evaluations(ctx, npc.guid, guid))
        } else {
            Vec::new()
        };
        let option = codec::GossipOptionView {
            row_id: codec::SYNTHESIZED_ROW_ID,
            icon: 0,
            text: line.into(),
            action: gossip_option::GOSSIP,
            action_menu_id: gossip_option::CLOSE_MENU,
            cond_type: 0,
            cond_value1: 0,
            cond_value2: 0,
        };
        return publish(
            ctx,
            connection,
            guid,
            Menu {
                guid: npc.guid,
                root: 0,
                source: 0,
            },
            text,
            quests,
            &[option],
        );
    }
    if crate::creatures::alterac_troops::rescue(ctx, npc, actor) {
        return clear_menu(ctx, connection);
    }
    if let Some((text, lines)) = crate::creatures::alterac_troops::offers(ctx, npc, guid) {
        use crate::game_creature_ai_broadcast_text;
        let options: Vec<_> = lines
            .iter()
            .filter_map(|&id| {
                let line = ctx.db.game_creature_ai_broadcast_text().id().find(id)?;
                Some(codec::GossipOptionView {
                    row_id: codec::SYNTHESIZED_ROW_ID,
                    icon: 0,
                    text: line.male_text,
                    action: gossip_option::GOSSIP,
                    action_menu_id: gossip_option::CLOSE_MENU,
                    cond_type: 0,
                    cond_value1: 0,
                    cond_value2: 0,
                })
            })
            .collect();
        if options.len() == lines.len() {
            let options =
                codec::gossip_menu_options(options, npc.npc_flags & npc_flags::VENDOR != 0, false);
            let greeting = if text == 0 {
                crate::gossip::open_entry_greeting(ctx, actor, npc)
            } else {
                text
            };
            return publish(
                ctx,
                connection,
                guid,
                Menu {
                    guid: npc.guid,
                    root: 0,
                    source: lines[0],
                },
                greeting,
                codec::quest_menu_items(&super::quest::evaluations(ctx, npc.guid, guid)),
                &options,
            );
        }
    }
    if let Some((text, line)) = windsor::greeting(ctx, npc, guid) {
        return scripted_menu(ctx, connection, npc.guid, 0, text, line);
    }
    if npc.entry == windsor::WINDSOR {
        use crate::game_creature_ai_broadcast_text;
        let mut options = Vec::new();
        let mut quests = Vec::new();
        if windsor::can_continue(ctx, npc.guid, guid) {
            let text = ctx
                .db
                .game_creature_ai_broadcast_text()
                .id()
                .find(8256u32)
                .map_or_else(
                    || "I am ready, Marshal Windsor.".to_owned(),
                    |line| line.male_text,
                );
            options.push(codec::GossipOptionView {
                row_id: codec::SYNTHESIZED_ROW_ID,
                icon: 0,
                text,
                action: gossip_option::GOSSIP,
                action_menu_id: gossip_option::CLOSE_MENU,
                cond_type: 0,
                cond_value1: 0,
                cond_value2: 0,
            });
        } else if npc.npc_flags & npc_flags::QUESTGIVER != 0 {
            quests = codec::quest_menu_items(&super::quest::evaluations(ctx, npc.guid, guid));
        }
        return publish(
            ctx,
            connection,
            guid,
            Menu {
                guid: npc.guid,
                root: 0,
                source: 0,
            },
            5633,
            quests,
            &options,
        );
    }
    if matches!(npc.entry, simone::ENTRY | artorius::FRANKLIN) {
        let text = crate::gossip::open_entry_greeting(ctx, actor, npc);
        return scripted_menu(
            ctx,
            connection,
            npc.guid,
            0,
            text,
            simone::stave_challenge(ctx, npc, guid),
        );
    }
    if npc.entry == omarion::ENTRY {
        let page = omarion::hello(ctx, actor.guid, npc.guid);
        return scripted_menu(
            ctx,
            connection,
            npc.guid,
            page.source,
            page.text,
            page.lines,
        );
    }
    if npc.entry == obsidion::ARCHAEOLOGIST && obsidion::nearby(ctx, npc).is_none() {
        let mut evals = super::quest::evaluations(ctx, npc.guid, guid);
        evals.retain(|quest| quest.quest_id != obsidion::QUEST);
        return publish(
            ctx,
            connection,
            guid,
            Menu {
                guid: npc.guid,
                root: 0,
                source: 0,
            },
            crate::gossip::DEFAULT_GOSSIP_MESSAGE,
            codec::quest_menu_items(&evals),
            &[],
        );
    }
    if npc.entry == krug::ENTRY {
        let text = crate::gossip::open_entry_greeting(ctx, actor, npc);
        let page = krug::greeting(ctx, npc, guid);
        if matches!(page, krug::Greeting::Quests) {
            return publish(
                ctx,
                connection,
                guid,
                Menu {
                    guid: npc.guid,
                    root: 0,
                    source: 0,
                },
                text,
                codec::quest_menu_items(&super::quest::evaluations(ctx, npc.guid, guid)),
                &[],
            );
        }
        let line = matches!(page, krug::Greeting::Continue).then_some("Continue.");
        return scripted_menu(ctx, connection, npc.guid, 1, text, line);
    }
    if emissary::handles(npc.entry) {
        return emissary::hello(ctx, connection, npc.guid);
    }
    if let Some(text) = crate::creatures::screecher_spirit::hello_text(npc.entry) {
        scripted_menu(ctx, connection, npc.guid, 0, text, std::iter::empty())?;
        crate::creatures::screecher_spirit::talked(ctx, guid, npc);
        return Ok(());
    }
    if let Some((text, line)) = zulfarrak::greeting(ctx, npc)
        .or_else(|| darkshore_follow::greeting(ctx, npc, guid))
        .or_else(|| plucky::greeting(ctx, npc, guid))
    {
        return scripted_menu(ctx, connection, npc.guid, 0, text, line);
    }
    let menu = crate::gossip::active_menu(ctx, npc);
    let source = menu.as_ref().map_or(0, |menu| menu.menu_id);
    let greeting = || root_greeting(ctx, actor, npc, menu.as_ref());
    send_menu(ctx, connection, guid, npc, source, source, greeting)
}

fn root_greeting(
    ctx: &ReducerContext,
    actor: &crate::WorldEntity,
    npc: &crate::WorldEntity,
    menu: Option<&crate::gossip::GossipMenuProfile>,
) -> u32 {
    match menu {
        Some(menu) => crate::gossip::open_menu_greeting(ctx, actor.guid, npc.guid, menu),
        None => crate::gossip::open_entry_greeting(ctx, actor, npc),
    }
}

fn scripted_options(
    lines: impl IntoIterator<Item = impl Into<String>>,
) -> Vec<codec::GossipOptionView> {
    lines
        .into_iter()
        .map(|text| codec::GossipOptionView {
            row_id: codec::SYNTHESIZED_ROW_ID,
            icon: 0,
            text: text.into(),
            action: gossip_option::GOSSIP,
            action_menu_id: gossip_option::CLOSE_MENU,
            cond_type: 0,
            cond_value1: 0,
            cond_value2: 0,
        })
        .collect()
}

// These scripted broadcasts have identical male and female base labels.
fn broadcast_menu(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    source: u32,
    text: u32,
    lines: impl IntoIterator<Item = (u32, &'static str)>,
) -> Result<(), Refusal> {
    let player = ctx
        .db
        .game_native_player()
        .connection_id()
        .find(connection)
        .ok_or("gossip Character is unavailable")?;
    let field = if crate::helpers::character_by_guid(ctx, player.character_guid)
        .is_some_and(|c| c.gender == 1)
    {
        localized_text::FEMALE
    } else {
        localized_text::MALE
    };
    let options = scripted_options(lines.into_iter().map(|(id, base)| {
        super::locale::lookup(ctx, player.locale, localized_text::key(field, id))
            .unwrap_or_else(|| base.into())
    }));
    show_scripted(ctx, connection, guid, source, text, &options)
}

fn scripted_menu(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    source: u32,
    text: u32,
    lines: impl IntoIterator<Item = &'static str>,
) -> Result<(), Refusal> {
    show_scripted(
        ctx,
        connection,
        guid,
        source,
        text,
        &scripted_options(lines),
    )
}

fn show_scripted(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    source: u32,
    text: u32,
    options: &[codec::GossipOptionView],
) -> Result<(), Refusal> {
    let message = codec::build_gossip_message(guid, text, Vec::new(), options);
    display(
        ctx,
        connection,
        Menu {
            guid,
            root: 0,
            source,
        },
        options,
        message,
    )
}

fn profile_options(ctx: &ReducerContext, source: u32) -> Vec<(u32, codec::GossipOptionView)> {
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
}

#[derive(Clone, Copy)]
struct Menu {
    guid: u64,
    source: u32,
    root: u32,
}

fn object_root(ctx: &ReducerContext, object: &GameObject, kind: u8) -> Option<u32> {
    let word = match kind {
        go_type::QUESTGIVER => 3,
        go_type::GOOBER => 19,
        _ => return None,
    };
    let id = ctx
        .db
        .game_gameobject_query()
        .entry()
        .find(object.template_entry)
        .and_then(|row| row.data.get(word).copied())
        .unwrap_or_default() as u32;
    (kind == go_type::QUESTGIVER || id != 0).then_some(id)
}

pub(crate) fn open_object(
    ctx: &ReducerContext,
    actor: &crate::WorldEntity,
    object: &GameObject,
    kind: u8,
) -> Result<(), String> {
    let guid = actor.guid;
    let Some(root) = object_root(ctx, object, kind) else {
        return Ok(());
    };
    if actor.dead || actor.health == 0 || crate::spell::cannot_react(ctx, guid) {
        return Ok(());
    }
    let Some(player) = super::world_session(ctx, guid) else {
        return Ok(());
    };
    object_menu(
        ctx,
        player.connection_id,
        guid,
        kind,
        Menu {
            guid: object.guid,
            source: root,
            root,
        },
    )?;
    Ok(())
}

fn object_menu(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    kind: u8,
    menu: Menu,
) -> Result<(), Refusal> {
    use crate::game_gossip_menu_profile;
    use crate::gossip::DEFAULT_GOSSIP_MESSAGE;
    let mut check = crate::condition::Check::for_character(ctx, guid)
        .source(crate::condition::Party::Object(menu.guid));
    let mut show_quests = kind == go_type::QUESTGIVER && menu.source == menu.root;
    let mut rows = profile_options(ctx, menu.source);
    let mut displayed = menu;
    if rows.is_empty() && menu.source != 0 && menu.source == menu.root {
        displayed.source = 0;
        rows = profile_options(ctx, 0);
    }
    rows.sort_by_key(|(index, option)| (*index, option.row_id));
    let stone =
        crate::creatures::silithus_summons::StoneMenu::for_player(ctx, guid, displayed.source);
    let options: Vec<_> = rows
        .into_iter()
        .filter_map(|(index, mut option)| {
            let visibility = match &stone {
                Some(stone) => stone.trigger(ctx, guid, index).map(|_| Visibility::Normal),
                None => {
                    let result = check.evaluate_option((
                        option.cond_type,
                        option.cond_value1,
                        option.cond_value2,
                    ));
                    crate::gossip::option_visibility(option.cond_type, result, || {
                        crate::auth::is_game_master(ctx, guid)
                    })
                    .ok()
                }
            };
            match option.action {
                gossip_option::QUESTGIVER => {
                    show_quests &= visibility.is_some();
                    None
                }
                gossip_option::GOSSIP => {
                    visibility?.mark(&mut option.text);
                    Some(option)
                }
                _ => None,
            }
        })
        .collect();
    let evals = if show_quests {
        super::quest::evaluations(ctx, menu.guid, guid)
    } else {
        Vec::new()
    };
    let quests = codec::quest_menu_items(&evals);
    if menu.source == 0 && !quests.is_empty() {
        clear_menu(ctx, connection)?;
        for packet in super::quest::menu(ctx, menu.guid, guid, &evals, DEFAULT_GOSSIP_MESSAGE)? {
            super::send_raw(ctx, connection, packet.opcode, packet.body, false);
        }
        return Ok(());
    }
    let text = if menu.source == 0 {
        DEFAULT_GOSSIP_MESSAGE
    } else {
        ctx.db
            .game_gossip_menu_profile()
            .menu_id()
            .find(menu.source)
            .map_or(DEFAULT_GOSSIP_MESSAGE, |profile| {
                crate::gossip::open_menu_greeting(ctx, guid, menu.guid, &profile)
            })
    };
    if text == DEFAULT_GOSSIP_MESSAGE && quests.is_empty() && options.is_empty() {
        return clear_menu(ctx, connection);
    }
    publish(ctx, connection, guid, displayed, text, quests, &options)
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
        profile_options(ctx, crate::gossip::profile_key(source))
    };
    options.sort_by_key(|(index, option)| (*index, option.row_id));
    // Quests and the synthesized service options belong to the menu the creature opens with.
    let opening = source == root;
    let mut show_quests = opening && npc.npc_flags & npc_flags::QUESTGIVER != 0;
    let mut options: Vec<_> = codec::gossip_menu_options(
        options.into_iter().map(|(_, option)| option).collect(),
        opening && npc.npc_flags & npc_flags::VENDOR != 0,
        opening && npc.npc_flags & npc_flags::INNKEEPER != 0,
    )
    .into_iter()
    .filter_map(|mut option| {
        let Ok((actor, target)) = crate::gossip::interaction(ctx, guid, npc.guid, option.action)
        else {
            return None;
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
            if matches!(option.text.as_str(), "" | "GOSSIP_OPTION_QUESTGIVER") {
                return None;
            }
        }
        let (_, visibility) = crate::gossip::select_gate(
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
        .ok()?;
        visibility.mark(&mut option.text);
        Some(option)
    })
    .collect();
    // The stock armorer row repeats the vendor line. Either opens the same repair controls.
    if options
        .iter()
        .any(|option| option.action == gossip_option::VENDOR && option.action_menu_id == 0)
    {
        options
            .retain(|option| option.action != gossip_option::ARMORER || option.action_menu_id != 0);
    }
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
    publish(
        ctx,
        connection,
        guid,
        Menu {
            guid: npc.guid,
            source,
            root,
        },
        text,
        quests,
        &options,
    )
}

fn localize_label(
    message: &mut String,
    detail: crate::gossip::GossipOptionDetail,
    female: bool,
    lookup: impl FnOnce(u64) -> Option<String>,
) {
    // A package edit to the label supersedes translations of the imported text.
    let marked = message.strip_suffix(Visibility::MARKER) == Some(detail.male_text.as_str());
    if !marked && *message != detail.male_text {
        return;
    }
    let female = female && !detail.female_text.is_empty();
    let key = if female && detail.label_key != 0 {
        localized_text::key(localized_text::FEMALE, detail.label_key as u32)
    } else {
        detail.label_key
    };
    *message = lookup(key).unwrap_or(if female {
        detail.female_text
    } else {
        detail.male_text
    });
    if marked {
        Visibility::GameMaster.mark(message);
    }
}

fn publish(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    menu: Menu,
    text: u32,
    quests: Vec<QuestItem>,
    options: &[codec::GossipOptionView],
) -> Result<(), Refusal> {
    let mut message = codec::build_gossip_message(
        super::object::client_id(ctx, menu.guid),
        text,
        quests,
        options,
    );
    let locale = super::locale::viewer(ctx, guid);
    let female =
        crate::helpers::character_by_guid(ctx, guid).is_some_and(|character| character.gender == 1);
    for (item, option) in message.gossips.iter_mut().zip(options) {
        if let Some(detail) =
            crate::gossip::option_detail(ctx, menu.guid, menu.source, option.row_id)
        {
            item.coded = detail.coded;
            localize_label(&mut item.message, detail, female, |key| {
                super::locale::lookup(ctx, locale, key)
            });
        }
    }
    display(ctx, connection, menu, options, message)
}

fn display(
    ctx: &ReducerContext,
    connection: ConnectionId,
    menu: Menu,
    options: &[codec::GossipOptionView],
    mut message: lyracore_protocol::messages::vanilla::SMSG_GOSSIP_MESSAGE,
) -> Result<(), Refusal> {
    let mut player = ctx
        .db
        .game_native_player()
        .connection_id()
        .find(connection)
        .ok_or("gossip Character is unavailable")?;
    if player.locale != 0 {
        for item in &mut message.gossips {
            if let Some(label) = item.message.strip_suffix(Visibility::MARKER) {
                let mut marker = "GM mode is ON".to_owned();
                super::locale::apply(
                    ctx,
                    player.locale,
                    lyracore_shared::constants::localized_text::SYSTEM,
                    332,
                    &mut marker,
                );
                item.message = format!("{label} ({marker})");
            }
        }
    }
    // A filtered list position must retain its meaning until the next menu.
    player.gossip_root_menu_id = menu.root;
    player.gossip_menu = Some(NativeGossipMenu {
        npc_guid: menu.guid,
        source_menu_id: menu.source,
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
    npc: u64,
    source: u32,
    row_id: u32,
) -> Result<(), String> {
    let Some(mut point) = crate::gossip::option_point_of_interest(ctx, npc, source, row_id) else {
        return Ok(());
    };
    if let Some(player) = ctx.db.game_native_player().connection_id().find(connection) {
        super::locale::apply(
            ctx,
            player.locale,
            lyracore_shared::constants::localized_text::POI,
            point.entry,
            &mut point.name,
        );
    }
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

fn select_object(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    menu: Menu,
    row_id: u32,
) -> Result<(), String> {
    let Ok((object, template)) = crate::gameobject::usable_go(ctx, guid, menu.guid) else {
        return Ok(());
    };
    if object_root(ctx, &object, template.type_id) != Some(menu.root) {
        return Ok(());
    }
    let Some(option) = ctx
        .db
        .game_gossip_menu_profile_option()
        .row_id()
        .find(row_id)
        .filter(|row| {
            row.menu_id == menu.source
                && row.action == gossip_option::GOSSIP
                && row.cond_type != lyracore_shared::constants::gossip_condition::NEVER
        })
    else {
        return Ok(());
    };
    mark_point_of_interest(ctx, connection, menu.guid, menu.source, row_id)?;
    match option.action_menu_id {
        0 => {}
        gossip_option::CLOSE_MENU => {
            clear_menu(ctx, connection)?;
            complete(ctx, connection)?;
        }
        source => object_menu(
            ctx,
            connection,
            guid,
            template.type_id,
            Menu { source, ..menu },
        )?,
    }
    // The Wind Stone's gossip script casts from an object onto the selecting
    // player. Its periodic child resolves the stone and pays the reagents.
    if let Some(stone) =
        crate::creatures::silithus_summons::StoneMenu::for_player(ctx, guid, menu.source)
    {
        if let Some(spell) = stone.trigger(ctx, guid, option.option_index) {
            let actor = crate::helpers::live_entity(ctx, guid)?;
            crate::spell::cast_triggered(ctx, guid, spell, actor.level as u8, guid)?;
        }
        return Ok(());
    }
    // Player::OnGossipSelect queues the option script after the new greeting.
    crate::gossip::start_script(
        ctx,
        (
            lyracore_shared::eventai::gossip_script_scope::PROFILE_OPTION,
            row_id,
            0,
        ),
        guid,
        menu.guid,
    );
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep gossip option dispatch together with the validated menu selection"
)]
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
        crate::gossip::option_detail(ctx, npc, source, row).is_some_and(|detail| detail.coded)
    });
    if coded && code.is_empty() {
        return Ok(());
    }
    crate::spell::interrupt_on_npc_interaction(ctx, guid);
    // An index the shown menu does not hold gets no packet (vmangos `Player::OnGossipSelect`).
    let Some((row_id, action, source)) = clicked else {
        return Ok(());
    };
    let actor = super::actor(ctx, guid)?;
    if lyracore_shared::guid::is_gameobject(npc) {
        if actor.dead || actor.health == 0 || crate::spell::cannot_react(ctx, guid) {
            return Ok(());
        }
        return select_object(
            ctx,
            connection,
            guid,
            Menu {
                guid: npc,
                source,
                root: player.gossip_root_menu_id,
            },
            row_id,
        );
    }
    // A failed interaction leaves the displayed menu alone. Keep the aura interruption
    // above, which HandleGossipSelectOptionOpcode performs before checking the creature.
    let Ok((actor, target)) = crate::gossip::interaction(ctx, guid, npc, action) else {
        return Ok(());
    };
    crate::creatures::eventai::movement::pause_for_interaction(ctx, &target);
    if row_id == codec::SYNTHESIZED_ROW_ID && action == gossip_option::GOSSIP {
        if matches!(target.entry, 13257 | 13176) && target.map_id == 30 {
            let Some((greeting, progress, _)) = crate::battleground::armor_menu(ctx, guid, &target)
            else {
                return Ok(());
            };
            if source != greeting {
                return Ok(());
            }
            if index == 0 {
                return scripted_menu(ctx, connection, npc, 0, progress, [])
                    .map_err(|reason| reason.to_string());
            }
            clear_menu(ctx, connection).map_err(|reason| reason.to_string())?;
            crate::battleground::upgrade_armor(ctx, guid, &target, source);
            return Ok(());
        }
        if crate::creatures::alterac_troops::has_menu(&target) {
            clear_menu(ctx, connection).map_err(|reason| reason.to_string())?;
            if let Some(reply) =
                crate::creatures::alterac_troops::select(ctx, &target, guid, source, index as usize)
            {
                return scripted_menu(ctx, connection, npc, 0, reply, [])
                    .map_err(|reason| reason.to_string());
            }
            return complete(ctx, connection);
        }
        if res_fixer(target.entry).is_some() && source == 0 && index == 0 {
            let sickness = crate::ghost::sickness_spell(ctx, actor.race());
            clear_menu(ctx, connection).map_err(|reason| reason.to_string())?;
            crate::spell::strip_spell_auras(ctx, guid, &[sickness]);
            crate::items::repair_all_free(ctx, guid)?;
            return complete(ctx, connection);
        }
        if target.entry == regional_ai::JAINA {
            if crate::quest::quest_is_incomplete(ctx, guid, 558) {
                scripted_menu(ctx, connection, npc, 0, 7012, std::iter::empty())
                    .map_err(|e| e.to_string())?;
                let cast = crate::spell::CastRequest::new(guid, 23122, actor.level as u8, guid);
                crate::spell::begin_cast(
                    ctx,
                    &cast,
                    crate::spell::CreatureSpellCasterAdmission::Living,
                )?;
            }
            return Ok(());
        }
        if matches!(target.entry, windsor::ROWE | windsor::WINDSOR) {
            clear_menu(ctx, connection).map_err(|reason| reason.to_string())?;
            windsor::select(ctx, &target, guid);
            return complete(ctx, connection);
        }
        if target.entry == 14325 && target.map_id == 429 && target.instance_id != 0 {
            if source == 0 {
                let (text, line) =
                    crate::creatures::dire_maul_reactions::captain_menu(ctx, &target, true);
                return scripted_menu(ctx, connection, npc, 1, text, [line])
                    .map_err(|reason| reason.to_string());
            }
            clear_menu(ctx, connection).map_err(|reason| reason.to_string())?;
            if source == 1 {
                crate::creatures::dire_maul_reactions::captain_select(ctx, &target);
            }
            return complete(ctx, connection);
        }
        if target.entry == krug::ENTRY {
            if source == 1 {
                let text = crate::gossip::open_entry_greeting(ctx, &actor, &target);
                return scripted_menu(ctx, connection, npc, 2, text, ["Very well, let's go!"])
                    .map_err(|reason| reason.to_string());
            }
            clear_menu(ctx, connection).map_err(|reason| reason.to_string())?;
            if source == 2 {
                krug::start(ctx, &target, guid)?;
            }
            return complete(ctx, connection);
        }
        if target.entry == artorius::FRANKLIN {
            clear_menu(ctx, connection).map_err(|reason| reason.to_string())?;
            complete(ctx, connection)?;
            artorius::begin(ctx, &target, Some(guid));
            return Ok(());
        }
        if target.entry == simone::ENTRY {
            clear_menu(ctx, connection).map_err(|reason| reason.to_string())?;
            simone::begin(ctx, target, guid);
            return complete(ctx, connection);
        }
        if target.entry == omarion::ENTRY {
            if let Some(page) = omarion::select(ctx, &actor, source, index) {
                return scripted_menu(ctx, connection, npc, page.source, page.text, page.lines)
                    .map_err(|reason| reason.to_string());
            }
            clear_menu(ctx, connection).map_err(|reason| reason.to_string())?;
            return complete(ctx, connection);
        }
        if target.entry == darkshore_follow::THRESHWACKONATOR {
            clear_menu(ctx, connection).map_err(|reason| reason.to_string())?;
            if matches!(
                darkshore_follow::greeting(ctx, &target, guid),
                Some((_, Some(_)))
            ) {
                darkshore_follow::select(ctx, &target, guid);
            }
            return complete(ctx, connection);
        }
    }
    if emissary::handles(target.entry) && row_id == codec::SYNTHESIZED_ROW_ID {
        return emissary::select(ctx, connection, npc, source, index)
            .map_err(|reason| reason.to_string());
    }
    if row_id == codec::SYNTHESIZED_ROW_ID
        && action == gossip_option::GOSSIP
        && zulfarrak::greeting(ctx, &target).is_some()
    {
        clear_menu(ctx, connection).map_err(|reason| reason.to_string())?;
        zulfarrak::select(ctx, &target, guid);
        return complete(ctx, connection);
    }
    if row_id == codec::SYNTHESIZED_ROW_ID
        && action == gossip_option::GOSSIP
        && target.entry == plucky::ENTRY
    {
        if let Some((_, Some(_))) = plucky::greeting(ctx, &target, guid) {
            let message = codec::build_gossip_message(npc, plucky::ANSWER, Vec::new(), &[]);
            display(
                ctx,
                connection,
                Menu {
                    guid: npc,
                    source: 0,
                    root: 0,
                },
                &[],
                message,
            )
            .map_err(|reason| reason.to_string())?;
            crate::quest::event_happened(ctx, guid, plucky::QUEST);
        }
        return Ok(());
    }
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
        mark_point_of_interest(ctx, connection, npc, source, row_id)?;
    }
    match action {
        gossip_option::GOSSIP if target_menu == 0 => Ok(()),
        gossip_option::GOSSIP if target_menu == gossip_option::CLOSE_MENU => {
            clear_menu(ctx, connection)?;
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
                clear_menu(ctx, connection)?;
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
                || crate::gossip::open_menu_greeting(ctx, actor.guid, npc.guid, &menu),
            )
            .map_err(|reason| reason.to_string())
        }
        gossip_option::QUESTGIVER => {
            let evals = super::quest::evaluations(ctx, npc, guid);
            let count = codec::quest_menu_items(&evals).len();
            if count == 0 {
                return Ok(());
            }
            clear_menu(ctx, connection)?;
            let text = if count > 1 {
                let menu = crate::gossip::active_menu(ctx, &target);
                root_greeting(ctx, &actor, &target, menu.as_ref())
            } else {
                0
            };
            for packet in super::quest::menu(ctx, npc, guid, &evals, text)? {
                super::send_raw(ctx, connection, packet.opcode, packet.body, false);
            }
            Ok(())
        }
        gossip_option::VENDOR | gossip_option::ARMORER => Ok(super::economy::vendor(
            ctx,
            connection,
            guid,
            npc,
            target_menu,
            if action == gossip_option::ARMORER {
                NpcService::Repair
            } else {
                NpcService::Vendor
            },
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
        gossip_option::SPIRITGUIDE => {
            crate::battleground::queue_for_resurrection(ctx, guid, npc);
            clear_menu(ctx, connection)?;
            complete(ctx, connection)
        }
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
            super::object::server_id(ctx, c.guid.guid()),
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
            let [go, log] = super::spell::bind_packets(binder, guid);
            super::visibility::broadcast(ctx, binder, go.opcode, go.body, false);
            // EffectBind sends the local area. Recall still needs the enclosing zone.
            let area = home.bind_area();
            let (opcode, body) = codec::build_bind_point_update(
                [home.home_x, home.home_y, home.home_z],
                home.home_map,
                area,
            );
            super::send_raw(ctx, connection, opcode, body, false);
            let (opcode, body) = codec::build_player_bound(binder, area);
            super::send_raw(ctx, connection, opcode, body, false);
            // EffectCreateItem logs the attempt even if the unique item is owned or bags are full.
            let _ = crate::items::request_missing_items(
                ctx,
                guid,
                super::spell::HEARTHSTONE,
                1,
                crate::items::ItemPush::SPELL_CREATED,
            );
            super::visibility::broadcast(ctx, binder, log.opcode, log.body, false);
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
    fn option_locale_follows_source_and_gender_without_overwriting_edits() {
        use localized_text::{key, FEMALE, GOSSIP, MALE};
        let detail = |label_key, female: &str| crate::gossip::GossipOptionDetail {
            id: 1,
            scope: 0,
            owner: 1,
            poi_id: 0,
            male_text: "Hello".into(),
            female_text: female.into(),
            npc_flags: 0,
            coded: false,
            label_key,
        };
        let mut label = format!("Hello{}", Visibility::MARKER);
        localize_label(&mut label, detail(key(MALE, 50), "Hello"), true, |id| {
            assert_eq!(id, key(FEMALE, 50));
            Some("Bonjour".into())
        });
        assert_eq!(label, format!("Bonjour{}", Visibility::MARKER));
        label = "Hello".into();
        localize_label(&mut label, detail(key(MALE, 50), "Greetings"), true, |_| {
            None
        });
        assert_eq!(label, "Greetings");
        label = "Hello".into();
        localize_label(&mut label, detail(key(MALE, 50), ""), true, |id| {
            assert_eq!(id, key(MALE, 50));
            None
        });
        assert_eq!(label, "Hello");
        localize_label(&mut label, detail(key(GOSSIP, 0), ""), false, |id| {
            assert_eq!(id, key(GOSSIP, 0));
            Some("Hallo".into())
        });
        assert_eq!(label, "Hallo");
        localize_label(&mut label, detail(key(MALE, 50), ""), false, |_| panic!());
        assert_eq!(label, "Hallo");
    }

    #[test]
    fn both_res_fixers_offer_one_chat_action() {
        for entry in [13856, 13857] {
            let options = scripted_options(res_fixer(entry));
            assert_eq!(options.len(), 1);
            assert_eq!(options[0].icon, 0);
            assert_eq!(options[0].action, gossip_option::GOSSIP);
            assert_eq!(
                options[0].text,
                "Click here to remove res effects and repair all gear"
            );
        }
        assert!(res_fixer(13858).is_none());
    }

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
