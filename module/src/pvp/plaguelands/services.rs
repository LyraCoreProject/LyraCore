//! Tower objects and temporary creatures are owned by the capture point.
//! Only the squad and Spirit of Victory survive a change to full control.
use super::{PlaguelandsTower, CONTESTED, PROGRESS, TOWERS};
use crate::{
    creatures::{
        self,
        eventai::mobility::{game_creature_ai_summon_origin, place_object_summon, SummonDespawn},
        SummonLocation,
    },
    game_gameobject, game_world_entity,
    gameobject::{self, game_gameobject_template, script::ObjectSummon},
    native::object,
    world::Position,
    GameObject,
};
use spacetimedb::{table, ReducerContext, Table};

#[table(accessor = game_plaguelands_service)]
pub struct Service {
    #[primary_key]
    pub entry: u32,
    pub anchor: u64,
    pub banners: Vec<u64>,
    pub objects: Vec<u64>,
    pub creatures: Vec<u64>,
    pub squad: Vec<u64>,
}

#[table(accessor = game_plaguelands_banner)]
pub struct Banner {
    #[primary_key]
    pub guid: u64,
    pub art: u32,
}

crate::outside_table_catalog!(game_plaguelands_service, game_plaguelands_banner);

pub(crate) fn art(ctx: &ReducerContext, go: &GameObject) -> u32 {
    if !matches!(go.template_entry, 181899 | 182096..=182098 | 182106) {
        return 0;
    }
    ctx.db
        .game_plaguelands_banner()
        .guid()
        .find(go.guid)
        .map_or(0, |banner| banner.art)
}

#[derive(Clone, Copy)]
struct Placement {
    entry: u32,
    pose: [f32; 4],
    rotation: [f32; 4],
}

impl Placement {
    fn place(self, ctx: &ReducerContext) -> Option<u64> {
        ctx.db.game_gameobject_template().entry().find(self.entry)?;
        let [x, y, z, orientation] = self.pose;
        let summon = ObjectSummon {
            entry: self.entry,
            seconds: 0,
            x_bits: 0,
            y_bits: 0,
            z_bits: 0,
            orientation_bits: 0,
        };
        summon
            .place_at(
                ctx,
                (0, 0),
                Position {
                    x,
                    y,
                    z,
                    orientation,
                },
                0,
                self.rotation,
            )
            .inspect_err(|error| spacetimedb::log::warn!("Tower object {}: {error}", self.entry))
            .ok()
            .map(|go| go.guid)
    }
}

// EP_CapturePoints in EP_Controls order.
#[rustfmt::skip]
const BASES: [Placement; 4] = [
    Placement { entry: 182097, pose: [2574.51, -4794.89, 144.704, -1.45003], rotation: [-0.097056, 0.095578, -0.656229, 0.742165] },
    Placement { entry: 181899, pose: [3181.08, -4379.36, 174.123, -2.03472], rotation: [-0.065392, 0.119494, -0.842275, 0.521553] },
    Placement { entry: 182098, pose: [2962.71, -3042.31, 154.789, 2.08426], rotation: [-0.074807, -0.113837, 0.855928, 0.49883] },
    Placement { entry: 182096, pose: [1860.85, -3731.23, 196.716, -2.53214], rotation: [0.033967, -0.131914, 0.944741, -0.298177] },
];

// EP_TowerFlags in EP_Controls order.
#[rustfmt::skip]
const FLAGS: [Placement; 8] = [
    Placement { entry: 182106, pose: [2539.61, -4801.55, 115.766, 2.00713], rotation: [0.0, 0.0, 0.843391, 0.5373] },
    Placement { entry: 182106, pose: [2569.6, -4772.93, 115.399, 2.72271], rotation: [0.0, 0.0, 0.978148, 0.207912] },
    Placement { entry: 182106, pose: [3148.17, -4365.51, 145.029, 1.53589], rotation: [0.0, 0.0, 0.694658, 0.71934] },
    Placement { entry: 182106, pose: [3188.76, -4358.5, 144.555, 1.97222], rotation: [0.0, 0.0, 0.833885, 0.551938] },
    Placement { entry: 182106, pose: [2975.5, -3060.36, 125.108, 5.23599], rotation: [0.0, 0.0, -0.5, 0.866025] },
    Placement { entry: 182106, pose: [2992.63, -3022.95, 125.593, 3.03684], rotation: [0.0, 0.0, 0.998629, 0.0523532] },
    Placement { entry: 182106, pose: [1838.42, -3703.56, 167.713, 0.890117], rotation: [0.0, 0.0, 0.43051, 0.902586] },
    Placement { entry: 182106, pose: [1877.6, -3716.76, 167.188, 1.74533], rotation: [0.0, 0.0, 0.766044, 0.642789] },
];

// EP_TowerFlares in EP_Controls order.
#[rustfmt::skip]
const FLARES: [Placement; 8] = [
    Placement { entry: 181852, pose: [2563.26, -4795.15, 145.852, 1.81514], rotation: [0.0, 0.0, 0.788011, 0.615662] },
    Placement { entry: 181853, pose: [2565.27, -4797.59, 147.846, 3.05433], rotation: [0.0, 0.0, 0.999048, 0.0436193] },
    Placement { entry: 181852, pose: [3171.86, -4377.2, 174.898, 0.174532], rotation: [0.0, 0.0, 0.0871553, 0.996195] },
    Placement { entry: 181853, pose: [3169.76, -4375.13, 175.458, 2.70526], rotation: [0.0, 0.0, 0.976295, 0.216442] },
    Placement { entry: 181852, pose: [2971.41, -3038.36, 157.492, 5.35816], rotation: [0.0, 0.0, -0.446198, 0.894935] },
    Placement { entry: 181853, pose: [2973.17, -3037.19, 156.443, 1.97222], rotation: [0.0, 0.0, 0.833885, 0.551938] },
    Placement { entry: 181852, pose: [1855.66, -3725.0, 197.044, 1.53589], rotation: [0.0, 0.0, 0.694658, 0.71934] },
    Placement { entry: 181853, pose: [1853.12, -3722.62, 197.406, 0.628317], rotation: [0.0, 0.0, 0.309016, 0.951057] },
];

// EP_NPT_LordaeronShrine in EP_Controls order.
#[rustfmt::skip]
const SHRINE: [Placement; 2] = [
    Placement { entry: 181682, pose: [3167.72, -4355.91, 138.785, 1.69297], rotation: [0.0, 0.0, 0.748956, 0.66262] },
    Placement { entry: 181955, pose: [3167.5, -4356.25, 138.821, 1.69297], rotation: [0.0, 0.0, 0.748956, 0.66262] },
];

// EP_CGT_BannerAuraGraveYard in EP_Controls order.
#[rustfmt::skip]
const AURA: [Placement; 2] = [
    Placement { entry: 180421, pose: [1985.47, -3653.88, 120.172, 1.46608], rotation: [0.0, 0.0, 0.66913, 0.743145] },
    Placement { entry: 180422, pose: [1985.47, -3653.88, 120.172, 1.46608], rotation: [0.0, 0.0, 0.66913, 0.743145] },
];

const BUFFERS: [[f32; 4]; 8] = [
    [2574.12, -4795.33, 145.871, 5.11381],
    [2574.0, -4794.79, 145.881, 1.95477],
    [3180.54, -4379.31, 175.275, 3.57792],
    [3180.48, -4379.07, 174.995, 2.74017],
    [2962.6, -3041.96, 155.835, 3.00197],
    [2963.02, -3041.9, 155.965, 4.27606],
    [1860.59, -3730.8, 197.854, 2.54818],
    [1860.48, -3731.34, 197.778, 2.42601],
];

const SQUAD: [[f32; 4]; 5] = [
    [2532.85, -4764.92, 103.617, 2.35619],
    [2533.33, -4769.31, 104.396, 2.37365],
    [2537.34, -4773.92, 105.941, 2.21657],
    [2537.77, -4765.94, 104.432, 2.3911],
    [2542.57, -4770.22, 106.145, 2.42601],
];

const NEUTRAL_ART: u32 = 21;

fn has_template(ctx: &ReducerContext, placement: &Placement) -> bool {
    let templates = ctx.db.game_gameobject_template();
    templates.entry().find(placement.entry).is_some()
}

/// Whether the tower stands as [`setup`] would leave it with the templates of now.
pub(super) fn is_new(ctx: &ReducerContext, entry: u32) -> bool {
    let Some(i) = BASES.iter().position(|base| base.entry == entry) else {
        return false;
    };
    let flags = FLAGS[2 * i..2 * i + 2].iter();
    let flags = flags.filter(|flag| has_template(ctx, flag)).count();
    let objects = ctx.db.game_gameobject();
    let banners = ctx.db.game_plaguelands_banner();
    let service = ctx.db.game_plaguelands_service().entry().find(entry);
    service.is_some_and(|service| {
        service.objects.is_empty()
            && service.creatures.is_empty()
            && service.squad.is_empty()
            && service.banners.len() == 1 + flags
            && service.banners.iter().all(|&guid| {
                let banner = banners.guid().find(guid);
                banner.is_some_and(|banner| banner.art == NEUTRAL_ART)
                    && objects.guid().find(guid).is_some()
            })
    })
}

pub(super) fn setup(ctx: &ReducerContext) {
    let services = ctx.db.game_plaguelands_service();
    for i in super::CREATION_ORDER {
        let base = BASES[i];
        if services.entry().find(base.entry).is_some() {
            continue;
        }
        if ctx
            .db
            .game_gameobject_template()
            .entry()
            .find(base.entry)
            .is_none_or(|template| {
                template.type_id != lyracore_shared::constants::go_type::CAPTURE_POINT
            })
        {
            continue;
        }
        let Some(anchor) = base.place(ctx) else {
            continue;
        };
        let banners = std::iter::once(anchor)
            .chain(
                FLAGS[2 * i..2 * i + 2]
                    .iter()
                    .filter_map(|flag| flag.place(ctx)),
            )
            .collect::<Vec<_>>();
        for &guid in &banners {
            ctx.db.game_plaguelands_banner().insert(Banner {
                guid,
                art: NEUTRAL_ART,
            });
            object::banner_art(ctx, guid, NEUTRAL_ART, 2);
        }
        services.insert(Service {
            entry: base.entry,
            anchor,
            banners,
            objects: vec![],
            creatures: vec![],
            squad: vec![],
        });
    }
}

fn dismiss(ctx: &ReducerContext, anchor: u64, creatures: &mut Vec<u64>) {
    for guid in creatures.drain(..).filter(|&guid| guid != 0) {
        if ctx
            .db
            .game_creature_ai_summon_origin()
            .creature_guid()
            .find(guid)
            .is_some_and(|origin| origin.summoner_guid == anchor)
        {
            creatures::despawn_creature_entity(ctx, guid);
        }
    }
}

impl Service {
    fn clear(&mut self, ctx: &ReducerContext) {
        dismiss(ctx, self.anchor, &mut self.creatures);
        for guid in self.objects.drain(..) {
            let _ = gameobject::despawn_from_relay(ctx, guid);
        }
    }

    fn spawn(&mut self, ctx: &ReducerContext, placement: Placement) {
        self.objects.extend(placement.place(ctx));
    }
}

pub(super) fn remove(ctx: &ReducerContext, entry: u32) {
    let services = ctx.db.game_plaguelands_service();
    if let Some(mut service) = services.entry().find(entry) {
        service.clear(ctx);
        dismiss(ctx, service.anchor, &mut service.squad);
        for guid in service.banners {
            ctx.db.game_plaguelands_banner().guid().delete(guid);
            let _ = gameobject::despawn_from_relay(ctx, guid);
        }
        services.entry().delete(entry);
    }
}

fn summon(
    ctx: &ReducerContext,
    anchor: &GameObject,
    entry: u32,
    pose: [f32; 4],
    spell: Option<u32>,
    side: usize,
) -> Option<u64> {
    let [x, y, z, orientation] = pose;
    let guid = place_object_summon(
        ctx,
        anchor,
        entry,
        SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 0,
            despawn: SummonDespawn::Manual,
        },
    )
    .inspect_err(|error| spacetimedb::log::warn!("Tower creature {entry}: {error}"))
    .ok()?;
    if matches!(entry, 17635 | 17647 | 17995 | 17996 | 18039) {
        if let Err(error) = creatures::eventai::mobility::set_active_object(ctx, guid, true) {
            spacetimedb::log::warn!("Tower creature {entry}: {error}");
        }
    }
    if entry == 17209 {
        if let Err(error) =
            creatures::presentation::apply_relay_faction(ctx, guid, [774, 775][side], false)
        {
            spacetimedb::log::warn!("Plaguewood flight master: {error}");
            creatures::despawn_creature_entity(ctx, guid);
            return None;
        }
    }
    if matches!(entry, 17209 | 18039) {
        crate::spell::shed_auras(ctx, crate::spell::auras_on(ctx, guid).collect());
    }
    if entry == 18039 {
        use creatures::eventai::{
            current_definition_revision, movement, MovementOperation, StartWaypoints,
        };
        // SummonSpiritOfVictory uses PATH_FROM_SPECIAL, once, after one second.
        movement::apply(
            ctx,
            guid,
            current_definition_revision(ctx, guid),
            MovementOperation::StartWaypoints(StartWaypoints {
                origin: 3,
                point: 0,
                delay_ms: 1000,
                repeat: false,
                guid: 0,
                entry,
            }),
        );
    }
    if let Some(spell_id) = spell {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
            use crate::spell::{
                start_creature_spell, CreatureSpellCasterAdmission, CreatureSpellStart,
                CreatureSpellStartMode, CreatureSpellTarget,
            };
            let request = CreatureSpellStart {
                caster_guid: guid,
                caster_level: unit.level as u8,
                spell_id,
                mode: if spell_id == 30882 {
                    CreatureSpellStartMode::Direct
                } else {
                    CreatureSpellStartMode::Triggered
                },
                target: CreatureSpellTarget::Unit(guid),
                interrupt_previous: false,
                admission: CreatureSpellCasterAdmission::Living,
            };
            if let Err(error) = start_creature_spell(ctx, request) {
                spacetimedb::log::warn!("Tower creature {entry} spell {spell_id}: {error}");
            }
        }
    }
    Some(guid)
}

/// The summons have no imported spawn rows. Keep the five slots with their
/// tower and hand the live GUIDs to the normal formation and assistance code.
pub(crate) fn eastwall_squad(
    ctx: &ReducerContext,
    guid: u64,
) -> Option<(creatures::patrol::CreatureFormation, Vec<u64>)> {
    let squad = ctx
        .db
        .game_plaguelands_service()
        .entry()
        .find(182097)?
        .squad;
    let slot = formation_slot(&squad, guid)?;
    Some((slot, squad))
}

fn formation_slot(squad: &[u64], guid: u64) -> Option<creatures::patrol::CreatureFormation> {
    use creatures::patrol::{CreatureFormation, AGGRO_TOGETHER, EVADE_TOGETHER, FORMATION_MOVE};
    let leader = *squad.first().filter(|&&leader| leader != 0)?;
    let index = squad
        .iter()
        .position(|&member| member != 0 && member == guid)?;
    let &[x, y, _, orientation] = SQUAD.get(index)?;
    let bearing = (y - SQUAD[0][1])
        .atan2(x - SQUAD[0][0])
        .rem_euclid(std::f32::consts::TAU);
    Some(CreatureFormation {
        source_guid: guid,
        leader_guid: leader,
        distance: 5.0,
        angle: bearing - orientation,
        options: FORMATION_MOVE | AGGRO_TOGETHER | EVADE_TOGETHER,
        respawn_in_formation: false,
    })
}

pub(super) fn service_side(icon: u8) -> Option<usize> {
    (icon < CONTESTED).then_some(usize::from(icon % 2))
}

pub(super) fn change(ctx: &ReducerContext, point: &PlaguelandsTower, old: u8, sound: Option<u32>) {
    let services = ctx.db.game_plaguelands_service();
    let Some(mut service) = services.entry().find(point.entry) else {
        return;
    };
    let Some(anchor) = ctx.db.game_gameobject().guid().find(service.anchor) else {
        return;
    };
    service.clear(ctx);
    let side = service_side(point.icon);
    if side != service_side(old) {
        let (art, animation) = side.map_or((NEUTRAL_ART, 2), |i| [(2, 1), (1, 0)][i]);
        for &guid in &service.banners {
            ctx.db
                .game_plaguelands_banner()
                .guid()
                .update(Banner { guid, art });
            object::banner_art(ctx, guid, art, animation);
        }
    }
    if let Some(id) = sound {
        object::sound(ctx, service.anchor, id);
    }
    let captured = (PROGRESS..CONTESTED).contains(&point.icon) && old >= CONTESTED;
    if captured || (point.entry == 182097 && side.is_none()) {
        dismiss(ctx, service.anchor, &mut service.squad);
    }
    if let Some(side) = side {
        let i = TOWERS
            .iter()
            .position(|tower| tower.entry == point.entry)
            .unwrap();
        let index = 2 * i + side;
        match point.entry {
            182097 if captured => {
                for (slot, pose) in SQUAD.into_iter().enumerate() {
                    let entry = if slot == 0 {
                        [17635, 17995]
                    } else {
                        [17647, 17996]
                    };
                    // An unavailable template leaves its formation slot empty.
                    service
                        .squad
                        .push(summon(ctx, &anchor, entry[side], pose, None, side).unwrap_or(0));
                }
            }
            181899 => {
                service.spawn(ctx, SHRINE[side]);
                service.spawn(
                    ctx,
                    Placement {
                        entry: [180100, 180101][side],
                        ..SHRINE[side]
                    },
                );
            }
            182098 => {
                service.creatures.extend(summon(
                    ctx,
                    &anchor,
                    17209,
                    [2987.5, -3049.11, 120.126, 5.75959],
                    Some([17327, 31309][side]),
                    side,
                ));
            }
            182096 => {
                service.spawn(ctx, AURA[side]);
                if captured {
                    service.squad.extend(summon(
                        ctx,
                        &anchor,
                        18039,
                        [1856.58, -3714.72, 194.637, 0.762214],
                        Some([31954, 31951][side]),
                        side,
                    ));
                }
            }
            _ => {}
        }
        if point.icon < PROGRESS {
            service.spawn(ctx, FLARES[index]);
        }
        if captured {
            service.creatures.extend(summon(
                ctx,
                &anchor,
                [17794, 17795][side],
                BUFFERS[index],
                Some(30882),
                side,
            ));
        }
    }
    services.entry().update(service);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eastwall_formation_requires_its_commander_and_keeps_missing_slots() {
        assert!(formation_slot(&[0, 8], 8).is_none());
        assert!(formation_slot(&[7, 0, 9], 8).is_none());
        let slot = formation_slot(&[7, 0, 9], 9).unwrap();
        assert_eq!(slot.leader_guid, 7);
        assert!(slot.moves_in_formation());
        assert_eq!(slot.angle, formation_slot(&[7, 8, 9], 9).unwrap().angle);
    }

    #[test]
    fn faction_services_remain_during_warnings_and_end_in_grey() {
        for side in [0, 1] {
            assert_eq!(service_side(side), Some(usize::from(side)));
            assert_eq!(service_side(PROGRESS + side), service_side(side));
            assert_eq!(service_side(CONTESTED + side), None);
        }
        assert_eq!(service_side(super::super::NEUTRAL), None);
        for (i, tower) in TOWERS.iter().enumerate() {
            assert_eq!(BASES[i].entry, tower.entry);
            assert_eq!(BASES[i].pose[..3], tower.center);
            for side in [0, 1] {
                let index = 2 * i + side;
                assert_eq!(FLARES[index].entry, [181852, 181853][side]);
                for pose in [FLARES[index].pose, FLAGS[index].pose, BUFFERS[index]] {
                    assert!((pose[0] - tower.center[0]).abs() < 50.0);
                    assert!((pose[1] - tower.center[1]).abs() < 50.0);
                }
            }
        }
    }
}
