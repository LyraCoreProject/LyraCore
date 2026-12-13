//! Temple of Ahn'Qiraj, vMaNGOS d9173eca boss_skeram.cpp and boss_cthun.cpp.
use super::*;
use crate::creatures::{
    eventai::{
        self,
        mobility::{self, game_creature_ai_summon_origin},
        MovementOperation, MovementSwitch,
    },
    leg, place_temporary_summon, SummonLocation, TickScope,
};
use crate::group::{self, game_group_target_icon, GroupAudience};
use crate::spell::{self, tables::game_spell_target_position};
use crate::{combat as attacks, game_melee_attack, game_pending_cast, threat, time, world};
use lyracore_shared::group::{event_kind, TargetIcon};
use spacetimedb::{table, SpacetimeType};

const PROPHET: u32 = 15263;
const EYE: u32 = 15589;
const FREEZE: u32 = 16245;
const ROTATIONS: [u32; 2] = [26009, 26136];

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplePhase {
    Split(u32),
    Beam,
    Glare,
    Cooling,
}

#[table(accessor = game_temple_fight, index(accessor = by_due, btree(columns = [due_ms])))]
pub struct TempleFight {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub phase: TemplePhase,
    pub images: Vec<u64>,
}
crate::outside_table_catalog!(game_temple_fight);

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    let rows = ctx.db.game_temple_fight();
    if let Some(row) = rows.creature_guid().find(guid) {
        rows.creature_guid().delete(guid);
        for image in row.images {
            if ctx
                .db
                .game_creature_ai_summon_origin()
                .creature_guid()
                .find(image)
                .is_some_and(|origin| origin.summoner_guid == guid)
            {
                let _ = mobility::force_despawn(ctx, image, 0);
            }
        }
    }
}

pub(super) fn combat(ctx: &ReducerContext, unit: &WorldEntity, engaged: bool) {
    if unit.instance_id == 0 || !matches!(unit.entry, PROPHET | EYE) {
        return;
    }
    let guid = unit.guid;
    let rows = ctx.db.game_temple_fight();
    if !engaged {
        forget(ctx, guid);
        if unit.entry == PROPHET
            && ctx
                .db
                .game_creature_ai_summon_origin()
                .creature_guid()
                .find(guid)
                .is_some()
        {
            let _ = mobility::force_despawn(ctx, guid, 0);
        }
        if unit.entry == EYE && !unit.dead {
            mobility::change_state(ctx, guid, |s| s.react_state = 2);
            spell::interrupt_cast(ctx, guid);
            spell::strip_spell_auras(ctx, guid, &[FREEZE, 26009, 26136]);
            if let Some(mut eye) = ctx.db.game_world_entity().guid().find(guid) {
                leg::face(ctx, &mut eye, 3.44);
                eye.update(ctx);
            }
        }
        return;
    }
    if unit.dead || rows.creature_guid().find(guid).is_some() {
        return;
    }
    let (phase, delay) = if unit.entry == EYE {
        mobility::change_state(ctx, guid, |s| s.melee_enabled = false);
        eventai::movement::apply(
            ctx,
            guid,
            eventai::current_definition_revision(ctx, guid),
            MovementOperation::SetCombatMovement(MovementSwitch { enabled: false }),
        );
        (TemplePhase::Beam, 45000)
    } else {
        // The images share Skeram's entry but never have an authored spawn.
        if ctx
            .db
            .game_creature_spawn()
            .guid()
            .find(guid)
            .is_none_or(|s| s.source_guid == 0)
        {
            return;
        }
        (TemplePhase::Split(75), 0)
    };
    rows.insert(TempleFight {
        creature_guid: guid,
        instance_id: unit.instance_id,
        due_ms: time::now_ms(ctx) + delay,
        phase,
        images: Vec::new(),
    });
}

fn split_percent(health: u32, max: u32, threshold: u32) -> Option<f32> {
    if health == 0 || max == 0 || u64::from(health) * 100 >= u64::from(max) * u64::from(threshold) {
        return None;
    }
    // JustSummoned uses actual health, even if one hit crossed multiple thresholds.
    Some(health as f32 * 100.0 / max as f32)
}

fn image_health(pct: f32, image_max: u32) -> (u32, u32) {
    let scale = if pct < 25.0 {
        0.5
    } else if pct < 50.0 {
        0.2
    } else {
        0.1
    };
    let cap = ((image_max as f32 * scale) as u32).max(1);
    (((cap as f32 * pct / 100.0) as u32).max(1), cap)
}

fn platforms(roll: usize) -> [(u32, f32); 3] {
    // spell_target_position imports coordinates only. Keep its build 5875 facings here.
    let mut points = [(4801, 5.04), (8195, 1.95), (20449, 0.407)];
    points.swap(0, roll % 3);
    points.swap(1, 1 + roll / 3 % 2);
    points
}

fn clear_tracking(ctx: &ReducerContext, boss: u64) {
    let icons = ctx.db.game_group_target_icon();
    for mark in icons.by_target().filter(boss).collect::<Vec<_>>() {
        let update = TargetIcon {
            icon: mark.icon,
            target_guid: 0,
        };
        group::write_target_icon(ctx, mark.group_id, update);
        group::group_broadcast(
            ctx,
            mark.group_id,
            GroupAudience::Everyone,
            event_kind::TARGET_ICON_UPDATE,
            0,
            update.encode(),
        );
    }
    spell::shed_auras(ctx, spell::auras_on(ctx, boss).collect());
    for (source, _) in threat::ranked(ctx, boss) {
        if crate::combo::combo_points(ctx, source, boss) != 0 {
            crate::combo::spend_combo(ctx, source);
        }
        if ctx
            .db
            .game_pending_cast()
            .by_caster()
            .filter(source)
            .any(|c| c.target_guid == boss)
        {
            spell::interrupt_cast(ctx, source);
        }
    }
    for attack in ctx.db.game_melee_attack().by_target().filter(boss) {
        attacks::stop_attack_for(ctx, attack.attacker_guid);
    }
}

fn split(ctx: &ReducerContext, boss: &WorldEntity, row: &mut TempleFight, threshold: u32) {
    let Some(pct) = split_percent(boss.health, boss.max_health, threshold) else {
        return;
    };
    if spell::is_non_melee_spell_casting(ctx, boss.guid)
        || ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(boss.guid)
            .is_none()
    {
        return;
    }
    let [Some(first), Some(second), Some((blink, to))] = platforms(ctx.random::<u32>() as usize)
        .map(|(id, orientation)| {
            let to = ctx
                .db
                .game_spell_target_position()
                .spell_id()
                .find(id)
                .filter(|p| p.map_id == AQ)?;
            Some((
                id,
                SummonLocation {
                    x: to.x,
                    y: to.y,
                    z: to.z,
                    orientation,
                    lifetime_ms: 0,
                    despawn: mobility::SummonDespawn::AtDeath,
                },
            ))
        })
    else {
        return;
    };
    let units = ctx.db.game_world_entity();
    // 747 is an instant wild summon, outside the self-target guardian importer.
    let mut pair = Vec::new();
    for (id, at) in [first, second] {
        let Ok(guid) = place_temporary_summon(ctx, boss, PROPHET, at) else {
            for (image, _) in pair {
                let _ = mobility::force_despawn(ctx, image, 0);
            }
            return;
        };
        pair.push((guid, id));
    }
    crate::native::spell::instant_cast(ctx, boss.guid, 747, boss.guid);
    clear_tracking(ctx, boss.guid);
    for (guid, id) in pair {
        if let Some(mut image) = units.guid().find(guid) {
            (image.health, image.max_health) = image_health(pct, image.max_health);
            image.update(ctx);
            row.images.push(guid);
            eventai::start_zone_combat(ctx, guid);
            crate::native::spell::instant_cast(ctx, guid, id, guid);
        }
    }
    attacks::stop_attack_for(ctx, boss.guid);
    threat::scale_all_threat(
        ctx,
        threat::ScaleAllThreat {
            creature_guid: boss.guid,
            percent: -100,
        },
    );
    crate::native::spell::instant_cast(ctx, boss.guid, blink, boss.guid);
    if let Some(mut current) = units.guid().find(boss.guid) {
        current.target_guid = 0;
        current.leg_ends_ms = 0;
        current
            .place(to.x, to.y, to.z, world::MoveClock::Unchanged)
            .unexplored();
        current.orientation = to.orientation;
        let current = current.update(ctx);
        leg::park_facing(ctx, &current, to.orientation);
        if threshold == 25 {
            crate::native::chat::creature_sound(ctx, boss.guid, 8618, crate::chat::CHAT_YELL);
            let _ = crate::chat::apply_send_chat_to(
                ctx,
                current,
                0,
                crate::chat::CHAT_YELL,
                0,
                "Prepare for the return of the ancient ones!".into(),
            );
        }
    }
    row.phase = TemplePhase::Split(threshold - 25);
    if threshold == 25 {
        row.due_ms = u64::MAX;
    }
}

fn start_glare(ctx: &ReducerContext, guid: u64) -> bool {
    spell::interrupt_cast(ctx, guid);
    let sources = threat::ranked(ctx, guid);
    if sources.is_empty() {
        return false;
    }
    let units = ctx.db.game_world_entity();
    let Some(target) = units
        .guid()
        .find(sources[ctx.random::<u32>() as usize % sources.len()].0)
    else {
        return false;
    };
    let Some(mut eye) = units.guid().find(guid) else {
        return false;
    };
    let from = world::position(ctx, &eye);
    let at = world::position(ctx, &target);
    attacks::stop_attack_for(ctx, guid);
    eye.target_guid = 0;
    leg::face(
        ctx,
        &mut eye,
        (at.y - from.y)
            .atan2(at.x - from.x)
            .rem_euclid(std::f32::consts::TAU),
    );
    let level = eye.level as u8;
    eye.update(ctx);
    // The spell engine chooses the rotation at cast completion and pulses 26029.
    if spell::start_creature_spell(
        ctx,
        spell::CreatureSpellStart {
            caster_guid: guid,
            caster_level: level,
            spell_id: 26137,
            mode: spell::CreatureSpellStartMode::Direct,
            target: spell::CreatureSpellTarget::Unit(guid),
            interrupt_previous: false,
            admission: spell::CreatureSpellCasterAdmission::Living,
        },
    )
    .is_err()
    {
        return false;
    }
    mobility::change_state(ctx, guid, |s| s.react_state = 0);
    if !spell::has_aura(ctx, guid, FREEZE) {
        let _ = spell::cast_triggered(ctx, guid, FREEZE, level, guid);
    }
    true
}

fn eye_step(phase: TemplePhase, start: impl FnOnce() -> bool) -> (TemplePhase, u64) {
    use TemplePhase::*;
    match phase {
        Beam => {
            if start() {
                (Glare, 3000 + 38000)
            } else {
                (Beam, 0)
            }
        }
        Glare => (Cooling, 1000),
        Cooling => (Beam, 45000),
        Split(_) => unreachable!(),
    }
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_temple_fight();
    let due: Vec<_> = rows
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(boss) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| !u.dead && u.map_id == AQ && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        if !attacks::is_engaged(ctx, guid) {
            combat(ctx, &boss, false);
            continue;
        }
        let previous = row.phase;
        if let TemplePhase::Split(threshold) = previous {
            split(ctx, &boss, &mut row, threshold);
        } else {
            if previous == TemplePhase::Glare {
                spell::strip_spell_auras(ctx, guid, &ROTATIONS);
            } else if previous == TemplePhase::Cooling {
                mobility::change_state(ctx, guid, |s| s.react_state = 2);
                spell::strip_spell_auras(ctx, guid, &[FREEZE]);
            }
            let (phase, delay) = eye_step(previous, || start_glare(ctx, guid));
            row.phase = phase;
            row.due_ms = now + delay;
        }
        if row.phase != previous && rows.creature_guid().find(guid).is_some() {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeram_splits_strictly_and_blinks_to_three_distinct_platforms() {
        for threshold in [75, 50, 25] {
            assert_eq!(split_percent(threshold, 100, threshold), None);
            assert_eq!(
                split_percent(threshold - 1, 100, threshold),
                Some((threshold - 1) as f32)
            );
            assert_eq!(
                image_health(split_percent(20, 100, threshold).unwrap(), 1000),
                (100, 500)
            );
        }
        assert_eq!(split_percent(0, 100, 25), None);
        assert_eq!(image_health(50.0, 1000), (50, 100));
        assert_eq!(image_health(25.0, 1000), (50, 200));
        assert_eq!(image_health(0.01, 1000), (1, 500));
        let mut orders = std::collections::BTreeSet::new();
        for roll in 0..6 {
            let mut ids = platforms(roll).map(|p| p.0);
            assert!(orders.insert(ids));
            ids.sort_unstable();
            assert_eq!(ids, [4801, 8195, 20449]);
        }
    }

    #[test]
    fn dark_glare_retries_until_cast_then_rotates_and_cools() {
        use TemplePhase::*;
        assert_eq!(eye_step(Beam, || false), (Beam, 0));
        assert_eq!(eye_step(Beam, || true), (Glare, 41000));
        assert_eq!(eye_step(Glare, || unreachable!()), (Cooling, 1000));
        assert_eq!(eye_step(Cooling, || unreachable!()), (Beam, 45000));
    }
}
