//! Free at Last and Homeward Bound (thousand_needles.cpp).
use super::{
    eventai::{mobility::SummonDespawn, RelayFlagOperation},
    ignatz::Waypoint,
    presentation::apply_relay_unit_flags,
    SummonLocation,
};
use crate::{
    combat, encounter::dungeons::dialogue, game_creature_template, game_world_entity, WorldEntity,
};
use lyracore_shared::constants::unit_flags::IMMUNE_TO_NPC;
use spacetimedb::ReducerContext;

pub(super) const LAKOTA: u32 = 10646;
pub(super) const PAOKA: u32 = 10427;

// script_waypoint by pointid, including Pao'ka's two stops at the same position.
const LAKOTA_PATH: [Waypoint; 46] = [
    ((-4792.4, -2137.78, 82.423), 0),
    ((-4813.51, -2141.54, 80.774), 0),
    ((-4828.63, -2154.31, 82.074), 0),
    ((-4833.77, -2149.18, 81.676), 0),
    ((-4846.42, -2136.05, 77.871), 0),
    ((-4865.08, -2116.55, 76.483), 0),
    ((-4888.43, -2090.73, 80.907), 0),
    ((-4893.07, -2085.47, 82.094), 0),
    ((-4907.26, -2074.93, 84.437), 5000),
    ((-4899.9, -2062.14, 83.78), 0),
    ((-4897.76, -2056.52, 84.184), 0),
    ((-4888.33, -2033.18, 83.654), 0),
    ((-4876.34, -2003.92, 90.887), 0),
    ((-4872.23, -1994.17, 91.513), 0),
    ((-4879.57, -1976.99, 92.185), 5000),
    ((-4879.05, -1964.35, 92.001), 0),
    ((-4874.72, -1956.94, 90.737), 0),
    ((-4869.47, -1952.61, 89.206), 0),
    ((-4842.47, -1929.0, 84.147), 0),
    ((-4804.44, -1897.3, 89.362), 0),
    ((-4798.07, -1892.38, 89.368), 0),
    ((-4779.45, -1882.76, 90.169), 5000),
    ((-4762.08, -1866.53, 89.481), 0),
    ((-4766.27, -1861.87, 87.847), 0),
    ((-4782.93, -1852.17, 78.354), 0),
    ((-4793.61, -1850.96, 77.658), 0),
    ((-4803.32, -1855.1, 78.958), 0),
    ((-4807.97, -1854.5, 77.743), 0),
    ((-4837.21, -1848.49, 64.488), 0),
    ((-4884.62, -1840.4, 56.219), 0),
    ((-4889.71, -1839.62, 54.417), 0),
    ((-4893.9, -1843.69, 53.012), 0),
    ((-4903.14, -1872.38, 32.266), 0),
    ((-4910.94, -1879.86, 29.94), 0),
    ((-4920.05, -1880.94, 30.597), 0),
    ((-4924.46, -1881.45, 29.292), 0),
    ((-4966.12, -1886.03, 10.977), 0),
    ((-4999.37, -1890.85, 4.43), 0),
    ((-5007.27, -1891.67, 2.771), 0),
    ((-5013.33, -1879.59, -1.947), 0),
    ((-5023.33, -1855.96, -17.103), 0),
    ((-5038.51, -1825.99, -35.821), 0),
    ((-5048.73, -1809.8, -46.457), 0),
    ((-5053.19, -1791.68, -57.186), 0),
    ((-5062.09, -1794.4, -56.515), 0),
    ((-5052.66, -1797.04, -54.734), 5000),
];

const PAOKA_PATH: [Waypoint; 28] = [
    ((-5185.46, -1185.93, 45.951), 0),
    ((-5184.88, -1154.21, 45.035), 0),
    ((-5175.88, -1126.53, 43.701), 0),
    ((-5138.65, -1111.87, 44.024), 0),
    ((-5134.73, -1104.8, 47.365), 0),
    ((-5129.68, -1097.88, 49.449), 2500),
    ((-5125.3, -1080.57, 47.033), 0),
    ((-5146.67, -1053.69, 28.415), 0),
    ((-5147.46, -1027.54, 13.818), 0),
    ((-5139.24, -1018.89, 8.22), 0),
    ((-5121.17, -1013.13, -0.619), 0),
    ((-5091.92, -1014.21, -4.902), 0),
    ((-5069.24, -994.299, -4.631), 0),
    ((-5059.98, -944.112, -5.377), 0),
    ((-5013.55, -906.184, -5.49), 0),
    ((-4992.46, -920.983, -4.98), 5000),
    ((-4976.35, -1003.0, -5.38), 0),
    ((-4958.48, -1033.19, -5.433), 0),
    ((-4953.35, -1052.21, -10.836), 0),
    ((-4937.45, -1056.35, -22.139), 0),
    ((-4908.46, -1050.43, -33.458), 0),
    ((-4905.53, -1056.89, -33.722), 0),
    ((-4920.83, -1073.28, -45.515), 0),
    ((-4933.37, -1082.7, -50.186), 0),
    ((-4935.31, -1092.35, -52.785), 0),
    ((-4929.55, -1101.27, -50.637), 0),
    ((-4920.68, -1100.03, -51.944), 10000),
    ((-4920.68, -1100.03, -51.944), 0),
];

pub(super) struct Escort {
    pub path: &'static [Waypoint],
    pub faction: u32,
    start: u32,
}

pub(super) fn escort(entry: u32, quest: u32) -> Option<Escort> {
    match (entry, quest) {
        (LAKOTA, 4904) => Some(Escort {
            path: &LAKOTA_PATH,
            faction: 33,
            start: 5926,
        }),
        (PAOKA, 4770) => Some(Escort {
            path: &PAOKA_PATH,
            faction: 232,
            start: 5648,
        }),
        _ => None,
    }
}

impl Escort {
    pub(super) fn start(&self, ctx: &ReducerContext, unit: WorldEntity, player: u64) {
        let _ = apply_relay_unit_flags(ctx, unit.guid, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
        dialogue::say_to(ctx, unit, self.start, player);
    }
}

#[derive(Debug, PartialEq)]
enum Stop {
    Ambush(u32, u32, &'static [(f32, f32, f32)]),
    Say(u32),
    Credit(Option<u32>),
}

fn stop(entry: u32, point: u8) -> Option<Stop> {
    const BANDITS: [(f32, f32, f32); 6] = [
        (-4905.4795, -2062.7327, 84.352),
        (-4915.201, -2073.5283, 84.733),
        (-4878.8833, -1986.9479, 91.966),
        (-4877.504, -1966.1134, 91.859),
        (-4767.9854, -1873.1692, 90.192),
        (-4788.8613, -1888.0078, 89.888),
    ];
    const WYVERNS: [(f32, f32, f32); 3] = [
        (-4990.606, -906.057, -5.343),
        (-4970.241, -927.378, -4.951),
        (-4985.364, -952.528, -5.199),
    ];
    match (entry, point) {
        (LAKOTA, 8) => Some(Stop::Ambush(5927, 10758, &BANDITS[..2])),
        (LAKOTA, 14) => Some(Stop::Ambush(5928, 10758, &BANDITS[2..4])),
        (LAKOTA, 21) => Some(Stop::Ambush(5929, 10758, &BANDITS[4..])),
        (LAKOTA, 45) => Some(Stop::Credit(Some(5930))),
        (PAOKA, 15) => Some(Stop::Ambush(5654, 4107, &WYVERNS)),
        (PAOKA, 26) => Some(Stop::Say(5683)),
        (PAOKA, 27) => Some(Stop::Credit(None)),
        _ => None,
    }
}

pub(super) fn reached(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    point: u8,
    player: u64,
    quest: u32,
) {
    match stop(unit.entry, point) {
        Some(Stop::Ambush(text, entry, positions)) => {
            dialogue::say_by_guid(ctx, unit.guid, text);
            let at = crate::world::position(ctx, unit);
            let detection = ctx
                .db
                .game_creature_template()
                .entry()
                .find(entry)
                .filter(|t| {
                    t.attacks_on_sight()
                        && t.traits & lyracore_shared::constants::creature_traits::NO_PROXIMITY == 0
                })
                .map(|t| t.detection_range());
            for &(x, y, z) in positions {
                let location = SummonLocation {
                    x,
                    y,
                    z,
                    orientation: 0.,
                    lifetime_ms: 20_000,
                    despawn: SummonDespawn::TimedOrDead,
                };
                let guid = match super::place_temporary_summon(ctx, unit, entry, location) {
                    Ok(guid) => guid,
                    Err(error) => {
                        spacetimedb::log::warn!("Escort ambush {entry}: {error}");
                        continue;
                    }
                };
                // The normal proximity scan only considers players and their pets.
                // The script summons without AttackStart, so respect the sight radius.
                if let Some((range, attacker)) =
                    detection.zip(ctx.db.game_world_entity().guid().find(guid))
                {
                    let radius = super::aggro_radius(attacker.level, unit.level, range, 0.);
                    let eye = crate::world::position(ctx, &attacker);
                    if eye.dist_sq(&at) <= radius * radius
                        && combat::is_hostile_target(ctx, &attacker, unit)
                        && crate::nav::has_los(
                            ctx,
                            unit.map_id,
                            unit.instance_id,
                            (eye.x, eye.y, eye.z),
                            (at.x, at.y, at.z),
                        )
                    {
                        combat::arm_creature_engagement(ctx, guid, unit.guid, false);
                    }
                }
            }
        }
        Some(Stop::Say(text)) => dialogue::say_by_guid(ctx, unit.guid, text),
        Some(Stop::Credit(line)) => {
            if let Some(text) = line {
                dialogue::say_by_guid(ctx, unit.guid, text);
            }
            crate::quest::group_event_happened(ctx, player, unit, quest);
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lakota_meets_three_pairs_before_free_at_last_credit() {
        assert!(escort(LAKOTA, 4770).is_none());
        let route = escort(LAKOTA, 4904).unwrap();
        assert_eq!((route.faction, route.start), (33, 5926));
        for point in 0..45 {
            match stop(LAKOTA, point) {
                Some(Stop::Ambush(line, 10758, pair)) => {
                    assert_eq!(pair.len(), 2);
                    assert_eq!(route.path[usize::from(point)].1, 5000);
                    assert!([(8, 5927), (14, 5928), (21, 5929)].contains(&(point, line)));
                }
                None if !matches!(point, 8 | 14 | 21) => {}
                other => panic!("unexpected stop {point}: {other:?}"),
            }
        }
        assert_eq!(stop(LAKOTA, 45), Some(Stop::Credit(Some(5930))));
        assert_eq!(route.path[45].1, 5000);
    }

    #[test]
    fn paoka_waits_after_the_farewell_before_homeward_credit() {
        assert!(escort(PAOKA, 4904).is_none());
        let route = escort(PAOKA, 4770).unwrap();
        assert_eq!((route.faction, route.start), (232, 5648));
        assert!(matches!(
            stop(PAOKA, 15),
            Some(Stop::Ambush(5654, 4107, [_, _, _]))
        ));
        assert_eq!(route.path[15].1, 5000);
        assert_eq!(stop(PAOKA, 26), Some(Stop::Say(5683)));
        assert_eq!(route.path[26], (route.path[27].0, 10_000));
        assert_eq!(stop(PAOKA, 27), Some(Stop::Credit(None)));
    }
}
