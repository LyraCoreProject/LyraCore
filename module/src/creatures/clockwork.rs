//! npc_tonk_mortarAI, npc_tonk_mineAI, npc_steam_tonkAI and npc_goblin_bomb_dispenserAI in
//! world/npcs_special.cpp, npc_pats_hellfire_guyAI in stranglethorn_vale.cpp and
//! npc_jinxed_voodoo_pileAI in zulgurub_trash.cpp.
use super::{ahnqiraj::cast, despawn_creature_entity, TickScope};
use crate::{
    combat, game_world_entity,
    spell::{self, CreatureSpellStartMode::Direct},
    time, WorldEntity,
};
use spacetimedb::{table, ReducerContext, SpacetimeType, Table};

pub(super) const MORTAR: u32 = 16121;
pub(super) const BOMB: u32 = 8937;
pub(super) const HELLFIRE_GUY: u32 = 15073;
pub(super) const MINE: u32 = 15368;
pub(super) const TONK: u32 = 15328;
/// The Gurubashi a Jinxed Hoodoo Pile trap summons.
pub(super) const VOODOO_PILE: u32 = 15047;
const PET_BOMB_PASSIVE: u32 = 13260;
const BOMB_EXPLOSION: u32 = 13259;
const MORTAR_EXPLOSION: u32 = 27745;
const HELLFIRE_CAST_VISUAL: u32 = 24207;
const MINE_DETONATE: u32 = 25099;
const WILL_OF_HAKKAR: u32 = 24178;
/// npc_tonk_mineAI::MoveInLineOfSight compares `GetDistance`, which leaves out both radii.
const MINE_REACH_YD: f32 = 2.0;

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockworkAction {
    FireMortar,
    DespawnMortar,
    ExplodeBomb,
    /// Pat's Hellfire Guy starts its visual once, two seconds after each Reset.
    HellfireVisual,
    /// A Tonk Mine ignores Steam Tonks until its three-second fuse is armed.
    ArmMine,
    MineArmed,
    /// A Steam Tonk without a possessor dies, checked from three seconds after Reset.
    CheckTonk,
    /// A Gurubashi looks each update for a player within five yards to mind control.
    SeekVictim,
    /// Once its Will of Hakkar started, a Gurubashi dies as soon as it charms nobody.
    HoldVictim,
}

impl ClockworkAction {
    fn entry(self) -> u32 {
        match self {
            Self::FireMortar | Self::DespawnMortar => MORTAR,
            Self::ExplodeBomb => BOMB,
            Self::HellfireVisual => HELLFIRE_GUY,
            Self::ArmMine | Self::MineArmed => MINE,
            Self::CheckTonk => TONK,
            Self::SeekVictim | Self::HoldVictim => VOODOO_PILE,
        }
    }
}

#[table(
    accessor = game_clockwork,
    name = "volatile_game_clockwork",
    index(accessor = by_deadline, btree(columns = [deadline_ms]))
)]
pub struct Clockwork {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub deadline_ms: u64,
    pub action: ClockworkAction,
}
crate::outside_table_catalog!(game_clockwork);

impl Clockwork {
    fn arm(unit: &WorldEntity, now: u64) -> Option<(Self, Option<u32>)> {
        // Mortar, mine and tonk check timer < diff, whereas the bomb and
        // Pat's Hellfire Guy check timer <= diff.
        let (action, delay, passive) = match unit.entry {
            MORTAR => (ClockworkAction::FireMortar, 1500 + 1, None),
            BOMB => (ClockworkAction::ExplodeBomb, 60_000, Some(PET_BOMB_PASSIVE)),
            HELLFIRE_GUY => (ClockworkAction::HellfireVisual, 2000, None),
            MINE => (ClockworkAction::ArmMine, 3000 + 1, None),
            TONK => (ClockworkAction::CheckTonk, 3000 + 1, None),
            VOODOO_PILE => (ClockworkAction::SeekVictim, 0, None),
            _ => return None,
        };
        Some((
            Self {
                creature_guid: unit.guid,
                instance_id: unit.instance_id,
                deadline_ms: now + delay,
                action,
            },
            passive,
        ))
    }

    fn advance(self, now: u64) -> (Option<Self>, Option<u32>) {
        match self.action {
            ClockworkAction::FireMortar => (
                Some(Self {
                    action: ClockworkAction::DespawnMortar,
                    deadline_ms: now + 5000 + 1,
                    ..self
                }),
                Some(MORTAR_EXPLOSION),
            ),
            ClockworkAction::DespawnMortar => (None, None),
            ClockworkAction::ExplodeBomb => (None, Some(BOMB_EXPLOSION)),
            // Polled actions are resolved by `update` against the world.
            ClockworkAction::HellfireVisual
            | ClockworkAction::ArmMine
            | ClockworkAction::MineArmed
            | ClockworkAction::CheckTonk
            | ClockworkAction::SeekVictim
            | ClockworkAction::HoldVictim => (Some(self), None),
        }
    }
}

/// The gap `GetDistance` measures between two bodies, as the Mine sees a Tonk.
fn mine_reaches(distance_sq: f32, radii: f32) -> bool {
    (distance_sq.sqrt() - radii).max(0.0) < MINE_REACH_YD
}

fn nearest_tonk(ctx: &ReducerContext, mine: &WorldEntity) -> Option<u64> {
    let radius = combat::reach::bounding_radius(ctx, mine);
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(TONK)
        .filter(|tonk| {
            !tonk.dead && crate::helpers::in_same_partition(tonk, mine.map_id, mine.instance_id)
        })
        .filter_map(|tonk| {
            let distance_sq = crate::world::distance_sq(ctx, mine, &tonk);
            mine_reaches(
                distance_sq,
                radius + combat::reach::bounding_radius(ctx, &tonk),
            )
            .then_some((distance_sq.to_bits(), tonk.guid))
        })
        .min()
        .map(|(_, guid)| guid)
}

/// Runs a polled action. Returns false when the row is spent.
fn poll(ctx: &ReducerContext, unit: &WorldEntity, timer: &mut Clockwork, now: u64) -> bool {
    match timer.action {
        ClockworkAction::HellfireVisual => {
            cast(ctx, unit, HELLFIRE_CAST_VISUAL, unit.guid, Direct);
            false
        }
        ClockworkAction::ArmMine => {
            timer.action = ClockworkAction::MineArmed;
            timer.deadline_ms = now;
            true
        }
        ClockworkAction::MineArmed => {
            let Some(tonk) = nearest_tonk(ctx, unit) else {
                return true;
            };
            if let Err(reason) =
                spell::cast_triggered(ctx, unit.guid, MINE_DETONATE, unit.level as u8, tonk)
            {
                spacetimedb::log::warn!("tonk mine {} detonation: {reason}", unit.guid);
            }
            despawn_creature_entity(ctx, unit.guid);
            false
        }
        ClockworkAction::CheckTonk => {
            if spell::charm::is_charmed(ctx, unit.guid) {
                return true;
            }
            combat::force_creature_death(ctx, unit.guid);
            false
        }
        ClockworkAction::SeekVictim | ClockworkAction::HoldVictim => {
            if spell::charm::charm_of(ctx, unit.guid).is_some() {
                return true;
            }
            if timer.action == ClockworkAction::HoldVictim {
                combat::force_creature_death(ctx, unit.guid);
                return false;
            }
            let Some(player) = super::eventai::movement::nearest_player(ctx, unit.guid, 5) else {
                return true;
            };
            let started = spell::start_creature_spell(
                ctx,
                spell::CreatureSpellStart {
                    caster_guid: unit.guid,
                    caster_level: unit.level as u8,
                    spell_id: WILL_OF_HAKKAR,
                    mode: Direct,
                    target: spell::CreatureSpellTarget::Unit(player),
                    interrupt_previous: false,
                    admission: spell::CreatureSpellCasterAdmission::Living,
                },
            );
            if started.is_ok() {
                timer.action = ClockworkAction::HoldVictim;
                super::eventai::start_zone_combat(ctx, unit.guid);
            }
            true
        }
        _ => false,
    }
}

fn polled(action: ClockworkAction) -> bool {
    matches!(
        action,
        ClockworkAction::HellfireVisual
            | ClockworkAction::ArmMine
            | ClockworkAction::MineArmed
            | ClockworkAction::CheckTonk
            | ClockworkAction::SeekVictim
            | ClockworkAction::HoldVictim
    )
}

fn trigger(ctx: &ReducerContext, unit: &WorldEntity, id: u32) {
    if let Err(reason) = spell::cast_triggered(ctx, unit.guid, id, unit.level as u8, unit.guid) {
        spacetimedb::log::warn!("clockwork summon {} spell {id}: {reason}", unit.guid);
    }
}

pub(super) fn on_spawn(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.dead {
        return;
    }
    let Some((timer, passive)) = Clockwork::arm(unit, time::now_ms(ctx)) else {
        return;
    };
    forget(ctx, unit.guid);
    ctx.db.game_clockwork().insert(timer);
    if let Some(id) = passive {
        trigger(ctx, unit, id);
    }
}

pub(super) fn on_evade(ctx: &ReducerContext, unit: &WorldEntity) {
    // The bomb's Reset is empty. Only ResetCreature renews its passive and fuse.
    if matches!(
        unit.entry,
        MORTAR | HELLFIRE_GUY | MINE | TONK | VOODOO_PILE
    ) {
        on_spawn(ctx, unit);
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_clockwork().creature_guid().delete(guid);
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let timers = ctx.db.game_clockwork();
    let due: Vec<_> = timers
        .by_deadline()
        .filter(..=now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .map(|row| row.creature_guid)
        .collect();
    for guid in due {
        // An earlier explosion can kill or reset another due summon.
        let Some(timer) = timers
            .creature_guid()
            .find(guid)
            .filter(|t| t.deadline_ms <= now)
        else {
            continue;
        };
        let Some(unit) = ctx.db.game_world_entity().guid().find(guid).filter(|u| {
            !u.dead && u.instance_id == timer.instance_id && u.entry == timer.action.entry()
        }) else {
            forget(ctx, guid);
            continue;
        };
        if polled(timer.action) {
            let mut timer = timer;
            if poll(ctx, &unit, &mut timer, now) {
                // A due poll stays due, as MoveInLineOfSight and UpdateAI run each update.
                if timers.creature_guid().find(guid).is_some() {
                    timers.creature_guid().update(timer);
                }
            } else {
                forget(ctx, guid);
            }
            continue;
        }
        let (next, spell) = timer.advance(now);
        if let Some(next) = next {
            timers.creature_guid().update(next);
        } else {
            forget(ctx, guid);
        }
        if let Some(id) = spell {
            trigger(ctx, &unit, id);
        } else {
            despawn_creature_entity(ctx, guid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mortar_despawn_counts_from_the_actual_explosion_tick() {
        let mut unit = WorldEntity::blank(7, 0, 0, [0.; 4]);
        unit.entry = MORTAR;
        let (timer, passive) = Clockwork::arm(&unit, 100).unwrap();
        assert_eq!(timer.deadline_ms, 1601);
        assert_eq!(passive, None);
        let (next, spell) = timer.advance(1700);
        assert_eq!(spell, Some(27745));
        let timer = next.unwrap();
        assert_eq!(timer.deadline_ms, 6701);
        assert!(matches!(timer.advance(6701), (None, None)));
    }

    #[test]
    fn hellfire_visual_waits_two_seconds_inclusive_and_mine_and_tonk_three_strict() {
        let mut unit = WorldEntity::blank(7, 0, 0, [0.; 4]);
        for (entry, action, deadline) in [
            (HELLFIRE_GUY, ClockworkAction::HellfireVisual, 2100),
            (MINE, ClockworkAction::ArmMine, 3101),
            (TONK, ClockworkAction::CheckTonk, 3101),
            (VOODOO_PILE, ClockworkAction::SeekVictim, 100),
        ] {
            unit.entry = entry;
            let (timer, passive) = Clockwork::arm(&unit, 100).unwrap();
            assert_eq!(
                (timer.action, timer.deadline_ms, passive),
                (action, deadline, None)
            );
            assert_eq!(action.entry(), entry);
            assert!(polled(action));
        }
        assert_eq!(ClockworkAction::MineArmed.entry(), MINE);
        assert_eq!(ClockworkAction::HoldVictim.entry(), VOODOO_PILE);
        assert!(polled(ClockworkAction::HoldVictim));
        assert!(!polled(ClockworkAction::FireMortar));
        assert!(!polled(ClockworkAction::ExplodeBomb));
    }

    #[test]
    fn an_armed_mine_reaches_a_tonk_under_two_yards_between_bodies() {
        // Centres 3 yards apart with 0.5 + 0.6 yards of radius leave 1.9 yards.
        assert!(mine_reaches(9.0, 1.1));
        assert!(!mine_reaches(9.0, 1.0));
        assert!(mine_reaches(0.0, 0.0));
        assert!(!mine_reaches(4.0, 0.0));
    }

    #[test]
    fn bomb_fallback_is_due_at_one_minute_without_a_mortar_despawn() {
        let mut unit = WorldEntity::blank(7, 0, 0, [0.; 4]);
        assert!(Clockwork::arm(&unit, 500).is_none());
        unit.entry = BOMB;
        let (timer, passive) = Clockwork::arm(&unit, 500).unwrap();
        assert_eq!(timer.deadline_ms, 60_500);
        assert_eq!(passive, Some(13260));
        assert!(matches!(timer.advance(60_500), (None, Some(13259))));
    }
}
