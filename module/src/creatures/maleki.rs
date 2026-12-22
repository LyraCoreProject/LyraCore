//! Stratholme, boss_maleki_the_pallid.cpp: Ice Tomb saves threat on CAST_OK.
//! UpdateAI checks the aura before the next cast, even if the missile is still in flight.
use super::TickScope;
use crate::{game_melee_attack, game_world_entity, spell, threat, time, WorldEntity};
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

const MAP: u32 = 329;
const MALEKI: u32 = 10438;
const ICE_TOMB: u32 = 16869;

#[table(
    accessor = game_maleki,
    name = "volatile_game_maleki",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct Maleki {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub remaining_ms: u64,
    pub iced_guid: u64,
    pub saved_threat: i64,
}
crate::outside_table_catalog!(game_maleki);

impl Maleki {
    fn new(creature_guid: u64, instance_id: u64, now: u64) -> Self {
        Self {
            creature_guid,
            instance_id,
            last_ms: now,
            remaining_ms: 12000,
            iced_guid: 0,
            saved_threat: 0,
        }
    }

    fn ready(&mut self, now: u64, has_victim: bool) -> bool {
        let diff = now.saturating_sub(self.last_ms);
        self.last_ms = now;
        if !has_victim {
            return false;
        }
        if self.remaining_ms < diff {
            return true;
        }
        self.remaining_ms -= diff;
        false
    }

    fn freeze(&mut self, victim: u64, amount: i64, repeat_ms: u64) -> threat::ScaleSelectedThreat {
        self.iced_guid = victim;
        self.saved_threat = amount;
        self.remaining_ms = repeat_ms;
        threat::ScaleSelectedThreat {
            creature_guid: self.creature_guid,
            source_guid: victim,
            percent: -100,
        }
    }

    fn thaw(&mut self, live_player: bool, has_aura: bool) -> Option<(u64, i64)> {
        if self.iced_guid == 0 || has_aura {
            return None;
        }
        let saved = (self.iced_guid, self.saved_threat);
        self.iced_guid = 0;
        self.saved_threat = 0;
        live_player.then_some(saved)
    }
}

fn boss(unit: &WorldEntity) -> bool {
    unit.entry == MALEKI && !unit.is_player() && unit.map_id == MAP && unit.instance_id != 0
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if boss(unit) && !unit.dead {
        let rows = ctx.db.game_maleki();
        if rows.creature_guid().find(unit.guid).is_none() {
            rows.insert(Maleki::new(unit.guid, unit.instance_id, time::now_ms(ctx)));
        }
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_maleki().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == MALEKI {
        forget(ctx, unit.guid);
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry == MALEKI {
        forget(ctx, death.creature_guid);
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_maleki();
    let units = ctx.db.game_world_entity();
    let active: Vec<_> = match scope {
        TickScope::Only(instance) => rows.by_instance().filter(*instance).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(1u64..)
            .filter(|row| scope.owns(row.creature_guid, row.instance_id))
            .collect(),
    };
    for mut row in active {
        let guid = row.creature_guid;
        let instance = row.instance_id;
        let local = |id: u64| {
            units
                .guid()
                .find(id)
                .filter(|u| u.map_id == MAP && u.instance_id == instance)
        };
        let Some(unit) = local(guid).filter(|u| boss(u) && !u.dead) else {
            forget(ctx, guid);
            continue;
        };
        let victim = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|attack| local(attack.target_guid))
            .filter(|u| !u.dead);
        let previous_ms = row.last_ms;
        let ready = row.ready(now, victim.is_some());
        let Some(victim) = victim else {
            rows.creature_guid().update(row);
            continue;
        };

        if row.iced_guid != 0 {
            // GetPlayer cannot recover a pet's threat or follow a player off this map.
            let player = local(row.iced_guid).filter(|u| u.is_player());
            let iced = player.is_some() && spell::has_aura(ctx, row.iced_guid, ICE_TOMB);
            if let Some((source, amount)) = row.thaw(player.is_some_and(|u| !u.dead), iced) {
                // addThreatDirectly adds to intervening gains without applying modifiers twice.
                threat::credit_threat(ctx, guid, source, amount);
            }
        }
        if ready {
            let cast = spell::CreatureSpellStart {
                caster_guid: guid,
                caster_level: unit.level as u8,
                spell_id: ICE_TOMB,
                mode: spell::CreatureSpellStartMode::Direct,
                target: spell::CreatureSpellTarget::Unit(victim.guid),
                interrupt_previous: false,
                admission: spell::CreatureSpellCasterAdmission::Living,
            };
            let accepted = spell::start_creature_spell(ctx, cast).is_ok();
            // A spell callback can end the engagement during the cast.
            if !rows
                .creature_guid()
                .find(guid)
                .is_some_and(|r| r.instance_id == instance && r.last_ms == previous_ms)
            {
                continue;
            }
            if accepted {
                let amount = threat::threat_of(ctx, guid, victim.guid);
                let operation = row.freeze(victim.guid, amount, ctx.rng().gen_range(20000..=25000));
                threat::scale_selected_threat(ctx, operation);
            }
        }
        rows.creature_guid().update(row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ice_tomb_pauses_without_a_victim_and_retries_refused_casts() {
        let mut row = Maleki::new(1, 2, 100);
        assert!(!row.ready(1100, false));
        assert!(!row.ready(13100, true));
        assert!(row.ready(13200, true));
        assert!(row.ready(13300, true));
        row.freeze(3, 15, 25000);
        assert!(!row.ready(38300, true));
        assert!(row.ready(38400, true));
    }

    #[test]
    fn only_the_iced_victim_loses_threat_and_the_original_amount_returns_once() {
        let mut row = Maleki::new(1, 2, 0);
        assert_eq!(
            row.freeze(3, 450, 20000),
            threat::ScaleSelectedThreat {
                creature_guid: 1,
                source_guid: 3,
                percent: -100,
            }
        );
        assert_eq!(row.thaw(true, true), None);
        assert_eq!(row.thaw(true, false), Some((3, 450)));
        assert_eq!(row.thaw(true, false), None);
    }

    #[test]
    fn missing_player_or_pet_drops_the_saved_amount() {
        let mut row = Maleki::new(1, 2, 0);
        row.freeze(3, 450, 20000);
        assert_eq!(row.thaw(false, false), None);
        assert_eq!(row.thaw(true, false), None);
        assert_eq!(row.saved_threat, 0);
    }
}
