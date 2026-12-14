//! GossipHello_npc_screecher_spirit (feralas.cpp): the spirit shows text 2039, credits the talk
//! for Screecher Spirits and stops being selectable.
use super::{eventai::RelayFlagOperation, presentation::apply_relay_unit_flags};
use crate::WorldEntity;
use lyracore_shared::constants::unit_flags::NOT_SELECTABLE;
use spacetimedb::ReducerContext;

const ENTRY: u32 = 8612;
const TEXT: u32 = 2039;

/// The gossip text the script sends instead of the template's menu.
pub(crate) fn hello_text(entry: u32) -> Option<u32> {
    (entry == ENTRY).then_some(TEXT)
}

/// What the script does after sending its menu.
pub(crate) fn talked(ctx: &ReducerContext, character: u64, spirit: &WorldEntity) {
    crate::quest::on_creature_talk(ctx, character, spirit);
    let _ = apply_relay_unit_flags(ctx, spirit.guid, NOT_SELECTABLE, RelayFlagOperation::Add);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_screecher_spirit_replaces_its_menu_with_text_2039() {
        assert_eq!(hello_text(8612), Some(2039));
        assert_eq!(hello_text(8611), None);
    }
}
