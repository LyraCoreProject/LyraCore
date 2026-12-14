//! Script commands 76 and 89. A summon creates a new object, even if another
//! copy of the same template is already present.
use super::*;
use crate::world::Position;

const SCRIPT_BAND: u64 = 1 << 40;

#[table(accessor = game_script_object, index(accessor = by_owner, btree(columns = [owner_guid])))]
pub struct ScriptObject {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub owner_guid: u64,
    #[unique]
    pub guid: u64,
}

#[table(accessor = game_script_object_flags)]
pub struct ScriptObjectFlags {
    #[primary_key]
    pub guid: u64,
    pub flags: u32,
}

crate::outside_table_catalog!(game_script_object, game_script_object_flags);

pub(crate) fn flags(ctx: &ReducerContext, guid: u64, base: u32) -> u32 {
    ctx.db
        .game_script_object_flags()
        .guid()
        .find(guid)
        .map_or(base, |row| row.flags)
}

pub(crate) fn set_flags(ctx: &ReducerContext, object: &GameObject, flags: u32) {
    let rows = ctx.db.game_script_object_flags();
    rows.guid().delete(object.guid);
    rows.insert(ScriptObjectFlags {
        guid: object.guid,
        flags,
    });
    crate::native::object::flags_changed(ctx, object);
}

pub(super) fn clear_flags(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_script_object_flags().guid().delete(guid);
}

pub(crate) fn is_summon(guid: u64) -> bool {
    banded_local_id(SCRIPT_BAND, guid).is_some()
}

pub(crate) fn creator(ctx: &ReducerContext, guid: u64) -> u64 {
    if !is_summon(guid) {
        return 0;
    }
    ctx.db
        .game_script_object()
        .guid()
        .find(guid)
        // An object summoner tracks its replacement for cleanup but cannot be
        // the unit in GAMEOBJECT_CREATED_BY (WorldObject::SummonGameObject).
        .filter(|row| !is_gameobject_guid(row.owner_guid))
        .map_or(0, |row| row.owner_guid)
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    clear_flags(ctx, guid);
    if is_summon(guid) {
        ctx.db.game_script_object().guid().delete(guid);
    }
}

pub(crate) fn remove_owned(ctx: &ReducerContext, owner: u64) {
    let guids: Vec<_> = ctx
        .db
        .game_script_object()
        .by_owner()
        .filter(owner)
        .map(|row| row.guid)
        .collect();
    for guid in guids {
        let _ = despawn_from_relay(ctx, guid);
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct ObjectSummon {
    pub entry: u32,
    pub seconds: u32,
    // EventAI instructions compare exactly, including their authored coordinates.
    pub x_bits: u32,
    pub y_bits: u32,
    pub z_bits: u32,
    pub orientation_bits: u32,
}

impl ObjectSummon {
    pub(crate) fn parse(fields: &[&str]) -> Result<Self, String> {
        let [entry, seconds, x, y, z, o] = fields else {
            return Err("summon-object needs entry, seconds, x, y, z and orientation".into());
        };
        let bits = |s: &str| {
            s.parse::<f32>()
                .ok()
                .filter(|n| n.is_finite())
                .map(f32::to_bits)
                .ok_or_else(|| format!("invalid object coordinate {s}"))
        };
        Ok(Self {
            entry: entry
                .parse::<u32>()
                .ok()
                .filter(|id| *id != 0)
                .ok_or("invalid object entry")?,
            seconds: seconds.parse().map_err(|_| "invalid object lifetime")?,
            x_bits: bits(x)?,
            y_bits: bits(y)?,
            z_bits: bits(z)?,
            orientation_bits: bits(o)?,
        })
    }

    fn placement(self, source: Position) -> Position {
        let component = |bits, fallback| {
            let value = f32::from_bits(bits);
            if value == 0.0 {
                fallback
            } else {
                value
            }
        };
        Position {
            x: component(self.x_bits, source.x),
            y: component(self.y_bits, source.y),
            z: component(self.z_bits, source.z),
            orientation: component(self.orientation_bits, source.orientation),
        }
    }

    fn deadline(self, now: u64) -> u64 {
        if self.seconds == 0 {
            0
        } else {
            now + u64::from(self.seconds) * 1_000_000
        }
    }

    pub(crate) fn place(self, ctx: &ReducerContext, source: u64) -> Result<(), String> {
        self.place_rotated(ctx, source, [0.0; 4]).map(drop)
    }

    pub(super) fn place_rotated(
        self,
        ctx: &ReducerContext,
        source: u64,
        rotation: [f32; 4],
    ) -> Result<GameObject, String> {
        let (map_id, instance_id, position, owner_guid) =
            if let Some(unit) = ctx.db.game_world_entity().guid().find(source) {
                (
                    unit.map_id,
                    unit.instance_id,
                    crate::world::position(ctx, &unit),
                    source,
                )
            } else {
                let go = ctx
                    .db
                    .game_gameobject()
                    .guid()
                    .find(source)
                    .filter(|go| !go.despawned)
                    .ok_or("missing object summoner")?;
                (
                    go.map_id,
                    go.instance_id,
                    Position {
                        x: go.x,
                        y: go.y,
                        z: go.z,
                        orientation: go.orientation,
                    },
                    0,
                )
            };
        self.place_at(ctx, (map_id, instance_id), position, owner_guid, rotation)
    }

    pub(crate) fn place_at(
        self,
        ctx: &ReducerContext,
        (map_id, instance_id): (u32, u64),
        source: Position,
        owner_guid: u64,
        rotation: [f32; 4],
    ) -> Result<GameObject, String> {
        let position = self.placement(source);
        let objects = ctx.db.game_script_object();
        let mut row = objects.insert(ScriptObject {
            id: 0,
            owner_guid,
            guid: 0,
        });
        let base = crate::auth::own_guid_range(ctx).map_or(0, |range| range.0);
        let Some(guid) = banded_object_guid(SCRIPT_BAND, base, row.id) else {
            objects.id().delete(row.id);
            return Err("script object guid range exhausted".into());
        };
        let object = GameObject {
            guid,
            template_entry: self.entry,
            map_id,
            instance_id,
            x: position.x,
            y: position.y,
            z: position.z,
            orientation: position.orientation,
            state: 0,
            created_at: crate::time::now(ctx),
            respawn_at_micros: self.deadline(now_micros(ctx)),
            grid_x: 0,
            grid_y: 0,
            cell: 0,
            rotation_0: rotation[0],
            rotation_1: rotation[1],
            rotation_2: rotation[2],
            rotation_3: rotation[3],
            animation_progress: 100,
            respawn_min_secs: 0,
            respawn_max_secs: 0,
            despawned: false,
        };
        // Insertion publishes the create to nearby viewers, including GAMEOBJECT_CREATED_BY.
        row.guid = guid;
        objects.id().update(row);
        object.try_insert(ctx).inspect_err(|_| {
            objects.guid().delete(guid);
        })
    }
}

pub(crate) fn animation_id(value: &str) -> Result<u32, String> {
    value
        .parse()
        .ok()
        .filter(|id| *id <= 3)
        .ok_or_else(|| format!("invalid custom animation {value}"))
}

fn animation_object(source: u64, target: u64) -> Option<u64> {
    [target, source]
        .into_iter()
        .find(|guid| is_gameobject_guid(*guid))
}

/// Relay participants have already been resolved against the run's map and instance.
pub(crate) fn animate(
    ctx: &ReducerContext,
    source: u64,
    target: u64,
    id: u32,
) -> Result<(), String> {
    let guid = animation_object(source, target).ok_or("custom animation needs a gameobject")?;
    crate::native::object::custom_anim(ctx, guid, id);
    Ok(())
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpawnAnimation {
    pub spawn: u64,
    pub id: u32,
}

impl SpawnAnimation {
    pub(crate) fn execute(self, ctx: &ReducerContext, source: u64) -> bool {
        let Some(unit) = ctx.db.game_world_entity().guid().find(source) else {
            return false;
        };
        let guid = spawn_in(ctx, self.spawn, unit.instance_id);
        ctx.db
            .game_gameobject()
            .guid()
            .find(guid)
            .is_some_and(|object| {
                !object.despawned
                    && object.map_id == unit.map_id
                    && object.instance_id == unit.instance_id
                    && animate(ctx, source, guid, self.id).is_ok()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_summon_inherits_each_zero_and_expires_in_seconds() {
        let summon = ObjectSummon::parse(&["141980", "300", "0", "-2", "3", "-0"]).unwrap();
        let source = Position {
            x: 7.0,
            y: 8.0,
            z: 9.0,
            orientation: 1.25,
        };
        assert_eq!(
            summon.placement(source),
            Position {
                y: -2.0,
                z: 3.0,
                ..source
            }
        );
        assert_eq!(summon.deadline(17), 300_000_017);
        assert_eq!(
            ObjectSummon {
                seconds: 0,
                ..summon
            }
            .deadline(17),
            0
        );
        assert!(ObjectSummon::parse(&["1", "0", "NaN", "0", "0", "0"]).is_err());
        let first = banded_object_guid(SCRIPT_BAND, 0, 1).unwrap();
        assert!(is_summon(first));
        assert!(!is_summon(gameobject_guid(HUNTER_TRAP_BAND | 1)));
        assert!(!is_summon(pool_point_guid(SCRIPT_BAND | 1)));
    }

    #[test]
    fn custom_animation_prefers_target_then_source_and_requires_an_object() {
        let (a, b) = (gameobject_guid(1), gameobject_guid(2));
        assert_eq!(animation_object(a, b), Some(b));
        assert_eq!(animation_object(a, 7), Some(a));
        assert_eq!(animation_object(7, 0), None);
        assert_eq!(animation_id("3"), Ok(3));
        assert!(animation_id("4").is_err());
    }
}
