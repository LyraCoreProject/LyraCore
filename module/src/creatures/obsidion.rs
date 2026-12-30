//! Rise, Obsidion! (searing_gorge.cpp). The event belongs to Obsidion,
//! including the original party and the single summon that changes identity.
use super::{
    eventai::{
        mobility::{self, SummonDespawn},
        RelayFlagOperation::{Add, Remove},
    },
    presentation::{apply_relay_stand_state, apply_relay_unit_flags},
    SummonLocation, TickScope,
};
use crate::{
    combat, encounter::dungeons::dialogue::say_by_guid, game_world_entity,
    helpers::in_same_partition, quest, time, world, WorldEntity,
};
use lyracore_shared::constants::unit_flags::IMMUNE_TO_PLAYER;
use spacetimedb::{table, ReducerContext, Table};

pub(crate) const ARCHAEOLOGIST: u32 = 8417;
pub(crate) const QUEST: u32 = 3566;
pub(super) const OBSIDION: u32 = 8400;
pub(super) const LATHORIC: u32 = 8391;
const DORIUS: u32 = 8421;

#[table(
    accessor = game_obsidion_event,
    name = "volatile_game_obsidion_event",
    index(accessor = by_last_tick, btree(columns = [last_ms])),
)]
pub struct ObsidionEvent {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub summon: u64,
    pub players: Vec<u64>,
    pub last_ms: u64,
    pub remaining_ms: u64,
    pub next_text: u32,
}
crate::outside_table_catalog!(game_obsidion_event);

pub(crate) fn nearby(ctx: &ReducerContext, giver: &WorldEntity) -> Option<WorldEntity> {
    let at = world::position(ctx, giver);
    let radius = combat::reach::bounding_radius(ctx, giver);
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(OBSIDION)
        .filter(|u| !u.dead && in_same_partition(u, giver.map_id, giver.instance_id))
        .map(|u| {
            let yards = at.dist_sq(&world::position(ctx, &u)).sqrt()
                - radius
                - combat::reach::bounding_radius(ctx, &u);
            (yards, u)
        })
        .filter(|(yards, _)| *yards < 166.)
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.guid.cmp(&b.1.guid)))
        .map(|(_, u)| u)
}

pub(crate) fn accept(ctx: &ReducerContext, giver: u64, player: u64) {
    let entities = ctx.db.game_world_entity();
    let Some(boss) = entities.guid().find(giver).and_then(|u| nearby(ctx, &u)) else {
        return;
    };
    let events = ctx.db.game_obsidion_event();
    if running(ctx, boss.guid) {
        return;
    }
    let mut players = vec![player];
    if let Some(group) = quest::script_group(ctx, player) {
        players.extend(
            group
                .into_iter()
                .filter(|&guid| guid != player && entities.guid().find(guid).is_some()),
        );
    }
    let location = SummonLocation {
        x: -6460.25,
        y: -1244.86,
        z: 180.36,
        orientation: 3.04,
        lifetime_ms: 180_000,
        despawn: SummonDespawn::TimedOrDead,
    };
    let summon =
        super::place_temporary_summon(ctx, &boss, DORIUS, location).unwrap_or_else(|error| {
            spacetimedb::log::warn!("Obsidion could not summon Dorius: {error}");
            0
        });
    events.insert(ObsidionEvent {
        creature_guid: boss.guid,
        instance_id: boss.instance_id,
        summon,
        players,
        last_ms: time::now_ms(ctx),
        remaining_ms: 5000,
        next_text: 4393,
    });
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    let events = ctx.db.game_obsidion_event();
    if let Some(row) = events.creature_guid().find(guid) {
        events.creature_guid().delete(guid);
        if row.summon != 0 && ctx.db.game_world_entity().guid().find(row.summon).is_some() {
            super::despawn_creature_entity(ctx, row.summon);
        }
    }
}

pub(super) fn reset(ctx: &ReducerContext, guid: u64) {
    forget(ctx, guid);
    let _ = apply_relay_stand_state(ctx, guid, 7);
    let _ = apply_relay_unit_flags(ctx, guid, IMMUNE_TO_PLAYER, Add);
}

pub(super) fn aggro(ctx: &ReducerContext, guid: u64) {
    let _ = apply_relay_unit_flags(ctx, guid, IMMUNE_TO_PLAYER, Remove);
}

pub(super) fn lathoric_left(ctx: &ReducerContext, owner: &WorldEntity, summon: u64) {
    let events = ctx.db.game_obsidion_event();
    if events
        .creature_guid()
        .find(owner.guid)
        .is_some_and(|row| row.summon == summon)
        && (owner.dead || !combat::is_engaged(ctx, owner.guid))
    {
        // The summon is already being removed.
        events.creature_guid().delete(owner.guid);
        if !owner.dead {
            reset(ctx, owner.guid);
        }
    }
}

impl ObsidionEvent {
    fn target(&self, present: impl FnMut(&u64) -> bool) -> Option<u64> {
        if self.next_text != 4392 {
            return None;
        }
        self.players.iter().copied().find(present)
    }

    fn awaken(&self, ctx: &ReducerContext, boss: &WorldEntity) {
        let entities = ctx.db.game_world_entity();
        let Some(player) = self.target(|&p| {
            entities.guid().find(p).is_some_and(|u| {
                u.is_player() && in_same_partition(&u, boss.map_id, boss.instance_id)
            })
        }) else {
            return;
        };
        let _ = apply_relay_stand_state(ctx, boss.guid, 0);
        aggro(ctx, boss.guid);
        combat::arm_creature_engagement(ctx, boss.guid, player, false);
        if entities
            .guid()
            .find(self.summon)
            .is_some_and(|u| !u.dead && u.entry == LATHORIC)
        {
            aggro(ctx, self.summon);
            combat::arm_creature_engagement(ctx, self.summon, player, false);
        }
    }

    fn advance(&mut self, now: u64, fighting: bool) -> Option<u32> {
        let diff = now.saturating_sub(self.last_ms);
        self.last_ms = now;
        if fighting || self.next_text == 0 {
            return None;
        }
        if self.remaining_ms >= diff {
            self.remaining_ms -= diff;
            return None;
        }
        let text = self.next_text;
        self.next_text = match text {
            4398 => 4391,
            4392 => 0,
            _ => text + 1,
        };
        self.remaining_ms = 6000;
        Some(text)
    }
}

pub(crate) fn holds_attacks(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    unit.entry == OBSIDION && !running(ctx, unit.guid)
}

fn running(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_obsidion_event()
        .creature_guid()
        .find(guid)
        .is_some()
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let events = ctx.db.game_obsidion_event();
    let due: Vec<_> = events
        .by_last_tick()
        .filter(..now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    let entities = ctx.db.game_world_entity();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(boss) = entities
            .guid()
            .find(guid)
            .filter(|u| u.entry == OBSIDION && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        if boss.dead {
            // Keep the summon until reset or despawn, even if it is still fighting.
            row.last_ms = u64::MAX;
            events.creature_guid().update(row);
            continue;
        }
        let fighting = combat::is_engaged(ctx, guid);
        if !fighting
            && row.next_text == 4391
            && entities
                .guid()
                .find(row.summon)
                .is_some_and(|u| u.entry == DORIUS && !u.dead)
        {
            if let Err(error) = mobility::script_update_entry(ctx, row.summon, LATHORIC) {
                spacetimedb::log::warn!("Dorius could not become Lathoric: {error}");
            }
        }
        if let Some(text) = row.advance(now, fighting) {
            say_by_guid(ctx, row.summon, text);
        }
        // UpdateAI checks the *next* line. Retry until combat starts or 4392 is spoken.
        if !fighting {
            row.awaken(ctx, &boss);
        }
        if row.next_text == 0 {
            // Nobody returned. Lathoric's despawn will reset the encounter.
            row.last_ms = u64::MAX;
        }
        events.creature_guid().update(row);
    }
}

#[test]
fn obsidion_reveals_lathoric_before_choosing_the_first_present_party_member() {
    let mut event = ObsidionEvent {
        creature_guid: 1,
        instance_id: 0,
        summon: 2,
        players: vec![8, 3, 5],
        last_ms: 0,
        remaining_ms: 5000,
        next_text: 4393,
    };
    let mut now = 5000;
    for text in [4393, 4394, 4395, 4396, 4397, 4398, 4391] {
        assert_eq!(event.advance(now, false), None);
        assert_eq!(event.next_text, text);
        assert_eq!(event.target(|_| true), None);
        assert_eq!(event.advance(now + 1, false), Some(text));
        now += 6001;
    }
    assert_eq!(event.target(|_| true), Some(8));
    assert_eq!(event.target(|&p| p != 8), Some(3));
    assert_eq!(event.target(|_| false), None);
    assert_eq!(event.advance(now + 20_000, true), None);
    assert_eq!(event.advance(now + 26_000, false), None);
    assert_eq!(event.advance(now + 26_001, false), Some(4392));
    assert_eq!(event.target(|_| true), None);
    assert_eq!(event.advance(now + 40_000, false), None);
}
