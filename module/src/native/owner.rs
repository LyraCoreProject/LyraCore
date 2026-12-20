use super::inventory::EquipmentBefore;
use crate::{game_world_entity, ItemInstance};
use lyracore_protocol::{codec, world::Packet};
use spacetimedb::ReducerContext;

#[derive(Default, PartialEq, Eq)]
pub(super) enum Action {
    #[default]
    Accept,
    Reward,
    Loot,
    Equip,
}

// AddQuest refreshes objects before the source item. RewardQuest sends
// receipts and the follow-up offer before queued player field updates.
#[derive(Default)]
pub(super) struct OwnerPackets {
    player: u64,
    action: Action,
    pub moves: Vec<(ItemInstance, ItemInstance, EquipmentBefore)>,
    pub items: Vec<Packet>,
    pub fields: codec::update_mask::UpdateMaskValues,
    sheet_before: Option<codec::SheetStatsValues>,
}

impl OwnerPackets {
    pub fn finish_sheet(&mut self, ctx: &ReducerContext) {
        // GiveLevel reapplies passives after writing base stats. Compare
        // against the original visible sheet, as Object::_SetUpdateBits does.
        if let Some(before) = self.sheet_before.take() {
            if let Some(unit) = ctx.db.game_world_entity().guid().find(self.player) {
                let after = super::view::sheet_stats(&unit);
                for (index, value) in codec::sheet_change_fields(&before, &after, None).iter() {
                    self.fields.set_u32(index, value);
                }
            }
        }
    }
    pub fn values(&mut self, ctx: &ReducerContext) -> Option<Packet> {
        self.finish_sheet(ctx);
        if self.fields.is_empty() {
            return None;
        }
        let (opcode, body) = codec::build_values_update_raw(self.player, &self.fields);
        Some(Packet { opcode, body })
    }
}

thread_local! {
    static OWNER_PACKETS: std::cell::RefCell<Option<OwnerPackets>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn collect_packets<T>(
    player: u64,
    action: Action,
    run: impl FnOnce() -> T,
) -> (T, OwnerPackets) {
    let previous = OWNER_PACKETS.replace(Some(OwnerPackets {
        player,
        action,
        ..Default::default()
    }));
    let result = run();
    (
        result,
        OWNER_PACKETS
            .replace(previous)
            .expect("active owner transaction"),
    )
}

fn during_action(guid: u64, add: impl FnOnce(&mut OwnerPackets)) {
    OWNER_PACKETS.with_borrow_mut(|open| {
        if let Some(batch) = open.as_mut().filter(|batch| batch.player == guid) {
            add(batch);
        }
    });
}

pub(super) fn queue_sheet(old: &crate::WorldEntity, ammo: Option<u32>) -> bool {
    let mut queued = false;
    during_action(old.guid, |batch| {
        if batch.action != Action::Accept {
            batch
                .sheet_before
                .get_or_insert_with(|| super::view::sheet_stats(old));
            if let Some(entry) = ammo {
                batch
                    .fields
                    .set_u32(codec::update_mask::idx::PLAYER_AMMO_ID, entry);
            }
            queued = true;
        }
    });
    queued
}

pub(super) fn send_items(ctx: &ReducerContext, guid: u64, mut packets: Vec<Packet>) {
    during_action(guid, |batch| {
        if batch.action == Action::Accept {
            batch.items.append(&mut packets);
        }
    });
    if !packets.is_empty() {
        super::send_packets_to_character(ctx, guid, packets);
    }
}

// The player has one dirty field mask, including inventory GUIDs. Keep
// CREATE, push receipts and the quest result ahead of that owner update.
pub(super) fn queue_fields(
    guid: u64,
    write: impl FnOnce(&mut codec::update_mask::UpdateMaskValues),
) -> bool {
    let mut queued = false;
    during_action(guid, |batch| {
        write(&mut batch.fields);
        queued = true;
    });
    queued
}

pub(super) fn queue_move(
    old: &ItemInstance,
    new: &ItemInstance,
    before: &mut Option<EquipmentBefore>,
) -> bool {
    let mut queued = false;
    during_action(new.owner_guid, |batch| {
        if batch.action == Action::Equip {
            if let Some(saved) = before.take() {
                batch.moves.push((old.clone(), new.clone(), saved));
                queued = true;
            }
        }
    });
    queued
}
