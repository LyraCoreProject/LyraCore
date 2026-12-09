use spacetimedb::ReducerContext;

use super::{game_player_skill, learn_riding, skill_line, PlayerSkill};
use crate::{game_item_instance, game_item_template};

// Skill lines 1.12 replaced with Riding: horse, wolf, tiger, ram, raptor, mechanostrider, undead
// horse and kodo.
const OLD_RIDING_LINES: [u32; 8] = [148, 149, 150, 152, 533, 553, 554, 713];
const APPRENTICE_RIDING: u32 = 33388;
const JOURNEYMAN_RIDING: u32 = 33391;
const CLASS_MOUNTS: [u32; 2] = [13819, 5784];
const CLASS_EPIC_MOUNTS: [u32; 2] = [23214, 23161];
const APPRENTICE_RANK: u16 = 75;
const JOURNEYMAN_RANK: u16 = 150;

/// The Riding rank vmangos gives a Character at login, and the spell that goes with it.
fn converted_rank(
    old_line: bool,
    class_mount: bool,
    epic: impl FnOnce() -> bool,
) -> Option<(u16, u32)> {
    if !(old_line || class_mount) {
        return None;
    }
    Some(if epic() {
        (JOURNEYMAN_RANK, JOURNEYMAN_RIDING)
    } else {
        (APPRENTICE_RANK, APPRENTICE_RIDING)
    })
}

/// vmangos `Player::UpdateOldRidingSkillToNew` at login; read docs/schema.md#riding-conversion.
pub(crate) fn convert_old_riding(ctx: &ReducerContext, guid: u64) {
    let held: Vec<PlayerSkill> = ctx
        .db
        .game_player_skill()
        .by_character()
        .filter(&guid)
        .collect();
    if held.iter().any(|row| row.skill_line == skill_line::RIDING) {
        return;
    }
    let old_lines: Vec<u64> = held
        .iter()
        .filter(|row| OLD_RIDING_LINES.contains(&row.skill_line))
        .map(|row| row.id)
        .collect();
    let knows = |spells: &[u32]| {
        spells
            .iter()
            .any(|&spell| crate::spell::knows_spell(ctx, guid, spell))
    };
    for id in &old_lines {
        PlayerSkill::delete(ctx, *id);
    }
    if let Some((rank, spell)) = converted_rank(!old_lines.is_empty(), knows(&CLASS_MOUNTS), || {
        knows(&CLASS_EPIC_MOUNTS) || holds_epic_mount_item(ctx, guid)
    }) {
        learn_riding(ctx, guid, rank);
        crate::spell::learn_spell_with_dependents(ctx, guid, spell);
    }
}

fn holds_epic_mount_item(ctx: &ReducerContext, guid: u64) -> bool {
    let templates = ctx.db.game_item_template();
    ctx.db
        .game_item_instance()
        .by_owner_guid()
        .filter(&guid)
        .any(|item| {
            templates.entry().find(item.entry).is_some_and(|template| {
                template.required_skill == skill_line::RIDING
                    && template.required_skill_rank == u32::from(JOURNEYMAN_RANK)
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_line_or_a_class_mount_converts_to_apprentice_or_journeyman() {
        assert_eq!(converted_rank(true, false, || false), Some((75, 33388)));
        assert_eq!(converted_rank(false, true, || false), Some((75, 33388)));
        assert_eq!(converted_rank(false, true, || true), Some((150, 33391)));
        assert_eq!(converted_rank(true, true, || true), Some((150, 33391)));
    }

    #[test]
    fn an_epic_mount_alone_converts_nothing_and_is_not_searched_for() {
        assert_eq!(
            converted_rank(false, false, || panic!("no conversion, no search")),
            None
        );
    }
}
