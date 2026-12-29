use lyracore_shared::constants::{creature_traits, unit_flags};
use spacetimedb::{table, ReducerContext, Table, TimeDuration};

use crate::{
    game_creature_template, game_skinning_loot, game_spell, game_threat, game_world_entity,
    WorldEntity,
};

pub(crate) const RESPAWN_MICROS: i64 = 15_000_000;

pub(crate) const DRAIN_SOUL_SPELL_ID: u32 = 1120;
pub(crate) const SOUL_SHARD_ENTRY: u32 = 6265;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CreatureDeathAttribution {
    source_guid: Option<u64>,
    reward_guid: Option<u64>,
}

impl CreatureDeathAttribution {
    fn credited(killer_guid: Option<u64>) -> Self {
        Self {
            source_guid: killer_guid,
            reward_guid: killer_guid,
        }
    }

    fn suicide(creature_guid: u64) -> Self {
        Self {
            source_guid: Some(creature_guid),
            reward_guid: None,
        }
    }
}

pub(crate) fn force_creature_death(ctx: &ReducerContext, creature_guid: u64) -> bool {
    kill_creature_with_attribution(
        ctx,
        creature_guid,
        CreatureDeathAttribution::suicide(creature_guid),
    )
}

use super::*;

pub(crate) fn kill_creature(ctx: &ReducerContext, target_guid: u64, killer: Option<u64>) -> bool {
    kill_creature_with_attribution(ctx, target_guid, CreatureDeathAttribution::credited(killer))
}

pub(super) fn kill_creature_by(
    ctx: &ReducerContext,
    target_guid: u64,
    source_guid: Option<u64>,
    reward_guid: Option<u64>,
) -> bool {
    kill_creature_with_attribution(
        ctx,
        target_guid,
        CreatureDeathAttribution {
            source_guid,
            reward_guid,
        },
    )
}

/// Creature::SendZoneUnderAttackMessage shares one cooldown across maps and teams.
#[table(accessor = game_area_attack_alert, name = "volatile_game_area_attack_alert")]
pub struct AreaAttackAlert {
    #[primary_key]
    pub area_id: u32,
    pub sent_seconds: u64,
}

crate::outside_table_catalog!(game_area_attack_alert);

fn alerts_defenders(traits: u32, template_flags: u32) -> bool {
    traits & creature_traits::GUARD != 0 || template_flags & unit_flags::PVP != 0
}

fn alert_due(previous: Option<u64>, now: u64) -> bool {
    previous.is_none_or(|last| now.saturating_sub(last) > 10)
}

fn alert_area(terrain: Option<u32>, linked_zone: impl FnOnce() -> Option<u32>) -> u32 {
    terrain.or_else(linked_zone).unwrap_or_default()
}

fn alert_defenders(
    ctx: &ReducerContext,
    target: &WorldEntity,
    tagger: Option<u64>,
    killer: Option<u64>,
) {
    let entities = ctx.db.game_world_entity();
    let player = |guid| entities.guid().find(guid).filter(|unit| unit.is_player());
    let Some(tap_race) = tagger
        .and_then(player)
        .map(|unit| unit.race())
        .or_else(|| {
            crate::native::pvp::remote_kill::report(ctx, tagger?)
                .filter(|p| p.online)
                .map(|p| p.race)
        })
        .or_else(|| {
            let source = entities.guid().find(killer?)?;
            player(crate::pvp::affecting_character(ctx, &source)?.guid).map(|unit| unit.race())
        })
    else {
        return;
    };
    let at = crate::world::position(ctx, target);
    use crate::game_map;
    let area_id = alert_area(
        crate::terrain::area_id_at_height(ctx, target.map_id, at.x, at.y, at.z),
        || {
            ctx.db
                .game_map()
                .id()
                .find(target.map_id)
                .map(|map| map.linked_zone)
        },
    );
    crate::native::pvp::zone_under_attack(ctx, target, tap_race, area_id);
}

/// The Realm Shard serializes deaths from every World Shard by area alone.
pub(crate) fn reserve_alert(ctx: &ReducerContext, area_id: u32, sent_seconds: u64) -> bool {
    let alerts = ctx.db.game_area_attack_alert();
    let previous = alerts.area_id().find(area_id);
    if !alert_due(previous.as_ref().map(|row| row.sent_seconds), sent_seconds) {
        return false;
    }
    let alert = AreaAttackAlert {
        area_id,
        sent_seconds,
    };
    if previous.is_some() {
        alerts.area_id().update(alert);
    } else {
        alerts.insert(alert);
    }
    true
}

/// Unit::Kill clears the tap and pays only the killing Character below the threshold.
/// A wild summon with creator loot keeps its tap and pays its creator instead.
fn below_damage_threshold(
    ctx: &ReducerContext,
    target: &mut WorldEntity,
    template: Option<&crate::CreatureTemplate>,
    reward_source: Option<u64>,
) -> (Option<crate::loot::tag::DeathEntitlement>, bool) {
    use crate::creatures::eventai::mobility::game_creature_ai_summon_origin;
    use crate::loot::tag::DeathEntitlement;
    use lyracore_shared::constants::unit_dynamic_flags;
    let entities = ctx.db.game_world_entity();
    if template.is_some_and(|t| t.creator_loot) {
        let creator = ctx
            .db
            .game_creature_ai_summon_origin()
            .creature_guid()
            .find(target.guid)
            .and_then(|origin| entities.guid().find(origin.creator_guid))
            .filter(|unit| {
                unit.is_player()
                    && crate::helpers::in_same_partition(unit, target.map_id, target.instance_id)
            });
        if let Some(creator) = creator {
            return (Some(DeathEntitlement::solo(creator.guid)), true);
        }
    }
    crate::loot::tag::clear(ctx, target.guid);
    target.dynamic_flags &= !(unit_dynamic_flags::TAPPED | unit_dynamic_flags::TAPPED_BY_PLAYER);
    let killer = reward_source.filter(|guid| {
        entities
            .guid()
            .find(*guid)
            .is_some_and(|unit| unit.is_player())
    });
    (killer.map(DeathEntitlement::solo), false)
}

fn notify_killer(ctx: &ReducerContext, killer: u64, victim: u64) {
    let Some(source) = ctx.db.game_world_entity().guid().find(killer) else {
        return;
    };
    let Some(tap) = crate::pvp::affecting_character(ctx, &source) else {
        return;
    };
    let group = crate::group::active_group_of(ctx, tap.guid).map(|member| member.group_id);
    crate::native::combat::party_kill(ctx, tap.guid, victim, group);
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep attribution, reward distribution and death callbacks in kill order"
)]
fn kill_creature_with_attribution(
    ctx: &ReducerContext,
    target_guid: u64,
    attribution: CreatureDeathAttribution,
) -> bool {
    let _recipients = crate::native::hold_recipients();
    let _auras = crate::pass::hold_auras();
    let killer = attribution.source_guid;
    let reward_source = attribution.reward_guid;
    let entities = ctx.db.game_world_entity();
    let Some(mut target) = entities.guid().find(target_guid) else {
        return false;
    };
    if target.is_player() || target.dead {
        return false;
    }
    clear_lethal_damage_floor(ctx, target_guid);
    // A charmed creature dies as its own creature: its charm ends first and keeps its Loot Tag, so
    // the tag's side gets its loot and experience.
    if target.owner_guid != 0 && crate::spell::charm::release_dying(ctx, target_guid) {
        let Some(freed) = entities.guid().find(target_guid) else {
            return false;
        };
        target = freed;
    }
    if target.owner_guid != 0 {
        if let Some(source) = killer.filter(|&guid| guid != target_guid) {
            notify_killer(ctx, source, target_guid);
        }
        let guardian = crate::creatures::guardian::die(ctx, target_guid);
        if guardian {
            if let Some(entitlement) = creator_entitlement(ctx, &target) {
                if let Some(mut corpse) = entities.guid().find(target_guid) {
                    roll_corpse_loot(ctx, &mut corpse, 0, Some(&entitlement));
                    corpse.update(ctx);
                }
            }
        }
        crate::creatures::begin_death_dispatch(ctx, target_guid, killer);
        let pet_corpse = !guardian && crate::creatures::on_pet_death(ctx, target_guid);
        super::engage::disengage_after_kill(ctx, target_guid, killer);
        if !guardian {
            crate::spell::break_channel(ctx, target_guid);
            crate::spell::remove_auras_on_death(ctx, target_guid);
            // Totem::UnSummon plays the animation while viewers still hold
            // the unit. The common teardown below deletes it after that packet.
            if !pet_corpse
                && crate::creatures::eventai::mobility::totem_slot(ctx, target_guid).is_none()
            {
                crate::WorldEntity::delete(ctx, target_guid);
            }
        }
        if !pet_corpse {
            crate::creatures::clear_live_pet_kind(ctx, target_guid);
        }
        crate::creatures::distraction::clear(ctx, target_guid);
        crate::hooks::fire_on_death(
            ctx,
            &crate::hooks::DeathPayload {
                victim_guid: target_guid,
                killer_guid: killer.unwrap_or(0),
                victim_is_player: false,
            },
        );
        crate::creatures::finish_death_dispatch(ctx, target_guid, killer);
        if guardian || pet_corpse {
            crate::loot::tag::clear(ctx, target_guid);
        } else {
            // After the hooks: the teardown deletes the summon origin `OnSummonedDeath` reads.
            crate::creatures::despawn_creature_entity(ctx, target_guid);
        }
        return true;
    }
    crate::creatures::leg::stop(ctx, &mut target);
    let victim_entry = target.entry;
    let victim_level = target.level;
    let victim_map = target.map_id;
    let victim_instance = target.instance_id;
    let current_target_guid = target.target_guid;
    // Resolve the Loot Tag while live; death hooks still need its reward ceiling.
    let template = ctx.db.game_creature_template().entry().find(target.entry);
    let raid_corpse = template
        .as_ref()
        .is_some_and(|t| t.traits & creature_traits::CORPSE_RAID != 0);
    let share = crate::loot::tag::damage_share(ctx, target_guid, raid_corpse);
    let (entitlement, allows_loot) = if share == 0.0 {
        below_damage_threshold(ctx, &mut target, template.as_ref(), reward_source)
    } else {
        (
            crate::loot::tag::kill_entitlement(ctx, &target, reward_source)
                .or_else(|| creator_entitlement(ctx, &target)),
            true,
        )
    };
    if let Some(tap) = entitlement.as_ref() {
        crate::native::combat::party_kill(ctx, tap.tagger_guid, target_guid, tap.group_id);
    } else if let Some(source) = killer.filter(|&guid| guid != target_guid) {
        notify_killer(ctx, source, target_guid);
    }
    let kill_recipients = entitlement
        .as_ref()
        .map(|entitlement| entitlement.recipients.as_slice())
        .unwrap_or_default();
    // vmangos pays a kill's reputation before its experience.
    if let Some(entitlement) = entitlement.as_ref() {
        if entitlement.group_id.is_none() && entitlement.recipients.is_empty() && share > 0.0 {
            crate::native::pvp::remote_kill::send(ctx, entitlement.tagger_guid, &target, share);
        }
        crate::reputation::reward_kill(ctx, &target, entitlement);
    }
    if template
        .as_ref()
        .is_some_and(|t| alerts_defenders(t.traits, t.unit_flags))
    {
        alert_defenders(
            ctx,
            &target,
            entitlement.as_ref().map(|tag| tag.tagger_guid),
            killer,
        );
    }
    if let Some(entitlement) = entitlement.as_ref() {
        award_tag_rewards(
            ctx,
            &target,
            template.as_ref(),
            entitlement,
            share,
            template
                .as_ref()
                .is_some_and(|t| t.civilian || t.racial_leader)
                && crate::honor::has_no_pvp_credit(ctx, target.guid),
        );
    }
    if let Some(source) = killer {
        let eligible =
            !target.no_kill_reward && template.as_ref().is_none_or(|t| t.xp_multiplier != 0.0);
        crate::spell::proc::killing_blow(ctx, source, &target, eligible);
    }
    crate::raid_lockout::creature_died(ctx, &target, killer, kill_recipients);
    crate::creatures::onyxia::died(ctx, &target);
    crate::creatures::ouro::died(ctx, &target);
    crate::creatures::blackwing::died(ctx, &target);
    crate::creatures::brood_afflictions::reset(ctx, &target);
    crate::creatures::nefarian::reset(ctx, &target);
    crate::instance::molten_core::creature_died(ctx, &target);
    let devoured = crate::creatures::aq_actors::devour(ctx, &target);
    let no_loot = crate::creatures::regional_ai::no_loot(ctx, &target, killer);
    roll_corpse_loot(
        ctx,
        &mut target,
        template.as_ref().map_or(0, |row| row.skin_loot_id),
        entitlement
            .as_ref()
            .filter(|_| allows_loot && !devoured && !no_loot),
    );
    target.health = 0;
    // From this update onward the kill recipient supplies the wire bits.
    // Clearing the live tap after death callbacks must not emit another update.
    use lyracore_shared::constants::unit_dynamic_flags::{TAPPED, TAPPED_BY_PLAYER};
    target.dynamic_flags &= !(TAPPED | TAPPED_BY_PLAYER);
    // Unit::SetDeathState calls CombatStop before marking the corpse.
    // The deferred update below must already contain the final flags.
    target.unit_flags &= !unit_flags::IN_COMBAT;
    target.combat_until_ms = 0;
    target.target_guid = 0;
    target.npc_flags = 0;
    target.dead = true;
    crate::creatures::arm_corpse(ctx, &target);
    // Unit::Kill stops attacks before exposing lootable corpse flags.
    let corpse = crate::native::combat::damage_log(ctx);
    crate::native::combat::during_death(|| {
        target.update(ctx);
    });
    if devoured {
        let _ = crate::creatures::eventai::mobility::force_despawn(ctx, target_guid, 4000);
    }
    crate::creatures::begin_death_dispatch(ctx, target_guid, killer);
    // Snapshot threat before disengage clears the ledger used by death hooks.
    let threat_snapshot: Vec<(u64, i64)> = ctx
        .db
        .game_threat()
        .by_creature()
        .filter(&target_guid)
        .map(|t| (t.source_guid, t.threat))
        .collect();
    super::engage::disengage_after_kill(ctx, target_guid, killer);
    drop(corpse);
    crate::combo::forget(ctx, target_guid);
    crate::threat::clear_taunt_lock(ctx, target_guid);
    crate::spell::break_channel(ctx, target_guid);
    crate::spell::remove_auras_on_death(ctx, target_guid);
    crate::creatures::rest::clear_death_motion(ctx, target_guid, template.as_ref());
    if let Some(killer_guid) = killer {
        if !is_engaged(ctx, killer_guid) {
            if let Some(mut k) = entities.guid().find(killer_guid) {
                if k.is_player() {
                    if k.in_combat() {
                        super::engage::check_after_kill(ctx, &mut k);
                        k.update(ctx);
                    }
                } else {
                    k.combat_until_ms = crate::time::now_ms(ctx);
                    k.update(ctx);
                }
            }
        }
    }
    // Run hooks after death state is settled so handlers observe the complete transition.
    crate::hooks::fire_on_death(
        ctx,
        &crate::hooks::DeathPayload {
            victim_guid: target_guid,
            killer_guid: killer.unwrap_or(0),
            victim_is_player: false,
        },
    );
    crate::hooks::fire_on_creature_death(
        ctx,
        &crate::hooks::CreatureDeathPayload {
            creature_guid: target_guid,
            entry: victim_entry,
            instance_id: victim_instance,
            killer_guid: killer.unwrap_or(0),
            current_target_guid,
            threat_snapshot,
        },
    );
    for &killer_guid in kill_recipients {
        crate::hooks::fire_on_kill(
            ctx,
            &crate::hooks::KillPayload {
                killer_guid,
                victim_guid: target_guid,
                victim_entry,
                victim_level,
            },
        );
    }
    crate::creatures::finish_death_dispatch(ctx, target_guid, killer);
    if victim_map == 30 {
        crate::battleground::creature_died(
            ctx,
            victim_instance,
            target_guid,
            victim_entry,
            reward_source,
        );
    }
    // Clear the Loot Tag only after every synchronous death callback has observed it.
    crate::loot::tag::clear(ctx, target_guid);
    // A failed egg phase can start a new life on this GUID immediately.
    crate::instance::blackwing_lair::creature_died(
        ctx,
        victim_map,
        victim_instance,
        victim_entry,
        target_guid,
    );
    true
}

pub(crate) fn award_tag_rewards(
    ctx: &ReducerContext,
    target: &WorldEntity,
    template: Option<&crate::CreatureTemplate>,
    entitlement: &crate::loot::tag::DeathEntitlement,
    share: f32,
    honorless: bool,
) {
    let target_guid = target.guid;
    let gives_xp =
        template.is_none_or(crate::CreatureTemplate::gives_kill_xp) && !target.no_kill_reward;
    let recipients = entitlement.recipients.as_slice();
    crate::xp::award_kill_xp(ctx, target, template, gives_xp, entitlement, share);
    for recipient in entitlement.quest_credited() {
        crate::quest::credit_kill(ctx, recipient, target.entry, target_guid);
    }
    if !honorless {
        crate::honor::creature_killed(ctx, target, template, recipients);
    }
}

/// Unit::Kill falls back to the spell's original player creator even when no
/// player dealt the lethal damage (for example a target dummy's timed death).
fn creator_entitlement(
    ctx: &ReducerContext,
    target: &WorldEntity,
) -> Option<crate::loot::tag::DeathEntitlement> {
    use crate::creatures::eventai::mobility::game_creature_ai_summon_origin;
    let origin = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(target.guid)?;
    if origin.created_by_spell == 0
        || origin.creator_guid == 0
        || !ctx
            .db
            .game_creature_template()
            .entry()
            .find(target.entry)?
            .creator_loot
    {
        return None;
    }
    let creator = crate::pass::unit(ctx, origin.creator_guid)?;
    creator_reward(target, &creator)
}

fn creator_reward(
    target: &WorldEntity,
    creator: &WorldEntity,
) -> Option<crate::loot::tag::DeathEntitlement> {
    (creator.is_player()
        && (creator.map_id, creator.instance_id) == (target.map_id, target.instance_id))
        .then(|| crate::loot::tag::DeathEntitlement {
            tagger_guid: creator.guid,
            group_id: None,
            recipients: vec![creator.guid],
            fallen: Vec::new(),
        })
}

#[test]
fn creator_loot_follows_the_original_player_on_the_same_map() {
    let mut creator = crate::helpers::tests::entity(1, 0, 0, 0, 0);
    creator.type_mask = lyracore_shared::constants::type_mask::PLAYER;
    let mut dummy = crate::helpers::tests::entity(2, 0, 0, 0, 0);
    dummy.entry = 2673;
    dummy.owner_guid = 3;
    let reward = creator_reward(&dummy, &creator).unwrap();
    assert_eq!(reward.recipients, vec![1]);
    assert_eq!(reward.group_id, None);
    creator.instance_id += 1;
    assert!(creator_reward(&dummy, &creator).is_none());
}

fn roll_corpse_loot(
    ctx: &ReducerContext,
    target: &mut WorldEntity,
    skin_loot_id: u32,
    entitlement: Option<&crate::loot::tag::DeathEntitlement>,
) {
    let target_guid = target.guid;
    target.unit_flags &= !unit_flags::SKINNABLE;
    if target.pickpocketed {
        crate::native::loot::close_source(ctx, target_guid);
        target.pickpocketed = false;
    }
    crate::loot::purge_corpse_residue(ctx, target_guid);
    let Some(entitlement) = entitlement
        .filter(|_| !crate::creatures::breen::unrewarded(ctx, target))
        .filter(|_| !crate::gameobject::endurance::unrewarded(ctx, target))
        .filter(|_| !crate::encounter::dungeons::dire_maul::tribute::forfeits_loot(ctx, target))
    else {
        target.money = 0;
        target.dynamic_flags &= !lyracore_shared::constants::unit_dynamic_flags::LOOTABLE;
        return;
    };
    let mut looters = crate::loot::tag::record_corpse_kill(ctx, target_guid, entitlement);
    // Creature::SetDeathState requires a recipient even when body loot rolls empty.
    if skin_loot_id != 0
        && ctx
            .db
            .game_skinning_loot()
            .by_skin()
            .filter(skin_loot_id)
            .next()
            .is_some()
    {
        target.unit_flags |= unit_flags::SKINNABLE;
    }
    let dropped = crate::loot::roll_creature_loot(ctx, target, &looters);
    let loot = target.money;
    if let Some(group) = entitlement.group_id {
        looters.retain(|&guid| entitlement.takes_turns(guid));
        crate::loot::apply_group_loot_rules(ctx, target_guid, group, &looters);
    }
    // A sole roller may already have taken the last item.
    if loot > 0 || (dropped && !crate::loot::corpse_is_looted(ctx, target_guid, loot)) {
        target.dynamic_flags |= lyracore_shared::constants::unit_dynamic_flags::LOOTABLE;
    }
}

// vmangos SPELL_ATTR_EX3_NO_DURABILITY_LOSS, kept in `attributes_ex_3`.
const SPELL_ATTR_EX3_NO_DURABILITY_LOSS: u32 = 0x0000_0020;

/// A Character dies to a hit. vmangos `Unit::Kill` spares the death durability loss when a Character
/// dealt or controls the hit, the victim included, or the spell has NO_DURABILITY_LOSS.
pub(crate) fn kill_player_by_hit(
    ctx: &ReducerContext,
    victim_guid: u64,
    attacker_guid: u64,
    spell_id: u32,
) -> bool {
    let character_hit = ctx
        .db
        .game_world_entity()
        .guid()
        .find(attacker_guid)
        .is_some_and(|attacker| crate::pvp::affecting_character(ctx, &attacker).is_some());
    let spell_spares = ctx
        .db
        .game_spell()
        .spell_id()
        .find(spell_id)
        .is_some_and(|spell| spell.attributes_ex_3 & SPELL_ATTR_EX3_NO_DURABILITY_LOSS != 0);
    let durability_loss = if character_hit || spell_spares {
        DurabilityLoss::Spared
    } else {
        DurabilityLoss::Applied
    };
    if spell_id == 27965 && finish_redemption(ctx, victim_guid) {
        return true;
    }
    kill_character(
        ctx,
        victim_guid,
        attacker_guid,
        Some(Blow {
            pvp: character_hit,
            durability_loss,
        }),
    )
}

/// A Character dies to the environment or without a killer, and loses durability, as vmangos
/// `Player::EnvironmentalDamage` adds the loss that `Unit::Kill` spares a self-inflicted death.
pub(crate) fn kill_player(ctx: &ReducerContext, victim_guid: u64, killer_guid: u64) -> bool {
    kill_character(
        ctx,
        victim_guid,
        killer_guid,
        Some(Blow {
            pvp: false,
            durability_loss: DurabilityLoss::Applied,
        }),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DurabilityLoss {
    Applied,
    Spared,
}

#[derive(Clone, Copy)]
struct Blow {
    pvp: bool,
    durability_loss: DurabilityLoss,
}

/// Unit::Kill settles the death at the blow, and only the body waits for the spirit form to end.
/// It saves the self-resurrection choice before shedding the priest's Auras.
fn enter_redemption(ctx: &ReducerContext, victim: &WorldEntity, killer: u64, pvp: bool) -> bool {
    use crate::form::game_form;
    use crate::game_spell_effect;
    const PRIEST: u8 = 5;
    let guid = victim.guid;
    let Some(form) = ctx
        .db
        .game_spell()
        .spell_id()
        .find(27827u32)
        .filter(|spell| spell.duration_ms > 0 && spell.duration_ms < u32::MAX)
    else {
        return false;
    };
    if victim.class() != PRIEST
        || !crate::spell::has_aura(ctx, guid, 20711)
        || ctx.db.game_form().form_id().find(32u32).is_none()
        || !ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(27827u32)
            .any(|effect| {
                effect.kind == lyracore_shared::spell::taxonomy::A_SHAPESHIFT && effect.p0 == 32
            })
    {
        return false;
    }
    // Honorless Target, which the death sheds, denies the honor.
    crate::honor::character_died(ctx, victim);
    crate::spell::interrupt_cast(ctx, guid);
    crate::spell::break_channel(ctx, guid);
    crate::spell::record_self_resurrect_option(ctx, guid);
    crate::spell::remove_auras_on_death(ctx, guid);
    crate::world::stand_up_on_damage(ctx, guid);
    let Some(mut priest) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|unit| !unit.dead)
    else {
        return false;
    };
    let body_at =
        crate::time::now(ctx) + TimeDuration::from_micros(i64::from(form.duration_ms) * 1_000);
    crate::ghost::died(ctx, &mut priest, pvp, body_at);
    priest.redemption_killer = Some(killer);
    priest.health = priest.max_health;
    priest.power = priest.max_power;
    let priest = priest.update(ctx);
    crate::spell::apply_spell_auras_with_amount(
        ctx,
        27827,
        guid,
        priest.level as u8,
        priest.max_health as i32,
    );
    if !crate::spell::has_aura(ctx, guid, 27827) {
        return finish_redemption(ctx, guid);
    }
    crate::spell::delayed_script::SpellAction::RedemptionVisual.queue(ctx, guid, guid);
    true
}

pub(crate) fn finish_redemption(ctx: &ReducerContext, guid: u64) -> bool {
    let Some(priest) = ctx.db.game_world_entity().guid().find(guid) else {
        return false;
    };
    let Some(killer) = priest.redemption_killer else {
        return false;
    };
    kill_character(ctx, guid, killer, None)
}

/// vmangos `Unit::Kill` spares the gear of a Character that dies in a battleground.
fn lose_durability(ctx: &ReducerContext, victim_guid: u64, loss: DurabilityLoss) {
    if loss == DurabilityLoss::Applied && !crate::battleground::participates(ctx, victim_guid) {
        crate::items::apply_death_durability_loss(ctx, victim_guid);
        crate::group::push_event(
            ctx,
            victim_guid,
            lyracore_shared::group::event_kind::DEATH_DURABILITY,
            0,
            String::new(),
        );
    }
}

/// A spirit form ends without a `blow`: the one that began it settled all but the body.
fn kill_character(
    ctx: &ReducerContext,
    victim_guid: u64,
    killer_guid: u64,
    blow: Option<Blow>,
) -> bool {
    let entities = ctx.db.game_world_entity();
    let Some(victim) = entities
        .guid()
        .find(victim_guid)
        .filter(|victim| victim.is_player() && !victim.dead)
    else {
        return false;
    };
    if let Some(blow) = blow {
        if victim.redemption_killer.is_some() {
            return false;
        }
        if killer_guid != 0 && killer_guid != victim_guid {
            notify_killer(ctx, killer_guid, victim_guid);
            crate::spell::proc::killing_blow(ctx, killer_guid, &victim, true);
        }
        if enter_redemption(ctx, &victim, killer_guid, blow.pvp) {
            lose_durability(ctx, victim_guid, blow.durability_loss);
            return true;
        }
    }
    crate::duel::interrupt_duel_on_death(ctx, victim_guid);
    // Ending the Duel stops the victim's combat, which rewrites its entity row.
    let Some(mut victim) = entities.guid().find(victim_guid) else {
        return false;
    };
    victim.redemption_killer = None;
    victim.health = 0;
    victim.dead = true;
    if let Some(blow) = blow {
        crate::ghost::died(ctx, &mut victim, blow.pvp, crate::time::now(ctx));
    }
    crate::drunk::sober_on_death(&mut victim);
    super::queued_strike::forget(&mut victim);
    victim.combat_until_ms = crate::time::now_ms(ctx);
    let victim = victim.update(ctx);
    // Before the death removes the victim's Auras: Honorless Target denies the honor.
    if blow.is_some() {
        crate::honor::character_died(ctx, &victim);
    }
    crate::creatures::blackwing::died(ctx, &victim);
    crate::creatures::twilight::player_died(ctx, victim_guid);
    crate::creatures::brood_afflictions::reset(ctx, &victim);
    crate::creatures::nefarian::reset(ctx, &victim);
    let killer = (killer_guid != 0).then_some(killer_guid);
    crate::creatures::begin_death_dispatch(ctx, victim_guid, killer);
    crate::creatures::mandokir::slay(ctx, killer_guid, &victim);
    super::engage::disengage_after_kill(ctx, victim_guid, killer);
    crate::combo::forget(ctx, victim_guid);
    crate::spell::break_channel(ctx, victim_guid);
    crate::battleground::remember_spirit_heal_pet(ctx, victim_guid);
    crate::creatures::pet::dismiss_with_reagent_refund(ctx, victim_guid);
    crate::spell::charm::uncharm(ctx, victim_guid);
    crate::creatures::mini_pet::remove(ctx, victim_guid);
    if blow.is_some() {
        crate::spell::record_self_resurrect_option(ctx, victim_guid);
    }
    crate::spell::remove_auras_on_death(ctx, victim_guid);
    crate::native::loot::close_window(ctx, victim_guid);
    if let Some(blow) = blow {
        lose_durability(ctx, victim_guid, blow.durability_loss);
    }
    crate::hooks::fire_on_death(
        ctx,
        &crate::hooks::DeathPayload {
            victim_guid,
            killer_guid,
            victim_is_player: true,
        },
    );
    crate::spell::interrupt_casts_on_life_change(ctx, &victim);
    crate::battleground::character_killed(ctx, victim_guid, killer);
    crate::creatures::finish_death_dispatch(ctx, victim_guid, killer);
    true
}

#[cfg(test)]
mod tests {
    use super::{
        alert_due, alerts_defenders, creature_traits, unit_flags, CreatureDeathAttribution,
    };

    #[test]
    fn guard_and_pvp_enabling_deaths_share_a_strict_ten_second_area_cooldown() {
        assert!(alerts_defenders(creature_traits::GUARD, 0));
        assert!(alerts_defenders(0, unit_flags::PVP));
        assert!(!alerts_defenders(creature_traits::GUARD_AI, 0));
        assert!(alert_due(None, 100));
        assert!(!alert_due(Some(100), 110));
        assert!(alert_due(Some(100), 111));
    }

    #[test]
    fn guard_alerts_use_the_map_area_or_zero_when_terrain_is_missing() {
        assert_eq!(super::alert_area(Some(87), || Some(12)), 87);
        assert_eq!(super::alert_area(None, || Some(1581)), 1581);
        assert_eq!(super::alert_area(None, || None), 0);
    }

    #[test]
    fn forced_death_names_self_without_granting_kill_rewards() {
        let attribution = CreatureDeathAttribution::suicide(77);
        assert_eq!(attribution.source_guid, Some(77));
        assert_eq!(attribution.reward_guid, None);
    }
}
