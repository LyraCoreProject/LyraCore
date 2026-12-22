//! Zul'Gurub, vmangos boss_arlokk.cpp. Only the mark clock pauses outside troll form.
use super::{
    ahnqiraj::cast,
    eventai::{
        self,
        mobility::{self, SummonDespawn},
    },
    place_temporary_summon, SummonLocation, TickScope,
};
use crate::{
    combat,
    encounter::dungeons::dialogue,
    game_melee_attack, game_world_entity,
    spell::{self, CreatureSpellStartMode::Direct},
    threat, time, WorldEntity,
};
use spacetimedb::{log, rand::Rng, table, ReducerContext, Table};

const MAP: u32 = 309;
const BOSS: u32 = 14515;
const PROWLER: u32 = 15101;
const MARK: u32 = 24210;
const SNEAK: u32 = 22766;
const THRASH: u32 = 3391;
const PENS: [(f32, f32, f32); 2] = [
    (-11532.8, -1_649.673_3, 41.48),
    (-11532.997, -1606.484, 41.2979),
];

#[table(
    accessor = game_arlokk,
    name = "volatile_game_arlokk",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct Arlokk {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub summon_ms: u64,
    pub mark_ms: u64,
    pub vanish_ms: u64,
    pub marked: u64,
}
crate::outside_table_catalog!(game_arlokk);

#[table(accessor = game_zulian_prowler, name = "volatile_game_zulian_prowler",
    index(accessor = by_due, btree(columns = [due_ms])),
    index(accessor = by_boss, btree(columns = [boss_guid])))]
pub struct ZulianProwler {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub boss_guid: u64,
    pub due_ms: u64,
    pub target_ms: u64,
    pub thrash_ms: u64,
}
crate::outside_table_catalog!(game_zulian_prowler);

impl Arlokk {
    fn new(creature_guid: u64, instance_id: u64, now: u64) -> Self {
        Self {
            creature_guid,
            instance_id,
            due_ms: now + 5000,
            summon_ms: now + 5000,
            mark_ms: now + 35000,
            vanish_ms: now + 35000,
            marked: 0,
        }
    }

    fn schedule_pair(&mut self, now: u64, capped: bool) {
        self.summon_ms = if capped { u64::MAX } else { now + 5000 };
    }

    fn schedule(&mut self) {
        self.due_ms = self.summon_ms.min(self.mark_ms).min(self.vanish_ms);
    }

    // Remove the aura before attempting the new cast. A refusal retains the
    // previous GUID, whereas an attacker with no player controller clears it.
    fn transfer(&mut self, now: u64, player: Option<u64>, mut apply: impl FnMut(u64) -> bool) {
        match player {
            Some(guid) if apply(guid) => {
                self.marked = guid;
                self.mark_ms = now + 15000;
            }
            None => self.marked = 0,
            _ => {}
        }
    }

    fn vanish(&mut self, now: u64, hidden_ms: u64) {
        let troll = now + hidden_ms + 45000;
        self.mark_ms = troll + self.mark_ms.saturating_sub(now);
        self.vanish_ms = troll + 30000;
    }
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry != BOSS || unit.map_id != MAP || unit.instance_id == 0 || unit.dead {
        return;
    }
    let rows = ctx.db.game_arlokk();
    if rows.creature_guid().find(unit.guid).is_none() {
        rows.insert(Arlokk::new(unit.guid, unit.instance_id, time::now_ms(ctx)));
        dialogue::say_by_guid(ctx, unit.guid, 10461);
        eventai::start_zone_combat(ctx, unit.guid);
    }
}

fn full(ctx: &ReducerContext, boss: u64) -> bool {
    // The source checks the limit once per pair, even with 29 survivors.
    ctx.db.game_zulian_prowler().by_boss().filter(boss).count() >= 30
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_arlokk().creature_guid().delete(guid);
    let prowlers = ctx.db.game_zulian_prowler();
    if let Some(row) = prowlers.creature_guid().find(guid) {
        prowlers.creature_guid().delete(guid);
        let bosses = ctx.db.game_arlokk();
        if let Some(mut boss) = bosses.creature_guid().find(row.boss_guid) {
            if boss.summon_ms == u64::MAX && !full(ctx, row.boss_guid) {
                boss.schedule_pair(time::now_ms(ctx), false);
                boss.schedule();
                bosses.creature_guid().update(boss);
            }
        }
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry == BOSS
        && ctx
            .db
            .game_arlokk()
            .creature_guid()
            .find(death.creature_guid)
            .is_some()
    {
        dialogue::say_by_guid(ctx, death.creature_guid, 10450);
    }
    if matches!(death.entry, BOSS | PROWLER) {
        forget(ctx, death.creature_guid);
    }
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == BOSS && !unit.dead {
        forget(ctx, unit.guid);
    } else if unit.entry == PROWLER && !unit.dead {
        let rows = ctx.db.game_zulian_prowler();
        if let Some(row) = rows.creature_guid().find(unit.guid) {
            rows.creature_guid().update(ZulianProwler::new(
                ctx,
                unit,
                row.boss_guid,
                time::now_ms(ctx),
            ));
        }
    }
}

fn attacker(ctx: &ReducerContext, boss: u64) -> Option<WorldEntity> {
    let mut candidates: Vec<_> = threat::ranked(ctx, boss)
        .into_iter()
        .filter_map(|(guid, _)| ctx.db.game_world_entity().guid().find(guid))
        .filter(|u| !combat::is_totem(ctx, u))
        .collect();
    (!candidates.is_empty())
        .then(|| candidates.swap_remove(ctx.rng().gen_range(0..candidates.len())))
}

fn player(ctx: &ReducerContext, unit: &WorldEntity) -> Option<u64> {
    let owner = spell::charm::held(ctx, unit.guid).map_or(unit.owner_guid, |c| c.charmer_guid);
    ctx.db
        .game_world_entity()
        .guid()
        .find(owner)
        .filter(|u| u.is_player() && u.map_id == MAP && u.instance_id == unit.instance_id)
        .map(|u| u.guid)
        .or_else(|| unit.is_player().then_some(unit.guid))
}

fn marked_target(row: &Arlokk, unit: Option<WorldEntity>) -> Option<u64> {
    unit.filter(|u| {
        u.guid == row.marked && !u.dead && u.map_id == MAP && u.instance_id == row.instance_id
    })
    .map(|u| u.guid)
}

fn marked(ctx: &ReducerContext, row: &Arlokk) -> Option<u64> {
    marked_target(row, ctx.db.game_world_entity().guid().find(row.marked))
}

fn mark(ctx: &ReducerContext, boss: &WorldEntity, row: &mut Arlokk, now: u64) {
    let Some(target) = attacker(ctx, boss.guid) else {
        return;
    };
    if row.marked != 0
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.marked)
            .is_some_and(|u| u.map_id == MAP && u.instance_id == row.instance_id)
    {
        spell::strip_spell_auras(ctx, row.marked, &[MARK]);
    }
    row.transfer(now, player(ctx, &target), |guid| {
        let started = spell::start_creature_spell(
            ctx,
            spell::CreatureSpellStart {
                caster_guid: boss.guid,
                caster_level: boss.level as u8,
                spell_id: MARK,
                mode: Direct,
                target: spell::CreatureSpellTarget::Unit(guid),
                interrupt_previous: false,
                admission: spell::CreatureSpellCasterAdmission::Living,
            },
        )
        .is_ok();
        if started {
            if let Some(speaker) = ctx.db.game_world_entity().guid().find(boss.guid) {
                dialogue::say_to(ctx, speaker, 10472, guid);
            }
        }
        started
    });
}

fn summon(ctx: &ReducerContext, boss: &WorldEntity, row: &Arlokk, now: u64) -> bool {
    let preferred = marked(ctx, row);
    for (x, y, z) in PENS {
        let Some(target) = preferred.or_else(|| attacker(ctx, boss.guid).map(|u| u.guid)) else {
            combat::swing::evade(ctx, boss.guid);
            return false;
        };
        let at = SummonLocation {
            x,
            y,
            z,
            orientation: 0.,
            lifetime_ms: 15000,
            despawn: SummonDespawn::TimedOutOfCombat,
        };
        let guid = match place_temporary_summon(ctx, boss, PROWLER, at) {
            Ok(guid) => guid,
            Err(err) => {
                log::warn!("Arlokk could not summon prowler: {err}");
                continue;
            }
        };
        if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
            let prowler = ZulianProwler::new(ctx, &unit, boss.guid, now);
            ctx.db.game_zulian_prowler().insert(prowler);
            combat::arm_creature_engagement(ctx, guid, target, true);
        }
    }
    true
}

impl ZulianProwler {
    fn new(ctx: &ReducerContext, unit: &WorldEntity, boss_guid: u64, now: u64) -> Self {
        cast(ctx, unit, SNEAK, unit.guid, Direct);
        Self {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            boss_guid,
            due_ms: now + 2000,
            target_ms: now + 2000,
            thrash_ms: now + ctx.rng().gen_range(5000..=9000u64),
        }
    }

    fn retarget(&self, ctx: &ReducerContext, unit: &WorldEntity) -> bool {
        let Some(boss) = ctx
            .db
            .game_arlokk()
            .creature_guid()
            .find(self.boss_guid)
            .filter(|b| b.instance_id == self.instance_id)
        else {
            forget(ctx, unit.guid);
            let _ = mobility::force_despawn(ctx, unit.guid, 0);
            return false;
        };
        if let Some(attack) = ctx.db.game_melee_attack().attacker_guid().find(unit.guid) {
            threat::scale_selected_threat(
                ctx,
                threat::ScaleSelectedThreat {
                    creature_guid: unit.guid,
                    source_guid: attack.target_guid,
                    percent: -100,
                },
            );
        }
        if let Some(target) = marked(ctx, &boss) {
            let _ = combat::apply_start_attack(ctx, unit.guid, target);
            cast(ctx, unit, SNEAK, unit.guid, Direct);
        }
        true
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let bosses = ctx.db.game_arlokk();
    let due: Vec<_> = bosses
        .by_due()
        .filter(..now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for mut row in due {
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.creature_guid)
            .filter(|u| {
                u.entry == BOSS && !u.dead && u.map_id == MAP && u.instance_id == row.instance_id
            })
        else {
            forget(ctx, row.creature_guid);
            continue;
        };
        if ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(unit.guid)
            .is_none()
        {
            continue;
        }
        if row.mark_ms < now {
            mark(ctx, &unit, &mut row, now);
        }
        if row.summon_ms < now {
            if !summon(ctx, &unit, &row, now) {
                continue;
            }
            row.schedule_pair(now, full(ctx, unit.guid));
        }
        if row.vanish_ms < now {
            row.vanish(now, ctx.rng().gen_range(35000..=50000));
        }
        row.schedule();
        bosses.creature_guid().update(row);
    }
    let prowlers = ctx.db.game_zulian_prowler();
    let due: Vec<_> = prowlers
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for mut row in due {
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.creature_guid)
            .filter(|u| {
                u.entry == PROWLER && !u.dead && u.map_id == MAP && u.instance_id == row.instance_id
            })
        else {
            forget(ctx, row.creature_guid);
            continue;
        };
        if row.target_ms <= now {
            if !row.retarget(ctx, &unit) {
                continue;
            }
            row.target_ms = now + 2000;
        }
        if row.thrash_ms <= now {
            cast(ctx, &unit, THRASH, unit.guid, Direct);
            row.thrash_ms = now + ctx.rng().gen_range(5000..=9000u64);
        }
        row.due_ms = row.target_ms.min(row.thrash_ms);
        prowlers.creature_guid().update(row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refused_mark_keeps_the_guid_and_deadline_but_an_unowned_attacker_clears_it() {
        let mut row = Arlokk::new(1, 2, 0);
        row.marked = 7;
        row.transfer(35001, Some(8), |_| false);
        assert_eq!((row.marked, row.mark_ms), (7, 35000));
        row.transfer(35002, None, |_| panic!());
        assert_eq!((row.marked, row.mark_ms), (0, 35000));
        row.transfer(35003, Some(8), |guid| guid == 8);
        assert_eq!((row.marked, row.mark_ms), (8, 50003));
    }

    #[test]
    fn the_first_mark_precedes_vanish_and_pairs_continue_until_the_cap() {
        let mut row = Arlokk::new(1, 2, 0);
        assert_eq!(row.due_ms, 5000);
        assert_eq!(row.mark_ms, row.vanish_ms);
        row.transfer(35001, Some(7), |_| true);
        row.vanish(35001, 35000);
        row.schedule_pair(35001, false);
        row.schedule();
        assert_eq!(
            (row.due_ms, row.mark_ms, row.vanish_ms),
            (40001, 130001, 145001)
        );
        row.schedule_pair(40002, true);
        row.schedule();
        assert_eq!(row.due_ms, 130001);
        row.schedule_pair(43000, false);
        row.schedule();
        assert_eq!(row.due_ms, 48000);
        assert_eq!(PENS.len(), 2);
    }

    #[test]
    fn existing_prowlers_follow_the_transferred_mark_only_in_their_run() {
        let mut row = Arlokk::new(1, 2, 0);
        let target = |guid, instance| WorldEntity::blank(guid, MAP, instance, [0.; 4]);
        row.transfer(35001, Some(7), |_| true);
        assert_eq!(marked_target(&row, Some(target(7, 2))), Some(7));
        row.transfer(130002, Some(8), |_| true);
        assert_eq!(marked_target(&row, Some(target(7, 2))), None);
        assert_eq!(marked_target(&row, Some(target(8, 3))), None);
        let mut dead = target(8, 2);
        dead.dead = true;
        assert_eq!(marked_target(&row, Some(dead)), None);
        assert_eq!(marked_target(&row, Some(target(8, 2))), Some(8));
    }
}
