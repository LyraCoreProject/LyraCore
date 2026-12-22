//! vmangos d9173eca GOHello_go_thunderbrew_laguer_keg and TYPE_THUNDERBREW.
use super::{GameObject, WorldEntity, MAP};
use crate::creatures::{
    eventai::{
        self, mobility::SummonDespawn, movement, MovementOperation, RelayForcedMovement,
        StartWaypoints,
    },
    patrol::{CreatureFormation, AGGRO_TOGETHER, EVADE_TOGETHER, FORMATION_MOVE},
    place_temporary_summon, SummonLocation,
};
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

pub(crate) const HURLEY: u32 = 9537;
pub(crate) const CRONY: u32 = 9541;
const BAR: SummonLocation = SummonLocation {
    x: 856.087,
    y: -149.747,
    z: -49.672,
    orientation: 0.059,
    lifetime_ms: 300_000,
    despawn: SummonDespawn::TimedOrDead,
};

#[table(accessor = game_thunderbrew, name = "volatile_game_thunderbrew")]
pub struct Thunderbrew {
    #[primary_key]
    pub instance_id: u64,
    pub kegs: u8,
    pub leader: u64,
    pub cronies: Vec<u64>,
}
crate::outside_table_catalog!(game_thunderbrew);

impl Thunderbrew {
    fn use_keg(&mut self, mut summon: impl FnMut(u32) -> u64) {
        if self.kegs >= 3 {
            return;
        }
        self.kegs += 1;
        if self.kegs == 3 {
            self.leader = summon(HURLEY);
            if self.leader != 0 {
                self.cronies = (0..4).map(|_| summon(CRONY)).collect();
            }
        }
    }

    fn slot(&self, guid: u64) -> Option<CreatureFormation> {
        let angle = if guid == self.leader {
            0.0
        } else {
            self.cronies.iter().position(|&id| id == guid)? as f32 * std::f32::consts::FRAC_PI_2
        };
        Some(CreatureFormation {
            source_guid: guid,
            leader_guid: self.leader,
            distance: 3.0,
            angle,
            options: FORMATION_MOVE | AGGRO_TOGETHER | EVADE_TOGETHER,
            respawn_in_formation: false,
        })
    }
}

pub(crate) fn squad(
    ctx: &ReducerContext,
    guid: u64,
    instance: u64,
) -> Option<(CreatureFormation, Vec<u64>)> {
    let row = ctx.db.game_thunderbrew().instance_id().find(instance)?;
    let slot = row.slot(guid)?;
    let mut members = row.cronies;
    members.push(row.leader);
    Some((slot, members))
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_thunderbrew().instance_id().delete(instance);
}

pub(crate) fn use_keg(ctx: &ReducerContext, user: &WorldEntity, go: &GameObject) {
    let instance_id = go.instance_id;
    if go.map_id != MAP
        || instance_id == 0
        || user.instance_id != instance_id
        || user.map_id != MAP
        || !crate::instance::run_is_live(ctx, instance_id, MAP)
    {
        return;
    }
    let rows = ctx.db.game_thunderbrew();
    let mut row = rows.instance_id().find(instance_id).unwrap_or(Thunderbrew {
        instance_id,
        kegs: 0,
        leader: 0,
        cronies: Vec::new(),
    });
    row.use_keg(|entry| {
        let location = if entry == HURLEY {
            BAR
        } else {
            let (sin, cos) = ctx.rng().gen_range(0.0..std::f32::consts::TAU).sin_cos();
            let radius = ctx.rng().gen_range(0.0..2.0);
            SummonLocation {
                x: BAR.x + radius * cos,
                y: BAR.y + radius * sin,
                lifetime_ms: 0,
                despawn: SummonDespawn::WithCorpse,
                ..BAR
            }
        };
        let guid = match place_temporary_summon(ctx, user, entry, location) {
            Ok(guid) => guid,
            Err(error) => {
                spacetimedb::log::warn!("Thunderbrew {entry}: {error}");
                return 0;
            }
        };
        if entry == HURLEY {
            let _ = movement::apply_relay_walking(ctx, guid, RelayForcedMovement::Run);
            movement::apply(
                ctx,
                guid,
                eventai::current_definition_revision(ctx, guid),
                MovementOperation::StartWaypoints(StartWaypoints {
                    origin: 0,
                    entry,
                    guid: 0,
                    point: 0,
                    delay_ms: 1000,
                    repeat: false,
                }),
            );
        }
        guid
    });
    rows.instance_id().delete(instance_id);
    rows.insert(row);
}

#[test]
fn only_the_third_keg_calls_hurley_and_four_cronies() {
    let mut row = Thunderbrew {
        instance_id: 1,
        kegs: 0,
        leader: 0,
        cronies: Vec::new(),
    };
    for _ in 0..2 {
        row.use_keg(|_| panic!("too early"));
    }
    let mut entries = Vec::new();
    row.use_keg(|entry| {
        entries.push(entry);
        entries.len() as u64
    });
    assert_eq!(entries, [9537, 9541, 9541, 9541, 9541]);
    assert_eq!(row.slot(4).unwrap().angle, std::f32::consts::PI);
    assert_eq!(row.slot(5).unwrap().leader_guid, 1);
    row.use_keg(|_| panic!("already done"));
}
