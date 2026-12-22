//! Zul'Gurub trash, boss_jeklik.cpp::npc_guru_bat_riderAI.
use super::TickScope;
use crate::{chat, game_melee_attack, game_world_entity, spell, time, WorldEntity};
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

const ENTRY: u32 = 14750;
const MAP: u32 = 309;
const SHOUT: u32 = 23511;
const EXPLOSION: u32 = 24024;
const BATTLE_COMMAND: u32 = 5115;
const INFECTED_BITE: u32 = 16128;
const THRASH: u32 = 3391;

#[table(
    accessor = game_bat_rider,
    name = "volatile_game_bat_rider",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct BatRider {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub exploding: bool,
    pub command_ms: u64,
    pub bite_ms: u64,
    pub thrash_ms: u64,
}
crate::outside_table_catalog!(game_bat_rider);

impl BatRider {
    fn new(creature_guid: u64, instance_id: u64, last_ms: u64) -> Self {
        Self {
            creature_guid,
            instance_id,
            last_ms,
            exploding: false,
            command_ms: 8000,
            bite_ms: 6500,
            thrash_ms: 6000,
        }
    }

    fn fight(
        &mut self,
        diff: u64,
        health: u32,
        max_health: u32,
        victim: u64,
        mut cast: impl FnMut(u32, u64) -> bool,
    ) {
        if !self.exploding && u64::from(health) * 5 < u64::from(max_health) * 2 {
            self.exploding = true;
            cast(EXPLOSION, self.creature_guid);
        }
        for (timer, spell, target, repeat) in [
            (
                &mut self.command_ms,
                BATTLE_COMMAND,
                self.creature_guid,
                25000,
            ),
            (&mut self.bite_ms, INFECTED_BITE, victim, 15000),
            (&mut self.thrash_ms, THRASH, victim, 6000),
        ] {
            if *timer >= diff {
                *timer -= diff;
            } else if cast(spell, target) {
                *timer = repeat;
            }
        }
    }
}

pub(super) fn rider(unit: &WorldEntity) -> bool {
    unit.entry == ENTRY && unit.map_id == MAP && unit.instance_id != 0 && !unit.is_player()
}

fn cast(ctx: &ReducerContext, guid: u64, level: u8, spell_id: u32, target: u64) -> bool {
    spell::start_creature_spell(
        ctx,
        spell::CreatureSpellStart {
            caster_guid: guid,
            caster_level: level,
            spell_id,
            mode: spell::CreatureSpellStartMode::Direct,
            target: spell::CreatureSpellTarget::Unit(target),
            interrupt_previous: false,
            admission: spell::CreatureSpellCasterAdmission::Living,
        },
    )
    .is_ok()
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if !rider(unit) || unit.dead {
        return;
    }
    let rows = ctx.db.game_bat_rider();
    if rows.creature_guid().find(unit.guid).is_none() {
        rows.insert(BatRider::new(
            unit.guid,
            unit.instance_id,
            time::now_ms(ctx),
        ));
        cast(ctx, unit.guid, unit.level as u8, SHOUT, unit.guid);
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_bat_rider().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if rider(unit) {
        forget(ctx, unit.guid);
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry == ENTRY {
        forget(ctx, death.creature_guid);
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_bat_rider();
    let units = ctx.db.game_world_entity();
    let active: Vec<_> = match scope {
        TickScope::Only(instance) => rows.by_instance().filter(*instance).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(1u64..)
            .filter(|r| scope.owns(r.creature_guid, r.instance_id))
            .collect(),
    };
    for mut row in active {
        let guid = row.creature_guid;
        let Some(unit) = units
            .guid()
            .find(guid)
            .filter(|u| rider(u) && !u.dead && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        let previous = row.last_ms;
        row.last_ms = now;
        if let Some(victim) = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|a| units.guid().find(a.target_guid))
            .filter(|u| !u.dead && u.map_id == MAP && u.instance_id == row.instance_id)
        {
            let level = unit.level as u8;
            let (health, max_health) = (unit.health, unit.max_health);
            let mut speaker = Some(unit);
            row.fight(
                now.saturating_sub(previous),
                health,
                max_health,
                victim.guid,
                |id, target| {
                    if id == EXPLOSION {
                        // The template's mechanic_immune_mask (1019952979) already includes fear (bit 4).
                        let text = if ctx.rng().gen_range(0..=1) == 1 {
                            "Gurubashi Bat Rider becomes fully engulfed in flames."
                        } else {
                            "Gurubashi Bat Rider gets a crazed look in his eye."
                        };
                        if let Some(sender) = speaker.take() {
                            let _ = chat::apply_send_chat_to(
                                ctx,
                                sender,
                                0,
                                chat::CHAT_TEXT_EMOTE,
                                0,
                                text.into(),
                            );
                        }
                    }
                    cast(ctx, guid, level, id, target)
                },
            );
        }
        // A cast callback can end combat or remove the rider.
        if rows
            .creature_guid()
            .find(guid)
            .is_some_and(|r| r.last_ms == previous)
        {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explosion_is_strict_once_and_precedes_the_rotation_even_when_refused() {
        let mut row = BatRider::new(1, 2, 0);
        row.fight(6000, 40, 100, 3, |_, _| panic!("at threshold"));
        let mut attempts = Vec::new();
        row.fight(2001, 40, 101, 3, |spell, target| {
            attempts.push((spell, target));
            false
        });
        assert_eq!(
            attempts,
            [
                (EXPLOSION, 1),
                (BATTLE_COMMAND, 1),
                (INFECTED_BITE, 3),
                (THRASH, 3)
            ]
        );
        row.fight(1, 10, 100, 4, |spell, target| {
            assert_eq!((spell, target), (THRASH, 4));
            true
        });
        assert_eq!(
            (row.command_ms, row.bite_ms, row.thrash_ms),
            (1999, 499, 6000)
        );
    }

    #[test]
    fn successful_casts_restart_only_their_own_timers() {
        let mut row = BatRider::new(1, 2, 0);
        row.fight(6500, 100, 100, 3, |spell, _| {
            assert_eq!(spell, THRASH);
            true
        });
        row.fight(1500, 100, 100, 3, |spell, _| {
            assert_eq!(spell, INFECTED_BITE);
            true
        });
        row.fight(1, 100, 100, 3, |spell, _| {
            assert_eq!(spell, BATTLE_COMMAND);
            true
        });
        assert_eq!(
            (row.command_ms, row.bite_ms, row.thrash_ms),
            (25000, 14999, 4499)
        );
    }
}
