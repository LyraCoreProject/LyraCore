//! Even successful verification aborts the transaction to preserve existing rows.
#![expect(clippy::disallowed_fields, reason = "debug fixtures stage stored rows")]

use crate::gameobject::game_gameobject;
use crate::go_collider::game_go_collider;
use crate::go_model::game_go_model;
use crate::{game_corpse_loot_eligible, game_world_entity};
use lyracore_shared::vmap::{encode, TriClass, VmapTri};
use spacetimedb::sats::bsatn;
use spacetimedb::{reducer, ReducerContext, Table, Timestamp};

use crate::world_rows::LoadMode;

const MAP: u32 = 36;
const ENTRY: u32 = 509_113;
const A: [f32; 3] = [-4.0, 0.5, 0.0];
const B: [f32; 3] = [4.0, 0.5, 0.0];

fn set_rays_enabled(ctx: &ReducerContext, enabled: bool) {
    let mut config = crate::config::server_config(ctx);
    config.vmap_enabled = enabled;
    crate::config::save_server_config(ctx, config);
}

fn spawn_object(ctx: &ReducerContext, entry: u32, type_id: u8, data1: u32) {
    crate::gameobject::spawn_standalone(
        ctx,
        crate::gameobject::GameObjectTemplate {
            entry,
            type_id,
            display_id: 0,
            name: format!("Debug GO {entry}"),
            data0: 0,
            data1,
            gather_skill_line: 0,
            respawn_secs: 0,
            gather_gray: 0,
            lock_id: 0,
            size: 0.0,
            money_min: 0,
            money_max: 0,
            flags: 0,
            bound_min_x: 0.0,
            bound_min_y: 0.0,
            bound_min_z: 0.0,
            bound_max_x: 0.0,
            bound_max_y: 0.0,
            bound_max_z: 0.0,
        },
        MAP,
        [0.0, 0.0, 0.0],
    );
}

fn require(condition: bool, reason: &str) -> Result<(), String> {
    condition.then_some(()).ok_or_else(|| reason.to_string())
}

fn rays(ctx: &ReducerContext, instance: u64, expected_x: Option<f32>) -> Result<(), String> {
    for hit in [
        crate::vmap::los_ray(ctx, MAP, instance, A, B),
        crate::vmap::collision_ray(ctx, MAP, instance, A, B),
    ] {
        require(
            match (hit, expected_x) {
                (None, None) => true,
                (Some(hit), Some(x)) => (hit[0] - x).abs() < 0.001,
                _ => false,
            },
            &format!("instance {instance}: expected {expected_x:?}, got {hit:?}"),
        )?;
    }
    let foot = |p: [f32; 3]| (p[0], p[1], p[2] - lyracore_shared::nav::WALK_STEP_UP);
    require(
        crate::nav::free_of_objects(ctx, MAP, instance, foot(A), foot(B)) == expected_x.is_none(),
        &format!("instance {instance}: a tested walk does not agree with {expected_x:?}"),
    )
}

fn door(ctx: &ReducerContext, instance: u64) -> Result<crate::gameobject::GameObject, String> {
    let row = ctx
        .db
        .game_go_collider()
        .by_partition()
        .filter((MAP, instance))
        .find(|r| r.entry == ENTRY)
        .ok_or_else(|| format!("missing collider in {instance}"))?;
    ctx.db
        .game_gameobject()
        .guid()
        .find(row.go_guid)
        .ok_or_else(|| "missing door".to_string())
}

fn blink(ctx: &ReducerContext, instance: u64, expected_x: f32) -> Result<(), String> {
    if ctx.db.game_world_entity().guid().find(1).is_none() {
        let character = crate::helpers::require_character(ctx, 1)?;
        crate::world::build_player_entity(ctx, &character).insert(ctx);
        crate::mount::restore_mount_on_rebuild(ctx, 1);
    }
    let mut caster = ctx
        .db
        .game_world_entity()
        .guid()
        .find(1)
        .ok_or("missing fixture Character")?;
    caster.map_id = MAP;
    caster.instance_id = instance;
    caster
        .place(A[0], A[1], A[2], crate::world::MoveClock::Unchanged)
        .unexplored();
    caster.orientation = 0.0;
    caster.update(ctx);
    crate::spell::blink_forward(ctx, 1, 8.0);
    let landed = ctx
        .db
        .game_world_entity()
        .guid()
        .find(1)
        .ok_or("Blink removed the Character")?;
    require(
        landed.instance_id == instance && (landed.x - expected_x).abs() < 0.001,
        "Blink crossed the closed door or lost instance identity",
    )?;
    crate::WorldEntity::delete(ctx, 1);
    Ok(())
}

fn package_claim(ctx: &ReducerContext, claim: &str) -> Result<(), String> {
    let packed = format!(
        r#"{{"version":1,"package":"fixture.collision","source_hash":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","claims":[{claim}]}}"#
    );
    crate::package_import::apply_package_deltas(ctx, "gameobjects".to_string(), packed)
}

fn package_lifecycle(ctx: &ReducerContext) -> Result<(), String> {
    let spawn_key = format!(
        r#""table":"game_gameobject","key":{{"map_id":{MAP},"spawn_id":{ENTRY}}},"operation":"update""#
    );
    package_claim(
        ctx,
        &format!(r#"{{{spawn_key},"fields":{{"x":{{"type":"f32","value":40.0}}}}}}"#),
    )?;
    rays(ctx, 0, None)?;
    for hit in [
        crate::vmap::los_ray(ctx, MAP, 0, [36.0, 0.5, 0.0], [44.0, 0.5, 0.0]),
        crate::vmap::collision_ray(ctx, MAP, 0, [36.0, 0.5, 0.0], [44.0, 0.5, 0.0]),
    ] {
        require(
            hit.is_some_and(|p| (p[0] - 41.0).abs() < 0.001),
            "Package move left the collider at its old position",
        )?;
    }
    package_claim(
        ctx,
        &format!(r#"{{{spawn_key},"fields":{{"x":{{"type":"f32","value":0.0}}}}}}"#),
    )?;
    for (type_id, expected) in [(5, None), (3, Some(1.0)), (0, Some(1.0))] {
        package_claim(
            ctx,
            &format!(
                r#"{{"table":"game_gameobject_template","key":{{"entry":{ENTRY}}},"operation":"update","fields":{{"type_id":{{"type":"u8","value":{type_id}}}}}}}"#
            ),
        )?;
        rays(ctx, 0, expected)?;
    }
    let inserted = format!(
        r#"{{"table":"game_gameobject","key":{{"map_id":{MAP},"spawn_id":16000113}},"operation":"insert","fields":{{"template_entry":{{"type":"u32","value":{ENTRY}}},"x":{{"type":"f32","value":-2.0}},"y":{{"type":"f32","value":0.0}},"z":{{"type":"f32","value":0.0}},"orientation":{{"type":"f32","value":0.0}},"state":{{"type":"u8","value":0}},"rotation_0":{{"type":"f32","value":0.0}},"rotation_1":{{"type":"f32","value":0.0}},"rotation_2":{{"type":"f32","value":0.0}},"rotation_3":{{"type":"f32","value":0.0}}}}}}"#
    );
    for _ in 0..2 {
        package_claim(ctx, &inserted)?;
        rays(ctx, 0, Some(-1.0))?;
        require(
            ctx.db
                .game_go_collider()
                .by_partition()
                .filter((MAP, 0u64))
                .count()
                == 2,
            "Package replay duplicated a collider",
        )?;
    }
    crate::package_import::apply_package_deltas(ctx, "gameobjects".to_string(), String::new())?;
    rays(ctx, 0, Some(1.0))?;
    require(
        ctx.db
            .game_go_collider()
            .by_partition()
            .filter((MAP, 0u64))
            .count()
            == 1,
        "Package clear retained a collider",
    )
}

fn load_model(ctx: &ReducerContext, mode: LoadMode, entry: u32, scale: f32) -> Result<(), String> {
    let tris = [VmapTri {
        verts: [[1.0, -2.0, -2.0], [1.0, 2.0, -2.0], [1.0, 0.0, 2.0]],
        class: TriClass::M2,
    }];
    let model = crate::go_model::GoModel {
        entry,
        scale,
        radius: 0.01,
        blob: encode(&tris),
    };
    crate::go_model::load_models(ctx, mode, &bsatn::to_vec(&vec![model]).unwrap())
}

fn load_placement(ctx: &ReducerContext, mode: LoadMode, guid: u64, x: f32) -> Result<(), String> {
    let placement = crate::gameobject::GameObject {
        guid,
        template_entry: ENTRY,
        map_id: MAP,
        x,
        y: 0.0,
        z: 0.0,
        orientation: 0.0,
        state: 0,
        created_at: Timestamp::UNIX_EPOCH,
        respawn_at_micros: 0,
        instance_id: 0,
        grid_x: 0,
        grid_y: 0,
        cell: 0,
        rotation_0: 0.0,
        rotation_1: 0.0,
        rotation_2: 0.0,
        rotation_3: 0.0,
        animation_progress: 100,
        respawn_min_secs: 0,
        respawn_max_secs: 0,
        spawn_flags: 0,
        despawned: false,
    };
    crate::gameobject::load_placements(ctx, mode, &bsatn::to_vec(&vec![placement]).unwrap())
}

fn walking_support(ctx: &ReducerContext) -> Result<(), String> {
    let mut transformed = door(ctx, 0)?;
    transformed.rotation_1 = 1.0;
    transformed.rotation_3 = 1.0;
    transformed.update(ctx);
    require(
        crate::vmap::floor_z(ctx, MAP, 0, 10.0, 20.0, 30.0)
            .is_some_and(|z| (z - 28.0).abs() < 0.001),
        "quaternion floor probe missed scaled door",
    )?;
    for (degrees, walkable) in [(90.0_f32, true), (45.0, true), (30.0, false)] {
        let angle = degrees.to_radians();
        let mut transformed = door(ctx, 0)?;
        transformed.rotation_1 = (angle * 0.5).sin();
        transformed.rotation_3 = (angle * 0.5).cos();
        transformed.update(ctx);
        let floor = 30.0 - 2.0 / angle.sin();
        require(
            crate::vmap::floor_z(ctx, MAP, 0, 10.0, 20.0, 30.0)
                .is_some_and(|z| (z - floor).abs() < 0.001),
            "slope filter changed closed-door collision",
        )?;
        let walking = crate::terrain::walking_z(ctx, MAP, 0, 10.0, 20.0, 30.0, 777.0);
        let expected = if walkable { floor } else { 777.0 };
        require(
            (walking - expected).abs() < 0.001,
            "walking floor used the closed door's local slope instead of its world slope",
        )?;
    }
    Ok(())
}

fn pool_lifecycle(ctx: &ReducerContext) -> Result<(), String> {
    use crate::gameobject::{
        game_gameobject_pool, game_gameobject_pool_member, GameObjectPool, GameObjectPoolMember,
    };
    let pools = ctx.db.game_gameobject_pool();
    let members = ctx.db.game_gameobject_pool_member();
    pools.insert(GameObjectPool {
        pool_id: ENTRY,
        max_active: 1,
        in_place: false,
    });
    let mut member = members.insert(GameObjectPoolMember {
        point_id: 0,
        pool_id: ENTRY,
        template_entry: ENTRY,
        map_id: MAP,
        x: -2.0,
        y: 0.0,
        z: 0.0,
        orientation: 0.0,
        weight: 1,
        rotation_0: 0.0,
        rotation_1: 0.0,
        rotation_2: 0.0,
        rotation_3: 0.0,
        animation_progress: 100,
        respawn_min_secs: 0,
        respawn_max_secs: 0,
        spawn_flags: 0,
    });
    let guid = crate::gameobject::pool_point_guid(member.point_id);
    for (type_id, expected) in [(25, None), (0, Some(-1.0))] {
        package_claim(
            ctx,
            &format!(
                r#"{{"table":"game_gameobject_template","key":{{"entry":{ENTRY}}},"operation":"update","fields":{{"type_id":{{"type":"u8","value":{type_id}}}}}}}"#
            ),
        )?;
        crate::gameobject::arm_all_pools(ctx)?;
        rays(ctx, 0, expected)?;
    }

    member.x = 40.0;
    member = members.point_id().update(member);
    crate::gameobject::arm_all_pools(ctx)?;
    rays(ctx, 0, Some(1.0))?;
    for hit in [
        crate::vmap::los_ray(ctx, MAP, 0, [36.0, 0.5, 0.0], [44.0, 0.5, 0.0]),
        crate::vmap::collision_ray(ctx, MAP, 0, [36.0, 0.5, 0.0], [44.0, 0.5, 0.0]),
    ] {
        require(
            hit.is_some_and(|p| (p[0] - 41.0).abs() < 0.001),
            "pool rearm left the collider at its old position",
        )?;
    }
    member.x = -2.0;
    let point_id = member.point_id;
    member = members.point_id().update(member);
    crate::gameobject::reroll_pool(ctx, ENTRY, guid);
    rays(ctx, 0, Some(-1.0))?;

    member.weight = 0;
    member = members.point_id().update(member);
    crate::gameobject::reroll_pool(ctx, ENTRY, guid);
    require(
        ctx.db.game_go_collider().go_guid().find(guid).is_none(),
        "empty pool reroll retained a collider",
    )?;
    rays(ctx, 0, Some(1.0))?;
    member.weight = 1;
    members.point_id().update(member);
    crate::gameobject::arm_all_pools(ctx)?;
    rays(ctx, 0, Some(-1.0))?;
    pools.pool_id().update(GameObjectPool {
        pool_id: ENTRY,
        max_active: 0,
        in_place: false,
    });
    crate::gameobject::arm_all_pools(ctx)?;
    require(
        ctx.db.game_go_collider().go_guid().find(guid).is_none(),
        "cleared pool retained a collider",
    )?;
    rays(ctx, 0, Some(1.0))?;
    members.point_id().delete(point_id);
    pools.pool_id().delete(ENTRY);
    Ok(())
}

#[reducer]
#[expect(
    clippy::too_many_lines,
    reason = "One collision fixture uses the same world state across ordered assertions"
)]
pub fn debug_assert_go_collision(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let _colliders = crate::go_collider::placing();
    require(
        !crate::vmap::vmap_enabled(ctx, MAP),
        "fixture requires no active static generation on map 36",
    )?;
    set_rays_enabled(ctx, true);
    load_model(ctx, LoadMode::Clear, ENTRY, 1.0)?;
    spawn_object(ctx, ENTRY, 0, 0);
    rays(ctx, 0, Some(1.0))?;
    crate::go_collider::rebuild_go_colliders(ctx)?;
    crate::go_collider::rebuild_go_colliders(ctx)?;
    require(
        ctx.db
            .game_go_collider()
            .by_partition()
            .filter((MAP, 0u64))
            .count()
            == 1,
        "rebuild duplicated the collider",
    )?;
    require(
        !crate::nav::has_los(ctx, MAP, 0, (-4.0, 0.0, 0.0), (4.0, 0.0, 0.0)),
        "nav sight bypassed dynamic geometry",
    )?;
    let step = crate::nav::nav_step(ctx, MAP, 0, (-4.0, 0.0), (4.0, 0.0), 8.0, 0.0, 0.0);
    require(
        step.0.abs() < 0.001,
        "movement did not stop one yard before the door",
    )?;
    set_rays_enabled(ctx, false);
    rays(ctx, 0, None)?;
    set_rays_enabled(ctx, true);

    let nearer_guid = crate::gameobject::gameobject_guid(u64::from(ENTRY + 99));
    load_placement(ctx, LoadMode::Insert, nearer_guid, -2.0)?;
    rays(ctx, 0, Some(-1.0))?;
    for hit in [
        crate::vmap::los_ray(ctx, MAP, 0, B, A),
        crate::vmap::collision_ray(ctx, MAP, 0, B, A),
    ] {
        require(
            hit.is_some_and(|p| (p[0] - 1.0).abs() < 0.001),
            "dynamic rows did not select their nearest hit",
        )?;
    }
    crate::gameobject::despawn_from_relay(ctx, nearer_guid)?;

    package_lifecycle(ctx)?;
    pool_lifecycle(ctx)?;
    let first = crate::instance::create_instance(ctx, 0, MAP, 0)?;
    let sibling = crate::instance::create_instance(ctx, 0, MAP, 0)?;
    rays(ctx, first, Some(1.0))?;
    rays(ctx, sibling, Some(1.0))?;
    require(
        crate::vmap::los_ray(ctx, 1, first, A, B).is_none(),
        "map isolation failed",
    )?;
    blink(ctx, first, 0.0)?;
    crate::encounter::open_door(ctx, ENTRY, first)?;
    blink(ctx, first, 4.0)?;
    rays(ctx, first, None)?;
    rays(ctx, sibling, Some(1.0))?;
    rays(ctx, 0, Some(1.0))?;
    let mut closed = door(ctx, first)?;
    closed.state = 0;
    closed.update(ctx);
    rays(ctx, first, Some(1.0))?;

    {
        use crate::vmap::{
            game_vmap_generation, game_vmap_generation_chunk, VmapGeneration, VmapGenerationChunk,
        };
        let generation_id = 509_113;
        ctx.db.game_vmap_generation().insert(VmapGeneration {
            id: generation_id,
            map_id: MAP,
            state: 2,
            expected_chunks: 1,
            accepted_chunks: 1,
            expected_bytes: 0,
            manifest_digest: vec![],
            source_identity: "synthetic".to_string(),
            selection_identity: "synthetic".to_string(),
        });
        let cx = lyracore_shared::terrain::cell_index(-1.0).ok_or("missing cell")?;
        let cy = lyracore_shared::terrain::cell_index(A[1]).ok_or("missing cell")?;
        let chunk = ctx
            .db
            .game_vmap_generation_chunk()
            .insert(VmapGenerationChunk {
                id: 0,
                generation_id,
                shard_ordinal: 0,
                key: lyracore_shared::terrain::cell_key(MAP, cx, cy),
                map_id: MAP,
                cell_x: cx,
                cell_y: cy,
                blob: encode(&[VmapTri {
                    verts: [[-1.0, -2.0, -2.0], [-1.0, 2.0, -2.0], [-1.0, 0.0, 2.0]],
                    class: TriClass::Wmo {
                        group_id: 0,
                        mogp_flags: 0,
                    },
                }]),
            });
        rays(ctx, first, Some(-1.0))?;
        for hit in [
            crate::vmap::los_ray(ctx, MAP, first, B, A),
            crate::vmap::collision_ray(ctx, MAP, first, B, A),
        ] {
            require(
                hit.is_some_and(|p| (p[0] - 1.0).abs() < 0.001),
                "reverse ray failed to choose dynamic hit before static wall",
            )?;
        }
        ctx.db.game_vmap_generation_chunk().id().delete(chunk.id);
        ctx.db.game_vmap_generation().id().delete(generation_id);
    }

    ctx.db.game_go_model().entry().delete(ENTRY);
    load_model(ctx, LoadMode::Insert, ENTRY, 2.0)?;
    rays(ctx, first, Some(2.0))?;
    rays(ctx, sibling, Some(2.0))?;
    let removed = door(ctx, first)?.guid;
    crate::gameobject::despawn_from_relay(ctx, removed)?;
    rays(ctx, first, None)?;
    require(
        ctx.db.game_go_collider().go_guid().find(removed).is_none(),
        "despawn retained collider",
    )?;
    let sibling_guid = door(ctx, sibling)?.guid;
    crate::instance::teardown_instance(ctx, sibling);
    rays(ctx, sibling, None)?;
    require(
        ctx.db
            .game_go_collider()
            .go_guid()
            .find(sibling_guid)
            .is_none(),
        "instance reap retained collider",
    )?;
    crate::instance::teardown_instance(ctx, first);

    let mut transformed = door(ctx, 0)?;
    transformed.x = 10.0;
    transformed.y = 20.0;
    transformed.z = 30.0;
    transformed.orientation = std::f32::consts::FRAC_PI_2;
    transformed.update(ctx);
    for hit in [
        crate::vmap::los_ray(ctx, MAP, 0, [10.0, 16.0, 30.0], [10.0, 24.0, 30.0]),
        crate::vmap::collision_ray(ctx, MAP, 0, [10.0, 16.0, 30.0], [10.0, 24.0, 30.0]),
    ] {
        require(
            hit.is_some_and(|p| (p[1] - 22.0).abs() < 0.001),
            "translated yaw and scale did not place the door at y=22",
        )?;
    }
    walking_support(ctx)?;

    let source = door(ctx, 0)?.guid;
    crate::GameObject::delete(ctx, source);
    for hit in [
        crate::vmap::los_ray(ctx, MAP, 0, [10.0, 20.0, 32.0], [10.0, 20.0, 24.0]),
        crate::vmap::collision_ray(ctx, MAP, 0, [10.0, 20.0, 32.0], [10.0, 20.0, 24.0]),
    ] {
        require(hit.is_none(), "an orphan collider still blocked the ray")?;
    }
    crate::go_collider::rebuild_go_colliders(ctx)?;
    require(
        ctx.db.game_go_collider().go_guid().find(source).is_none(),
        "rebuild retained orphan",
    )?;

    use lyracore_shared::constants::{go_activation, go_type};
    for (entry, type_id, settings, expected) in [
        (ENTRY + 1, go_type::BUTTON, 0, true),
        (ENTRY + 2, go_type::CHEST, 0, true),
        (ENTRY + 3, 5, 0, false),
        (ENTRY + 4, go_type::GOOBER, 0, true),
        (ENTRY + 5, go_type::GOOBER, go_activation::CUSTOM_ANIM, true),
    ] {
        spawn_object(ctx, entry, type_id, settings);
        load_model(ctx, LoadMode::Insert, entry, 1.0)?;
        let guid = crate::gameobject::gameobject_guid(u64::from(entry));
        require(
            ctx.db.game_go_collider().go_guid().find(guid).is_some() == expected,
            "template type gate failed",
        )?;
        if type_id == go_type::GOOBER {
            let mut object = ctx
                .db
                .game_gameobject()
                .guid()
                .find(guid)
                .ok_or("missing goober")?;
            rays(ctx, 0, Some(1.0))?;
            object.state = 1;
            object.respawn_at_micros = crate::time::now_micros(ctx) + 5_000_000;
            object.update(ctx);
            rays(
                ctx,
                0,
                (settings == go_activation::CUSTOM_ANIM).then_some(1.0),
            )?;
        }
        if type_id == go_type::CHEST {
            // A scripted lid can be open without loot or closed with a live roll.
            for (state, deadline, active) in [
                (0, 0, false),
                (1, 0, false),
                (1, 0, true),
                (0, 0, true),
                (0, crate::time::now_micros(ctx) + 300_000_000, true),
                (0, 0, false),
            ] {
                let openers = ctx.db.game_corpse_loot_eligible();
                openers.by_corpse().delete(guid);
                if active {
                    openers.insert(crate::CorpseLootEligible {
                        id: 0,
                        corpse_guid: guid,
                        eligible_guid: 1,
                    });
                }
                let mut chest = ctx
                    .db
                    .game_gameobject()
                    .guid()
                    .find(guid)
                    .ok_or("missing chest")?;
                chest.state = state;
                chest.respawn_at_micros = deadline;
                chest.update(ctx);
                rays(ctx, 0, (!active).then_some(1.0))?;
            }
        }
        crate::gameobject::despawn_from_relay(ctx, guid)?;
        ctx.db.game_go_model().entry().delete(entry);
    }
    let imported_guid = crate::gameobject::gameobject_guid(u64::from(ENTRY));
    load_placement(ctx, LoadMode::Clear, imported_guid, 0.0)?;
    rays(ctx, 0, Some(2.0))?;
    crate::gameobject::despawn_from_relay(ctx, imported_guid)?;
    ctx.db.game_go_model().entry().delete(ENTRY);
    Err("GO_COLLISION_FIXTURE_PASSED_ROLLED_BACK".to_string())
}
