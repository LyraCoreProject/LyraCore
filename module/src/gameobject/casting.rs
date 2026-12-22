//! GameObject::Use and GO_READY casts share the object's clock, independently of its AI.
use super::*;
use crate::spell::LoadedSpell;

#[table(accessor = game_gameobject_cast, name = "volatile_game_gameobject_cast",
    index(accessor = by_due, btree(columns = [due_micros])),
    index(accessor = by_object, btree(columns = [go_guid])))]
pub struct GameObjectCast {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub go_guid: u64,
    pub target: u64,
    pub owner: u64,
    pub spell_id: u32,
    pub due_micros: u64,
    pub triggered: bool,
    pub spent: bool,
}

crate::outside_table_catalog!(game_gameobject_cast);

pub(super) fn cancel(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_gameobject_cast().by_object().delete(guid);
}

pub(super) fn exhausted(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_gameobject_cast()
        .by_object()
        .filter(guid)
        .any(|cast| cast.spent)
}

// Spell::IsTriggeredSpellWithRedundentData treats the cast time on a triggered
// spell with a mana cost as client data. A trap without such a cost can wind up.
fn timing(triggered: bool, cast_ms: u32, cost: u32, percentage: u32) -> (bool, u32) {
    let instant = triggered && (cost != 0 || percentage != 0);
    (!triggered, if instant { 0 } else { cast_ms })
}

fn unit(ctx: &ReducerContext, object: &GameObject, guid: u64) -> Option<crate::WorldEntity> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| u.map_id == object.map_id && u.instance_id == object.instance_id)
}

pub(super) fn trap(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    object: &GameObject,
    spell_id: u32,
) -> bool {
    let owner = script::creator(ctx, object.guid);
    let owner = (owner != 0).then(|| unit(ctx, object, owner)).flatten();
    begin(ctx, object, user, spell_id, owner.as_ref(), true, false)
}

pub(super) fn direct(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    guid: u64,
    spell_id: u32,
    spent: bool,
) {
    if let Some(object) = ctx
        .db
        .game_gameobject()
        .guid()
        .find(guid)
        .filter(|go| !go.despawned)
    {
        begin(ctx, &object, user, spell_id, None, false, spent);
    }
}

fn deactivate(ctx: &ReducerContext, guid: u64) {
    if let Some(go) = ctx
        .db
        .game_gameobject()
        .guid()
        .find(guid)
        .filter(|go| !go.despawned)
    {
        deactivate_from_script(ctx, go, 0);
    }
}

fn begin(
    ctx: &ReducerContext,
    object: &GameObject,
    user: &crate::WorldEntity,
    id: u32,
    owner: Option<&crate::WorldEntity>,
    triggered: bool,
    spent: bool,
) -> bool {
    let Ok(rank) = LoadedSpell::load(ctx, id) else {
        if spent {
            deactivate(ctx, object.guid);
        }
        return false;
    };
    let hdr = &rank.header;
    let (start, ms) = timing(
        triggered,
        hdr.cast_time_at_rank(0),
        hdr.cost,
        hdr.cost_percentage,
    );
    if start {
        crate::native::object::spell_start(ctx, object.guid, id, ms, user.guid);
    }
    let pending = || GameObjectCast {
        id: 0,
        go_guid: object.guid,
        target: user.guid,
        owner: owner.map_or(0, |u| u.guid),
        spell_id: id,
        due_micros: now_micros(ctx) + u64::from(ms) * 1000,
        triggered,
        spent,
    };
    if ms != 0 {
        ctx.db.game_gameobject_cast().insert(pending());
        return false;
    }
    // Spell::prepare only executes instant triggered spells inline.
    // Finish ordinary instants after the opener's log but before map fields.
    if !triggered
        && crate::pass::with_open(|pass| {
            if let Some(casts) = &mut pass.object_casts {
                casts.push(pending());
            } else {
                // Already processing this pass's object events.
                ctx.db.game_gameobject_cast().insert(pending());
            }
        })
        .is_some()
    {
        return false;
    }
    let removed = finish(ctx, object, user, &rank, owner, triggered);
    if spent && !removed {
        deactivate(ctx, object.guid);
    }
    removed
}

fn finish(
    ctx: &ReducerContext,
    object: &GameObject,
    user: &crate::WorldEntity,
    rank: &LoadedSpell,
    owner: Option<&crate::WorldEntity>,
    triggered: bool,
) -> bool {
    let id = rank.header.spell_id;
    if let Some(caster) = owner {
        let mut request =
            crate::spell::CastRequest::new(caster.guid, id, caster.level as u8, user.guid);
        // A single enemy uses the explicit target. Areas originate at the trap,
        // including when its owner has moved since placing it.
        if rank
            .effects
            .iter()
            .any(|effect| effect.target != lyracore_shared::spell::taxonomy::T_TARGET_ENEMY)
        {
            request.dest = Some((object.x, object.y, object.z));
        }
        if id == 14813 {
            request.original_caster = Some(object.guid);
        }
        if let Err(reason) = crate::spell::cast_from_trap(ctx, &request) {
            spacetimedb::log::info!("gameobject {} spell {id}: {reason}", object.guid);
            return false;
        }
    } else {
        crate::spell::cast::object::cast_on_unit(ctx, object, rank, user, triggered);
    }
    after_cast(ctx, user, object.guid, id)
}

pub(super) fn advance(ctx: &ReducerContext, now: u64) -> usize {
    let casts = ctx.db.game_gameobject_cast();
    let due: Vec<_> = casts.by_due().filter(..=now).collect();
    let count = due.len();
    for cast in due {
        if !casts.id().delete(cast.id) {
            continue;
        }
        complete(ctx, cast);
    }
    count
}

pub(crate) fn complete(ctx: &ReducerContext, cast: GameObjectCast) {
    let Some(object) = ctx
        .db
        .game_gameobject()
        .guid()
        .find(cast.go_guid)
        .filter(|go| !go.despawned)
    else {
        return;
    };
    let owner = (cast.owner != 0)
        .then(|| unit(ctx, &object, cast.owner))
        .flatten();
    if cast.owner != 0 && owner.is_none() {
        return;
    }
    if let (Some(target), Ok(rank)) = (
        unit(ctx, &object, cast.target).filter(|target| !target.dead),
        LoadedSpell::load(ctx, cast.spell_id),
    ) {
        finish(ctx, &object, &target, &rank, owner.as_ref(), cast.triggered);
    }
    if cast.spent {
        deactivate(ctx, cast.go_guid);
    }
}

#[test]
fn object_uses_start_normally_and_only_costed_traps_skip_their_windup() {
    assert_eq!(timing(false, 0, 0, 0), (true, 0));
    assert_eq!(timing(false, 1500, 25, 0), (true, 1500));
    assert_eq!(timing(true, 1500, 0, 0), (false, 1500));
    assert_eq!(timing(true, 1500, 25, 0), (false, 0));
    assert_eq!(timing(true, 1500, 0, 5), (false, 0));
}
