use crate::gameobject::script::{animation_id, ObjectSummon, SpawnAnimation};
use crate::{
    game_gameobject, game_gameobject_template, game_item_template, game_spell, CreatureAiDefinition,
};
use std::collections::HashSet;

use spacetimedb::{reducer, ReducerContext, Table};

use super::mobility::SummonDespawn;
use super::presentation::ScriptResistance;
use super::stored::game_creature_ai_script_policy;
use super::{
    AiEventKind, AuraStackCondition, CallForHelpInstruction, CastInstruction,
    CreatureEntryCondition, CreatureHealthCondition, CreatureInstruction,
    CreaturePresentationInstruction, CreaturePresentationMount, CreatureReactState, DeathCondition,
    EmoteInstruction, EvadeInstruction, EventAiRule, EventCondition, EventPredicate,
    ExecutionPolicy, FacingCondition, FacingInstruction, ForceDespawnInstruction,
    FriendlyAuraSelection, FriendlyCrowdControlCondition, FriendlyHealthDeficitCondition,
    FriendlyMissingAuraCondition, GroupDeathCondition, IdleMovementIntent,
    ImmobilizationInstruction, IncrementPhaseInstruction, InstructionSelection, InstructionTarget,
    KillCondition, MissingTextTemplateNoEffect, MovementOperation, MovementSwitch,
    NotifyEncounterInstruction, OutOfCombatSightCondition, PatrolIntent, PatrolPause,
    PercentageCondition, PhaseSet, PostureAdmission, QuestTakenPredicate, RandomEmoteInstruction,
    RandomMovementIntent, RandomPhaseInstruction, RandomPhaseRangeInstruction, RangedMode,
    RangedModeInstruction, RangedPostureInstruction, ReceiveAiEventCondition,
    ReceiveEmoteCondition, RecurrencePolicy, RemoveAuraInstruction, RemoveGuardiansInstruction,
    RuledSpawnAtActorInstruction, RuledSummonInstruction, ScaleAllThreatInstruction,
    ScaleSelectedThreatInstruction, SetLethalDamageFloorInstruction, SetPhaseInstruction,
    SetReactStateInstruction, SetStandStateInstruction, SpawnAtActorInstruction, SpawnCondition,
    SpawnMapCondition, SpawnZoneOrAreaCondition, SpeakInstruction, SpeechMode, SpellCasterRole,
    SpellEventCondition, SpellStartMode, SpellTargetRole, StartRelayInstruction, SummonInstruction,
    TargetRangeCondition, ThrowAiEventInstruction, TimeWindow, WalkingMode,
};
use crate::creatures::presentation::NpcFlagsProjection;
use crate::quest::{KillCredit, QuestCreditRecipientPolicy, QuestEvent};
use crate::{game_creature_ai_definition, game_creature_template, game_gossip_menu_profile};
#[cfg(feature = "debug_reducers")]
use crate::{
    game_creature_ai_rule_state, game_creature_ai_state, game_melee_attack, game_world_entity,
};

#[reducer]
pub fn import_creature_ai_definitions(ctx: &ReducerContext, packed: String) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    load_definition_batch(ctx, &packed, true)
}

#[reducer]
pub fn import_creature_ai_definitions_append(
    ctx: &ReducerContext,
    packed: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    load_definition_batch(ctx, &packed, false)
}

fn load_definition_batch(ctx: &ReducerContext, packed: &str, replace: bool) -> Result<(), String> {
    let definitions = parse_definition_batch(packed)?;
    validate_definition_dependencies(ctx, &definitions)?;
    let table = ctx.db.game_creature_ai_definition();
    if !replace {
        for definition in &definitions {
            let duplicate = if definition.creature_entry != 0 {
                table
                    .by_entry()
                    .filter(&definition.creature_entry)
                    .next()
                    .is_some()
            } else {
                table
                    .by_guid()
                    .filter(&definition.creature_guid)
                    .next()
                    .is_some()
            };
            if duplicate {
                return Err(format!(
                    "definition subject already loaded: entry={} guid={}",
                    definition.creature_entry, definition.creature_guid
                ));
            }
        }
    }
    if replace {
        for policy in ctx.db.game_creature_ai_script_policy().iter() {
            ctx.db
                .game_creature_ai_script_policy()
                .id()
                .delete(policy.id);
        }
        for id in table.iter().map(|row| row.id).collect::<Vec<_>>() {
            table.id().delete(id);
        }
    }
    for definition in definitions {
        table.insert(CreatureAiDefinition {
            id: 0,
            creature_entry: definition.creature_entry,
            creature_guid: definition.creature_guid,
            definition_revision: definition.definition_revision,
            rules: definition
                .rules
                .into_iter()
                .map(|rule| super::stored::store(ctx, definition.definition_revision, rule))
                .collect(),
        });
    }
    super::relay::reap_unused_definitions(ctx);
    crate::creatures::patrol_sleep::forget_imported(ctx.timestamp);
    Ok(())
}

fn validate_definition_dependencies(
    ctx: &ReducerContext,
    definitions: &[ParsedDefinition],
) -> Result<(), String> {
    let current = super::relay::current_catalogue_version(ctx);
    for definition in definitions {
        for rule in &definition.rules {
            let rule_id = rule.source_rule_id;
            for instruction in &rule.instructions {
                let (version, ids) = match instruction {
                    CreatureInstruction::Change(step) => {
                        step.change.validate(ctx)?;
                        continue;
                    }
                    CreatureInstruction::CreateItem(create) => {
                        let entry = create.item.entry;
                        if ctx.db.game_item_template().entry().find(entry).is_none() {
                            return Err(format!(
                                "EventAI rule {rule_id} needs item template {entry}"
                            ));
                        }
                        continue;
                    }
                    CreatureInstruction::Presentation(
                        CreaturePresentationInstruction::Appearance(
                            super::relay::DirectAppearance {
                                action: super::relay::AppearanceAction::Equipment(equipment),
                                ..
                            },
                        ),
                    )
                    | CreatureInstruction::Presentation(
                        CreaturePresentationInstruction::SetEquipment(equipment),
                    ) => {
                        if let Some(entry) = equipment.missing_item(ctx) {
                            return Err(format!(
                                "EventAI rule {rule_id} needs item template {entry}"
                            ));
                        }
                        continue;
                    }
                    CreatureInstruction::Presentation(
                        CreaturePresentationInstruction::Appearance(
                            super::relay::DirectAppearance {
                                action:
                                    super::relay::AppearanceAction::Display(super::ScriptDisplay {
                                        id: entry,
                                        from_template: true,
                                        ..
                                    }),
                                ..
                            },
                        ),
                    )
                    | CreatureInstruction::UpdateCreatureTemplate(entry)
                    | CreatureInstruction::Presentation(
                        CreaturePresentationInstruction::ShowTemplateDisplay {
                            template_entry: entry,
                        },
                    )
                    | CreatureInstruction::Presentation(
                        CreaturePresentationInstruction::ScriptDisplay(super::ScriptDisplay {
                            id: entry,
                            from_template: true,
                            ..
                        }),
                    ) => {
                        if ctx
                            .db
                            .game_creature_template()
                            .entry()
                            .find(*entry)
                            .is_none()
                        {
                            return Err(format!(
                                "EventAI rule {rule_id} needs creature template {entry}"
                            ));
                        }
                        continue;
                    }
                    CreatureInstruction::Presentation(
                        CreaturePresentationInstruction::SetGossipMenu { menu_id },
                    ) => {
                        if *menu_id != 0
                            && ctx
                                .db
                                .game_gossip_menu_profile()
                                .menu_id()
                                .find(*menu_id)
                                .is_none()
                        {
                            return Err(format!(
                                "EventAI rule {rule_id} needs gossip menu {menu_id}"
                            ));
                        }
                        continue;
                    }
                    CreatureInstruction::AddAura(aura) if !aura.available(ctx) => {
                        return Err(format!(
                            "EventAI rule {rule_id} needs aura spell {}",
                            aura.spell_id
                        ));
                    }
                    CreatureInstruction::SetSpellList(choices)
                    | CreatureInstruction::AsSelectedCreature(
                        super::model::SelectedCreatureInstruction {
                            action: super::model::ExtraCreatureAction::SpellList(choices),
                            ..
                        },
                    )
                    | CreatureInstruction::AsExtraCreature(
                        super::model::ExtraCreatureInstruction {
                            action: super::model::ExtraCreatureAction::SpellList(choices),
                            ..
                        },
                    ) => {
                        crate::creatures::spell_list::validate_choices(ctx, choices)?;
                        continue;
                    }
                    CreatureInstruction::SummonObject(summon)
                    | CreatureInstruction::Object(super::ObjectCommand::Summon(
                        super::model::SelectedObjectSummon { summon, .. },
                    )) if ctx
                        .db
                        .game_gameobject_template()
                        .entry()
                        .find(summon.entry)
                        .is_none() =>
                    {
                        return Err(format!(
                            "EventAI rule {rule_id} needs gameobject template {}",
                            summon.entry
                        ));
                    }
                    CreatureInstruction::CustomAnimation(anim)
                        if ctx.db.game_gameobject().guid().find(anim.spawn).is_none() =>
                    {
                        return Err(format!(
                            "EventAI rule {rule_id} needs gameobject {}",
                            anim.spawn
                        ));
                    }
                    CreatureInstruction::MapEvent(event) => {
                        for id in event.command.callbacks()? {
                            if !current.is_some_and(|version| {
                                super::relay::catalogue_contains(ctx, version, id)
                            }) {
                                return Err(format!(
                                    "EventAI rule {rule_id} needs map event callback {id}"
                                ));
                            }
                        }
                        continue;
                    }
                    CreatureInstruction::StartRelay(start) => {
                        if let InstructionTarget::GameObjectTarget(spawn) = start.target {
                            if ctx.db.game_gameobject().guid().find(spawn).is_none() {
                                return Err(format!(
                                    "EventAI rule {rule_id} needs gameobject {spawn}"
                                ));
                            }
                        }
                        (start.catalogue_version, start.relay_ids.as_slice())
                    }
                    CreatureInstruction::RunningSummon(start)
                    | CreatureInstruction::ScriptedSummon(start) => (
                        start.catalogue_version,
                        std::slice::from_ref(&start.relay_id),
                    ),
                    CreatureInstruction::StartForAll(start) => (
                        start.catalogue_version,
                        std::slice::from_ref(&start.command.relay_id),
                    ),
                    _ => continue,
                };
                if version == 0 || Some(version) != current {
                    return Err(format!(
                        "EventAI rule {rule_id} pins relay catalogue {version}, current is {current:?}"
                    ));
                }
                for relay_id in ids.iter().filter(|id| **id != 0) {
                    if !super::relay::catalogue_contains(ctx, version, *relay_id) {
                        return Err(format!(
                            "EventAI rule {rule_id} relay dependency {relay_id} is missing from catalogue {version}"
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn replace_definition_for_debug(
    ctx: &ReducerContext,
    packed: &str,
) -> Result<(), String> {
    load_definition_batch(ctx, packed, true)
}

struct ParsedDefinition {
    creature_entry: u32,
    creature_guid: u64,
    definition_revision: u64,
    rules: Vec<EventAiRule>,
}

fn parse_definition_batch(packed: &str) -> Result<Vec<ParsedDefinition>, String> {
    let mut subjects = HashSet::new();
    packed
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let definition = parse_definition(line)?;
            let subject = (definition.creature_entry, definition.creature_guid);
            if !subjects.insert(subject) {
                return Err(format!(
                    "definition subject appears twice: entry={} guid={}",
                    subject.0, subject.1
                ));
            }
            Ok(definition)
        })
        .collect()
}

fn parse_definition(line: &str) -> Result<ParsedDefinition, String> {
    let mut fields = line.splitn(3, '@');
    let subject = fields.next().ok_or("definition subject is missing")?;
    let revision = parse_u64(fields.next().ok_or("definition revision is missing")?)?;
    let encoded_rules = fields.next().ok_or("definition rules are missing")?;
    if encoded_rules.is_empty() {
        return Err("definition has no rules".to_string());
    }
    let expected_revision = lyracore_shared::eventai::definition_revision(subject, encoded_rules);
    if revision != expected_revision {
        return Err(format!(
            "definition revision mismatch: supplied={revision} expected={expected_revision}"
        ));
    }

    let (creature_entry, creature_guid) = if let Some(value) = subject.strip_prefix("entry:") {
        let entry = parse_u32(value)?;
        if entry == 0 {
            return Err("entry subject must be nonzero".to_string());
        }
        (entry, 0)
    } else if let Some(value) = subject.strip_prefix("guid:") {
        let guid = parse_u64(value)?;
        if guid == 0 {
            return Err("guid subject must be nonzero".to_string());
        }
        (0, guid)
    } else {
        return Err(format!("unknown definition subject: {subject}"));
    };

    let rules: Vec<EventAiRule> = encoded_rules
        .split('~')
        .map(parse_rule)
        .collect::<Result<_, _>>()?;
    if rules
        .windows(2)
        .any(|pair| pair[0].source_rule_id >= pair[1].source_rule_id)
    {
        return Err("definition rules must have unique ascending source ids".to_string());
    }
    Ok(ParsedDefinition {
        creature_entry,
        creature_guid,
        definition_revision: revision,
        rules,
    })
}

pub(crate) fn parse_rule(encoded: &str) -> Result<EventAiRule, String> {
    let fields: Vec<&str> = encoded.splitn(9, ',').collect();
    if !(8..=9).contains(&fields.len()) {
        return Err(format!(
            "definition rule needs 8 or 9 fields, got {}: {encoded}",
            fields.len()
        ));
    }
    let source_rule_id = parse_u64(fields[0])?;
    if source_rule_id == 0 {
        return Err("source rule id must be nonzero".to_string());
    }
    let chance_pct = parse_u8(fields[2])?;
    if !(1..=100).contains(&chance_pct) {
        return Err(format!("chance must be 1..=100: {chance_pct}"));
    }
    let allowed_phases = PhaseSet {
        bits: parse_u32(fields[3])?,
    };
    if allowed_phases.bits == 0 {
        return Err("allowed phase set must be nonempty".to_string());
    }
    let (posture, encoded_instructions) = if fields.len() == 9 {
        (
            match fields[7] {
                "any-posture" => PostureAdmission::Any,
                "ranged-only" => PostureAdmission::RangedOnly,
                "melee-only" => PostureAdmission::MeleeOnly,
                value => return Err(format!("unknown posture admission: {value}")),
            },
            fields[8],
        )
    } else {
        (PostureAdmission::Any, fields[7])
    };
    let mut selectors = Vec::new();
    let instructions = encoded_instructions
        .split('+')
        .map(|encoded| {
            let Some(pair) = encoded.strip_prefix("pair:") else {
                selectors.push(None);
                return parse_instruction(encoded);
            };
            let (selector, action) = pair.split_once('/').ok_or("missing paired action")?;
            selectors.push(Some(parse_direct_selector(selector)?));
            match action {
                "reset-door-or-button" => Ok(CreatureInstruction::Object(
                    super::ObjectCommand::Reset(super::relay::RelaySubject::Selected),
                )),
                _ if action.starts_with("resolved-object:") => {
                    let command = super::relay::GameObjectCommand::parse(
                        &action.split(':').skip(1).collect::<Vec<_>>(),
                    )?;
                    Ok(CreatureInstruction::Object(super::ObjectCommand::Resolved(
                        command,
                    )))
                }
                _ => parse_instruction(action),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    if instructions.is_empty() {
        return Err("rule has no instructions".to_string());
    }
    let selection = parse_selection(fields[5], instructions.len())?;
    let selection = if selectors.iter().any(Option::is_some) {
        let guarded = match selection {
            InstructionSelection::GuardedLists(guarded) => guarded,
            InstructionSelection::CommandLists(lists) => super::model::GuardedLists {
                lists,
                conditions: vec![0; instructions.len()],
            },
            _ => return Err("paired commands need command lists".into()),
        };
        InstructionSelection::ResolvedLists(super::model::ResolvedLists { guarded, selectors })
    } else {
        selection
    };
    let execution = parse_execution(fields[6])?;
    if selection.lists().is_some() != matches!(execution, ExecutionPolicy::ScriptEvent(_)) {
        return Err("command lists require a script event policy".to_string());
    }
    Ok(EventAiRule {
        source_rule_id,
        event: parse_event(fields[1])?,
        chance_pct,
        allowed_phases,
        recurrence: parse_recurrence(fields[4])?,
        selection,
        execution,
        posture,
        instructions,
    })
}

fn parse_direct_selector(encoded: &str) -> Result<super::model::DirectSelector, String> {
    use super::model::{DirectLookup, DirectSelector};
    let (flags, subject) = encoded.split_once(':').ok_or("missing command selector")?;
    let flags = parse_u8(flags)?;
    if flags > 7 {
        return Err("invalid command selector flags".into());
    }
    let lookup = match subject {
        "provided" => DirectLookup::Provided,
        _ if subject.starts_with("friendly:") => DirectLookup::Unit(InstructionTarget::Friendly(
            super::friendly::parse(&subject[9..])?,
        )),
        _ if subject.starts_with("unit:") => DirectLookup::Unit(parse_target(&subject[5..])?),
        _ => DirectLookup::Subject(super::relay::parse_selector(subject, true)?),
    };
    Ok(DirectSelector { flags, lookup })
}

fn parse_selection(
    encoded: &str,
    instruction_count: usize,
) -> Result<InstructionSelection, String> {
    match encoded {
        "all" => return Ok(InstructionSelection::All),
        "random" => return Ok(InstructionSelection::RandomOne),
        _ => {}
    }
    let fields = encoded.split(':').collect::<Vec<_>>();
    let ["lists", random, ends, aborts, guards @ ..] = fields.as_slice() else {
        return Err(format!("unknown instruction selection: {encoded}"));
    };
    let ends = ends
        .split('.')
        .map(parse_u32)
        .collect::<Result<Vec<_>, _>>()?;
    let abort_on_failure = if aborts.is_empty() {
        Vec::new()
    } else {
        aborts
            .split('.')
            .map(parse_u32)
            .collect::<Result<Vec<_>, _>>()?
    };
    if ends.is_empty()
        || ends.len() > 3
        || ends[0] == 0
        || ends.windows(2).any(|pair| pair[0] >= pair[1])
        || ends.last().copied().map(|end| end as usize) != Some(instruction_count)
        || instruction_count > 4096
        || abort_on_failure
            .iter()
            .any(|index| *index as usize >= instruction_count)
        || abort_on_failure.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err("invalid command list boundaries or abort indices".to_string());
    }
    let lists = super::CommandLists {
        ends,
        abort_on_failure,
        random: parse_bool(random)?,
    };
    match guards {
        [] => Ok(InstructionSelection::CommandLists(lists)),
        [encoded] => {
            let conditions = encoded
                .split('.')
                .map(parse_u32)
                .collect::<Result<Vec<_>, _>>()?;
            if conditions.len() != instruction_count || conditions.iter().all(|&id| id == 0) {
                return Err("invalid command condition vector".into());
            }
            Ok(InstructionSelection::GuardedLists(
                super::model::GuardedLists { lists, conditions },
            ))
        }
        _ => Err("extra command list fields".into()),
    }
}

fn parse_execution(encoded: &str) -> Result<ExecutionPolicy, String> {
    match encoded {
        "ordinary" => return Ok(ExecutionPolicy::Ordinary),
        "combat" => return Ok(ExecutionPolicy::CombatAction),
        _ => {}
    }
    let fields = encoded.splitn(4, ':').collect::<Vec<_>>();
    let ["script", not_casting, check_result, predicate] = fields.as_slice() else {
        return Err(format!("unknown execution policy: {encoded}"));
    };
    Ok(ExecutionPolicy::ScriptEvent(super::ScriptEventPolicy {
        not_casting: parse_bool(not_casting)?,
        check_result: parse_bool(check_result)?,
        predicate: parse_event_predicate(predicate)?,
    }))
}

fn parse_event(encoded: &str) -> Result<EventCondition, String> {
    let fields: Vec<&str> = encoded.split(':').collect();
    match fields.as_slice() {
        ["aggro"] => Ok(EventCondition::OnAggro),
        ["movement-inform", "waypoint", id] => Ok(EventCondition::OnMovementInform(
            super::MovementInform::Waypoint(parse_u32(id)?),
        )),
        ["movement-inform", "point", id] => Ok(EventCondition::OnMovementInform(
            super::MovementInform::Point(parse_u32(id)?),
        )),
        ["timer", min, max] | ["timer-combat", min, max] => {
            Ok(EventCondition::TimedInCombat(window(min, max)?))
        }
        ["timer-ooc", min, max] => Ok(EventCondition::TimedOutOfCombat(window(min, max)?)),
        ["health", min, max] => {
            let min_pct = parse_u8(min)?;
            let max_pct = parse_u8(max)?;
            if min_pct > max_pct || max_pct > 100 {
                return Err(format!("invalid health percentage window: {encoded}"));
            }
            Ok(EventCondition::CreatureHealth(CreatureHealthCondition {
                min_pct,
                max_pct,
                allow_out_of_combat: false,
            }))
        }
        ["health", min, max, allow_ooc] => {
            let min_pct = parse_u8(min)?;
            let max_pct = parse_u8(max)?;
            if min_pct > max_pct || max_pct > 100 {
                return Err(format!("invalid health percentage window: {encoded}"));
            }
            Ok(EventCondition::CreatureHealth(CreatureHealthCondition {
                min_pct,
                max_pct,
                allow_out_of_combat: parse_bool(allow_ooc)?,
            }))
        }
        ["power", min, max] => Ok(EventCondition::CreaturePower(percent(min, max)?)),
        ["kill", character_only] => Ok(EventCondition::OnKill(KillCondition {
            character_only: parse_bool(character_only)?,
        })),
        ["death", predicate] => Ok(EventCondition::OnDeath(DeathCondition {
            predicate: parse_event_predicate(predicate)?,
        })),
        ["leave-combat"] => Ok(EventCondition::OnLeaveCombat),
        ["evade"] => Ok(EventCondition::OnEvade),
        ["spell-hit", spell, school] => Ok(EventCondition::OnSpellHit(SpellEventCondition {
            spell_id: parse_u32(spell)?,
            school_mask: parse_u32(school)?,
        })),
        ["range", min, max] => {
            let min_yd = parse_u32(min)?;
            let max_yd = parse_u32(max)?;
            if min_yd > max_yd {
                return Err(format!("invalid range window: {encoded}"));
            }
            Ok(EventCondition::TargetRange(TargetRangeCondition {
                min_yd,
                max_yd,
            }))
        }
        ["ooc-los", "any", range] => Ok(EventCondition::OutOfCombatSightAny(parse_u32(range)?)),
        ["ooc-los", non_hostile, range, character, condition] => Ok(
            EventCondition::OutOfCombatSight(OutOfCombatSightCondition {
                require_non_hostile: parse_bool(non_hostile)?,
                max_range_yd: parse_u32(range)?,
                character_only: parse_bool(character)?,
                predicate: parse_event_predicate(condition)?,
            }),
        ),
        ["spawn"] | ["spawn", "always"] => Ok(EventCondition::OnSpawn(SpawnCondition::Always)),
        ["spawn", "map", value] => Ok(EventCondition::OnSpawn(SpawnCondition::Map(
            SpawnMapCondition {
                map_id: parse_u32(value)?,
            },
        ))),
        ["spawn", "zone-or-area", value] => Ok(EventCondition::OnSpawn(
            SpawnCondition::ZoneOrArea(SpawnZoneOrAreaCondition {
                zone_or_area_id: parse_u32(value)?,
            }),
        )),
        ["target-health", min, max] => Ok(EventCondition::TargetHealth(percent(min, max)?)),
        ["target-casting"] => Ok(EventCondition::TargetCasting),
        ["target-rooted"] => Ok(EventCondition::TargetRooted),
        ["script-event", id, data] => Ok(EventCondition::OnScriptEvent(
            super::model::ScriptEventCondition {
                id: parse_u32(id)?,
                data: parse_u32(data)?,
            },
        )),
        ["hit-by-aura", aura] => {
            let aura = parse_u32(aura)?;
            if aura >= lyracore_shared::eventai::TOTAL_AURAS {
                return Err(format!("invalid hit aura type: {aura}"));
            }
            Ok(EventCondition::OnHitByAura(aura))
        }
        ["friendly-health", missing, radius] => Ok(EventCondition::FriendlyHealthDeficit(
            FriendlyHealthDeficitCondition {
                missing_health: parse_u32(missing)?,
                radius_yd: parse_u32(radius)?,
                percent: false,
            },
        )),
        ["friendly-health", missing, radius, percent] => Ok(EventCondition::FriendlyHealthDeficit(
            FriendlyHealthDeficitCondition {
                missing_health: parse_u32(missing)?,
                radius_yd: parse_u32(radius)?,
                percent: parse_bool(percent)?,
            },
        )),
        ["friendly-cc", radius] => Ok(EventCondition::FriendlyCrowdControlled(
            FriendlyCrowdControlCondition {
                radius_yd: parse_u32(radius)?,
            },
        )),
        ["friendly-missing-aura", spell, radius, selection] => Ok(
            EventCondition::FriendlyMissingAura(FriendlyMissingAuraCondition {
                spell_id: parse_u32(spell)?,
                radius_yd: parse_u32(radius)?,
                selection: match *selection {
                    "nearby-engaged" => FriendlyAuraSelection::NearbyWhileEngaged,
                    "match-actor-combat" => FriendlyAuraSelection::MatchActorCombatState,
                    "any-while-disengaged" => FriendlyAuraSelection::AnyWhileDisengaged,
                    value => return Err(format!("unknown friendly aura selection: {value}")),
                },
            }),
        ),
        ["group-member-died", entry, leader] => {
            Ok(EventCondition::OnGroupMemberDied(GroupDeathCondition {
                creature_entry: parse_u32(entry)?,
                is_leader: parse_bool(leader)?,
            }))
        }
        ["summoned", entry] => Ok(EventCondition::OnSummoned(CreatureEntryCondition {
            creature_entry: parse_u32(entry)?,
        })),
        ["target-power", min, max] => Ok(EventCondition::TargetPower(percent(min, max)?)),
        ["stealth-alert"] => Ok(EventCondition::OnStealthAlert),
        ["home"] => Ok(EventCondition::OnReachedHome),
        ["receive-emote", emote, condition] => {
            Ok(EventCondition::OnReceiveEmote(ReceiveEmoteCondition {
                emote_id: parse_u32(emote)?,
                predicate: parse_event_predicate(condition)?,
            }))
        }
        ["aura", spell, stacks] => Ok(EventCondition::CreatureAura(AuraStackCondition {
            spell_id: parse_u32(spell)?,
            stacks: parse_u32(stacks)?,
        })),
        ["target-aura", spell, stacks] => Ok(EventCondition::TargetAura(AuraStackCondition {
            spell_id: parse_u32(spell)?,
            stacks: parse_u32(stacks)?,
        })),
        ["summoned-despawn", entry] => {
            Ok(EventCondition::OnSummonedDespawn(CreatureEntryCondition {
                creature_entry: parse_u32(entry)?,
            }))
        }
        ["summoned-death", entry] => Ok(EventCondition::OnSummonedDeath(CreatureEntryCondition {
            creature_entry: parse_u32(entry)?,
        })),
        ["missing-aura", spell, stacks] => {
            Ok(EventCondition::CreatureMissingAura(AuraStackCondition {
                spell_id: parse_u32(spell)?,
                stacks: parse_u32(stacks)?,
            }))
        }
        ["target-missing-aura", spell, stacks] => {
            Ok(EventCondition::TargetMissingAura(AuraStackCondition {
                spell_id: parse_u32(spell)?,
                stacks: parse_u32(stacks)?,
            }))
        }
        ["timer-generic", min, max] => Ok(EventCondition::TimedGeneric(window(min, max)?)),
        ["ai-event", event_name, sender] => {
            Ok(EventCondition::OnReceiveAiEvent(ReceiveAiEventCondition {
                kind: parse_ai_event(event_name)?,
                sender_entry: parse_u32(sender)?,
            }))
        }
        ["select-attacking", min, max] => Ok(EventCondition::SelectAttackingTarget(
            TargetRangeCondition {
                min_yd: parse_u32(min)?,
                max_yd: parse_u32(max)?,
            },
        )),
        ["facing", behind] => Ok(EventCondition::FacingTarget(FacingCondition {
            behind: parse_bool(behind)?,
        })),
        ["spell-hit-target", spell, school] => {
            Ok(EventCondition::OnSpellHitTarget(SpellEventCondition {
                spell_id: parse_u32(spell)?,
                school_mask: parse_u32(school)?,
            }))
        }
        ["target-not-reachable"] => Ok(EventCondition::TargetNotReachable),
        _ => Err(format!("unknown event condition: {encoded}")),
    }
}

fn parse_event_predicate(encoded: &str) -> Result<EventPredicate, String> {
    match encoded {
        "always" => Ok(EventPredicate::Always),
        "alliance" => Ok(EventPredicate::Alliance),
        "horde" => Ok(EventPredicate::Horde),
        value if value.starts_with("quest-incomplete.") => {
            nonzero_u32(&value[17..], "quest").map(EventPredicate::QuestIncomplete)
        }
        value if value.starts_with("map.") => parse_u32(&value[4..]).map(EventPredicate::Map),
        value if value.starts_with("event.") => {
            nonzero_u32(&value[6..], "event").map(EventPredicate::GameEventRunning)
        }
        value if value.starts_with("not-event.") => {
            nonzero_u32(&value[10..], "event").map(EventPredicate::GameEventNotRunning)
        }
        value if value.starts_with("condition.") => {
            nonzero_u32(&value[10..], "condition").map(EventPredicate::Condition)
        }
        value => value
            .strip_prefix("quest-taken.")
            .map(parse_u32)
            .transpose()?
            .map(|quest_entry| EventPredicate::QuestTaken(QuestTakenPredicate { quest_entry }))
            .ok_or_else(|| format!("unknown EventAI predicate: {encoded}")),
    }
}

fn parse_recurrence(encoded: &str) -> Result<RecurrencePolicy, String> {
    let fields: Vec<&str> = encoded.split(':').collect();
    match fields.as_slice() {
        ["once"] => Ok(RecurrencePolicy::Once),
        ["repeat", min, max] => Ok(RecurrencePolicy::Repeat(window(min, max)?)),
        ["repeat-event"] => Ok(RecurrencePolicy::RepeatOnEvent),
        _ => Err(format!("unknown recurrence policy: {encoded}")),
    }
}

pub(super) fn parse_spell_lists(ids: &str) -> Result<Vec<u32>, String> {
    let choices = ids
        .split('.')
        .map(parse_u32)
        .collect::<Result<Vec<_>, _>>()?;
    if choices.len() != 100 {
        return Err("spell-list needs one choice per percentile".into());
    }
    Ok(choices)
}

pub(super) fn parse_script_display(
    action: &str,
    mode: &str,
    id: &str,
) -> Result<super::ScriptDisplay, String> {
    use super::ScriptDisplayAction;
    let action = match action {
        "morph" => ScriptDisplayAction::Morph,
        "mount" => ScriptDisplayAction::Mount,
        "default-mount" => ScriptDisplayAction::DefaultMount,
        _ => return Err(format!("unknown display action: {action}")),
    };
    let id = parse_u32(id)?;
    let from_template = match mode {
        "model" => false,
        "template" if id != 0 => true,
        _ => return Err(format!("invalid display source: {mode}:{id}")),
    };
    Ok(super::ScriptDisplay {
        action,
        id,
        from_template,
    })
}

pub(super) fn parse_map_event(fields: &[&str]) -> Result<super::MapEventCommand, String> {
    let [command, a, b, c, d, w, x, y, z] = fields else {
        return Err("expected a map event command and eight operands".into());
    };
    let event = super::MapEventCommand {
        command: parse_u32(command)?,
        event_id: parse_u32(a)?,
        datalong2: parse_u32(b)?,
        datalong3: parse_u32(c)?,
        datalong4: parse_u32(d)?,
        success_condition: parse_i32(w)?,
        success_script: parse_i32(x)?,
        failure_condition: parse_i32(y)?,
        failure_script: parse_i32(z)?,
    };
    event.callbacks()?;
    Ok(event)
}

impl super::ScriptAura {
    pub(super) fn available(self, ctx: &ReducerContext) -> bool {
        ctx.db.game_spell().spell_id().find(self.spell_id).is_some()
            && crate::creatures::rest::holds_aura(ctx, self.spell_id)
    }
}

pub(super) fn parse_script_aura(spell: &str, permanent: &str) -> Result<super::ScriptAura, String> {
    Ok(super::ScriptAura {
        spell_id: nonzero_u32(spell, "aura spell")?,
        flags: match permanent.strip_prefix("flags.") {
            Some(value) => value
                .parse::<u8>()
                .ok()
                .filter(|v| *v <= 15)
                .ok_or("invalid aura flags")?,
            None => u8::from(parse_bool(permanent)?) * 8,
        },
        target: InstructionTarget::SelfActor,
    })
}

pub(super) fn parse_chase(
    victim: &str,
    offset: &str,
    angle: &str,
) -> Result<super::model::ChaseInstruction, String> {
    let motion = parse_follow(offset, angle)?;
    if motion.random_angle {
        return Err("chase requires a fixed angle".into());
    }
    Ok(super::model::ChaseInstruction {
        victim: parse_bool(victim)?,
        motion,
    })
}

pub(super) fn parse_distance(
    yards: &str,
    mana: &str,
) -> Result<super::DistancingInstruction, String> {
    Ok(super::DistancingInstruction {
        distance_yd: nonzero_u32(yards, "distance")?,
        min_mana_pct: percent(mana, "100")?.min_pct,
    })
}

/// Command 20 motion type 15: a finite non-negative offset and a finite angle or `random`.
pub(super) fn parse_follow(offset: &str, angle: &str) -> Result<super::FollowInstruction, String> {
    let offset: f32 = offset
        .parse()
        .ok()
        .filter(|yards: &f32| yards.is_finite() && *yards >= 0.0)
        .ok_or_else(|| format!("invalid follow offset: {offset}"))?;
    let (angle, random_angle) = match angle {
        "random" => (0.0, true),
        _ => (
            angle
                .parse()
                .ok()
                .filter(|angle: &f32| angle.is_finite())
                .ok_or_else(|| format!("invalid follow angle: {angle}"))?,
            false,
        ),
    };
    Ok(super::FollowInstruction {
        offset_bits: offset.to_bits(),
        angle_bits: f32::to_bits(angle),
        random_angle,
    })
}

fn object_selector(fields: &[&str]) -> Result<super::relay::RelaySubject, String> {
    let subject = super::relay::parse_subject(&fields.join(":"))?;
    if subject.is_gameobject() || subject == super::relay::RelaySubject::Selected {
        Ok(subject)
    } else {
        Err("expected a gameobject selector".into())
    }
}

pub(crate) fn parse_instruction(encoded: &str) -> Result<CreatureInstruction, String> {
    use super::model::{ExtraCreatureAction, ExtraCreatureInstruction};
    let Some(rest) = encoded.strip_prefix("as:") else {
        return parse_action(encoded);
    };
    let (selector, action) = rest
        .split_once(':')
        .ok_or("missing extra creature action")?;
    let source = parse_script_target(selector, true)?;
    if !matches!(
        source,
        InstructionTarget::CreatureSource(_) | InstructionTarget::ProvidedTarget
    ) {
        return Err("expected a creature source".into());
    }
    let action = match parse_action(action)? {
        CreatureInstruction::Presentation(CreaturePresentationInstruction::ModifyNpcFlags(
            change,
        )) => ExtraCreatureAction::NpcFlags(change),
        CreatureInstruction::Presentation(CreaturePresentationInstruction::ModifyUnitFlags(
            change,
        )) => ExtraCreatureAction::UnitFlags(change),
        CreatureInstruction::SetPhase(phase) => ExtraCreatureAction::Phase(phase),
        CreatureInstruction::Movement(MovementOperation::ReplaceIdle(
            IdleMovementIntent::Stationary,
        )) => ExtraCreatureAction::Idle,
        CreatureInstruction::Movement(
            op @ (MovementOperation::SetCombatMovement(_)
            | MovementOperation::SetHome(_)
            | MovementOperation::SetDefault(_)
            | MovementOperation::PushIdle(_)
            | MovementOperation::PushWaypoints(_)
            | MovementOperation::StartWaypoints(_)),
        ) => ExtraCreatureAction::Movement(op),
        CreatureInstruction::SetLethalDamageFloor(floor) => ExtraCreatureAction::LethalFloor(floor),
        CreatureInstruction::Speak(speech)
            if speech.target == InstructionTarget::ProvidedTarget =>
        {
            ExtraCreatureAction::Speak(speech)
        }
        CreatureInstruction::Emote(emote) if emote.target == InstructionTarget::SelfActor => {
            ExtraCreatureAction::Emote(emote.emote_id)
        }
        CreatureInstruction::SetAutoAttack(enabled) => ExtraCreatureAction::AutoAttack(enabled),
        CreatureInstruction::SetSpellList(choices) => ExtraCreatureAction::SpellList(choices),
        CreatureInstruction::InterruptCasts(spell) => ExtraCreatureAction::Interrupt(spell),
        CreatureInstruction::CombatStop(InstructionTarget::SelfActor) => {
            ExtraCreatureAction::CombatStop
        }
        _ => return Err("unsupported extra creature action".into()),
    };
    if let InstructionTarget::CreatureSource(super::relay::RelaySubject::MapEventExtraCreature(
        extra,
    )) = source
    {
        return Ok(CreatureInstruction::AsExtraCreature(
            ExtraCreatureInstruction {
                source: extra,
                action,
            },
        ));
    }
    Ok(CreatureInstruction::AsSelectedCreature(
        super::model::SelectedCreatureInstruction { source, action },
    ))
}

#[allow(clippy::too_many_lines)]
fn parse_action(encoded: &str) -> Result<CreatureInstruction, String> {
    if let Some(action) = encoded.strip_prefix("group:") {
        return super::relay::DirectGroup::parse(action).map(CreatureInstruction::CreatureGroup);
    }
    use super::relay::{GameObjectCommand, RelaySubject};
    use super::ObjectCommand;
    if let Some(action) = encoded.strip_prefix("gameobject:selected>") {
        let command = GameObjectCommand::parse(&action.split(':').collect::<Vec<_>>())?;
        if !matches!(
            command,
            GameObjectCommand::SetState(_)
                | GameObjectCommand::Despawn(_)
                | GameObjectCommand::Animate(_)
        ) {
            return Err("invalid inherited gameobject command".into());
        }
        return Ok(CreatureInstruction::Object(ObjectCommand::Selected(
            command,
        )));
    }
    if encoded == "remove-object" {
        return Ok(CreatureInstruction::Object(ObjectCommand::Remove(
            RelaySubject::Source,
        )));
    }
    if let Some(rest) = encoded.strip_prefix("object-source:") {
        let (selector, action) = rest.split_once('>').ok_or("missing object action")?;
        let selector = super::relay::parse_subject(selector)?;
        if !matches!(
            selector,
            RelaySubject::Selected
                | RelaySubject::NearbyCreature(_)
                | RelaySubject::CreatureGuid(_)
                | RelaySubject::GameObjectGuid(_)
                | RelaySubject::NearbyGameObject(_)
        ) {
            return Err("invalid object source".into());
        }
        return Ok(CreatureInstruction::Object(if action == "remove-object" {
            ObjectCommand::Remove(selector)
        } else {
            let fields = action
                .strip_prefix("summon-object:")
                .ok_or("invalid object action")?;
            ObjectCommand::Summon(super::model::SelectedObjectSummon {
                selector,
                summon: ObjectSummon::parse(&fields.split(':').collect::<Vec<_>>())?,
            })
        }));
    }
    if let Some(action) = encoded.strip_prefix("appearance:") {
        return Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::Appearance(super::relay::DirectAppearance::parse(
                action,
            )?),
        ));
    }
    if let Some(action) = encoded.strip_prefix("gameobject:") {
        return Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::GameObject(super::relay::EventAiGameObject::parse(
                action,
            )?),
        ));
    }
    let fields: Vec<&str> = encoded.split(':').collect();
    match fields.as_slice() {
        ["instance-write", target, flags, write @ ..] => {
            let flags = parse_u8(flags)?;
            if flags > 7 || flags & 1 != 0 && *target != "provided" {
                return Err("invalid instance write participant flags".into());
            }
            Ok(CreatureInstruction::InstanceWrite(
                super::model::DirectInstanceWrite {
                    target: parse_relay_target(target)?,
                    flags,
                    write: crate::encounter::script::InstanceWrite::parse(write)?,
                },
            ))
        }
        ["point-move", forced, rest @ ..] => {
            use super::relay::RelaySubject::*;
            let (target, rest) = match rest {
                ["at", selector, fields @ ..] => {
                    let target = super::relay::parse_subject(&selector.replace('.', ":"))?;
                    let valid = match target {
                        Source
                        | InstanceCreature(_)
                        | MapEventSource(_)
                        | MapEventTarget(_)
                        | MapEventExtraCreature(_) => true,
                        CreatureGuid(guid) | GameObjectGuid(guid) => guid != 0,
                        NearbyCreature(search) | NearbyGameObject(search) => {
                            search.entry != 0 && search.radius_yd != 0
                        }
                        _ => false,
                    };
                    if !valid {
                        return Err("invalid point move target".into());
                    }
                    (target, fields)
                }
                _ => (Selected, rest),
            };
            let (inform_point, fields) = match rest {
                ["move", fields @ ..] => (None, fields),
                ["move-inform", point, fields @ ..] => (Some(parse_u32(point)?), fields),
                _ => return Err("invalid point move".into()),
            };
            let movement = super::relay::RelayMove::parse(fields)?;
            if movement.forced {
                return Err("duplicate point move force flag".into());
            }
            Ok(CreatureInstruction::MoveTo(super::model::PointMove {
                coordinates: movement.coordinates,
                target,
                movement: movement.movement,
                x: movement.x.to_bits(),
                y: movement.y.to_bits(),
                z: movement.z.to_bits(),
                facing: movement.facing.map(f32::to_bits),
                travel_ms: movement.travel_ms,
                pathfinding: movement.pathfinding,
                route_options: movement.route_options,
                inform_point,
                forced: parse_bool(forced)?,
            }))
        }
        ["terminate-condition", condition, quest, flags] => Ok(
            CreatureInstruction::TerminateCondition(parse_termination(condition, quest, flags)?),
        ),
        ["speak", mode, target, ids] => {
            let broadcast_ids = ids
                .split('.')
                .map(parse_u32)
                .collect::<Result<Vec<_>, _>>()?;
            if broadcast_ids.is_empty() || broadcast_ids.contains(&0) {
                return Err("speak instruction needs nonzero broadcast ids".to_string());
            }
            Ok(CreatureInstruction::Speak(SpeakInstruction {
                mode: match *mode {
                    "say" => SpeechMode::Say,
                    "yell" => SpeechMode::Yell,
                    "emote" => SpeechMode::Emote,
                    "boss-emote" => SpeechMode::BossEmote,
                    "zone-yell" => SpeechMode::ZoneYell,
                    "zone-emote" => SpeechMode::ZoneEmote,
                    "whisper" => SpeechMode::Whisper,
                    value => return Err(format!("unknown speech mode: {value}")),
                },
                broadcast_ids,
                legacy_text: String::new(),
                target: parse_script_target(target, true)?,
            }))
        }
        ["cast", spell, target, interrupt, triggered, aura_absent, character, casting] => {
            let spell_id = parse_u32(spell)?;
            if spell_id == 0 {
                return Err("cast spell must be nonzero".to_string());
            }
            Ok(CreatureInstruction::Cast(CastInstruction {
                spell_id,
                target: parse_target(target)?,
                interrupt_previous: parse_bool(interrupt)?,
                start_mode: if parse_bool(triggered)? {
                    SpellStartMode::Triggered
                } else {
                    SpellStartMode::Direct
                },
                caster_role: SpellCasterRole::Actor,
                target_role: SpellTargetRole::Selected,
                aura_absent: parse_bool(aura_absent)?,
                character_only: parse_bool(character)?,
                target_must_be_casting: parse_bool(casting)?,
                main_spell: false,
                distance_after_start: false,
            }))
        }
        ["cast", spell, target, interrupt, start, caster, target_role, aura_absent, character, casting, main, distance, forced] =>
        {
            let spell_id = parse_u32(spell)?;
            if spell_id == 0 {
                return Err("cast spell must be nonzero".to_string());
            }
            let cast = if parse_bool(forced)? {
                CreatureInstruction::ForcedCast
            } else {
                CreatureInstruction::Cast
            };
            Ok(cast(CastInstruction {
                spell_id,
                target: match target.strip_prefix("friendly.") {
                    Some(encoded) => InstructionTarget::Friendly(super::friendly::parse(encoded)?),
                    None => parse_script_target(target, false)?,
                },
                interrupt_previous: parse_bool(interrupt)?,
                start_mode: match *start {
                    "direct" => SpellStartMode::Direct,
                    "triggered" => SpellStartMode::Triggered,
                    value => return Err(format!("unknown spell start mode: {value}")),
                },
                caster_role: match *caster {
                    "actor" => SpellCasterRole::Actor,
                    "selected" => SpellCasterRole::Selected,
                    value => return Err(format!("unknown spell caster role: {value}")),
                },
                target_role: match *target_role {
                    "selected" => SpellTargetRole::Selected,
                    "actor" => SpellTargetRole::Actor,
                    "caster" => SpellTargetRole::Caster,
                    "none" => SpellTargetRole::None,
                    "caster-area" => SpellTargetRole::CasterArea,
                    value => return Err(format!("unknown spell target role: {value}")),
                },
                aura_absent: parse_bool(aura_absent)?,
                character_only: parse_bool(character)?,
                target_must_be_casting: parse_bool(casting)?,
                main_spell: parse_bool(main)?,
                distance_after_start: parse_bool(distance)?,
            }))
        }
        ["set-variable", index, value] => Ok(CreatureInstruction::SetVariable(
            crate::saved_variable::SavedVariable {
                variable_id: parse_u32(index)?,
                value: parse_u32(value)?,
            },
        )),
        [action @ ("open-door" | "close-door"), guid, secs, selector @ ..] => {
            let timer = super::relay::RelayObjectTimer {
                gameobject_guid: parse_u64(guid)?,
                secs: parse_u32(secs)?.max(3),
            };
            let named = timer.gameobject_guid != 0;
            let command = if *action == "close-door" && selector.is_empty() && named {
                super::ObjectCommand::CloseDoor(timer)
            } else {
                let door = super::model::SelectedDoor {
                    timer,
                    selector: match selector {
                        [] if named => super::relay::RelaySubject::Selected,
                        ["source"] if named => super::relay::RelaySubject::Source,
                        _ => object_selector(selector)?,
                    },
                };
                if *action == "open-door" {
                    super::ObjectCommand::OpenDoor(door)
                } else {
                    super::ObjectCommand::CloseSelectedDoor(door)
                }
            };
            Ok(CreatureInstruction::Object(command))
        }
        ["activate-object", "use", selector @ ..] => Ok(CreatureInstruction::Object(
            super::ObjectCommand::Activate(object_selector(selector)?),
        )),
        ["reset-door-or-button", selector @ ..] => Ok(CreatureInstruction::Object(
            super::ObjectCommand::Reset(object_selector(selector)?),
        )),
        ["map-event", fields @ .., target] => {
            Ok(CreatureInstruction::MapEvent(super::MapEventInstruction {
                command: parse_map_event(fields)?,
                target: parse_script_target(target, true)?,
            }))
        }
        ["summon-object", fields @ ..] => Ok(CreatureInstruction::SummonObject(
            ObjectSummon::parse(fields)?,
        )),
        ["custom-anim", id, spawn] => Ok(CreatureInstruction::CustomAnimation(SpawnAnimation {
            id: animation_id(id)?,
            spawn: parse_u64(spawn)?,
        })),
        ["follow-escort", enabled] => Ok(CreatureInstruction::FollowEscort(parse_bool(enabled)?)),
        ["taxi-path", path, target] => {
            Ok(CreatureInstruction::TaxiPath(super::model::ScriptTaxi {
                path: nonzero_u32(path, "taxi path")?,
                target: parse_target(target)?,
            }))
        }
        ["set-pvp", enabled, target] => Ok(CreatureInstruction::SetPvp(super::model::ScriptPvp {
            enabled: parse_bool(enabled)?,
            target: parse_target(target)?,
        })),
        ["meeting-stone", area, target] => Ok(CreatureInstruction::MeetingStone(
            super::MeetingStoneInstruction {
                area: nonzero_u32(area, "meeting stone area")?,
                target: parse_target(target)?,
            },
        )),
        ["remove-item" | "add-cooldown" | "remove-cooldown" | "game-event", ..] => {
            let (operands, target) = if fields[0] == "game-event" {
                (fields.as_slice(), InstructionTarget::SelfActor)
            } else {
                let (target, operands) = fields.split_last().ok_or("missing change target")?;
                (operands, parse_script_target(target, true)?)
            };
            Ok(CreatureInstruction::Change(
                super::model::ScriptChangeInstruction {
                    change: super::relay::ScriptChange::parse(operands)?,
                    target,
                },
            ))
        }
        ["create-item", entry, count, target] => Ok(CreatureInstruction::CreateItem(
            super::CreateItemInstruction {
                item: super::relay::ScriptItem::parse(entry, count)?,
                target: parse_target(target)?,
            },
        )),
        ["play-sound", id, flags, target] => Ok(CreatureInstruction::PlaySound(
            super::PlaySoundInstruction {
                sound: super::ScriptSound {
                    sound_id: parse_u32(id)?,
                    flags: parse_u32(flags)?,
                },
                target: parse_target(target)?,
            },
        )),
        ["emote", emote, target] => Ok(CreatureInstruction::Emote(EmoteInstruction {
            emote_id: parse_u32(emote)?,
            target: parse_target(target)?,
        })),
        ["targeted-emote", emote, target] => {
            Ok(CreatureInstruction::TargetedEmote(EmoteInstruction {
                emote_id: parse_u32(emote)?,
                target: parse_target(target)?,
            }))
        }
        ["random-emote", emotes] => {
            let emote_ids = emotes
                .split('.')
                .map(parse_i32)
                .collect::<Result<Vec<_>, _>>()?;
            if !(1..=4).contains(&emote_ids.len()) {
                return Err("random-emote needs one through four choices".to_string());
            }
            Ok(CreatureInstruction::RandomEmote(RandomEmoteInstruction {
                emote_ids,
            }))
        }
        [operation @ ("assist-unit" | "add-threat"), fields @ ..] => {
            let target = match fields {
                ["map-event", id] => {
                    InstructionTarget::MapEventTarget(nonzero_u32(id, "map event")?)
                }
                [target] => parse_target(target)?,
                _ => return Err(format!("invalid {operation} target")),
            };
            Ok(if *operation == "assist-unit" {
                CreatureInstruction::AssistUnit(target)
            } else {
                CreatureInstruction::AddThreat(target)
            })
        }
        ["attack-start", target] => Ok(CreatureInstruction::AttackStart(parse_script_target(
            target, false,
        )?)),
        ["flee", text] => Ok(CreatureInstruction::FleeWithText(parse_u32(text)?)),
        ["flee"] | ["seek-assistance", "1150"] => Ok(CreatureInstruction::FleeForAssist),
        ["help", radius] => Ok(CreatureInstruction::CallForHelp(CallForHelpInstruction {
            radius_yd: parse_u32(radius)?,
        })),
        ["phase", phase] => {
            let phase = parse_u8(phase)?;
            if phase >= 32 {
                return Err(format!("phase must be below 32: {phase}"));
            }
            Ok(CreatureInstruction::SetPhase(SetPhaseInstruction { phase }))
        }
        ["phase-inc-checked", amount] => Ok(CreatureInstruction::CheckedIncrementPhase(
            IncrementPhaseInstruction {
                amount: parse_i32(amount)?,
            },
        )),
        ["phase-inc", amount] => Ok(CreatureInstruction::IncrementPhase(
            IncrementPhaseInstruction {
                amount: parse_i32(amount)?,
            },
        )),
        ["phase-random", phases] => Ok(CreatureInstruction::RandomPhase(RandomPhaseInstruction {
            phases: parse_phases(phases)?,
        })),
        ["phase-range", min, max] => Ok(CreatureInstruction::RandomPhaseRange(parse_phase_range(
            min, max,
        )?)),
        ["summon", entry, location, target] => Ok(CreatureInstruction::Summon(parse_summon(
            entry, location, target,
        )?)),
        ["summon", entry, location, "self", despawn, mode, a, b] => {
            let base = parse_summon(entry, location, "self")?;
            let summon = RuledSummonInstruction {
                creature_entry: base.creature_entry,
                summon_location_id: base.summon_location_id,
                target: base.target,
                despawn: SummonDespawn::from_name(despawn)?,
            };
            match (*mode, *despawn) {
                ("limit", "timed-or-dead") => Ok(CreatureInstruction::LimitedSummon(
                    super::model::LimitedSummon {
                        summon,
                        count: nonzero_u32(a, "summon count")?,
                        radius: nonzero_u32(b, "summon radius")?,
                    },
                )),
                ("run-script" | "script", "timed-combat-or-corpse" | "timed-or-dead") => {
                    let catalogue_version = parse_u64(b)?;
                    if catalogue_version == 0 {
                        return Err("summon needs a relay catalogue".into());
                    }
                    let script = super::model::RunningSummon {
                        summon,
                        relay_id: nonzero_u32(a, "summon relay")?,
                        catalogue_version,
                    };
                    Ok(if *mode == "run-script" {
                        CreatureInstruction::RunningSummon(script)
                    } else {
                        CreatureInstruction::ScriptedSummon(script)
                    })
                }
                _ => Err("unsupported summon options".into()),
            }
        }
        ["summon", entry, location, target, despawn] => {
            let summon = parse_summon(entry, location, target)?;
            Ok(CreatureInstruction::RuledSummon(RuledSummonInstruction {
                creature_entry: summon.creature_entry,
                summon_location_id: summon.summon_location_id,
                target: summon.target,
                despawn: SummonDespawn::from_name(despawn)?,
            }))
        }
        ["spawn-at-random-object", object, range, entry, lifetime, count, radius] => Ok(
            CreatureInstruction::RandomObjectSummon(super::model::RandomObjectSummon {
                object: super::relay::RelayNearby {
                    entry: nonzero_u32(object, "summoning object")?,
                    radius_yd: nonzero_u32(range, "object search radius")?,
                },
                entry: nonzero_u32(entry, "summon entry")?,
                lifetime_ms: parse_u32(lifetime)?,
                count: nonzero_u32(count, "summon count")?,
                radius: nonzero_u32(radius, "summon radius")?,
            }),
        ),
        ["spawn-at-actor", entry, target, lifetime] => Ok(CreatureInstruction::SpawnAtActor(
            parse_spawn_at_actor(entry, target, lifetime)?,
        )),
        ["spawn-at-actor", entry, target, lifetime, despawn] => {
            let spawn = parse_spawn_at_actor(entry, target, lifetime)?;
            Ok(CreatureInstruction::RuledSpawnAtActor(
                RuledSpawnAtActorInstruction {
                    creature_entry: spawn.creature_entry,
                    target: spawn.target,
                    lifetime_ms: spawn.lifetime_ms,
                    despawn: SummonDespawn::from_name(despawn)?,
                },
            ))
        }
        ["send-script-event", id, data, target] => Ok(CreatureInstruction::SendScriptEvent(
            super::model::ScriptEventSend {
                event: super::model::ScriptEventCondition {
                    id: parse_u32(id)?,
                    data: parse_u32(data)?,
                },
                target: parse_event_pair(target)?,
            },
        )),
        ["add-aura", spell, flags, target] => Ok(CreatureInstruction::AddAura(super::ScriptAura {
            target: parse_event_pair(target)?,
            ..parse_script_aura(spell, flags)?
        })),
        ["add-aura", spell, permanent] => Ok(CreatureInstruction::AddAura(parse_script_aura(
            spell, permanent,
        )?)),
        ["interrupt-casts", spell] => Ok(CreatureInstruction::InterruptCasts(parse_u32(spell)?)),
        ["teleport", map, x, y, z, o] => Ok(CreatureInstruction::Teleport(
            super::relay::ScriptTeleport::parse(map, [x, y, z, o])?,
        )),
        ["interrupt-casts", spell, "delayed"] => Ok(CreatureInstruction::InterruptDelayedCasts(
            parse_u32(spell)?,
        )),
        ["follow", offset, angle] => Ok(CreatureInstruction::Follow(parse_follow(offset, angle)?)),
        ["remove-all-auras"] => Ok(CreatureInstruction::RemoveAura(RemoveAuraInstruction {
            spell_id: 0,
            target: InstructionTarget::SelfActor,
        })),
        ["remove-aura", spell, target] => {
            Ok(CreatureInstruction::RemoveAura(RemoveAuraInstruction {
                spell_id: nonzero_u32(spell, "removed aura spell")?,
                target: parse_target(target)?,
            }))
        }
        ["send-script-event", id, data] => Ok(CreatureInstruction::SendScriptEvent(
            super::model::ScriptEventSend {
                target: InstructionTarget::ProvidedTarget,
                event: super::model::ScriptEventCondition {
                    id: parse_u32(id)?,
                    data: parse_u32(data)?,
                },
            },
        )),
        ["send-nearby-event", entry, radius, id, data] => {
            Ok(CreatureInstruction::SendNearbyEvent(super::NearbyEvent {
                search: super::relay::RelayNearby {
                    entry: nonzero_u32(entry, "entry")?,
                    radius_yd: nonzero_u32(radius, "radius")?,
                },
                event: super::model::ScriptEventCondition {
                    id: parse_u32(id)?,
                    data: parse_u32(data)?,
                },
            }))
        }
        ["respawn-creature", guid, even_alive] => Ok(CreatureInstruction::RespawnCreature(
            super::model::RespawnInstruction {
                spawn_guid: parse_u64(guid)?,
                even_alive: parse_bool(even_alive)?,
            },
        )),
        ["force-despawn", delay, respawn] => Ok(CreatureInstruction::DespawnAndReturn(
            super::model::ScriptDespawn {
                delay_ms: parse_u32(delay)?,
                respawn_secs: nonzero_u32(respawn, "respawn seconds")?,
            },
        )),
        ["force-despawn", delay] => {
            Ok(CreatureInstruction::ForceDespawn(ForceDespawnInstruction {
                delay_ms: parse_u32(delay)?,
            }))
        }
        ["throw-ai-event", kind, radius, target] => {
            Ok(CreatureInstruction::ThrowAiEvent(ThrowAiEventInstruction {
                kind: parse_ai_event(kind)?,
                radius_yd: parse_u32(radius)?,
                target: parse_target(target)?,
            }))
        }
        ["set-stand-state", state] => Ok(CreatureInstruction::SetStandState(
            SetStandStateInstruction {
                stand_state: parse_u8(state)?,
            },
        )),
        ["command-state", state] => Ok(CreatureInstruction::SetCommandState(
            crate::creatures::pet::ScriptPetCommand::parse(state)?,
        )),
        ["set-react-state", state] => Ok(CreatureInstruction::SetReactState(
            SetReactStateInstruction {
                state: match *state {
                    "passive" => CreatureReactState::Passive,
                    "defensive" => CreatureReactState::Defensive,
                    "aggressive" => CreatureReactState::Aggressive,
                    value => return Err(format!("unknown creature react state: {value}")),
                },
            },
        )),
        ["remove-guardians", entry] => Ok(CreatureInstruction::RemoveGuardians(
            RemoveGuardiansInstruction {
                creature_entry: parse_u32(entry)?,
            },
        )),
        ["spell-list", ids] => Ok(CreatureInstruction::SetSpellList(parse_spell_lists(ids)?)),
        ["auto-attack", enabled] => Ok(CreatureInstruction::SetAutoAttack(parse_bool(enabled)?)),
        ["combat-stop", target @ ("self" | "provided")] => {
            Ok(CreatureInstruction::CombatStop(parse_target(target)?))
        }
        ["zone-combat"] => Ok(CreatureInstruction::ZoneCombat),
        ["zone-combat-refresh"] => Ok(CreatureInstruction::ZoneCombatRefresh),
        ["sheath", state] => {
            let state = parse_u8(state)?;
            if state > 2 {
                return Err("invalid sheath state".to_string());
            }
            Ok(CreatureInstruction::SetSheath(state))
        }
        ["no-effect", "empty-text"] => Ok(CreatureInstruction::EmptyTextNoEffect),
        ["no-effect", "missing-text-template", template] => Ok(
            CreatureInstruction::MissingTextTemplateNoEffect(MissingTextTemplateNoEffect {
                template_id: nonzero_u32(template, "missing text template")?,
            }),
        ),
        ["posture", distance, angle] => Ok(CreatureInstruction::SetRangedPosture(
            RangedPostureInstruction {
                distance_yd: parse_u32(distance)?,
                angle_degrees: parse_i32(angle)?,
            },
        )),
        ["lethal-floor-percent", percent] => {
            let percent = parse_u8(percent)?;
            if percent > 100 {
                return Err("health threshold exceeds 100%".into());
            }
            Ok(CreatureInstruction::SetLethalFloorPercent(percent))
        }
        ["lethal-floor", enabled] => Ok(CreatureInstruction::SetLethalDamageFloor(
            SetLethalDamageFloorInstruction {
                enabled: match *enabled {
                    "on" => true,
                    "off" => false,
                    value => return Err(format!("unknown lethal damage floor state: {value}")),
                },
            },
        )),
        ["lethal-self-damage"] => Ok(CreatureInstruction::LethalSelfDamage),
        ["force-death"] => Ok(CreatureInstruction::ForceDeath),
        ["threat-selected", percent, target] => Ok(CreatureInstruction::ScaleSelectedThreat(
            ScaleSelectedThreatInstruction {
                percent: parse_i32(percent)?,
                target: parse_target(target)?,
            },
        )),
        ["threat-all", percent] => Ok(CreatureInstruction::ScaleAllThreat(
            ScaleAllThreatInstruction {
                percent: parse_i32(percent)?,
            },
        )),
        ["faction-until-combat-stop", faction] => Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::FactionUntilCombatStop {
                faction_template: nonzero_u32(faction, "faction")?,
            },
        )),
        ["faction-until-home", faction] => Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::FactionUntilHome {
                faction_template: nonzero_u32(faction, "faction")?,
            },
        )),
        ["restore-faction"] => Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::RestoreFaction,
        )),
        ["faction", faction_template] => {
            let faction_template = parse_u32(faction_template)?;
            if faction_template == 0 {
                return Err("faction template must be nonzero".to_string());
            }
            Ok(CreatureInstruction::Presentation(
                CreaturePresentationInstruction::SetFaction { faction_template },
            ))
        }
        ["update-creature-template", entry] => Ok(CreatureInstruction::UpdateCreatureTemplate(
            nonzero_u32(entry, "creature template")?,
        )),
        ["set-equipment", reset, main, off, ranged] => Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::SetEquipment(super::relay::RelayEquipment::parse(
                reset, main, off, ranged,
            )?),
        )),
        ["set-gossip-menu", menu] => Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::SetGossipMenu {
                menu_id: parse_u32(menu)?,
            },
        )),
        ["script-display", action, mode, id] => Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::ScriptDisplay(parse_script_display(action, mode, id)?),
        )),
        ["display-template", template_entry] => {
            let template_entry = parse_u32(template_entry)?;
            if template_entry == 0 {
                return Err("display template entry must be nonzero".to_string());
            }
            Ok(CreatureInstruction::Presentation(
                CreaturePresentationInstruction::ShowTemplateDisplay { template_entry },
            ))
        }
        ["creature-mount", mount] => Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::SetCreatureMount {
                mount: match *mount {
                    "clear" => CreaturePresentationMount::Clear,
                    "raider" => CreaturePresentationMount::Raider,
                    "kerr" => CreaturePresentationMount::Kerr,
                    "huntress" => CreaturePresentationMount::Huntress,
                    "twilight-marauder" => CreaturePresentationMount::TwilightMarauder,
                    value => return Err(format!("unknown creature mount: {value}")),
                },
            },
        )),
        ["modify-unit-flags", mask, op] => {
            let flags = parse_u32(mask)?;
            if flags & !crate::creatures::presentation::SCRIPT_UNIT_FLAGS != 0 {
                return Err("invalid script unit flags".into());
            }
            Ok(CreatureInstruction::Presentation(
                CreaturePresentationInstruction::ModifyUnitFlags(super::RelayFlagChange {
                    flags,
                    operation: super::relay::parse_flag_operation(op)?,
                }),
            ))
        }
        ["npc-flags", flags, operation] => {
            let flags = parse_u32(flags)?;
            if flags & !lyracore_shared::constants::npc_flags::SCRIPT_NPC_FLAGS != 0 {
                return Err("invalid script NPC flags".into());
            }
            let operation = match *operation {
                "add" => super::RelayFlagOperation::Add,
                "remove" => super::RelayFlagOperation::Remove,
                "toggle" => super::RelayFlagOperation::Toggle,
                _ => return Err("unknown NPC-flag operation".into()),
            };
            Ok(CreatureInstruction::Presentation(
                CreaturePresentationInstruction::ModifyNpcFlags(super::RelayFlagChange {
                    flags,
                    operation,
                }),
            ))
        }
        ["npc-flags", flags] => Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::SetNpcFlags {
                flags: match *flags {
                    "clear" => NpcFlagsProjection::Clear,
                    "gossip" => NpcFlagsProjection::Gossip,
                    "quest" => NpcFlagsProjection::QuestGiver,
                    "gossip-and-quest" => NpcFlagsProjection::GossipAndQuest,
                    value => return Err(format!("unknown NPC flag projection: {value}")),
                },
            },
        )),
        ["set-fly", enabled] => Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::SetFly(parse_bool(enabled)?),
        )),
        ["resistance", school, value] => {
            let school = parse_u8(school)?;
            if !(2..=6).contains(&school) {
                return Err("expected a school from fire through arcane".into());
            }
            Ok(CreatureInstruction::Presentation(
                CreaturePresentationInstruction::SetResistance(ScriptResistance {
                    school,
                    value: parse_i32(value)?,
                }),
            ))
        }
        ["max-mana", max] => Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::SetMaxMana(parse_u32(max)?),
        )),
        ["attack-power", ap] => Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::SetAttackPower(parse_u32(ap)?),
        )),
        ["mana", "empty"] => Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::EmptyMana,
        )),
        ["virtual-main-hand", "clear"] => Ok(CreatureInstruction::Presentation(
            CreaturePresentationInstruction::ClearVirtualMainHand,
        )),
        ["unit-flags", "set", flag] => Ok(CreatureInstruction::Presentation(match *flag {
            "not-attackable" => CreaturePresentationInstruction::SetNotAttackable,
            "immune-to-players" => CreaturePresentationInstruction::SetImmuneToPlayers,
            "immune-to-creatures" => CreaturePresentationInstruction::SetImmuneToCreatures,
            "immune-to-players-and-creatures" => {
                CreaturePresentationInstruction::SetImmuneToPlayersAndCreatures
            }
            "not-selectable" => CreaturePresentationInstruction::SetNotSelectable,
            value => return Err(format!("unknown set unit flag: {value}")),
        })),
        ["unit-flags", "clear", flag] => Ok(CreatureInstruction::Presentation(match *flag {
            "not-attackable" => CreaturePresentationInstruction::ClearNotAttackable,
            "immune-to-players" => CreaturePresentationInstruction::ClearImmuneToPlayers,
            "immune-to-creatures" => CreaturePresentationInstruction::ClearImmuneToCreatures,
            "immune-to-players-and-creatures" => {
                CreaturePresentationInstruction::ClearImmuneToPlayersAndCreatures
            }
            value => return Err(format!("unknown clear unit flag: {value}")),
        })),
        ["fail-quest", quest] => Ok(CreatureInstruction::QuestCredit(
            crate::quest::EventAiQuestCredit::FailQuest(nonzero_u32(quest, "quest")?),
        )),
        ["talk-credit", target] | ["fail-quest", _, target] => {
            let request = if fields[0] == "talk-credit" {
                crate::quest::EventAiQuestCredit::TalkCredit
            } else {
                crate::quest::EventAiQuestCredit::FailQuest(nonzero_u32(fields[1], "quest")?)
            };
            Ok(CreatureInstruction::SelectedQuestCredit(
                super::model::SelectedQuestCredit {
                    request,
                    target: parse_target(target)?,
                },
            ))
        }
        ["talk-credit"] => Ok(CreatureInstruction::QuestCredit(
            crate::quest::EventAiQuestCredit::TalkCredit,
        )),
        ["script-quest-event", quest, distance, group] => Ok(CreatureInstruction::QuestCredit(
            crate::quest::EventAiQuestCredit::ScriptEvent(crate::quest::ScriptQuestEvent {
                quest_entry: nonzero_u32(quest, "quest")?,
                distance_yd: parse_u32(distance)?,
                group: parse_bool(group)?,
            }),
        )),
        ["quest-event", quest, recipient] => Ok(CreatureInstruction::QuestCredit(
            crate::quest::EventAiQuestCredit::QuestEvent(QuestEvent {
                quest_entry: nonzero_u32(quest, "quest event quest")?,
                recipient_policy: parse_quest_credit_recipient(recipient)?,
            }),
        )),
        ["kill-credit", creature, recipient] => Ok(CreatureInstruction::QuestCredit(
            crate::quest::EventAiQuestCredit::KillCredit(KillCredit {
                creature_entry: nonzero_u32(creature, "kill credit creature")?,
                recipient_policy: parse_quest_credit_recipient(recipient)?,
            }),
        )),
        ["turn-to-target"] => Ok(CreatureInstruction::TurnTo(super::TurnTo::ProvidedTarget)),
        ["turn-to-player", radius] => Ok(CreatureInstruction::TurnTo(
            super::TurnTo::NearestPlayer(nonzero_u32(radius, "player search radius")?),
        )),
        ["face-orientation", angle] => {
            let angle = angle
                .parse::<f32>()
                .ok()
                .filter(|value| value.is_finite())
                .ok_or_else(|| format!("invalid orientation: {angle}"))?;
            Ok(CreatureInstruction::TurnTo(super::TurnTo::OrientationBits(
                angle.to_bits(),
            )))
        }
        ["distance-from-target", yards, mana] => {
            parse_distance(yards, mana).map(CreatureInstruction::DistanceFromTarget)
        }
        ["chase", victim, offset, angle] => {
            parse_chase(victim, offset, angle).map(CreatureInstruction::Chase)
        }
        ["move-home"] => Ok(CreatureInstruction::MoveHome),
        ["set-home" | "default-movement", ..] => {
            parse_home_or_default(&fields).map(CreatureInstruction::Movement)
        }
        ["push-idle" | "push-waypoints", ..] => {
            parse_push(&fields).map(CreatureInstruction::Movement)
        }
        ["start-waypoints", rest @ ..] => Ok(CreatureInstruction::Movement(
            MovementOperation::StartWaypoints(parse_waypoints(rest)?),
        )),
        ["idle", "stationary"] => Ok(CreatureInstruction::Movement(
            MovementOperation::ReplaceIdle(IdleMovementIntent::Stationary),
        )),
        ["idle", "random-home", radius] => Ok(CreatureInstruction::Movement(
            MovementOperation::ReplaceIdle(IdleMovementIntent::RandomAroundHomePosition(
                RandomMovementIntent {
                    radius_yd: parse_u32(radius)?,
                },
            )),
        )),
        ["idle", "random-current", radius] => Ok(CreatureInstruction::Movement(
            MovementOperation::ReplaceIdle(IdleMovementIntent::RandomAroundCurrentPosition(
                RandomMovementIntent {
                    radius_yd: parse_u32(radius)?,
                },
            )),
        )),
        ["idle", "patrol", path] => Ok(CreatureInstruction::Movement(
            MovementOperation::ReplaceIdle(IdleMovementIntent::Patrol(PatrolIntent {
                path_id: parse_u32(path)?,
            })),
        )),
        ["patrol-paused", paused] => Ok(CreatureInstruction::Movement(
            MovementOperation::SetPatrolPaused(PatrolPause {
                paused: parse_bool(paused)?,
            }),
        )),
        ["combat-movement", enabled] => Ok(CreatureInstruction::Movement(
            MovementOperation::SetCombatMovement(MovementSwitch {
                enabled: parse_bool(enabled)?,
            }),
        )),
        ["ranged-mode", mode, distance] => Ok(CreatureInstruction::Movement(
            MovementOperation::SetRangedMode(RangedModeInstruction {
                mode: match *mode {
                    "none" => RangedMode::None,
                    "full-caster" => RangedMode::FullCaster,
                    "proximity" => RangedMode::Proximity,
                    "no-melee" => RangedMode::NoMelee,
                    "distancer" => RangedMode::Distancer,
                    value => return Err(format!("unknown ranged mode: {value}")),
                },
                distance_yd: parse_u32(distance)?,
            }),
        )),
        ["facing", target, reset] => Ok(CreatureInstruction::SetFacing(FacingInstruction {
            target: parse_target(target)?,
            reset: parse_bool(reset)?,
        })),
        ["walking", mode] => Ok(CreatureInstruction::Movement(
            MovementOperation::SetWalking(match *mode {
                "run-default" => WalkingMode::RunByDefault,
                "walk-default" => WalkingMode::WalkByDefault,
                "run-chase" => WalkingMode::RunWhileChasing,
                "walk-chase" => WalkingMode::WalkWhileChasing,
                value => return Err(format!("unknown walking mode: {value}")),
            }),
        )),
        ["immobilized", enabled, combat_only] => Ok(CreatureInstruction::Movement(
            MovementOperation::SetImmobilized(ImmobilizationInstruction {
                enabled: parse_bool(enabled)?,
                combat_only: parse_bool(combat_only)?,
            }),
        )),
        ["follow-movement", enabled] => Ok(CreatureInstruction::Movement(
            MovementOperation::SetFollowMovement(MovementSwitch {
                enabled: parse_bool(enabled)?,
            }),
        )),
        ["evade", combat_only] => Ok(CreatureInstruction::Movement(MovementOperation::Evade(
            EvadeInstruction {
                combat_only: parse_bool(combat_only)?,
            },
        ))),
        ["notify-encounter", binding, signal] => Ok(CreatureInstruction::NotifyEncounter(
            NotifyEncounterInstruction {
                binding: parse_encounter_binding(binding)?,
                signal: parse_encounter_signal(signal)?,
            },
        )),
        ["start-for-all", id, kind, entry, radius, target, catalogue] => {
            let catalogue_version = parse_u64(catalogue)?;
            if catalogue_version == 0 {
                return Err("start-for-all needs a nonzero catalogue version".into());
            }
            Ok(CreatureInstruction::StartForAll(
                super::model::DirectStartForAll {
                    command: super::relay::StartForAll::parse(id, kind, entry, radius)?,
                    target: parse_relay_target(target)?,
                    catalogue_version,
                },
            ))
        }
        [kind @ ("start-relay" | "start-script"), relays, target, catalogue] => {
            let relay_ids = relays
                .split('.')
                .map(parse_u32)
                .collect::<Result<Vec<_>, _>>()?;
            if relay_ids.is_empty()
                || (*kind == "start-relay" && relay_ids.contains(&0))
                || (*kind == "start-script" && relay_ids.len() > 100)
            {
                return Err("start-relay needs nonzero definition ids".to_string());
            }
            let catalogue_version = parse_u64(catalogue)?;
            if catalogue_version == 0 {
                return Err("start-relay needs a nonzero catalogue version".to_string());
            }
            let target = parse_relay_target(target)?;
            Ok(CreatureInstruction::StartRelay(StartRelayInstruction {
                relay_ids,
                target,
                catalogue_version,
            }))
        }
        _ => Err(format!("unknown creature instruction: {encoded}")),
    }
}

fn parse_quest_credit_recipient(value: &str) -> Result<QuestCreditRecipientPolicy, String> {
    match value {
        "selected-character" => Ok(QuestCreditRecipientPolicy::SelectedCharacter),
        "invoker-beneficiary" => Ok(QuestCreditRecipientPolicy::InvokerBeneficiary),
        "tap-group" => Ok(QuestCreditRecipientPolicy::TapGroup),
        "eligible-group" => Ok(QuestCreditRecipientPolicy::EligibleGroup),
        _ => Err(format!("unknown quest credit recipient: {value}")),
    }
}

fn parse_summon(entry: &str, location: &str, target: &str) -> Result<SummonInstruction, String> {
    let creature_entry = parse_u32(entry)?;
    let summon_location_id = parse_u32(location)?;
    if creature_entry == 0 || summon_location_id == 0 {
        return Err("summon entry and location must be nonzero".to_string());
    }
    Ok(SummonInstruction {
        creature_entry,
        summon_location_id,
        target: parse_target(target)?,
    })
}

fn parse_spawn_at_actor(
    entry: &str,
    target: &str,
    lifetime: &str,
) -> Result<SpawnAtActorInstruction, String> {
    Ok(SpawnAtActorInstruction {
        creature_entry: nonzero_u32(entry, "spawn creature entry")?,
        target: parse_script_target(target, false)?,
        lifetime_ms: parse_u32(lifetime)?,
    })
}

pub(super) fn parse_termination(
    condition: &str,
    quest: &str,
    flags: &str,
) -> Result<super::model::TerminateCondition, String> {
    Ok(super::model::TerminateCondition {
        condition_id: nonzero_u32(condition, "condition")?,
        fail_quest: parse_u32(quest)?,
        when_false: parse_bool(flags)?,
    })
}

pub(super) fn nonzero_u32(value: &str, label: &str) -> Result<u32, String> {
    let value = parse_u32(value)?;
    if value == 0 {
        return Err(format!("{label} must be nonzero"));
    }
    Ok(value)
}

fn parse_encounter_binding(value: &str) -> Result<crate::encounter::EncounterBinding, String> {
    use crate::encounter::EncounterBinding::*;
    match value {
        "blackfathom-deeps-shrine-four" => Ok(BlackfathomDeepsShrineFour),
        "sunken-temple-jammalan" => Ok(SunkenTempleJammalan),
        "sunken-temple-eranikus" => Ok(SunkenTempleEranikus),
        "scholomance-gandling" => Ok(ScholomanceGandling),
        "scholomance-kirtonos" => Ok(ScholomanceKirtonos),
        "sunken-temple-protectors" => Ok(SunkenTempleProtectors),
        "blackrock-depths-flamelash" => Ok(BlackrockDepthsFlamelash),
        "blackrock-depths-bar-patrons" => Ok(BlackrockDepthsBarPatrons),
        "blackrock-spire-drakkisath" => Ok(BlackrockSpireDrakkisath),
        "stratholme-ramstein" => Ok(StratholmeRamstein),
        "molten-core-magmadar" => Ok(MoltenCoreMagmadar),
        "blackwing-lair-razorgore" => Ok(BlackwingLairRazorgore),
        "maraudon-larva-spewer" => Ok(MaraudonLarvaSpewer),
        "dire-maul-kreeg" => Ok(DireMaulKreeg),
        "razorfen-downs-gong" => Ok(RazorfenDownsGong),
        "blackfathom-deeps-kelris" => Ok(BlackfathomDeepsKelris),
        "blackrock-depths-lyceum" => Ok(BlackrockDepthsLyceum),
        "blackrock-depths-tomb-of-seven" => Ok(BlackrockDepthsTombOfSeven),
        "dire-maul-alzzin" => Ok(DireMaulAlzzin),
        "razorfen-kraul-ward-keepers" => Ok(RazorfenKraulWardKeepers),
        "shadowfang-keep-rethilgore" => Ok(ShadowfangKeepRethilgore),
        "shadowfang-keep-fenrus" => Ok(ShadowfangKeepFenrus),
        "shadowfang-keep-nandos" => Ok(ShadowfangKeepNandos),
        "shadowfang-keep-intro" => Ok(ShadowfangKeepIntro),
        "shadowfang-keep-courtyard" => Ok(ShadowfangKeepCourtyard),
        "shadowfang-keep-voidwalker" => Ok(ShadowfangKeepVoidwalker),
        "sunken-temple-avatar" => Ok(SunkenTempleAvatar),
        "wailing-caverns-anacondra" => Ok(WailingCavernsAnacondra),
        "wailing-caverns-cobrahn" => Ok(WailingCavernsCobrahn),
        "wailing-caverns-pythas" => Ok(WailingCavernsPythas),
        "wailing-caverns-serpentis" => Ok(WailingCavernsSerpentis),
        "wailing-caverns-mutanus" => Ok(WailingCavernsMutanus),
        "zul-gurub-thekal" => Ok(ZulGurubThekal),
        "zul-gurub-death-time" => Ok(ZulGurubDeathTime),
        "zul-gurub-rez-time" => Ok(ZulGurubRezTime),
        "ruins-of-ahnqiraj-andorov" => Ok(RuinsOfAhnQirajAndorov),
        "stratholme-baron" => Ok(StratholmeBaron),
        "stratholme-aurius" => Ok(StratholmeAurius),
        "scarlet-monastery-mograine" => Ok(ScarletMonasteryMograine),
        "zul-farrak-zumrah" => Ok(ZulFarrakZumrah),
        "zul-farrak-antusul" => Ok(ZulFarrakAntusul),
        "zul-gurub-ohgan" => Ok(ZulGurubOhgan),
        "ruins-of-ahnqiraj-rajaxx" => Ok(RuinsOfAhnQirajRajaxx),
        _ => Err(format!("unknown encounter binding: {value}")),
    }
}

fn parse_encounter_signal(value: &str) -> Result<crate::encounter::EncounterSignal, String> {
    use crate::encounter::EncounterSignal::*;
    match value {
        "mograine-fell" => Ok(MograineFell),
        "approach-mograine" => Ok(ApproachMograine),
        "mograine-revived" => Ok(MograineRevived),
        "special" => Ok(Special),
        "record-time" => Ok(RecordTime),
        "reset" => Ok(Reset),
        "begin" => Ok(Begin),
        "fail" => Ok(Fail),
        "complete" => Ok(Complete),
        "break-alzzin-crumble-wall" => Ok(BreakAlzzinCrumbleWall),
        "interrupt-avatar-suppression" => Ok(InterruptAvatarSuppression),
        "send-mandokir-downstairs" => Ok(SendMandokirDownstairs),
        _ => Err(format!("unknown encounter signal: {value}")),
    }
}

fn parse_relay_target(target: &str) -> Result<InstructionTarget, String> {
    if let Some(spawn) = target.strip_prefix("gameobject-guid.") {
        let guid = parse_u64(spawn)?;
        if !crate::gameobject::is_gameobject_guid(guid) {
            return Err("expected a GameObject spawn GUID".into());
        }
        return Ok(InstructionTarget::GameObjectTarget(guid));
    }
    if let Some(params) = target.strip_prefix("nearby-source.") {
        let (entry, radius) = params
            .split_once('.')
            .ok_or("missing relay search radius")?;
        Ok(InstructionTarget::NearbyRelaySource(
            super::relay::RelayNearby {
                entry: nonzero_u32(entry, "relay source entry")?,
                radius_yd: nonzero_u32(radius, "relay search radius")?,
            },
        ))
    } else {
        parse_script_target(target, true)
    }
}

fn parse_event_pair(value: &str) -> Result<InstructionTarget, String> {
    use super::relay::RelaySubject::Selected;
    match value {
        "source.provided" => Ok(InstructionTarget::CreatureSource(Selected)),
        "self.provided" => Ok(InstructionTarget::CreatureSelf(Selected)),
        _ => parse_script_target(value, true),
    }
}

fn parse_script_target(value: &str, allow_swap: bool) -> Result<InstructionTarget, String> {
    use super::relay::{parse_subject, RelaySubject};
    let Some((role @ ("target" | "source" | "self"), encoded)) = value.split_once('.') else {
        return parse_target(value);
    };
    let subject = parse_subject(&encoded.replace('.', ":"))?;
    let valid = match subject {
        RelaySubject::CreatureGuid(guid) => guid != 0,
        RelaySubject::NearbyCreature(search) => search.entry != 0 && search.radius_yd != 0,
        RelaySubject::MapEventExtraCreature(_) => true,
        _ => false,
    };
    if !valid {
        return Err(format!("invalid creature selector: {value}"));
    }
    match role {
        "target" => Ok(InstructionTarget::CreatureTarget(subject)),
        "source" if allow_swap => Ok(InstructionTarget::CreatureSource(subject)),
        "self" if allow_swap => Ok(InstructionTarget::CreatureSelf(subject)),
        _ => Err(format!("unsupported creature swap: {value}")),
    }
}

pub(super) fn parse_target(value: &str) -> Result<InstructionTarget, String> {
    use super::model::{ThreatOrder, ThreatSelection};
    use lyracore_shared::creature_spell_list::select_flag;
    if let Some(radius) = value.strip_prefix("nearest-hostile-player.") {
        return Ok(InstructionTarget::NearestHostilePlayer(parse_u32(radius)?));
    }
    let (name, param) = value.split_once('.').unwrap_or((value, "0"));
    let order = match name {
        "second-threat" => Some(ThreatOrder::Second),
        "last-threat" => Some(ThreatOrder::Last),
        "random-threat" => Some(ThreatOrder::Random),
        "random-threat-except-highest" => Some(ThreatOrder::RandomExceptHighest),
        "nearest-threat" => Some(ThreatOrder::Nearest),
        "farthest-hostile" => Some(ThreatOrder::Farthest),
        _ => None,
    };
    if let Some(order) = order {
        let flags = parse_u32(param)?;
        if flags & !select_flag::ALL != 0 {
            return Err(format!("invalid threat flags: {flags}"));
        }
        return Ok(InstructionTarget::Threat(ThreatSelection { order, flags }));
    }
    if let Some(id) = value.strip_prefix("map-event-source.") {
        return Ok(InstructionTarget::MapEventSource(nonzero_u32(
            id,
            "map event",
        )?));
    }
    if let Some(id) = value.strip_prefix("map-event-target.") {
        return Ok(InstructionTarget::MapEventTarget(nonzero_u32(
            id,
            "map event",
        )?));
    }
    match value {
        "opponent" => Ok(InstructionTarget::CurrentOpponent),
        "provided" => Ok(InstructionTarget::ProvidedTarget),
        "self" => Ok(InstructionTarget::SelfActor),
        "highest-threat" => Ok(InstructionTarget::HighestThreat),
        "owner-or-self" => Ok(InstructionTarget::OwnerOrSelf),
        "owner" => Ok(InstructionTarget::Owner),
        "invoker" => Ok(InstructionTarget::Invoker),
        "beneficiary" => Ok(InstructionTarget::Beneficiary),
        "ai-sender" => Ok(InstructionTarget::AiSender),
        "spawner" => Ok(InstructionTarget::Spawner),
        "event-subject" => Ok(InstructionTarget::EventSubject),
        "highest-threat-character" => Ok(InstructionTarget::HighestThreatCharacter),
        "random-threat-character" => Ok(InstructionTarget::RandomThreatCharacter),
        "random-threat-character-except-highest" => {
            Ok(InstructionTarget::RandomThreatCharacterExceptHighest)
        }
        "no-explicit-spell-target" => Ok(InstructionTarget::NoExplicitSpellTarget),
        "random-hostile-mana-user" => Ok(InstructionTarget::RandomHostileManaUser),
        "eligible-caster-area" => Ok(InstructionTarget::EligibleCasterArea),
        _ => Err(format!("unknown instruction target: {value}")),
    }
}

fn window(min: &str, max: &str) -> Result<TimeWindow, String> {
    let min_ms = parse_u32(min)?;
    let max_ms = parse_u32(max)?;
    if min_ms > max_ms {
        return Err(format!("invalid time window: {min_ms}..{max_ms}"));
    }
    Ok(TimeWindow { min_ms, max_ms })
}

fn percent(min: &str, max: &str) -> Result<PercentageCondition, String> {
    let min_pct = parse_u8(min)?;
    let max_pct = parse_u8(max)?;
    if min_pct > max_pct || max_pct > 100 {
        return Err(format!("invalid percentage window: {min_pct}..={max_pct}"));
    }
    Ok(PercentageCondition { min_pct, max_pct })
}

fn parse_ai_event(value: &str) -> Result<AiEventKind, String> {
    match value {
        "just-died" => Ok(AiEventKind::JustDied),
        "critical-health" => Ok(AiEventKind::CriticalHealth),
        "lost-health" => Ok(AiEventKind::LostHealth),
        "lost-some-health" => Ok(AiEventKind::LostSomeHealth),
        "got-full-health" => Ok(AiEventKind::GotFullHealth),
        "custom-a" => Ok(AiEventKind::CustomA),
        "custom-b" => Ok(AiEventKind::CustomB),
        "crowd-controlled" => Ok(AiEventKind::CrowdControlled),
        "custom-c" => Ok(AiEventKind::CustomC),
        "custom-d" => Ok(AiEventKind::CustomD),
        "custom-e" => Ok(AiEventKind::CustomE),
        "custom-f" => Ok(AiEventKind::CustomF),
        _ => Err(format!("unknown AI event: {value}")),
    }
}

pub(super) fn parse_home_or_default(fields: &[&str]) -> Result<MovementOperation, String> {
    use super::{DefaultMovement, HomePose, HomePosition};

    let bits = |s: &str| {
        s.parse::<f32>()
            .ok()
            .filter(|n| n.is_finite())
            .map(f32::to_bits)
            .ok_or_else(|| format!("invalid home coordinate: {s}"))
    };
    match fields {
        ["set-home", "current"] => Ok(MovementOperation::SetHome(HomePosition::Current)),
        ["set-home", "reset"] => Ok(MovementOperation::SetHome(HomePosition::Reset)),
        ["set-home", x, y, z, facing] => Ok(MovementOperation::SetHome(HomePosition::Provided(
            HomePose {
                x: bits(x)?,
                y: bits(y)?,
                z: bits(z)?,
                facing: bits(facing)?,
            },
        ))),
        ["default-movement", replace, motion @ ..] => {
            let idle = match motion {
                ["stationary"] => IdleMovementIntent::Stationary,
                ["random", radius] => {
                    IdleMovementIntent::RandomAroundHomePosition(RandomMovementIntent {
                        radius_yd: parse_u32(radius)?,
                    })
                }
                ["patrol"] => IdleMovementIntent::Patrol(PatrolIntent { path_id: 0 }),
                _ => return Err("invalid default movement".into()),
            };
            Ok(MovementOperation::SetDefault(DefaultMovement {
                idle,
                always_replace: parse_bool(replace)?,
            }))
        }
        _ => Err("invalid home position".into()),
    }
}

pub(super) fn parse_push(fields: &[&str]) -> Result<MovementOperation, String> {
    let idle = match fields {
        ["push-waypoints", rest @ ..] => {
            return parse_waypoints(rest).map(MovementOperation::PushWaypoints)
        }
        ["push-idle", "stationary"] => IdleMovementIntent::Stationary,
        ["push-idle", "random-home", radius] => {
            IdleMovementIntent::RandomAroundHomePosition(RandomMovementIntent {
                radius_yd: parse_u32(radius)?,
            })
        }
        ["push-idle", "random-current", radius] => {
            IdleMovementIntent::RandomAroundCurrentPosition(RandomMovementIntent {
                radius_yd: parse_u32(radius)?,
            })
        }
        _ => return Err("invalid movement generator".into()),
    };
    Ok(MovementOperation::PushIdle(idle))
}

pub(super) fn parse_waypoints(fields: &[&str]) -> Result<super::model::StartWaypoints, String> {
    let [origin, point, delay, repeat, guid, entry] = fields else {
        return Err("expected six waypoint arguments".into());
    };
    let origin = parse_u8(origin)?;
    if origin > 3 {
        return Err("invalid waypoint origin".into());
    }
    Ok(super::model::StartWaypoints {
        origin,
        point: parse_u32(point)?,
        delay_ms: parse_u32(delay)?,
        repeat: parse_bool(repeat)?,
        guid: parse_u32(guid)?,
        entry: parse_u32(entry)?,
    })
}

fn parse_bool(value: &str) -> Result<bool, String> {
    match value {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(format!("boolean must be 0 or 1: {value}")),
    }
}

pub(super) fn parse_u64(value: &str) -> Result<u64, String> {
    value.parse().map_err(|_| format!("invalid u64: {value}"))
}

pub(super) fn parse_u32(value: &str) -> Result<u32, String> {
    value.parse().map_err(|_| format!("invalid u32: {value}"))
}

pub(super) fn parse_u8(value: &str) -> Result<u8, String> {
    value.parse().map_err(|_| format!("invalid u8: {value}"))
}

pub(super) fn parse_i32(value: &str) -> Result<i32, String> {
    value.parse().map_err(|_| format!("invalid i32: {value}"))
}

pub(super) fn parse_phases(phases: &str) -> Result<Vec<u8>, String> {
    let phases = phases
        .split('.')
        .map(parse_u8)
        .collect::<Result<Vec<_>, _>>()?;
    if phases.is_empty() || phases.iter().any(|phase| *phase >= 32) {
        return Err("random phases must be nonempty and below 32".to_string());
    }
    Ok(phases)
}

pub(super) fn parse_phase_range(
    min: &str,
    max: &str,
) -> Result<RandomPhaseRangeInstruction, String> {
    let min_phase = parse_u8(min)?;
    let max_phase = parse_u8(max)?;
    if min_phase >= max_phase || max_phase >= 32 {
        return Err(format!(
            "invalid random phase range: {min_phase}..={max_phase}"
        ));
    }
    Ok(RandomPhaseRangeInstruction {
        min_phase,
        max_phase,
    })
}

#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_stage_eventai_revision_fixture(
    ctx: &ReducerContext,
    creature_guid: u64,
    target_guid: u64,
    packed: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    load_definition_batch(ctx, &packed, true)?;

    let entities = ctx.db.game_world_entity();
    entities
        .guid()
        .find(creature_guid)
        .ok_or_else(|| format!("fixture creature does not exist: {creature_guid}"))?;
    let mut target = entities
        .guid()
        .find(target_guid)
        .ok_or_else(|| format!("fixture target does not exist: {target_guid}"))?;
    target.health = 100_000;
    target.max_health = 100_000;
    target.update(ctx);

    let fights = ctx.db.game_melee_attack();
    if let Some(mut fight) = fights.attacker_guid().find(creature_guid) {
        fight.target_guid = target_guid;
        fight.last_swing_ms = 0;
        fight.last_offhand_swing_ms = 0;
        fight.rout_ends_ms = 0;
        fight.rout_remaining_ms = None;
        fight.rout_resume_ms = 0;
        fight.pursuit_ends_ms = 0;
        crate::MeleeAttack::update(ctx, fight);
    } else {
        crate::MeleeAttack::insert(
            ctx,
            crate::MeleeAttack {
                attacker_guid: creature_guid,
                target_guid,
                last_swing_ms: 0,
                ranged_spell_id: 0,
                last_offhand_swing_ms: 0,
                rout_ends_ms: 0,
                rout_remaining_ms: None,
                rout_resume_ms: 0,
                pursuit_ends_ms: 0,
                leash_x: 0.0,
                leash_y: 0.0,
                swing_error: 0,
                swing_check_ms: 0,
                swing_interval_ms: 0,
                offhand_swing_interval_ms: 0,
                unreachable_since_ms: 0,
                chase_failed: false,
                chase_sample: None,
            },
        );
    }
    Ok(())
}

#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_verify_eventai_revision_fixture(
    ctx: &ReducerContext,
    creature_guid: u64,
    source_rule_id: u64,
    expect_rule_state: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let definition = super::combat::definition_for(ctx, creature_guid);
    let [rule] = definition.rules.as_slice() else {
        return Err(format!(
            "fixture needs one effective rule, got {}",
            definition.rules.len()
        ));
    };
    if rule.source_rule_id != source_rule_id {
        return Err(format!(
            "fixture source rule mismatch: actual={} expected={source_rule_id}",
            rule.source_rule_id
        ));
    }

    let state = ctx
        .db
        .game_creature_ai_state()
        .creature_guid()
        .find(creature_guid)
        .ok_or_else(|| "scheduled visit has not created creature state".to_string())?;
    if state.definition_revision != definition.revision.value {
        return Err(format!(
            "state revision has not adopted the definition: state={} definition={}",
            state.definition_revision, definition.revision.value
        ));
    }

    let rule_states = ctx
        .db
        .game_creature_ai_rule_state()
        .by_creature()
        .filter(&creature_guid)
        .collect::<Vec<_>>();
    if expect_rule_state {
        if rule.instructions.len() != 4
            || !matches!(rule.event, EventCondition::CreatureHealth(_))
            || state.phase != 3
            || !state.ranged_posture_active
        {
            return Err("the scheduled four-instruction rule has not completed".to_string());
        }
        let [rule_state] = rule_states.as_slice() else {
            return Err(format!(
                "fixture needs one durable Rule State, got {}",
                rule_states.len()
            ));
        };
        let now_ms = crate::time::now_ms(ctx);
        if rule_state.source_rule_id != source_rule_id
            || rule_state.consumed
            || rule_state.next_eligible_ms <= now_ms.saturating_add(50_000)
        {
            return Err("the recurring Rule State did not survive its scheduled calls".to_string());
        }
    } else if !matches!(rule.event, EventCondition::OnAggro)
        || rule.instructions.len() != 1
        || state.phase != 0
        || state.ranged_posture_active
        || state.ranged_distance != 0.0
        || state.ranged_angle != 0.0
        || !rule_states.is_empty()
    {
        return Err("revision cleanup is not complete or replayed the aggro edge".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swapped_dismount_preserves_abort_and_source_selection() {
        use crate::creatures::eventai::relay::{AppearanceAction, RelaySubject};
        let CreatureInstruction::Presentation(CreaturePresentationInstruction::Appearance(step)) =
            parse_instruction("appearance:1:optional-selected>source/script-display:mount:model:0")
                .unwrap()
        else {
            panic!("expected a targeted mount command");
        };
        assert!(step.abort);
        assert_eq!(step.participants.source, RelaySubject::OptionalSelected);
        assert_eq!(step.participants.target, RelaySubject::Source);
        assert!(matches!(
            step.action,
            AppearanceAction::Display(crate::creatures::eventai::ScriptDisplay { id: 0, .. })
        ));
        assert_eq!(step.action.unit(0, 1, |id| (id != 0).then_some(id)), None);
    }

    #[test]
    fn saved_variable_operands_are_unsigned_and_allow_zero() {
        assert_eq!(
            parse_instruction("set-variable:0:4294967295").unwrap(),
            CreatureInstruction::SetVariable(crate::saved_variable::SavedVariable {
                variable_id: 0,
                value: u32::MAX,
            })
        );
        assert!(parse_instruction("set-variable:0:-1").is_err());
        assert!(parse_instruction("set-variable:1").is_err());
    }

    #[test]
    fn inherited_actions_require_the_provided_object_and_validate_operands() {
        use super::super::{
            relay::{GameObjectCommand, RelaySubject},
            ObjectCommand,
        };
        assert_eq!(
            parse_instruction("gameobject:selected>set-go-state:2"),
            Ok(CreatureInstruction::Object(ObjectCommand::Selected(
                GameObjectCommand::SetState(2)
            )))
        );
        assert_eq!(
            parse_instruction("object-source:gameobject-guid:55>remove-object"),
            Ok(CreatureInstruction::Object(ObjectCommand::Remove(
                RelaySubject::GameObjectGuid(55)
            )))
        );
        for action in [
            "gameobject:selected>despawn-go:0:5",
            "gameobject:selected>custom-anim:3",
            "object-source:selected>summon-object:141980:30:0:0:0:0",
            "remove-object",
        ] {
            assert!(matches!(
                parse_instruction(action),
                Ok(CreatureInstruction::Object(_))
            ));
        }
        for invalid in [
            "gameobject:selected>custom-anim:4",
            "gameobject:selected>load-gameobject:55",
            "object-source:selected>summon-object:0:30:0:0:0:0",
            "object-source:selected>set-go-state:1",
        ] {
            assert!(parse_instruction(invalid).is_err());
        }
    }

    #[test]
    fn object_commands_accept_named_and_inherited_objects() {
        use crate::creatures::eventai::{
            relay::{RelayNearby, RelayObjectTimer, RelaySubject},
            ObjectCommand,
        };
        for (wire, command) in [
            (
                "open-door:0:1:selected",
                ObjectCommand::OpenDoor(super::super::model::SelectedDoor {
                    timer: RelayObjectTimer {
                        gameobject_guid: 0,
                        secs: 3,
                    },
                    selector: RelaySubject::Selected,
                }),
            ),
            (
                "close-door:55:1",
                ObjectCommand::CloseDoor(RelayObjectTimer {
                    gameobject_guid: 55,
                    secs: 3,
                }),
            ),
            (
                "close-door:0:1:selected",
                ObjectCommand::CloseSelectedDoor(super::super::model::SelectedDoor {
                    timer: RelayObjectTimer {
                        gameobject_guid: 0,
                        secs: 3,
                    },
                    selector: RelaySubject::Selected,
                }),
            ),
            (
                "activate-object:use:selected",
                ObjectCommand::Activate(RelaySubject::Selected),
            ),
            (
                "activate-object:use:gameobject-guid:55",
                ObjectCommand::Activate(RelaySubject::GameObjectGuid(55)),
            ),
            (
                "reset-door-or-button:nearby-gameobject:170353:10",
                ObjectCommand::Reset(RelaySubject::NearbyGameObject(RelayNearby {
                    entry: 170353,
                    radius_yd: 10,
                })),
            ),
        ] {
            assert_eq!(
                parse_instruction(wire),
                Ok(CreatureInstruction::Object(command))
            );
        }
        assert!(parse_instruction("open-door:0:1").is_err());
        assert!(parse_instruction("close-door:0:1").is_err());
        assert!(parse_instruction("reset-door-or-button:selected").is_ok());
        assert!(parse_instruction("activate-object:use:source").is_err());
        assert!(parse_instruction("reset-door-or-button:creature-guid:55").is_err());
    }

    #[test]
    fn movement_options_stay_on_the_move_in_a_multi_instruction_rule() {
        let rule = parse_rule(
            "17,aggro,100,1,once,all,ordinary,point-move:1:move-inform:7:run:1:2:3:none:500:path.fly.force.gentle.line+flee",
        ).unwrap();
        let [CreatureInstruction::MoveTo(step), _] = rule.instructions.as_slice() else {
            panic!("expected one move followed by flee");
        };
        assert_eq!(step.route_options, 0x1c8);
    }

    #[test]
    fn direct_movement_preserves_the_point_and_validates_swapped_actors() {
        let CreatureInstruction::MoveTo(step) =
            parse_instruction("point-move:1:move-inform:7:run:1:2:3:none:500:path").unwrap()
        else {
            panic!("expected a point move");
        };
        assert_eq!(
            [step.x, step.y, step.z].map(f32::from_bits),
            [1.0, 2.0, 3.0]
        );
        assert_eq!(step.inform_point, Some(7));
        assert!(step.forced && step.pathfinding);
        assert_eq!(step.travel_ms, 500);
        assert!(parse_instruction(
            "point-move:1:at:creature-guid.0:move:around:run:2:0:0:none:0:path"
        )
        .is_err());
        let CreatureInstruction::MoveTo(step) = parse_instruction(
            "point-move:1:at:nearby-gameobject.152620.80:move-inform:1:around:run:2:0:0:none:0:path"
        ).unwrap() else { panic!("expected a point move") };
        assert_eq!(
            step.target,
            crate::creatures::eventai::relay::RelaySubject::NearbyGameObject(
                crate::creatures::eventai::relay::RelayNearby {
                    entry: 152620,
                    radius_yd: 80
                }
            )
        );
        assert_eq!(step.inform_point, Some(1));
        assert!(step.forced && step.pathfinding);
        for wire in [
            "as:provided:speak:say:provided:6532",
            "as:provided:combat-movement:1",
            "as:provided:lethal-floor:off",
            "as:source.nearby-creature.14871.30:npc-flags:2:add",
            "as:source.creature-guid.42:start-waypoints:3:0:0:0:0:4251",
            "as:source.nearby-creature.5480.5:emote:1:self",
        ] {
            assert!(
                matches!(
                    parse_instruction(wire),
                    Ok(CreatureInstruction::AsSelectedCreature(_))
                ),
                "{wire}"
            );
        }
        assert!(parse_instruction("as:provided:spell-list:1").is_err());
        assert!(parse_instruction("as:source.creature-guid.0:set-home:current").is_err());
    }

    #[test]
    fn extra_creature_actions_require_a_valid_source_and_preserve_cast_roles() {
        for action in [
            "phase:1",
            "auto-attack:0",
            "idle:stationary",
            "combat-stop:self",
            "modify-unit-flags:131584:add",
            "interrupt-casts:0",
        ] {
            let wire = format!("as:source.map-event-extra-creature.5944.1840:{action}");
            assert!(matches!(
                parse_instruction(&wire),
                Ok(CreatureInstruction::AsExtraCreature(_))
            ));
        }
        for wire in [
            "as:target.map-event-extra-creature.5944.1840:phase:1",
            "as:source.map-event-extra-creature.5944.0:phase:1",
            "as:source.map-event-extra-creature.5944.1840:phase:32",
            "as:source.map-event-extra-creature.5944.1840:force-death",
            "as:source.map-event-extra-creature.5944.1840:spell-list:0",
        ] {
            assert!(parse_instruction(wire).is_err());
        }
        let wire = "cast:18969:target.map-event-extra-creature.5944.1840:1:triggered:selected:actor:0:0:0:0:0:1";
        let CreatureInstruction::ForcedCast(cast) = parse_instruction(wire).unwrap() else {
            panic!("expected a forced cast");
        };
        assert_eq!(cast.caster_role, SpellCasterRole::Selected);
        assert_eq!(cast.target_role, SpellTargetRole::Actor);
        assert!(matches!(cast.target, InstructionTarget::CreatureTarget(_)));
    }

    #[test]
    fn map_event_commands_keep_their_operand_order_and_target() {
        for kind in [61, 62, 63, 64, 65, 66, 69] {
            let wire = format!("map-event:{kind}:590:1:2:1:5:6:7:8:opponent");
            let CreatureInstruction::MapEvent(event) = parse_instruction(&wire).unwrap() else {
                panic!("expected map event");
            };
            assert_eq!(event.target, InstructionTarget::CurrentOpponent);
            assert_eq!(
                event.command,
                super::super::MapEventCommand {
                    command: kind,
                    event_id: 590,
                    datalong2: 1,
                    datalong3: 2,
                    datalong4: 1,
                    success_condition: 5,
                    success_script: 6,
                    failure_condition: 7,
                    failure_script: 8,
                }
            );
        }
        assert!(parse_instruction("map-event:66:1:0:3:0:0:0:0:0:provided").is_err());
        assert!(parse_instruction("map-event:65:1:0:0:3:0:0:0:0:provided").is_err());
        assert!(parse_instruction("map-event:64:1:0:2:0:0:0:0:0:provided").is_err());
    }

    #[test]
    fn respawn_keeps_the_full_spawn_guid_and_validates_even_alive() {
        assert_eq!(
            parse_instruction("respawn-creature:4294967297:0").unwrap(),
            CreatureInstruction::RespawnCreature(super::super::RespawnInstruction {
                spawn_guid: 4294967297,
                even_alive: false,
            })
        );
        assert!(parse_instruction("respawn-creature:0:2").is_err());
    }

    #[test]
    fn home_coordinates_keep_the_heading_and_use_the_respawn_threshold() {
        let CreatureInstruction::Movement(MovementOperation::SetHome(home)) =
            parse_instruction("set-home:-3652.81:-4515.01:9.49876:0.787199").unwrap()
        else {
            panic!("expected a home position");
        };
        let pose = home.resolve([0.0; 4]).unwrap();
        assert_eq!(pose.point().x, -3652.81);
        assert_eq!(f32::from_bits(pose.facing), 0.787199);
        assert!(super::super::HomePosition::Current
            .resolve([0.1; 4])
            .is_none());
        assert!(parse_instruction("set-home:1:NaN:3:0").is_err());
        assert!(parse_instruction("default-movement:2:patrol").is_err());
    }

    #[test]
    fn waypoint_commands_keep_the_delay_in_milliseconds_and_validate_the_store() {
        let start = super::super::StartWaypoints {
            origin: 3,
            point: 0,
            delay_ms: 5000,
            repeat: false,
            guid: 0,
            entry: 3182,
        };
        assert_eq!(
            parse_instruction("start-waypoints:3:0:5000:0:0:3182").unwrap(),
            CreatureInstruction::Movement(MovementOperation::StartWaypoints(start))
        );
        assert!(parse_instruction("start-waypoints:4:0:0:1:0:0").is_err());
        assert!(parse_instruction("start-waypoints:3:0:0:2:0:0").is_err());
    }

    #[test]
    fn dwarf_home_and_tomb_failure_are_distinct_on_map_230() {
        use crate::encounter::{EncounterBinding, EncounterSignal};
        for (name, binding) in [
            ("lyceum", EncounterBinding::BlackrockDepthsLyceum),
            (
                "tomb-of-seven",
                EncounterBinding::BlackrockDepthsTombOfSeven,
            ),
        ] {
            assert_eq!(binding.map_id(), 230);
            assert_eq!(
                parse_instruction(&format!("notify-encounter:blackrock-depths-{name}:fail")),
                Ok(CreatureInstruction::NotifyEncounter(
                    NotifyEncounterInstruction {
                        binding,
                        signal: EncounterSignal::Fail,
                    }
                ))
            );
        }
    }

    #[test]
    fn sight_accepts_any_reaction_without_changing_the_old_boolean_encoding() {
        assert_eq!(
            parse_event("ooc-los:any:50"),
            Ok(EventCondition::OutOfCombatSightAny(50))
        );
        for flag in ["0", "1"] {
            let event = parse_event(&format!("ooc-los:{flag}:50:0:always")).unwrap();
            let EventCondition::OutOfCombatSight(sight) = event else {
                panic!("expected a reaction filter");
            };
            assert_eq!(sight.require_non_hostile, flag == "1");
        }
        assert!(parse_event("ooc-los:2:50:0:always").is_err());
    }

    #[test]
    fn direct_changes_parse_the_same_operands_as_delayed_commands() {
        use super::super::relay::ScriptChange;
        for (wire, target) in [
            ("remove-item:7586:3", "provided"),
            ("game-event:7:0:1", ""),
            ("add-cooldown:42:8000", "self"),
            ("remove-cooldown:0", "self"),
        ] {
            let direct = if target.is_empty() {
                wire.to_owned()
            } else {
                format!("{wire}:{target}")
            };
            let CreatureInstruction::Change(step) = parse_instruction(&direct).unwrap() else {
                panic!("missing script command")
            };
            assert_eq!(
                step.change,
                ScriptChange::parse(&wire.split(':').collect::<Vec<_>>()).unwrap()
            );
            assert_eq!(
                step.target,
                if target == "provided" {
                    InstructionTarget::ProvidedTarget
                } else {
                    InstructionTarget::SelfActor
                }
            );
        }
        for wire in [
            "remove-item:7586:0:self",
            "game-event:0:0:1",
            "add-cooldown:42:0:self",
            "remove-cooldown:-1:self",
        ] {
            assert!(parse_instruction(wire).is_err());
        }
    }

    #[test]
    fn create_item_requires_an_entry_and_a_positive_amount() {
        assert_eq!(
            parse_instruction("create-item:7586:2:provided"),
            Ok(CreatureInstruction::CreateItem(
                super::super::CreateItemInstruction {
                    item: super::super::relay::ScriptItem {
                        entry: 7586,
                        count: 2
                    },
                    target: InstructionTarget::ProvidedTarget,
                }
            ))
        );
        assert!(parse_instruction("create-item:0:1:provided").is_err());
        assert!(parse_instruction("create-item:7586:0:provided").is_err());
    }

    #[test]
    fn sound_keeps_the_player_selector_separate_from_the_source() {
        assert_eq!(
            parse_instruction("play-sound:5780:3:provided"),
            Ok(CreatureInstruction::PlaySound(
                super::super::PlaySoundInstruction {
                    sound: super::super::ScriptSound {
                        sound_id: 5780,
                        flags: 3
                    },
                    target: InstructionTarget::ProvidedTarget,
                }
            ))
        );
    }

    #[test]
    fn a_targeted_emote_keeps_the_invoker_for_the_delayed_turn() {
        assert_eq!(
            parse_instruction("targeted-emote:66:provided"),
            Ok(CreatureInstruction::TargetedEmote(EmoteInstruction {
                emote_id: 66,
                target: InstructionTarget::ProvidedTarget,
            }))
        );
    }

    #[test]
    fn a_game_event_predicate_names_a_nonzero_event_alone_or_reversed() {
        assert_eq!(
            parse_event_predicate("event.12"),
            Ok(EventPredicate::GameEventRunning(12))
        );
        assert_eq!(
            parse_event_predicate("not-event.1"),
            Ok(EventPredicate::GameEventNotRunning(1))
        );
        assert!(parse_event_predicate("event.0").is_err());
        assert!(parse_event_predicate("not-event.x").is_err());
    }

    #[test]
    fn command_list_boundaries_and_abort_indices_are_checked_before_loading() {
        assert!(parse_rule(
            "7,aggro,100,4294967295,once,lists:1:2.3:0,script:1:1:always,phase:1+phase:2+phase:3"
        )
        .is_ok());
        for selection in [
            "lists:0:2::2428",
            "lists:0:2::0.0",
            "lists:1:0.3:",
            "lists:1:2.1:",
            "lists:0:2:2",
            "lists:0:2:1.1",
            "lists:0:3:",
        ] {
            assert!(
                parse_rule(&format!(
                    "7,aggro,100,4294967295,once,{selection},script:0:0:always,phase:1+phase:2"
                ))
                .is_err(),
                "{selection}"
            );
        }
    }

    #[test]
    fn script_selection_and_execution_must_be_loaded_together() {
        for (selection, execution) in [("all", "script:0:0:always"), ("lists:0:1:", "ordinary")] {
            assert!(parse_rule(&format!(
                "7,aggro,100,1,once,{selection},{execution},phase:1"
            ))
            .is_err());
        }
    }

    #[test]
    fn stealth_alert_decodes_as_a_repeatable_edge() {
        let rule = parse_rule(
            "705301,stealth-alert,100,4294967295,repeat:10000:10000,lists:0:1:,script:0:0:always,speak:say:provided:3092",
        )
        .unwrap();
        assert_eq!(rule.event, EventCondition::OnStealthAlert);
        assert!(rule.event.kind().supports_repeat_cooldown());
        assert!(!rule.event.kind().runs_in_cycle());
    }

    #[test]
    fn group_death_requires_an_explicit_leader_filter() {
        assert_eq!(
            parse_event("group-member-died:3927:1"),
            Ok(EventCondition::OnGroupMemberDied(GroupDeathCondition {
                creature_entry: 3927,
                is_leader: true,
            }))
        );
        assert!(parse_event("group-member-died:0:2").is_err());
        assert!(parse_event("group-member-died:0").is_err());
    }

    #[test]
    fn movement_events_keep_the_generator_and_point() {
        use super::super::MovementInform;
        assert_eq!(
            parse_event("movement-inform:point:0"),
            Ok(EventCondition::OnMovementInform(MovementInform::Point(0)))
        );
        assert_eq!(
            parse_event("movement-inform:waypoint:37"),
            Ok(EventCondition::OnMovementInform(MovementInform::Waypoint(
                37
            )))
        );
        assert!(parse_event("movement-inform:unknown:1").is_err());
    }

    #[test]
    fn root_and_incoming_aura_triggers_decode_with_source_aura_bounds() {
        assert_eq!(
            parse_event("target-rooted"),
            Ok(EventCondition::TargetRooted)
        );
        assert_eq!(
            parse_event("hit-by-aura:0"),
            Ok(EventCondition::OnHitByAura(0))
        );
        assert_eq!(
            parse_event("hit-by-aura:192"),
            Ok(EventCondition::OnHitByAura(192))
        );
        assert!(parse_event("hit-by-aura:193").is_err());
    }

    #[test]
    fn native_definition_decodes_more_than_three_ordered_instructions() {
        let rules = "17,aggro,100,4294967295,once,all,ordinary,emote:1:self+emote:2:self+emote:3:self+emote:4:self";
        let packed = lyracore_shared::eventai::encode_definition("entry:6", rules);
        let definition = parse_definition(&packed).unwrap();
        assert_eq!(definition.rules[0].instructions.len(), 4);
        for (index, instruction) in definition.rules[0].instructions.iter().enumerate() {
            let CreatureInstruction::Emote(emote) = instruction else {
                panic!("instruction is not an emote");
            };
            assert_eq!(emote.emote_id, index as u32 + 1);
        }
    }

    #[test]
    fn native_definition_decodes_named_death_requests() {
        let rules = "900002,aggro,100,4294967295,once,all,ordinary,any-posture,lethal-floor:on+lethal-floor:off+force-death";
        let packed = lyracore_shared::eventai::encode_definition("entry:6", rules);
        let definition = parse_definition(&packed).unwrap();

        assert_eq!(
            definition.rules[0].instructions,
            vec![
                CreatureInstruction::SetLethalDamageFloor(SetLethalDamageFloorInstruction {
                    enabled: true
                }),
                CreatureInstruction::SetLethalDamageFloor(SetLethalDamageFloorInstruction {
                    enabled: false
                }),
                CreatureInstruction::ForceDeath,
            ]
        );
    }

    #[test]
    fn revision_covers_the_normalized_definition() {
        use lyracore_shared::eventai::definition_revision;
        let first = "17,aggro,100,1,once,all,ordinary,flee";
        let second = "17,aggro,100,1,once,all,ordinary,help:8";
        assert_ne!(
            definition_revision("entry:6", first),
            definition_revision("entry:6", second)
        );
    }

    #[test]
    fn importer_posture_vocabulary_decodes_at_the_module_boundary() {
        for (encoded, expected) in [
            ("any-posture", PostureAdmission::Any),
            ("ranged-only", PostureAdmission::RangedOnly),
            ("melee-only", PostureAdmission::MeleeOnly),
        ] {
            let rule =
                parse_rule(&format!("17,aggro,100,1,once,all,ordinary,{encoded},flee")).unwrap();
            assert_eq!(rule.posture, expected);
        }
    }

    #[test]
    fn percent_threat_vocabulary_decodes_with_signed_bounds() {
        let selected = parse_instruction("threat-selected:-50:opponent").unwrap();
        assert!(matches!(
            selected,
            CreatureInstruction::ScaleSelectedThreat(ScaleSelectedThreatInstruction {
                percent: -50,
                target: InstructionTarget::CurrentOpponent,
            })
        ));

        let all = parse_instruction("threat-all:-100").unwrap();
        assert!(matches!(
            all,
            CreatureInstruction::ScaleAllThreat(ScaleAllThreatInstruction { percent: -100 })
        ));
        assert!(parse_instruction("threat-all:-2147483649").is_err());
    }

    #[test]
    fn direct_creature_selectors_reject_empty_searches_and_invalid_swaps() {
        assert!(parse_instruction("start-script:7:self.nearby-creature.14871.30:17").is_ok());
        assert!(
            parse_instruction("speak:say:source.map-event-extra-creature.5944.1840:7381").is_ok()
        );
        assert!(parse_instruction("attack-start:target.nearby-creature.5652.3").is_ok());
        for invalid in [
            "attack-start:source.creature-guid.900",
            "speak:say:source.creature-guid.0:123",
            "speak:say:source.nearby-creature.100.0:123",
            "start-script:7:source.gameobject-guid.1:17",
        ] {
            assert!(parse_instruction(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn weighted_script_starts_keep_empty_choices_and_bound_the_choice_count() {
        let CreatureInstruction::StartRelay(start) =
            parse_instruction("start-script:7.7.0:provided:17").unwrap()
        else {
            panic!("expected a script start")
        };
        assert_eq!(start.relay_ids, [7, 7, 0]);
        assert!(parse_instruction("start-relay:7.0:self:17").is_err());
        assert!(parse_instruction(&format!(
            "start-script:{}:self:17",
            vec!["7"; 101].join(".")
        ))
        .is_err());
    }

    #[test]
    fn area_starts_require_a_generic_script_search_and_catalogue_pin() {
        let CreatureInstruction::StartForAll(start) =
            parse_instruction("start-for-all:690902:3:0:15:self:17").unwrap()
        else {
            panic!("expected start-for-all");
        };
        assert_eq!(start.command.relay_id, 690902);
        assert_eq!(start.target, InstructionTarget::SelfActor);
        assert_eq!(start.catalogue_version, 17);
        for encoded in [
            "start-for-all:0:3:0:15:self:17",
            "start-for-all:536870912:3:0:15:self:17",
            "start-for-all:690902:4:0:15:self:17",
            "start-for-all:690902:3:0:0:self:17",
            "start-for-all:690902:3:0:15:self:0",
        ] {
            assert!(parse_instruction(encoded).is_err());
        }
    }

    #[test]
    fn relay_starts_require_and_keep_the_catalogue_pin() {
        assert_eq!(
            parse_instruction("start-relay:9989.9990.9991:self:77").unwrap(),
            CreatureInstruction::StartRelay(StartRelayInstruction {
                relay_ids: vec![9_989, 9_990, 9_991],
                target: InstructionTarget::SelfActor,
                catalogue_version: 77,
            })
        );
        assert!(parse_instruction("start-relay:9989:self").is_err());
        assert!(parse_instruction("start-relay:9989:self:0").is_err());
    }

    #[test]
    fn instance_writes_and_object_targets_preserve_their_wire_types() {
        use super::super::relay::{EventAiGameObject, GameObjectCommand, RelaySubject};
        for wire in [
            "instance-guid:0:source",
            "instance-guid:148830:0",
            "eternal-flames:1:1",
        ] {
            assert!(matches!(
                parse_instruction(&format!("instance-write:provided:0:{wire}")),
                Ok(CreatureInstruction::InstanceWrite(_))
            ));
        }
        assert!(parse_instruction("instance-write:provided:0:instance-guid:0:4294967296").is_err());
        assert!(parse_instruction("instance-write:provided:0:eternal-flames:3:1").is_err());
        let spawn = crate::gameobject::gameobject_guid(397215);
        let start = format!("start-script:175266:gameobject-guid.{spawn}:1");
        let CreatureInstruction::StartRelay(start) = parse_instruction(&start).unwrap() else {
            panic!("expected relay")
        };
        assert_eq!(start.target, InstructionTarget::GameObjectTarget(spawn));
        assert_eq!(
            EventAiGameObject::parse("instance-gameobject:175706>set-go-state:0").unwrap(),
            EventAiGameObject {
                subject: RelaySubject::InstanceGameObject(175706),
                command: GameObjectCommand::SetState(1)
            }
        );
    }

    #[test]
    fn gameobject_commands_keep_the_nearby_selector_and_validate_the_actor() {
        use crate::creatures::eventai::relay::{
            EventAiGameObject, GameObjectCommand, RelayNearby, RelaySubject,
        };
        assert_eq!(
            parse_instruction("gameobject:nearby-gameobject:149433:100>set-go-state:0").unwrap(),
            CreatureInstruction::Presentation(CreaturePresentationInstruction::GameObject(
                EventAiGameObject {
                    subject: RelaySubject::NearbyGameObject(RelayNearby {
                        entry: 149433,
                        radius_yd: 100
                    }),
                    command: GameObjectCommand::SetState(1),
                }
            ))
        );
        assert!(parse_instruction("gameobject:nearby-gameobject:180:10>custom-anim:3").is_ok());
        assert!(parse_instruction("gameobject:nearby-gameobject:180:10>custom-anim:4").is_err());
        assert!(parse_instruction("gameobject:source>set-go-state:0").is_err());
        assert!(parse_instruction("gameobject:source>despawn-go:0:0").is_err());
        assert!(parse_instruction("gameobject:source>load-gameobject:55").is_ok());
    }

    #[test]
    fn equipment_distinguishes_clear_keep_and_equip() {
        assert_eq!(
            parse_instruction("set-equipment:0:0:-1:6088").unwrap(),
            CreatureInstruction::Presentation(CreaturePresentationInstruction::SetEquipment(
                crate::creatures::eventai::relay::RelayEquipment {
                    reset_default: false,
                    main_hand: 0,
                    off_hand: -1,
                    ranged: 6088,
                },
            ))
        );
        assert!(parse_instruction("set-equipment:2:0:0:0").is_err());
        assert!(parse_instruction("set-equipment:0:0:-1:2147483648").is_err());
    }

    #[test]
    fn gossip_menu_changes_require_a_profile_id() {
        assert_eq!(
            parse_instruction("set-gossip-menu:6931").unwrap(),
            CreatureInstruction::Presentation(CreaturePresentationInstruction::SetGossipMenu {
                menu_id: 6931
            })
        );
        assert!(parse_instruction("set-gossip-menu:0").is_ok());
        assert!(parse_instruction("set-gossip-menu:-1").is_err());
    }

    #[test]
    fn display_instructions_keep_model_zero_as_a_reset() {
        assert!(matches!(
            parse_instruction("script-display:morph:model:0").unwrap(),
            CreatureInstruction::Presentation(CreaturePresentationInstruction::ScriptDisplay(
                crate::creatures::eventai::ScriptDisplay {
                    action: crate::creatures::eventai::ScriptDisplayAction::Morph,
                    id: 0,
                    from_template: false,
                }
            ))
        ));
        assert!(parse_instruction("script-display:morph:template:0").is_err());
    }

    #[test]
    fn restoring_a_temporary_faction_is_distinct_from_assigning_zero() {
        assert!(matches!(
            parse_instruction("restore-faction").unwrap(),
            CreatureInstruction::Presentation(CreaturePresentationInstruction::RestoreFaction)
        ));
        assert!(parse_instruction("faction:0").is_err());
    }

    #[test]
    fn direct_fields_decode_only_named_schools_and_flags() {
        assert_eq!(
            parse_instruction("resistance:6:306").unwrap(),
            CreatureInstruction::Presentation(CreaturePresentationInstruction::SetResistance(
                ScriptResistance {
                    school: 6,
                    value: 306,
                }
            ))
        );
        for encoded in [
            "resistance:2:0",
            "modify-unit-flags:0:add",
            "modify-unit-flags:33554752:add",
            "npc-flags:4:remove",
            "npc-flags:gossip",
            "npc-flags:quest",
            "faction-until-combat-stop:754",
            "lethal-floor-percent:1",
        ] {
            assert!(parse_instruction(encoded).is_ok(), "{encoded}");
        }
        for encoded in [
            "resistance:1:1",
            "resistance:7:1",
            "lethal-floor-percent:101",
            "modify-unit-flags:4:add",
            "npc-flags:8:add",
        ] {
            assert!(parse_instruction(encoded).is_err(), "{encoded}");
        }
    }

    #[test]
    fn presentation_vocabulary_has_no_generic_unit_field_or_flag_form() {
        let faction = parse_instruction("faction:777").unwrap();
        assert!(matches!(
            faction,
            CreatureInstruction::Presentation(CreaturePresentationInstruction::SetFaction {
                faction_template: 777
            })
        ));
        let mount = parse_instruction("creature-mount:twilight-marauder").unwrap();
        assert!(matches!(
            mount,
            CreatureInstruction::Presentation(CreaturePresentationInstruction::SetCreatureMount {
                mount: CreaturePresentationMount::TwilightMarauder
            })
        ));
        assert!(parse_instruction("unit-flags:set:rajaxx-spawn-protection").is_err());
        assert!(parse_instruction("unit-field:147:3").is_err());
        assert!(parse_instruction("unit-flags:set:832").is_err());
    }

    #[test]
    fn pinned_quest_credit_instructions_decode_to_typed_requests() {
        let cases = [
            (
                "quest-event:8353:selected-character",
                CreatureInstruction::QuestCredit(crate::quest::EventAiQuestCredit::QuestEvent(
                    QuestEvent {
                        quest_entry: 8_353,
                        recipient_policy: QuestCreditRecipientPolicy::SelectedCharacter,
                    },
                )),
            ),
            (
                "kill-credit:12299:tap-group",
                CreatureInstruction::QuestCredit(crate::quest::EventAiQuestCredit::KillCredit(
                    KillCredit {
                        creature_entry: 12_299,
                        recipient_policy: QuestCreditRecipientPolicy::TapGroup,
                    },
                )),
            ),
            (
                "quest-event:8354:eligible-group",
                CreatureInstruction::QuestCredit(crate::quest::EventAiQuestCredit::QuestEvent(
                    QuestEvent {
                        quest_entry: 8_354,
                        recipient_policy: QuestCreditRecipientPolicy::EligibleGroup,
                    },
                )),
            ),
        ];

        for (encoded, expected) in cases {
            assert_eq!(parse_instruction(encoded).unwrap(), expected);
        }
        assert!(parse_instruction("quest-event:0:selected-character").is_err());
        assert!(parse_instruction("quest-event:8353:nearest-character").is_err());
        assert!(parse_instruction("cast-credit:12297:456:invoker-beneficiary").is_err());
        assert!(parse_instruction("quest-event:8353:threat-list-characters").is_err());
    }

    #[test]
    fn assist_and_threat_decode_their_unit_selection() {
        assert_eq!(
            parse_instruction("assist-unit:map-event:5944"),
            Ok(CreatureInstruction::AssistUnit(
                InstructionTarget::MapEventTarget(5944)
            ))
        );
        assert!(parse_instruction("assist-unit:map-event:0").is_err());
        assert_eq!(
            parse_instruction("attack-start:map-event-source.1273").unwrap(),
            CreatureInstruction::AttackStart(InstructionTarget::MapEventSource(1273))
        );
        assert!(parse_instruction("attack-start:map-event-target.0").is_err());
        assert_eq!(
            parse_instruction("add-threat:provided"),
            Ok(CreatureInstruction::AddThreat(
                InstructionTarget::ProvidedTarget
            ))
        );
    }

    #[test]
    fn leave_combat_and_combat_stop_are_distinct_from_evade() {
        assert_eq!(
            parse_event("leave-combat"),
            Ok(EventCondition::OnLeaveCombat)
        );
        for (name, target) in [
            ("self", InstructionTarget::SelfActor),
            ("provided", InstructionTarget::ProvidedTarget),
        ] {
            assert_eq!(
                parse_instruction(&format!("combat-stop:{name}")),
                Ok(CreatureInstruction::CombatStop(target))
            );
        }
        assert!(parse_instruction("combat-stop:opponent").is_err());
    }

    #[test]
    fn a_turn_preserves_the_angle_or_selector() {
        use super::super::TurnTo;
        for (encoded, turn) in [
            ("turn-to-target", TurnTo::ProvidedTarget),
            ("turn-to-player:20", TurnTo::NearestPlayer(20)),
            (
                "face-orientation:4.12791",
                TurnTo::OrientationBits(4.12791_f32.to_bits()),
            ),
        ] {
            assert_eq!(
                parse_instruction(encoded),
                Ok(CreatureInstruction::TurnTo(turn))
            );
        }
        assert!(parse_instruction("turn-to-player:0").is_err());
        assert!(parse_instruction("face-orientation:NaN").is_err());
    }

    #[test]
    fn distancing_requires_a_positive_radius_and_a_valid_mana_floor() {
        assert_eq!(
            parse_instruction("distance-from-target:15:5"),
            Ok(CreatureInstruction::DistanceFromTarget(
                super::super::DistancingInstruction {
                    distance_yd: 15,
                    min_mana_pct: 5,
                }
            ))
        );
        assert!(parse_instruction("distance-from-target:0:0").is_err());
        assert!(parse_instruction("distance-from-target:12:101").is_err());
    }

    #[test]
    fn random_idle_keeps_the_script_center_and_radius() {
        let radius = RandomMovementIntent { radius_yd: 10 };
        for (encoded, idle) in [
            (
                "idle:random-home:10",
                IdleMovementIntent::RandomAroundHomePosition(radius),
            ),
            (
                "idle:random-current:10",
                IdleMovementIntent::RandomAroundCurrentPosition(radius),
            ),
        ] {
            assert_eq!(
                parse_instruction(encoded).unwrap(),
                CreatureInstruction::Movement(MovementOperation::ReplaceIdle(idle))
            );
        }
    }

    #[test]
    fn termination_decodes_only_nonzero_conditions_and_known_flags() {
        let CreatureInstruction::TerminateCondition(stop) =
            parse_instruction("terminate-condition:5713:41:1").unwrap()
        else {
            panic!("expected conditional termination")
        };
        assert_eq!(
            (stop.condition_id, stop.fail_quest, stop.when_false),
            (5713, 41, true)
        );
        assert!(parse_instruction("terminate-condition:0:0:0").is_err());
        assert!(parse_instruction("terminate-condition:5713:0:2").is_err());
    }

    #[test]
    fn selected_quest_credit_keeps_the_opponent_instead_of_the_invoker() {
        for wire in ["talk-credit:opponent", "fail-quest:41:opponent"] {
            let CreatureInstruction::SelectedQuestCredit(credit) = parse_instruction(wire).unwrap()
            else {
                panic!("expected targeted credit");
            };
            assert_eq!(credit.target, InstructionTarget::CurrentOpponent);
        }
        assert!(parse_instruction("fail-quest:0:opponent").is_err());
    }

    #[test]
    fn relay_and_eventai_decode_quest_failure_and_talk_credit() {
        use crate::creatures::eventai::relay_control::RelayCreatureControl;
        use crate::quest::EventAiQuestCredit;
        for (encoded, request) in [
            ("fail-quest:590", EventAiQuestCredit::FailQuest(590)),
            ("talk-credit", EventAiQuestCredit::TalkCredit),
        ] {
            let expected = CreatureInstruction::QuestCredit(request);
            assert_eq!(parse_instruction(encoded).unwrap(), expected);
            let fields = encoded.split(':').collect::<Vec<_>>();
            assert_eq!(
                RelayCreatureControl::parse(&fields).unwrap().instruction(),
                expected
            );
        }
        assert!(parse_instruction("fail-quest:0").is_err());
        assert!(RelayCreatureControl::parse(&["fail-quest", "0"]).is_err());
    }

    #[test]
    fn pet_attack_and_dismiss_match_in_direct_and_delayed_commands() {
        use crate::creatures::eventai::relay_control::RelayCreatureControl;
        use crate::creatures::pet::ScriptPetCommand::*;
        for (name, action) in [("attack", Attack), ("dismiss", Dismiss)] {
            let expected = CreatureInstruction::SetCommandState(action);
            assert_eq!(
                parse_instruction(&format!("command-state:{name}")).unwrap(),
                expected
            );
            assert_eq!(
                RelayCreatureControl::parse(&["command-state", name])
                    .unwrap()
                    .instruction(),
                expected
            );
        }
    }

    #[test]
    fn relay_and_eventai_combat_controls_decode_to_the_same_instructions() {
        use crate::creatures::eventai::relay_control::RelayCreatureControl;
        for (native, relay) in [
            (
                "kill-credit:15664:eligible-group",
                ["group-kill-credit", "15664"],
            ),
            ("command-state:stay", ["command-state", "stay"]),
            ("command-state:follow", ["command-state", "follow"]),
            ("auto-attack:0", ["melee", "0"]),
            ("combat-movement:1", ["combat-movement", "1"]),
            ("zone-combat", ["zone-combat", "1"]),
            ("zone-combat-refresh", ["zone-combat", "0"]),
            ("help:17", ["help", "17"]),
            ("sheath:2", ["sheath", "2"]),
            ("lethal-floor:on", ["lethal-floor", "1"]),
            ("lethal-floor:off", ["lethal-floor", "0"]),
            ("remove-guardians:12", ["remove-guardians", "12"]),
        ] {
            assert_eq!(
                parse_instruction(native).unwrap(),
                RelayCreatureControl::parse(&relay).unwrap().instruction()
            );
        }
        assert!(parse_instruction("command-state:unknown").is_err());
        assert!(RelayCreatureControl::parse(&["command-state", "2"]).is_err());
        assert!(RelayCreatureControl::parse(&["zone-combat", "2"]).is_err());
        assert!(RelayCreatureControl::parse(&["help", "-1"]).is_err());
    }

    #[test]
    fn pvp_command_keeps_the_supplied_player_and_validates_the_flag() {
        assert!(matches!(
            parse_instruction("set-pvp:1:provided"),
            Ok(CreatureInstruction::SetPvp(flag)) if flag.enabled && flag.target == InstructionTarget::ProvidedTarget
        ));
        assert!(parse_instruction("set-pvp:2:provided").is_err());
    }

    #[test]
    fn add_aura_requires_a_spell_and_a_permanence_bit() {
        assert_eq!(
            parse_instruction("add-aura:28313:1").unwrap(),
            CreatureInstruction::AddAura(super::super::ScriptAura {
                spell_id: 28313,
                flags: 8,
                target: InstructionTarget::SelfActor,
            })
        );
        assert!(parse_instruction("add-aura:0:0").is_err());
        assert!(parse_instruction("add-aura:28313:8").is_err());
    }

    #[test]
    fn command_5_and_follow_decode_their_appended_instructions() {
        assert_eq!(
            parse_instruction("interrupt-casts:0:delayed"),
            Ok(CreatureInstruction::InterruptDelayedCasts(0))
        );
        assert!(parse_instruction("interrupt-casts:0:1").is_err());
        assert_eq!(
            parse_instruction("follow:3:1.57"),
            Ok(CreatureInstruction::Follow(
                super::super::FollowInstruction {
                    offset_bits: 3.0f32.to_bits(),
                    angle_bits: 1.57f32.to_bits(),
                    random_angle: false,
                }
            ))
        );
        assert_eq!(
            parse_instruction("follow:5:random"),
            Ok(CreatureInstruction::Follow(
                super::super::FollowInstruction {
                    offset_bits: 5.0f32.to_bits(),
                    angle_bits: 0.0f32.to_bits(),
                    random_angle: true,
                }
            ))
        );
        for invalid in ["follow:-1:0", "follow:NaN:0", "follow:3:inf", "follow:3"] {
            assert!(parse_instruction(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn theramore_sentry_returns_after_three_hundred_seconds_not_milliseconds() {
        assert_eq!(
            parse_instruction("force-despawn:1:300").unwrap(),
            CreatureInstruction::DespawnAndReturn(super::super::model::ScriptDespawn {
                delay_ms: 1,
                respawn_secs: 300,
            })
        );
    }

    #[test]
    fn canonical_profile_actions_decode_to_named_capabilities() {
        assert_eq!(
            parse_instruction("interrupt-casts:20815").unwrap(),
            CreatureInstruction::InterruptCasts(20815)
        );
        assert_eq!(
            parse_instruction("random-emote:11.18.0").unwrap(),
            CreatureInstruction::RandomEmote(RandomEmoteInstruction {
                emote_ids: vec![11, 18, 0],
            })
        );
        assert!(matches!(
            parse_instruction("spawn-at-actor:6911:opponent:10000").unwrap(),
            CreatureInstruction::SpawnAtActor(SpawnAtActorInstruction {
                creature_entry: 6911,
                lifetime_ms: 10000,
                ..
            })
        ));
        for (encoded, rule) in [
            ("spawn-at-actor:6911:self:0:manual", SummonDespawn::Manual),
            ("summon:6911:3:opponent:at-death", SummonDespawn::AtDeath),
        ] {
            let despawn = match parse_instruction(encoded).unwrap() {
                CreatureInstruction::RuledSpawnAtActor(spawn) => spawn.despawn,
                CreatureInstruction::RuledSummon(summon) => summon.despawn,
                other => panic!("{encoded} decoded to {other:?}"),
            };
            assert_eq!(despawn, rule, "{encoded}");
        }
        assert!(parse_instruction("summon:6911:3:opponent:forever").is_err());
        assert!(matches!(
            parse_instruction("remove-aura:8909:self").unwrap(),
            CreatureInstruction::RemoveAura(RemoveAuraInstruction { spell_id: 8909, .. })
        ));
        assert!(matches!(
            parse_instruction("force-despawn:3000").unwrap(),
            CreatureInstruction::ForceDespawn(ForceDespawnInstruction { delay_ms: 3000 })
        ));
        assert!(matches!(
            parse_instruction("throw-ai-event:custom-a:50:self").unwrap(),
            CreatureInstruction::ThrowAiEvent(ThrowAiEventInstruction {
                kind: AiEventKind::CustomA,
                radius_yd: 50,
                ..
            })
        ));
        assert_eq!(
            parse_instruction("update-creature-template:14604").unwrap(),
            CreatureInstruction::UpdateCreatureTemplate(14604)
        );
        assert!(parse_instruction("update-creature-template:0").is_err());
        assert!(matches!(
            parse_instruction("set-stand-state:7").unwrap(),
            CreatureInstruction::SetStandState(SetStandStateInstruction { stand_state: 7 })
        ));
        assert!(matches!(
            parse_instruction("set-react-state:defensive").unwrap(),
            CreatureInstruction::SetReactState(SetReactStateInstruction {
                state: CreatureReactState::Defensive
            })
        ));
        assert!(matches!(
            parse_instruction("remove-guardians:0").unwrap(),
            CreatureInstruction::RemoveGuardians(RemoveGuardiansInstruction { creature_entry: 0 })
        ));
        assert!(matches!(
            parse_instruction("no-effect:missing-text-template:999999").unwrap(),
            CreatureInstruction::MissingTextTemplateNoEffect(MissingTextTemplateNoEffect {
                template_id: 999999
            })
        ));

        assert!(parse_instruction("random-emote:11.18").is_ok());
        assert!(parse_instruction("random-emote:11.18.4.21").is_ok());
        assert!(parse_instruction("random-emote:11.18.4.21.22").is_err());
        assert!(parse_instruction("set-react-state:3").is_err());
        assert!(parse_instruction("no-effect:missing-text-template:0").is_err());
    }

    #[test]
    fn direct_summon_selectors_and_child_movement_survive_decoding() {
        let CreatureInstruction::RandomObjectSummon(rule) =
            parse_instruction("spawn-at-random-object:148998:50:8438:300000:4:100").unwrap()
        else {
            panic!("expected a gameobject summoner")
        };
        assert_eq!(
            (
                rule.object.entry,
                rule.object.radius_yd,
                rule.entry,
                rule.lifetime_ms,
                rule.count,
                rule.radius
            ),
            (148998, 50, 8438, 300000, 4, 100)
        );
        assert!(parse_instruction("spawn-at-random-object:148998:50:8438:300000:0:100").is_err());
        assert!(
            matches!(parse_instruction("spawn-at-actor:11288:target.nearby-creature.11289.20:40000:timed-or-corpse").unwrap(),
            CreatureInstruction::RuledSpawnAtActor(spawn) if matches!(spawn.target, InstructionTarget::CreatureTarget(_)))
        );
        assert!(
            matches!(parse_instruction("summon:2062:1:self:timed-or-dead:script:45205:42").unwrap(),
            CreatureInstruction::ScriptedSummon(rule) if rule.relay_id == 45205)
        );
        assert!(
            matches!(parse_instruction("summon:5043:1:self:timed-or-dead:run-script:504301:42").unwrap(),
            CreatureInstruction::RunningSummon(rule) if rule.relay_id == 504301)
        );
    }

    #[test]
    fn fixed_summon_policies_require_nonzero_limits_and_pinned_relays() {
        assert!(
            matches!(parse_instruction("summon:6911:1:self:timed-or-dead:limit:6:100"),Ok(CreatureInstruction::LimitedSummon(rule)) if (rule.count,rule.radius)==(6,100))
        );
        assert!(
            matches!(parse_instruction("summon:9157:1:self:timed-combat-or-corpse:run-script:915701:42"),Ok(CreatureInstruction::RunningSummon(rule)) if (rule.relay_id,rule.catalogue_version)==(915701,42))
        );
        for invalid in [
            "summon:6911:1:self:timed-or-dead:limit:0:100",
            "summon:6911:1:self:timed-or-dead:limit:6:0",
            "summon:9157:1:self:timed-combat-or-corpse:run-script:915701:0",
        ] {
            assert!(parse_instruction(invalid).is_err());
        }
    }

    #[test]
    fn every_encoded_speech_mode_round_trips() {
        for (encoded, expected) in [
            ("speak:say:self:901", SpeechMode::Say),
            ("speak:yell:self:901", SpeechMode::Yell),
            ("speak:emote:self:901", SpeechMode::Emote),
            ("speak:boss-emote:self:901", SpeechMode::BossEmote),
            ("speak:zone-yell:self:901", SpeechMode::ZoneYell),
            ("speak:zone-emote:self:901", SpeechMode::ZoneEmote),
            ("speak:whisper:spawner:901", SpeechMode::Whisper),
        ] {
            let CreatureInstruction::Speak(speech) = parse_instruction(encoded).unwrap() else {
                panic!("{encoded} did not parse as a speak instruction");
            };
            assert_eq!(speech.mode, expected, "{encoded}");
        }
        assert!(parse_instruction("speak:unknown:self:901").is_err());
    }
}
