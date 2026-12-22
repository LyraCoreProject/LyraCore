//! vMaNGOS d9173eca Map::ScriptCommand_SetData and ScriptCommand_SetData64.
//! Keep GUIDs separate from the 32-bit fields read by instance conditions.
use super::{
    conditions, dungeons, upsert_state_row, EncounterBinding, EncounterSignal, ENCOUNTER_DONE,
    ENCOUNTER_FAILED, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
};
use crate::game_gameobject;
use spacetimedb::{table, ReducerContext, Table};

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstanceWrite {
    Guid(GuidWrite),
    Flames(FlameWrite),
    Darkreaver(u8),
    Avatar(EncounterSignal),
    Andorov(EncounterSignal),
    Emberseer,
    SpewLarva,
    Aquanis,
    TanninLooted,
    Aurius,
    Ribbly,
    Ironbark,
    Nefarius,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct GuidWrite {
    field: u32,
    raw: Option<u32>,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlameWrite {
    operation: u8,
    amount: u32,
}

impl InstanceWrite {
    pub(crate) fn parse(fields: &[&str]) -> Result<Self, String> {
        let number = |s: &str| {
            s.parse::<u32>()
                .map_err(|_| format!("invalid instance operand {s}"))
        };
        match fields {
            ["instance-encounter", "aurius", "1"] => Ok(Self::Aurius),
            ["instance-encounter", "ribbly", "3"] => Ok(Self::Ribbly),
            ["instance-encounter", "ironbark", "3"] => Ok(Self::Ironbark),
            // GOSSIP_OPTION_NEFARIUS is a callback, not a reset of field 6045.
            ["instance-encounter", "nefarius", "0"] => Ok(Self::Nefarius),
            ["instance-encounter", name, state] => {
                let (signal, native) = match *state {
                    "1" => (EncounterSignal::Begin, ENCOUNTER_IN_PROGRESS),
                    "2" => (EncounterSignal::Fail, ENCOUNTER_FAILED),
                    "3" => (EncounterSignal::Complete, ENCOUNTER_DONE),
                    _ => return Err("invalid encounter state".into()),
                };
                match *name {
                    "darkreaver" => Ok(Self::Darkreaver(native)),
                    "avatar" => Ok(Self::Avatar(signal)),
                    "andorov" => Ok(Self::Andorov(signal)),
                    "emberseer" if native == ENCOUNTER_DONE => Ok(Self::Emberseer),
                    _ => Err("invalid script encounter".into()),
                }
            }
            ["instance-start", "larva"] => Ok(Self::SpewLarva),
            ["instance-start", "aquanis"] => Ok(Self::Aquanis),
            ["instance-start", "tannin"] => Ok(Self::TanninLooted),
            ["instance-guid", field, "source"] => Ok(Self::Guid(GuidWrite {
                field: number(field)?,
                raw: None,
            })),
            ["instance-guid", field, raw] => Ok(Self::Guid(GuidWrite {
                field: number(field)?,
                raw: Some(number(raw)?),
            })),
            ["eternal-flames", op @ ("0" | "1" | "2"), amount] => Ok(Self::Flames(FlameWrite {
                operation: number(op)? as u8,
                amount: number(amount)?,
            })),
            _ => Err("invalid instance write".into()),
        }
    }

    // Command 37 is scoped to a map. Command 38 can take the final source GUID.
    pub(crate) fn encounter_map(self) -> Option<u32> {
        match self {
            Self::Darkreaver(_) => Some(289),
            Self::Avatar(_) | Self::Flames(_) => Some(109),
            Self::Andorov(_) => Some(509),
            Self::Emberseer => Some(229),
            Self::SpewLarva => Some(349),
            Self::Aquanis => Some(dungeons::blackfathom::MAP),
            Self::TanninLooted => Some(429),
            Self::Aurius => Some(329),
            Self::Ribbly => Some(230),
            Self::Ironbark => Some(429),
            Self::Nefarius => Some(469),
            Self::Guid(_) => None,
        }
    }

    pub(crate) fn apply(
        self,
        ctx: &ReducerContext,
        map: u32,
        instance: u64,
        source: u64,
    ) -> Result<(), String> {
        if instance == 0 || !crate::instance::run_is_live(ctx, instance, map) {
            return Err("missing live instance for script write".into());
        }
        if self.encounter_map().is_some_and(|expected| map != expected) {
            return Err(format!("encounter write outside its map: {map}"));
        }
        match self {
            Self::Darkreaver(state) => dungeons::scholomance::darkreaver(ctx, instance, state),
            Self::Aurius => {
                conditions::record(
                    ctx,
                    instance,
                    EncounterBinding::StratholmeAurius,
                    EncounterSignal::Begin,
                );
            }
            Self::Ribbly => super::blackrock_depths::bar::ribbly(ctx, instance)?,
            Self::Ironbark => dungeons::dire_maul::ironbark(ctx, instance),
            Self::Nefarius => dungeons::notifications::start_nefarius(ctx, instance),
            Self::Emberseer => {
                upsert_state_row(ctx, instance, conditions::key(map, 1), ENCOUNTER_DONE, 0)
            }
            Self::Avatar(signal) => dungeons::sunken_temple::notify(ctx, instance, signal)?,
            Self::Andorov(signal) => {
                let binding = EncounterBinding::RuinsOfAhnQirajAndorov;
                if !conditions::record(ctx, instance, binding, signal) {
                    return Err("invalid Andorov signal".into());
                }
                dungeons::ruins::notify(ctx, instance, binding, signal);
            }
            Self::SpewLarva => dungeons::maraudon::spew_larva(ctx, instance)?,
            Self::Aquanis => {
                // The existing Baron death hook completes this same encounter.
                upsert_state_row(
                    ctx,
                    instance,
                    conditions::key(map, 12),
                    super::ENCOUNTER_IN_PROGRESS,
                    1,
                );
            }
            Self::TanninLooted => {
                // DATA_TANNIN_LOOTED is a boolean, not a boss in combat.
                upsert_state_row(
                    ctx,
                    instance,
                    conditions::key(map, 13),
                    ENCOUNTER_NOT_STARTED,
                    1,
                );
            }
            Self::Flames(FlameWrite {
                operation: op,
                amount,
            }) => {
                let old =
                    conditions::data(ctx, map, instance, 10).ok_or("missing flame counter")?;
                let count = flames(old, op, amount)?;
                upsert_state_row(
                    ctx,
                    instance,
                    conditions::key(map, 10),
                    ENCOUNTER_NOT_STARTED,
                    count,
                );
            }
            Self::Guid(GuidWrite { field, raw }) => {
                let value = guid_value(raw, source)?;
                match (map, field) {
                    (229, 0) => {
                        dungeons::blackrock_spire::rooms::remove_guard(ctx, instance, value)
                    }
                    (109, 148830..=148835) => dungeons::sunken_temple::statue(ctx, instance, field),
                    _ => remember(ctx, instance, field, value),
                }
            }
        }
        Ok(())
    }
}

fn guid_value(raw: Option<u32>, source: u64) -> Result<u64, String> {
    match raw {
        Some(value) => Ok(u64::from(value)),
        None if source != 0 => Ok(source),
        None => Err("missing source for instance GUID".into()),
    }
}

fn flames(old: u32, op: u8, amount: u32) -> Result<u32, String> {
    // instance_sunken_temple.cpp:58,503 stores the uint32 result in a uint8.
    let value = match op {
        0 => amount,
        1 => old.wrapping_add(amount),
        2 => old.saturating_sub(amount),
        _ => return Err("unknown flame counter operation".into()),
    };
    Ok(value & 0xff)
}

#[table(accessor = game_instance_script_guid, name = "volatile_game_instance_script_guid")]
pub struct InstanceScriptGuid {
    #[primary_key]
    pub key: u128,
    #[index(btree)]
    pub instance: u64,
    pub value: u64,
}
crate::outside_table_catalog!(game_instance_script_guid);

pub(crate) fn remember(ctx: &ReducerContext, instance: u64, field: u32, value: u64) {
    let rows = ctx.db.game_instance_script_guid();
    let key = guid_key(instance, field);
    rows.key().delete(key);
    rows.insert(InstanceScriptGuid {
        key,
        instance,
        value,
    });
}

fn guid_key(instance: u64, field: u32) -> u128 {
    (u128::from(instance) << 32) | u128::from(field)
}

pub(crate) fn guid(ctx: &ReducerContext, instance: u64, field: u32) -> Option<u64> {
    ctx.db
        .game_instance_script_guid()
        .key()
        .find(guid_key(instance, field))
        .map(|row| row.value)
}

// ScriptMgr.cpp:2898-2905. Instance data already contains the local copy's GUID.
pub(crate) fn gameobject(
    ctx: &ReducerContext,
    (map, instance): (u32, u64),
    field: u32,
) -> Result<u64, String> {
    if instance == 0 || !crate::instance::run_is_live(ctx, instance, map) {
        return Err("missing gameobject instance".into());
    }
    let objects = ctx.db.game_gameobject();
    let object = match guid(ctx, instance, field) {
        Some(id) => objects.guid().find(id),
        // instance_blackrock_spire.cpp:829-849 stores these on object creation.
        None if map == 229 && matches!(field, 175706 | 175185) => objects
            .by_template_scope()
            .filter((field, map, instance))
            .next(),
        None => None,
    };
    object
        .filter(|go| !go.despawned && (go.map_id, go.instance_id) == (map, instance))
        .map(|go| go.guid)
        .ok_or_else(|| format!("missing instance gameobject {field}"))
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db
        .game_instance_script_guid()
        .instance()
        .delete(instance);
    super::blackrock_depths::clear_sequences(ctx, instance);
    dungeons::blackrock_spire::clear_sequences(ctx, instance);
    dungeons::blackrock_spire::rooms::clear(ctx, instance);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quest_and_gossip_writes_accept_only_their_own_state_and_map() {
        for (name, state, map) in [
            ("aurius", "1", 329),
            ("ribbly", "3", 230),
            ("ironbark", "3", 429),
            ("nefarius", "0", 469),
        ] {
            let write = InstanceWrite::parse(&["instance-encounter", name, state]).unwrap();
            assert_eq!(write.encounter_map(), Some(map));
            assert!(InstanceWrite::parse(&["instance-encounter", name, "2"]).is_err());
        }
    }

    #[test]
    fn source_guid_is_full_width_and_raw_zero_is_a_write() {
        assert_eq!(guid_value(None, u64::MAX), Ok(u64::MAX));
        assert_eq!(guid_value(Some(0), 7), Ok(0));
        assert!(guid_value(None, 0).is_err());
        assert_ne!(guid_key(1, u32::MAX), guid_key(2, u32::MAX));
    }

    #[test]
    fn eternal_flames_accumulate_and_decrement_stops_at_zero() {
        let mut count = 0;
        for expected in 1..=4 {
            count = flames(count, 1, 1).unwrap();
            assert_eq!(count, expected);
        }
        assert_eq!(flames(count, 2, 5), Ok(0));
        assert_eq!(flames(255, 1, 1), Ok(0));
    }
}
