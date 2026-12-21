use super::values::write_packed_guid_u64;
use wow_world_messages::vanilla::opcodes::ServerOpcodeMessage;
use wow_world_messages::vanilla::{
    AiReaction, DamageInfo, HitInfo, SMSG_SPELL_GO_CastFlags, SMSG_SPELL_GO_CastFlags_Ammo,
    SMSG_SPELL_START_CastFlags, SMSG_SPELL_START_CastFlags_Ammo, SpellCastTargets,
    SpellCastTargets_SpellCastTargetFlags, SpellCastTargets_SpellCastTargetFlags_DestLocation,
    SpellCastTargets_SpellCastTargetFlags_Unit, SpellCooldownStatus, SpellMiss, SpellMissInfo,
    SpellSchool, Vector3d, SMSG_AI_REACTION, SMSG_ATTACKERSTATEUPDATE, SMSG_ATTACKSTART,
    SMSG_ATTACKSTOP, SMSG_SPELLNONMELEEDAMAGELOG, SMSG_SPELL_COOLDOWN, SMSG_SPELL_DELAYED,
    SMSG_SPELL_FAILED_OTHER, SMSG_SPELL_GO, SMSG_SPELL_START,
};
use wow_world_messages::Guid;

/// The client manages the GCD from Spell.dbc; send this only for spell cooldowns.
pub fn build_spell_cooldown(
    caster_guid: u64,
    spell_id: u32,
    cooldown_ms: u32,
) -> SMSG_SPELL_COOLDOWN {
    SMSG_SPELL_COOLDOWN {
        guid: Guid::new(caster_guid),
        cooldowns: vec![SpellCooldownStatus {
            id: spell_id,
            cooldown_time: std::time::Duration::from_millis(cooldown_ms as u64),
        }],
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_spell_non_melee_damage_log(
    target_guid: u64,
    caster_guid: u64,
    spell_id: u32,
    damage: u32,
    school_index: u8,
    is_crit: bool,
    resisted: u32,
    absorbed: u32,
    blocked: u32,
) -> SMSG_SPELLNONMELEEDAMAGELOG {
    SMSG_SPELLNONMELEEDAMAGELOG {
        target: Guid::new(target_guid),
        attacker: Guid::new(caster_guid),
        spell: spell_id,
        damage,
        school: SpellSchool::try_from(school_index).unwrap_or(SpellSchool::Normal),
        absorbed_damage: absorbed,
        resisted,
        periodic_log: false,
        unused: 0,
        blocked,
        // Spell crits use 0x2; the binding's melee CriticalHit bit, 0x80, is wrong here.
        hit_info: if is_crit {
            HitInfo::AffectsVictim
        } else {
            HitInfo::NormalSwing
        },
        extend_flag: 0,
    }
}

/// A health leech tick's damage log: the periodic flag set, as vmangos sends it.
pub fn build_periodic_spell_non_melee_damage_log(
    target_guid: u64,
    caster_guid: u64,
    spell_id: u32,
    damage: u32,
    school_index: u8,
    resisted: u32,
    absorbed: u32,
) -> SMSG_SPELLNONMELEEDAMAGELOG {
    SMSG_SPELLNONMELEEDAMAGELOG {
        periodic_log: true,
        ..build_spell_non_melee_damage_log(
            target_guid,
            caster_guid,
            spell_id,
            damage,
            school_index,
            false,
            resisted,
            absorbed,
            0,
        )
    }
}

/// START must precede GO, including instant casts, to release the client's cast state.
pub fn build_spell_start(
    caster_guid: u64,
    spell_id: u32,
    timer: u32,
    target: u64,
    ammo: Option<(u32, u32)>,
) -> SMSG_SPELL_START {
    // CAST_FLAG_UNKNOWN2 is the base START flag; ranged casts also carry AMMO.
    let flags = match ammo {
        // Spell::SendSpellStart replaces all flags for Kurinnaxx's Sand Trap.
        _ if spell_id == 25648 => SMSG_SPELL_START_CastFlags::new_hidden_combatlog(),
        Some((ammo_display_id, ammo_inventory_type)) => SMSG_SPELL_START_CastFlags::new(
            0x0002 | 0x0020,
            Some(SMSG_SPELL_START_CastFlags_Ammo {
                ammo_display_id,
                ammo_inventory_type,
            }),
        ),
        None => SMSG_SPELL_START_CastFlags::new_unknown2(),
    };
    let targets = if target == 0 || target == caster_guid {
        SpellCastTargets::default()
    } else {
        explicit_targets(target)
    };
    SMSG_SPELL_START {
        cast_item: Guid::new(caster_guid),
        caster: Guid::new(caster_guid),
        spell: spell_id,
        flags,
        timer,
        targets,
    }
}

pub fn build_spell_delayed(caster_guid: u64, delay_ms: u32) -> SMSG_SPELL_DELAYED {
    SMSG_SPELL_DELAYED {
        guid: Guid::new(caster_guid),
        delay_time: delay_ms,
    }
}

/// The fixed fields of a failed SMSG_CAST_RESULT.
pub fn build_cast_result_failed(spell_id: u32, reason: u8) -> Vec<u8> {
    let mut v = spell_id.to_le_bytes().to_vec();
    v.push(0x02);
    v.push(reason);
    v
}

/// 1.12.1 SpellCastResult values that a refused cast reports to its caster.
pub mod cast_failure {
    pub const IMMUNE: u8 = 0x22;
    pub const NOT_TRADING: u8 = 0x40;
    pub const PLAY_TIME: u8 = 0x8E;
    pub const AFFECTING_COMBAT: u8 = 0x00;
    pub const ALREADY_BEING_TAMED: u8 = 0x03;
    pub const ALREADY_HAVE_CHARM: u8 = 0x04;
    pub const ALREADY_HAVE_SUMMON: u8 = 0x05;
    pub const ALREADY_OPEN: u8 = 0x06;
    pub const BAD_IMPLICIT_TARGETS: u8 = 0x09;
    pub const BAD_TARGETS: u8 = 0x0A;
    pub const CANT_BE_CHARMED: u8 = 0x0B;
    pub const CASTER_AURASTATE: u8 = 0x12;
    pub const CASTER_DEAD: u8 = 0x13;
    pub const CHARMED: u8 = 0x14;
    pub const DONT_REPORT: u8 = 0x17;
    pub const FIZZLE: u8 = 0x1D;
    pub const FOOD_LOWLEVEL: u8 = 0x1F;
    pub const HIGHLEVEL: u8 = 0x20;
    pub const INTERRUPTED: u8 = 0x23;
    pub const ITEM_GONE: u8 = 0x26;
    pub const ITEM_NOT_READY: u8 = 0x28;
    pub const LEVEL_REQUIREMENT: u8 = 0x29;
    pub const LOW_LEVEL: u8 = 0x2b;
    pub const LINE_OF_SIGHT: u8 = 0x2A;
    pub const LOW_CASTLEVEL: u8 = 0x2C;
    pub const MOVING: u8 = 0x2E;
    pub const NEED_EXOTIC_AMMO: u8 = 0x31;
    pub const NOT_BEHIND: u8 = 0x33;
    pub const NOT_HERE: u8 = 0x35;
    pub const NOT_INFRONT: u8 = 0x36;
    pub const NOT_KNOWN: u8 = 0x38;
    pub const NOT_ON_TRANSPORT: u8 = 0x3B;
    pub const NOT_READY: u8 = 0x3C;
    pub const NOT_STANDING: u8 = 0x3E;
    pub const SPELL_UNAVAILABLE: u8 = 0x63;
    pub const CANT_CAST_ON_TAPPED: u8 = 0x0E;
    pub const AURA_BOUNCED: u8 = 0x07;
    pub const ONLY_BATTLEGROUNDS: u8 = 0x87;
    pub const NOT_ON_TAXI: u8 = 0x3A;
    pub const TARGET_NOT_DEAD: u8 = 110;
    pub const TARGET_NOT_LOOTED: u8 = 112;
    pub const TARGET_UNSKINNABLE: u8 = 116;
    pub const NOT_TRADEABLE: u8 = 0x3F;
    pub const NOT_SHAPESHIFT: u8 = 0x3D;
    pub const NO_AMMO: u8 = 0x43;
    pub const NO_CHARGES_REMAIN: u8 = 0x44;
    pub const NO_COMBO_POINTS: u8 = 0x46;
    pub const NO_DUELING: u8 = 0x47;
    pub const NO_ITEMS_WHILE_SHAPESHIFTED: u8 = 0x4A;
    pub const NO_MOUNTS_ALLOWED: u8 = 0x4B;
    pub const NO_PET: u8 = 0x4C;
    pub const NO_POWER: u8 = 0x4D;
    pub const NOTHING_TO_DISPEL: u8 = 0x4E;
    pub const ONLY_ABOVEWATER: u8 = 0x50;
    pub const ONLY_INDOORS: u8 = 0x52;
    pub const ONLY_MOUNTED: u8 = 0x53;
    pub const ONLY_OUTDOORS: u8 = 0x55;
    pub const ONLY_SHAPESHIFT: u8 = 0x56;
    pub const ONLY_STEALTHED: u8 = 0x57;
    pub const ONLY_UNDERWATER: u8 = 0x58;
    pub const OUT_OF_RANGE: u8 = 0x59;
    pub const PACIFIED: u8 = 0x5A;
    pub const REQUIRES_AREA: u8 = 0x5D;
    pub const SPELL_IN_PROGRESS: u8 = 0x61;
    pub const STUNNED: u8 = 0x64;
    pub const TARGET_AFFECTING_COMBAT: u8 = 0x66;
    pub const TARGET_AURASTATE: u8 = 0x67;
    pub const TARGETS_DEAD: u8 = 0x65;
    pub const TARGET_DUELING: u8 = 0x68;
    pub const TARGET_IN_COMBAT: u8 = 0x6C;
    pub const TARGET_NO_POCKETS: u8 = 0x72;
    pub const TARGET_NO_WEAPONS: u8 = 0x73;
    pub const TARGET_NOT_IN_INSTANCE: u8 = 0x7F;
    pub const TOO_CLOSE: u8 = 0x76;
    pub const TOO_MANY_SKILLS: u8 = 0x89;
    pub const TRAINING_POINTS: u8 = 0x79;
    pub const TRY_AGAIN: u8 = 0x7A;
    pub const UNIT_NOT_INFRONT: u8 = 0x7C;
    pub const WRONG_PET_FOOD: u8 = 0x7D;
}

pub fn build_cast_requires_area(spell_id: u32, area_id: u32) -> Vec<u8> {
    let mut body = build_cast_result_failed(spell_id, cast_failure::REQUIRES_AREA);
    body.extend_from_slice(&area_id.to_le_bytes());
    body
}

/// Send OK after COOLDOWN and before GO to release the client's current spell.
pub fn build_cast_result_ok(spell_id: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity(5);
    v.extend_from_slice(&spell_id.to_le_bytes());
    v.push(0x00); // SPELL_RESULT_STATUS_OKAY
    v
}

pub fn build_spell_go(
    caster_guid: u64,
    spell_id: u32,
    hit_target: u64,
    ammo: Option<(u32, u32)>,
) -> SMSG_SPELL_GO {
    build_spell_go_outcome(caster_guid, spell_id, hit_target, ammo, None)
}

/// The GO of LOGINEFFECT (836), which vmangos casts on every login. It names the Character as an
/// explicit unit target, where an ordinary self cast sends no target.
pub fn build_login_effect_go(guid: u64) -> SMSG_SPELL_GO {
    SMSG_SPELL_GO {
        hits: vec![Guid::new(guid)],
        targets: explicit_unit_targets(guid),
        ..build_spell_go_area(guid, 836)
    }
}

fn explicit_targets(guid: u64) -> SpellCastTargets {
    use wow_world_messages::vanilla::SpellCastTargets_SpellCastTargetFlags_Gameobject as Object;
    use wow_world_messages::vanilla::SpellCastTargets_SpellCastTargetFlags_Item as Item;
    if lyracore_shared::guid::is_item(guid) {
        SpellCastTargets {
            target_flags: SpellCastTargets_SpellCastTargetFlags::new_item(Item::Item {
                item: Guid::new(guid),
            }),
        }
    } else if lyracore_shared::guid::is_gameobject(guid) {
        SpellCastTargets {
            target_flags: SpellCastTargets_SpellCastTargetFlags::new_gameobject(
                Object::Gameobject {
                    gameobject: Guid::new(guid),
                },
            ),
        }
    } else {
        explicit_unit_targets(guid)
    }
}

pub fn explicit_unit_targets(guid: u64) -> SpellCastTargets {
    SpellCastTargets {
        target_flags: SpellCastTargets_SpellCastTargetFlags::new_unit(
            SpellCastTargets_SpellCastTargetFlags_Unit {
                unit_target: Guid::new(guid),
            },
        ),
    }
}

pub fn build_spell_go_area(caster_guid: u64, spell_id: u32) -> SMSG_SPELL_GO {
    SMSG_SPELL_GO {
        cast_item: Guid::new(caster_guid),
        caster: Guid::new(caster_guid),
        spell: spell_id,
        flags: SMSG_SPELL_GO_CastFlags::new_unknown9(),
        hits: vec![],
        misses: vec![],
        targets: SpellCastTargets::default(),
    }
}

pub fn with_destination(mut targets: SpellCastTargets, dest: (f32, f32, f32)) -> SpellCastTargets {
    targets.target_flags = targets.target_flags.set_dest_location(
        SpellCastTargets_SpellCastTargetFlags_DestLocation {
            destination: Vector3d {
                x: dest.0,
                y: dest.1,
                z: dest.2,
            },
        },
    );
    targets
}

pub fn build_spell_start_dest(
    caster_guid: u64,
    spell_id: u32,
    dest: (f32, f32, f32),
) -> SMSG_SPELL_START {
    SMSG_SPELL_START {
        targets: with_destination(SpellCastTargets::default(), dest),
        ..build_spell_start(caster_guid, spell_id, 0, 0, None)
    }
}

pub fn build_spell_go_dest(
    caster_guid: u64,
    spell_id: u32,
    dest: (f32, f32, f32),
) -> SMSG_SPELL_GO {
    SMSG_SPELL_GO {
        targets: with_destination(SpellCastTargets::default(), dest),
        ..build_spell_go_area(caster_guid, spell_id)
    }
}

pub fn build_spell_go_outcome(
    caster_guid: u64,
    spell_id: u32,
    hit_target: u64,
    ammo: Option<(u32, u32)>,
    miss: Option<SpellMissInfo>,
) -> SMSG_SPELL_GO {
    if lyracore_shared::guid::is_item(hit_target) {
        return build_spell_go_units(caster_guid, spell_id, hit_target, ammo, &[]);
    }
    let hit = if hit_target == 0 {
        caster_guid
    } else {
        hit_target
    };
    build_spell_go_units(caster_guid, spell_id, hit_target, ammo, &[(hit, miss)])
}

/// A GO at `selected` that lists each of `units` as hit, or as missed with its miss.
pub fn build_spell_go_units(
    caster_guid: u64,
    spell_id: u32,
    selected: u64,
    ammo: Option<(u32, u32)>,
    units: &[(u64, Option<SpellMissInfo>)],
) -> SMSG_SPELL_GO {
    // Self-casts use TARGET_FLAG_SELF even when the target guid equals the caster.
    let is_self_cast = selected == 0 || selected == caster_guid;
    // CAST_FLAG_UNKNOWN9 is the base GO flag; ranged casts also carry AMMO.
    let flags = match ammo {
        Some((ammo_display_id, ammo_inventory_type)) => SMSG_SPELL_GO_CastFlags::new(
            0x0100 | 0x0020,
            Some(SMSG_SPELL_GO_CastFlags_Ammo {
                ammo_display_id,
                ammo_inventory_type,
            }),
        ),
        None => SMSG_SPELL_GO_CastFlags::new_unknown9(),
    };
    let targets = if is_self_cast {
        SpellCastTargets::default()
    } else {
        explicit_targets(selected)
    };
    let hits = units
        .iter()
        .filter(|(_, miss)| miss.is_none())
        .take(usize::from(u8::MAX))
        .map(|&(unit, _)| Guid::new(unit))
        .collect();
    let misses = units
        .iter()
        .filter_map(|&(unit, miss)| {
            miss.map(|miss_info| SpellMiss {
                target: Guid::new(unit),
                miss_info,
            })
        })
        .take(usize::from(u8::MAX))
        .collect();
    SMSG_SPELL_GO {
        cast_item: Guid::new(caster_guid),
        caster: Guid::new(caster_guid),
        spell: spell_id,
        flags,
        hits,
        misses,
        targets,
    }
}

pub const SMSG_PERIODICAURALOG_OPCODE: u16 = 0x024E;
pub const SMSG_SPELLENERGIZELOG_OPCODE: u16 = 0x0151;
pub const SMSG_SPELLLOGMISS_OPCODE: u16 = 0x024B;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeriodicTick {
    Damage {
        damage: u32,
        school: u8,
        absorbed: u32,
        resisted: u32,
    },
    // `percent_of_max` names aura 20 or 21 (SPELL_AURA_OBS_MOD_HEALTH, _MANA) in place of 8 or 24.
    Heal {
        amount: u32,
        percent_of_max: bool,
    },
    ManaLeech {
        power_type: u8,
        drained: u32,
        multiplier_bits: u32,
    },
    Energize {
        power_type: u8,
        amount: u32,
        percent_of_max: bool,
    },
}

/// gtker writes the damage school as a u8; build 5875 reads a u32.
pub fn build_periodic_aura_log(
    target_guid: u64,
    caster_guid: u64,
    spell_id: u32,
    tick: PeriodicTick,
) -> Vec<u8> {
    const SPELL_AURA_PERIODIC_DAMAGE: u32 = 3;
    const SPELL_AURA_PERIODIC_HEAL: u32 = 8;
    const SPELL_AURA_PERIODIC_ENERGIZE: u32 = 24;
    const SPELL_AURA_OBS_MOD_HEALTH: u32 = 20;
    const SPELL_AURA_OBS_MOD_MANA: u32 = 21;
    let mut body = Vec::with_capacity(40);
    write_packed_guid_u64(&mut body, target_guid);
    write_packed_guid_u64(&mut body, caster_guid);
    body.extend_from_slice(&spell_id.to_le_bytes());
    body.extend_from_slice(&1u32.to_le_bytes());
    let fields: Vec<u32> = match tick {
        PeriodicTick::Damage {
            damage,
            school,
            absorbed,
            resisted,
        } => vec![
            SPELL_AURA_PERIODIC_DAMAGE,
            damage,
            u32::from(school),
            absorbed,
            resisted,
        ],
        PeriodicTick::Heal {
            amount,
            percent_of_max,
        } => {
            let aura = if percent_of_max {
                SPELL_AURA_OBS_MOD_HEALTH
            } else {
                SPELL_AURA_PERIODIC_HEAL
            };
            vec![aura, amount]
        }
        PeriodicTick::ManaLeech {
            power_type,
            drained,
            multiplier_bits,
        } => {
            vec![64, u32::from(power_type), drained, multiplier_bits]
        }
        PeriodicTick::Energize {
            power_type,
            amount,
            percent_of_max,
        } => {
            let aura = if percent_of_max {
                SPELL_AURA_OBS_MOD_MANA
            } else {
                SPELL_AURA_PERIODIC_ENERGIZE
            };
            vec![aura, u32::from(power_type), amount]
        }
    };
    for field in fields {
        body.extend_from_slice(&field.to_le_bytes());
    }
    body
}

/// Packed target, packed caster, spell, power type as u32, amount.
pub fn build_spell_energize_log(
    target_guid: u64,
    caster_guid: u64,
    spell_id: u32,
    power_type: u8,
    amount: u32,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(30);
    write_packed_guid_u64(&mut body, target_guid);
    write_packed_guid_u64(&mut body, caster_guid);
    body.extend_from_slice(&spell_id.to_le_bytes());
    body.extend_from_slice(&u32::from(power_type).to_le_bytes());
    body.extend_from_slice(&amount.to_le_bytes());
    body
}

/// Spell, full caster guid, extended-info flag 0, count 1, full target guid, `SpellMissInfo` byte.
pub fn build_spell_log_miss(
    caster_guid: u64,
    spell_id: u32,
    target_guid: u64,
    miss_info: u8,
) -> Vec<u8> {
    build_spell_log_misses(caster_guid, spell_id, &[(target_guid, miss_info)])
}

/// SpellLogMiss::AppendBodyTo uses full GUIDs and a u32 count, unlike SPELL_GO.
pub fn build_spell_log_misses(caster_guid: u64, spell_id: u32, misses: &[(u64, u8)]) -> Vec<u8> {
    let mut body = Vec::with_capacity(17 + 9 * misses.len());
    body.extend_from_slice(&spell_id.to_le_bytes());
    body.extend_from_slice(&caster_guid.to_le_bytes());
    body.push(0);
    body.extend_from_slice(&(misses.len() as u32).to_le_bytes());
    for &(target, reason) in misses {
        body.extend_from_slice(&target.to_le_bytes());
        body.push(reason);
    }
    body
}

pub const SMSG_SPELLLOGEXECUTE_OPCODE: u16 = 0x024C;

/// Build 5875 SpellLogExecute::AppendBodyTo packs only the caster GUID.
/// Heal and energize use their dedicated packets after build 1.9.4.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ExecuteLog {
    DurabilityDamage {
        guid: u64,
        item: u32,
    },
    Item(u32),
    Target {
        effect: u32,
        guid: u64,
    },
    PowerDrain {
        guid: u64,
        amount: u32,
        power: u8,
        multiplier: f32,
    },
    ExtraAttacks {
        guid: u64,
        count: u32,
    },
    Interrupt {
        guid: u64,
        spell: u32,
    },
}

impl ExecuteLog {
    fn effect(self) -> u32 {
        match self {
            Self::DurabilityDamage { .. } => 111,
            Self::Item(_) => 24,
            Self::Target { effect, .. } => effect,
            Self::PowerDrain { .. } => 8,
            Self::ExtraAttacks { .. } => 19,
            Self::Interrupt { .. } => 68,
        }
    }

    fn append(self, body: &mut Vec<u8>) {
        match self {
            Self::DurabilityDamage { guid, item } => {
                body.extend(guid.to_le_bytes());
                body.extend(item.to_le_bytes());
                body.extend(u32::MAX.to_le_bytes());
            }
            Self::Item(item) => body.extend(item.to_le_bytes()),
            Self::Target { guid, .. } => body.extend(guid.to_le_bytes()),
            Self::PowerDrain {
                guid,
                amount,
                power,
                multiplier,
            } => {
                body.extend(guid.to_le_bytes());
                body.extend(amount.to_le_bytes());
                body.extend(u32::from(power).to_le_bytes());
                body.extend(multiplier.to_le_bytes());
            }
            Self::ExtraAttacks { guid, count } | Self::Interrupt { guid, spell: count } => {
                body.extend(guid.to_le_bytes());
                body.extend(count.to_le_bytes());
            }
        }
    }
}

/// One block per effect index, with targets in hit order within each block.
pub fn build_execute_log(caster: u64, spell: u32, entries: &[(u8, ExecuteLog)]) -> Vec<u8> {
    let mut groups = std::collections::BTreeMap::<u8, Vec<ExecuteLog>>::new();
    for &(index, entry) in entries {
        groups.entry(index).or_default().push(entry);
    }
    let mut body = Vec::new();
    write_packed_guid_u64(&mut body, caster);
    body.extend(spell.to_le_bytes());
    body.extend((groups.len() as u32).to_le_bytes());
    for group in groups.into_values() {
        body.extend(group[0].effect().to_le_bytes());
        body.extend((group.len() as u32).to_le_bytes());
        for entry in group {
            entry.append(&mut body);
        }
    }
    body
}

pub fn build_item_creation_log(caster: u64, spell: u32, items: &[(u8, u32)]) -> Vec<u8> {
    let entries: Vec<_> = items
        .iter()
        .map(|&(index, item)| (index, ExecuteLog::Item(item)))
        .collect();
    build_execute_log(caster, spell, &entries)
}

pub fn build_spell_failed_other(caster_guid: u64, spell_id: u32) -> SMSG_SPELL_FAILED_OTHER {
    SMSG_SPELL_FAILED_OTHER {
        caster: Guid::new(caster_guid),
        id: spell_id,
    }
}

pub fn build_ai_reaction_hostile(creature_guid: u64) -> SMSG_AI_REACTION {
    SMSG_AI_REACTION {
        guid: Guid::new(creature_guid),
        reaction: AiReaction::Hostile,
    }
}

pub fn build_ai_reaction_alert(creature_guid: u64) -> SMSG_AI_REACTION {
    SMSG_AI_REACTION {
        guid: Guid::new(creature_guid),
        reaction: AiReaction::Alert,
    }
}

pub fn build_attack_start(attacker_guid: u64, victim_guid: u64) -> SMSG_ATTACKSTART {
    SMSG_ATTACKSTART {
        attacker: Guid::new(attacker_guid),
        victim: Guid::new(victim_guid),
    }
}

pub fn build_attack_stop(attacker_guid: u64, victim_guid: u64) -> SMSG_ATTACKSTOP {
    SMSG_ATTACKSTOP {
        player: Guid::new(attacker_guid),
        enemy: Guid::new(victim_guid),
        unknown1: 0,
    }
}

/// Facts from the swing roll that cannot be recovered from its final outcome.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SwingContext {
    pub can_dodge: bool,
    pub can_parry: bool,
    pub pvp: bool,
    pub player_max_health: Option<u32>,
}

impl SwingContext {
    fn flags(self, outcome: u8, damage: u32, absorbed: u32, avoided: u32) -> u32 {
        const HITINFO_ROLLED_DODGE: u32 = 0x100;
        const HITINFO_ROLLED_PARRY: u32 = 0x200;
        const HITINFO_BLOOD_SPURT: u32 = 0x2000;
        const HITINFO_PVP: u32 = 0x40000;
        let mut flags = if self.pvp { HITINFO_PVP } else { 0 };
        // Miss, immunity, evade and mechanic resistance precede both avoidance checks.
        if matches!(outcome, 2 | 8..=10) {
            return flags;
        }
        if self.can_dodge {
            flags |= HITINFO_ROLLED_DODGE;
        }
        if outcome != 3 && self.can_parry {
            flags |= HITINFO_ROLLED_PARRY;
        }
        // Only white swings retain the damage a dodge or parry prevented.
        let impact = if matches!(outcome, 3 | 4) {
            avoided
        } else {
            damage.saturating_add(absorbed)
        };
        if self
            .player_max_health
            .is_some_and(|health| impact > health / 5)
        {
            flags |= HITINFO_BLOOD_SPURT;
        }
        flags
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct WhiteSwing {
    pub offhand: bool,
    pub context: SwingContext,
    pub school: u8,
    pub resisted: u32,
    pub absorbed: u32,
    pub avoided: u32,
}

pub fn build_attacker_state_update(
    attacker_guid: u64,
    target_guid: u64,
    damage: u32,
    outcome: u8,
    blocked_amount: u32,
    spell_id: u32,
    swing: WhiteSwing,
) -> crate::world::Packet {
    let mut message = attacker_state_update(
        attacker_guid,
        target_guid,
        damage,
        outcome,
        blocked_amount,
        spell_id,
    );
    for entry in &mut message.damages {
        entry.spell_school_mask = u32::from(swing.school);
        entry.resist = swing.resisted;
        entry.absorb = swing.absorbed;
    }
    let mut flags = message.hit_info.as_int()
        | swing
            .context
            .flags(outcome, damage, swing.absorbed, swing.avoided);
    if swing.offhand {
        flags |= 0x4; // HITINFO_LEFTSWING
    }
    if swing.absorbed > 0 {
        flags |= 0x20;
    }
    if swing.resisted > 0 {
        flags |= 0x40;
    }
    if outcome == 7 || blocked_amount > 0 {
        flags |= 0x800;
    }
    if matches!(outcome, 3 | 4) || damage > 0 || blocked_amount > 0 {
        flags |= 0x2;
    }
    // vmangos RollMeleeOutcomeAgainst sets HITINFO_SWINGNOHITSOUND on an evade.
    if outcome == 9 {
        flags |= HITINFO_SWINGNOHITSOUND;
    }
    let mut packet = crate::world::encode(&ServerOpcodeMessage::SMSG_ATTACKERSTATEUPDATE(
        Box::new(message),
    ))
    .expect("one melee damage entry fits a world frame");
    // The binding's HitInfo enum cannot represent combined flags or HITINFO_BLOCK (0x800).
    packet.body[..4].copy_from_slice(&flags.to_le_bytes());
    packet
}

fn attacker_state_update(
    attacker_guid: u64,
    target_guid: u64,
    damage: u32,
    hit_info: u8,
    blocked_amount: u32,
    spell_id: u32,
) -> SMSG_ATTACKERSTATEUPDATE {
    let (hit_info, damage_state) = match hit_info {
        1 => (HitInfo::CriticalHit, u32::from(VICTIMSTATE_NORMAL)),
        2 => (HitInfo::Miss, u32::from(VICTIMSTATE_UNAFFECTED)),
        3 => (HitInfo::NormalSwing, u32::from(VICTIMSTATE_DODGE)),
        4 => (HitInfo::NormalSwing, u32::from(VICTIMSTATE_PARRY)),
        5 => (HitInfo::Glancing, u32::from(VICTIMSTATE_NORMAL)),
        6 => (HitInfo::Crushing, u32::from(VICTIMSTATE_NORMAL)),
        7 => (
            HitInfo::AffectsVictim,
            u32::from(if damage == 0 {
                VICTIMSTATE_BLOCK
            } else {
                VICTIMSTATE_NORMAL
            }),
        ),
        8 => (HitInfo::NormalSwing, u32::from(VICTIMSTATE_IS_IMMUNE)),
        9 => (HitInfo::Miss, u32::from(VICTIMSTATE_EVADES)),
        _ => (HitInfo::AffectsVictim, u32::from(VICTIMSTATE_NORMAL)),
    };
    SMSG_ATTACKERSTATEUPDATE {
        hit_info,
        attacker: Guid::new(attacker_guid),
        target: Guid::new(target_guid),
        total_damage: damage,
        damages: vec![DamageInfo {
            spell_school_mask: 0,
            damage_float: damage as f32,
            damage_uint: damage,
            absorb: 0,
            resist: 0,
        }],
        damage_state,
        unknown1: 0,
        spell_id,
        blocked_amount,
    }
}

/// A queued strike's swing, reported after its SMSG_SPELL_GO and before its damage log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueuedStrikeSwing {
    pub context: SwingContext,
    pub attacker_guid: u64,
    pub target_guid: u64,
    pub spell_id: u32,
    /// The `AttackOutcome::wire` code of the strike's table roll.
    pub outcome: u8,
    pub damage: u32,
    /// SpellSchool index 0..=6.
    pub school: u8,
    pub absorbed: u32,
    pub resisted: u32,
    pub blocked: u32,
    /// False for a Spell with SPELL_ATTR_ON_NEXT_SWING_NO_DAMAGE; its damage shows only in the log.
    pub reports_damage: bool,
}

// vmangos SendMeleeAttackingStateUpdate.
pub fn build_queued_strike_swing(strike: QueuedStrikeSwing) -> crate::world::Packet {
    const HITINFO_AFFECTS_VICTIM: u32 = 0x2;
    const HITINFO_MISS: u32 = 0x10;
    const HITINFO_ABSORB: u32 = 0x20;
    const HITINFO_RESIST: u32 = 0x40;
    const HITINFO_CRITICALHIT: u32 = 0x80;
    const HITINFO_ROLLED_BLOCK: u32 = 0x400;
    const HITINFO_BLOCK: u32 = 0x800;
    const HITINFO_SUPPRESS_MISS_TEXT: u32 = 0x1000;
    const HITINFO_GLANCING: u32 = 0x4000;
    const HITINFO_CRUSHING: u32 = 0x8000;
    const HITINFO_NOACTION: u32 = 0x10000;
    let (table_flags, victim_state) = match strike.outcome {
        1 => (HITINFO_CRITICALHIT, VICTIMSTATE_NORMAL),
        2 => (HITINFO_MISS, VICTIMSTATE_UNAFFECTED),
        3 => (0, VICTIMSTATE_DODGE),
        4 => (0, VICTIMSTATE_PARRY),
        5 => (HITINFO_GLANCING, VICTIMSTATE_NORMAL),
        6 => (HITINFO_CRUSHING, VICTIMSTATE_NORMAL),
        7 => (HITINFO_ROLLED_BLOCK | HITINFO_BLOCK, VICTIMSTATE_BLOCK),
        8 => (0, VICTIMSTATE_IS_IMMUNE),
        9 => (HITINFO_MISS | HITINFO_SWINGNOHITSOUND, VICTIMSTATE_EVADES),
        10 => (HITINFO_RESIST, VICTIMSTATE_UNAFFECTED),
        _ => (0, VICTIMSTATE_NORMAL),
    };
    let landed = victim_state == VICTIMSTATE_NORMAL;
    let mut flags = HITINFO_NOACTION
        | table_flags
        | strike
            .context
            .flags(strike.outcome, strike.damage, strike.absorbed, 0);
    if landed {
        if strike.blocked > 0 {
            flags |= HITINFO_ROLLED_BLOCK | HITINFO_BLOCK;
        }
        if strike.absorbed > 0 {
            flags |= HITINFO_ABSORB;
        }
        if strike.resisted > 0 {
            flags |= HITINFO_RESIST;
        }
        if strike.damage > 0 || strike.blocked > 0 {
            flags |= HITINFO_AFFECTS_VICTIM;
        }
    }
    let shown = (landed && strike.reports_damage).then_some(strike);
    let damage = shown.map_or(0, |strike| strike.damage);
    let absorb = shown.map_or(0, |strike| strike.absorbed);
    let resist = shown.map_or(0, |strike| strike.resisted);
    let blocked_amount = shown.map_or(0, |strike| strike.blocked);
    if damage == 0 && absorb == 0 && resist == 0 && blocked_amount == 0 && flags & HITINFO_MISS == 0
    {
        flags |= HITINFO_SUPPRESS_MISS_TEXT;
    }
    let message = SMSG_ATTACKERSTATEUPDATE {
        hit_info: HitInfo::NormalSwing,
        attacker: Guid::new(strike.attacker_guid),
        target: Guid::new(strike.target_guid),
        total_damage: damage,
        damages: vec![DamageInfo {
            spell_school_mask: shown.map_or(0, |strike| u32::from(strike.school)),
            damage_float: damage as f32,
            damage_uint: damage,
            absorb,
            resist,
        }],
        damage_state: u32::from(victim_state),
        // vmangos attackerState: 1000 on a landed strike.
        unknown1: if landed { 1000 } else { 0 },
        spell_id: strike.spell_id,
        blocked_amount,
    };
    let mut packet = crate::world::encode(&ServerOpcodeMessage::SMSG_ATTACKERSTATEUPDATE(
        Box::new(message),
    ))
    .expect("one melee damage entry fits a world frame");
    packet.body[..4].copy_from_slice(&flags.to_le_bytes());
    packet
}

const HITINFO_SWINGNOHITSOUND: u32 = 0x0008_0000;
const VICTIMSTATE_UNAFFECTED: u8 = 0;
const VICTIMSTATE_NORMAL: u8 = 1;
const VICTIMSTATE_DODGE: u8 = 2;
const VICTIMSTATE_PARRY: u8 = 3;
const VICTIMSTATE_BLOCK: u8 = 5;
const VICTIMSTATE_EVADES: u8 = 6;
const VICTIMSTATE_IS_IMMUNE: u8 = 7;

#[cfg(test)]
mod tests {
    use super::*;
    use wow_world_messages::vanilla::{HitInfo, SpellSchool};

    #[test]
    fn execute_log_writes_durability_sentinels_and_full_object_guids() {
        let guid = 0xf110_1234_5678_9abc;
        let body = build_execute_log(
            1,
            7,
            &[
                (2, ExecuteLog::Target { effect: 76, guid }),
                (0, ExecuteLog::DurabilityDamage { guid: 3, item: 42 }),
                (
                    0,
                    ExecuteLog::DurabilityDamage {
                        guid: 4,
                        item: u32::MAX,
                    },
                ),
            ],
        );
        let mut expected = vec![1, 1];
        for word in [
            7u32,
            2,
            111,
            2,
            3,
            0,
            42,
            u32::MAX,
            4,
            0,
            u32::MAX,
            u32::MAX,
            76,
            1,
        ] {
            expected.extend(word.to_le_bytes());
        }
        expected.extend(guid.to_le_bytes());
        assert_eq!(body, expected);
    }

    #[test]
    fn execute_log_groups_happiness_drain_and_pet_dismissal_by_effect_index() {
        let guid = 0xf140_0000_0000_0042u64;
        let body = build_execute_log(
            51,
            2641,
            &[
                (1, ExecuteLog::Target { effect: 102, guid }),
                (
                    0,
                    ExecuteLog::PowerDrain {
                        guid,
                        amount: 50000,
                        power: 4,
                        multiplier: 0.0,
                    },
                ),
            ],
        );
        let mut expected = vec![1, 51];
        expected.extend([2641u32, 2, 8, 1].into_iter().flat_map(u32::to_le_bytes));
        expected.extend(guid.to_le_bytes());
        expected.extend(
            [50000u32, 4, 0, 102, 1]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        expected.extend(guid.to_le_bytes());
        assert_eq!(body, expected);
    }

    #[test]
    fn created_items_share_a_block_only_within_the_same_effect_index() {
        let body = build_item_creation_log(51, 5504, &[(2, 9), (0, 5), (0, 7)]);
        let mut expected = vec![1, 51];
        expected.extend(
            [5504_u32, 2, 24, 2, 5, 7, 24, 1, 9]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        assert_eq!(body, expected);
    }

    #[test]
    fn openings_name_the_packed_object_and_hit_it_instead_of_the_caster() {
        use wow_world_messages::Message;
        // Quest 4681, then type-only, Drawing Kit, mining, herbs and Pick Lock.
        let guid = 0xf110_02b0_3d3d_03b5_u64;
        for spell in [3366, 22810, 12304, 2575, 2366, 1804] {
            let mut target = vec![0, 8, 0xff];
            target.extend(guid.to_le_bytes());
            let mut start = Vec::new();
            build_spell_start(2, spell, 1000, guid, None)
                .write_into_vec(&mut start)
                .unwrap();
            assert_eq!(&start[14..], target);
            let mut go = Vec::new();
            build_spell_go(2, spell, guid, None)
                .write_into_vec(&mut go)
                .unwrap();
            let mut expected = vec![1];
            expected.extend(guid.to_le_bytes());
            expected.push(0);
            expected.extend(target);
            assert_eq!(&go[10..], expected);
        }
    }

    #[test]
    fn sand_trap_hides_only_the_start_from_the_combat_log() {
        use wow_world_messages::Message;
        let mut start = Vec::new();
        build_spell_start(1, 25648, 0, 0, Some((5996, 24)))
            .write_into_vec(&mut start)
            .unwrap();
        assert_eq!(&start[8..], &[1, 0, 0, 0, 0, 0, 0, 0]);
        let mut go = Vec::new();
        build_spell_go(1, 25648, 0, None)
            .write_into_vec(&mut go)
            .unwrap();
        assert_eq!(&go[8..10], &[0, 1]);
    }

    #[test]
    fn spell_log_miss_writes_one_full_count_and_keeps_each_targets_reason() {
        let body = build_spell_log_misses(11, 42, &[(19, 7), (3, 11)]);
        assert_eq!(
            body,
            [
                42, 0, 0, 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 19, 0, 0, 0, 0, 0, 0, 0, 7, 3,
                0, 0, 0, 0, 0, 0, 0, 11
            ]
        );
    }

    #[test]
    fn spell_go_caps_hits_and_misses_independently_in_selection_order() {
        let units: Vec<_> = (1..=256)
            .flat_map(|id| [(id, None), (id + 300, Some(SpellMissInfo::Miss))])
            .collect();
        let go = build_spell_go_units(1, 42, 0, None, &units);
        assert_eq!((go.hits.len(), go.misses.len()), (255, 255));
        assert_eq!(go.hits[254].guid(), 255);
        assert_eq!(go.misses[254].target.guid(), 555);
    }

    #[test]
    fn a_target_item_is_packed_after_the_lists_and_never_a_unit_hit() {
        use wow_world_messages::Message;
        let item = 0x4000_0000_0000_0007;
        let mut start = Vec::new();
        build_spell_start(2, 42, 1000, item, None)
            .write_into_vec(&mut start)
            .unwrap();
        assert_eq!(&start[14..], &[16, 0, 0x81, 7, 0x40]);
        let mut go = Vec::new();
        build_spell_go(2, 42, item, None)
            .write_into_vec(&mut go)
            .unwrap();
        assert_eq!(&go[10..], &[0, 0, 16, 0, 0x81, 7, 0x40]);
    }

    #[test]
    fn spell_start_carries_cast_bar_timer() {
        assert_eq!(build_spell_start(0xF1, 133, 3500, 0, None).timer, 3500);
        assert_eq!(build_spell_start(0xF1, 133, 0, 0, None).timer, 0);
        let s = build_spell_start(0xF1, 75, 0, 0xBEEF, Some((5996, 24)));
        assert_eq!(
            s.flags
                .get_ammo()
                .map(|a| (a.ammo_display_id, a.ammo_inventory_type)),
            Some((5996, 24))
        );
        assert!(s.targets.target_flags.get_unit().is_some());
        let go = build_spell_go_outcome(
            0xF1,
            75,
            0xBEEF,
            Some((5996, 24)),
            Some(SpellMissInfo::Miss),
        );
        assert!(go.hits.is_empty());
        assert_eq!(go.misses.len(), 1);
    }

    #[test]
    fn spell_go_aims_at_the_target_not_self() {
        let caster = 0xF130_0000_0000_0001u64;
        let target = 0xF130_0000_0000_00AAu64;
        assert_eq!(
            build_spell_go(caster, 133, target, None).hits,
            vec![Guid::new(target)]
        );
        assert_eq!(
            build_spell_go(caster, 133, 0, None).hits,
            vec![Guid::new(caster)]
        );
    }

    #[test]
    fn a_spell_go_lists_every_unit_it_hit_and_each_unit_it_missed() {
        let (caster, target, second, third) = (0xF1, 0xAA, 0xBB, 0xCC);
        let go = build_spell_go_units(
            caster,
            421,
            target,
            None,
            &[
                (target, None),
                (second, Some(SpellMissInfo::Resist)),
                (third, None),
            ],
        );
        assert_eq!(go.hits, vec![Guid::new(target), Guid::new(third)]);
        assert_eq!(
            go.misses
                .iter()
                .map(|miss| (miss.target, miss.miss_info))
                .collect::<Vec<_>>(),
            vec![(Guid::new(second), SpellMissInfo::Resist)]
        );
        let unit = go.targets.target_flags.get_unit().expect("UNIT flag set");
        assert_eq!(unit.unit_target, Guid::new(target));
    }

    #[test]
    fn spell_go_targets_carry_unit_for_the_missile_trajectory() {
        // Missile animation requires TARGET_FLAG_UNIT; hits[] alone is insufficient.
        let caster = 0xF130_0000_0000_0001u64;
        let target = 0xF130_0000_0000_00AAu64;
        let go = build_spell_go(caster, 686, target, None);
        let unit = go.targets.target_flags.get_unit().expect("UNIT flag set");
        assert_eq!(unit.unit_target, Guid::new(target));
        let self_go = build_spell_go(caster, 686, 0, None);
        assert!(self_go.targets.target_flags.get_unit().is_none());
    }

    #[test]
    fn spell_go_at_a_ground_point_lists_no_hits_and_writes_the_destination_block() {
        use wow_world_messages::Message;
        let mut bytes = Vec::new();
        build_spell_go_dest(5, 1725, (1.5, -2.0, 30.25))
            .write_into_vec(&mut bytes)
            .unwrap();
        let mut want = vec![0x01, 0x05, 0x01, 0x05];
        want.extend_from_slice(&1725u32.to_le_bytes());
        want.extend_from_slice(&0x0100u16.to_le_bytes());
        want.extend_from_slice(&[0, 0]);
        want.extend_from_slice(&0x0040u16.to_le_bytes());
        for coordinate in [1.5f32, -2.0, 30.25] {
            want.extend_from_slice(&coordinate.to_le_bytes());
        }
        assert_eq!(bytes, want);
    }

    #[test]
    fn a_mana_leech_log_carries_the_drain_and_float_gain_multiplier() {
        let body = build_periodic_aura_log(
            7,
            3,
            5138,
            PeriodicTick::ManaLeech {
                power_type: 0,
                drained: 21,
                multiplier_bits: 1.5f32.to_bits(),
            },
        );
        let mut expected = vec![1, 7, 1, 3];
        for field in [5138u32, 1, 64, 0, 21, 1.5f32.to_bits()] {
            expected.extend(field.to_le_bytes());
        }
        assert_eq!(body, expected);
    }

    #[test]
    fn spell_delayed_carries_the_caster_guid_and_delay_ms() {
        let caster = 0xF130_0000_0000_0007u64;
        let d = build_spell_delayed(caster, 500);
        assert_eq!(d.guid, Guid::new(caster));
        assert_eq!(d.delay_time, 500);
    }

    #[test]
    fn cast_result_ok_body_is_spell_id_plus_status_byte() {
        let body = build_cast_result_ok(686);
        assert_eq!(body.len(), 5, "spell_id(u32 LE) + status(u8)");
        assert_eq!(u32::from_le_bytes(body[0..4].try_into().unwrap()), 686);
        assert_eq!(body[4], 0x00, "SPELL_RESULT_STATUS_OKAY");
    }

    #[test]
    fn spell_cooldown_carries_the_spell_and_duration() {
        let msg = build_spell_cooldown(0xF1, 6673, 6000);
        assert_eq!(msg.guid.guid(), 0xF1);
        assert_eq!(
            msg.cooldowns.len(),
            1,
            "only the just-cast spell gets a cooldown entry"
        );
        assert_eq!(msg.cooldowns[0].id, 6673);
        assert_eq!(
            msg.cooldowns[0].cooldown_time,
            std::time::Duration::from_millis(6000)
        );
    }

    #[test]
    fn a_stealth_warning_is_an_alert_from_the_creature() {
        let creature = lyracore_shared::guid::creature(620, 1);
        let msg = build_ai_reaction_alert(creature);
        assert_eq!(msg.guid.guid(), creature);
        assert_eq!(msg.reaction, AiReaction::Alert);
    }

    #[test]
    fn attack_start_carries_attacker_and_victim() {
        let player = 1u64;
        let chicken = lyracore_shared::guid::creature(620, 1);
        let msg = build_attack_start(player, chicken);
        assert_eq!(msg.attacker.guid(), player);
        assert_eq!(msg.victim.guid(), chicken);
    }

    fn melee_packet(packet: crate::world::Packet) -> benilla_protocol::messages::AttackerState {
        let (decoded, tail) =
            benilla_protocol::messages::parse_server_with_tail(packet.opcode, &packet.body)
                .unwrap();
        assert_eq!(tail, 0);
        let benilla_protocol::messages::ServerPacket::AttackerState(swing) = decoded else {
            panic!("expected SMSG_ATTACKERSTATEUPDATE");
        };
        swing
    }

    #[test]
    fn offhand_swings_identify_the_hand_even_when_avoided() {
        for (outcome, damage) in [(0, 20), (1, 0), (3, 0), (4, 0)] {
            let flags = |offhand| {
                melee_packet(build_attacker_state_update(
                    1,
                    2,
                    damage,
                    outcome,
                    0,
                    0,
                    WhiteSwing {
                        offhand,
                        ..Default::default()
                    },
                ))
                .hit_info
            };
            assert_eq!(flags(false) & 4, 0);
            assert_eq!(flags(true), flags(false) | 4);
        }
    }

    #[test]
    fn attacker_state_update_is_one_physical_normal_swing() {
        let character = 1u64;
        let chicken = lyracore_shared::guid::creature(620, 1);
        let swing = melee_packet(build_attacker_state_update(
            character,
            chicken,
            7,
            0,
            0,
            0,
            WhiteSwing::default(),
        ));
        assert_eq!(swing.attacker, character);
        assert_eq!(swing.victim, chicken);
        assert_eq!(swing.hit_info, 0x2);
        assert_eq!(swing.victim_state, 1);
        assert_eq!(swing.damage, 7);
        assert_eq!(swing.school, 0);
        assert_eq!(swing.absorb, 0);
        assert_eq!(swing.resist, 0);
        assert_eq!(swing.blocked, 0);
    }

    #[test]
    fn a_magic_swing_names_its_school_and_the_resisted_part() {
        let swing = melee_packet(build_attacker_state_update(
            1,
            2,
            9,
            0,
            0,
            0,
            WhiteSwing {
                school: 2,
                resisted: 3,
                ..Default::default()
            },
        ));
        assert_eq!((swing.school, swing.damage, swing.resist), (2, 9, 3));
        assert_eq!(swing.hit_info & 0x40, 0x40);
    }

    #[test]
    fn attacker_state_update_maps_hit_info_discriminant() {
        for (outcome, damage, blocked, flags, state) in [
            (0, 7, 0, 0x2, 1),
            (1, 14, 0, 0x82, 1),
            (2, 0, 0, 0x10, 0),
            (3, 0, 0, 0x2, 2),
            (4, 0, 0, 0x2, 3),
            (5, 4, 0, 0x4002, 1),
            (6, 15, 0, 0x8002, 1),
            (7, 5, 25, 0x802, 1),
            (7, 0, 25, 0x802, 5),
            (7, 5, 0, 0x802, 1),
            (8, 0, 0, 0, 7),
            (9, 0, 0, 0x8_0010, 6),
        ] {
            let packet = build_attacker_state_update(
                1,
                2,
                damage,
                outcome,
                blocked,
                0,
                WhiteSwing::default(),
            );
            assert_eq!(packet.opcode, 0x14a);
            assert_eq!(
                u32::from_le_bytes(packet.body[..4].try_into().unwrap()),
                flags
            );
            let state_offset = packet.body.len() - 16;
            assert_eq!(
                u32::from_le_bytes(
                    packet.body[state_offset..state_offset + 4]
                        .try_into()
                        .unwrap()
                ),
                state
            );
            let swing = melee_packet(packet);
            assert_eq!(swing.damage, damage);
            assert_eq!(swing.hit_info, flags);
            assert_eq!(swing.victim_state, state);
            assert_eq!(swing.blocked, blocked);
        }
        let ranged = melee_packet(build_attacker_state_update(
            1,
            2,
            9,
            0,
            0,
            75,
            WhiteSwing::default(),
        ));
        assert_eq!(ranged.melee_spell_id, 75);
        assert_eq!(ranged.damage, 9);
    }

    fn heroic_strike(outcome: u8, damage: u32, blocked: u32) -> QueuedStrikeSwing {
        QueuedStrikeSwing {
            attacker_guid: 1,
            target_guid: 2,
            spell_id: 78,
            outcome,
            damage,
            blocked,
            ..QueuedStrikeSwing::default()
        }
    }

    // Expected from vmangos SendMeleeAttackingStateUpdate and SetDamageDependentHitInfoFlags.
    #[test]
    fn a_queued_strike_swing_carries_its_spell_outcome_and_block_without_damage() {
        for (outcome, damage, blocked, flags, state) in [
            (2, 0, 0, 0x10010, 0),
            (3, 0, 0, 0x11000, 2),
            (4, 0, 0, 0x11000, 3),
            (8, 0, 0, 0x11000, 7),
            (9, 0, 0, 0x9_0010, 6),
            (10, 0, 0, 0x11040, 0),
            (0, 40, 0, 0x11002, 1),
            (1, 80, 0, 0x11082, 1),
            (5, 28, 0, 0x15002, 1),
            (0, 0, 14, 0x11c02, 1),
            (5, 0, 9, 0x15c02, 1),
        ] {
            let swing = melee_packet(build_queued_strike_swing(heroic_strike(
                outcome, damage, blocked,
            )));
            assert_eq!((swing.hit_info, swing.victim_state), (flags, state));
            assert_eq!((swing.attacker, swing.victim), (1, 2));
            assert_eq!(swing.melee_spell_id, 78);
            assert_eq!((swing.damage, swing.blocked, swing.absorb), (0, 0, 0));
        }
    }

    #[test]
    fn swing_flags_follow_reached_defenses_and_player_damage_above_one_fifth() {
        let context = SwingContext {
            can_dodge: true,
            can_parry: true,
            pvp: true,
            player_max_health: Some(100),
        };
        for (outcome, expected) in [(2, 0x40000), (3, 0x40100), (4, 0x40300), (0, 0x42300)] {
            let packet = build_queued_strike_swing(QueuedStrikeSwing {
                context,
                absorbed: 1,
                ..heroic_strike(outcome, 20, 0)
            });
            assert_eq!(melee_packet(packet).hit_info & 0x42300, expected);
        }
        let white = WhiteSwing {
            context,
            avoided: 21,
            ..Default::default()
        };
        let packet = build_attacker_state_update(1, 2, 0, 3, 0, 0, white);
        assert_eq!(melee_packet(packet).hit_info & 0x42300, 0x42100);
        assert_eq!(context.flags(0, 19, 1, 0), 0x40300);
        assert_eq!(
            SwingContext {
                can_parry: true,
                ..Default::default()
            }
            .flags(0, 50, 0, 0),
            0x200
        );
    }

    #[test]
    fn a_queued_strike_that_reports_damage_fills_the_swing_fields() {
        let shown = QueuedStrikeSwing {
            school: 1,
            absorbed: 5,
            resisted: 3,
            reports_damage: true,
            ..heroic_strike(0, 40, 10)
        };
        let swing = melee_packet(build_queued_strike_swing(shown));
        assert_eq!(swing.hit_info, 0x10c62);
        assert_eq!(swing.victim_state, 1);
        assert_eq!(
            (
                swing.damage,
                swing.absorb,
                swing.resist,
                swing.blocked,
                swing.school
            ),
            (40, 5, 3, 10, 1)
        );
        let dodged = melee_packet(build_queued_strike_swing(QueuedStrikeSwing {
            reports_damage: true,
            ..heroic_strike(3, 0, 0)
        }));
        assert_eq!((dodged.hit_info, dodged.damage), (0x11000, 0));
    }

    #[test]
    fn qiraji_crystal_failure_names_the_required_zone() {
        assert_eq!(
            build_cast_requires_area(25953, 3428),
            [0x61, 0x65, 0, 0, 2, 0x5D, 0x64, 0x0D, 0, 0]
        );
    }

    #[test]
    fn cast_result_failed_body_carries_the_spell_status_and_reason() {
        assert_eq!(
            build_cast_result_failed(100, 0x4D),
            vec![100, 0, 0, 0, 0x02, 0x4D]
        );
    }

    #[test]
    fn spell_damage_log_renders_crit_and_breakdown() {
        let crit = build_spell_non_melee_damage_log(0x42, 0x7, 133, 30, 4, true, 5, 3, 0);
        assert_eq!(crit.hit_info, HitInfo::AffectsVictim);
        assert_eq!(crit.hit_info.as_int(), 0x2);
        assert_eq!(crit.damage, 30);
        assert_eq!(crit.resisted, 5);
        assert_eq!(crit.absorbed_damage, 3);
        assert_eq!(crit.blocked, 0);
        assert_eq!(crit.school, SpellSchool::Frost);
        let blocked = build_spell_non_melee_damage_log(0x42, 0x7, 78, 0, 0, false, 0, 0, 14);
        assert_eq!((blocked.damage, blocked.blocked), (0, 14));
        let normal = build_spell_non_melee_damage_log(0x42, 0x7, 133, 20, 0, false, 0, 0, 0);
        assert_eq!(normal.hit_info, HitInfo::NormalSwing);
        assert_eq!(normal.resisted, 0);
        assert_eq!(normal.absorbed_damage, 0);
        assert_eq!(normal.school, SpellSchool::Normal);
    }
}

pub fn build_spell_modifier_msgs(rows: &[(u64, u8, i32, bool)]) -> Vec<ServerOpcodeMessage> {
    use std::collections::BTreeMap;
    use wow_world_messages::vanilla::{SMSG_SET_FLAT_SPELL_MODIFIER, SMSG_SET_PCT_SPELL_MODIFIER};
    let mut totals: BTreeMap<(bool, u8, u8), i64> = BTreeMap::new();
    for &(mask, op, amount, pct) in rows {
        for bit in 0..64u8 {
            if mask & (1 << bit) != 0 {
                *totals.entry((pct, op, bit)).or_default() += amount as i64;
            }
        }
    }
    totals
        .into_iter()
        .map(|((pct, op, bit), value)| {
            // Signed totals use their two's-complement wire representation.
            let value = value as i32 as u32;
            if pct {
                ServerOpcodeMessage::SMSG_SET_PCT_SPELL_MODIFIER(SMSG_SET_PCT_SPELL_MODIFIER {
                    eff: bit,
                    op,
                    value,
                })
            } else {
                ServerOpcodeMessage::SMSG_SET_FLAT_SPELL_MODIFIER(SMSG_SET_FLAT_SPELL_MODIFIER {
                    eff: bit,
                    op,
                    value,
                })
            }
        })
        .collect()
}

#[cfg(test)]
mod spellmod_tests {
    use super::*;

    #[test]
    fn spell_modifier_messages_include_high_bits_and_clear_removed_modifiers() {
        let rows = [
            (1 << 63, 7, -5, false),
            (1 << 63, 7, 2, false),
            (1 << 32, 7, 0, true),
        ];
        let msgs = build_spell_modifier_msgs(&rows);
        let [ServerOpcodeMessage::SMSG_SET_FLAT_SPELL_MODIFIER(flat), ServerOpcodeMessage::SMSG_SET_PCT_SPELL_MODIFIER(pct)] =
            msgs.as_slice()
        else {
            panic!("expected one flat and one percent modifier");
        };
        assert_eq!((flat.eff, flat.op, flat.value as i32), (63, 7, -3));
        assert_eq!((pct.eff, pct.op, pct.value), (32, 7, 0));
    }

    #[test]
    fn spell_modifier_msgs_aggregate_per_op_and_bit() {
        let rows = vec![
            (0b1u64, 10u8, -100i32, false),
            (0b1, 10, -100, false),
            (0b11, 0, 5, true),
        ];
        let msgs = build_spell_modifier_msgs(&rows);
        assert_eq!(msgs.len(), 3);
        match &msgs[0] {
            ServerOpcodeMessage::SMSG_SET_FLAT_SPELL_MODIFIER(m) => {
                assert_eq!((m.eff, m.op, m.value as i32), (0, 10, -200));
            }
            other => panic!("expected FLAT first, got {other:?}"),
        }
    }
}
