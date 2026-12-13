use spacetimedb::{table, ReducerContext};

use crate::{game_creature_spawn, CreatureSpawn};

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
                    // A corpse waits for decay before this Core arms its respawn.
                    !crate::time::is_never(ctx, row.despawn_at)
                } else {
                    row.respawn_at > crate::time::now(ctx)
                }
            };
            (spawn.instance_id == 0 && spawns.guid().find(master).is_some_and(pending))
                || spawns.by_source_guid().filter(master).any(pending)
        },
    )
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
