//! Ruins Guardians and Temple Sentinels, vmangos kalimdor/silithus.
use super::ahnqiraj::cast;
use crate::spell::CreatureSpellStartMode::{Direct, Triggered};
use crate::{game_world_entity, world, WorldEntity};
use spacetimedb::{table, ReducerContext, Table};

const RUINS: u32 = 509;
const TEMPLE: u32 = 531;
const GUARDIAN: u32 = 15355;
const SENTINEL: u32 = 15264;
const ENRAGE: u32 = 8269;
const INIT_EXPLODE: u32 = 25698;
const POWERS: [u32; 9] = [2147, 9347, 2148, 13022, 19595, 25777, 2834, 21737, 812];

#[table(accessor = game_anubisath, name = "volatile_game_anubisath")]
pub struct Anubisath {
    #[primary_key]
    pub creature_guid: u64,
    /// Guardian's DamageTaken response or Sentinel's original power.
    pub spell: u32,
    pub buddies: Vec<u64>,
}
crate::outside_table_catalog!(game_anubisath);

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_anubisath().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.dead || !matches!(unit.entry, GUARDIAN | SENTINEL) {
        return;
    }
    let Some(row) = ctx.db.game_anubisath().creature_guid().find(unit.guid) else {
        return;
    };
    forget(ctx, unit.guid);
    if unit.entry == GUARDIAN {
        crate::spell::shed_auras(ctx, crate::spell::auras_on(ctx, unit.guid).collect());
    } else {
        crate::spell::spellbook::strip_spell_auras(ctx, unit.guid, &POWERS);
        for buddy in row.buddies {
            super::tick::respawn_corpse(ctx, buddy);
        }
    }
}

fn guardian_spells(reflect_fire: bool, enrage: bool) -> (u32, u32) {
    (
        if reflect_fire { 13022 } else { 19595 },
        if enrage { ENRAGE } else { INIT_EXPLODE },
    )
}

// Frenzy latches even on a refused cast. Later hits can start Explode again.
fn response(spell: &mut u32) -> Option<u32> {
    match *spell {
        ENRAGE => Some(std::mem::take(spell)),
        INIT_EXPLODE => Some(INIT_EXPLODE),
        _ => None,
    }
}

fn wounded(health: u32, max: u32) -> bool {
    u64::from(health) * 10 < u64::from(max)
}

pub(crate) fn damage_taken(ctx: &ReducerContext, unit: &mut WorldEntity) {
    // DamageTaken checks health before the incoming hit, even for a killing blow.
    if unit.entry != GUARDIAN
        || unit.map_id != RUINS
        || unit.instance_id == 0
        || !wounded(unit.health, unit.max_health)
    {
        return;
    }
    let rows = ctx.db.game_anubisath();
    let Some(mut row) = rows.creature_guid().find(unit.guid) else {
        return;
    };
    let Some(spell) = response(&mut row.spell) else {
        return;
    };
    if spell == ENRAGE {
        rows.creature_guid().update(row);
        cast(ctx, unit, ENRAGE, unit.target_guid, Direct);
        crate::encounter::dungeons::dialogue::say_by_guid(ctx, unit.guid, 10677);
    } else {
        // The imported aura itself triggers 25699 after six seconds.
        cast(ctx, unit, INIT_EXPLODE, unit.guid, Direct);
    }
    if let Some(fresh) = ctx.db.game_world_entity().guid().find(unit.guid) {
        *unit = fresh;
    }
}

// pickAbilityRandom scans forward from the roll, wrapping at the end.
fn pick_power(used: &mut [bool; 9], roll: u32) -> u32 {
    let start = roll as usize % POWERS.len();
    let index = (start..POWERS.len())
        .chain(0..start)
        .find(|&i| !used[i])
        .unwrap_or(0);
    used[index] = true;
    POWERS[index]
}

fn pack<'a>(
    first: &'a WorldEntity,
    peers: &'a [WorldEntity],
    distance_sq: impl Fn(&WorldEntity, &WorldEntity) -> f32,
) -> Vec<&'a WorldEntity> {
    let mut found = vec![first];
    let mut index = 0;
    while index < found.len() {
        for peer in peers {
            if peer.entry == SENTINEL
                && peer.map_id == TEMPLE
                && peer.instance_id == first.instance_id
                && !peer.dead
                && !found.iter().any(|member| member.guid == peer.guid)
                && distance_sq(found[index], peer) <= 90.0 * 90.0
            {
                found.push(peer);
            }
        }
        index += 1;
    }
    found[1..].sort_unstable_by_key(|member| member.guid);
    found
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity, victim: u64) {
    let rows = ctx.db.game_anubisath();
    match (unit.map_id, unit.entry) {
        (RUINS, GUARDIAN) => {
            if rows.creature_guid().find(unit.guid).is_some() {
                return;
            }
            let (reflection, spell) = guardian_spells(ctx.random(), ctx.random());
            rows.insert(Anubisath {
                creature_guid: unit.guid,
                spell,
                buddies: vec![],
            });
            cast(ctx, unit, reflection, unit.guid, Direct);
        }
        (TEMPLE, SENTINEL) => {
            if rows.creature_guid().find(unit.guid).is_none() {
                let peers: Vec<_> = ctx
                    .db
                    .game_world_entity()
                    .by_entry()
                    .filter(SENTINEL)
                    .filter(|peer| {
                        peer.instance_id == unit.instance_id
                            && rows.creature_guid().find(peer.guid).is_none()
                    })
                    .collect();
                let members = pack(unit, &peers, |a, b| world::distance_sq(ctx, a, b));
                let mut used = [false; 9];
                // Publish the whole pack before an assistant's nested Aggro.
                for member in &members {
                    rows.insert(Anubisath {
                        creature_guid: member.guid,
                        spell: pick_power(&mut used, ctx.random()),
                        buddies: members
                            .iter()
                            .map(|m| m.guid)
                            .filter(|&g| g != member.guid)
                            .collect(),
                    });
                }
                for buddy in &members[1..] {
                    if !buddy.in_combat() {
                        crate::combat::answer_creature_assistance(ctx, buddy.guid, victim);
                    }
                }
            }
            if let Some(row) = rows.creature_guid().find(unit.guid) {
                cast(ctx, unit, row.spell, unit.guid, Triggered);
                super::eventai::start_zone_combat(ctx, unit.guid);
            }
        }
        _ => {}
    }
}

fn transfer(
    unit: &WorldEntity,
    buddy: &WorldEntity,
    power: u32,
    mut fire: impl FnMut(&WorldEntity, u32, u64),
) -> bool {
    if buddy.dead
        || buddy.guid == unit.guid
        || buddy.entry != SENTINEL
        || buddy.map_id != TEMPLE
        || buddy.instance_id != unit.instance_id
    {
        return false;
    }
    fire(unit, 2400, buddy.guid);
    fire(unit, 26565, buddy.guid);
    fire(buddy, power, buddy.guid);
    true
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry != SENTINEL || !crate::instance::run_is_live(ctx, death.instance_id, TEMPLE) {
        return;
    }
    let Some(row) = ctx
        .db
        .game_anubisath()
        .creature_guid()
        .find(death.creature_guid)
    else {
        return;
    };
    let units = ctx.db.game_world_entity();
    let Some(unit) = units.guid().find(death.creature_guid) else {
        return;
    };
    let mut shared = false;
    for guid in row.buddies {
        if let Some(buddy) = units.guid().find(guid) {
            shared |= transfer(&unit, &buddy, row.spell, |caster, id, target| {
                cast(ctx, caster, id, target, Triggered)
            });
        }
    }
    if shared {
        use crate::encounter::dungeons::dialogue;
        dialogue::say(ctx, unit, dialogue::script(-1388101));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guardian_rolls_independently_and_checks_health_before_damage() {
        assert_eq!(guardian_spells(true, true), (13022, 8269));
        assert_eq!(guardian_spells(false, true), (19595, 8269));
        assert_eq!(guardian_spells(true, false), (13022, 25698));
        assert_eq!(guardian_spells(false, false), (19595, 25698));
        let mut frenzy = ENRAGE;
        assert_eq!(response(&mut frenzy), Some(8269));
        assert_eq!(response(&mut frenzy), None);
        let mut explode = INIT_EXPLODE;
        assert_eq!(response(&mut explode), Some(25698));
        assert_eq!(response(&mut explode), Some(25698));
        assert!(!wounded(10, 100));
        assert!(wounded(10, 101));
        assert!(!wounded(u32::MAX, u32::MAX));
    }

    fn sentinel(guid: u64) -> WorldEntity {
        let mut unit = WorldEntity::blank(guid, TEMPLE, 1, [0.0; 4]);
        unit.entry = SENTINEL;
        unit
    }

    #[test]
    fn sentinel_pack_expands_through_buddies_and_deals_distinct_powers() {
        let first = sentinel(1);
        let mut peers = [sentinel(3), sentinel(2), sentinel(4), sentinel(5)];
        peers[2].dead = true;
        peers[3].instance_id = 2;
        let members = pack(&first, &peers, |a, b| {
            (a.guid.abs_diff(b.guid) as f32 * 90.0).powi(2)
        });
        assert_eq!(
            members.iter().map(|u| u.guid).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        let mut used = [false; 9];
        assert_eq!(
            [8, 8, 0, 1].map(|roll| pick_power(&mut used, roll)),
            [812, 2147, 9347, 2148]
        );
    }

    #[test]
    fn sentinel_death_heals_only_survivors_and_they_cast_the_inherited_power() {
        let mut dead = sentinel(1);
        dead.dead = true;
        let mut peers = [sentinel(2), sentinel(3), sentinel(4), sentinel(5)];
        peers[1].dead = true;
        peers[2].instance_id = 2;
        let mut casts = Vec::new();
        for peer in &peers {
            transfer(&dead, peer, 9347, |caster, spell, target| {
                casts.push((caster.guid, spell, target))
            });
        }
        assert_eq!(
            casts,
            [
                (1, 2400, 2),
                (1, 26565, 2),
                (2, 9347, 2),
                (1, 2400, 5),
                (1, 26565, 5),
                (5, 9347, 5)
            ]
        );
    }
}
