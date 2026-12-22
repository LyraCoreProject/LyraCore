//! FiveFatFingerExplodingHeartTechniqueScript in vmangos blackrock_depths.cpp.
use crate::{game_world_entity, spell, world, Aura};
use spacetimedb::{table, ReducerContext, Table};

const TECHNIQUE: u32 = 27673;
const EXPLOSION: u32 = 27676;

// Stacking updates the same Aura, so only insertion records the original position.
#[table(accessor = game_exploding_heart_origin, name = "volatile_game_exploding_heart_origin")]
pub struct ExplodingHeartOrigin {
    #[primary_key]
    pub aura_id: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

crate::outside_table_catalog!(game_exploding_heart_origin);

pub(crate) fn applied(ctx: &ReducerContext, aura: &Aura) {
    if aura.spell_id != TECHNIQUE {
        return;
    }
    if let Some(unit) = ctx.db.game_world_entity().guid().find(aura.target_guid) {
        let (x, y, z) = world::position(ctx, &unit).point();
        ctx.db
            .game_exploding_heart_origin()
            .insert(ExplodingHeartOrigin {
                aura_id: aura.id,
                x,
                y,
                z,
            });
    }
}

pub(crate) fn removed(ctx: &ReducerContext, aura: &Aura) {
    if aura.spell_id == TECHNIQUE {
        ctx.db
            .game_exploding_heart_origin()
            .aura_id()
            .delete(aura.id);
    }
}

impl ExplodingHeartOrigin {
    fn trigger(&self, stacks: u8, (x, y, z): (f32, f32, f32), radius: f32) -> Option<u32> {
        let (dx, dy, dz) = (x - self.x, y - self.y, z - self.z);
        // WorldObject::GetDistance(Position) measures from the holder's bounding radius.
        let distance = (dx * dx + dy * dy + dz * dz).sqrt() - radius;
        (stacks >= 5 && distance >= 5.0).then_some(EXPLOSION)
    }
}

fn trigger(ctx: &ReducerContext, aura: &Aura) -> Option<u32> {
    let origin = ctx
        .db
        .game_exploding_heart_origin()
        .aura_id()
        .find(aura.id)?;
    let unit = ctx.db.game_world_entity().guid().find(aura.target_guid)?;
    origin.trigger(
        aura.stacks,
        world::position(ctx, &unit).point(),
        crate::combat::reach::bounding_radius(ctx, &unit),
    )
}

pub(crate) fn tick(ctx: &ReducerContext, mut aura: Aura, fire: impl FnOnce(&Aura)) {
    if aura.spell_id != TECHNIQUE || aura.stacks < 5 {
        return fire(&aura);
    }
    if let Some(child) = trigger(ctx, &aura) {
        aura.eff_p1 = child as i32;
    }
    fire(&aura);
    // OnPeriodicTickEnd checks distance again after the triggered cast.
    if trigger(ctx, &aura).is_some() {
        let expired = spell::auras_on(ctx, aura.target_guid)
            .filter(|row| row.spell_id == TECHNIQUE)
            .collect();
        spell::shed_auras(ctx, expired);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exploding_heart_needs_five_stacks_and_five_yards_from_the_original_position() {
        let origin = ExplodingHeartOrigin {
            aura_id: 1,
            x: 11.0,
            y: -3.0,
            z: 7.0,
        };
        assert_eq!(origin.trigger(4, (20.0, -3.0, 7.0), 0.5), None);
        assert_eq!(origin.trigger(5, (11.0, -3.0, 12.49), 0.5), None);
        assert_eq!(origin.trigger(5, (11.0, -3.0, 12.5), 0.5), Some(27676));
        assert_eq!(origin.trigger(5, (8.0, 1.0, 7.0), 0.0), Some(27676));
    }
}
