use super::engine::EventAiWorld;
use super::{ActionResult, CreatureInstruction, EventContext};

pub(super) fn execute<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    instruction: &CreatureInstruction,
) -> ActionResult {
    let guid = context.creature_guid;
    let threshold = match instruction {
        CreatureInstruction::SetLethalDamageFloor(floor) => u32::from(floor.enabled),
        CreatureInstruction::SetLethalFloorPercent(percent) => {
            let Some(unit) = world.eventai_unit(guid) else {
                return ActionResult::Refused;
            };
            // d9173eca ScriptCommand_Invincibility snapshots max health at execution.
            unit.max_health.wrapping_mul(u32::from(*percent)) / 100
        }
        CreatureInstruction::ForceDeath => {
            return if world.eventai_force_death(guid) {
                ActionResult::Applied
            } else {
                ActionResult::Refused
            };
        }
        _ => return ActionResult::Unsupported,
    };
    // A relay can set the floor before the first EventAI state row exists.
    let revision = world.eventai_definition(guid).revision;
    if world.eventai_set_lethal_damage_floor(guid, revision, threshold) {
        ActionResult::Applied
    } else {
        ActionResult::Refused
    }
}
