use spacetimedb::{ReducerContext, Table};

use super::{game_world_entity, placement, WorldEntity};
use crate::native::health::Change;

impl WorldEntity {
    pub(crate) fn delete(ctx: &ReducerContext, guid: impl std::borrow::Borrow<u64>) -> bool {
        let guid = *guid.borrow();
        let removed = Self::remove_from_world(ctx, guid);
        if removed {
            crate::PendingCast::target_left(ctx, guid);
        }
        removed
    }

    /// A character rebuild checks for a partition change after reinsertion.
    pub(crate) fn remove_from_world(ctx: &ReducerContext, guid: u64) -> bool {
        // Its group cannot sleep on without it.
        crate::creatures::patrol_sleep::awake_unit(ctx, guid);
        // Before the row goes, so an interrupted ritual cast is addressed at its caster.
        crate::summoning_ritual::character_left(ctx, guid);
        crate::gameobject::script::remove_owned(ctx, guid);
        crate::gameobject::script::forget_mask(ctx, guid);
        if lyracore_shared::guid::high(guid) == 0 {
            crate::creatures::mini_pet::remove(ctx, guid);
            crate::reputation::forget_session(ctx, guid);
            crate::pvp::forget_contested(ctx, guid);
            crate::ghost::cancel_release(ctx, guid);
            super::clear_fall(ctx, guid);
            super::clear_safe_position(ctx, guid);
        } else if lyracore_shared::guid::is_unit(guid) {
            crate::combat::sweep_delete_game_swing_clock(ctx, guid);
        }
        let removed = ctx.db.game_world_entity().guid().delete(guid);
        crate::aoi::held::touched(ctx, guid, None);
        crate::aoi::leave_cell(guid, || {
            crate::items::equip::clear(ctx, guid);
            crate::breath::clear(ctx, guid);
            crate::fatigue::clear(ctx, guid);
            crate::combo::forget(ctx, guid);
            crate::transport::leave(ctx, guid);
        });
        crate::aoi::entity_removed(ctx, guid);
        if removed {
            crate::native::realm_party::package::presence(ctx, guid);
        }
        removed
    }

    fn stamp_simulation(&mut self) {
        use lyracore_shared::packing::power_type;

        self.combat_active =
            self.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0;
        let power_pending = self.max_power > 0
            && match self.power_type() {
                power_type::MANA | power_type::ENERGY | power_type::FOCUS => {
                    self.power != self.max_power
                }
                power_type::RAGE => self.power > 0,
                _ => false,
            };
        let reserve_pending = self
            .reserve_pool()
            .is_some_and(|pool| match pool.power_type {
                power_type::MANA => pool.current < pool.max,
                power_type::ENERGY => self.is_player() && pool.current < pool.max,
                power_type::RAGE => self.is_player() && pool.current > 0,
                _ => false,
            });
        let energy_pending = self
            .hidden_energy_pool()
            .is_some_and(|pool| pool.current < pool.max);
        let regenerates =
            !self.has_trait(lyracore_shared::constants::creature_traits::NO_REGENERATION);
        self.regeneration_pending = regenerates
            && !self.dead
            && (self.health < self.max_health
                || power_pending
                || reserve_pending
                || energy_pending);
        self.simulation_indexed = true;
    }

    pub(crate) fn insert(self, ctx: &ReducerContext) -> Self {
        self.register(ctx).show_in_world(ctx)
    }

    // Map::Add registers the unit before AI notification, then grants
    // visibility using the state after synchronous combat callbacks.
    pub(crate) fn insert_with_notice(
        self,
        ctx: &ReducerContext,
        notice: impl FnOnce(u64),
    ) -> Option<Self> {
        let guid = self.register(ctx).guid;
        notice(guid);
        // An aggro script can also remove the summon.
        Some(
            ctx.db
                .game_world_entity()
                .guid()
                .find(guid)?
                .show_in_world(ctx),
        )
    }

    fn register(mut self, ctx: &ReducerContext) -> Self {
        self.world_entry_micros = crate::time::now(ctx).to_micros_since_unix_epoch();
        self.stamp_simulation();
        let entity = ctx.db.game_world_entity().insert(self);
        if entity.is_player() {
            crate::doze::wake(ctx);
        }
        crate::aoi::held::touched(ctx, entity.guid, Some(&entity));
        #[cfg(feature = "conformance_test_fixture")]
        crate::native::debug::record_birth(
            ctx,
            entity.guid,
            entity.map_id,
            entity.instance_id,
            entity.cell,
        );
        crate::creatures::pet_training::prepare_hunter_passives(ctx, entity)
    }

    fn show_in_world(self, ctx: &ReducerContext) -> Self {
        let entity = self;
        crate::aoi::entity_changed(ctx, None, &entity);
        crate::spell::area_aura::entered_world(ctx, entity.guid);
        if entity.is_player() {
            crate::combat::enter_character_regeneration(ctx, &entity);
            crate::native::realm_party::package::presence(ctx, entity.guid);
            crate::form::enter_world(ctx, entity.guid);
            crate::items::equip::restore(ctx, entity.guid);
            return ctx
                .db
                .game_world_entity()
                .guid()
                .find(entity.guid)
                .unwrap_or(entity);
        }
        entity
    }

    pub(crate) fn update(self, ctx: &ReducerContext) -> Self {
        self.write(ctx, true)
    }

    /// [`update`](Self::update) for a caller that sends the clients its own packets for the change.
    pub(crate) fn update_unshown(self, ctx: &ReducerContext) -> Self {
        self.write(ctx, false)
    }

    /// Puts a sleeping patrol's unit back in the world. Every other write wakes its unit first.
    pub(crate) fn wake(self, ctx: &ReducerContext) -> Self {
        let old = crate::pass::unit(ctx, self.guid);
        self.apply(ctx, old.as_deref(), Some(Change::Ordinary))
    }

    /// Only a Character's pools changed. Its already-read unit still precedes this write.
    pub(crate) fn regenerated(self, ctx: &ReducerContext, old: Self, change: Change) {
        debug_assert!(self.is_player() && self.guid == old.guid);
        debug_assert!(crate::character::owned(&old) == crate::character::owned(&self));
        self.apply(ctx, Some(&old), Some(change));
    }

    /// [`update`](Self::update) of a Character whose move changed only its place. The relay shows it.
    pub(crate) fn update_place(mut self, ctx: &ReducerContext) -> Self {
        let old = crate::pass::unit(ctx, self.guid);
        self.stamp_simulation();
        crate::pass::audit(
            "a Character that only moved",
            || true,
            || {
                let old = old.as_deref().cloned();
                old.is_some_and(|old| old.placed_like(&self) == self)
            },
        );
        let entity = placement::write_only_the_place(|| {
            let entities = ctx.db.game_world_entity();
            entities.guid().update(self)
        });
        crate::aoi::held::touched(ctx, entity.guid, Some(&entity));
        crate::aoi::entity_changed(ctx, old.as_deref(), &entity);
        if let Some(old) = old {
            crate::combat::character_moved(ctx, &old, &entity);
        }
        entity
    }

    fn write(mut self, ctx: &ReducerContext, show: bool) -> Self {
        let entities = ctx.db.game_world_entity();
        let mut old = crate::pass::unit(ctx, self.guid);
        if old.as_deref().is_some_and(Self::sleeps) {
            crate::creatures::patrol_sleep::awake_unit(ctx, self.guid);
            old = crate::pass::unit(ctx, self.guid);
            if let Some(woken) = old.as_deref().filter(|_| self.sleeps()) {
                self.stand_where(woken);
            }
        }
        let owns_other = self.is_player()
            && old
                .as_ref()
                .is_some_and(|old| crate::character::owned(old) != crate::character::owned(&self));
        let entity = self.apply(ctx, old.as_deref(), show.then_some(Change::Ordinary));
        if owns_other {
            // The reactions to this change can rewrite the unit.
            if let Some(current) = entities.guid().find(entity.guid) {
                crate::character::checkpoint_entity(ctx, &current);
            }
        }
        entity
    }

    fn apply(mut self, ctx: &ReducerContext, old: Option<&Self>, show: Option<Change>) -> Self {
        self.stamp_simulation();
        if let Some(previous) = old.filter(|_| self.is_player()) {
            crate::pvp::update_contested(ctx, previous, &mut self);
        }
        if self.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0
            && old.is_some_and(|before| {
                before.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0
            })
        {
            crate::transport::creature_moved(ctx, &self);
        }
        let entity = ctx.db.game_world_entity().guid().update(self);
        crate::aoi::held::touched(ctx, entity.guid, Some(&entity));
        crate::aoi::entity_changed(ctx, old, &entity);
        if let Some(old) = old {
            if !entity.is_player()
                && ((old.in_combat() && !entity.in_combat()) || (!old.dead && entity.dead))
            {
                crate::loot::tag::reset_damage(ctx, entity.guid);
            }
            if entity.is_player() {
                if old.in_combat() && !entity.in_combat() {
                    crate::reputation::clear_temporary_wars(ctx, entity.guid);
                }
                crate::combat::activate_character_regeneration(ctx, old, &entity);
                crate::combat::character_moved(ctx, old, &entity);
                crate::hunter_trap::character_changed(ctx, old, &entity);
            }
            if entity.is_player() && old.dead != entity.dead {
                crate::items::equip::reconcile(ctx, entity.guid);
            }
            if entity.is_player() && (old.level != entity.level || old.zone_id != entity.zone_id) {
                crate::native::package_guild::details_changed(ctx, entity.guid);
            }
            if crate::breath::eligible(old) && !crate::breath::eligible(&entity) {
                crate::breath::clear(ctx, entity.guid);
            }
            if crate::fatigue::feels_fatigue(old) && !crate::fatigue::feels_fatigue(&entity) {
                crate::fatigue::clear(ctx, entity.guid);
            }
            if let Some(change) = show {
                crate::native::visibility::entity_changed(ctx, old, &entity, change);
            }
            // Interruption hooks and equipment removal can both rewrite vitals.
            let departed =
                !crate::helpers::in_same_partition(old, entity.map_id, entity.instance_id);
            let removed_items = entity.is_player()
                && check_location_limits(old, &entity)
                && crate::items::destroy_zone_limited_items(
                    ctx,
                    entity.guid,
                    entity.map_id,
                    entity.zone_id,
                    false,
                );
            if departed {
                crate::PendingCast::target_left(ctx, entity.guid);
            }
            if departed || removed_items {
                return ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(entity.guid)
                    .unwrap_or(entity);
            }
        }
        entity
    }
}

fn check_location_limits(old: &WorldEntity, new: &WorldEntity) -> bool {
    !new.dead && (old.dead || old.zone_id != new.zone_id || old.map_id != new.map_id)
}

const BACKFILL_BATCH_SIZE: usize = 512;

// Scheduled phases can resume only after this returns true.
pub(crate) fn backfill_simulation(ctx: &ReducerContext) -> bool {
    let entities = ctx.db.game_world_entity();
    let pending: Vec<_> = entities
        .by_simulation_indexed()
        .filter(false)
        .take(BACKFILL_BATCH_SIZE)
        .collect();
    for entity in pending {
        entity.update(ctx);
    }
    entities
        .by_simulation_indexed()
        .filter(false)
        .next()
        .is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::packing::power_type;

    #[test]
    fn location_limits_apply_on_live_moves_and_revival_even_in_the_same_zone() {
        let mut old = entity();
        let mut new = entity();
        new.zone_id += 1;
        assert!(check_location_limits(&old, &new));
        new.dead = true;
        assert!(!check_location_limits(&old, &new));
        old.dead = true;
        old.zone_id = new.zone_id;
        new.dead = false;
        assert!(check_location_limits(&old, &new));
        old.dead = false;
        assert!(!check_location_limits(&old, &new));
        new.map_id += 1;
        assert!(check_location_limits(&old, &new));
    }

    fn entity() -> WorldEntity {
        let mut entity = crate::helpers::tests::entity(7, 0, 0, 0, 0);
        entity.health = 100;
        entity.max_health = 100;
        entity.max_power = 100;
        entity
    }

    #[test]
    fn regeneration_selects_deficits_and_rage_without_revisiting_full_pools() {
        for (kind, power, pending) in [
            (power_type::MANA, 100, false),
            (power_type::MANA, 99, true),
            (power_type::MANA, 101, true),
            (power_type::ENERGY, 100, false),
            (power_type::ENERGY, 0, true),
            (power_type::FOCUS, 100, false),
            (power_type::FOCUS, 75, true),
            (power_type::RAGE, 0, false),
            (power_type::RAGE, 100, true),
        ] {
            let mut entity = entity();
            entity.unit_bytes_0 = u32::from(kind) << 24;
            entity.power = power;
            entity.stamp_simulation();
            assert_eq!(entity.regeneration_pending, pending, "{kind}, {power}");
        }
    }

    #[test]
    fn a_reserved_mana_pool_below_its_max_keeps_regeneration_pending() {
        let mut entity = entity();
        entity.power = 100;
        entity.show_pool(power_type::RAGE);
        entity.stamp_simulation();
        assert!(!entity.regeneration_pending, "full mana and no rage");
        entity.reserve_power = 99;
        entity.stamp_simulation();
        assert!(entity.regeneration_pending);
    }

    #[test]
    fn a_new_hunter_has_no_energy_tick_during_silent_pet_commands() {
        let mut hunter = entity();
        hunter.type_mask = lyracore_shared::constants::type_mask::PLAYER;
        hunter.unit_bytes_0 = lyracore_shared::packing::unit_bytes_0(3, 3, 0, power_type::MANA);
        hunter.power = hunter.max_power;
        hunter.hidden_energy = crate::world::power_pool::physical_pool_max(power_type::ENERGY);
        hunter.stamp_simulation();
        assert_eq!(hunter.hidden_energy_pool().unwrap().current, 100);
        assert!(!hunter.regeneration_pending);
    }

    #[test]
    fn a_character_ticks_until_hidden_energy_and_reserved_physical_pools_settle() {
        let mut player = entity();
        player.type_mask = lyracore_shared::constants::type_mask::PLAYER;
        player.power = 100;
        player.stamp_simulation();
        assert!(player.regeneration_pending);
        player.hidden_energy = 100;
        for (kind, current, settled) in [(power_type::RAGE, 20, 0), (power_type::ENERGY, 80, 100)] {
            player.reserve_power_type = kind;
            player.reserve_max_power = 100;
            player.reserve_power = current;
            player.stamp_simulation();
            assert!(player.regeneration_pending);
            player.reserve_power = settled;
            player.stamp_simulation();
            assert!(!player.regeneration_pending);
        }
    }

    #[test]
    fn health_and_death_transitions_replace_the_regeneration_predicate() {
        let mut entity = entity();
        entity.max_power = 0;
        entity.health = 99;
        entity.stamp_simulation();
        assert!(entity.regeneration_pending);
        entity.dead = true;
        entity.stamp_simulation();
        assert!(!entity.regeneration_pending);
        entity.dead = false;
        entity.health = 100;
        entity.stamp_simulation();
        assert!(!entity.regeneration_pending);
    }

    #[test]
    fn migration_defaults_are_replaced_from_the_live_gameplay_fields() {
        let mut entity = entity();
        entity.unit_flags = lyracore_shared::constants::unit_flags::IN_COMBAT;
        entity.health = 10;
        assert!(!entity.simulation_indexed);
        entity.stamp_simulation();
        assert!(entity.simulation_indexed);
        assert!(entity.regeneration_pending);
        assert!(entity.combat_active);
        entity.unit_flags = 0;
        entity.stamp_simulation();
        assert!(!entity.combat_active);
    }
}
