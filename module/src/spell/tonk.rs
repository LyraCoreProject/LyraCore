//! Darkmoon Steam Tonk scripts in vmangos spell_special.cpp.
use crate::{game_gameobject, game_world_entity};
use spacetimedb::ReducerContext;

pub(super) fn releases_pet(spell: u32, player: bool, has_pet: impl FnOnce() -> bool) -> bool {
    spell == 24934 && player && has_pet()
}

#[derive(Debug, PartialEq)]
pub(super) struct Control {
    player: u64,
    tonk: u64,
}

impl Control {
    pub(super) fn removed(spell: u32, effect: u64, caster: u64, target: u64) -> Option<Self> {
        (spell == 24937 && effect & 3 == 0).then_some(Self {
            player: caster,
            tonk: target,
        })
    }

    pub(super) fn end(self, ctx: &ReducerContext) {
        let Some(player) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(self.player)
            .filter(|unit| unit.is_player())
        else {
            return;
        };
        for (unit, spell) in self.self_casts() {
            super::scripted_aura::cast(ctx, unit, unit, spell, None);
        }
        let roots = super::auras_on(ctx, player.guid)
            .filter(|a| a.spell_id == 24935)
            .collect();
        super::shed_auras(ctx, roots);

        let at = crate::world::position(ctx, &player);
        let consoles = ctx
            .db
            .game_gameobject()
            .by_template_scope()
            .filter((180524u32, player.map_id, player.instance_id))
            .filter(|object| !object.despawned);
        if let Some(mut console) =
            crate::gameobject::nearest_object(consoles, [at.x, at.y, at.z], 5.0)
        {
            // GOOBER projects READY and clears IN_USE from its pose and activation timer.
            console.state = 0;
            console.respawn_at_micros = 0;
            console.update(ctx);
        }
    }

    fn self_casts(&self) -> [(u64, u32); 2] {
        [(self.tonk, 27771), (self.player, 9179)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tonk_console_releases_only_an_active_player_pet() {
        assert!(releases_pet(24934, true, || true));
        assert!(!releases_pet(24934, true, || false));
        assert!(!releases_pet(24934, false, || unreachable!()));
        assert!(!releases_pet(24937, true, || unreachable!()));
    }

    #[test]
    fn tonk_control_ends_once_with_damage_on_the_tonk_and_stun_on_the_player() {
        let effect = 24937 << 2;
        let control = Control::removed(24937, effect, 11, 22).unwrap();
        assert_eq!(control.self_casts(), [(22, 27771), (11, 9179)]);
        assert_eq!(Control::removed(24937, effect + 1, 11, 22), None);
        assert_eq!(Control::removed(24935, 24935 << 2, 11, 22), None);
    }
}
