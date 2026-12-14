//! The Missing Diplomat (wetlands.cpp, npc_mikhail and npc_tapoke_slim_jahn).
use super::{
    eventai::{
        mobility::{self, SummonDespawn},
        RelayFlagOperation,
    },
    grark::Pause,
    guardian,
    ignatz::{self, game_ignatz_escort, IgnatzEscort, Route},
    leg,
    presentation::{apply_relay_faction, apply_relay_unit_flags},
    SummonLocation,
};
use crate::{
    combat, encounter::dungeons::dialogue, game_creature_spawn, game_world_entity, quest, spell,
    time, world, WorldEntity,
};
use lyracore_shared::constants::unit_flags::{IMMUNE_TO_NPC, SPAWNING};
use spacetimedb::{ReducerContext, TimeDuration};

pub(crate) const ENTRY: u32 = 4962;
pub(crate) const MIKHAIL: u32 = 4963;
const FRIEND: u32 = 4971;
const QUEST: u32 = 1249;
const MAILBOX: u8 = 3;
const GATE: u8 = 9;
// The outro replaces the next destination and uses the same per-life escort clock.
const SURRENDERED: u8 = u8::MAX;

const PATH: Route = &[
    ((-3804.22, -830.536, 10.0931), 0),
    ((-3803.93, -833.711, 10.0823), 0),
    ((-3802.19, -836.116, 10.0776), 0),
    ((-3795.98, -836.212, 10.0776), 0),
    ((-3766.63, -838.984, 11.0411), 0),
    ((-3730.4, -840.066, 12.0595), 0),
    ((-3707.9, -851.156, 10.7113), 0),
    ((-3685.95, -846.704, 10.129), 0),
    ((-3663.17, -837.297, 9.89928), 0),
    ((-3659.13, -839.593, 9.89778), 0),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    (entry == ENTRY && quest == QUEST).then_some((PATH, 0))
}

pub(super) fn running(entry: u32, next: u8) -> bool {
    entry == ENTRY && (MAILBOX + 1..=GATE).contains(&next)
}

fn surface_distance(squared: f32, source: f32, target: f32) -> Option<f32> {
    let radii = source + target;
    (squared < (20. + radii).powi(2)).then(|| (squared.sqrt() - radii).max(0.))
}

fn nearby(ctx: &ReducerContext, source: &WorldEntity, entry: u32) -> Option<u64> {
    let origin = world::position(ctx, source);
    let radius = combat::reach::bounding_radius(ctx, source);
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .filter(|u| {
            !u.dead && crate::helpers::in_same_partition(u, source.map_id, source.instance_id)
        })
        .filter_map(|u| {
            let squared = origin.dist_sq(&world::position(ctx, &u));
            let distance =
                surface_distance(squared, radius, combat::reach::bounding_radius(ctx, &u))?;
            Some((distance, u.guid))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        .map(|(_, guid)| guid)
}

fn escort(ctx: &ReducerContext, actor: u64) -> Option<IgnatzEscort> {
    ctx.db
        .game_ignatz_escort()
        .actor()
        .find(actor)
        .filter(|row| row.quest == QUEST && row.life == super::current_life_seq(ctx, actor))
}

pub(super) fn dismiss(ctx: &ReducerContext, actor: u64) {
    let _ = mobility::remove_guardians(ctx, actor, FRIEND);
}

pub(crate) fn accept(ctx: &ReducerContext, giver: u64, player: u64, quest: u32) {
    if quest != QUEST {
        return;
    }
    let Some(mikhail) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(giver)
        .filter(|u| u.entry == MIKHAIL && !u.dead)
    else {
        return;
    };
    if let Some(actor) = nearby(ctx, &mikhail, ENTRY).filter(|&actor| escort(ctx, actor).is_none())
    {
        dismiss(ctx, actor);
        ignatz::accept(ctx, actor, player, ENTRY, QUEST);
    }
}

pub(super) fn spawn(ctx: &ReducerContext, unit: &WorldEntity) {
    if let Some(giver) = nearby(ctx, unit, MIKHAIL) {
        dialogue::say_by_guid(ctx, giver, 4169);
    }
}

pub(super) fn start(ctx: &ReducerContext, unit: &WorldEntity) {
    spell::cast::resolve::apply_script_auras(ctx, 6634, unit.guid, unit, false);
}

pub(super) fn reached(ctx: &ReducerContext, actor: u64, player: u64, point: u8) {
    match point {
        MAILBOX => {
            let _ = apply_relay_faction(ctx, actor, 189, false);
        }
        GATE => {
            quest::fail_script_group(ctx, player, QUEST);
            dismiss(ctx, actor);
        }
        _ => {}
    }
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity, target: u64) {
    let row = escort(ctx, unit.guid);
    if row.as_ref().is_some_and(|row| row.next == SURRENDERED)
        || guardian::has_guardian(ctx, unit.guid, FRIEND)
    {
        return;
    }
    // Call Friends (16457) uses a destination target unsupported by the generic self-cast.
    let at = world::position(ctx, unit);
    let location = SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: -at.orientation,
        lifetime_ms: 0,
        despawn: SummonDespawn::TimedOrCorpse,
    };
    let friend = match mobility::place_guardian(ctx, unit, FRIEND, location, ctx.random()) {
        Ok(guid) => guid,
        Err(error) => {
            spacetimedb::log::warn!("Slim's Friend: {error}");
            return;
        }
    };
    if row.is_some() {
        dialogue::say_by_guid(ctx, unit.guid, 5827);
    }
    combat::arm_creature_engagement(ctx, friend, target, false);
}

/// npc_slims_friendAI::Reset casts its Poison Proc aura, untriggered, at spawn and on evade.
fn reset_spell(entry: u32) -> Option<u32> {
    (entry == FRIEND).then_some(3616)
}

pub(crate) fn friend_reset(ctx: &ReducerContext, unit: &WorldEntity) {
    let Some(spell_id) = reset_spell(unit.entry).filter(|_| !unit.dead) else {
        return;
    };
    let _ = spell::start_creature_spell(
        ctx,
        spell::CreatureSpellStart {
            caster_guid: unit.guid,
            caster_level: unit.level as u8,
            spell_id,
            mode: spell::CreatureSpellStartMode::Direct,
            target: spell::CreatureSpellTarget::Unit(unit.guid),
            interrupt_previous: false,
            admission: spell::CreatureSpellCasterAdmission::Living,
        },
    );
}

// DamageTaken tests the health *before* the hit. An exactly lethal hit alone does not qualify.
fn yields(health: u32, maximum: u32, damage: u32) -> bool {
    damage > health || u64::from(health) * 5 < u64::from(maximum)
}

fn cease(ctx: &ReducerContext, unit: &WorldEntity, face: Option<(f32, f32)>) {
    combat::engage::script_combat_stop(ctx, unit);
    spell::shed_auras(ctx, spell::auras_on(ctx, unit.guid).collect());
    if let Some(mut fresh) = ctx.db.game_world_entity().guid().find(unit.guid) {
        if let Some(point) = face {
            leg::stop_facing(ctx, &mut fresh, point);
        } else {
            leg::stop(ctx, &mut fresh);
        }
        fresh.update(ctx);
    }
}

pub(crate) fn prevent_damage(ctx: &ReducerContext, unit: &WorldEntity, damage: u32) -> bool {
    if unit.entry != ENTRY || unit.dead {
        return false;
    }
    let Some(mut row) = escort(ctx, unit.guid) else {
        return false;
    };
    if row.next == SURRENDERED {
        return true;
    }
    if !yields(unit.health, unit.max_health, damage) {
        return false;
    }
    row.next = SURRENDERED;
    row.elapsed_ms = 0;
    row.last_ms = time::now_ms(ctx);
    let player = row.player;
    ctx.db.game_ignatz_escort().scheduled_id().update(row);

    let entities = ctx.db.game_world_entity();
    let face = entities
        .guid()
        .find(player)
        .filter(|p| crate::helpers::in_same_partition(p, unit.map_id, unit.instance_id))
        .map(|p| {
            let at = world::position(ctx, &p);
            (at.x, at.y)
        });
    if let Some(friend) = entities
        .by_owner_guid()
        .filter(unit.guid)
        .find(|u| !u.dead && u.entry == FRIEND && guardian::is_guardian(ctx, u.guid))
    {
        cease(ctx, &friend, face);
        let _ = apply_relay_unit_flags(
            ctx,
            friend.guid,
            SPAWNING | IMMUNE_TO_NPC,
            RelayFlagOperation::Add,
        );
        dialogue::say_by_guid(ctx, friend.guid, 5828);
    }
    let _ = apply_relay_faction(ctx, unit.guid, 35, false);
    cease(ctx, unit, face);
    true
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Cue {
    Beg,
    Talk,
    Credit,
}

fn cues(before: u64, elapsed: u64) -> impl Iterator<Item = Cue> {
    [(2000, Cue::Beg), (6000, Cue::Talk), (12000, Cue::Credit)]
        .into_iter()
        .filter_map(move |(at, cue)| (before < at && at <= elapsed).then_some(cue))
}

pub(super) fn pause(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    row: &mut IgnatzEscort,
    delta: u64,
) -> Pause {
    if row.next != SURRENDERED {
        return Pause::Walking;
    }
    let before = row.elapsed_ms;
    row.elapsed_ms += delta;
    for cue in cues(before, row.elapsed_ms) {
        let (emote, text) = match cue {
            Cue::Beg => {
                dismiss(ctx, unit.guid);
                (20, 1743)
            }
            Cue::Talk => (1, 1744),
            Cue::Credit => {
                quest::group_event_happened(ctx, row.player, unit, QUEST);
                let _ = mobility::force_despawn(ctx, unit.guid, 1000);
                // Two seconds after despawn, without changing the normal respawn delay.
                let spawns = ctx.db.game_creature_spawn();
                if let Some(mut spawn) = spawns.guid().find(unit.guid) {
                    spawn.respawn_at = time::now(ctx) + TimeDuration::from_micros(3_000_000);
                    spawns.guid().update(spawn);
                }
                return Pause::Finished;
            }
        };
        if let Some(speaker) = ctx.db.game_world_entity().guid().find(unit.guid) {
            let _ = super::rest::play_emote(ctx, speaker, emote, 0);
        }
        dialogue::say_by_guid(ctx, unit.guid, text);
    }
    Pause::Wait(1000 - row.elapsed_ms % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_slims_friend_recasts_poison_proc_on_reset() {
        assert_eq!(reset_spell(4971), Some(3616));
        assert_eq!(reset_spell(ENTRY), None);
        assert_eq!(reset_spell(MIKHAIL), None);
    }

    #[test]
    fn mikhail_searches_strictly_inside_twenty_yards_between_surfaces() {
        assert_eq!(surface_distance(21. * 21., 0.5, 1.), Some(19.5));
        assert_eq!(surface_distance(21.5 * 21.5, 0.5, 1.), None);
        assert_eq!(surface_distance(1., 0.5, 1.), Some(0.));
    }

    #[test]
    fn mikhail_gives_the_quest_but_only_tapoke_walks_it() {
        assert!(route(MIKHAIL, QUEST).is_none());
        assert!(route(ENTRY, 1248).is_none());
        let (path, faction) = route(ENTRY, QUEST).unwrap();
        assert_eq!(faction, 0);
        assert_eq!(path[3], ((-3795.98, -836.212, 10.0776), 0));
        assert!(!running(ENTRY, 3));
        assert!(running(ENTRY, 4));
        assert!(running(ENTRY, 9));
        assert_eq!(path.len(), usize::from(GATE) + 1);
        assert!(!running(ENTRY, SURRENDERED));
    }

    #[test]
    fn surrender_uses_strict_pre_hit_health_and_overkill() {
        assert!(!yields(21, 100, 2));
        assert!(!yields(20, 100, 20));
        assert!(yields(20, 100, 21));
        assert!(yields(20, 101, 1));
        assert!(yields(19, 100, 1));
        assert!(!yields(u32::MAX, u32::MAX, 1));
    }

    #[test]
    fn surrender_credits_once_after_both_lines_even_on_a_late_tick() {
        use Cue::*;
        assert_eq!(cues(0, 1999).next(), None);
        assert_eq!(cues(1999, 2000).collect::<Vec<_>>(), [Beg]);
        assert_eq!(cues(2000, 11999).collect::<Vec<_>>(), [Talk]);
        assert_eq!(cues(11999, 12000).collect::<Vec<_>>(), [Credit]);
        assert_eq!(cues(12000, 13000).next(), None);
        assert_eq!(cues(0, 13000).collect::<Vec<_>>(), [Beg, Talk, Credit]);
    }
}
