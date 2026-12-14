//! Bonus honor, reputation and Marks of Honor, as vmangos `BattleGround::RewardHonorToTeam`,
//! `RewardReputationToTeam` and `RewardMark`; a kill earns honor in `crate::honor`.

use lyracore_shared::battleground::{self as shared, Side};
use lyracore_shared::mail::{self, MailSender};
use spacetimedb::ReducerContext;

use super::tables::Battleground;
use crate::items::ItemSnapshot;
use crate::mail::{game_mail, Letter};
use crate::{game_item_template, game_spell_effect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reward {
    MatchWon,
    HolidayCompleted,
    HolidayWon,
    /// The Character's side captured a flag.
    FlagCaptured,
    /// The Character's side gathered another round of resources toward bonus honor.
    ResourcesGathered,
}

/// vmangos `BattleGroundMgr::IsBgWeekend` uses Call to Arms holiday IDs.
pub(super) fn holiday(ctx: &ReducerContext, kind: u8) -> bool {
    let id = match kind {
        shared::ALTERAC_VALLEY => 283,
        shared::WARSONG_GULCH => 284,
        shared::ARATHI_BASIN => 285,
        _ => return false,
    };
    crate::game_events::holiday_running(ctx, id)
}

/// vmangos `UpdatePlayerScore(SCORE_BONUS_HONOR)`: the scoreboard counts only honor that was added.
pub(crate) fn grant(
    ctx: &ReducerContext,
    battleground: &Battleground,
    character_guid: u64,
    reward: Reward,
) {
    let honor = super::rules::of(battleground.kind)
        .map_or(0, |rules| rules.bonus_honor(reward, battleground.bracket));
    if crate::honor::award_bonus(ctx, character_guid, honor) {
        super::battle::score(ctx, character_guid, |row| row.bonus_honor += honor);
    }
}

/// vmangos `RewardReputationToTeam`, which gains as a spell's reputation would.
pub(crate) fn reputation(ctx: &ReducerContext, character_guid: u64, faction_id: u32, amount: i32) {
    let source = crate::reputation::ReputationSource::Spell;
    crate::reputation::gain_reputation(ctx, character_guid, source, &[(faction_id, amount)]);
}

/// The item and count of `spell_id`'s `SPELL_EFFECT_CREATE_ITEM`, which the Module stores itself
/// so that the Marks that do not fit are mailed, as vmangos `DoCreateItem` does.
fn marks_of(ctx: &ReducerContext, spell_id: u32) -> Option<(u32, u32)> {
    ctx.db
        .game_spell_effect()
        .by_spell()
        .filter(spell_id)
        .find(|effect| effect.kind == crate::spell::E_CREATE_ITEM && effect.p0 > 0)
        .map(|effect| (effect.p0 as u32, effect.base_points.max(1) as u32))
}

/// vmangos `RewardMark`: the template's win or lose spell, and a letter from the battlemaster
/// with the Marks the bags could not hold.
pub(crate) fn mark(
    ctx: &ReducerContext,
    battleground: &Battleground,
    character_guid: u64,
    won: bool,
) {
    let Some((side, template)) = super::player(ctx, character_guid)
        .and_then(|player| Side::from_index(player.side))
        .zip(super::template(ctx, battleground.kind))
    else {
        return;
    };
    let spell_id = match (side, won) {
        (Side::Alliance, true) => template.alliance_win_spell,
        (Side::Alliance, false) => template.alliance_lose_spell,
        (Side::Horde, true) => template.horde_win_spell,
        (Side::Horde, false) => template.horde_lose_spell,
    };
    let Some((item, count)) = (spell_id != 0).then(|| marks_of(ctx, spell_id)).flatten() else {
        return;
    };
    // vmangos `DoCreateItem` stores as many as fit in one grant and mails the rest.
    let stored = (1..=count)
        .rev()
        .find(|&fits| crate::items::grant_item(ctx, character_guid, item, fits).is_ok())
        .unwrap_or(0);
    if stored < count {
        mail_marks(ctx, battleground.kind, character_guid, item, count - stored);
    }
}

/// vmangos `SendRewardMarkByMail`.
fn mail_marks(ctx: &ReducerContext, kind: u8, character_guid: u64, item: u32, count: u32) {
    let (Some(battlemaster), Some(template)) = (
        shared::battlemaster_of(kind),
        ctx.db.game_item_template().entry().find(item),
    ) else {
        return;
    };
    let letter = Letter {
        recipient_guid: character_guid,
        sender: MailSender::Creature(battlemaster),
        subject: template.name,
        body: shared::mark_letter_body(kind),
        money: 0,
        cod: 0,
        item: ItemSnapshot {
            entry: item,
            stack_count: count,
            durability: template.max_durability,
            enchant_id: 0,
            soulbound: false,
            random_property_id: 0,
            item_text_id: 0,
            dynflags: None,
        },
        mail_template_id: 0,
        check_flags: mail::CHECK_MASK_COPIED | mail::CHECK_MASK_HAS_BODY,
        deliver_micros: 0,
    }
    .delayed(super::now_micros(ctx), shared::MARK_LETTER_DELAY_SECS);
    let id = crate::mail::insert_letter(ctx, letter);
    if let Some(mail) = ctx.db.game_mail().id().find(id) {
        // MailDraft::SendMailTo counts the one-day lifetime from delivery.
        let expires = spacetimedb::Timestamp::from_micros_since_unix_epoch(
            mail.deliver_micros.saturating_add(86_400_000_000),
        );
        crate::mail_timer::set_deadline(ctx, &mail, expires);
    }
}
