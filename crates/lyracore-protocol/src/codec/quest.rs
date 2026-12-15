use lyracore_shared::quest::{objective_kind, quest_role, StartSighting};
use wow_world_base::shared::quest_party_message_vanilla_tbc::QuestPartyMessage;
use wow_world_messages::vanilla::{
    Gold, Level, NpcTextUpdateEmote, QuestCompletable, QuestGiverStatus, QuestItem,
    QuestItemRequirement, QuestItemReward, MSG_QUEST_PUSH_RESULT, SMSG_QUESTGIVER_OFFER_REWARD,
    SMSG_QUESTGIVER_QUEST_COMPLETE, SMSG_QUESTGIVER_QUEST_LIST, SMSG_QUESTGIVER_REQUEST_ITEMS,
    SMSG_QUESTGIVER_STATUS, SMSG_QUESTUPDATE_ADD_KILL, SMSG_QUESTUPDATE_FAILEDTIMER,
};
use wow_world_messages::Guid;

#[derive(Clone, Debug, PartialEq)]
pub struct QuestRewardView {
    pub item_entry: u32,
    pub count: u32,
    pub display_id: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct QuestEmotes {
    pub incomplete: u32,
    pub complete: u32,
    /// (delay, emote) pairs in display order.
    pub offer_reward: Vec<(u32, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct QuestPresentationView {
    pub point: (u32, f32, f32, u32),
    pub end_text: String,
    pub labels: [String; 4],
    pub details_emotes: [(u32, u32); 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuestDetailView {
    pub presentation: QuestPresentationView,
    pub quest_id: u32,
    pub quest_level: u32,
    pub auto_complete: bool,
    pub quest_type: u32,
    pub zone_or_sort: i32,
    pub reputation_objective: (u32, i32),
    pub title: String,
    pub details: String,
    pub objectives_text: String,
    pub offer_reward_text: String,
    pub request_items_text: String,
    /// Signed: a quest that costs money carries the negated cost.
    pub money_reward: i32,
    pub next_quest_id: u32,
    pub max_level_money_reward: u32,
    pub flags: u32,
    /// `RewSpell`, the spell the quest windows show.
    pub reward_spell: u32,
    pub src_item: u32,
    pub rewards: Vec<QuestRewardView>,
    pub choice_rewards: Vec<QuestRewardView>,
    pub required_items: Vec<QuestRewardView>,
    pub emotes: QuestEmotes,
    /// GameObject objectives set the high bit of the entry.
    pub objectives: Vec<(u32, u32, u32, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GiverQuestEval {
    pub quest_id: u32,
    pub title: String,
    pub level: u32,
    pub role: u8,
    /// The full accept Gate passes; the quest list offers it. Also read for an untaken
    /// auto-complete quest this giver ends.
    pub startable: bool,
    /// The overhead mark of a quest this giver starts; `Hidden` for one it ends.
    pub sighting: StartSighting,
    pub active: bool,
    pub complete: bool,
    /// vmangos `Quest::IsAutoComplete`; an untaken one this giver ends marks as complete.
    pub auto_complete: bool,
    pub repeatable: bool,
}

pub fn eval_status(e: &GiverQuestEval) -> QuestGiverStatus {
    if e.role == quest_role::END {
        return match (e.active, e.complete) {
            (true, true) if e.auto_complete && e.repeatable => QuestGiverStatus::RewardRep,
            (true, true) => QuestGiverStatus::Reward2,
            (true, false) => QuestGiverStatus::Incomplete,
            (false, _) if e.auto_complete && e.startable && e.repeatable => {
                QuestGiverStatus::RewardRep
            }
            (false, _) if e.auto_complete && e.startable => QuestGiverStatus::Reward2,
            (false, _) => QuestGiverStatus::None,
        };
    }
    match e.sighting {
        StartSighting::Hidden => QuestGiverStatus::None,
        StartSighting::Upcoming => QuestGiverStatus::Unavailable,
        StartSighting::Trivial => QuestGiverStatus::Chat,
        StartSighting::Offered => QuestGiverStatus::Available,
        StartSighting::AutoComplete | StartSighting::RewardedRepeatable => {
            QuestGiverStatus::RewardRep
        }
    }
}

// The highest numeric status wins; QuestGiverStatus orders by its wire value.
pub fn quest_giver_status(evals: &[GiverQuestEval]) -> QuestGiverStatus {
    evals
        .iter()
        .map(eval_status)
        .max()
        .unwrap_or(QuestGiverStatus::None)
}

pub fn build_questgiver_status(
    giver_guid: u64,
    status: QuestGiverStatus,
) -> SMSG_QUESTGIVER_STATUS {
    SMSG_QUESTGIVER_STATUS {
        guid: Guid::new(giver_guid),
        status,
    }
}

/// Player::SendQuestUpdateAddCreatureOrGo uses the high bit for GameObjects.
pub fn kill_progress_add_kills(
    quest_entry: u32,
    target_guid: u64,
    old_counts: &[u32],
    new_counts: &[u32],
    objectives: &[(u8, u8, u32, u32)],
) -> Vec<SMSG_QUESTUPDATE_ADD_KILL> {
    objectives
        .iter()
        .filter_map(|&(kind, obj_index, target_entry, required)| {
            let creature_id = match kind {
                objective_kind::KILL_CREATURE => target_entry,
                objective_kind::USE_GAMEOBJECT => target_entry | 0x8000_0000,
                _ => return None,
            };
            let i = usize::from(obj_index);
            let kill_count = *new_counts.get(i)?;
            (kill_count > old_counts.get(i).copied().unwrap_or(0)).then(|| {
                SMSG_QUESTUPDATE_ADD_KILL {
                    quest_id: quest_entry,
                    creature_id,
                    kill_count,
                    required_kill_count: required,
                    guid: Guid::new(target_guid),
                }
            })
        })
        .collect()
}

#[cfg(test)]
mod add_kill_tests {
    use super::*;

    #[test]
    fn gameobject_progress_marks_the_entry_and_keeps_the_spawn_guid() {
        let objectives = [
            (objective_kind::USE_GAMEOBJECT, 0, 123, 3),
            (objective_kind::EXPLORE_AREATRIGGER, 1, 123, 1),
        ];
        let guid = 0xf110_0000_7b00_0001;
        let out = kill_progress_add_kills(42, guid, &[1, 0], &[2, 1], &objectives);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].creature_id, 0x8000_007b);
        assert_eq!(out[0].guid, Guid::new(guid));
        assert_eq!((out[0].kill_count, out[0].required_kill_count), (2, 3));
        assert!(kill_progress_add_kills(42, guid, &[2], &[0], &objectives).is_empty());
    }

    #[test]
    fn emits_one_per_incremented_kill_objective() {
        let objs = [(0u8, 0u8, 257u32, 10u32), (1, 1, 999, 5)];
        let out = kill_progress_add_kills(15, 99, &[2, 4], &[3, 5], &objs);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].quest_id, 15);
        assert_eq!(out[0].guid, Guid::new(99));
        assert_eq!(out[0].creature_id, 257);
        assert_eq!(out[0].kill_count, 3);
        assert_eq!(out[0].required_kill_count, 10);
        assert!(kill_progress_add_kills(15, 99, &[3, 5], &[3, 5], &objs).is_empty());
    }
}

pub fn build_questupdate_failedtimer(quest_id: u32) -> SMSG_QUESTUPDATE_FAILEDTIMER {
    SMSG_QUESTUPDATE_FAILEDTIMER { quest_id }
}

/// `SMSG_QUESTGIVER_QUEST_INVALID` (0x018F): reason u32.
pub fn build_questgiver_quest_invalid(
    reason: wow_world_messages::vanilla::QuestFailedReason,
) -> wow_world_messages::vanilla::SMSG_QUESTGIVER_QUEST_INVALID {
    wow_world_messages::vanilla::SMSG_QUESTGIVER_QUEST_INVALID { msg: reason }
}

/// `SMSG_QUESTGIVER_QUEST_FAILED` (0x0192): quest id u32, reason u32.
pub fn build_questgiver_quest_failed(
    quest_id: u32,
    reason: wow_world_messages::vanilla::QuestFailedReason,
) -> wow_world_messages::vanilla::SMSG_QUESTGIVER_QUEST_FAILED {
    wow_world_messages::vanilla::SMSG_QUESTGIVER_QUEST_FAILED { quest_id, reason }
}

/// `SMSG_QUESTUPDATE_COMPLETE` (0x0198): quest id u32.
pub fn build_questupdate_complete(
    quest_id: u32,
) -> wow_world_messages::vanilla::SMSG_QUESTUPDATE_COMPLETE {
    wow_world_messages::vanilla::SMSG_QUESTUPDATE_COMPLETE { quest_id }
}

/// `SMSG_QUEST_CONFIRM_ACCEPT` (0x019C): quest id u32, title, starting player's guid.
pub fn build_quest_confirm_accept(
    quest_id: u32,
    quest_title: String,
    starter_guid: u64,
) -> wow_world_messages::vanilla::SMSG_QUEST_CONFIRM_ACCEPT {
    wow_world_messages::vanilla::SMSG_QUEST_CONFIRM_ACCEPT {
        quest_id,
        quest_title,
        guid: Guid::new(starter_guid),
    }
}

pub fn build_quest_push_result(member_guid: u64, code: u8) -> MSG_QUEST_PUSH_RESULT {
    MSG_QUEST_PUSH_RESULT {
        guid: Guid::new(member_guid),
        message: QuestPartyMessage::try_from(code).unwrap_or(QuestPartyMessage::SharingQuest),
    }
}

pub fn quest_menu_items(evals: &[GiverQuestEval]) -> Vec<QuestItem> {
    evals
        .iter()
        .filter_map(|e| {
            let status = menu_icon(e);
            (status != QuestGiverStatus::None).then(|| QuestItem {
                quest_id: e.quest_id,
                quest_icon: status.as_int() as u32,
                level: Level::new(e.level as u8),
                title: e.title.clone(),
            })
        })
        .collect()
}

/// Completed quests use RewardRep, 4, in menus and Reward2, 7, above the giver.
fn menu_icon(e: &GiverQuestEval) -> QuestGiverStatus {
    if e.role == quest_role::END && e.active {
        if e.complete {
            QuestGiverStatus::RewardRep
        } else {
            QuestGiverStatus::Incomplete
        }
    } else if e.role == quest_role::START && e.startable && e.auto_complete {
        QuestGiverStatus::RewardRep
    } else if e.role == quest_role::START && e.startable {
        QuestGiverStatus::Available
    } else {
        QuestGiverStatus::None
    }
}

fn reward_items(rewards: &[QuestRewardView]) -> Vec<QuestItemReward> {
    rewards
        .iter()
        .map(|r| QuestItemReward {
            item: r.item_entry,
            item_count: r.count,
        })
        .collect()
}

fn reward_items_with_icon(rewards: &[QuestRewardView]) -> Vec<QuestItemRequirement> {
    rewards
        .iter()
        .map(|r| QuestItemRequirement {
            item: r.item_entry,
            item_count: r.count,
            item_display_id: r.display_id,
        })
        .collect()
}

#[derive(Default)]
pub struct QuestListGreeting {
    pub title: String,
    pub emote_delay: u32,
    pub emote: u32,
}

pub fn build_quest_list(
    giver_guid: u64,
    greeting: QuestListGreeting,
    evals: &[GiverQuestEval],
) -> SMSG_QUESTGIVER_QUEST_LIST {
    SMSG_QUESTGIVER_QUEST_LIST {
        npc: Guid::new(giver_guid),
        title: greeting.title,
        emote_delay: greeting.emote_delay,
        emote: greeting.emote,
        quest_items: quest_menu_items(evals),
    }
}

/// Build 5875 needs item/count/display triples and four emote/delay pairs; gtker omits them.
pub fn build_quest_details_raw(giver_guid: u64, d: &QuestDetailView) -> (u16, Vec<u8>) {
    const SMSG_QUESTGIVER_QUEST_DETAILS: u16 = 0x0188;
    const DETAILS_EMOTE_COUNT: u32 = 4;

    let mut body = Vec::with_capacity(
        12 + d.title.len()
            + d.details.len()
            + d.objectives_text.len()
            + 1
            + 1
            + 1
            + 4
            + 4
            + (d.choice_rewards.len() + d.rewards.len()) * 12
            + 4
            + 4
            + 4
            + (DETAILS_EMOTE_COUNT as usize) * 8,
    );
    body.extend_from_slice(&giver_guid.to_le_bytes());
    body.extend_from_slice(&d.quest_id.to_le_bytes());
    for text in [&d.title, &d.details, &d.objectives_text] {
        super::push_cstr(&mut body, text);
    }
    body.extend_from_slice(&1u32.to_le_bytes());
    for rewards in [&d.choice_rewards, &d.rewards] {
        body.extend_from_slice(&(rewards.len() as u32).to_le_bytes());
        for reward in rewards.iter() {
            body.extend_from_slice(&reward.item_entry.to_le_bytes());
            body.extend_from_slice(&reward.count.to_le_bytes());
            body.extend_from_slice(&reward.display_id.to_le_bytes());
        }
    }
    body.extend_from_slice(&d.money_reward.to_le_bytes());
    body.extend_from_slice(&d.reward_spell.to_le_bytes());
    body.extend_from_slice(&DETAILS_EMOTE_COUNT.to_le_bytes());
    for (emote, delay) in d.presentation.details_emotes {
        body.extend_from_slice(&emote.to_le_bytes());
        body.extend_from_slice(&delay.to_le_bytes());
    }
    (SMSG_QUESTGIVER_QUEST_DETAILS, body)
}

pub fn build_offer_reward(giver_guid: u64, d: &QuestDetailView) -> SMSG_QUESTGIVER_OFFER_REWARD {
    SMSG_QUESTGIVER_OFFER_REWARD {
        npc: Guid::new(giver_guid),
        quest_id: d.quest_id,
        title: d.title.clone(),
        offer_reward_text: d.offer_reward_text.clone(),
        auto_finish: true,
        emotes: d
            .emotes
            .offer_reward
            .iter()
            .map(|&(delay, emote)| NpcTextUpdateEmote { delay, emote })
            .collect(),
        choice_item_rewards: reward_items_with_icon(&d.choice_rewards),
        item_rewards: reward_items_with_icon(&d.rewards),
        money_reward: Gold::new(d.money_reward as u32),
        // The wire carries the quest flags, then RewSpell, where gtker names two reward spells.
        reward_spell: d.flags,
        reward_spell_cast: d.reward_spell,
    }
}

pub fn build_request_items(
    giver_guid: u64,
    d: &QuestDetailView,
    completable: bool,
    close_on_cancel: bool,
) -> SMSG_QUESTGIVER_REQUEST_ITEMS {
    SMSG_QUESTGIVER_REQUEST_ITEMS {
        npc: Guid::new(giver_guid),
        quest_id: d.quest_id,
        title: d.title.clone(),
        request_items_text: d.request_items_text.clone(),
        emote_delay: 0,
        emote: if completable {
            d.emotes.complete
        } else {
            d.emotes.incomplete
        },
        auto_finish: close_on_cancel,
        required_money: Gold::new((-i64::from(d.money_reward)).max(0) as u32),
        required_items: reward_items_with_icon(&d.required_items),
        unknown1: 0x02,
        completable: if completable {
            QuestCompletable::Completeable
        } else {
            QuestCompletable::NotCompletable
        },
        flags2: 0x04,
        flags3: 0x08,
    }
}

// gtker writes u16 reputation-faction fields; build 5875 reads u32.
const SMSG_QUEST_QUERY_RESPONSE_OPCODE: u16 = 0x005D;

pub fn build_quest_query_response_raw(d: &QuestDetailView) -> (u16, Vec<u8>) {
    let mut body = Vec::with_capacity(256);
    let u32le = |body: &mut Vec<u8>, v: u32| body.extend_from_slice(&v.to_le_bytes());
    u32le(&mut body, d.quest_id);
    u32le(&mut body, if d.auto_complete { 0 } else { 2 });
    u32le(&mut body, d.quest_level);
    body.extend_from_slice(&d.zone_or_sort.to_le_bytes());
    u32le(&mut body, d.quest_type);
    u32le(&mut body, d.reputation_objective.0);
    body.extend_from_slice(&d.reputation_objective.1.to_le_bytes());
    u32le(&mut body, 0);
    u32le(&mut body, 0);
    u32le(&mut body, d.next_quest_id);
    u32le(&mut body, d.money_reward as u32);
    u32le(&mut body, d.max_level_money_reward);
    u32le(&mut body, d.reward_spell);
    u32le(&mut body, d.src_item);
    u32le(&mut body, d.flags);
    for i in 0..4 {
        let (item, count) = d
            .rewards
            .get(i)
            .map(|r| (r.item_entry, r.count))
            .unwrap_or((0, 0));
        u32le(&mut body, item);
        u32le(&mut body, count);
    }
    for i in 0..6 {
        let (item, count) = d
            .choice_rewards
            .get(i)
            .map(|r| (r.item_entry, r.count))
            .unwrap_or((0, 0));
        u32le(&mut body, item);
        u32le(&mut body, count);
    }
    let (map, x, y, options) = d.presentation.point;
    u32le(&mut body, map);
    body.extend_from_slice(&x.to_le_bytes());
    body.extend_from_slice(&y.to_le_bytes());
    u32le(&mut body, options);
    super::push_cstr(&mut body, &d.title);
    super::push_cstr(&mut body, &d.objectives_text);
    super::push_cstr(&mut body, &d.details);
    super::push_cstr(&mut body, &d.presentation.end_text);
    for i in 0..4 {
        let (creature_or_go, count, req_item, req_item_count) =
            d.objectives.get(i).copied().unwrap_or((0, 0, 0, 0));
        u32le(&mut body, creature_or_go);
        u32le(&mut body, count);
        u32le(&mut body, req_item);
        u32le(&mut body, req_item_count);
    }
    for label in &d.presentation.labels {
        super::push_cstr(&mut body, label);
    }
    (SMSG_QUEST_QUERY_RESPONSE_OPCODE, body)
}

/// The completion popup shows the reward at the resulting level. Money is signed like the offer.
pub fn build_quest_complete(
    d: &QuestDetailView,
    experience: u32,
    money: i32,
) -> SMSG_QUESTGIVER_QUEST_COMPLETE {
    SMSG_QUESTGIVER_QUEST_COMPLETE {
        quest_id: d.quest_id,
        unknown: 0x03,
        experience_reward: experience,
        money_reward: Gold::new(money as u32),
        item_rewards: reward_items(&d.rewards),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wow_world_messages::vanilla::opcodes::ServerOpcodeMessage;

    fn ev(role: u8, startable: bool, active: bool, complete: bool) -> GiverQuestEval {
        GiverQuestEval {
            quest_id: 7,
            title: "Q".into(),
            level: 2,
            role,
            startable,
            sighting: if startable {
                StartSighting::Offered
            } else {
                StartSighting::Hidden
            },
            active,
            complete,
            auto_complete: false,
            repeatable: false,
        }
    }

    fn sighted(sighting: StartSighting) -> GiverQuestEval {
        GiverQuestEval {
            sighting,
            ..ev(quest_role::START, false, false, false)
        }
    }

    #[test]
    fn each_start_sighting_has_its_own_mark() {
        assert_eq!(
            eval_status(&sighted(StartSighting::Hidden)),
            QuestGiverStatus::None
        );
        assert_eq!(
            eval_status(&sighted(StartSighting::Upcoming)),
            QuestGiverStatus::Unavailable
        );
        assert_eq!(
            eval_status(&sighted(StartSighting::Trivial)),
            QuestGiverStatus::Chat
        );
        assert_eq!(
            eval_status(&sighted(StartSighting::Offered)),
            QuestGiverStatus::Available
        );
        assert_eq!(
            eval_status(&sighted(StartSighting::RewardedRepeatable)),
            QuestGiverStatus::RewardRep
        );
        assert_eq!(
            eval_status(&sighted(StartSighting::AutoComplete)),
            QuestGiverStatus::RewardRep
        );
    }

    fn auto_completed(role: u8, repeatable: bool) -> GiverQuestEval {
        GiverQuestEval {
            auto_complete: true,
            repeatable,
            ..ev(role, true, false, false)
        }
    }

    #[test]
    fn an_untaken_auto_complete_quest_marks_its_ender_as_complete() {
        assert_eq!(
            eval_status(&auto_completed(quest_role::END, false)),
            QuestGiverStatus::Reward2
        );
        assert_eq!(
            eval_status(&auto_completed(quest_role::END, true)),
            QuestGiverStatus::RewardRep
        );
        assert_eq!(
            eval_status(&GiverQuestEval {
                startable: false,
                ..auto_completed(quest_role::END, false)
            }),
            QuestGiverStatus::None
        );
    }

    #[test]
    fn a_taken_complete_repeatable_auto_complete_quest_marks_its_ender_with_the_reward_rep_status()
    {
        let complete = |auto_complete, repeatable| GiverQuestEval {
            auto_complete,
            repeatable,
            ..ev(quest_role::END, false, true, true)
        };
        assert_eq!(
            eval_status(&complete(true, true)),
            QuestGiverStatus::RewardRep
        );
        assert_eq!(
            eval_status(&complete(true, false)),
            QuestGiverStatus::Reward2
        );
        assert_eq!(
            eval_status(&complete(false, true)),
            QuestGiverStatus::Reward2
        );
    }

    #[test]
    fn the_quest_list_offers_an_auto_complete_quest_with_the_reward_icon_from_its_starter_only() {
        let evals = [
            auto_completed(quest_role::START, false),
            auto_completed(quest_role::END, false),
        ];
        let items = quest_menu_items(&evals);
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].quest_icon,
            QuestGiverStatus::RewardRep.as_int() as u32
        );
    }

    #[test]
    fn an_ended_quest_marks_only_while_it_is_in_the_log() {
        assert_eq!(
            eval_status(&ev(quest_role::END, false, true, true)),
            QuestGiverStatus::Reward2
        );
        assert_eq!(
            eval_status(&ev(quest_role::END, false, true, false)),
            QuestGiverStatus::Incomplete
        );
        assert_eq!(
            eval_status(&GiverQuestEval {
                sighting: StartSighting::Offered,
                ..ev(quest_role::END, false, false, false)
            }),
            QuestGiverStatus::None
        );
    }

    #[test]
    fn the_highest_numeric_status_wins() {
        assert_eq!(
            quest_giver_status(&[
                ev(quest_role::START, true, false, false),
                ev(quest_role::END, false, true, true)
            ]),
            QuestGiverStatus::Reward2
        );
        assert_eq!(
            quest_giver_status(&[
                ev(quest_role::END, false, true, false),
                ev(quest_role::START, true, false, false)
            ]),
            QuestGiverStatus::Available
        );
        assert_eq!(
            quest_giver_status(&[
                sighted(StartSighting::Trivial),
                ev(quest_role::END, false, true, false)
            ]),
            QuestGiverStatus::Incomplete
        );
        assert_eq!(
            quest_giver_status(&[
                sighted(StartSighting::Upcoming),
                sighted(StartSighting::Trivial)
            ]),
            QuestGiverStatus::Chat
        );
        assert_eq!(
            quest_giver_status(&[
                sighted(StartSighting::Upcoming),
                sighted(StartSighting::Hidden)
            ]),
            QuestGiverStatus::Unavailable
        );
        assert_eq!(quest_giver_status(&[]), QuestGiverStatus::None);
    }

    #[test]
    fn questgiver_status_echoes_the_giver_and_its_overhead_icon() {
        let msg = build_questgiver_status(0xF130_0000_0000_0001, QuestGiverStatus::Available);
        assert_eq!(msg.guid.guid(), 0xF130_0000_0000_0001);
        assert_eq!(msg.status, QuestGiverStatus::Available);
    }

    #[test]
    fn quest_list_filters_to_actionable_and_tags_icons() {
        let evals = [
            ev(quest_role::START, true, false, false),
            ev(quest_role::END, false, true, true),
            ev(quest_role::START, false, false, false),
        ];
        let list = build_quest_list(100, QuestListGreeting::default(), &evals);
        assert_eq!(list.quest_items.len(), 2);
        assert_eq!(
            list.quest_items[0].quest_icon,
            QuestGiverStatus::Available.as_int() as u32
        );
        assert_eq!(
            list.quest_items[1].quest_icon,
            QuestGiverStatus::RewardRep.as_int() as u32
        );
    }

    #[test]
    fn census_quest_details_send_every_template_slot_including_trailing_zeros() {
        for (quest_id, emotes) in [
            (783, [1, 1, 0, 0]),
            (305, [5, 1, 5, 0]),
            (458, [1, 1, 1, 0]),
        ] {
            let mut d = detail_view();
            d.quest_id = quest_id;
            d.presentation.details_emotes = emotes.map(|id| (id, 0));
            let (opcode, body) = build_quest_details_raw(1, &d);
            assert_eq!(opcode, 392);
            let fields: Vec<_> = body[body.len() - 36..]
                .chunks_exact(4)
                .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
                .collect();
            assert_eq!(
                fields,
                [4, emotes[0], 0, emotes[1], 0, emotes[2], 0, 0, 0],
                "quest {quest_id}"
            );
        }
    }

    #[test]
    fn quest_packets_preserve_emote_delays_map_points_closing_text_and_label_slots() {
        let mut d = detail_view();
        d.presentation.details_emotes[0] = (5, 2000);
        d.presentation.point = (0, -8859.75, 617.459, 1);
        d.presentation.end_text = "Return".into();
        d.presentation.labels[3] = "Key".into();
        let (_, details) = build_quest_details_raw(1, &d);
        assert_eq!(
            &details[details.len() - 32..details.len() - 24],
            &[5, 0, 0, 0, 208, 7, 0, 0]
        );
        let (_, body) = build_quest_query_response_raw(&d);
        assert_eq!(&body[144..148], &(-8859.75f32).to_le_bytes());
        assert_eq!(&body[148..152], &617.459f32.to_le_bytes());
        assert_eq!(&body[152..156], &1u32.to_le_bytes());
        assert!(body.ends_with(b"\0\0\0Key\0"));
        let start = 156 + d.title.len() + d.objectives_text.len() + d.details.len() + 3;
        assert_eq!(&body[start..start + 7], b"Return\0");
    }

    #[test]
    fn quest_query_preserves_the_auto_complete_method() {
        for (auto_complete, method) in [(true, 0u32), (false, 2)] {
            let d = QuestDetailView {
                auto_complete,
                ..detail_view()
            };
            let (_, body) = build_quest_query_response_raw(&d);
            assert_eq!(&body[4..8], method.to_le_bytes());
        }
    }

    #[test]
    fn quest_query_preserves_the_world_type_after_zone_or_sort() {
        for quest_type in [0, 1, 21, 41, 62, 81, 82] {
            let d = QuestDetailView {
                quest_type,
                ..detail_view()
            };
            let (_, body) = build_quest_query_response_raw(&d);
            assert_eq!(&body[16..20], quest_type.to_le_bytes());
        }
    }

    #[test]
    fn quest_query_response_raw_is_well_formed() {
        let d = QuestDetailView {
            quest_id: 783,
            auto_complete: false,
            quest_type: 0,
            quest_level: 1,
            zone_or_sort: 12,
            reputation_objective: (47, -3000),
            title: "A Threat Within".into(),
            details: "D".into(),
            objectives_text: "O".into(),
            offer_reward_text: String::new(),
            request_items_text: String::new(),
            money_reward: 0,
            next_quest_id: 0,
            max_level_money_reward: 0,
            flags: 0,
            reward_spell: 0,
            src_item: 0,
            rewards: vec![],
            choice_rewards: vec![],
            required_items: vec![],
            presentation: QuestPresentationView::default(),
            emotes: QuestEmotes::default(),
            objectives: vec![],
        };
        let (opcode, body) = build_quest_query_response_raw(&d);
        assert_eq!(opcode, 0x005D);
        assert_eq!(&body[0..4], &783u32.to_le_bytes());
        assert_eq!(&body[12..16], &12i32.to_le_bytes());
        assert_eq!(&body[20..24], &47u32.to_le_bytes());
        assert_eq!(&body[24..28], &(-3000i32).to_le_bytes());
        assert_eq!(&body[156..156 + 15], b"A Threat Within");
        let title_pos = body
            .windows(15)
            .position(|w| w == b"A Threat Within")
            .expect("full title present");
        assert_eq!(title_pos, 156);
        assert_eq!(body[title_pos + 15], 0);
    }

    #[test]
    fn quest_query_response_raw_threads_next_quest_id_and_max_level_money_reward() {
        let d = QuestDetailView {
            next_quest_id: 15,
            money_reward: 500,
            max_level_money_reward: 4200,
            flags: 0,
            ..detail_view()
        };
        let (_, body) = build_quest_query_response_raw(&d);
        assert_eq!(&body[36..40], &15u32.to_le_bytes(), "next_quest_in_chain");
        assert_eq!(
            &body[40..44],
            &500u32.to_le_bytes(),
            "money_reward (unaffected sibling field)"
        );
        assert_eq!(
            &body[44..48],
            &4200u32.to_le_bytes(),
            "max_level_money_reward"
        );
    }

    #[test]
    fn offer_reward_and_details_arm_auto_finish() {
        let mut d = detail_view();
        d.title = "T".into();

        // Guid, quest id and two CStrings put auto_finish at byte 15.
        let mut framed = Vec::new();
        ServerOpcodeMessage::SMSG_QUESTGIVER_OFFER_REWARD(Box::new(build_offer_reward(100, &d)))
            .write_unencrypted_server(&mut framed)
            .unwrap();
        assert_eq!(
            u16::from_le_bytes([framed[2], framed[3]]),
            0x018D,
            "opcode == SMSG_QUESTGIVER_OFFER_REWARD"
        );
        let body = &framed[4..];
        assert_eq!(
            &body[15..19],
            &1u32.to_le_bytes(),
            "OFFER_REWARD auto_finish (EnableNext) must be 1"
        );

        // Guid, quest id and three CStrings put auto_finish at byte 16.
        let (opcode, body) = build_quest_details_raw(100, &d);
        assert_eq!(opcode, 0x0188, "opcode == SMSG_QUESTGIVER_QUEST_DETAILS");
        assert_eq!(
            &body[16..20],
            &1u32.to_le_bytes(),
            "DETAILS auto_finish (ActivateAccept) must be 1"
        );
    }

    #[test]
    fn quest_details_raw_uses_display_triples_and_four_emotes() {
        let d = QuestDetailView {
            title: "T".into(),
            details: String::new(),
            objectives_text: String::new(),
            choice_rewards: vec![QuestRewardView {
                item_entry: 1234,
                count: 2,
                display_id: 55,
            }],
            rewards: vec![QuestRewardView {
                item_entry: 5678,
                count: 3,
                display_id: 66,
            }],
            ..detail_view()
        };
        let (opcode, body) = build_quest_details_raw(100, &d);

        assert_eq!(opcode, 0x0188);
        assert_eq!(&body[16..20], &1u32.to_le_bytes());
        assert_eq!(&body[20..24], &1u32.to_le_bytes());
        assert_eq!(&body[24..36], &[210, 4, 0, 0, 2, 0, 0, 0, 55, 0, 0, 0]);
        assert_eq!(&body[36..40], &1u32.to_le_bytes());
        assert_eq!(&body[40..52], &[46, 22, 0, 0, 3, 0, 0, 0, 66, 0, 0, 0]);
        assert_eq!(&body[60..64], &4u32.to_le_bytes());
        assert_eq!(
            body.len(),
            96,
            "four zeroed emote/delay pairs follow the count"
        );
    }

    fn detail_view() -> QuestDetailView {
        QuestDetailView {
            quest_id: 7,
            auto_complete: false,
            quest_type: 0,
            quest_level: 1,
            zone_or_sort: 12,
            reputation_objective: (0, 0),
            title: String::new(),
            details: String::new(),
            objectives_text: String::new(),
            offer_reward_text: String::new(),
            request_items_text: String::new(),
            money_reward: 0,
            next_quest_id: 0,
            max_level_money_reward: 0,
            flags: 0,
            reward_spell: 0,
            src_item: 0,
            rewards: Vec::new(),
            choice_rewards: Vec::new(),
            required_items: Vec::new(),
            presentation: QuestPresentationView::default(),
            emotes: QuestEmotes::default(),
            objectives: Vec::new(),
        }
    }

    #[test]
    fn failedtimer_wire_pin() {
        let msg = build_questupdate_failedtimer(783);
        assert_eq!(msg.quest_id, 783);
        let mut framed = Vec::new();
        ServerOpcodeMessage::SMSG_QUESTUPDATE_FAILEDTIMER(msg)
            .write_unencrypted_server(&mut framed)
            .unwrap();
        assert_eq!(u16::from_le_bytes([framed[2], framed[3]]), 0x0197);
        let body = &framed[4..];
        assert_eq!(&body[0..4], &783u32.to_le_bytes());
    }

    #[test]
    fn quest_push_result_wire_pin() {
        use lyracore_shared::quest::share_result;
        let msg = build_quest_push_result(0xF130_0000_0000_0042, share_result::HAVE_QUEST);
        assert_eq!(msg.guid.guid(), 0xF130_0000_0000_0042);
        assert_eq!(msg.message, QuestPartyMessage::HaveQuest);
        let mut framed = Vec::new();
        ServerOpcodeMessage::MSG_QUEST_PUSH_RESULT(Box::new(msg))
            .write_unencrypted_server(&mut framed)
            .unwrap();
        assert_eq!(u16::from_le_bytes([framed[2], framed[3]]), 0x0276);
        let body = &framed[4..];
        assert_eq!(&body[0..8], &0xF130_0000_0000_0042u64.to_le_bytes());
        assert_eq!(body[8], share_result::HAVE_QUEST);
    }

    #[test]
    fn quest_confirm_accept_wire_pin() {
        let msg = build_quest_confirm_accept(309, "Hi".into(), 0x42);
        let mut framed = Vec::new();
        ServerOpcodeMessage::SMSG_QUEST_CONFIRM_ACCEPT(Box::new(msg))
            .write_unencrypted_server(&mut framed)
            .unwrap();
        assert_eq!(u16::from_le_bytes([framed[2], framed[3]]), 0x019C);
        assert_eq!(
            &framed[4..],
            [0x35, 0x01, 0, 0, b'H', b'i', 0, 0x42, 0, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn quest_push_result_out_of_range_code_falls_back_to_sharing() {
        let msg = build_quest_push_result(1, 255);
        assert_eq!(msg.message, QuestPartyMessage::SharingQuest);
    }

    #[test]
    fn complete_popup_carries_resolved_rewards() {
        let d = QuestDetailView {
            quest_id: 7,
            auto_complete: false,
            quest_type: 0,
            quest_level: 2,
            zone_or_sort: 12,
            reputation_objective: (0, 0),
            title: "Kobold Camp Cleanup".into(),
            details: "The kobolds infest the mine.".into(),
            objectives_text: "Kobold Vermin slain: 0/10".into(),
            offer_reward_text: "Well done.".into(),
            request_items_text: String::new(),
            money_reward: 25,
            next_quest_id: 0,
            max_level_money_reward: 0,
            flags: 0,
            reward_spell: 0,
            src_item: 0,
            rewards: vec![QuestRewardView {
                item_entry: 6078,
                count: 1,
                display_id: 42,
            }],
            choice_rewards: vec![
                QuestRewardView {
                    item_entry: 1234,
                    count: 1,
                    display_id: 11,
                },
                QuestRewardView {
                    item_entry: 5678,
                    count: 2,
                    display_id: 22,
                },
            ],
            required_items: vec![],
            presentation: QuestPresentationView::default(),
            emotes: QuestEmotes::default(),
            objectives: vec![(6, 10, 0, 0)],
        };
        let c = build_quest_complete(&d, 130, 25);
        assert_eq!(c.experience_reward, 130);
        assert_eq!(c.money_reward, Gold::new(25));
        assert_eq!(c.item_rewards.len(), 1);
        assert_eq!(c.item_rewards[0].item, 6078);
        let o = build_offer_reward(100, &d);
        assert_eq!(o.item_rewards[0].item_display_id, 42);
    }

    #[test]
    fn turn_in_screens_pack_choice_rewards() {
        let d = QuestDetailView {
            choice_rewards: vec![
                QuestRewardView {
                    item_entry: 1234,
                    count: 1,
                    display_id: 11,
                },
                QuestRewardView {
                    item_entry: 5678,
                    count: 3,
                    display_id: 22,
                },
            ],
            rewards: vec![QuestRewardView {
                item_entry: 6078,
                count: 1,
                display_id: 42,
            }],
            ..detail_view()
        };

        let (_, det) = build_quest_details_raw(100, &d);
        let choice_start = 12 + d.title.len() + d.details.len() + d.objectives_text.len() + 3 + 8;
        assert_eq!(&det[choice_start..choice_start + 4], &1234u32.to_le_bytes());
        assert_eq!(
            &det[choice_start + 12..choice_start + 16],
            &5678u32.to_le_bytes()
        );
        assert_eq!(
            &det[choice_start + 24..choice_start + 28],
            &1u32.to_le_bytes()
        );
        assert_eq!(
            &det[choice_start + 28..choice_start + 32],
            &6078u32.to_le_bytes()
        );

        let off = build_offer_reward(100, &d);
        assert_eq!(off.choice_item_rewards.len(), 2);
        assert_eq!(off.choice_item_rewards[0].item, 1234);
        assert_eq!(off.choice_item_rewards[0].item_display_id, 11);
        assert_eq!(off.choice_item_rewards[1].item_display_id, 22);
        assert_eq!(off.item_rewards.len(), 1);

        let comp = build_quest_complete(&d, 0, 0);
        assert_eq!(comp.item_rewards.len(), 1);
    }

    #[test]
    fn offer_reward_writes_flags_before_the_spell_and_lists_emotes() {
        let d = QuestDetailView {
            money_reward: 25,
            flags: 8,
            reward_spell: 1460,
            emotes: QuestEmotes {
                offer_reward: vec![(0, 2), (300, 5)],
                ..QuestEmotes::default()
            },
            ..detail_view()
        };
        let offer = build_offer_reward(100, &d);
        assert_eq!(
            offer.emotes,
            [
                NpcTextUpdateEmote { delay: 0, emote: 2 },
                NpcTextUpdateEmote {
                    delay: 300,
                    emote: 5
                }
            ]
        );
        let mut framed = Vec::new();
        ServerOpcodeMessage::SMSG_QUESTGIVER_OFFER_REWARD(Box::new(offer))
            .write_unencrypted_server(&mut framed)
            .unwrap();
        let tail = &framed[framed.len() - 12..];
        assert_eq!(&tail[0..4], &25u32.to_le_bytes(), "money");
        assert_eq!(&tail[4..8], &8u32.to_le_bytes(), "quest flags");
        assert_eq!(&tail[8..12], &1460u32.to_le_bytes(), "reward spell");
    }

    #[test]
    fn details_and_quest_query_show_the_reward_spell_after_the_money_and_the_source_item() {
        let d = QuestDetailView {
            money_reward: 25,
            max_level_money_reward: 4200,
            reward_spell: 1460,
            src_item: 5_090_052,
            ..detail_view()
        };
        let (_, details) = build_quest_details_raw(100, &d);
        // Guid, quest id, three empty CStrings, auto_finish and two empty reward lists.
        assert_eq!(&details[27..31], &25u32.to_le_bytes(), "money");
        assert_eq!(&details[31..35], &1460u32.to_le_bytes(), "reward spell");
        let (_, query) = build_quest_query_response_raw(&d);
        assert_eq!(&query[44..48], &4200u32.to_le_bytes(), "max level money");
        assert_eq!(&query[48..52], &1460u32.to_le_bytes(), "reward spell");
        assert_eq!(&query[52..56], &5_090_052u32.to_le_bytes(), "source item");
    }

    #[test]
    fn request_items_plays_the_complete_or_incomplete_emote_and_lists_required_items() {
        let d = QuestDetailView {
            emotes: QuestEmotes {
                incomplete: 6,
                complete: 1,
                ..QuestEmotes::default()
            },
            required_items: vec![QuestRewardView {
                item_entry: 900,
                count: 3,
                display_id: 77,
            }],
            ..detail_view()
        };
        let incomplete = build_request_items(100, &d, false, true);
        assert_eq!(incomplete.emote, 6);
        assert_eq!(incomplete.completable, QuestCompletable::NotCompletable);
        let complete = build_request_items(100, &d, true, false);
        assert_eq!(complete.emote, 1);
        assert!(!complete.auto_finish);
        assert_eq!(complete.required_items.len(), 1);
        assert_eq!(complete.required_items[0].item, 900);
        assert_eq!(complete.required_items[0].item_display_id, 77);
    }

    #[test]
    fn quest_complete_carries_the_granted_payout_with_a_signed_cost() {
        let d = detail_view();
        let paid = build_quest_complete(&d, 88, 870);
        assert_eq!(paid.experience_reward, 88);
        assert_eq!(paid.money_reward, Gold::new(870));
        let cost = build_quest_complete(&d, 0, -250);
        assert_eq!(cost.money_reward, Gold::new(0u32.wrapping_sub(250)));
    }

    #[test]
    fn a_quest_cost_is_the_required_money_and_a_reward_requires_none() {
        let cost = QuestDetailView {
            money_reward: -250,
            ..detail_view()
        };
        assert_eq!(
            build_request_items(100, &cost, true, false).required_money,
            Gold::new(250)
        );
        assert_eq!(
            build_offer_reward(100, &cost).money_reward,
            Gold::new(0u32.wrapping_sub(250))
        );
        let reward = QuestDetailView {
            money_reward: 40,
            ..detail_view()
        };
        assert_eq!(
            build_request_items(100, &reward, true, false).required_money,
            Gold::new(0)
        );
    }
}

#[cfg(test)]
mod refusal_message_tests {
    use super::*;
    use wow_world_messages::vanilla::{QuestFailedReason, ServerMessage};

    fn frame(message: impl ServerMessage) -> Vec<u8> {
        let mut bytes = Vec::new();
        message.write_unencrypted_server(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn quest_invalid_is_opcode_018f_with_one_reason_word() {
        let bytes = frame(build_questgiver_quest_invalid(
            QuestFailedReason::QuestFailedLowLevel,
        ));
        assert_eq!(bytes, [0x00, 0x06, 0x8F, 0x01, 0x01, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn quest_failed_is_opcode_0192_with_quest_then_reason() {
        let bytes = frame(build_questgiver_quest_failed(
            0x0102,
            QuestFailedReason::QuestFailedInventoryFull,
        ));
        assert_eq!(
            bytes,
            [0x00, 0x0A, 0x92, 0x01, 0x02, 0x01, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00]
        );
    }

    #[test]
    fn quest_update_complete_is_opcode_0198_with_the_quest_id() {
        let bytes = frame(build_questupdate_complete(0x0102));
        assert_eq!(bytes, [0x00, 0x06, 0x98, 0x01, 0x02, 0x01, 0x00, 0x00]);
    }
}
