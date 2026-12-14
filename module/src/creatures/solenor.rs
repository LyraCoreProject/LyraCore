//! silithus.cpp npc_solenorAI after Nelson's reveal.
use super::{
    cleaner, despawn_creature_entity, eventai::mobility::SummonDespawn, hunter_pet::CLASS_HUNTER,
    place_temporary_summon, SummonLocation, TickScope,
};
use crate::{
    combat,
    encounter::dungeons::dialogue,
    game_creature_spawn, game_threat, game_world_entity,
    spell::{self, CastRequest, CreatureSpellCasterAdmission},
    threat, time, world, WorldEntity,
};
use spacetimedb::{table, ReducerContext, Table, TimeDuration};

pub(super) const ENTRY: u32 = 14530;
const FLAME: u32 = 23272;
const LIFETIME: u64 = 1200000;

#[table(accessor = game_solenor)]
pub struct Solenor {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub expires_ms: u64,
    pub flame_ms: u64,
    pub doom_ms: u64,
    pub fright_ms: u64,
    pub hunter_guid: u64,
}
crate::outside_table_catalog!(game_solenor);

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_solenor().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, guid: u64) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let rows = ctx.db.game_solenor();
    let now = time::now_ms(ctx);
    let (expires_ms, flame_ms) = if let Some(old) = rows.creature_guid().find(guid) {
        let _ = super::eventai::mobility::remove_guardians(ctx, guid, 14761);
        forget(ctx, guid);
        (old.expires_ms, old.flame_ms)
    } else {
        let _ = spell::cast_triggered(ctx, guid, FLAME, unit.level as u8, guid);
        (now + LIFETIME, now + 150)
    };
    rows.insert(Solenor {
        creature_guid: guid,
        instance_id: unit.instance_id,
        last_ms: now,
        expires_ms,
        flame_ms,
        doom_ms: 3000 + ctx.random::<u64>() % 3001,
        fright_ms: 10000 + ctx.random::<u64>() % 5001,
        hunter_guid: 0,
    });
}

pub(super) fn clip(ctx: &ReducerContext, unit: &WorldEntity) {
    if spell::cast_triggered(ctx, unit.guid, 23279, unit.level as u8, unit.guid).is_ok() {
        dialogue::say_by_guid(ctx, unit.guid, 9785);
    }
}

fn allowed(hunter: u64, target: u64, class: u8, threats: usize) -> bool {
    class == CLASS_HUNTER && (hunter == 0 || hunter == target) && threats <= 1
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity, target: u64) {
    let rows = ctx.db.game_solenor();
    let Some(mut row) = rows.creature_guid().find(unit.guid) else {
        return;
    };
    let Some(who) = ctx.db.game_world_entity().guid().find(target) else {
        return;
    };
    if allowed(
        row.hunter_guid,
        target,
        who.class(),
        ctx.db.game_threat().by_creature().filter(unit.guid).count(),
    ) {
        row.hunter_guid = target;
        rows.creature_guid().update(row);
    } else {
        dismiss(ctx, unit, true);
    }
}

fn dismiss(ctx: &ReducerContext, unit: &WorldEntity, triggered: bool) {
    let _ = super::eventai::mobility::remove_guardians(ctx, unit.guid, 14761);
    if triggered {
        let at = world::position(ctx, unit);
        let location = SummonLocation {
            x: at.x,
            y: at.y,
            z: at.z,
            orientation: 0.,
            lifetime_ms: LIFETIME as u32,
            despawn: SummonDespawn::TimedOrDead,
        };
        if let Ok(cleaner) = place_temporary_summon(ctx, unit, cleaner::ENTRY, location) {
            for reference in ctx.db.game_threat().by_creature().filter(unit.guid) {
                let target = reference.source_guid;
                if ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(target)
                    .is_some_and(|u| !u.dead)
                {
                    threat::engage_without_threat(ctx, cleaner, target);
                    combat::arm_creature_engagement(ctx, cleaner, target, false);
                }
            }
        }
    }
    despawn_creature_entity(ctx, unit.guid);
    let spawns = ctx.db.game_creature_spawn();
    if let Some(mut spawn) = spawns.guid().find(unit.guid) {
        spawn.respawn_at = time::now(ctx) + TimeDuration::from_micros(900000000);
        spawns.guid().update(spawn);
    }
}

crate::game_hook!(on_damage_taken, fn doom_damaged(ctx, payload) {
    if lyracore_shared::guid::low(payload.target_guid) >> 24 != 14761 {
        return;
    }
    if let Some(doom) = ctx.db.game_world_entity().guid().find(payload.target_guid)
        .filter(|u| u.entry == 14761 && u.owner_guid != 0)
    {
        threat::engage_without_threat(ctx, doom.owner_guid, payload.attacker_guid);
    }
});

fn cast(ctx: &ReducerContext, unit: &WorldEntity, id: u32, target: u64) -> bool {
    let request = CastRequest::new(unit.guid, id, unit.level as u8, target);
    spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living).is_ok()
}

impl Solenor {
    fn advance(&mut self, ctx: &ReducerContext, unit: &WorldEntity, now: u64) -> bool {
        let diff = now.saturating_sub(self.last_ms);
        self.last_ms = now;
        if now >= self.expires_ms && !unit.in_combat() {
            dismiss(ctx, unit, false);
            return false;
        }
        if self.flame_ms != 0 && now >= self.flame_ms {
            cast(ctx, unit, FLAME, unit.guid);
            self.flame_ms = 0;
        }
        let Some(victim) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(unit.target_guid)
            .filter(|u| !u.dead)
        else {
            return true;
        };
        if spell::auras_on(ctx, unit.guid).any(|a| a.spell_id == 13810) {
            spell::shed_auras(
                ctx,
                spell::auras_on(ctx, unit.guid)
                    .filter(|a| a.spell_id == FLAME)
                    .collect(),
            );
        }
        if !allowed(
            self.hunter_guid,
            victim.guid,
            victim.class(),
            ctx.db.game_threat().by_creature().filter(unit.guid).count(),
        ) {
            dismiss(ctx, unit, true);
            return false;
        }
        self.hunter_guid = victim.guid;
        if self.doom_ms < diff {
            cast(ctx, unit, 23589, unit.guid);
            self.doom_ms = 15000;
        } else {
            self.doom_ms -= diff;
        }
        if self.fright_ms < diff {
            let a = world::position(ctx, unit);
            let b = world::position(ctx, &victim);
            if (a.x - b.x).hypot(a.y - b.y)
                > 5. + combat::reach::bounding_radius(ctx, unit)
                    + combat::reach::bounding_radius(ctx, &victim)
                && cast(ctx, unit, 23275, victim.guid)
            {
                self.fright_ms = 15000 + ctx.random::<u64>() % 5001;
            }
        } else {
            self.fright_ms -= diff;
        }
        true
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let rows = ctx.db.game_solenor();
    let now = time::now_ms(ctx);
    for mut row in rows
        .iter()
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
    {
        let guid = row.creature_guid;
        if let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| u.entry == ENTRY && !u.dead)
        {
            if row.advance(ctx, &unit, now) && rows.creature_guid().find(guid).is_some() {
                rows.creature_guid().update(row);
            }
        } else {
            forget(ctx, guid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn solenor_calls_the_cleaner_for_a_second_reference_or_the_wrong_attacker() {
        assert!(allowed(0, 7, 3, 0));
        assert!(allowed(7, 7, 3, 1));
        assert!(!allowed(7, 7, 3, 2));
        assert!(!allowed(7, 8, 3, 1));
        assert!(!allowed(0, 7, 1, 1));
    }
}
