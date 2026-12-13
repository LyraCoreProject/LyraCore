//! Lunar Festival launchers. Each summon owns one display, with offsets from the
//! original launcher even when an earlier effect moves its caster.
use super::eventai::mobility::game_creature_ai_summon_origin;
use crate::{game_world_entity, world::MoveClock};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

const ELUNE: u32 = 15918;

type Offset = [f32; 3];
const SINGLE: &[Offset] = &[[0., 0., 3.]];
const CLUSTER: &[Offset] = &[
    [0., 0., 8.],
    [3.5, -1., 5.],
    [0., 2., 5.],
    [0., 0., 2.],
    [-3.5, -1., 5.],
];
const LARGE: &[Offset] = &[
    [0., 0., 3.],
    [0., 3., 7.5],
    [5.25, -1.5, 7.5],
    [-5.25, -1.5, 7.5],
    [0., 0., 12.],
];

// NPC and spell IDs from npcs_special.cpp. The small white and yellow variants
// are reversed in creature_template relative to spell_template.
fn display(entry: u32) -> Option<(&'static [Offset], &'static [u32])> {
    Some(match entry {
        15872 => (CLUSTER, &[26357, 26303, 26302, 26300, 26301]),
        15873 => (CLUSTER, &[26360, 26308, 26307, 26306, 26305]),
        15874 => (CLUSTER, &[26358, 26312, 26311, 26310, 26309]),
        15875 => (CLUSTER, &[26359, 26316, 26315, 26314, 26313]),
        15876 => (CLUSTER, &[26361, 26320, 26319, 26318, 26317]),
        15877 => (CLUSTER, &[26362, 26324, 26323, 26322, 26321]),
        15879 => (SINGLE, &[26344]),
        15880 => (SINGLE, &[26345]),
        15881 => (SINGLE, &[26346]),
        15882 => (SINGLE, &[26347]),
        15883 => (SINGLE, &[26349]),
        15884 => (SINGLE, &[26348]),
        15885 => (SINGLE, &[26351]),
        15886 => (SINGLE, &[26352]),
        15887 => (SINGLE, &[26353]),
        15888 => (SINGLE, &[26354]),
        15889 => (SINGLE, &[26355]),
        15890 => (SINGLE, &[26356]),
        15911 => (LARGE, &[26487, 26486, 26485, 26484, 26483]),
        15912 => (LARGE, &[26495, 26494, 26493, 26492, 26491]),
        15913 => (LARGE, &[26500, 26499, 26498, 26497, 26496]),
        15914 => (LARGE, &[26505, 26504, 26503, 26502, 26501]),
        15915 => (LARGE, &[26510, 26509, 26508, 26507, 26506]),
        15916 => (LARGE, &[26515, 26514, 26513, 26512, 26511]),
        ELUNE => (LARGE, &[26487, 26509, 26508, 26484, 26483]),
        _ => return None,
    })
}

pub(super) fn on_spawn(ctx: &ReducerContext, guid: u64, entry: u32) {
    let Some((offsets, spells)) = display(entry) else {
        return;
    };
    let units = ctx.db.game_world_entity();
    let Some(origin) = units.guid().find(guid).filter(|unit| !unit.dead) else {
        return;
    };
    for (&[dx, dy, dz], &spell) in offsets.iter().zip(spells) {
        let Some(mut unit) = units.guid().find(guid).filter(|unit| !unit.dead) else {
            return;
        };
        unit.place(
            origin.x + dx,
            origin.y + dy,
            origin.z + dz,
            MoveClock::Unchanged,
        )
        .unexplored();
        unit.turn(0.);
        let unit = unit.update(ctx);
        super::leg::park_facing(ctx, &unit, 0.);
        cast(ctx, &unit, spell);
    }
    if entry == ELUNE {
        let at = crate::time::now(ctx) + TimeDuration::from_micros(3_000_000);
        ctx.db.game_lunar_fortune().insert(LunarFortune {
            id: 0,
            scheduled_at: crate::time::schedule_time(ctx, at),
            creature_guid: guid,
            life: super::current_life_seq(ctx, guid),
        });
    }
    if let Some(owner) = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(guid)
        .and_then(|row| units.guid().find(row.summoner_guid))
        .filter(|unit| unit.is_player())
    {
        crate::quest::on_creature_killed(
            ctx,
            owner.guid,
            if spells.len() == 1 { 15893 } else { 15894 },
        );
    }
}

fn cast(ctx: &ReducerContext, unit: &crate::WorldEntity, spell: u32) {
    if let Err(error) =
        crate::spell::cast_triggered(ctx, unit.guid, spell, unit.level as u8, unit.guid)
    {
        spacetimedb::log::warn!("festival spell {spell} failed: {error}");
    }
}

#[table(accessor = game_lunar_fortune, scheduled(grant_lunar_fortune))]
pub struct LunarFortune {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub creature_guid: u64,
    pub life: u64,
}

#[reducer]
pub fn grant_lunar_fortune(ctx: &ReducerContext, row: LunarFortune) {
    if !crate::time::scheduler_authorized(ctx)
        || super::current_life_seq(ctx, row.creature_guid) != row.life
    {
        return;
    }
    if let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.creature_guid)
        .filter(|unit| !unit.dead && unit.entry == ELUNE)
    {
        cast(ctx, &unit, 26522);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn festival_displays_cover_the_twenty_five_summons_once() {
        let mut counts = [0; 3];
        let mut children = std::collections::BTreeSet::new();
        for entry in 15870..=15920 {
            let Some((offsets, spells)) = display(entry) else {
                continue;
            };
            assert_eq!(offsets.len(), spells.len());
            let group = match entry {
                15879..=15890 => 0,
                15872..=15877 => 1,
                15911..=15916 | ELUNE => 2,
                _ => panic!("unexpected festival NPC {entry}"),
            };
            assert_eq!(offsets, [SINGLE, CLUSTER, LARGE][group]);
            counts[group] += 1;
            children.extend(spells.iter().copied());
        }
        assert_eq!(counts, [12, 6, 7]);
        assert_eq!(children.len(), 72);
        assert_eq!(display(15883).unwrap().1, &[26349]);
        assert_eq!(display(15884).unwrap().1, &[26348]);
        assert_eq!(
            display(ELUNE).unwrap().1,
            &[26487, 26509, 26508, 26484, 26483]
        );
    }
}
