use super::engine::EventAiWorld;
use super::{ActionResult, CreatureInstruction, EventContext};

pub(super) fn execute<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    instruction: &CreatureInstruction,
) -> ActionResult {
    match instruction {
        CreatureInstruction::SetLethalDamageFloor(floor) => {
            // A relay can set the floor before the first EventAI state row exists.
            let revision = world.eventai_definition(context.creature_guid).revision;
            if world.eventai_set_lethal_damage_floor(context.creature_guid, revision, floor.enabled)
            {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        CreatureInstruction::ForceDeath => {
            if world.eventai_force_death(context.creature_guid) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            }
        }
        _ => ActionResult::Unsupported,
    }
}
