//! OutdoorPvPSI runs on Kalimdor. Both teams share one race to the resource target.
use lyracore_shared::faction::{team_for_race, TEAM_ALLIANCE, TEAM_HORDE};
use spacetimedb::{table, ReducerContext, Table};

use crate::native::{battleground::world_state, game_native_player};
use crate::saved_variable::{game_saved_variable, SavedVariable};
use crate::{
    game_area_trigger, game_gameobject, game_world_entity, gameobject, spell, WorldEntity,
};

pub(crate) const CARRY: u32 = 29519;
pub(crate) const DROP: u32 = 29533;
const FAVOR: u32 = 30754;
const ZONES: [u32; 3] = [1377, 3428, 3429];
const SCORE_IDS: [u32; 3] = [2313, 2314, 2317];

#[table(accessor = game_silithyst_control)]
pub struct SilithystControl {
    #[primary_key]
    pub map_id: u32,
    pub team: u32,
}

crate::outside_table_catalog!(game_silithyst_control);

struct Side {
    team: u32,
    collector: u32,
    credit: u32,
    flag: u32,
    announcer: u32,
    victory: (u32, &'static str),
    lines: [u32; 4],
    bags: &'static [u64],
}

const SIDES: [Side; 2] = [
    Side {
        team: TEAM_ALLIANCE,
        collector: 4162,
        credit: 17090,
        flag: 29894,
        announcer: 17080,
        victory: (10050, "The Alliance has collected 200 silithyst!"),
        lines: [13479, 13480, 13481, 13470],
        bags: &[
            9496, 9497, 9498, 9499, 9500, 9501, 9502, 9503, 9504, 9507, 9508,
        ],
    },
    Side {
        team: TEAM_HORDE,
        collector: 4168,
        credit: 18199,
        flag: 29895,
        announcer: 17079,
        victory: (10049, "The Horde has collected 200 silithyst!"),
        lines: [13476, 13477, 13478, 13469],
        bags: &[
            13566, 13567, 13568, 13582, 13583, 13584, 13585, 13587, 13588, 13589, 13590, 13591,
        ],
    },
];

// OutdoorPvPSI selects one realm DBC locale for everyone in the zone.
fn victory_text(faction: &Side, setting: impl Fn(&str) -> Option<String>) -> String {
    let (id, default) = faction.victory;
    let locale = setting("DBC.Locale").and_then(|value| value.parse::<usize>().ok());
    let locales = [
        "enUS", "koKR", "frFR", "deDE", "zhCN", "zhTW", "esES", "esMX",
    ];
    locale
        .and_then(|index| locales.get(index))
        .and_then(|locale| setting(&format!("mangos_string.{id}.{locale}")))
        .filter(|text| !text.is_empty() && text.len() <= 2047 && !text.contains('\0'))
        .unwrap_or_else(|| default.to_owned())
}

fn side(race: u8) -> usize {
    usize::from(team_for_race(race) == TEAM_HORDE)
}

fn cast(ctx: &ReducerContext, player: &WorldEntity, id: u32) {
    if let Err(error) = spell::cast_triggered(ctx, player.guid, id, player.level as u8, player.guid)
    {
        spacetimedb::log::warn!("Silithyst spell {id} failed for {}: {error}", player.guid);
    }
}

fn carrier(ctx: &ReducerContext, guid: u64) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|p| p.is_player() && p.zone_id == 1377)
}

pub(crate) fn flag_changed(ctx: &ReducerContext, guid: u64, applied: bool) {
    if let Some(player) = carrier(ctx, guid) {
        let flag = SIDES[side(player.race())].flag;
        if applied {
            cast(ctx, &player, flag);
        } else {
            spell::strip_spell_auras(ctx, guid, &[flag]);
        }
    }
}

fn within_collector(delta: [f32; 3], radius: f32) -> bool {
    let [x, y, z] = delta;
    x * x + y * y + z * z < (5.0 + radius).powi(2)
}

pub(crate) fn drop_resource(ctx: &ReducerContext, guid: u64) {
    let Some(player) = carrier(ctx, guid).filter(|p| p.map_id == 1) else {
        return;
    };
    let collector = SIDES[side(player.race())].collector;
    if let Some(at) = ctx.db.game_area_trigger().id().find(collector) {
        let pos = crate::world::position(ctx, &player);
        if within_collector(
            [pos.x - at.x, pos.y - at.y, pos.z - at.z],
            crate::combat::reach::bounding_radius(ctx, &player),
        ) {
            return;
        }
    }
    cast(ctx, &player, DROP);
}

pub(crate) fn place_mound(ctx: &ReducerContext, guid: u64, duration_ms: u32) -> Option<u64> {
    let player = ctx.db.game_world_entity().guid().find(guid)?;
    let mound = gameobject::script::ObjectSummon {
        entry: 181597,
        seconds: duration_ms / 1000,
        x_bits: 0,
        y_bits: 0,
        z_bits: 0,
        orientation_bits: 0,
    };
    // EffectSummonObjectWild leaves the mound in the world when its caster logs out.
    let at = crate::world::position(ctx, &player);
    match mound.place_at(ctx, (player.map_id, player.instance_id), at, 0, [0.0; 4]) {
        Ok(go) => Some(gameobject::script::client_id(ctx, &go)),
        Err(error) => {
            spacetimedb::log::warn!("Silithyst mound failed: {error}");
            None
        }
    }
}

/// SetupZoneScript restores only the resource target on a new world runtime.
pub(crate) fn reset(ctx: &ReducerContext) {
    ctx.db.game_silithyst_control().map_id().delete(1);
    for (side, variable_id) in SIDES.iter().zip(SCORE_IDS) {
        if crate::saved_variable::get(ctx, variable_id) != 0 {
            SavedVariable {
                variable_id,
                value: 0,
            }
            .save(ctx);
        }
        dust_bags(ctx, side, 0);
    }
}

fn scores(ctx: &ReducerContext) -> [u32; 3] {
    SCORE_IDS.map(|id| {
        ctx.db
            .game_saved_variable()
            .variable_id()
            .find(id)
            .map_or(if id == 2317 { 200 } else { 0 }, |row| row.value)
    })
}

fn states(values: [u32; 3]) -> impl Iterator<Item = (u32, i32)> {
    SCORE_IDS.into_iter().zip(values.map(|v| v as i32))
}

pub(crate) fn initial(ctx: &ReducerContext, player: &WorldEntity, out: &mut Vec<(u32, i32)>) {
    if player.map_id == 1 && ZONES.contains(&player.zone_id) {
        out.extend(states(scores(ctx)));
    }
}

pub(crate) fn enter(ctx: &ReducerContext, player: &WorldEntity) {
    if player.map_id == 1
        && ZONES.contains(&player.zone_id)
        && ctx
            .db
            .game_silithyst_control()
            .map_id()
            .find(1)
            .is_some_and(|control| control.team == team_for_race(player.race()))
    {
        cast(ctx, player, FAVOR);
    }
}

pub(crate) fn leave(ctx: &ReducerContext, guid: u64, zone: u32) {
    if ZONES.contains(&zone) {
        for id in SCORE_IDS {
            world_state(ctx, guid, id, 0);
        }
    }
}

fn deliver(values: &mut [u32; 3], index: usize) -> (Option<u32>, bool) {
    let target = values[2];
    let count = values[index].saturating_add(1);
    let line = [target / 4, target / 2, target - target / 4, target]
        .iter()
        .position(|&threshold| count == threshold)
        .map(|i| SIDES[index].lines[i]);
    let won = count >= target;
    if won {
        *values = [0, 0, target];
    } else {
        values[index] = count;
    }
    (line, won)
}

fn announce(ctx: &ReducerContext, player: &WorldEntity, entry: u32, text: u32) {
    let origin = crate::world::position(ctx, player);
    let nearest = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .filter(|npc| {
            !npc.dead && npc.map_id == player.map_id && npc.instance_id == player.instance_id
        })
        .filter_map(|npc| {
            let distance = origin.dist_sq(&crate::world::position(ctx, &npc));
            // MAX_VISIBILITY_DISTANCE is one map grid.
            let range = 1600.0 / 3.0
                + crate::combat::reach::bounding_radius(ctx, player)
                + crate::combat::reach::bounding_radius(ctx, &npc);
            (distance < range * range).then_some((distance, npc))
        })
        .min_by(|(a, left), (b, right)| a.total_cmp(b).then_with(|| left.guid.cmp(&right.guid)));
    if let Some((_, npc)) = nearest {
        gameobject::named_use::say(ctx, npc, text);
    }
}

fn dust_bags(ctx: &ReducerContext, side: &Side, count: u32) {
    let mut needed = count / 15;
    for &spawn in side.bags {
        let guid = gameobject::gameobject_guid(spawn);
        let Some(bag) = ctx
            .db
            .game_gameobject()
            .guid()
            .find(guid)
            .filter(|go| go.template_entry == 181962 && go.map_id == 1)
        else {
            continue;
        };
        if count == 0 {
            gameobject::show_for_events(ctx, guid, false);
        } else if needed > 0 {
            if bag.despawned {
                gameobject::load_from_script(ctx, guid, bag);
                if ctx
                    .db
                    .game_gameobject()
                    .guid()
                    .find(guid)
                    .is_none_or(|go| go.despawned)
                {
                    continue;
                }
            }
            needed -= 1;
            if needed == 0 {
                break;
            }
        }
    }
}

pub(crate) fn collect(ctx: &ReducerContext, player: &WorldEntity, trigger: u32) -> bool {
    if !matches!(trigger, 4162 | 4168)
        || player.map_id != 1
        || !ZONES.contains(&player.zone_id)
        || !spell::has_aura(ctx, player.guid, CARRY)
    {
        return false;
    }
    let index = side(player.race());
    let faction = &SIDES[index];
    if trigger != faction.collector {
        return true;
    }
    let mut values = scores(ctx);
    let (line, won) = deliver(&mut values, index);
    if let Some(text) = line {
        announce(ctx, player, faction.announcer, text);
    }
    let mut recipients = Vec::new();
    for zone in ZONES {
        for session in ctx.db.game_native_player().by_zone().filter(zone) {
            let Some(unit) = ctx
                .db
                .game_world_entity()
                .guid()
                .find(session.character_guid)
                .filter(|u| u.map_id == player.map_id && u.instance_id == player.instance_id)
            else {
                continue;
            };
            recipients.push(unit.guid);
            if won {
                if team_for_race(unit.race()) == faction.team {
                    cast(ctx, &unit, FAVOR);
                } else {
                    spell::strip_spell_auras(ctx, unit.guid, &[FAVOR]);
                }
            }
        }
    }
    if won {
        // The DBC-locale string says 200 even with a custom resource target.
        use crate::package_config::game_package_config;
        let victory = victory_text(faction, |key| {
            ctx.db
                .game_package_config()
                .by_package_key()
                .filter(("pvp", key))
                .next()
                .map(|row| row.value)
        });
        crate::native::pvp::zone_text(ctx, ZONES[0], &victory);
        let control = ctx.db.game_silithyst_control();
        control.map_id().delete(1);
        control.insert(SilithystControl {
            map_id: 1,
            team: faction.team,
        });
        for team in &SIDES {
            dust_bags(ctx, team, 0);
        }
    } else if values[index] >= 15 {
        dust_bags(ctx, faction, values[index]);
    }
    crate::quest::on_creature_killed(ctx, player.guid, faction.credit);
    spell::strip_spell_auras(ctx, player.guid, &[CARRY]);
    for id in [29534, 31420, 31247] {
        cast(ctx, player, id);
    }
    for (variable_id, value) in SCORE_IDS.into_iter().zip(values) {
        SavedVariable { variable_id, value }.save(ctx);
    }
    for guid in recipients {
        for (id, value) in states(values) {
            world_state(ctx, guid, id, value);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_victory_strings_use_the_realm_dbc_locale_with_english_fallback() {
        let french = |key: &str| match key {
            "DBC.Locale" => Some("2".to_owned()),
            "mangos_string.10050.frFR" => Some("Alliance".to_owned()),
            "mangos_string.10049.frFR" => Some("Horde".to_owned()),
            _ => None,
        };
        assert_eq!(victory_text(&SIDES[0], french), "Alliance");
        assert_eq!(victory_text(&SIDES[1], french), "Horde");
        for faction in &SIDES {
            assert_eq!(victory_text(faction, |_| None), faction.victory.1);
            assert_eq!(
                victory_text(faction, |key| (key == "DBC.Locale").then(|| "3".to_owned())),
                faction.victory.1
            );
        }
    }

    #[test]
    fn both_collectors_announce_in_order_and_reset_both_scores() {
        for (race, trigger, credit, flag, lines) in [
            (1, 4162, 17090, 29894, [13479, 13480, 13481, 13470]),
            (2, 4168, 18199, 29895, [13476, 13477, 13478, 13469]),
        ] {
            let index = side(race);
            let faction = &SIDES[index];
            assert_eq!(
                (faction.collector, faction.credit, faction.flag),
                (trigger, credit, flag)
            );
            let mut values = [0, 0, 200];
            values[1 - index] = 37;
            for n in 1..=200 {
                let (line, won) = deliver(&mut values, index);
                assert_eq!(line, (n % 50 == 0).then(|| lines[n / 50 - 1]));
                assert_eq!(won, n == 200);
                if !won {
                    assert_eq!(values[1 - index], 37);
                }
            }
            assert_eq!(
                states(values).collect::<Vec<_>>(),
                [(2313, 0), (2314, 0), (2317, 200)]
            );
        }
    }

    #[test]
    fn odd_targets_round_the_last_quarter_up() {
        let mut values = [0, 0, 11];
        let calls: Vec<_> = (1..=11)
            .filter(|_| deliver(&mut values, 1).0.is_some())
            .collect();
        assert_eq!(calls, [2, 5, 9, 11]);
    }

    #[test]
    fn drops_use_three_dimensions_and_the_carriers_bounding_radius() {
        assert!(within_collector([3.0, 4.0, 0.0], 0.5));
        assert!(!within_collector([0.0, 0.0, 5.5], 0.5));
        assert!(!within_collector([3.0, 4.0, 3.0], 0.5));
    }
}
