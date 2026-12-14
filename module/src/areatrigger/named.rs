//! Script names select handlers. Multi-trigger scripts also inspect the source id.
pub(super) use lyracore_shared::map_scripts::trigger_handler as handler;

#[test]
fn ring_of_law_is_bound_by_name_and_empty_names_do_not_run_scripts() {
    assert_eq!(handler("at_ring_of_law", 77), 1526);
    assert_eq!(handler("", 1526), 0);
    assert_eq!(handler("at_naxxramas", 4115), 4115);
}
pub(crate) mod affray;
pub(crate) mod blackrock;
mod naxxramas;
pub(crate) mod temple;
pub(crate) mod timed;
use spacetimedb::ReducerContext;

use crate::config::GameAreaTrigger;
use crate::creatures::eventai::mobility::SummonDespawn;
use crate::creatures::{eventai, place_temporary_summon, SummonLocation};
use crate::quest::{
    character_quest_row, game_quest_template, quest_is_complete, quest_is_incomplete,
};
use crate::{game_creature_ai_summon_expiry, game_gameobject, game_world_entity, WorldEntity};

// TriggerOrphanSpell in world/areatrigger_scripts.cpp. These six quests have
// no areatrigger_involvedrelation, so the companion check owns their credit.
pub(super) const CHILDRENS_WEEK: [(u32, u32, u32); 6] = [
    (3546, 14305, 1479),
    (3547, 14444, 1800),
    (3548, 14305, 1558),
    (3549, 14444, 911),
    (3550, 14444, 910),
    (3552, 14305, 1687),
];

struct Entrant<'a> {
    ctx: &'a ReducerContext,
    player: &'a WorldEntity,
}

impl Entrant<'_> {
    // Player::RewardQuest leaves only non-repeatable quests at COMPLETE.
    fn complete(&self, quest: u32) -> bool {
        character_quest_row(self.ctx, self.player.guid, quest).is_some_and(|q| {
            if q.rewarded {
                self.ctx
                    .db
                    .game_quest_template()
                    .entry()
                    .find(quest)
                    .is_some_and(|template| !template.repeatable)
            } else {
                q.is_active() && quest_is_complete(self.ctx, &q)
            }
        })
    }

    fn rewarded(&self, quest: u32) -> bool {
        character_quest_row(self.ctx, self.player.guid, quest).is_some_and(|q| q.rewarded)
    }

    fn creature(&self, entry: u32, range: Option<f32>) -> Option<WorldEntity> {
        self.nearest_to(self.player, entry, range)
    }

    fn nearest_to(
        &self,
        origin: &WorldEntity,
        entry: u32,
        range: Option<f32>,
    ) -> Option<WorldEntity> {
        let ctx = self.ctx;
        let center = crate::world::position(ctx, origin);
        let size = crate::combat::reach::bounding_radius(ctx, origin);
        ctx.db
            .game_world_entity()
            .by_entry()
            .filter(entry)
            .filter(|unit| {
                !unit.dead
                    && unit.health > 0
                    && !unit.is_player()
                    && !crate::creatures::pet_power::is_character_pet(unit)
                    && crate::helpers::in_same_partition(unit, origin.map_id, origin.instance_id)
            })
            .filter_map(|unit| {
                let distance = center.dist_sq(&crate::world::position(ctx, &unit)).sqrt()
                    - size
                    - crate::combat::reach::bounding_radius(ctx, &unit);
                range
                    .is_none_or(|limit| distance < limit)
                    .then_some((distance, unit))
            })
            .min_by(|(a, left), (b, right)| a.total_cmp(b).then_with(|| left.guid.cmp(&right.guid)))
            .map(|(_, unit)| unit)
    }

    fn summon(
        &self,
        entry: u32,
        pose: [f32; 4],
        lifetime_ms: u32,
        despawn: SummonDespawn,
    ) -> Option<u64> {
        self.summon_from(self.player, entry, pose, lifetime_ms, despawn)
    }

    fn summon_from(
        &self,
        summoner: &WorldEntity,
        entry: u32,
        [x, y, z, orientation]: [f32; 4],
        lifetime_ms: u32,
        despawn: SummonDespawn,
    ) -> Option<u64> {
        match place_temporary_summon(
            self.ctx,
            summoner,
            entry,
            SummonLocation {
                x,
                y,
                z,
                orientation,
                lifetime_ms,
                despawn,
            },
        ) {
            Ok(guid) => Some(guid),
            Err(error) => {
                spacetimedb::log::warn!("area trigger summon {entry}: {error}");
                None
            }
        }
    }

    fn huldar_miran(&self) -> bool {
        let Some(huldar) = self.creature(2057, Some(60.0)) else {
            return false;
        };
        let Some(miran) = self.creature(crate::creatures::miran::ENTRY, Some(60.0)) else {
            return false;
        };
        if crate::creatures::miran::escorting(self.ctx, miran.guid) {
            return false;
        }
        if ambush_in_progress(&huldar, &miran) {
            return true;
        }
        let Some(saean) = self.creature(1380, Some(60.0)) else {
            return true;
        };
        // Saean stays hostile until respawn, even if another visitor already drew the ambushers.
        let _ =
            crate::creatures::presentation::apply_relay_faction(self.ctx, saean.guid, 54, false);
        if self.nearest_to(&saean, 1981, Some(100.0)).is_some() {
            return false;
        }
        for pose in [
            [-5759.852, -3441.279, 305.573_2, 2.174_024],
            [-5757.63, -3437.681, 304.265_1, 2.610_265],
        ] {
            self.summon_from(&saean, 1981, pose, 25_000, SummonDespawn::TimedOrDead);
        }
        crate::combat::arm_creature_engagement(self.ctx, saean.guid, miran.guid, true);
        true
    }

    fn sentry_point(&self) -> bool {
        // One second to arrive, two to salute, a minute waiting and two to leave.
        use timed::VISIT_MS;
        const WAIT_AND_DEPART_MS: u32 = 62_000;
        let ctx = self.ctx;
        if timed::replacement_pending(ctx, self.player) {
            return true;
        }
        if let Some(tervosh) = self.creature(4967, Some(15.0)) {
            let timers = ctx.db.game_creature_ai_summon_expiry();
            let Some(mut timer) = timers.creature_guid().find(tervosh.guid) else {
                return true;
            };
            if timer.despawn != SummonDespawn::Timed || timer.lifetime_ms != VISIT_MS {
                return true;
            }
            let now = crate::time::now_ms(ctx);
            let remaining = u64::from(timer.remaining_ms)
                .saturating_sub(now.saturating_sub(timer.last_checked_ms));
            if remaining > 2_000 {
                if remaining < u64::from(WAIT_AND_DEPART_MS) {
                    timer.remaining_ms = WAIT_AND_DEPART_MS;
                    timer.last_checked_ms = now;
                    timers.scheduled_id().update(timer);
                }
                return true;
            }
            timed::replace_after_departure(ctx, self.player);
            return true;
        }
        timed::start_visit(
            ctx,
            self.player.guid,
            self.player.map_id,
            self.player.instance_id,
        )
    }

    fn twilight_grove(&self) {
        let ctx = self.ctx;
        let corrupter = self.creature(15625, Some(350.0)).or_else(|| {
            let guid = self.summon(
                15625,
                [-10335.9, -489.051, 50.6233, 2.59373],
                0,
                SummonDespawn::WithCorpse,
            )?;
            ctx.db.game_world_entity().guid().find(guid)
        });
        if let (Some(sender), Some(character)) = (
            corrupter,
            crate::helpers::character_by_guid(ctx, self.player.guid),
        ) {
            let _ = crate::chat::apply_send_chat_to(
                ctx,
                sender,
                self.player.guid,
                lyracore_shared::chat::broadcast_chat::CREATURE_WHISPER,
                0,
                format!("Come, {}. See what the Nightmare brings...", character.name),
            );
        }
    }

    fn reveal_chest(&self, entry: u32) {
        let ctx = self.ctx;
        let player = self.player;
        let center = crate::world::position(ctx, player);
        let limit = 100.0 + 0.389 + crate::combat::reach::bounding_radius(ctx, player);
        let nearest = ctx
            .db
            .game_gameobject()
            .by_template_scope()
            .filter((entry, player.map_id, player.instance_id))
            .filter_map(|object| {
                let distance = (center.x - object.x).powi(2)
                    + (center.y - object.y).powi(2)
                    + (center.z - object.z).powi(2);
                (distance < limit * limit).then_some((distance, object))
            })
            .min_by(|(a, left), (b, right)| {
                a.total_cmp(b).then_with(|| left.guid.cmp(&right.guid))
            });
        if let Some((_, mut object)) = nearest {
            if object.despawned && object.respawn_at_micros == 0 {
                object.despawned = false;
                object.update(ctx);
            }
        }
    }

    fn zumrah(&self) -> bool {
        let Some(doctor) = self.creature(7271, Some(30.0)) else {
            return false;
        };
        // The faction change is also the encounter latch. Re-entry never repeats his line.
        if doctor.faction_template != 37 {
            use crate::creatures::presentation::{apply_relay_faction, apply_relay_unit_flags};
            let ctx = self.ctx;
            const IMMUNE_TO_PLAYER: u32 = 0x100;
            if apply_relay_unit_flags(
                ctx,
                doctor.guid,
                IMMUNE_TO_PLAYER,
                eventai::RelayFlagOperation::Remove,
            )
            .is_ok()
                && apply_relay_faction(ctx, doctor.guid, 37, false).is_ok()
            {
                if doctor.map_id == 209 && doctor.instance_id != 0 {
                    use crate::encounter::{
                        notify_from_eventai, EncounterBinding, EncounterSignal,
                    };
                    let _ = notify_from_eventai(
                        ctx,
                        doctor.guid,
                        EncounterBinding::ZulFarrakZumrah,
                        EncounterSignal::Begin,
                    );
                }
                // broadcast_text 3622
                let _ = crate::chat::apply_send_chat_to(
                    ctx,
                    doctor,
                    0,
                    crate::chat::CHAT_SAY,
                    0,
                    "How dare you enter my sanctum!".into(),
                );
            }
        }
        true
    }
}

pub(super) fn after_event_credit(ctx: &ReducerContext, player: &WorldEntity, trigger: u32) -> bool {
    let entrant = Entrant { ctx, player };
    match trigger {
        171 => entrant.huldar_miran(),
        1667 => entrant.sentry_point(),
        _ => false,
    }
}

pub(crate) fn darkmoon_chest(map: u32, entry: u32) -> bool {
    matches!((map, entry), (36, 180024) | (43, 180055))
}

/// A true result consumes the DB script only, as in Map::StartAreaTriggerScript.
pub(super) fn run(
    ctx: &ReducerContext,
    player: &WorldEntity,
    trigger: &GameAreaTrigger,
    handler: u32,
) -> bool {
    let entrant = Entrant { ctx, player };
    let guid = player.guid;
    if let Some(&(_, orphan, quest)) = CHILDRENS_WEEK.iter().find(|&&(id, _, _)| id == handler) {
        let accompanied =
            crate::creatures::mini_pet::current(ctx, player).is_some_and(|pet| pet.entry == orphan);
        if accompanied {
            crate::quest::event_happened(ctx, guid, quest);
        }
        return accompanied;
    }
    match handler {
        4034 | 4036
            if player.map_id == temple::TEMPLE
                && player.instance_id != 0
                && !player.dead
                && !crate::auth::is_game_master(ctx, guid) =>
        {
            crate::encounter::dungeons::temple::stomach_trigger(ctx, player, trigger.id);
        }
        3626 => crate::creatures::blackwing::enter_vael_room(ctx, player),
        4112 | 4113 | 4115 | 4156 => naxxramas::enter(&entrant, trigger.id),
        1526 if player.map_id == 230 && player.instance_id != 0 && !player.dead => {
            crate::encounter::blackrock_depths::arena::enter(ctx, player);
        }
        522 => return !affray::start(&entrant),
        962 => return entrant.zumrah(),
        4089 => {
            return crate::encounter::dungeons::scarlet_monastery::ashbringer::enter(ctx, player)
        }
        // TYPE_BRIDGE becomes DONE even when the summon fails.
        blackrock::BRIDGE_TRIGGER
            if player.map_id == blackrock::DEPTHS
                && player.instance_id != 0
                && !player.dead
                && !crate::auth::is_game_master(ctx, guid)
                && super::take_trigger_cooldown(ctx, player.instance_id, trigger.id, u32::MAX) =>
        {
            entrant.shadowforge_bridge()
        }
        2026 if player.map_id == blackrock::SPIRE
            && player.instance_id != 0
            && !player.dead
            && !crate::auth::is_game_master(ctx, guid) =>
        {
            crate::encounter::dungeons::blackrock_spire::stadium::enter(ctx, player.instance_id)
        }
        blackrock::UBRS_TRIGGER
            if player.map_id == blackrock::SPIRE
                && player.instance_id != 0
                && !player.dead
                && !crate::auth::is_game_master(ctx, guid) =>
        {
            crate::encounter::dungeons::blackrock_spire::rooms::enter(ctx, player.instance_id);
            if blackrock::holds_seal(ctx, player)
                && super::take_trigger_cooldown(ctx, player.instance_id, trigger.id, u32::MAX)
            {
                blackrock::open_dragonspine_door(ctx, player.instance_id);
            }
        }
        1447 => {
            return entrant
                .creature(8127, Some(100.0))
                .is_some_and(|boss| crate::encounter::dungeons::zulfarrak::ambush(ctx, boss))
        }
        // at_scent_larkorwi uses "previous + 60 < now", in whole seconds.
        1726..=1740 | 1766
            if !player.dead
                && !crate::auth::is_game_master(ctx, guid)
                && quest_is_incomplete(ctx, guid, 4291)
                && entrant.creature(9683, Some(25.0)).is_none()
                && super::take_trigger_cooldown(ctx, player.instance_id, trigger.id, 61) =>
        {
            entrant.summon(
                9683,
                [trigger.x, trigger.y, trigger.z, 3.3],
                120_000,
                SummonDespawn::TimedOrDead,
            );
        }
        1966 if !player.dead
            && !crate::auth::is_game_master(ctx, guid)
            && quest_is_incomplete(ctx, guid, 4740) =>
        {
            timed::murloc_camp(&entrant)
        }
        2066 if !player.dead => {
            if let Some(beast) = entrant.creature(10430, None).filter(|c| !c.in_combat()) {
                crate::combat::arm_creature_engagement(ctx, beast.guid, guid, true);
            }
        }
        3587 if player.class() == crate::creatures::hunter_pet::CLASS_HUNTER
            && entrant.complete(7632) =>
        {
            if entrant.creature(14526, Some(100.0)).is_none() {
                for (entry, pose) in [
                    (14524, [6194.55, -1176.35, 369.056, 1.1098]),
                    (14525, [6197.12, -1135.42, 366.31, 5.28025]),
                    (14526, [6245.91, -1165.98, 366.325, 2.60598]),
                ] {
                    entrant.summon(entry, pose, 600_000, SummonDespawn::Timed);
                }
            }
            return true;
        }
        3746 if entrant.complete(7938) => entrant.reveal_chest(180024),
        3766 if entrant.complete(7944) => entrant.reveal_chest(180055),
        // The Orb of Command has no areatrigger_teleport row. Resurrect before raid admission.
        3847 if player.dead
            && entrant.rewarded(7761)
            && crate::corpse::resurrectable_corpse_map(ctx, guid) == Some(469) =>
        {
            if let Some(ghost) = ctx.db.game_world_entity().guid().find(guid) {
                crate::corpse::revive_at(ctx, ghost, 50);
                #[expect(
                    clippy::approx_constant,
                    reason = "preserve the Orb of Command destination orientation"
                )]
                const ORIENTATION: f32 = 0.785398;
                super::teleport(
                    ctx,
                    guid,
                    trigger.id,
                    469,
                    [-7672.32, -1107.05, 396.651, ORIENTATION],
                );
            }
        }
        4016 if !player.dead
            && entrant.rewarded(8555)
            && character_quest_row(ctx, guid, 8733).is_none() =>
        {
            return entrant.creature(15362, Some(50.0)).is_some()
                || entrant
                    .summon(
                        15362,
                        [trigger.x, trigger.y - 15.0, trigger.z, 1.52],
                        0,
                        SummonDespawn::AtDeath,
                    )
                    .is_some();
        }
        4017 if !player.dead && quest_is_incomplete(ctx, guid, 8735) => entrant.twilight_grove(),
        // The first living non-GM visit starts the dialogue once per Instance.
        temple::TWINS_TRIGGER
            if player.map_id == temple::TEMPLE
                && player.instance_id != 0
                && !player.dead
                && !crate::auth::is_game_master(ctx, guid)
                && super::take_trigger_cooldown(ctx, player.instance_id, trigger.id, u32::MAX) =>
        {
            temple::start(ctx, player.instance_id)
        }
        4052 if !player.dead && !crate::auth::is_game_master(ctx, guid) => {
            if let Some(sartura) = entrant.creature(15516, None).filter(|c| !c.in_combat()) {
                eventai::start_zone_combat(ctx, sartura.guid);
            }
        }
        _ => {}
    }
    false
}

fn ambush_in_progress(huldar: &WorldEntity, miran: &WorldEntity) -> bool {
    huldar.in_combat() || miran.in_combat()
}

#[test]
fn huldar_in_combat_blocks_a_second_ambush_even_if_miran_is_idle() {
    use lyracore_shared::constants::unit_flags::IN_COMBAT;
    let mut huldar = WorldEntity::blank(1, 0, 0, [0.0; 4]);
    let mut miran = WorldEntity::blank(2, 0, 0, [0.0; 4]);
    assert!(!ambush_in_progress(&huldar, &miran));
    huldar.unit_flags |= IN_COMBAT;
    assert!(ambush_in_progress(&huldar, &miran));
    huldar.unit_flags &= !IN_COMBAT;
    miran.unit_flags |= IN_COMBAT;
    assert!(ambush_in_progress(&huldar, &miran));
}
