//! Named creature callbacks from vmangos d9173eca, Wailing Caverns, Naxxramas and Kalimdor.
mod buru;
mod finster;
pub(crate) mod follow;
mod marks;
pub(crate) mod naxx;
pub(crate) mod noth;
pub(crate) mod orders;
pub(crate) mod peon;
mod web;
mod widow;
use super::ahnqiraj::cast;
use super::TickScope;
use crate::{
    combat::{
        self,
        reach::{bounding_radius, in_melee_reach, MeleeBody},
    },
    game_melee_attack, game_world_entity, spell, time, world, WorldEntity,
};
use spacetimedb::{table, ReducerContext, Table};

const GUARDIAN: u32 = 16441;
const SHACKLES: [u32; 3] = [9484, 9485, 10955];
const THADDIUS: u32 = 15928;
const DISEASED: u32 = 16056;
const ROTTING: u32 = 16057;
const FORMS: [u32; 8] = [7943, 7944, 7945, 7946, 7942, 7940, 7941, 7743];

#[table(
    accessor = game_creature_reaction,
    name = "volatile_game_creature_reaction",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct CreatureReaction {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub escort: Option<follow::Escort>,
    pub linked_unit: Option<u64>,
    pub volley_ms: u64,
    pub rain_ms: u64,
    pub waves_sent: u8,
    pub web: web::WebCycle,
    pub peon: peon::Peon,
    pub origin_x: f32,
    pub origin_y: f32,
    pub origin_z: f32,
}
crate::outside_table_catalog!(game_creature_reaction);

fn arm(ctx: &ReducerContext, unit: &WorldEntity, due_ms: u64) {
    arm_linked(ctx, unit, due_ms, None);
}

fn arm_linked(ctx: &ReducerContext, unit: &WorldEntity, due_ms: u64, linked_unit: Option<u64>) {
    ctx.db
        .game_creature_reaction()
        .insert(reaction(ctx, unit, due_ms, linked_unit));
}

fn reaction(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    due_ms: u64,
    linked_unit: Option<u64>,
) -> CreatureReaction {
    let origin = world::position(ctx, unit);
    CreatureReaction {
        escort: None,
        waves_sent: 0,
        creature_guid: unit.guid,
        instance_id: unit.instance_id,
        due_ms,
        linked_unit,
        volley_ms: time::now_ms(ctx) + 8001,
        rain_ms: time::now_ms(ctx) + 16001,
        peon: peon::Peon::Sleeping,
        web: web::WebCycle::Ready,
        origin_x: origin.x,
        origin_y: origin.y,
        origin_z: origin.z,
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if matches!(death.entry, follow::SHAY | follow::TOOGA) {
        follow::died(ctx, death.creature_guid, death.entry);
    }
    if death.entry == web::WRAP {
        web::release(ctx, death.creature_guid, death.instance_id);
    }
    forget(ctx, death.creature_guid);
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_creature_reaction().creature_guid().delete(guid);
}

fn ectoplasm(entry: u32) -> bool {
    matches!(entry, 3640 | 5776..=5778)
}

pub(super) fn spawned(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == finster::FINSTER {
        forget(ctx, unit.guid);
        arm(ctx, unit, time::now_ms(ctx) + 60000);
    } else if unit.entry == finster::SAURFANG {
        forget(ctx, unit.guid);
    } else if matches!(unit.entry, follow::SHAY | follow::TOOGA) {
        follow::spawn(ctx, unit);
    } else if matches!(unit.entry, naxx::INSTRUCTOR | THADDIUS) {
        reset(ctx, unit);
        naxx::respawn(ctx, unit);
    } else if unit.entry == peon::ENTRY {
        forget(ctx, unit.guid);
        arm(ctx, unit, 0);
    } else {
        reset(ctx, unit);
    }
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == finster::SAURFANG {
        finster::evade(ctx, unit.guid);
        return;
    }
    if ectoplasm(unit.entry) {
        spell::strip_spell_auras(ctx, unit.guid, &FORMS);
    } else if !matches!(
        unit.entry,
        THADDIUS
            | ROTTING
            | DISEASED
            | noth::BOSS
            | widow::BOSS
            | web::BOSS
            | naxx::STALAGG
            | buru::BOSS
            | orders::CAPTAIN
            | orders::WARRIOR
    ) {
        return;
    }
    forget(ctx, unit.guid);
}

fn evolution(school: u32, locked: bool) -> Option<[u32; 2]> {
    if locked {
        return None;
    }
    match school {
        4 => Some([7943, 7942]),
        16 => Some([7944, 7940]),
        8 => Some([7945, 7941]),
        32 => Some([7946, 7743]),
        _ => None,
    }
}

// boss_kelthuzad.cpp counts guardians, not auras. DispellShackle removes
// just the first matching rank per guardian, in ascending rank order.
fn release_shackles(shackled: &[(u64, u32)]) -> &[(u64, u32)] {
    if shackled.len() > 3 {
        shackled
    } else {
        &[]
    }
}

fn check_shackles(ctx: &ReducerContext, unit: &WorldEntity) {
    let at = world::position(ctx, unit);
    let reach = 130.0 + bounding_radius(ctx, unit);
    let shackled: Vec<_> = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(GUARDIAN)
        .filter(|g| g.map_id == unit.map_id && g.instance_id == unit.instance_id && !g.is_player())
        .filter(|g| {
            at.dist_sq(&world::position(ctx, g)) < (reach + bounding_radius(ctx, g)).powi(2)
        })
        .filter_map(|g| {
            SHACKLES
                .into_iter()
                .find(|&id| spell::has_aura(ctx, g.guid, id))
                .map(|id| (g.guid, id))
        })
        .collect();
    let released = release_shackles(&shackled);
    if !released.is_empty() {
        use crate::encounter::dungeons::dialogue;
        if let Some(boss) = ctx
            .db
            .game_world_entity()
            .by_entry()
            .filter(15990u32)
            .find(|u| u.map_id == unit.map_id && u.instance_id == unit.instance_id)
        {
            dialogue::say(ctx, boss, dialogue::script(-1533108));
        }
    }
    for &(guid, rank) in released {
        spell::strip_spell_auras(ctx, guid, &[rank]);
    }
}

pub(super) fn spell_hit(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    caster: u64,
    id: u32,
    school: u32,
) {
    if unit.map_id == 533 && matches!(id, 28832..=28835) {
        marks::hit(ctx, caster, unit.guid, id);
        return;
    }
    if unit.dead || unit.is_player() {
        return;
    }
    if unit.entry == follow::SHAY {
        follow::bell(ctx, unit, caster, id);
    } else if unit.entry == widow::BOSS && id == widow::EMBRACE {
        widow::embrace(ctx, unit.guid);
    } else if unit.entry == peon::ENTRY {
        peon::hit(ctx, unit, caster, id);
    } else if unit.entry == GUARDIAN && unit.map_id == 533 && SHACKLES.contains(&id) {
        check_shackles(ctx, unit);
    } else if ectoplasm(unit.entry) {
        let locked = ctx
            .db
            .game_creature_reaction()
            .creature_guid()
            .find(unit.guid)
            .is_some();
        if let Some(pair) = evolution(school, locked) {
            // Record before the triggered casts, which themselves deliver SpellHit.
            arm(ctx, unit, time::now_ms(ctx) + 10001);
            for spell_id in pair {
                if !spell::has_aura(ctx, unit.guid, spell_id) {
                    cast(
                        ctx,
                        unit,
                        spell_id,
                        unit.guid,
                        spell::CreatureSpellStartMode::Triggered,
                    );
                }
            }
        }
    }
}

pub(super) fn maggot_sight(entry: u32) -> Option<f32> {
    matches!(entry, ROTTING | DISEASED).then_some(1.5)
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.map_id == 509 && unit.entry == buru::BOSS {
        if ctx
            .db
            .game_creature_reaction()
            .creature_guid()
            .find(unit.guid)
            .is_none()
        {
            arm(ctx, unit, 0);
        }
        return;
    }
    if unit.map_id == 509 && matches!(unit.entry, orders::CAPTAIN | orders::WARRIOR) {
        orders::aggro(ctx, unit);
        return;
    }
    if unit.map_id == 533
        && matches!(
            unit.entry,
            THADDIUS | ROTTING | DISEASED | noth::BOSS | widow::BOSS | web::BOSS | naxx::STALAGG
        )
        && ctx
            .db
            .game_creature_reaction()
            .creature_guid()
            .find(unit.guid)
            .is_none()
    {
        let delay = match unit.entry {
            noth::BOSS => noth::interval(ctx.random()),
            widow::BOSS => 60001,
            web::BOSS => 20001,
            naxx::STALAGG => naxx::PULL_MS,
            _ => 1000,
        };
        arm(ctx, unit, time::now_ms(ctx) + delay);
    }
}

fn beyond_leash(distance_sq: f32, radius: f32) -> bool {
    distance_sq > (40.0 + radius).powi(2)
}

fn maggot(ctx: &ReducerContext, row: &CreatureReaction, unit: &WorldEntity) {
    if unit.entry == DISEASED && !spell::has_aura(ctx, unit.guid, 30079) {
        cast(
            ctx,
            unit,
            30079,
            unit.guid,
            spell::CreatureSpellStartMode::Triggered,
        );
    }
    let at = world::position(ctx, unit);
    let d2 = (at.x - row.origin_x).powi(2)
        + (at.y - row.origin_y).powi(2)
        + (at.z - row.origin_z).powi(2);
    if beyond_leash(d2, bounding_radius(ctx, unit)) {
        combat::swing::evade(ctx, unit.guid);
    }
}

fn lightning_deadline(now: u64, due: u64, melee: bool, cast: impl FnOnce() -> bool) -> u64 {
    if melee {
        now + 1000
    } else if now >= due && cast() {
        now + 1500
    } else {
        due
    }
}

fn lightning(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    victim: &WorldEntity,
    now: u64,
    due: u64,
) -> u64 {
    let melee = in_melee_reach(&MeleeBody::of(ctx, unit), &MeleeBody::of(ctx, victim));
    lightning_deadline(now, due, melee, || direct(ctx, unit, 28299, victim.guid))
}

fn direct(ctx: &ReducerContext, unit: &WorldEntity, spell_id: u32, target: u64) -> bool {
    !spell::is_non_melee_spell_casting(ctx, unit.guid)
        && spell::start_creature_spell(
            ctx,
            spell::CreatureSpellStart {
                caster_guid: unit.guid,
                caster_level: unit.level as u8,
                spell_id,
                mode: spell::CreatureSpellStartMode::Direct,
                target: spell::CreatureSpellTarget::Unit(target),
                interrupt_previous: false,
                admission: spell::CreatureSpellCasterAdmission::Living,
            },
        )
        .is_ok()
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_creature_reaction();
    let active: Vec<_> = match scope {
        TickScope::Only(instance) => rows.by_instance().filter(*instance).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(0u64..)
            .filter(|r| scope.owns(r.creature_guid, r.instance_id))
            .collect(),
    };
    let units = ctx.db.game_world_entity();
    for mut row in active {
        let guid = row.creature_guid;
        let Some(unit) = units
            .guid()
            .find(guid)
            .filter(|u| !u.dead && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        if unit.entry == finster::FINSTER {
            finster::update(ctx, row, &unit, now);
            continue;
        }
        if unit.entry == finster::SAURFANG {
            continue;
        }
        if row.escort.is_some() {
            follow::update(ctx, row, &unit, now);
            continue;
        }
        if unit.entry == naxx::COIL {
            naxx::coil(ctx, row, &unit, now);
            continue;
        }
        if unit.entry == peon::ENTRY {
            peon::update(ctx, row, unit, now);
            continue;
        }
        if ectoplasm(unit.entry) {
            if now >= row.due_ms {
                reset(ctx, &unit);
            }
            continue;
        }
        let Some(victim) = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|a| units.guid().find(a.target_guid))
            .filter(|u| !u.dead)
        else {
            continue;
        };
        match unit.entry {
            buru::BOSS => buru::update(ctx, row, &unit, now),
            orders::CAPTAIN | orders::WARRIOR => orders::update(ctx, row, &unit, now),
            noth::BOSS => noth::update(ctx, row, &unit, now),
            widow::BOSS => widow::update(ctx, row, &unit, victim.guid, now),
            web::BOSS => web::update(ctx, row, &unit, now),
            ROTTING | DISEASED => maggot(ctx, &row, &unit),
            THADDIUS | naxx::STALAGG => {
                let due = if unit.entry == THADDIUS {
                    lightning(ctx, &unit, &victim, now, row.due_ms)
                } else {
                    naxx::magnetic_pull(ctx, &unit, victim.guid, now, row.due_ms)
                };
                if due != row.due_ms && rows.creature_guid().find(guid).is_some() {
                    row.due_ms = due;
                    rows.creature_guid().update(row);
                }
            }
            _ => forget(ctx, guid),
        }
    }
}

// silithus.cpp, npc_creeping_doomAI::DamageTaken. AddThreat defaults to zero.
fn doom_combatants(owner: u64, charmer: Option<u64>, attacker: Option<u64>) -> Option<(u64, u64)> {
    let controller = charmer.unwrap_or(owner);
    let attacker = attacker?;
    (controller != 0 && controller != attacker).then_some((controller, attacker))
}

pub(crate) fn damage_taken(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    attacker: Option<&WorldEntity>,
) {
    if unit.entry != 14761 || unit.is_player() {
        return;
    }
    let charmer = spell::charm::held(ctx, unit.guid).map(|c| c.charmer_guid);
    let Some((owner, enemy)) = doom_combatants(unit.owner_guid, charmer, attacker.map(|u| u.guid))
    else {
        return;
    };
    let Some(controller) = ctx.db.game_world_entity().guid().find(owner) else {
        return;
    };
    if controller.dead
        || !crate::helpers::in_same_partition(&controller, unit.map_id, unit.instance_id)
    {
        return;
    }
    if controller.is_player() {
        combat::enter_combat(ctx, owner);
        combat::enter_combat(ctx, enemy);
    } else {
        crate::threat::engage_without_threat(ctx, owner, enemy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creeping_doom_engages_the_charmer_or_owner_at_zero_threat() {
        assert_eq!(doom_combatants(3, None, Some(4)), Some((3, 4)));
        assert_eq!(doom_combatants(3, Some(5), Some(4)), Some((5, 4)));
        assert_eq!(doom_combatants(0, None, Some(4)), None);
        assert_eq!(doom_combatants(3, None, None), None);
        assert_eq!(doom_combatants(3, None, Some(3)), None);
    }

    #[test]
    fn ectoplasm_locks_the_first_element_and_ignores_other_schools() {
        for entry in [3640, 5776, 5777, 5778] {
            assert!(ectoplasm(entry));
        }
        for (school, form, immunity) in [
            (4, 7943, 7942),
            (8, 7945, 7941),
            (16, 7944, 7940),
            (32, 7946, 7743),
        ] {
            assert_eq!(evolution(school, false), Some([form, immunity]));
            assert_eq!(evolution(school, true), None);
            assert!(FORMS.contains(&form) && FORMS.contains(&immunity));
        }
        for school in [1, 2, 64] {
            assert_eq!(evolution(school, false), None);
        }
    }

    #[test]
    fn fourth_shackle_releases_every_rank_including_the_new_hit() {
        let hits = [(1, 9484), (2, 10955), (3, 9485), (4, 9484), (5, 9485)];
        assert!(release_shackles(&hits[..3]).is_empty());
        assert_eq!(release_shackles(&hits[..4]), &hits[..4]);
        assert_eq!(release_shackles(&hits), &hits);
    }

    #[test]
    fn both_maggots_notice_at_short_range_and_evade_beyond_forty() {
        assert_eq!(maggot_sight(16056), Some(1.5));
        assert_eq!(maggot_sight(16057), Some(1.5));
        assert_eq!(maggot_sight(16030), None);
        assert!(!beyond_leash(40.5f32.powi(2), 0.5));
        assert!(beyond_leash(40.51f32.powi(2), 0.5));
    }

    #[test]
    fn ball_lightning_retries_failures_and_resets_on_melee_contact() {
        let due = lightning_deadline(700, 500, true, || panic!());
        assert_eq!(due, 1700);
        assert_eq!(lightning_deadline(1699, due, false, || panic!()), due);
        assert_eq!(lightning_deadline(1700, due, false, || false), due);
        let next = lightning_deadline(1800, due, false, || true);
        assert_eq!(next, 3300);
        assert_eq!(lightning_deadline(next, next, false, || true), 4800);
    }
}
