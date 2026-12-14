use codec::update_mask::idx::EXPLORED_ZONES_WORDS;
use lyracore_protocol::{codec, messages::vanilla::opcodes::ServerOpcodeMessage, world::Packet};
use spacetimedb::ReducerContext;

use crate::exploration::{game_character_explored, CharacterExplored};

pub(crate) fn xp(ctx: &ReducerContext, guid: u64, row: &crate::xp::XpEvent) {
    let (opcode, body) = codec::build_log_xpgain_raw(
        row.killed_guid,
        row.total_exp,
        row.is_kill,
        row.rested_bonus,
    );
    super::send_raw_to_character(ctx, guid, opcode, body);
}

pub(crate) fn levelup(ctx: &ReducerContext, guid: u64, row: &crate::xp::LevelupEvent) {
    super::send_to_character(
        ctx,
        guid,
        ServerOpcodeMessage::SMSG_LEVELUP_INFO(Box::new(codec::build_levelup_info(
            row.new_level,
            row.health_gained,
            row.mana_gained,
            row.strength_gained,
            row.agility_gained,
            row.stamina_gained,
            row.intellect_gained,
            row.spirit_gained,
        ))),
        super::EncodeFailure::Panic,
    );
}

pub(crate) fn valid_area_bit(bit: i32) -> bool {
    (0..i32::from(EXPLORED_ZONES_WORDS) * 32).contains(&bit)
}

pub(crate) fn explored(ctx: &ReducerContext, row: &CharacterExplored) {
    if !super::has_world_session(ctx, row.character_guid) {
        return;
    }
    let first_bit = row.area_bit / 32 * 32;
    let word = ctx
        .db
        .game_character_explored()
        .by_character()
        .filter(row.character_guid)
        .filter(|area| (first_bit..first_bit + 32).contains(&area.area_bit))
        .fold(0, |word, area| word | (1 << (area.area_bit - first_bit)));
    let packets = [
        codec::build_explored_zones_values(row.character_guid, (first_bit / 32) as u16, word),
        codec::build_exploration_experience_raw(row.area_id, row.experience),
    ]
    .map(|(opcode, body)| Packet { opcode, body });
    super::send_packets_to_character(ctx, row.character_guid, packets);
}

/// The Character's `PLAYER_EXPLORED_ZONES` words.
pub(super) fn explored_words(
    ctx: &ReducerContext,
    guid: u64,
) -> [u32; EXPLORED_ZONES_WORDS as usize] {
    let mut words = [0u32; EXPLORED_ZONES_WORDS as usize];
    for row in ctx.db.game_character_explored().by_character().filter(guid) {
        if valid_area_bit(row.area_bit) {
            words[(row.area_bit / 32) as usize] |= 1 << (row.area_bit % 32);
        }
    }
    words
}
