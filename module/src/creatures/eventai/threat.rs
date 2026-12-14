use super::engine::EventAiWorld;
use super::{
    ActionResult, CreatureInstruction, EventContext, ScaleAllThreatInstruction,
    ScaleSelectedThreatInstruction,
};

pub(super) fn execute<W: EventAiWorld>(
    world: &mut W,
    context: &EventContext,
    instruction: &CreatureInstruction,
    choice: u64,
) -> ActionResult {
    match instruction {
        CreatureInstruction::ScaleSelectedThreat(ScaleSelectedThreatInstruction {
            percent,
            target,
        }) => {
            // A relay's supplied unit can differ from the victim at execution time.
            let selected = match target {
                super::InstructionTarget::CurrentOpponent => {
                    world.eventai_victim(context.creature_guid)
                }
                _ => super::combat::unit_target(world, context, *target, None, choice),
            };
            let Some(source_guid) = selected else {
                // ScriptCommand_ModifyThreat continues even when there is no target.
                return match target {
                    super::InstructionTarget::CurrentOpponent
                    | super::InstructionTarget::Threat(_)
                    | super::InstructionTarget::ProvidedTarget => ActionResult::Applied,
                    _ => ActionResult::Refused,
                };
            };
            world.eventai_scale_selected_threat(crate::threat::ScaleSelectedThreat {
                creature_guid: context.creature_guid,
                source_guid,
                percent: *percent,
            });
            ActionResult::Applied
        }
        CreatureInstruction::ScaleAllThreat(ScaleAllThreatInstruction { percent }) => {
            world.eventai_scale_all_threat(crate::threat::ScaleAllThreat {
                creature_guid: context.creature_guid,
                percent: *percent,
            });
            ActionResult::Applied
        }
        _ => ActionResult::Unsupported,
    }
}
