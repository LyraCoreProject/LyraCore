use lyracore_protocol::{
    codec,
    messages::vanilla::{opcodes::ServerOpcodeMessage, Vector3d},
    world::Packet,
};
use spacetimedb::{ReducerContext, Table};

use super::game_native_player;
use crate::{
    aoi::{game_aoi_grant, WORLD_ENTITY},
    game_encounter_equip, game_item_template, game_world_entity, CreatureSpline,
};

// MoveSplineInit::Launch initializes the spline without relocating the unit.
// Unit::UpdateSplineMovement applies the tangent after time advances. Keep
// CREATE on the stored heading while its spline still reports zero elapsed.
pub(super) fn create_pose(
    unit: &crate::WorldEntity,
    leg: Option<&CreatureSpline>,
    now: u64,
) -> crate::world::Position {
    let mut at = crate::world::position_on_leg(unit, leg, now);
    if !unit.is_player()
        && crate::world::moving_leg(unit, leg)
            .is_some_and(|row| now.saturating_sub(row.start_micros) < 1000)
    {
        at.orientation = crate::world::Position::stored(unit).orientation;
    }
    at
}

// SplineBase uses the Catmull-Rom control array even for a linear path.
// Preserve the original time base and all vertices, including passed corners.
pub(super) fn create_spline(row: &CreatureSpline, now: u64) -> Option<codec::CreateSpline> {
    let elapsed = now.saturating_sub(row.start_micros) / 1000;
    if elapsed >= u64::from(row.dur_ms) {
        return None;
    }
    let start = Vector3d {
        x: row.sx,
        y: row.sy,
        z: row.sz,
    };
    let mut nodes = vec![start, start];
    if let Some(path) = &row.path {
        nodes.extend(path.points.iter().map(|p| Vector3d {
            x: p.x,
            y: p.y,
            z: p.z,
        }));
    } else {
        nodes.push(Vector3d {
            x: row.dx,
            y: row.dy,
            z: row.dz,
        });
    }
    let next = nodes.get(2)?;
    let [x, y, z] = lyracore_shared::movement_path::extrapolated_start(
        [start.x, start.y, start.z],
        [next.x, next.y, next.z],
    );
    nodes[0] = Vector3d { x, y, z };
    nodes.push(*nodes.last()?);
    Some(codec::CreateSpline {
        leg: Some(codec::CreaturePathMode {
            run: row.run,
            flying: row.flying,
            facing: row.facing.then_some(row.facing_angle),
        }),
        nodes,
        time_passed_ms: elapsed as u32,
        duration_ms: row.dur_ms,
        id: row.spline_id,
    })
}

fn packet(row: &CreatureSpline) -> Option<Packet> {
    let start = Vector3d {
        x: row.sx,
        y: row.sy,
        z: row.sz,
    };
    if ![start.x, start.y, start.z].into_iter().all(f32::is_finite) {
        return None;
    }
    if row.facing && !row.facing_angle.is_finite() {
        return None;
    }
    if row.facing && row.dur_ms == 0 {
        return lyracore_protocol::world::encode(&ServerOpcodeMessage::SMSG_MONSTER_MOVE(
            Box::new(codec::build_monster_move_facing(
                row.guid,
                start,
                row.facing_angle,
                row.spline_id,
                row.run,
            )),
        ))
        .ok();
    }
    let duration_ms = row.dur_ms;
    let mut points = row.path.as_ref().map(|path| {
        path.points
            .iter()
            .map(|point| (point.x, point.y, point.z))
            .collect::<Vec<_>>()
    });
    let stop = || {
        let (opcode, body) = codec::build_monster_move_stop_raw(row.guid, start, row.spline_id);
        Some(Packet { opcode, body })
    };
    if duration_ms == 0 {
        return stop();
    }
    if row.flying && points.is_none() {
        points = Some(vec![(row.dx, row.dy, row.dz)]);
    }
    let destination = if let Some(points) = points {
        if let Some((opcode, body)) = codec::build_creature_path_raw(
            row.guid,
            start,
            &points,
            duration_ms,
            row.spline_id,
            codec::CreaturePathMode {
                run: row.run,
                flying: row.flying,
                facing: row.facing.then_some(row.facing_angle),
            },
        ) {
            return Some(Packet { opcode, body });
        }
        return stop();
    } else {
        Vector3d {
            x: row.dx,
            y: row.dy,
            z: row.dz,
        }
    };
    if ![
        start.x,
        start.y,
        start.z,
        destination.x,
        destination.y,
        destination.z,
    ]
    .into_iter()
    .all(f32::is_finite)
    {
        return None;
    }
    let mut movement = codec::build_monster_move(
        row.guid,
        start,
        destination,
        duration_ms,
        row.spline_id,
        row.run,
    );
    if row.facing {
        movement.move_type =
            lyracore_protocol::messages::vanilla::SMSG_MONSTER_MOVE_MonsterMoveType::FacingAngle {
                angle: row.facing_angle,
            };
    }
    lyracore_protocol::world::encode(&ServerOpcodeMessage::SMSG_MONSTER_MOVE(Box::new(movement)))
        .ok()
}

fn deck_packet(
    row: &CreatureSpline,
    carrier: u64,
    deck: crate::transport::timetable::Pose,
) -> Option<Packet> {
    let mut relative = row.clone();
    relative.relative_to(deck);
    let mut movement = packet(&relative)?;
    let after_mover = 1 + movement.body.first()?.count_ones() as usize;
    let mut guid = Vec::with_capacity(9);
    codec::write_packed_guid_u64(&mut guid, carrier);
    movement.body.splice(after_mover..after_mover, guid);
    movement.opcode = 0x02AE; // SMSG_MONSTER_MOVE_TRANSPORT
    Some(movement)
}

fn movement_packet(ctx: &ReducerContext, row: &CreatureSpline) -> Option<Packet> {
    if let Some((carrier, deck)) = crate::transport::creature_deck(ctx, row.guid, row.map_id) {
        deck_packet(row, carrier, deck)
    } else {
        packet(row)
    }
}

fn current(ctx: &ReducerContext, row: &CreatureSpline) -> bool {
    ctx.db
        .game_world_entity()
        .guid()
        .find(row.guid)
        .is_some_and(|entity| entity.map_id == row.map_id && entity.instance_id == row.instance_id)
}

pub(crate) fn spline_changed(ctx: &ReducerContext, row: &CreatureSpline) {
    if ctx.db.game_native_player().count() == 0
        || !current(ctx, row)
        || ctx
            .db
            .game_aoi_grant()
            .by_subject()
            .filter((WORLD_ENTITY, row.guid))
            .next()
            .is_none()
    {
        return;
    }
    if let Some(packet) = movement_packet(ctx, row) {
        let controller = if lyracore_shared::guid::is_unit(row.guid) {
            crate::spell::charm::possessor_of(ctx, row.guid)
        } else {
            Some(row.guid)
        };
        if let Some(controller) = controller {
            super::spline::launched(
                ctx,
                controller,
                row.guid,
                row.spline_id,
                [row.dx, row.dy, row.dz],
            );
        }
        super::visibility::broadcast(ctx, row.guid, packet.opcode, packet.body, false);
    } else {
        spacetimedb::log::warn!(
            "creature {} has malformed spline {}",
            row.guid,
            row.spline_id
        );
    }
}

fn equipment_is_current(ctx: &ReducerContext, row: &crate::EncounterEquip) -> bool {
    ctx.db
        .game_world_entity()
        .guid()
        .find(row.creature_guid)
        .is_some_and(|entity| !entity.is_player() && entity.instance_id == row.instance_id)
}

fn virtual_material(material: Option<i32>) -> u8 {
    material.unwrap_or_default() as u8
}

fn shown_items(ctx: &ReducerContext, row: &crate::EncounterEquip) -> [codec::VirtualItemView; 3] {
    use crate::items::tables::game_item_query;
    let item = |display_id: u32, entry: u32| {
        let template = if entry == 0 {
            None
        } else {
            ctx.db.game_item_template().entry().find_shared(entry)
        };
        template.map_or(
            codec::VirtualItemView {
                display_id,
                ..Default::default()
            },
            |template| codec::VirtualItemView {
                display_id,
                class: template.class,
                subclass: template.subclass,
                material: virtual_material(
                    ctx.db
                        .game_item_query()
                        .entry()
                        .find_shared(entry)
                        .map(|query| query.material),
                ),
                inventory_type: template.inventory_type,
                sheath: template.sheath,
            },
        )
    };
    [
        item(row.main_hand, row.main_hand_item),
        item(row.off_hand, row.off_hand_item),
        item(row.ranged, row.ranged_item),
    ]
}

/// The virtual items a creature's CREATE carries.
pub(super) fn virtual_items(ctx: &ReducerContext, guid: u64) -> [codec::VirtualItemView; 3] {
    ctx.db
        .game_encounter_equip()
        .creature_guid()
        .find(guid)
        .filter(|row| equipment_is_current(ctx, row))
        .map_or_else(Default::default, |row| shown_items(ctx, &row))
}

pub(crate) fn equipment_changed(ctx: &ReducerContext, row: &crate::EncounterEquip, cleared: bool) {
    if equipment_is_current(ctx, row) {
        let items = if cleared {
            Default::default()
        } else {
            shown_items(ctx, row)
        };
        let (opcode, body) = codec::build_virtual_item_values(row.creature_guid, &items);
        super::visibility::broadcast(ctx, row.creature_guid, opcode, body, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::creatures::tick::{CreaturePath, CreaturePathPoint};

    #[test]
    fn virtual_items_pack_the_low_byte_of_the_signed_material() {
        assert_eq!(virtual_material(Some(-1)), 255);
        assert_eq!(virtual_material(Some(7)), 7);
        assert_eq!(virtual_material(None), 0);
    }

    fn leg() -> CreatureSpline {
        CreatureSpline {
            guid: 1,
            start_micros: 1_000_000,
            dur_ms: 2000,
            sx: 0.0,
            sy: 0.0,
            sz: 0.0,
            dx: 10.0,
            dy: 0.0,
            dz: 0.0,
            map_id: 0,
            instance_id: 0,
            grid_x: 0,
            grid_y: 0,
            spline_id: 7,
            run: true,
            cell: 0,
            facing: false,
            facing_angle: 0.0,
            path: None,
            back_off_from: 0,
            inform_point: None,
            flying: false,
            ignore_ground: false,
            scripted_point: false,
            charge_victim: 0,
            walk_speed: lyracore_shared::constants::speeds::WALK,
        }
    }

    fn curved_leg() -> CreatureSpline {
        CreatureSpline {
            dur_ms: 7000,
            dx: 3.0,
            dy: 4.0,
            path: Some(CreaturePath {
                points: vec![
                    CreaturePathPoint {
                        x: 3.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    CreaturePathPoint {
                        x: 3.0,
                        y: 4.0,
                        z: 0.0,
                    },
                ],
                navigation: crate::nav::NavigationInputs {
                    imported_revision: None,
                    navigation_enabled: false,
                    collision_enabled: false,
                    coverage_enabled: false,
                    static_generation: None,
                    coverage_generation: None,
                },
            }),
            ..leg()
        }
    }

    #[test]
    fn create_preserves_off_grid_and_close_vertices_on_a_partly_travelled_leg() {
        let mut row = curved_leg();
        let points = &mut row.path.as_mut().unwrap().points;
        points[0].x = 1.137;
        points.insert(
            1,
            CreaturePathPoint {
                x: 2.991,
                y: 3.987,
                z: 0.062,
            },
        );
        let spline = create_spline(&row, 2_225_000).unwrap();
        assert_eq!((spline.time_passed_ms, spline.duration_ms), (1225, 7000));
        assert_eq!(spline.nodes.len(), 6);
        assert_eq!(spline.nodes[2].x, 1.137);
        assert_eq!(
            (spline.nodes[3].x, spline.nodes[3].y, spline.nodes[3].z),
            (2.991, 3.987, 0.062)
        );
    }

    fn word(body: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes(body[offset..offset + 4].try_into().unwrap())
    }

    fn point(body: &[u8], offset: usize) -> [f32; 3] {
        [offset, offset + 4, offset + 8].map(|at| f32::from_bits(word(body, at)))
    }

    #[test]
    fn a_chase_aboard_packs_the_ship_and_replays_in_deck_coordinates() {
        let deck = crate::transport::timetable::Pose {
            map_id: 0,
            position: [0.0, -2.0, 5.0],
            orientation: std::f32::consts::FRAC_PI_2,
        };
        let carrier = crate::transport::guid(42);
        let sent = deck_packet(&leg(), carrier, deck).unwrap();
        assert_eq!(sent.opcode, 0x02AE);
        assert_eq!(&sent.body[..6], &[1, 1, 0xC1, 42, 0xC0, 0x1F]);
        let close =
            |a: [f32; 3], b: [f32; 3]| a.into_iter().zip(b).all(|(a, b)| (a - b).abs() < 0.00001);
        assert!(close(point(&sent.body, 6), [2.0, 0.0, -5.0]));
        assert_eq!(word(&sent.body, 18), 7);
        assert!(close(point(&sent.body, 35), [2.0, -10.0, -5.0]));
        let mut relative = leg();
        relative.relative_to(deck);
        let spline = create_spline(&relative, 1_500_000).unwrap();
        let end = spline.nodes[2];
        assert!(close([end.x, end.y, end.z], [2.0, -10.0, -5.0]));
    }

    #[test]
    fn a_walker_is_created_with_the_original_leg_and_elapsed_time() {
        let row = CreatureSpline {
            run: false,
            dur_ms: 1776,
            ..leg()
        };
        let spline = create_spline(&row, 2_225_000).unwrap();
        assert_eq!(
            (spline.id, spline.time_passed_ms, spline.duration_ms),
            (7, 1225, 1776)
        );
        assert!(!spline.leg.unwrap().run);
        assert_eq!(
            spline.nodes.iter().map(|p| p.x).collect::<Vec<_>>(),
            [-10., 0., 10., 10.]
        );
    }

    #[test]
    fn live_curved_leg_encodes_the_corner_before_the_destination() {
        let packet = packet(&curved_leg()).unwrap();
        assert_eq!(word(&packet.body, 23), 7000);
        assert_eq!(word(&packet.body, 27), 2);
        assert_eq!(point(&packet.body, 31), [3.0, 4.0, 0.0]);
        assert_eq!(word(&packet.body, 43), 16 << 11);
        assert_eq!(packet.body.len(), 47);
    }

    #[test]
    fn a_wander_packs_only_the_move_and_keeps_the_full_corner_for_late_viewers() {
        let mut row = curved_leg();
        row.run = false;
        row.dur_ms = 2924;
        row.path.as_mut().unwrap().points[0] = CreaturePathPoint {
            x: 2.969,
            y: -0.035,
            z: 1.034,
        };
        let body = packet(&row).unwrap().body;
        assert_eq!(word(&body, 19), 0);
        assert_eq!((word(&body, 23), word(&body, 27)), (2924, 2));
        assert_eq!(point(&body, 31), [3., 4., 0.]);
        assert_eq!(word(&body, 43), (16 << 11) | (1020 << 22));
        let spline = create_spline(&row, 2_500_000).unwrap();
        assert_eq!((spline.time_passed_ms, spline.duration_ms), (1500, 2924));
        let corner = spline.nodes[2];
        assert_eq!([corner.x, corner.y, corner.z], [2.969, -0.035, 1.034]);
    }

    #[test]
    fn flying_script_path_sends_absolute_vertices_and_final_heading() {
        let row = CreatureSpline {
            flying: true,
            facing: true,
            facing_angle: 1.25,
            ..curved_leg()
        };
        let body = packet(&row).unwrap().body;
        assert_eq!(body[18], 4);
        assert_eq!(word(&body, 19), 1.25f32.to_bits());
        assert_eq!(word(&body, 23), 0x300);
        assert_eq!(point(&body, 35), [3.0, 0.0, 0.0]);
        assert_eq!(point(&body, 47), [3.0, 4.0, 0.0]);
    }

    #[test]
    fn late_viewer_receives_the_full_route_beyond_the_live_packet_limit() {
        let mut row = curved_leg();
        row.path.as_mut().unwrap().points = (1..=82)
            .map(|i| CreaturePathPoint {
                x: i as f32,
                y: 0.0,
                z: 0.0,
            })
            .collect();
        row.dx = 82.0;
        row.dy = 0.0;
        let create = create_spline(&row, row.start_micros + 1_000_000).unwrap();
        assert_eq!(create.nodes.len(), 85);
        assert_eq!(create.nodes.last().unwrap().x, 82.0);
        assert_eq!(create.time_passed_ms, 1000);
        assert_eq!(create.duration_ms, row.dur_ms);
    }

    #[test]
    fn late_viewer_keeps_passed_corners_in_the_create() {
        let spline = create_spline(&curved_leg(), 4_500_000).unwrap();
        assert_eq!((spline.time_passed_ms, spline.duration_ms), (3500, 7000));
        assert_eq!(spline.nodes.len(), 5);
        assert_eq!((spline.nodes[2].x, spline.nodes[2].y), (3., 0.));
    }

    #[test]
    fn a_new_walk_keeps_the_stored_heading_until_the_first_elapsed_millisecond() {
        let mut row = curved_leg();
        row.run = false;
        let mut unit = crate::helpers::tests::entity(row.guid, 0, 0, 0, 0);
        unit.type_mask = lyracore_shared::constants::type_mask::UNIT;
        unit.orientation = -2.5;
        let heading =
            |elapsed| create_pose(&unit, Some(&row), row.start_micros + elapsed).orientation;
        assert_eq!(heading(0), unit.orientation);
        assert_eq!(heading(999), unit.orientation);
        assert_eq!(heading(1000), 0.);
    }

    #[test]
    fn create_clamps_before_start_and_excludes_finished_legs() {
        let row = leg();
        assert_eq!(create_spline(&row, 500_000).unwrap().time_passed_ms, 0);
        assert_eq!(create_spline(&row, 2_999_999).unwrap().time_passed_ms, 1999);
        assert!(create_spline(&row, 3_000_000).is_none());
        assert!(create_spline(&row, u64::MAX).is_none());
    }

    #[test]
    fn stop_is_delivered_live_but_never_replayed() {
        let row = CreatureSpline {
            dur_ms: 0,
            dx: 0.0,
            ..leg()
        };
        let stop = packet(&row).unwrap();
        assert_eq!(stop.opcode, 221);
        assert_eq!(point(&stop.body, 2), [0.0, 0.0, 0.0]);
        assert_eq!(word(&stop.body, 14), row.spline_id);
        assert_eq!(&stop.body[18..], &[1]);
        assert!(create_spline(&row, row.start_micros).is_none());
    }

    #[test]
    fn formation_facing_keeps_the_destination_and_remaining_duration() {
        let row = CreatureSpline {
            facing: true,
            facing_angle: 1.5,
            ..leg()
        };
        let live = packet(&row).unwrap();
        assert_eq!(live.body[18], 4);
        assert_eq!(word(&live.body, 27), 2000);
        let spline = create_spline(&row, row.start_micros + 500_000).unwrap();
        assert_eq!(spline.leg.unwrap().facing, Some(1.5));
        assert_eq!(spline.time_passed_ms, 500);
        assert_eq!(spline.nodes[2].x, 10.);
    }

    #[test]
    fn stationary_facing_is_only_sent_live() {
        let row = CreatureSpline {
            facing: true,
            facing_angle: 1.5,
            dur_ms: 0,
            ..leg()
        };
        let live = packet(&row).unwrap();
        assert_eq!(live.body[18], 4);
        assert_eq!(f32::from_bits(word(&live.body, 19)), 1.5);
        assert!(create_spline(&row, row.start_micros).is_none());
    }

    #[test]
    fn unrepresentable_curve_stops_at_the_start() {
        let mut row = curved_leg();
        row.path.as_mut().unwrap().points[0].x = 1000.0;
        let stop = packet(&row).unwrap();
        assert_eq!(point(&stop.body, 2), [0.0, 0.0, 0.0]);
        assert_eq!(&stop.body[18..], &[1]);
    }

    #[test]
    fn nonfinite_positions_and_facing_never_reach_the_client() {
        assert!(packet(&CreatureSpline {
            sx: f32::NAN,
            ..leg()
        })
        .is_none());
        assert!(packet(&CreatureSpline {
            dx: f32::INFINITY,
            ..leg()
        })
        .is_none());
        assert!(packet(&CreatureSpline {
            facing: true,
            facing_angle: f32::NAN,
            ..leg()
        })
        .is_none());
    }
}
