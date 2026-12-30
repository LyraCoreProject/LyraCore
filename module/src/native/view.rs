use crate::group::game_group;
use crate::guild::game_guild_member;
use crate::{
    game_creature_template, game_item_instance, game_item_random_property, game_item_template,
};
use crate::{Character, WorldEntity};
use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::{CharacterGear, InventoryType};
use spacetimedb::ReducerContext;

pub(super) fn character(ctx: &ReducerContext, character: Character) -> codec::CharacterView {
    let mut equipment = [CharacterGear::default(); 19];
    for item in crate::items::equipped_items(ctx, character.guid) {
        let Some(gear) = equipment.get_mut(usize::from(item.slot)) else {
            continue;
        };
        let Some(template) = ctx.db.game_item_template().entry().find(item.entry) else {
            continue;
        };
        *gear = CharacterGear {
            equipment_display_id: template.display_id,
            inventory_type: InventoryType::try_from(template.inventory_type).unwrap_or_default(),
        };
    }
    let guild_id = ctx
        .db
        .game_guild_member()
        .character_guid()
        .find(character.guid)
        .map_or(0, |member| member.guild_id);
    codec::CharacterView {
        guid: character.guid,
        name: character.name,
        rename_required: character.rename_required,
        race: character.race,
        class: character.class,
        gender: character.gender,
        skin: character.skin,
        face: character.face,
        hair_style: character.hair_style,
        hair_color: character.hair_color,
        facial_hair: character.facial_hair,
        level: character.level,
        map_id: character.map_id,
        // vmangos stores a Character's zone only once it has been in the world.
        zone_id: if character.first_login {
            0
        } else {
            character.zone_id
        },
        x: character.x,
        y: character.y,
        z: character.z,
        current_pet: selection_pet(ctx, character.guid, character.class),
        equipment,
        played_total_secs: character.played_total_secs,
        session_start_micros: character.session_start_micros,
        guild_id,
        hide_equipment_flags: character.hide_equipment_flags,
        has_honor_rank: crate::honor::highest_rank(ctx, character.guid) != 0,
        resting: character.resting,
        ghost: character.pending_ghost,
        pvp_flagged: character.pvp_flagged,
        pvp_desired: character.pvp_desired,
    }
}

fn selection_pet(ctx: &ReducerContext, guid: u64, class: u8) -> Option<codec::SelectionPet> {
    let (entry, display_id, level) = match class {
        crate::creatures::hunter_pet::CLASS_HUNTER => {
            let pet = crate::creatures::hunter_pet_for_owner(ctx, guid)?;
            (pet.creature_entry, pet.display_id, pet.level)
        }
        crate::character::CLASS_WARLOCK => {
            use crate::creatures::current_summon::game_current_summon;
            let pet = ctx.db.game_current_summon().character_guid().find(guid)?;
            (pet.entry, pet.display_id, pet.level)
        }
        _ => return None,
    };
    let template = ctx.db.game_creature_template().entry().find(entry)?;
    Some(codec::SelectionPet {
        display_id,
        level: level.try_into().ok()?,
        family: template.creature_family,
    })
}

/// Derive leadership from the roster the client sees. A transfer or login may rebuild
/// the Character without a local change to the group.
pub(super) fn player_flags(ctx: &ReducerContext, unit: &WorldEntity) -> u32 {
    if !unit.is_player() {
        return unit.player_flags;
    }
    let leads = if super::visibility::rosters_empty() {
        false
    } else if crate::battleground::raid_of(ctx, unit.guid).is_some() {
        crate::battleground::leads_raid(ctx, unit.guid)
    } else {
        crate::group::group_of(ctx, unit.guid)
            .and_then(|member| ctx.db.game_group().group_id().find(member.group_id))
            .is_some_and(|group| group.leader_guid == unit.guid)
    };
    player_flags_with_leader(ctx, unit, leads)
}

pub(super) fn player_flags_with_leader(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    leads: bool,
) -> u32 {
    use lyracore_shared::constants::player_flags::GROUP_LEADER;
    let mut flags = unit.player_flags | super::aura::fields::ghost(ctx, unit.guid);
    let contested = lyracore_shared::constants::player_flags::CONTESTED_PVP;
    if flags & contested != 0 && crate::pvp::transient_contested(ctx, unit.guid) {
        flags &= !contested;
    }
    if leads {
        flags | GROUP_LEADER
    } else {
        flags & !GROUP_LEADER
    }
}

/// Object::BuildValuesUpdate hides free-for-all status from the owner's raid mates.
pub(super) struct VisiblePlayerFlags {
    pub flags: u32,
    pub raid_mates: Vec<u64>,
}

impl VisiblePlayerFlags {
    pub(super) fn of(ctx: &ReducerContext, unit: &WorldEntity, flags: u32) -> Self {
        let mut raid_mates = Vec::new();
        if unit.is_player()
            && flags & lyracore_shared::constants::player_flags::FFA_PVP != 0
            && !super::visibility::rosters_empty()
        {
            let owner = crate::spell::charm::answering_character(ctx, unit);
            raid_mates = crate::battleground::raid_mates(ctx, owner).unwrap_or_else(|| {
                crate::group::group_of(ctx, owner)
                    .map(|member| crate::group::members_of(ctx, member.group_id))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|member| member.character_guid)
                    .filter(|&guid| guid != owner)
                    .collect()
            });
        }
        Self { flags, raid_mates }
    }

    pub(super) fn to(&self, viewer: u64) -> u32 {
        Self::for_mate(self.flags, self.raid_mates.contains(&viewer))
    }

    pub(super) fn for_mate(flags: u32, mate: bool) -> u32 {
        if mate {
            flags & !lyracore_shared::constants::player_flags::FFA_PVP
        } else {
            flags
        }
    }
}

// Player::InitStatsForLevel and GiveLevel publish the World XP row even
// at level 60. Progression uses zero as its separate stop condition.
pub(super) fn next_level_xp(e: &WorldEntity) -> u32 {
    if e.is_player() && e.level == crate::xp::LEVEL_CAP {
        217_400
    } else {
        e.next_level_xp
    }
}

/// Where a CREATE shows the unit. The leg of a unit on a ship belongs to its `deck`.
pub(super) fn place(
    ctx: &ReducerContext,
    e: &WorldEntity,
    deck: impl FnOnce() -> Option<crate::transport::timetable::Pose>,
) -> codec::HeldPlace {
    use crate::compact::special;
    use crate::creatures::tick::CreatureSpline;
    let now = crate::time::now_micros(ctx);
    let leg = special::ask(ctx, e.guid, special::LEG, || {
        CreatureSpline::find(ctx, e.guid)
    });
    let at = super::creature::create_pose(e, leg.as_deref(), now);
    let mut movement_flags = e.movement_flags;
    let spline = leg
        .filter(|row| crate::world::leg_in_flight(e, Some(row), now))
        .and_then(|row| {
            let spline = match deck() {
                Some(deck) => {
                    let mut row = CreatureSpline::clone(&row);
                    row.relative_to(deck);
                    super::creature::create_spline(&row, now)?
                }
                None => super::creature::create_spline(&row, now)?,
            };
            movement_flags &= !lyracore_shared::movement_flags::WALK_MODE;
            movement_flags |= crate::combat::reach::leg_movement_flags(row.dur_ms, row.run);
            Some(spline)
        });
    codec::HeldPlace {
        movement_flags,
        last_move_ms: e.last_move_ms,
        pose: [at.x, at.y, at.z, at.orientation],
        spline,
    }
}

pub(super) fn entity(ctx: &ReducerContext, e: &WorldEntity) -> codec::EntityView {
    let player = e.is_player().then_some(e.guid);
    let character = player.and_then(|guid| crate::helpers::character_by_guid(ctx, guid));
    let (main_hand_swing_ms, off_hand_swing_ms) = crate::combat::visible_swing_times(ctx, e);
    let guild = player.and_then(|guid| ctx.db.game_guild_member().character_guid().find(guid));
    let (walk_speed, run_speed) = if e.is_player() {
        (
            None,
            super::movement_orders::confirmed(ctx, e.guid, codec::ObservedSpeed::Run)
                .unwrap_or_else(|| {
                    lyracore_shared::constants::speeds::RUN
                        * (e.run_speed_mult_bp as f32 / 10_000.0)
                }),
        )
    } else {
        let (walk, base_run) = crate::modifiers::creature_speeds(ctx, e);
        (
            Some(walk),
            crate::modifiers::effective_move_speed(ctx, e.guid, base_run),
        )
    };
    let at = place(ctx, e, || {
        crate::transport::creature_deck(ctx, e.guid, e.map_id).map(|(_, deck)| deck)
    });
    let [x, y, z, orientation] = at.pose;
    let (charm_guid, charmer_guid, owner_guid) = crate::spell::charm::create_fields(ctx, e);
    let rows = crate::spell::auras_on(ctx, e.guid).collect::<Vec<_>>();
    let fields = super::aura::fields::Fields::read(ctx, e, &rows);
    codec::EntityView {
        guid: e.guid,
        map_id: e.map_id,
        instance_id: e.instance_id,
        watched_faction_index: character.as_ref().map(|c| c.watched_faction_index),
        zone_id: if e.zone_id != 0 {
            e.zone_id
        } else {
            character.as_ref().map_or(0, |c| c.zone_id)
        },
        x,
        y,
        z,
        orientation,
        last_move_ms: at.last_move_ms,
        movement_flags: at.movement_flags,
        walk_speed,
        run_speed,
        type_mask: e.type_mask,
        entry: e.entry,
        scale_x: e.scale_x * fields.scale,
        cast_speed: Some(fields.speed),
        health: e.health,
        max_health: e.max_health,
        power: e.power,
        max_power: e.max_power,
        hidden_energy: e.hidden_energy,
        reserve_pool: e.reserve_pool().map(|pool| codec::PowerPoolView {
            power_type: pool.power_type,
            current: pool.current,
            max: pool.max,
        }),
        level: e.level,
        faction_template: e.faction_template,
        target_guid: super::spell::visible_target(ctx, e),
        channel: super::aura::channel_view(ctx, e.guid)
            .or_else(|| crate::creatures::eventai::scourge::camp_events::channel(ctx, e))
            .or_else(|| crate::battleground::guide_channel(ctx, e)),
        unit_bytes_0: e.unit_bytes_0,
        display_id: e.display_id,
        native_display_id: e.native_display_id,
        unit_flags: e.unit_flags | fields.flags,
        aura_state: e.aura_state | fields.state,
        mount_display_id: e.mount_display_id,
        base_attack_time_ms: main_hand_swing_ms,
        offhand_attack_time_ms: e.is_player().then_some(off_hand_swing_ms),
        dynamic_flags: e.dynamic_flags | super::aura::fields::dynamic(rows.iter().cloned(), e.guid),
        player_bytes: e.player_bytes,
        player_bytes_2: e.player_bytes_2,
        player_bytes_3: e.player_bytes_3,
        player_flags: player_flags(ctx, e),
        xp: e.xp,
        rested_xp: character.as_ref().map_or(0, |c| c.rested_xp),
        next_level_xp: next_level_xp(e),
        money: e.money,
        unit_bytes_1: e.unit_bytes_1 | fields.bytes,
        unit_bytes_2: e.unit_bytes_2,
        strength: e.strength,
        agility: e.agility,
        stamina: e.stamina,
        intellect: e.intellect,
        spirit: e.spirit,
        sheet_ap_base: e.sheet_ap_base as i32,
        sheet_ap_modifiers: e.sheet_ap_modifiers,
        sheet_ranged_ap_modifiers: e.sheet_ranged_ap_modifiers,
        sheet_ap_multiplier: e.sheet_ap_multiplier,
        sheet_ranged_ap_multiplier: e.sheet_ranged_ap_multiplier,
        sheet_dmg_min: e.sheet_dmg_min as f32 + e.sheet_dmg_min_fraction,
        sheet_dmg_max: e.sheet_dmg_max as f32 + e.sheet_dmg_max_fraction,
        sheet_ranged_ap: e.sheet_ranged_ap as i32,
        sheet_ranged_dmg_min: e.sheet_ranged_dmg_min as f32 + e.sheet_ranged_dmg_min_fraction,
        sheet_ranged_dmg_max: e.sheet_ranged_dmg_max as f32 + e.sheet_ranged_dmg_max_fraction,
        npc_flags: e.npc_flags,
        owner_guid,
        charm_guid,
        charmer_guid,
        home_map: character.as_ref().map_or(0, |c| c.home_map),
        home_zone: character.as_ref().map_or(0, Character::bind_area),
        home_x: character.as_ref().map_or(0.0, |c| c.home_x),
        home_y: character.as_ref().map_or(0.0, |c| c.home_y),
        home_z: character.as_ref().map_or(0.0, |c| c.home_z),
        guild_id: guild.as_ref().map_or(0, |g| g.guild_id),
        guild_rank: guild.as_ref().map_or(0, |g| g.rank_id),
        spline: at.spline,
        auras: super::aura::client_slots(&rows),
        virtual_items: if e.is_player() {
            Default::default()
        } else {
            super::creature::virtual_items(ctx, e.guid)
        },
        emote_state: e.emote_state,
        model_extents: Some(crate::creatures::presentation::model_extents(ctx, e)),
    }
}

/// The armor and resistances only the owner's CREATE carries; each scans the Character's items.
pub(super) fn defence(ctx: &ReducerContext, e: &WorldEntity) -> codec::DefenceView {
    codec::DefenceView {
        armor: crate::modifiers::effective_armor(ctx, e),
        magic_resistances: std::array::from_fn(|index| {
            crate::modifiers::effective_resistance(ctx, e, 1 << (index + 1))
        }),
    }
}

pub(super) fn item(ctx: &ReducerContext, item: &crate::ItemInstance) -> codec::ItemInstanceView {
    let template = ctx.db.game_item_template().entry().find(item.entry);
    let enchantments = ctx
        .db
        .game_item_random_property()
        .property_id()
        .find(item.random_property_id)
        .map_or([0; 3], |p| [p.enchant_id_1, p.enchant_id_2, p.enchant_id_3]);
    let flags = crate::items::dynflags::of(ctx, item.guid);
    codec::ItemInstanceView {
        unlocked: flags.as_ref().is_some_and(|flags| flags.unlocked),
        wrapped: flags.as_ref().is_some_and(|flags| flags.wrapped_entry != 0),
        creator_guid: if item.item_text_id == 0 {
            flags.as_ref().map_or(0, |flags| flags.crafter_guid)
        } else {
            crate::mail_text::creator(ctx, item.item_text_id)
        },
        gift_creator_guid: flags.map_or(0, |flags| flags.gift_creator_guid),
        guid: item.guid,
        entry: item.entry,
        owner_guid: item.owner_guid,
        contained_guid: item.address().container().and_then(|(slot, _)| {
            crate::items::item_in_slot(ctx, item.owner_guid, slot).map(|bag| bag.guid)
        }),
        soulbound: item.soulbound,
        slot: item.slot,
        bank_position: item.bank_position,
        stack_count: item.stack_count,
        duration_secs: crate::items::lifetime::seconds(ctx, item.guid).unwrap_or(0),
        durability: item.durability,
        random_property_id: item.random_property_id,
        item_text_id: item.item_text_id,
        enchantment: lyracore_shared::item_property::client_enchantment_id(item.enchant_id),
        max_durability: template
            .as_ref()
            .map_or(item.durability, |t| t.max_durability),
        spell_charges: template.as_ref().map_or([0; 5], |t| {
            crate::items::displayed_charges(t, crate::items::spent_charges(ctx, item.guid))
        }),
        container_slots: template.map_or(0, |t| t.container_slots),
        random_property_enchant_ids: enchantments,
        temporary_enchantment: temporary_enchantment(ctx, item.guid).0,
    }
}

pub(super) fn temporary_enchantment(
    ctx: &ReducerContext,
    item_guid: u64,
) -> (codec::TemporaryEnchantmentView, u32) {
    let Some(row) = crate::items::temporary_enchantment(ctx, item_guid) else {
        return (codec::TemporaryEnchantmentView::default(), 0);
    };
    (
        codec::TemporaryEnchantmentView {
            enchantment: row.enchant_id,
            duration_ms: row.duration_ms,
            charges: row.charges,
        },
        row.remaining_ms(crate::time::now(ctx)) / 1000,
    )
}

pub(super) fn items(ctx: &ReducerContext, guid: u64) -> Vec<codec::ItemInstanceView> {
    ctx.db
        .game_item_instance()
        .by_owner_guid()
        .filter(guid)
        .map(|row| item(ctx, &row))
        .collect()
}

/// A peer CREATE shows only equipment, so bags and bank skip their template lookups.
pub(super) fn equipment(ctx: &ReducerContext, guid: u64) -> Vec<codec::ItemInstanceView> {
    crate::items::equipped_items(ctx, guid)
        .filter(|row| codec::visible_item_field(row.slot).is_some())
        .map(|row| item(ctx, &row))
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum QuestProjection {
    Login,
    Live,
}

pub(super) fn quests(
    ctx: &ReducerContext,
    guid: u64,
    projection: QuestProjection,
) -> Vec<codec::update_mask::QuestLogSlot> {
    crate::quest::quest_log_entries(ctx, guid)
        .into_iter()
        .enumerate()
        .filter_map(|(slot, entry)| {
            crate::quest::character_quest_row(ctx, guid, entry)
                .map(|quest| quest_slot(ctx, &quest, slot as u8, projection))
        })
        .collect()
}

pub(super) fn quest_slot(
    ctx: &ReducerContext,
    quest: &crate::quest::CharacterQuest,
    slot: u8,
    projection: QuestProjection,
) -> codec::update_mask::QuestLogSlot {
    let view = crate::quest::QuestLogView::read(ctx, quest);
    project_slot(ctx, quest, slot, projection, &view)
}

pub(super) fn project_slot(
    ctx: &ReducerContext,
    quest: &crate::quest::CharacterQuest,
    slot: u8,
    projection: QuestProjection,
    view: &crate::quest::QuestLogView,
) -> codec::update_mask::QuestLogSlot {
    let delivery = &view.delivery;
    let state = view.state(ctx, quest);
    // Player::FailQuest replaces the absolute expiration time with 1.
    let timer = if quest.failed {
        1
    } else {
        (quest.deadline_micros / 1_000_000).clamp(0, i64::from(u32::MAX)) as u32
    };
    let mut counts = quest.counts.clone();
    for objective in &view.objectives {
        let index = usize::from(objective.obj_index);
        let Some(&saved) = quest.counts.get(index) else {
            continue;
        };
        let item = objective.kind == crate::quest::objective_kind::COLLECT_ITEM;
        let count = if item && projection == QuestProjection::Live {
            delivery.displayed.get(index).copied().unwrap_or(0)
        } else {
            saved
        };
        let position = super::quest::objective_slot(quest.quest_entry, item, index);
        if position != index {
            counts[index] = 0;
            if position >= crate::quest::MAX_OBJECTIVES {
                continue;
            }
            if position >= counts.len() {
                counts.resize(position + 1, 0);
            }
        }
        counts[position] = projected_count(
            projection,
            objective.kind,
            objective.target_entry == view.source_item,
            count,
        );
    }
    // SetQuestSlotCounter can write into the next field even without another objective.
    if projection == QuestProjection::Live {
        if let Some(extra) = delivery.displayed.get(counts.len()..) {
            counts.extend_from_slice(extra);
        }
    }
    codec::update_mask::QuestLogSlot {
        slot,
        quest_id: quest.quest_entry,
        state,
        counts,
        timer,
    }
}

// Player::_LoadQuestStatus restores creature and GameObject counters. Only a
// live SendQuestUpdateAddItem writes a delivery counter into the packed field.
fn projected_count(projection: QuestProjection, kind: u8, source_item: bool, count: u32) -> u32 {
    use crate::quest::objective_kind;
    match kind {
        objective_kind::COLLECT_ITEM if projection == QuestProjection::Login || source_item => 0,
        objective_kind::EXPLORE_AREATRIGGER => 0,
        _ => count,
    }
}

#[test]
fn fresh_quest_fields_omit_delivery_counts_but_live_gains_and_kills_retain_them() {
    use crate::quest::objective_kind::{COLLECT_ITEM, KILL_CREATURE};
    use QuestProjection::{Live, Login};
    for (quest, count) in [(11, 8), (20, 10), (34, 1)] {
        assert_eq!(
            projected_count(Login, COLLECT_ITEM, false, count),
            0,
            "quest {quest}"
        );
        assert_eq!(projected_count(Live, COLLECT_ITEM, false, count), count);
        assert_eq!(projected_count(Live, COLLECT_ITEM, true, count), 0);
        assert_eq!(projected_count(Login, KILL_CREATURE, false, count), count);
    }
}

#[test]
fn world_loot_keeps_the_second_objective_in_field_199_until_login() {
    use crate::quest::objective_kind::COLLECT_ITEM;
    use codec::update_mask::{pack_quest_counts, quest_log_field};
    let packed = |projection| {
        let source = projected_count(projection, COLLECT_ITEM, true, 1);
        let looted = projected_count(projection, COLLECT_ITEM, false, 1);
        pack_quest_counts(&[source, looted], 1)
    };
    assert_eq!(quest_log_field(0, 1), 199);
    assert_eq!(packed(QuestProjection::Live), (1 << 24) | (1 << 6));
    assert_eq!(packed(QuestProjection::Login), 1 << 24);
}

pub(super) fn item_template(t: crate::ItemTemplate, item_set: u32) -> codec::ItemTemplateView {
    codec::ItemTemplateView {
        entry: t.entry,
        item_set,
        class: t.class,
        subclass: t.subclass,
        name: t.name,
        display_id: t.display_id,
        quality: t.quality,
        inventory_type: t.inventory_type,
        item_level: t.item_level,
        required_level: t.required_level,
        max_durability: t.max_durability,
        buy_price: t.buy_price,
        sell_price: t.sell_price,
        max_stack: t.max_stack,
        damage_min: t.damage_min,
        damage_max: t.damage_max,
        damage_school: t.damage_school,
        delay_ms: t.delay_ms,
        stat_strength: t.stat_strength,
        stat_agility: t.stat_agility,
        stat_stamina: t.stat_stamina,
        stat_intellect: t.stat_intellect,
        stat_spirit: t.stat_spirit,
        stat_armor: t.stat_armor,
        block_value: t.block_value,
        spellid_1: t.spellid_1,
        spelltrigger_1: t.spelltrigger_1,
        spellid_2: t.spellid_2,
        spelltrigger_2: t.spelltrigger_2,
        bonding: t.bonding,
        sheath: t.sheath,
        holy_res: t.holy_res,
        fire_res: t.fire_res,
        nature_res: t.nature_res,
        frost_res: t.frost_res,
        shadow_res: t.shadow_res,
        arcane_res: t.arcane_res,
        spellid_3: t.spellid_3,
        spelltrigger_3: t.spelltrigger_3,
        spellid_4: t.spellid_4,
        spelltrigger_4: t.spelltrigger_4,
        spellid_5: t.spellid_5,
        spelltrigger_5: t.spelltrigger_5,
        spell_categories: [
            t.spellcategory_1,
            t.spellcategory_2,
            t.spellcategory_3,
            t.spellcategory_4,
            t.spellcategory_5,
        ],
        spell_charges: [
            t.spellcharges_1,
            t.spellcharges_2,
            t.spellcharges_3,
            t.spellcharges_4,
            t.spellcharges_5,
        ],
        required_skill: t.required_skill,
        required_skill_rank: t.required_skill_rank,
        required_spell: t.required_spell,
        required_honor_rank: t.required_honor_rank,
        container_slots: t.container_slots,
        lock_id: t.lock_id,
        required_reputation_faction: t.required_reputation_faction,
        required_reputation_rank: t.required_reputation_rank,
        max_count: t.max_count,
        item_flags: t.item_flags,
        page_text: t.page_text,
        start_quest: t.start_quest,
        bag_family: t.bag_family,
        allowed_class: t.allowed_class,
        allowed_race: t.allowed_race,
        random_property: t.random_property,
    }
}

pub(super) fn offhand_damage(ctx: &ReducerContext, unit: &crate::WorldEntity) -> [f32; 2] {
    let Some(weapon) = crate::combat::equipped_offhand_weapon_damage(ctx, unit.guid) else {
        return [0.0; 2];
    };
    crate::combat::swing::offhand_damage(ctx, unit, weapon)
}

pub(super) fn base_pools(ctx: &ReducerContext, unit: &WorldEntity) -> (u32, u32) {
    use crate::game_class_level_stats;
    ctx.db
        .game_class_level_stats()
        .class_level()
        .find(crate::stats::class_level_key(unit.class(), unit.level))
        .map_or((0, 0), |base| (base.base_health, base.base_mana))
}

pub(super) fn sheet_stats(e: &WorldEntity) -> codec::SheetStatsValues {
    let total = |base: u32, bonus: i32| base.saturating_add_signed(bonus);
    let stats = e
        .sheet_scaled_stats
        .unwrap_or_else(|| crate::world::ScaledStats {
            strength: total(e.strength, e.sheet_str_bonus),
            agility: total(e.agility, e.sheet_agi_bonus),
            stamina: total(e.stamina, e.sheet_sta_bonus),
            intellect: total(e.intellect, e.sheet_int_bonus),
        });
    codec::SheetStatsValues {
        strength: stats.strength.min(i32::MAX as u32),
        agility: stats.agility.min(i32::MAX as u32),
        stamina: stats.stamina.min(i32::MAX as u32),
        intellect: stats.intellect.min(i32::MAX as u32),
        spirit: e.spirit,
        str_bonus: e.sheet_str_bonus,
        agi_bonus: e.sheet_agi_bonus,
        sta_bonus: e.sheet_sta_bonus,
        int_bonus: e.sheet_int_bonus,
        spi_bonus: e.sheet_spi_bonus,
        penalties: e
            .sheet_details
            .map(|d| {
                [
                    d.strength_penalty,
                    d.agility_penalty,
                    d.stamina_penalty,
                    d.intellect_penalty,
                    d.spirit_penalty,
                ]
            })
            .unwrap_or_default(),
        offhand: e
            .sheet_details
            .map(|d| [d.offhand_min, d.offhand_max])
            .unwrap_or_default(),
        attack_power: e.sheet_ap_base as i32,
        ap_modifiers: e.sheet_ap_modifiers,
        ranged_ap_modifiers: e.sheet_ranged_ap_modifiers,
        ap_multiplier: e.sheet_ap_multiplier,
        ranged_ap_multiplier: e.sheet_ranged_ap_multiplier,
        dmg_min: e.sheet_dmg_min as f32 + e.sheet_dmg_min_fraction,
        dmg_max: e.sheet_dmg_max as f32 + e.sheet_dmg_max_fraction,
        ranged_attack_power: e.sheet_ranged_ap as i32,
        ranged_dmg_min: e.sheet_ranged_dmg_min as f32 + e.sheet_ranged_dmg_min_fraction,
        ranged_dmg_max: e.sheet_ranged_dmg_max as f32 + e.sheet_ranged_dmg_max_fraction,
        track_creatures: e.sheet_track_creatures,
        track_resources: e.sheet_track_resources,
        block_pct: e.sheet_block_pct,
        dodge_pct: e.sheet_dodge_pct,
        parry_pct: e.sheet_parry_pct,
        crit_pct: e.sheet_crit_pct,
        ranged_crit_pct: e.sheet_ranged_crit_pct,
        ranged_attack_time_ms: e.ranged_swing_time_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::VisiblePlayerFlags;
    use lyracore_shared::constants::player_flags::{FFA_PVP, GROUP_LEADER};

    #[test]
    fn arena_flags_hide_only_free_for_all_from_raid_mates() {
        let flags = VisiblePlayerFlags {
            flags: FFA_PVP | GROUP_LEADER,
            raid_mates: vec![2, 3],
        };
        assert_eq!(flags.to(1), FFA_PVP | GROUP_LEADER);
        assert_eq!(flags.to(2), GROUP_LEADER);
        assert_eq!(flags.to(4), FFA_PVP | GROUP_LEADER);
        assert_eq!(flags.to(3), GROUP_LEADER);
    }
}
