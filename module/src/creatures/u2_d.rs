//! The Principal Source (the_barrens.cpp) and Curing the Sick (npcs_special.cpp).
use super::{eventai::mobility::SummonDespawn, place_temporary_summon, SummonLocation};
use crate::{game_aura, game_world_entity, WorldEntity};
use lyracore_shared::faction::{team_for_race, TEAM_ALLIANCE};
use spacetimedb::{table, ReducerContext, Table};

pub(crate) fn draw_water_sample(ctx: &ReducerContext, caster: &WorldEntity) {
    ambush(
        caster.is_player(),
        caster.guid,
        |entry, location, target| {
            if let Ok(guid) = place_temporary_summon(ctx, caster, entry, location) {
                crate::combat::arm_creature_engagement(ctx, guid, target, true);
            }
        },
    );
}

fn ambush(player: bool, caster: u64, mut attack: impl FnMut(u32, SummonLocation, u64)) {
    if !player {
        return;
    }
    for (x, y, z, orientation) in [
        (331.52, -2270.94, 242.21, 5.15),
        (332.09, -2291.26, 241.86, 1.05),
        (345.97, -2282.66, 241.77, 3.16),
    ] {
        attack(
            12319,
            SummonLocation {
                x,
                y,
                z,
                orientation,
                lifetime_ms: 120_000,
                despawn: SummonDespawn::TimedOrDead,
            },
            caster,
        );
    }
}

#[test]
fn only_a_player_drawing_water_draws_three_toxicologists() {
    ambush(false, 7, |_, _, _| panic!("non-player started the event"));
    let mut positions = Vec::new();
    ambush(true, 42, |entry, at, victim| {
        assert_eq!((entry, victim), (12319, 42));
        assert_eq!(at.lifetime_ms, 120_000);
        assert_eq!(at.despawn, SummonDespawn::TimedOrDead);
        positions.push((at.x, at.y, at.z, at.orientation));
    });
    assert_eq!(
        positions,
        [
            (331.52, -2270.94, 242.21, 5.15),
            (332.09, -2291.26, 241.86, 1.05),
            (345.97, -2282.66, 241.77, 3.16),
        ]
    );
}

const APPLY_SALVE: u32 = 19512;

#[table(accessor = game_salve_cure, index(accessor = by_due, btree(columns = [due_ms])))]
pub struct SalveCure {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub player: u64,
    pub alliance: bool,
    pub due_ms: u64,
    pub despawn_ms: u64,
}
crate::outside_table_catalog!(game_salve_cure);

impl SalveCure {
    fn begin(unit: &WorldEntity, player: &WorldEntity, now: u64) -> Option<Self> {
        if unit.dead || !matches!(unit.entry, 12296 | 12298) || !player.is_player() {
            return None;
        }
        Some(Self {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            player: player.guid,
            alliance: team_for_race(player.race()) == TEAM_ALLIANCE,
            due_ms: now + 1501, // UpdateAI checks timer < diff.
            despawn_ms: now + 10_000,
        })
    }

    fn transform(&mut self, unit: &mut WorldEntity) {
        (unit.entry, unit.display_id) = if self.alliance {
            (12299, 347)
        } else {
            (12297, 1547)
        };
        self.due_ms = self.despawn_ms;
    }
}

pub(super) fn apply_salve(ctx: &ReducerContext, unit: &WorldEntity, caster: u64, spell: u32) {
    if spell != APPLY_SALVE
        || ctx
            .db
            .game_salve_cure()
            .creature_guid()
            .find(unit.guid)
            .is_some()
    {
        return;
    }
    let Some(player) = ctx.db.game_world_entity().guid().find(caster) else {
        return;
    };
    if let Some(row) = SalveCure::begin(unit, &player, crate::time::now_ms(ctx)) {
        ctx.db.game_salve_cure().insert(row);
        super::tick::critter::hit(ctx, unit.guid, caster);
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_salve_cure().creature_guid().delete(guid);
}

pub(super) fn update(ctx: &ReducerContext, scope: &super::TickScope) {
    let now = crate::time::now_ms(ctx);
    let rows = ctx.db.game_salve_cure();
    let due: Vec<_> = rows
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let entities = ctx.db.game_world_entity();
        let Some(mut unit) = entities.guid().find(guid) else {
            forget(ctx, guid);
            continue;
        };
        if now >= row.despawn_ms {
            super::ignatz::disappear(ctx, guid);
            continue;
        }
        if unit.dead || !matches!(unit.entry, 12296 | 12298) {
            forget(ctx, guid);
            continue;
        }
        let player = row.player;
        row.transform(&mut unit);
        rows.creature_guid().update(row);
        let local = entities
            .guid()
            .find(player)
            .is_some_and(|p| crate::helpers::in_same_partition(&p, unit.map_id, unit.instance_id));
        unit.update(ctx);
        let sickness = ctx
            .db
            .game_aura()
            .by_target()
            .filter(&guid)
            .filter(|a| a.spell_id == 19502)
            .collect();
        crate::spell::shed_auras(ctx, sickness);
        if local {
            crate::quest::on_creature_spell_hit(ctx, player, guid, APPLY_SALVE);
        }
    }
}

#[test]
fn salve_cures_by_team_after_the_delay_and_keeps_the_original_despawn() {
    let mut unit = crate::helpers::tests::entity(1, 0, 7, 341, 341);
    let mut player = crate::helpers::tests::entity(2, 0, 7, 341, 341);
    unit.entry = 12296;
    assert!(SalveCure::begin(&unit, &player, 0).is_none());
    player.type_mask |= lyracore_shared::constants::type_mask::PLAYER_BIT;
    for entry in [12296, 12298] {
        for (race, cured, display) in [(4, 12299, 347), (6, 12297, 1547)] {
            unit.entry = entry;
            player.unit_bytes_0 = race;
            let mut row = SalveCure::begin(&unit, &player, 100).unwrap();
            assert_eq!((row.player, row.due_ms), (player.guid, 1601));
            row.transform(&mut unit);
            assert_eq!((unit.entry, unit.display_id), (cured, display));
            assert_eq!(row.due_ms, 10100);
            assert!(SalveCure::begin(&unit, &player, 2000).is_none());
        }
    }
}
