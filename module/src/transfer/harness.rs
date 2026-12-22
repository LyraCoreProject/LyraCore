use super::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct GearRow {
    pub owner: u64,
    pub slot: u32,
    pub item: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct QuestRow {
    pub owner: u64,
    pub quest: u32,
    pub note: String,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct RelayRow {
    pub owner: u64,
    pub blip: u32,
}

#[derive(Default)]
pub struct FakeDb {
    chars: RefCell<HashMap<u64, crate::character::Character>>,
    gear: RefCell<Vec<GearRow>>,
    quests: RefCell<Vec<QuestRow>>,
    relay: RefCell<Vec<RelayRow>>,
    live: RefCell<HashSet<u64>>,
    #[allow(clippy::type_complexity)]
    in_rows: RefCell<HashMap<u64, (u64, Vec<u8>, i64)>>,
    out_rows: RefCell<HashMap<u64, XOut>>,
    group_members: RefCell<HashMap<u64, u64>>,
    disbanded: RefCell<HashSet<u64>>,
    shard_index: RefCell<HashMap<u64, (u32, u64)>>,
    accounts: RefCell<HashSet<u64>>,
    now: Cell<i64>,
    swallow_inserts: Cell<bool>,
    guid_high_water: Cell<u64>,
    guid_range: Cell<Option<(u64, u64)>>,
    reaper_armed: Cell<bool>,
    auction_holds: RefCell<HashSet<u64>>,
    froze: Cell<u32>,
    active_taxi: RefCell<HashSet<u64>>,
    guild_transactions: RefCell<HashSet<u64>>,
}

#[derive(Clone, Default)]
pub struct XOut {
    pub character_guid: u64,
    pub dest_map_id: u32,
    pub dest_instance_id: u64,
    pub dest_x: f32,
    pub dest_y: f32,
    pub dest_z: f32,
    pub dest_o: f32,
    pub blob: Vec<u8>,
    pub created_micros: i64,
    pub cross_database: bool,
}

fn arm_gear(db: &FakeDb, guid: u64, io: &mut RowIo<'_>) {
    move_rows(
        db,
        io,
        || {
            db.gear
                .borrow()
                .iter()
                .filter(|r| r.owner == guid)
                .cloned()
                .collect::<Vec<_>>()
        },
        |db, r| db.gear.borrow_mut().push(r),
    );
}

fn arm_quests(db: &FakeDb, guid: u64, io: &mut RowIo<'_>) {
    move_rows(
        db,
        io,
        || {
            db.quests
                .borrow()
                .iter()
                .filter(|r| r.owner == guid)
                .cloned()
                .collect::<Vec<_>>()
        },
        |db, r| db.quests.borrow_mut().push(r),
    );
}

fn arm_relay(db: &FakeDb, guid: u64, io: &mut RowIo<'_>) {
    let _ = (db, guid);
    not_transported(io);
}

fn arm_machinery(db: &FakeDb, guid: u64, io: &mut RowIo<'_>) {
    move_rows(
        db,
        io,
        || {
            db.gear
                .borrow()
                .iter()
                .filter(|r| r.owner == guid)
                .cloned()
                .collect::<Vec<_>>()
        },
        |db, r| db.gear.borrow_mut().push(r),
    );
}

pub const ARMS: &[TransportArm<'static, FakeDb>] = &[
    ("harness_gear", arm_gear),
    ("harness_quest", arm_quests),
    ("harness_relay", arm_relay),
    ("game_transfer_out", arm_machinery),
];

const TRANSPORTED: &[&str] = &["harness_gear", "harness_quest", "harness_relay"];

const NOW: i64 = 1_700_000_000_000_000;

impl FakeDb {
    fn new() -> Self {
        let db = Self::default();
        db.now.set(NOW);
        db
    }

    fn populated(guid: u64) -> Self {
        let db = Self::new();
        db.chars
            .borrow_mut()
            .insert(guid, fixture_character(guid, "Ponytail"));
        db.gear.borrow_mut().extend([
            GearRow {
                owner: guid,
                slot: 0,
                item: 2361,
            },
            GearRow {
                owner: guid,
                slot: 4,
                item: 6098,
            },
            GearRow {
                owner: NEIGHBOUR,
                slot: 0,
                item: 25,
            },
        ]);
        db.quests.borrow_mut().extend([
            QuestRow {
                owner: guid,
                quest: 62,
                note: "kobold vermin".into(),
            },
            QuestRow {
                owner: NEIGHBOUR,
                quest: 3,
                note: "not yours".into(),
            },
        ]);
        db.relay.borrow_mut().push(RelayRow {
            owner: guid,
            blip: 9,
        });
        db
    }

    fn gear_of(&self, guid: u64) -> Vec<GearRow> {
        self.gear
            .borrow()
            .iter()
            .filter(|r| r.owner == guid)
            .cloned()
            .collect()
    }
    fn quests_of(&self, guid: u64) -> Vec<QuestRow> {
        self.quests
            .borrow()
            .iter()
            .filter(|r| r.owner == guid)
            .cloned()
            .collect()
    }
    fn has_in_row(&self, transfer_id: u64) -> bool {
        self.in_rows.borrow().contains_key(&transfer_id)
    }
    fn with_char<T>(&self, guid: u64, f: impl FnOnce(&crate::character::Character) -> T) -> T {
        let chars = self.chars.borrow();
        let c = chars.get(&guid).expect("no character row");
        f(c)
    }

    fn cascade(&self, guid: u64) {
        self.chars.borrow_mut().remove(&guid);
        self.gear.borrow_mut().retain(|r| r.owner != guid);
        self.quests.borrow_mut().retain(|r| r.owner != guid);
        self.relay.borrow_mut().retain(|r| r.owner != guid);
        self.shard_index.borrow_mut().remove(&guid);
        if let Some(group_id) = self.group_members.borrow_mut().remove(&guid) {
            self.disbanded.borrow_mut().insert(group_id);
        }
    }

    fn cascade_for_transfer(&self, guid: u64, listing_holds: ListingHolds) {
        self.cascade(guid);
        if listing_holds == ListingHolds::Delete {
            self.auction_holds.borrow_mut().remove(&guid);
        }
    }
    fn escrow(&self, transfer_id: u64, row: XOut) {
        self.out_rows.borrow_mut().insert(transfer_id, row);
    }
    fn receipt(&self, guid: u64) -> Option<(u32, u64)> {
        self.shard_index.borrow().get(&guid).copied()
    }
    fn settled(&self, transfer_id: u64) -> bool {
        !self.in_rows.borrow().contains_key(&transfer_id)
            && !self.out_rows.borrow().contains_key(&transfer_id)
    }
    fn party_of(&self, guid: u64) -> Option<u64> {
        self.group_members.borrow().get(&guid).copied()
    }
    fn is_disbanded(&self, group_id: u64) -> bool {
        self.disbanded.borrow().contains(&group_id)
    }
}

impl ShardLedger for FakeDb {
    fn out_row(&self, transfer_id: u64) -> Option<TransferOut> {
        self.out_rows
            .borrow()
            .get(&transfer_id)
            .map(|o| TransferOut {
                transfer_id,
                character_guid: o.character_guid,
                dest_map_id: o.dest_map_id,
                dest_instance_id: o.dest_instance_id,
                dest_x: o.dest_x,
                dest_y: o.dest_y,
                dest_z: o.dest_z,
                dest_o: o.dest_o,
                blob: o.blob.clone(),
                created_micros: o.created_micros,
                cross_database: o.cross_database,
            })
    }
    fn in_row(&self, transfer_id: u64) -> Option<TransferIn> {
        self.in_rows
            .borrow()
            .get(&transfer_id)
            .map(|(guid, blob, created)| TransferIn {
                transfer_id,
                character_guid: *guid,
                blob: blob.clone(),
                created_micros: *created,
                bot_intent_id: 0,
                bot_controller_generation: 0,
                bot_intent_created_micros: 0,
                bot_intent_source: spacetimedb::Identity::ZERO,
                source_map_id: 0,
                source_instance_id: 0,
                source_locator_revision: 0,
            })
    }
    fn file_out_row(&mut self, row: TransferOut) {
        self.out_rows.borrow_mut().insert(
            row.transfer_id,
            XOut {
                character_guid: row.character_guid,
                dest_map_id: row.dest_map_id,
                dest_instance_id: row.dest_instance_id,
                dest_x: row.dest_x,
                dest_y: row.dest_y,
                dest_z: row.dest_z,
                dest_o: row.dest_o,
                blob: row.blob,
                created_micros: row.created_micros,
                cross_database: row.cross_database,
            },
        );
    }
    fn file_in_row(&mut self, row: TransferIn) {
        self.in_rows.borrow_mut().insert(
            row.transfer_id,
            (row.character_guid, row.blob, row.created_micros),
        );
    }
    fn delete_out_row(&mut self, transfer_id: u64) {
        self.out_rows.borrow_mut().remove(&transfer_id);
    }
    fn delete_in_row(&mut self, transfer_id: u64) {
        self.in_rows.borrow_mut().remove(&transfer_id);
    }
    fn has_character(&self, guid: u64) -> bool {
        self.chars.borrow().contains_key(&guid)
    }
    fn now_micros(&self) -> i64 {
        self.now.get()
    }
}

impl BeginSink for FakeDb {
    fn has_pending_transaction(&self, guid: u64) -> bool {
        self.guild_transactions.borrow().contains(&guid)
    }
    fn has_active_taxi_flight(&self, guid: u64) -> bool {
        self.active_taxi.borrow().contains(&guid)
    }
    fn is_in_transit(&self, guid: u64) -> bool {
        let has_out = self
            .out_rows
            .borrow()
            .values()
            .any(|o| o.character_guid == guid);
        let has_in = self.in_rows.borrow().values().any(|(g, _, _)| *g == guid);
        !login_allowed(has_out, has_in)
    }
    fn freeze_live_entity(&mut self, guid: u64) {
        self.live.borrow_mut().remove(&guid);
        self.froze.set(self.froze.get() + 1);
    }
    fn export_rows(&self, guid: u64) -> Result<Vec<TableRows>, String> {
        export_rows_via(self, guid, ARMS)
    }
    fn with_character<T>(
        &self,
        guid: u64,
        f: impl FnOnce(&crate::character::Character) -> T,
    ) -> Option<T> {
        self.chars.borrow().get(&guid).map(f)
    }
    fn arm_reaper(&mut self) {
        self.reaper_armed.set(true);
    }
}

#[test]
fn unsettled_guild_payment_refuses_transfer_without_freezing_or_exporting() {
    let mut src = beginning(GUID);
    src.guild_transactions.borrow_mut().insert(GUID);
    assert_eq!(
        apply_begin(&mut src, XFER, GUID, DEST, true).unwrap_err(),
        "Character transaction is settling"
    );
    assert!(src.out_rows.borrow().is_empty());
    assert_eq!(src.froze.get(), 0);
    src.guild_transactions.borrow_mut().remove(&GUID);
    apply_begin(&mut src, XFER, GUID, DEST, true).unwrap();
    assert!(src.out_row(XFER).is_some());
}

#[test]
fn active_taxi_refuses_transfer_before_any_source_mutation() {
    let mut src = beginning(GUID);
    src.active_taxi.borrow_mut().insert(GUID);
    let before_live = src.live.borrow().clone();
    let before_chars = src.chars.borrow().keys().copied().collect::<HashSet<_>>();

    let error = apply_begin(&mut src, XFER, GUID, DEST, true).expect_err("taxi owns movement");

    assert_eq!(error, "PLAYER_IN_TAXI_FLIGHT");
    assert_eq!(*src.live.borrow(), before_live);
    assert_eq!(
        src.chars.borrow().keys().copied().collect::<HashSet<_>>(),
        before_chars
    );
    assert_eq!(src.froze.get(), 0);
    assert!(src.out_rows.borrow().is_empty());
    assert!(!src.reaper_armed.get());
}

impl FinishSink for FakeDb {
    fn detach_for_transfer(&mut self, guid: u64) {
        self.group_members.borrow_mut().remove(&guid);
    }
    fn cascade_delete_character(&mut self, guid: u64, listing_holds: ListingHolds) {
        self.cascade_for_transfer(guid, listing_holds);
    }
    fn record_shard(&mut self, guid: u64, map_id: u32, instance_id: u64) {
        self.shard_index
            .borrow_mut()
            .insert(guid, (map_id, instance_id));
    }
}

impl ReapSink for FakeDb {
    fn escrows(&self) -> Vec<(u64, u64, i64, bool)> {
        let mut rows: Vec<(u64, u64, i64, bool)> = self
            .out_rows
            .borrow()
            .iter()
            .map(|(id, o)| (*id, o.character_guid, o.created_micros, o.cross_database))
            .collect();
        rows.sort_unstable();
        rows
    }
}

impl ImportSink for FakeDb {
    fn has_live_entity(&self, guid: u64) -> bool {
        self.live.borrow().contains(&guid)
    }
    fn detach_for_transfer(&mut self, guid: u64) {
        self.group_members.borrow_mut().remove(&guid);
    }
    fn cascade_delete_character(&mut self, guid: u64, listing_holds: ListingHolds) {
        self.cascade_for_transfer(guid, listing_holds);
    }
    fn insert_character(&mut self, c: crate::character::Character) {
        if self.swallow_inserts.get() {
            return;
        }
        assert!(
            self.chars.borrow().get(&c.guid).is_none(),
            "insert on an occupied primary key — SpacetimeDB would PANIC the transaction here"
        );
        self.chars.borrow_mut().insert(c.guid, c);
    }
    fn import_rows(&mut self, guid: u64, payload: &[TableRows]) -> Result<(), String> {
        import_rows_via(&*self, guid, payload, ARMS)
    }
    fn ensure_shadow_account(&mut self, account_id: u64) {
        self.accounts.borrow_mut().insert(account_id);
    }
    fn bump_guid_high_water(&mut self, guid: u64) {
        if guid > self.guid_high_water.get() {
            self.guid_high_water.set(guid);
        }
    }
    fn own_guid_range(&self) -> Option<(u64, u64)> {
        self.guid_range.get()
    }
}

const GUID: u64 = 4242;
const NEIGHBOUR: u64 = 4343;
const XFER: u64 = GUID;
#[allow(clippy::approx_constant)]
const DEST: Destination = Destination {
    map_id: 36,
    instance_id: 7,
    x: -16.0,
    y: 62.0,
    z: 12.5,
    o: 3.14,
};
const LOCAL_RANGE: (u64, u64) = (0, 1_000_000);
const FOREIGN_GUID: u64 = 5_000_000_000;

fn fixture_character(guid: u64, name: &str) -> crate::character::Character {
    crate::character::Character {
        guid,
        account_id: 77,
        owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        name: name.to_string(),
        race: 1,
        class: 4,
        gender: 1,
        skin: 2,
        face: 3,
        hair_style: 4,
        hair_color: 5,
        facial_hair: 6,
        level: 23,
        xp: 12_345,
        next_level_xp: 40_000,
        map_id: 0,
        zone_id: 12,
        x: -9450.0,
        y: 40.0,
        z: 56.0,
        orientation: 0.5,
        first_login: false,
        online: true,
        money: 987_654,
        rested_xp: 4_200,
        last_logout_micros: 111,
        home_map: 0,
        home_zone: 12,
        home_x: -9464.0,
        home_y: 32.0,
        home_z: 56.0,
        played_total_secs: 98_765,
        session_start_micros: 222,
        health: 640,
        power: 310,
        respec_count: 2,
        last_respec_secs: 1_700_000_000,
        rename_required: true,
        home_area: 87,
        rested_fraction: 0.625,
        death_expire_micros: 333,
        pending_instance_id: 0,
        gm_level: 1,
        pending_ghost: false,
        resting: true,
        rested_since_micros: 444,
        pending_godmode: true,
        pending_run_speed_mult_bp: 30_000,
        bank_bag_slots: 3,
        watched_faction_index: -1,
        rest_state: lyracore_shared::packing::REST_STATE_RESTED,
        drunk_value: 12_800,
        hide_equipment_flags: 0x0C00,
        pvp_flagged: true,
        pvp_desired: true,
        form_power: 80,
        form_power_type: 1,
        hidden_energy: 60,
        level_played_start_secs: 90_000,
        saved_at_micros: 555,
    }
}

fn export(db: &FakeDb, guid: u64, transfer_id: u64, dest: Destination) -> ExportBlob {
    let payload = export_rows_via(db, guid, ARMS).expect("the fixture rows serialize");
    db.with_char(guid, |c| {
        build_export_blob(transfer_id, c, dest, payload.clone())
    })
    .expect("the fixture character serializes")
}

fn wire(blob: &ExportBlob) -> Vec<u8> {
    spacetimedb::sats::bsatn::to_vec(blob).expect("blob serializes")
}

fn rows_named<'a>(blob: &'a ExportBlob, table: &str) -> &'a TableRows {
    blob.payload
        .iter()
        .find(|t| t.table == table)
        .unwrap_or_else(|| panic!("payload has no entry for {table}"))
}

#[test]
fn a_populated_character_crosses_a_database_with_every_row_and_value() {
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);

    let names: Vec<&str> = blob.payload.iter().map(|t| t.table.as_str()).collect();
    assert_eq!(
        names, TRANSPORTED,
        "the export payload is exactly the transported registry in order, without game_transfer_out"
    );
    assert!(
        !rows_named(&blob, "harness_gear").rows.is_empty(),
        "a table with rows ships a non-empty payload"
    );
    assert!(
        rows_named(&blob, "harness_relay").rows.is_empty(),
        "a `not_transported` arm must export nothing"
    );

    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).expect("the import commits");

    dst.with_char(GUID, |c| {
        let want = fixture_character(GUID, "Ponytail");
        assert_eq!(c.name, want.name, "the NAME did not travel");
        assert_eq!(c.level, want.level, "the LEVEL did not travel");
        assert_eq!(c.xp, want.xp, "XP did not travel");
        assert_eq!(c.next_level_xp, want.next_level_xp);
        assert_eq!(c.account_id, want.account_id);
        assert_eq!(c.race, want.race);
        assert_eq!(c.class, want.class);
        assert_eq!(c.health, want.health, "HEALTH did not travel");
        assert_eq!(c.power, want.power, "POWER did not travel");
        assert_eq!(c.money, want.money, "MONEY did not travel");
        assert_eq!(c.rested_xp, want.rested_xp, "rested XP did not travel");
        assert_eq!(c.resting, want.resting);
        assert_eq!(c.rested_since_micros, want.rested_since_micros);
        assert_eq!(c.played_total_secs, want.played_total_secs);
        assert_eq!(c.level_played_start_secs, want.level_played_start_secs);
        assert_eq!(c.saved_at_micros, want.saved_at_micros);
        assert_eq!(c.gm_level, want.gm_level, "the GM level did not travel");
        assert_eq!(
            c.pending_godmode, want.pending_godmode,
            "GODMODE did not travel"
        );
        assert_eq!(
            c.pending_run_speed_mult_bp, want.pending_run_speed_mult_bp,
            "the `.speed` multiplier did not travel"
        );
        assert_eq!(c.respec_count, want.respec_count);
        assert_eq!(c.last_respec_secs, want.last_respec_secs);
        assert_eq!(c.rename_required, want.rename_required);
        assert_eq!(
            c.bank_bag_slots, want.bank_bag_slots,
            "the purchased bank bag slots did not travel"
        );
        assert_eq!(c.home_map, want.home_map);
        assert_eq!(c.home_x, want.home_x);
        assert_eq!(c.zone_id, want.zone_id);
        assert_eq!(
            c.map_id, DEST.map_id,
            "the arrival must be on the destination MAP"
        );
        assert_eq!(c.pending_instance_id, DEST.instance_id);
        assert_eq!(
            (c.x, c.y, c.z, c.orientation),
            (DEST.x, DEST.y, DEST.z, DEST.o)
        );
    });

    assert_eq!(
        dst.gear_of(GUID),
        vec![
            GearRow {
                owner: GUID,
                slot: 0,
                item: 2361
            },
            GearRow {
                owner: GUID,
                slot: 4,
                item: 6098
            },
        ],
        "the character's gear arrives with its values, in order"
    );
    assert_eq!(
        dst.quests_of(GUID),
        vec![QuestRow {
            owner: GUID,
            quest: 62,
            note: "kobold vermin".into()
        }],
        "a SECOND table's rows must arrive too — one working arm is not a working transport"
    );
    assert!(
        dst.relay.borrow().is_empty(),
        "an allowlisted `not_transported` table must arrive EMPTY, not be re-materialised"
    );

    assert!(
        dst.gear_of(NEIGHBOUR).is_empty() && dst.quests_of(NEIGHBOUR).is_empty(),
        "only this character's rows are exported"
    );

    assert!(
        dst.has_in_row(XFER),
        "the in-row must be filed once the copy is durable"
    );
    assert_eq!(
        dst.in_row(XFER).unwrap().character_guid,
        GUID,
        "the in-row must name the character it licensed the deletion of"
    );
    assert_eq!(dst.in_row(XFER).unwrap().created_micros, NOW);
    assert!(
        dst.accounts.borrow().contains(&77),
        "no shadow game_account row is imported"
    );
}

#[test]
fn watched_faction_selection_and_clear_cross_with_the_character() {
    for watched_index in [-1, 0, 19, 63] {
        let src = FakeDb::populated(GUID);
        src.chars
            .borrow_mut()
            .get_mut(&GUID)
            .unwrap()
            .watched_faction_index = watched_index;
        let blob = export(&src, GUID, XFER, DEST);
        let mut dst = FakeDb::new();
        apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
        assert_eq!(
            dst.with_char(GUID, |c| c.watched_faction_index),
            watched_index
        );
    }
}

#[test]
fn escrow_from_before_the_watched_column_imports_with_no_selection() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.character_row.truncate(blob.character_row.len() - 51);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
    assert_eq!(dst.with_char(GUID, |c| c.watched_faction_index), -1);
    assert_eq!(dst.with_char(GUID, |c| c.rest_state), 0);
    assert_eq!(dst.with_char(GUID, |c| c.drunk_value), 0);
    assert_eq!(dst.with_char(GUID, |c| c.bank_bag_slots), 3);
    assert_eq!(dst.with_char(GUID, |c| c.money), 987_654);
    assert!(dst.has_in_row(XFER));
}

#[test]
fn escrow_from_before_the_rest_state_column_imports_with_zero_state() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.character_row.truncate(blob.character_row.len() - 47);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
    assert_eq!(dst.with_char(GUID, |c| c.rest_state), 0);
    assert_eq!(dst.with_char(GUID, |c| c.watched_faction_index), -1);
    assert_eq!(dst.with_char(GUID, |c| c.drunk_value), 0);
    assert!(dst.has_in_row(XFER));
}

#[test]
fn escrow_from_before_the_drunk_value_column_imports_sober() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.character_row.truncate(blob.character_row.len() - 46);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
    assert_eq!(dst.with_char(GUID, |c| c.drunk_value), 0);
    assert_eq!(
        dst.with_char(GUID, |c| c.rest_state),
        lyracore_shared::packing::REST_STATE_RESTED
    );
    assert_eq!(dst.with_char(GUID, |c| c.watched_faction_index), -1);
    assert!(dst.has_in_row(XFER));
}

#[test]
fn escrow_from_before_the_hide_equipment_column_imports_with_everything_shown() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.character_row.truncate(blob.character_row.len() - 44);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
    assert_eq!(dst.with_char(GUID, |c| c.hide_equipment_flags), 0);
    assert_eq!(dst.with_char(GUID, |c| c.drunk_value), 12_800);
    assert!(dst.has_in_row(XFER));
}

#[test]
fn the_hidden_helm_and_cloak_cross_with_the_character() {
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
    assert_eq!(dst.with_char(GUID, |c| c.hide_equipment_flags), 0x0C00);
}

#[test]
fn escrow_from_before_the_pvp_columns_imports_unflagged() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.character_row.truncate(blob.character_row.len() - 40);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
    assert_eq!(
        dst.with_char(GUID, |c| (c.pvp_flagged, c.pvp_desired)),
        (false, false)
    );
    assert_eq!(dst.with_char(GUID, |c| c.hide_equipment_flags), 0x0C00);
    assert!(dst.has_in_row(XFER));
}

#[test]
fn the_pvp_flag_and_pvp_desired_cross_with_the_character() {
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
    assert_eq!(
        dst.with_char(GUID, |c| (c.pvp_flagged, c.pvp_desired)),
        (true, true)
    );
}

#[test]
fn the_drunk_value_crosses_with_the_character() {
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
    assert_eq!(dst.with_char(GUID, |c| c.drunk_value), 12_800);
}

#[test]
fn escrow_without_typed_pools_cannot_assign_an_untyped_value_to_a_new_form() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.character_row.truncate(blob.character_row.len() - 13);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
    assert_eq!(
        dst.with_char(GUID, |c| (c.form_power, c.form_power_type, c.hidden_energy)),
        (80, u8::MAX, 0)
    );
}

#[test]
fn escrow_from_before_the_form_power_column_imports_with_no_form_pool() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.character_row.truncate(blob.character_row.len() - 38);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
    assert_eq!(dst.with_char(GUID, |c| c.form_power), 0);
    assert_eq!(
        dst.with_char(GUID, |c| (c.pvp_flagged, c.pvp_desired)),
        (true, true)
    );
    assert!(dst.has_in_row(XFER));
}

#[test]
fn the_own_pool_and_the_form_pool_cross_with_the_character() {
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
    assert_eq!(
        dst.with_char(GUID, |c| (
            c.power,
            c.form_power,
            c.form_power_type,
            c.hidden_energy
        )),
        (310, 80, 1, 60)
    );
}

#[test]
fn escrow_from_before_the_level_played_column_counts_the_level_from_the_first_login() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.character_row.truncate(blob.character_row.len() - 34);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
    assert_eq!(dst.with_char(GUID, |c| c.level_played_start_secs), 0);
    assert_eq!(dst.with_char(GUID, |c| c.form_power), 80);
}

#[test]
fn escrow_without_a_reset_date_preserves_the_multiplier() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.character_row.truncate(blob.character_row.len() - 30);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
    assert_eq!(dst.with_char(GUID, |c| c.last_respec_secs), 0);
    assert_eq!(dst.with_char(GUID, |c| c.respec_count), 2);
    assert_eq!(dst.with_char(GUID, |c| c.level_played_start_secs), 90_000);
}

#[test]
fn bind_subarea_and_fractional_rest_survive_transfer_with_legacy_zone_fallback() {
    let src = FakeDb::populated(GUID);
    for legacy in [false, true] {
        let mut blob = export(&src, GUID, XFER, DEST);
        if legacy {
            blob.character_row.truncate(blob.character_row.len() - 21);
        }
        let mut dst = FakeDb::new();
        apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
        dst.with_char(GUID, |c| {
            assert_eq!(c.home_zone, 12);
            assert_eq!(c.bind_area(), if legacy { 12 } else { 87 });
            assert_eq!(c.rested_fraction, if legacy { 0.0 } else { 0.625 });
            assert!(c.rename_required);
        });
    }
}

#[test]
fn escrow_before_the_rename_flag_keeps_the_reset_date() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.character_row.truncate(blob.character_row.len() - 22);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).unwrap();
    assert!(!dst.with_char(GUID, |c| c.rename_required));
    assert_eq!(dst.with_char(GUID, |c| c.last_respec_secs), 1_700_000_000);
}

#[test]
fn partial_suffix_columns_and_unknown_trailing_columns_refuse_before_import() {
    for partial_bytes in [
        1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 14, 15, 16, 17, 18, 19, 20, 23, 24, 25, 26, 27, 28, 29,
        31, 32, 33, 35, 36, 37, 41, 42, 43, 45, 48, 49, 50,
    ] {
        let src = FakeDb::populated(GUID);
        let mut blob = export(&src, GUID, XFER, DEST);
        blob.character_row
            .truncate(blob.character_row.len() - partial_bytes);
        let mut dst = FakeDb::new();
        assert!(apply_import_blob(&mut dst, XFER, wire(&blob)).is_err());
        assert!(!dst.has_character(GUID));
        assert!(!dst.has_in_row(XFER));
    }
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.character_row.push(0);
    let mut dst = FakeDb::new();
    assert!(apply_import_blob(&mut dst, XFER, wire(&blob)).is_err());
    assert!(!dst.has_character(GUID));
    assert!(!dst.has_in_row(XFER));
}

#[test]
fn export_import_export_produces_an_identical_blob() {
    let src = FakeDb::populated(GUID);
    let here = src.with_char(GUID, |c| Destination {
        map_id: c.map_id,
        instance_id: c.pending_instance_id,
        x: c.x,
        y: c.y,
        z: c.z,
        o: c.orientation,
    });

    let first = export(&src, GUID, XFER, here);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&first)).expect("hop 1 commits");
    let second = export(&dst, GUID, XFER, here);
    assert_eq!(
        first, second,
        "export -> import -> export lost or changed something"
    );
    assert_eq!(wire(&first), wire(&second), "equal blobs serialize equally");

    let mut third_db = FakeDb::new();
    apply_import_blob(&mut third_db, XFER, wire(&second)).expect("hop 2 commits");
    assert_eq!(export(&third_db, GUID, XFER, here), first);

    let moved = export(&dst, GUID, XFER, DEST);
    let mut far = FakeDb::new();
    apply_import_blob(&mut far, XFER, wire(&moved)).expect("hop 3 commits");
    let after = export(&far, GUID, XFER, DEST);
    assert_eq!(
        after.payload, first.payload,
        "the ROWS must survive a relocating hop unchanged"
    );
    assert_eq!(after.money, first.money);
    far.with_char(GUID, |c| {
        let want = fixture_character(GUID, "Ponytail");
        assert_eq!(
            c.health, want.health,
            "HEALTH must survive a relocating hop"
        );
        assert_eq!(
            c.level, want.level,
            "the LEVEL must survive a relocating hop"
        );
        assert_eq!(
            (c.map_id, c.x, c.y, c.z, c.orientation),
            (DEST.map_id, DEST.x, DEST.y, DEST.z, DEST.o),
            "the relocation must land on the destination"
        );
    });
}

#[test]
fn importing_a_character_bumps_the_destinations_guid_high_water() {
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);

    let mut dst = FakeDb::new();
    dst.guid_range.set(Some(LOCAL_RANGE));
    assert_eq!(
        dst.guid_high_water.get(),
        0,
        "a fresh database starts unseeded"
    );
    apply_import_blob(&mut dst, XFER, wire(&blob)).expect("the import commits");
    assert_eq!(
        dst.guid_high_water.get(),
        GUID,
        "a LOCAL-range arrival must still ratchet the destination's mark"
    );
}

#[test]
fn a_lower_imported_guid_does_not_pull_the_high_water_mark_down() {
    let mut dst = FakeDb::new();
    dst.guid_range.set(Some(LOCAL_RANGE));
    dst.bump_guid_high_water(9000);
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);
    apply_import_blob(&mut dst, XFER, wire(&blob)).expect("the import commits");
    assert_eq!(
        dst.guid_high_water.get(),
        9000,
        "a lower arrival must not lower the mark"
    );
}

#[test]
fn importing_a_foreign_range_guid_leaves_the_destinations_allocator_untouched() {
    let src = FakeDb::populated(FOREIGN_GUID);
    let blob = export(&src, FOREIGN_GUID, FOREIGN_GUID, DEST);

    let mut dst = FakeDb::new();
    dst.guid_range.set(Some(LOCAL_RANGE));
    apply_import_blob(&mut dst, FOREIGN_GUID, wire(&blob))
        .expect("a foreign-range arrival still materialises here");
    assert_eq!(
        dst.guid_high_water.get(),
        0,
        "a foreign-range arrival must leave this database's own allocator untouched"
    );
    assert!(
        dst.has_character(FOREIGN_GUID),
        "the character itself must still land"
    );
}

#[test]
fn an_import_that_cannot_place_a_table_files_no_in_row() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.payload.push(TableRows {
        table: "harness_from_the_future".into(),
        rows: vec![1, 2, 3],
    });

    let mut dst = FakeDb::new();
    let err = apply_import_blob(&mut dst, XFER, wire(&blob))
        .expect_err("an unplaceable table must ABORT the import");
    assert!(err.contains("refusing a partial import"), "{err}");
    assert!(
        !dst.has_in_row(XFER),
        "no in-row is filed for an import that could not place a table"
    );
}

#[test]
fn a_payload_missing_a_manifest_table_is_refused_and_files_no_in_row() {
    for absent in TRANSPORTED {
        let src = FakeDb::populated(GUID);
        let mut blob = export(&src, GUID, XFER, DEST);
        blob.payload.retain(|t| t.table != *absent);
        assert_eq!(
            blob.payload.len(),
            TRANSPORTED.len() - 1,
            "the fixture removed one table"
        );

        let mut dst = FakeDb::new();
        let err = apply_import_blob(&mut dst, XFER, wire(&blob))
            .expect_err("a payload missing a manifest table must ABORT the import");
        assert!(
            err.contains(absent) && err.contains("refusing a partial import"),
            "the refusal must NAME the missing table: {err}"
        );
        assert!(
            !dst.has_in_row(XFER),
            "no in-row is filed for a payload missing {absent}"
        );
    }

    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.payload.clear();
    let mut dst = FakeDb::new();
    let err = apply_import_blob(&mut dst, XFER, wire(&blob))
        .expect_err("an EMPTY payload is the extreme case of the same defect");
    for table in TRANSPORTED {
        assert!(err.contains(table), "the refusal must name {table}: {err}");
    }
    assert!(!dst.has_in_row(XFER));
}

#[test]
fn an_undecodable_table_payload_aborts_the_import() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.payload
        .iter_mut()
        .find(|t| t.table == "harness_gear")
        .expect("gear entry")
        .rows = vec![0xff; 8];

    let mut dst = FakeDb::new();
    let err = apply_import_blob(&mut dst, XFER, wire(&blob))
        .expect_err("garbage rows must abort the import");
    assert!(
        err.contains("harness_gear") && err.contains("deserialize"),
        "{err}"
    );
    assert!(
        !dst.has_in_row(XFER),
        "no in-row may be filed for an aborted import"
    );
}

#[test]
fn an_import_keeps_the_listing_hold_already_on_the_destination() {
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);
    let mut dst = FakeDb::new();
    dst.gear.borrow_mut().push(GearRow {
        owner: GUID,
        slot: 9,
        item: 7005,
    });
    dst.auction_holds.borrow_mut().insert(GUID);

    apply_import_blob(&mut dst, XFER, wire(&blob)).expect("the import goes");

    assert!(dst.has_in_row(XFER));
    assert!(dst.auction_holds.borrow().contains(&GUID), "the Hold stays");
    assert!(
        !dst.gear_of(GUID).iter().any(|row| row.item == 7005),
        "the cascade still removed the stale rows"
    );
}

fn finishing_with_a_listing_hold(blob: &ExportBlob) -> FakeDb {
    let db = finishing(GUID, true);
    db.auction_holds.borrow_mut().insert(GUID);
    for out in db.out_rows.borrow_mut().values_mut() {
        out.blob = wire(blob);
    }
    db
}

#[test]
fn finish_deletes_the_listing_hold_the_blob_carried() {
    let blob = export(&FakeDb::populated(GUID), GUID, XFER, DEST);
    let mut db = finishing_with_a_listing_hold(&blob);

    apply_finish(&mut db, XFER);

    assert!(!db.has_character(GUID));
    assert!(
        db.auction_holds.borrow().is_empty(),
        "the Hold travelled, so the source copy goes"
    );
}

#[test]
fn finish_keeps_the_listing_hold_a_previous_build_blob_left_behind() {
    let mut blob = export(&FakeDb::populated(GUID), GUID, XFER, DEST);
    blob.manifest
        .retain(|entry| entry.table != "game_auction_hold");
    blob.payload
        .retain(|entry| entry.table != "game_auction_hold");
    let mut db = finishing_with_a_listing_hold(&blob);

    apply_finish(&mut db, XFER);

    assert!(!db.has_character(GUID));
    assert!(db.auction_holds.borrow().contains(&GUID), "the Hold stays");
    assert!(db.settled(XFER));
}

#[test]
fn a_manifest_from_another_build_is_refused() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.manifest.push(ManifestEntry {
        table: "game_from_the_future".into(),
        hot: false,
    });

    let mut dst = FakeDb::new();
    let err = apply_import_blob(&mut dst, XFER, wire(&blob))
        .expect_err("a drifted manifest must be refused");
    assert!(err.contains("manifest mismatch"), "{err}");
    assert!(!dst.has_in_row(XFER));
    assert!(
        !dst.has_character(GUID),
        "nothing may be materialised from a drifted manifest"
    );
}

#[test]
fn a_blob_filed_under_a_different_transfer_id_is_refused() {
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);
    let mut dst = FakeDb::new();
    let err = apply_import_blob(&mut dst, XFER + 1, wire(&blob))
        .expect_err("the blob names another transfer");
    assert!(err.contains("blob names transfer"), "{err}");
    assert!(!dst.has_in_row(XFER + 1));
}

#[test]
fn a_character_row_that_disagrees_with_the_blob_is_refused() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, XFER, DEST);
    blob.character_guid = NEIGHBOUR;
    let mut dst = FakeDb::new();
    let err = apply_import_blob(&mut dst, XFER, wire(&blob))
        .expect_err("the arriving row must match the blob's guid");
    assert!(err.contains("arriving character row is guid"), "{err}");
    assert!(!dst.has_character(NEIGHBOUR) && !dst.has_in_row(XFER));
}

#[test]
fn transfer_id_zero_is_reserved() {
    let src = FakeDb::populated(GUID);
    let mut blob = export(&src, GUID, 0, DEST);
    blob.transfer_id = 0;
    let mut dst = FakeDb::new();
    assert!(apply_import_blob(&mut dst, 0, wire(&blob)).is_err());
    assert!(!dst.has_character(GUID));
}

#[test]
fn a_replayed_import_is_a_no_op_and_never_duplicates_a_row() {
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).expect("first import");
    let before = (dst.gear_of(GUID), dst.quests_of(GUID));

    apply_import_blob(&mut dst, XFER, wire(&blob)).expect("a replay must answer Ok");
    assert_eq!(
        (dst.gear_of(GUID), dst.quests_of(GUID)),
        before,
        "a replayed import does not duplicate rows"
    );
}

#[test]
fn a_reused_transfer_id_is_refused_at_the_destination() {
    let src = FakeDb::populated(GUID);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&export(&src, GUID, XFER, DEST))).expect("import");

    let other = FakeDb::populated(NEIGHBOUR);
    let stranger = export(&other, NEIGHBOUR, XFER, DEST);
    let err = apply_import_blob(&mut dst, XFER, wire(&stranger))
        .expect_err("the id is already imported for a DIFFERENT character");
    assert!(err.contains("refusing to reuse"), "{err}");
    assert!(!dst.has_character(NEIGHBOUR));
}

#[test]
fn importing_on_top_of_a_live_character_is_refused() {
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);
    let mut dst = FakeDb::new();
    dst.live.borrow_mut().insert(GUID);
    let err = apply_import_blob(&mut dst, XFER, wire(&blob))
        .expect_err("the character is already LIVE here — the dual-liveness dupe");
    assert!(err.contains("already has a LIVE entity"), "{err}");
    assert!(!dst.has_in_row(XFER));
}

#[test]
fn a_stale_copy_from_an_earlier_hop_is_wiped_before_the_arrival_lands() {
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);

    let mut dst = FakeDb::new();
    dst.chars
        .borrow_mut()
        .insert(GUID, fixture_character(GUID, "Ponytail"));
    dst.gear.borrow_mut().push(GearRow {
        owner: GUID,
        slot: 9,
        item: 1,
    });
    dst.group_members.borrow_mut().insert(GUID, 5);
    dst.group_members.borrow_mut().insert(NEIGHBOUR, 5);
    apply_import_blob(&mut dst, XFER, wire(&blob)).expect("the import commits over the stale copy");

    assert_eq!(
        dst.gear_of(GUID),
        vec![
            GearRow {
                owner: GUID,
                slot: 0,
                item: 2361
            },
            GearRow {
                owner: GUID,
                slot: 4,
                item: 6098
            },
        ],
        "the stale loadout survived alongside the arriving one — two loadouts on one character"
    );
    assert!(
        !dst.is_disbanded(5),
        "destination cleanup treated a Realm-owned mirror as a local party departure"
    );
    assert_eq!(dst.party_of(NEIGHBOUR), Some(5));
    assert!(dst.has_in_row(XFER));
}

#[test]
fn orphaned_owned_rows_with_no_character_row_are_wiped_before_a_fresh_import_lands() {
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);

    let mut dst = FakeDb::new();
    dst.gear.borrow_mut().push(GearRow {
        owner: GUID,
        slot: 9,
        item: 1,
    });
    apply_import_blob(&mut dst, XFER, wire(&blob))
        .expect("importing over an orphaned owned row must not panic or refuse");

    assert_eq!(
        dst.gear_of(GUID),
        vec![
            GearRow {
                owner: GUID,
                slot: 0,
                item: 2361
            },
            GearRow {
                owner: GUID,
                slot: 4,
                item: 6098
            },
        ],
        "a leftover row is replaced by the arriving loadout"
    );
}

#[test]
fn a_character_with_nothing_still_crosses() {
    let src = FakeDb::new();
    src.chars
        .borrow_mut()
        .insert(GUID, fixture_character(GUID, "Ponytail"));
    let blob = export(&src, GUID, XFER, DEST);
    assert!(decoded::<GearRow>(&blob.payload, "harness_gear").is_empty());
    assert!(decoded::<QuestRow>(&blob.payload, "harness_quest").is_empty());

    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).expect("an empty character still crosses");
    assert!(dst.has_character(GUID) && dst.has_in_row(XFER));
    assert!(dst.gear_of(GUID).is_empty());
}

#[test]
fn an_arrival_that_never_materialised_files_no_in_row() {
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);

    let mut dst = FakeDb::new();
    dst.swallow_inserts.set(true);
    let err = apply_import_blob(&mut dst, XFER, wire(&blob))
        .expect_err("an import that materialised no character row must REFUSE");
    assert!(err.contains("no durable row at the destination"), "{err}");
    assert!(
        !dst.has_in_row(XFER),
        "no in-row is filed for an import that placed nothing"
    );
}

#[test]
fn a_corrupt_blob_is_refused_rather_than_half_applied() {
    let mut dst = FakeDb::new();
    let err = apply_import_blob(&mut dst, XFER, vec![0xff; 16]).expect_err("garbage");
    assert!(err.contains("corrupt export blob"), "{err}");
    assert!(!dst.has_in_row(XFER) && dst.chars.borrow().is_empty());
}

#[test]
fn the_export_loop_hands_each_mover_the_transferring_guid() {
    let src = FakeDb::populated(GUID);
    let mine = export_rows_via(&src, GUID, ARMS).expect("the fixture rows serialize");
    let theirs = export_rows_via(&src, NEIGHBOUR, ARMS).expect("the fixture rows serialize");
    let nobody = export_rows_via(&src, 0, ARMS).expect("the fixture rows serialize");

    assert_ne!(
        rows_named2(&mine, "harness_gear"),
        rows_named2(&theirs, "harness_gear"),
        "each character exports its own gear"
    );
    assert!(
        decoded::<GearRow>(&nobody, "harness_gear").is_empty(),
        "the export loop must hand each mover the transferring guid; guid 0 owns no rows"
    );
    assert!(
        !mine.iter().any(|t| t.table == "game_transfer_out"),
        "MANIFEST_EXCLUDE stopped filtering the escrow out of its own export blob"
    );
}

fn rows_named2<'a>(payload: &'a [TableRows], table: &str) -> &'a [u8] {
    &payload
        .iter()
        .find(|t| t.table == table)
        .expect("entry")
        .rows
}

fn decoded<R>(payload: &[TableRows], table: &str) -> Vec<R>
where
    R: spacetimedb::SpacetimeType + for<'de> spacetimedb::sats::Deserialize<'de>,
{
    let mut outcome = Ok(());
    let rows = decode_rows::<R>(rows_named2(payload, table), &mut outcome);
    outcome.expect("the harness payload decodes");
    rows
}

#[test]
fn the_import_loop_refuses_a_table_this_build_has_no_arm_for() {
    let db = FakeDb::new();
    let err = import_rows_via(
        &db,
        GUID,
        &[TableRows {
            table: "game_not_here".into(),
            rows: vec![],
        }],
        ARMS,
    )
    .expect_err("an unknown table must abort");
    assert!(err.contains("refusing a partial import"), "{err}");
}

const XDEST: (u32, u64) = (36, 7);

fn finishing(guid: u64, cross_database: bool) -> FakeDb {
    let db = FakeDb::populated(guid);
    db.escrow(
        guid,
        XOut {
            character_guid: guid,
            dest_map_id: XDEST.0,
            dest_instance_id: XDEST.1,
            cross_database,
            ..XOut::default()
        },
    );
    db.shard_index.borrow_mut().insert(guid, (0, 0));
    db
}

#[test]
fn finish_destroys_the_source_copy_for_a_cross_database_transfer() {
    let mut db = finishing(GUID, true);
    apply_finish(&mut db, XFER);
    assert!(
        !db.has_character(GUID),
        "the source copy must be destroyed (delete-last)"
    );
    assert!(
        db.gear_of(GUID).is_empty() && db.quests_of(GUID).is_empty(),
        "the cascade removes the character's owned rows"
    );
    assert!(
        !db.gear_of(NEIGHBOUR).is_empty(),
        "the cascade swept a character it was not given — the guid filter is gone"
    );
    assert!(db.settled(XFER), "both escrow rows are gone after finish");
}

#[test]
fn a_same_database_finish_never_cascades_the_shared_character_row() {
    let mut db = finishing(GUID, false);
    apply_finish(&mut db, XFER);
    assert!(
        db.has_character(GUID),
        "a same-database finish does not cascade the shared character row"
    );
    assert!(
        db.settled(XFER),
        "the escrow still clears on a same-database finish"
    );
}

#[test]
fn finish_detaches_the_party_before_the_cascade_so_the_party_survives_the_hop() {
    let mut db = finishing(GUID, true);
    db.group_members.borrow_mut().insert(GUID, 5);
    db.group_members.borrow_mut().insert(NEIGHBOUR, 5);

    apply_finish(&mut db, XFER);

    assert!(
        !db.is_disbanded(5),
        "the hop detaches the member before the cascade, so the party survives"
    );
    assert_eq!(
        db.party_of(NEIGHBOUR),
        Some(5),
        "members left behind keep the same group_id"
    );
    assert_eq!(
        db.party_of(GUID),
        None,
        "the hopping member's own membership does travel"
    );
}

#[test]
fn the_forwarding_receipt_survives_the_cascade_that_would_sweep_it() {
    let mut db = finishing(GUID, true);
    apply_finish(&mut db, XFER);
    assert_eq!(
        db.receipt(GUID),
        Some(XDEST),
        "the source Shard must retain a forwarding receipt for the destination"
    );
}

#[test]
fn not_transported_exports_nothing_and_absorbs_anything() {
    let mut buf = vec![1, 2, 3];
    let mut exported = Ok(());
    not_transported(&mut RowIo::Export(&mut buf, &mut exported));
    assert!(
        buf.is_empty(),
        "a declining arm must leave an EMPTY payload"
    );

    let mut outcome = Ok(());
    not_transported(&mut RowIo::Import(&[0xff, 0xff], &mut outcome));
    assert!(
        outcome.is_ok(),
        "a declining arm must not fail an import it ignores"
    );
}

fn beginning(guid: u64) -> FakeDb {
    let db = FakeDb::populated(guid);
    db.live.borrow_mut().insert(guid);
    db
}

#[test]
fn begin_freezes_the_live_entity_and_escrows_a_blob_the_destination_can_read() {
    let mut src = beginning(GUID);
    apply_begin(&mut src, XFER, GUID, DEST, true).expect("the escrow commits");

    assert_eq!(src.froze.get(), 1, "begin removes the live entity");
    assert!(
        !src.has_live_entity(GUID),
        "the live entity is gone after the freeze"
    );
    assert!(
        src.has_character(GUID),
        "begin keeps the source's durable copy"
    );
    assert!(src.reaper_armed.get(), "the first escrow arms the reaper");

    let out = ShardLedger::out_row(&src, XFER).expect("the escrow row is filed");
    assert_eq!(out.character_guid, GUID);
    assert_eq!(
        (out.dest_map_id, out.dest_instance_id),
        (DEST.map_id, DEST.instance_id)
    );
    assert!(out.cross_database, "the cross_database flag must travel");

    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, out.blob).expect("the escrowed blob imports");
    assert!(dst.has_character(GUID));
    assert_eq!(
        dst.gear_of(GUID),
        src.gear_of(GUID),
        "the escrowed blob did not carry the character's rows"
    );
}

#[test]
fn a_replayed_begin_is_a_no_op_and_never_re_escrows() {
    let mut src = beginning(GUID);
    apply_begin(&mut src, XFER, GUID, DEST, true).expect("first begin");
    let first = ShardLedger::out_row(&src, XFER).expect("escrowed").blob;

    apply_begin(&mut src, XFER, GUID, DEST, true).expect("a replay must answer Ok");
    assert_eq!(
        ShardLedger::out_row(&src, XFER)
            .expect("still escrowed")
            .blob,
        first,
        "a replayed begin does not rebuild the blob"
    );
    assert_eq!(
        src.froze.get(),
        1,
        "a replayed begin does not re-run the freeze"
    );
}

#[test]
fn begin_refuses_a_transfer_id_already_escrowed_for_a_different_character() {
    let mut src = beginning(GUID);
    src.chars
        .borrow_mut()
        .insert(NEIGHBOUR, fixture_character(NEIGHBOUR, "Stranger"));
    apply_begin(&mut src, XFER, GUID, DEST, true).expect("first begin");

    let err = apply_begin(&mut src, XFER, NEIGHBOUR, DEST, true)
        .expect_err("the id is already escrowed for someone else");
    assert!(err.contains("refusing to reuse the"), "{err}");
    assert_eq!(
        ShardLedger::out_row(&src, XFER)
            .expect("still escrowed")
            .character_guid,
        GUID,
        "a second begin does not overwrite another character's escrow"
    );
}

#[test]
fn begin_refuses_a_character_that_is_already_in_transit_under_another_id() {
    let mut src = beginning(GUID);
    apply_begin(&mut src, XFER, GUID, DEST, true).expect("first begin");
    let err = apply_begin(&mut src, XFER + 1, GUID, DEST, true)
        .expect_err("the character already holds an escrow");
    assert!(err.contains("already in transit"), "{err}");
    assert!(
        ShardLedger::out_row(&src, XFER + 1).is_none(),
        "a character cannot be escrowed twice"
    );
}

#[test]
fn begin_refuses_a_character_with_no_durable_row_and_a_reserved_id() {
    let mut src = FakeDb::new();
    let err = apply_begin(&mut src, XFER, GUID, DEST, true).expect_err("nothing to freeze");
    assert!(err.contains("no such character"), "{err}");
    assert!(ShardLedger::out_row(&src, XFER).is_none());

    let mut src = beginning(GUID);
    let err = apply_begin(&mut src, 0, GUID, DEST, true).expect_err("id 0 is the sentinel");
    assert!(err.contains("reserved"), "{err}");
    assert_eq!(
        src.froze.get(),
        0,
        "a refused begin does not freeze the character"
    );
}

#[test]
fn confirm_files_the_attestation_from_the_escrowed_blob() {
    let mut src = beginning(GUID);
    apply_begin(&mut src, XFER, GUID, DEST, true).expect("begin");
    apply_confirm(&mut src, XFER).expect("the attestation is filed");

    let inb = ShardLedger::in_row(&src, XFER).expect("the in-row is the attestation");
    assert_eq!(inb.character_guid, GUID);
    assert_eq!(
        inb.blob,
        ShardLedger::out_row(&src, XFER).expect("escrowed").blob,
        "the attestation carries the escrowed blob verbatim"
    );
    apply_confirm(&mut src, XFER).expect("a replayed confirm must answer Ok");
}

#[test]
fn confirm_refuses_a_same_database_escrow_and_an_absent_one() {
    let mut src = beginning(GUID);
    apply_begin(&mut src, XFER, GUID, DEST, false).expect("a SAME-database begin");
    let err = apply_confirm(&mut src, XFER).expect_err("same-database attestations are forged");
    assert!(err.contains("refusing to forge an attestation"), "{err}");
    assert!(
        ShardLedger::in_row(&src, XFER).is_none(),
        "a same-database in-row is not attested"
    );

    let mut empty = FakeDb::new();
    let err = apply_confirm(&mut empty, XFER).expect_err("there is no escrow here to attest for");
    assert!(err.contains("nothing escrowed here"), "{err}");
    assert!(ShardLedger::in_row(&empty, XFER).is_none());
}

#[test]
fn release_drops_the_arrival_fence_but_refuses_on_the_source() {
    let src = FakeDb::populated(GUID);
    let blob = export(&src, GUID, XFER, DEST);
    let mut dst = FakeDb::new();
    apply_import_blob(&mut dst, XFER, wire(&blob)).expect("import");
    assert!(
        BeginSink::is_in_transit(&dst, GUID),
        "the arrival copy is fenced by its own in-row until release"
    );

    apply_release(&mut dst, XFER).expect("release");
    assert!(
        !BeginSink::is_in_transit(&dst, GUID),
        "release drops the arrival fence"
    );
    apply_release(&mut dst, XFER).expect("a replayed release must answer Ok");

    let mut source = beginning(NEIGHBOUR);
    apply_begin(&mut source, NEIGHBOUR, NEIGHBOUR, DEST, true).expect("begin");
    apply_confirm(&mut source, NEIGHBOUR).expect("confirm");
    let err = apply_release(&mut source, NEIGHBOUR)
        .expect_err("this database holds the out-row — finish_transfer is the correct call");
    assert!(err.contains("call finish_transfer"), "{err}");
    assert!(
        ShardLedger::out_row(&source, NEIGHBOUR).is_some(),
        "dropping the in-row alone would strand the out-row and unfreeze nothing"
    );
}

#[test]
fn the_six_step_sequence_moves_a_populated_character_between_two_databases() {
    let mut src = beginning(GUID);
    let mut dst = FakeDb::new();
    let before = (src.gear_of(GUID), src.quests_of(GUID));

    apply_begin(&mut src, XFER, GUID, DEST, true).expect("step 1: begin");
    assert!(
        !BeginSink::is_in_transit(&dst, GUID),
        "the destination has heard nothing yet"
    );

    let blob = ShardLedger::out_row(&src, XFER).expect("escrowed").blob;
    apply_import_blob(&mut dst, XFER, blob).expect("step 2: import");
    assert!(
        src.has_character(GUID) && dst.has_character(GUID),
        "two durable copies, zero live — the safe overlap"
    );
    assert!(
        BeginSink::is_in_transit(&src, GUID) && BeginSink::is_in_transit(&dst, GUID),
        "both copies stay fenced for the whole of the overlap"
    );

    apply_confirm(&mut src, XFER).expect("step 2b: confirm");

    apply_finish_step(&mut src, XFER).expect("step 3: finish");
    assert!(
        !src.has_character(GUID),
        "the source copy must be gone once the destination copy is attested"
    );
    assert!(
        src.gear_of(GUID).is_empty() && src.quests_of(GUID).is_empty(),
        "the cascade must take the source's OWNED rows with it"
    );
    assert!(src.settled(XFER), "the source escrow is cleared");
    assert_eq!(
        src.receipt(GUID),
        Some((DEST.map_id, DEST.instance_id)),
        "the source shard must keep a forwarding receipt naming the destination"
    );
    assert!(
        !dst.has_live_entity(GUID) && BeginSink::is_in_transit(&dst, GUID),
        "the arrival copy stays fenced until the source copy is provably gone"
    );

    apply_release(&mut dst, XFER).expect("step 4: release");
    assert!(dst.settled(XFER) && src.settled(XFER), "nothing stranded");
    assert!(
        !BeginSink::is_in_transit(&dst, GUID),
        "the character is live at the destination"
    );
    assert_eq!(
        (dst.gear_of(GUID), dst.quests_of(GUID)),
        before,
        "the character arrived with the gear and quest rows it left with"
    );
    dst.with_char(GUID, |c| {
        let want = fixture_character(GUID, "Ponytail");
        assert_eq!(c.name, want.name);
        assert_eq!(c.level, want.level);
        assert_eq!(c.money, want.money);
        assert_eq!(
            (c.map_id, c.pending_instance_id),
            (DEST.map_id, DEST.instance_id),
            "the arrival must be at the destination it was escrowed for"
        );
    });
    assert!(
        src.gear_of(NEIGHBOUR).is_empty() || !src.has_character(NEIGHBOUR),
        "a bystander's rows must not have been swept by the hop"
    );
}

fn go_stale(db: &FakeDb) {
    db.now.set(NOW + TRANSFER_STALE_MICROS);
}

#[test]
fn the_reaper_is_inert_before_the_stale_window() {
    let mut src = beginning(GUID);
    apply_begin(&mut src, XFER, GUID, DEST, false).expect("begin");
    src.now.set(NOW + TRANSFER_STALE_MICROS - 1);
    apply_reap(&mut src);
    assert!(
        ShardLedger::out_row(&src, XFER).is_some(),
        "the reaper leaves a young escrow alone"
    );
}

#[test]
fn the_reaper_rolls_back_a_same_database_escrow_that_provably_never_imported() {
    let mut src = beginning(GUID);
    apply_begin(&mut src, XFER, GUID, DEST, false).expect("begin");
    go_stale(&src);
    apply_reap(&mut src);
    assert!(
        src.settled(XFER),
        "the escrow must be dropped — the destination provably has no copy"
    );
    assert!(
        src.has_character(GUID) && !BeginSink::is_in_transit(&src, GUID),
        "the only durable copy is the source's, so the reaper must UNFREEZE it, not delete it"
    );
}

#[test]
fn the_reaper_holds_an_unattested_cross_database_escrow_forever() {
    let mut src = beginning(GUID);
    apply_begin(&mut src, XFER, GUID, DEST, true).expect("begin");
    let mut dst = FakeDb::new();
    let blob = ShardLedger::out_row(&src, XFER).expect("escrowed").blob;
    apply_import_blob(&mut dst, XFER, blob).expect("the import committed at the destination");

    for multiplier in [1, 1_000] {
        src.now
            .set(NOW + TRANSFER_STALE_MICROS.saturating_mul(multiplier));
        apply_reap(&mut src);
        assert!(
            ShardLedger::out_row(&src, XFER).is_some(),
            "the reaper holds an unattested cross-database escrow at {multiplier}x the stale window"
        );
        assert!(src.has_character(GUID), "and the source copy is untouched");
    }
}

#[test]
fn the_reaper_rolls_forward_an_attested_escrow_the_driver_abandoned() {
    let mut src = beginning(GUID);
    apply_begin(&mut src, XFER, GUID, DEST, true).expect("begin");
    apply_confirm(&mut src, XFER).expect("the destination copy is attested durable");
    go_stale(&src);
    apply_reap(&mut src);

    assert!(src.settled(XFER), "the reaper completes an attested escrow");
    assert!(
        !src.has_character(GUID),
        "roll-forward deletes the source copy"
    );
    assert_eq!(
        src.receipt(GUID),
        Some((DEST.map_id, DEST.instance_id)),
        "the roll-forward runs the SAME body as finish, forwarding receipt included"
    );
}

#[test]
fn finish_before_the_attestation_refuses_and_leaves_the_source_copy_alone() {
    let mut src = beginning(GUID);
    apply_begin(&mut src, XFER, GUID, DEST, true).expect("begin");
    let err = apply_finish_step(&mut src, XFER).expect_err("not imported — refuse");
    assert!(err.contains("not imported"), "{err}");
    assert!(
        src.has_character(GUID) && ShardLedger::out_row(&src, XFER).is_some(),
        "finish before attestation keeps the source copy"
    );

    let mut elsewhere = FakeDb::new();
    apply_finish_step(&mut elsewhere, XFER).expect("no escrow here — nothing to finish");
}

#[test]
fn refused_idc_import_releases_only_an_unconfirmed_source() {
    let mut source = FakeDb::populated(GUID);
    apply_begin(&mut source, 9901, GUID, DEST, true).unwrap();
    apply_abort(&mut source, 9901).unwrap();
    apply_abort(&mut source, 9901).unwrap();
    assert!(source.has_character(GUID));
    assert!(!source.is_in_transit(GUID));
    assert_eq!(source.gear_of(GUID).len(), 2);
    apply_begin(&mut source, 9902, GUID, DEST, true).unwrap();
    apply_confirm(&mut source, 9902).unwrap();
    assert!(apply_abort(&mut source, 9902).is_err());
    assert!(source.has_character(GUID));
    assert!(source.is_in_transit(GUID));
}
