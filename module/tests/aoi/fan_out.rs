//! What each viewer of a fan-out receives, decoded, so a CREATE may gain fields without failing.

use std::collections::{BTreeMap, BTreeSet};

use lyracore_package_delta::fixture_ids::{
    TEST_TAME_BEAST_SPELL, TEST_TAME_BOAR_ENTRY, TEST_WOLF_ENTRY,
};
use lyracore_protocol::codec::update_mask::idx;
use lyracore_shared::constants::unit_dynamic_flags::{LOOTABLE, TAPPED_BY_PLAYER};
use lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT;
use lyracore_shared::spell::taxonomy::{A_MOD_SPEED, A_MOD_STAT, SPEED_MOVE, SPEED_SWIM, STAT_STA};
use serde_json::{json, Value};
use wire_client::decode::{self, Field};

use crate::support::{
    actor, leg, leg_destination, leg_point, number, position, NativeAudience, NativePacket,
    ReducerConnection, Standalone,
};

const SMSG_UPDATE_OBJECT: u16 = 0x00A9;
const SMSG_DESTROY_OBJECT: u16 = 0x00AA;
const SMSG_MONSTER_MOVE: u16 = 0x00DD;
const SMSG_FORCE_RUN_SPEED_CHANGE: u16 = 0x00E2;
const SMSG_FORCE_RUN_BACK_SPEED_CHANGE: u16 = 0x00E4;
const SMSG_FORCE_SWIM_SPEED_CHANGE: u16 = 0x00E6;
const SMSG_ATTACKSTART: u16 = 0x0143;
const SMSG_PET_SPELLS: u16 = 0x0179;
const SMSG_SPLINE_SET_RUN_SPEED: u16 = 0x02FE;
const SMSG_SPLINE_SET_RUN_BACK_SPEED: u16 = 0x02FF;
const SMSG_SPLINE_SET_SWIM_SPEED: u16 = 0x0300;
const SMSG_SPLINE_SET_WALK_SPEED: u16 = 0x0301;
const SMSG_ATTACKSTOP: u16 = 0x0144;
const CREATE_OBJECT: u64 = 2;
const CREATE_OBJECT2: u64 = 3;
const UPDATEFLAG_SELF: u64 = 0x01;
const GO_TYPE_CHEST: u8 = 3;
const GO_TYPE_ELEVATOR: u8 = 11;
const STAMINA_BUFF: u32 = 5_090_420;
const SLOW: u32 = 5_090_421;
const FAST_SWIMMER: u32 = 5_090_422;

/// Four Characters with World Sessions in one place; the Hunter and the Tagger are a party.
struct Scene {
    shard: Standalone,
    viewers: Vec<Viewer>,
    hunter_entry: Vec<NativePacket>,
}

struct Viewer {
    name: &'static str,
    guid: u64,
    session: ReducerConnection,
}

impl Scene {
    fn start(name: &str) -> Self {
        let mut shard = Standalone::start(name);
        shard.publish_module();
        shard.assert_call("claim_operator", &[]);
        shard.assert_call("install_guid_range", &["0"]);
        shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
        shard.assert_call("debug_seed_scenario_fixtures", &[]);
        // The Dwarf Hunter shares the Human spawn and needs a valid home map at login.
        shard.insert_row(
            "game_map",
            &[("id", &0), ("map_type", &0), ("name", &"Eastern Kingdoms")],
        );
        self_aura(&shard, STAMINA_BUFF, A_MOD_STAT, 10, STAT_STA.into());
        self_aura(&shard, SLOW, A_MOD_SPEED, -30, SPEED_MOVE.into());
        self_aura(&shard, FAST_SWIMMER, A_MOD_SPEED, 50, SPEED_SWIM.into());
        let mut scene = Self {
            shard,
            viewers: Vec::new(),
            hunter_entry: Vec::new(),
        };
        for (name, race, class, x) in [
            ("Hunter", 3, 3, 0),
            ("Tagger", 1, 1, 3),
            ("Stranger", 1, 1, 6),
            ("Witness", 1, 1, -3),
        ] {
            let packets = scene.enter(name, race, class, x);
            if name == "Hunter" {
                scene.hunter_entry = packets;
            }
        }
        let (hunter, tagger) = (scene.guid("Hunter"), scene.guid("Tagger"));
        let shard = &scene.shard;
        shard.assert_call(
            "realm_group_op",
            &["0", &actor(hunter), &tagger.to_string(), "0", "0", "0"],
        );
        shard.assert_call("realm_group_op", &["1", &actor(tagger), "0", "0", "0", "0"]);
        assert!(!shard
            .query_rows(&format!(
                "SELECT * FROM game_group_member WHERE character_guid = {tagger}"
            ))
            .is_empty());
        scene.settle();
        scene
    }

    fn enter(&mut self, name: &'static str, race: u8, class: u8, x: i32) -> Vec<NativePacket> {
        let guid = character(&self.shard, name, race, class, x);
        self.connect(name, guid)
    }

    fn connect(&mut self, name: &'static str, guid: u64) -> Vec<NativePacket> {
        let mut session = self
            .shard
            .connect_reducers(&["SELECT * FROM game_native_packet"]);
        session.call("native_world_open", json!([42])).unwrap();
        let entry = session
            .call("debug_native_enter_world", json!([guid]))
            .unwrap();
        self.viewers.push(Viewer {
            name,
            guid,
            session,
        });
        sorted(entry.packets())
    }

    fn guid(&self, name: &str) -> u64 {
        self.viewer(name).guid
    }

    fn viewer(&self, name: &str) -> &Viewer {
        self.viewers.iter().find(|v| v.name == name).unwrap()
    }

    /// Runs `reducer` on one World Session's connection and returns every packet it wrote.
    fn step(&mut self, reducer: &str, args: Value) -> Vec<NativePacket> {
        let driver = &mut self.viewers[0].session;
        let rows = driver
            .call(reducer, args)
            .unwrap_or_else(|error| panic!("{reducer} failed: {error}"));
        let packets = sorted(rows.packets());
        self.settle();
        packets
    }

    /// Re-shows the unit `guid` to every viewer in one fan-out that reads the unit once.
    fn regrant(&mut self, guid: u64, newly_added: bool) -> Fan {
        let packets = self.step("debug_regrant_unit", json!([guid, newly_added, 0, 1]));
        self.fan(&packets, guid)
    }

    /// `name` leaves the sight of the unit `guid` and comes back. Unlike `regrant`, this keeps what the
    /// rules hold about the unit.
    fn visit(&mut self, name: &str, guid: u64) -> Fan {
        let viewer = self.guid(name);
        self.step("debug_teleport", json!([viewer, 0, 900.0, 0.0, 0.0, 0.0]));
        let packets = self.step("debug_teleport", json!([viewer, 0, 6.0, 0.0, 0.0, 0.0]));
        self.fan(&packets, guid)
    }

    /// The client of `name` confirms the speed that an order in `orders` forces on it.
    fn confirm_speed(&mut self, name: &str, orders: &[NativePacket], force: u16, time: u32) {
        let guid = self.guid(name);
        let (x, y, z) = position(
            &self.shard.query_rows(&format!(
                "SELECT x, y, z FROM game_world_entity WHERE guid = {guid}"
            ))[0],
        );
        let order = orders
            .iter()
            .find(|packet| packet.opcode == Some(force))
            .unwrap();
        let counter = 1 + order.body[0].count_ones() as usize;
        let mut body = guid.to_le_bytes().to_vec();
        body.extend(&order.body[counter..counter + 4]);
        body.extend(0u32.to_le_bytes());
        body.extend(time.to_le_bytes());
        for value in [x, y, z, 0.0] {
            body.extend(value.to_le_bytes());
        }
        body.extend(0u32.to_le_bytes());
        body.extend(&order.body[counter + 4..]);
        self.client_sends(name, u32::from(force) + 1, &body);
    }

    fn client_sends(&mut self, name: &str, opcode: u32, body: &[u8]) {
        let client = self.viewers.iter_mut().find(|v| v.name == name).unwrap();
        client
            .session
            .call("native_world_receive", json!([opcode, body]))
            .unwrap();
        self.settle();
    }

    /// Drops what each World Session's subscription has buffered.
    fn settle(&mut self) {
        for viewer in &mut self.viewers {
            viewer.session.drain_packets();
        }
    }

    /// The packets addressed to one viewer's World Session alone, in delivery order.
    fn received(&self, packets: &[NativePacket], name: &str) -> Vec<NativePacket> {
        let connection = self.viewer(name).session.connection_id();
        packets
            .iter()
            .filter(|packet| match packet.audience {
                NativeAudience::Connection(to) => to == connection,
                NativeAudience::Grant(to) | NativeAudience::Revoke(to) => {
                    to.connection == connection
                }
                _ => false,
            })
            .cloned()
            .collect()
    }

    /// What each viewer received from `packets` about `subject`, in delivery order.
    fn fan(&self, packets: &[NativePacket], subject: u64) -> Fan {
        let wire_guid = if lyracore_shared::guid::is_gameobject(subject) {
            // The fixture spawns each object with its entry as the low GUID.
            subject | (lyracore_shared::guid::low(subject) << 24)
        } else {
            subject
        };
        self.fan_on_wire(packets, subject, wire_guid)
    }

    fn fan_on_wire(&self, packets: &[NativePacket], subject: u64, wire_guid: u64) -> Fan {
        let mut by_viewer = BTreeMap::new();
        for viewer in &self.viewers {
            let received: Vec<_> = self
                .received(packets, viewer.name)
                .into_iter()
                .filter(|packet| {
                    names(packet) == Some(wire_guid)
                        || matches!(packet.audience,
                            NativeAudience::Grant(to) | NativeAudience::Revoke(to)
                                if to.entity_guid == subject)
                })
                .collect();
            by_viewer.insert(viewer.name, received);
        }
        Fan {
            subject,
            wire_guid,
            by_viewer,
        }
    }
}

struct Fan {
    subject: u64,
    wire_guid: u64,
    by_viewer: BTreeMap<&'static str, Vec<NativePacket>>,
}

impl Fan {
    fn of(&self, viewer: &str) -> &[NativePacket] {
        &self.by_viewer[viewer]
    }

    /// What a viewer received from its one Grant on; before it, only the old Grant's revoke.
    fn sequence(&self, viewer: &str) -> Vec<Delivery> {
        let packets = self.of(viewer);
        let is_grant = |packet: &NativePacket| matches!(packet.audience, NativeAudience::Grant(_));
        assert_eq!(
            packets.iter().filter(|packet| is_grant(packet)).count(),
            1,
            "{viewer} gains exactly one Grant for {}: {}",
            self.subject,
            describe(packets)
        );
        let start = packets.iter().position(is_grant).unwrap();
        assert!(
            packets[..start]
                .iter()
                .all(|packet| matches!(packet.audience, NativeAudience::Revoke(_))),
            "{viewer} receives nothing about {} before its Grant: {}",
            self.subject,
            describe(packets)
        );
        packets[start..].iter().map(Delivery::of).collect()
    }

    /// The subject's CREATE the viewer received through its Grant.
    fn create(&self, viewer: &str) -> Create {
        let creates: Vec<_> = self
            .of(viewer)
            .iter()
            .filter(|packet| create_of(packet, self.wire_guid).is_some())
            .collect();
        assert_eq!(
            creates.len(),
            1,
            "{viewer} receives exactly one CREATE for {}: {}",
            self.subject,
            describe(self.of(viewer))
        );
        assert!(
            matches!(creates[0].audience, NativeAudience::Grant(to) if to.entity_guid == self.subject),
            "{viewer}'s CREATE travels with its Grant"
        );
        create_of(creates[0], self.wire_guid).unwrap()
    }

    /// Asserts a viewer's Grant with its CREATE, then exactly `expected` about the subject.
    fn assert_sequence(&self, viewer: &str, expected: &[Delivery]) {
        assert_eq!(
            self.sequence(viewer),
            expected,
            "{viewer}'s packets about {}: {}",
            self.subject,
            describe(self.of(viewer))
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Delivery {
    /// The Grant row, which carries the CREATE; `None` for the viewer's own Grant.
    Grant(Option<u16>),
    Packet(u16),
}

impl Delivery {
    fn of(packet: &NativePacket) -> Self {
        match packet.audience {
            NativeAudience::Grant(_) => Self::Grant(packet.opcode),
            _ => Self::Packet(packet.opcode.unwrap_or(0)),
        }
    }
}

const CREATED: Delivery = Delivery::Grant(Some(SMSG_UPDATE_OBJECT));

#[derive(Clone, Debug, PartialEq)]
struct Create {
    kind: u64,
    movement: BTreeMap<String, Field>,
    values: BTreeMap<u16, u64>,
}

impl Create {
    fn field(&self, index: u16) -> u64 {
        self.values.get(&index).copied().unwrap_or(0)
    }

    fn health(&self) -> (u64, u64) {
        (
            self.field(idx::UNIT_HEALTH),
            self.field(idx::UNIT_MAXHEALTH),
        )
    }

    fn update_flags(&self) -> u64 {
        match self.movement.get("update_flags") {
            Some(Field::Unsigned(flags)) => *flags,
            other => panic!("CREATE without update flags: {other:?}"),
        }
    }

    /// The fields two CREATEs of one subject disagree on; the movement block must agree.
    fn differs_from(&self, other: &Self) -> BTreeSet<u16> {
        assert_eq!(self.kind, other.kind, "one fan-out has one freshness");
        assert_eq!(
            self.movement, other.movement,
            "movement is the same for every viewer"
        );
        self.values
            .keys()
            .chain(other.values.keys())
            .copied()
            .filter(|&index| self.field(index) != other.field(index))
            .collect()
    }
}

fn create_of(packet: &NativePacket, subject: u64) -> Option<Create> {
    if packet.opcode != Some(SMSG_UPDATE_OBJECT) {
        return None;
    }
    let decoded = decode::decode(SMSG_UPDATE_OBJECT, &packet.body).unwrap();
    let Some(Field::List(objects)) = decoded.fields.get("objects") else {
        return None;
    };
    objects.iter().find_map(|object| {
        let Field::Object(object) = object else {
            return None;
        };
        let (Some(Field::Unsigned(kind)), Some(Field::Guid(guid))) =
            (object.get("kind"), object.get("guid"))
        else {
            return None;
        };
        if *guid != subject || !matches!(*kind, CREATE_OBJECT | CREATE_OBJECT2) {
            return None;
        }
        let (Some(Field::Object(movement)), Some(Field::Object(values))) =
            (object.get("movement"), object.get("values"))
        else {
            panic!("a CREATE carries movement and values");
        };
        Some(Create {
            kind: *kind,
            movement: movement.clone(),
            values: values
                .iter()
                .map(|(name, value)| {
                    let index = name.strip_prefix("field_").unwrap().parse().unwrap();
                    let Field::Unsigned(value) = value else {
                        panic!("{name} is not a word");
                    };
                    (index, *value)
                })
                .collect(),
        })
    })
}

/// The VALUES fields `packet` sets on `guid`.
fn values_of(packet: &NativePacket, guid: u64) -> BTreeMap<u16, u32> {
    assert_eq!(packet.opcode, Some(SMSG_UPDATE_OBJECT));
    lyracore_protocol::codec::values_mask::parse_values_updates(&packet.body)
        .into_iter()
        .filter(|update| update.guid == guid)
        .flat_map(|update| update.fields)
        .collect()
}

/// The unit a packet is about, for the packets a fan-out sends.
fn names(packet: &NativePacket) -> Option<u64> {
    let opcode = packet.opcode?;
    let body = &packet.body;
    let guid = |name: &str| {
        let decoded = decode::decode(opcode, body).ok()?;
        match decoded.fields.get(name)? {
            Field::Guid(guid) => Some(*guid),
            _ => None,
        }
    };
    match opcode {
        SMSG_UPDATE_OBJECT => {
            let decoded = decode::decode(opcode, body).ok()?;
            let Some(Field::List(objects)) = decoded.fields.get("objects") else {
                return None;
            };
            objects.iter().find_map(|object| match object {
                Field::Object(object) => match object.get("guid") {
                    Some(Field::Guid(guid)) => Some(*guid),
                    _ => None,
                },
                _ => None,
            })
        }
        SMSG_DESTROY_OBJECT | SMSG_MONSTER_MOVE => guid("guid"),
        SMSG_ATTACKSTART | SMSG_ATTACKSTOP => guid("attacker"),
        SMSG_PET_SPELLS => Some(u64::from_le_bytes(body.get(..8)?.try_into().ok()?)),
        SMSG_FORCE_RUN_SPEED_CHANGE | SMSG_SPLINE_SET_RUN_SPEED..=SMSG_SPLINE_SET_WALK_SPEED => {
            packed_guid(body)
        }
        _ => None,
    }
}

fn packed_guid(body: &[u8]) -> Option<u64> {
    let (&mask, rest) = body.split_first()?;
    let mut bytes = rest.iter();
    let mut guid = 0;
    for byte in 0..8 {
        if mask & (1 << byte) != 0 {
            guid |= u64::from(*bytes.next()?) << (8 * byte);
        }
    }
    Some(guid)
}

fn describe(packets: &[NativePacket]) -> String {
    let lines: Vec<_> = packets
        .iter()
        .map(|packet| {
            let audience = match packet.audience {
                NativeAudience::Grant(_) => "grant",
                NativeAudience::Revoke(_) => "revoke",
                NativeAudience::Connection(_) => "to",
                _ => "other",
            };
            format!("{audience} {:04x?} {}", packet.opcode, packet.body.len())
        })
        .collect();
    format!("[{}]", lines.join(", "))
}

fn sorted(packets: &[NativePacket]) -> Vec<NativePacket> {
    let mut packets = packets.to_vec();
    packets.sort_by_key(|packet| packet.id);
    packets
}

pub(super) fn character(shard: &Standalone, name: &str, race: u8, class: u8, x: i32) -> u64 {
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    let account_name = name.to_uppercase();
    shard.assert_call(
        "provision_account",
        &[&format!("\"{account_name}\""), &credentials, &credentials],
    );
    let account = shard.query_rows(&format!(
        "SELECT id FROM game_account WHERE username = '{account_name}'"
    ))[0]["id"]
        .clone();
    let (race, class) = (race.to_string(), class.to_string());
    shard.assert_call(
        "create_character",
        &[
            &account,
            &format!("\"{name}\""),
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
    let guid: u64 = shard.query_rows(&format!(
        "SELECT guid FROM game_character WHERE name = '{name}'"
    ))[0]["guid"]
        .parse()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = 0, x = {x}, y = 0, z = 0 WHERE guid = {guid}"
    ));
    guid
}

fn spawned(shard: &Standalone, entry: u32) -> u64 {
    shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {entry} AND x < 100 AND x > -100"
    ))[0]["guid"]
        .parse()
        .unwrap()
}

fn gameobject(shard: &Standalone, entry: u32) -> u64 {
    shard.query_rows(&format!(
        "SELECT guid FROM game_gameobject WHERE template_entry = {entry}"
    ))[0]["guid"]
        .parse()
        .unwrap()
}

/// A self-cast spell with one Aura effect of `kind` and its first parameter.
fn self_aura(shard: &Standalone, spell_id: u32, kind: u8, points: i32, parameter: i32) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &"Fan-out test"),
            ("school_mask", &1),
            ("duration_ms", &600_000),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &(spell_id * 4)),
            ("spell_id", &spell_id),
            ("kind", &kind),
            ("base_points", &points),
            ("target", &lyracore_shared::spell::taxonomy::T_SELF),
            ("p_0", &parameter),
            ("p_0_kind", &1),
        ],
    );
}

fn spawn_gameobject(scene: &mut Scene, entry: u32, type_id: u8) -> Fan {
    let packets = scene.step(
        "debug_spawn_gameobject",
        json!([entry, type_id, 10, 0, 0, 2.0, 2.0, 0.0, 0, 0, 0, 0]),
    );
    let guid = gameobject(&scene.shard, entry);
    if type_id == GO_TYPE_ELEVATOR {
        let wire = lyracore_shared::guid::compose(
            lyracore_shared::guid::ELEVATOR,
            (u64::from(entry) << 24) | lyracore_shared::guid::low(guid),
        );
        return scene.fan_on_wire(&packets, guid, wire);
    }
    scene.fan(&packets, guid)
}
const NAMES: [&str; 4] = ["Hunter", "Tagger", "Stranger", "Witness"];

/// Asserts each of `viewers` got the first one's CREATE, except in the fields `differ` names.
fn assert_creates_differ_only_in(
    fan: &Fan,
    viewers: &[&str],
    differ: &BTreeMap<&str, BTreeSet<u16>>,
) {
    let first = fan.create(viewers[0]);
    for &name in viewers {
        assert_eq!(
            fan.create(name).differs_from(&first),
            differ.get(name).cloned().unwrap_or_default(),
            "{name}'s CREATE of {} against {}'s",
            fan.subject,
            viewers[0]
        );
    }
}

/// A wolf by the Hunter, spawned with every viewer watching.
fn wolf(scene: &mut Scene) -> (u64, Vec<NativePacket>) {
    let hunter = scene.guid("Hunter");
    let packets = scene.step("debug_spawn_at_feet", json!([hunter, TEST_WOLF_ENTRY, 8.0]));
    (spawned(&scene.shard, TEST_WOLF_ENTRY), packets)
}

/// A wolf the Tagger has hit and holds the Loot Tag on, attacking the Tagger along a path.
fn tagged_wolf(scene: &mut Scene) -> u64 {
    scene.shard.assert_sql(&format!(
        "UPDATE game_creature_template SET money_min = 7, money_max = 7 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let (wolf, _) = self::wolf(scene);
    let (wolf_id, tagger_id) = (wolf.to_string(), scene.guid("Tagger").to_string());
    let shard = &scene.shard;
    shard.assert_call("debug_apply_damage", &[&wolf_id, "1", &tagger_id]);
    shard.assert_call("debug_engage", &[&wolf_id, &tagger_id]);
    shard.assert_call("debug_creature_path", &[&wolf_id, "20", "4", "0", "false"]);
    assert!(!shard
        .query_rows(&format!(
            "SELECT * FROM game_creature_quest_tap WHERE creature_guid = {wolf}"
        ))
        .is_empty());
    scene.settle();
    wolf
}

/// The Hunter's tamed pet, by the Hunter.
fn hunter_pet(scene: &Scene) -> u64 {
    let hunter = scene.guid("Hunter").to_string();
    let shard = &scene.shard;
    shard.assert_call("debug_set_level", &[&hunter, "60"]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&hunter, &TEST_TAME_BOAR_ENTRY.to_string(), "5"],
    );
    let boar = spawned(shard, TEST_TAME_BOAR_ENTRY);
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &hunter,
            &TEST_TAME_BEAST_SPELL.to_string(),
            &boar.to_string(),
        ],
    );
    shard.query_rows(&format!(
        "SELECT live_pet_guid FROM game_hunter_pet_protocol WHERE owner_guid = {hunter}"
    ))[0]["live_pet_guid"]
        .parse()
        .unwrap()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spawned_creature_gives_every_viewer_the_same_new_create() {
    let mut scene = Scene::start("fan-out-spawn");
    let (wolf, packets) = wolf(&mut scene);
    let spawn = scene.fan(&packets, wolf);
    for name in NAMES {
        spawn.assert_sequence(name, &[CREATED]);
        assert_eq!(spawn.create(name).kind, CREATE_OBJECT2, "a spawn is new");
    }
    assert_creates_differ_only_in(&spawn, &NAMES, &BTreeMap::new());
}

/// The rules hold the finished CREATE of such a wolf, so a write has to reach it.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_that_comes_into_view_again_is_created_as_it_is_now() {
    let mut scene = Scene::start("fan-out-again");
    let (wolf, _) = wolf(&mut scene);
    let visit = |scene: &mut Scene| scene.visit("Stranger", wolf).create("Stranger");
    let [first, again] = [(); 2].map(|()| visit(&mut scene));
    assert_eq!(first, again);
    let args = [&wolf.to_string(), "5"];
    scene.shard.assert_call("debug_set_health", &args);
    assert_ne!(visit(&mut scene).health(), again.health());
}

/// Another speed than the base follows the CREATE in a packet of its own.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_viewer_who_comes_back_gets_the_swim_speed_that_was_confirmed_meanwhile() {
    let mut scene = Scene::start("fan-out-confirmed-speed");
    let stranger = scene.guid("Stranger");
    let orders = scene.step("debug_force_cast", json!([stranger, FAST_SWIMMER]));
    let ordered = scene.visit("Witness", stranger);
    ordered.assert_sequence("Witness", &[CREATED]);
    scene.confirm_speed("Stranger", &orders, SMSG_FORCE_SWIM_SPEED_CHANGE, 1);
    let confirmed = scene.visit("Witness", stranger);
    let swims = Delivery::Packet(SMSG_SPLINE_SET_SWIM_SPEED);
    confirmed.assert_sequence("Witness", &[CREATED, swims]);
}

fn create_position(create: &Create) -> (f32, f32, f32) {
    let Some(Field::Object(at)) = create.movement.get("position") else {
        panic!("a unit CREATE carries a position: {:?}", create.movement);
    };
    let axis = |name: &str| match at.get(name) {
        Some(Field::Float(value)) => *value as f32,
        other => panic!("position {name} is {other:?}"),
    };
    (axis("x"), axis("y"), axis("z"))
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_walking_creature_is_created_where_the_client_draws_it() {
    let mut scene = Scene::start("fan-out-walking");
    let (wolf, _) = wolf(&mut scene);
    let wolf_id = wolf.to_string();
    let shard = &scene.shard;
    let stored_query = format!("SELECT x, y, z FROM game_world_entity WHERE guid = {wolf}");
    let start = shard.query_rows(&stored_query).remove(0);
    let (x, y, z) = leg_destination(&start);
    shard.assert_call(
        "debug_encounter_move",
        &[
            &wolf_id,
            &x.to_string(),
            &y.to_string(),
            &z.to_string(),
            "false",
        ],
    );
    for _ in 0..20 {
        shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    }
    let walk = leg(shard, &wolf_id);
    let now: i64 = number(
        &shard.query_rows("SELECT now_micros FROM game_conformance_clock WHERE id = 0")[0],
        "now_micros",
    );
    let drawn = leg_point(&walk, now);
    let stored = position(&shard.query_rows(&stored_query).remove(0));
    assert!(
        (drawn.0 - stored.0).abs() > 1.0,
        "the wolf must have walked away from its stored leg start, {stored:?}, to {drawn:?}"
    );

    let shown = scene.regrant(wolf, true);
    for name in NAMES {
        let at = create_position(&shown.create(name));
        assert!(
            (at.0 - drawn.0).abs() < 0.05 && (at.1 - drawn.1).abs() < 0.05,
            "{name} must be shown the wolf where its leg draws it, {drawn:?}, not {at:?}"
        );
    }
}

fn create_orientation(create: &Create) -> f32 {
    match create.movement.get("orientation") {
        Some(Field::Float(value)) => *value as f32,
        other => panic!("a unit CREATE carries an orientation, not {other:?}"),
    }
}

fn turn_between(a: f32, b: f32) -> f32 {
    let turn = (a - b).rem_euclid(std::f32::consts::TAU);
    turn.min(std::f32::consts::TAU - turn)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_replanned_within_its_cell_is_created_facing_its_new_leg() {
    let mut scene = Scene::start("fan-out-replanned");
    let (wolf, _) = wolf(&mut scene);
    let wolf_id = wolf.to_string();
    let shard = &scene.shard;
    let stored_query =
        format!("SELECT x, y, z, orientation FROM game_world_entity WHERE guid = {wolf}");
    let start = shard.query_rows(&stored_query).remove(0);
    let (home_x, home_y, z) = position(&start);
    let (away_x, away_y, _) = leg_destination(&start);
    let walk_to = |x: f32, y: f32| {
        shard.assert_call(
            "debug_encounter_move",
            &[
                &wolf_id,
                &x.to_string(),
                &y.to_string(),
                &z.to_string(),
                "false",
            ],
        );
    };
    let advance = |steps: u32| {
        for _ in 0..steps {
            shard.assert_call("debug_advance_virtual_clock", &["50000"]);
        }
    };
    walk_to(away_x, away_y);
    advance(20);
    walk_to(home_x, home_y);
    let back = leg(shard, &wolf_id);
    let heading = (number::<f32>(&back, "dy") - number::<f32>(&back, "sy"))
        .atan2(number::<f32>(&back, "dx") - number::<f32>(&back, "sx"));
    let stored: f32 = number(&shard.query_rows(&stored_query)[0], "orientation");
    assert!(
        turn_between(stored, heading) > 3.0,
        "the re-plan within the cell must leave the stored row facing the first leg, {stored}, \
         not the new one, {heading}"
    );
    advance(4);

    let shown = scene.regrant(wolf, true);
    for name in NAMES {
        let facing = create_orientation(&shown.create(name));
        assert!(
            turn_between(facing, heading) < 0.01,
            "{name} must be shown the wolf facing along its new leg, {heading}, not {facing}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_loot_tag_party_sees_the_tap_and_the_victim_gets_no_attack_start() {
    let mut scene = Scene::start("fan-out-tagged");
    let wolf = tagged_wolf(&mut scene);
    let tagged = scene.regrant(wolf, false);
    for name in NAMES {
        let replays: &[Delivery] = if name == "Tagger" {
            &[CREATED]
        } else {
            &[CREATED, Delivery::Packet(SMSG_ATTACKSTART)]
        };
        tagged.assert_sequence(name, replays);
        assert!(tagged.create(name).movement.contains_key("spline_id"));
        assert_eq!(tagged.create(name).kind, CREATE_OBJECT, "a known creature");
        let flags = tagged.create(name).field(idx::UNIT_DYNAMIC_FLAGS);
        assert_eq!(
            flags & u64::from(TAPPED_BY_PLAYER) != 0,
            matches!(name, "Hunter" | "Tagger"),
            "{name} sees the Loot Tag as its party's"
        );
    }
    let attack = tagged
        .of("Stranger")
        .iter()
        .find(|packet| packet.opcode == Some(SMSG_ATTACKSTART))
        .unwrap();
    let attack = decode::decode(SMSG_ATTACKSTART, &attack.body).unwrap();
    assert_eq!(
        (&attack.fields["attacker"], &attack.fields["victim"]),
        (&Field::Guid(wolf), &Field::Guid(scene.guid("Tagger")))
    );
    let tag_word = BTreeSet::from([idx::UNIT_DYNAMIC_FLAGS]);
    assert_creates_differ_only_in(
        &tagged,
        &NAMES,
        &BTreeMap::from([("Stranger", tag_word.clone()), ("Witness", tag_word)]),
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_the_killers_party_sees_the_creature_corpse_as_lootable() {
    let mut scene = Scene::start("fan-out-corpse");
    let wolf = tagged_wolf(&mut scene);
    let tagger = scene.guid("Tagger");
    scene.shard.assert_call(
        "debug_kill_creature",
        &[&tagger.to_string(), &wolf.to_string()],
    );
    scene.settle();
    let corpse = scene.regrant(wolf, false);
    for name in NAMES {
        corpse.assert_sequence(name, &[CREATED]);
        let flags = corpse.create(name).field(idx::UNIT_DYNAMIC_FLAGS);
        assert_eq!(
            flags & u64::from(LOOTABLE) != 0,
            matches!(name, "Hunter" | "Tagger"),
            "{name} may loot the corpse of its party's kill"
        );
    }
    let loot_word = BTreeSet::from([idx::UNIT_DYNAMIC_FLAGS]);
    assert_creates_differ_only_in(
        &corpse,
        &NAMES,
        &BTreeMap::from([("Stranger", loot_word.clone()), ("Witness", loot_word)]),
    );
}

/// A lift that stands still at (2,2,0).
fn spawn_elevator(scene: &mut Scene) -> Fan {
    let mut data = vec![0i32; 24];
    data[0] = 2500;
    data[1] = 1;
    let query = (5_090_423u32, String::new(), data, 35u32);
    scene.shard.assert_load_rows(
        "gameobjects",
        "game_gameobject_query",
        "insert",
        &spacetimedb::sats::bsatn::to_vec(&vec![query]).unwrap(),
    );
    for (key, time) in [(1u64, 0u32), (2, 2500)] {
        scene.shard.insert_row(
            "game_transport_animation",
            &[
                ("key", &key),
                ("entry", &5_090_423u32),
                ("time_ms", &time),
                ("x", &0.0f32),
                ("y", &0.0f32),
                ("z", &0.0f32),
            ],
        );
    }
    spawn_gameobject(scene, 5_090_423, GO_TYPE_ELEVATOR)
}

/// The movement of a rider at the world origin.
fn aboard(time: u32, elevator: u64, offset: [f32; 4]) -> Vec<u8> {
    let position = [0.0, 0.0, 0.0, 0.5];
    lyracore_protocol::codec::passenger_movement_bytes(0, time, position, elevator, offset)
}

/// Stepping aboard keeps the CREATE that the rules hold.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_viewer_who_comes_back_sees_a_rider_aboard_the_elevator() {
    let mut scene = Scene::start("fan-out-boarded");
    let elevator = spawn_elevator(&mut scene);
    let stranger = scene.guid("Stranger");
    let ashore = scene.visit("Witness", stranger).create("Witness");
    assert!(!ashore.movement.contains_key("transport_guid"));
    let body = aboard(1, elevator.wire_guid, [-2.0, -2.0, 0.0, 0.5]);
    scene.client_sends("Stranger", MSG_MOVE_HEARTBEAT, &body);
    let riding = scene.visit("Witness", stranger).create("Witness");
    assert_eq!(
        riding.movement["transport_guid"],
        Field::Guid(elevator.wire_guid)
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spawned_chest_is_new_and_a_spawned_elevator_is_known_to_every_viewer() {
    let mut scene = Scene::start("fan-out-gameobject");
    let chest = spawn_gameobject(&mut scene, 5_090_422, GO_TYPE_CHEST);
    for name in NAMES {
        chest.assert_sequence(name, &[CREATED]);
        let create = chest.create(name);
        assert_eq!(create.kind, CREATE_OBJECT2);
        assert_eq!(
            create.field(idx::GAMEOBJECT_ROTATION + 3),
            u64::from(1.0f32.to_bits())
        );
    }
    assert_creates_differ_only_in(&chest, &NAMES, &BTreeMap::new());

    let elevator = spawn_elevator(&mut scene);
    for name in NAMES {
        elevator.assert_sequence(name, &[CREATED]);
        let create = elevator.create(name);
        assert_eq!(create.kind, CREATE_OBJECT);
        assert_eq!(
            create.field(idx::GAMEOBJECT_ROTATION + 3),
            u64::from(1.0f32.to_bits())
        );
        assert_eq!(create.field(idx::GAMEOBJECT_FACTION), 35);
        assert_eq!(create.field(idx::GAMEOBJECT_LEVEL), 2500);
        assert_eq!(create.field(idx::GAMEOBJECT_FLAGS), 40);
        assert_eq!(create.field(idx::GAMEOBJECT_STATE), 0);
    }
    assert_creates_differ_only_in(&elevator, &NAMES, &BTreeMap::new());

    let hunter = scene.guid("Hunter");
    let offset = [-2.0, -2.0, 0.0, 0.5];
    let board = |time, wire, relative| json!([MSG_MOVE_HEARTBEAT, aboard(time, wire, relative)]);
    // A forged entry with the right low counter must not attach the rider.
    scene.step(
        "native_world_receive",
        board(1, elevator.wire_guid ^ (1 << 24), offset),
    );
    scene.step(
        "native_world_receive",
        board(2, elevator.wire_guid, [31.0, 0.0, 0.0, 0.0]),
    );
    assert!(scene
        .shard
        .query_rows("SELECT character_guid FROM game_elevator_passenger")
        .is_empty());
    scene.step("native_world_receive", board(3, elevator.wire_guid, offset));
    let assert_aboard = |create: Create| {
        assert_eq!(
            create.movement["transport_guid"],
            Field::Guid(elevator.wire_guid)
        );
        assert_eq!(
            create.movement["transport_position"],
            Field::Object(BTreeMap::from([
                ("x".into(), Field::Float(-2.0)),
                ("y".into(), Field::Float(-2.0)),
                ("z".into(), Field::Float(0.0)),
            ]))
        );
        assert_eq!(create.movement["transport_orientation"], Field::Float(0.5));
    };
    assert_aboard(scene.regrant(hunter, false).create("Witness"));

    // The same elevator already exists when a new viewer enters this map.
    // Give the map a linked zone so the login also emits world states.
    scene.shard.insert_row(
        "game_area",
        &[("id", &12345), ("area_bit", &123), ("name", &"Arrival")],
    );
    scene
        .shard
        .assert_sql("UPDATE game_map SET linked_zone = 12345 WHERE id = 0");
    let (creature, _) = wolf(&mut scene);
    let entry = scene.enter("Visitor", 1, 1, 1);
    let packets = scene.received(&entry, "Visitor");
    let creates = |guid| {
        let indices: Vec<_> = packets
            .iter()
            .enumerate()
            .filter_map(|(i, p)| create_of(p, guid).map(|_| i))
            .collect();
        assert_eq!(indices.len(), 1, "expected one CREATE for {guid}");
        indices[0]
    };
    let lift = creates(elevator.wire_guid);
    let player = creates(scene.guid("Visitor"));
    let local = creates(chest.wire_guid);
    let npc = creates(creature);
    let states = packets.iter().position(|p| p.opcode == Some(706)).unwrap();
    let weather = packets.iter().position(|p| p.opcode == Some(756)).unwrap();
    assert!(lift < player && player < local && player < npc);
    assert!(local < states && npc < states && states < weather);
    let peer = creates(hunter);
    assert!(lift < peer);
    assert_aboard(create_of(&packets[peer], hunter).unwrap());
    assert!(!create_of(&packets[player], scene.guid("Visitor"))
        .unwrap()
        .movement
        .contains_key("transport_guid"));

    // Exercise both live replacement and logout/load. The last rider's lift
    // disappears while offline and must not turn into a ship of the same entry.
    for (name, cold, missing) in [
        ("Aboard", false, false),
        ("Returner", true, false),
        ("Ashore", true, true),
    ] {
        let rider = character(&scene.shard, name, 1, 1, 0);
        scene
            .shard
            .assert_call("debug_spawn_player_entity", &[&rider.to_string()]);
        scene.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET movement_flags = {} WHERE guid = {rider}",
            lyracore_shared::movement_flags::ON_TRANSPORT
        ));
        scene.shard.insert_row(
            "game_elevator_passenger",
            &[
                ("character_guid", &rider),
                ("elevator", &elevator.subject),
                ("x", &offset[0]),
                ("y", &offset[1]),
                ("z", &offset[2]),
                ("orientation", &offset[3]),
            ],
        );
        if cold {
            scene
                .shard
                .assert_call("debug_logout_character", &[&rider.to_string()]);
            assert_eq!(
                scene.shard.query_rows(&format!(
                    "SELECT elevator_guid FROM game_saved_passenger WHERE character_guid = {rider}"
                ))[0]["elevator_guid"],
                elevator.subject.to_string()
            );
        }
        if missing {
            scene.step("operator_delete_gameobject", json!([elevator.subject]));
        }
        let login = scene.connect(name, rider);
        let owner = scene.received(&login, name);
        let (index, create) = owner
            .iter()
            .enumerate()
            .find_map(|(i, p)| create_of(p, rider).map(|c| (i, c)))
            .unwrap();
        if missing {
            assert!(!create.movement.contains_key("transport_guid"));
            assert!(scene
                .shard
                .query_rows("SELECT character_guid FROM game_elevator_passenger")
                .is_empty());
            let ashore = scene.regrant(hunter, false).create("Witness");
            assert!(!ashore.movement.contains_key("transport_guid"));
        } else {
            assert!(owner[..index]
                .iter()
                .any(|p| create_of(p, elevator.wire_guid).is_some()));
            let verify = owner.iter().find(|p| p.opcode == Some(0x236)).unwrap();
            assert_eq!(
                &verify.body[4..],
                offset.map(f32::to_le_bytes).as_flattened()
            );
            assert_aboard(create);
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_party_sees_a_pets_real_health_and_its_owner_alone_its_owner_values() {
    let mut scene = Scene::start("fan-out-pet");
    let hunter = scene.guid("Hunter");
    let pet = hunter_pet(&scene);
    let shard = &scene.shard;
    // At a maximum of 100 the percent a stranger sees equals the health the party sees.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET max_health = 250 WHERE guid = {pet}"
    ));
    shard.assert_call("debug_set_health", &[&pet.to_string(), "90"]);
    scene.settle();

    let packets = scene.step("debug_regrant_unit", json!([pet, false, 0, 1]));
    let pets = scene.fan(&packets, pet);
    pets.assert_sequence(
        "Hunter",
        &[
            CREATED,
            Delivery::Packet(SMSG_UPDATE_OBJECT),
            Delivery::Packet(SMSG_UPDATE_OBJECT),
            Delivery::Packet(SMSG_PET_SPELLS),
        ],
    );
    for name in ["Tagger", "Stranger", "Witness"] {
        pets.assert_sequence(name, &[CREATED, Delivery::Packet(SMSG_UPDATE_OBJECT)]);
    }
    for (name, health) in [
        ("Hunter", (90, 250)),
        ("Tagger", (90, 250)),
        ("Stranger", (36, 100)),
        ("Witness", (36, 100)),
    ] {
        assert_eq!(
            pets.create(name).health(),
            health,
            "{name} sees the pet's health"
        );
    }
    let owner_fields = BTreeSet::from([
        idx::UNIT_POWER1 + 4,
        idx::UNIT_MAXPOWER1 + 1,
        idx::UNIT_MAXPOWER1 + 3,
        idx::UNIT_MAXPOWER1 + 4,
        idx::UNIT_BYTES_1,
        idx::UNIT_PETNUMBER,
        idx::UNIT_PET_NAME_TIMESTAMP,
        idx::UNIT_PETNEXTLEVELEXP,
        idx::UNIT_CREATED_BY_SPELL,
        idx::UNIT_BASE_HEALTH,
    ]);
    let mut stranger_fields = owner_fields.clone();
    stranger_fields.extend([idx::UNIT_HEALTH, idx::UNIT_MAXHEALTH]);
    assert_creates_differ_only_in(
        &pets,
        &NAMES,
        &BTreeMap::from([
            ("Tagger", owner_fields),
            ("Stranger", stranger_fields.clone()),
            ("Witness", stranger_fields),
        ]),
    );
    let owner_only = [idx::UNIT_PETEXPERIENCE, idx::UNIT_PETNEXTLEVELEXP];
    for name in NAMES {
        let values: Vec<_> = pets
            .of(name)
            .iter()
            .filter(|packet| !matches!(packet.audience, NativeAudience::Grant(_)))
            .filter(|packet| packet.opcode == Some(SMSG_UPDATE_OBJECT))
            .map(|packet| values_of(packet, pet))
            .collect();
        assert_eq!(
            values.len(),
            if name == "Hunter" { 2 } else { 1 },
            "{name} gets one pet VALUES, and the owner the pet's sheet after it"
        );
        assert!(
            values[0].contains_key(&idx::UNIT_PETNUMBER),
            "{name} learns the pet's name"
        );
        if let Some(sheet) = values.get(1) {
            // A new pet at loyalty level 1 has earned no training points: vmangos shows -(0 + 1).
            assert_eq!(sheet.get(&idx::UNIT_TRAINING_POINTS), Some(&u32::MAX));
        }
        assert_eq!(
            owner_only.iter().any(|field| values[0].contains_key(field)),
            name == "Hunter",
            "{name} sees the pet's experience: {:?}",
            values[0]
        );
        let summon_links = scene
            .received(&packets, name)
            .iter()
            .filter(|packet| !matches!(packet.audience, NativeAudience::Grant(_)))
            .filter(|packet| packet.opcode == Some(SMSG_UPDATE_OBJECT))
            .filter(|packet| {
                values_of(packet, hunter).get(&idx::UNIT_SUMMON) == Some(&(pet as u32))
            })
            .count();
        assert_eq!(
            summon_links,
            usize::from(name == "Hunter"),
            "{name} gets the summon link"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_is_known_to_its_peers_and_replays_its_own_auras_to_itself() {
    let mut scene = Scene::start("fan-out-character");
    let hunter = scene.guid("Hunter");
    let hunter_id = hunter.to_string();
    scene
        .shard
        .assert_call("debug_set_level", &[&hunter_id, "60"]);
    scene.step("debug_force_cast", json!([hunter, STAMINA_BUFF]));
    let orders = scene.step("debug_force_cast", json!([hunter, SLOW]));
    // A peer replays only the speeds the mover has acknowledged.
    for (time, force) in [
        (1, SMSG_FORCE_RUN_SPEED_CHANGE),
        (2, SMSG_FORCE_RUN_BACK_SPEED_CHANGE),
        (3, SMSG_FORCE_SWIM_SPEED_CHANGE),
    ] {
        scene.confirm_speed("Hunter", &orders, force, time);
    }
    scene
        .shard
        .assert_call("debug_set_health", &[&hunter_id, "500"]);
    scene.settle();

    // A fresh fan-out may not make a Character new.
    let character = scene.regrant(hunter, true);
    let peers = ["Tagger", "Stranger", "Witness"];
    for name in peers {
        character.assert_sequence(
            name,
            &[
                CREATED,
                Delivery::Packet(SMSG_SPLINE_SET_RUN_SPEED),
                Delivery::Packet(SMSG_SPLINE_SET_RUN_BACK_SPEED),
                Delivery::Packet(SMSG_SPLINE_SET_SWIM_SPEED),
            ],
        );
        let create = character.create(name);
        assert_eq!(create.kind, CREATE_OBJECT, "a Character is never new");
        assert_eq!(create.update_flags() & UPDATEFLAG_SELF, 0);
    }
    let own = character.sequence("Hunter");
    assert_eq!(
        own[0],
        Delivery::Grant(None),
        "the Hunter's own Grant carries no CREATE"
    );
    assert!(
        own.contains(&Delivery::Packet(SMSG_FORCE_RUN_SPEED_CHANGE))
            && !own.contains(&Delivery::Packet(SMSG_SPLINE_SET_RUN_SPEED)),
        "the Hunter replays its own Auras as their owner: {own:?}"
    );
    let (party, stranger) = (
        character.create("Tagger").health(),
        character.create("Stranger").health(),
    );
    assert_eq!(party.0, 500, "the party sees the real health");
    assert_eq!(stranger.1, 100, "a stranger sees a percent");
    let health_words = BTreeSet::from([idx::UNIT_HEALTH, idx::UNIT_MAXHEALTH]);
    assert_creates_differ_only_in(
        &character,
        &peers,
        &BTreeMap::from([
            ("Stranger", health_words.clone()),
            ("Witness", health_words),
        ]),
    );

    let own_create = scene
        .hunter_entry
        .iter()
        .find_map(|packet| create_of(packet, hunter))
        .expect("world entry sends the Hunter its own CREATE");
    assert_ne!(own_create.update_flags() & UPDATEFLAG_SELF, 0);
    let owner_fields = |create: &Create| {
        create
            .values
            .keys()
            .filter(|&&index| index >= idx::PLAYER_FIELD_INV_SLOT_HEAD)
            .count()
    };
    assert!(
        owner_fields(&own_create) > 0,
        "the owner sees its inventory"
    );
    for name in peers {
        assert_eq!(
            owner_fields(&character.create(name)),
            0,
            "{name} sees no owner field"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_failed_creature_create_skips_one_viewer_and_preserves_the_attack_for_others() {
    let mut scene = Scene::start("fan-out-failed-create");
    let tagger = scene.guid("Tagger");
    let (wolf, _) = wolf(&mut scene);
    scene
        .shard
        .assert_call("debug_engage", &[&wolf.to_string(), &tagger.to_string()]);
    scene.settle();

    let packets = scene.step("debug_regrant_unit", json!([wolf, false, tagger, 1]));
    let fan = scene.fan(&packets, wolf);
    for name in ["Hunter", "Stranger", "Witness"] {
        fan.assert_sequence(name, &[CREATED, Delivery::Packet(SMSG_ATTACKSTART)]);
    }
    assert_skipped(&scene, &packets, "Tagger", wolf);
    // A subsequent successful CREATE must work and must not first revoke a phantom Grant.
    let packets = scene.step("debug_regrant_unit", json!([wolf, false, 0, 1]));
    let fan = scene.fan(&packets, wolf);
    assert!(matches!(
        fan.of("Tagger")[0].audience,
        NativeAudience::Grant(_)
    ));
    // AttackReplay omits the attack start for its own target.
    fan.assert_sequence("Tagger", &[CREATED]);
}

fn assert_skipped(scene: &Scene, packets: &[NativePacket], name: &str, subject: u64) {
    let viewer = scene.guid(name);
    assert!(scene.received(packets, name).iter().all(|p| {
        !p.close_after
            && !matches!(p.audience, NativeAudience::Grant(to) if to.entity_guid == subject)
    }));
    assert_eq!(
        scene
            .shard
            .query_rows(&format!(
                "SELECT character_guid FROM game_native_player WHERE character_guid = {viewer}"
            ))
            .len(),
        1
    );
    assert!(scene
        .shard
        .query_rows(&format!(
        "SELECT id FROM game_aoi_grant WHERE viewer_guid = {viewer} AND entity_guid = {subject}"
    ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_failed_pet_create_keeps_the_owner_online_and_the_pet_visible_to_others() {
    let mut scene = Scene::start("fan-out-subject-gone");
    let hunter = scene.guid("Hunter");
    let pet = hunter_pet(&scene);
    scene.settle();
    let packets = scene.step("debug_regrant_unit", json!([pet, false, hunter, 1]));
    assert_skipped(&scene, &packets, "Hunter", pet);
    let fan = scene.fan(&packets, pet);
    for name in ["Tagger", "Stranger", "Witness"] {
        assert_eq!(fan.sequence(name)[0], CREATED);
    }
}

// Simulate an already resident placement whose template has gone missing.
// The valid object sorts after it and must still be sent in the same pass.
fn broken_placement(scene: &mut Scene) -> (u64, u64) {
    let [broken, valid] = [509001u32, 509002].map(|entry| {
        scene.step(
            "debug_spawn_gameobject",
            json!([entry, GO_TYPE_CHEST, 10, 0, 0, 300.0, 0.0, 0.0, 0, 0, 0, 0]),
        );
        gameobject(&scene.shard, entry)
    });
    scene
        .shard
        .assert_sql("DELETE FROM game_gameobject_template WHERE entry = 509001");
    (broken, valid)
}

fn check_skipped_placement(
    scene: &mut Scene,
    name: &str,
    packets: &[NativePacket],
    broken: u64,
    valid: u64,
) {
    assert_skipped(scene, packets, name, broken);
    assert!(scene.fan(packets, broken).of(name).is_empty());
    assert_eq!(scene.fan(packets, valid).sequence(name)[0], CREATED);
    let failures = format!("SELECT guid FROM game_aoi_create_failure WHERE guid = {broken}");
    assert_eq!(scene.shard.query_rows(&failures).len(), 1);
    let removed = scene.step("operator_delete_gameobject", json!([broken]));
    assert!(scene.fan(&removed, broken).of(name).is_empty());
    assert!(scene.shard.query_rows(&failures).is_empty());
    assert_skipped(scene, &removed, name, broken);
    let removed = scene.step("operator_delete_gameobject", json!([valid]));
    assert!(scene
        .fan(&removed, valid)
        .of(name)
        .iter()
        .any(|p| p.opcode == Some(SMSG_DESTROY_OBJECT)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn respawning_a_missing_template_near_players_neither_grants_nor_destroys_it() {
    let mut scene = Scene::start("respawn-missing-template");
    let (broken, _) = broken_placement(&mut scene);
    // Move the hidden placement beside the viewers without going through spawn validation.
    scene.shard.assert_sql(&format!(
        "UPDATE game_gameobject SET x = 0, despawned = true WHERE guid = {broken}"
    ));
    let spawn = scene.step("debug_force_gameobject_respawn", json!([509001]));
    assert_eq!(
        scene.shard.query_rows(&format!(
            "SELECT despawned FROM game_gameobject WHERE guid = {broken}"
        ))[0]["despawned"],
        "true"
    );
    let removed = scene.step("operator_delete_gameobject", json!([broken]));
    for packets in [&spawn, &removed] {
        let fan = scene.fan(packets, broken);
        for name in NAMES {
            assert!(fan.of(name).is_empty());
            assert_skipped(&scene, packets, name, broken);
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn approaching_a_gameobject_without_a_template_keeps_the_session_and_skips_its_destroy() {
    let mut scene = Scene::start("fan-out-missing-template");
    let (broken, valid) = broken_placement(&mut scene);
    let hunter = scene.guid("Hunter");
    let packets = scene.step("debug_teleport", json!([hunter, 0, 300.0, 0.0, 0.0, 0.0]));
    check_skipped_placement(&mut scene, "Hunter", &packets, broken, valid);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn logging_in_beside_a_gameobject_without_a_template_still_creates_other_objects() {
    let mut scene = Scene::start("login-missing-template");
    let (broken, valid) = broken_placement(&mut scene);
    let packets = scene.enter("Visitor", 1, 1, 300);
    check_skipped_placement(&mut scene, "Visitor", &packets, broken, valid);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_death_update_grants_lootable_only_to_the_tagging_party() {
    let mut scene = Scene::start("fan-out-death-lootable");
    let wolf = tagged_wolf(&mut scene);
    let tagger = scene.guid("Tagger");
    // Keep the wolf in sight throughout. A fresh CREATE would conceal a missing VALUES update.
    let packets = scene.step("debug_kill_creature", json!([tagger, wolf]));
    for name in NAMES {
        let flags: Vec<_> = scene
            .received(&packets, name)
            .iter()
            .filter(|packet| packet.opcode == Some(SMSG_UPDATE_OBJECT))
            .filter_map(|packet| {
                values_of(packet, wolf)
                    .get(&idx::UNIT_DYNAMIC_FLAGS)
                    .copied()
            })
            .collect();
        let entitled = matches!(name, "Hunter" | "Tagger");
        assert_eq!(
            flags.last().map(|word| word & LOOTABLE != 0),
            Some(entitled),
            "{name}: {flags:?}"
        );
        if !entitled {
            assert!(
                flags.iter().all(|word| word & LOOTABLE == 0),
                "{name}: {flags:?}"
            );
        }
    }
}
