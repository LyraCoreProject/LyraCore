use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        TrainingFailureReason,
    },
};
use lyracore_shared::trainer::TrainerRefusal;
use spacetimedb::{ConnectionId, ReducerContext};

use super::{Rollback, Unhandled};
use crate::{
    trainer::{game_trainer_greeting, TrainerDenial, Training},
    Refusal,
};

/// vmangos `PlayerMenu::ClearMenus` then `SendGossipMenu`: a text with no options and no quests.
fn text_menu(trainer: u64, text: u32) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_GOSSIP_MESSAGE(Box::new(codec::build_gossip_message(
        trainer,
        text,
        Vec::new(),
        &[],
    )))
}

pub(super) fn list(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    trainer: u64,
) -> Result<(), Refusal> {
    let character = super::actor(ctx, guid)?;
    let trainer = match crate::trainer::validate_trainer_interaction(ctx, &character, trainer) {
        Ok(npc) => npc,
        Err(TrainerDenial::Menu(text)) => {
            return Ok(super::send(
                ctx,
                connection,
                text_menu(trainer, text),
                false,
            )?)
        }
        Err(TrainerDenial::Silent) => return Ok(()),
        Err(TrainerDenial::Interaction(error)) => {
            if error.gate == crate::npc_interaction::NpcGate::NpcAbsent {
                return Ok(());
            }
            return Err(error.to_string().into());
        }
    };
    crate::spell::interrupt_on_npc_interaction(ctx, guid);
    send_list(ctx, connection, &character, &trainer)
}

fn send_list(
    ctx: &ReducerContext,
    connection: ConnectionId,
    character: &crate::WorldEntity,
    trainer: &crate::WorldEntity,
) -> Result<(), Refusal> {
    let guid = character.guid;
    let trainee = crate::trainer::Trainee::load(ctx, guid);
    let price_modifier = crate::trainer::trainer_price_modifier(ctx, guid, trainer);
    let spells: Vec<_> = crate::trainer::offers(ctx, trainer.entry)
        .into_iter()
        .filter(|offer| !offer.teaches_pet())
        .filter_map(|offer| {
            let assessment = trainee.assess(ctx, character, &offer).ok()?;
            let row = offer.row;
            Some(codec::TrainerSpellView {
                spell_id: row.spell_id,
                cost: crate::reputation::discounted(row.cost, price_modifier),
                required_level: assessment.required_level,
                player_level: character.level,
                known: assessment.known,
                learn_skill_line: assessment.skill_line,
                required_skill: row.required_skill,
                required_skill_value: row.required_skill_value,
                previous_spell: assessment.previous_spell,
                required_spell: assessment.required_spell,
                gates: assessment.gates,
            })
        })
        .collect();
    let greetings = ctx.db.game_trainer_greeting();
    let mut greeting = greetings
        .trainer_entry()
        .find(trainer.entry)
        .or_else(|| greetings.trainer_entry().find(0));
    if let Some(row) = greeting.as_mut() {
        use lyracore_shared::constants::localized_text::{SYSTEM, TRAINER};
        let (field, entry) = if row.trainer_entry == 0 {
            (SYSTEM, 51)
        } else {
            (TRAINER, row.trainer_entry)
        };
        super::locale::apply(
            ctx,
            super::locale::viewer(ctx, guid),
            field,
            entry,
            &mut row.greeting,
        );
    }
    Ok(super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_TRAINER_LIST(Box::new(codec::build_trainer_list(
            trainer.guid,
            &spells,
            greeting
                .as_ref()
                .map_or("Hello! Ready for some training?", |row| {
                    row.greeting.as_str()
                }),
        ))),
        false,
    )?)
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let handled: Result<(), Rollback> = match message {
        ClientOpcodeMessage::CMSG_LEARN_TALENT(c) => {
            // HandleLearnTalentOpcode permits spending points on a taxi.
            let learner = super::settled_actor(ctx, guid)?;
            crate::talent::learn_rank(ctx, &learner, c.talent.as_int(), Some(c.requested_rank))?;
            Ok(())
        }
        ClientOpcodeMessage::CMSG_UNLEARN_SKILL(c) => {
            // vmangos runs this request on a taxi but drops it while the Character teleports.
            if !super::is_teleporting(ctx, guid) {
                let entity = super::available_entity(ctx, guid)?;
                crate::skill::unlearn_skill(ctx, &entity, u32::from(c.skill.as_int()));
            }
            Ok(())
        }
        ClientOpcodeMessage::CMSG_TRAINER_LIST(c) => {
            Ok(list(ctx, connection, guid, c.guid.guid())?)
        }
        ClientOpcodeMessage::CMSG_TRAINER_BUY_SPELL(c) => {
            let buy_failed = |reason| {
                ServerOpcodeMessage::SMSG_TRAINER_BUY_FAILED(Box::new(
                    codec::build_trainer_buy_failed(c.guid.guid(), c.id, reason),
                ))
            };
            let character = super::actor(ctx, guid).map_err(|refusal| {
                Rollback::reply(
                    buy_failed(TrainingFailureReason::Unavailable),
                    refusal.to_string(),
                )
            })?;
            let training =
                crate::trainer::buy(ctx, guid, c.guid.guid(), c.id).map_err(|refusal| {
                    let text = match crate::trainer::validate_trainer_interaction(
                        ctx,
                        &character,
                        c.guid.guid(),
                    ) {
                        Err(TrainerDenial::Menu(text)) => Some(text),
                        _ => None,
                    };
                    Rollback::messages(
                        text.map(|text| text_menu(c.guid.guid(), text))
                            .into_iter()
                            .chain([buy_failed(failure_reason(refusal))]),
                        refusal.as_tag(),
                    )
                })?;
            match training {
                Training::Learned { direct } => {
                    let reply = ServerOpcodeMessage::SMSG_TRAINER_BUY_SUCCEEDED(Box::new(
                        codec::build_trainer_buy_succeeded(c.guid.guid(), c.id),
                    ));
                    super::send(ctx, connection, reply, false)?;
                    // Build 5875 resets rows without learn effects on learned-spell and coin updates.
                    if direct {
                        let trainer = super::available_entity(ctx, c.guid.guid())?;
                        send_list(ctx, connection, &character, &trainer)?;
                    }
                    Ok(())
                }
                Training::CastFailed => Ok(super::send(
                    ctx,
                    connection,
                    buy_failed(TrainingFailureReason::Unavailable),
                    false,
                )?),
            }
        }
        ClientOpcodeMessage::CMSG_SET_ACTION_BUTTON(c) => {
            let actor = super::actor(ctx, guid)?;
            Ok(crate::action_bar::apply_set_action_button(
                ctx,
                actor,
                c.button,
                u32::from(c.action) | (u32::from(c.misc) << 16),
                c.action_type,
            )?)
        }
        other => return Err(Unhandled::Declined(other)),
    };
    Ok(handled?)
}

fn failure_reason(refusal: TrainerRefusal) -> TrainingFailureReason {
    match refusal {
        TrainerRefusal::NotEnoughMoney => TrainingFailureReason::NotEnoughMoney,
        TrainerRefusal::ClosedToCharacter
        | TrainerRefusal::AlreadyKnown
        | TrainerRefusal::LevelTooLow
        | TrainerRefusal::PreviousRankMissing
        | TrainerRefusal::RequiredSpellMissing
        | TrainerRefusal::SkillTooLow
        | TrainerRefusal::PrimaryProfessionLimit => TrainingFailureReason::NotEnoughSkill,
        TrainerRefusal::Unavailable | TrainerRefusal::NotOffered => {
            TrainingFailureReason::Unavailable
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_refusal_but_money_and_admission_answers_not_enough_skill() {
        for refusal in [
            TrainerRefusal::ClosedToCharacter,
            TrainerRefusal::AlreadyKnown,
            TrainerRefusal::LevelTooLow,
            TrainerRefusal::PreviousRankMissing,
            TrainerRefusal::RequiredSpellMissing,
            TrainerRefusal::SkillTooLow,
            TrainerRefusal::PrimaryProfessionLimit,
        ] {
            assert_eq!(
                failure_reason(refusal),
                TrainingFailureReason::NotEnoughSkill,
                "{refusal:?}"
            );
        }
        assert_eq!(
            failure_reason(TrainerRefusal::NotEnoughMoney),
            TrainingFailureReason::NotEnoughMoney
        );
        for refusal in [TrainerRefusal::Unavailable, TrainerRefusal::NotOffered] {
            assert_eq!(
                failure_reason(refusal),
                TrainingFailureReason::Unavailable,
                "{refusal:?}"
            );
        }
    }
}
