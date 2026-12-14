//! Kwee Q. Peddlefeet, npcs_special.cpp npc_kwee_peddlefeetAI::ReceiveEmote.
use super::ahnqiraj::cast;
use crate::{spell::CreatureSpellStartMode::Direct, WorldEntity};
use lyracore_protocol::messages::vanilla::TextEmote;
use spacetimedb::ReducerContext;

pub(super) const ENTRY: u32 = 16075;
const SMITTEN: u32 = 27572;

fn response(id: u32) -> Option<u32> {
    (TextEmote::try_from(id).ok()? == TextEmote::Kiss).then_some(SMITTEN)
}

/// A kiss is answered with Smitten, cast normally on the player.
pub(super) fn receive(ctx: &ReducerContext, unit: &WorldEntity, player: u64, id: u32) {
    if let Some(spell) = response(id) {
        cast(ctx, unit, spell, player, Direct);
    }
}

#[test]
fn only_a_kiss_earns_smitten() {
    assert_eq!(response(TextEmote::Kiss.as_int()), Some(27572));
    assert_eq!(response(TextEmote::Hug.as_int()), None);
    assert_eq!(response(TextEmote::Wave.as_int()), None);
}
