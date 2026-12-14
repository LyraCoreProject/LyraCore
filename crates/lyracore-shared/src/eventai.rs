/// vmangos SpellAuraDefines.h TOTAL_AURAS. Zero matches any incoming spell.
pub const TOTAL_AURAS: u32 = 193;

/// Wrenix's apparatus is the explicit spell target. Both spells create an item for the caster.
#[must_use]
pub fn is_object_conjure(spell: u32) -> bool {
    matches!(spell, 9977 | 9949)
}

const DEFINITION_REVISION_DOMAIN: &[u8] = b"lyracore-eventai-definition-v1";

/// The revision the Module checks on `{subject}@{revision}@{rules}` before it loads a definition.
#[must_use]
pub fn definition_revision(subject: &str, rules: &str) -> u64 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(DEFINITION_REVISION_DOMAIN);
    hasher.update(subject.as_bytes());
    hasher.update(b"@");
    hasher.update(rules.as_bytes());
    u64::from_le_bytes(
        hasher.finalize().as_bytes()[..8]
            .try_into()
            .expect("a BLAKE3 digest has at least eight bytes"),
    )
}

/// One `import_creature_ai_definitions` row; `subject` is `entry:{entry}` or `guid:{guid}`.
#[must_use]
pub fn encode_definition(subject: &str, rules: &str) -> String {
    format!("{subject}@{}@{rules}", definition_revision(subject, rules))
}

/// A vmangos script table; docs/data-ingestion.md#script-tables has how its scripts are numbered.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ScriptTable {
    Generic,
    QuestStart,
    QuestEnd,
    Gossip,
    Event,
    CreatureMovement,
    GameObject,
    AreaTrigger,
    Spell,
    CreatureSpell,
}

impl ScriptTable {
    pub const ALL: [Self; 10] = [
        Self::Generic,
        Self::QuestStart,
        Self::QuestEnd,
        Self::Gossip,
        Self::Event,
        Self::CreatureMovement,
        Self::GameObject,
        Self::AreaTrigger,
        Self::Spell,
        Self::CreatureSpell,
    ];

    pub const MAX_SCRIPT_ID: u32 = (1 << Self::ID_BITS) - 1;

    const ID_BITS: u32 = 29;

    #[must_use]
    pub const fn source_table(self) -> &'static str {
        match self {
            Self::Generic => "generic_scripts",
            Self::QuestStart => "quest_start_scripts",
            Self::QuestEnd => "quest_end_scripts",
            Self::Gossip => "gossip_scripts",
            Self::Event => "event_scripts",
            Self::CreatureMovement => "creature_movement_scripts",
            Self::GameObject => "gameobject_scripts",
            Self::Spell => "spell_scripts",
            Self::AreaTrigger => "areatrigger_scripts",
            Self::CreatureSpell => "creature_spells_scripts",
        }
    }

    /// The Relay Definition id of this table's script; `None` for id 0 or one too large to tag.
    #[must_use]
    pub const fn relay_id(self, script_id: u32) -> Option<u32> {
        if script_id == 0 || script_id > Self::MAX_SCRIPT_ID {
            return None;
        }
        // Split the area-trigger namespace so existing catalogue IDs stay stable.
        let tag = match self {
            Self::AreaTrigger if script_id >= 1 << 28 => return None,
            Self::Spell | Self::CreatureSpell if script_id >= 1 << 27 => return None,
            Self::CreatureSpell => 31 << 27,
            Self::Spell => 15 << 28,
            _ => (self as u32) << Self::ID_BITS,
        };
        Some(tag | script_id)
    }

    /// Generic callbacks inherit the map event's source, which can be a Character.
    #[must_use]
    pub const fn character_is_source(self) -> bool {
        matches!(
            self,
            Self::Generic
                | Self::Event
                | Self::GameObject
                | Self::AreaTrigger
                | Self::Gossip
                | Self::Spell
        )
    }
}

/// Validate vmangos map event operands and return the generic scripts they may start.
/// EDIT leaves a field unchanged when its signed value is negative.
pub fn map_event_callbacks(
    command: u32,
    data: [u32; 4],
    params: [i32; 4],
) -> Result<Vec<u32>, String> {
    match command {
        61 | 63 if params.iter().any(|value| *value < 0) => {}
        61 | 63 | 69 => {
            let mut callbacks = Vec::new();
            for id in [params[1], params[3]] {
                if id > 0 {
                    let relay = ScriptTable::Generic.relay_id(id as u32).ok_or_else(|| {
                        format!("map event callback {id} exceeds the script id range")
                    })?;
                    if !callbacks.contains(&relay) {
                        callbacks.push(relay);
                    }
                }
            }
            return Ok(callbacks);
        }
        62 if data[1] <= 1 => return Ok(Vec::new()),
        64 if matches!(data[2], 0 | 3) || (matches!(data[2], 1 | 2) && data[1] != 0) => {
            return Ok(Vec::new());
        }
        65 if data[3] <= 2 => return Ok(Vec::new()),
        66 if data[2] <= 2 => return Ok(Vec::new()),
        _ => {}
    }
    Err(format!("command:{command}:parameters"))
}

/// A map event finishes once. Editing its rules can introduce new callbacks,
/// but repeating an existing callback does not start a second child script.
#[derive(Default)]
pub struct MapEventDependencies(std::collections::BTreeMap<u32, std::collections::BTreeSet<u32>>);

impl MapEventDependencies {
    pub fn charge(&mut self, command: u32, event: u32, mut callbacks: Vec<u32>) -> Vec<u32> {
        match command {
            61 => {
                self.0.insert(event, callbacks.iter().copied().collect());
            }
            69 => {
                if let Some(known) = self.0.get_mut(&event) {
                    callbacks.retain(|id| known.insert(*id));
                }
            }
            _ => {}
        }
        callbacks
    }
}

/// The `scope` of a `game_gossip_script` row, and of a `game_gossip_option_detail` row.
pub mod gossip_script_scope {
    /// `owner` is a `game_gossip_option` row id.
    pub const ENTRY_OPTION: u8 = 0;
    /// `owner` is a `game_gossip_menu_profile_option` row id.
    pub const PROFILE_OPTION: u8 = 1;
    /// `owner` is a creature entry and `text_id` the greeting that starts the script.
    pub const ENTRY_GREETING: u8 = 2;
    /// `owner` is a menu id and `text_id` the greeting that starts the script.
    pub const PROFILE_GREETING: u8 = 3;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_definition_row_keeps_the_revision_the_importer_has_always_written() {
        assert_eq!(
            encode_definition("entry:6", "17,aggro,100,1,once,all,ordinary,flee"),
            "entry:6@12649877892465313675@17,aggro,100,1,once,all,ordinary,flee"
        );
    }

    #[test]
    fn a_generic_script_keeps_its_id_and_every_other_table_has_its_own_ids() {
        assert_eq!(ScriptTable::Generic.relay_id(8_134_901), Some(8_134_901));
        assert_eq!(ScriptTable::QuestStart.relay_id(1), Some((1 << 29) | 1));
        assert_eq!(
            ScriptTable::GameObject.relay_id(234_837),
            Some((6 << 29) | 234_837)
        );
        let ids: std::collections::BTreeSet<_> = ScriptTable::ALL
            .into_iter()
            .map(|table| table.relay_id(7))
            .collect();
        assert_eq!(ids.len(), ScriptTable::ALL.len());
    }

    #[test]
    fn an_id_that_cannot_carry_its_table_has_no_relay_id() {
        for table in ScriptTable::ALL {
            assert_eq!(table.relay_id(0), None);
            let max = match table {
                ScriptTable::AreaTrigger => (1 << 28) - 1,
                ScriptTable::Spell | ScriptTable::CreatureSpell => (1 << 27) - 1,
                _ => ScriptTable::MAX_SCRIPT_ID,
            };
            assert!(table.relay_id(max).is_some());
            assert_eq!(table.relay_id(max + 1), None);
        }
    }
}
