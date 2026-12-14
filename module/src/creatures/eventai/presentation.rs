use super::super::presentation::NpcFlagsProjection;

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImportVerifiedRajaxxProjection {
    _private: (),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlagOverride {
    Base,
    Set,
    Clear,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreaturePresentationMount {
    Clear,
    Raider,
    Kerr,
    Huntress,
    TwilightMarauder,
}

impl CreaturePresentationMount {
    pub(crate) fn display_id(self) -> u32 {
        match self {
            Self::Clear => 0,
            Self::Raider => 207,
            Self::Kerr => 2_328,
            Self::Huntress => 9_991,
            Self::TwilightMarauder => 14_337,
        }
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScriptDisplayAction {
    Morph,
    Mount,
    DefaultMount,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptDisplay {
    pub action: ScriptDisplayAction,
    pub id: u32,
    pub from_template: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptResistance {
    pub school: u8,
    pub value: i32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreaturePresentationInstruction {
    SetFaction { faction_template: u32 },
    ShowTemplateDisplay { template_entry: u32 },
    SetCreatureMount { mount: CreaturePresentationMount },
    SetNpcFlags { flags: NpcFlagsProjection },
    EmptyMana,
    ClearVirtualMainHand,
    SetNotAttackable,
    ClearNotAttackable,
    SetImmuneToPlayers,
    ClearImmuneToPlayers,
    SetImmuneToCreatures,
    ClearImmuneToCreatures,
    SetImmuneToPlayersAndCreatures,
    ClearImmuneToPlayersAndCreatures,
    SetNotSelectable,
    // Persisted variant order and payload must survive publication over classic-db Realms.
    SetRajaxxSpawnProtection(ImportVerifiedRajaxxProjection),
    ModifyNpcFlags(super::RelayFlagChange),
    ScriptDisplay(ScriptDisplay),
    SetEquipment(super::relay::RelayEquipment),
    SetGossipMenu { menu_id: u32 },
    GameObject(super::relay::EventAiGameObject),
    ModifyUnitFlags(super::RelayFlagChange),
    RestoreFaction,
    FactionUntilHome { faction_template: u32 },
    SetMaxMana(u32),
    SetAttackPower(u32),
    SetFly(bool),
    Appearance(super::relay::DirectAppearance),
    SetResistance(ScriptResistance),
    FactionUntilCombatStop { faction_template: u32 },
}
