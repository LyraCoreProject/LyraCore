use spacetimedb::{table, ReducerContext, Timestamp};

use super::tick::game_creature_corpse_timer;

use crate::{
    game_creature_spawn, game_melee_attack, game_world_entity, CreatureSpawn, WorldEntity,
};

/// Map-wide creature_linking and creature_linking_template dependencies, keyed by
/// the authored spawn so Instance and population copies share the same rules.
#[table(accessor = game_creature_spawn_link)]
pub struct CreatureSpawnLink {
    #[primary_key]
    pub source_guid: u64,
    pub master_guid: u64,
    pub requires_ready: bool,
}

crate::outside_table_catalog!(game_creature_spawn_link);

/// The aggro bits of a map-wide creature_linking row, keyed by the authored follower spawn.
#[table(
    accessor = game_creature_aggro_link,
    index(accessor = by_master, btree(columns = [master_guid]))
)]
pub struct CreatureAggroLink {
    #[primary_key]
    pub source_guid: u64,
    pub master_guid: u64,
    /// FLAG_AGGRO_ON_AGGRO: the follower takes the enemy its master aggroes on.
    pub on_master_aggro: bool,
    /// FLAG_TO_AGGRO_ON_AGGRO: the master takes the enemy its follower aggroes on.
    pub to_master_on_aggro: bool,
}

crate::outside_table_catalog!(game_creature_aggro_link);

/// What a linked creature does when its link partner aggroes, from vmangos
/// `CreatureLinkingHolder::ProcessSlave` and `Creature::EnterCombatWithTarget`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinkedAggro {
    /// `AttackStart`: the partner had no victim and takes the enemy as one.
    Attack,
    /// `SetInCombatWith` or `AddThreat`: the partner keeps its victim and joins the fight.
    JoinFight,
    Nothing,
}

fn linked_aggro(
    partner: &WorldEntity,
    has_victim: bool,
    enemy: u64,
    in_combat: bool,
) -> LinkedAggro {
    if partner.dead || partner.has_character_owner() || partner.guid == enemy {
        LinkedAggro::Nothing
    } else if has_victim || in_combat {
        LinkedAggro::JoinFight
    } else {
        LinkedAggro::Attack
    }
}

/// vmangos `DoCreatureLinkingEvent(LINKING_EVENT_AGGRO)`: a creature that aggroes on `enemy`
/// sends its linked followers and, by a reverse link, its master after the enemy. Links name
/// authored spawns; each Instance's copies answer only within that Instance.
pub(crate) fn aggro_linked(ctx: &ReducerContext, creature_guid: u64, enemy_guid: u64) {
    let Some(spawn) = ctx.db.game_creature_spawn().guid().find(creature_guid) else {
        return;
    };
    let entities = ctx.db.game_world_entity();
    if !entities
        .guid()
        .find(creature_guid)
        .is_some_and(|creature| !creature.has_character_owner())
    {
        return;
    }
    let source = super::source_of(&spawn);
    let links = ctx.db.game_creature_aggro_link();
    let followers: Vec<u64> = links
        .by_master()
        .filter(&source)
        .filter(|link| link.on_master_aggro)
        .map(|link| link.source_guid)
        .collect();
    let master = links
        .source_guid()
        .find(source)
        .filter(|link| link.to_master_on_aggro)
        .map(|link| link.master_guid);
    for partner in followers.into_iter().chain(master) {
        for guid in live_copies(ctx, partner, spawn.instance_id) {
            if guid == creature_guid {
                continue;
            }
            let Some(unit) = entities.guid().find(guid) else {
                continue;
            };
            let victim = ctx
                .db
                .game_melee_attack()
                .attacker_guid()
                .find(guid)
                .map(|attack| attack.target_guid);
            let in_combat =
                unit.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0;
            match linked_aggro(&unit, victim.is_some(), enemy_guid, in_combat) {
                LinkedAggro::Attack => crate::combat::answer_creature_help(ctx, guid, enemy_guid),
                LinkedAggro::JoinFight if victim != Some(enemy_guid) => {
                    crate::threat::engage_without_threat(ctx, guid, enemy_guid)
                }
                LinkedAggro::JoinFight | LinkedAggro::Nothing => {}
            }
        }
    }
}

/// The copies of authored spawn `source` in `instance_id`.
fn live_copies(ctx: &ReducerContext, source: u64, instance_id: u64) -> Vec<u64> {
    let spawns = ctx.db.game_creature_spawn();
    spawns
        .guid()
        .find(source)
        .filter(|row| row.instance_id == instance_id)
        .into_iter()
        .chain(
            spawns
                .by_source_guid()
                .filter(source)
                .filter(|row| row.instance_id == instance_id),
        )
        .map(|row| row.guid)
        .collect()
}

/// CreatureLinkingHolder::IsRespawnReady checks persistent respawn state, even
/// when no live master has been loaded. A missing copy has no pending respawn.
pub(crate) fn can_spawn(ctx: &ReducerContext, spawn: &CreatureSpawn) -> bool {
    if crate::encounter::dungeons::uldaman::annora_blocked(ctx, spawn) {
        return false;
    }
    let spawns = ctx.db.game_creature_spawn();
    allows(
        super::source_of(spawn),
        |source| ctx.db.game_creature_spawn_link().source_guid().find(source),
        |master| {
            let pending = |row: CreatureSpawn| {
                if row.instance_id != spawn.instance_id {
                    return false;
                }
                if crate::time::is_never(ctx, row.respawn_at) {
                    !crate::time::is_never(ctx, row.despawn_at)
                        && corpse_blocks_link(
                            crate::time::now(ctx),
                            ctx.db
                                .game_creature_corpse_timer()
                                .creature_guid()
                                .find(row.guid)
                                .map(|timer| timer.respawn_at),
                        )
                } else {
                    row.respawn_at > crate::time::now(ctx)
                }
            };
            (spawn.instance_id == 0 && spawns.guid().find(master).is_some_and(pending))
                || spawns.by_source_guid().filter(master).any(pending)
        },
    )
}

// Loot can hold the corpse past its respawn time. Only legacy corpses with
// no recorded roll have to wait for decay to determine their deadline.
fn corpse_blocks_link(now: Timestamp, respawn_at: Option<Timestamp>) -> bool {
    respawn_at.is_none_or(|deadline| deadline > now)
}

fn allows(
    mut source: u64,
    link: impl Fn(u64) -> Option<CreatureSpawnLink>,
    pending: impl Fn(u64) -> bool,
) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    let mut required = true;
    while let Some(edge) = link(source) {
        if !seen.insert(source) {
            return false;
        }
        // An inverse link negates the master's entire readiness check.
        required = required == edge.requires_ready;
        source = edge.master_guid;
        if pending(source) {
            return !required;
        }
    }
    required
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_master_held_for_loot_releases_its_follower_at_the_respawn_deadline() {
        let deadline = Timestamp::from_micros_since_unix_epoch(60_000_000);
        let before = Timestamp::UNIX_EPOCH;
        assert!(corpse_blocks_link(before, Some(deadline)));
        assert!(!corpse_blocks_link(deadline, Some(deadline)));
        assert!(!corpse_blocks_link(deadline, Some(before)));
        assert!(corpse_blocks_link(deadline, None));
    }

    #[test]
    fn a_ready_master_must_also_pass_its_own_spawn_gate() {
        let link = |source_guid| {
            Some(CreatureSpawnLink {
                source_guid,
                master_guid: match source_guid {
                    88079 => 88100,
                    88100 => 42,
                    7 => 88079,
                    _ => return None,
                },
                requires_ready: source_guid != 7,
            })
        };
        assert!(allows(88079, link, |_| false));
        assert!(!allows(7, link, |_| false));
        for waiting in [88100, 42] {
            assert!(!allows(88079, link, |master| master == waiting));
            assert!(allows(7, link, |master| master == waiting));
        }
    }

    #[test]
    fn a_linked_partner_attacks_when_idle_and_joins_the_fight_when_busy() {
        let partner = crate::helpers::tests::entity(16239, 33, 1, 0, 0);
        let enemy = 7;
        assert_eq!(
            linked_aggro(&partner, false, enemy, false),
            LinkedAggro::Attack
        );
        assert_eq!(
            linked_aggro(&partner, true, enemy, true),
            LinkedAggro::JoinFight
        );
        assert_eq!(
            linked_aggro(&partner, false, enemy, true),
            LinkedAggro::JoinFight
        );
        let dead = WorldEntity {
            dead: true,
            ..crate::helpers::tests::entity(16239, 33, 1, 0, 0)
        };
        assert_eq!(
            linked_aggro(&dead, false, enemy, false),
            LinkedAggro::Nothing
        );
        assert_eq!(
            linked_aggro(&partner, false, partner.guid, false),
            LinkedAggro::Nothing
        );
    }

    #[test]
    fn cyclic_spawn_links_cannot_loop_or_admit_a_follower() {
        assert!(!allows(
            1,
            |source_guid| Some(CreatureSpawnLink {
                source_guid,
                master_guid: 3 - source_guid,
                requires_ready: false,
            }),
            |_| false
        ));
    }
}
