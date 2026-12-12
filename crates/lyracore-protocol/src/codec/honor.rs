use super::opcodes::{MSG_INSPECT_HONOR_STATS_OPCODE, SMSG_PVP_CREDIT_OPCODE};
use super::update_mask::{idx, UpdateMaskValues};
use super::update_object::ObjectCreate;
use super::values::build_values_update_raw;

/// A Character's honor as the Honor tab shows it; vmangos `HonorMgr::Update` writes these fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HonorView {
    pub today_honorable_kills: u16,
    pub today_dishonorable_kills: u16,
    pub yesterday_honorable_kills: u32,
    pub yesterday_honor: u32,
    pub week_honorable_kills: u32,
    pub week_honor: u32,
    pub last_week_honorable_kills: u32,
    pub last_week_honor: u32,
    pub last_week_standing: u32,
    pub lifetime_honorable_kills: u32,
    pub lifetime_dishonorable_kills: u32,
    /// The highest Honor Rank held: 0 for none, 5 to 18 for the fourteen ranks.
    pub highest_rank: u8,
    /// How far the rank points reach into the current rank, 0 to 255.
    pub rank_progress: u8,
    /// The action bar toggles the client chose, which share PLAYER_FIELD_BYTES with the rank.
    pub action_bars: u8,
}

impl HonorView {
    fn session_kills(&self) -> u32 {
        u32::from(self.today_dishonorable_kills) << 16 | u32::from(self.today_honorable_kills)
    }
}

/// PLAYER_FIELD_BYTES is one word: byte 0 the flags, byte 1 the combo points, byte 2 the action
/// bar toggles, byte 3 the highest Honor Rank.
pub(super) fn set_player_field_bytes(
    fields: &mut UpdateMaskValues,
    flags: u8,
    combo_points: u8,
    action_bars: u8,
    highest_honor_rank: u8,
) {
    fields.set_bytes(
        idx::PLAYER_FIELD_BYTES,
        flags,
        combo_points,
        action_bars,
        highest_honor_rank,
    );
}

fn set_honor(fields: &mut UpdateMaskValues, honor: &HonorView, combo_points: u8) {
    set_player_field_bytes(
        fields,
        0,
        combo_points,
        honor.action_bars,
        honor.highest_rank,
    );
    fields
        .set_u32(idx::PLAYER_FIELD_SESSION_KILLS, honor.session_kills())
        .set_u32(
            idx::PLAYER_FIELD_YESTERDAY_KILLS,
            honor.yesterday_honorable_kills,
        )
        .set_u32(
            idx::PLAYER_FIELD_LAST_WEEK_KILLS,
            honor.last_week_honorable_kills,
        )
        .set_u32(
            idx::PLAYER_FIELD_THIS_WEEK_KILLS,
            honor.week_honorable_kills,
        )
        .set_u32(idx::PLAYER_FIELD_THIS_WEEK_CONTRIBUTION, honor.week_honor)
        .set_u32(
            idx::PLAYER_FIELD_LIFETIME_HONORABLE_KILLS,
            honor.lifetime_honorable_kills,
        )
        .set_u32(
            idx::PLAYER_FIELD_LIFETIME_DISHONORABLE_KILLS,
            honor.lifetime_dishonorable_kills,
        )
        .set_u32(
            idx::PLAYER_FIELD_YESTERDAY_CONTRIBUTION,
            honor.yesterday_honor,
        )
        .set_u32(
            idx::PLAYER_FIELD_LAST_WEEK_CONTRIBUTION,
            honor.last_week_honor,
        )
        .set_u32(idx::PLAYER_FIELD_LAST_WEEK_RANK, honor.last_week_standing)
        .set_bytes(idx::PLAYER_FIELD_BYTES2, honor.rank_progress, 0, 0, 0);
}

/// The owner-only honor fields; `combo_points` shares PLAYER_FIELD_BYTES with the highest rank.
pub fn build_honor_values(guid: u64, honor: &HonorView, combo_points: u8) -> (u16, Vec<u8>) {
    build_honor_values_with_bytes(
        guid,
        honor,
        super::PlayerFieldBytes {
            combo_points,
            action_bars: honor.action_bars,
            highest_honor_rank: honor.highest_rank,
            ..Default::default()
        },
    )
}

pub fn build_honor_values_with_bytes(
    guid: u64,
    honor: &HonorView,
    bytes: super::PlayerFieldBytes,
) -> (u16, Vec<u8>) {
    let mut fields = UpdateMaskValues::new();
    set_honor(&mut fields, honor, bytes.combo_points);
    super::values::set_player_field_bytes(&mut fields, bytes);
    build_values_update_raw(guid, &fields)
}

pub fn set_create_honor(create: &mut ObjectCreate, honor: &HonorView) {
    set_honor(create.fields_mut(), honor, 0);
}

/// SMSG_PVP_CREDIT, raw because gtker's `PvpRank` cannot hold 19, vmangos's racial leader rank.
pub fn build_pvp_credit(honor: i32, victim_guid: u64, victim_rank: u32) -> (u16, Vec<u8>) {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&honor.to_le_bytes());
    body.extend_from_slice(&victim_guid.to_le_bytes());
    body.extend_from_slice(&victim_rank.to_le_bytes());
    (SMSG_PVP_CREDIT_OPCODE, body)
}

/// The server's MSG_INSPECT_HONOR_STATS, raw because gtker types last week's standing as a rank.
pub fn build_inspect_honor_stats(guid: u64, honor: &HonorView) -> (u16, Vec<u8>) {
    let mut body = Vec::with_capacity(50);
    body.extend_from_slice(&guid.to_le_bytes());
    body.push(honor.highest_rank);
    body.extend_from_slice(&honor.session_kills().to_le_bytes());
    for kills in [
        honor.yesterday_honorable_kills,
        honor.last_week_honorable_kills,
        honor.week_honorable_kills,
    ] {
        // The second word of each pair is unused since 1.6.
        body.extend_from_slice(&(kills as u16).to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes());
    }
    for word in [
        honor.lifetime_honorable_kills,
        honor.lifetime_dishonorable_kills,
        honor.yesterday_honor,
        honor.last_week_honor,
        honor.week_honor,
        honor.last_week_standing,
    ] {
        body.extend_from_slice(&word.to_le_bytes());
    }
    body.push(honor.rank_progress);
    (MSG_INSPECT_HONOR_STATS_OPCODE, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::test_fixtures::sent_raw;

    fn honor() -> HonorView {
        HonorView {
            today_honorable_kills: 3,
            today_dishonorable_kills: 1,
            yesterday_honorable_kills: 7,
            yesterday_honor: 900,
            week_honorable_kills: 20,
            week_honor: 2500,
            last_week_honorable_kills: 31,
            last_week_honor: 4100,
            last_week_standing: 12,
            lifetime_honorable_kills: 400,
            lifetime_dishonorable_kills: 2,
            highest_rank: 8,
            rank_progress: 127,
            action_bars: 3,
        }
    }

    #[test]
    fn honor_values_write_the_build_5875_fields() {
        let update = sent_raw(&build_honor_values(9, &honor(), 4));
        assert_eq!(update.guid, 9);
        // PLAYER_FIELD_BYTES 0x4C6: combo points in byte 1, the action bars in byte 2, the highest
        // rank in byte 3.
        assert_eq!(update.field(1222), Some(0x0803_0400));
        // PLAYER_FIELD_SESSION_KILLS 0x4E2: honorable kills low, dishonorable kills high.
        assert_eq!(update.field(1250), Some(0x0001_0003));
        assert_eq!(update.field(1251), Some(7));
        assert_eq!(update.field(1252), Some(31));
        assert_eq!(update.field(1253), Some(20));
        assert_eq!(update.field(1254), Some(2500));
        assert_eq!(update.field(1255), Some(400));
        assert_eq!(update.field(1256), Some(2));
        assert_eq!(update.field(1257), Some(900));
        assert_eq!(update.field(1258), Some(4100));
        assert_eq!(update.field(1259), Some(12));
        // PLAYER_FIELD_BYTES2 0x4EC: the rank progress bar in byte 0.
        assert_eq!(update.field(1260), Some(127));
        assert_eq!(update.field(idx::OBJECT_TYPE), None);
    }

    #[test]
    fn pvp_credit_is_honor_victim_and_rank() {
        let (opcode, body) = build_pvp_credit(-11, 0xF130_0000_0000_0042, 19);
        assert_eq!(opcode, 0x028C);
        let mut expected = (-11i32).to_le_bytes().to_vec();
        expected.extend_from_slice(&[0x42, 0, 0, 0, 0, 0, 0x30, 0xF1]);
        expected.extend_from_slice(&[19, 0, 0, 0]);
        assert_eq!(body, expected);
    }

    #[test]
    fn inspect_honor_stats_follow_the_vmangos_layout() {
        let (opcode, body) = build_inspect_honor_stats(0x10, &honor());
        assert_eq!(opcode, 0x02D6);
        let mut expected = vec![0x10, 0, 0, 0, 0, 0, 0, 0, 8];
        expected.extend_from_slice(&[3, 0, 1, 0]);
        expected.extend_from_slice(&[7, 0, 0, 0, 31, 0, 0, 0, 20, 0, 0, 0]);
        for word in [400u32, 2, 900, 4100, 2500, 12] {
            expected.extend_from_slice(&word.to_le_bytes());
        }
        expected.push(127);
        assert_eq!(body.len(), 50);
        assert_eq!(body, expected);
    }
}
