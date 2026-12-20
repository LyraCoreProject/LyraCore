use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{ensure, Context, Result};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{A_FLAG, T_SELF};
use lyracore_test_support::{core_root, Field, Standalone};
use wire_client::runner::Transport;
use wire_client::scenario::FixtureVerb;
use wire_client::{catalogue, compare, runner};

use super::properties::{self, Violation};
use super::transport::{MultiOperatorTransport, OperatorTransport};

#[path = "../../../conformance/support/ratchet.rs"]
pub(super) mod ratchet;

#[path = "../../../conformance/support/report.rs"]
mod report;
use report::{Report, ScenarioResult, SchemaVersion};

static REPORT: Mutex<()> = Mutex::new(());
const VIRTUAL_START_MICROS: u64 = 1_800_000_000_000_000;

fn git(arguments: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .args(arguments)
        .current_dir(core_root())
        .output()?;
    ensure!(output.status.success(), "git {arguments:?} failed");
    Ok(String::from_utf8(output.stdout)?.trim().into())
}

pub(super) fn update_result(
    path: &Path,
    golden: &wire_client::trace::GoldenTrace,
    comparison: Option<&compare::Comparison>,
    violations: &[Violation],
    now: u64,
) -> Result<()> {
    let _lock = REPORT.lock().unwrap();
    let mut result = Report {
        schema_version: SchemaVersion,
        tier: "tier1".into(),
        core_commit: git(&["rev-parse", "HEAD"])?,
        working_tree_dirty: !git(&["status", "--porcelain", "--untracked-files=normal"])?
            .is_empty(),
        harness_revision: lyracore_conformance::harness_pin().revision.into(),
        recorded_at_unix_ms: now,
        scenarios: Vec::new(),
        audit: None,
    };
    match std::fs::read(path) {
        Ok(bytes) => {
            // A result that does not parse cannot be current, so it is replaced like a stale one.
            let current = serde_json::from_slice::<Report>(&bytes).ok().filter(|old| {
                old.ensure_current("tier1", &result.core_commit, &result.harness_revision)
                    .is_ok()
                    && old.working_tree_dirty == result.working_tree_dirty
            });
            if let Some(old) = current {
                result.scenarios = old.scenarios;
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
    }
    result
        .scenarios
        .retain(|entry| entry.id != golden.scenario().id);
    if let Some(comparison) = comparison {
        result.scenarios.push(ScenarioResult {
            id: golden.scenario().id.clone(),
            behavior: golden.scenario().behavior.clone(),
            scenario_sha256: golden.trace().header.scenario_sha256.clone(),
            comparison: comparison.clone(),
            properties: Some(violations.to_vec()),
            reference_comparison: None,
            capture: None,
            reference_sha256: None,
        });
    }
    result.scenarios.sort_by(|a, b| a.id.cmp(&b.id));
    // Serializing through a Value keeps the sorted key order of earlier results.
    let result = serde_json::to_value(&result)?;
    let temporary = path.with_extension("json.pending");
    std::fs::write(&temporary, serde_json::to_vec_pretty(&result)?)?;
    std::fs::rename(temporary, path)?;
    Ok(())
}

fn run_scenario(
    id: &str,
    setup: impl FnOnce(&Standalone, &wire_client::scenario::Scenario) -> Result<()>,
    fresh_creature_probe: Option<u32>,
) -> Result<()> {
    let path = std::env::var_os("LYRACORE_CONFORMANCE_RESULT")
        .map(PathBuf::from)
        .unwrap_or_else(|| core_root().join(".lyracore/conformance/tier1.json"));
    std::fs::create_dir_all(path.parent().context("tier 1 result parent")?)?;
    let golden = catalogue::get(id)?;
    let recorded_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?;
    update_result(&path, &golden, None, &[], recorded_at)?;
    let mut shard = Standalone::start(&format!(
        "tier1-{}",
        id.replace("__", "_").replace('_', "-")
    ));
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    setup(&shard, golden.scenario())?;
    let virtual_start = VIRTUAL_START_MICROS;
    shard.assert_call("debug_start_virtual_clock", &[&virtual_start.to_string()]);
    let mut transport = OperatorTransport::prepare(&shard, golden.scenario())?;
    // These traces require the hostile spell to land. Virtual time alone leaves the
    // one-percent miss roll random. Separate spell roll tests cover hit probabilities.
    let hit_target = match id {
        "spell_cast_kinds" => Some("victim"),
        "spell_cast_channel" => Some("front"),
        _ => None,
    };
    if let Some(target) = hit_target {
        shard.insert_row(
            "game_conformance_spell_random",
            &[
                ("character_guid", &transport.character_guid()),
                ("target_guid", &transport.fixture_guids()[target]),
                ("state", &0u64),
            ],
        );
    }
    let now = virtual_start / 1_000;
    let observations = runner::run_on(golden.scenario(), &mut transport)?;
    ensure!(
        observations
            .iter()
            .any(|observation| observation.checkpoint == "opening"),
        "world entry must remain in the opening"
    );
    let comparison = compare::compare_character_observations(
        &golden,
        &observations,
        transport.character_guid(),
        now,
        &[],
    )?;
    if let Some(entry) = fresh_creature_probe {
        shard.assert_call(
            "debug_spawn_at_feet",
            &[
                &transport.character_guid().to_string(),
                &entry.to_string(),
                "3.0",
            ],
        );
        let mut delivered = false;
        for _ in 0..16 {
            transport.receive(Duration::from_millis(50))?;
            delivered = transport.batches().iter().any(|batch| {
                batch
                    .creates
                    .values()
                    .any(|context| context.newly_added && context.layer == 0)
            });
            if delivered {
                break;
            }
        }
        ensure!(
            delivered,
            "fresh creature was not delivered to the viewing Character"
        );
        probe_door(&shard, &mut transport)?;
    }
    let violations = properties::run(transport.batches())?;
    record_and_check(id, &path, &golden, recorded_at, &comparison, &violations)
}

fn probe_door(shard: &Standalone, transport: &mut OperatorTransport) -> Result<()> {
    const ENTRY: u64 = 990001;
    let character = transport.character_guid();
    let position = shard
        .query_rows(&format!(
            "SELECT map_id,x,y,z FROM game_world_entity WHERE guid = {character}"
        ))
        .into_iter()
        .next()
        .context("door probe Character")?;
    shard.assert_call(
        "debug_spawn_gameobject",
        &[
            &ENTRY.to_string(),
            "0",
            "1",
            "0",
            &position["map_id"],
            &position["x"],
            &position["y"],
            &position["z"],
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let door: u64 = shard.query_rows(&format!(
        "SELECT guid FROM game_gameobject WHERE template_entry = {ENTRY}"
    ))[0]["guid"]
        .parse()?;
    transport.capture()?;
    // The reducer takes the spawn key. The client sees the entry above its 24-bit counter.
    let client_door = door | (ENTRY << 24);
    // UseDoorOrButton leaves an active door open. Reset it separately to exercise
    // both directions of the client projection and the repeated-use no-op.
    for state in [0, 0, 1] {
        if state == 1 {
            shard.assert_call("debug_force_gameobject_respawn", &[&ENTRY.to_string()]);
        } else {
            shard.assert_call(
                "debug_use_gameobject",
                &[&character.to_string(), &door.to_string()],
            );
        }
        transport.capture()?;
        let projection = transport
            .batches()
            .last()
            .and_then(|batch| batch.projections.get(&client_door))
            .context("door probe projection")?;
        ensure!(
            projection.fields.get(&14).copied().unwrap_or(0) == state,
            "door probe did not transition to client state {state}"
        );
    }
    Ok(())
}

pub(super) fn record_and_check(
    id: &str,
    path: &Path,
    golden: &wire_client::trace::GoldenTrace,
    now: u64,
    comparison: &compare::Comparison,
    violations: &[Violation],
) -> Result<()> {
    update_result(path, golden, Some(comparison), violations, now)?;
    let report = serde_json::to_string_pretty(comparison)?;
    println!("{id}: {report}");
    let baseline = ratchet::Baseline::read(&core_root().join("conformance/tier1-baseline.json"))?;
    baseline.check(&ratchet::ScenarioBaseline::from_comparison(
        id,
        &golden.scenario().behavior,
        lyracore_conformance::harness_pin().revision,
        &golden.trace().header.scenario_sha256,
        comparison,
    ))?;
    ensure!(
        violations.is_empty(),
        "tier 1 property violations: {violations:#?}"
    );
    Ok(())
}

#[path = "battleground_peers.rs"]
mod battleground_peers;

fn run_multi_scenario(
    id: &str,
    setup: impl FnOnce(&Standalone, &wire_client::scenario::Scenario) -> Result<()>,
) -> Result<()> {
    let path = std::env::var_os("LYRACORE_CONFORMANCE_RESULT")
        .map(PathBuf::from)
        .unwrap_or_else(|| core_root().join(".lyracore/conformance/tier1.json"));
    std::fs::create_dir_all(path.parent().context("tier 1 result parent")?)?;
    let golden = catalogue::get(id)?;
    let recorded_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?;
    update_result(&path, &golden, None, &[], recorded_at)?;
    let mut shard = Standalone::start(&format!(
        "tier1-{}",
        id.replace("__", "_").replace('_', "-")
    ));
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    setup(&shard, golden.scenario())?;
    // SMSG_GUILD_INFO reports the calendar date on which the guild was
    // founded. Replay the founding on the same day as the reference run.
    let virtual_start = if id == "guild_roster" {
        golden.trace().header.recorded_at_unix_ms * 1_000
    } else {
        VIRTUAL_START_MICROS
    };
    shard.assert_call("debug_start_virtual_clock", &[&virtual_start.to_string()]);
    let mut transport =
        MultiOperatorTransport::prepare(&shard, golden.scenario(), |actor, guid| {
            if id == "taxi_single_hop__reconnect" && actor == "actor" {
                super::taxi_route::seed_passenger_history(&shard, guid);
            }
        })?;
    if id == "taxi_single_hop__late_observer" {
        // The recorded client round trip spans 200 ms of server time between
        // landing and the actor's ACK. Virtual time stands still during sends.
        transport.teleport_ack_delay = Duration::from_millis(200);
    }
    let now = virtual_start / 1_000;
    let observations = runner::run_multi_on(golden.scenario(), &mut transport)?;
    let comparison = compare::compare_multi_observations(
        &golden,
        &observations,
        &transport.character_guids(),
        now,
        &[],
    )?;
    if matches!(id, "battleground_entry" | "battleground_state") {
        battleground_peers::verify(&golden, &observations, &transport.character_guids(), now)?;
    }
    let violations = properties::run(&transport.batches())?;
    record_and_check(id, &path, &golden, recorded_at, &comparison, &violations)
}

/// ChrRaces displays and faction templates for humans and orcs, and the male displays' extents
/// from vmangos `creature_display_info_addon`.
fn seed_race_displays(shard: &Standalone) {
    for (race, male, female, faction, radius) in
        [(1u8, 49u32, 50u32, 1u32, 0.306f32), (2, 51, 52, 2, 0.372)]
    {
        shard.insert_row(
            "game_race_info",
            &[
                ("race", &race),
                ("male_display", &male),
                ("female_display", &female),
                ("faction_template", &faction),
            ],
        );
        shard.insert_row(
            "game_display_combat_reach",
            &[
                ("display_id", &male),
                ("combat_reach", &1.5),
                ("display_scale", &1.0),
                ("bounding_radius", &radius),
            ],
        );
    }
}

/// Honorless Target, which the Reference Server's GM teleport casts on a Character it places in
/// enemy territory. 159 is vmangos `SPELL_AURA_NO_PVP_CREDIT`.
fn seed_honorless_target(shard: &Standalone) {
    seed_timed_flag(shard, 2479, "Honorless Target", 30_000, false, 159);
}

fn seed_timed_flag(
    shard: &Standalone,
    spell: u32,
    name: &str,
    duration_ms: u32,
    negative: bool,
    aura: i32,
) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &name),
            ("duration_ms", &duration_ms),
            ("is_negative", &negative),
            ("spell_level", &1),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell, 0)),
            ("spell_id", &spell),
            ("kind", &A_FLAG),
            ("target", &T_SELF),
            ("p_1", &aura),
        ],
    );
}

fn seed_visibility_world(
    shard: &Standalone,
    scenario: &wire_client::scenario::Scenario,
) -> Result<()> {
    seed_home_continents(shard, shard.shard_name());
    let cell = super::taxi_route::STORMWIND_CELL;
    let mut races = BTreeSet::new();
    for character in &scenario.characters {
        let FixtureVerb::Character {
            race, class, at, ..
        } = character
            .fixtures
            .first()
            .context("visibility Character fixture")?
        else {
            anyhow::bail!("first fixture must be a Character");
        };
        let race = wire_client::cli::parse_race(race)?.as_int();
        let class = wire_client::cli::parse_class(class)?.as_int();
        ensure!(
            matches!(race, 1 | 2) && class == 1,
            "visibility outfit needs a human or orc warrior"
        );
        races.insert(race);
        ensure!(
            at.map == 0
                && lyracore_shared::terrain::cell_index(at.x) == Some(cell.0)
                && lyracore_shared::terrain::cell_index(at.y) == Some(cell.1),
            "visibility Character is outside the Stormwind fixture cell"
        );
    }

    seed_race_displays(shard);
    seed_honorless_target(shard);
    // The reference warriors enter the world in Battle Stance, which needs the stance Forms.
    shard.assert_call("debug_seed_warrior_forms", &[]);
    shard.assert_sql(super::taxi_route::stormwind_area_statement());
    shard.assert_call(
        "debug_put_terrain_cells",
        &["0", &super::taxi_route::stormwind_terrain_cells()],
    );
    seed_start_outfits(shard, &races)
}

/// The Reference Server's starting outfit for a human or orc warrior.
fn seed_start_outfits(shard: &Standalone, races: &BTreeSet<u8>) -> Result<()> {
    let base = shard
        .query_rows("SELECT * FROM game_item_template WHERE entry = 51")
        .into_iter()
        .next()
        .context("seeded item template 51")?;
    let columns = "entry,class,subclass,name,display_id,quality,inventory_type,item_level,required_level,max_durability,buy_price,sell_price,max_stack,damage_min,damage_max,delay_ms,stat_strength,stat_agility,stat_stamina,stat_intellect,stat_spirit,stat_crit,stat_hit,stat_armor,block_value,restores_power,spellid_1,spelltrigger_1,spellid_2,spelltrigger_2,container_slots,sheath,bonding,holy_res,fire_res,nature_res,frost_res,shadow_res,arcane_res,spellid_3,spelltrigger_3,spellid_4,spelltrigger_4,spellid_5,spelltrigger_5,required_skill,required_skill_rank,required_reputation_faction,required_reputation_rank,max_count,item_flags,page_text,start_quest,bag_family,buy_count,food_type,allowed_class,allowed_race,random_property";
    for (entry, name, class, subclass, inventory_type, delay_ms) in [
        (38, "Outfit shirt", 4, 0, 4, 0),
        (39, "Outfit pants", 4, 0, 7, 0),
        (40, "Outfit boots", 4, 0, 8, 0),
        (2362, "Outfit shield", 4, 6, 14, 0),
        (6125, "Outfit harness", 4, 0, 4, 0),
        (139, "Outfit pants", 4, 0, 7, 0),
        (140, "Outfit boots", 4, 0, 8, 0),
        (12282, "Outfit axe", 2, 1, 17, 2900),
    ] {
        let mut template = base.clone();
        for (field, value) in [
            ("entry", entry.to_string()),
            ("name", name.into()),
            ("class", class.to_string()),
            ("subclass", subclass.to_string()),
            ("delay_ms", delay_ms.to_string()),
            ("inventory_type", inventory_type.to_string()),
            ("display_id", "0".into()),
            ("quality", "0".into()),
            ("item_level", "1".into()),
            ("max_durability", "0".into()),
            ("buy_price", "0".into()),
            ("sell_price", "0".into()),
        ] {
            template.insert(field.into(), value);
        }
        let fields: Vec<Field> = columns
            .split(',')
            .map(|field| (field, &template[field] as _))
            .collect();
        shard.insert_row("game_item_template", &fields);
    }
    let mut id = 0;
    for &race in races {
        let race_class = lyracore_package_delta::packed_race_class_id(race, 1);
        let items: &[u32] = match race {
            1 => &[25, 38, 39, 40, 2362],
            2 => &[6125, 139, 140, 12282],
            _ => unreachable!(),
        };
        for entry in items {
            id += 1;
            shard.insert_row(
                "game_start_item",
                &[
                    ("id", &id),
                    ("race_class", &race_class),
                    ("item_entry", &entry),
                ],
            );
        }
    }
    Ok(())
}

fn seed_movement_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    shard.assert_call("debug_seed_warrior_forms", &[]);
    Ok(())
}

fn seed_taxi_world(shard: &Standalone, scenario: &wire_client::scenario::Scenario) -> Result<()> {
    seed_race_displays(shard);
    // The reference warriors enter the world in Battle Stance, which needs the stance Forms.
    shard.assert_call("debug_seed_warrior_forms", &[]);
    let mut route = scenario.clone();
    route.fixtures.extend(
        scenario
            .characters
            .iter()
            .flat_map(|character| character.fixtures.iter().cloned()),
    );
    for statement in super::taxi_route::statements(&route)? {
        shard.assert_sql(&statement);
    }
    shard.assert_call(
        "debug_put_terrain_cells",
        &["0", &super::taxi_route::terrain_cells()],
    );
    if scenario.id == "taxi_single_hop__reconnect" {
        // Reconnect exposes the equipped weapon's damage and speed, armor and shield block.
        seed_transaction_world(shard, scenario)?;
    } else {
        seed_start_outfits(shard, &BTreeSet::from([1]))?;
    }
    use lyracore_shared::spell::taxonomy::{A_MOD_STAT_PCT, STAT_SPI};
    seed_warrior_racial(
        shard,
        1,
        20598,
        "The Human Spirit",
        A_MOD_STAT_PCT,
        STAT_SPI,
    );
    Ok(())
}

/// Both fixtures need the imported 5% passive as well as the starting spell link.
fn seed_warrior_racial(shard: &Standalone, race: u8, spell: u32, name: &str, kind: u8, stat: u8) {
    use lyracore_shared::spell::taxonomy::{SPELL_ATTR_PASSIVE, T_SELF};
    shard.assert_sql(&format!(
        "DELETE FROM game_createinfo_spell WHERE spell_id = {spell}"
    ));
    shard.insert_row(
        "game_createinfo_spell",
        &[
            ("id", &(5_090_907 + u32::from(race))),
            ("race", &race),
            ("class", &1),
            ("spell_id", &spell),
        ],
    );
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &name),
            ("school_mask", &1),
            ("max_stacks", &1),
            ("attributes", &SPELL_ATTR_PASSIVE),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(spell, 0),
            ),
            ("spell_id", &spell),
            ("kind", &kind),
            ("target", &T_SELF),
            ("base_points", &5),
            ("p_0", &stat),
        ],
    );
}

/// Check the landing round trip directly, independently of the Tier 1 baseline.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_second_viewer_teleport_tracks_the_landing_ack() -> Result<()> {
    use wire_client::decode::Field as WireField;
    let golden = catalogue::get("taxi_single_hop__late_observer")?;
    let mut shard = Standalone::start("taxi-viewer-ack");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    seed_taxi_world(&shard, golden.scenario())?;
    shard.assert_call(
        "debug_start_virtual_clock",
        &[&VIRTUAL_START_MICROS.to_string()],
    );
    let mut transport = MultiOperatorTransport::prepare(&shard, golden.scenario(), |_, _| {})?;
    transport.teleport_ack_delay = Duration::from_millis(200);
    let observations = runner::run_multi_on(golden.scenario(), &mut transport)?;
    let stamps = observations
        .iter()
        .filter(|o| {
            o.character.as_deref() == Some("viewer")
                && o.checkpoint == "flight"
                && o.packet.opcode == 197
        })
        .map(|o| match o.packet.fields.get("timestamp") {
            Some(WireField::Unsigned(stamp)) => Ok(u32::try_from(*stamp)?),
            _ => anyhow::bail!("viewer teleport lacks its timestamp"),
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        stamps.len() == 2 && stamps[1].wrapping_sub(stamps[0]) == 200,
        "viewer timestamps with 200 ms ACK delay: {stamps:?}"
    );
    let comparison = compare::compare_multi_observations(
        &golden,
        &observations,
        &transport.character_guids(),
        VIRTUAL_START_MICROS / 1_000,
        &[],
    )?;
    ensure!(
        !comparison
            .differences
            .iter()
            .any(|d| d.rule == "viewer_teleport_clock"),
        "viewer clock differs despite the 200 ms ACK delay"
    );
    Ok(())
}

/// The reconnecting passenger resumes beside a hostile Riverpaw Outrunner.
fn seed_taxi_reconnect_world(
    shard: &Standalone,
    scenario: &wire_client::scenario::Scenario,
) -> Result<()> {
    seed_taxi_world(shard, scenario)?;
    super::skills::seed_weapon_racials(shard);
    use lyracore_shared::spell::taxonomy::{E_BLOCK, T_SELF};
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &107),
            ("name", &"Block"),
            ("attributes", &80),
            ("school_mask", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(107, 0),
            ),
            ("spell_id", &107),
            ("kind", &E_BLOCK),
            ("target", &T_SELF),
        ],
    );
    shard.insert_row(
        "game_createinfo_spell",
        &[
            ("id", &5_090_907),
            ("race", &1),
            ("class", &1),
            ("spell_id", &107),
        ],
    );
    for zone in ["12", "40"] {
        shard.assert_call("gw_force_zone_weather", &[zone, "0", "0.0"]);
    }
    // The trip to the flight master discovers Stormwind through normal teleport handling.
    shard.assert_sql(&format!(
        "UPDATE game_area SET area_bit = {} WHERE id = 1519",
        super::taxi_route::STORMWIND_BIT
    ));
    for statement in super::social_world::FACTIONS {
        shard.assert_sql(statement);
    }
    // FactionTemplate.dbc row 20: a monster that attacks players.
    shard.assert_sql("DELETE FROM game_faction_template WHERE id = 20");
    shard.insert_row(
        "game_faction_template",
        &[
            ("id", &20),
            ("faction", &16),
            ("faction_group", &8),
            ("enemy_group", &1),
        ],
    );
    seed_creature(shard, 478, 20, (-9824.3, 620.795, 41.6051), 18);
    Ok(())
}

fn seed_creature(
    shard: &Standalone,
    entry: u32,
    faction_template: u32,
    (x, y, z): (f32, f32, f32),
    aggro_range: u32,
) {
    shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &entry),
            ("name", &format!("Fixture creature {entry}")),
            ("display_id", &1),
            ("level", &1),
            ("health", &100),
            ("faction_template", &faction_template),
            ("creature_type", &1),
            ("scale", &1),
            ("base_attack_time_ms", &2000),
            ("max_level", &1),
            ("max_level_health", &100),
            ("aggro_range", &aggro_range),
            ("damage_min", &1),
            ("damage_max", &1),
        ],
    );
    let spawn = lyracore_module::CreatureSpawn {
        guid: lyracore_shared::guid::creature(entry, 1),
        entry,
        map_id: 0,
        x,
        y,
        z,
        orientation: 0.0,
        respawn_at: spacetimedb::Timestamp::UNIX_EPOCH,
        despawn_at: spacetimedb::Timestamp::UNIX_EPOCH,
        movement_type: 0,
        respawn_secs: 0,
        life_seq: 0,
        source_guid: 0,
        instance_id: 0,
        wander_distance: 0.0,
        respawn_max_secs: 0,
        spawn_flags: 0,
        health_percent: 100,
        mana_percent: 100,
        stand_state: 0,
        sheath_state: 1,
        emote_state: 0,
        mount_display_id: -1,
        aura_1: 0,
        aura_2: 0,
        aura_3: 0,
        aura_4: 0,
        visibility_mod: 0.0,
        has_addon: false,
    };
    shard.assert_load_rows(
        "creatures",
        "game_creature_spawn",
        "insert",
        &spacetimedb::sats::bsatn::to_vec(&vec![spawn]).unwrap(),
    );
}

fn seed_taxi_single_hop_world(
    shard: &Standalone,
    scenario: &wire_client::scenario::Scenario,
) -> Result<()> {
    seed_taxi_world(shard, scenario)?;
    shard.assert_sql("DELETE FROM game_faction_template WHERE id = 1 OR id = 14");
    shard.insert_rows(
        "game_faction_template",
        &[
            &[
                ("id", &1),
                ("faction", &1),
                ("faction_group", &3),
                ("friend_group", &2),
                ("enemy_group", &12),
            ],
            &[
                ("id", &14),
                ("faction", &14),
                ("faction_group", &8),
                ("enemy_group", &1),
            ],
        ],
    );
    seed_creature(shard, 990002, 14, (-9451.38, 386.52017, 56.92871), 80);
    Ok(())
}

fn seed_bank_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &5099),
            ("name", &"Bank fixture"),
            ("display_id", &1),
            ("level", &1),
            ("health", &100),
            ("faction_template", &35),
            ("npc_flags", &256),
            ("creature_type", &7),
            ("scale", &1),
            ("base_attack_time_ms", &2000),
            ("max_level", &1),
            ("max_level_health", &100),
        ],
    );
    Ok(())
}

#[test]
fn result_updates_preserve_other_scenarios_and_clear_failed_setup() -> Result<()> {
    let directory = std::env::temp_dir().join(format!(
        "conformance-result-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    std::fs::create_dir(&directory)?;
    let path = directory.join("tier1.json");
    let identity = catalogue::get("connection_identity")?;
    let taxi = catalogue::get("taxi_single_hop")?;
    let comparison = compare::compare(&identity, identity.trace(), &[])?;
    update_result(&path, &identity, Some(&comparison), &[], 1)?;
    update_result(&path, &taxi, Some(&comparison), &[], 2)?;
    update_result(&path, &taxi, None, &[], 3)?;
    let result: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert_eq!(result["scenarios"].as_array().unwrap().len(), 1);
    assert_eq!(result["scenarios"][0]["id"], "connection_identity");
    assert_eq!(result["recorded_at_unix_ms"], 3);
    std::fs::remove_dir_all(directory)?;
    Ok(())
}

fn seed_area_world(shard: &Standalone, scenario: &wire_client::scenario::Scenario) -> Result<()> {
    let FixtureVerb::Character { at, .. } = &scenario.fixtures[0] else {
        anyhow::bail!("expected a Character at the inn");
    };
    let (inn, far) = match scenario.id.as_str() {
        "area_updates" => (4090, 743),
        "map_and_trigger_rules" => (562, 710),
        _ => anyhow::bail!("unknown inn scenario"),
    };
    // Both triggers are taverns so a missing distance check also grants rest at the far one.
    for (id, x) in [(inn, at.x), (far, at.x + 500.0)] {
        shard.insert_row(
            "game_area_trigger",
            &[
                ("id", &id),
                ("map_id", &at.map),
                ("x", &x),
                ("y", &at.y),
                ("z", &at.z),
                ("radius", &10.0),
            ],
        );
        shard.insert_row("game_tavern_area_trigger", &[("trigger_id", &id)]);
    }
    Ok(())
}

/// The camera Eye of Azora, and the area under the Character on map 449. The area has bit 0 and no
/// level, as the Reference Server's awards show.
fn seed_cinematic_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &19548),
            ("type_id", &13),
            ("display_id", &1),
            ("name", &"Eye of Azora"),
            ("data_1", &1),
        ],
    );
    shard.insert_row(
        "game_area",
        &[
            ("id", &2918),
            ("map_id", &449),
            ("area_bit", &0),
            ("name", &"Fixture cinematic area"),
        ],
    );
    let cell = |at: f32| lyracore_shared::terrain::cell_index(at).context("fixture cell");
    let cells = super::taxi_route::terrain_cell(2918, (cell(16200.0)?, cell(14300.0)?));
    shard.assert_call("debug_put_terrain_cells", &["449", &format!("[{cells}]")]);
    Ok(())
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_camera_defers_discovery_until_playback_ends_at_the_new_location() -> Result<()> {
    let golden = catalogue::get("cinematics")?;
    let mut shard = Standalone::start("camera-discovery");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    seed_cinematic_world(&shard, golden.scenario())?;
    let mut transport = OperatorTransport::prepare(&shard, golden.scenario())?;
    let guid = transport.character_guid();
    let eye = shard.query_rows("SELECT guid FROM game_gameobject WHERE template_entry = 19548")[0]
        ["guid"]
        .parse::<u64>()?;
    transport.send(0x0b1, &eye.to_le_bytes())?;

    shard.insert_row(
        "game_area",
        &[
            ("id", &2919),
            ("map_id", &449),
            ("area_bit", &1),
            ("name", &"Beyond the camera"),
        ],
    );
    let cell = |at: f32| lyracore_shared::terrain::cell_index(at).context("fixture cell");
    let cells = super::taxi_route::terrain_cell(2919, (cell(16100.0)?, cell(14300.0)?));
    shard.assert_call("debug_put_terrain_cells", &["449", &format!("[{cells}]")]);
    shard.assert_call(
        "debug_explore_at",
        &[&guid.to_string(), "449", "16100", "14300"],
    );
    let discoveries = || {
        shard.query_rows(&format!(
        "SELECT area_id FROM game_character_explored WHERE character_guid = {guid} AND area_id = 2919"
    )).len()
    };
    assert_eq!(discoveries(), 0);
    transport.send(0xfc, &[])?;
    assert_eq!(discoveries(), 1);
    transport.send(0xfc, &[])?;
    assert_eq!(discoveries(), 1);
    Ok(())
}

fn seed_event_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    for (event, entry, quest, title) in [
        (10, 14450, 1468u32, "Children's Week"),
        (12, 15310, 8311, "Fixture quest 8311"),
    ] {
        shard.insert_row(
            "game_event",
            &[
                ("event_entry", &event),
                ("start_secs", &0i64),
                ("end_secs", &i64::from(i32::MAX)),
                ("occurrence_mins", &525_600),
                ("length_mins", &1_440),
                ("scripted", &true),
                ("description", &"Fixture event"),
            ],
        );
        shard.insert_row(
            "game_event_quest",
            &[("quest_entry", &quest), ("event_entry", &event)],
        );
        shard.insert_row(
            "game_quest_template",
            &[
                ("entry", &quest),
                ("min_level", &10),
                ("quest_level", &60),
                ("title", &title),
            ],
        );
        shard.insert_row(
            "game_creature_quest",
            &[
                ("id", &u64::from(quest)),
                ("creature_entry", &entry),
                ("quest_entry", &quest),
                ("role", &0),
            ],
        );
        shard.insert_row(
            "game_creature_template",
            &[
                ("entry", &entry),
                ("name", &"Fixture quest giver"),
                ("display_id", &1),
                ("level", &1),
                ("health", &100),
                ("faction_template", &35),
                ("npc_flags", &3),
                ("creature_type", &7),
                ("scale", &1),
                ("base_attack_time_ms", &2000),
                ("max_level", &1),
                ("max_level_health", &100),
            ],
        );
    }
    shard.insert_row("game_gossip_menu", &[("entry", &14450), ("text_id", &7011)]);
    Ok(())
}

fn seed_quest_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    for statement in super::quest_world::STATEMENTS {
        shard.assert_sql(statement);
    }
    Ok(())
}

fn seed_transaction_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    for statement in super::transaction_world::STATEMENTS
        .iter()
        .chain(super::character_world::STATEMENTS)
    {
        shard.assert_sql(statement);
    }
    Ok(())
}

fn seed_character_management_world(
    shard: &Standalone,
    scenario: &wire_client::scenario::Scenario,
) -> Result<()> {
    // The reference list shows the whole starting outfit.
    seed_transaction_world(shard, scenario)?;
    // The reference warrior enters the world in Battle Stance, which needs the stance Forms.
    shard.assert_call("debug_seed_warrior_forms", &[]);
    // The Character logs out in Champions' Hall, and the list names its zone.
    shard.insert_row(
        "game_area",
        &[
            ("id", &2918),
            ("map_id", &449),
            ("area_bit", &-1),
            ("name", &"Champions Hall"),
        ],
    );
    let cell = (
        lyracore_shared::terrain::cell_index(16500.0).context("the hall's cell column")?,
        lyracore_shared::terrain::cell_index(13500.0).context("the hall's cell row")?,
    );
    shard.assert_call(
        "debug_put_terrain_cells",
        &[
            "449",
            &format!("[{}]", super::taxi_route::terrain_cell(2918, cell)),
        ],
    );
    Ok(())
}

fn seed_quest_transaction_world(
    shard: &Standalone,
    scenario: &wire_client::scenario::Scenario,
) -> Result<()> {
    seed_transaction_world(shard, scenario)?;
    seed_quest_world(shard, scenario)?;
    shard.assert_sql("DELETE FROM game_faction WHERE faction_id = 72");
    shard.assert_sql(super::faction_world::STORMWIND);
    Ok(())
}

fn seed_reputation_world(
    shard: &Standalone,
    scenario: &wire_client::scenario::Scenario,
) -> Result<()> {
    seed_quest_transaction_world(shard, scenario)?;
    seed_statements(shard, super::reputation_world::STATEMENTS)
}

// The reference warriors enter the world in Battle Stance, which needs the stance Forms. Their
// positions are in no zone, so they start with none.
fn seed_chat_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    shard.assert_call("debug_seed_warrior_forms", &[]);
    shard.assert_sql(&format!(
        "UPDATE game_start_position SET zone_id = 0 WHERE race_class = {}",
        lyracore_package_delta::packed_race_class_id(1, 1)
    ));
    Ok(())
}

fn seed_spell_world(shard: &Standalone, scenario: &wire_client::scenario::Scenario) -> Result<()> {
    seed_transaction_world(shard, scenario)?;
    for statement in super::spell_world::STATEMENTS {
        shard.assert_sql(statement);
    }
    Ok(())
}

fn seed_statements(shard: &Standalone, statements: &[&str]) -> Result<()> {
    for statement in statements {
        shard.assert_sql(statement);
    }
    Ok(())
}

fn seed_corpse_world(shard: &Standalone, scenario: &wire_client::scenario::Scenario) -> Result<()> {
    seed_transaction_world(shard, scenario)?;
    seed_statements(shard, super::corpse_world::STATEMENTS)?;
    // GM Island under the looter: on the reference's PvP Realm it flags the Character.
    shard.assert_call(
        "debug_put_terrain_cells",
        &[
            "1",
            &format!("[{}]", super::taxi_route::terrain_cell(876, (24, 22))),
        ],
    );
    Ok(())
}

// These traces log in races outside the minimal start-position fixture.
// Give home-bind validation the same continent metadata as the reference.
pub(super) fn seed_home_continents(shard: &Standalone, database: &str) {
    for (id, name) in [(0, "Eastern Kingdoms"), (1, "Kalimdor")] {
        shard.insert_row_database(
            database,
            "game_map",
            &[("id", &id), ("map_type", &0), ("name", &name)],
        );
    }
}

fn seed_barrens_quest_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    seed_home_continents(shard, shard.shard_name());
    seed_statements(shard, super::barrens_quest_world::STATEMENTS)?;
    seed_warrior_racial(
        shard,
        6,
        super::barrens_quest_world::ENDURANCE,
        "Endurance",
        lyracore_shared::spell::taxonomy::A_INERT,
        0,
    );
    // The near teleport from Mulgore discovers The Forgotten Pools before the final login.
    shard.assert_call(
        "debug_put_terrain_cells",
        &[
            "1",
            &format!("[{}]", super::taxi_route::terrain_cell(386, (509, 570))),
        ],
    );
    Ok(())
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_barrens_warrior_enters_at_full_health_with_the_pools_discovered() -> Result<()> {
    let golden = catalogue::get("quest_progress")?;
    let mut shard = Standalone::start("barrens-warrior-entry");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    seed_barrens_quest_world(&shard, golden.scenario())?;
    shard.assert_call(
        "debug_start_virtual_clock",
        &[&VIRTUAL_START_MICROS.to_string()],
    );
    let transport = OperatorTransport::prepare(&shard, golden.scenario())?;
    let guid = transport.character_guid();
    let player = &shard.query_rows(&format!(
        "SELECT health,max_health,xp FROM game_world_entity WHERE guid = {guid}"
    ))[0];
    // (199 base + 270 from stamina) with 5% Endurance, before any regeneration.
    assert_eq!(player["health"], "492");
    assert_eq!(player["max_health"], "492");
    // Level 12 pays 90 XP, tapered to 85% for a level 20 Character.
    assert_eq!(player["xp"], "76");
    let areas = shard.query_rows(&format!(
        "SELECT experience FROM game_character_explored WHERE character_guid = {guid} AND area_id = 386"
    ));
    assert_eq!(areas.len(), 1);
    assert_eq!(areas[0]["experience"], "76");
    Ok(())
}

fn seed_world_loot_world(
    shard: &Standalone,
    scenario: &wire_client::scenario::Scenario,
) -> Result<()> {
    seed_corpse_world(shard, scenario)?;
    seed_statements(shard, super::world_loot_world::STATEMENTS)?;
    // This looter stands on a corner of four GM Island cells.
    let cells = [(43, 13), (43, 14), (44, 13), (44, 14)]
        .map(|cell| super::taxi_route::terrain_cell(876, cell));
    shard.assert_call(
        "debug_put_terrain_cells",
        &["1", &format!("[{}]", cells.join(","))],
    );
    Ok(())
}

fn seed_gameobject_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    seed_statements(shard, super::gameobject_world::STATEMENTS)
}

fn seed_faction_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    seed_statements(shard, super::faction_world::STATEMENTS)
}

fn seed_gossip_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    seed_statements(shard, super::gossip_world::STATEMENTS)
}

fn seed_warrior_world(
    shard: &Standalone,
    scenario: &wire_client::scenario::Scenario,
) -> Result<()> {
    // The reference warriors enter the world in Battle Stance, which needs the stance Forms.
    shard.assert_call("debug_seed_warrior_forms", &[]);
    seed_transaction_world(shard, scenario)
}

pub(super) fn seed_battleground_world(
    shard: &Standalone,
    scenario: &wire_client::scenario::Scenario,
) -> Result<()> {
    seed_race_displays(shard);
    // Seed the missing orc outfit first. The transaction rows then supply
    // the human outfit and replace the shared axe with its full template.
    seed_start_outfits(shard, &BTreeSet::from([2]))?;
    seed_warrior_world(shard, scenario)?;
    for statement in super::battleground_world::warrior_world() {
        shard.assert_sql(statement);
    }
    seed_statements(shard, super::battleground_world::STATEMENTS)?;
    seed_warsong_effects(shard);
    shard.assert_call(
        "debug_put_terrain_cells",
        &["489", &super::battleground_world::start_cells()],
    );
    Ok(())
}

fn seed_warsong_effects(shard: &Standalone) {
    seed_honorless_target(shard);
    seed_timed_flag(shard, 26013, "Deserter", 900_000, true, 0);
    // The reference Warsong match runs during the collection stage of the War Effort.
    shard.insert_row(
        "game_event",
        &[
            ("event_entry", &84u32),
            ("length_mins", &1u32),
            ("scripted", &true),
            ("description", &"Ahn'Qiraj War Effort"),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn warsong_seeds_honorless_target_as_a_buff_and_deserter_as_a_debuff() {
    let mut shard = Standalone::start("warsong-timed-auras");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    seed_warsong_effects(&shard);
    for (spell, duration, negative) in [(2479, "30000", "false"), (26013, "900000", "true")] {
        let rows = shard.query_rows(&format!(
            "SELECT duration_ms, is_negative FROM game_spell WHERE spell_id = {spell}"
        ));
        assert_eq!(rows[0]["duration_ms"], duration);
        assert_eq!(rows[0]["is_negative"], negative);
        let effects = shard.query_rows(&format!(
            "SELECT kind, target FROM game_spell_effect WHERE spell_id = {spell}"
        ));
        assert_eq!(effects[0]["kind"], A_FLAG.to_string());
        assert_eq!(effects[0]["target"], T_SELF.to_string());
    }
    let event =
        shard.query_rows("SELECT scripted, disabled FROM game_event WHERE event_entry = 84");
    assert_eq!(event[0]["scripted"], "true");
    assert_eq!(event[0]["disabled"], "false");
}

fn seed_pet_world(shard: &Standalone, scenario: &wire_client::scenario::Scenario) -> Result<()> {
    seed_transaction_world(shard, scenario)?;
    seed_statements(shard, super::pet_world::STATEMENTS)
}

// Both spell recordings start in contested Hillsbrad on the Reference Server's PvP realm.
// Use the opening zone and the actual fixture position without changing other scenarios.
const SPELL_CAST_ZONE: u32 = 267;
fn spell_cast_cell(scenario: &wire_client::scenario::Scenario) -> Result<serde_json::Value> {
    use lyracore_shared::terrain::cell_index;
    let FixtureVerb::Character { at, .. } = &scenario.fixtures[0] else {
        anyhow::bail!("missing caster")
    };
    ensure!(at.map == 0, "caster must start in Hillsbrad");
    Ok(serde_json::json!({
        "cell_x":cell_index(at.x).context("caster x")?,
        "cell_y":cell_index(at.y).context("caster y")?,
        "heights":vec![at.z;145],
        "liquid_level":0.0,"has_liquid":false,"deep_water_tiles":0,
        "area_id":SPELL_CAST_ZONE,
    }))
}

#[test]
fn both_spell_recordings_open_in_hillsbrad_with_pvp_set_before_combat() -> Result<()> {
    for id in ["spell_cast_kinds", "spell_cast_channel"] {
        let golden = catalogue::get(id)?;
        let cell = spell_cast_cell(golden.scenario())?;
        let trace = serde_json::to_value(golden.trace())?;
        let guid = &trace["header"]["character_guid"];
        let packets = trace["packets"].as_array().context("trace packets")?;
        let world = packets
            .iter()
            .find(|p| p["opcode"] == 706)
            .context("initial world states")?;
        assert_eq!(world["fields"]["zone"]["value"], cell["area_id"]);
        let flags: Vec<_> = packets
            .iter()
            .filter(|p| p["opcode"] == 169)
            .flat_map(|p| {
                p["fields"]["objects"]["value"]
                    .as_array()
                    .into_iter()
                    .flatten()
            })
            .map(|o| &o["value"])
            .filter(|o| &o["guid"]["value"] == guid)
            .filter_map(|o| o["values"]["value"]["field_46"]["value"].as_u64())
            .collect();
        assert_eq!(flags, [0x1008, 0x81008]);
    }
    Ok(())
}

fn seed_spell_cast_world(
    shard: &Standalone,
    scenario: &wire_client::scenario::Scenario,
) -> Result<()> {
    seed_home_continents(shard, shard.shard_name());
    seed_transaction_world(shard, scenario)?;
    shard.assert_sql("UPDATE game_realm SET realm_type = 1 WHERE id = 1");
    shard.insert_row(
        "game_area",
        &[
            ("id", &SPELL_CAST_ZONE),
            ("map_id", &0),
            ("area_bit", &-1),
            ("faction_group", &0),
            ("name", &"Hillsbrad Foothills"),
        ],
    );
    let cell = spell_cast_cell(scenario)?;
    shard.assert_call(
        "debug_put_terrain_cells",
        &["0", &serde_json::json!([cell]).to_string()],
    );
    seed_statements(shard, super::spell_cast_world::STATEMENTS)
}

fn seed_rear_offhand_priest(shard: &Standalone) {
    shard.insert_row(
        "game_start_position",
        &[
            ("race_class", &261),
            ("race", &1),
            ("class", &5),
            ("map_id", &0),
            ("zone_id", &12),
            ("x", &-8949.95),
            ("y", &-132.493),
            ("z", &83.5312),
            ("orientation", &0.0),
            ("display_id", &49),
        ],
    );
    shard.insert_row(
        "game_level_stats",
        &[
            ("race_class_level", &66817),
            ("race", &1),
            ("class", &5),
            ("level", &1),
            ("strength", &20),
            ("agility", &20),
            ("stamina", &20),
            ("intellect", &22),
            ("spirit", &23),
        ],
    );
    shard.insert_row(
        "game_class_level_stats",
        &[
            ("class_level", &1281),
            ("class", &5),
            ("level", &1),
            ("base_health", &32),
            ("base_mana", &110),
        ],
    );
}

fn seed_rear_offhand_world(
    shard: &Standalone,
    scenario: &wire_client::scenario::Scenario,
) -> Result<()> {
    use lyracore_package_delta::packed_spell_effect_id;
    use lyracore_shared::spell::taxonomy::{
        A_MOD_COMBAT, A_MOD_RESISTANCE, A_MOD_SKILL, COMBAT_CRIT, COMBAT_HIT, E_DUEL,
        P_COMBAT_PERCENT, P_GAMEOBJECT_ENTRY, P_SCHOOL_MASK, P_SKILL_LINE, T_SELF, T_TARGET_ENEMY,
    };

    seed_inventory_world(shard, scenario)?;
    seed_rear_offhand_priest(shard);
    shard.assert_sql("DELETE FROM game_start_item WHERE race_class = 261");
    for (entry, name, display, slot, armor, durability, price) in [
        (51, "Neophyte's Boots", 9946, 8, 0, 0, 5),
        (52, "Neophyte's Pants", 9945, 7, 2, 25, 5),
        (53, "Neophyte's Shirt", 9944, 4, 0, 0, 1),
        (6098, "Neophyte's Robe", 12679, 20, 3, 35, 4),
    ] {
        shard.assert_sql(&format!(
            "DELETE FROM game_item_template WHERE entry = {entry}"
        ));
        shard.insert_row(
            "game_item_template",
            &[
                ("entry", &entry),
                ("class", &4),
                ("subclass", &u8::from(armor > 0)),
                ("name", &name),
                ("display_id", &display),
                ("quality", &u8::from(armor == 0)),
                ("inventory_type", &slot),
                ("item_level", &1),
                ("required_level", &u8::from(armor > 0)),
                ("stat_armor", &armor),
                ("max_durability", &durability),
                ("buy_price", &price),
                ("sell_price", &1),
                ("max_stack", &1),
                ("allowed_class", &1503),
                ("allowed_race", &255),
            ],
        );
        shard.insert_row(
            "game_start_item",
            &[
                ("id", &(26100 + slot)),
                ("race_class", &261),
                ("item_entry", &entry),
                ("count", &1),
            ],
        );
    }
    shard.assert_sql("DELETE FROM game_spell_effect WHERE spell_id = 20597");
    shard.assert_sql("DELETE FROM game_spell WHERE spell_id = 20597");
    shard.insert_row(
        "game_createinfo_spell",
        &[
            ("id", &910101),
            ("race", &1),
            ("class", &1),
            ("spell_id", &20597),
        ],
    );
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &20597),
            ("name", &"Sword Specialization"),
            ("school_mask", &1),
            ("attributes", &80),
            ("max_stacks", &1),
        ],
    );
    for (index, line) in [(0, 43), (1, 55)] {
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(20597, index)),
                ("spell_id", &20597),
                ("effect_index", &index),
                ("kind", &A_MOD_SKILL),
                ("target", &T_SELF),
                ("base_points", &5),
                ("p_0", &line),
                ("p_0_kind", &P_SKILL_LINE),
                ("p_1", &1),
                ("equip_supported", &true),
            ],
        );
    }
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &21680),
            ("type_id", &16),
            ("display_id", &787),
            ("name", &"Duel Flag"),
        ],
    );
    shard.insert_row(
        "game_createinfo_spell",
        &[
            ("id", &910100),
            ("race", &1),
            ("class", &1),
            ("spell_id", &7266),
        ],
    );
    for (id, name, duration) in [
        (7266, "Duel", 0),
        (16551, "Felstriker", 3000),
        (17540, "Greater Stoneshield", 120000),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &name),
                ("school_mask", &1),
                ("max_stacks", &1),
                ("duration_ms", &duration),
                ("range_yd", &30),
            ],
        );
    }
    for (spell, index, kind, target, points, param, tag) in [
        (
            7266,
            0,
            E_DUEL,
            T_TARGET_ENEMY,
            0,
            21680,
            P_GAMEOBJECT_ENTRY,
        ),
        (
            16551,
            0,
            A_MOD_COMBAT,
            T_SELF,
            100,
            i32::from(COMBAT_CRIT),
            P_COMBAT_PERCENT,
        ),
        (
            16551,
            1,
            A_MOD_COMBAT,
            T_SELF,
            100,
            i32::from(COMBAT_HIT),
            P_COMBAT_PERCENT,
        ),
        (17540, 0, A_MOD_RESISTANCE, T_SELF, 2000, 1, P_SCHOOL_MASK),
    ] {
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, index)),
                ("spell_id", &spell),
                ("effect_index", &index),
                ("kind", &kind),
                ("target", &target),
                ("base_points", &points),
                ("p_0", &param),
                ("p_0_kind", &tag),
            ],
        );
    }
    shard.assert_call("debug_seed_warrior_forms", &[]);
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &4560),
            ("class", &2),
            ("subclass", &7),
            ("name", &"Fine Scimitar"),
            ("display_id", &4788),
            ("quality", &1),
            ("inventory_type", &13),
            ("item_level", &6),
            ("required_level", &1),
            ("max_durability", &30),
            ("buy_price", &185),
            ("sell_price", &37),
            ("max_stack", &1),
            ("damage_min", &3.0),
            ("damage_max", &6.0),
            ("delay_ms", &1900),
            ("sheath", &3),
            ("allowed_class", &1503),
            ("allowed_race", &255),
        ],
    );
    Ok(())
}

fn seed_inventory_world(
    shard: &Standalone,
    scenario: &wire_client::scenario::Scenario,
) -> Result<()> {
    if scenario.id == "item_use" {
        // The warrior already has Battle Stance in its first positive aura slot.
        shard.assert_call("debug_seed_warrior_forms", &[]);
    }
    seed_transaction_world(shard, scenario)?;
    seed_statements(shard, super::inventory_world::STATEMENTS)
}
fn seed_trainer_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    seed_statements(shard, super::trainer_world::STATEMENTS)
}

fn seed_taxi_chains_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    // The reference warrior is in Battle Stance, so Honorless Target takes the second Aura slot.
    shard.assert_call("debug_seed_warrior_forms", &[]);
    seed_statements(shard, super::taxi_chain_route::STATEMENTS)?;
    seed_honorless_target(shard);
    let cells: Vec<_> = super::taxi_chain_route::AREA_CELLS
        .iter()
        .flat_map(|(area, cells)| {
            cells
                .iter()
                .map(move |cell| super::taxi_route::terrain_cell(*area, *cell))
        })
        .collect();
    shard.assert_call(
        "debug_put_terrain_cells",
        &["0", &format!("[{}]", cells.join(","))],
    );
    Ok(())
}

fn seed_social_world(shard: &Standalone, scenario: &wire_client::scenario::Scenario) -> Result<()> {
    // The reference warriors enter the world in Battle Stance, which needs the stance Forms.
    shard.assert_call("debug_seed_warrior_forms", &[]);
    seed_transaction_world(shard, scenario)?;
    for statements in [
        super::social_world::FACTIONS,
        super::social_world::ACTIONS,
        super::social_world::GUILD,
        super::social_world::MAIL,
        super::social_world::MEETING_STONES,
        super::social_world::PAGES,
        super::social_world::QUERIES,
        super::social_world::ZONELESS_START,
    ] {
        seed_statements(shard, statements)?;
    }
    Ok(())
}

fn seed_query_world(shard: &Standalone, scenario: &wire_client::scenario::Scenario) -> Result<()> {
    seed_social_world(shard, scenario)?;
    // World Source item masks of -1 are preserved as all 32 bits by the importer.
    for entry in [25, 6948] {
        shard.assert_sql(&format!(
            "UPDATE game_item_template SET allowed_class = 4294967295, allowed_race = 4294967295 WHERE entry = {entry}"
        ));
    }
    shard.assert_sql("UPDATE game_spell SET category = 89, cooldown_ms = 3600000, category_cooldown_ms = 3600000 WHERE spell_id = 8690");

    // The importer keeps query-only fields separately from the gameplay templates.
    #[derive(Default, spacetimedb::SpacetimeType)]
    struct ItemQuery {
        entry: u32,
        description: String,
        page_language: u32,
        page_material: u32,
        material: i32,
        required_city_rank: u32,
        ammo_type: u32,
        range_mod: f32,
        area_bound: u32,
        map_bound: u32,
        stat_types: Vec<u8>,
        stat_values: Vec<i32>,
        damage_min: Vec<f32>,
        damage_max: Vec<f32>,
        damage_school: Vec<u8>,
        cooldowns: Vec<i32>,
        category_cooldowns: Vec<i32>,
    }
    let sword = ItemQuery {
        entry: 25,
        page_language: 1,
        material: 1,
        ..Default::default()
    };
    shard.assert_load_rows(
        "items",
        "game_item_query",
        "insert",
        &spacetimedb::sats::bsatn::to_vec(&vec![sword]).unwrap(),
    );
    let mut data = vec![0_i32; 24];
    data[..6].copy_from_slice(&[38, 1502, 0, 1, 2, 4]);
    let vein = (1731_u32, String::new(), data, 0_u32);
    shard.assert_load_rows(
        "gameobjects",
        "game_gameobject_query",
        "insert",
        &spacetimedb::sats::bsatn::to_vec(&vec![vein]).unwrap(),
    );
    Ok(())
}

fn seed_skill_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    shard.assert_sql(super::character_world::DWARF_WARRIOR_START);
    seed_statements(shard, super::skill_world::STATEMENTS)
}

#[test]
#[ignore = "runs once on main with the merge commit seed"]
fn white_melee_outcomes_merge_seed() -> Result<()> {
    let Some(commit) = std::env::var_os("LYRACORE_ROLL_MERGE_SHA") else {
        return Ok(());
    };
    super::rolls::merge_seed(&commit.to_string_lossy())
}

#[test]
#[ignore = "runs once on main with the merge commit seed"]
fn spell_direct_damage_outcomes_merge_seed() -> Result<()> {
    let Some(commit) = std::env::var_os("LYRACORE_ROLL_MERGE_SHA") else {
        return Ok(());
    };
    super::spell_rolls::merge_seed(&commit.to_string_lossy())
}

macro_rules! golden_trace_tests {
    ($(fn $test:ident() = $run:expr;)*) => {$(
        #[test]
        #[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
        #[allow(non_snake_case, reason = "a test name carries its harness scenario id")]
        fn $test() -> Result<()> {
            $run
        }
    )*};
}

// `conformance/workspace.py` and `lyracore_conformance::tier1_scenarios` find each tested scenario by
// a line that starts with `fn <id>_matches_its_golden_trace(`. Keep that shape.
golden_trace_tests! {
    fn reputation_gain_matches_its_golden_trace() =
        run_scenario("reputation_gain", seed_reputation_world, None);
    fn stand_state_matches_its_golden_trace() =
        run_scenario("stand_state", seed_social_world, None);
    fn area_updates_matches_its_golden_trace() =
        run_scenario("area_updates", seed_area_world, None);
    fn cinematics_matches_its_golden_trace() =
        run_scenario("cinematics", seed_cinematic_world, None);
    fn map_and_trigger_rules_matches_its_golden_trace() =
        run_scenario("map_and_trigger_rules", seed_area_world, None);
    fn connection_identity_matches_its_golden_trace() =
        run_scenario("connection_identity", |_, _| Ok(()), None);
    fn world_state_controls_matches_its_golden_trace() =
        run_scenario("world_state_controls", |_, _| Ok(()), None);
    fn active_mover_matches_its_golden_trace() =
        run_multi_scenario("active_mover", seed_movement_world);
    fn taxi_single_hop_matches_its_golden_trace() =
        run_scenario("taxi_single_hop", seed_taxi_single_hop_world, None);
    fn taxi_chains_matches_its_golden_trace() =
        run_scenario("taxi_chains", seed_taxi_chains_world, None);
    fn item_use_matches_its_golden_trace() =
        run_scenario("item_use", seed_inventory_world, None);
    fn bag_management_matches_its_golden_trace() =
        run_scenario("bag_management", seed_inventory_world, None);
    fn bank_slot_purchase_matches_its_golden_trace() =
        run_scenario("bank_slot_purchase", seed_bank_world, Some(5099));
    fn action_buttons_matches_its_golden_trace() =
        run_multi_scenario("action_buttons", seed_social_world);
    fn two_character_visibility_matches_its_golden_trace() =
        run_multi_scenario("two_character_visibility", seed_visibility_world);
    fn bank_slot_purchase__observer_matches_its_golden_trace() =
        run_multi_scenario("bank_slot_purchase__observer", seed_bank_world);
    fn bank_slot_purchase__spawn_beside_viewer_matches_its_golden_trace() =
        run_multi_scenario("bank_slot_purchase__spawn_beside_viewer", seed_bank_world);
    fn taxi_single_hop__late_observer_matches_its_golden_trace() =
        run_multi_scenario("taxi_single_hop__late_observer", seed_taxi_world);
    fn taxi_single_hop__reconnect_matches_its_golden_trace() =
        run_multi_scenario("taxi_single_hop__reconnect", seed_taxi_reconnect_world);
    fn taxi_node_controls_matches_its_golden_trace() =
        run_scenario("taxi_node_controls", |_, _| Ok(()), None);
    fn legacy_motion_controls_matches_its_golden_trace() =
        run_scenario("legacy_motion_controls", |_, _| Ok(()), None);
    fn debug_motion_controls_matches_its_golden_trace() =
        run_scenario("debug_motion_controls", |_, _| Ok(()), None);
    fn two_character_visibility__opposite_faction_matches_its_golden_trace() =
        run_multi_scenario("two_character_visibility__opposite_faction", seed_visibility_world);
    fn game_events_matches_its_golden_trace() =
        run_scenario("game_events", seed_event_world, None);
    fn quest_offers_matches_its_golden_trace() =
        run_scenario("quest_offers", seed_quest_world, None);
    fn quest_debug_controls_matches_its_golden_trace() =
        run_scenario("quest_debug_controls", |_, _| Ok(()), None);
    fn quest_progress_matches_its_golden_trace() =
        run_scenario("quest_progress", seed_barrens_quest_world, None);
    fn quest_sharing_matches_its_golden_trace() =
        run_multi_scenario("quest_sharing", seed_barrens_quest_world);
    fn portal_entry_matches_its_golden_trace() =
        run_multi_scenario("portal_entry", seed_portal_world);
    fn instance_reset_matches_its_golden_trace() =
        run_multi_scenario("instance_reset", seed_instance_world);
    fn quest_log_matches_its_golden_trace() =
        run_scenario("quest_log", seed_quest_world, None);
    fn vendor_transactions_matches_its_golden_trace() =
        run_scenario("vendor_transactions", seed_transaction_world, None);
    fn equipment_display_matches_its_golden_trace() =
        run_scenario("equipment_display", seed_inventory_world, None);
    fn vendor_offers_matches_its_golden_trace() =
        run_scenario("vendor_offers", seed_transaction_world, None);
    fn quest_completion_matches_its_golden_trace() =
        run_scenario("quest_completion", seed_quest_transaction_world, None);
    fn quest_reward_matches_its_golden_trace() =
        run_scenario("quest_reward", seed_quest_transaction_world, None);
    fn chat_messages_matches_its_golden_trace() =
        run_multi_scenario("chat_messages", seed_chat_world);
    fn bug_reports_matches_its_golden_trace() =
        run_scenario("bug_reports", |_, _| Ok(()), None);
    fn cast_and_interrupt_matches_its_golden_trace() =
        run_scenario("cast_and_interrupt", seed_spell_world, None);
    fn white_melee_outcomes_matches_its_golden_trace() = super::rolls::public_seeds();
    fn spell_direct_damage_outcomes_matches_its_golden_trace() =
        super::spell_rolls::public_seeds();
    fn mail_delivery_matches_its_golden_trace() =
        run_multi_scenario("mail_delivery", seed_social_world);
    fn channel_membership_matches_its_golden_trace() =
        run_multi_scenario("channel_membership", seed_chat_world);
    fn corpse_loot_matches_its_golden_trace() =
        run_scenario("corpse_loot", seed_corpse_world, None);
    fn faction_debug_controls_matches_its_golden_trace() =
        run_scenario("faction_debug_controls", |_, _| Ok(()), None);
    fn faction_preferences_matches_its_golden_trace() =
        run_multi_scenario("faction_preferences", seed_faction_world);
    fn gameobject_interaction_matches_its_golden_trace() =
        run_scenario("gameobject_interaction", seed_gameobject_world, None);
    fn gossip_conditions_matches_its_golden_trace() =
        run_scenario("gossip_conditions", seed_gossip_world, None);
    fn gossip_menu_matches_its_golden_trace() =
        run_scenario("gossip_menu", seed_gossip_world, None);
    fn friends_and_ignores_matches_its_golden_trace() =
        run_multi_scenario("friends_and_ignores", seed_social_world);
    fn legacy_macro_request_matches_its_golden_trace() =
        run_scenario("legacy_macro_request", |_, _| Ok(()), None);
    fn legacy_spell_controls_matches_its_golden_trace() =
        run_scenario("legacy_spell_controls", |_, _| Ok(()), None);
    fn lottery_requests_matches_its_golden_trace() =
        run_scenario("lottery_requests", |_, _| Ok(()), None);
    fn minigame_requests_matches_its_golden_trace() =
        run_scenario("minigame_requests", |_, _| Ok(()), None);
    fn pet_debug_controls_matches_its_golden_trace() =
        run_scenario("pet_debug_controls", |_, _| Ok(()), None);
    fn meeting_stone_matches_its_golden_trace() =
        run_multi_scenario("meeting_stone", seed_social_world);
    fn guild_petitions_matches_its_golden_trace() =
        run_multi_scenario("guild_petitions", seed_social_world);
    fn readable_pages_matches_its_golden_trace() =
        run_scenario("readable_pages", seed_social_world, None);
    fn world_queries_matches_its_golden_trace() =
        run_scenario("world_queries", seed_query_world, None);
    fn rear_offhand_swing_matches_its_golden_trace() =
        run_multi_scenario("rear_offhand_swing", seed_rear_offhand_world);
    fn raid_management_matches_its_golden_trace() =
        run_multi_scenario("raid_management", seed_social_world);
    fn mailbox_matches_its_golden_trace() =
        run_multi_scenario("mailbox", seed_social_world);
    fn gm_tickets_matches_its_golden_trace() =
        run_scenario("gm_tickets", seed_social_world, None);
    fn guild_authority_matches_its_golden_trace() =
        run_multi_scenario("guild_authority", seed_social_world);
    fn guild_emblem_matches_its_golden_trace() =
        run_multi_scenario("guild_emblem", seed_social_world);
    fn guild_membership_matches_its_golden_trace() =
        run_multi_scenario("guild_membership", seed_social_world);
    fn guild_roster_matches_its_golden_trace() =
        run_multi_scenario("guild_roster", seed_social_world);
    fn pet_stables_matches_its_golden_trace() =
        run_scenario("pet_stables", seed_pet_world, None);
    fn unavailable_pet_controls_matches_its_golden_trace() =
        run_scenario("unavailable_pet_controls", seed_pet_world, None);
    fn auction_house_matches_its_golden_trace() =
        run_multi_scenario("auction_house", seed_inventory_world);
    fn direct_trade_matches_its_golden_trace() =
        run_multi_scenario("direct_trade", seed_inventory_world);
    fn hunter_pet_rename_matches_its_golden_trace() =
        run_scenario("hunter_pet_rename", seed_pet_world, None);
    fn spell_cast_channel_matches_its_golden_trace() =
        run_scenario("spell_cast_channel", seed_spell_cast_world, None);
    fn spell_cast_kinds_matches_its_golden_trace() =
        run_scenario("spell_cast_kinds", seed_spell_cast_world, None);
    fn spell_learning_links_matches_its_golden_trace() =
        run_scenario("spell_learning_links", seed_spell_learning_world, None);
    fn time_and_played_matches_its_golden_trace() =
        run_scenario("time_and_played", |_, _| Ok(()), None);
    fn time_controls_matches_its_golden_trace() =
        run_scenario("time_controls", |_, _| Ok(()), None);
    fn trainer_offers_matches_its_golden_trace() =
        run_scenario("trainer_offers", seed_trainer_world, None);
    fn trainer_purchases_matches_its_golden_trace() =
        run_scenario("trainer_purchases", seed_trainer_world, None);
    fn skill_unlearning_matches_its_golden_trace() =
        run_scenario("skill_unlearning", seed_skill_world, None);
    fn legacy_session_requests_matches_its_golden_trace() =
        run_scenario("legacy_session_requests", |_, _| Ok(()), None);
    fn account_controls_matches_its_golden_trace() =
        run_scenario("account_controls", |_, _| Ok(()), None);
    fn character_presence_matches_its_golden_trace() =
        run_scenario("character_presence", |_, _| Ok(()), None);
    fn character_progression_matches_its_golden_trace() =
        run_scenario("character_progression", |_, _| Ok(()), None);
    fn corpse_controls_matches_its_golden_trace() =
        run_scenario("corpse_controls", |_, _| Ok(()), None);
    fn creature_controls_matches_its_golden_trace() =
        run_scenario("creature_controls", |_, _| Ok(()), None);
    fn item_inspection_matches_its_golden_trace() =
        run_multi_scenario("item_inspection", seed_inventory_world);
    fn item_controls_matches_its_golden_trace() =
        run_scenario("item_controls", |_, _| Ok(()), None);
    fn operator_commands_matches_its_golden_trace() =
        run_scenario("operator_commands", |_, _| Ok(()), None);
    fn world_controls_matches_its_golden_trace() =
        run_scenario("world_controls", |_, _| Ok(()), None);
    fn character_management_matches_its_golden_trace() =
        run_scenario("character_management", seed_character_management_world, None);
    fn account_preferences_matches_its_golden_trace() =
        run_multi_scenario("account_preferences", |shard, _| {
            // The reference warrior enters the world in Battle Stance, which needs the stance Forms.
            shard.assert_call("debug_seed_warrior_forms", &[]);
            Ok(())
        });
    fn world_entry_matches_its_golden_trace() =
        run_multi_scenario("world_entry", |shard, _| {
            // The reference warrior enters the world in Battle Stance, which needs the stance Forms.
            shard.assert_call("debug_seed_warrior_forms", &[]);
            Ok(())
        });
    fn who_search_matches_its_golden_trace() =
        run_multi_scenario("who_search", seed_social_world);
    fn pvp_debug_controls_matches_its_golden_trace() =
        run_scenario("pvp_debug_controls", |_, _| Ok(()), None);
    fn battleground_entry_matches_its_golden_trace() =
        run_multi_scenario("battleground_entry", seed_battleground_world);
    fn battleground_state_matches_its_golden_trace() =
        run_multi_scenario("battleground_state", seed_battleground_world);
    fn battleground_queue_matches_its_golden_trace() =
        run_scenario("battleground_queue", seed_battleground_world, None);
    fn ammunition_matches_its_golden_trace() =
        run_scenario("ammunition", seed_inventory_world, None);
    fn world_loot_matches_its_golden_trace() =
        run_scenario("world_loot", seed_world_loot_world, None);
    fn pvp_flags_and_honor_matches_its_golden_trace() =
        run_multi_scenario("pvp_flags_and_honor", seed_warrior_world);
    fn chat_emotes_matches_its_golden_trace() =
        run_multi_scenario("chat_emotes", seed_social_world);
    fn channel_settings_matches_its_golden_trace() =
        run_multi_scenario("channel_settings", seed_social_world);
    fn talent_learning_matches_its_golden_trace() =
        run_scenario("talent_learning", seed_talent_world, None);
}

fn seed_spell_learning_world(
    shard: &Standalone,
    scenario: &wire_client::scenario::Scenario,
) -> Result<()> {
    seed_transaction_world(shard, scenario)?;
    seed_statements(shard, super::spell_learning_world::STATEMENTS)
}

fn seed_talent_world(shard: &Standalone, scenario: &wire_client::scenario::Scenario) -> Result<()> {
    seed_trainer_world(shard, scenario)?;
    seed_statements(shard, super::talent_world::STATEMENTS)
}

fn seed_instance_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    #[expect(
        clippy::approx_constant,
        reason = "preserve the recorded Stockade entrance orientation"
    )]
    const STOCKADE_ORIENTATION: f64 = 6.28319;
    for (id, map_type, name) in [(0, 0, "Eastern Kingdoms"), (34, 1, "Stormwind Stockade")] {
        shard.insert_row(
            "game_map",
            &[
                ("id", &id),
                ("player_limit", &10),
                ("map_type", &map_type),
                ("name", &name),
            ],
        );
    }
    for (trigger, from, at, to, target, o) in [
        (
            101,
            0,
            (-8761.85, 848.557, 87.8052),
            34,
            (48.9849, 0.483882, -16.3942),
            STOCKADE_ORIENTATION,
        ),
        (
            503,
            34,
            (48.9849, 0.483882, -16.3942),
            0,
            (-8766.11, 845.499, 87.9952),
            3.83972,
        ),
    ] {
        shard.insert_row(
            "game_area_trigger",
            &[
                ("id", &trigger),
                ("map_id", &from),
                ("x", &at.0),
                ("y", &at.1),
                ("z", &at.2),
                ("radius", &10.0),
            ],
        );
        shard.insert_row(
            "game_areatrigger_teleport",
            &[
                ("trigger_id", &trigger),
                ("target_map", &to),
                ("x", &target.0),
                ("y", &target.1),
                ("z", &target.2),
                ("o", &o),
                ("name", &"Stormwind Stockade"),
            ],
        );
    }
    Ok(())
}

// Ragefire Chasm entrance in Orgrimmar, trigger 2230. Both actors are within the volume.
fn seed_portal_world(shard: &Standalone, _: &wire_client::scenario::Scenario) -> Result<()> {
    shard.assert_sql(super::battleground_world::ORC_WARRIOR_START);
    seed_start_outfits(shard, &BTreeSet::from([2]))?;
    for (id, kind, name) in [(1, 0, "Kalimdor"), (389, 1, "Ragefire Chasm")] {
        shard.insert_row(
            "game_map",
            &[
                ("id", &id),
                ("player_limit", &5),
                ("map_type", &kind),
                ("name", &name),
            ],
        );
    }
    shard.insert_row(
        "game_area_trigger",
        &[
            ("id", &2230),
            ("map_id", &1),
            ("x", &1818.4),
            ("y", &-4427.26),
            ("z", &-10.4478),
            ("radius", &5.0),
        ],
    );
    shard.insert_row(
        "game_areatrigger_teleport",
        &[
            ("trigger_id", &2230),
            ("target_map", &389),
            ("required_level", &8),
            ("x", &0.797643),
            ("y", &-8.23429),
            ("z", &-15.5288),
            ("o", &4.71239),
            ("name", &"Ragefire Chasm"),
        ],
    );
    Ok(())
}
