use lyracore_shared::form::{PowerOnEntry, OWN_POOL};
use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_FORM_ENTRY_CHANCE, A_FORM_POWER_RETAINED, A_MOD_SPEED, A_SHAPESHIFT, M_ROOT,
    SPEED_MOVE,
};
use spacetimedb::{log, ReducerContext, Table};

use crate::spell::tables::game_spell_form;
use crate::spell::{auras_on, breaks_on_shapeshift, shed_auras, FormRequirement, ShapeshiftState};
use crate::world::power_pool::is_power_type;
use crate::{
    game_player_spell, game_spell, game_spell_chain, game_spell_effect, game_talent,
    game_world_entity, Aura, WorldEntity,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) mod tables;

pub(crate) use tables::{game_form, game_form_spell, Form, FormSpell};

const CLIENT_FORM_SHIFT: u32 = 16;
const CLIENT_FORM_MASK: u32 = 0xFF << CLIENT_FORM_SHIFT;

fn shapeshift_auras(ctx: &ReducerContext, guid: u64) -> impl Iterator<Item = Aura> {
    auras_on(ctx, guid).filter(|aura| aura.eff_kind == A_SHAPESHIFT)
}

/// The Form the unit's one shapeshift Aura names.
pub(crate) fn active_form(ctx: &ReducerContext, guid: u64) -> Option<Form> {
    let aura = shapeshift_auras(ctx, guid).max_by_key(|aura| aura.id)?;
    let form = crate::combat::reads::form(ctx, aura.eff_p0.max(0) as u32)
        .map(std::rc::Rc::unwrap_or_clone);
    if form.is_none() && first_warning_for(aura.id) {
        log::warn!(
            "unit {guid} holds shapeshift Aura {} for Form {} with no game_form row",
            aura.spell_id,
            aura.eff_p0
        );
    }
    form
}

thread_local! {
    static WARNED_AURAS: std::cell::RefCell<BTreeSet<u64>> =
        const { std::cell::RefCell::new(BTreeSet::new()) };
}

/// Records a warning for the Aura row `aura_id`; true only the first time in this Module instance.
fn first_warning_for(aura_id: u64) -> bool {
    WARNED_AURAS.with(|warned| warned.borrow_mut().insert(aura_id))
}

/// The unit's Form for the cast and equip Gates.
pub(crate) fn shapeshift_state(
    ctx: &ReducerContext,
    unit: &WorldEntity,
) -> Option<ShapeshiftState> {
    active_form(ctx, unit.guid).map(|form| ShapeshiftState {
        form_id: form.form_id,
        acts_as_shapeshifted: form.acts_as_shapeshifted,
    })
}

/// How a unit fights in its Form. See docs/schema.md "Forms".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CombatProfile {
    #[default]
    Weapon,
    /// Weapons are set aside: both hands swing level-based natural attacks every `attack_ms`.
    Natural {
        attack_ms: u32,
        attack_power_from_agility: bool,
    },
}

impl CombatProfile {
    pub(crate) fn is_natural(self) -> bool {
        matches!(self, Self::Natural { .. })
    }
}

impl Form {
    /// The power type of the pool the Form shows on `unit`.
    fn shown_power_type(&self, unit: &WorldEntity) -> u8 {
        match self.power_type {
            OWN_POOL => unit.own_pool().power_type,
            power_type => power_type,
        }
    }

    fn combat_profile(&self) -> CombatProfile {
        match self.natural_attack_ms {
            0 => CombatProfile::Weapon,
            attack_ms => CombatProfile::Natural {
                attack_ms,
                attack_power_from_agility: self.attack_power_from_agility,
            },
        }
    }
}

pub(crate) fn combat_profile(ctx: &ReducerContext, guid: u64) -> CombatProfile {
    active_form(ctx, guid).map_or(CombatProfile::Weapon, |form| form.combat_profile())
}

/// Whether the unit's Form keeps it from mounting and from taking a taxi, as every Form that acts
/// as shapeshifted does.
pub(crate) fn blocks_mounting(ctx: &ReducerContext, guid: u64) -> bool {
    active_form(ctx, guid).is_some_and(|form| form.acts_as_shapeshifted || form.blocks_mounting)
}

/// A shapeshift Aura of `spell_id` naming `form_id` was applied: the unit leaves every other
/// Form, the Form's pool is shown and the power rule runs. The caller's Aura refresh projects the
/// Form once.
pub(crate) fn entered(ctx: &ReducerContext, guid: u64, spell_id: u32, form_id: u32) {
    let replaced: BTreeSet<u32> = shapeshift_auras(ctx, guid)
        .map(|aura| aura.spell_id)
        .filter(|&spell| spell != spell_id)
        .collect();
    let removed = auras_on(ctx, guid)
        .filter(|aura| replaced.contains(&aura.spell_id))
        .collect();
    crate::spell::shed_auras_before_projection(ctx, removed);
    let Some(form) = ctx.db.game_form().form_id().find(form_id) else {
        return;
    };
    if form.acts_as_shapeshifted {
        shed_shapeshift_cancelled(ctx, guid, spell_id);
    }
    if form.clears_snares {
        clear_snares(ctx, guid);
    }
    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) {
        let shown = (unit.unit_bytes_0, unit.power);
        show_form_pool(&mut unit, Some(&form));
        unit.power = power_on_entry(ctx, &unit, &form);
        if (unit.unit_bytes_0, unit.power) != shown {
            unit = unit.update(ctx);
        }
        cast_entry_chance_spell(ctx, &unit, &form, spell_id);
    }
}

/// vmangos SHAPESHIFTING_CANCELS: ends the Auras of each spell with the flag but the entering one.
fn shed_shapeshift_cancelled(ctx: &ReducerContext, guid: u64, entering_spell: u32) {
    let spells = ctx.db.game_spell();
    let removed = auras_on(ctx, guid)
        .filter(|aura| {
            aura.spell_id != entering_spell
                && spells
                    .spell_id()
                    .find(aura.spell_id)
                    .is_some_and(|spell| breaks_on_shapeshift(spell.aura_interrupt))
        })
        .collect();
    crate::spell::shed_auras_before_projection(ctx, removed);
}

/// vmangos Furor: entering the Form casts its entry spell at the chance of the unit's
/// `A_FORM_ENTRY_CHANCE` Aura whose spell's Form Set requires this Form.
fn cast_entry_chance_spell(ctx: &ReducerContext, unit: &WorldEntity, form: &Form, shapeshift: u32) {
    if form.entry_chance_spell == 0 {
        return;
    }
    let chance = auras_on(ctx, unit.guid)
        .filter(|aura| {
            aura.eff_kind == A_FORM_ENTRY_CHANCE
                && FormRequirement::of(ctx, aura.spell_id, Some(form.form_id)).requires_this
        })
        .map(|aura| aura.amount.max(0) as u32)
        .max()
        .unwrap_or(0);
    // HandleAuraModShapeshift passes the entering Aura as "this". Furor only supplies the chance.
    let Some((source, spell)) = entry_trigger(
        shapeshift,
        form.entry_chance_spell,
        chance,
        ctx.random::<u32>() % 100,
    ) else {
        return;
    };
    if let Err(error) = crate::spell::cast_aura_triggered(
        ctx,
        source,
        unit.guid,
        spell,
        unit.level as u8,
        unit.guid,
        0,
    ) {
        log::info!("Form {} entry spell {spell} failed: {error}", form.form_id);
    }
}

fn entry_trigger(shapeshift: u32, spell: u32, chance: u32, roll: u32) -> Option<(u32, u32)> {
    (roll < chance).then_some((shapeshift, spell))
}

// vmangos SpellDefines.h MECHANIC_NOT_REMOVED_BY_SHAPESHIFT: charm, disoriented, fear, pacify, stun,
// freeze, banish, shackle, turn, horror, daze and sapped.
const MECHANICS_A_SHAPESHIFT_KEEPS: [u8; 12] = [1, 2, 5, 8, 12, 13, 18, 20, 23, 24, 27, 30];

/// vmangos Shapeshift Form Effect 9033: every root with a mechanic ends, and so does every
/// movement slow with a mechanic that a shapeshift does not keep.
fn clear_snares(ctx: &ReducerContext, guid: u64) {
    let freed: BTreeSet<u32> = auras_on(ctx, guid)
        .filter(|aura| {
            let root = aura.eff_kind == A_CONTROL && aura.eff_p0 == M_ROOT;
            let slow = aura.eff_kind == A_MOD_SPEED
                && aura.eff_p0 == i32::from(SPEED_MOVE)
                && aura.amount < 0;
            if !root && !slow {
                return false;
            }
            let header = ctx.db.game_spell().spell_id().find(aura.spell_id);
            let (mechanic, flags) =
                header.map_or((0, 0), |spell| (spell.mechanic, spell.cast_flags));
            let mechanics = spell_mechanics(ctx, aura.spell_id, mechanic);
            shapeshift_clears(root, mechanics, flags)
        })
        .map(|aura| aura.spell_id)
        .collect();
    if freed.is_empty() {
        return;
    }
    let ended = auras_on(ctx, guid)
        .filter(|aura| freed.contains(&aura.spell_id))
        .collect();
    shed_auras(ctx, ended);
}

fn shapeshift_clears(root: bool, mechanics: u32, flags: u32) -> bool {
    use lyracore_shared::spell::taxonomy::CAST_FLAG_DAZE_SLOW;
    mechanics != 0
        && (root
            || (flags & CAST_FLAG_DAZE_SLOW == 0
                && mechanics & mechanic_mask(MECHANICS_A_SHAPESHIFT_KEEPS) == 0))
}

/// vmangos `SpellEntry::GetAllSpellMechanicMask`: the spell's mechanic and each effect's.
fn spell_mechanics(ctx: &ReducerContext, spell_id: u32, header: u8) -> u32 {
    mechanic_mask(
        std::iter::once(header).chain(
            ctx.db
                .game_spell_effect()
                .by_spell()
                .filter(spell_id)
                .map(|effect| effect.effect_mechanic),
        ),
    )
}

/// Bit `mechanic - 1` for each Spell.dbc mechanic; zero is none.
fn mechanic_mask(mechanics: impl IntoIterator<Item = u8>) -> u32 {
    mechanics
        .into_iter()
        .filter(|mechanic| (1..=32).contains(mechanic))
        .fold(0, |mask, mechanic| mask | 1 << (mechanic - 1))
}

/// Whether a Form's `power_type` names a pool the Module keeps or the unit's own pool.
pub(crate) fn is_form_power_type(power_type: u8) -> bool {
    power_type == OWN_POOL || is_power_type(power_type)
}

/// Shows the pool the unit's Form names, or the unit's own pool when it has no Form.
fn show_form_pool(unit: &mut WorldEntity, form: Option<&Form>) {
    let power_type = form.map_or(unit.own_pool().power_type, |form| {
        form.shown_power_type(unit)
    });
    if is_power_type(power_type) {
        unit.show_pool(power_type);
    } else if let Some(form) = form {
        log::warn!(
            "Form {} names unknown power type {power_type}",
            form.form_id
        );
    }
}

/// A shapeshift Aura was refreshed: as vmangos removes and reapplies the modifier, the unit's
/// Form-bound Auras end before the Form is entered again.
pub(crate) fn refreshed(ctx: &ReducerContext, guid: u64, spell_id: u32, form_id: u32) {
    end_form_bound(ctx, guid);
    entered(ctx, guid, spell_id, form_id);
}

/// A shapeshift Aura ended. A unit left in no Form gets the shapeshift effect's trigger spell.
pub(crate) fn exited(ctx: &ReducerContext, aura: &Aura) {
    let guid = aura.target_guid;
    end_form_bound(ctx, guid);
    if aura.spell_id == 27827 {
        if let Some(mut priest) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|unit| unit.redemption_killer.is_some())
        {
            priest.unit_flags |= lyracore_shared::constants::unit_flags::STUNNED;
            priest.update(ctx);
            crate::spell::delayed_script::SpellAction::RedemptionDeath.queue(ctx, guid, guid);
        }
    }
    if ctx
        .db
        .game_form()
        .form_id()
        .find(aura.eff_p0.max(0) as u32)
        .is_some_and(|form| form.clears_snares)
    {
        clear_snares(ctx, guid);
    }
    let next = ctx
        .db
        .game_spell_effect()
        .id()
        .find(aura.effect_id)
        .map_or(0, |effect| effect.trigger_spell);
    if next != 0 && shapeshift_auras(ctx, guid).next().is_none() {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
            crate::spell::apply_spell_auras(ctx, next, guid, unit.level as u8, 1);
        }
    }
}

/// As vmangos `HandleShapeshiftBoosts(false)`, the unit's own Auras that need a Form end, and so
/// does a Form-bound queued strike. Equipment Auras stay with the equipment reconcile.
fn end_form_bound(ctx: &ReducerContext, guid: u64) {
    let spells = ctx.db.game_spell();
    let bound = auras_on(ctx, guid)
        .filter(|held| held.caster_guid == guid && held.eff_kind != A_SHAPESHIFT)
        .filter(|held| held.item_guid(ctx) == 0)
        .filter(|held| {
            spells.spell_id().find(held.spell_id).is_some_and(|spell| {
                spell.removed_on_shape_lost(FormRequirement::of(ctx, spell.spell_id, None))
            })
        })
        .collect();
    shed_auras(ctx, bound);
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        crate::combat::queued_strike::interrupt_form_bound(ctx, &unit);
    }
}

/// Whether the unit holds an Aura whose spell locks it in its Form, as Nefarian's Berserk does.
pub(crate) fn locked(ctx: &ReducerContext, guid: u64) -> bool {
    auras_on(ctx, guid).any(|aura| {
        crate::combat::reads::spell(ctx, aura.spell_id).is_some_and(|spell| {
            spell.cast_flags & lyracore_shared::spell::taxonomy::CAST_FLAG_LOCKS_FORM != 0
        })
    })
}

/// Re-derives from the unit's shapeshift Aura the client form byte, the shown pool, the model, the
/// passives the Form brings and the equipment that depends on the Form. A byte no Form projects
/// stays as it is.
pub(crate) fn project_form(ctx: &ReducerContext, guid: u64) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let form = active_form(ctx, guid);
    reconcile_passives(ctx, &unit, form.as_ref());
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let current = unit.form();
    let client_form = match &form {
        Some(form) => u32::from(form.client_form),
        None if ctx
            .db
            .game_form()
            .iter()
            .any(|form| u32::from(form.client_form) == current) =>
        {
            0
        }
        None => current,
    };
    let shown = (unit.unit_bytes_1, unit.unit_bytes_0);
    unit.unit_bytes_1 =
        (unit.unit_bytes_1 & !CLIENT_FORM_MASK) | (client_form << CLIENT_FORM_SHIFT);
    show_form_pool(&mut unit, form.as_ref());
    if (unit.unit_bytes_1, unit.unit_bytes_0) != shown {
        unit = unit.update(ctx);
    }
    if unit.is_player() {
        crate::items::equip::reconcile(ctx, guid);
    }
    crate::spell::recompute_display(ctx, guid);
    crate::spell::recompute_sheet(ctx, guid);
}

fn power_on_entry(ctx: &ReducerContext, unit: &WorldEntity, form: &Form) -> u32 {
    if unit.power_type() != form.shown_power_type(unit) {
        return unit.power;
    }
    match PowerOnEntry::try_from(form.power_on_entry) {
        Ok(PowerOnEntry::Keep) => unit.power,
        Ok(PowerOnEntry::Zero) => 0,
        Ok(PowerOnEntry::KeepUpToRetained) => unit.power.min(retained_power(ctx, unit)),
        Err(code) => {
            log::warn!("Form {} has unknown power rule {code}", form.form_id);
            unit.power
        }
    }
}

fn retained_power(ctx: &ReducerContext, unit: &WorldEntity) -> u32 {
    auras_on(ctx, unit.guid)
        .filter(|aura| {
            aura.eff_kind == A_FORM_POWER_RETAINED && aura.eff_p0 == i32::from(unit.power_type())
        })
        .map(|aura| aura.amount.max(0) as u32)
        .max()
        .unwrap_or(0)
}

/// Whether the Form projection owns a known passive: its Form Set requires a Form with a
/// `game_form` row. Any other passive keeps the Aura its learning applied.
pub(crate) fn binds_to_forms(ctx: &ReducerContext, spell: &crate::Spell) -> bool {
    spell.binds_to_forms(FormRequirement::of(ctx, spell.spell_id, None))
        && ctx
            .db
            .game_spell_form()
            .by_spell()
            .filter(spell.spell_id)
            .any(|row| !row.excluded && ctx.db.game_form().form_id().find(row.form_id).is_some())
}

/// The passives the unit's Form brings: the Form's own whose conditions the unit meets, and every
/// known passive whose Form Set requires the Form (vmangos `HandleShapeshiftBoosts(true)`). Every
/// other such passive goes, except a learned spell that some Form names as its passive: the
/// learning owns that Aura. A held passive whose amount another Aura gives is placed again when
/// that amount changed.
fn reconcile_passives(ctx: &ReducerContext, unit: &WorldEntity, form: Option<&Form>) {
    crate::native::aura::relay_scope(ctx, || {
        let form_id = form.map(|form| form.form_id);
        let spells = ctx.db.game_spell();
        let own = |aura: &Aura| aura.caster_guid == unit.guid && aura.item_guid(ctx) == 0;
        let known: BTreeSet<u32> = ctx
            .db
            .game_player_spell()
            .by_character()
            .filter(unit.guid)
            .map(|known| known.spell_id)
            .collect();
        let mut desired: BTreeMap<u32, FirstEffectAmount> = form
            .into_iter()
            .flat_map(|form| ctx.db.game_form_spell().by_form().filter(form.form_id))
            .filter_map(|row| Some((row.spell_id, granted_amount(ctx, unit.guid, &known, &row)?)))
            .collect();
        if form_id.is_some() {
            for &spell_id in &known {
                let requirement = FormRequirement::of(ctx, spell_id, form_id);
                if requirement.requires_this
                    && spells
                        .spell_id()
                        .find(spell_id)
                        .is_some_and(|spell| spell.applies_on_form_entry(requirement))
                {
                    desired.entry(spell_id).or_insert(None);
                }
            }
        }
        let form_owned = |spell_id: u32| {
            (!known.contains(&spell_id)
                && ctx
                    .db
                    .game_form_spell()
                    .by_spell()
                    .filter(spell_id)
                    .next()
                    .is_some())
                || spells
                    .spell_id()
                    .find(spell_id)
                    .is_some_and(|spell| binds_to_forms(ctx, &spell))
        };
        let outdated: BTreeSet<u32> = desired
            .iter()
            .filter_map(|(&spell_id, &amount)| {
                let held = auras_on(ctx, unit.guid)
                    .filter(|aura| aura.spell_id == spell_id && own(aura))
                    .min_by_key(|aura| aura.effect_id)?;
                (held.amount != amount?).then_some(spell_id)
            })
            .collect();
        let (stale, held): (Vec<Aura>, Vec<Aura>) = auras_on(ctx, unit.guid).partition(|aura| {
            own(aura)
                && (outdated.contains(&aura.spell_id)
                    || (!desired.contains_key(&aura.spell_id) && form_owned(aura.spell_id)))
        });
        shed_auras(ctx, stale);
        for (spell, amount) in desired {
            if held.iter().any(|aura| aura.spell_id == spell && own(aura)) {
                continue;
            }
            let level = unit.level as u8;
            match amount {
                Some(amount) => crate::spell::apply_spell_auras_with_amount(
                    ctx, spell, unit.guid, level, amount,
                ),
                None => crate::spell::apply_spell_auras(ctx, spell, unit.guid, level, 1),
            }
        }
    });
}

/// The final amount a Form passive's first effect takes; `None` keeps the spell's own.
type FirstEffectAmount = Option<i32>;

/// The amount a Form passive row grants the unit, or `None` when the unit does not meet its
/// conditions, as vmangos `HandleShapeshiftBoosts` casts Leader of the Pack and Heart of the Wild.
fn granted_amount(
    ctx: &ReducerContext,
    guid: u64,
    known: &BTreeSet<u32>,
    row: &FormSpell,
) -> Option<FirstEffectAmount> {
    if row.required_spell != 0 && rank_line(ctx, row.required_spell).is_disjoint(known) {
        return None;
    }
    if row.amount_spell == 0 {
        return Some(None);
    }
    let line = rank_line(ctx, row.amount_spell);
    auras_on(ctx, guid)
        .filter(|aura| line.contains(&aura.spell_id))
        .min_by_key(|aura| aura.effect_id)
        .map(|aura| Some(aura.amount))
}

/// `spell_id` and the later ranks of its talent or spell chain.
fn rank_line(ctx: &ReducerContext, spell_id: u32) -> BTreeSet<u32> {
    let chains = ctx.db.game_spell_chain();
    let (first, rank) = chains
        .spell_id()
        .find(spell_id)
        .map_or((spell_id, 0), |chain| (chain.first_spell, chain.rank));
    let mut line: BTreeSet<u32> = chains
        .by_first()
        .filter(first)
        .filter(|later| later.rank >= rank)
        .map(|later| later.spell_id)
        .collect();
    line.insert(spell_id);
    let talent_ranks = ctx.db.game_talent().iter().find_map(|talent| {
        let ranks = [
            talent.spell_id,
            talent.rank_spell_2,
            talent.rank_spell_3,
            talent.rank_spell_4,
            talent.rank_spell_5,
        ];
        ranks.contains(&spell_id).then_some(ranks)
    });
    if let Some(ranks) = talent_ranks {
        line.extend(
            ranks
                .into_iter()
                .skip_while(|&rank| rank != spell_id)
                .filter(|&rank| rank != 0),
        );
    }
    line
}

/// Writes onto a Character's entity, before insertion, the client form byte of the Form it enters
/// the world in, so the first CREATE peers receive already shows it.
pub(crate) fn stamp_entering_form(ctx: &ReducerContext, entity: &mut WorldEntity) {
    let client_form =
        match active_form(ctx, entity.guid).or_else(|| default_form(ctx, entity.class())) {
            Some(form) => u32::from(form.client_form),
            // A Shard without Forms (docs/danger-zones.md "Warrior stance migration") keeps the
            // Battle Stance byte every rage class entered with before Forms.
            None if ctx.db.game_form().iter().next().is_none()
                && entity.power_type() == lyracore_shared::packing::power_type::RAGE =>
            {
                17
            }
            None => return,
        };
    entity.unit_bytes_1 =
        (entity.unit_bytes_1 & !CLIENT_FORM_MASK) | (client_form << CLIENT_FORM_SHIFT);
}

/// A Character body entering the world, by login or otherwise, with no shapeshift Aura enters its
/// class's default Form, as vmangos `Player::_LoadAuras` casts Battle Stance on every loaded
/// warrior; then the projection catches up with the Aura set.
pub(crate) fn enter_world(ctx: &ReducerContext, guid: u64) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let holds_form = shapeshift_auras(ctx, guid).next().is_some();
    let entered_default = !holds_form
        && default_form(ctx, unit.class()).is_some_and(|form| {
            apply_form_spell(ctx, &unit, &form);
            let entered = shapeshift_auras(ctx, guid).next().is_some();
            if entered {
                // Player::_LoadAuras casts the default stance, including category recovery.
                if let Some(spell) = ctx.db.game_spell().spell_id().find(form.spell_id) {
                    crate::spell::cast::cooldown::start_default_form_recovery(ctx, &unit, &spell);
                }
            }
            entered
        });
    // Entering the default Form projects through its Aura.
    if !entered_default {
        project_form(ctx, guid);
    }
}

/// AddSpell casts a CAST_WHEN_LEARNED stance again when loading the book.
/// The stored form is already projected, so only its recovery needs replaying.
pub(crate) fn restore_default_recovery(ctx: &ReducerContext, guid: u64) {
    let Some(form) = active_form(ctx, guid) else {
        return;
    };
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if form.default_for_class == 0
        || form.default_for_class != unit.class()
        || !crate::spell::knows_spell(ctx, guid, form.spell_id)
    {
        return;
    }
    if let Some(spell) = ctx
        .db
        .game_spell()
        .spell_id()
        .find(form.spell_id)
        .filter(|spell| spell.attributes_ex & 0x8000_0000 != 0)
    {
        crate::spell::cast::cooldown::start_default_form_recovery(ctx, &unit, &spell);
    }
}

/// Publish repair: keeps one shapeshift Aura, and gives a unit with none the Form its client form
/// byte shows, else its class default. A dead or ghost unit enters no Form its death would end.
pub(crate) fn repair(ctx: &ReducerContext, guid: u64) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if let Some(newest) = shapeshift_auras(ctx, guid).max_by_key(|aura| aura.id) {
        let others = auras_on(ctx, guid)
            .filter(|aura| aura.eff_kind == A_SHAPESHIFT && aura.spell_id != newest.spell_id)
            .map(|aura| aura.spell_id)
            .collect::<BTreeSet<_>>();
        let removed = auras_on(ctx, guid)
            .filter(|aura| others.contains(&aura.spell_id))
            .collect();
        shed_auras(ctx, removed);
    } else if let Some(form) = form_by_client_byte(ctx, unit.form())
        .or_else(|| default_form(ctx, unit.class()))
        .filter(|form| !unit.dead || survives_death(ctx, form))
    {
        apply_form_spell(ctx, &unit, &form);
    }
    project_form(ctx, guid);
}

fn survives_death(ctx: &ReducerContext, form: &Form) -> bool {
    ctx.db
        .game_spell()
        .spell_id()
        .find(form.spell_id)
        .is_some_and(|spell| crate::spell::aura_survives_death(&spell))
}

/// The Form whose id is the client byte and which projects that byte; a Form's fallback byte never
/// maps back to that Form.
fn form_by_client_byte(ctx: &ReducerContext, client_form: u32) -> Option<Form> {
    ctx.db
        .game_form()
        .form_id()
        .find(client_form)
        .filter(|form| u32::from(form.client_form) == client_form)
}

fn default_form(ctx: &ReducerContext, class: u8) -> Option<Form> {
    if class == 0 {
        return None;
    }
    ctx.db
        .game_form()
        .iter()
        .filter(|form| form.default_for_class == class)
        .min_by_key(|form| form.form_id)
}

fn apply_form_spell(ctx: &ReducerContext, unit: &WorldEntity, form: &Form) {
    crate::spell::apply_spell_auras(ctx, form.spell_id, unit.guid, unit.level as u8, 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn furor_uses_the_entering_form_aura_as_the_childs_reagent_source() {
        assert_eq!(entry_trigger(768, 17099, 20, 19), Some((768, 17099)));
        assert_eq!(entry_trigger(5487, 17057, 20, 20), None);
        assert_eq!(entry_trigger(9634, 17057, 100, 99), Some((9634, 17057)));
    }
    use crate::world::power_pool::PowerPool;
    use lyracore_shared::packing::{power_type::*, unit_bytes_0};

    const DRUID: u8 = 11;
    const ROGUE: u8 = 4;

    fn unit(class: u8, power_type: u8, power: u32, max_power: u32) -> WorldEntity {
        let mut unit = crate::helpers::tests::entity(7, 0, 0, 0, 0);
        unit.unit_bytes_0 = unit_bytes_0(4, class, 0, power_type);
        unit.power = power;
        unit.max_power = max_power;
        unit
    }

    #[test]
    fn shapeshifting_spares_a_daze_slow_but_still_clears_roots() {
        use lyracore_shared::spell::taxonomy::CAST_FLAG_DAZE_SLOW;
        let mechanics = mechanic_mask([16]);
        assert!(shapeshift_clears(false, mechanics, 0));
        assert!(!shapeshift_clears(false, mechanics, CAST_FLAG_DAZE_SLOW));
        assert!(shapeshift_clears(true, mechanics, CAST_FLAG_DAZE_SLOW));
        assert!(!shapeshift_clears(true, 0, 0));
        assert!(!shapeshift_clears(false, mechanic_mask([27]), 0));
    }

    fn travel_form() -> Form {
        Form {
            form_id: 3,
            name: "Travel Form".into(),
            spell_id: 783,
            acts_as_shapeshifted: true,
            power_type: OWN_POOL,
            power_on_entry: PowerOnEntry::Keep as u8,
            default_for_class: 0,
            client_form: 3,
            natural_attack_ms: 0,
            attack_power_from_agility: false,
            clears_snares: true,
            entry_chance_spell: 0,
            blocks_mounting: true,
            alliance_display_id: 632,
            horde_display_id: 632,
            display_scale: 0.8,
            creature_type: 0,
        }
    }

    #[test]
    fn a_form_showing_the_own_pool_brings_a_druids_mana_back_from_reserve() {
        let mut druid = unit(DRUID, MANA, 700, 1000);
        druid.show_pool(ENERGY);
        druid.power = 60;
        show_form_pool(&mut druid, Some(&travel_form()));
        assert_eq!(
            (druid.shown_pool(), druid.reserve_pool()),
            (
                PowerPool {
                    power_type: MANA,
                    current: 700,
                    max: 1000
                },
                None
            )
        );
    }

    #[test]
    fn a_form_showing_the_own_pool_keeps_a_rogues_energy() {
        let mut rogue = unit(ROGUE, ENERGY, 80, 100);
        show_form_pool(&mut rogue, Some(&travel_form()));
        assert_eq!(
            (rogue.shown_pool(), rogue.reserve_pool()),
            (
                PowerPool {
                    power_type: ENERGY,
                    current: 80,
                    max: 100
                },
                None
            )
        );
    }
}
