use lyracore_protocol::{codec, messages::vanilla::opcodes::ClientOpcodeMessage};
use spacetimedb::ReducerContext;

use super::Unhandled;
use crate::spell::CastRefusalReason;
use crate::summoning_ritual::{SummonOffer, SUMMON_OFFER_MICROS};

pub(super) fn receive(
    ctx: &ReducerContext,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    match message {
        // Build 5875 sends this only to accept; a declined offer lapses unanswered.
        ClientOpcodeMessage::CMSG_SUMMON_RESPONSE(_) => {
            super::settled_actor(ctx, guid)?;
            // Refusing the destination must commit the spent offer and any taxi cancellation.
            // The transfer gate sends its own notice when the Character is too large.
            if let Err(refusal) = crate::summoning_ritual::accept(ctx, guid) {
                spacetimedb::log::debug!("summon for {guid} refused: {}", refusal.detail);
            }
            Ok(())
        }
        other => Err(Unhandled::Declined(other)),
    }
}

pub(crate) fn cast_refused(
    ctx: &ReducerContext,
    guid: u64,
    spell_id: u32,
    reason: CastRefusalReason,
) {
    super::send_raw_to_character(
        ctx,
        guid,
        codec::SMSG_CAST_RESULT_OPCODE,
        super::cast::failure_body(ctx, guid, spell_id, super::cast::cast_result(reason)),
    );
}

pub(crate) fn offered(ctx: &ReducerContext, offer: &SummonOffer, zone_id: u32) {
    let (opcode, body) = codec::build_summon_request_raw(
        offer.summoner_guid,
        zone_id,
        std::time::Duration::from_micros(SUMMON_OFFER_MICROS as u64),
    );
    super::send_raw_to_character(ctx, offer.target_guid, opcode, body);
}
