//! boss_ossirian.cpp::ossirian_crystalAI and instance_ruins_of_ahnqiraj.cpp::SpawnNewCrystals.
use super::{game_gameobject, named_use::nearby_creature, script, GameObject};
use crate::creatures::{
    eventai::mobility::{place_object_summon, SummonDespawn},
    SummonLocation,
};
use crate::game_world_entity;
use spacetimedb::{
    rand::{seq::SliceRandom, Rng},
    table, ReducerContext, Table,
};

const MAP: u32 = 509;
const CRYSTAL: u32 = 180619;
const BOSS: u32 = 15339;
const TRIGGER: u32 = 15590;
const WEAKNESSES: [u32; 5] = [25177, 25178, 25180, 25183, 25181];
const SPAWNS: [[f32; 3]; 11] = [
    [-9407.164, 1959.2408, 85.559],
    [-9357.932, 1930.5968, 85.5562],
    [-9383.113, 2011.0427, 85.55639],
    [-9243.36, 1979.04, 85.556],
    [-9281.68, 1886.66, 85.5558],
    [-9241.8, 1806.39, 85.5557],
    [-9366.78, 1781.76, 85.5561],
    [-9297.669, 1747.2563, 85.5566],
    [-9430.37, 1786.86, 85.557],
    [-9187.088, 1940.5011, 85.5564],
    [-9406.73, 1863.13, 85.5558],
];

#[derive(spacetimedb::SpacetimeType)]
pub struct Crystal {
    pub object: u64,
    pub position: u8,
}

#[table(accessor = game_ossirian_crystals, name = "volatile_game_ossirian_crystals")]
pub struct Crystals {
    #[primary_key]
    pub instance_id: u64,
    pub active: Vec<Crystal>,
    pub recent: Vec<u8>,
}
crate::outside_table_catalog!(game_ossirian_crystals);

impl Crystals {
    fn replacements(&mut self, object: u64, shuffle: impl FnOnce(&mut [u8])) -> Vec<u8> {
        let used = self
            .active
            .iter()
            .position(|c| c.object == object)
            .map_or(0, |i| self.active.remove(i).position);
        self.recent.resize(2, 0);
        self.recent.insert(0, used);
        let mut previous = used;
        let mut max = 80.0;
        if let Some(hint) = self.active.first() {
            previous = hint.position;
            self.recent.insert(0, previous);
            max *= 0.75;
        }
        let mut min = max * 0.5;
        let mut candidates: Vec<_> = (0..SPAWNS.len() as u8)
            .filter(|i| !self.recent.contains(i))
            .collect();
        shuffle(&mut candidates);
        let mut attempts = 0;
        let mut selected = Vec::new();
        while self.active.len() + selected.len() < 2 && !candidates.is_empty() {
            let mut i = 0;
            while i < candidates.len() && self.active.len() + selected.len() < 2 {
                attempts += 1;
                if attempts >= 5 {
                    min *= 0.9;
                    max *= 1.1;
                }
                let [x, y, _] = SPAWNS[previous as usize];
                let [nx, ny, _] = SPAWNS[candidates[i] as usize];
                let distance = (nx - x).hypot(ny - y);
                if distance < min || distance > max {
                    i += 1;
                    continue;
                }
                previous = candidates.remove(i);
                selected.push(previous);
                min *= 0.5;
                max *= 0.5;
            }
        }
        selected
    }
}

fn replenish(ctx: &ReducerContext, go: &GameObject) {
    let rows = ctx.db.game_ossirian_crystals();
    let mut state = rows
        .instance_id()
        .find(go.instance_id)
        .unwrap_or_else(|| Crystals {
            instance_id: go.instance_id,
            active: Vec::new(),
            recent: Vec::new(),
        });
    state.active.retain(|c| {
        ctx.db
            .game_gameobject()
            .guid()
            .find(c.object)
            .is_some_and(|go| !go.despawned)
    });
    for position in state.replacements(go.guid, |order| order.shuffle(&mut ctx.rng())) {
        let [x, y, z] = SPAWNS[position as usize];
        let summon = script::ObjectSummon {
            entry: CRYSTAL,
            seconds: 0,
            x_bits: x.to_bits(),
            y_bits: y.to_bits(),
            z_bits: z.to_bits(),
            orientation_bits: 0,
        };
        let Ok(new) = summon.place_rotated(ctx, go.guid, [0.0; 4]) else {
            break;
        };
        state.active.push(Crystal {
            object: new.guid,
            position,
        });
    }
    rows.instance_id().delete(go.instance_id);
    rows.insert(state);
}

pub(super) fn used(ctx: &ReducerContext, go: &GameObject) -> bool {
    if go.map_id != MAP || !crate::instance::run_is_live(ctx, go.instance_id, MAP) {
        return false;
    }
    if nearby_creature(ctx, go, TRIGGER, 5.0).is_some() {
        return true;
    }
    replenish(ctx, go);
    let Some(boss) = nearby_creature(ctx, go, BOSS, 300.0) else {
        return false;
    };
    if crate::threat::top_threat_target(ctx, boss).is_none() {
        return true;
    }
    let location = SummonLocation {
        x: go.x,
        y: go.y,
        z: go.z,
        orientation: go.orientation,
        lifetime_ms: 8000,
        despawn: SummonDespawn::Timed,
    };
    if let Ok(guid) = place_object_summon(ctx, go, TRIGGER, location) {
        if let Some(actor) = ctx.db.game_world_entity().guid().find(guid) {
            let weakness = WEAKNESSES[ctx.rng().gen_range(0..5)];
            let _ = crate::spell::cast_triggered(ctx, guid, weakness, actor.level as u8, boss);
        }
    }
    false
}

pub(crate) fn reset(ctx: &ReducerContext, instance: u64, entry: u32) {
    if entry == BOSS {
        clear(ctx, instance);
    }
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    if !ctx
        .db
        .game_ossirian_crystals()
        .instance_id()
        .delete(instance)
    {
        return;
    }
    let spawned: Vec<_> = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((CRYSTAL, MAP, instance))
        .filter(|go| script::is_summon(go.guid))
        .collect();
    for go in spawned {
        let _ = super::remove_from_script(ctx, &go);
    }
}

#[test]
fn ossirian_replaces_the_used_crystal_without_repeating_the_hint_or_recent_positions() {
    let mut state = Crystals {
        instance_id: 1,
        active: vec![],
        recent: vec![],
    };
    let first = state.replacements(99, |_| {});
    assert_eq!(first.len(), 2);
    assert_eq!(first[0], 1);
    assert_ne!(first[0], first[1]);
    for (index, position) in first.into_iter().enumerate() {
        state.active.push(Crystal {
            object: index as u64 + 1,
            position,
        });
    }
    for id in 1..30 {
        let replacement = state.replacements(id, |order| order.reverse());
        assert_eq!(replacement.len(), 1);
        assert!(!state.recent.contains(&replacement[0]));
        assert_eq!(state.active[0].object, id + 1);
        state.active.push(Crystal {
            object: id + 2,
            position: replacement[0],
        });
    }
}
