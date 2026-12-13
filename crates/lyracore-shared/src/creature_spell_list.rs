//! The values a Spell List slot stores, as vmangos `creature_spells` holds them.

/// vmangos `CREATURE_SPELLS_MAX_SPELLS`.
pub const SLOTS_PER_LIST: u8 = 8;

/// vmangos `CREATURE_CASTING_DELAY`: a creature goes through its Spell List once per interval.
pub const PASS_INTERVAL_MS: u64 = 1_200;

/// vmangos `ObjectMgr::LoadCreatureSpells` loads a probability of 0 or above 100 as 100.
#[must_use]
pub fn loaded_probability(source: u32) -> u8 {
    u8::try_from(source)
        .ok()
        .filter(|probability| (1..=100).contains(probability))
        .unwrap_or(100)
}

/// vmangos `CastFlags`.
pub mod cast_flag {
    pub const INTERRUPT_PREVIOUS: u16 = 0x001;
    pub const TRIGGERED: u16 = 0x002;
    pub const FORCE_CAST: u16 = 0x004;
    pub const MAIN_RANGED_SPELL: u16 = 0x008;
    pub const TARGET_UNREACHABLE: u16 = 0x010;
    pub const AURA_NOT_PRESENT: u16 = 0x020;
    pub const ONLY_IN_MELEE: u16 = 0x040;
    pub const NOT_IN_MELEE: u16 = 0x080;
    pub const TARGET_CASTING: u16 = 0x100;
    pub const ALL: u16 = 0x1FF;
}

/// vmangos `SelectFlags`, the first parameter of a threat-list target.
pub mod select_flag {
    pub const IN_LOS: u32 = 0x001;
    pub const PLAYER: u32 = 0x002;
    pub const POWER_MANA: u32 = 0x004;
    pub const POWER_RAGE: u32 = 0x008;
    pub const POWER_ENERGY: u32 = 0x010;
    pub const IN_MELEE_RANGE: u32 = 0x040;
    pub const NOT_IN_MELEE_RANGE: u32 = 0x080;
    pub const NO_TOTEM: u32 = 0x100;
    pub const PLAYER_NOT_GM: u32 = 0x200;
    pub const PET: u32 = 0x400;
    pub const NOT_PLAYER: u32 = 0x800;
    pub const POWER_NOT_MANA: u32 = 0x1000;
    pub const ALL: u32 = 0x1FDF;
}

/// Whom a slot casts at: vmangos `ScriptTarget`, read with the caster as the provided target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotTarget {
    Caster,
    Victim,
    SecondThreat {
        select_flags: u32,
    },
    LastThreat {
        select_flags: u32,
    },
    RandomThreat {
        select_flags: u32,
    },
    RandomThreatNotTop {
        select_flags: u32,
    },
    NearestThreat {
        select_flags: u32,
    },
    FarthestThreat {
        select_flags: u32,
    },
    OwnerOrCaster,
    Owner,
    CreatureByEntry {
        entry: u32,
        radius_yd: u32,
        random: bool,
    },
    /// The importer stores the spawn's primary entry in the otherwise unused second parameter.
    CreatureByGuid {
        spawn_id: u32,
        entry: u32,
    },
    InstanceCreature(u32),
    MapEventSource(u32),
    MapEventTarget(u32),
    MapEventExtra {
        event: u32,
        entry: u32,
    },
    NearestPlayer {
        radius_yd: u32,
        kind: PlayerTarget,
    },
    /// A radius of 0 is the spell's range, or 30 yards for a spell without one.
    RandomFriend {
        radius_yd: u32,
        except_caster: bool,
    },
    /// `missing_health_pct` of 0 is vmangos's default of 50.
    InjuredFriend {
        radius_yd: u32,
        missing_health_pct: u32,
        except_caster: bool,
    },
    FriendMissingAura {
        radius_yd: u32,
        spell_id: u32,
        except_caster: bool,
    },
    ControlledFriend {
        radius_yd: u32,
    },
    /// A GameObject target, which is never a unit, so vmangos never casts the slot.
    NotAUnit,
    /// A target type the Module does not resolve; the slot never casts.
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerTarget {
    Any,
    Hostile,
    Friendly,
}

impl SlotTarget {
    /// A threat-list target without select flags excludes totems, as in `GetTargetByType`.
    #[must_use]
    pub fn of(cast_target: u8, param_1: u32, param_2: u32) -> Self {
        let select_flags = if param_1 == 0 {
            select_flag::NO_TOTEM
        } else {
            param_1
        };
        match cast_target {
            0 => Self::Caster,
            1 => Self::Victim,
            2 => Self::SecondThreat { select_flags },
            3 => Self::LastThreat { select_flags },
            4 => Self::RandomThreat { select_flags },
            5 => Self::RandomThreatNotTop { select_flags },
            6 => Self::NearestThreat { select_flags },
            7 => Self::FarthestThreat { select_flags },
            8 => Self::OwnerOrCaster,
            9 => Self::Owner,
            10 | 28 => Self::CreatureByEntry {
                entry: param_1,
                radius_yd: param_2,
                random: cast_target == 28,
            },
            11 => Self::CreatureByGuid {
                spawn_id: param_1,
                entry: param_2,
            },
            12 => Self::InstanceCreature(param_1),
            22 => Self::MapEventSource(param_1),
            23 => Self::MapEventTarget(param_1),
            24 => Self::MapEventExtra {
                event: param_1,
                entry: param_2,
            },
            25..=27 => Self::NearestPlayer {
                radius_yd: param_1,
                kind: match cast_target {
                    25 => PlayerTarget::Any,
                    26 => PlayerTarget::Hostile,
                    _ => PlayerTarget::Friendly,
                },
            },
            16 => Self::RandomFriend {
                radius_yd: param_1,
                except_caster: param_2 != 0,
            },
            17 | 18 => Self::InjuredFriend {
                radius_yd: param_1,
                missing_health_pct: param_2,
                except_caster: cast_target == 18,
            },
            19 | 20 => Self::FriendMissingAura {
                radius_yd: param_1,
                spell_id: param_2,
                except_caster: cast_target == 20,
            },
            21 => Self::ControlledFriend { radius_yd: param_1 },
            13..=15 | 29 => Self::NotAUnit,
            _ => Self::Unsupported,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probability_of_zero_or_above_100_loads_as_100() {
        assert_eq!(loaded_probability(0), 100);
        assert_eq!(loaded_probability(101), 100);
        assert_eq!(loaded_probability(300), 100);
        assert_eq!(loaded_probability(1), 1);
        assert_eq!(loaded_probability(65), 65);
        assert_eq!(loaded_probability(100), 100);
    }

    #[test]
    fn a_threat_list_target_without_select_flags_excludes_totems() {
        assert_eq!(
            SlotTarget::of(4, 0, 0),
            SlotTarget::RandomThreat {
                select_flags: select_flag::NO_TOTEM
            }
        );
        assert_eq!(
            SlotTarget::of(5, select_flag::PLAYER, 0),
            SlotTarget::RandomThreatNotTop {
                select_flags: select_flag::PLAYER
            }
        );
    }

    #[test]
    fn the_except_variants_exclude_the_caster_and_gameobject_targets_are_no_unit() {
        assert_eq!(
            SlotTarget::of(17, 0, 20),
            SlotTarget::InjuredFriend {
                radius_yd: 0,
                missing_health_pct: 20,
                except_caster: false
            }
        );
        assert_eq!(
            SlotTarget::of(18, 40, 0),
            SlotTarget::InjuredFriend {
                radius_yd: 40,
                missing_health_pct: 0,
                except_caster: true
            }
        );
        assert_eq!(
            SlotTarget::of(20, 0, 3229),
            SlotTarget::FriendMissingAura {
                radius_yd: 0,
                spell_id: 3229,
                except_caster: true
            }
        );
        assert_eq!(SlotTarget::of(15, 0, 0), SlotTarget::NotAUnit);
        assert_eq!(SlotTarget::of(12, 0, 30), SlotTarget::InstanceCreature(0));
        assert_eq!(SlotTarget::of(30, 0, 0), SlotTarget::Unsupported);
        assert_eq!(SlotTarget::of(29, 1, 0), SlotTarget::NotAUnit);
    }
}
