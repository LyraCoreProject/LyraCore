//! vmangos d9173eca ungoro_crater.cpp, Simone and Precious.
use super::{
    cleaner, despawn_creature_entity,
    eventai::{
        mobility::{game_creature_ai_summon_origin, schedule_despawn, SummonDespawn},
        movement::apply_relay_idle,
        RelayFlagOperation, RelayForcedMovement, RelayMovement,
    },
    hunter_pet::CLASS_HUNTER,
    place_temporary_summon,
    presentation::apply_relay_npc_flags,
    rest::play_emote,
    solenor, SummonLocation, TickScope,
};
use crate::{
    combat, game_creature_spawn, game_threat, game_world_entity, helpers::in_same_partition, quest,
    time, world, WorldEntity,
};
use lyracore_protocol::messages::vanilla::Emote;
use lyracore_shared::{constants::npc_flags::GOSSIP, guid};
use spacetimedb::{table, ReducerContext, Table, TimeDuration};

pub(crate) const ENTRY: u32 = 14527;
const PRECIOUS: u32 = 14528;
const DEMON: u32 = 14533;
const DEVOURER: u32 = 14538;
const STAVE: u32 = 7636;
/// Reset gives Simone this respawn delay, and the demon's death replaces it.
const REVEALED_SECS: u32 = 35 * 60;
const DEMON_KILLED_SECS: i64 = 3 * 60 * 60;
const DEMON_DISMISSED_SECS: i64 = 15 * 60;
const DEMON_LIFETIME_MS: u64 = 20 * 60 * 1000;

#[table(
    accessor = game_simone_reveal,
    name = "volatile_game_simone_reveal",
    index(accessor = by_start, btree(columns = [started_ms])),
)]
pub struct SimoneReveal {
    #[primary_key]
    pub actor: u64,
    pub instance_id: u64,
    pub player: u64,
    pub started_ms: u64,
    pub shouted: bool,
}
crate::outside_table_catalog!(game_simone_reveal);

#[table(accessor = game_simone_pair, name = "volatile_game_simone_pair")]
pub struct SimonePair {
    #[primary_key]
    pub demon: u64,
    #[unique]
    pub precious: u64,
}
crate::outside_table_catalog!(game_simone_pair);

/// The challenge that npc_simone_seductressAI judges: one Hunter, alone. The row and the pair
/// outlive the demon until `judge` finds Precious the Devourer out of combat.
#[table(accessor = game_simone_demon, name = "volatile_game_simone_demon")]
pub struct SimoneDemon {
    #[primary_key]
    pub demon: u64,
    pub instance_id: u64,
    pub hunter: u64,
    pub expires_ms: u64,
    /// When the threat list of Precious the Devourer is read next.
    pub check_ms: u64,
}
crate::outside_table_catalog!(game_simone_demon);

pub(crate) fn stave_challenge(
    ctx: &ReducerContext,
    npc: &WorldEntity,
    player: u64,
) -> Option<&'static str> {
    challenge(
        npc.entry,
        npc.npc_flags,
        quest::quest_is_incomplete(ctx, player, STAVE),
    )
}

fn challenge(entry: u32, flags: u32, incomplete: bool) -> Option<&'static str> {
    (matches!(entry, ENTRY | super::artorius::FRANKLIN) && flags & GOSSIP != 0 && incomplete)
        .then_some("Show me your real face, demon.")
}

pub(crate) fn begin(ctx: &ReducerContext, npc: WorldEntity, player: u64) {
    if stave_challenge(ctx, &npc, player).is_none()
        || ctx.db.game_simone_reveal().actor().find(npc.guid).is_some()
    {
        return;
    }
    let _ = apply_relay_idle(
        ctx,
        npc.guid,
        RelayMovement::Stationary,
        RelayForcedMovement::Inherit,
    );
    let _ = apply_relay_npc_flags(ctx, npc.guid, npc.npc_flags, RelayFlagOperation::Remove);
    ctx.db.game_simone_reveal().insert(SimoneReveal {
        actor: npc.guid,
        instance_id: npc.instance_id,
        player,
        started_ms: time::now_ms(ctx),
        shouted: false,
    });
    let _ = play_emote(ctx, npc, Emote::OneshotLaugh.as_int(), 0);
}

impl SimoneReveal {
    fn advance(&mut self, now: u64) -> (bool, bool) {
        let elapsed = now.saturating_sub(self.started_ms);
        let shout = !self.shouted && elapsed >= 5000;
        self.shouted |= shout;
        (shout, elapsed > 10000)
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    judge(ctx, scope);
    let rows = ctx.db.game_simone_reveal();
    let now = time::now_ms(ctx);
    let due: Vec<_> = rows
        .by_start()
        .filter(..=now.saturating_sub(5000))
        .filter(|r| scope.owns(r.actor, r.instance_id))
        .collect();
    for mut row in due {
        let (shout, transform) = row.advance(now);
        if !shout && !transform {
            continue;
        }
        let entities = ctx.db.game_world_entity();
        let Some(npc) = entities
            .guid()
            .find(row.actor)
            .filter(|u| u.entry == ENTRY && !u.dead)
        else {
            rows.actor().delete(row.actor);
            continue;
        };
        if shout {
            let _ = play_emote(ctx, npc, Emote::OneshotShout.as_int(), 0);
        }
        if !transform {
            rows.actor().update(row);
            continue;
        }
        rows.actor().delete(row.actor);
        let Some(npc) = entities.guid().find(row.actor) else {
            continue;
        };
        if entities
            .guid()
            .find(row.player)
            .is_some_and(|p| in_same_partition(&p, npc.map_id, npc.instance_id))
        {
            reveal(ctx, &npc);
        }
    }
}

fn summon(ctx: &ReducerContext, owner: &WorldEntity, at: &WorldEntity, entry: u32) -> Option<u64> {
    let at = world::position(ctx, at);
    place_temporary_summon(
        ctx,
        owner,
        entry,
        SummonLocation {
            x: at.x,
            y: at.y,
            z: at.z,
            orientation: 0.,
            lifetime_ms: 0,
            despawn: SummonDespawn::WithCorpse,
        },
    )
    .ok()
}

fn link(ctx: &ReducerContext, owner: &WorldEntity, demon: u64, at: &WorldEntity) {
    if let Some(precious) = summon(ctx, owner, at, DEVOURER) {
        ctx.db
            .game_simone_pair()
            .insert(SimonePair { demon, precious });
    }
}

fn reveal(ctx: &ReducerContext, npc: &WorldEntity) {
    let Some(demon) = summon(ctx, npc, npc, DEMON) else {
        return;
    };
    ctx.db.game_simone_demon().insert(SimoneDemon {
        demon,
        instance_id: npc.instance_id,
        hunter: 0,
        expires_ms: time::now_ms(ctx) + DEMON_LIFETIME_MS,
        check_ms: 0,
    });
    let at = world::position(ctx, npc);
    let radius = combat::reach::bounding_radius(ctx, npc);
    let precious = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(PRECIOUS)
        .filter(|u| !u.dead && in_same_partition(u, npc.map_id, npc.instance_id))
        .map(|u| {
            let distance = at.dist_sq(&world::position(ctx, &u)).sqrt()
                - radius
                - combat::reach::bounding_radius(ctx, &u);
            (distance, u)
        })
        .filter(|(distance, _)| *distance < 100.)
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.guid.cmp(&b.1.guid)));
    let _ = schedule_despawn(ctx, npc.guid, 0, REVEALED_SECS);
    if let Some((_, pet)) = precious {
        link(ctx, npc, demon, &pet);
        despawn_creature_entity(ctx, pet.guid);
    }
}

/// npc_simone_seductressAI::JustDied.
pub(super) fn died(ctx: &ReducerContext, entry: u32, demon: u64) {
    if entry == DEMON {
        return_simone(ctx, demon, DEMON_KILLED_SECS);
    }
}

/// Sets when the Simone that `demon` stands in for returns, unless she already has.
fn return_simone(ctx: &ReducerContext, demon: u64, secs: i64) {
    let spawns = ctx.db.game_creature_spawn();
    let simone = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(demon)
        .and_then(|origin| spawns.guid().find(origin.summoner_guid))
        .filter(|spawn| {
            spawn.entry == ENTRY && ctx.db.game_world_entity().guid().find(spawn.guid).is_none()
        });
    if let Some(mut simone) = simone {
        simone.respawn_at = time::now(ctx) + TimeDuration::from_micros(secs * 1_000_000);
        spawns.guid().update(simone);
    }
}

fn precious_of(ctx: &ReducerContext, demon: u64) -> Option<u64> {
    let pair = ctx.db.game_simone_pair().demon().find(demon)?;
    let precious = ctx.db.game_world_entity().guid().find(pair.precious)?;
    (precious.entry == DEVOURER).then_some(precious.guid)
}

/// DemonDespawn. `interfered` calls The Cleaner.
fn dismiss(ctx: &ReducerContext, demon: &WorldEntity, interfered: bool) {
    return_simone(ctx, demon.guid, DEMON_DISMISSED_SECS);
    let precious = precious_of(ctx, demon.guid);
    if interfered {
        let hated: Vec<_> = precious.into_iter().chain([demon.guid]).collect();
        cleaner::call(ctx, demon, &hated);
    }
    if let Some(guid) = precious {
        despawn_creature_entity(ctx, guid);
    }
    despawn_creature_entity(ctx, demon.guid);
}

/// npc_simone_seductressAI::Aggro.
fn challenged(ctx: &ReducerContext, demon: u64, target: u64) {
    if guid::low(demon) >> 24 != u64::from(DEMON) {
        return;
    }
    let rows = ctx.db.game_simone_demon();
    let units = ctx.db.game_world_entity();
    let (Some(mut row), Some(unit), Some(who)) = (
        rows.demon().find(demon),
        units.guid().find(demon),
        units.guid().find(target),
    ) else {
        return;
    };
    if who.class() == CLASS_HUNTER && (row.hunter == 0 || row.hunter == target) {
        if row.hunter == 0 {
            row.check_ms = time::now_ms(ctx) + 5000;
        }
        row.hunter = target;
        rows.demon().update(row);
    } else {
        dismiss(ctx, &unit, true);
    }
}

/// npc_simone_seductressAI::UpdateAI.
fn judge(ctx: &ReducerContext, scope: &TickScope) {
    let rows = ctx.db.game_simone_demon();
    let now = time::now_ms(ctx);
    let units = ctx.db.game_world_entity();
    let enemies = |creature: u64| ctx.db.game_threat().by_creature().filter(creature).count();
    for mut row in rows
        .iter()
        .filter(|r| scope.owns(r.demon, r.instance_id))
        .collect::<Vec<_>>()
    {
        let Some(demon) = units
            .guid()
            .find(row.demon)
            .filter(|u| u.entry == DEMON && !u.dead)
        else {
            // npc_precious_the_devourerAI::EnterEvadeMode: with Simone dead, she goes too.
            let precious = precious_of(ctx, row.demon)
                .filter(|&guid| units.guid().find(guid).is_some_and(|unit| !unit.dead));
            if precious.is_some_and(|guid| combat::is_engaged(ctx, guid)) {
                continue;
            }
            if let Some(guid) = precious {
                despawn_creature_entity(ctx, guid);
            }
            ctx.db.game_simone_pair().demon().delete(row.demon);
            rows.demon().delete(row.demon);
            continue;
        };
        if now >= row.expires_ms && !demon.in_combat() {
            dismiss(ctx, &demon, false);
            continue;
        }
        let Some(victim) = units.guid().find(demon.target_guid).filter(|u| !u.dead) else {
            continue;
        };
        if !solenor::allowed(row.hunter, victim.guid, victim.class(), enemies(demon.guid)) {
            dismiss(ctx, &demon, true);
        } else if now >= row.check_ms {
            if precious_of(ctx, demon.guid).is_some_and(|guid| enemies(guid) > 1) {
                dismiss(ctx, &demon, true);
                continue;
            }
            row.check_ms = now + 2000;
            rows.demon().update(row);
        }
    }
}

pub(super) fn forget(ctx: &ReducerContext, actor: u64) {
    match guid::low(actor) >> 24 {
        id if id == u64::from(ENTRY) => {
            ctx.db.game_simone_reveal().actor().delete(actor);
        }
        id if id == u64::from(DEVOURER) => {
            ctx.db.game_simone_pair().precious().delete(actor);
        }
        _ => {}
    }
}

#[derive(Debug, PartialEq)]
enum Home {
    Keep,
    Replace(Option<u64>),
}

fn replacement(pet: Option<&WorldEntity>) -> Home {
    match pet {
        Some(p) if !p.dead => Home::Keep,
        dead => Home::Replace(dead.map(|p| p.guid)),
    }
}

pub(super) fn reached_home(ctx: &ReducerContext, actor: u64) {
    if guid::low(actor) >> 24 != u64::from(DEMON) {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let Some(demon) = entities
        .guid()
        .find(actor)
        .filter(|u| !u.dead && u.entry == DEMON)
    else {
        return;
    };
    // Reset forgets the Hunter, so another one can try.
    let demons = ctx.db.game_simone_demon();
    if let Some(mut row) = demons.demon().find(actor) {
        row.hunter = 0;
        demons.demon().update(row);
    }
    let pairs = ctx.db.game_simone_pair();
    let pet = pairs
        .demon()
        .find(actor)
        .and_then(|pair| entities.guid().find(pair.precious))
        .filter(|p| p.entry == DEVOURER && in_same_partition(p, demon.map_id, demon.instance_id));
    if let Home::Replace(corpse) = replacement(pet.as_ref()) {
        pairs.demon().delete(actor);
        if let Some(guid) = corpse {
            despawn_creature_entity(ctx, guid);
        }
        link(ctx, &demon, actor, &demon);
    }
}

fn respond(
    partner: &WorldEntity,
    target: Option<u64>,
    attack: impl FnOnce(u64, u64),
    extend: impl FnOnce(u64),
) {
    if partner.dead {
        return;
    }
    match (partner.entry, target) {
        (DEMON, Some(who)) => attack(partner.guid, who),
        (DEMON | DEVOURER, None) => extend(partner.guid),
        _ => {}
    }
}

fn notify(ctx: &ReducerContext, actor: u64, target: Option<u64>) {
    // Both DamageTaken callbacks extend the other creature's leash.
    // Only pulling Precious makes the partner attack.
    let pairs = ctx.db.game_simone_pair();
    let partner = match guid::creature_entry(actor) {
        DEVOURER => pairs.precious().find(actor).map(|pair| pair.demon),
        DEMON if target.is_none() => pairs.demon().find(actor).map(|pair| pair.precious),
        _ => return,
    };
    if let Some(unit) = partner.and_then(|guid| ctx.db.game_world_entity().guid().find(guid)) {
        respond(
            &unit,
            target,
            |guid, who| {
                let _ = combat::apply_start_attack(ctx, guid, who);
            },
            |guid| combat::refresh_leash(ctx, guid),
        );
    }
}

crate::game_hook!(on_aggro, fn precious_aggro(ctx, payload) {
    notify(ctx, payload.creature_guid, Some(payload.target_guid));
    challenged(ctx, payload.creature_guid, payload.target_guid);
});

crate::game_hook!(on_damage_taken, fn precious_damaged(ctx, payload) {
    notify(ctx, payload.target_guid, None);
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn franklin_and_simone_offer_the_challenge_only_while_stave_is_incomplete() {
        for entry in [14529, 14527] {
            assert_eq!(
                challenge(entry, GOSSIP, true),
                Some("Show me your real face, demon.")
            );
            assert_eq!(challenge(entry, GOSSIP, false), None);
            assert_eq!(challenge(entry, 0, true), None);
        }
        assert_eq!(challenge(14534, GOSSIP, true), None);
    }

    #[test]
    fn simone_shouts_once_at_five_seconds_and_reveals_strictly_after_ten() {
        let mut row = SimoneReveal {
            actor: 1,
            instance_id: 0,
            player: 2,
            started_ms: 100,
            shouted: false,
        };
        assert_eq!(row.advance(5099), (false, false));
        assert_eq!(row.advance(5100), (true, false));
        assert_eq!(row.advance(10100), (false, false));
        assert_eq!(row.advance(10101), (false, true));
    }

    #[test]
    fn precious_pull_and_damage_reach_only_living_simone() {
        let mut demon = WorldEntity::blank(42, 0, 0, [0.; 4]);
        demon.entry = DEMON;
        let mut attacks = vec![];
        let mut extensions = vec![];
        for dead in [false, true] {
            demon.dead = dead;
            for target in [Some(7), None] {
                respond(
                    &demon,
                    target,
                    |a, b| attacks.push((a, b)),
                    |a| extensions.push(a),
                );
            }
        }
        assert_eq!(attacks, [(42, 7)]);
        assert_eq!(extensions, [42]);
    }

    #[test]
    fn damaging_simone_also_extends_living_precious_but_does_not_start_an_attack() {
        let mut precious = WorldEntity::blank(33, 0, 0, [0.; 4]);
        precious.entry = DEVOURER;
        let mut extensions = vec![];
        for dead in [false, true] {
            precious.dead = dead;
            for target in [Some(7), None] {
                respond(
                    &precious,
                    target,
                    |_, _| panic!(),
                    |guid| extensions.push(guid),
                );
            }
        }
        assert_eq!(extensions, [33]);
    }

    #[test]
    fn homecoming_keeps_living_precious_and_removes_the_corpse_before_replacement() {
        let mut pet = WorldEntity::blank(33, 0, 0, [0.; 4]);
        pet.entry = DEVOURER;
        assert_eq!(replacement(Some(&pet)), Home::Keep);
        pet.dead = true;
        assert_eq!(replacement(Some(&pet)), Home::Replace(Some(33)));
        assert_eq!(replacement(None), Home::Replace(None));
    }
}
