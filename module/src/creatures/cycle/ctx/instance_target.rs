//! Creature keys from each vmangos instance script's GetData64 and OnCreatureCreate.
//! A key is local to its map. Only the scripts that use NPC entries as keys accept them.

use crate::WorldEntity;

fn creature_entry(map: u32, key: u32) -> Option<u32> {
    Some(match (map, key) {
        (43, 6) => 3679,    // Wailing Caverns, Naralex
        (48, 5) => 4832,    // Blackfathom Deeps, Kelris
        (70, 11) => 2748,   // Uldaman, Archaedas
        (90, 7897) => key,  // Gnomeregan
        (109, 8580) => key, // Sunken Temple, Atal'alarion
        // Scarlet Monastery
        (189, 2) => 3976,
        (189, 3) => 3977,
        (189, 5) => 3981,
        (209, 7267 | 7271 | 7604..=7608) => key, // Zul'Farrak
        (229, 10162 | 10299 | 10339 | 10363 | 10429 | 10430) => key, // Blackrock Spire
        // Blackrock Depths
        (230, 11) => 9019,
        (230, 12) => 8929,
        (230, 13) => 9502,
        (230, 14..=20) => 9034 + (key - 14), // Haterel through Doperel
        (230, 35) => 9503,
        (230, 36) => 9500,
        (230, 37) => 9499,
        (230, 9677 | 9678 | 9680 | 9681 | 10096) => key,
        // Scholomance
        (289, 16) => 10432,
        (289, 17) => 10433,
        // Zul'Gurub
        (309, 13) => 11380,
        (309, 14) => 11347,
        (309, 15) => 14509,
        (309, 16) => 11348,
        (309, 17) => 14834,
        (309, 18) => 15114,
        // Stratholme
        (329, 10) => 10440,
        (329, 11) => 16100,
        (329, 10812) => key,
        (349, 13716) => key, // Maraudon
        // Molten Core
        (409, 11) => 12098,
        (409, 12) => 11988,
        (409, 13) => 12057,
        (409, 14) => 12018,
        (429, 11486 | 11496 | 11501 | 14323 | 14324) => key, // Dire Maul
        // Blackwing Lair
        (469, 0) => 12435,
        (469, 1) => 13020,
        (469, 2) => 12017,
        (469, 3) => 11983,
        (469, 4) => 14601,
        (469, 5) => 11981,
        (469, 6) => 14020,
        (469, 7) => 10162,
        (469, 8) => 11583,
        (469, 9) => 12557,
        (469, 10) => 14453,
        // Ruins of Ahn'Qiraj
        (509, 0) => 15348,
        (509, 1) => 15341,
        (509, 2) => 15370,
        (509, 3) => 15369,
        (509, 4) => 15340,
        (509, 5) => 15339,
        (509, 6) => 15471,
        (509, 7) => 15391,
        (509, 8) => 15392,
        (509, 9) => 15389,
        (509, 10) => 15390,
        (509, 11) => 15386,
        (509, 12) => 15388,
        (509, 13) => 15385,
        _ => return None,
    })
}

pub(in crate::creatures) fn resolve<I: Iterator<Item = WorldEntity>>(
    caster: &WorldEntity,
    key: u32,
    by_entry: impl FnOnce(u32) -> I,
) -> Option<u64> {
    if caster.instance_id == 0 {
        return None;
    }
    let entry = creature_entry(caster.map_id, key)?;
    let mut matches = by_entry(entry).filter(|unit| {
        crate::helpers::in_same_partition(unit, caster.map_id, caster.instance_id)
            && lyracore_shared::guid::is_creature(unit.guid)
    });
    // The index has no creation order. Never substitute an arbitrary copy for a stored GUID.
    let guid = matches.next()?.guid;
    matches.next().is_none().then_some(guid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::guid::creature;

    #[test]
    fn instance_keys_are_local_to_the_map_and_can_be_zero() {
        assert_eq!(creature_entry(230, 11), Some(9019));
        assert_eq!(creature_entry(409, 11), Some(12098));
        assert_eq!(creature_entry(469, 0), Some(12435));
        assert_eq!(creature_entry(509, 0), Some(15348));
        assert_eq!(creature_entry(209, 7607), Some(7607));
        assert_eq!(creature_entry(409, 12098), None);
        assert_eq!(creature_entry(189, 2), Some(3976)); // Mograine
        assert_eq!(creature_entry(189, 4), None); // Whitemane's door
        assert_eq!(creature_entry(533, 11), None);
    }

    #[test]
    fn an_instance_slot_requires_one_matching_creature_in_the_casters_partition() {
        let caster = WorldEntity::blank(creature(1, 1), 409, 2, [0.; 4]);
        let unit = |id, map, run| WorldEntity::blank(creature(12098, id), map, run, [0.; 4]);
        let target = resolve(&caster, 11, |entry| {
            assert_eq!(entry, 12098);
            [
                unit(2, 409, 3),
                unit(3, 230, 2),
                WorldEntity::blank(4, 409, 2, [0.; 4]),
                unit(5, 409, 2),
            ]
            .into_iter()
        });
        assert_eq!(target, Some(creature(12098, 5)));
        assert_eq!(resolve(&caster, 11, |_| std::iter::empty()), None);
        let copies = [unit(5, 409, 2), unit(6, 409, 2)];
        assert_eq!(resolve(&caster, 11, |_| copies.into_iter()), None);

        let outside = WorldEntity::blank(creature(1, 1), 409, 0, [0.; 4]);
        assert_eq!(
            resolve(&outside, 11, |_| std::iter::once(unit(5, 409, 0))),
            None
        );
    }
}
