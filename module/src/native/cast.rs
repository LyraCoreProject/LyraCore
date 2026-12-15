use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::ServerOpcodeMessage, SpellCastTargets,
        SpellCastTargets_SpellCastTargetFlags_Gameobject as GoTarget,
        SpellCastTargets_SpellCastTargetFlags_Item as ItemTarget, CMSG_CAST_SPELL,
    },
    world::Packet,
};
use lyracore_shared::spell::taxonomy::{
    CAST_FLAG_RANGED_AUTO_REPEAT, CAST_FLAG_REFUSES_SELF_CAST, E_DISENCHANT, E_DUEL,
    E_ENCHANT_ITEM, E_ENCHANT_ITEM_TEMPORARY, E_FISH, E_NEXT_SWING, E_OPEN_LOCK,
};
use spacetimedb::{ConnectionId, ReducerContext};

use super::Rollback;
use crate::spell::{CastGateRefusal, CastRefusalReason};
use crate::Refusal;
use crate::Spell;
use crate::{game_item_instance, game_spell, game_spell_cd, game_world_entity};

enum Route {
    Ordinary,
    Ranged,
    Enchant(u32),
    Disenchant,
    Fish,
    OpenLock,
    Insignia,
}

fn packet(message: ServerOpcodeMessage) -> Result<Packet, String> {
    lyracore_protocol::world::encode(&message).map_err(|error| error.to_string())
}

pub(super) const COOLDOWN_ON_EVENT: u32 = 0x0200_0000;

pub(super) fn failure_body(ctx: &ReducerContext, guid: u64, spell: u32, code: u8) -> Vec<u8> {
    let header = ctx.db.game_spell().spell_id().find(spell);
    let argument = match code {
        94 => header.as_ref().map(|spell| spell.spell_focus),
        codec::cast_failure::REQUIRES_AREA => Some(crate::mount::required_area(ctx, spell)),
        codec::cast_failure::NOT_READY
            if header
                .as_ref()
                .is_some_and(|h| h.attributes & COOLDOWN_ON_EVENT != 0) =>
        {
            let held = ctx
                .db
                .game_spell_cd()
                .by_caster()
                .filter(guid)
                .any(|row| row.spell_id == spell && row.held());
            Some(u32::from(held))
        }
        _ => None,
    };
    reported_failure(spell, header.as_ref(), code, argument)
}

fn reported_failure(
    spell: u32,
    header: Option<&Spell>,
    code: u8,
    argument: Option<u32>,
) -> Vec<u8> {
    const DO_NOT_REPORT_SPELL_FAILURE: u32 = 0x80;
    if header.is_some_and(|h| h.attributes_ex_2 & DO_NOT_REPORT_SPELL_FAILURE != 0) {
        return codec::build_cast_result_ok(spell);
    }
    let reason = if header.is_some_and(|h| h.attributes & crate::spell::SPELL_ATTR_PASSIVE != 0) {
        codec::cast_failure::DONT_REPORT
    } else {
        code
    };
    let mut body = codec::build_cast_result_failed(spell, reason);
    if let Some(value) = argument {
        body.extend(value.to_le_bytes());
    }
    body
}

fn failure(ctx: &ReducerContext, guid: u64, spell: u32, reason: CastRefusalReason) -> Packet {
    Packet {
        opcode: codec::SMSG_CAST_RESULT_OPCODE,
        body: failure_body(ctx, guid, spell, cast_result(reason)),
    }
}

fn interrupts_at_start(reason: CastRefusalReason) -> bool {
    matches!(
        reason,
        CastRefusalReason::NotBehind | CastRefusalReason::CasterNotInFront
    )
}

// Spell::CheckCast calls SendInterrupted before reporting either positional error.
fn append_cast_failure(
    replies: &mut Vec<Packet>,
    guid: u64,
    spell: u32,
    reason: CastRefusalReason,
    body: Vec<u8>,
) -> Result<(), String> {
    if interrupts_at_start(reason) {
        replies.push(packet(ServerOpcodeMessage::SMSG_SPELL_FAILED_OTHER(
            Box::new(codec::build_spell_failed_other(guid, spell)),
        ))?);
    }
    replies.push(Packet {
        opcode: codec::SMSG_CAST_RESULT_OPCODE,
        body,
    });
    Ok(())
}

pub(super) fn cast_result(reason: CastRefusalReason) -> u8 {
    use codec::cast_failure as code;
    use CastRefusalReason as R;
    match reason {
        R::Unreported => code::DONT_REPORT,
        R::NoPower => code::NO_POWER,
        R::Interrupted => code::INTERRUPTED,
        R::CasterAuraState => code::CASTER_AURASTATE,
        R::TargetAuraState => code::TARGET_AURASTATE,
        R::NotReady => code::NOT_READY,
        R::NotStanding => code::NOT_STANDING,
        R::SpellInProgress => code::SPELL_IN_PROGRESS,
        R::SpellUnavailable => code::SPELL_UNAVAILABLE,
        R::CantCastOnTapped => code::CANT_CAST_ON_TAPPED,
        R::AuraBounced => code::AURA_BOUNCED,
        R::OnlyBattlegrounds => code::ONLY_BATTLEGROUNDS,
        R::NotOnTaxi => code::NOT_ON_TAXI,
        R::TargetNotDead => code::TARGET_NOT_DEAD,
        R::TargetNotLooted => code::TARGET_NOT_LOOTED,
        R::Rooted => 95,
        R::NoPath => 50,
        R::TargetIsPlayer => 109,
        R::RequiresSpellFocus => 94,
        R::CannotDisenchant => 12,
        R::DamageImmune => 140,
        R::ChestInUse => 21,
        R::TargetUnskinnable => code::TARGET_UNSKINNABLE,
        R::NotTradeable => code::NOT_TRADEABLE,
        R::OutOfRange => code::OUT_OF_RANGE,
        R::TooClose => code::TOO_CLOSE,
        R::NotInFront => code::UNIT_NOT_INFRONT,
        R::NoLineOfSight => code::LINE_OF_SIGHT,
        R::NoAmmo => code::NO_AMMO,
        R::NeedExoticAmmo => code::NEED_EXOTIC_AMMO,
        R::WrongStance => code::ONLY_SHAPESHIFT,
        R::NotShapeshift => code::NOT_SHAPESHIFT,
        R::NotBehind => code::NOT_BEHIND,
        R::NotStealthed => code::ONLY_STEALTHED,
        R::NoComboPoints => code::NO_COMBO_POINTS,
        R::SchoolLocked => code::NOT_READY,
        R::ReactWindowClosed => code::CASTER_AURASTATE,
        R::Stunned => code::STUNNED,
        R::Confused => 0x16,
        R::Fleeing => 0x1E,
        R::Silenced => 0x60,
        R::EquippedItem => 0x18,
        R::EquippedItemClass => 0x19,
        R::EquippedItemClassMainhand => 0x1A,
        R::EquippedItemClassOffhand => 0x1B,
        R::MainhandEmpty => 0x2D,
        R::EnchantError => 0x1C,
        R::TargetFriendly => 0x6B,
        R::Pacified => code::PACIFIED,
        R::LevelTooLow => code::LEVEL_REQUIREMENT,
        R::TargetLevelTooLow => code::LOW_LEVEL,
        R::CasterDead => code::CASTER_DEAD,
        R::TargetDead => code::TARGETS_DEAD,
        R::BadTargets => code::BAD_TARGETS,
        R::BadImplicitTargets => code::BAD_IMPLICIT_TARGETS,
        R::MountWhileDead => code::CASTER_DEAD,
        R::AffectingCombat => code::AFFECTING_COMBAT,
        R::OnlyIndoors => code::ONLY_INDOORS,
        R::OnlyMounted => code::ONLY_MOUNTED,
        R::OnlyUnderwater => code::ONLY_UNDERWATER,
        R::Moving => code::MOVING,
        R::CasterNotInFront => code::NOT_INFRONT,
        R::TargetAffectingCombat => code::TARGET_AFFECTING_COMBAT,
        R::TargetNoPockets => code::TARGET_NO_POCKETS,
        R::TargetNoWeapons => code::TARGET_NO_WEAPONS,
        R::TargetInCombat => code::TARGET_IN_COMBAT,
        R::MountIndoors => code::ONLY_OUTDOORS,
        R::MountInDeepWater => code::ONLY_ABOVEWATER,
        R::ItemGone => code::ITEM_GONE,
        R::NoDueling => code::NO_DUELING,
        R::NotOnTransport => code::NOT_ON_TRANSPORT,
        R::TargetDueling => code::TARGET_DUELING,
        R::NoChargesRemain => code::NO_CHARGES_REMAIN,
        R::TargetNotInInstance => code::TARGET_NOT_IN_INSTANCE,
        // vmangos Spell::CheckItems: the 1.12 client shows nothing for SPELL_FAILED_REAGENTS.
        R::MissingReagent | R::ItemNotReady => code::ITEM_NOT_READY,
        R::AlreadyHaveSummon => code::ALREADY_HAVE_SUMMON,
        R::NoPet => code::NO_PET,
        R::WrongPetFood => code::WRONG_PET_FOOD,
        R::FoodLowLevel => code::FOOD_LOWLEVEL,
        R::Fizzle => code::FIZZLE,
        R::NotHere => code::NOT_HERE,
        R::TryAgain => code::TRY_AGAIN,
        R::AlreadyBeingTamed => code::ALREADY_BEING_TAMED,
        R::TooManySkills => code::TOO_MANY_SKILLS,
        R::TrainingPoints => code::TRAINING_POINTS,
        R::NotKnown => code::NOT_KNOWN,
        R::AlreadyHaveCharm => code::ALREADY_HAVE_CHARM,
        R::Charmed => code::CHARMED,
        R::TargetLevelTooHigh => code::HIGHLEVEL,
        R::CantBeCharmed => code::CANT_BE_CHARMED,
        R::AlreadyOpen => code::ALREADY_OPEN,
        R::LowCastLevel => code::LOW_CASTLEVEL,
        R::NothingToDispel => code::NOTHING_TO_DISPEL,
        R::RequiresArea => code::REQUIRES_AREA,
        R::NoMountsAllowed => code::NO_MOUNTS_ALLOWED,
    }
}

fn known(ctx: &ReducerContext, guid: u64, spell: u32) -> Result<(), Refusal> {
    if crate::spell::knows_active_spell(ctx, guid, spell) {
        Ok(())
    } else {
        Err(format!("spell {spell} is not in the caster's spellbook").into())
    }
}

fn item_target(
    ctx: &ReducerContext,
    guid: u64,
    request: &CMSG_CAST_SPELL,
) -> Result<crate::ItemInstance, Refusal> {
    let Some(ItemTarget::Item { item }) = request.targets.target_flags.get_item() else {
        return Err("cast requires an owned item target".into());
    };
    ctx.db
        .game_item_instance()
        .guid()
        .find(item.guid())
        .filter(|item| item.owner_guid == guid)
        .ok_or_else(|| "item target is not in the Character's bag".into())
}

fn item_slot(ctx: &ReducerContext, guid: u64, request: &CMSG_CAST_SPELL) -> Result<u8, Refusal> {
    item_target(ctx, guid, request).map(|item| item.slot)
}

// vmangos PrepareForSpellSystem: an empty target mask selects the caster.
fn selected_unit(targets: &SpellCastTargets, caster: u64) -> u64 {
    if targets.target_flags.is_empty() {
        return caster;
    }
    targets
        .target_flags
        .get_unit()
        .map_or(0, |target| target.unit_target.guid())
}

// vmangos HandleCastSpellOpcode: a negative spell with a selected unit target refuses the caster.
fn refuses_self_cast(header: Option<&Spell>, caster: u64, selected_unit: u64) -> bool {
    selected_unit == caster
        && header.is_some_and(|row| row.cast_flags & CAST_FLAG_REFUSES_SELF_CAST != 0)
}

/// Refusals the client hears before any packet of the cast.
fn refuse_before_start(
    ctx: &ReducerContext,
    guid: u64,
    spell: u32,
    header: Option<&Spell>,
    targets: &SpellCastTargets,
) -> Result<(), Rollback> {
    // vmangos Spell::CheckCast: SPELL_FAILED_DONT_REPORT once the battleground has ended.
    if crate::battleground::match_ended(ctx, guid) {
        return Err(Rollback::replies(
            vec![failure(ctx, guid, spell, CastRefusalReason::Unreported)],
            "the Character's battleground has ended",
        ));
    }
    if crate::spell::knows_spell(ctx, guid, spell)
        && refuses_self_cast(header, guid, selected_unit(targets, guid))
    {
        return Err(Rollback::replies(
            vec![failure(ctx, guid, spell, CastRefusalReason::BadTargets)],
            "a negative spell cannot target its caster",
        ));
    }
    Ok(())
}

fn object_target(ctx: &ReducerContext, targets: &SpellCastTargets) -> Result<u64, CastGateRefusal> {
    let guid = match targets.target_flags.get_gameobject() {
        Some(GoTarget::Gameobject { gameobject }) => gameobject.guid(),
        Some(GoTarget::ObjectUnk { object_unk }) => object_unk.guid(),
        None => {
            return Err(CastGateRefusal::other(
                CastRefusalReason::BadTargets,
                "missing GameObject target",
            ))
        }
    };
    Ok(super::object::server_id(ctx, guid))
}

/// A battleground's timed opening has no immediate GameObject to use.
fn open_lock(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    effect: &crate::SpellEffect,
    targets: &SpellCastTargets,
) -> Result<Option<u64>, CastGateRefusal> {
    let object = object_target(ctx, targets)?;
    let spell = effect.spell_id;
    if spell == 1842
        && caster.map_id == 469
        && caster.instance_id != 0
        && crate::spell::knows_spell(ctx, caster.guid, spell)
        && crate::gameobject::usable_go(ctx, caster.guid, object)
            .is_ok_and(|(go, _)| go.template_entry == 179784)
    {
        return Ok(Some(object));
    }
    if effect.target == lyracore_shared::spell::taxonomy::T_GAMEOBJECT && effect.p0 == 4 {
        let (trap, template) = crate::gameobject::usable_go(ctx, caster.guid, object)
            .map_err(|error| CastGateRefusal::other(CastRefusalReason::OutOfRange, error.detail))?;
        if template.type_id != lyracore_shared::constants::go_type::TRAP
            || !crate::hunter_trap::shows_to(ctx, &trap, caster.guid)
        {
            return Err(CastGateRefusal::other(
                CastRefusalReason::BadTargets,
                "Disarm Trap requires a visible trap",
            ));
        }
        crate::hunter_trap::disarm(ctx, trap);
        return Ok(Some(object));
    }
    match crate::battleground::start_opening(ctx, caster.guid, spell, caster.level as u8, object) {
        Some(started) => started.map(|()| None),
        None => {
            if let Some(opened) = crate::gameobject::unlock_gameobject(
                ctx,
                caster.guid,
                object,
                Some((effect, None)),
            )? {
                crate::quest::on_gameobject_cast(ctx, caster.guid, &opened, spell);
            }
            Ok(Some(object))
        }
    }
}

fn route_for(header: Option<&Spell>, effects: &[crate::SpellEffect], names_item: bool) -> Route {
    if header.is_some_and(|row| row.cast_flags & CAST_FLAG_RANGED_AUTO_REPEAT != 0) {
        Route::Ranged
    } else if let Some(effect) = effects
        .iter()
        .find(|row| matches!(row.kind, E_ENCHANT_ITEM | E_DISENCHANT))
    {
        if effect.kind == E_ENCHANT_ITEM {
            Route::Enchant(effect.p0 as u32)
        } else {
            Route::Disenchant
        }
    } else if effects
        .iter()
        .any(|row| row.kind == lyracore_shared::spell::taxonomy::E_SCRIPTED && row.p1 == 116)
    {
        Route::Insignia
    } else if effects.iter().any(|row| row.kind == E_FISH) {
        Route::Fish
    } else if !names_item && effects.iter().any(|row| row.kind == E_OPEN_LOCK) {
        Route::OpenLock
    } else {
        Route::Ordinary
    }
}

// An item is in SpellCastTargets, never in WriteSpellGoTargets' unit list.
fn short_go(
    guid: u64,
    spell: u32,
    target: u64,
    targets: &SpellCastTargets,
    ammo: Option<(u32, u32)>,
) -> Result<Packet, String> {
    let mut go = if targets.target_flags.get_item().is_some() {
        codec::build_spell_go_units(guid, spell, target, ammo, &[])
    } else {
        codec::build_spell_go(guid, spell, target, ammo)
    };
    go.targets = targets.clone();
    packet(ServerOpcodeMessage::SMSG_SPELL_GO(Box::new(go)))
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    request: &CMSG_CAST_SPELL,
) -> Result<(), Rollback> {
    let caster = super::settled_actor(ctx, guid).map_err(|refusal| {
        Rollback::replies(
            vec![failure(
                ctx,
                guid,
                request.spell,
                CastRefusalReason::Unreported,
            )],
            refusal,
        )
    })?;
    let mut target = request
        .targets
        .target_flags
        .get_unit()
        .map_or(0, |target| target.unit_target.guid());
    let extras = super::spell::CastExtras::read(&request.targets);
    let mut loaded = crate::spell::LoadedSpell::load(ctx, request.spell).ok();
    // The short routes (including fishing, ranged repeat and opening)
    // bypass begin_loaded_cast. Refuse before even the instant START.
    if let Some(spell) = loaded.as_ref() {
        if known(ctx, guid, request.spell).is_ok() {
            crate::spell::cast::rules::prepare(ctx, &caster, &spell.header).map_err(|error| {
                Rollback::replies(vec![failure(ctx, guid, request.spell, error.reason)], error)
            })?;
        }
    }
    refuse_before_start(
        ctx,
        guid,
        request.spell,
        loaded.as_ref().map(|s| &s.header),
        &request.targets,
    )?;
    // Only the empty TARGET_FLAG_SELF mask can borrow the player's selection.
    if request.targets.target_flags.is_empty()
        && loaded.as_ref().is_some_and(|s| {
            s.header.admission_flags & lyracore_shared::spell::taxonomy::admission::SELECT_ENEMY
                != 0
        })
        && known(ctx, guid, request.spell).is_ok()
    {
        target = caster.target_guid;
        if target == 0 || ctx.db.game_world_entity().guid().find(target).is_none() {
            return Err(Rollback::replies(
                vec![failure(
                    ctx,
                    guid,
                    request.spell,
                    CastRefusalReason::BadTargets,
                )],
                "no selected enemy",
            ));
        }
    }
    // HandleCastSpellOpcode checks the requested spellbook rank. The selected
    // rank supplies the cast's effects and cost, even if hidden in the book.
    if let Some(rank) = loaded
        .as_ref()
        .filter(|s| target != 0 && target != guid && crate::spell::area_aura::selects_buff_rank(s))
        .and_then(|buff| {
            let unit = ctx.db.game_world_entity().guid().find(target)?;
            crate::spell::area_aura::rank_for_level(ctx, &buff.header, unit.level)
        })
        .filter(|rank| rank.spell_id != request.spell)
    {
        loaded = crate::spell::LoadedSpell::load(ctx, rank.spell_id).ok();
    }
    let header = loaded.as_ref().map(|spell| &spell.header);
    if header.is_some_and(|spell| {
        !crate::spell::cast::rules::valid_mask(spell, explicit_mask(&request.targets))
            && known(ctx, guid, request.spell).is_ok()
    }) {
        return Err(Rollback::replies(
            vec![failure(
                ctx,
                guid,
                request.spell,
                CastRefusalReason::BadTargets,
            )],
            "invalid spell target mask",
        ));
    }
    let spell = header.map_or(request.spell, |row| row.spell_id);
    let effects = loaded
        .as_ref()
        .map_or(&[][..], |spell| spell.effects.as_slice());
    if let Some(ItemTarget::TradeItem { trade_item }) = request.targets.target_flags.get_item() {
        // CheckCast remembers the spell until both traders accept, without START or GO.
        return crate::trade::offer_spell(ctx, &caster, spell, trade_item.guid(), None).map_err(
            |error| Rollback::replies(vec![failure(ctx, guid, spell, error.reason)], error),
        );
    }
    let names_item = matches!(
        request.targets.target_flags.get_item(),
        Some(ItemTarget::Item { .. })
    );
    let route = route_for(header, effects, names_item);
    if caster.is_flying()
        && !matches!(route, Route::Ordinary)
        && header.is_none_or(|h| crate::spell::cast::rules::needs_dismount(h.attributes))
    {
        return Err(Rollback::replies(
            vec![failure(ctx, guid, spell, CastRefusalReason::NotOnTaxi)],
            "cannot cast in flight",
        ));
    }
    let dest = request
        .targets
        .target_flags
        .get_dest_location()
        .map(|dest| (dest.destination.x, dest.destination.y, dest.destination.z));
    // These carry their item through the cast; any other item-target spell takes the short path.
    let casts_on_item = effects
        .iter()
        .any(|row| row.kind == E_ENCHANT_ITEM_TEMPORARY || (names_item && row.kind == E_OPEN_LOCK));
    let targets_item = !casts_on_item && names_item;
    let feeds_pet = effects
        .iter()
        .any(|row| row.kind == crate::spell::E_FEED_PET);
    // A rollback can answer only this connection. Check position in normal gate order
    // before queuing START so that a refused cast can commit the public interruption alone.
    if let Some(reason) = loaded
        .as_ref()
        .filter(|_| {
            matches!(route, Route::Ordinary) && !names_item && target != 0 && target != guid
        })
        .and_then(|loaded| loaded.position_refusal(ctx, &caster, target))
        .filter(|_| known(ctx, guid, request.spell).is_ok())
    {
        super::spell::position_interruption(ctx, guid, spell, reason);
        return Ok(());
    }
    let mut picked = None;
    if matches!(route, Route::Fish)
        || matches!(route, Route::Ordinary)
            && header.is_none_or(|row| row.ranked_cast_time(ctx, &caster) == 0)
    {
        let short = targets_item || matches!(route, Route::Fish);
        let ammo = super::spell::cast_projectile(ctx, guid, spell);
        let mut start = codec::build_spell_start(guid, spell, 0, target, ammo);
        start.targets = request.targets.clone();
        let start = packet(ServerOpcodeMessage::SMSG_SPELL_START(Box::new(start)))?;
        // A queued strike sends GO at the swing, with no launch event to send peers START.
        // Only short routes also acknowledge immediately.
        if short || effects.iter().any(|row| row.kind == E_NEXT_SWING) {
            super::visibility::broadcast(ctx, guid, start.opcode, start.body, false);
        } else {
            super::send_raw(ctx, connection, start.opcode, start.body, false);
        }
        // Resolved casts acknowledge with GO after reagent payment.
        if short || feeds_pet {
            super::send_raw(
                ctx,
                connection,
                codec::SMSG_CAST_RESULT_OPCODE,
                codec::build_cast_result_ok(request.spell),
                false,
            );
        }
        if short {
            let go = short_go(guid, spell, target, &request.targets, ammo)?;
            super::visibility::broadcast(ctx, guid, go.opcode, go.body, false);
        }
    }
    let result = (|| -> Result<(), CastGateRefusal> {
        known(ctx, guid, request.spell)?;
        if !matches!(route, Route::Ordinary) || feeds_pet {
            crate::spell::cast::resolve::check_spell_tools(ctx, guid, spell)?;
        }
        match route {
            Route::Ranged => crate::actor::ranged_attack(ctx, guid, target, spell),
            Route::Enchant(enchantment) => {
                let slot = item_slot(ctx, guid, request)?;
                crate::professions::enchant_item(ctx, guid, slot, enchantment)?;
                crate::spell::cast::gain_recipe_skill(ctx, guid, spell);
                Ok(())
            }
            Route::Disenchant => {
                // CheckItems rejects missing, foreign, already rolled and prohibited items alike.
                item_slot(ctx, guid, request)
                    .and_then(|slot| crate::professions::disenchant(ctx, guid, slot))
                    .map_err(|err| {
                        CastGateRefusal::other(
                            CastRefusalReason::CannotDisenchant,
                            String::from(err),
                        )
                    })?;
                crate::spell::cast::gain_recipe_skill(ctx, guid, spell);
                Ok(())
            }
            Route::Fish => {
                let row = header.ok_or_else(|| {
                    CastGateRefusal::other(
                        CastRefusalReason::Unreported,
                        "missing fishing spell".to_string(),
                    )
                })?;
                if let Some(bobber) = crate::gameobject::fishing::cast(ctx, &caster, row)? {
                    super::aura::channel_started(ctx, guid, spell, row.duration_ms);
                    super::aura::channel_values(ctx, guid, Some(bobber), spell);
                    if let Some(effect) = effects.iter().find(|e| e.kind == E_FISH) {
                        let entry = codec::ExecuteLog::Target {
                            effect: 50,
                            guid: super::object::client_id(ctx, bobber),
                        };
                        super::spell::execute_log(
                            ctx,
                            guid,
                            spell,
                            &[(effect.effect_index, entry)],
                        );
                    }
                } else {
                    // EffectTransmitted reports NOT_FISHABLE after the cast completes.
                    const NOT_FISHABLE: u8 = 52;
                    super::send_raw(
                        ctx,
                        connection,
                        codec::SMSG_CAST_RESULT_OPCODE,
                        failure_body(ctx, guid, spell, NOT_FISHABLE),
                        false,
                    );
                    super::aura::channel_ended(ctx, guid);
                }
                Ok(())
            }
            Route::Insignia => {
                use lyracore_protocol::messages::vanilla::SpellCastTargets_SpellCastTargetFlags_Corpse as CorpseTarget;
                let victim = match request.targets.target_flags.get_corpse() {
                    Some(CorpseTarget::Corpse { corpse }) => corpse.guid(),
                    Some(CorpseTarget::PvpCorpse { pvp_corpse }) => pvp_corpse.guid(),
                    None => target,
                };
                crate::battleground::start_insignia(ctx, &caster, spell, victim, extras)
            }
            Route::OpenLock => open_lock(
                ctx,
                &caster,
                effects
                    .iter()
                    .find(|e| e.kind == E_OPEN_LOCK)
                    .expect("OpenLock route requires an opening effect"),
                &request.targets,
            )
            .map(|object| picked = object),
            Route::Ordinary => {
                let casts_on_object = crate::spell::cast::resolve::targets_object(effects);
                if casts_on_item || casts_on_object {
                    let target = if casts_on_object {
                        object_target(ctx, &request.targets)?
                    } else {
                        item_target(ctx, guid, request)
                            .map_err(|refusal| {
                                CastGateRefusal::other(
                                    CastRefusalReason::ItemGone,
                                    String::from(refusal),
                                )
                            })?
                            .guid
                    };
                    crate::spell::begin_cast(
                        ctx,
                        &crate::spell::CastRequest {
                            client_initiated: true,
                            extras,
                            item_target: Some(target),
                            ..crate::spell::CastRequest::new(guid, spell, caster.level as u8, guid)
                        },
                        crate::spell::CreatureSpellCasterAdmission::Living,
                    )
                    .map(|_| ())
                } else if targets_item || feeds_pet {
                    let slot = item_slot(ctx, guid, request).map_err(|refusal| {
                        if feeds_pet {
                            CastGateRefusal::other(
                                CastRefusalReason::BadTargets,
                                String::from(refusal),
                            )
                        } else {
                            refusal.into()
                        }
                    })?;
                    crate::creatures::apply_item_target_spell(ctx, guid, spell, slot)
                } else if spell != request.spell || extras.is_some() {
                    if dest
                        .is_some_and(|(x, y, z)| !(x.is_finite() && y.is_finite() && z.is_finite()))
                    {
                        return Err("non-finite cast destination".to_string().into());
                    }
                    crate::spell::begin_cast(
                        ctx,
                        &crate::spell::CastRequest {
                            client_initiated: true,
                            extras,
                            explicit_self: target == guid,
                            dest,
                            ..crate::spell::CastRequest::new(
                                guid,
                                spell,
                                caster.level as u8,
                                if target == 0 && spell == request.spell {
                                    guid
                                } else {
                                    target
                                },
                            )
                        },
                        crate::spell::CreatureSpellCasterAdmission::Living,
                    )
                    .map(|_| ())
                } else if let Some((x, y, z)) = dest {
                    crate::spell::apply_cast_spell_at(ctx, &caster, spell, target, x, y, z)
                } else if effects.iter().any(|row| row.kind == E_DUEL) {
                    crate::duel::cast_challenge(ctx, caster, spell, target)
                } else {
                    crate::spell::do_cast_spell(ctx, caster, spell, target)
                }
            }
        }
    })();
    if let Err(refusal) = result {
        if matches!(route, Route::Ranged) {
            let response = failure(ctx, guid, spell, refusal.reason);
            // Ranged Gates precede all writes; a refused retarget still cancels the old repeat loop.
            crate::spell::scheduler::cancel_repeat(ctx, guid, 0);
            super::send_raw(ctx, connection, response.opcode, response.body, false);
            return Ok(());
        }
        // vmangos Spell::prepare reports a failed CheckCast before SMSG_SPELL_START, so the
        // rolled-back prelude is not sent again.
        let mut replies = Vec::new();
        if let Some(item_refusal) = refusal.item_refusal {
            replies.push(super::inventory::item_refusal_packet(item_refusal));
        }
        if let Some(pet_refusal) = refusal.pet_refusal {
            replies.push(super::pet::tame_failure_packet(pet_refusal));
        }
        append_cast_failure(
            &mut replies,
            guid,
            request.spell,
            refusal.reason,
            failure_body(ctx, guid, request.spell, cast_result(refusal.reason)),
        )?;
        return Err(Rollback::replies(replies, refusal));
    }
    match route {
        Route::Ordinary | Route::Fish | Route::Insignia => {}
        // The timed cast's own events send its START, and its GO when it completes.
        Route::OpenLock if picked.is_none() => {}
        _ => {
            let target = picked.map_or(target, |object| super::object::client_id(ctx, object));
            let ammo = super::spell::cast_projectile(ctx, guid, spell);
            let mut start = codec::build_spell_start(guid, spell, 0, target, ammo);
            if picked.is_none() {
                start.targets = request.targets.clone();
            }
            let targets = start.targets.clone();
            let start = packet(ServerOpcodeMessage::SMSG_SPELL_START(Box::new(start)))?;
            super::visibility::broadcast(ctx, guid, start.opcode, start.body, false);
            if !matches!(route, Route::Ranged) {
                super::send_raw(
                    ctx,
                    connection,
                    codec::SMSG_CAST_RESULT_OPCODE,
                    codec::build_cast_result_ok(request.spell),
                    false,
                );
                let go = short_go(guid, spell, target, &targets, ammo)?;
                super::visibility::broadcast(ctx, guid, go.opcode, go.body, false);
            }
        }
    }
    if let Some(object) = picked {
        let client_guid = super::object::client_id(ctx, object);
        crate::gameobject::use_picked_chest(ctx, guid, object)?;
        if let Some(effect) = effects.iter().find(|e| e.kind == E_OPEN_LOCK) {
            super::spell::execute_log(
                ctx,
                guid,
                spell,
                &[crate::items::lock_log(effect, client_guid)],
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_protocol::messages::vanilla::{
        SpellCastTargets_SpellCastTargetFlags, SpellCastTargets_SpellCastTargetFlags_Unit,
    };
    use lyracore_protocol::messages::Guid;

    #[test]
    fn every_cast_refusal_reason_reports_its_1_12_1_cast_result() {
        use CastRefusalReason as R;
        for (reason, code) in [
            (R::Unreported, 0x17),
            (R::NoPower, 0x4D),
            (R::Interrupted, 0x23),
            (R::CasterAuraState, 0x12),
            (R::TargetAuraState, 0x67),
            (R::NotReady, 0x3C),
            (R::NotStanding, 0x3E),
            (R::SpellInProgress, 0x61),
            (R::SpellUnavailable, 0x63),
            (R::CantCastOnTapped, 0x0E),
            (R::AuraBounced, 0x07),
            (R::OnlyBattlegrounds, 0x87),
            (R::NotOnTaxi, 0x3A),
            (R::TargetNotDead, 110),
            (R::TargetNotLooted, 112),
            (R::TargetUnskinnable, 116),
            (R::Rooted, 95),
            (R::NoPath, 50),
            (R::TargetIsPlayer, 109),
            (R::RequiresSpellFocus, 94),
            (R::CannotDisenchant, 12),
            (R::DamageImmune, 140),
            (R::ChestInUse, 21),
            (R::NotTradeable, 0x3F),
            (R::OutOfRange, 0x59),
            (R::TooClose, 0x76),
            (R::NotInFront, 0x7C),
            (R::NoLineOfSight, 0x2A),
            (R::NoAmmo, 0x43),
            (R::NeedExoticAmmo, 0x31),
            (R::WrongStance, 0x56),
            (R::NotShapeshift, 0x3D),
            (R::NotBehind, 0x33),
            (R::NotStealthed, 0x57),
            (R::NoComboPoints, 0x46),
            (R::SchoolLocked, 0x3C),
            (R::ReactWindowClosed, 0x12),
            (R::Stunned, 0x64),
            (R::Confused, 0x16),
            (R::Fleeing, 0x1E),
            (R::Silenced, 0x60),
            (R::EquippedItem, 0x18),
            (R::EquippedItemClass, 0x19),
            (R::EquippedItemClassMainhand, 0x1A),
            (R::EquippedItemClassOffhand, 0x1B),
            (R::MainhandEmpty, 0x2D),
            (R::EnchantError, 0x1C),
            (R::TargetFriendly, 0x6B),
            (R::Pacified, 0x5A),
            (R::LevelTooLow, 0x29),
            (R::TargetLevelTooLow, 0x2b),
            (R::CasterDead, 0x13),
            (R::TargetDead, 0x65),
            (R::BadTargets, 0x0A),
            (R::BadImplicitTargets, 0x09),
            (R::MountWhileDead, 0x13),
            (R::AffectingCombat, 0x00),
            (R::OnlyIndoors, 0x52),
            (R::OnlyMounted, 0x53),
            (R::OnlyUnderwater, 0x58),
            (R::Moving, 0x2E),
            (R::CasterNotInFront, 0x36),
            (R::TargetAffectingCombat, 0x66),
            (R::TargetNoPockets, 0x72),
            (R::TargetNoWeapons, 0x73),
            (R::TargetInCombat, 0x6C),
            (R::MountIndoors, 0x55),
            (R::MountInDeepWater, 0x50),
            (R::ItemGone, 0x26),
            (R::NoDueling, 0x47),
            (R::NotOnTransport, 0x3B),
            (R::TargetDueling, 0x68),
            (R::NoChargesRemain, 0x44),
            (R::TargetNotInInstance, 0x7F),
            (R::MissingReagent, 0x28),
            (R::ItemNotReady, 0x28),
            (R::AlreadyHaveSummon, 0x05),
            (R::NoPet, 0x4C),
            (R::WrongPetFood, 0x7D),
            (R::FoodLowLevel, 0x1F),
            (R::Fizzle, 0x1D),
            (R::NotHere, 0x35),
            (R::TryAgain, 0x7A),
            (R::AlreadyBeingTamed, 0x03),
            (R::TooManySkills, 0x89),
            (R::TrainingPoints, 0x79),
            (R::NotKnown, 0x38),
            (R::AlreadyHaveCharm, 0x04),
            (R::Charmed, 0x14),
            (R::TargetLevelTooHigh, 0x20),
            (R::CantBeCharmed, 0x0B),
            (R::AlreadyOpen, 0x06),
            (R::LowCastLevel, 0x2C),
            (R::NothingToDispel, 0x4E),
            (R::RequiresArea, 0x5D),
            (R::NoMountsAllowed, 0x4B),
        ] {
            assert_eq!(cast_result(reason), code, "{reason:?}");
        }
    }

    fn spell_with(cast_flags: u32, is_negative: bool) -> Spell {
        Spell {
            cast_flags,
            is_negative,
            ..Spell::blank(133, "Fixture")
        }
    }

    #[test]
    fn a_spell_flagged_by_the_importer_refuses_its_caster_as_target() {
        let header = spell_with(CAST_FLAG_REFUSES_SELF_CAST, true);
        assert!(refuses_self_cast(Some(&header), 7, 7));
        assert!(!refuses_self_cast(Some(&header), 7, 8));
        assert!(!refuses_self_cast(Some(&header), 7, 0));
    }

    #[test]
    fn a_negative_polarity_alone_does_not_refuse_the_caster() {
        let header = spell_with(0, true);
        assert!(!refuses_self_cast(Some(&header), 7, 7));
        assert!(!refuses_self_cast(None, 7, 7));
    }

    #[test]
    fn an_empty_target_mask_selects_the_caster() {
        assert_eq!(selected_unit(&SpellCastTargets::default(), 7), 7);
        let unit = SpellCastTargets {
            target_flags: SpellCastTargets_SpellCastTargetFlags::new_unit(
                SpellCastTargets_SpellCastTargetFlags_Unit {
                    unit_target: Guid::new(8),
                },
            ),
        };
        assert_eq!(selected_unit(&unit, 7), 8);
    }

    #[test]
    fn only_target_relative_position_errors_interrupt_before_the_cast_result() {
        use CastRefusalReason as R;
        for (reason, code) in [(R::NotBehind, 0x33), (R::CasterNotInFront, 0x36)] {
            let mut replies = Vec::new();
            append_cast_failure(
                &mut replies,
                7,
                1776,
                reason,
                reported_failure(1776, None, cast_result(reason), None),
            )
            .unwrap();
            assert_eq!(replies.len(), 2);
            assert_eq!(replies[0].opcode, 0x02A6);
            assert_eq!(
                replies[0].body,
                [&7u64.to_le_bytes()[..], &1776u32.to_le_bytes()].concat()
            );
            assert_eq!(replies[1].opcode, 0x0130);
            assert_eq!(replies[1].body.last(), Some(&code));
        }
        let mut replies = Vec::new();
        append_cast_failure(
            &mut replies,
            7,
            1776,
            R::NotInFront,
            reported_failure(1776, None, cast_result(R::NotInFront), None),
        )
        .unwrap();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].opcode, 0x0130);
    }

    #[test]
    fn a_short_enchant_names_the_item_without_inventing_a_self_hit() {
        let targets = SpellCastTargets {
            target_flags: SpellCastTargets_SpellCastTargetFlags::new_item(ItemTarget::Item {
                item: Guid::new(0x4000_0000_0000_0007),
            }),
        };
        let go = short_go(1, 42, 0, &targets, None).unwrap();
        assert_eq!(&go.body[10..], &[0, 0, 16, 0, 0x81, 7, 0x40]);
    }

    #[test]
    fn failure_reporting_respects_passive_suppression_and_zero_arguments() {
        let mut header = spell_with(0, false);
        let code = codec::cast_failure::NOT_READY;
        assert_eq!(
            reported_failure(133, Some(&header), code, Some(0)),
            [133, 0, 0, 0, 2, 0x3c, 0, 0, 0, 0]
        );
        header.attributes |= crate::spell::SPELL_ATTR_PASSIVE;
        assert_eq!(
            reported_failure(133, Some(&header), code, Some(1)),
            [133, 0, 0, 0, 2, 0x17, 1, 0, 0, 0]
        );
        header.attributes_ex_2 |= 0x80;
        assert_eq!(
            reported_failure(133, Some(&header), code, Some(1)),
            [133, 0, 0, 0, 0]
        );
    }

    #[test]
    fn a_refused_cast_sends_its_reason_in_smsg_cast_result() {
        assert_eq!(
            reported_failure(133, None, cast_result(CastRefusalReason::NoPower), None),
            [133, 0, 0, 0, 0x02, 0x4D]
        );
    }
}

// Reconstruct the verifiable flags the decoder retains. Other flags still
// distinguish a non-empty target from a spell that permits no target at all.
pub(super) fn explicit_mask(targets: &SpellCastTargets) -> u32 {
    use lyracore_protocol::messages::vanilla::SpellCastTargets_SpellCastTargetFlags_Corpse as Corpse;
    let t = &targets.target_flags;
    let mut mask = 0;
    if t.get_unit().is_some() {
        mask |= 2;
    }
    if t.get_source_location().is_some() {
        mask |= 0x20;
    }
    if t.get_dest_location().is_some() {
        mask |= 0x40;
    }
    if matches!(t.get_gameobject(), Some(GoTarget::Gameobject { .. })) {
        mask |= 0x800;
    }
    mask |= match t.get_item() {
        Some(ItemTarget::Item { .. }) => 0x10,
        Some(ItemTarget::TradeItem { .. }) => 0x1000,
        None => 0,
    };
    mask |= match t.get_corpse() {
        Some(Corpse::Corpse { .. }) => 0x8000,
        Some(Corpse::PvpCorpse { .. }) => 0x200,
        None => 0,
    };
    if mask == 0 && !t.is_empty() {
        1
    } else {
        mask
    }
}
