use std::io::Cursor;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, FIXTURE_JERKY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_FLAG, E_OPEN_LOCK, M_FEAR, M_POLY, M_ROOT, M_STUN, P_FLAG, P_MECHANIC, P_RAW,
    T_SCRIPTED, T_SELF,
};
use lyracore_test_support::{actor, Field, ReducerConnection, Standalone};
use wow_world_messages::vanilla::{
    ClientMessage, SpellCastTargets, SpellCastTargets_SpellCastTargetFlags,
    SpellCastTargets_SpellCastTargetFlags_Gameobject, SpellCastTargets_SpellCastTargetFlags_Item,
    CMSG_CAST_SPELL,
};
use wow_world_messages::Guid;

use super::buy_in_slot::{delivered_until, delivered_while, request};
use super::{enter, fixture};

const CMSG_OPEN_ITEM: u32 = 0x0ac;
const CMSG_CAST_SPELL_OPCODE: u32 = 0x12e;
const CMSG_WRAP_ITEM: u32 = 0x1d3;
const SMSG_CAST_RESULT: u16 = 0x130;
const ALREADY_OPEN: u8 = 0x06;
const LOW_CASTLEVEL: u8 = 0x2c;
const STACKABLE_CANT_BE_WRAPPED: u8 = 43;
const ITEM_FLAG_WRAPPER: u32 = 0x200;
const LOCKPICKING: u32 = 633;
const PICK_LOCK: u32 = 5_093_092;
const WRAPPING_PAPER: u32 = 900_504;
const GIFT: u32 = 900_505;
const TRINKET: u32 = 900_506;
const LOCKBOX_COPPER: u32 = 41;
const CMSG_GAMEOBJ_USE: u32 = 0x0b1;
const CMSG_AUTOSTORE_LOOT_ITEM: u32 = 0x108;
const CMSG_LOOT_MONEY: u32 = 0x15e;
const CMSG_LOOT_RELEASE: u32 = 0x15f;
const SMSG_MONSTER_MOVE: u16 = 0x0dd;
const SMSG_INVENTORY_CHANGE_FAILURE: u16 = 0x112;
const SMSG_LOOT_RESPONSE: u16 = 0x160;
const SMSG_LOOT_RELEASE_RESPONSE: u16 = 0x161;
const SMSG_DESTROY_OBJECT: u16 = 0x0aa;

const ITEM_LOCKED: u8 = 0x24;
const CANT_DO_RIGHT_NOW: u8 = 0x27;
const ITEM_FLAG_LOOTABLE: u32 = 0x4;
const BACKPACK: u8 = 255;
const LOOT_CORPSE: u8 = 1;

const CLAM: u32 = 900_501;
const LOCKBOX: u32 = 900_502;
const LOCKBOX_LOCK: u32 = 900_503;
const COIN_CHEST: u32 = 900_601;
const RESPAWNING_CHEST: u32 = 900_602;
const QUEST_CHEST: u32 = 900_603;
const QUEST_CHEST_LOOT: u32 = 900_604;
const JERKY_QUEST: u32 = 900_605;
const CHEST_RESPAWN_SECS: u32 = 600;
const CHEST_RESPAWN_MICROS: u64 = 600_000_000;
const PARTLY_LOOTED_CHEST_SECS: u64 = 5 * 60;
const VIRTUAL_START_MICROS: &str = "1800000000000000";
const CLAM_COPPER: u32 = 37;
const CHEST_COPPER: u32 = 25;
const CONTROL_SELF: u32 = 5_093_091;
const PREVENT_FLEEING_SELF: u32 = 5_093_093;
// Spell.dbc SPELL_AURA_PREVENTS_FLEEING, as Judgement of Justice carries it.
const AURA_PREVENTS_FLEEING: i32 = 92;
// (control class, Spell.dbc source aura); Gouge's source stun imports with the M_POLY class.
const STUN: (i32, i32) = (M_STUN, 12);
const FEAR: (i32, i32) = (M_FEAR, 7);
const ROOT: (i32, i32) = (M_ROOT, 26);
const POLYMORPH: (i32, i32) = (M_POLY, 5);
const GOUGE: (i32, i32) = (M_POLY, 12);
const PACIFY: (i32, i32) = (M_POLY, 25);

struct Stage {
    shard: Standalone,
    connection: ReducerConnection,
    character: u64,
}

fn stage(name: &str) -> Stage {
    let (shard, character, _) = fixture(name);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&character.to_string()]);
    let mut connection = enter(&shard, character);
    shard.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {character}"
    ));
    connection.drain_packets();
    Stage {
        shard,
        connection,
        character,
    }
}

impl Stage {
    fn lootable_template(&self, entry: u32, lock_id: u32, copper: u32) {
        self.shard.insert_row(
            "game_item_template",
            &[
                ("entry", &entry),
                ("class", &15),
                ("name", &"Fixture lootable"),
                ("max_stack", &1),
                ("item_flags", &ITEM_FLAG_LOOTABLE),
                ("lock_id", &lock_id),
                ("money_min", &copper),
                ("money_max", &copper),
            ],
        );
    }

    fn grant(&self, entry: u32) -> (u64, u8) {
        self.shard.assert_call(
            "debug_grant_item",
            &[&self.character.to_string(), &entry.to_string(), "1"],
        );
        let row = self.shard.query_rows(&format!(
            "SELECT guid, slot FROM game_item_instance WHERE owner_guid = {} AND entry = {entry}",
            self.character
        ))[0]
            .clone();
        (row["guid"].parse().unwrap(), row["slot"].parse().unwrap())
    }

    fn open(&mut self, slot: u8) -> Vec<(u16, Vec<u8>)> {
        request(&mut self.connection, CMSG_OPEN_ITEM, vec![BACKPACK, slot])
    }

    fn money(&self) -> u32 {
        self.shard.query_rows(&format!(
            "SELECT money FROM game_world_entity WHERE guid = {}",
            self.character
        ))[0]["money"]
            .parse()
            .unwrap()
    }

    fn held(&self, entry: u32) -> usize {
        self.shard
            .query_rows(&format!(
                "SELECT guid FROM game_item_instance WHERE owner_guid = {} AND entry = {entry}",
                self.character
            ))
            .len()
    }

    fn spawn_chest(&self, entry: u32, template: &[Field]) -> u64 {
        let mut fields: Vec<Field> = vec![
            ("entry", &entry),
            ("type_id", &3),
            ("name", &"Fixture chest"),
        ];
        if !template.iter().any(|(key, _)| *key == "lock_id") {
            fields.push(("lock_id", &OPENING));
        }
        fields.extend_from_slice(template);
        self.shard.insert_row("game_gameobject_template", &fields);
        let at = self.shard.query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {}",
            self.character
        ))[0]
            .clone();
        self.shard.assert_call(
            "debug_spawn_gameobject",
            &[
                &entry.to_string(),
                "3",
                "0",
                "0",
                &at["map_id"],
                &at["x"],
                &at["y"],
                &at["z"],
                "0",
                "0",
                "0",
                "0",
            ],
        );
        self.shard.query_rows(&format!(
            "SELECT guid FROM game_gameobject WHERE template_entry = {entry}"
        ))[0]["guid"]
            .parse()
            .unwrap()
    }

    fn spawn_chest_with_jerky(&self, entry: u32) -> u64 {
        self.spawn_chest(
            entry,
            &[
                ("data_0", &FIXTURE_JERKY),
                ("respawn_secs", &CHEST_RESPAWN_SECS),
            ],
        )
    }

    fn chest_settings(&self, restock: i32, min: i32, max: i32) {
        let mut data = vec![0_i32; 24];
        data[2..6].copy_from_slice(&[restock, 0, min, max]);
        let query = (RESPAWNING_CHEST, String::new(), data, 0u32);
        self.shard.assert_load_rows(
            "gameobjects",
            "game_gameobject_query",
            "insert",
            &spacetimedb::sats::bsatn::to_vec(&vec![query]).unwrap(),
        );
    }

    fn virtual_now_micros(&self) -> u64 {
        self.shard
            .query_rows("SELECT now_micros FROM game_conformance_clock WHERE id = 0")[0]
            ["now_micros"]
            .parse()
            .unwrap()
    }

    fn chest_row(&self, chest: u64) -> (String, u64) {
        let row = self.shard.query_rows(&format!(
            "SELECT state, respawn_at_micros FROM game_gameobject WHERE guid = {chest}"
        ))[0]
            .clone();
        (
            row["state"].clone(),
            row["respawn_at_micros"].parse().unwrap(),
        )
    }

    fn loot_rows(&self, source: u64) -> usize {
        self.shard
            .query_rows(&format!(
                "SELECT id FROM game_corpse_loot WHERE corpse_guid = {source}"
            ))
            .len()
    }

    fn open_chest(&mut self, chest: u64) -> Vec<(u16, Vec<u8>)> {
        open_chest(&self.shard, &mut self.connection, self.character, chest)
    }

    fn use_object(&mut self, chest: u64) -> Vec<(u16, Vec<u8>)> {
        request(
            &mut self.connection,
            CMSG_GAMEOBJ_USE,
            wire_guid(chest).to_le_bytes().into(),
        )
    }

    fn force_due(&self, chest: u64) {
        self.shard.assert_sql(&format!(
            "UPDATE game_gameobject SET respawn_at_micros = 1 WHERE guid = {chest}"
        ));
        self.shard
            .assert_call("debug_advance_roll_batch", &["1000"]);
    }

    fn release(&mut self, source: u64) -> Vec<(u16, Vec<u8>)> {
        request(
            &mut self.connection,
            CMSG_LOOT_RELEASE,
            wire_guid(source).to_le_bytes().into(),
        )
    }

    fn despawned(&self, chest: u64) -> bool {
        despawned(&self.shard, chest)
    }

    fn shown(&self, chest: u64) -> bool {
        !self
            .shard
            .query_rows(&format!(
                "SELECT id FROM game_aoi_grant WHERE viewer_guid = {} AND layer = 1 AND entity_guid = {chest}",
                self.character
            ))
            .is_empty()
    }

    fn loot_row_ids(&self, source: u64) -> Vec<String> {
        let mut ids = self
            .shard
            .query_rows(&format!(
                "SELECT id FROM game_corpse_loot WHERE corpse_guid = {source}"
            ))
            .into_iter()
            .map(|row| row["id"].clone())
            .collect::<Vec<_>>();
        ids.sort_unstable();
        ids
    }

    fn position(&self) -> std::collections::BTreeMap<String, String> {
        self.shard.query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {}",
            self.character
        ))[0]
            .clone()
    }

    fn second_character(&self) -> u64 {
        let account = self
            .shard
            .query_rows("SELECT id FROM game_account WHERE username = 'CONFORMANCE'")[0]["id"]
            .clone();
        self.shard.assert_call(
            "create_character",
            &[
                &account,
                "\"Chestmate\"",
                "1",
                "1",
                "0",
                "0",
                "0",
                "0",
                "0",
                "0",
            ],
        );
        let guid: u64 = self
            .shard
            .query_rows("SELECT guid FROM game_character WHERE name = 'Chestmate'")[0]["guid"]
            .parse()
            .unwrap();
        self.shard
            .assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
        guid
    }

    /// A chest with money, a blade anyone may take, and jerky only a Character on the jerky quest
    /// may take.
    fn spawn_quest_chest(&self) -> u64 {
        self.shard.insert_row(
            "game_quest_template",
            &[
                ("entry", &JERKY_QUEST),
                ("quest_level", &1),
                ("title", &"Chest jerky"),
            ],
        );
        self.shard.insert_row(
            "game_quest_objective",
            &[
                ("id", &JERKY_QUEST),
                ("quest_entry", &JERKY_QUEST),
                ("kind", &1),
                ("target_entry", &FIXTURE_JERKY),
                ("required_count", &1),
            ],
        );
        for (id, item_entry, quest_only) in [
            (900_606u32, FIXTURE_BLADE, false),
            (900_607, FIXTURE_JERKY, true),
        ] {
            self.shard.insert_row(
                "game_gameobject_loot",
                &[
                    ("id", &id),
                    ("loot_id", &QUEST_CHEST_LOOT),
                    ("item_entry", &item_entry),
                    ("chance_bp", &10_000),
                    ("count", &1),
                    ("quest_only", &quest_only),
                ],
            );
        }
        self.spawn_chest(
            QUEST_CHEST,
            &[
                ("data_1", &QUEST_CHEST_LOOT),
                ("respawn_secs", &CHEST_RESPAWN_SECS),
                ("money_min", &CHEST_COPPER),
                ("money_max", &CHEST_COPPER),
            ],
        )
    }

    fn grant_jerky_quest(&self, character: u64) {
        self.shard.assert_call(
            "debug_grant_quest",
            &[&character.to_string(), &JERKY_QUEST.to_string()],
        );
    }

    fn use_as(&self, character: u64, entry: u32) {
        self.shard.assert_call(
            "debug_use_gameobject_entry",
            &[&character.to_string(), &entry.to_string()],
        );
    }

    fn take_money_and_blade(&mut self, chest: u64) {
        request(&mut self.connection, CMSG_LOOT_MONEY, Vec::new());
        let slot: u8 = self.shard.query_rows(&format!(
            "SELECT slot FROM game_corpse_loot WHERE corpse_guid = {chest} AND item_entry = {FIXTURE_BLADE}"
        ))[0]["slot"]
            .parse()
            .unwrap();
        request(&mut self.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![slot]);
        assert_eq!(self.held(FIXTURE_BLADE), 1);
    }

    fn jerky_rows(&self, chest: u64) -> usize {
        self.shard
            .query_rows(&format!(
                "SELECT id FROM game_corpse_loot WHERE corpse_guid = {chest} AND item_entry = {FIXTURE_JERKY}"
            ))
            .len()
    }

    fn open_loot(&self) -> String {
        self.shard.query_rows(&format!(
            "SELECT open_loot FROM game_native_player WHERE character_guid = {}",
            self.character
        ))[0]["open_loot"]
            .clone()
    }

    fn control_self(&self, (control_class, source_aura): (i32, i32)) {
        self.shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &CONTROL_SELF),
                ("name", &"Loot fixture control"),
                ("school_mask", &1u8),
                ("range_yd", &30),
                ("is_negative", &true),
                ("duration_ms", &600_000u32),
                ("spell_level", &1),
            ],
        );
        self.shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(CONTROL_SELF, 0)),
                ("spell_id", &CONTROL_SELF),
                ("effect_index", &0u8),
                ("kind", &A_CONTROL),
                ("target", &T_SELF),
                ("p_0", &control_class),
                ("p_0_kind", &P_MECHANIC),
                ("p_1", &source_aura),
            ],
        );
        self.shard.assert_call(
            "debug_force_cast",
            &[&self.character.to_string(), &CONTROL_SELF.to_string()],
        );
    }

    fn define_flag_aura(&self, spell: u32) {
        self.shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &format!("Loot fixture {spell}")),
                ("school_mask", &2u8),
                ("range_yd", &30),
                ("duration_ms", &600_000u32),
                ("spell_level", &1),
            ],
        );
        self.shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 0)),
                ("spell_id", &spell),
                ("effect_index", &0u8),
                ("kind", &A_FLAG),
                ("target", &T_SELF),
                ("p_0_kind", &P_FLAG),
                ("p_1", &AURA_PREVENTS_FLEEING),
            ],
        );
    }

    /// Applies a self-cast Aura that prevents fleeing, as Judgement of Justice does to its target.
    fn prevent_fleeing(&self) {
        self.define_flag_aura(PREVENT_FLEEING_SELF);
        self.shard.assert_call(
            "debug_force_cast",
            &[
                &self.character.to_string(),
                &PREVENT_FLEEING_SELF.to_string(),
            ],
        );
    }

    /// Applies a self-cast control Aura and returns the packets up to the release of `source`.
    fn control_with_window_on(&mut self, control: (i32, i32), source: u64) -> Vec<(u16, Vec<u8>)> {
        self.control_self(control);
        delivered_until(&mut self.connection, &release_response(source))
    }

    fn control_leaves_window_open(&mut self, control: (i32, i32)) {
        self.lootable_template(CLAM, 0, CLAM_COPPER);
        let (clam, slot) = self.grant(CLAM);
        window(&self.open(slot), clam);

        self.control_self(control);

        let control_auras = self.shard.query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = {CONTROL_SELF}",
            self.character
        ));
        assert_eq!(control_auras.len(), 1);
        assert_eq!(self.open_loot(), clam.to_string());
    }

    fn clam_opened_and_emptied(&mut self) -> u64 {
        self.lootable_template(CLAM, 0, CLAM_COPPER);
        self.shard.insert_row(
            "game_item_loot",
            &[
                ("id", &900_501),
                ("lootable_entry", &CLAM),
                ("item_entry", &FIXTURE_JERKY),
                ("chance_bp", &10_000),
                ("count", &1),
                ("min_count", &1),
            ],
        );
        let (clam, slot) = self.grant(CLAM);
        window(&self.open(slot), clam);
        request(&mut self.connection, CMSG_LOOT_MONEY, Vec::new());
        request(&mut self.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
        clam
    }

    /// Kills the Character and returns what its client receives until the release of `source`.
    fn die_with_window_on(&mut self, source: u64) -> Vec<(u16, Vec<u8>)> {
        self.shard
            .assert_call("debug_set_health", &[&self.character.to_string(), "0"]);
        delivered_until(&mut self.connection, &release_response(source))
    }
}

impl Stage {
    /// A level 20 Character with `skill` Lockpicking, a Pick Lock fixture and a lockbox of skill 70.
    fn lockbox(&mut self, skill: u32) -> (u64, u8) {
        let character = self.character.to_string();
        self.shard
            .assert_call("debug_set_level", &[&character, "20"]);
        self.shard.assert_call(
            "debug_set_skill",
            &[&character, &LOCKPICKING.to_string(), &skill.to_string()],
        );
        self.shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &PICK_LOCK),
                ("name", &"Pick Lock fixture"),
                ("school_mask", &1u8),
                ("cast_time_ms", &200u32),
                ("spell_level", &1),
            ],
        );
        self.shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(PICK_LOCK, 0)),
                ("spell_id", &PICK_LOCK),
                ("kind", &E_OPEN_LOCK),
                ("base_points", &5),
                ("target", &T_SCRIPTED),
                ("p_0", &1),
                ("p_0_kind", &P_RAW),
            ],
        );
        self.shard
            .assert_call("debug_learn_spell", &[&character, &PICK_LOCK.to_string()]);
        self.lootable_template(LOCKBOX, LOCKBOX_LOCK, LOCKBOX_COPPER);
        self.shard.insert_row(
            "game_lock",
            &[
                ("id", &900_503),
                ("lock_id", &LOCKBOX_LOCK),
                ("index", &0),
                ("kind", &2),
                ("property", &LOCKPICKING),
                ("required_skill", &70),
            ],
        );
        let lockbox = self.grant(LOCKBOX);
        self.connection.drain_packets();
        lockbox
    }

    fn pick(&mut self, item: u64) -> Vec<(u16, Vec<u8>)> {
        self.pick_target(SpellCastTargets_SpellCastTargetFlags::new_item(
            SpellCastTargets_SpellCastTargetFlags_Item::Item {
                item: Guid::new(item),
            },
        ))
    }

    fn pick_target(
        &mut self,
        target_flags: SpellCastTargets_SpellCastTargetFlags,
    ) -> Vec<(u16, Vec<u8>)> {
        self.cast_target(PICK_LOCK, target_flags)
    }

    fn cast_target(
        &mut self,
        spell: u32,
        target_flags: SpellCastTargets_SpellCastTargetFlags,
    ) -> Vec<(u16, Vec<u8>)> {
        send_cast(&mut self.connection, spell, target_flags)
    }

    /// `packets` and those that follow, until a Loot Window on `source` is among them.
    fn until_window(&mut self, packets: Vec<(u16, Vec<u8>)>, source: u64) -> Vec<(u16, Vec<u8>)> {
        delivered_while(&mut self.connection, packets, |packets| {
            !packets.iter().any(|(opcode, body)| {
                *opcode == SMSG_LOOT_RESPONSE && body[..8] == wire_guid(source).to_le_bytes()
            })
        })
    }

    fn lockpicking(&self) -> String {
        self.shard.query_rows(&format!(
            "SELECT * FROM game_player_skill WHERE character_guid = {} AND skill_line = {LOCKPICKING}",
            self.character
        ))[0]["current"]
            .clone()
    }

    fn wrapping_templates(&self) {
        for (entry, name, max_stack, flags) in [
            (WRAPPING_PAPER, "Fixture paper", 20, ITEM_FLAG_WRAPPER),
            (GIFT, "Fixture gift", 1, ITEM_FLAG_WRAPPER),
            (TRINKET, "Fixture trinket", 1, 0),
        ] {
            self.shard.insert_row(
                "game_item_template",
                &[
                    ("entry", &entry),
                    ("class", &15),
                    ("name", &name),
                    ("max_stack", &max_stack),
                    ("item_flags", &flags),
                ],
            );
        }
        self.shard.insert_row(
            "game_item_wrapper",
            &[("entry", &WRAPPING_PAPER), ("gift_entry", &GIFT)],
        );
    }

    fn entry_of(&self, item: u64) -> String {
        self.shard.query_rows(&format!(
            "SELECT entry FROM game_item_instance WHERE guid = {item}"
        ))[0]["entry"]
            .clone()
    }

    fn wrap(&mut self, paper_slot: u8, item_slot: u8) -> Vec<(u16, Vec<u8>)> {
        request(
            &mut self.connection,
            CMSG_WRAP_ITEM,
            vec![BACKPACK, paper_slot, BACKPACK, item_slot],
        )
    }

    /// Mails a gift and takes it as the recipient; returns the new Item's guid and slot.
    fn mail_gift(&self, from: &str, to: &str, gift: u64) -> (u64, u8) {
        self.shard.assert_call(
            "realm_mail_send",
            &[
                &actor(from),
                to,
                "\"Gift\"",
                "\"\"",
                "0",
                "0",
                &gift.to_string(),
                "true",
            ],
        );
        let mail = self.shard.query_rows(&format!(
            "SELECT id FROM game_mail WHERE recipient_guid = {to} AND item_entry = {GIFT}"
        ))[0]["id"]
            .clone();
        self.shard.assert_sql(&format!(
            "UPDATE game_mail SET deliver_micros = 0 WHERE id = {mail}"
        ));
        self.shard
            .assert_call("realm_mail_take_item", &[&actor(to), &mail]);
        let row = self.shard.query_rows(&format!(
            "SELECT guid, slot FROM game_item_instance WHERE owner_guid = {to} AND entry = {GIFT}"
        ))[0]
            .clone();
        assert_eq!(row["guid"], gift.to_string());
        (row["guid"].parse().unwrap(), row["slot"].parse().unwrap())
    }
}

fn cast_refused(reason: u8) -> (u16, Vec<u8>) {
    let mut body = PICK_LOCK.to_le_bytes().to_vec();
    body.extend([2, reason]);
    (SMSG_CAST_RESULT, body)
}

// debug_spawn_gameobject uses the template entry as its spawn counter.
fn send_cast(
    connection: &mut ReducerConnection,
    spell: u32,
    target_flags: SpellCastTargets_SpellCastTargetFlags,
) -> Vec<(u16, Vec<u8>)> {
    let mut frame = Vec::new();
    CMSG_CAST_SPELL {
        spell,
        targets: SpellCastTargets { target_flags },
    }
    .write_unencrypted_client(&mut Cursor::new(&mut frame))
    .unwrap();
    // A client frame is a two-byte size and a four-byte opcode before the body.
    request(connection, CMSG_CAST_SPELL_OPCODE, frame[6..].to_vec())
}

pub(super) const OPENING: u32 = 5_093_094;

pub(super) fn open_chest(
    shard: &Standalone,
    connection: &mut ReducerConnection,
    character: u64,
    chest: u64,
) -> Vec<(u16, Vec<u8>)> {
    teach_opening(shard, character, OPENING, OPENING, 5, 0);
    cast_opening(connection, chest, OPENING)
}

pub(super) fn teach_opening(
    shard: &Standalone,
    character: u64,
    spell: u32,
    lock: u32,
    property: i32,
    cast_ms: u32,
) {
    if shard
        .query_rows(&format!(
            "SELECT spell_id FROM game_spell WHERE spell_id = {spell}"
        ))
        .is_empty()
    {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("cast_time_ms", &cast_ms),
                ("interrupt_flags", &31u32),
                ("name", &"Opening"),
                ("school_mask", &1u8),
                ("spell_level", &1),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 0)),
                ("spell_id", &spell),
                ("kind", &E_OPEN_LOCK),
                ("target", &lyracore_shared::spell::taxonomy::T_GAMEOBJECT),
                ("p_0", &property),
                ("p_0_kind", &P_RAW),
            ],
        );
        shard.insert_row(
            "game_lock",
            &[
                ("id", &spell),
                ("lock_id", &lock),
                ("kind", &3),
                ("property", &property),
            ],
        );
        shard.assert_call(
            "debug_learn_spell",
            &[&character.to_string(), &spell.to_string()],
        );
    }
}

pub(super) fn cast_opening(
    connection: &mut ReducerConnection,
    chest: u64,
    spell: u32,
) -> Vec<(u16, Vec<u8>)> {
    send_cast(
        connection,
        spell,
        SpellCastTargets_SpellCastTargetFlags::new_gameobject(
            SpellCastTargets_SpellCastTargetFlags_Gameobject::Gameobject {
                gameobject: Guid::new(wire_guid(chest)),
            },
        ),
    )
}

// The client sees both the entry and the counter, while database queries use the latter.
fn wire_guid(source: u64) -> u64 {
    if lyracore_shared::guid::is_gameobject(source)
        && lyracore_shared::guid::low(source)
            <= u64::from(lyracore_package_delta::OPERATOR_SPAWN_ID_CEIL)
    {
        source | (lyracore_shared::guid::low(source) << 24)
    } else {
        source
    }
}

fn release_response(source: u64) -> (u16, Vec<u8>) {
    let mut body = wire_guid(source).to_le_bytes().to_vec();
    body.push(1);
    (SMSG_LOOT_RELEASE_RESPONSE, body)
}

fn despawned(shard: &Standalone, chest: u64) -> bool {
    shard.query_rows(&format!(
        "SELECT despawned FROM game_gameobject WHERE guid = {chest}"
    ))[0]["despawned"]
        == "true"
}

fn window(packets: &[(u16, Vec<u8>)], source: u64) -> Vec<u8> {
    packets
        .iter()
        .find(|(opcode, body)| {
            *opcode == SMSG_LOOT_RESPONSE
                && body[..8] == wire_guid(source).to_le_bytes()
                && body[8] != 0
        })
        .unwrap_or_else(|| panic!("no Loot Window on {source}: {packets:?}"))
        .1
        .clone()
}

fn window_money(window: &[u8]) -> u32 {
    u32::from_le_bytes(window[9..13].try_into().unwrap())
}

fn inventory_failure(reason: u8, item: u64) -> (u16, Vec<u8>) {
    let mut body = vec![reason];
    body.extend(item.to_le_bytes());
    body.extend([0; 9]);
    (SMSG_INVENTORY_CHANGE_FAILURE, body)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn dragons_eye_opens_one_disenchant_window_and_auto_stores_the_shard_on_release() {
    const EYE: u32 = 10829;
    const SHARD: u32 = 14344;
    let mut stage = stage("item-loot-disenchant");
    stage.shard.insert_row(
        "game_item_template",
        &[
            ("entry", &EYE),
            ("class", &4),
            ("quality", &3),
            ("name", &"Dragon's Eye"),
            ("max_stack", &1),
        ],
    );
    stage.shard.insert_row(
        "game_item_template",
        &[
            ("entry", &SHARD),
            ("class", &7),
            ("name", &"Large Brilliant Shard"),
            ("max_stack", &20),
        ],
    );
    let (eye, slot) = stage.grant(EYE);
    let character = stage.character.to_string();
    let source = slot;
    let slot = slot.to_string();
    let args = &[character.as_str(), slot.as_str()];
    assert!(!stage.shard.call("debug_disenchant", args).status.success());
    assert_eq!(stage.held(EYE), 1);
    stage.shard.insert_row(
        "game_item_disenchant",
        &[("entry", &EYE), ("disenchant_id", &48)],
    );
    stage.shard.insert_row(
        "game_disenchant_loot",
        &[
            ("id", &1),
            ("disenchant_id", &48),
            ("item_entry", &SHARD),
            ("chance_bp", &10_000),
            ("group_id", &1),
            ("min_count", &1),
            ("count", &1),
        ],
    );
    stage.shard.assert_call("debug_disenchant", args);
    let response = window(&stage.until_window(Vec::new(), eye), eye);
    assert_eq!(response[8], 4);
    assert_eq!(window_money(&response), 0);
    assert_eq!(response[13], 1);
    assert_eq!(
        u32::from_le_bytes(response[15..19].try_into().unwrap()),
        SHARD
    );
    assert_eq!(u32::from_le_bytes(response[19..23].try_into().unwrap()), 1);
    assert_eq!(stage.held(SHARD), 0);
    assert_eq!(stage.held(EYE), 1);
    assert!(!stage.shard.call("debug_disenchant", args).status.success());
    let swap = request(
        &mut stage.connection,
        0x10c,
        vec![BACKPACK, 24, BACKPACK, source],
    );
    assert!(swap.contains(&inventory_failure(49, eye)), "{swap:?}"); // EQUIP_ERR_ALREADY_LOOTED
    assert_eq!(stage.loot_rows(eye), 1);
    stage.release(eye);
    assert_eq!(stage.held(SHARD), 1);
    assert_eq!(stage.held(EYE), 0);
    assert_eq!(stage.loot_rows(eye), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_empty_disenchant_table_opens_and_consumes_the_item_on_release() {
    let mut stage = stage("item-loot-empty-disenchant");
    stage.shard.insert_row(
        "game_item_template",
        &[
            ("entry", &TRINKET),
            ("class", &4),
            ("quality", &3),
            ("name", &"Fixture trinket"),
            ("max_stack", &1),
        ],
    );
    stage.shard.insert_row(
        "game_item_disenchant",
        &[("entry", &TRINKET), ("disenchant_id", &900_507)],
    );
    let (item, slot) = stage.grant(TRINKET);
    stage.shard.assert_call(
        "debug_disenchant",
        &[&stage.character.to_string(), &slot.to_string()],
    );
    let response = window(&stage.until_window(Vec::new(), item), item);
    assert_eq!(response[8], 4);
    assert_eq!(window_money(&response), 0);
    assert_eq!(response[13], 0);
    assert_eq!(stage.held(TRINKET), 1);
    stage.release(item);
    assert_eq!(stage.held(TRINKET), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn opening_a_clam_gives_its_item_and_money_and_destroys_the_emptied_clam() {
    let mut stage = stage("item-loot-clam");
    stage.lootable_template(CLAM, 0, CLAM_COPPER);
    stage.shard.insert_row(
        "game_item_loot",
        &[
            ("id", &900_501),
            ("lootable_entry", &CLAM),
            ("item_entry", &FIXTURE_JERKY),
            ("chance_bp", &10_000),
            ("count", &1),
            ("min_count", &1),
        ],
    );
    let (clam, slot) = stage.grant(CLAM);
    assert_eq!(slot, 23);
    request(
        &mut stage.connection,
        0x10c,
        vec![BACKPACK, 24, BACKPACK, slot],
    );
    let money_before = stage.money();

    let window = window(&stage.open(24), clam);
    assert_eq!(window[8], LOOT_CORPSE);
    assert_eq!(window_money(&window), CLAM_COPPER);
    assert_eq!(window[13], 1, "one item in the window");
    assert_eq!(window[14], 0, "the item sits in loot slot 0");
    assert_eq!(
        u32::from_le_bytes(window[15..19].try_into().unwrap()),
        FIXTURE_JERKY
    );
    // Auto-store can move persistent loot back to the first backpack slot.
    request(&mut stage.connection, 0x10b, vec![BACKPACK, 24, BACKPACK]);
    assert_eq!(
        stage.shard.query_rows(&format!(
            "SELECT slot FROM game_item_instance WHERE guid = {clam}"
        ))[0]["slot"],
        "23"
    );
    assert_eq!(stage.open_loot(), clam.to_string());

    request(&mut stage.connection, CMSG_LOOT_MONEY, Vec::new());
    request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
    let released = request(
        &mut stage.connection,
        CMSG_LOOT_RELEASE,
        clam.to_le_bytes().into(),
    );

    let mut release_body = clam.to_le_bytes().to_vec();
    release_body.push(1);
    assert!(released.contains(&(SMSG_LOOT_RELEASE_RESPONSE, release_body)));
    assert_eq!(stage.money(), money_before + CLAM_COPPER);
    assert_eq!(stage.held(FIXTURE_JERKY), 1);
    assert_eq!(stage.held(CLAM), 0, "the emptied clam is destroyed");
    assert!(stage
        .shard
        .query_rows(&format!(
            "SELECT id FROM game_corpse_loot WHERE corpse_guid = {clam}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn opening_an_item_that_is_not_lootable_is_refused() {
    let mut stage = stage("item-loot-not-lootable");
    let (jerky, slot) = stage.grant(FIXTURE_JERKY);

    assert_eq!(
        stage.open(slot),
        [inventory_failure(CANT_DO_RIGHT_NOW, jerky)]
    );
    assert_eq!(stage.open_loot(), "0");
    assert_eq!(stage.held(FIXTURE_JERKY), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn opening_a_lockbox_that_needs_lockpicking_answers_item_locked() {
    let mut stage = stage("item-loot-locked");
    stage.lootable_template(LOCKBOX, LOCKBOX_LOCK, 0);
    stage.shard.insert_row(
        "game_lock",
        &[
            ("id", &900_503),
            ("lock_id", &LOCKBOX_LOCK),
            ("index", &0),
            ("kind", &2),
            ("property", &633),
            ("required_skill", &1),
        ],
    );
    let (lockbox, slot) = stage.grant(LOCKBOX);

    // Ambient movement can arrive alongside the open-item reply.
    let mut replies = stage.open(slot);
    replies.retain(|(opcode, _)| {
        matches!(*opcode, SMSG_INVENTORY_CHANGE_FAILURE | SMSG_LOOT_RESPONSE)
    });
    assert_eq!(replies, [inventory_failure(ITEM_LOCKED, lockbox)]);
    assert_eq!(stage.open_loot(), "0");
    assert!(stage
        .shard
        .query_rows(&format!(
            "SELECT source_guid FROM game_loot_money WHERE source_guid = {lockbox}"
        ))
        .is_empty());
}

fn object_progress(quest: u32, entry: u32, object: u64, required: u32) -> (u16, Vec<u8>) {
    let mut body = Vec::new();
    for word in [quest, entry | 0x8000_0000, 1, required] {
        body.extend(word.to_le_bytes());
    }
    body.extend(wire_guid(object).to_le_bytes());
    (409, body)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn using_the_bashalaran_focus_credits_its_spawn_once() {
    const FOCUS: u32 = 16393;
    const QUEST: u32 = 957;
    let mut stage = stage("quest-goober-focus");
    let object = stage.spawn_chest(FOCUS, &[("lock_id", &80)]);
    let shard = &stage.shard;
    shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET type_id = 10, flags = 4 WHERE entry = {FOCUS}"
    ));
    shard.insert_row(
        "game_lock",
        &[
            ("id", &9000640),
            ("lock_id", &80),
            ("kind", &1),
            ("property", &5338),
        ],
    );
    shard.insert_row(
        "game_gameobject_script_start",
        &[("entry", &FOCUS), ("quest_id", &QUEST)],
    );
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &QUEST),
            ("quest_level", &1),
            ("title", &"Bashal'Aran"),
        ],
    );
    shard.insert_row(
        "game_quest_objective",
        &[
            ("id", &QUEST),
            ("quest_entry", &QUEST),
            ("kind", &2),
            ("target_entry", &FOCUS),
            ("required_count", &1),
        ],
    );
    let character = stage.character.to_string();
    shard.insert_row("game_item_template", &[("entry", &5338), ("name", &"Seal")]);
    shard.assert_call("debug_grant_item", &[&character, "5338", "1"]);
    shard.assert_call("debug_grant_quest", &[&character, &QUEST.to_string()]);
    let progress = |stage: &mut Stage| {
        stage
            .use_object(object)
            .into_iter()
            .filter(|(op, _)| *op == 409)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        progress(&mut stage),
        [object_progress(QUEST, FOCUS, object, 1)]
    );
    assert!(progress(&mut stage).is_empty());
    assert_eq!(
        stage.shard.query_rows(&format!(
            "SELECT counts FROM game_character_quest WHERE quest_entry = {QUEST}"
        ))[0]["counts"],
        "1"
    );
    assert_eq!(stage.held(5338), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_a_successful_open_lock_cast_advances_the_gameobject_spell_objective() {
    let mut stage = stage("quest-open-lock");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let _ = stage.lockbox(60);
    let chest = stage.spawn_chest(QUEST_CHEST, &[("lock_id", &LOCKBOX_LOCK)]);
    let character = stage.character.to_string();
    stage.shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &JERKY_QUEST),
            ("quest_level", &1),
            ("title", &"Open the chest"),
        ],
    );
    stage.shard.insert_row(
        "game_quest_objective",
        &[
            ("id", &JERKY_QUEST),
            ("quest_entry", &JERKY_QUEST),
            (
                "kind",
                &lyracore_shared::quest::objective_kind::USE_GAMEOBJECT,
            ),
            ("target_entry", &QUEST_CHEST),
            ("required_count", &2),
        ],
    );
    stage.shard.insert_row(
        "game_quest_cast_objective",
        &[
            ("id", &JERKY_QUEST),
            ("quest_entry", &JERKY_QUEST),
            ("spell_id", &PICK_LOCK),
        ],
    );
    stage
        .shard
        .assert_call("debug_grant_quest", &[&character, &JERKY_QUEST.to_string()]);
    let cast = |stage: &mut Stage, success: bool| {
        let packets = stage.pick_target(SpellCastTargets_SpellCastTargetFlags::new_gameobject(
            SpellCastTargets_SpellCastTargetFlags_Gameobject::Gameobject {
                gameobject: Guid::new(wire_guid(chest)),
            },
        ));
        assert!(packets.iter().all(|(opcode, _)| *opcode != 409));
        // Credit is delivered when the 200 ms Pick Lock cast completes.
        stage
            .connection
            .call("debug_advance_roll_batch", serde_json::json!([4]))
            .unwrap();
        let progress: Vec<_> = stage
            .connection
            .drain_packets()
            .into_iter()
            .filter(|packet| packet.opcode == Some(409))
            .map(|packet| (409, packet.body))
            .collect();
        if success {
            assert_eq!(
                progress,
                [object_progress(JERKY_QUEST, QUEST_CHEST, chest, 2)]
            );
        } else {
            assert!(progress.is_empty());
        }
        stage.shard.query_rows(&format!(
            "SELECT counts FROM game_character_quest WHERE quest_entry = {JERKY_QUEST}"
        ))[0]["counts"]
            .clone()
    };
    assert_eq!(cast(&mut stage, false), "0", "Lockpicking is below 70");
    stage.shard.assert_call(
        "debug_set_skill",
        &[&character, &LOCKPICKING.to_string(), "90"],
    );
    stage
        .shard
        .insert_row("game_gameobject_unlocked", &[("go_guid", &chest)]);
    assert_eq!(
        cast(&mut stage, true),
        "1",
        "a successful cast credits the quest even if the placement was unlocked earlier"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn picking_a_lockbox_opens_it_for_good_and_raises_lockpicking() {
    let mut stage = stage("item-loot-pick-lock");
    let (lockbox, slot) = stage.lockbox(90);
    stage.shard.insert_row(
        "game_item_loot",
        &[
            ("id", &900_501),
            ("lootable_entry", &LOCKBOX),
            ("item_entry", &FIXTURE_JERKY),
            ("chance_bp", &10_000),
            ("count", &1),
            ("min_count", &1),
        ],
    );

    let started = stage.pick(lockbox);
    let packets = stage.until_window(started, lockbox);

    let mut suffix = vec![0, 0, 16, 0]; // no hits, no misses, TARGET_FLAG_ITEM
    lyracore_protocol::codec::write_packed_guid_u64(&mut suffix, lockbox);
    let go = &packets
        .iter()
        .find(|p| p.0 == 306)
        .expect("Pick Lock launch")
        .1;
    let mut offset = 0;
    for _ in 0..2 {
        offset += 1 + go[offset].count_ones() as usize;
    }
    assert_eq!(&go[offset + 6..], suffix.as_slice());
    let picked = window(&packets, lockbox);
    assert_eq!(picked[13], 1, "the guaranteed drop is visible");
    assert_eq!(picked[8], 2, "a picked item opens as pickpocketing");
    assert_eq!(window_money(&picked), LOCKBOX_COPPER);
    assert_eq!(stage.lockpicking(), "91");
    stage.release(lockbox);
    assert!(stage.pick(lockbox).contains(&cast_refused(ALREADY_OPEN)));
    let reopened = window(&stage.open(slot), lockbox);
    assert_eq!(reopened[8], 1, "CMSG_OPEN_ITEM opens as a corpse");
    assert_eq!(window_money(&reopened), LOCKBOX_COPPER);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn picking_a_chest_opens_its_loot_window_without_a_second_use() {
    let mut stage = stage("item-loot-pick-chest");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    stage.lockbox(90);
    let chest = stage.spawn_chest(
        COIN_CHEST,
        &[
            ("lock_id", &LOCKBOX_LOCK),
            ("money_min", &CHEST_COPPER),
            ("money_max", &CHEST_COPPER),
        ],
    );
    let packets = stage.pick_target(SpellCastTargets_SpellCastTargetFlags::new_gameobject(
        SpellCastTargets_SpellCastTargetFlags_Gameobject::Gameobject {
            gameobject: Guid::new(wire_guid(chest)),
        },
    ));
    // Pick Lock takes 200 ms. The fourth scheduler tick opens the window.
    stage.shard.assert_call("debug_advance_roll_batch", &["3"]);
    assert_eq!(stage.open_loot(), "0");
    stage.shard.assert_call("debug_advance_roll_batch", &["1"]);
    let packets = stage.until_window(packets, chest);
    let picked = window(&packets, chest);
    assert_eq!(picked[8], 2);
    assert_eq!(window_money(&picked), CHEST_COPPER);
    assert_eq!(stage.lockpicking(), "91");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn picking_a_lockbox_above_the_rogues_skill_is_refused() {
    let mut stage = stage("item-loot-pick-lock-low");
    // Keep a power tick out of the exact refusal packet window.
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let (lockbox, slot) = stage.lockbox(64);

    assert!(stage.pick(lockbox).contains(&cast_refused(LOW_CASTLEVEL)));

    assert_eq!(stage.lockpicking(), "64");
    assert_eq!(stage.open(slot), [inventory_failure(ITEM_LOCKED, lockbox)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn opening_a_wrapped_gift_gives_the_item_back() {
    let mut stage = stage("item-loot-gift");
    stage.wrapping_templates();
    let (_, paper_slot) = stage.grant(WRAPPING_PAPER);
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_instance SET stack_count = 2 WHERE owner_guid = {} AND entry = {WRAPPING_PAPER}",
        stage.character
    ));
    let (trinket, slot) = stage.grant(TRINKET);
    stage.connection.drain_packets();

    stage.wrap(paper_slot, slot);

    assert_eq!(stage.entry_of(trinket), GIFT.to_string());
    let paper = stage.shard.query_rows(&format!(
        "SELECT stack_count FROM game_item_instance WHERE owner_guid = {} AND entry = {WRAPPING_PAPER}",
        stage.character
    ));
    assert_eq!(paper[0]["stack_count"], "1");

    stage.open(slot);

    assert_eq!(stage.entry_of(trinket), TRINKET.to_string());
    assert_eq!(stage.open_loot(), "0");
    assert!(stage
        .shard
        .query_rows("SELECT item_guid FROM game_item_dynflags")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_gift_mailed_there_and_back_stays_wrapped_and_opens_into_its_item() {
    let mut stage = stage("item-loot-gift-mail");
    stage.wrapping_templates();
    let me = stage.character.to_string();
    // A Mail between two Characters of one Account arrives at once.
    let account = stage.shard.query_rows(&format!(
        "SELECT account_id FROM game_character WHERE guid = {me}"
    ))[0]["account_id"]
        .clone();
    stage.shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Friend\"",
            "1",
            "1",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let friend = stage
        .shard
        .query_rows("SELECT guid FROM game_character WHERE name = 'Friend'")[0]["guid"]
        .clone();
    stage
        .shard
        .assert_call("debug_spawn_player_entity", &[&friend]);
    for guid in [&me, &friend] {
        stage.shard.assert_call("debug_set_money", &[guid, "100"]);
    }
    let (_, paper_slot) = stage.grant(WRAPPING_PAPER);
    let (trinket, slot) = stage.grant(TRINKET);
    stage.wrap(paper_slot, slot);

    let (gift, _) = stage.mail_gift(&me, &friend, trinket);
    let (gift, slot) = stage.mail_gift(&friend, &me, gift);

    let flags = stage
        .shard
        .query_rows("SELECT item_guid, gift_creator_guid FROM game_item_dynflags");
    assert_eq!(flags.len(), 1, "{flags:?}");
    assert_eq!(flags[0]["item_guid"], gift.to_string());
    assert_eq!(flags[0]["gift_creator_guid"], me, "Mail keeps the wrapper");

    stage.connection.drain_packets();
    stage.open(slot);

    assert_eq!(stage.entry_of(gift), TRINKET.to_string());
    assert!(stage
        .shard
        .query_rows("SELECT item_guid FROM game_item_dynflags")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_stack_cannot_be_gift_wrapped() {
    let mut stage = stage("item-loot-gift-stack");
    stage.wrapping_templates();
    let (_, paper_slot) = stage.grant(WRAPPING_PAPER);
    let (jerky, slot) = stage.grant(FIXTURE_JERKY);
    stage.connection.drain_packets();

    let mut replies = stage.wrap(paper_slot, slot);
    // A nearby creature can move between the packet drain and the wrapping refusal.
    replies.retain(|(opcode, _)| *opcode != SMSG_MONSTER_MOVE);
    assert_eq!(
        replies,
        [inventory_failure(STACKABLE_CANT_BE_WRAPPED, jerky)]
    );

    assert_eq!(stage.entry_of(jerky), FIXTURE_JERKY.to_string());
    assert_eq!(stage.held(WRAPPING_PAPER), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_an_admitted_use_breaks_looting_auras() {
    let mut stage = stage("item-loot-use-interrupt");
    stage.prevent_fleeing();
    stage.shard.assert_sql(&format!(
        "UPDATE game_spell SET aura_interrupt = 16384 WHERE spell_id = {PREVENT_FLEEING_SELF}"
    ));
    let aura = format!(
        "SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = {PREVENT_FLEEING_SELF}",
        stage.character
    );
    let object = stage.spawn_chest(COIN_CHEST, &[("flags", &16)]);
    stage.use_object(object);
    assert_eq!(stage.shard.query_rows(&aura).len(), 1);
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET flags = 0, type_id = 10 WHERE entry = {COIN_CHEST}"
    ));
    stage.use_object(object);
    assert!(stage.shard.query_rows(&aura).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_goober_casts_only_after_its_quest_gate_passes() {
    let mut stage = stage("item-loot-goober-spell");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    stage.define_flag_aura(PREVENT_FLEEING_SELF);
    let object = stage.spawn_chest(COIN_CHEST, &[]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET type_id = 10 WHERE entry = {COIN_CHEST}"
    ));
    // GameObject::Use only gates a goober when its quest template exists.
    stage.shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &7046),
            ("quest_level", &1),
            ("title", &"Goober quest"),
        ],
    );
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[
            ("entry", &COIN_CHEST),
            ("quest_id", &7046),
            ("page_id", &1234),
            ("goober_spell", &PREVENT_FLEEING_SELF),
        ],
    );
    let aura = format!(
        "SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = {PREVENT_FLEEING_SELF}",
        stage.character
    );
    let page = (0x1df, wire_guid(object).to_le_bytes().to_vec());
    assert!(stage.use_object(object).contains(&page));
    assert_eq!(stage.chest_row(object).0, "0");
    assert!(stage.shard.query_rows(&aura).is_empty());
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_script_start SET quest_id = 0 WHERE entry = {COIN_CHEST}"
    ));
    stage.use_object(object);
    assert_eq!(stage.chest_row(object).0, "1");
    assert_eq!(stage.shard.query_rows(&aura).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn using_a_text_object_opens_its_page() {
    let mut stage = stage("gameobject-text-page");
    let object = stage.spawn_chest(COIN_CHEST, &[("data_0", &731)]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET type_id = 9 WHERE entry = {COIN_CHEST}"
    ));

    let page = (0x1df, wire_guid(object).to_le_bytes().to_vec());
    assert!(stage.use_object(object).contains(&page));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_auction_object_accepts_follow_up_requests_with_its_client_guid() {
    let mut stage = stage("gameobject-auction-house");
    let object = stage.spawn_chest(COIN_CHEST, &[("data_0", &2)]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET type_id = 20 WHERE entry = {COIN_CHEST}"
    ));
    stage
        .shard
        .assert_sql("DELETE FROM game_auction_house WHERE id = 2");
    stage.shard.insert_row(
        "game_auction_house",
        &[
            ("id", &2),
            ("deposit_rate", &15),
            ("consignment_rate", &5),
            ("name", &"Fixture auction house"),
        ],
    );

    let auctioneer = wire_guid(object).to_le_bytes();
    let mut hello = auctioneer.to_vec();
    hello.extend(2u32.to_le_bytes());
    assert!(stage.use_object(object).contains(&(0x255, hello)));

    let mut owner_items = auctioneer.to_vec();
    owner_items.extend(0u32.to_le_bytes());
    assert!(request(&mut stage.connection, 0x259, owner_items.clone())
        .iter()
        .any(|(opcode, _)| *opcode == 0x25d));

    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET flags = 16 WHERE entry = {COIN_CHEST}"
    ));
    assert!(!request(&mut stage.connection, 0x259, owner_items)
        .iter()
        .any(|(opcode, _)| *opcode == 0x25d));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spellcaster_spends_charges_only_for_allowed_uses() {
    let mut stage = stage("item-loot-spellcaster");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    stage.define_flag_aura(PREVENT_FLEEING_SELF);
    let object = stage.spawn_chest(
        COIN_CHEST,
        &[
            ("data_0", &PREVENT_FLEEING_SELF),
            ("data_1", &2),
            ("respawn_secs", &CHEST_RESPAWN_SECS),
        ],
    );
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET type_id = 22 WHERE entry = {COIN_CHEST}"
    ));
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[("entry", &COIN_CHEST), ("party_only", &true)],
    );
    let aura = format!(
        "SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = {PREVENT_FLEEING_SELF}",
        stage.character
    );
    stage.use_object(object);
    assert!(stage.shard.query_rows(&aura).is_empty());
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_script_start SET party_only = false WHERE entry = {COIN_CHEST}"
    ));
    stage.use_object(object);
    assert_eq!(stage.shard.query_rows(&aura).len(), 1);
    assert_eq!(stage.chest_row(object).1, 0);
    stage.use_object(object);
    assert_ne!(stage.chest_row(object).1, 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_sandworm_base_animates_once_and_is_removed_after_its_second_use() {
    let mut stage = stage("item-loot-sandworm");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let base = stage.spawn_chest(180795, &[]);
    stage
        .shard
        .assert_sql("UPDATE game_gameobject_template SET type_id = 10 WHERE entry = 180795");
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[("entry", &180795), ("script_name", &"go_sandworm_base")],
    );
    let packets = stage.use_object(base);
    assert!(
        packets
            .iter()
            .any(|(opcode, body)| *opcode == 0x0b3
                && body.starts_with(&wire_guid(base).to_le_bytes()))
    );
    stage.force_due(base);
    assert_eq!(stage.chest_row(base).0, "0");
    stage.use_object(base);
    assert!(stage
        .shard
        .query_rows(&format!(
            "SELECT guid FROM game_gameobject WHERE guid = {base}"
        ))
        .is_empty());
    assert!(stage
        .shard
        .query_rows(&format!(
            "SELECT guid FROM game_gameobject_uses WHERE guid = {base}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_scarlet_cannon_activates_its_own_temporary_ball_on_unlock() {
    let mut stage = stage("item-loot-scarlet-cannon");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let _ = stage.lockbox(90);
    stage.define_flag_aura(PREVENT_FLEEING_SELF);
    let cannon = stage.spawn_chest(176216, &[("lock_id", &LOCKBOX_LOCK)]);
    stage
        .shard
        .assert_sql("UPDATE game_gameobject_template SET type_id = 10 WHERE entry = 176216");
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[("entry", &176216), ("script_name", &"go_scarlet_cannon")],
    );
    stage.shard.insert_row(
        "game_gameobject_template",
        &[("entry", &176211), ("type_id", &6), ("name", &"Cannonball")],
    );
    stage.shard.insert_row(
        "game_gameobject_trap",
        &[("entry", &176211), ("spell_id", &PREVENT_FLEEING_SELF)],
    );
    stage.pick_target(SpellCastTargets_SpellCastTargetFlags::new_gameobject(
        SpellCastTargets_SpellCastTargetFlags_Gameobject::Gameobject {
            gameobject: Guid::new(cannon),
        },
    ));
    let balls = "SELECT guid, respawn_at_micros FROM game_gameobject WHERE template_entry = 176211";
    stage.shard.assert_call("debug_advance_roll_batch", &["3"]);
    assert!(stage.shard.query_rows(balls).is_empty());
    stage.shard.assert_call("debug_advance_roll_batch", &["1"]);
    let unlocked_at = VIRTUAL_START_MICROS.parse::<u64>().unwrap() + 200_000;
    let rows = stage.shard.query_rows(balls);
    assert_eq!(rows.len(), 1);
    // GameObject::SetRespawnTime adds one second to time(nullptr), dropping the unlock fraction.
    assert_eq!(
        rows[0]["respawn_at_micros"].parse::<u64>().unwrap(),
        (unlocked_at / 1_000_000 + 1) * 1_000_000
    );
    assert_eq!(stage.shard.query_rows(&format!(
        "SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = {PREVENT_FLEEING_SELF}", stage.character
    )).len(), 1);
    stage
        .shard
        .assert_call("debug_advance_roll_batch", &["1000"]);
    assert!(stage.shard.query_rows(balls).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_linked_trap_deactivates_only_after_its_last_charge() {
    let mut stage = stage("item-loot-trap-charges");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let source = stage.spawn_chest(RESPAWNING_CHEST, &[]);
    let trap = stage.spawn_chest(COIN_CHEST, &[("data_0", &2), ("respawn_secs", &300)]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET type_id = 6 WHERE entry = {COIN_CHEST}"
    ));
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET type_id = 1 WHERE entry = {RESPAWNING_CHEST}"
    ));
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[("entry", &RESPAWNING_CHEST), ("linked_trap", &COIN_CHEST)],
    );
    stage.use_object(source);
    assert!(!stage.despawned(trap));
    stage.use_object(source);
    // The last use queues deactivation for the next object update.
    stage.shard.assert_call("debug_advance_roll_batch", &["20"]);
    assert!(stage.despawned(trap));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn herods_lever_toggles_the_armory_door_without_toggling_itself() {
    let mut stage = stage("item-loot-herod");
    let door = stage.spawn_chest(101854, &[]);
    let lever = stage.spawn_chest(COIN_CHEST, &[]);
    stage
        .shard
        .assert_sql("UPDATE game_gameobject_template SET type_id = 0 WHERE entry = 101854");
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET type_id = 1 WHERE entry = {COIN_CHEST}"
    ));
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[("entry", &COIN_CHEST), ("script_name", &"go_herod_lever")],
    );
    for expected in ["1", "0"] {
        stage.use_object(lever);
        assert_eq!(stage.chest_row(door).0, expected);
        assert_eq!(stage.chest_row(lever).0, "0");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn lards_basket_rearms_only_after_its_timer_expires() {
    let mut stage = stage("item-loot-picnic");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let basket = stage.spawn_chest(179910, &[]);
    stage
        .shard
        .assert_sql("UPDATE game_gameobject_template SET type_id = 10 WHERE entry = 179910");
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[
            ("entry", &179910),
            ("script_name", &"go_lards_picnic_basket"),
        ],
    );
    stage.shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &14748),
            ("name", &"Vilebranch Kidnapper"),
            ("display_id", &1),
            ("level", &1),
            ("health", &100),
            ("faction_template", &35),
            ("creature_type", &7),
            ("scale", &1),
            ("base_attack_time_ms", &2000),
            ("max_level", &1),
            ("max_level_health", &100),
        ],
    );
    let kidnappers = "SELECT guid FROM game_world_entity WHERE entry = 14748";
    stage.use_object(basket);
    assert_eq!(stage.shard.query_rows(kidnappers).len(), 3);
    stage.use_object(basket);
    assert_eq!(stage.shard.query_rows(kidnappers).len(), 3);
    assert_eq!(
        stage.chest_row(basket),
        (
            "1".to_string(),
            VIRTUAL_START_MICROS.parse::<u64>().unwrap() + 300_000_000
        )
    );
    stage.force_due(basket);
    assert_eq!(stage.chest_row(basket), ("0".to_string(), 0));
    let remaining = stage.shard.query_rows(kidnappers).len();
    stage.use_object(basket);
    assert_eq!(stage.shard.query_rows(kidnappers).len(), remaining + 3);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_silithyst_carrier_leaves_the_next_mound_untouched() {
    let mut stage = stage("item-loot-silithyst");
    stage.define_flag_aura(29519);
    let mound = stage.spawn_chest(181597, &[]);
    stage
        .shard
        .assert_sql("UPDATE game_gameobject_template SET type_id = 10 WHERE entry = 181597");
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[("entry", &181597), ("script_name", &"go_silithyste")],
    );
    let object = format!("SELECT guid FROM game_gameobject WHERE guid = {mound}");
    let aura = format!(
        "SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = 29519",
        stage.character
    );
    stage.use_object(mound);
    assert!(stage.shard.query_rows(&object).is_empty());
    let applied = stage.shard.query_rows(&aura);
    assert_eq!(applied.len(), 1);
    stage.shard.assert_call(
        "debug_spawn_gameobject_at_feet",
        &[&stage.character.to_string(), "181597", "0"],
    );
    stage.use_object(mound);
    assert_eq!(stage.shard.query_rows(&object).len(), 1);
    assert_eq!(stage.shard.query_rows(&aura), applied);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn northpass_replaces_the_shrine_on_victory_and_cleans_up_on_restart() {
    let (shard, guid, _) = fixture("northpass-tower");
    shard.assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    for (entry, kind) in [
        (181899, 29),
        (182106, 5),
        (181682, 3),
        (180100, 5),
        (181852, 5),
    ] {
        shard.insert_row(
            "game_gameobject_template",
            &[
                ("entry", &entry),
                ("type_id", &kind),
                ("name", &"Northpass"),
            ],
        );
    }
    let mut data = vec![0_i32; 24];
    data[0] = 47;
    data[12] = 50;
    data[17] = 2;
    let query = (181899u32, String::new(), data, 0u32);
    shard.assert_load_rows(
        "gameobjects",
        "game_gameobject_query",
        "insert",
        &spacetimedb::sats::bsatn::to_vec(&vec![query]).unwrap(),
    );
    shard.assert_sql(&format!("UPDATE game_character SET map_id = 0, zone_id = 139, x = 3181.08, y = -4379.36, z = 174.123 WHERE guid = {guid}"));
    shard.insert_row(
        "game_creature_ai_broadcast_text",
        &[("id", &13630), ("male_text", &"Northpass")],
    );
    let mut connection = enter(&shard, guid);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = 512 WHERE guid = {guid}"
    ));
    let objects = |entry: u32| {
        shard.query_rows(&format!(
            "SELECT guid FROM game_gameobject WHERE template_entry = {entry}"
        ))
    };
    let tick = || shard.assert_call("debug_advance_roll_batch", &["20"]);
    assert_eq!(objects(182106).len(), 2);
    tick();
    let defense = (0x033b, b"\x8b\0\0\0\x0a\0\0\0Northpass\0".to_vec());
    assert!(delivered_until(&mut connection, &defense).contains(&defense));
    let first = objects(181682);
    assert_eq!(first.len(), 1);
    assert!(objects(181852).is_empty());
    assert_eq!(
        shard.query_rows("SELECT alliance FROM game_plaguelands_runtime")[0]["alliance"],
        "0"
    );
    tick();
    assert_eq!(
        shard.query_rows("SELECT alliance FROM game_plaguelands_runtime")[0]["alliance"],
        "1"
    );
    assert_eq!(objects(181682).len(), 1);
    assert_ne!(objects(181682), first);
    assert_eq!(objects(181852).len(), 1);
    assert_eq!(
        shard
            .query_rows("SELECT guid FROM game_plaguelands_banner WHERE art = 2")
            .len(),
        3
    );
    shard.start_shard_again();
    // The new map has a neutral tower and its banners before anyone enters the zone.
    assert_eq!(objects(181899).len(), 1);
    assert_eq!(objects(182106).len(), 2);
    for entry in [181682, 180100, 181852] {
        assert!(objects(entry).is_empty());
    }
    assert!(shard
        .query_rows("SELECT entry FROM game_plaguelands_tower")
        .is_empty());
    shard.start_shard_again();
    assert_eq!((objects(181899).len(), objects(182106).len()), (1, 2));
    // A start without the template of the flags leaves the tower without them, the next one adds them.
    let template = |from: u32, to: u32| {
        shard.assert_sql(&format!(
            "UPDATE game_gameobject_template SET entry = {to} WHERE entry = {from}"
        ));
        shard.start_shard_again();
        (objects(181899).len(), objects(182106).len())
    };
    assert_eq!(template(182106, 999_106), (1, 0));
    assert_eq!(template(999_106, 182106), (1, 2));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_shard_start_resets_silithyst_control_and_scores_but_keeps_the_target() {
    let stage = stage("silithyst-shard-start");
    let shard = &stage.shard;
    for (id, value) in [(2313, 17), (2314, 31), (2317, 80)] {
        shard.insert_row(
            "game_saved_variable",
            &[("variable_id", &id), ("value", &value)],
        );
    }
    shard.insert_row("game_silithyst_control", &[("map_id", &1), ("team", &469)]);
    let scores = || {
        [2313, 2314, 2317].map(|id| {
            shard.query_rows(&format!(
                "SELECT value FROM game_saved_variable WHERE variable_id = {id}"
            ))[0]["value"]
                .parse::<u32>()
                .unwrap()
        })
    };
    let controlled = || {
        !shard
            .query_rows("SELECT team FROM game_silithyst_control WHERE map_id = 1")
            .is_empty()
    };
    assert_eq!(scores(), [17, 31, 80]);
    assert!(controlled());
    shard.start_shard_again();
    assert_eq!(scores(), [0, 0, 80]);
    assert!(!controlled());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_the_home_collector_consumes_silithyst_and_awards_victory_once() {
    let mut stage = stage("silithyst-collector");
    let shard = &stage.shard;
    let guid = stage.character;
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = 1, zone_id = 1377 WHERE guid = {guid}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_native_player SET zone_id = 1377 WHERE character_guid = {guid}"
    ));
    // Stand-ins make every triggered reward observable independently of spell data.
    for id in [29519, 29894, 29534, 31420, 31247, 30754] {
        stage.define_flag_aura(id);
    }
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(29519, 1)),
            ("spell_id", &29519),
            ("effect_index", &1u8),
            ("kind", &A_FLAG),
            ("target", &T_SELF),
            ("p_0_kind", &P_FLAG),
            ("p_1", &139),
        ],
    );
    for (id, value) in [(2313, 199), (2314, 64)] {
        shard.insert_row(
            "game_saved_variable",
            &[("variable_id", &id), ("value", &value)],
        );
    }
    let has = |spell: u32| {
        !shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = {spell}"
            ))
            .is_empty()
    };
    let enter =
        |trigger: &str| shard.assert_call("debug_enter_areatrigger", &[&guid.to_string(), trigger]);
    shard.assert_call("debug_force_cast", &[&guid.to_string(), "29519"]);
    enter("4168");
    assert!(has(29519) && has(29894));
    assert!(!has(29534) && !has(30754));
    enter("4162");
    assert!(!has(29519) && !has(29894));
    for id in [29534, 31420, 31247, 30754] {
        assert!(has(id), "missing reward {id}");
    }
    enter("4162");
    let victory = b"The Alliance has collected 200 silithyst!";
    let victories = |packets: &[(u16, Vec<u8>)]| {
        packets
            .iter()
            .filter(|(opcode, body)| {
                *opcode == 0x96 && body.windows(victory.len()).any(|text| text == victory)
            })
            .count()
    };
    let packets = delivered_while(&mut stage.connection, Vec::new(), |p| victories(p) == 0);
    assert_eq!(victories(&packets), 1);
    for id in [2313, 2314] {
        assert_eq!(
            shard.query_rows(&format!(
                "SELECT value FROM game_saved_variable WHERE variable_id = {id}"
            ))[0]["value"],
            "0"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn opening_lock_43_with_spell_22810_succeeds_and_sends_type_two_loot() {
    let mut stage = stage("quest-chest-lock-43");
    let chest = stage.spawn_chest(
        RESPAWNING_CHEST,
        &[("data_0", &FIXTURE_JERKY), ("lock_id", &43)],
    );
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let spell = 22810u32;
    teach_opening(&stage.shard, stage.character, spell, 43, 13, 5000);
    let unlocked = format!("SELECT go_guid FROM game_gameobject_unlocked WHERE go_guid = {chest}");
    let first = cast_opening(&mut stage.connection, chest, spell);
    assert!(first.iter().any(|p| p.0 == 305), "{first:?}");
    request(&mut stage.connection, 0x12f, spell.to_le_bytes().to_vec());
    stage
        .shard
        .assert_call("debug_advance_roll_batch", &["100"]);
    assert!(stage.shard.query_rows(&unlocked).is_empty());
    assert_eq!(stage.open_loot(), "0");

    let start = cast_opening(&mut stage.connection, chest, spell);
    stage.shard.assert_call("debug_advance_roll_batch", &["99"]);
    assert!(stage.shard.query_rows(&unlocked).is_empty());
    assert_eq!(stage.open_loot(), "0");
    assert!(!start
        .iter()
        .any(|p| matches!(p.0, 304 | 306 | SMSG_LOOT_RESPONSE)));
    stage.shard.assert_call("debug_advance_roll_batch", &["1"]);
    let replies = stage.until_window(start, chest);
    let order: Vec<_> = replies
        .iter()
        .map(|p| p.0)
        .filter(|op| matches!(*op, 305 | 304 | 306 | SMSG_LOOT_RESPONSE))
        .collect();
    assert_eq!(order, [305, 304, 306, SMSG_LOOT_RESPONSE]);
    let body = |opcode: u16| replies.iter().find(|p| p.0 == opcode).unwrap().1.as_slice();
    assert_eq!(body(304), [0x1a, 0x59, 0, 0, 0]);
    assert_eq!(window(&replies, chest)[8], 2);
    let guid = wire_guid(chest).to_le_bytes();
    let mut target = vec![0, 8, 0];
    for (i, byte) in guid.into_iter().enumerate() {
        if byte != 0 {
            target[2] |= 1 << i;
            target.push(byte);
        }
    }
    let mut timer = 5000u32.to_le_bytes().to_vec();
    timer.extend(&target);
    assert!(body(305).ends_with(&timer), "{replies:?}");
    let mut hit = vec![1];
    hit.extend(guid);
    hit.push(0);
    hit.extend(target);
    assert!(body(306).ends_with(&hit));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn direct_chest_use_leaves_the_loot_for_an_opening_spell() {
    let mut stage = stage("item-loot-chest-use");
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    assert!(!stage
        .use_object(chest)
        .iter()
        .any(|(op, _)| *op == SMSG_LOOT_RESPONSE));
    assert_eq!(stage.loot_rows(chest), 0);
    assert_eq!(window(&stage.open_chest(chest), chest)[8], 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn direct_trap_use_casts_on_the_player_and_consumes_its_charge() {
    let mut stage = stage("item-loot-direct-trap");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    stage.define_flag_aura(PREVENT_FLEEING_SELF);
    let trap = stage.spawn_chest(COIN_CHEST, &[("data_0", &1), ("respawn_secs", &300)]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET type_id = 6 WHERE entry = {COIN_CHEST}"
    ));
    stage.shard.insert_row(
        "game_gameobject_trap",
        &[
            ("entry", &COIN_CHEST),
            ("spell_id", &PREVENT_FLEEING_SELF),
            ("cooldown_secs", &30),
        ],
    );
    stage.use_object(trap);
    stage.shard.assert_call("debug_advance_roll_batch", &["20"]);
    assert!(stage.despawned(trap));
    assert_eq!(stage.shard.query_rows(&format!("SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = {PREVENT_FLEEING_SELF}",stage.character)).len(),1);

    // A wide trap within the ordinary search must spend just one charge.
    // Load the other trap's metadata late, beyond the ordinary search.
    let wide = |entry: u32, yards: i32, offset: &str, late: bool| {
        stage.shard.insert_row(
            "game_gameobject_template",
            &[("entry", &entry), ("type_id", &6), ("name", &"Wide trap")],
        );
        let metadata = || {
            let mut data = vec![0_i32; 24];
            data[2..6].copy_from_slice(&[yards, 0, 3, 30]);
            let query = (entry, String::new(), data, 0_u32);
            stage.shard.assert_load_rows(
                "gameobjects",
                "game_gameobject_query",
                "insert",
                &spacetimedb::sats::bsatn::to_vec(&vec![query]).unwrap(),
            );
        };
        if !late {
            metadata();
        }
        stage.shard.assert_call(
            "debug_spawn_gameobject_at_feet",
            &[&stage.character.to_string(), &entry.to_string(), offset],
        );
        if late {
            metadata();
        }
        lyracore_package_delta::packed_gameobject_spawn_guid(entry)
    };
    let near = wide(900701, 32, "2", false);
    let far = wide(900702, 40, "30", true);
    let scope = &stage.shard.query_rows(&format!(
        "SELECT scope FROM game_wide_trap WHERE go_guid = {far}"
    ))[0]["scope"];
    let reach = || {
        stage.shard.query_rows(&format!(
            "SELECT radius FROM game_wide_trap_reach WHERE scope = {scope}"
        ))
    };
    assert_eq!(reach()[0]["radius"], "40");
    stage.shard.assert_call("debug_advance_roll_batch", &["20"]);
    for guid in [near, far] {
        assert_eq!(
            stage.shard.query_rows(&format!(
                "SELECT * FROM game_gameobject_uses WHERE guid = {guid}"
            ))[0]["count"],
            "1"
        );
    }
    stage
        .shard
        .assert_call("operator_delete_gameobject", &[&far.to_string()]);
    assert_eq!(reach()[0]["radius"], "32");
    stage
        .shard
        .assert_call("operator_delete_gameobject", &[&near.to_string()]);
    assert!(reach().is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn opening_a_chest_springs_its_local_trap_and_still_shows_loot() {
    let mut stage = stage("item-loot-linked-trap");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    stage.define_flag_aura(PREVENT_FLEEING_SELF);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    let trap = stage.spawn_chest(COIN_CHEST, &[("data_0", &1), ("respawn_secs", &300)]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET type_id = 6 WHERE entry = {COIN_CHEST}"
    ));
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[("entry", &RESPAWNING_CHEST), ("linked_trap", &COIN_CHEST)],
    );
    stage.shard.insert_row(
        "game_gameobject_trap",
        &[
            ("entry", &COIN_CHEST),
            ("spell_id", &PREVENT_FLEEING_SELF),
            ("cooldown_secs", &30),
        ],
    );
    let packets = stage.open_chest(chest);
    assert!(packets
        .iter()
        .any(|(opcode, _)| *opcode == SMSG_LOOT_RESPONSE));
    // The last use queues deactivation for the next object update.
    stage.shard.assert_call("debug_advance_roll_batch", &["20"]);
    assert!(stage.despawned(trap));
    assert!(!stage.despawned(chest));
    assert_eq!(stage.shard.query_rows(&format!(
        "SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = {PREVENT_FLEEING_SELF}", stage.character
    )).len(), 1);
    assert_eq!(
        stage
            .shard
            .query_rows(&format!(
                "SELECT go_guid FROM game_gameobject_trap_cooldown WHERE go_guid = {trap}"
            ))
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_warpwood_pod_casts_its_trap_instead_of_rolling_chest_loot() {
    let mut stage = stage("item-loot-warpwood");
    stage.define_flag_aura(PREVENT_FLEEING_SELF);
    let pod = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[
            ("entry", &RESPAWNING_CHEST),
            ("script_name", &"go_warpwood_pod"),
            ("linked_trap", &123),
        ],
    );
    stage.shard.insert_row(
        "game_gameobject_trap",
        &[("entry", &123), ("spell_id", &PREVENT_FLEEING_SELF)],
    );
    let packets = stage.use_object(pod);
    assert!(!packets
        .iter()
        .any(|(opcode, _)| *opcode == SMSG_LOOT_RESPONSE));
    assert_eq!(stage.loot_rows(pod), 0);
    assert!(stage.despawned(pod));
    assert_eq!(stage.shard.query_rows(&format!(
        "SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = {PREVENT_FLEEING_SELF}", stage.character
    )).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_tablet_of_theka_always_shows_its_text_and_credits_an_active_quest_once() {
    let mut stage = stage("item-loot-theka");
    let tablet = stage.spawn_chest(COIN_CHEST, &[]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET type_id = 2 WHERE entry = {COIN_CHEST}"
    ));
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[("entry", &COIN_CHEST), ("script_name", &"go_table_theka")],
    );
    let mut menu = wire_guid(tablet).to_le_bytes().to_vec();
    menu.extend(1653u32.to_le_bytes());
    menu.extend([0; 8]);
    let reply = (0x17d, menu);
    let credits = format!("SELECT id FROM game_character_quest_event_credit WHERE character_guid = {} AND quest_entry = 2936", stage.character);
    assert!(stage.use_object(tablet).contains(&reply));
    assert!(stage.shard.query_rows(&credits).is_empty());
    stage.shard.insert_row(
        "game_quest_template",
        &[("entry", &2936), ("quest_level", &1), ("title", &"Theka")],
    );
    stage.shard.insert_row(
        "game_quest_event_requirement",
        &[("id", &2936), ("quest_entry", &2936)],
    );
    stage
        .shard
        .assert_call("debug_grant_quest", &[&stage.character.to_string(), "2936"]);
    for _ in 0..2 {
        assert!(stage.use_object(tablet).contains(&reply));
        assert_eq!(stage.shard.query_rows(&credits).len(), 1);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_high_level_chest_releases_without_rolling_loot() {
    let mut stage = stage("item-loot-chest-level");
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    let level: u32 = stage.shard.query_rows(&format!(
        "SELECT level FROM game_world_entity WHERE guid = {}",
        stage.character
    ))[0]["level"]
        .parse()
        .unwrap();
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[("entry", &RESPAWNING_CHEST), ("chest_level", &(level + 11))],
    );
    let other = stage.spawn_chest_with_jerky(COIN_CHEST);
    window(&stage.open_chest(other), other);
    let before = stage.chest_row(chest);
    let packets = stage.open_chest(chest);
    assert!(packets.contains(&release_response(other)));
    assert!(packets.contains(&release_response(chest)));
    assert!(!packets
        .iter()
        .any(|(opcode, _)| *opcode == SMSG_LOOT_RESPONSE));
    assert_eq!(stage.open_loot(), "0");
    assert_eq!(stage.chest_row(chest), before);
    assert_eq!(stage.loot_rows(chest), 0);
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_script_start SET chest_level = {} WHERE entry = {RESPAWNING_CHEST}",
        level + 10
    ));
    window(&stage.open_chest(chest), chest);
    assert_eq!(stage.jerky_rows(chest), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_chest_with_a_fixed_money_range_shows_that_money() {
    let mut stage = stage("item-loot-chest-money");
    let chest = stage.spawn_chest(
        COIN_CHEST,
        &[("money_min", &CHEST_COPPER), ("money_max", &CHEST_COPPER)],
    );
    let money_before = stage.money();

    let window = window(&stage.open_chest(chest), chest);
    assert_eq!(window_money(&window), CHEST_COPPER);
    assert_eq!(window[13], 0, "the chest holds no items");

    request(&mut stage.connection, CMSG_LOOT_MONEY, Vec::new());
    assert_eq!(stage.money(), money_before + CHEST_COPPER);
}

// vmangos HandleLootMoneyOpcode: the Group members within 74 yards in 2D share, whatever the
// height, each getting the quotient.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_chests_money_goes_to_the_group_members_in_range_in_two_dimensions() {
    let mut stage = stage("item-loot-chest-group-money");
    let at = stage.shard.query_rows(&format!(
        "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {}",
        stage.character
    ))[0]
        .clone();
    let coordinate = |name: &str| at[name].parse::<f32>().unwrap();
    let above = super::loot_refusals::provision_second(&stage.shard);
    let beyond = super::add_observer(&stage.shard, 0, 0);
    stage
        .shard
        .assert_call("debug_spawn_player_entity", &[&beyond.to_string()]);
    for (guid, dx) in [(above, 70.0f32), (beyond, 80.)] {
        stage.shard.assert_sql(&format!("UPDATE game_world_entity SET money = 0, map_id = {}, x = {}, y = {}, z = {} WHERE guid = {guid}",at["map_id"],coordinate("x")+dx,coordinate("y"),coordinate("z")+100.));
    }
    stage.shard.assert_call(
        "debug_stage_meeting_stone_group",
        &[
            &stage.character.to_string(),
            &format!("[{above},{beyond}]"),
            "false",
        ],
    );
    let chest = stage.spawn_chest(
        COIN_CHEST,
        &[("money_min", &CHEST_COPPER), ("money_max", &CHEST_COPPER)],
    );
    let money_before = stage.money();
    window(&stage.open_chest(chest), chest);

    request(&mut stage.connection, CMSG_LOOT_MONEY, Vec::new());
    let share = CHEST_COPPER / 2;
    assert_eq!(stage.money(), money_before + share);
    let member = |guid: u64| {
        stage.shard.query_rows(&format!(
            "SELECT money FROM game_world_entity WHERE guid = {guid}"
        ))[0]["money"]
            .clone()
    };
    assert_eq!(member(above), share.to_string());
    assert_eq!(member(beyond), "0");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_fully_looted_chest_disappears_at_its_release_and_respawns_its_delay_later() {
    let mut stage = stage("item-loot-chest-restock");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    assert!(stage.shown(chest));
    window(&stage.open_chest(chest), chest);
    assert_eq!(stage.chest_row(chest).1, 0, "no deadline on first open");

    request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
    let released = stage.release(chest);

    let (_, respawn_at) = stage.chest_row(chest);
    assert!(stage.despawned(chest));
    assert_eq!(
        respawn_at,
        stage.virtual_now_micros() + CHEST_RESPAWN_MICROS
    );
    assert!(!stage.shown(chest));
    assert!(released
        .iter()
        .any(|(opcode, body)| *opcode == SMSG_DESTROY_OBJECT
            && body == &wire_guid(chest).to_le_bytes()));
    assert_eq!(stage.loot_rows(chest), 0);

    // Opening the chest installed its lock state before the despawn.
    stage.force_due(chest);

    assert_eq!(stage.chest_row(chest), ("0".to_string(), 0));
    assert!(!stage.despawned(chest));
    assert!(stage.shown(chest));
    assert!(stage
        .shard
        .query_rows(&format!(
            "SELECT go_guid FROM game_gameobject_unlocked WHERE go_guid = {chest}"
        ))
        .is_empty());
    let reopened = window(&stage.open_chest(chest), chest);
    assert_eq!(reopened[13], 1, "the chest rolls one fresh item");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_chest_left_with_loot_closes_at_its_release_and_despawns_five_minutes_later() {
    let mut stage = stage("item-loot-chest-partly-looted");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    window(&stage.open_chest(chest), chest);
    assert_eq!(stage.chest_row(chest).1, 0, "no deadline on first open");

    // Release between whole seconds. The entire deadline second remains valid.
    stage
        .shard
        .assert_call("debug_advance_roll_batch", &["105"]);
    let released_at = stage.virtual_now_micros();
    assert_eq!(
        released_at,
        VIRTUAL_START_MICROS.parse::<u64>().unwrap() + 5_250_000
    );
    stage.release(chest);

    let (state, due) = stage.chest_row(chest);
    assert_eq!(state, "0", "the Loot Release closes the chest");
    assert_eq!(
        due,
        (released_at / 1_000_000 + PARTLY_LOOTED_CHEST_SECS + 1) * 1_000_000
    );
    assert!(stage.shown(chest));
    assert_eq!(stage.loot_rows(chest), 1);

    stage.force_due(chest);

    assert!(stage.despawned(chest));
    assert!(!stage.shown(chest));
    assert_ne!(stage.chest_row(chest).1, 0, "it waits for its respawn");
    assert_eq!(stage.loot_rows(chest), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_chest_does_not_despawn_under_an_open_loot_window() {
    let mut stage = stage("item-loot-chest-open-window");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    window(&stage.open_chest(chest), chest);

    stage.shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(
        stage.chest_row(chest).1,
        0,
        "repair leaves a live window alone"
    );
    stage.force_due(chest);

    assert!(!stage.despawned(chest), "the open window holds the chest");
    assert_eq!(stage.loot_rows(chest), 1);

    stage.release(chest);
    stage.force_due(chest);

    assert!(stage.despawned(chest));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reopened_chest_expires_even_with_its_second_window_open() {
    let mut stage = stage("item-loot-chest-reopen-expiry");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    window(&stage.open_chest(chest), chest);
    stage.release(chest);
    let due = stage.chest_row(chest).1;
    stage
        .shard
        .assert_call("debug_advance_roll_batch", &["100"]);
    window(&stage.open_chest(chest), chest);
    assert_eq!(stage.chest_row(chest).1, due);
    stage.force_due(chest);
    assert!(stage.despawned(chest));
    assert_eq!(stage.open_loot(), "0");
    assert_eq!(stage.loot_rows(chest), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_restocking_chest_stays_visible_and_refuses_use_until_ready() {
    let mut stage = stage("item-loot-chest-restock-in-place");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    stage.chest_settings(45, 0, 0);
    window(&stage.open_chest(chest), chest);
    request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
    stage.release(chest);
    assert!(stage.shown(chest));
    assert_eq!(
        stage.chest_row(chest),
        (
            "0".to_string(),
            VIRTUAL_START_MICROS.parse::<u64>().unwrap() + 45_000_000
        )
    );
    assert!(!stage
        .open_chest(chest)
        .iter()
        .any(|(opcode, _)| *opcode == SMSG_LOOT_RESPONSE));
    assert_eq!(stage.loot_rows(chest), 0);
    stage.force_due(chest);
    assert!(stage.shown(chest));
    assert_eq!(stage.chest_row(chest), ("0".to_string(), 0));
    assert_eq!(window(&stage.open_chest(chest), chest)[13], 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_vein_guarantees_its_minimum_and_never_exceeds_its_maximum() {
    let mut stage = stage("item-loot-chest-vein");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    stage.chest_settings(0, 2, 3);
    for turn in 1..=3 {
        assert_eq!(window(&stage.open_chest(chest), chest)[13], 1);
        request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
        stage.release(chest);
        if stage.despawned(chest) {
            assert!(turn >= 2);
            break;
        }
        assert_eq!(stage.chest_row(chest), ("0".to_string(), 0));
    }
    assert!(stage.despawned(chest));
    stage.force_due(chest);
    window(&stage.open_chest(chest), chest);
    request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
    stage.release(chest);
    assert!(!stage.despawned(chest));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_partly_looted_chest_reopens_with_its_remaining_loot() {
    let mut stage = stage("item-loot-chest-reopen");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest(
        RESPAWNING_CHEST,
        &[
            ("data_0", &FIXTURE_JERKY),
            ("respawn_secs", &CHEST_RESPAWN_SECS),
            ("money_min", &CHEST_COPPER),
            ("money_max", &CHEST_COPPER),
        ],
    );
    let opened = window(&stage.open_chest(chest), chest);
    assert_eq!(window_money(&opened), CHEST_COPPER);
    request(&mut stage.connection, CMSG_LOOT_MONEY, Vec::new());
    let rows = stage.loot_row_ids(chest);
    stage.release(chest);

    let reopened = window(&stage.open_chest(chest), chest);

    assert_eq!(window_money(&reopened), 0, "the taken money stays taken");
    assert_eq!(reopened[13], 1, "the item left in the chest");
    assert_eq!(stage.loot_row_ids(chest), rows, "no fresh roll");
    assert_eq!(stage.chest_row(chest).0, "1");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn another_character_reopens_a_partly_looted_chest_without_a_fresh_roll() {
    let mut stage = stage("item-loot-chest-reopen-other");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    window(&stage.open_chest(chest), chest);
    let rows = stage.loot_row_ids(chest);
    stage.release(chest);
    let other = stage.second_character();

    stage.shard.assert_call(
        "debug_use_gameobject_entry",
        &[&other.to_string(), &RESPAWNING_CHEST.to_string()],
    );

    assert_eq!(stage.loot_row_ids(chest), rows, "no fresh roll");
    assert_eq!(stage.chest_row(chest).0, "1");
    assert!(!stage.despawned(chest));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_chest_spawn_respawns_on_its_own_range_not_its_templates() {
    let mut stage = stage("item-loot-chest-spawn-range");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject SET respawn_min_secs = 120, respawn_max_secs = 120 WHERE guid = {chest}"
    ));
    window(&stage.open_chest(chest), chest);
    assert_eq!(stage.chest_row(chest).1, 0, "no deadline on first open");

    request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
    stage.release(chest);

    assert_eq!(
        stage.chest_row(chest).1,
        stage.virtual_now_micros() + 120_000_000
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_teleport_releases_an_emptied_chest_left_open() {
    let mut stage = stage("item-loot-chest-teleport");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    window(&stage.open_chest(chest), chest);
    assert_eq!(stage.chest_row(chest).1, 0, "no deadline on first open");
    request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
    let at = stage.position();

    stage.shard.assert_call(
        "debug_teleport",
        &[
            &stage.character.to_string(),
            &at["map_id"],
            &at["x"],
            &at["y"],
            &at["z"],
            "0",
        ],
    );

    assert_eq!(stage.open_loot(), "0");
    assert!(stage.despawned(chest));
    assert_eq!(
        stage.chest_row(chest).1,
        stage.virtual_now_micros() + CHEST_RESPAWN_MICROS
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_disconnect_releases_an_emptied_chest_left_open() {
    let mut stage = stage("item-loot-chest-disconnect");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    window(&stage.open_chest(chest), chest);
    request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
    let Stage {
        shard, connection, ..
    } = stage;

    drop(connection);

    assert!(lyracore_test_support::poll_until(
        lyracore_test_support::POLL_TIMEOUT,
        || despawned(&shard, chest)
    ));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_restart_releases_an_open_chest() {
    let mut stage = stage("item-loot-chest-restart");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    window(&stage.open_chest(chest), chest);

    stage.shard.start_shard_again();

    let (state, due) = stage.chest_row(chest);
    assert_eq!(state, "0", "the chest is closed");
    assert_ne!(due, 0, "a chest with loot left does not stay for ever");
    assert_eq!(stage.loot_rows(chest), 1);

    stage.connection = enter(&stage.shard, stage.character);
    stage.connection.drain_packets();
    window(&stage.open_chest(chest), chest);
    request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
    assert_eq!(stage.loot_rows(chest), 0);

    stage.shard.start_shard_again();

    assert!(stage.despawned(chest), "nobody is left to release it");
    assert_eq!(
        stage.chest_row(chest).1,
        stage.virtual_now_micros() + CHEST_RESPAWN_MICROS
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_dies_with_an_emptied_chest_open_releases_it() {
    let mut stage = stage("item-loot-chest-death");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    window(&stage.open_chest(chest), chest);
    request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);

    let packets = stage.die_with_window_on(chest);

    assert!(packets.contains(&release_response(chest)));
    assert_eq!(stage.open_loot(), "0");
    assert!(stage.despawned(chest));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn walking_keeps_an_opened_item_window() {
    let mut stage = stage("item-loot-movement");
    let clam = stage.clam_opened_and_emptied();
    let packets = super::loot_refusals::movement(
        &stage.shard,
        &mut stage.connection,
        stage.character,
        lyracore_shared::movement_flags::FORWARD,
        1,
    );
    assert!(!packets.contains(&release_response(clam)));
    assert_eq!(stage.open_loot(), clam.to_string());
    assert_eq!(stage.held(CLAM), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_dies_with_an_emptied_opened_item_open_releases_it() {
    let mut stage = stage("item-loot-clam-death");
    let clam = stage.clam_opened_and_emptied();

    let packets = stage.die_with_window_on(clam);

    assert!(packets.contains(&release_response(clam)));
    assert_eq!(stage.open_loot(), "0");
    assert_eq!(stage.held(CLAM), 0, "the emptied clam is destroyed");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_stun_on_a_character_with_an_emptied_chest_open_releases_it() {
    let mut stage = stage("item-loot-chest-stun");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    window(&stage.open_chest(chest), chest);
    request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);

    let packets = stage.control_with_window_on(STUN, chest);

    assert!(packets.contains(&release_response(chest)));
    assert_eq!(stage.open_loot(), "0");
    assert!(stage.despawned(chest));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_fear_on_a_character_with_an_emptied_opened_item_open_releases_it() {
    let mut stage = stage("item-loot-clam-fear");
    let clam = stage.clam_opened_and_emptied();

    let packets = stage.control_with_window_on(FEAR, clam);

    assert!(packets.contains(&release_response(clam)));
    assert_eq!(stage.open_loot(), "0");
    assert_eq!(stage.held(CLAM), 0, "the emptied clam is destroyed");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_fear_on_a_character_that_prevents_fleeing_releases_its_loot_only_when_that_ends() {
    let mut stage = stage("item-loot-clam-fear-prevented");
    stage.prevent_fleeing();
    // vmangos Unit::SetFeared returns before ModConfuseSpell releases loot.
    stage.control_leaves_window_open(FEAR);

    stage.shard.assert_call(
        "debug_shed_spell_auras",
        &[
            &stage.character.to_string(),
            &PREVENT_FLEEING_SELF.to_string(),
        ],
    );

    assert_eq!(
        stage.open_loot(),
        "0",
        "Aura::HandlePreventFleeing applies the held fear, and ModConfuseSpell releases loot"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_root_on_a_character_with_a_loot_window_open_leaves_it_open() {
    let mut stage = stage("item-loot-clam-root");
    stage.control_leaves_window_open(ROOT);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pacify_on_a_character_with_a_loot_window_open_leaves_it_open() {
    let mut stage = stage("item-loot-clam-pacify");
    stage.control_leaves_window_open(PACIFY);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_polymorph_on_a_character_with_an_emptied_opened_item_open_releases_it() {
    let mut stage = stage("item-loot-clam-polymorph");
    let clam = stage.clam_opened_and_emptied();

    let packets = stage.control_with_window_on(POLYMORPH, clam);

    assert!(packets.contains(&release_response(clam)));
    assert_eq!(stage.open_loot(), "0");
    assert_eq!(stage.held(CLAM), 0, "the emptied clam is destroyed");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_gouge_on_a_character_with_an_emptied_chest_open_releases_it() {
    let mut stage = stage("item-loot-chest-gouge");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    window(&stage.open_chest(chest), chest);
    request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);

    let packets = stage.control_with_window_on(GOUGE, chest);

    assert!(packets.contains(&release_response(chest)));
    assert_eq!(stage.open_loot(), "0");
    assert!(stage.despawned(chest));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_later_chest_opener_keeps_the_original_offset_and_a_personal_quest_claim() {
    let mut stage = stage("item-loot-chest-quest-slots");
    let chest = stage.spawn_quest_chest();
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET item_flags = 2048 WHERE entry = {FIXTURE_JERKY}"
    ));
    // The blade is ordinary personal loot, the jerky is quest personal loot.
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET item_flags = 2048 WHERE entry = {FIXTURE_BLADE}"
    ));
    let other = stage.second_character();
    stage.grant_jerky_quest(stage.character);
    stage.grant_jerky_quest(other);
    let opened = window(&stage.open_chest(chest), chest);
    assert_eq!(opened[13], 2);
    stage.take_money_and_blade(chest);
    stage.use_as(other, QUEST_CHEST);
    stage.shard.assert_call(
        "debug_take_loot",
        &[&other.to_string(), &chest.to_string(), "0"],
    );
    stage.shard.assert_call(
        "debug_take_loot",
        &[&other.to_string(), &chest.to_string(), "1"],
    );
    // Reopening while the first viewer still has a claim cannot replace
    // either personal copy consumed by the second viewer.
    stage.use_as(other, QUEST_CHEST);
    assert!(stage
        .shard
        .query_rows(&format!(
        "SELECT id FROM game_corpse_loot WHERE corpse_guid = {chest} AND reserved_for = {other}"
    ))
        .is_empty());
    request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![1]);
    assert_eq!(stage.held(FIXTURE_JERKY), 1);
    stage.release(chest);
    assert!(stage.despawned(chest));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_chest_emptied_for_its_releaser_stays_while_an_earlier_opener_needs_its_quest_item() {
    let mut stage = stage("item-loot-chest-quest-opener");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_quest_chest();
    let needer = stage.second_character();
    // An empty first list can be filled later on this same roll.
    stage.use_as(needer, QUEST_CHEST);
    let original = stage.loot_row_ids(chest);
    stage.grant_jerky_quest(needer);
    stage.use_as(needer, QUEST_CHEST);
    assert_eq!(
        stage.loot_row_ids(chest),
        original,
        "assign without rerolling"
    );
    window(&stage.open_chest(chest), chest);

    stage.take_money_and_blade(chest);
    stage.release(chest);

    assert!(!stage.despawned(chest));
    assert_eq!(
        stage.chest_row(chest).0,
        "0",
        "the lid closes on the loot left"
    );
    assert_eq!(stage.jerky_rows(chest), 1, "the needer's quest item stays");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_with_nothing_to_take_does_not_despawn_a_chest_shown_open_with_a_quest_item() {
    let mut stage = stage("item-loot-chest-quest-window");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_quest_chest();
    stage.grant_jerky_quest(stage.character);
    let opened = window(&stage.open_chest(chest), chest);
    assert_eq!(opened[13], 2, "the blade and the quest jerky");
    stage.take_money_and_blade(chest);
    let bystander = stage.second_character();

    stage.use_as(bystander, QUEST_CHEST);

    assert!(!stage.despawned(chest));
    assert_eq!(
        stage.jerky_rows(chest),
        1,
        "the open window keeps its quest item"
    );
    assert_eq!(stage.open_loot(), chest.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_looted_chest_without_a_respawn_time_disappears_for_good() {
    let mut stage = stage("item-loot-chest-no-respawn");
    let chest = stage.spawn_chest(RESPAWNING_CHEST, &[("data_0", &FIXTURE_JERKY)]);

    window(&stage.open_chest(chest), chest);
    request(&mut stage.connection, CMSG_AUTOSTORE_LOOT_ITEM, vec![0]);
    stage.release(chest);

    assert!(stage.despawned(chest));
    assert_eq!(stage.chest_row(chest).1, 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_publish_repair_stamps_a_chest_opened_before_chests_respawned() {
    let stage = stage("item-loot-chest-repair");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject SET state = 1 WHERE guid = {chest}"
    ));

    stage.shard.assert_call("debug_repair_after_publish", &[]);

    let (state, stamped_at) = stage.chest_row(chest);
    assert_eq!(state, "1");
    assert_ne!(stamped_at, 0, "the repair stamps the opened chest");
    stage.shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(
        stage.chest_row(chest).1,
        stamped_at,
        "a second repair keeps it"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_closed_chest_with_stale_loot_rows_rolls_one_fresh_set() {
    let mut stage = stage("item-loot-chest-stale-rows");
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    stage.shard.insert_row(
        "game_corpse_loot",
        &[
            ("corpse_guid", &chest),
            ("slot", &0),
            ("item_entry", &FIXTURE_JERKY),
            ("count", &1),
        ],
    );

    let opened = window(&stage.open_chest(chest), chest);

    assert_eq!(opened[13], 1, "the stale row does not join the fresh roll");
    assert_eq!(stage.loot_rows(chest), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_gameobject_reimport_clears_every_picked_lock() {
    let stage = stage("item-loot-reimport-locks");
    let chest = stage.spawn_chest_with_jerky(RESPAWNING_CHEST);
    stage
        .shard
        .insert_row("game_gameobject_unlocked", &[("go_guid", &chest)]);

    let placement = lyracore_module::GameObject {
        guid: chest,
        template_entry: RESPAWNING_CHEST,
        map_id: 0,
        x: 0.0,
        y: 0.0,
        z: 0.0,
        orientation: 0.0,
        state: 0,
        created_at: spacetimedb::Timestamp::UNIX_EPOCH,
        respawn_at_micros: 0,
        instance_id: 0,
        grid_x: 0,
        grid_y: 0,
        cell: 0,
        rotation_0: 0.0,
        rotation_1: 0.0,
        rotation_2: 0.0,
        rotation_3: 0.0,
        animation_progress: 100,
        respawn_min_secs: 0,
        respawn_max_secs: 0,
        spawn_flags: 0,
        despawned: false,
    };
    stage.shard.assert_load_rows(
        "gameobjects",
        "game_gameobject",
        "clear",
        &spacetimedb::sats::bsatn::to_vec(&vec![placement]).unwrap(),
    );

    assert!(stage
        .shard
        .query_rows("SELECT go_guid FROM game_gameobject_unlocked")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn using_the_unforged_seal_deletes_it_and_cancels_its_timer() {
    let mut stage = stage("item-loot-seals");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    for (entry, script) in [(175321, "go_unforged_seal"), (175322, "go_forged_seal")] {
        stage.shard.insert_row(
            "game_gameobject_script_start",
            &[("entry", &entry), ("script_name", &script)],
        );
        let guid = stage.spawn_chest(entry, &[]);
        stage.shard.assert_sql(&format!(
            "UPDATE game_gameobject_template SET type_id = 8 WHERE entry = {entry}"
        ));
        let timer =
            format!("SELECT due_micros FROM game_gameobject_ai_timer WHERE go_guid = {guid}");
        assert_eq!(stage.shard.query_rows(&timer).len(), 1);
        stage.use_object(guid);
        let remaining = usize::from(entry == 175322);
        assert_eq!(stage.shard.query_rows(&timer).len(), remaining);
        assert_eq!(
            stage
                .shard
                .query_rows(&format!(
                    "SELECT guid FROM game_gameobject WHERE guid = {guid}"
                ))
                .len(),
            remaining
        );
    }
    stage
        .shard
        .assert_call("debug_advance_roll_batch", &["3800"]);
    assert!(stage
        .shard
        .query_rows("SELECT guid FROM game_gameobject WHERE template_entry = 175322")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn firecracker_use_advances_despawn_and_respawn_restores_the_button() {
    let mut stage = stage("item-loot-firecracker");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[
            ("entry", &180763),
            ("script_name", &"go_lunar_festival_firecracker"),
        ],
    );
    let guid = stage.spawn_chest(180763, &[("respawn_secs", &300)]);
    stage
        .shard
        .assert_sql("UPDATE game_gameobject_template SET type_id = 1 WHERE entry = 180763");
    let timer = format!("SELECT due_micros FROM game_gameobject_ai_timer WHERE go_guid = {guid}");
    let start = VIRTUAL_START_MICROS.parse::<u64>().unwrap();
    let deadline = |shard: &Standalone| {
        shard.query_rows(&timer)[0]["due_micros"]
            .parse::<u64>()
            .unwrap()
            - start
    };
    assert!((30_000_000..=60_000_000).contains(&deadline(&stage.shard)));
    stage.use_object(guid);
    let due = deadline(&stage.shard);
    assert!(due <= 2_000_000);
    stage.use_object(guid);
    assert!(deadline(&stage.shard) <= due);
    stage
        .shard
        .assert_call("debug_advance_roll_batch", &["1000"]);
    assert!(stage.despawned(guid));
    assert!(stage.shard.query_rows(&timer).is_empty());
    stage.force_due(guid);
    assert!(!stage.despawned(guid));
    assert_eq!(stage.chest_row(guid), ("0".to_string(), 0));
    assert!(stage.shard.query_rows(&timer).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn rockets_and_coffers_wait_for_respawn_but_a_putrid_mushroom_is_deleted() {
    let stage = stage("item-loot-object-lifetimes");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let spawn = |entry: u32, script: &str| {
        stage.shard.insert_row(
            "game_gameobject_script_start",
            &[("entry", &entry), ("script_name", &script)],
        );
        stage.spawn_chest(entry, &[("respawn_secs", &300)])
    };
    let rocket = spawn(180851, "go_firework_rocket");
    let coffer = spawn(COIN_CHEST, "go_containment_coffer");
    let mushroom = spawn(180517, "go_putrid_shroom");
    let present = || {
        !stage
            .shard
            .query_rows(&format!(
                "SELECT guid FROM game_gameobject WHERE guid = {mushroom}"
            ))
            .is_empty()
    };
    assert!(!stage.despawned(rocket));
    stage
        .shard
        .assert_call("debug_advance_roll_batch", &["200"]);
    assert!(stage.despawned(rocket));
    assert!(!stage.despawned(coffer));
    stage
        .shard
        .assert_call("debug_advance_roll_batch", &["400"]);
    assert!(stage.despawned(coffer));
    assert!(present());
    stage
        .shard
        .assert_call("debug_advance_roll_batch", &["2000"]);
    assert!(!present());
    stage.force_due(rocket);
    stage.force_due(coffer);
    assert!(!stage.despawned(rocket));
    assert!(!stage.despawned(coffer));
}

fn disenchant_fixture(name: &str) -> (Stage, u64, u32) {
    use lyracore_shared::spell::taxonomy::E_DISENCHANT;
    const SPELL: u32 = 5_093_093;
    let mut stage = stage(name);
    stage.shard.insert_row(
        "game_item_template",
        &[
            ("entry", &TRINKET),
            ("class", &4),
            ("quality", &3),
            ("name", &"Fixture trinket"),
            ("max_stack", &1),
        ],
    );
    stage.shard.insert_row(
        "game_item_disenchant",
        &[("entry", &TRINKET), ("disenchant_id", &900_507)],
    );
    let character = stage.character.to_string();
    stage
        .shard
        .assert_call("debug_set_level", &[&character, "20"]);
    stage
        .shard
        .assert_call("debug_set_skill", &[&character, "333", "50"]);
    stage.shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SPELL),
            ("name", &"Disenchant fixture"),
            ("school_mask", &1u8),
            ("spell_level", &1),
        ],
    );
    stage.shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SPELL, 0)),
            ("spell_id", &SPELL),
            ("kind", &E_DISENCHANT),
            ("target", &T_SCRIPTED),
        ],
    );
    stage.shard.insert_row(
        "game_skill_ability",
        &[
            ("id", &SPELL),
            ("spell_id", &SPELL),
            ("skill_line", &333),
            ("green", &25),
            ("gray", &50),
        ],
    );
    stage
        .shard
        .assert_call("debug_learn_spell", &[&character, &SPELL.to_string()]);
    let (item, _) = stage.grant(TRINKET);
    stage.connection.drain_packets();
    (stage, item, SPELL)
}

fn item_target_flags(item: u64) -> SpellCastTargets_SpellCastTargetFlags {
    SpellCastTargets_SpellCastTargetFlags::new_item(
        SpellCastTargets_SpellCastTargetFlags_Item::Item {
            item: Guid::new(item),
        },
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn disenchant_waits_until_cast_completion_to_roll_the_item() {
    let (mut stage, item, spell) = disenchant_fixture("timed-disenchant");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 3000 WHERE spell_id = {spell}"
    ));
    let packets = stage.cast_target(spell, item_target_flags(item));
    assert!(packets.iter().any(|p| p.0 == 0x131), "{packets:?}");
    assert!(!packets
        .iter()
        .any(|p| matches!(p.0, 0x132 | SMSG_LOOT_RESPONSE)));
    stage.shard.assert_call("debug_advance_roll_batch", &["59"]);
    assert!(stage
        .shard
        .query_rows(&format!(
            "SELECT source_guid FROM game_loot_money WHERE source_guid = {item}"
        ))
        .is_empty());
    stage.shard.assert_call("debug_advance_roll_batch", &["3"]);
    assert_eq!(window(&stage.until_window(Vec::new(), item), item)[8], 4);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_owned_permanent_enchant_requires_its_recipe_and_pays_at_completion() {
    use lyracore_shared::spell::taxonomy::{E_ENCHANT_ITEM, P_ENCHANT_ID};
    const ENCHANT: u32 = 5_093_099;
    const REAGENT: u32 = 900_509;
    let (mut stage, item, spell) = disenchant_fixture("owned-enchant-reagents");
    let character = stage.character.to_string();
    let shard = &stage.shard;
    shard.assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    shard.assert_sql(&format!("UPDATE game_spell SET cast_time_ms = 3000, equipped_item_class = 4 WHERE spell_id = {spell}"));
    shard.assert_sql(&format!("UPDATE game_spell_effect SET kind = {E_ENCHANT_ITEM}, target = {T_SELF}, p_0 = {ENCHANT}, p_0_kind = {P_ENCHANT_ID} WHERE spell_id = {spell}"));
    shard.insert_row(
        "game_item_enchantment",
        &[
            ("id", &(u64::from(ENCHANT) << 8)),
            ("enchant_id", &ENCHANT),
            ("kind", &lyracore_shared::item_property::STAMINA),
            ("amount", &3),
        ],
    );
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &REAGENT),
            ("name", &"Recipe crystal"),
            ("max_stack", &10),
        ],
    );
    shard.insert_row(
        "game_spell_reagent",
        &[
            ("id", &(u64::from(spell) << 3)),
            ("spell_id", &spell),
            ("item_entry", &REAGENT),
            ("count", &2),
        ],
    );
    let (crystal, _) = stage.grant(REAGENT);
    let enchant = || {
        shard.query_rows(&format!(
            "SELECT enchant_id FROM game_item_instance WHERE guid = {item}"
        ))[0]["enchant_id"]
            .clone()
    };
    let crystals = || {
        shard.query_rows(&format!(
            "SELECT stack_count FROM game_item_instance WHERE guid = {crystal}"
        ))
    };
    let refused = send_cast(&mut stage.connection, spell, item_target_flags(item));
    assert!(
        refused.iter().any(|p| p.0 == SMSG_CAST_RESULT),
        "{refused:?}"
    );
    assert!(!refused.iter().any(|p| matches!(p.0, 0x131 | 0x132)));
    assert_eq!(enchant(), "0");
    shard.assert_call("debug_grant_item", &[&character, &REAGENT.to_string(), "1"]);
    let start = send_cast(&mut stage.connection, spell, item_target_flags(item));
    assert!(start.iter().any(|p| p.0 == 0x131), "{start:?}");
    shard.assert_call("debug_advance_roll_batch", &["59"]);
    assert_eq!(enchant(), "0");
    assert_eq!(crystals()[0]["stack_count"], "2");
    shard.assert_call("debug_advance_roll_batch", &["3"]);
    assert!(crystals().is_empty());
    assert_eq!(enchant(), ENCHANT.to_string());
    let packets = delivered_while(&mut stage.connection, Vec::new(), |packets| {
        !packets.iter().any(|p| p.0 == 471)
    });
    assert!(packets.iter().any(|p| p.0 == 0x132), "{packets:?}");
    assert!(packets.iter().any(|p| p.0 == 471), "{packets:?}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn disenchant_broadcasts_the_item_target_and_keeps_the_result_private() {
    use lyracore_test_support::NativeAudience;
    let (mut stage, item, spell) = disenchant_fixture("spell-packets-disenchant");
    let mut frame = Vec::new();
    CMSG_CAST_SPELL {
        spell,
        targets: SpellCastTargets {
            target_flags: SpellCastTargets_SpellCastTargetFlags::new_item(
                SpellCastTargets_SpellCastTargetFlags_Item::Item {
                    item: Guid::new(item),
                },
            ),
        },
    }
    .write_unencrypted_client(&mut Cursor::new(&mut frame))
    .unwrap();
    stage
        .connection
        .call(
            "native_world_receive",
            serde_json::json!([CMSG_CAST_SPELL_OPCODE, &frame[6..]]),
        )
        .unwrap();
    let packets = stage.connection.drain_packets();
    let launch: Vec<_> = packets
        .iter()
        .filter(|p| matches!(p.opcode, Some(0x130..=0x132)))
        .collect();
    let [start, result, go] = launch.as_slice() else {
        panic!("unexpected launch {launch:?}")
    };
    assert_eq!(
        [start.opcode, result.opcode, go.opcode],
        [Some(0x131), Some(0x130), Some(0x132)]
    );
    assert_eq!(
        result.audience,
        NativeAudience::Connection(stage.connection.connection_id())
    );
    for packet in [start, go] {
        assert!(
            matches!(packet.audience, NativeAudience::Aoi {entity_guid, exclude_connection: None, ..} if entity_guid == stage.character)
        );
        assert!(packet.body.ends_with(&frame[10..]));
    }
    let end = go.body.len() - frame[10..].len();
    assert_eq!(&go.body[end - 2..end], &[0, 0]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn native_disenchant_opens_loot_without_training_a_grey_recipe() {
    let (mut stage, item, spell) = disenchant_fixture("grey-disenchant");
    let character = stage.character;
    let packets = stage.cast_target(
        spell,
        SpellCastTargets_SpellCastTargetFlags::new_item(
            SpellCastTargets_SpellCastTargetFlags_Item::Item {
                item: Guid::new(item),
            },
        ),
    );
    assert_eq!(window(&stage.until_window(packets, item), item)[8], 4);
    let rows = stage.shard.query_rows(&format!(
        "SELECT * FROM game_player_skill WHERE character_guid = {character} AND skill_line = 333"
    ));
    assert_eq!(rows[0]["current"], "50");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn pick_pocket_collects_once_in_stealth_then_leaves_the_body_loot_intact() {
    use super::strike_collector::cast_request;
    use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
    use lyracore_shared::spell::taxonomy::{A_STEALTH, E_PICKPOCKET, T_TARGET_ENEMY};

    const PICK: u32 = 921;
    const STEALTH: u32 = 5_093_094;
    let mut stage = stage("pick-pocket-native");
    request(&mut stage.connection, 0xfc, vec![]); // The cinematic protects the Rogue from attack.
    let guid = stage.character;
    let shard = &stage.shard;
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = 1025, level = 10 WHERE guid = {guid}"
    ));
    shard.assert_sql(&format!("UPDATE game_creature_template SET pickpocket_loot_id = 1, money_min = 37, money_max = 37 WHERE entry = {TEST_WOLF_ENTRY}"));
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&guid.to_string(), &TEST_WOLF_ENTRY.to_string(), "2.0"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|row| row["guid"].parse::<u64>().unwrap())
        .max()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 10 WHERE guid = {wolf}"
    ));
    for (table, item) in [
        ("game_pickpocket_loot", FIXTURE_JERKY),
        ("game_creature_loot", FIXTURE_BLADE),
    ] {
        shard.assert_sql(&format!(
            "DELETE FROM {table} WHERE creature_entry = {TEST_WOLF_ENTRY}"
        ));
        shard.insert_row(
            table,
            &[
                ("id", &9_164_109),
                ("creature_entry", &TEST_WOLF_ENTRY),
                ("item_entry", &item),
                ("chance_bp", &10_000),
                ("count", &1),
                ("group_id", &0),
                ("quest_only", &false),
            ],
        );
    }
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &PICK),
            ("name", &"Pick Pocket"),
            ("school_mask", &1u8),
            ("attributes", &0x30010u32),
            ("attributes_ex", &0x221020u32),
            ("damage_class", &1u8),
            ("range_yd", &5),
            ("gcd_ms", &0),
            ("cooldown_ms", &0),
            ("spell_level", &4),
        ],
    );
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &STEALTH),
            ("name", &"Stealth"),
            ("duration_ms", &60000),
            ("spell_level", &1),
            ("gcd_ms", &0),
        ],
    );
    for (spell, kind, target) in [
        (PICK, E_PICKPOCKET, T_TARGET_ENEMY),
        (STEALTH, A_STEALTH, T_SELF),
    ] {
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 0)),
                ("spell_id", &spell),
                ("kind", &kind),
                ("target", &target),
            ],
        );
    }
    shard.assert_call("debug_learn_spell", &[&guid.to_string(), &PICK.to_string()]);
    shard.insert_row(
        "game_conformance_held_spell_draw",
        &[
            ("caster_guid", &guid),
            ("target_guid", &wolf),
            ("draw", &5000u32),
        ],
    );
    let cast = |stage: &mut Stage| {
        request(
            &mut stage.connection,
            CMSG_CAST_SPELL_OPCODE,
            cast_request(PICK, wolf),
        )
    };
    let pick = |stage: &mut Stage| {
        let packets = cast(stage);
        window(&stage.until_window(packets, wolf), wolf)
    };
    let stealth = |stage: &Stage| {
        !stage
            .shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = {STEALTH}"
            ))
            .is_empty()
    };
    assert!(cast(&mut stage)
        .iter()
        .all(|(op, _)| *op != SMSG_LOOT_RESPONSE));
    stage.shard.assert_call(
        "debug_force_cast",
        &[&guid.to_string(), &STEALTH.to_string()],
    );
    let before = stage.money();
    let first = pick(&mut stage);
    assert_eq!(first[8], 2);
    assert_eq!(window_money(&first), 40);
    assert_eq!(first[13], 1);
    assert_eq!(
        u32::from_le_bytes(first[15..19].try_into().unwrap()),
        FIXTURE_JERKY
    );
    assert_eq!(stage.money(), before);
    assert!(stealth(&stage));
    stage.release(wolf);
    assert_eq!(pick(&mut stage), first);
    request(&mut stage.connection, CMSG_LOOT_MONEY, vec![]);
    request(
        &mut stage.connection,
        CMSG_AUTOSTORE_LOOT_ITEM,
        vec![first[14]],
    );
    assert_eq!(stage.money(), before + 40);
    assert_eq!(stage.held(FIXTURE_JERKY), 1);
    stage.release(wolf);
    let empty = pick(&mut stage);
    assert_eq!((window_money(&empty), empty[13]), (0, 0));
    assert!(stealth(&stage));
    stage.release(wolf);
    stage.shard.assert_sql(&format!(
        "UPDATE game_conformance_held_spell_draw SET draw = 0 WHERE caster_guid = {guid}"
    ));
    assert!(cast(&mut stage)
        .iter()
        .all(|(op, _)| *op != SMSG_LOOT_RESPONSE));
    assert!(!stealth(&stage));
    assert!(!stage
        .shard
        .query_rows(&format!(
            "SELECT id FROM game_threat WHERE creature_guid = {wolf} AND source_guid = {guid}"
        ))
        .is_empty());
    stage.shard.assert_call(
        "debug_apply_damage",
        &[&wolf.to_string(), "10", &guid.to_string()],
    );
    assert_eq!(
        stage.shard.query_rows(&format!(
            "SELECT character_guid FROM game_creature_quest_tap WHERE creature_guid = {wolf} AND character_guid = {guid}"
        )).len(),
        1,
        "the Rogue's hit must tag the living target"
    );
    stage.shard.assert_call(
        "debug_kill_creature",
        &[&guid.to_string(), &wolf.to_string()],
    );
    assert_eq!(stage.open_loot(), "0");
    assert_eq!(
        stage.shard.query_rows(&format!(
            "SELECT eligible_guid FROM game_corpse_loot_eligible WHERE corpse_guid = {wolf} AND eligible_guid = {guid}"
        )).len(),
        1,
        "the Rogue must retain corpse loot rights after Pick Pocket"
    );
    let packets = request(&mut stage.connection, 0x15d, wolf.to_le_bytes().to_vec());
    let body = window(&stage.until_window(packets, wolf), wolf);
    assert_eq!((body[8], window_money(&body)), (LOOT_CORPSE, 37));
    stage.take_money_and_blade(wolf);
    assert_eq!(stage.money(), before + 77);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn forced_reactions_retain_the_other_faction_when_a_disguise_ends() {
    let mut stage = stage("forced-reaction-list");
    let guid = stage.character.to_string();
    for (id, faction) in [(5094150u32, 56), (5094151, 529)] {
        stage.shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &format!("Disguise {id}")),
                ("duration_ms", &60000),
                ("gcd_ms", &0),
            ],
        );
        stage.shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &A_FLAG),
                ("target", &T_SELF),
                ("p_0", &faction),
                ("p_1", &139),
                ("base_points", &4),
            ],
        );
        stage
            .shard
            .assert_call("debug_force_cast", &[&guid, &id.to_string()]);
    }
    let packet = |values: &[u32]| {
        (
            0x02a5u16,
            values
                .iter()
                .flat_map(|x| x.to_le_bytes())
                .collect::<Vec<_>>(),
        )
    };
    let both = packet(&[2, 56, 4, 529, 4]);
    assert!(delivered_until(&mut stage.connection, &both).contains(&both));
    stage
        .shard
        .assert_call("debug_shed_spell_auras", &[&guid, "5094150"]);
    let remaining = packet(&[1, 529, 4]);
    assert!(delivered_until(&mut stage.connection, &remaining).contains(&remaining));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_in_use_chest_refuses_opening_without_giving_loot() {
    let mut stage = stage("busy-opening");
    let chest = stage.spawn_chest(
        RESPAWNING_CHEST,
        &[("data_0", &FIXTURE_JERKY), ("flags", &1)],
    );
    let packets = stage.open_chest(chest);
    assert!(
        packets.contains(&(
            0x130,
            lyracore_protocol::codec::build_cast_result_failed(OPENING, 21)
        )),
        "{packets:?}"
    );
    assert!(!packets.iter().any(|p| p.0 == SMSG_LOOT_RESPONSE));
    assert_eq!(stage.loot_rows(chest), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn prohibited_disenchant_reports_the_spell_failure_and_keeps_the_item() {
    let (mut stage, item, spell) = disenchant_fixture("disenchant-prohibited");
    stage.shard.assert_sql(&format!(
        "UPDATE game_item_template SET item_flags = 32768 WHERE entry = {TRINKET}"
    ));
    let packets = stage.cast_target(
        spell,
        SpellCastTargets_SpellCastTargetFlags::new_item(
            SpellCastTargets_SpellCastTargetFlags_Item::Item {
                item: Guid::new(item),
            },
        ),
    );
    assert!(
        packets.contains(&(
            0x130,
            lyracore_protocol::codec::build_cast_result_failed(spell, 12)
        )),
        "{packets:?}"
    );
    assert!(!packets
        .iter()
        .any(|p| matches!(p.0, 0x131 | 0x132 | SMSG_LOOT_RESPONSE)));
    assert_eq!(
        stage
            .shard
            .query_rows(&format!(
                "SELECT guid FROM game_item_instance WHERE guid = {item}"
            ))
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_chair_sends_height_before_the_near_teleport_then_exploration() {
    let mut stage = stage("chair-order");
    request(&mut stage.connection, 0xfc, vec![]); // Finish the opening cinematic before discovery.
    let object = stage.spawn_chest(COIN_CHEST, &[("lock_id", &0)]);
    stage.shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET type_id = 7, data0 = 3, data1 = 1, size = 2 WHERE entry = {COIN_CHEST}"
    ));
    let at = &stage.shard.query_rows(&format!(
        "SELECT map_id, x, y FROM game_gameobject WHERE guid = {object}"
    ))[0];
    let cell =
        |field: &str| lyracore_shared::terrain::cell_index(at[field].parse().unwrap()).unwrap();
    let area = 5090902u32;
    stage.shard.insert_row(
        "game_area",
        &[("id", &area), ("area_bit", &912), ("name", &"Bench")],
    );
    let terrain = super::taxi_route::terrain_cell(area, (cell("x"), cell("y")));
    stage.shard.assert_call(
        "debug_put_terrain_cells",
        &[&at["map_id"], &format!("[{terrain}]")],
    );
    let packets = stage.use_object(object);
    let packets = delivered_while(&mut stage.connection, packets, |p| {
        !p.iter().any(|p| p.0 == 504)
    });
    let sequence: Vec<_> = packets
        .iter()
        .filter(|p| matches!(p.0, 669 | 199 | 504))
        .collect();
    assert_eq!(
        sequence.iter().map(|p| p.0).collect::<Vec<_>>(),
        [669, 199, 504]
    );
    assert_eq!(sequence[0].1, [5]);
    assert_eq!(&sequence[2].1[..4], &area.to_le_bytes());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn fissures_launch_at_the_object_and_report_the_damage_to_their_viewers() {
    use lyracore_protocol::codec;
    use lyracore_shared::spell::taxonomy::{
        CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CANNOT_CRIT, CAST_FLAG_IGNORE_RESISTANCES, E_DAMAGE,
        T_AREA_ENEMY,
    };
    use wow_world_messages::vanilla::opcodes::ServerOpcodeMessage;
    let mut stage = stage("item-loot-fissures");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    let player = stage.character;
    stage.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET max_health = 10000, health = 10000 WHERE guid = {player}"
    ));
    let spell = 17731u32;
    stage.shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &"Eruption"),
            ("first_unit_target", &18),
            ("school_mask", &4),
            ("visual_id", &5043),
            ("is_negative", &true),
            ("spell_level", &60),
            (
                "cast_flags",
                &(CAST_FLAG_CANNOT_CRIT | CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES),
            ),
        ],
    );
    stage.shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell, 0)),
            ("spell_id", &spell),
            ("kind", &E_DAMAGE),
            ("target", &T_AREA_ENEMY),
            ("radius_yd", &5.0f32),
            ("base_points", &1313),
            ("die_sides", &1),
        ],
    );
    // Both spells have ACTIVATE_OBJECT as their second effect, aimed at
    // target 52. The actor is alone, so Roar has no enemy unit hit.
    use lyracore_shared::spell::taxonomy::E_SCRIPTED;
    let roar = 18431u32;
    stage.shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &roar),
            ("name", &"Bellowing Roar"),
            ("first_unit_target", &22),
            ("visual_id", &1),
        ],
    );
    for id in [roar, spell] {
        let effect = packed_spell_effect_id(id, 1);
        stage.shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &effect),
                ("spell_id", &id),
                ("effect_index", &1),
                ("kind", &E_SCRIPTED),
                ("target", &T_SELF),
                ("p_1", &86),
                ("p_0", &5),
                ("radius_yd", &10.0f32),
            ],
        );
        stage.shard.insert_row(
            "game_spell_area_mode",
            &[("id", &effect), ("spell_id", &id), ("mode", &52)],
        );
    }
    stage.shard.assert_call(
        "debug_learn_spell",
        &[&player.to_string(), &roar.to_string()],
    );
    let mut health = 10000;
    for entry in [176912u32, 176919] {
        let trap = stage.spawn_chest(entry, &[("lock_id", &0)]);
        stage.shard.assert_sql(&format!(
            "UPDATE game_gameobject_template SET type_id = 6 WHERE entry = {entry}"
        ));
        stage.shard.insert_row(
            "game_gameobject_trap",
            &[
                ("entry", &entry),
                ("spell_id", &spell),
                ("cooldown_secs", &10),
            ],
        );
        for id in [roar, spell] {
            stage.shard.assert_sql(&format!(
                "DELETE FROM game_spell_script_target WHERE spell_id = {id}"
            ));
            stage.shard.insert_row(
                "game_spell_script_target",
                &[
                    ("id", &u64::from(id)),
                    ("spell_id", &id),
                    ("target_type", &0),
                    ("target_entry", &entry),
                    ("inverse_effect_mask", &1),
                ],
            );
        }
        // The first eruption cannot use the trap again without a unit caster.
        // The second can animate it, once even with duplicate script rows.
        let animate = entry == 176919;
        if animate {
            stage.shard.assert_sql(&format!(
                "UPDATE game_spell_effect SET p_0 = 2 WHERE id = {}",
                packed_spell_effect_id(spell, 1)
            ));
            stage.shard.insert_row(
                "game_spell_script_target",
                &[
                    ("id", &u64::from(spell).wrapping_add(1_000_000)),
                    ("spell_id", &spell),
                    ("target_type", &0),
                    ("target_entry", &entry),
                    ("inverse_effect_mask", &1),
                ],
            );
        }
        let at = stage.position();
        let packets = send_cast(&mut stage.connection, roar, Default::default());
        let mut roar_suffix = vec![1];
        roar_suffix.extend(wire_guid(trap).to_le_bytes());
        roar_suffix.extend([0, 32, 0]);
        let mut suffix = vec![2];
        suffix.extend(player.to_le_bytes());
        suffix.extend(wire_guid(trap).to_le_bytes());
        suffix.extend([0, 66, 0]);
        codec::write_packed_guid_u64(&mut suffix, player);
        for axis in ["x", "y", "z"] {
            let bytes = at[axis].parse::<f32>().unwrap().to_le_bytes();
            roar_suffix.extend(bytes);
            suffix.extend(bytes);
        }
        assert!(
            packets
                .iter()
                .any(|p| p.0 == 306 && p.1.ends_with(&roar_suffix)),
            "{packets:?}"
        );
        let go = packets
            .iter()
            .position(|(op, b)| *op == 306 && b.ends_with(&suffix))
            .unwrap_or_else(|| panic!("{packets:?}"));
        let log =
            lyracore_protocol::world::encode(&ServerOpcodeMessage::SMSG_SPELLNONMELEEDAMAGELOG(
                Box::new(codec::build_spell_non_melee_damage_log(
                    player,
                    wire_guid(trap),
                    spell,
                    1313,
                    2,
                    false,
                    0,
                    0,
                    0,
                )),
            ))
            .unwrap();
        assert!(packets[go + 1..].contains(&(592, log.body)), "{packets:?}");
        let mut animation = wire_guid(trap).to_le_bytes().to_vec();
        animation.extend(1_u32.to_le_bytes());
        assert_eq!(
            packets[go + 1..]
                .iter()
                .filter(|(op, body)| *op == 179 && *body == animation)
                .count(),
            usize::from(animate)
        );
        health -= 1313;
        assert_eq!(
            stage.shard.query_rows(&format!(
                "SELECT health FROM game_world_entity WHERE guid = {player}"
            ))[0]["health"],
            health.to_string()
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn repair_bot_schematic_targets_the_engineer_on_start_and_launch() {
    let mut stage = stage("item-loot-repair-bot");
    let player = stage.character.to_string();
    stage.shard.assert_call("debug_set_level", &[&player, "60"]);
    stage
        .shard
        .assert_call("debug_set_skill", &[&player, "202", "300"]);
    stage.define_flag_aura(22864);
    let go = stage.spawn_chest(179552, &[("lock_id", &0)]);
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[
            ("entry", &179552),
            ("script_name", &"go_field_repair_bot_74A"),
        ],
    );
    let packets = stage.use_object(go);
    let mut target = 2u16.to_le_bytes().to_vec();
    lyracore_protocol::codec::write_packed_guid_u64(&mut target, stage.character);
    let cast: Vec<_> = packets
        .iter()
        .filter(|(op, _)| matches!(op, 304..=306))
        .collect();
    assert_eq!(
        cast.iter().map(|p| p.0).collect::<Vec<_>>(),
        [305, 304, 306],
        "{packets:?}"
    );
    assert!(cast[0].1.ends_with(&target) && cast[2].1.ends_with(&target));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_practice_lockbox_opens_an_empty_window_until_release() {
    let mut stage = stage("practice-lockbox-empty");
    let chest = stage.spawn_chest(178245, &[("lock_id", &5)]);
    teach_opening(&stage.shard, stage.character, 1804, 5, 1, 0);
    stage.shard.assert_call(
        "debug_set_skill",
        &[&stage.character.to_string(), "633", "300"],
    );
    let packets = cast_opening(&mut stage.connection, chest, 1804);
    assert_eq!(window(&packets, chest)[8..], [2, 0, 0, 0, 0, 0]);
    assert_eq!(stage.open_loot(), chest.to_string());
    assert!(!stage.despawned(chest));
    assert!(stage
        .release(chest)
        .contains(&(170, wire_guid(chest).to_le_bytes().to_vec())));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn gathering_lists_the_skill_recipient_before_the_opened_object() {
    use lyracore_shared::spell::taxonomy::{E_SKILL, P_SKILL_LINE};
    let mut stage = stage("gathering-launch");
    let player = stage.character;
    for (entry, spell, lock, kind, line) in
        [(3726u32, 2366u32, 30u32, 2, 182), (1733, 10248, 40, 3, 186)]
    {
        let chest = stage.spawn_chest(
            entry,
            &[("lock_id", &lock), ("money_min", &1), ("money_max", &1)],
        );
        teach_opening(&stage.shard, player, spell, lock, kind, 0);
        stage.shard.assert_call(
            "debug_set_skill",
            &[&player.to_string(), &line.to_string(), "300"],
        );
        stage.shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 1)),
                ("spell_id", &spell),
                ("effect_index", &1),
                ("kind", &E_SKILL),
                ("target", &T_SELF),
                ("p_0_kind", &P_SKILL_LINE),
                ("p_0", &line),
            ],
        );
        let packets = cast_opening(&mut stage.connection, chest, spell);
        let mut suffix = vec![2];
        suffix.extend(player.to_le_bytes());
        suffix.extend(wire_guid(chest).to_le_bytes());
        suffix.extend([0, 0, 8]);
        lyracore_protocol::codec::write_packed_guid_u64(&mut suffix, wire_guid(chest));
        assert!(
            packets.iter().any(|p| p.0 == 306 && p.1.ends_with(&suffix)),
            "{packets:?}"
        );
        assert_eq!(window(&packets, chest)[8], 2);
        stage.release(chest);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_geyser_reports_the_child_spells_required_area_before_applying_silithyst() {
    use lyracore_shared::spell::taxonomy::{E_SCRIPTED, T_TARGET_ALLY};
    let mut stage = stage("geyser-location");
    stage.define_flag_aura(29519);
    stage.shard.insert_row(
        "game_spell_area",
        &[("id", &29519u64), ("spell_id", &29519), ("area_id", &1377)],
    );
    stage.shard.insert_row(
        "game_spell",
        &[("spell_id", &29518), ("name", &"Silithus Flag Click")],
    );
    stage.shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(29518, 0)),
            ("spell_id", &29518),
            ("kind", &E_SCRIPTED),
            ("target", &T_TARGET_ALLY),
        ],
    );
    let geyser = stage.spawn_chest(181598, &[("lock_id", &0)]);
    stage
        .shard
        .assert_sql("UPDATE game_gameobject_template SET type_id = 10 WHERE entry = 181598");
    stage.shard.insert_row(
        "game_gameobject_script_start",
        &[("entry", &181598), ("goober_spell", &29518)],
    );
    let packets = stage.use_object(geyser);
    let mut failure = lyracore_protocol::codec::build_cast_result_failed(29519, 93);
    failure.extend(1377u32.to_le_bytes());
    assert!(packets.contains(&(304, failure)), "{packets:?}");
    assert!(stage
        .shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = 29519",
            stage.character
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_missing_grid_explores_zero_and_reports_the_linked_zone() {
    let mut stage = stage("explore-empty-grid");
    request(&mut stage.connection, 0xfc, vec![]);
    let shard = &stage.shard;
    shard.insert_row(
        "game_area",
        &[
            ("id", &2918),
            ("map_id", &449),
            ("area_bit", &989),
            ("name", &"Champions Hall"),
        ],
    );
    shard.insert_row(
        "game_map",
        &[
            ("id", &449),
            ("linked_zone", &2918),
            ("name", &"Champions Hall"),
        ],
    );
    let explore = || {
        shard.assert_call(
            "debug_explore_at",
            &[&stage.character.to_string(), "449", "16000", "14300"],
        )
    };
    explore();
    let rows = || {
        shard.query_rows(&format!("SELECT area_bit FROM game_character_explored WHERE character_guid = {} AND area_id = 2918", stage.character))
    };
    assert_eq!(rows()[0]["area_bit"], "0");
    let packets = delivered_while(&mut stage.connection, Vec::new(), |p| {
        !p.iter().any(|p| p.0 == 504)
    });
    assert!(
        packets.contains(&lyracore_protocol::codec::build_explored_zones_values(
            stage.character,
            0,
            1
        )),
        "{packets:?}"
    );
    assert!(
        packets.contains(&lyracore_protocol::codec::build_exploration_experience_raw(
            2918, 0
        )),
        "{packets:?}"
    );
    let cell = |v| lyracore_shared::terrain::cell_index(v).unwrap();
    let terrain = super::taxi_route::terrain_cell(2918, (cell(16000.0), cell(14300.0)));
    shard.assert_call("debug_put_terrain_cells", &["449", &format!("[{terrain}]")]);
    explore();
    assert!(rows().iter().any(|row| row["area_bit"] == "989"));
}

fn object_deltas(packets: &[(u16, Vec<u8>)], guid: u64) -> Vec<(usize, Vec<(u16, u32)>)> {
    packets
        .iter()
        .enumerate()
        .filter(|(_, p)| p.0 == 169)
        .flat_map(|(i, p)| {
            lyracore_protocol::codec::values_mask::parse_values_updates(&p.1)
                .into_iter()
                .map(move |update| (i, update))
        })
        .filter(|(_, update)| update.guid == wire_guid(guid))
        .map(|(i, update)| (i, update.fields))
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_chest_sends_only_activation_after_loot_and_the_execution_log() {
    let mut stage = stage("loot-object-order");
    let chest = stage.spawn_chest(
        COIN_CHEST,
        &[("money_min", &CHEST_COPPER), ("money_max", &CHEST_COPPER)],
    );
    let packets = stage.open_chest(chest);
    let updates = object_deltas(&packets, chest);
    assert_eq!(updates.len(), 1, "{packets:?}");
    assert_eq!(updates[0].1, [(14, 0), (19, 0), (24, 100)]);
    let loot = packets.iter().position(|p| p.0 == 352).unwrap();
    let log = packets.iter().position(|p| p.0 == 588).unwrap();
    assert!(loot < log && log < updates[0].0, "{packets:?}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn stationary_goobers_and_buttons_send_changed_fields_and_the_persistent_spawn_flag() {
    let mut stage = stage("goober-spawn-flags");
    stage
        .shard
        .assert_call("debug_start_virtual_clock", &[VIRTUAL_START_MICROS]);
    use lyracore_shared::constants::go_activation::{CONSUMABLE, DESPAWN};
    for (entry, kind, base, activation, flags) in [
        (175788u32, 1, 0, 0, 33),
        (17188, 10, 4, 0, 37),
        (6907, 10, 4, 0, 37),
        (181598, 10, 0, CONSUMABLE | DESPAWN, 1),
        (5090905, 10, 4, DESPAWN, 5),
    ] {
        let object = stage.spawn_chest(entry, &[("lock_id", &0)]);
        stage.shard.assert_sql(&format!(
            "UPDATE game_gameobject_template SET type_id = {kind}, flags = {base}, data1 = {activation} WHERE entry = {entry}"
        ));
        let packets = stage.use_object(object);
        let updates = object_deltas(&packets, object);
        assert_eq!(updates.len(), 1, "{packets:?}");
        assert_eq!(updates[0].1, [(9, flags), (14, 0), (19, 0), (24, 100)]);
    }
}
