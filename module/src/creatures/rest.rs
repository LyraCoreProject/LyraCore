//! A creature's rest state: what vmangos `Creature::LoadCreatureAddon` shows outside combat.

use lyracore_shared::constants::{self, creature_extra_flags, sheath_state, unit_dynamic_flags};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

use super::spawn::{CreatureSpawn, CreatureTemplate, MOVEMENT_WAYPOINT};
use crate::{game_creature_spawn, game_creature_template, game_world_entity, WorldEntity};

const STAND_STATE_MASK: u32 = 0xFF;
const SETTLE_RETRY_MS: u32 = 1_000;
// A creature that cannot reach home is teleported there or killed long before these run out.
const SETTLE_RETRIES: u8 = 60;

/// One creature's return to its rest state after combat; a creature holds at most one.
#[table(accessor = game_creature_rest_schedule, scheduled(return_creature_to_rest))]
pub struct CreatureRestSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub creature_guid: u64,
    pub retries_left: u8,
}

impl WorldEntity {
    /// Shows `spawn`'s rest state on a creature of `template`.
    pub(crate) fn take_rest(&mut self, spawn: &CreatureSpawn, template: &CreatureTemplate) {
        self.unit_bytes_1 = (self.unit_bytes_1 & !STAND_STATE_MASK) | u32::from(spawn.stand_state);
        self.unit_bytes_2 = sheath_state::packed_with(self.unit_bytes_2, spawn.sheath_state);
        self.emote_state = spawn.emote_state;
        self.mount_display_id = spawn.rest_mount(template);
        if template.extra_flags & creature_extra_flags::APPEAR_DEAD != 0 {
            self.dynamic_flags |= unit_dynamic_flags::DEAD;
        }
    }

    /// vmangos `Creature::OnEnterCombat`: a creature stands up, drops its emote state and dismounts.
    pub(crate) fn leave_rest(&mut self) {
        self.unit_bytes_1 &= !STAND_STATE_MASK;
        self.emote_state = 0;
        self.mount_display_id = 0;
    }
}

/// Gives a new creature its rest Auras and spawn spell; vmangos gives an owned one neither.
pub(crate) fn settle_at_spawn(ctx: &ReducerContext, creature: &WorldEntity) {
    if creature.owner_guid != 0 {
        return;
    }
    let Some(template) = ctx.db.game_creature_template().entry().find(creature.entry) else {
        return;
    };
    let spawn = ctx.db.game_creature_spawn().guid().find(creature.guid);
    hold_rest_auras(ctx, creature, rest_auras(spawn.as_ref(), &template));
    if template.spawn_spell_id == 0 {
        return;
    }
    if let Err(reason) = crate::spell::cast_triggered(
        ctx,
        creature.guid,
        template.spawn_spell_id,
        creature.level as u8,
        creature.guid,
    ) {
        spacetimedb::log::warn!(
            "creature {} cannot cast its spawn spell {}: {reason}",
            creature.guid,
            template.spawn_spell_id
        );
    }
}

/// vmangos `HandleEmote`: a creature holds a state emote, 0 clears it, others play once.
pub(crate) fn play_emote(
    ctx: &ReducerContext,
    mut unit: WorldEntity,
    emote_id: u32,
    target_guid: u64,
) -> Result<(), crate::Refusal> {
    if unit.is_player() || (emote_id != 0 && !constants::emote::is_state(emote_id)) {
        return crate::chat::apply_send_emote(ctx, unit, 0, emote_id, target_guid);
    }
    if unit.dead {
        return Err("a dead creature cannot emote".into());
    }
    if unit.emote_state != emote_id {
        unit.emote_state = emote_id;
        unit.update(ctx);
    }
    Ok(())
}

/// Schedules a creature whose combat has ended to take its rest state back when it should be home.
pub(crate) fn combat_ended(ctx: &ReducerContext, creature: &WorldEntity) {
    if creature.is_player() || creature.dead || creature.owner_guid != 0 {
        return;
    }
    let schedule = ctx.db.game_creature_rest_schedule();
    if schedule.creature_guid().find(creature.guid).is_some() {
        return;
    }
    let at = crate::world::position(ctx, creature);
    let yards = ctx
        .db
        .game_creature_spawn()
        .guid()
        .find(creature.guid)
        .map_or(0.0, |home| (home.x - at.x).hypot(home.y - at.y));
    let run_ms = (yards / constants::speeds::RUN * 1_000.0) as u32;
    schedule.insert(CreatureRestSchedule {
        scheduled_id: 0,
        scheduled_at: after_ms(ctx, run_ms.saturating_add(SETTLE_RETRY_MS / 2)),
        creature_guid: creature.guid,
        retries_left: SETTLE_RETRIES,
    });
}

/// Drops a despawning creature's pending return to its rest state.
pub(crate) fn cancel_return(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_rest_schedule()
        .creature_guid()
        .delete(creature_guid);
}

#[reducer]
pub fn return_creature_to_rest(ctx: &ReducerContext, row: CreatureRestSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let Some(creature) = ctx.db.game_world_entity().guid().find(row.creature_guid) else {
        return;
    };
    // A creature that fights again schedules its own return when that combat ends.
    if creature.dead || creature.unit_flags & constants::unit_flags::IN_COMBAT != 0 {
        return;
    }
    let spawn = ctx.db.game_creature_spawn().guid().find(creature.guid);
    let away = spawn
        .as_ref()
        .is_some_and(|home| !is_home(ctx, &creature, home));
    if away && row.retries_left > 0 {
        ctx.db
            .game_creature_rest_schedule()
            .insert(CreatureRestSchedule {
                scheduled_id: 0,
                scheduled_at: after_ms(ctx, SETTLE_RETRY_MS),
                creature_guid: row.creature_guid,
                retries_left: row.retries_left - 1,
            });
        return;
    }
    settle_at_home(ctx, creature, spawn.as_ref());
}

/// vmangos `HomeMovementGenerator::Finalize`: shows the rest state and reapplies its Auras.
fn settle_at_home(ctx: &ReducerContext, mut creature: WorldEntity, spawn: Option<&CreatureSpawn>) {
    let Some(template) = ctx.db.game_creature_template().entry().find(creature.entry) else {
        return;
    };
    let before = (
        creature.unit_bytes_1,
        creature.unit_bytes_2,
        creature.emote_state,
        creature.mount_display_id,
        creature.dynamic_flags,
    );
    match spawn {
        Some(spawn) => creature.take_rest(spawn, &template),
        None => creature.take_rest(&crate::world_rows::defaulted(creature.guid), &template),
    }
    let after = (
        creature.unit_bytes_1,
        creature.unit_bytes_2,
        creature.emote_state,
        creature.mount_display_id,
        creature.dynamic_flags,
    );
    let creature = if before == after {
        creature
    } else {
        creature.update(ctx)
    };
    hold_rest_auras(ctx, &creature, rest_auras(spawn, &template));
}

/// Whether `unit_guid` is a creature whose template keeps its positive Auras through an evade.
pub(crate) fn keeps_positive_auras_on_evade(ctx: &ReducerContext, unit_guid: u64) -> bool {
    ctx.db
        .game_world_entity()
        .guid()
        .find(unit_guid)
        .filter(|unit| !unit.is_player())
        .and_then(|unit| ctx.db.game_creature_template().entry().find(unit.entry))
        .is_some_and(|template| {
            template.extra_flags & creature_extra_flags::KEEP_POSITIVE_AURAS_ON_EVADE != 0
        })
}

// A patrol's home is its route, so it is home wherever it stands.
fn is_home(ctx: &ReducerContext, creature: &WorldEntity, home: &CreatureSpawn) -> bool {
    if home.movement_type == MOVEMENT_WAYPOINT {
        return true;
    }
    let at = crate::world::position(ctx, creature);
    let (dx, dy) = (home.x - at.x, home.y - at.y);
    dx * dx + dy * dy <= home_leash_sq(home.wander_distance)
}

/// The squared distance from spawn that counts as home: the leash, or a longer wander.
pub(crate) fn home_leash_sq(wander_distance: f32) -> f32 {
    super::ai::RETURN_LEASH_SQ.max(wander_distance * wander_distance)
}

fn rest_auras(spawn: Option<&CreatureSpawn>, template: &CreatureTemplate) -> [u32; 4] {
    match spawn {
        Some(spawn) => spawn.rest_auras(template),
        None => [
            template.aura_1,
            template.aura_2,
            template.aura_3,
            template.aura_4,
        ],
    }
}

// As vmangos `LoadDefaultAuras`, skips a held Aura. No cast, as no client need see one.
fn hold_rest_auras(ctx: &ReducerContext, creature: &WorldEntity, spells: [u32; 4]) {
    for spell_id in spells.into_iter().filter(|&spell_id| spell_id != 0) {
        if crate::spell::auras_on(ctx, creature.guid).any(|aura| aura.spell_id == spell_id) {
            continue;
        }
        crate::spell::apply_spell_auras(ctx, spell_id, creature.guid, creature.level as u8, 1);
    }
    crate::spell::area_aura::keep_to_holder(ctx, creature.guid, &spells);
}

fn after_ms(ctx: &ReducerContext, delay_ms: u32) -> ScheduleAt {
    let now = crate::time::now(ctx);
    let fire_at = now
        .checked_add(TimeDuration::from_micros(i64::from(delay_ms) * 1_000))
        .unwrap_or(now);
    crate::time::schedule_time(ctx, fire_at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spawn() -> CreatureSpawn {
        crate::world_rows::defaulted(7)
    }

    fn template() -> CreatureTemplate {
        CreatureTemplate::blank(1, "Rester")
    }

    #[test]
    fn a_spawn_with_no_rest_state_stands_armed_and_rides_its_templates_mount() {
        let mut creature = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        creature.take_rest(
            &spawn(),
            &CreatureTemplate {
                mount_display_id: 2_404,
                ..template()
            },
        );
        assert_eq!(creature.unit_bytes_1 & STAND_STATE_MASK, 0);
        assert_eq!(creature.unit_bytes_2 & 0xFF, u32::from(sheath_state::MELEE));
        assert_eq!(creature.emote_state, 0);
        assert_eq!(creature.mount_display_id, 2_404);
    }

    #[test]
    fn a_spawns_own_rest_state_replaces_its_templates() {
        let resting = CreatureSpawn {
            stand_state: 3,
            sheath_state: sheath_state::UNARMED,
            emote_state: 233,
            mount_display_id: 0,
            aura_1: 11_966,
            ..spawn()
        };
        let mounted = CreatureTemplate {
            mount_display_id: 2_404,
            aura_1: 3_616,
            aura_2: 8_876,
            ..template()
        };
        let mut creature = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        creature.unit_bytes_1 = 0x0100_0000;
        creature.take_rest(&resting, &mounted);
        assert_eq!(creature.unit_bytes_1, 0x0100_0003, "the other bytes stay");
        assert_eq!(creature.unit_bytes_2 & 0xFF, 0);
        assert_eq!(creature.emote_state, 233);
        assert_eq!(creature.mount_display_id, 0, "0 rides no mount");
        assert_eq!(resting.rest_auras(&mounted), [11_966, 0, 0, 0]);
        assert_eq!(spawn().rest_auras(&mounted), [3_616, 8_876, 0, 0]);
    }

    #[test]
    fn combat_stands_a_creature_up_and_takes_its_emote_state_and_mount() {
        let mut creature = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        creature.unit_bytes_1 = 0x0100_0008;
        creature.unit_bytes_2 = u32::from(sheath_state::MELEE);
        creature.emote_state = 233;
        creature.mount_display_id = 2_404;
        creature.leave_rest();
        assert_eq!(creature.unit_bytes_1, 0x0100_0000);
        assert_eq!(creature.unit_bytes_2, u32::from(sheath_state::MELEE));
        assert_eq!((creature.emote_state, creature.mount_display_id), (0, 0));
    }

    #[test]
    fn a_template_that_appears_dead_spawns_with_the_dead_flag() {
        let mut creature = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        creature.take_rest(
            &spawn(),
            &CreatureTemplate {
                extra_flags: creature_extra_flags::APPEAR_DEAD,
                ..template()
            },
        );
        assert_eq!(creature.dynamic_flags, unit_dynamic_flags::DEAD);
    }

    #[test]
    fn a_death_rolls_its_respawn_delay_across_the_spawns_range() {
        let ranged = CreatureSpawn {
            respawn_secs: 300,
            respawn_max_secs: 600,
            ..spawn()
        };
        assert_eq!(ranged.respawn_delay_secs(0, 0), 300);
        assert_eq!(ranged.respawn_delay_secs(300, 0), 600);
        assert_eq!(ranged.respawn_delay_secs(301, 0), 300);
        let fixed = CreatureSpawn {
            respawn_secs: 300,
            ..spawn()
        };
        assert_eq!(fixed.respawn_delay_secs(12_345, 0), 300);
        let spread = CreatureSpawn {
            spawn_flags: constants::creature_spawn_flags::RANDOM_RESPAWN_TIME,
            ..fixed
        };
        assert_eq!(spread.respawn_delay_secs(0, 0), 270);
        assert_eq!(spread.respawn_delay_secs(0, 20), 330);
        assert_eq!(spread.respawn_delay_secs(0, 21), 270);
    }

    #[test]
    fn an_operators_new_respawn_delay_drops_the_spawns_range() {
        let ranged = CreatureSpawn {
            respawn_secs: 300,
            respawn_max_secs: 600,
            ..spawn()
        };
        let mut moved = ranged.clone();
        moved.set_respawn_secs(300);
        assert_eq!((moved.respawn_secs, moved.respawn_max_secs), (300, 600));
        let mut retimed = ranged;
        retimed.set_respawn_secs(120);
        assert_eq!((retimed.respawn_secs, retimed.respawn_max_secs), (120, 0));
    }

    #[test]
    fn a_long_wander_widens_the_home_leash() {
        assert_eq!(home_leash_sq(0.0), super::super::ai::RETURN_LEASH_SQ);
        assert_eq!(home_leash_sq(5.0), super::super::ai::RETURN_LEASH_SQ);
        assert_eq!(home_leash_sq(20.0), 400.0);
    }
}
