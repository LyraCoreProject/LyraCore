//! The Principal Source, Curing the Sick and Alzzin the Wildshaper.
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

#[table(
    accessor = game_salve_cure,
    name = "volatile_game_salve_cure",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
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
    ctx.db.game_alzzin_patrol().creature_guid().delete(guid);
}

pub(super) fn update(ctx: &ReducerContext, scope: &super::TickScope) {
    let now = crate::time::now_ms(ctx);
    patrol(ctx, scope, now);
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
        remove_aura(ctx, guid, 19502);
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

pub(super) fn remove_aura(ctx: &ReducerContext, guid: u64, spell: u32) {
    let rows = ctx
        .db
        .game_aura()
        .by_target()
        .filter(&guid)
        .filter(|a| a.spell_id == spell)
        .collect();
    crate::spell::shed_auras(ctx, rows);
}

fn minions() -> impl Iterator<Item = SummonLocation> {
    [
        (258.87, -356.773, -106.255, 4.93928),
        (261.65, -358.587, -105.996, 5.88176),
        (260.443, -357.273, -106.288, 3.56047),
        (261.335, -354.319, -105.331, 1.44862),
        (263.817, -354.068, -105.126, 6.02139),
        (252.266, -365.229, -109.915, 4.20624),
        (254.409, -365.498, -109.99, 1.8675),
        (253.869, -362.235, -108.675, 0.331613),
        (255.764, -362.91, -108.83, 5.09636),
        (258.411, -360.927, -107.782, 4.88692),
        (250.652, -370.499, -112.237, 4.20624),
        (253.022, -371.107, -112.171, 1.8675),
        (250.207, -372.675, -112.839, 0.331613),
        (252.79, -372.777, -112.676, 5.09636),
        (251.389, -374.372, -113.371, 4.88692),
    ]
    .into_iter()
    .map(|(x, y, z, orientation)| SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms: 20_000,
        despawn: SummonDespawn::TimedOrDead,
    })
}

pub(super) fn alzzin_wave(ctx: &ReducerContext, guid: u64, victim: u64) {
    let Some(boss) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if let Err(error) = crate::encounter::dungeons::dire_maul::notify(
        ctx,
        &boss,
        crate::encounter::EncounterSignal::BreakAlzzinCrumbleWall,
    ) {
        spacetimedb::log::warn!("Alzzin's Crumble Wall: {error}");
    }
    super::call_for_help(ctx, guid, victim, Some(166.0));
    for at in minions() {
        if let Ok(add) = place_temporary_summon(ctx, &boss, 11460, at) {
            super::eventai::movement::follow(
                ctx,
                add,
                &boss,
                super::eventai::FollowInstruction {
                    offset_bits: 2.0f32.to_bits(),
                    angle_bits: 0,
                    random_angle: true,
                },
            );
            crate::combat::arm_creature_engagement(ctx, add, victim, true);
        }
    }
}

#[test]
fn alzzin_calls_fifteen_short_lived_minions_from_the_tunnel() {
    let adds: Vec<_> = minions().collect();
    assert_eq!(adds.len(), 15);
    assert_eq!((adds[0].x, adds[0].y), (258.87, -356.773));
    assert_eq!((adds[14].x, adds[14].y), (251.389, -374.372));
    assert!(adds
        .iter()
        .all(|at| at.lifetime_ms == 20_000 && at.despawn == SummonDespawn::TimedOrDead));
}

pub(super) fn reset_alzzin(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == 11492 && unit.map_id == 429 && unit.instance_id != 0 && !unit.dead {
        schedule_patrol(ctx, unit, false);
        super::ahnqiraj::cast(
            ctx,
            unit,
            22128,
            unit.guid,
            crate::spell::CreatureSpellStartMode::Direct,
        );
    }
}

pub(super) fn inside_room(x: f32, y: f32, z: f32) -> bool {
    (x - 274.844).hypot(y + 427.251).hypot(z + 119.962) < 40.0
}

#[test]
fn alzzin_leash_measures_three_dimensions_from_the_channel_point() {
    assert!(inside_room(262.298, -445.57, -119.962));
    assert!(!inside_room(274.844, -427.251, -79.9));
}

// instance_dire_maul.cpp: Alzzin wanders normally between visits to the channel point.
#[table(
    accessor = game_alzzin_patrol,
    name = "volatile_game_alzzin_patrol",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct AlzzinPatrol {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub channeling: bool,
}
crate::outside_table_catalog!(game_alzzin_patrol);

fn patrol_leg(channeling: bool) -> super::leg::ScriptedMove {
    super::leg::ScriptedMove {
        to: if channeling {
            (262.298, -445.57, -119.962)
        } else {
            (274.844, -427.251, -119.962)
        },
        run: false,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(u32::from(channeling)),
    }
}

pub(super) fn channeling(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_alzzin_patrol()
        .creature_guid()
        .find(guid)
        .is_some_and(|row| row.channeling)
}

fn schedule_patrol(ctx: &ReducerContext, unit: &WorldEntity, channeling: bool) {
    use spacetimedb::rand::Rng;
    let delay: std::ops::RangeInclusive<u64> = if channeling {
        10_000..=30_000
    } else {
        30_000..=45_000
    };
    let rows = ctx.db.game_alzzin_patrol();
    rows.creature_guid().delete(unit.guid);
    rows.insert(AlzzinPatrol {
        creature_guid: unit.guid,
        instance_id: unit.instance_id,
        due_ms: crate::time::now_ms(ctx) + ctx.rng().gen_range(delay),
        channeling,
    });
}

pub(super) fn alzzin_arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if unit.entry != 11492 || unit.map_id != 429 || unit.dead || unit.in_combat() || point > 1 {
        return;
    }
    schedule_patrol(ctx, unit, point == 0);
    if point == 0 {
        super::ahnqiraj::cast(
            ctx,
            unit,
            21157,
            unit.guid,
            crate::spell::CreatureSpellStartMode::Direct,
        );
    }
}

fn patrol(ctx: &ReducerContext, scope: &super::TickScope, now: u64) {
    let rows = ctx.db.game_alzzin_patrol();
    let due: Vec<_> = rows
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for row in due {
        let guid = row.creature_guid;
        rows.creature_guid().delete(guid);
        let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
            continue;
        };
        if unit.dead || unit.in_combat() || unit.entry != 11492 {
            continue;
        }
        crate::spell::interrupt_non_melee_spells(ctx, guid, 0);
        let leg = patrol_leg(row.channeling);
        if let Err(error) = leg.start_facing(ctx, guid, (!row.channeling).then_some(6.13)) {
            spacetimedb::log::warn!("Alzzin patrol: {error}");
        }
    }
}

#[test]
fn alzzin_channels_at_point_zero_and_returns_to_wander_at_one() {
    let out = patrol_leg(false);
    assert_eq!(out.to, (274.844, -427.251, -119.962));
    assert_eq!(out.inform_point, Some(0));
    let back = patrol_leg(true);
    assert_eq!(back.to, (262.298, -445.57, -119.962));
    assert_eq!(back.inform_point, Some(1));
}

pub(super) fn alterac_spell(ctx: &ReducerContext, unit: &WorldEntity, aggro: bool) {
    let spell = match (unit.map_id, unit.entry, aggro) {
        (30, 13236, true) => 15786,
        (30, 13284, false) => 12550,
        _ => return,
    };
    if !unit.dead {
        super::ahnqiraj::cast(
            ctx,
            unit,
            spell,
            unit.guid,
            crate::spell::CreatureSpellStartMode::Direct,
        );
    }
}
