//! Blackwing Lair, boss_broodlord_lashlayer.cpp and boss_{firemaw,ebonroc,flamegor}.cpp.
//! UpdateAI spends the timer on CAST_OK. SpellHitTarget halves each landed target's threat.
use super::TickScope;
use crate::{game_melee_attack, game_world_entity, spell, threat, time, WorldEntity};
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

const MAP: u32 = 469;
const KNOCK_AWAY: u32 = 18670;
const WING_BUFFET: u32 = 23339;

#[table(
    accessor = game_wing_buffet,
    name = "volatile_game_wing_buffet",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct WingBuffet {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
}
crate::outside_table_catalog!(game_wing_buffet);

fn ability(entry: u32) -> Option<u32> {
    match entry {
        12017 => Some(KNOCK_AWAY),
        11983 | 14601 | 11981 => Some(WING_BUFFET),
        _ => None,
    }
}

fn delay(spell: u32, first: bool, roll: impl FnOnce(std::ops::RangeInclusive<u64>) -> u64) -> u64 {
    if spell == KNOCK_AWAY {
        roll(if first { 20000..=25000 } else { 12000..=25000 })
    } else {
        30000
    }
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    let Some(id) = ability(unit.entry) else {
        return;
    };
    if unit.map_id != MAP || unit.instance_id == 0 || unit.dead {
        return;
    }
    let rows = ctx.db.game_wing_buffet();
    if rows.creature_guid().find(unit.guid).is_none() {
        rows.insert(WingBuffet {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            due_ms: time::now_ms(ctx) + delay(id, true, |range| ctx.rng().gen_range(range)),
        });
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_wing_buffet().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if ability(unit.entry).is_some() {
        forget(ctx, unit.guid);
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if ability(death.entry).is_some() {
        forget(ctx, death.creature_guid);
    }
}

fn reduces_threat(entry: u32, id: u32, player: bool) -> bool {
    ability(entry) == Some(id) && (id == KNOCK_AWAY || player)
}

pub(super) fn hit(ctx: &ReducerContext, caster: u64, target: &WorldEntity, id: u32) {
    if !matches!(id, KNOCK_AWAY | WING_BUFFET) || target.map_id != MAP || target.instance_id == 0 {
        return;
    }
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .is_some_and(|boss| {
            boss.map_id == MAP
                && boss.instance_id == target.instance_id
                && reduces_threat(boss.entry, id, target.is_player())
        })
    {
        // Scaling only touches an existing reference and leaves zero threat at zero.
        threat::scale_selected_threat(
            ctx,
            threat::ScaleSelectedThreat {
                creature_guid: caster,
                source_guid: target.guid,
                percent: -50,
            },
        );
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_wing_buffet();
    let units = ctx.db.game_world_entity();
    let due: Vec<_> = rows
        .by_due()
        .filter(..now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let living = |id: u64| {
            units
                .guid()
                .find(id)
                .filter(|u| !u.dead && u.map_id == MAP && u.instance_id == row.instance_id)
        };
        let Some((boss, spell_id)) = living(guid).and_then(|u| ability(u.entry).map(|id| (u, id)))
        else {
            forget(ctx, guid);
            continue;
        };
        let Some(victim) = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|attack| living(attack.target_guid))
        else {
            continue;
        };
        let cast = spell::CreatureSpellStart {
            caster_guid: guid,
            caster_level: boss.level as u8,
            spell_id,
            mode: spell::CreatureSpellStartMode::Direct,
            target: spell::CreatureSpellTarget::Unit(victim.guid),
            interrupt_previous: false,
            admission: spell::CreatureSpellCasterAdmission::Living,
        };
        // A refused cast stays due. An instant hit can end the engagement inside the cast.
        if spell::start_creature_spell(ctx, cast).is_ok()
            && rows.creature_guid().find(guid).is_some_and(|current| {
                current.due_ms == row.due_ms && current.instance_id == row.instance_id
            })
        {
            row.due_ms = now + delay(spell_id, false, |range| ctx.rng().gen_range(range));
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broodlord_can_knock_away_a_pet_and_uses_a_shorter_repeat_minimum() {
        assert!(reduces_threat(12017, KNOCK_AWAY, false));
        assert!(reduces_threat(12017, KNOCK_AWAY, true));
        assert!(!reduces_threat(12017, WING_BUFFET, true));
        assert!(!reduces_threat(12017, 25778, true));
        for (first, min) in [(true, 20000), (false, 12000)] {
            assert_eq!(delay(KNOCK_AWAY, first, |range| *range.start()), min);
            assert_eq!(delay(KNOCK_AWAY, first, |range| *range.end()), 25000);
        }
    }

    #[test]
    fn only_the_three_drakes_reduce_player_threat_with_wing_buffet() {
        for entry in [11983, 14601, 11981] {
            assert!(reduces_threat(entry, WING_BUFFET, true));
            assert!(!reduces_threat(entry, WING_BUFFET, false));
            assert!(!reduces_threat(entry, KNOCK_AWAY, true));
        }
        assert!(!reduces_threat(13020, WING_BUFFET, true));
        for first in [true, false] {
            assert_eq!(delay(WING_BUFFET, first, |_| unreachable!()), 30000);
        }
    }
}
