//! Scripted GameObject lifetime, client identity, visibility and animation.
use super::*;
use crate::world::Position;

const SCRIPT_BAND: u64 = 1 << 40;

// WorldObject::SetWorldMask copies the mask at creation. Default objects,
// creatures and characters share bit zero. Store only overrides.
const DEFAULT_WORLD: u32 = 1;

#[table(accessor = game_world_object_mask)]
pub struct WorldObjectMask {
    #[primary_key]
    pub guid: u64,
    pub mask: u32,
}

crate::character_owned!(delete, fn sweep_delete_game_world_object_mask(ctx, character_guid) {
    forget_mask(ctx, character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_world_object_mask());

pub(crate) fn forget_mask(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_world_object_mask().guid().delete(guid);
}

fn world_mask(ctx: &ReducerContext, guid: u64) -> u32 {
    ctx.db
        .game_world_object_mask()
        .guid()
        .find(guid)
        .map_or(DEFAULT_WORLD, |row| row.mask)
}

/// The revision of the masks while there are none and every object is in the world of everyone.
pub(crate) fn unmasked(ctx: &ReducerContext) -> Option<u64> {
    let masks = ctx.db.game_world_object_mask();
    masks.revision().filter(|_| masks.count() == 0)
}

fn shares_world(viewer: u32, object: u32) -> bool {
    viewer & object != 0
}

pub(crate) struct ViewerWorld {
    viewer: u64,
    mask: std::cell::OnceCell<Option<u32>>,
}

impl ViewerWorld {
    pub(crate) fn new(viewer: u64) -> Self {
        Self {
            viewer,
            mask: std::cell::OnceCell::new(),
        }
    }

    fn shares_mask(&self, ctx: &ReducerContext, object: u64) -> bool {
        let load =
            || (ctx.db.game_world_object_mask().count() != 0).then(|| world_mask(ctx, self.viewer));
        let mask = *self.mask.get_or_init(load);
        crate::pass::audit("viewer world mask", || mask, load);
        mask.is_none_or(|mask| shares_world(mask, world_mask(ctx, object)))
            || crate::auth::is_game_master(ctx, self.viewer)
    }

    pub(crate) fn sees(&self, ctx: &ReducerContext, object: &crate::aoi::objects::Spot) -> bool {
        !object.despawned
            && self.shares_mask(ctx, object.guid)
            && crate::hunter_trap::shows_to(ctx, object, self.viewer)
    }
}

pub(crate) fn visible_in_world(ctx: &ReducerContext, viewer: u64, object: u64) -> bool {
    ViewerWorld::new(viewer).shares_mask(ctx, object)
}

#[table(accessor = game_script_object, index(accessor = by_owner, btree(columns = [owner_guid])))]
pub struct ScriptObject {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub owner_guid: u64,
    #[unique]
    pub guid: u64,
    // SpellEffects.cpp, EffectTransmitted. A portal remembers its creator's
    // group even if the creator later leaves this map.
    #[default(0u64)]
    pub owner_group: u64,
    #[default(0u32)]
    pub created_by_spell: u32,
    #[default(0u32)]
    pub caster_level: u32,
}

#[table(accessor = game_script_object_flags)]
pub struct ScriptObjectFlags {
    #[primary_key]
    pub guid: u64,
    pub flags: u32,
}

// GO_JUST_DEACTIVATED and AddObjectToRemoveList are drained on the next
// object update. A deletion takes precedence over any respawn request.
#[table(accessor = game_script_object_pending)]
pub struct PendingObject {
    #[primary_key]
    pub go_guid: u64,
    pub respawn_secs: Option<u32>,
}

// Keep the placement and its instance link when a script unloads a static spawn.
#[table(accessor = game_script_object_unloaded)]
pub struct UnloadedObject {
    #[primary_key]
    pub go_guid: u64,
}

// Vanilla uses 24 bits each for entry and counter. Keep shard identity in
// the database, reserving the counter interval between operator and package spawns.
const FIRST_TEMP: u64 = lyracore_package_delta::OPERATOR_SPAWN_ID_CEIL as u64 + 1;
const TEMP_COUNT: u64 =
    lyracore_package_delta::ids::PACKAGE_GAMEOBJECT_ID_FLOOR as u64 - FIRST_TEMP;

#[table(accessor = game_script_object_client)]
pub struct ClientObject {
    #[primary_key]
    pub go_guid: u64,
    #[unique]
    pub client_id: u64,
}

fn packed(entry: u32, counter: u64) -> u64 {
    gameobject_guid((u64::from(entry) << 24) | counter)
}

fn temporary_id(entry: u32, seed: u64, mut available: impl FnMut(u64) -> bool) -> Option<u64> {
    if entry > 0xff_ffff {
        return None;
    }
    let start = seed % TEMP_COUNT;
    (0..TEMP_COUNT)
        .map(|offset| packed(entry, FIRST_TEMP + (start + offset) % TEMP_COUNT))
        .find(|id| available(*id))
}

pub(crate) fn reserve_client_id(
    ctx: &ReducerContext,
    guid: u64,
    entry: u32,
    seed: u64,
) -> Option<u64> {
    let ids = ctx.db.game_script_object_client();
    let client_id = temporary_id(entry, seed, |id| ids.client_id().find(id).is_none())?;
    ids.insert(ClientObject {
        go_guid: guid,
        client_id,
    });
    Some(client_id)
}

pub(crate) fn is_elevator(ctx: &ReducerContext, entry: u32) -> bool {
    ctx.db
        .game_gameobject_template()
        .entry()
        .find(entry)
        .is_some_and(|t| t.type_id == go_type::ELEVATOR)
}

pub(crate) fn client_id(ctx: &ReducerContext, object: &GameObject) -> u64 {
    client_id_for_type(ctx, object, is_elevator(ctx, object.template_entry))
}

pub(crate) fn client_id_for_type(ctx: &ReducerContext, object: &GameObject, elevator: bool) -> u64 {
    use lyracore_shared::guid;
    let id = ordinary_client_id(ctx, object);
    if elevator {
        guid::compose(guid::ELEVATOR, guid::low(id))
    } else {
        id
    }
}

fn ordinary_client_id(ctx: &ReducerContext, object: &GameObject) -> u64 {
    let counter = lyracore_shared::guid::low(object.guid);
    if is_placed(object.guid) && object.template_entry <= 0xff_ffff {
        packed(object.template_entry, counter)
    } else if is_summon(object.guid) {
        ctx.db
            .game_script_object_client()
            .go_guid()
            .find(object.guid)
            .map_or(object.guid, |row| row.client_id)
    } else {
        object.guid
    }
}

// Validate the whole packed value before translating a client-supplied counter.
pub(crate) fn server_id(ctx: &ReducerContext, guid: u64) -> u64 {
    use lyracore_shared::guid as ids;
    let elevator = ids::high(guid) == ids::ELEVATOR;
    if !is_gameobject_guid(guid) && !elevator {
        return guid;
    }
    let counter = guid & 0xff_ffff;
    if counter < FIRST_TEMP {
        let spawn = gameobject_guid(counter);
        if ctx
            .db
            .game_gameobject()
            .guid()
            .find(spawn)
            .is_some_and(|object| client_id(ctx, &object) == guid)
        {
            return spawn;
        }
    } else {
        let key = gameobject_guid(ids::low(guid));
        let server = ctx
            .db
            .game_script_object_client()
            .client_id()
            .find(key)
            .map_or(key, |r| r.go_guid);
        if ctx
            .db
            .game_gameobject()
            .guid()
            .find(server)
            .is_some_and(|go| client_id(ctx, &go) == guid)
        {
            return server;
        }
    }
    guid
}

crate::outside_table_catalog!(
    game_world_object_mask,
    game_script_object_client,
    game_script_object,
    game_script_object_flags,
    game_script_object_pending,
    game_script_object_unloaded
);

fn next_delay(previous: Option<u32>, seconds: u32) -> Option<u32> {
    previous.map(|old| if seconds == 0 { old } else { seconds })
}

pub(super) fn clear_delay_override(ctx: &ReducerContext, guid: u64) {
    let pending = ctx.db.game_script_object_pending();
    if let Some(mut row) = pending
        .go_guid()
        .find(guid)
        .filter(|r| r.respawn_secs.is_some_and(|s| s != 0))
    {
        row.respawn_secs = Some(0);
        pending.go_guid().update(row);
    }
}

pub(super) fn deactivating(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_script_object_pending()
        .go_guid()
        .find(guid)
        .is_some_and(|row| row.respawn_secs.is_some())
}

pub(crate) fn queue_deactivation(ctx: &ReducerContext, guid: u64, seconds: u32) {
    // SetLootState(GO_JUST_DEACTIVATED) replaces GO_NOT_READY, even
    // when a script spends the trap before its first active-cell tick.
    environment::cancel_arming(ctx, guid);
    // Command 81 changes the object's base delay immediately. Update may
    // follow a later script action, or even a publish with pending rows.
    if seconds != 0 {
        set_delay(ctx, guid, seconds);
    }
    let pending = ctx.db.game_script_object_pending();
    if let Some(mut row) = pending.go_guid().find(guid) {
        row.respawn_secs = next_delay(row.respawn_secs, seconds);
        pending.go_guid().update(row);
    } else {
        pending.insert(PendingObject {
            go_guid: guid,
            respawn_secs: Some(seconds),
        });
    }
}

pub(super) fn cancel_deactivation(ctx: &ReducerContext, guid: u64) {
    if deactivating(ctx, guid) {
        ctx.db.game_script_object_pending().go_guid().delete(guid);
    }
}

pub(super) fn removing(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_script_object_pending()
        .go_guid()
        .find(guid)
        .is_some_and(|row| row.respawn_secs.is_none())
}

pub(crate) fn queue_removal(ctx: &ReducerContext, object: &GameObject) {
    if removing(ctx, object.guid) {
        return;
    }
    let pending = ctx.db.game_script_object_pending();
    pending.go_guid().delete(object.guid);
    pending.insert(PendingObject {
        go_guid: object.guid,
        respawn_secs: None,
    });
    deletion_animation(ctx, object);
}

pub(super) fn mark_unloaded(ctx: &ReducerContext, guid: u64) {
    if !unloaded(ctx, guid) {
        ctx.db
            .game_script_object_unloaded()
            .insert(UnloadedObject { go_guid: guid });
    }
}

pub(super) fn unloaded(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_script_object_unloaded()
        .go_guid()
        .find(guid)
        .is_some()
}

pub(super) fn clear_pending(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_script_object_pending().go_guid().delete(guid);
    ctx.db.game_script_object_unloaded().go_guid().delete(guid);
}

pub(super) fn advance(ctx: &ReducerContext) -> usize {
    let pending = ctx.db.game_script_object_pending();
    let rows = pending.iter().collect::<Vec<_>>();
    let count = rows.len();
    for row in rows {
        let guid = row.go_guid;
        let respawn_secs = row.respawn_secs;
        if !pending.delete(row) {
            continue;
        }
        let Some(object) = ctx
            .db
            .game_gameobject()
            .guid()
            .find(guid)
            .filter(|go| !go.despawned)
        else {
            continue;
        };
        if let Some(seconds) = respawn_secs {
            deactivate_from_script(ctx, object, seconds);
        } else if !pool_member_used_up(ctx, guid) {
            if is_summon(guid)
                || lyracore_shared::guid::low(spawn_guid_of(ctx, &object)) > u64::from(u32::MAX)
            {
                let _ = despawn_from_relay(ctx, guid);
            } else {
                super::unload(ctx, object);
                mark_unloaded(ctx, guid);
            }
        }
    }
    count
}

pub(crate) fn flags(ctx: &ReducerContext, guid: u64, base: u32) -> u32 {
    ctx.db
        .game_script_object_flags()
        .guid()
        .find(guid)
        .map_or(base, |row| row.flags)
}

pub(crate) fn set_flags(ctx: &ReducerContext, object: &GameObject, flags: u32) {
    store_flags(ctx, object.guid, flags);
    crate::native::object::flags_changed(ctx, object);
}

// Activation resets publish the flags with the state change.
pub(super) fn store_flags(ctx: &ReducerContext, guid: u64, flags: u32) {
    let rows = ctx.db.game_script_object_flags();
    rows.guid().delete(guid);
    rows.insert(ScriptObjectFlags { guid, flags });
}

pub(super) fn clear_flags(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_script_object_flags().guid().delete(guid);
}

/// A spawn of the world database, of a Package or of an operator.
pub(crate) fn is_placed(guid: u64) -> bool {
    lyracore_shared::guid::low(guid) < FIRST_TEMP
}

pub(crate) fn is_summon(guid: u64) -> bool {
    banded_local_id(SCRIPT_BAND, guid).is_some()
}

/// Deletes every object that a script, a spell or a Summoning Ritual put into the world.
pub(crate) fn remove_summoned(ctx: &ReducerContext) {
    let bands = [SCRIPT_BAND, super::HUNTER_TRAP_BAND, super::RITUAL_BAND];
    let objects = ctx.db.game_gameobject();
    let summoned: Vec<u64> = objects
        .iter()
        .map(|object| object.guid)
        .filter(|&guid| {
            bands
                .iter()
                .any(|&band| banded_local_id(band, guid).is_some())
        })
        .collect();
    for guid in summoned {
        GameObject::delete(ctx, guid);
    }
}

/// The level is captured when the spell takes effect, including for a late viewer.
pub(crate) fn spell_fields(ctx: &ReducerContext, guid: u64) -> (u64, u32) {
    if let Some(id) = banded_local_id(super::RITUAL_BAND, guid) {
        use crate::summoning_ritual::game_summoning_ritual;
        return ctx
            .db
            .game_summoning_ritual()
            .id()
            .find(id)
            .map_or((0, 0), |r| (r.owner_guid, r.caster_level));
    }
    if let Some(id) = banded_local_id(super::HUNTER_TRAP_BAND, guid) {
        use crate::hunter_trap::game_hunter_trap;
        return ctx
            .db
            .game_hunter_trap()
            .id()
            .find(id)
            .map_or((0, 0), |r| (r.owner_guid, r.caster_level));
    }
    if !is_summon(guid) {
        return (0, 0);
    }
    ctx.db
        .game_script_object()
        .guid()
        .find(guid)
        .filter(|row| !is_gameobject_guid(row.owner_guid))
        .map_or((0, 0), |r| (r.owner_guid, r.caster_level))
}

pub(crate) fn creator(ctx: &ReducerContext, guid: u64) -> u64 {
    // Ritual participation has its own ownership rules.
    if banded_local_id(super::RITUAL_BAND, guid).is_some() {
        return 0;
    }
    spell_fields(ctx, guid).0
}

fn party_access(
    user: u64,
    owner: u64,
    present_player: Option<bool>,
    current: Option<u64>,
    user_group: Option<u64>,
    saved: u64,
) -> bool {
    match present_player {
        Some(true) => user == owner || current.is_some() && current == user_group,
        Some(false) => false,
        None => saved != 0 && user_group == Some(saved),
    }
}

pub(super) fn party_member(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    go: &GameObject,
) -> bool {
    let Some(source) = ctx.db.game_script_object().guid().find(go.guid) else {
        return false;
    };
    let owner = ctx
        .db
        .game_world_entity()
        .guid()
        .find(source.owner_guid)
        .filter(|u| crate::helpers::in_same_partition(u, go.map_id, go.instance_id));
    let group = |guid| crate::group::group_of(ctx, guid).map(|member| member.group_id);
    user.is_player()
        && party_access(
            user.guid,
            source.owner_guid,
            owner.as_ref().map(|u| u.is_player()),
            owner.and_then(|u| group(u.guid)),
            group(user.guid),
            source.owner_group,
        )
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    forget_mask(ctx, guid);
    clear_flags(ctx, guid);
    clear_pending(ctx, guid);
    if is_summon(guid) {
        ctx.db.game_script_object_client().go_guid().delete(guid);
        ctx.db.game_script_object().guid().delete(guid);
    }
}

pub(crate) fn remove_owned(ctx: &ReducerContext, owner: u64) {
    let guids: Vec<_> = ctx
        .db
        .game_script_object()
        .by_owner()
        .filter(owner)
        // A transmitted party portal has its own finite lifetime.
        .filter(|row| row.owner_group == 0)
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
        // CreatureEventAI only overrides JustSummoned(Creature*). Both base
        // GameObject overloads are empty. A GO must not fire the creature edge.
        self.place_for_cast(ctx, source).map(drop)
    }

    pub(crate) fn place_for_cast(self, ctx: &ReducerContext, source: u64) -> Result<u64, String> {
        self.place_from(ctx, source, [0.0; 4], true)
            .map(|go| client_id(ctx, &go))
    }

    pub(super) fn place_rotated(
        self,
        ctx: &ReducerContext,
        source: u64,
        rotation: [f32; 4],
    ) -> Result<GameObject, String> {
        self.place_from(ctx, source, rotation, false)
    }

    fn place_from(
        self,
        ctx: &ReducerContext,
        source: u64,
        rotation: [f32; 4],
        scripted: bool,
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
        self.insert_at(
            ctx,
            (map_id, instance_id),
            position,
            (owner_guid, 0),
            rotation,
            scripted.then(|| world_mask(ctx, source)),
        )
    }

    pub(crate) fn place_at(
        self,
        ctx: &ReducerContext,
        (map_id, instance_id): (u32, u64),
        source: Position,
        owner_guid: u64,
        rotation: [f32; 4],
    ) -> Result<GameObject, String> {
        self.insert_at(
            ctx,
            (map_id, instance_id),
            source,
            (owner_guid, 0),
            rotation,
            None,
        )
    }

    pub(crate) fn place_by_spell(
        self,
        ctx: &ReducerContext,
        partition: (u32, u64),
        position: Position,
        owner: u64,
        spell: u32,
    ) -> Result<GameObject, String> {
        let mask = (owner != 0).then(|| world_mask(ctx, owner));
        let parent = self.insert_at(ctx, partition, position, (owner, spell), [0.0; 4], mask)?;
        // GameObject::SummonLinkedTrapIfAny creates one independent sibling.
        // Only the primary object is reported in the spell execution log.
        if let Some(entry) = ctx
            .db
            .game_gameobject_script_start()
            .entry()
            .find(self.entry)
            .map(|settings| settings.linked_trap)
            .filter(|entry| *entry != 0)
        {
            let linked = Self { entry, ..self };
            if let Err(error) =
                linked.insert_at(ctx, partition, position, (owner, spell), [0.0; 4], mask)
            {
                spacetimedb::log::warn!("Object {} linked trap {entry}: {error}", self.entry);
            }
        }
        Ok(parent)
    }

    fn insert_at(
        self,
        ctx: &ReducerContext,
        (map_id, instance_id): (u32, u64),
        source: Position,
        (owner_guid, created_by_spell): (u64, u32),
        rotation: [f32; 4],
        inherited_mask: Option<u32>,
    ) -> Result<GameObject, String> {
        if self.entry > 0xff_ffff {
            return Err("gameobject entry exceeds the client GUID field".into());
        }
        let type_id = ctx
            .db
            .game_gameobject_template()
            .entry()
            .find(self.entry)
            .ok_or_else(|| format!("cannot summon gameobject without template {}", self.entry))?
            .type_id;
        let position = self.placement(source);
        // Beacon AI clears ownership and owns expiry, even if the placing player leaves.
        let beacon = lyracore_shared::battleground::alterac_beacon(self.entry).is_some();
        let owner_guid = if beacon { 0 } else { owner_guid };
        let owner_group = if owner_guid != 0 && self.seconds > 0 && type_id == go_type::SPELLCASTER
        {
            crate::group::group_of(ctx, owner_guid).map_or(0, |member| member.group_id)
        } else {
            0
        };
        let caster_level = if owner_guid != 0
            && (created_by_spell != 0
                || matches!(type_id, go_type::FISHING_NODE | go_type::SPELLCASTER))
        {
            ctx.db
                .game_world_entity()
                .guid()
                .find(owner_guid)
                .map_or(0, |owner| owner.level)
        } else {
            0
        };
        let objects = ctx.db.game_script_object();
        let mut row = objects.insert(ScriptObject {
            caster_level,
            owner_group,
            id: 0,
            created_by_spell,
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
            respawn_at_micros: if self.entry == super::darrowshire::BUNDLE {
                now_micros(ctx) + 900_000_000
            } else if beacon {
                0
            } else {
                // SetRespawnTime starts the parent and any linked trap at
                // time(nullptr), independent of the subsecond cast time.
                self.deadline(crate::time::now_secs(ctx) * 1_000_000)
            },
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
            spawn_flags: 0,
            despawned: false,
        };
        // Insertion publishes the create to nearby viewers, including GAMEOBJECT_CREATED_BY.
        if reserve_client_id(ctx, guid, self.entry, row.id).is_none() {
            objects.id().delete(row.id);
            return Err("script object client guid range exhausted".into());
        }
        if let Some(mask) = inherited_mask.filter(|mask| *mask != DEFAULT_WORLD) {
            ctx.db
                .game_world_object_mask()
                .insert(WorldObjectMask { guid, mask });
        }
        row.guid = guid;
        objects.id().update(row);
        object
            .try_insert(ctx)
            .inspect(|go| {
                if go.template_entry == 175584 && go.map_id == 229 && go.instance_id != 0 {
                    crate::encounter::dungeons::blackrock_spire::urok::created(ctx, go);
                }
            })
            .inspect_err(|_| {
                forget_mask(ctx, guid);
                ctx.db.game_script_object_client().go_guid().delete(guid);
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
    fn party_spellcasters_consult_the_saved_group_only_after_the_owner_leaves() {
        assert!(party_access(1, 1, Some(true), None, None, 0));
        assert!(party_access(2, 1, Some(true), Some(8), Some(8), 7));
        assert!(!party_access(2, 1, Some(true), Some(8), Some(7), 7));
        assert!(!party_access(2, 1, Some(false), None, Some(7), 7));
        assert!(party_access(2, 1, None, None, Some(7), 7));
        assert!(!party_access(2, 1, None, None, Some(8), 7));
        assert!(!party_access(2, 0, None, None, None, 0));
    }

    #[test]
    fn a_summons_world_mask_requires_a_shared_bit() {
        assert!(shares_world(DEFAULT_WORLD, 3));
        assert!(!shares_world(DEFAULT_WORLD, 2));
        assert!(shares_world(6, 2));
        assert!(!shares_world(0, 0));
    }

    #[test]
    fn removal_wins_over_deactivation_and_zero_keeps_the_last_delay() {
        assert_eq!(next_delay(None, 30), None);
        assert_eq!(next_delay(Some(41), 0), Some(41));
        assert_eq!(next_delay(Some(41), 12), Some(12));
        assert_eq!(next_delay(Some(0), 0), Some(0));
    }

    #[test]
    fn duel_flag_uses_its_entry_and_skips_live_temporary_counters() {
        let first = temporary_id(21680, TEMP_COUNT - 1, |_| true).unwrap();
        assert_eq!(first >> 32, 0xf110_0054);
        assert_eq!((first >> 24) & 0xff_ffff, 21680);
        let next = temporary_id(21680, TEMP_COUNT - 1, |id| id != first).unwrap();
        assert_eq!(next, packed(21680, FIRST_TEMP));
    }

    #[test]
    fn lockbox_summons_pack_the_entry_above_a_distinct_temporary_counter() {
        for entry in [141980, 141981] {
            let first = packed(entry, FIRST_TEMP);
            let last = packed(entry, FIRST_TEMP + TEMP_COUNT - 1);
            assert_eq!(first >> 24, (0xf110 << 24) | u64::from(entry));
            assert_eq!(last >> 24, first >> 24);
            assert_ne!(first, last);
            assert_eq!(last & 0xff_ffff, FIRST_TEMP + TEMP_COUNT - 1);
        }
    }

    #[test]
    fn animation_and_creation_share_the_entry_and_original_spawn_counter() {
        let guid = packed(180_123, 88);
        assert_eq!(guid, (0xf110 << 48) | (180_123 << 24) | 88);
        assert_eq!(guid & 0xff_ffff, 88);
        assert_eq!(animation_object(guid, 1), Some(guid));
    }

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
