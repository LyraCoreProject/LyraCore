use spacetimedb::{table, ReducerContext, Table};

use crate::{game_live_pet_kind, game_spell, game_world_entity, WorldEntity};

/// The permanent summon a Character has, kept for its next build as vmangos `character_pet` is.
/// `game_hunter_pet` holds a Hunter's pet.
#[table(accessor = game_current_summon)]
pub struct CurrentSummon {
    #[primary_key]
    pub character_guid: u64,
    pub entry: u32,
    pub creating_spell: u32,
    pub display_id: u32,
    pub level: u32,
    pub health: u32,
    pub power: u32,
}

crate::outside_table_catalog!(game_current_summon);

crate::character_owned!(delete, fn sweep_delete_game_current_summon(ctx, character_guid) {
    ctx.db.game_current_summon().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_current_summon(ctx, character_guid, io) {
    table = game_current_summon,
    primary_key = character_guid,
});

fn saved(pet: &WorldEntity, creating_spell: u32, duration_ms: u32) -> Option<CurrentSummon> {
    // SpellDuration.dbc uses -1 (imported as u32::MAX) for permanent demon summons.
    let permanent = matches!(duration_ms, 0 | u32::MAX);
    (!pet.dead && pet.health > 0 && permanent).then_some(CurrentSummon {
        character_guid: pet.owner_guid,
        entry: pet.entry,
        creating_spell,
        display_id: pet.native_display_id,
        level: pet.level,
        health: pet.health,
        power: pet.shown_pool().current,
    })
}

/// vmangos `Pet::SavePetToDB` for a pet that is no Hunter's.
pub(super) fn save(ctx: &ReducerContext, pet: &WorldEntity) {
    let spell = ctx
        .db
        .game_live_pet_kind()
        .pet_guid()
        .find(pet.guid)
        .map_or(0, |kind| kind.creating_spell);
    let duration = ctx
        .db
        .game_spell()
        .spell_id()
        .find(spell)
        .map_or(0, |row| row.duration_ms);
    if let Some(row) = saved(pet, spell, duration) {
        let summons = ctx.db.game_current_summon();
        summons.character_guid().delete(pet.owner_guid);
        summons.insert(row);
        super::hunter_pet_aura::save(ctx, 0, pet, false);
    }
}

pub(super) fn forget(ctx: &ReducerContext, owner: u64) {
    ctx.db.game_current_summon().character_guid().delete(owner);
    super::hunter_pet_aura::take_saved(ctx, owner, 0);
}

/// Builds the saved summon again beside an owner who has no pet out.
pub(crate) fn restore(ctx: &ReducerContext, owner: u64) {
    let Some(saved) = ctx.db.game_current_summon().character_guid().find(owner) else {
        return;
    };
    let units = ctx.db.game_world_entity();
    let Some(caster) = units.guid().find(owner).filter(|unit| !unit.dead) else {
        return;
    };
    if crate::taxi::is_in_flight(ctx, owner) || super::pet::summoned_pet(ctx, owner).is_some() {
        return;
    }
    super::pet::forget_orders(ctx, owner);
    super::pet::create_pet(ctx, &caster, saved.entry, saved.creating_spell, None);
    let Some(pet) = super::pet_of(ctx, owner) else {
        return;
    };
    super::hunter_pet_aura::restore(ctx, owner, 0, pet.guid);
    if let Some(mut pet) = super::pet_of(ctx, owner) {
        pet.health = saved.health.min(pet.max_health);
        pet.set_each_pool(|pool| saved.power.min(pool.max));
        save(ctx, &pet.update(ctx));
    }
}

#[test]
fn a_saved_summon_is_alive_permanent_and_keeps_its_native_model() {
    let mut pet = WorldEntity::blank(1, 0, 0, [0.0; 4]);
    pet.owner_guid = 42;
    pet.entry = 416;
    pet.health = 50;
    pet.native_display_id = 4449;
    pet.display_id = 123;
    pet.level = 17;
    pet.set_own_pool(23, 100);
    for permanent in [0, u32::MAX] {
        let row = saved(&pet, 688, permanent).unwrap();
        assert_eq!(
            (row.character_guid, row.entry, row.creating_spell),
            (42, 416, 688)
        );
        assert_eq!((row.display_id, row.level), (4449, 17));
        assert_eq!((row.health, row.power), (50, 23));
    }
    assert!(saved(&pet, 688, 60_000).is_none());
    pet.health = 0;
    assert!(saved(&pet, 688, 0).is_none());
    pet.health = 50;
    pet.dead = true;
    assert!(saved(&pet, 688, 0).is_none());
}
