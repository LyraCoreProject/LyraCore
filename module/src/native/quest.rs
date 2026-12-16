pub(crate) mod remote;
use super::locale;
use crate::actor::{ActionRefusal, ActionRefusalKind};
use crate::aoi::{game_aoi_grant, WORLD_ENTITY};
use crate::quest::*;
use crate::{game_creature_template, game_item_template, game_world_entity};
use lyracore_shared::constants::localized_text as field;
use lyracore_shared::item::ItemRefusal;
use lyracore_shared::quest::{AcceptanceRefusal, StartSighting};
use spacetimedb::{ConnectionId, ReducerContext};

use super::{Rollback, Unhandled};
use lyracore_protocol::{
    codec,
    messages::vanilla::opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
    world::Packet,
};

pub(super) fn quest_detail_view(
    ctx: &ReducerContext,
    quest_id: u32,
    guid: u64,
) -> Option<lyracore_protocol::codec::QuestDetailView> {
    use lyracore_protocol::codec::QuestDetailView;
    let tmpl = ctx.db.game_quest_template().entry().find(quest_id)?;
    let text = ctx.db.game_quest_text().quest_entry().find(quest_id);
    let details = text.as_ref().map(|t| t.details.clone()).unwrap_or_default();
    let offer_reward_text = text
        .as_ref()
        .map(|t| t.offer_reward_text.clone())
        .unwrap_or_default();
    let request_items_text = text
        .as_ref()
        .map(|t| t.request_items_text.clone())
        .unwrap_or_default();
    let imported_objectives = text.map(|t| t.objectives).unwrap_or_default();
    let mut reputation_objective = (0, 0);
    let mut raw_objs: Vec<(u8, u32, u32, u32, u32)> = ctx
        .db
        .game_quest_objective()
        .by_quest()
        .filter(quest_id)
        .filter_map(|o| {
            let slot = match o.kind {
                objective_kind::KILL_CREATURE => (o.target_entry, o.required_count, 0u32, 0u32),
                objective_kind::COLLECT_ITEM => (0, 0, o.target_entry, o.required_count),
                objective_kind::USE_GAMEOBJECT => {
                    (o.target_entry | 0x8000_0000, o.required_count, 0, 0)
                }
                objective_kind::REPUTATION => {
                    reputation_objective = (o.target_entry, o.required_count as i32);
                    return None;
                }
                _ => return None,
            };
            Some((o.obj_index, slot.0, slot.1, slot.2, slot.3))
        })
        .collect();
    raw_objs.sort_by_key(|(i, _, _, _, _)| *i);
    use crate::quest::game_quest_presentation;
    let presentation = ctx
        .db
        .game_quest_presentation()
        .quest_entry()
        .find(quest_id)
        .map(|row| codec::QuestPresentationView {
            point: (row.point_map_id, row.point_x, row.point_y, row.point_opt),
            end_text: row.end_text,
            labels: [
                row.objective_text_1,
                row.objective_text_2,
                row.objective_text_3,
                row.objective_text_4,
            ],
            details_emotes: [
                (row.emote_1, row.emote_delay_1),
                (row.emote_2, row.emote_delay_2),
                (row.emote_3, row.emote_delay_3),
                (row.emote_4, row.emote_delay_4),
            ],
        })
        .unwrap_or_default();
    let mut view = QuestDetailView {
        presentation,
        quest_id,
        quest_level: tmpl.quest_level,
        auto_complete: is_auto_complete(ctx, quest_id),
        quest_type: tmpl.quest_type,
        zone_or_sort: tmpl.zone_or_sort,
        reputation_objective,
        title: tmpl.title.clone(),
        details,
        objectives_text: synthesized_objectives(ctx, quest_id, imported_objectives),
        offer_reward_text,
        request_items_text,
        money_reward: lyracore_shared::quest::offered_money(tmpl.reward_money, tmpl.required_money),
        next_quest_id: tmpl.next_quest_id,
        max_level_money_reward: tmpl.reward_money_max_level,
        flags: crate::quest::quest_flags(ctx, quest_id),
        reward_spell: tmpl.reward_spell,
        src_item: tmpl.src_item,
        rewards: quest_rewards(ctx, quest_id),
        choice_rewards: quest_choice_rewards(ctx, quest_id),
        required_items: required_items(ctx, &raw_objs),
        emotes: quest_emotes(ctx, quest_id),
        objectives: query_objectives(quest_id, &raw_objs),
    };
    let lang = locale::viewer(ctx, guid);
    for (field, text) in [
        (field::TITLE, &mut view.title),
        (field::DETAILS, &mut view.details),
        (field::OBJECTIVES, &mut view.objectives_text),
        (field::OFFER, &mut view.offer_reward_text),
        (field::REQUEST, &mut view.request_items_text),
        (field::END, &mut view.presentation.end_text),
    ] {
        locale::apply(ctx, lang, field, quest_id, text);
    }
    for (i, label) in view.presentation.labels.iter_mut().enumerate() {
        locale::apply(ctx, lang, field::LABEL1 + i as u32, quest_id, label);
    }
    Some(view)
}

fn quest_emotes(ctx: &ReducerContext, quest_id: u32) -> codec::QuestEmotes {
    let Some(row) = ctx.db.game_quest_emote().quest_entry().find(quest_id) else {
        return codec::QuestEmotes::default();
    };
    let offer_reward = [
        (row.offer_reward_delay_1, row.offer_reward_emote_1),
        (row.offer_reward_delay_2, row.offer_reward_emote_2),
        (row.offer_reward_delay_3, row.offer_reward_emote_3),
        (row.offer_reward_delay_4, row.offer_reward_emote_4),
    ]
    .into_iter()
    .take_while(|&(_, emote)| emote != 0)
    .collect();
    codec::QuestEmotes {
        incomplete: row.incomplete_emote,
        complete: row.complete_emote,
        offer_reward,
    }
}

// World patch 10 has six quests with leading empty slots. The importer keeps
// dense indices, so restore the holes only at the two client projections.
pub(super) fn objective_slot(quest: u32, item: bool, index: usize) -> usize {
    index
        + match (quest, item) {
            (2994, false) => 1, // Sharpbeak's cage is paired with ObjectiveText2.
            (872, true) => 2,
            (4971 | 9257 | 9270 | 9271, true) => 1,
            _ => 0,
        }
}

// QuestQueryResponse pairs the creature and item arrays by source slot.
// The log counters, by contrast, follow the creatures with the deliveries.
fn query_objectives(
    quest: u32,
    objectives: &[(u8, u32, u32, u32, u32)],
) -> Vec<(u32, u32, u32, u32)> {
    let mut slots = vec![(0, 0, 0, 0); MAX_OBJECTIVES];
    let mut creatures = 0;
    let mut items = 0;
    for &(_, target, count, item, amount) in objectives {
        if target != 0 {
            if let Some(slot) = slots.get_mut(objective_slot(quest, false, creatures)) {
                (slot.0, slot.1) = (target, count);
            }
            creatures += 1;
        }
        if item != 0 {
            if let Some(slot) = slots.get_mut(objective_slot(quest, true, items)) {
                (slot.2, slot.3) = (item, amount);
            }
            items += 1;
        }
    }
    slots
}

fn required_items(
    ctx: &ReducerContext,
    objectives: &[(u8, u32, u32, u32, u32)],
) -> Vec<lyracore_protocol::codec::QuestRewardView> {
    objectives
        .iter()
        .filter(|&&(_, _, _, item, _)| item != 0)
        .map(|&(_, _, _, item_entry, count)| {
            let display_id = ctx
                .db
                .game_item_template()
                .entry()
                .find(item_entry)
                .map(|t| t.display_id)
                .unwrap_or(0);
            lyracore_protocol::codec::QuestRewardView {
                item_entry,
                count,
                display_id,
            }
        })
        .collect()
}

fn quest_rewards(
    ctx: &ReducerContext,
    quest_id: u32,
) -> Vec<lyracore_protocol::codec::QuestRewardView> {
    ctx.db
        .game_quest_reward_item()
        .by_quest()
        .filter(quest_id)
        .map(|r| {
            let display_id = ctx
                .db
                .game_item_template()
                .entry()
                .find(r.item_entry)
                .map(|t| t.display_id)
                .unwrap_or(0);
            lyracore_protocol::codec::QuestRewardView {
                item_entry: r.item_entry,
                count: r.count,
                display_id,
            }
        })
        .collect()
}

fn quest_choice_rewards(
    ctx: &ReducerContext,
    quest_id: u32,
) -> Vec<lyracore_protocol::codec::QuestRewardView> {
    let mut rows: Vec<_> = ctx
        .db
        .game_quest_reward_choice()
        .by_quest()
        .filter(quest_id)
        .collect();
    rows.sort_by_key(|r| r.choice_index);
    rows.into_iter()
        .map(|r| {
            let display_id = ctx
                .db
                .game_item_template()
                .entry()
                .find(r.item_entry)
                .map(|t| t.display_id)
                .unwrap_or(0);
            lyracore_protocol::codec::QuestRewardView {
                item_entry: r.item_entry,
                count: r.count,
                display_id,
            }
        })
        .collect()
}

fn synthesized_objectives(ctx: &ReducerContext, quest_id: u32, imported: String) -> String {
    if !imported.trim().is_empty() {
        return imported;
    }
    let mut objs: Vec<(u8, String)> = ctx
        .db
        .game_quest_objective()
        .by_quest()
        .filter(quest_id)
        .map(|o| {
            let text = match o.kind {
                objective_kind::KILL_CREATURE => {
                    let name = ctx
                        .db
                        .game_creature_template()
                        .entry()
                        .find(o.target_entry)
                        .map(|c| c.name.clone())
                        .unwrap_or_default();
                    format!("{name} slain: 0/{}", o.required_count)
                }
                objective_kind::COLLECT_ITEM => {
                    let name = ctx
                        .db
                        .game_item_template()
                        .entry()
                        .find(o.target_entry)
                        .map(|t| t.name.clone())
                        .unwrap_or_default();
                    format!("{name}: 0/{}", o.required_count)
                }
                _ => String::new(),
            };
            (o.obj_index, text)
        })
        .filter(|(_, t)| !t.is_empty())
        .collect();
    objs.sort_by_key(|(i, _)| *i);
    objs.into_iter()
        .map(|(_, s)| s)
        .collect::<Vec<_>>()
        .join("\n")
}

fn packet(message: ServerOpcodeMessage) -> Result<Packet, String> {
    lyracore_protocol::world::encode(&message).map_err(|error| error.to_string())
}

fn details(ctx: &ReducerContext, giver: u64, quest: u32, guid: u64) -> Vec<Packet> {
    quest_detail_view(ctx, quest, guid)
        .map(|detail| {
            let (opcode, body) =
                codec::build_quest_details_raw(super::object::client_id(ctx, giver), &detail);
            Packet { opcode, body }
        })
        .into_iter()
        .collect()
}

fn next_in_chain(ctx: &ReducerContext, giver: u64, guid: u64, quest: u32) -> Option<u32> {
    let next = ctx
        .db
        .game_quest_template()
        .entry()
        .find(quest)?
        .next_quest_id;
    let actor = ctx.db.game_world_entity().guid().find(guid)?;
    giver_relations(ctx, giver, &actor)?
        .contains(&QuestRelation {
            quest_entry: next,
            role: quest_role::START,
        })
        .then_some(next)
}

pub(super) fn evaluations(
    ctx: &ReducerContext,
    giver: u64,
    guid: u64,
) -> Vec<codec::GiverQuestEval> {
    let Some(actor) = ctx.db.game_world_entity().guid().find(guid) else {
        return Vec::new();
    };
    let relations = giver_relations(ctx, giver, &actor).unwrap_or_default();
    evaluate_relations(ctx, &actor, relations)
}

pub(super) fn hides_flight_master(ctx: &ReducerContext, giver: u64, viewer: u64) -> bool {
    evaluations(ctx, giver, viewer).iter().any(|q| {
        (q.role == quest_role::START && q.sighting != StartSighting::Hidden)
            || (q.role == quest_role::END
                && matches!(reward_check(ctx, viewer, q.quest_id), Some(Ok(_))))
    })
}

fn evaluate_relations(
    ctx: &ReducerContext,
    actor: &crate::WorldEntity,
    relations: Vec<QuestRelation>,
) -> Vec<codec::GiverQuestEval> {
    relations
        .into_iter()
        .filter(|relation| crate::game_events::quest_offered(ctx, relation.quest_entry))
        .filter_map(
            |QuestRelation {
                 quest_entry: entry,
                 role,
             }| {
                let mut template = ctx.db.game_quest_template().entry().find(entry)?;
                locale::apply(
                    ctx,
                    locale::viewer(ctx, actor.guid),
                    field::TITLE,
                    entry,
                    &mut template.title,
                );
                let row = character_quest_row(ctx, actor.guid, entry);
                let active = row.as_ref().is_some_and(|row| row.is_active());
                let ender_auto_complete = role == quest_role::END && is_auto_complete(ctx, entry);
                let offer = if role == quest_role::START || (!active && ender_auto_complete) {
                    start_offer(ctx, actor, &template)
                } else {
                    StartOffer {
                        startable: false,
                        sighting: StartSighting::Hidden,
                        auto_complete: false,
                    }
                };
                Some(codec::GiverQuestEval {
                    quest_id: entry,
                    title: template.title.clone(),
                    level: template.quest_level,
                    role,
                    startable: offer.startable,
                    sighting: if role == quest_role::START {
                        offer.sighting
                    } else {
                        StartSighting::Hidden
                    },
                    active,
                    complete: active && row.as_ref().is_some_and(|row| quest_is_complete(ctx, row)),
                    auto_complete: offer.auto_complete || ender_auto_complete,
                    repeatable: template.repeatable,
                })
            },
        )
        .collect()
}

// vmangos shows no mark over a creature whose reaction to the Character is hostile.
fn giver_status(
    ctx: &ReducerContext,
    giver: u64,
    guid: u64,
) -> Option<lyracore_protocol::messages::vanilla::QuestGiverStatus> {
    let actor = ctx.db.game_world_entity().guid().find(guid)?;
    let relations = giver_relations(ctx, giver, &actor)?;
    if lyracore_shared::guid::is_creature(giver)
        && crate::reputation::npc_is_hostile(
            ctx,
            &ctx.db.game_world_entity().guid().find(giver)?,
            &actor,
        )
    {
        return Some(lyracore_protocol::messages::vanilla::QuestGiverStatus::None);
    }
    Some(codec::quest_giver_status(&evaluate_relations(
        ctx, &actor, relations,
    )))
}

fn list_greeting(
    ctx: &ReducerContext,
    giver: u64,
    text_id: u32,
    guid: u64,
) -> Option<codec::QuestListGreeting> {
    use crate::{game_gameobject, game_npc_text_slot};

    let npc = ctx.db.game_world_entity().guid().find(giver);
    let entry = match &npc {
        Some(npc) => npc.entry,
        None => ctx.db.game_gameobject().guid().find(giver)?.template_entry,
    };
    let id = lyracore_shared::quest::greeting_id(entry, npc.is_none());
    let lang = locale::viewer(ctx, guid);
    if let Some(mut row) = ctx.db.game_quest_greeting().id().find(id) {
        locale::apply(
            ctx,
            lang,
            if npc.is_none() {
                field::GREETING_OBJECT
            } else {
                field::GREETING_CREATURE
            },
            entry,
            &mut row.title,
        );
        return Some(codec::QuestListGreeting {
            title: row.title,
            emote_delay: row.emote_delay,
            emote: row.emote,
        });
    }
    let npc = npc?;
    if matches!(text_id, 0 | crate::gossip::DEFAULT_GOSSIP_MESSAGE) {
        return None;
    }
    let mut slot = ctx
        .db
        .game_npc_text_slot()
        .by_text_id()
        .filter(text_id)
        .find(|slot| slot.slot_index == 0)?;
    locale::apply(
        ctx,
        lang,
        field::MALE,
        slot.broadcast_id,
        &mut slot.text_male,
    );
    locale::apply(
        ctx,
        lang,
        field::FEMALE,
        slot.broadcast_id,
        &mut slot.text_female,
    );
    let gender = crate::creatures::catalogue::display_gender(ctx, npc.display_id);
    Some(codec::QuestListGreeting {
        title: if matches!(gender, 1 | 2) && !slot.text_female.is_empty() {
            slot.text_female
        } else {
            slot.text_male
        },
        emote_delay: slot.emote_delay_1,
        emote: slot.emote_id_1,
    })
}

pub(super) fn menu(
    ctx: &ReducerContext,
    giver: u64,
    guid: u64,
    evals: &[codec::GiverQuestEval],
    text_id: u32,
) -> Result<Vec<Packet>, String> {
    let items = codec::quest_menu_items(evals);
    let detail = (items.len() == 1)
        .then(|| quest_detail_view(ctx, items[0].quest_id, guid))
        .flatten();
    let Some(detail) = detail else {
        return Ok(vec![packet(
            ServerOpcodeMessage::SMSG_QUESTGIVER_QUEST_LIST(Box::new(codec::build_quest_list(
                super::object::client_id(ctx, giver),
                list_greeting(ctx, giver, text_id, guid).unwrap_or_default(),
                evals,
            ))),
        )?]);
    };
    // vmangos `SendPreparedQuest`: a taken quest, or an auto-complete one, opens its turn-in.
    let turns_in = evals.iter().any(|eval| {
        eval.quest_id == detail.quest_id
            && if eval.role == quest_role::END {
                eval.active
            } else {
                eval.startable && eval.auto_complete
            }
    });
    if !turns_in {
        return Ok(details(ctx, giver, detail.quest_id, guid));
    }
    let check = reward_check(ctx, guid, detail.quest_id);
    turn_in_window(super::object::client_id(ctx, giver), &detail, check, true)
}

fn offer_reward(giver: u64, detail: &codec::QuestDetailView) -> Result<Packet, String> {
    packet(ServerOpcodeMessage::SMSG_QUESTGIVER_OFFER_REWARD(Box::new(
        codec::build_offer_reward(giver, detail),
    )))
}

type RewardCheck = Option<Result<CharacterQuest, TurnInRefusal>>;

fn reward_check(ctx: &ReducerContext, guid: u64, quest: u32) -> RewardCheck {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .zip(ctx.db.game_quest_template().entry().find(quest))
        .map(|(actor, template)| rewardable_attempt(ctx, &actor, &template))
}

fn not_enough_money() -> ServerOpcodeMessage {
    use lyracore_protocol::messages::vanilla::QuestFailedReason as Reason;
    ServerOpcodeMessage::SMSG_QUESTGIVER_QUEST_INVALID(codec::build_questgiver_quest_invalid(
        Reason::QuestFailedNotEnoughMoney,
    ))
}

// vmangos `CanRewardQuest` sends the money notice even when a window only asks.
fn turn_in_window(
    giver: u64,
    detail: &codec::QuestDetailView,
    check: RewardCheck,
    close_on_cancel: bool,
) -> Result<Vec<Packet>, String> {
    let mut packets = Vec::new();
    if matches!(check, Some(Err(TurnInRefusal::MissingMoney))) {
        packets.push(packet(not_enough_money())?);
    }
    let complete = matches!(check, Some(Ok(_)));
    packets.push(request_items_or_offer_reward(
        giver,
        detail,
        complete,
        close_on_cancel,
    )?);
    Ok(packets)
}

// Request-items shows only when the quest has request text and either needs items or is not done.
fn request_items_or_offer_reward(
    giver: u64,
    detail: &codec::QuestDetailView,
    complete: bool,
    close_on_cancel: bool,
) -> Result<Packet, String> {
    if detail.request_items_text.is_empty() || (detail.required_items.is_empty() && complete) {
        return offer_reward(giver, detail);
    }
    packet(ServerOpcodeMessage::SMSG_QUESTGIVER_REQUEST_ITEMS(
        Box::new(codec::build_request_items(
            giver,
            detail,
            complete,
            close_on_cancel,
        )),
    ))
}

fn complete_quest_screen(
    ctx: &ReducerContext,
    giver: u64,
    guid: u64,
    quest: u32,
) -> Result<Vec<Packet>, String> {
    let Some(detail) = quest_detail_view(ctx, quest, guid) else {
        return Ok(Vec::new());
    };
    let check = reward_check(ctx, guid, quest);
    turn_in_window(super::object::client_id(ctx, giver), &detail, check, false)
}

fn request_reward_screen(
    ctx: &ReducerContext,
    giver: u64,
    guid: u64,
    quest: u32,
) -> Result<Vec<Packet>, String> {
    let Some(player) = resolve_reward_player(
        ctx,
        guid,
        giver,
        quest,
        crate::npc_interaction::invisible_to_living,
    ) else {
        return Ok(Vec::new());
    };
    if !prepare_reward_offer(ctx, &player, quest) {
        return Ok(Vec::new());
    }
    let Some(detail) = quest_detail_view(ctx, quest, guid) else {
        return Ok(Vec::new());
    };
    Ok(vec![offer_reward(
        super::object::client_id(ctx, giver),
        &detail,
    )?])
}

// A named refusal sends its notice; only a quest this giver ends is re-offered.
fn refused_turn_in_screen(
    ctx: &ReducerContext,
    giver: u64,
    guid: u64,
    quest: u32,
    refusal: &TurnInRefusal,
) -> Result<Vec<Packet>, String> {
    if resolve_reward_player(
        ctx,
        guid,
        giver,
        quest,
        crate::npc_interaction::visible_to_dead,
    )
    .is_none()
    {
        return Ok(Vec::new());
    }
    let Some(detail) = quest_detail_view(ctx, quest, guid) else {
        return Ok(Vec::new());
    };
    let notice = match refusal {
        TurnInRefusal::MissingItems => Some(equip_error(ItemRefusal::ItemNotFound)),
        TurnInRefusal::MissingMoney => Some(not_enough_money()),
        TurnInRefusal::RewardSlots => Some(equip_error(ItemRefusal::InventoryFull)),
        TurnInRefusal::Refused(refusal) => item_notice(quest, refusal.kind),
    }
    .map(packet)
    .transpose()?;
    Ok(notice
        .into_iter()
        .chain([offer_reward(super::object::client_id(ctx, giver), &detail)?])
        .collect())
}

// vmangos `RewardQuest` sends the completion before the end script and the reward spell.
fn choose_reward(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    giver: u64,
    quest: u32,
    reward: u32,
) -> Result<Vec<Packet>, Unhandled> {
    let turned_in = super::actor(ctx, guid)
        .map_err(|refusal| TurnInRefusal::from(String::from(refusal)))
        .and_then(|_| turn_in_offered_quest(ctx, guid, giver, quest, reward))
        .and_then(|aftermath| {
            crate::mail_reward::file_reward_letter(ctx, guid, giver, quest)
                .map_err(|refusal| TurnInRefusal::from(String::from(refusal)))?;
            Ok(aftermath)
        });
    let aftermath = match turned_in {
        Ok(aftermath) => aftermath,
        Err(refusal) => {
            let packets = refused_turn_in_screen(ctx, giver, guid, quest, &refusal)?;
            return Err(Rollback::replies(packets, ActionRefusal::from(refusal)).into());
        }
    };
    if let Some(detail) = quest_detail_view(ctx, quest, guid) {
        let (xp, money) = match aftermath.completion_xp {
            Some(xp) => (xp, detail.money_reward),
            None => (
                0,
                detail
                    .money_reward
                    .wrapping_add_unsigned(detail.max_level_money_reward),
            ),
        };
        let complete = packet(ServerOpcodeMessage::SMSG_QUESTGIVER_QUEST_COMPLETE(
            Box::new(codec::build_quest_complete(&detail, xp, money)),
        ))?;
        super::send_raw(ctx, connection, complete.opcode, complete.body, false);
    }
    aftermath.run(ctx);
    Ok(next_in_chain(ctx, giver, guid, quest)
        .map(|next| details(ctx, giver, next, guid))
        .unwrap_or_default())
}

fn equip_error(reason: ItemRefusal) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(Box::new(codec::build_inventory_refusal(
        reason, 0, 0,
    )))
}

// vmangos `SendCanTakeQuestResponse`; a Character above the maximum level hears nothing.
fn take_notice(refusal: AcceptanceRefusal) -> Option<ServerOpcodeMessage> {
    use lyracore_protocol::messages::vanilla::QuestFailedReason as Reason;
    let reason = match refusal {
        AcceptanceRefusal::AboveMaxLevel => return None,
        AcceptanceRefusal::Race => Reason::QuestFailedWrongRace,
        AcceptanceRefusal::AlreadyTaken => Reason::QuestAlreadyOn,
        AcceptanceRefusal::Timed => Reason::QuestOnlyOneTimed,
        AcceptanceRefusal::Level
        | AcceptanceRefusal::Class
        | AcceptanceRefusal::Prerequisite
        | AcceptanceRefusal::Skill
        | AcceptanceRefusal::Condition
        | AcceptanceRefusal::Reputation => Reason::DontHaveReq,
    };
    Some(ServerOpcodeMessage::SMSG_QUESTGIVER_QUEST_INVALID(
        codec::build_questgiver_quest_invalid(reason),
    ))
}

pub(crate) fn take_refused(ctx: &ReducerContext, guid: u64, refusal: AcceptanceRefusal) {
    if let Some(notice) = take_notice(refusal) {
        super::send_to_character(ctx, guid, notice, super::EncodeFailure::Panic);
    }
}

fn item_notice(quest: u32, kind: ActionRefusalKind) -> Option<ServerOpcodeMessage> {
    use lyracore_protocol::messages::vanilla::QuestFailedReason as Reason;
    let reason = match kind {
        ActionRefusalKind::InventoryFull => Reason::QuestFailedInventoryFull,
        ActionRefusalKind::DuplicateItem => Reason::QuestFailedDuplicateItem,
        _ => return None,
    };
    Some(ServerOpcodeMessage::SMSG_QUESTGIVER_QUEST_FAILED(
        codec::build_questgiver_quest_failed(quest, reason),
    ))
}

fn accept_notice(quest: u32, refusal: &AcceptQuestRefusal) -> Option<ServerOpcodeMessage> {
    match refusal {
        AcceptQuestRefusal::LogFull => Some(ServerOpcodeMessage::SMSG_QUESTLOG_FULL),
        AcceptQuestRefusal::Acceptance { refusal, .. } => take_notice(*refusal),
        // The source item has no template.
        AcceptQuestRefusal::Refused(refusal)
            if refusal.kind == ActionRefusalKind::MissingResource =>
        {
            Some(equip_error(ItemRefusal::ItemNotFound))
        }
        AcceptQuestRefusal::Refused(refusal) => item_notice(quest, refusal.kind),
    }
}

fn accept_refusal(quest: u32, refusal: &AcceptQuestRefusal) -> Vec<Packet> {
    accept_notice(quest, refusal)
        .into_iter()
        .chain([ServerOpcodeMessage::SMSG_GOSSIP_COMPLETE])
        .map(super::bounded)
        .collect()
}

fn confirm_accept(ctx: &ReducerContext, guid: u64, quest: u32) -> Vec<Packet> {
    share::confirm_party_accept(ctx, guid, quest, None)
        .err()
        .and_then(|refusal| accept_notice(quest, &refusal))
        .map(super::bounded)
        .into_iter()
        .collect()
}

// AddQuest refreshes objects before the source item. RewardQuest sends
// receipts and the follow-up offer before queued player field updates.
#[derive(Default)]
struct QuestPackets {
    player: u64,
    reward: bool,
    items: Vec<Packet>,
    fields: codec::update_mask::UpdateMaskValues,
    sheet_before: Option<codec::SheetStatsValues>,
}

impl QuestPackets {
    fn values(&mut self, ctx: &ReducerContext) -> Option<Packet> {
        // GiveLevel reapplies passives after writing base stats. Compare
        // against the original visible sheet, as Object::_SetUpdateBits does.
        if let Some(before) = self.sheet_before.take() {
            if let Some(unit) = ctx.db.game_world_entity().guid().find(self.player) {
                let after = super::view::sheet_stats(&unit);
                for (index, value) in codec::sheet_change_fields(&before, &after, None).iter() {
                    self.fields.set_u32(index, value);
                }
            }
        }
        if self.fields.is_empty() {
            return None;
        }
        let (opcode, body) = codec::build_values_update_raw(self.player, &self.fields);
        Some(Packet { opcode, body })
    }
}

type ScriptLogFields = std::collections::BTreeMap<u64, codec::update_mask::UpdateMaskValues>;

thread_local! {
    static SCRIPT_LOG_FIELDS: std::cell::RefCell<Option<ScriptLogFields>> = const { std::cell::RefCell::new(None) };
    static QUEST_PACKETS: std::cell::RefCell<Option<QuestPackets>> = const { std::cell::RefCell::new(None) };
}

// Map::ScriptsProcess sends speech, emotes and credit immediately. Dirty
// quest fields wait for object delivery, including credit from nested relays.
pub(crate) fn during_script<T>(ctx: &ReducerContext, run: impl FnOnce() -> T) -> T {
    if SCRIPT_LOG_FIELDS.with_borrow(Option::is_some) {
        return run();
    }
    SCRIPT_LOG_FIELDS.replace(Some(ScriptLogFields::new()));
    let result = run();
    for (guid, fields) in SCRIPT_LOG_FIELDS.take().unwrap_or_default() {
        send_log_fields(ctx, guid, &fields);
    }
    result
}

fn collect_packets<T>(player: u64, reward: bool, run: impl FnOnce() -> T) -> (T, QuestPackets) {
    let previous = QUEST_PACKETS.replace(Some(QuestPackets {
        player,
        reward,
        ..Default::default()
    }));
    let result = run();
    (
        result,
        QUEST_PACKETS
            .replace(previous)
            .expect("active quest transaction"),
    )
}

fn during_quest(guid: u64, add: impl FnOnce(&mut QuestPackets)) {
    QUEST_PACKETS.with_borrow_mut(|open| {
        if let Some(batch) = open.as_mut().filter(|batch| batch.player == guid) {
            add(batch);
        }
    });
}

pub(super) fn queue_reward_sheet(old: &crate::WorldEntity, ammo: Option<u32>) -> bool {
    let mut queued = false;
    during_quest(old.guid, |batch| {
        if batch.reward {
            batch
                .sheet_before
                .get_or_insert_with(|| super::view::sheet_stats(old));
            if let Some(entry) = ammo {
                batch
                    .fields
                    .set_u32(codec::update_mask::idx::PLAYER_AMMO_ID, entry);
            }
            queued = true;
        }
    });
    queued
}

pub(super) fn send_items(ctx: &ReducerContext, guid: u64, mut packets: Vec<Packet>) {
    during_quest(guid, |batch| {
        if !batch.reward {
            batch.items.append(&mut packets);
        }
    });
    if !packets.is_empty() {
        super::send_packets_to_character(ctx, guid, packets);
    }
}

// The player has one dirty field mask, including inventory GUIDs. Keep
// CREATE, push receipts and the quest result ahead of that owner update.
pub(super) fn queue_fields(
    guid: u64,
    write: impl FnOnce(&mut codec::update_mask::UpdateMaskValues),
) -> bool {
    let mut queued = false;
    during_quest(guid, |batch| {
        write(&mut batch.fields);
        queued = true;
    });
    queued
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    request: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let packets = match request {
        ClientOpcodeMessage::CMSG_QUESTGIVER_STATUS_QUERY(q) => {
            let giver = super::object::server_id(ctx, q.guid.guid());
            let Some(status) = giver_status(ctx, giver, guid) else {
                return Ok(());
            };
            vec![packet(ServerOpcodeMessage::SMSG_QUESTGIVER_STATUS(
                Box::new(codec::build_questgiver_status(q.guid.guid(), status)),
            ))?]
        }
        ClientOpcodeMessage::CMSG_QUESTGIVER_HELLO(q) => {
            let actor = super::actor(ctx, guid)?;
            let giver = super::object::server_id(ctx, q.guid.guid());
            if lyracore_shared::guid::is_creature(giver) {
                let Ok(npc) = crate::npc_interaction::serving_npc(
                    ctx,
                    &actor,
                    giver,
                    crate::npc_interaction::NpcService::Gossip,
                ) else {
                    return Ok(());
                };
                crate::creatures::eventai::movement::pause_for_interaction(ctx, &npc);
                super::gossip::prepare(ctx, connection, &actor, &npc)?;
                return Ok(());
            }
            if actor.dead
                || ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(giver)
                    .is_some_and(|npc| crate::reputation::npc_refuses_service(ctx, &npc, &actor))
            {
                return Ok(());
            }
            menu(ctx, giver, guid, &evaluations(ctx, giver, guid), 0)?
        }
        ClientOpcodeMessage::CMSG_QUESTGIVER_QUERY_QUEST(q) => {
            let giver = super::object::server_id(ctx, q.guid.guid());
            let related = ctx
                .db
                .game_world_entity()
                .guid()
                .find(guid)
                .and_then(|actor| giver_relations(ctx, giver, &actor))
                .into_iter()
                .flatten()
                .any(|relation| relation.quest_entry == q.quest_id)
                || quest_giver_item(ctx, guid, giver)
                    .and_then(|item| ctx.db.game_item_template().entry().find(item.entry))
                    .is_some_and(|item| item.start_quest == q.quest_id);
            if related {
                details(ctx, giver, q.quest_id, guid)
            } else {
                vec![packet(ServerOpcodeMessage::SMSG_GOSSIP_COMPLETE)?]
            }
        }
        ClientOpcodeMessage::CMSG_QUEST_QUERY(q) => quest_detail_view(ctx, q.quest_id, guid)
            .map(|detail| {
                let (opcode, body) = codec::build_quest_query_response_raw(&detail);
                Packet { opcode, body }
            })
            .into_iter()
            .collect(),
        ClientOpcodeMessage::CMSG_QUESTGIVER_ACCEPT_QUEST(q) => {
            let giver = super::object::server_id(ctx, q.guid.guid());
            let accept = || {
                super::actor(ctx, guid)
                    .map_err(|refusal| AcceptQuestRefusal::from(String::from(refusal)))
                    .and_then(|_| accept_offered_quest(ctx, guid, giver, q.quest_id))
            };
            let (accepted, mut batch) = if crate::gameobject::is_gameobject_guid(giver) {
                collect_packets(guid, false, accept)
            } else {
                (accept(), QuestPackets::default())
            };
            match accepted {
                Ok(()) => {
                    let values = batch.values(ctx);
                    for item in batch.items {
                        super::send_raw(ctx, connection, item.opcode, item.body, false);
                    }
                    super::send(
                        ctx,
                        connection,
                        ServerOpcodeMessage::SMSG_GOSSIP_COMPLETE,
                        false,
                    )?;
                    if let Some(log) = values {
                        super::send_raw(ctx, connection, log.opcode, log.body, false);
                    }
                    cast_start_spell(ctx, guid, q.quest_id);
                    Vec::new()
                }
                Err(refusal) => {
                    let packets = accept_refusal(q.quest_id, &refusal);
                    if !share::end_after_refused_accept(ctx, guid) {
                        return Err(Rollback::replies(packets, ActionRefusal::from(refusal)).into());
                    }
                    packets
                }
            }
        }
        ClientOpcodeMessage::CMSG_QUESTGIVER_CANCEL => {
            vec![packet(ServerOpcodeMessage::SMSG_GOSSIP_COMPLETE)?]
        }
        ClientOpcodeMessage::CMSG_QUESTGIVER_COMPLETE_QUEST(q) => complete_quest_screen(
            ctx,
            super::object::server_id(ctx, q.guid.guid()),
            guid,
            q.quest_id,
        )?,
        ClientOpcodeMessage::CMSG_QUESTGIVER_REQUEST_REWARD(q) => request_reward_screen(
            ctx,
            super::object::server_id(ctx, q.guid.guid()),
            guid,
            q.quest_id,
        )?,
        ClientOpcodeMessage::CMSG_QUESTGIVER_CHOOSE_REWARD(q) => {
            if q.reward >= QUEST_REWARD_CHOICES_COUNT {
                return Ok(());
            }
            let (result, mut batch) = collect_packets(guid, true, || {
                choose_reward(
                    ctx,
                    connection,
                    guid,
                    super::object::server_id(ctx, q.guid.guid()),
                    q.quest_id,
                    q.reward,
                )
            });
            let mut replies = result?;
            replies.extend(batch.values(ctx));
            replies
        }
        ClientOpcodeMessage::CMSG_QUESTLOG_SWAP_QUEST(q) => {
            super::settled_actor(ctx, guid)?;
            if q.slot1 == q.slot2
                || usize::from(q.slot1) >= MAX_QUEST_LOG_SIZE
                || usize::from(q.slot2) >= MAX_QUEST_LOG_SIZE
            {
                return Ok(());
            }
            let before = super::view::quests(ctx, guid, super::view::QuestProjection::Live);
            let mut entries = quest_log_entries(ctx, guid);
            entries.swap(usize::from(q.slot1), usize::from(q.slot2));
            save_quest_log(ctx, guid, entries);
            send_log_changes(
                ctx,
                guid,
                &before,
                &super::view::quests(ctx, guid, super::view::QuestProjection::Live),
                false,
            );
            Vec::new()
        }
        ClientOpcodeMessage::CMSG_QUESTLOG_REMOVE_QUEST(q) => {
            super::settled_actor(ctx, guid)?;
            if let Some(slot) = super::view::quests(ctx, guid, super::view::QuestProjection::Live)
                .into_iter()
                .find(|slot| slot.slot == q.slot)
            {
                apply_abandon_quest(ctx, guid, slot.quest_id)?;
            }
            Vec::new()
        }
        ClientOpcodeMessage::CMSG_PUSHQUESTTOPARTY(q) => {
            super::settled_actor(ctx, guid)?;
            apply_push_quest_to_party(ctx, guid, q.quest_id)?;
            Vec::new()
        }
        ClientOpcodeMessage::CMSG_QUEST_CONFIRM_ACCEPT(q) => {
            // vmangos takes a confirm from a flying Character too, so this skips `actor`.
            super::available_entity(ctx, guid)?;
            confirm_accept(ctx, guid, q.quest_id)
        }
        ClientOpcodeMessage::MSG_QUEST_PUSH_RESULT(answer) => {
            share::answer_quest_share(ctx, guid, answer.message.as_int());
            Vec::new()
        }
        other => return Err(Unhandled::Declined(other)),
    };
    for packet in packets {
        super::send_raw(ctx, connection, packet.opcode, packet.body, false);
    }
    Ok(())
}

/// Items, money, reputation and event credit change only the packed state word of each affected slot.
fn refresh_states(ctx: &ReducerContext, guid: u64, quests: &[u32]) {
    use codec::update_mask::{pack_quest_counts, quest_log_field, UpdateMaskValues};
    if quests.is_empty() || !super::has_world_session(ctx, guid) {
        return;
    }
    super::object::refresh_quest_chests(ctx, guid);
    let mut changes = UpdateMaskValues::new();
    for slot in super::view::quests(ctx, guid, super::view::QuestProjection::Live) {
        if quests.contains(&slot.quest_id) {
            let field = quest_log_field(u16::from(slot.slot), 1);
            changes.set_u32(field, pack_quest_counts(&slot.counts, slot.state));
        }
    }
    if !changes.is_empty() {
        send_log_fields(ctx, guid, &changes);
    }
}

pub(crate) fn failed(ctx: &ReducerContext, quest: &CharacterQuest) {
    let message = if quest.deadline_micros != 0 {
        ServerOpcodeMessage::SMSG_QUESTUPDATE_FAILEDTIMER(codec::build_questupdate_failedtimer(
            quest.quest_entry,
        ))
    } else {
        ServerOpcodeMessage::SMSG_QUESTUPDATE_FAILED(
            lyracore_protocol::messages::vanilla::SMSG_QUESTUPDATE_FAILED {
                quest_id: quest.quest_entry,
            },
        )
    };
    super::send_to_character(
        ctx,
        quest.character_guid,
        message,
        super::EncodeFailure::Panic,
    );
}

pub(crate) fn delivery_update(
    ctx: &ReducerContext,
    old: CharacterQuest,
    slot: u8,
    write: impl FnOnce(CharacterQuest) -> CharacterQuest,
) {
    let guid = old.character_guid;
    if usize::from(slot) >= MAX_QUEST_LOG_SIZE || !super::has_world_session(ctx, guid) {
        write(old);
        return;
    }
    let project = |quest: &CharacterQuest| {
        super::view::quest_slot(ctx, quest, slot, super::view::QuestProjection::Live)
    };
    let before = project(&old);
    let after = project(&write(old));
    send_log_changes(ctx, guid, &[before], &[after], false);
    super::object::refresh_quest_chests(ctx, guid);
}

pub(crate) fn changed(
    ctx: &ReducerContext,
    old: Option<&CharacterQuest>,
    new: Option<&CharacterQuest>,
    slot: u8,
    target_guid: u64,
) {
    let Some(row) = new.or(old) else {
        return;
    };
    // A sessionless Group member's quest ids still reach the rest of the Group.
    if !super::has_world_session(ctx, row.character_guid)
        && crate::group::active_group_of(ctx, row.character_guid).is_none()
    {
        return;
    }
    if let Some((old, row)) = old.zip(new) {
        if old.counts == row.counts
            && old.rewarded == row.rewarded
            && old.failed == row.failed
            && old.deadline_micros == row.deadline_micros
        {
            return;
        }
        let mut objectives: Vec<_> = ctx
            .db
            .game_quest_objective()
            .by_quest()
            .filter(row.quest_entry)
            .map(|o| (o.kind, o.obj_index, o.target_entry, o.required_count))
            .collect();
        objectives.sort_unstable_by_key(|obj| obj.1);
        let mut messages: Vec<_> = codec::kill_progress_add_kills(
            row.quest_entry,
            super::object::client_id(ctx, target_guid),
            &old.counts,
            &row.counts,
            &objectives,
        )
        .into_iter()
        .map(|value| ServerOpcodeMessage::SMSG_QUESTUPDATE_ADD_KILL(Box::new(value)))
        .collect();
        if objectives.iter().any(|&(kind, index, _, required)| {
            kind == objective_kind::EXPLORE_AREATRIGGER
                && old.counts.get(index as usize).copied().unwrap_or(0) < required
                && row.counts.get(index as usize).copied().unwrap_or(0) >= required
        }) {
            messages.push(ServerOpcodeMessage::SMSG_QUESTUPDATE_COMPLETE(
                codec::build_questupdate_complete(row.quest_entry),
            ));
        }
        for message in messages {
            super::send_to_character(
                ctx,
                row.character_guid,
                message,
                super::EncodeFailure::Panic,
            );
        }
    }
    let in_slot = |quest: Option<&CharacterQuest>| {
        quest
            .filter(|quest| !quest.rewarded && usize::from(slot) < MAX_QUEST_LOG_SIZE)
            .map(|quest| {
                super::view::quest_slot(ctx, quest, slot, super::view::QuestProjection::Live)
            })
    };
    let before: Vec<_> = in_slot(old).into_iter().collect();
    let after: Vec<_> = in_slot(new)
        .map(|mut log| {
            // AddQuest initializes the log before AdjustQuestReqItemCount. Existing
            // items can complete the quest without firing SendQuestUpdateAddItem.
            if !old.is_some_and(CharacterQuest::is_active) && row.is_active() {
                log.counts.fill(0);
            }
            log
        })
        .or_else(|| {
            let entry = crate::quest::quest_log_entries(ctx, row.character_guid)
                .get(usize::from(slot))
                .copied()
                .filter(|entry| *entry != 0)?;
            crate::quest::character_quest_row(ctx, row.character_guid, entry).map(|quest| {
                super::view::quest_slot(ctx, &quest, slot, super::view::QuestProjection::Live)
            })
        })
        .into_iter()
        .collect();
    send_log_changes(
        ctx,
        row.character_guid,
        &before,
        &after,
        crate::gameobject::is_gameobject_guid(target_guid),
    );
    super::object::refresh_quest_chests(ctx, row.character_guid);
}

fn send_log_fields(ctx: &ReducerContext, guid: u64, fields: &codec::update_mask::UpdateMaskValues) {
    // Event credit refreshes just the packed state word. It must wait for
    // the same script boundary as a full log diff, even across nested relays.
    let queued = SCRIPT_LOG_FIELDS.with_borrow_mut(|batch| {
        let Some(batch) = batch else { return false };
        let pending = batch.entry(guid).or_default();
        for (field, value) in fields.iter() {
            pending.set_u32(field, value);
        }
        true
    });
    if queued {
        return;
    }
    let (opcode, body) = codec::build_values_update_raw(guid, fields);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

fn send_log_changes(
    ctx: &ReducerContext,
    guid: u64,
    before: &[codec::update_mask::QuestLogSlot],
    after: &[codec::update_mask::QuestLogSlot],
    object_credit: bool,
) {
    use codec::update_mask::{full_quest_log_mask, idx, quest_log_field, UpdateMaskValues};
    let before = full_quest_log_mask(before);
    let after = full_quest_log_mask(after);
    let mut changes = UpdateMaskValues::new();
    for field in idx::PLAYER_QUEST_LOG_1_1..idx::PLAYER_QUEST_LOG_1_1 + 3 * idx::QUEST_LOG_SLOTS {
        if before.get(field) != after.get(field) {
            changes.set_u32(field, after.get(field).unwrap_or(0));
        }
    }
    let merge = |fields: &mut UpdateMaskValues| {
        for (field, value) in changes.iter() {
            fields.set_u32(field, value);
        }
    };
    if !changes.is_empty() && !queue_fields(guid, merge) {
        // Credit messages are immediate. The log and activation fields wait
        // until Spell::SendLogExecute, including casts opened by an item.
        let held = object_credit
            && crate::pass::with_open(|pass| {
                merge(pass.object_owner_fields.entry(guid).or_default());
            })
            .is_some();
        if !held {
            send_log_fields(ctx, guid, &changes);
        }
    }
    let ids: Vec<_> = (0..idx::QUEST_LOG_SLOTS)
        .filter_map(|slot| changes.get(quest_log_field(slot, 0)).map(|id| (slot, id)))
        .collect();
    if ids.is_empty() {
        return;
    }
    for mate in group_mates(ctx, guid) {
        send_log_ids(ctx, guid, mate, &ids);
    }
}

fn group_mates(ctx: &ReducerContext, guid: u64) -> Vec<u64> {
    let Some(membership) = crate::group::active_group_of(ctx, guid) else {
        return Vec::new();
    };
    crate::group::members_of(ctx, membership.group_id)
        .into_iter()
        .map(|member| member.character_guid)
        .filter(|&mate| mate != guid)
        .collect()
}

fn log_ids(ctx: &ReducerContext, guid: u64) -> Vec<(u16, u32)> {
    (0..)
        .zip(crate::quest::quest_log_entries(ctx, guid))
        .filter(|&(_, entry)| entry != 0)
        .collect()
}

/// Sends `viewer` quest ids of `owner`'s log, the only part of it vmangos shows the Group
/// (`UF_FLAG_GROUP_ONLY`), while `viewer` has `owner` in view.
fn send_log_ids(ctx: &ReducerContext, owner: u64, viewer: u64, ids: &[(u16, u32)]) {
    let in_view = ctx
        .db
        .game_aoi_grant()
        .by_viewer()
        .filter((viewer, WORLD_ENTITY, owner))
        .next()
        .is_some();
    if !in_view || super::is_world_porting(ctx, viewer) {
        return;
    }
    let (opcode, body) = log_id_values(owner, ids);
    super::send_raw_to_character(ctx, viewer, opcode, body);
}

pub(super) fn log_id_values(owner: u64, ids: &[(u16, u32)]) -> (u16, Vec<u8>) {
    use codec::update_mask::{quest_log_field, UpdateMaskValues};
    let mut changes = UpdateMaskValues::new();
    for &(slot, id) in ids {
        changes.set_u32(quest_log_field(slot, 0), id);
    }
    codec::build_values_update_raw(owner, &changes)
}

// Group::AddMember builds both masks from the existing member's nonzero
// group-only fields, then reads the values from the player being shown.
fn joiner_log_ids(member: &[(u16, u32)], joiner: &[u32]) -> Vec<(u16, u32)> {
    member
        .iter()
        .map(|&(slot, _)| (slot, joiner[usize::from(slot)]))
        .collect()
}

pub(crate) fn party_joined(ctx: &ReducerContext, joiner: u64) {
    let mut entries = None;
    for mate in group_mates(ctx, joiner) {
        let ids = log_ids(ctx, mate);
        if ids.is_empty() {
            continue;
        }
        send_log_ids(ctx, mate, joiner, &ids);
        let log = entries.get_or_insert_with(|| crate::quest::quest_log_entries(ctx, joiner));
        send_log_ids(ctx, joiner, mate, &joiner_log_ids(&ids, log));
    }
}

pub(super) fn party_log_ids(ctx: &ReducerContext, owner: u64, viewer: u64) -> Vec<(u16, u32)> {
    if owner != viewer && crate::group::same_group(ctx, owner, viewer) {
        log_ids(ctx, owner)
    } else {
        Vec::new()
    }
}

/// The quest ids that follow a CREATE of a Group member.
pub(super) fn show_party_log(ctx: &ReducerContext, owner: u64, viewer: u64) {
    let ids = party_log_ids(ctx, owner, viewer);
    if !ids.is_empty() {
        send_log_ids(ctx, owner, viewer, &ids);
    }
}

pub(crate) fn event_credit(ctx: &ReducerContext, row: &CharacterQuestEventCredit, inserted: bool) {
    if !super::has_world_session(ctx, row.character_guid) {
        return;
    }
    if inserted {
        super::send_to_character(
            ctx,
            row.character_guid,
            ServerOpcodeMessage::SMSG_QUESTUPDATE_COMPLETE(codec::build_questupdate_complete(
                row.quest_entry,
            )),
            super::EncodeFailure::Panic,
        );
    }
    refresh_states(ctx, row.character_guid, &[row.quest_entry]);
}

pub(crate) fn group_event(
    ctx: &ReducerContext,
    recipient: u64,
    kind: u8,
    other: u64,
    payload: &str,
) {
    use lyracore_shared::quest::share_event_kind;
    if !super::has_world_session(ctx, recipient) {
        return;
    }
    let packets = match kind {
        share_event_kind::QUEST_SHARE => payload
            .parse()
            .map(|quest| details(ctx, other, quest, recipient))
            .unwrap_or_default(),
        share_event_kind::QUEST_PUSH_RESULT => payload
            .parse()
            .ok()
            .map(|code| {
                super::bounded(ServerOpcodeMessage::MSG_QUEST_PUSH_RESULT(Box::new(
                    codec::build_quest_push_result(other, code),
                )))
            })
            .into_iter()
            .collect(),
        share_event_kind::QUEST_CONFIRM_ACCEPT => payload
            .parse()
            .ok()
            .map(|quest| confirm_prompt(ctx, other, quest, recipient))
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    super::send_packets_to_character(ctx, recipient, packets);
}

// vmangos closes any gossip window before `SendQuestConfirmAccept`.
fn confirm_prompt(ctx: &ReducerContext, starter: u64, quest: u32, guid: u64) -> Vec<Packet> {
    let Some(mut template) = ctx.db.game_quest_template().entry().find(quest) else {
        return Vec::new();
    };
    locale::apply(
        ctx,
        locale::viewer(ctx, guid),
        field::TITLE,
        quest,
        &mut template.title,
    );
    [
        ServerOpcodeMessage::SMSG_GOSSIP_COMPLETE,
        ServerOpcodeMessage::SMSG_QUEST_CONFIRM_ACCEPT(Box::new(
            codec::build_quest_confirm_accept(quest, template.title, starter),
        )),
    ]
    .map(super::bounded)
    .into()
}

/// Player::ReputationChanged checks both gains and losses against the full standing.
pub(crate) fn reputation_changed(
    ctx: &ReducerContext,
    guid: u64,
    faction: u32,
    old: i32,
    new: i32,
) {
    if old == new || !super::has_world_session(ctx, guid) {
        return;
    }
    let crossed: Vec<_> = ctx
        .db
        .game_character_quest()
        .by_character_active()
        .filter((guid, false, false))
        .filter(|quest| {
            ctx.db
                .game_quest_objective()
                .by_quest()
                .filter(quest.quest_entry)
                .any(|objective| reputation_crossed(&objective, faction, old, new))
        })
        .map(|quest| quest.quest_entry)
        .collect();
    refresh_states(ctx, guid, &crossed);
}

fn reputation_crossed(objective: &QuestObjective, faction: u32, old: i32, new: i32) -> bool {
    let required = objective.required_count as i32;
    objective.kind == objective_kind::REPUTATION
        && objective.target_entry == faction
        && (old >= required) != (new >= required)
}

/// Resends the log slot of each active quest whose money cost the purse crosses.
pub(super) fn money_changed(ctx: &ReducerContext, guid: u64, old_money: u32, new_money: u32) {
    let crossed: Vec<_> = ctx
        .db
        .game_character_quest()
        .by_character_active()
        .filter((guid, false, false))
        .filter(|quest| {
            let required = required_money(ctx, quest.quest_entry);
            required != 0 && (old_money >= required) != (new_money >= required)
        })
        .map(|quest| quest.quest_entry)
        .collect();
    refresh_states(ctx, guid, &crossed);
}

// Player::ItemAddedQuestCheck sends a separate delta for each matching quest.
pub(super) fn item_gains(ctx: &ReducerContext, guid: u64, entry: u32, gained: u32) -> Vec<u32> {
    let mut updates = Vec::new();
    for (quest, objective) in deliveries_for_item(ctx, guid, entry) {
        let Some(&previous) = quest.counts.get(usize::from(objective.obj_index)) else {
            continue;
        };
        updates.extend(item_batches(
            objective.required_count,
            previous,
            gained,
            source_item(ctx, quest.quest_entry) == entry,
        ));
    }
    updates
}

fn item_batches(
    required: u32,
    previous: u32,
    gained: u32,
    source_item: bool,
) -> impl Iterator<Item = u32> {
    // Player::SendQuestUpdateAddItem uses six-bit batches.
    let delta = if source_item {
        0
    } else {
        gained.min(required.saturating_sub(previous))
    };
    (0..delta)
        .step_by(63)
        .map(move |sent| (delta - sent).min(63))
}

#[cfg(test)]
mod tests {
    use super::{item_batches, objective_kind, reputation_crossed, QuestObjective};

    #[test]
    fn the_four_dukes_query_pairs_the_delivery_with_the_first_of_four_kills() {
        let slots = super::query_objectives(
            8538,
            &[
                (0, 15206, 1, 0, 0),
                (1, 15207, 1, 0, 0),
                (2, 15220, 1, 0, 0),
                (3, 15208, 1, 0, 0),
                (4, 0, 0, 20948, 1),
            ],
        );
        assert_eq!(slots[0], (15206, 1, 20948, 1));
        assert_eq!(slots[3], (15208, 1, 0, 0));
    }

    #[test]
    fn sharpbeaks_cage_and_the_disruption_ends_keep_their_source_slots() {
        let cage = 144070 | 0x8000_0000;
        let sharpbeak = super::query_objectives(2994, &[(0, cage, 1, 0, 0)]);
        assert_eq!(sharpbeak[0], (0, 0, 0, 0));
        assert_eq!(sharpbeak[1], (cage, 1, 0, 0));
        assert_eq!(super::objective_slot(2994, false, 0), 1);
        let disruption = super::query_objectives(
            872,
            &[(0, 3269, 8, 0, 0), (1, 3266, 8, 0, 0), (2, 0, 0, 5063, 1)],
        );
        assert_eq!(disruption[2], (0, 0, 5063, 1));
        assert_eq!(super::objective_slot(872, true, 2), 4);
    }

    #[test]
    fn a_party_join_uses_the_existing_members_occupied_quest_slots_in_both_directions() {
        use super::joiner_log_ids;
        assert!(joiner_log_ids(&[], &[870]).is_empty());
        assert_eq!(joiner_log_ids(&[(0, 870)], &[0]), [(0, 0)]);
        assert_eq!(
            joiner_log_ids(&[(1, 870), (3, 871)], &[9, 10, 11, 0]),
            [(1, 10), (3, 0)]
        );
    }

    #[test]
    fn only_crossing_the_quest_factions_threshold_refreshes_the_log() {
        let mut objective = QuestObjective {
            id: 1,
            quest_entry: 100,
            obj_index: 0,
            kind: objective_kind::REPUTATION,
            target_entry: 47,
            required_count: (-3000_i32) as u32,
        };
        assert!(reputation_crossed(&objective, 47, -3001, -3000));
        assert!(reputation_crossed(&objective, 47, -3000, -3001));
        assert!(!reputation_crossed(&objective, 47, -3000, 0));
        assert!(!reputation_crossed(&objective, 72, -3001, -3000));
        objective.kind = objective_kind::COLLECT_ITEM;
        assert!(!reputation_crossed(&objective, 47, -3001, -3000));
    }

    #[test]
    fn quest_item_updates_stop_at_the_requirement_and_skip_source_items() {
        let batches = |required, previous, gained, source| {
            item_batches(required, previous, gained, source).collect::<Vec<_>>()
        };
        assert_eq!(batches(5, 4, 5, false), [1]);
        assert_eq!(batches(5, 0, 2, false), [2]);
        assert!(batches(5, 5, 1, false).is_empty());
        assert!(batches(5, 7, 1, false).is_empty());
        assert!(batches(5, 0, 5, true).is_empty());
        assert_eq!(batches(130, 2, 200, false), [63, 63, 2]);
    }
}
