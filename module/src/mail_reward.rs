use lyracore_shared::mail::{QuestGiver, RewardHeader};
use spacetimedb::{log, table, ReducerContext};

use crate::game_item_template;
use crate::items::ItemSnapshot;
use crate::loot::{roll_loot_rows, LootConditions, LootDrop};

#[table(accessor = game_mail_template)]
pub struct MailTemplate {
    #[primary_key]
    pub id: u32,
    pub body: String,
}

#[table(accessor = game_mail_loot)]
pub struct MailLoot {
    #[primary_key]
    pub id: u64,
    #[index(btree)]
    pub mail_template_id: u32,
    pub item_entry: u32,
    pub chance_bp: u32,
    pub count: u32,
    pub group_id: u32,
    pub quest_only: bool,
    pub min_count: u32,
    pub condition_id: u32,
    pub equal_chance: bool,
}

#[table(accessor = game_quest_reward_mail)]
pub struct QuestRewardMail {
    #[primary_key]
    pub quest_entry: u32,
    pub mail_template_id: u32,
    pub delay_secs: u32,
    pub sender_creature_entry: u32,
    pub money: u32,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct RewardLetter {
    pub header: RewardHeader,
    pub body: String,
    pub money: u32,
    pub item: ItemSnapshot,
    pub delay_secs: u32,
}

pub(crate) fn plan_reward_letter(
    reward: &QuestRewardMail,
    quest_ender: Option<QuestGiver>,
    body: Option<String>,
    loot: Option<&LootDrop>,
    max_durability: Option<u32>,
) -> Result<RewardLetter, String> {
    let giver = match reward.sender_creature_entry {
        0 => quest_ender.ok_or("the quest ender is neither a creature nor a gameobject")?,
        entry => QuestGiver::Creature(entry),
    };
    let (body, item) = template_contents(reward.mail_template_id, body, loot, max_durability)?;
    Ok(RewardLetter {
        header: RewardHeader {
            giver,
            mail_template_id: reward.mail_template_id,
        },
        body,
        money: reward.money,
        item,
        delay_secs: reward.delay_secs,
    })
}

/// A mail template's body and its one item, or what is missing for them.
fn template_contents(
    mail_template_id: u32,
    body: Option<String>,
    loot: Option<&LootDrop>,
    max_durability: Option<u32>,
) -> Result<(String, ItemSnapshot), String> {
    let body = body.ok_or_else(|| format!("no mail template {mail_template_id}"))?;
    let item = match loot {
        None => ItemSnapshot::default(),
        Some(loot) => ItemSnapshot {
            entry: loot.item_entry,
            stack_count: loot.count,
            durability: max_durability
                .ok_or_else(|| format!("no item template {}", loot.item_entry))?,
            ..ItemSnapshot::default()
        },
    };
    Ok((body, item))
}

/// The body and item a letter of `mail_template_id` carries, from `game_mail_template`,
/// `game_mail_loot` and the item's template.
pub(crate) fn template_letter(
    ctx: &ReducerContext,
    mail_template_id: u32,
    character_guid: u64,
) -> Result<(String, ItemSnapshot), String> {
    let (body, loot, max_durability) = template_rows(ctx, mail_template_id, character_guid);
    template_contents(mail_template_id, body, loot.as_ref(), max_durability)
}

fn template_rows(
    ctx: &ReducerContext,
    mail_template_id: u32,
    character_guid: u64,
) -> (Option<String>, Option<LootDrop>, Option<u32>) {
    let body = ctx
        .db
        .game_mail_template()
        .id()
        .find(mail_template_id)
        .map(|t| t.body);
    let mut rows: Vec<_> = ctx
        .db
        .game_mail_loot()
        .mail_template_id()
        .filter(mail_template_id)
        .collect();
    rows.sort_unstable_by_key(|r| r.id);
    // MailDraft::prepareItems fills loot for the recipient, then takes the first visible slot.
    let mut conditions = LootConditions::new(ctx, None, &[character_guid]);
    let drops = roll_loot_rows(
        ctx,
        character_guid,
        rows.into_iter().map(Into::into),
        &mut conditions,
    );
    let loot = conditions.kept(drops).into_iter().next();
    let max_durability = loot.as_ref().and_then(|loot| {
        ctx.db
            .game_item_template()
            .entry()
            .find(loot.item_entry)
            .map(|t| t.max_durability)
    });
    (body, loot, max_durability)
}

pub(crate) fn file_reward_letter(
    ctx: &ReducerContext,
    character_guid: u64,
    giver_guid: u64,
    quest_entry: u32,
) -> Result<(), crate::Refusal> {
    let Some(reward) = ctx
        .db
        .game_quest_reward_mail()
        .quest_entry()
        .find(quest_entry)
    else {
        return Ok(());
    };
    let (body, loot, max_durability) = template_rows(ctx, reward.mail_template_id, character_guid);
    let quest_ender = crate::quest::quest_ender(ctx, giver_guid);
    let letter = match plan_reward_letter(&reward, quest_ender, body, loot.as_ref(), max_durability)
    {
        Ok(letter) => letter,
        Err(missing) => {
            log::error!(
                "quest {quest_entry}: no Reward Letter for {character_guid} ({missing}); the \
                 turn-in stands"
            );
            return Ok(());
        }
    };
    crate::mail::insert_letter(
        ctx,
        crate::mail::Letter::reward(
            letter.header,
            character_guid,
            letter.body,
            letter.money,
            letter.item,
        )
        .delayed(
            crate::time::now(ctx).to_micros_since_unix_epoch(),
            letter.delay_secs,
        ),
    );
    Ok(())
}

#[cfg(feature = "debug_reducers")]
mod fixture {
    use spacetimedb::{ReducerContext, Table};

    use super::{game_mail_loot, game_mail_template, game_quest_reward_mail};
    use super::{MailLoot, MailTemplate, QuestRewardMail};
    use crate::game_world_entity;
    use crate::quest::{
        game_character_quest, game_creature_quest, game_quest_template, quest_role, CharacterQuest,
        CreatureQuest, QuestTemplate,
    };

    const CHARACTER: u64 = 1;
    const GIVER_ENTRY: u32 = 620;
    const GIVER_SOURCE: u64 = lyracore_shared::guid::creature(GIVER_ENTRY, 1);
    const GIVER: u64 = lyracore_shared::guid::creature(GIVER_ENTRY, 0x00FF_FF01);
    const CARD_QUEST: u32 = lyracore_package_delta::fixture_ids::REWARD_LETTER_CARD_QUEST;
    const CARD_TEMPLATE: u32 = 509_091;
    const CARD_ITEM: u32 = lyracore_package_delta::fixture_ids::FIXTURE_BLADE;
    const ELDER_QUEST: u32 = lyracore_package_delta::fixture_ids::REWARD_LETTER_ELDER_QUEST;
    const ELDER_TEMPLATE: u32 = 509_092;
    const PLAIN_QUEST: u32 = lyracore_package_delta::fixture_ids::REWARD_LETTER_PLAIN_QUEST;

    #[spacetimedb::reducer]
    pub fn debug_stage_reward_letter_fixture(ctx: &ReducerContext) -> Result<(), String> {
        crate::helpers::require_operator(ctx)?;
        let entities = ctx.db.game_world_entity();
        let character = entities
            .guid()
            .find(CHARACTER)
            .ok_or_else(|| "reward letter fixture Character is not live".to_string())?;
        let mut giver = entities
            .guid()
            .find(GIVER_SOURCE)
            .ok_or_else(|| "reward letter fixture giver source is not live".to_string())?;
        crate::WorldEntity::delete(ctx, GIVER);
        giver.guid = GIVER;
        giver.npc_flags |= lyracore_shared::constants::npc_flags::QUESTGIVER;
        giver.map_id = character.map_id;
        giver.instance_id = character.instance_id;
        let at = crate::world::position(ctx, &character);
        giver
            .place(at.x + 1.0, at.y, at.z, crate::world::MoveClock::Unchanged)
            .unexplored();
        giver.insert(ctx);

        let templates = ctx.db.game_mail_template();
        let loot = ctx.db.game_mail_loot();
        let rewards = ctx.db.game_quest_reward_mail();
        for (template, body) in [
            (CARD_TEMPLATE, "Your membership card, $n."),
            (ELDER_TEMPLATE, "The elders thank you, $n."),
        ] {
            templates.id().delete(template);
            templates.insert(MailTemplate {
                id: template,
                body: body.to_string(),
            });
        }
        loot.mail_template_id().delete(CARD_TEMPLATE);
        loot.insert(MailLoot {
            id: u64::from(CARD_TEMPLATE),
            chance_bp: 10000,
            group_id: 0,
            quest_only: false,
            min_count: 1,
            condition_id: 0,
            equal_chance: false,
            mail_template_id: CARD_TEMPLATE,
            item_entry: CARD_ITEM,
            count: 1,
        });
        for row in [
            QuestRewardMail {
                quest_entry: CARD_QUEST,
                mail_template_id: CARD_TEMPLATE,
                delay_secs: 86_400,
                sender_creature_entry: 0,
                money: 0,
            },
            QuestRewardMail {
                quest_entry: ELDER_QUEST,
                mail_template_id: ELDER_TEMPLATE,
                delay_secs: 129_600,
                sender_creature_entry: 11_811,
                money: 1_000_000,
            },
        ] {
            rewards.quest_entry().delete(row.quest_entry);
            rewards.insert(row);
        }

        for (relation, quest) in [
            (5_090_911_u64, CARD_QUEST),
            (5_090_921, ELDER_QUEST),
            (5_090_931, PLAIN_QUEST),
        ] {
            ctx.db.game_quest_template().entry().delete(quest);
            ctx.db.game_quest_template().insert(QuestTemplate {
                entry: quest,
                min_level: 0,
                quest_level: 1,
                title: format!("Reward letter fixture {quest}"),
                reward_money: 0,
                reward_xp: 10,
                prev_quest_id: 0,
                required_races: 0,
                required_classes: 0,
                zone_or_sort: 12,
                rew_rep_faction_1: 0,
                rew_rep_value_1: 0,
                rew_rep_faction_2: 0,
                rew_rep_value_2: 0,
                src_item: 0,
                src_item_count: 0,
                repeatable: false,
                next_quest_id: 0,
                limit_time: 0,
                reward_money_max_level: 0,
                quest_type: 0,
                required_skill: 0,
                required_skill_value: 0,
                required_min_rep_faction: 0,
                required_min_rep_value: 0,
                required_max_rep_faction: 0,
                required_max_rep_value: 0,
                required_money: 0,
                rew_rep_faction_3: 0,
                rew_rep_value_3: 0,
                rew_rep_faction_4: 0,
                rew_rep_value_4: 0,
                rew_rep_faction_5: 0,
                rew_rep_value_5: 0,
                reward_spell: 0,
                reward_spell_cast: 0,
                condition_id: 0,
            });
            let relations = ctx.db.game_creature_quest();
            relations.id().delete(relation);
            relations.insert(CreatureQuest {
                id: relation,
                creature_entry: GIVER_ENTRY,
                quest_entry: quest,
                role: quest_role::END,
            });
            let log = ctx.db.game_character_quest();
            for row in log
                .by_character()
                .filter(&CHARACTER)
                .filter(|row| row.quest_entry == quest)
                .collect::<Vec<_>>()
            {
                crate::quest::CharacterQuest::delete(ctx, row.id);
            }
            crate::quest::CharacterQuest::insert(
                ctx,
                CharacterQuest {
                    id: 0,
                    character_guid: CHARACTER,
                    owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
                    quest_entry: quest,
                    counts: Vec::new(),
                    rewarded: false,
                    deadline_micros: 0,
                    failed: false,
                },
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reward(mail_template_id: u32, sender_creature_entry: u32, money: u32) -> QuestRewardMail {
        QuestRewardMail {
            quest_entry: 3645,
            mail_template_id,
            delay_secs: 86_400,
            sender_creature_entry,
            money,
        }
    }

    fn card_loot() -> LootDrop {
        LootDrop {
            condition_id: 0,
            quest_only: false,
            item_entry: 11_423,
            count: 1,
        }
    }

    const CARD_ENDER: Option<QuestGiver> = Some(QuestGiver::Creature(7_802));

    #[test]
    fn the_quest_ender_sends_the_template_text_and_its_one_item() {
        let letter = plan_reward_letter(
            &reward(99, 0, 0),
            CARD_ENDER,
            Some("Your card, $n.".into()),
            Some(&card_loot()),
            Some(0),
        )
        .expect("every row is present");
        assert_eq!(
            letter,
            RewardLetter {
                header: RewardHeader {
                    giver: QuestGiver::Creature(7_802),
                    mail_template_id: 99,
                },
                body: "Your card, $n.".into(),
                money: 0,
                item: ItemSnapshot {
                    entry: 11_423,
                    stack_count: 1,
                    ..ItemSnapshot::default()
                },
                delay_secs: 86_400,
            }
        );
    }

    #[test]
    fn a_script_sender_replaces_the_quest_ender_and_brings_its_copper() {
        let letter = plan_reward_letter(
            &reward(123, 11_811, 1_000_000),
            Some(QuestGiver::Creature(15_192)),
            Some("From the front.".into()),
            None,
            None,
        )
        .expect("every row is present");
        assert_eq!(letter.header.giver, QuestGiver::Creature(11_811));
        assert_eq!(letter.money, 1_000_000);
        assert!(letter.item.is_empty());
    }

    #[test]
    fn a_gameobject_quest_ender_sends_as_a_gameobject() {
        let letter = plan_reward_letter(
            &reward(99, 0, 0),
            Some(QuestGiver::Gameobject(176_582)),
            Some("A note.".into()),
            None,
            None,
        )
        .expect("every row is present");
        assert_eq!(letter.header.giver, QuestGiver::Gameobject(176_582));
    }

    #[test]
    fn a_letter_whose_mail_template_is_missing_is_not_filed() {
        assert_eq!(
            plan_reward_letter(&reward(99, 0, 0), CARD_ENDER, None, None, None),
            Err("no mail template 99".to_string())
        );
    }

    #[test]
    fn a_letter_whose_item_template_is_missing_is_not_filed() {
        assert_eq!(
            plan_reward_letter(
                &reward(99, 0, 0),
                CARD_ENDER,
                Some("Your card.".into()),
                Some(&card_loot()),
                None
            ),
            Err("no item template 11423".to_string())
        );
    }

    #[test]
    fn a_letter_with_no_quest_ender_and_no_script_sender_is_not_filed() {
        assert!(plan_reward_letter(
            &reward(99, 0, 0),
            None,
            Some("Your card.".into()),
            None,
            None
        )
        .is_err());
    }
}
