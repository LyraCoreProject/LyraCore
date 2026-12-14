use super::{CreatureInstruction, IncrementPhaseInstruction, SetPhaseInstruction};

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum RelayCreatureControl {
    Phase(u8),
    IncrementPhase(i32),
    Melee(bool),
    CombatMovement(bool),
    ReactState(super::CreatureReactState),
    RemoveAura(u32),
    QuestEvent(u32),
    KillCredit(u32),
    ScriptQuestEvent(crate::quest::ScriptQuestEvent),
    ZoneCombat(bool),
    CallForHelp(u32),
    Sheath(u8),
    LethalFloor(bool),
    RemoveGuardians(u32),
    GroupKillCredit(u32),
    CommandState(crate::creatures::pet::ScriptPetCommand),
    FailQuest(u32),
    TalkCredit,
    ScaleSelectedThreat(super::ScaleSelectedThreatInstruction),
    ScaleAllThreat(super::ScaleAllThreatInstruction),
    FleeWithText(u32),
    LethalSelfDamage,
    SeekAssistance,
}

impl RelayCreatureControl {
    pub(super) fn parse(fields: &[&str]) -> Result<Self, String> {
        if let ["script-quest-event", quest, distance, group] = fields {
            return Ok(Self::ScriptQuestEvent(crate::quest::ScriptQuestEvent {
                quest_entry: quest
                    .parse::<u32>()
                    .ok()
                    .filter(|entry| *entry != 0)
                    .ok_or("invalid quest entry")?,
                distance_yd: distance.parse().map_err(|_| "invalid quest distance")?,
                group: match *group {
                    "0" => false,
                    "1" => true,
                    _ => return Err("invalid quest group switch".into()),
                },
            }));
        }
        if let ["threat-selected", percent, target] = fields {
            return Ok(Self::ScaleSelectedThreat(
                super::ScaleSelectedThreatInstruction {
                    percent: super::loader::parse_i32(percent)?,
                    target: match super::loader::parse_target(target)? {
                        target @ (super::InstructionTarget::ProvidedTarget
                        | super::InstructionTarget::CurrentOpponent
                        | super::InstructionTarget::Threat(_)) => target,
                        _ => return Err("invalid threat target".into()),
                    },
                },
            ));
        }
        if let ["lethal-self-damage"] = fields {
            return Ok(Self::LethalSelfDamage);
        }
        if let ["talk-credit"] = fields {
            return Ok(Self::TalkCredit);
        }
        let [kind, value] = fields else {
            return Err("creature control needs kind and value".into());
        };
        let number = || {
            value
                .parse::<u32>()
                .map_err(|_| format!("invalid control value: {value}"))
        };
        let enabled = || match *value {
            "0" => Ok(false),
            "1" => Ok(true),
            _ => Err(format!("invalid control switch: {value}")),
        };
        match *kind {
            "threat-all" => Ok(Self::ScaleAllThreat(super::ScaleAllThreatInstruction {
                percent: super::loader::parse_i32(value)?,
            })),
            "phase" if number()? < 32 => Ok(Self::Phase(number()? as u8)),
            "phase-inc" => Ok(Self::IncrementPhase(
                value.parse().map_err(|_| "invalid phase increment")?,
            )),
            "zone-combat" => Ok(Self::ZoneCombat(enabled()?)),
            "seek-assistance" if number()? == 1150 => Ok(Self::SeekAssistance),
            "flee" if number()? != 0 => Ok(Self::FleeWithText(number()?)),
            "help" => Ok(Self::CallForHelp(number()?)),
            "sheath" if number()? <= 2 => Ok(Self::Sheath(number()? as u8)),
            "lethal-floor" => Ok(Self::LethalFloor(enabled()?)),
            "remove-guardians" => Ok(Self::RemoveGuardians(number()?)),
            "melee" => Ok(Self::Melee(enabled()?)),
            "combat-movement" => Ok(Self::CombatMovement(enabled()?)),
            "command-state" => Ok(Self::CommandState(
                crate::creatures::pet::ScriptPetCommand::parse(value)?,
            )),
            "react-state" => Ok(Self::ReactState(match *value {
                "passive" => super::CreatureReactState::Passive,
                "defensive" => super::CreatureReactState::Defensive,
                "aggressive" => super::CreatureReactState::Aggressive,
                _ => return Err("invalid script react state".into()),
            })),
            "remove-aura" => Ok(Self::RemoveAura(number()?)),
            "fail-quest" if number()? != 0 => Ok(Self::FailQuest(number()?)),
            "quest-event" => Ok(Self::QuestEvent(number()?)),
            "group-kill-credit" => Ok(Self::GroupKillCredit(number()?)),
            "kill-credit" => Ok(Self::KillCredit(number()?)),
            _ => Err(format!("invalid creature control: {kind}")),
        }
    }

    pub(super) fn instruction(self) -> CreatureInstruction {
        match self {
            Self::LethalSelfDamage => CreatureInstruction::LethalSelfDamage,
            Self::ScaleSelectedThreat(scale) => CreatureInstruction::ScaleSelectedThreat(scale),
            Self::ScaleAllThreat(scale) => CreatureInstruction::ScaleAllThreat(scale),
            Self::FailQuest(quest) => {
                CreatureInstruction::QuestCredit(crate::quest::EventAiQuestCredit::FailQuest(quest))
            }
            Self::TalkCredit => {
                CreatureInstruction::QuestCredit(crate::quest::EventAiQuestCredit::TalkCredit)
            }
            Self::ScriptQuestEvent(request) => CreatureInstruction::QuestCredit(
                crate::quest::EventAiQuestCredit::ScriptEvent(request),
            ),
            Self::Phase(phase) => CreatureInstruction::SetPhase(SetPhaseInstruction { phase }),
            Self::IncrementPhase(amount) => {
                CreatureInstruction::CheckedIncrementPhase(IncrementPhaseInstruction { amount })
            }
            Self::ZoneCombat(true) => CreatureInstruction::ZoneCombat,
            Self::ZoneCombat(false) => CreatureInstruction::ZoneCombatRefresh,
            Self::SeekAssistance => CreatureInstruction::FleeForAssist,
            Self::FleeWithText(text) => CreatureInstruction::FleeWithText(text),
            Self::CallForHelp(radius_yd) => {
                CreatureInstruction::CallForHelp(super::CallForHelpInstruction { radius_yd })
            }
            Self::Sheath(state) => CreatureInstruction::SetSheath(state),
            Self::LethalFloor(enabled) => {
                CreatureInstruction::SetLethalDamageFloor(super::SetLethalDamageFloorInstruction {
                    enabled,
                })
            }
            Self::RemoveGuardians(creature_entry) => {
                CreatureInstruction::RemoveGuardians(super::RemoveGuardiansInstruction {
                    creature_entry,
                })
            }
            Self::Melee(enabled) => CreatureInstruction::SetAutoAttack(enabled),
            Self::CombatMovement(enabled) => CreatureInstruction::Movement(
                super::MovementOperation::SetCombatMovement(super::MovementSwitch { enabled }),
            ),
            Self::CommandState(state) => CreatureInstruction::SetCommandState(state),
            Self::ReactState(state) => {
                CreatureInstruction::SetReactState(super::SetReactStateInstruction { state })
            }
            Self::RemoveAura(spell_id) => {
                CreatureInstruction::RemoveAura(super::RemoveAuraInstruction {
                    spell_id,
                    target: super::InstructionTarget::SelfActor,
                })
            }
            Self::QuestEvent(quest_entry) => CreatureInstruction::QuestCredit(
                crate::quest::EventAiQuestCredit::QuestEvent(crate::quest::QuestEvent {
                    quest_entry,
                    recipient_policy: crate::quest::QuestCreditRecipientPolicy::SelectedCharacter,
                }),
            ),
            Self::GroupKillCredit(creature_entry) => CreatureInstruction::QuestCredit(
                crate::quest::EventAiQuestCredit::KillCredit(crate::quest::KillCredit {
                    creature_entry,
                    recipient_policy: crate::quest::QuestCreditRecipientPolicy::EligibleGroup,
                }),
            ),
            Self::KillCredit(creature_entry) => CreatureInstruction::QuestCredit(
                crate::quest::EventAiQuestCredit::KillCredit(crate::quest::KillCredit {
                    creature_entry,
                    recipient_policy: crate::quest::QuestCreditRecipientPolicy::SelectedCharacter,
                }),
            ),
        }
    }
}
