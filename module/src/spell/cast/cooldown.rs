use lyracore_shared::spell::taxonomy::SPELL_ATTR_USES_RANGED_SLOT;
use spacetimedb::{ReducerContext, Table, TimeDuration, Timestamp};

use crate::items::tables::game_item_query;
use crate::spell::proc::{DAMAGE_CLASS_MELEE, DAMAGE_CLASS_RANGED};
use crate::spell::tables::GCD_CATEGORY_GLOBAL;
use crate::{
    game_global_cooldown, game_item_template, game_spell, game_spell_cd, game_world_entity, Aura,
    GlobalCooldown, Spell, SpellCd, WorldEntity,
};

const SPELLMOD_COOLDOWN: i32 = 11;
const SPELLMOD_GLOBAL_COOLDOWN: i32 = 21;
pub(in crate::spell) const COOLDOWN_ON_EVENT: u32 = 0x0200_0000;
const IS_ABILITY: u32 = 0x10;
pub(super) const DO_NOT_RESET_COMBAT_TIMERS: u32 = 0x20000;
// SpellCategory.dbc, build 5875: SCF_COOLDOWN_IS_GLOBAL.
const WAND_CATEGORY: u32 = 351;

fn global_duration(spell: &Spell, mut ms: u32, haste: impl Iterator<Item = i32>) -> u32 {
    if ms == 0 {
        return 0;
    }
    if ms == 1500
        && spell.gcd_category == GCD_CATEGORY_GLOBAL
        && !matches!(spell.damage_class, DAMAGE_CLASS_MELEE | DAMAGE_CLASS_RANGED)
        && spell.attributes & (IS_ABILITY | SPELL_ATTR_USES_RANGED_SLOT) == 0
    {
        let speed = crate::modifiers::cast_speed_multiplier(haste);
        ms = ((ms as f32 * speed) as u32).clamp(1000, 1500);
    }
    // Player::AddGCD allows one map update for packet processing.
    ms.saturating_sub((crate::spell::ground_area::PASS_MICROS / 1000) as u32)
        .max(1)
}

pub(crate) fn start_global_cooldown(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    now: Timestamp,
) {
    start_cast_global(ctx, caster, spell, now, 0);
}

pub(super) fn start_cast_global(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    now: Timestamp,
    pending_cast_id: u64,
) {
    if spell.gcd_ms == 0 && spell.gcd_category == 0 {
        return;
    }
    let mut ms = spell.gcd_ms;
    if caster.is_player() {
        ms = crate::spell::spell_modified_value(
            ctx,
            caster.guid,
            SPELLMOD_GLOBAL_COOLDOWN,
            spell,
            ms,
        );
        let haste = crate::modifiers::cast_speed_percents(ctx, caster.guid);
        ms = global_duration(spell, ms, haste);
    }
    if ms != 0 {
        record_global(
            ctx,
            caster.guid,
            spell.gcd_category,
            now,
            ms,
            GlobalSource::Cast(pending_cast_id),
        );
    }
}

pub(super) fn start_queued_global(
    ctx: &ReducerContext,
    caster: u64,
    spell: &Spell,
    now: Timestamp,
) {
    if spell.gcd_ms != 0 {
        record_global(
            ctx,
            caster,
            spell.gcd_category,
            now,
            spell.gcd_ms,
            GlobalSource::Queued(spell.spell_id),
        );
    }
}

fn deadline(now: Timestamp, ms: u32) -> Timestamp {
    now.checked_add(TimeDuration::from_micros(i64::from(ms) * 1000))
        .unwrap_or(now)
}

enum GlobalSource {
    Cast(u64),
    Queued(u32),
}

fn record_global(
    ctx: &ReducerContext,
    caster_guid: u64,
    category: u32,
    now: Timestamp,
    ms: u32,
    source: GlobalSource,
) {
    let (pending_cast_id, queued_melee_spell) = match source {
        GlobalSource::Cast(id) => (id, 0),
        GlobalSource::Queued(spell) => (0, spell),
    };
    let cooldowns = ctx.db.game_global_cooldown();
    let ready_at = deadline(now, ms);
    match cooldowns
        .by_caster_category()
        .filter((caster_guid, category))
        .next()
    {
        Some(row) if row.ready_at > now => {}
        Some(row) => {
            cooldowns.id().update(GlobalCooldown {
                ready_at,
                queued_melee_spell,
                pending_cast_id,
                ..row
            });
        }
        None => {
            cooldowns.insert(GlobalCooldown {
                id: 0,
                caster_guid,
                category,
                ready_at,
                queued_melee_spell,
                pending_cast_id,
            });
        }
    }
}

#[derive(Default)]
pub(super) struct Recovery {
    own: u32,
    category: u32,
    shared: u32,
    item_id: u32,
    on_event: bool,
    charmer: Option<u64>,
}

impl Recovery {
    fn for_spell(spell: &Spell) -> Self {
        Self {
            own: spell.spell_recovery_ms(),
            category: spell.category,
            shared: spell.category_cooldown_ms,
            item_id: 0,
            on_event: spell.attributes & COOLDOWN_ON_EVENT != 0,
            charmer: None,
        }
    }

    fn apply_item(&mut self, ctx: &ReducerContext, entry: u32, spell_id: u32) {
        let Some(template) = ctx.db.game_item_template().entry().find(entry) else {
            return;
        };
        let Some(index) = crate::items::equip::spells(&template)
            .iter()
            .position(|&(id, _)| id == spell_id)
        else {
            return;
        };
        self.item_id = entry;
        let category = crate::items::equip::use_category(&template, spell_id);
        if category != 0 {
            self.category = category;
        }
        if let Some(query) = ctx.db.game_item_query().entry().find(entry) {
            if let Some(ms) = query
                .cooldowns
                .get(index)
                .and_then(|&ms| u32::try_from(ms).ok())
            {
                self.own = ms;
            }
            if let Some(ms) = query
                .category_cooldowns
                .get(index)
                .and_then(|&ms| u32::try_from(ms).ok())
            {
                self.shared = ms;
            }
        }
    }

    fn modify(
        &mut self,
        spell: &Spell,
        ranged_ms: impl FnOnce() -> u32,
        modifier: impl FnOnce(u32) -> u32,
    ) {
        if spell.attributes & SPELL_ATTR_USES_RANGED_SLOT != 0
            && spell.attributes_ex_2 & DO_NOT_RESET_COMBAT_TIMERS == 0
        {
            self.own = self.own.saturating_add(ranged_ms());
        }
        self.modify_recovery(modifier);
    }

    fn modify_recovery(&mut self, modifier: impl FnOnce(u32) -> u32) {
        if self.own != 0 {
            self.own = modifier(self.own);
        } else if self.category != 0 && self.shared != 0 {
            self.shared = modifier(self.shared);
        }
    }

    pub(super) fn client_ms(&self) -> u32 {
        if self.on_event {
            0
        } else if self.category == 0 {
            self.own
        } else {
            self.own.max(self.shared)
        }
    }

    fn row(&self, now: Timestamp, caster_guid: u64, spell_id: u32) -> SpellCd {
        SpellCd {
            id: 0,
            caster_guid,
            spell_id,
            ready_at: if self.on_event {
                Timestamp::from_micros_since_unix_epoch(i64::MAX)
            } else if self.own == 0 {
                Timestamp::from_micros_since_unix_epoch(0)
            } else {
                deadline(now, self.own)
            },
            category: self.category,
            held_spell_ready_micros: if self.on_event && self.own != 0 {
                deadline(now, self.own).to_micros_since_unix_epoch()
            } else {
                0
            },
            category_ready_micros: if self.category != 0 && self.shared != 0 {
                if self.on_event {
                    i64::MAX
                } else {
                    deadline(now, self.shared).to_micros_since_unix_epoch()
                }
            } else {
                0
            },
            item_id: self.item_id,
        }
    }

    fn record(&self, ctx: &ReducerContext, caster_guid: u64, spell_id: u32) {
        let now = crate::time::now(ctx);
        let cds = ctx.db.game_spell_cd();
        let existing = cds
            .by_caster()
            .filter(caster_guid)
            .find(|row| row.spell_id == spell_id);
        let mut row = self.row(now, caster_guid, spell_id);
        if self.category != 0 && self.shared != 0 {
            let owner = cds
                .by_caster()
                .filter(caster_guid)
                .filter(|r| {
                    r.spell_id != spell_id
                        && r.category == self.category
                        && r.category_ready_micros > now.to_micros_since_unix_epoch()
                })
                .min_by_key(|r| r.id);
            if let Some(mut owner) = owner {
                retain_category(&mut owner, &mut row, deadline(now, self.shared));
                cds.id().update(owner);
            }
        }
        if let Some(old) = existing {
            row.id = old.id;
            cds.id().update(row);
        } else {
            cds.insert(row);
        }
    }
}

// SpellCaster.h:158-180. A second permanent hold cannot displace the
// original. An activation starts the category under its original spell.
fn retain_category(owner: &mut SpellCd, new: &mut SpellCd, until: Timestamp) {
    if !new.held() || !owner.held() {
        owner.category_ready_micros = until.to_micros_since_unix_epoch();
        if owner.held() {
            owner.ready_at = Timestamp::from_micros_since_unix_epoch(owner.held_spell_ready_micros);
            owner.held_spell_ready_micros = 0;
        }
    }
    new.category = 0;
    new.category_ready_micros = 0;
}

fn send_event(ctx: &ReducerContext, caster: u64, spell: &Spell, category: u32) {
    if category != 0 && spell.attributes & COOLDOWN_ON_EVENT != 0 {
        let now = crate::time::now(ctx).to_micros_since_unix_epoch();
        if let Some(owner) = ctx
            .db
            .game_spell_cd()
            .by_caster()
            .filter(caster)
            .filter(|r| r.category == category && r.category_ready_micros > now)
            .min_by_key(|r| r.id)
            .filter(|r| r.spell_id != spell.spell_id)
        {
            crate::native::spell::cooldown_event(ctx, caster, owner.spell_id);
        }
    }
    crate::native::spell::cooldown_event(ctx, caster, spell.spell_id);
}

// Spell::SendSpellCooldown also runs for triggered casts. Player::AddCooldown
// leaves a running timer untouched even though the trigger bypasses CheckCast.
pub(super) fn triggered_item(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    entry: u32,
) {
    if !caster.is_player() || spell.attributes & crate::spell::SPELL_ATTR_PASSIVE != 0 {
        return;
    }
    let timer = recovery(ctx, caster, spell, None, Some(entry));
    if (timer.on_event || timer.own != 0 || timer.shared != 0)
        && crate::items::equip::spell_ready(ctx, caster.guid, spell.spell_id, 0)
    {
        timer.start(ctx, caster.guid, spell.spell_id);
    }
}

pub(super) fn recovery(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    category: Option<u32>,
    source: Option<u32>,
) -> Recovery {
    if !caster.is_player() {
        // Creature::AddCooldown (Creature.cpp:3280–3301). Charm slots
        // override only RecoveryTime. The category still paces sibling spells.
        let mut timer = Recovery {
            own: crate::creatures::pet_spell::slot_recovery(ctx, caster, spell.spell_id)
                .unwrap_or_else(|| spell.spell_recovery_ms()),
            category: spell.category,
            shared: spell.category_cooldown_ms,
            charmer: crate::spell::charm::is_character_charm(caster).then_some(caster.owner_guid),
            ..Default::default()
        };
        if timer.own != 0 || timer.shared != 0 {
            if let Some(owner) = crate::spell::spell_modifier::modifier_owner(ctx, caster) {
                timer.modify_recovery(|ms| {
                    crate::spell::spell_modified_value(ctx, owner, SPELLMOD_COOLDOWN, spell, ms)
                });
            }
        }
        return timer;
    }
    let mut recovery = Recovery::for_spell(spell);
    if let Some(item) = source {
        recovery.apply_item(ctx, item, spell.spell_id);
    }
    if let Some(category) = category.filter(|&category| category != 0) {
        recovery.category = category;
    }
    // Player::AddCooldown stores the unmodified item recovery until activation.
    if recovery.on_event {
        return recovery;
    }
    recovery.modify(
        spell,
        || crate::combat::visible_ranged_swing_time(ctx, caster),
        |ms| crate::spell::spell_modified_value(ctx, caster.guid, SPELLMOD_COOLDOWN, spell, ms),
    );
    recovery
}

impl Recovery {
    pub(super) fn start(self, ctx: &ReducerContext, caster: u64, spell_id: u32) {
        if !self.on_event
            && self.category == WAND_CATEGORY
            && self.own != 0
            && !lyracore_shared::guid::is_unit(caster)
        {
            record_global(
                ctx,
                caster,
                GCD_CATEGORY_GLOBAL,
                crate::time::now(ctx),
                self.own,
                GlobalSource::Cast(0),
            );
        }
        if let Some(owner) = self.charmer {
            let ms = if self.own != 0 { self.own } else { self.shared };
            if ms != 0 {
                crate::native::pet::charm_cooldown(ctx, owner, caster, spell_id, ms);
            }
        }
        if self.on_event || self.own != 0 || (self.category != 0 && self.shared != 0) {
            self.record(ctx, caster, spell_id);
        }
    }
}

// SpellAuraHolder::_RemoveSpellAuraHolder activates the real caster's timer
// after the last effect on this target, including a holder on another unit.
pub(in crate::spell) fn aura_removed(ctx: &ReducerContext, aura: &Aura) {
    let Some(spell) = ctx.db.game_spell().spell_id().find(aura.spell_id) else {
        return;
    };
    if spell.attributes & COOLDOWN_ON_EVENT == 0
        || crate::spell::auras_on(ctx, aura.target_guid)
            .any(|other| other.caster_guid == aura.caster_guid && other.spell_id == aura.spell_id)
    {
        return;
    }
    let caster = aura.caster_guid;
    if !activate(ctx, caster, &spell)
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(caster)
            .is_some_and(|unit| unit.is_player())
        && crate::items::equip::spell_ready(ctx, caster, spell.spell_id, 0)
    {
        // A loaded holder has no permanent cooldown row. Its removal still starts recovery.
        start_event_recovery(ctx, caster, &spell, None);
    }
}

pub(crate) fn activate(ctx: &ReducerContext, caster: u64, spell: &Spell) -> bool {
    let Some(held) = ctx
        .db
        .game_spell_cd()
        .by_caster()
        .filter(caster)
        .find(|row| row.spell_id == spell.spell_id && row.held())
    else {
        return false;
    };
    // A removal during offline cleanup must never strand a permanent timer.
    ctx.db.game_spell_cd().id().delete(held.id);
    let category = start_event_recovery(ctx, caster, spell, Some(held));
    send_event(ctx, caster, spell, category);
    true
}

fn start_event_recovery(
    ctx: &ReducerContext,
    caster: u64,
    spell: &Spell,
    held: Option<SpellCd>,
) -> u32 {
    let mut timer = Recovery::for_spell(spell);
    timer.on_event = false;
    if let Some(unit) = ctx.db.game_world_entity().guid().find(caster) {
        timer.modify(
            spell,
            || crate::combat::visible_ranged_swing_time(ctx, &unit),
            |ms| crate::spell::spell_modified_value(ctx, caster, SPELLMOD_COOLDOWN, spell, ms),
        );
    }
    if let Some(held) = held.filter(|row| row.item_id != 0) {
        timer.apply_item(ctx, held.item_id, spell.spell_id);
        if held.category != 0 {
            timer.category = held.category;
        }
    }
    let category = timer.category;
    timer.start(ctx, caster, spell.spell_id);
    category
}

// Player::_SaveSpellCooldowns writes time_t deadlines and skips permanent entries.
fn saved_deadlines(cd: &mut SpellCd, now: Timestamp) -> bool {
    if cd.held() {
        return false;
    }
    let whole_second = |micros: i64| micros / 1_000_000 * 1_000_000;
    cd.ready_at = Timestamp::from_micros_since_unix_epoch(whole_second(
        cd.ready_at.to_micros_since_unix_epoch(),
    ));
    cd.category_ready_micros = whole_second(cd.category_ready_micros);
    cd.ready_at > now || cd.category_ready_micros > now.to_micros_since_unix_epoch()
}

pub(crate) fn save_on_logout(ctx: &ReducerContext, caster: u64) {
    crate::spell::sweep_delete_game_global_cooldown(ctx, caster);
    crate::spell::sweep_delete_game_school_lockout(ctx, caster);
    let cds = ctx.db.game_spell_cd();
    let now = crate::time::now(ctx);
    for mut cd in cds.by_caster().filter(caster).collect::<Vec<_>>() {
        if saved_deadlines(&mut cd, now) {
            cds.id().update(cd);
        } else {
            cds.id().delete(cd.id);
        }
    }
}

fn scripted_timer(
    id: u32,
    target: u64,
    sheep: impl FnOnce() -> Option<(u64, u32)>,
) -> Option<(u64, u32, u32)> {
    match id {
        4050 => {
            let (owner, creating_spell) = sheep()?;
            (owner != 0 && creating_spell != 0).then_some((owner, creating_spell, 0))
        }
        23853 => Some((target, 23851, 19462)),
        _ => None,
    }
}

pub(super) fn scripted(ctx: &ReducerContext, id: u32, caster: u64, target: u64) {
    use crate::creatures::eventai::mobility::game_creature_ai_summon_origin;
    let Some((guid, spell_id, item)) = scripted_timer(id, target, || {
        let sheep = ctx.db.game_world_entity().guid().find(caster)?;
        let origin = ctx
            .db
            .game_creature_ai_summon_origin()
            .creature_guid()
            .find(caster)?;
        Some((sheep.owner_guid, origin.created_by_spell))
    }) else {
        return;
    };
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(WorldEntity::is_player)
    else {
        return;
    };
    let Some(spell) = ctx.db.game_spell().spell_id().find(spell_id) else {
        return;
    };
    if item != 0 && ctx.db.game_item_template().entry().find(item).is_none() {
        return;
    }
    if activate(ctx, guid, &spell) || !crate::items::equip::spell_ready(ctx, guid, spell_id, 0) {
        return;
    }
    let mut timer = Recovery::for_spell(&spell);
    timer.on_event = false;
    if item != 0 {
        timer.apply_item(ctx, item, spell_id);
    }
    timer.modify(
        &spell,
        || crate::combat::visible_ranged_swing_time(ctx, &unit),
        |ms| crate::spell::spell_modified_value(ctx, guid, SPELLMOD_COOLDOWN, &spell, ms),
    );
    timer.start(ctx, guid, spell_id);
}

// vMaNGOS d9173eca ScriptCommands.cpp:1713-1755, Player.cpp:22138-22310,
// Creature.cpp:3280-3303 and SpellCaster.h::RemoveAllCooldowns.
pub(crate) fn script_cooldown(
    ctx: &ReducerContext,
    caster: u64,
    id: u32,
    duration_ms: Option<u32>,
) -> Result<(), String> {
    let unit = ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .ok_or_else(|| format!("missing cooldown source {caster}"))?;
    let player = unit.is_player();
    let cds = ctx.db.game_spell_cd();
    if id == 0 {
        clear_script_cooldowns(ctx, &unit);
        return Ok(());
    }
    let spell = ctx
        .db
        .game_spell()
        .spell_id()
        .find(id)
        .ok_or_else(|| format!("missing cooldown spell {id}"))?;
    let old = cds
        .by_caster()
        .filter(caster)
        .find(|row| row.spell_id == id);
    let Some(ms) = duration_ms else {
        if let Some(row) = old {
            cds.id().delete(row.id);
        }
        if player {
            crate::native::spell::clear_cooldown(ctx, caster, id);
        }
        return Ok(());
    };
    let now = crate::time::now(ctx);
    if !player || old.as_ref().is_none_or(|cd| can_replace(cd, now)) {
        let charmer = crate::spell::charm::is_character_charm(&unit).then_some(unit.owner_guid);
        let owner = if player || unit.owner_guid == 0 {
            caster
        } else {
            unit.owner_guid
        };
        let recovery = Recovery {
            own: crate::spell::spell_modified_value(ctx, owner, SPELLMOD_COOLDOWN, &spell, ms),
            category: spell.category,
            shared: spell.category_cooldown_ms,
            charmer,
            ..Default::default()
        };
        if player {
            recovery.start(ctx, caster, id);
            if old.is_some() {
                send_event(ctx, caster, &spell, spell.category);
            }
        } else {
            recovery.record(ctx, caster, id);
            if let Some(owner) = charmer {
                crate::native::pet::charm_cooldown(
                    ctx,
                    owner,
                    caster,
                    id,
                    if recovery.own != 0 {
                        recovery.own
                    } else {
                        recovery.shared
                    },
                );
            }
        }
    }
    if player {
        crate::native::spell::spell_cooldown(ctx, caster, id, ms);
    }
    Ok(())
}

fn can_replace(cd: &SpellCd, now: Timestamp) -> bool {
    cd.held()
        || (cd.ready_at <= now && cd.category_ready_micros <= now.to_micros_since_unix_epoch())
}

fn clear_script_cooldowns(ctx: &ReducerContext, unit: &WorldEntity) {
    use crate::game_school_lockout;
    use crate::spell::spellbook::game_player_spell;

    let caster = unit.guid;
    let player = unit.is_player();
    let mut cleared = std::collections::BTreeSet::new();
    let cds = ctx.db.game_spell_cd();
    for row in cds.by_caster().filter(caster).collect::<Vec<_>>() {
        if !player || !row.held() {
            cleared.insert(row.spell_id);
            cds.id().delete(row.id);
        }
    }
    let locks = ctx.db.game_school_lockout();
    let mut mask = 0;
    for row in locks.by_caster().filter(caster).collect::<Vec<_>>() {
        mask |= row.school;
        locks.id().delete(row.id);
    }
    if !player {
        ctx.db
            .game_global_cooldown()
            .by_caster_category()
            .delete(caster);
        // Pet::RemoveAllCooldowns also refreshes the owner's client when
        // no individual spell timer remains. Charmed creatures are not pets.
        if lyracore_shared::guid::high(unit.owner_guid) == 0
            && crate::creatures::pet::is_pet(caster, unit.owner_guid, || {
                crate::creatures::guardian::is_guardian(ctx, caster)
            })
        {
            crate::native::pet::clear_all_cooldowns(ctx, unit.owner_guid, caster);
        }
        return;
    }
    if mask != 0 {
        let spells = ctx.db.game_spell();
        cleared.extend(
            ctx.db
                .game_player_spell()
                .by_character()
                .filter(caster)
                .filter_map(|row| spells.spell_id().find(row.spell_id))
                .filter(|spell| {
                    spell.school_mask & mask != 0 && spell.attributes & COOLDOWN_ON_EVENT == 0
                })
                .map(|spell| spell.spell_id),
        );
    }
    for id in cleared {
        crate::native::spell::clear_cooldown(ctx, caster, id);
    }
}

pub(crate) fn start_default_form_recovery(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
) {
    recovery(ctx, caster, spell, None, None).start(ctx, caster.guid, spell.spell_id);
}

/// A plain weapon strike bypasses the ordinary effect resolver. Start its
/// recovery once, on the paid swing, using the same slot draw for the client.
pub(crate) fn start_strike_recovery(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
) -> u32 {
    if caster.is_player() {
        start_spell_cooldown(ctx, caster.guid, spell.spell_id, spell.cooldown_ms);
        return spell.cooldown_ms;
    }
    start_creature_recovery(ctx, caster, spell)
}

pub(super) fn start_creature_recovery(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
) -> u32 {
    if spell.attributes & crate::spell::SPELL_ATTR_PASSIVE != 0 {
        return 0;
    }
    let timer = recovery(ctx, caster, spell, None, None);
    let duration = timer.client_ms();
    timer.start(ctx, caster.guid, spell.spell_id);
    duration
}

pub(crate) fn start_spell_cooldown(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    cooldown_ms: u32,
) {
    if cooldown_ms != 0 {
        record_spell_cooldown(ctx, caster_guid, spell_id, cooldown_ms);
    }
}

pub(crate) fn record_spell_cooldown(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    cooldown_ms: u32,
) {
    Recovery {
        own: cooldown_ms,
        ..Default::default()
    }
    .record(ctx, caster_guid, spell_id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logout_saves_whole_seconds_for_each_deadline_but_discards_event_holds() {
        let at = Timestamp::from_micros_since_unix_epoch;
        let now = at(5_750_000);
        let mut timer = Recovery {
            own: 200,
            category: 17,
            shared: 3200,
            item_id: 55,
            ..Default::default()
        };
        let mut row = timer.row(now, 1, 42);
        assert!(saved_deadlines(&mut row, now));
        assert_eq!(row.ready_at, at(5_000_000));
        assert_eq!(row.category_ready_micros, 8_000_000);
        assert_eq!((row.item_id, row.category), (55, 17));
        assert!(!saved_deadlines(&mut row, at(8_000_000)));
        timer.on_event = true;
        assert!(!saved_deadlines(&mut timer.row(now, 1, 42), now));
    }

    #[test]
    fn forced_player_cooldowns_replace_held_or_fully_expired_entries_only() {
        let now = Timestamp::from_micros_since_unix_epoch(5_000_000);
        let mut cd = SpellCd {
            id: 1,
            caster_guid: 2,
            spell_id: 42,
            ready_at: now,
            category: 1,
            category_ready_micros: 5_000_001,
            held_spell_ready_micros: 0,
            item_id: 0,
        };
        assert!(!can_replace(&cd, now));
        cd.category_ready_micros -= 1;
        assert!(can_replace(&cd, now));
        cd.ready_at = deadline(now, 1);
        assert!(!can_replace(&cd, now));
        cd.ready_at = Timestamp::from_micros_since_unix_epoch(i64::MAX);
        assert!(can_replace(&cd, now));
    }

    #[test]
    fn sheep_uses_the_owners_summoning_spell_and_jubling_the_targets_item() {
        assert_eq!(
            scripted_timer(4050, 1, || Some((7, 4074))),
            Some((7, 4074, 0))
        );
        assert_eq!(scripted_timer(4050, 1, || None), None);
        assert_eq!(scripted_timer(4050, 1, || Some((0, 4074))), None);
        assert_eq!(
            scripted_timer(23853, 1, || unreachable!()),
            Some((1, 23851, 19462))
        );
    }

    #[test]
    fn an_item_event_holds_both_timers_without_a_self_aura() {
        let mut spell = Spell::blank(23851, "Item");
        spell.attributes = COOLDOWN_ON_EVENT;
        let mut timer = Recovery::for_spell(&spell);
        timer.item_id = 19462;
        timer.own = 1000;
        timer.category = 42;
        timer.shared = 5000;
        let now = Timestamp::from_micros_since_unix_epoch(100);
        let held = timer.row(now, 7, spell.spell_id);
        assert!(held.held());
        assert_eq!(held.item_id, 19462);
        assert_eq!(held.category_ready_micros, i64::MAX);
        assert_eq!(timer.client_ms(), 0);
        timer.on_event = false;
        let active = timer.row(now, 7, spell.spell_id);
        assert!(!active.held());
        assert_eq!(active.ready_at, deadline(now, 1000));
        assert_eq!(active.category_ready_micros, 5_000_100);
    }

    #[test]
    fn player_global_recovery_scales_before_the_map_interval() {
        let mut spell = Spell::blank(1, "Cast");
        let duration = |spell: &Spell, ms| global_duration(spell, ms, [25].into_iter());
        assert_eq!(duration(&spell, 0), 0);
        assert_eq!(duration(&spell, 50), 1);
        assert_eq!(duration(&spell, 1200), 1100);
        assert_eq!(duration(&spell, 1500), 1100);
        assert_eq!(global_duration(&spell, 1500, [100].into_iter()), 900);
        assert_eq!(global_duration(&spell, 1500, [-50].into_iter()), 1400);
        for flag in [IS_ABILITY, SPELL_ATTR_USES_RANGED_SLOT] {
            spell.attributes = flag;
            assert_eq!(duration(&spell, 1500), 1400);
        }
        spell.attributes = 0;
        for class in [DAMAGE_CLASS_MELEE, DAMAGE_CLASS_RANGED] {
            spell.damage_class = class;
            assert_eq!(duration(&spell, 1500), 1400);
        }
        spell.damage_class = 0;
        spell.gcd_category = 0;
        assert_eq!(duration(&spell, 1500), 1400);
    }

    #[test]
    fn ranged_attack_time_precedes_the_single_recovery_modifier() {
        let mut spell = Spell {
            category: 30,
            category_cooldown_ms: 6000,
            cooldown_ms: 6000,
            attributes: SPELL_ATTR_USES_RANGED_SLOT,
            ..Spell::blank(1, "Shot")
        };
        let durations = |spell: &Spell| {
            let mut recovery = Recovery::for_spell(spell);
            recovery.modify(spell, || 2400, |ms| ms / 2);
            (recovery.own, recovery.shared)
        };
        assert_eq!(durations(&spell), (1200, 6000));
        spell.attributes_ex_2 = DO_NOT_RESET_COMBAT_TIMERS;
        assert_eq!(durations(&spell), (0, 3000));
        spell.recovery_ms = 4000;
        assert_eq!(durations(&spell), (2000, 6000));
        spell.attributes_ex_2 = 0;
        assert_eq!(durations(&spell), (3200, 6000));
    }
}

#[test]
fn competing_event_holds_activate_the_original_category_owner() {
    let at = Timestamp::from_micros_since_unix_epoch;
    let mut timer = Recovery {
        own: 200,
        category: 17,
        shared: 3200,
        on_event: true,
        ..Default::default()
    };
    let mut first = timer.row(at(1_000_000), 1, 42);
    let mut second = timer.row(at(1_100_000), 1, 43);
    retain_category(&mut first, &mut second, at(4_300_000));
    assert!(first.held() && second.held());
    assert_eq!((first.category, second.category), (17, 0));
    timer.on_event = false;
    let mut active = timer.row(at(2_000_000), 1, 43);
    retain_category(&mut first, &mut active, at(5_200_000));
    assert_eq!(first.ready_at, at(1_200_000));
    assert_eq!(
        (first.category, first.category_ready_micros),
        (17, 5_200_000)
    );
    assert_eq!((active.category, active.category_ready_micros), (0, 0));
    assert_eq!(active.ready_at, at(2_200_000));
}
