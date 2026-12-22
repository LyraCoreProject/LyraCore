//! vmangos d9173eca boss_baroness_anastari.cpp, Reset and UpdateAI.
use crate::{
    aoi,
    creatures::{cycle, leg, TickScope},
    game_melee_attack, game_world_entity, spell, threat, time,
    world::{self, Position},
    WorldEntity,
};
use lyracore_shared::constants::unit_flags::NOT_SELECTABLE;
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

const BOSS: u32 = 10436;
const POSSESS: u32 = 17244;
const SILENCE: u32 = 18327;
const CURSE: u32 = 16867;
const WAIL: u32 = 16565;

#[table(
    accessor = game_anastari,
    name = "volatile_game_anastari",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct Anastari {
    #[primary_key]
    pub guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub wail: u64,
    pub curse: u64,
    pub silence: u64,
    pub possess: u64,
    pub player: u64,
    pub started: u64,
    pub saved_health: u32,
    pub saved_max: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub threat_player: u64,
    pub threat: i64,
    pub was_immune: bool,
}

crate::outside_table_catalog!(game_anastari);

pub(crate) fn hidden(unit: &WorldEntity) -> bool {
    unit.entry == BOSS && super::in_stratholme(unit) && unit.unit_flags & NOT_SELECTABLE != 0
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry != BOSS || !super::in_stratholme(unit) || unit.dead {
        return;
    }
    let rows = ctx.db.game_anastari();
    if rows.guid().find(unit.guid).is_none() {
        let now = time::now_ms(ctx);
        rows.insert(Anastari {
            guid: unit.guid,
            instance_id: unit.instance_id,
            due_ms: now + 1000,
            wail: now + 1000,
            curse: now + 11000,
            silence: now + 13000,
            possess: now + 20000,
            player: 0,
            started: 0,
            saved_health: 0,
            saved_max: 0,
            x: 0.,
            y: 0.,
            z: 0.,
            threat_player: 0,
            threat: 0,
            was_immune: false,
        });
    }
}

pub(crate) fn reset(ctx: &ReducerContext, entry: u32, guid: u64) {
    if entry == BOSS {
        forget(ctx, guid);
    }
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    let rows = ctx.db.game_anastari();
    if let Some(row) = rows.guid().find(guid) {
        rows.guid().delete(guid);
        if row.player != 0 {
            spell::strip_spell_auras(ctx, row.player, &[POSSESS]);
            if let Some(mut boss) = ctx.db.game_world_entity().guid().find(guid).filter(hidden) {
                boss.unit_flags &= !NOT_SELECTABLE;
                boss.godmode = row.was_immune;
                boss.update(ctx);
                aoi::refresh_entity(ctx, guid);
            }
        }
    }
}

fn cast(ctx: &ReducerContext, boss: &WorldEntity, spell_id: u32, target: u64) -> bool {
    spell::start_creature_spell(
        ctx,
        spell::CreatureSpellStart {
            caster_guid: boss.guid,
            caster_level: boss.level as u8,
            spell_id,
            mode: spell::CreatureSpellStartMode::Direct,
            target: spell::CreatureSpellTarget::Unit(target),
            interrupt_previous: false,
            admission: spell::CreatureSpellCasterAdmission::Living,
        },
    )
    .is_ok()
}

fn teleport(ctx: &ReducerContext, mut boss: WorldEntity, at: Position) -> WorldEntity {
    leg::stop(ctx, &mut boss);
    boss.leg_ends_ms = 0;
    boss.place(at.x, at.y, at.z, world::MoveClock::Unchanged)
        .unexplored();
    boss.turn(at.orientation);
    let boss = boss.update(ctx);
    leg::park_facing(ctx, &boss, at.orientation);
    aoi::refresh_entity(ctx, boss.guid);
    boss
}

fn eligible(health: u32, max: u32) -> bool {
    u64::from(health) * 10 > u64::from(max) * 3
}

fn release(health: u32, max: u32, aura: bool) -> bool {
    !aura || u64::from(health) * 4 < u64::from(max)
}

fn restored(health: u32, saved_max: u32, max: u32, dead: bool) -> Option<u32> {
    (!dead).then(|| (u64::from(health) * u64::from(max) / u64::from(saved_max)) as u32)
}

impl Anastari {
    fn credit(&self, ctx: &ReducerContext) {
        // The source's inner loop fills all five empty slots with the first player.
        for _ in 0..5 {
            super::restore_threat(ctx, self.guid, self.threat_player, self.threat);
        }
    }

    fn begin(&mut self, ctx: &ReducerContext, boss: &WorldEntity, now: u64) -> bool {
        let ranked = threat::ranked(ctx, self.guid);
        if ranked.len() < 2 {
            return false;
        }
        let units = ctx.db.game_world_entity();
        let guid = ranked[ctx.rng().gen_range(0..ranked.len())].0;
        let Some(player) = units
            .guid()
            .find(guid)
            .filter(|p| p.is_player() && eligible(p.health, p.max_health))
        else {
            return false;
        };
        // Position_memorized persists across casts until Reset, including failed casts.
        if self.saved_max == 0 {
            let at = world::position(ctx, boss);
            (self.x, self.y, self.z) = (at.x, at.y, at.z);
            self.saved_health = player.health;
            self.saved_max = player.max_health;
        }
        let Some(current) = units.guid().find(self.guid) else {
            return false;
        };
        let current = teleport(ctx, current, world::position(ctx, &player));
        if !cast(ctx, &current, POSSESS, guid) {
            return false;
        }
        let Some(mut current) = units.guid().find(self.guid) else {
            return false;
        };
        self.was_immune = current.godmode;
        current.godmode = true;
        current.unit_flags |= NOT_SELECTABLE;
        current.update(ctx);
        aoi::refresh_entity(ctx, self.guid);
        self.player = guid;
        self.started = now;
        self.due_ms = now + 2000;
        (self.threat_player, self.threat) = ranked
            .into_iter()
            .find(|(id, _)| units.guid().find(*id).is_some_and(|u| u.is_player()))
            .unwrap_or((guid, 0));
        if self.threat_player != guid {
            self.credit(ctx);
        }
        true
    }

    fn check(&mut self, ctx: &ReducerContext, mut boss: WorldEntity, now: u64) {
        let units = ctx.db.game_world_entity();
        self.due_ms = now + 1000;
        let Some(player) = units
            .guid()
            .find(self.player)
            .filter(|p| p.map_id == super::MAP && p.instance_id == self.instance_id)
        else {
            return;
        };
        if !release(
            player.health,
            player.max_health,
            spell::has_aura(ctx, self.player, POSSESS),
        ) {
            return;
        }
        spell::strip_spell_auras(ctx, self.player, &[POSSESS]);
        if let Some(mut player) = units.guid().find(self.player) {
            if let Some(health) = restored(
                self.saved_health,
                self.saved_max,
                player.max_health,
                player.dead,
            ) {
                player.health = health;
                player.update(ctx);
            }
        }
        boss.unit_flags &= !NOT_SELECTABLE;
        boss.godmode = self.was_immune;
        let boss = teleport(
            ctx,
            boss,
            Position {
                x: self.x,
                y: self.y,
                z: self.z,
                orientation: 0.,
            },
        );
        self.credit(ctx);
        if !player.dead {
            cycle::direct_attack(ctx, self.guid, self.player);
        }
        let paused = now - self.started;
        self.wail += paused;
        self.curse += paused;
        self.silence += paused;
        if cast(ctx, &boss, SILENCE, self.guid) {
            self.silence = now + 13000;
        }
        self.possess = now + ctx.rng().gen_range(13000..=18000u64);
        self.player = 0;
        self.due_ms = now;
    }

    fn rotate(&mut self, ctx: &ReducerContext, boss: &WorldEntity, victim: u64, now: u64) {
        if now > self.possess && self.begin(ctx, boss, now) {
            return;
        }
        if now > self.wail && cast(ctx, boss, WAIL, victim) {
            self.wail = now + 4000;
        }
        if now > self.curse
            && !spell::has_aura(ctx, victim, CURSE)
            && cast(ctx, boss, CURSE, victim)
        {
            self.curse = now + 18000;
        }
        if now > self.silence && cast(ctx, boss, SILENCE, self.guid) {
            self.silence = now + ctx.rng().gen_range(13000..=18000u64);
        }
        self.due_ms = self
            .possess
            .min(self.wail)
            .min(self.curse)
            .min(self.silence);
    }
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_anastari();
    let due: Vec<_> = rows
        .by_due()
        .filter(..now)
        .filter(|r| scope.owns(r.guid, r.instance_id))
        .collect();
    for mut row in due {
        let Some(boss) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.guid)
            .filter(|u| !u.dead && u.entry == BOSS && u.instance_id == row.instance_id)
        else {
            forget(ctx, row.guid);
            continue;
        };
        if row.player != 0 {
            row.check(ctx, boss, now);
        } else if let Some(attack) = ctx.db.game_melee_attack().attacker_guid().find(row.guid) {
            row.rotate(ctx, &boss, attack.target_guid, now);
        } else {
            continue;
        }
        if rows.guid().find(row.guid).is_some() {
            rows.guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anastari_releases_below_a_quarter_or_on_aura_loss_and_only_restores_survivors() {
        let mut boss = WorldEntity::blank(1, super::super::MAP, 2, [0.; 4]);
        boss.entry = BOSS;
        assert!(!hidden(&boss));
        boss.unit_flags |= NOT_SELECTABLE;
        assert!(hidden(&boss));
        assert!(!eligible(30, 100));
        assert!(eligible(31, 100));
        assert!(!release(25, 100, true));
        assert!(release(24, 100, true));
        assert!(release(80, 100, false));
        assert_eq!(restored(75, 100, 200, false), Some(150));
        assert_eq!(restored(75, 100, 200, true), None);
    }
}
