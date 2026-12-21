use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use anyhow::{anyhow, bail, ensure, Context, Result};
use lyracore_test_support::{
    NativeAudience, NativePacket, ReducerConnection, Standalone, WorldSessionObserver,
};
use serde::Deserialize;
use serde_json::json;
use wire_client::runner::{MultiTransport, Transport};
use wire_client::scenario::{FixtureVerb, Observation, Position, QuestState, Scenario};

use super::properties::{self, Batch, CreateContext, Packet, Projection};
use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;

#[derive(Deserialize)]
struct CreateRow {
    packet_id: u64,
    newly_added: bool,
    layer: u8,
    gameobject_type: u8,
}

pub struct OperatorTransport {
    connection: ReducerConnection,
    guid: u64,
    fixtures: BTreeMap<String, u64>,
    opening: Vec<Observation>,
    delivery: Delivery,
    pending: VecDeque<(u16, Vec<u8>)>,
    batches: Vec<Batch>,
    projections: BTreeMap<u64, Projection>,
    virtual_micros: u64,
    /// A request failed as a reducer error, which ends the World Session: nothing reaches the
    /// client after it.
    ended: bool,
}

impl OperatorTransport {
    pub fn prepare(shard: &Standalone, scenario: &Scenario) -> Result<Self> {
        scenario.validate()?;
        let Some(first @ FixtureVerb::Character { level, at, .. }) = scenario.fixtures.first()
        else {
            bail!("first fixture must be a Character");
        };
        let prepare = match scenario.id.as_str() {
            "spell_cast_kinds" | "spell_cast_channel" => prepare_combat_character,
            _ => prepare_character,
        };
        let guid = prepare(shard, shard.shard_name(), "CONFORMANCE", first)?;
        let fixtures = prepare_fixtures(shard, guid, &scenario.fixtures[1..], at)?;
        let at = login_position(shard, guid, at);
        let mut transport = Self::connect(shard, guid, fixtures)?;
        verify_pet_opening(shard, &transport.opening, guid, &scenario.fixtures)?;
        let items = verify_opening(&transport.opening, guid, &scenario.fixtures)?;
        transport.fixtures.extend(items);
        let character = &shard.query_rows(&format!(
            "SELECT * FROM game_world_entity WHERE guid = {guid}"
        ))[0];
        ensure!(
            character["level"].parse::<u8>()? == *level,
            "fixture level did not apply"
        );
        ensure!(
            character["map_id"].parse::<u32>()? == at.map,
            "fixture map did not apply"
        );
        for (field, expected) in [
            ("x", at.x),
            ("y", at.y),
            ("z", at.z),
            ("orientation", at.orientation),
        ] {
            ensure!(
                (character[field].parse::<f32>()? - expected).abs() < 0.001,
                "fixture {field} did not apply"
            );
        }
        Ok(transport)
    }

    pub(super) fn connect(
        shard: &Standalone,
        guid: u64,
        fixtures: BTreeMap<String, u64>,
    ) -> Result<Self> {
        let mut connection = shard.connect_reducers(&[
            "SELECT * FROM game_native_packet",
            "SELECT * FROM game_native_conformance_projection",
            "SELECT * FROM game_native_conformance_create",
        ]);
        connection
            .call("native_world_open", json!([42]))
            .map_err(|e| anyhow!(e))?;
        connection.drain_packets();
        connection
            .call("debug_native_enter_world_unconfirmed", json!([guid]))
            .map_err(|e| anyhow!(e))?;
        let mut transport = Self {
            delivery: Delivery::new(connection.connection_id()),
            connection,
            guid,
            fixtures,
            opening: Vec::new(),
            pending: VecDeque::new(),
            batches: Vec::new(),
            projections: BTreeMap::new(),
            virtual_micros: 0,
            ended: false,
        };
        transport.capture()?;
        transport.opening = transport
            .pending
            .drain(..)
            .map(|(opcode, body)| Observation::opening(opcode, &body))
            .collect();
        Ok(transport)
    }

    pub fn batches(&self) -> &[Batch] {
        &self.batches
    }

    pub(super) fn capture(&mut self) -> Result<()> {
        self.capture_after(0)
    }

    fn capture_after(&mut self, advance_micros: u64) -> Result<()> {
        // The call is a barrier for earlier packet transactions on this recipient's socket.
        let projected = self
            .connection
            .call(
                "debug_native_project",
                json!([
                    std::env::var_os("LYRACORE_CONFORMANCE_FULL_PROJECTION").is_some(),
                    advance_micros
                ]),
            )
            .map_err(|error| anyhow!(error))?;
        self.connection
            .drain_inserts("game_native_conformance_projection");
        let rows = self.connection.drain_packets();
        let packets = self.delivery.route_rows(&rows)?;
        let mut projections = BTreeMap::new();
        for row in projected.inserts("game_native_conformance_projection") {
            let (guid, object_type, owner_guid, same_raid, body, extra): (
                u64,
                u8,
                u64,
                bool,
                String,
                String,
            ) = serde_json::from_str(row.get())?;
            let fields = if body.is_empty() {
                self.projections
                    .get(&guid)
                    .context("projection reused before its first encoding")?
                    .fields
                    .clone()
            } else {
                let mut fields = BTreeMap::new();
                for body in [&body, &extra] {
                    if !body.is_empty() {
                        for update in properties::updates(0x00a9, &decode_hex(body)?)? {
                            fields.extend(update.fields);
                        }
                    }
                }
                fields.into()
            };
            projections.insert(
                guid,
                Projection {
                    fields,
                    object_type,
                    owner_guid,
                    same_raid,
                    special_info: false,
                },
            );
        }
        let creates = self
            .connection
            .drain_inserts("game_native_conformance_create")
            .into_iter()
            .map(|row| {
                let row: CreateRow = serde_json::from_str(row.get())?;
                Ok((
                    row.packet_id,
                    CreateContext {
                        newly_added: row.newly_added,
                        layer: row.layer,
                        gameobject_type: row.gameobject_type,
                    },
                ))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        self.projections = projections.clone();
        self.batches.push(Batch {
            recipient: self.guid,
            reset: self.batches.is_empty(),
            packets: packets.clone(),
            projections,
            creates,
        });
        if !self.ended {
            for packet in packets {
                self.pending
                    .push_back((packet.opcode, decoder_body(packet.opcode, packet.body)?));
            }
        }
        Ok(())
    }
}

/// The pinned reference decoder expects vmangos's wider cooldown fields.
/// Read the client layout (benilla-re 0x4bd990) and widen only those integers
/// on the decoder copy. Property batches retain the exact delivered bytes.
fn decoder_body(opcode: u16, mut body: Vec<u8>) -> Result<Vec<u8>> {
    if opcode != lyracore_protocol::codec::SMSG_PET_SPELLS_OPCODE || body == [0; 8] {
        return Ok(body);
    }
    // GUID, duration, four mode bytes, ten buttons, then packed known spells.
    const SPELL_COUNT: usize = 8 + 4 + 4 + 10 * 4;
    let spells = *body.get(SPELL_COUNT).context("missing pet spell count")?;
    let offset = SPELL_COUNT + 1 + usize::from(spells) * 4;
    let count = *body.get(offset).context("missing pet cooldown count")?;
    ensure!(
        body.len() == offset + 1 + usize::from(count) * 12,
        "invalid client pet cooldown list"
    );
    let rows = body.split_off(offset + 1);
    body.push(0);
    for row in rows.chunks_exact(12) {
        body.extend_from_slice(&row[..2]);
        body.extend_from_slice(&[0, 0]);
        body.extend_from_slice(&row[2..]);
    }
    Ok(body)
}

#[test]
fn final_login_decodes_the_client_pet_bar_with_and_without_cooldowns() -> Result<()> {
    use lyracore_protocol::codec::{build_pet_spells, PetCooldown, PetSpellsView};
    use wire_client::decode::Field;
    let mut view = PetSpellsView {
        pet_guid: 0xf140_0000_0000_0007,
        duration_ms: 0,
        react: 1,
        command: 1,
        buttons: [0; 10],
        spells: vec![0x0100_22ab, 0x0100_4347],
        cooldowns: vec![],
    };
    for count in 0..=2 {
        let (opcode, raw) = build_pet_spells(&view);
        let decoded = decoder_body(opcode, raw.clone())?;
        let opening = Observation::opening(opcode, &decoded);
        assert_eq!(opening.pet_bar(), Some(view.pet_guid));
        let fields = &opening.packet.fields;
        assert_eq!(
            fields["spells"],
            Field::List(
                view.spells
                    .iter()
                    .map(|&id| Field::Unsigned(id.into()))
                    .collect()
            )
        );
        let Field::List(rows) = &fields["cooldowns"] else {
            panic!("expected cooldown rows")
        };
        assert_eq!(rows.len(), count);
        for (row, expected) in rows.iter().zip(&view.cooldowns) {
            let Field::Object(row) = row else {
                panic!("expected cooldown")
            };
            assert_eq!(row["spell"], Field::Unsigned(expected.spell.into()));
            assert_eq!(row["category"], Field::Unsigned(expected.category.into()));
            assert_eq!(row["cooldown"], Field::TimeMs(expected.spell_ms.into()));
            assert_eq!(
                row["category_cooldown"],
                Field::TimeMs(expected.category_ms.into())
            );
        }
        assert!(decoder_body(opcode, raw[..raw.len() - 1].to_vec()).is_err());
        view.cooldowns.push(PetCooldown {
            spell: 17223 + count as u32,
            category: 12,
            spell_ms: 1234,
            category_ms: 8765,
        });
    }
    assert_eq!(decoder_body(0x179, vec![0; 8])?, vec![0; 8]);
    Ok(())
}

fn decode_hex(encoded: &str) -> Result<Vec<u8>> {
    ensure!(
        encoded.is_ascii() && encoded.len().is_multiple_of(2),
        "invalid packet hex"
    );
    (0..encoded.len())
        .step_by(2)
        .map(|offset| u8::from_str_radix(&encoded[offset..offset + 2], 16).map_err(Into::into))
        .collect()
}

pub(super) fn prepare_character(
    shard: &Standalone,
    shard_name: &str,
    account_name: &str,
    fixture: &FixtureVerb,
) -> Result<u64> {
    prepare_character_with_history(shard, shard_name, account_name, fixture, |_| {})
}

/// Combat starts after the opening cinematic. A viewer cannot remain a hostile target.
pub(super) fn prepare_combat_character(
    shard: &Standalone,
    shard_name: &str,
    account_name: &str,
    fixture: &FixtureVerb,
) -> Result<u64> {
    prepare_character_with_history(shard, shard_name, account_name, fixture, |guid| {
        shard.assert_sql_database(
            shard_name,
            &format!("UPDATE game_character SET played_total_secs = 1 WHERE guid = {guid}"),
        );
    })
}

fn prepare_character_with_history(
    shard: &Standalone,
    shard_name: &str,
    account_name: &str,
    fixture: &FixtureVerb,
    history: impl FnOnce(u64),
) -> Result<u64> {
    let FixtureVerb::Character {
        name,
        race,
        class,
        level,
        at,
    } = fixture
    else {
        bail!("Character fixture required");
    };
    let credentials = serde_json::to_string(&vec![0u8; 32])?;
    shard.assert_call_database(
        shard_name,
        "provision_account",
        &[
            &serde_json::to_string(account_name)?,
            &credentials,
            &credentials,
        ],
    );
    let account = &shard.query_database_rows(
        shard_name,
        &format!("SELECT id FROM game_account WHERE username = '{account_name}'"),
    )[0]["id"];
    let race = wire_client::cli::parse_race(race)?.as_int().to_string();
    let class = wire_client::cli::parse_class(class)?.as_int().to_string();
    shard.assert_call_database(
        shard_name,
        "create_character",
        &[
            account,
            &serde_json::to_string(name)?,
            &race,
            &class,
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let character = &shard.query_database_rows(
        shard_name,
        &format!("SELECT * FROM game_character WHERE name = '{name}'"),
    )[0];
    ensure!(
        character["race"] == race && character["class"] == class,
        "fixture race or class did not apply"
    );
    let guid = character["guid"].parse::<u64>()?;
    shard.assert_call_database(
        shard_name,
        "debug_set_level",
        &[&guid.to_string(), &level.to_string()],
    );
    // The reference logs out after setup. Even at level one, the logout wait
    // fills inactive energy (Player.cpp:2283,16479). Our setup takes no ticks.
    // Stage the saved pool before history overrides and the live entity copy.
    shard.assert_sql_database(
        shard_name,
        &format!("UPDATE game_character SET hidden_energy = 100 WHERE guid = {guid}"),
    );
    history(guid);
    shard.assert_call_database(
        shard_name,
        "debug_spawn_player_entity",
        &[&guid.to_string()],
    );
    // The reference GM levels a logged-in Character with its starting passives active.
    // Creation already taught Endurance. Apply it before login saves the staged entity's health.
    if race == "6" {
        let endurance = super::barrens_quest_world::ENDURANCE;
        let spells = shard.query_database_rows(
            shard_name,
            &format!(
                "SELECT spell_id FROM game_createinfo_spell WHERE race = {race} AND class = {class} AND spell_id = {endurance}"
            ),
        );
        if !spells.is_empty() {
            shard.assert_call_database(
                shard_name,
                "debug_apply_known_passives",
                &[&guid.to_string()],
            );
        }
    }
    place_character(shard, shard_name, guid, at);
    Ok(guid)
}

fn place_character(shard: &Standalone, shard_name: &str, guid: u64, at: &Position) {
    shard.assert_call_database(
        shard_name,
        "debug_teleport",
        &[
            &guid.to_string(),
            &at.map.to_string(),
            &at.x.to_string(),
            &at.y.to_string(),
            &at.z.to_string(),
            &at.orientation.to_string(),
        ],
    );
}

// The reference GM spawns nearby fixtures before the Character logs back in. Only the
// Character passes through MariaDB's FLOAT text conversion (my_gcvt, FLT_DIG significant
// digits) and Player::LoadFromDB's Field::GetFloat before the opening packets.
fn login_position(shard: &Standalone, guid: u64, at: &Position) -> Position {
    let original = [at.x, at.y, at.z, at.orientation];
    let saved = original.map(saved_coordinate);
    let [x, y, z, orientation] = saved;
    let position = Position {
        map: at.map,
        x,
        y,
        z,
        orientation,
    };
    if saved != original {
        place_character(shard, shard.shard_name(), guid, &position);
    }
    position
}

fn saved_coordinate(value: f32) -> f32 {
    format!("{value:.5e}")
        .parse()
        .expect("formatted coordinate")
}

#[test]
fn fixture_login_preserves_six_significant_digits_at_every_magnitude() {
    assert_eq!(saved_coordinate(-10_515.46), -10_515.5);
    assert_eq!(saved_coordinate(-1_261.65), -1_261.65);
    assert_eq!(saved_coordinate(253.0858), 253.086);
    assert_eq!(saved_coordinate(0.001234567), 0.00123457);
    assert_eq!(saved_coordinate(0.0), 0.0);
}

fn prepare_fixtures(
    shard: &Standalone,
    guid: u64,
    verbs: &[FixtureVerb],
    at: &Position,
) -> Result<BTreeMap<String, u64>> {
    let mut fixtures = BTreeMap::new();
    for fixture in verbs {
        match fixture {
            FixtureVerb::Character { .. } => bail!("duplicate Character fixture"),
            FixtureVerb::Money { copper } => {
                shard.assert_call("debug_set_money", &[&guid.to_string(), &copper.to_string()]);
                let rows = shard.query_rows(&format!(
                    "SELECT money FROM game_character WHERE guid = {guid}"
                ));
                ensure!(
                    rows[0]["money"].parse::<u32>()? == *copper,
                    "fixture money did not apply"
                );
            }
            FixtureVerb::Quest { entry, .. } => {
                shard.assert_call(
                    "debug_grant_quest",
                    &[&guid.to_string(), &entry.to_string()],
                );
            }
            FixtureVerb::Item { entry, count, .. } => {
                shard.assert_call(
                    "debug_grant_item",
                    &[&guid.to_string(), &entry.to_string(), &count.to_string()],
                );
            }
            FixtureVerb::Spell { spell_id } => {
                shard.assert_call(
                    "debug_learn_spell",
                    &[&guid.to_string(), &spell_id.to_string()],
                );
            }
            FixtureVerb::GameEvent { event, state } => {
                use wire_client::scenario::EventState;
                let reducer = match state {
                    EventState::Start => "debug_event_start",
                    EventState::Stop => "debug_event_stop",
                };
                shard.assert_call(reducer, &[&event.to_string()]);
            }
            FixtureVerb::KnownFlightNode { node_id } => {
                shard.assert_call(
                    "debug_learn_taxi_node",
                    &[&guid.to_string(), &node_id.to_string()],
                );
                let rows = shard.query_rows(&format!(
                    "SELECT node_id FROM game_character_taxi_node WHERE character_guid = {guid}"
                ));
                ensure!(
                    rows.iter().any(|row| row["node_id"] == node_id.to_string()),
                    "fixture node did not apply"
                );
            }
            FixtureVerb::Creature { id, entry, offset } => {
                let creature =
                    spawn_fixture(shard, guid, "debug_spawn_at_feet", id, *entry, *offset, at)?;
                fixtures.insert(id.clone(), creature["guid"].parse()?);
            }
            FixtureVerb::CreatureCorpse { id, entry, offset } => {
                let corpse = spawn_fixture(
                    shard,
                    guid,
                    "debug_spawn_corpse_at_feet",
                    id,
                    *entry,
                    *offset,
                    at,
                )?;
                ensure!(
                    corpse["dead"] == "true" && corpse["health"] == "0",
                    "corpse fixture {id} is alive"
                );
                fixtures.insert(id.clone(), corpse["guid"].parse()?);
            }
            FixtureVerb::Gameobject { id, entry, offset } => {
                let gameobject = spawn_fixture(
                    shard,
                    guid,
                    "debug_spawn_gameobject_at_feet",
                    id,
                    *entry,
                    *offset,
                    at,
                )?;
                ensure!(
                    gameobject["state"] == "0",
                    "gameobject fixture {id} is not closed"
                );
                fixtures.insert(id.clone(), gameobject["guid"].parse()?);
            }
            FixtureVerb::Pet { entry } => {
                shard.assert_call("debug_grant_pet", &[&guid.to_string(), &entry.to_string()]);
                let rows = shard.query_rows(&format!(
                    "SELECT creature_entry FROM game_hunter_pet WHERE owner_guid = {guid}"
                ));
                ensure!(
                    rows.len() == 1 && rows[0]["creature_entry"] == entry.to_string(),
                    "pet fixture did not apply"
                );
            }
            // The harness adds Fixture Verbs before tier 1 can apply them. A scenario that uses
            // one stays unmeasured until a test wires it.
            #[allow(unreachable_patterns)]
            other => bail!("tier 1 cannot apply fixture {other:?} yet"),
        }
    }
    let expected: Vec<_> = verbs
        .iter()
        .filter_map(|verb| match verb {
            FixtureVerb::Quest { entry, .. } => Some(*entry),
            _ => None,
        })
        .collect();
    if !expected.is_empty() {
        let mut rows = shard.query_rows(&format!(
            "SELECT * FROM game_character_quest WHERE character_guid = {guid}"
        ));
        rows.sort_by_key(|row| row["id"].parse::<u64>().unwrap());
        ensure!(
            rows.len() == expected.len(),
            "quest fixture log length differs"
        );
        for (row, entry) in rows.iter().zip(expected) {
            ensure!(
                row["quest_entry"].parse::<u32>()? == entry,
                "quest fixture order differs"
            );
            ensure!(
                row["rewarded"] == "false"
                    && row["failed"] == "false"
                    && row["deadline_micros"] == "0",
                "quest fixture state differs"
            );
            let counts = &row["counts"];
            if entry == 1526 {
                // The world_loot quest grants its first delivery item (6653) on accept.
                // The second (6655) must still be missing before opening the corpse.
                ensure!(counts == "10", "unexpected quest 1526 progress: {counts}");
            } else {
                ensure!(
                    counts.bytes().all(|count| count == b'0'),
                    "quest fixture {entry} has unexpected progress: {counts}"
                );
            }
        }
    }
    Ok(fixtures)
}

/// Calls `reducer` to spawn one fixture of `entry` at the Character's forward `offset` and returns
/// its new row: a creature from `game_world_entity`, a gameobject from `game_gameobject`.
fn spawn_fixture(
    shard: &Standalone,
    guid: u64,
    reducer: &str,
    id: &str,
    entry: u32,
    offset: f32,
    at: &Position,
) -> Result<BTreeMap<String, String>> {
    let query = if reducer == "debug_spawn_gameobject_at_feet" {
        format!("SELECT * FROM game_gameobject WHERE template_entry = {entry}")
    } else {
        format!("SELECT * FROM game_world_entity WHERE entry = {entry}")
    };
    let before: BTreeSet<_> = shard
        .query_rows(&query)
        .into_iter()
        .map(|row| row["guid"].clone())
        .collect();
    shard.assert_call(
        reducer,
        &[&guid.to_string(), &entry.to_string(), &offset.to_string()],
    );
    let mut spawned: Vec<_> = shard
        .query_rows(&query)
        .into_iter()
        .filter(|row| !before.contains(&row["guid"]))
        .collect();
    ensure!(spawned.len() == 1, "fixture {id} did not spawn one object");
    let object = spawned.remove(0);
    ensure!(
        object["map_id"].parse::<u32>()? == at.map && object["instance_id"] == "0",
        "fixture {id} partition differs"
    );
    for (field, expected) in [
        ("x", at.x + offset * at.orientation.cos()),
        ("y", at.y + offset * at.orientation.sin()),
        ("z", at.z),
    ] {
        ensure!(
            (object[field].parse::<f32>()? - expected).abs() < 0.01,
            "fixture {id} {field} differs"
        );
    }
    Ok(object)
}

/// The final login shows the Character its pet fixture, as the adapters check: its pet bar.
fn verify_pet_opening(
    shard: &Standalone,
    opening: &[Observation],
    guid: u64,
    fixtures: &[FixtureVerb],
) -> Result<()> {
    if !fixtures
        .iter()
        .any(|fixture| matches!(fixture, FixtureVerb::Pet { .. }))
        || opening
            .iter()
            .any(|observation| observation.pet_bar().is_some())
    {
        return Ok(());
    }
    let durable = shard.query_rows(&format!(
        "SELECT pet_id, presence, level FROM game_hunter_pet WHERE owner_guid = {guid}"
    ));
    let live = shard.query_rows(&format!(
        "SELECT guid, entry, dead FROM game_world_entity WHERE owner_guid = {guid}"
    ));
    let opcodes: Vec<_> = opening
        .iter()
        .map(|observation| format!("{:#x}", observation.packet.opcode))
        .collect();
    bail!("pet fixture has no final login pet bar: pet {durable:?}, live {live:?}, opening {opcodes:?}")
}

fn verify_opening(
    opening: &[Observation],
    guid: u64,
    fixtures: &[FixtureVerb],
) -> Result<BTreeMap<String, u64>> {
    verify_quest_opening(opening, guid, fixtures)?;
    if fixtures
        .iter()
        .any(|fixture| matches!(fixture, FixtureVerb::Spell { .. }))
    {
        let mut verified = false;
        for observation in opening {
            verified |= spell_snapshot_matches(observation, fixtures)?;
        }
        ensure!(verified, "spell fixture has no final login spell list");
    }
    if fixtures
        .iter()
        .any(|fixture| matches!(fixture, FixtureVerb::Item { .. }))
    {
        return item_fixture_bindings(opening, guid, fixtures)?
            .context("item fixture missing from final login backpack snapshot");
    }
    Ok(BTreeMap::new())
}

fn item_fixture_bindings(
    opening: &[Observation],
    guid: u64,
    fixtures: &[FixtureVerb],
) -> Result<Option<BTreeMap<String, u64>>> {
    use wire_client::decode::Field;
    let mut inventory = None;
    let mut items = BTreeMap::new();
    for observation in opening {
        let Some(Field::List(objects)) = observation.packet.fields.get("objects") else {
            continue;
        };
        for object in objects {
            let Field::Object(object) = object else {
                continue;
            };
            if !matches!(object.get("kind"), Some(Field::Unsigned(2 | 3))) {
                continue;
            }
            let (Some(Field::Guid(subject)), Some(Field::Object(values))) =
                (object.get("guid"), object.get("values"))
            else {
                continue;
            };
            if *subject == guid {
                inventory = Some(values);
            }
            if *subject >> 48 == 0x4000 {
                items.insert(*subject, values);
            }
        }
    }
    let Some(inventory) = inventory else {
        return Ok(None);
    };
    let word = |values: &BTreeMap<String, Field>, index| -> Result<u64> {
        match values.get(&format!("field_{index}")) {
            Some(Field::Unsigned(value)) => Ok(*value),
            None => Ok(0),
            _ => bail!("item fixture field has the wrong type"),
        }
    };
    let mut bindings = BTreeMap::new();
    for fixture in fixtures {
        let FixtureVerb::Item { id, entry, count } = fixture else {
            continue;
        };
        let mut matching = Vec::new();
        // Build 5875 backpack slots 23..39 use GUID pairs starting at field 486.
        for slot in 23..39 {
            let item_guid =
                word(inventory, 486 + slot * 2)? | (word(inventory, 487 + slot * 2)? << 32);
            let Some(values) = items.get(&item_guid) else {
                continue;
            };
            if word(values, 3)? != u64::from(*entry) {
                continue;
            }
            ensure!(
                word(values, 6)? | (word(values, 7)? << 32) == guid,
                "item fixture has the wrong owner"
            );
            ensure!(
                word(values, 14)? == u64::from(*count),
                "item fixture has the wrong count"
            );
            matching.push(item_guid);
        }
        ensure!(
            matching.len() <= 1,
            "item fixture must occupy one backpack stack"
        );
        let Some(item_guid) = matching.first() else {
            return Ok(None);
        };
        bindings.insert(id.clone(), *item_guid);
    }
    Ok(Some(bindings))
}

fn spell_snapshot_matches(observation: &Observation, fixtures: &[FixtureVerb]) -> Result<bool> {
    use wire_client::decode::Field;
    if observation.packet.opcode != 298 {
        return Ok(false);
    }
    let Some(Field::List(spells)) = observation.packet.fields.get("spells") else {
        bail!("final login spell list did not decode");
    };
    for fixture in fixtures {
        if let FixtureVerb::Spell { spell_id } = fixture {
            let present = spells.iter().any(|spell| matches!(spell, Field::Object(fields) if fields.get("id") == Some(&Field::Unsigned((*spell_id).into()))));
            ensure!(
                present,
                "spell fixture {spell_id} missing from final login spell list"
            );
        }
    }
    Ok(true)
}

fn verify_quest_opening(
    opening: &[Observation],
    guid: u64,
    fixtures: &[FixtureVerb],
) -> Result<()> {
    use wire_client::decode::Field;
    let quests: Vec<_> = fixtures
        .iter()
        .filter_map(|fixture| match fixture {
            FixtureVerb::Quest { entry, state } => Some((*entry, *state)),
            _ => None,
        })
        .collect();
    if quests.is_empty() {
        return Ok(());
    }
    for observation in opening {
        let Some(Field::List(objects)) = observation.packet.fields.get("objects") else {
            continue;
        };
        for object in objects {
            let Field::Object(object) = object else {
                continue;
            };
            if object.get("guid") != Some(&Field::Guid(guid))
                || !matches!(object.get("kind"), Some(Field::Unsigned(2 | 3)))
            {
                continue;
            }
            let Some(Field::Object(values)) = object.get("values") else {
                bail!("Character CREATE has no values");
            };
            return verify_quest_words(values, &quests);
        }
    }
    bail!("quest fixture has no Character CREATE")
}

fn verify_quest_words(
    values: &BTreeMap<String, wire_client::decode::Field>,
    quests: &[(u32, QuestState)],
) -> Result<()> {
    use wire_client::decode::Field;
    // Build 5875 has 20 quest slots, three words each, beginning at field 198.
    for slot in 0..20 {
        for offset in 0..3 {
            let field = format!("field_{}", 198 + slot * 3 + offset);
            let expected = if offset == 0 {
                quests.get(slot).map_or(0, |(entry, _)| u64::from(*entry))
            } else if offset == 1
                && quests
                    .get(slot)
                    .is_some_and(|(_, state)| matches!(state, QuestState::Complete))
            {
                0x0100_0000
            } else {
                0
            };
            let actual = match values.get(&field) {
                Some(Field::Unsigned(value)) => *value,
                None => 0,
                _ => bail!("quest fixture {field} has the wrong type"),
            };
            ensure!(
                actual == expected,
                "quest fixture {field}: expected {expected}, actual {actual}"
            );
        }
    }
    Ok(())
}

#[test]
fn quest_fixture_requires_ordered_incomplete_slots_and_an_empty_remainder() {
    use wire_client::decode::Field;
    let values = BTreeMap::from([
        ("field_198".into(), Field::Unsigned(7)),
        ("field_201".into(), Field::Unsigned(15)),
    ]);
    assert!(verify_quest_words(
        &values,
        &[(7, QuestState::Incomplete), (15, QuestState::Incomplete)]
    )
    .is_ok());
    assert!(verify_quest_words(
        &values,
        &[(15, QuestState::Incomplete), (7, QuestState::Incomplete)]
    )
    .is_err());
    for (field, value) in [(199, 1), (200, 1), (204, 7), (257, 1)] {
        let mut changed = values.clone();
        changed.insert(format!("field_{field}"), Field::Unsigned(value));
        assert!(verify_quest_words(
            &changed,
            &[(7, QuestState::Incomplete), (15, QuestState::Incomplete)]
        )
        .is_err());
    }
    let mut complete = values.clone();
    complete.insert("field_201".into(), Field::Unsigned(2158));
    complete.insert("field_202".into(), Field::Unsigned(0x0100_0000));
    let quests = [(7, QuestState::Incomplete), (2158, QuestState::Complete)];
    assert!(verify_quest_words(&complete, &quests).is_ok());
    complete.remove("field_202");
    assert!(verify_quest_words(&complete, &quests).is_err());
}

impl Transport for OperatorTransport {
    fn now(&self) -> Duration {
        Duration::from_micros(self.virtual_micros)
    }

    fn fixture_guids(&self) -> BTreeMap<String, u64> {
        self.fixtures.clone()
    }

    fn take_opening(&mut self) -> Vec<Observation> {
        std::mem::take(&mut self.opening)
    }

    fn character_guid(&self) -> u64 {
        self.guid
    }

    fn send(&mut self, opcode: u32, body: &[u8]) -> Result<()> {
        if self.ended {
            return self.capture();
        }
        match self
            .connection
            .call("native_world_receive", json!([opcode, body]))
        {
            Ok(_) => (),
            Err(reason) => match reason.strip_prefix("native_reply:") {
                Some(reply) => {
                    let packets: Vec<(u16, Vec<u8>)> = serde_json::from_str(reply)?;
                    self.connection
                        .call("native_world_reply", json!([packets]))
                        .map_err(|e| anyhow!(e))?;
                }
                // The Native Host ends the World Session when a request fails with any other
                // reducer error (`native-host` `serve`). The missing replies after it are the
                // differences the comparison records.
                None => {
                    println!("request 0x{opcode:04x} ended the World Session: {reason}");
                    self.ended = true;
                }
            },
        }
        self.capture()
    }

    fn receive(&mut self, timeout: Duration) -> Result<Option<(u16, Vec<u8>)>> {
        let deadline = self.now() + timeout;
        loop {
            if let Some(packet) = self.pending.pop_front() {
                return Ok(Some(packet));
            }
            let remaining = deadline.saturating_sub(self.now());
            let Some(delta) = clock_step(remaining, self.virtual_micros) else {
                return Ok(None);
            };
            self.capture_after(delta)?;
            self.virtual_micros += delta;
        }
    }
}

/// The microseconds to advance the virtual clock toward a receive deadline: to the next 50 ms
/// boundary at most. `None` when less than one microsecond is left, which the clock cannot step: the
/// harness divides a checkpoint window by the number of Characters, which leaves such a remainder.
fn clock_step(remaining: Duration, now_micros: u64) -> Option<u64> {
    let to_boundary = 50_000 - now_micros % 50_000;
    let step =
        u64::try_from(remaining.as_micros()).map_or(to_boundary, |left| left.min(to_boundary));
    (step > 0).then_some(step)
}

struct MultiCharacter {
    guid: u64,
    fixtures: BTreeMap<String, u64>,
    transport: Option<OperatorTransport>,
    completed: Vec<Batch>,
}

pub struct MultiOperatorTransport<'a> {
    shard: &'a Standalone,
    characters: BTreeMap<String, MultiCharacter>,
    /// Only the separate ACK timing test models a client round trip.
    pub(super) teleport_ack_delay: Duration,
    virtual_micros: u64,
}

impl<'a> MultiOperatorTransport<'a> {
    fn advance(&mut self, character: &str, delta: u64) -> Result<()> {
        self.transport(character)?.capture_after(delta)?;
        self.virtual_micros += delta;
        self.capture_except(Some(character))
    }

    pub fn prepare(
        shard: &'a Standalone,
        scenario: &Scenario,
        history: impl Fn(&str, u64),
    ) -> Result<Self> {
        scenario.validate()?;
        ensure!(
            scenario.schema_version == 4,
            "scenario needs named Characters"
        );
        let mut transport = Self {
            shard,
            characters: BTreeMap::new(),
            teleport_ack_delay: Duration::ZERO,
            virtual_micros: 0,
        };
        for character in &scenario.characters {
            let FixtureVerb::Character { at, .. } = &character.fixtures[0] else {
                bail!("first fixture must be a Character");
            };
            let account = format!("CONFORMANCE_{}", character.id.to_ascii_uppercase());
            let guid = prepare_character_with_history(
                shard,
                shard.shard_name(),
                &account,
                &character.fixtures[0],
                |guid| history(&character.id, guid),
            )?;
            let fixtures = prepare_fixtures(shard, guid, &character.fixtures[1..], at)?;
            let at = login_position(shard, guid, at);
            // Resolve rest before logout so peer CREATE uses the persisted flag.
            shard.assert_call(
                "debug_check_rest_at",
                &[
                    &guid.to_string(),
                    &at.map.to_string(),
                    &at.x.to_string(),
                    &at.y.to_string(),
                ],
            );
            transport.capture_except(None)?;
            shard.assert_call("debug_logout_character", &[&guid.to_string()]);
            transport.characters.insert(
                character.id.clone(),
                MultiCharacter {
                    guid,
                    fixtures,
                    transport: None,
                    completed: Vec::new(),
                },
            );
            if character.initially_connected {
                transport.connect(&character.id)?;
                let items = verify_opening(
                    &transport.characters[&character.id]
                        .transport
                        .as_ref()
                        .context("fixture connection")?
                        .opening,
                    guid,
                    &character.fixtures,
                )?;
                let prepared = transport
                    .characters
                    .get_mut(&character.id)
                    .context("fixture Character")?;
                prepared.fixtures.extend(items.clone());
                prepared
                    .transport
                    .as_mut()
                    .context("fixture connection")?
                    .fixtures
                    .extend(items);
            }
        }
        Ok(transport)
    }

    pub fn character_guids(&self) -> BTreeMap<String, u64> {
        self.characters
            .iter()
            .map(|(id, character)| (id.clone(), character.guid))
            .collect()
    }

    pub fn batches(&self) -> Vec<Batch> {
        self.characters
            .values()
            .flat_map(|character| {
                character.completed.iter().cloned().chain(
                    character
                        .transport
                        .as_ref()
                        .into_iter()
                        .flat_map(|transport| transport.batches().iter().cloned()),
                )
            })
            .collect()
    }

    fn capture_except(&mut self, captured: Option<&str>) -> Result<()> {
        for (id, character) in &mut self.characters {
            if captured == Some(id.as_str()) {
                continue;
            }
            if let Some(transport) = &mut character.transport {
                transport.capture()?;
            }
        }
        Ok(())
    }

    fn character(&self, id: &str) -> Result<&MultiCharacter> {
        self.characters
            .get(id)
            .context("unknown scenario Character")
    }

    fn transport(&mut self, id: &str) -> Result<&mut OperatorTransport> {
        self.characters
            .get_mut(id)
            .context("unknown scenario Character")?
            .transport
            .as_mut()
            .context("scenario Character is disconnected")
    }
}

impl MultiTransport for MultiOperatorTransport<'_> {
    fn now(&self) -> Duration {
        Duration::from_micros(self.virtual_micros)
    }

    fn character_guid(&self, character: &str) -> Result<u64> {
        Ok(self.character(character)?.guid)
    }

    fn fixture_guids(&self, character: &str) -> Result<BTreeMap<String, u64>> {
        Ok(self.character(character)?.fixtures.clone())
    }

    fn take_opening(&mut self, character: &str) -> Result<Vec<Observation>> {
        Ok(self
            .characters
            .get_mut(character)
            .context("unknown scenario Character")?
            .transport
            .as_mut()
            .map_or_else(Vec::new, |transport| transport.take_opening()))
    }

    fn connected(&self, character: &str) -> bool {
        self.characters
            .get(character)
            .is_some_and(|entry| entry.transport.is_some())
    }

    fn connect(&mut self, character: &str) -> Result<()> {
        let entry = self
            .characters
            .get_mut(character)
            .context("unknown scenario Character")?;
        ensure!(entry.transport.is_none(), "scenario Character is connected");
        let mut transport =
            OperatorTransport::connect(self.shard, entry.guid, entry.fixtures.clone())?;
        transport.virtual_micros = self.virtual_micros;
        entry.transport = Some(transport);
        self.capture_except(Some(character))
    }

    fn disconnect(&mut self, character: &str) -> Result<()> {
        let entry = self
            .characters
            .get_mut(character)
            .context("unknown scenario Character")?;
        let mut transport = entry
            .transport
            .take()
            .context("scenario Character is disconnected")?;
        transport.capture()?;
        entry.completed.extend_from_slice(transport.batches());
        // A logout request in the scenario can have taken the Character out of the world already.
        let in_world = !self
            .shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE guid = {}",
                entry.guid
            ))
            .is_empty();
        if in_world {
            self.shard
                .assert_call("debug_logout_character", &[&entry.guid.to_string()]);
        }
        drop(transport);
        self.capture_except(None)
    }

    fn send(&mut self, character: &str, opcode: u32, body: &[u8]) -> Result<()> {
        if opcode == lyracore_protocol::codec::MSG_MOVE_TELEPORT_ACK_OPCODE {
            let deadline = self.now() + self.teleport_ack_delay;
            while let Some(delta) =
                clock_step(deadline.saturating_sub(self.now()), self.virtual_micros)
            {
                self.advance(character, delta)?;
            }
        }
        self.transport(character)?.send(opcode, body)?;
        self.capture_except(Some(character))
    }

    fn receive(&mut self, character: &str, timeout: Duration) -> Result<Option<(u16, Vec<u8>)>> {
        let deadline = self.now() + timeout;
        loop {
            if let Some(packet) = self.transport(character)?.pending.pop_front() {
                return Ok(Some(packet));
            }
            let remaining = deadline.saturating_sub(self.now());
            let Some(delta) = clock_step(remaining, self.virtual_micros) else {
                return Ok(None);
            };
            self.advance(character, delta)?;
        }
    }
}

// Tier 1 fails on a delivery it cannot replay; the observer only routes.
pub(super) struct Delivery {
    session: WorldSessionObserver,
}

impl Delivery {
    pub(super) fn new(connection: u128) -> Self {
        Self {
            session: WorldSessionObserver::new(connection),
        }
    }

    pub(super) fn route_rows(&mut self, packets: &[NativePacket]) -> Result<Vec<Packet>> {
        let mut routed = Vec::new();
        for packet in self.session.received(packets) {
            routed.extend(tier1_packet(&packet)?);
        }
        Ok(routed)
    }

    fn route(&mut self, packet: &NativePacket) -> Result<Option<Packet>> {
        if !self.session.receives(packet) {
            return Ok(None);
        }
        tier1_packet(packet)
    }
}

fn tier1_packet(packet: &NativePacket) -> Result<Option<Packet>> {
    ensure!(
        !packet.close_after,
        "native connection closed during the scenario"
    );
    ensure!(
        !packet.authentication_complete,
        "unexpected cipher transition on a fixture connection"
    );
    ensure!(
        packet.not_before_micros == 0,
        "tier 1 does not support delayed Host delivery"
    );
    ensure!(
        !matches!(packet.audience, NativeAudience::Handoff(_)),
        "tier 1 does not support Handoff"
    );
    Ok(packet.opcode.map(|opcode| Packet {
        id: packet.id,
        opcode,
        body: packet.body.clone(),
    }))
}

pub(super) fn roll_packets(
    mut rows: Vec<NativePacket>,
    deliveries: &mut BTreeMap<u64, Delivery>,
) -> Result<Vec<(u64, Packet)>> {
    rows.sort_by_key(|row| row.id);
    let mut packets = Vec::new();
    for row in rows {
        if matches!(
            row.audience,
            NativeAudience::Grant(_) | NativeAudience::Revoke(_) | NativeAudience::Clear(_)
        ) || row.close_after
        {
            for delivery in deliveries.values_mut() {
                delivery.route(&row)?;
            }
            continue;
        }
        let Some(opcode) = row.opcode else {
            continue;
        };
        if !matches!(opcode, 0x143 | 0x144 | 0x14a) {
            continue;
        }
        let decoded = wire_client::decode::decode(opcode, &row.body)?;
        let Some(wire_client::decode::Field::Guid(attacker)) = decoded.fields.get("attacker")
        else {
            bail!("combat packet has no attacker");
        };
        if let Some(delivery) = deliveries.get_mut(attacker) {
            let packet = delivery
                .route(&row)?
                .context("combat packet was not delivered to its attacking Character")?;
            packets.push((*attacker, packet));
        }
    }
    Ok(packets)
}

#[test]
fn a_receive_deadline_under_one_microsecond_away_ends_the_wait() {
    assert_eq!(clock_step(Duration::from_nanos(666), 3_006_666), None);
    assert_eq!(
        clock_step(Duration::from_millis(20), 3_040_000),
        Some(10_000)
    );
}

#[test]
fn tier1_fails_on_close_cipher_transition_delay_and_handoff() {
    let packet = NativePacket {
        id: 1,
        audience: NativeAudience::Connection(1),
        opcode: Some(477),
        body: vec![0],
        close_after: false,
        not_before_micros: 0,
        authentication_complete: false,
    };
    assert!(Delivery::new(1).route(&packet).unwrap().is_some());
    for refused in [
        NativePacket {
            close_after: true,
            ..packet.clone()
        },
        NativePacket {
            authentication_complete: true,
            ..packet.clone()
        },
        NativePacket {
            not_before_micros: 1,
            ..packet.clone()
        },
        NativePacket {
            audience: NativeAudience::Handoff(1),
            opcode: None,
            ..packet.clone()
        },
    ] {
        assert!(Delivery::new(1).route(&refused).is_err(), "{refused:?}");
    }
    let elsewhere = NativePacket {
        close_after: true,
        ..packet
    };
    assert!(Delivery::new(2).route(&elsewhere).unwrap().is_none());
}

#[test]
fn create_context_accepts_subscription_and_reducer_rows() -> Result<()> {
    for row in [
        r#"{"packet_id":7,"newly_added":true,"layer":0,"gameobject_type":0}"#,
        "[7,true,0,0]",
    ] {
        let row: CreateRow = serde_json::from_str(row)?;
        assert_eq!(row.packet_id, 7);
        assert!(row.newly_added);
        assert_eq!((row.layer, row.gameobject_type), (0, 0));
    }
    Ok(())
}

#[test]
fn spell_fixture_requires_the_declared_spell_in_final_login() {
    use std::collections::BTreeMap;
    use wire_client::decode::{Field, Packet};
    use wire_client::scenario::{FixtureVerb, Observation, Stream};
    let fixtures = [FixtureVerb::Spell { spell_id: 5504 }];
    let snapshot = |id| Observation {
        character: None,
        received_after_ms: None,
        checkpoint: "opening".into(),
        stream: Stream::Opening,
        packet: Packet {
            opcode: 298,
            fields: BTreeMap::from([(
                "spells".into(),
                Field::List(vec![Field::Object(BTreeMap::from([(
                    "id".into(),
                    Field::Unsigned(id),
                )]))]),
            )]),
        },
    };
    assert!(spell_snapshot_matches(&snapshot(5504), &fixtures).unwrap());
    assert!(spell_snapshot_matches(&snapshot(133), &fixtures).is_err());
}

#[test]
fn item_fixture_requires_owned_backpack_stack_with_exact_count() {
    use std::collections::BTreeMap;
    use wire_client::decode::{Field, Packet};
    use wire_client::scenario::{FixtureVerb, Observation, Stream};
    let fixtures = [FixtureVerb::Item {
        id: "linen".into(),
        entry: 2589,
        count: 2,
    }];
    let snapshot = |owner, count, slot| {
        let object = |guid, values| {
            Field::Object(BTreeMap::from([
                ("guid".into(), Field::Guid(guid)),
                ("kind".into(), Field::Unsigned(3)),
                ("values".into(), Field::Object(values)),
            ]))
        };
        Observation {
            character: None,
            received_after_ms: None,
            checkpoint: "opening".into(),
            stream: Stream::Opening,
            packet: Packet {
                opcode: 169,
                fields: BTreeMap::from([(
                    "objects".into(),
                    Field::List(vec![
                        object(
                            9,
                            BTreeMap::from([
                                (format!("field_{}", 486 + slot * 2), Field::Unsigned(7)),
                                (
                                    format!("field_{}", 487 + slot * 2),
                                    Field::Unsigned(0x40000000),
                                ),
                            ]),
                        ),
                        object(
                            0x4000000000000007,
                            BTreeMap::from([
                                ("field_3".into(), Field::Unsigned(2589)),
                                ("field_6".into(), Field::Unsigned(owner)),
                                ("field_14".into(), Field::Unsigned(count)),
                            ]),
                        ),
                    ]),
                )]),
            },
        }
    };
    assert_eq!(
        item_fixture_bindings(&[snapshot(9, 2, 25)], 9, &fixtures)
            .unwrap()
            .unwrap()["linen"],
        0x4000000000000007
    );
    assert!(item_fixture_bindings(&[], 9, &fixtures).unwrap().is_none());
    assert!(item_fixture_bindings(&[snapshot(9, 2, 40)], 9, &fixtures)
        .unwrap()
        .is_none());
    for (owner, count) in [(10, 2), (9, 1), (9, 3)] {
        assert!(item_fixture_bindings(&[snapshot(owner, count, 25)], 9, &fixtures).is_err());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn sold_buyback_items_remain_in_the_fresh_projection() -> Result<()> {
    let (shard, guid, _) = super::fixture("buyback-projection");
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    shard.assert_sql(&format!("UPDATE game_creature_template SET npc_flags = 4, faction_template = 35 WHERE entry = {TEST_WOLF_ENTRY}"));
    let before: BTreeSet<_> = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .into_iter()
        .map(|row| row["guid"].clone())
        .collect();
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&guid.to_string(), &TEST_WOLF_ENTRY.to_string(), "2"],
    );
    let vendor = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .into_iter()
        .find(|row| !before.contains(&row["guid"]))
        .context("fixture vendor")?["guid"]
        .parse::<u64>()?;
    shard.assert_call("debug_grant_item", &[&guid.to_string(), "52", "2"]);
    let item = shard.query_rows(&format!(
        "SELECT guid FROM game_item_instance WHERE owner_guid = {guid} AND entry = 52"
    ))[0]["guid"]
        .parse::<u64>()?;
    let mut transport = OperatorTransport::connect(&shard, guid, BTreeMap::new())?;
    let mut sell = vendor.to_le_bytes().to_vec();
    sell.extend(item.to_le_bytes());
    sell.push(2);
    transport.send(0x01a0, &sell)?;
    let rows = shard.query_rows(&format!(
        "SELECT item_guid,price FROM game_buyback_item WHERE character_guid = {guid}"
    ));
    ensure!(
        rows.len() == 1 && rows[0]["price"] == "4",
        "sale did not retain its buyback row: {rows:?}"
    );
    let sold_guid = rows[0]["item_guid"].parse::<u64>()?;
    ensure!(
        transport
            .batches()
            .last()
            .context("sale batch")?
            .projections[&sold_guid]
            .fields
            .get(&14)
            == Some(&2),
        "the buyback projection lost the sold stack count"
    );
    let violations = properties::run(transport.batches())?;
    ensure!(violations.is_empty(), "buyback properties: {violations:#?}");
    Ok(())
}
