//! Charm and possession, derived from `M_CHARM` control Auras; docs/schema.md#charm.

mod body;
mod gate;
mod heartbeat;
pub(super) mod possessed;

use lyracore_shared::constants::unit_flags::{IN_COMBAT, PLAYER_CONTROLLED, POSSESSED, PVP};
use lyracore_shared::movement_flags::WALK_MODE;
use lyracore_shared::spell::taxonomy::M_CHARM;
use spacetimedb::{table, ReducerContext, Table};

use super::{auras_on, shed_auras, A_CONTROL};
use crate::creatures::pet::{CMD_FOLLOW, CMD_STAY, REACT_DEFENSIVE, REACT_PASSIVE};
use crate::{
    game_creature_template, game_melee_attack, game_spell_effect, game_threat, game_world_entity,
    Aura, SpellEffect, WorldEntity,
};

pub(crate) use body::command_attack;
pub(super) use gate::{check, dismiss_before_cast};

const AURA_MOD_POSSESS: u8 = 2;
const AURA_MOD_CHARM: u8 = 6;
const AURA_MOD_POSSESS_PET: u8 = 128;
const AURA_AOE_CHARM: u8 = 177;
/// vmangos `Aura::HandleAuraAoeCharm` charms for Chains of Kel'Thuzad alone.
const CHAINS_OF_KELTHUZAD: u32 = 28410;

/// A unit under charm or possession; docs/schema.md#charm says what the row restores.
#[table(
    accessor = game_charm,
    index(accessor = by_charmer, btree(columns = [charmer_guid]))
)]
pub struct Charm {
    #[primary_key]
    pub charmed_guid: u64,
    pub charmer_guid: u64,
    pub spell_id: u32,
    /// The EffectApplyAuraName of the Aura that holds the unit: 2, 6, 128 or 177.
    pub kind: u8,
    /// The faction template the unit returns to.
    pub own_faction: u32,
    /// Heartbeat in basis points at landing: a Character's draw or a creature's miss chance.
    pub heartbeat_bp: u32,
    /// The Pet Bar a Character charmer is shown for a creature: ten `action | state << 24`.
    pub bar_buttons: Vec<u32>,
    /// Creature bar entries (`spell | state << 24`) or a controlled Character’s usable spell IDs.
    pub bar_spells: Vec<u32>,
    /// Aura age at the next creature roll or the Character's break, in milliseconds.
    #[default(0u32)]
    pub heartbeat_due_ms: u32,
    // WorldEntity uses the controller for combat and commands. Keep the summoner separately.
    #[default(0u64)]
    pub summoner_guid: u64,
    #[default(0u32)]
    pub own_control_flags: u32,
    #[default(false)]
    pub camera_reset: bool,
    #[default(0u64)]
    pub next_cast_ms: u64,
}

crate::outside_table_catalog!(game_charm);

impl Charm {
    /// Whether the charmer's client moves the unit: a possession, not a charm.
    pub(crate) fn moves_the_unit(&self) -> bool {
        Hold::of_row(self).moves_the_unit()
    }

    /// Eyes of the Beast: the unit is its possessor's own pet.
    pub(crate) fn holds_own_pet(&self) -> bool {
        Hold::of_row(self) == Hold::PetPossession
    }

    /// The milliseconds left of the Aura that holds the unit; zero for one that does not end.
    pub(crate) fn time_left_ms(&self, ctx: &ReducerContext) -> u32 {
        let now = crate::time::now(ctx).to_micros_since_unix_epoch();
        charm_auras(ctx, self.charmed_guid)
            .iter()
            .map(|aura| aura.expires_at.to_micros_since_unix_epoch())
            .find(|&expiry| expiry != i64::MAX)
            .map_or(0, |expiry| {
                u32::try_from(expiry.saturating_sub(now) / 1_000).unwrap_or(0)
            })
    }
}

crate::character_owned!(delete, fn sweep_delete_game_charm(ctx, character_guid) {
    let charms = ctx.db.game_charm();
    charms.charmed_guid().delete(character_guid);
    charms.by_charmer().delete(character_guid);
    crate::pass::Count::Charms.changed();
});
// A charm ends when either unit leaves its Shard.
crate::character_owned!(not_transported, fn sweep_transfer_game_charm());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hold {
    Charm,
    Possession,
    /// Eyes of the Beast: the Character moves its own pet, which keeps its owner and faction.
    PetPossession,
}

impl Hold {
    fn of_aura(kind: u8, parameter: i32, source_aura: i32, spell_id: u32) -> Option<Self> {
        if kind != A_CONTROL || parameter != M_CHARM {
            return None;
        }
        match (source_aura & 0xff) as u8 {
            AURA_MOD_CHARM => Some(Self::Charm),
            AURA_AOE_CHARM if spell_id == CHAINS_OF_KELTHUZAD => Some(Self::Charm),
            AURA_MOD_POSSESS => Some(Self::Possession),
            AURA_MOD_POSSESS_PET => Some(Self::PetPossession),
            _ => None,
        }
    }

    fn of(aura: &Aura) -> Option<Self> {
        Self::of_aura(aura.eff_kind, aura.eff_p0, aura.eff_p1, aura.spell_id)
    }

    fn of_effect(effect: &SpellEffect) -> Option<Self> {
        Self::of_aura(effect.kind, effect.p0, effect.p1, effect.spell_id)
    }

    fn of_row(charm: &Charm) -> Self {
        match charm.kind {
            AURA_MOD_POSSESS => Self::Possession,
            AURA_MOD_POSSESS_PET => Self::PetPossession,
            _ => Self::Charm,
        }
    }

    fn code(self, aura: &Aura) -> u8 {
        match self {
            Self::Charm => (aura.eff_p1 & 0xff) as u8,
            Self::Possession => AURA_MOD_POSSESS,
            Self::PetPossession => AURA_MOD_POSSESS_PET,
        }
    }

    fn moves_the_unit(self) -> bool {
        self != Self::Charm
    }
}

pub(crate) fn count(ctx: &ReducerContext) -> u64 {
    crate::pass::Count::Charms.read(|| ctx.db.game_charm().count())
}

/// Creature::GetCharmSpellCooldown uses an inclusive urand in milliseconds.
pub(crate) fn slot_cooldown_ms(min_secs: u32, max_secs: u32, mut draw: impl FnMut() -> u32) -> u32 {
    let min = min_secs.saturating_mul(1000);
    let span = max_secs.saturating_mul(1000).saturating_sub(min);
    if span == 0 {
        return min;
    }
    loop {
        if let Some(offset) = super::rolls::integer_candidate(draw(), span) {
            return min + offset;
        }
    }
}

/// Whether the Aura effect charms or possesses, so its unit's charm must be projected again.
pub(super) fn projects(kind: u8, parameter: i32) -> bool {
    kind == A_CONTROL && parameter == M_CHARM
}

/// vmangos `SpellEntry::IsCharmSpell`: SPELL_AURA_MOD_CHARM or SPELL_AURA_MOD_POSSESS.
pub(crate) fn is_charm_effect(effect: &SpellEffect) -> bool {
    matches!(
        Hold::of_effect(effect),
        Some(Hold::Possession) | Some(Hold::Charm)
    ) && (effect.p1 & 0xff) as u8 != AURA_AOE_CHARM
}

/// vmangos `HandleCancelAuraOpcode`: a client that moves another unit may cancel a harmful spell
/// with a possess effect.
pub(crate) fn may_cancel_possession(
    ctx: &ReducerContext,
    character_guid: u64,
    spell_id: u32,
) -> bool {
    matches!(mover_of(ctx, character_guid), Mover::Unit(_))
        && ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(&spell_id)
            .any(|effect| Hold::of_effect(&effect).is_some_and(Hold::moves_the_unit))
}

/// Whether `unit` is a creature a Character charmed or possessed; docs/schema.md#charm. A
/// Character's own pet is player-controlled too, but it holds its owner's pet guid.
pub(crate) fn is_character_charm(unit: &WorldEntity) -> bool {
    !unit.is_player()
        && unit.has_character_owner()
        && unit.unit_flags & PLAYER_CONTROLLED != 0
        && !crate::creatures::pet_power::is_character_pet(unit)
}

/// The unit `charmer_guid` holds under charm or possession.
pub(crate) fn charm_of(ctx: &ReducerContext, charmer_guid: u64) -> Option<Charm> {
    let charms = ctx.db.game_charm();
    if count(ctx) == 0 {
        return None;
    }
    charms.by_charmer().filter(charmer_guid).next()
}

pub(crate) fn store_bar(
    ctx: &ReducerContext,
    charmed_guid: u64,
    buttons: Vec<u32>,
    spells: Vec<u32>,
) {
    if let Some(charm) = held(ctx, charmed_guid) {
        ctx.db.game_charm().charmed_guid().update(Charm {
            bar_buttons: buttons,
            bar_spells: spells,
            ..charm
        });
    }
}

/// vmangos `Unit::IsCharmed`.
pub(crate) fn is_charmed(ctx: &ReducerContext, unit_guid: u64) -> bool {
    held(ctx, unit_guid).is_some()
}

/// Whether `unit` is a creature a charm holds. vmangos gives it `PetAI`, which melees and chases
/// whatever its template's NO_MELEE and SESSILE traits say.
pub(crate) fn runs_pet_ai(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    unit.owner_guid != 0 && !unit.is_player() && is_charmed(ctx, unit.guid)
}

/// The charm that holds `charmed_guid`.
pub(crate) fn held(ctx: &ReducerContext, charmed_guid: u64) -> Option<Charm> {
    let charms = ctx.db.game_charm();
    if count(ctx) == 0 {
        return None;
    }
    charms.charmed_guid().find(charmed_guid)
}

/// The charmed creature `unit_guid` when `charmer_guid` holds it.
pub(crate) fn charmed_creature(
    ctx: &ReducerContext,
    charmer_guid: u64,
    unit_guid: u64,
) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(unit_guid)
        .filter(|unit| unit.owner_guid == charmer_guid && is_character_charm(unit))
}

/// The Character `charmer_guid` charms or possesses; vmangos lets CMSG_PET_ACTION command it.
pub(crate) fn charmed_character(
    ctx: &ReducerContext,
    charmer_guid: u64,
    unit_guid: u64,
) -> Option<WorldEntity> {
    held(ctx, unit_guid)
        .filter(|charm| charm.charmer_guid == charmer_guid)
        .and_then(|_| ctx.db.game_world_entity().guid().find(unit_guid))
        .filter(WorldEntity::is_player)
}

/// The Character `charmer_guid` holds under a charm, which CMSG_PET_ACTION commands.
pub(crate) fn commanded_character(ctx: &ReducerContext, charmer_guid: u64) -> Option<WorldEntity> {
    let charm = charm_of(ctx, charmer_guid)?;
    charmed_character(ctx, charmer_guid, charm.charmed_guid)
}

/// vmangos `Unit::GetCharmerOrOwnerPlayerOrPlayerItself` for a Character: its Character charmer,
/// else itself.
pub(crate) fn answering_character(ctx: &ReducerContext, character: &WorldEntity) -> u64 {
    held(ctx, character.guid)
        .map(|charm| charm.charmer_guid)
        .filter(|&charmer| lyracore_shared::guid::high(charmer) == 0)
        .unwrap_or(character.guid)
}

/// vmangos `Unit::GetAffectingPlayer` for a Character: `None` while a creature charms it.
pub(crate) fn affecting_character(ctx: &ReducerContext, character: &WorldEntity) -> Option<u64> {
    match held(ctx, character.guid) {
        Some(charm) => {
            (lyracore_shared::guid::high(charm.charmer_guid) == 0).then_some(charm.charmer_guid)
        }
        None => Some(character.guid),
    }
}

/// Whose movement a Character's client sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mover {
    /// The Character moves itself.
    Itself,
    /// The Character possesses this unit and moves it.
    Unit(u64),
    /// The Character is charmed: its client moves nothing.
    Nothing,
}

/// vmangos `Player::GetMover`, and nothing for a Character that is itself charmed.
pub(crate) fn mover_of(ctx: &ReducerContext, character_guid: u64) -> Mover {
    let charms = ctx.db.game_charm();
    if count(ctx) == 0 {
        return Mover::Itself;
    }
    if charms.charmed_guid().find(character_guid).is_some() {
        return Mover::Nothing;
    }
    charms
        .by_charmer()
        .filter(character_guid)
        .find(Charm::moves_the_unit)
        .map_or(Mover::Itself, |charm| Mover::Unit(charm.charmed_guid))
}

/// The Character whose client moves `unit_guid`.
pub(crate) fn possessor_of(ctx: &ReducerContext, unit_guid: u64) -> Option<u64> {
    held(ctx, unit_guid)
        .filter(Charm::moves_the_unit)
        .map(|charm| charm.charmer_guid)
}

/// vmangos moves a fleeing or confused Character or possessed creature on the server.
pub(crate) fn moves_on_its_own(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    use crate::creatures::tick::game_creature_spline;

    if unit.is_player() {
        return crate::spell::is_fleeing_or_confused(ctx, unit.guid);
    }
    // FearMovementGenerator<Creature>::Finalize returns control but leaves the
    // spline running. Unit::IsMovedByPlayer waits for that last leg to finish.
    if unit.unit_flags & POSSESSED == 0 {
        return false;
    }
    let leg = ctx.db.game_creature_spline().guid().find(unit.guid);
    crate::world::moving_leg(unit, leg.as_ref()).is_some()
        || crate::spell::is_fleeing_or_confused(ctx, unit.guid)
}

pub(crate) fn roots(aura: &Aura) -> bool {
    let state = aura.control_state_mechanic();
    crate::modifiers::holds_in_place(aura.eff_kind, state)
        && !crate::spell::flees_or_confuses(aura.eff_kind, state, aura.eff_p1)
}

fn rooted_by(auras: &[Aura]) -> bool {
    auras.iter().any(roots)
}

// A fear takes nothing from a unit that prevents fleeing, so that Aura's coming or going counts.
fn takes(aura: &Aura) -> bool {
    crate::spell::flees_or_confuses(aura.eff_kind, aura.eff_p0, aura.eff_p1)
        || crate::spell::prevents_fleeing_aura(aura)
}

fn taken_by(auras: &[Aura]) -> bool {
    crate::spell::fleeing_or_confused_by(auras)
}

/// Aura effects that root `unit_guid` or move it on its own came or went; `now` are the unit's
/// Auras, and `before` gives them as they stood before the change. A possessor's client is rooted
/// with its unit (vmangos `Unit::SetRooted`) and steers it only while it neither flees nor is
/// confused (`Unit::UpdateControl`), each sent only when that state flips.
pub(crate) fn control_auras_changed(
    ctx: &ReducerContext,
    unit_guid: u64,
    now: &[Aura],
    changed: &[&Aura],
    before: impl FnOnce() -> Vec<Aura>,
) {
    let (rooting, taking) = (
        changed.iter().any(|aura| roots(aura)),
        changed.iter().any(|aura| takes(aura)),
    );
    if !rooting && !taking {
        return;
    }
    let possessor = possessor_of(ctx, unit_guid);
    if possessor.is_none() && !taking {
        return;
    }
    let before = before();
    let flipped = |state: fn(&[Aura]) -> bool| {
        let now = state(now);
        (state(before.as_slice()) != now).then_some(now)
    };
    let rooted = rooting.then(|| flipped(rooted_by)).flatten();
    let taken = taking.then(|| flipped(taken_by)).flatten();
    // Player::Finalize stops the spline at its rendered position before returning control.
    if taken == Some(false) && lyracore_shared::guid::high(unit_guid) == 0 {
        if let Some(mut unit) = ctx.db.game_world_entity().guid().find(unit_guid) {
            use crate::creatures::tick::game_creature_spline;
            let leg = ctx.db.game_creature_spline().guid().find(unit_guid);
            if crate::world::moving_leg(&unit, leg.as_ref()).is_some() {
                crate::creatures::leg::stop(ctx, &mut unit);
                unit.update(ctx);
            }
        }
    }
    match possessor {
        Some(possessor_guid) if rooted.is_some() || taken.is_some() => {
            crate::native::motion_permit::refresh_character(ctx, possessor_guid);
            if let Some(rooted) = rooted {
                crate::native::charm::rooted(ctx, possessor_guid, unit_guid, rooted);
            }
            if let Some(taken) = taken {
                crate::native::charm::client_control(ctx, possessor_guid, unit_guid, !taken);
            }
        }
        // `FearMovementGenerator::Finalize` gives a Character its client back, which a charm or
        // possession that ended during the fear took (`native::charm::lifted`).
        None if taken.is_some()
            && lyracore_shared::guid::high(unit_guid) == 0
            && mover_of(ctx, unit_guid) == Mover::Itself =>
        {
            crate::native::motion_permit::refresh_character(ctx, unit_guid);
            crate::native::charm::client_control(ctx, unit_guid, unit_guid, taken == Some(false));
        }
        _ => {}
    }
}

// The shipped Visibility.Distance.BG overrides the core default of 533 yards.
fn pet_in_range(map_id: u32, distance_sq: f32, radii: f32) -> bool {
    let activation = if lyracore_shared::instance::BATTLEGROUND_MAPS.contains(&map_id) {
        180.0
    } else {
        crate::combat::grid_activation_distance(map_id)
    };
    let reach = activation + radii;
    distance_sq < reach * reach
}

/// vmangos `HandleSetActiveMoverOpcode`: a client that takes its Character back from its pet after
/// Eyes of the Beast dismisses a pet beyond the map's grid activation distance.
pub(crate) fn mover_returned(ctx: &ReducerContext, character_guid: u64, unit_guid: u64) {
    let Some(pet) =
        crate::creatures::pet_of(ctx, character_guid).filter(|pet| pet.guid == unit_guid)
    else {
        return;
    };
    let Some(character) = ctx.db.game_world_entity().guid().find(character_guid) else {
        return;
    };
    let radii = crate::combat::reach::bounding_radius(ctx, &pet)
        + crate::combat::reach::bounding_radius(ctx, &character);
    let near = pet.map_id == character.map_id
        && pet.instance_id == character.instance_id
        && pet_in_range(
            character.map_id,
            crate::world::distance_sq(ctx, &character, &pet),
            radii,
        );
    if !near {
        crate::creatures::dismiss_live_pet(ctx, character_guid);
    }
}

/// UNIT_FIELD_CHARM, UNIT_FIELD_CHARMEDBY and UNIT_FIELD_SUMMONEDBY as a viewer's CREATE shows
/// them. The summoner remains visible even while another unit controls the creature.
pub(crate) fn create_fields(ctx: &ReducerContext, unit: &WorldEntity) -> (u64, u64, u64) {
    if count(ctx) == 0 {
        return (0, 0, unit.owner_guid);
    }
    let charm = charm_of(ctx, unit.guid).map_or(0, |charm| charm.charmed_guid);
    match held(ctx, unit.guid) {
        Some(held) if !held.holds_own_pet() => (charm, held.charmer_guid, held.summoner_guid),
        Some(held) => (charm, held.charmer_guid, unit.owner_guid),
        None => (charm, 0, unit.owner_guid),
    }
}

/// Gives `unit_guid` the charm its Auras hold it under, or ends the one they no longer hold.
pub(super) fn project(ctx: &ReducerContext, unit_guid: u64) {
    let holding =
        auras_on(ctx, unit_guid).find_map(|aura| Hold::of(&aura).map(|hold| (hold, aura)));
    let held = ctx.db.game_charm().charmed_guid().find(unit_guid);
    match (held, holding) {
        (None, Some((hold, aura))) => land(ctx, hold, &aura),
        (Some(charm), None) => lift(ctx, &charm, true),
        _ => {}
    }
}

fn charm_auras(ctx: &ReducerContext, unit_guid: u64) -> Vec<Aura> {
    auras_on(ctx, unit_guid)
        .filter(|aura| projects(aura.eff_kind, aura.eff_p0))
        .collect()
}

pub(crate) fn holding_aura(ctx: &ReducerContext, charm: &Charm) -> Option<Aura> {
    auras_on(ctx, charm.charmed_guid).find(|aura| {
        aura.caster_guid == charm.charmer_guid
            && aura.spell_id == charm.spell_id
            && Hold::of(aura).is_some_and(|hold| hold.code(aura) == charm.kind)
    })
}

/// vmangos `Unit::RemoveCharmAuras`; false when no charm holds `charmed_guid`.
pub(crate) fn release(ctx: &ReducerContext, charmed_guid: u64) -> bool {
    let auras = charm_auras(ctx, charmed_guid);
    let held = !auras.is_empty();
    shed_auras(ctx, auras);
    // A charm whose Aura is already gone, as a repair leaves it.
    match ctx.db.game_charm().charmed_guid().find(charmed_guid) {
        Some(charm) => {
            lift(ctx, &charm, true);
            true
        }
        None => held,
    }
}

fn release_quietly(ctx: &ReducerContext, charm: &Charm) {
    lift(ctx, charm, false);
    shed_auras(ctx, charm_auras(ctx, charm.charmed_guid));
}

/// vmangos `Unit::Uncharm`: ends the charm `charmer_guid` holds.
pub(crate) fn uncharm(ctx: &ReducerContext, charmer_guid: u64) {
    if count(ctx) == 0 {
        return;
    }
    let held: Vec<u64> = ctx
        .db
        .game_charm()
        .by_charmer()
        .filter(charmer_guid)
        .map(|charm| charm.charmed_guid)
        .collect();
    for charmed_guid in held {
        release(ctx, charmed_guid);
    }
}

/// vmangos `Unit::RemoveFromWorld`: ends the charms `unit_guid` holds and the one that holds it.
pub(crate) fn left_world(ctx: &ReducerContext, unit_guid: u64) {
    let charms = ctx.db.game_charm();
    if count(ctx) == 0 {
        return;
    }
    let held: Vec<Charm> = charms
        .by_charmer()
        .filter(unit_guid)
        .chain(charms.charmed_guid().find(unit_guid))
        .collect();
    for charm in held {
        if charm.charmed_guid == unit_guid {
            release_quietly(ctx, &charm);
        } else {
            release(ctx, charm.charmed_guid);
        }
    }
}

/// Ends the charm on a creature about to die, without a victim; true when the entity changed.
pub(crate) fn release_dying(ctx: &ReducerContext, unit_guid: u64) -> bool {
    let Some(charm) = held(ctx, unit_guid) else {
        return false;
    };
    release_quietly(ctx, &charm);
    if let Some(spell) = creating_spell(&charm) {
        let rows = auras_on(ctx, charm.charmer_guid)
            .filter(|a| a.spell_id == spell)
            .collect();
        shed_auras(ctx, rows);
    }
    true
}

/// Compare Character draws on each world update, including between channel range checks.
pub(crate) fn update_characters(ctx: &ReducerContext, covers: impl Fn(u64) -> bool) {
    for charm in ctx.db.game_charm().iter() {
        if lyracore_shared::guid::high(charm.charmed_guid) != 0 {
            continue;
        }
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(charm.charmed_guid)
            .filter(|unit| !unit.dead && covers(unit.instance_id))
        else {
            continue;
        };
        let Some(aura) = charm_auras(ctx, unit.guid)
            .into_iter()
            .find(|a| a.spell_id == charm.spell_id && a.caster_guid == charm.charmer_guid)
        else {
            continue;
        };
        if aura.expires_at <= crate::time::now(ctx)
            || heartbeat::due(ctx, &charm, &aura).is_some()
            || (Hold::of_row(&charm) == Hold::Charm && body::act(ctx, &charm))
        {
            shed_auras(ctx, vec![aura]);
        }
    }
}

/// A tick of a charm Aura, including a channel range check.
/// True when the charm breaks.
pub(super) fn tick(ctx: &ReducerContext, aura: &Aura, unit: &WorldEntity) -> bool {
    if !projects(aura.eff_kind, aura.eff_p0) {
        return false;
    }
    let Some(charm) = held(ctx, unit.guid) else {
        return false;
    };
    if let Some(age) = heartbeat::due(ctx, &charm, aura) {
        return unit.is_player() || heartbeat::creature_breaks(ctx, charm, age);
    }
    false
}

// Unit::ModPossess and Aura::HandleModCharm remove the dummy holders left by
// EffectSummonPossessed. Eyes of the Beast has its own control path.
fn clears_summon(hold: Hold, spell: u32) -> bool {
    hold != Hold::PetPossession && matches!(spell, 126 | 6272 | 11403)
}

pub(crate) fn set_walk(flags: &mut u32, walking: bool) -> bool {
    let was_walking = *flags & WALK_MODE != 0;
    *flags = (*flags & !WALK_MODE) | if walking { WALK_MODE } else { 0 };
    walking != was_walking
}

fn owner_allows(hold: Hold, owner: u64, caster: u64) -> bool {
    hold != Hold::PetPossession || owner == caster
}

// SpellAuras.cpp HandleModCharm. Reserve a separate range from the summoned
// demon bar ids so two successive charms cannot reuse the client's pet name.
fn demon_identity(unit: &mut WorldEntity, aura_id: u64, timestamp: u32) {
    if unit.class() == 0 {
        unit.unit_bytes_0 |= 8 << 8;
    }
    unit.charm_pet_number = 0x4000_0000 | (aura_id as u32 & 0x3fff_ffff);
    unit.charm_name_timestamp = timestamp;
}

#[test]
fn demon_charm_supplies_a_class_and_a_distinct_name_cache_key() {
    let mut unit = crate::helpers::tests::entity(1, 0, 0, 0, 0);
    unit.unit_bytes_0 = 0x01000001;
    demon_identity(&mut unit, 1, 123);
    assert_eq!(unit.unit_bytes_0, 0x01000801);
    let first = unit.charm_pet_number;
    unit.unit_bytes_0 = 0x01000301;
    demon_identity(&mut unit, 2, 124);
    assert_eq!(unit.unit_bytes_0, 0x01000301);
    assert_ne!(first, unit.charm_pet_number);
    assert_eq!(unit.charm_name_timestamp, 124);
}

fn land(ctx: &ReducerContext, hold: Hold, aura: &Aura) {
    let entities = ctx.db.game_world_entity();
    let (Some(unit), Some(charmer)) = (
        entities.guid().find(aura.target_guid),
        entities.guid().find(aura.caster_guid),
    ) else {
        return;
    };
    // The cast Gate refuses these; a charm that lands on one anyway holds nothing.
    let refused = unit.guid == charmer.guid
        || unit.dead
        || (hold.moves_the_unit() && !charmer.is_player())
        || !owner_allows(hold, unit.owner_guid, charmer.guid);
    if refused {
        return;
    }
    // A Character holds one unit; Chains of Kel'Thuzad holds every Character it reached.
    if charmer.is_player() {
        uncharm(ctx, charmer.guid);
    }

    // vmangos `ModPossessPet` leaves the pet's fight alone.
    if hold != Hold::PetPossession {
        let summons = auras_on(ctx, unit.guid)
            .filter(|row| row.id != aura.id && clears_summon(hold, row.spell_id))
            .collect();
        shed_auras(ctx, summons);
        crate::creatures::pet::call_off(ctx, unit.guid);
        super::interrupt_cast(ctx, unit.guid);
        crate::combat::disengage_keeping_tag(ctx, unit.guid);
    }
    let Some(mut unit) = entities.guid().find(unit.guid) else {
        return;
    };
    let (heartbeat_bp, heartbeat_due_ms) = heartbeat::at_landing(ctx, &unit, &charmer, aura);
    let charm = ctx.db.game_charm().insert(Charm {
        charmed_guid: unit.guid,
        charmer_guid: charmer.guid,
        spell_id: aura.spell_id,
        kind: hold.code(aura),
        own_faction: unit.faction_template,
        heartbeat_bp,
        bar_buttons: Vec::new(),
        bar_spells: if unit.is_player() && hold == Hold::Charm {
            body::spellbook(ctx, unit.guid)
        } else {
            Vec::new()
        },
        heartbeat_due_ms,
        summoner_guid: unit.owner_guid,
        own_control_flags: unit.unit_flags & (PLAYER_CONTROLLED | PVP),
        camera_reset: false,
        next_cast_ms: 0,
    });
    crate::pass::Count::Charms.changed();
    if charm.kind == AURA_MOD_CHARM {
        crate::creatures::eventai::mobility::charm_changed(ctx, unit.guid, true);
    }
    if hold != Hold::PetPossession {
        unit.faction_template = charmer.faction_template;
    }
    let mut walk_change = None;
    if hold.moves_the_unit() {
        // Spawn and MoveSplineInit::Launch retain the last gait, including while idle.
        let walking = charmer.movement_flags & WALK_MODE != 0;
        if set_walk(&mut unit.movement_flags, walking) {
            walk_change = Some(walking);
        }
    }
    if unit.is_player() {
        if !charmer.is_player() {
            unit.unit_flags &= !PLAYER_CONTROLLED;
        }
    } else {
        crate::creatures::leg::stop(ctx, &mut unit);
        // vmangos resets the motion master on release, so a freed patroller goes to its spawn.
        crate::creatures::patrol::forget(ctx, unit.guid);
        // A charm's hit puts the creature in combat, which stands it up, ends its emote state and
        // dismounts it (vmangos `Creature::OnEnterCombat`); every MOD_CHARM spell at build 5875
        // has that threat. A possession's hit does not: its possessor's first move stands it up
        // (`WorldEntity::rise_on_move`). The rest trait stays, so a freed creature that evades
        // rests again at home.
        if hold == Hold::Charm {
            unit.leave_rest();
            if charmer.is_player()
                && charmer.class() == 9
                && ctx
                    .db
                    .game_creature_template()
                    .entry()
                    .find(unit.entry)
                    .is_some_and(|template| template.creature_type == 3)
            {
                demon_identity(&mut unit, aura.id, crate::time::now_secs(ctx) as u32);
            }
        }
        if hold != Hold::PetPossession {
            unit.owner_guid = charmer.guid;
            unit.unit_flags &= !PLAYER_CONTROLLED;
            if charmer.is_player() {
                unit.unit_flags |= PLAYER_CONTROLLED;
            }
        }
    }
    if hold.moves_the_unit() {
        unit.unit_flags |= POSSESSED;
        // The possessing client's clock replaces the server's.
        unit.last_move_ms = 0;
    }
    unit.target_guid = 0;
    let unit = unit.update(ctx);
    if charmer.is_player() && hold != Hold::PetPossession {
        let (command, react) = if hold == Hold::Charm {
            (CMD_FOLLOW, REACT_DEFENSIVE)
        } else {
            (CMD_STAY, REACT_PASSIVE)
        };
        crate::creatures::pet::give_orders(ctx, charmer.guid, command, react);
        if !unit.is_player() {
            crate::creatures::pet_spell::charm_built(ctx, &unit, hold == Hold::Possession);
        }
    }
    heartbeat::arm(ctx, &unit, &charm);
    crate::native::charm::landed(ctx, &charm, &unit);
    if let Some(walking) = walk_change {
        crate::native::charm::walk_mode(ctx, unit.guid, walking);
    }
    refresh_motion_permits(ctx, &charm);
    crate::native::health::send(ctx, &unit);
    if unit.is_player() && hold == Hold::Charm {
        body::taken(ctx, &charm, &unit);
    }
}

fn mind_exhaustion(hold: Hold, entry: u32) -> bool {
    hold == Hold::Possession && entry == 16803
}

fn lift(ctx: &ReducerContext, charm: &Charm, turns_on_charmer: bool) {
    crate::aoi::leave_cell(charm.charmer_guid, || free(ctx, charm, turns_on_charmer));
    // vmangos `Player::UnsummonPossessedMinion`: the pet that made way for the minion comes back.
    if creating_spell(charm).is_some() {
        crate::creatures::restore_hunter_pet(ctx, charm.charmer_guid);
        crate::creatures::current_summon::restore(ctx, charm.charmer_guid);
    }
}

/// The spell that created the possessed unit for its Player.
fn creating_spell(charm: &Charm) -> Option<u32> {
    possessed::creator(
        Hold::of_row(charm),
        charm.spell_id,
        lyracore_shared::guid::high(charm.charmer_guid) == 0,
    )
}

/// Restores the unit; `turns_on_charmer` makes a freed creature attack its former charmer.
fn free(ctx: &ReducerContext, charm: &Charm, turns_on_charmer: bool) {
    if charm.kind == AURA_MOD_CHARM {
        crate::creatures::eventai::mobility::charm_changed(ctx, charm.charmed_guid, false);
    }
    ctx.db
        .game_charm()
        .charmed_guid()
        .delete(charm.charmed_guid);
    crate::pass::Count::Charms.changed();
    let entities = ctx.db.game_world_entity();
    let hold = Hold::of_row(charm);
    let charmer = entities.guid().find(charm.charmer_guid);
    let charmer_commands =
        lyracore_shared::guid::high(charm.charmer_guid) == 0 && hold != Hold::PetPossession;
    if charmer_commands {
        crate::creatures::pet::forget_orders(ctx, charm.charmer_guid);
    }
    let Some(unit) = entities.guid().find(charm.charmed_guid) else {
        crate::native::charm::lifted(ctx, charm, None);
        refresh_motion_permits(ctx, charm);
        return;
    };
    if hold == Hold::PetPossession {
        lift_pet_possession(ctx, charm, unit);
        return;
    }
    // vmangos `HandleModCharm` does this for a creature, `ModPossess` for any unit.
    let retained = if !unit.is_player() || hold == Hold::Possession {
        remove_attackers_threat(
            ctx,
            charm,
            hold == Hold::Possession && turns_on_charmer && !unit.dead,
        )
    } else {
        Vec::new()
    };
    crate::creatures::pet::call_off(ctx, unit.guid);
    super::interrupt_cast(ctx, unit.guid);
    crate::combat::disengage_keeping_tag(ctx, unit.guid);
    // ModPossess stops combat but only HandleModCharm also deletes hostile references.
    for attacker in retained {
        crate::threat::add_charm_threat(ctx, attacker, unit.guid, 0);
    }
    let stays_in_combat = unit.is_player()
        && hold == Hold::Charm
        && !unit.dead
        && charmer
            .as_ref()
            .is_some_and(|charmer| !charmer.dead && charmer.unit_flags & IN_COMBAT != 0);
    let Some(mut unit) = entities.guid().find(unit.guid) else {
        return;
    };
    let resume_run = hold == Hold::Possession && set_walk(&mut unit.movement_flags, false);
    restore(ctx, &mut unit, charm, hold);
    let unit = unit.update(ctx);
    if hold.moves_the_unit() && !unit.is_player() {
        // Observers last saw the possessing client's movement; a zero-length leg ends it here.
        crate::creatures::leg::park(ctx, &unit);
    }
    if charmer_commands && !unit.is_player() {
        crate::creatures::pet_spell::charm_ended(ctx, &unit);
    }
    crate::native::charm::lifted(ctx, charm, Some(&unit));
    if resume_run {
        crate::native::charm::walk_mode(ctx, unit.guid, false);
    }
    refresh_motion_permits(ctx, charm);
    crate::native::health::send(ctx, &unit);
    if !unit.is_player() && !unit.dead && mind_exhaustion(hold, unit.entry) {
        if let Err(err) = super::cast_triggered(ctx, unit.guid, 29051, unit.level as u8, unit.guid)
        {
            spacetimedb::log::info!("Mind Exhaustion failed for {}: {err}", unit.guid);
        }
    }
    // vmangos `HandleModCharm` keeps a freed Character and its living, fighting charmer in combat;
    // `ModPossess` stops a possessed one's combat.
    if stays_in_combat {
        crate::combat::enter_combat(ctx, unit.guid);
        crate::combat::enter_combat(ctx, charm.charmer_guid);
    }
    if let Some(charmer) = charmer.filter(|charmer| {
        turns_on_charmer
            && !unit.is_player()
            && !unit.dead
            && !charmer.dead
            && crate::combat::may_harm(ctx, &unit, charmer)
    }) {
        // vmangos `AttackedBy(caster)` and `AddThreat(caster, GetMaxHealth())`.
        crate::creatures::eventai::movement::end_return(ctx, unit.guid);
        crate::combat::arm_creature_engagement(ctx, unit.guid, charmer.guid, false);
        crate::threat::add_charm_threat(ctx, unit.guid, charmer.guid, unit.max_health);
    }
}

fn restore(ctx: &ReducerContext, unit: &mut WorldEntity, charm: &Charm, hold: Hold) {
    unit.faction_template = charm.own_faction;
    unit.charm_pet_number = 0;
    unit.unit_flags &= !POSSESSED;
    if unit.is_player() {
        unit.unit_flags |= PLAYER_CONTROLLED;
    } else {
        unit.owner_guid = charm.summoner_guid;
        unit.unit_flags &= !PLAYER_CONTROLLED;
        // vmangos clears the PvP flag its charmer gave it unless the creature is PvP by itself.
        let own_pvp = ctx
            .db
            .game_creature_template()
            .entry()
            .find(unit.entry)
            .map_or(0, |template| template.unit_flags & PVP);
        unit.unit_flags = (unit.unit_flags & !PVP) | own_pvp;
        if charm.summoner_guid != 0 {
            unit.unit_flags |= charm.own_control_flags;
        }
    }
    if hold.moves_the_unit() {
        // The possessing client's clock leaves with it.
        unit.last_move_ms = if unit.is_player() {
            0
        } else {
            crate::time::now_ms_u32(ctx)
        };
        if !unit.is_player() {
            unit.movement_flags &= !lyracore_shared::movement_flags::MOVING;
        }
    }
    // vmangos `StopMoving`: a body the charm moved stops where its client draws it.
    if unit.is_player() && hold == Hold::Charm {
        crate::creatures::leg::stop(ctx, unit);
    }
    unit.target_guid = 0;
}

/// vmangos `ModPossessPet` unapply: the pet stays its owner's and keeps its fight.
fn lift_pet_possession(ctx: &ReducerContext, charm: &Charm, mut pet: WorldEntity) {
    pet.unit_flags &= !POSSESSED;
    pet.last_move_ms = crate::time::now_ms_u32(ctx);
    pet.movement_flags &= !lyracore_shared::movement_flags::MOVING;
    let pet = pet.update(ctx);
    crate::creatures::leg::park(ctx, &pet);
    crate::native::charm::lifted(ctx, charm, Some(&pet));
    refresh_motion_permits(ctx, charm);
}

/// vmangos `Unit::RemoveAttackersThreat`: each creature attacking the freed unit drops its threat
/// on it and gains one threat on its former charmer.
fn remove_attackers_threat(ctx: &ReducerContext, charm: &Charm, retain: bool) -> Vec<u64> {
    let mut retained = Vec::new();
    for attack in ctx
        .db
        .game_melee_attack()
        .by_target()
        .filter(&charm.charmed_guid)
    {
        let attacker = attack.attacker_guid;
        if attacker == charm.charmer_guid || lyracore_shared::guid::high(attacker) == 0 {
            continue;
        }
        if retain
            && ctx
                .db
                .game_threat()
                .by_creature()
                .filter(&attacker)
                .any(|row| row.source_guid == charm.charmed_guid)
        {
            retained.push(attacker);
        }
        crate::threat::add_charm_threat(ctx, attacker, charm.charmer_guid, 1);
    }
    retained
}

fn refresh_motion_permits(ctx: &ReducerContext, charm: &Charm) {
    for guid in [charm.charmer_guid, charm.charmed_guid] {
        if lyracore_shared::guid::high(guid) == 0 {
            crate::native::motion_permit::refresh_character(ctx, guid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::spell::taxonomy::M_POLY;

    #[test]
    fn only_pet_possession_requires_the_summoner_to_cast() {
        assert!(owner_allows(Hold::Charm, 17, 23));
        assert!(owner_allows(Hold::Possession, 17, 23));
        assert!(!owner_allows(Hold::PetPossession, 17, 23));
        assert!(owner_allows(Hold::PetPossession, 17, 17));
    }

    #[test]
    fn charm_cooldowns_draw_inclusive_milliseconds_and_reject_out_of_range_samples() {
        assert_eq!(slot_cooldown_ms(3, 5, || 0), 3000);
        assert_eq!(slot_cooldown_ms(3, 5, || 2000), 5000);
        let mut draws = [2001, 1234].into_iter();
        assert_eq!(slot_cooldown_ms(3, 5, || draws.next().unwrap()), 4234);
        assert_eq!(slot_cooldown_ms(0, 0, || unreachable!()), 0);
    }

    #[test]
    fn charm_and_possession_clear_only_the_summon_possessed_holders() {
        for spell in [126, 6272, 11403] {
            assert!(clears_summon(Hold::Charm, spell));
            assert!(clears_summon(Hold::Possession, spell));
            assert!(!clears_summon(Hold::PetPossession, spell));
        }
        assert!(!clears_summon(Hold::Possession, 605));
    }

    #[test]
    fn only_possession_of_an_understudy_ends_with_mind_exhaustion() {
        assert!(mind_exhaustion(Hold::Possession, 16803));
        assert!(!mind_exhaustion(Hold::Charm, 16803));
        assert!(!mind_exhaustion(Hold::Possession, 16804));
    }
    #[test]
    fn possession_changes_only_walk_mode_and_only_on_a_transition() {
        use lyracore_shared::movement_flags::ROOT;
        let mut flags = ROOT;
        assert!(set_walk(&mut flags, true));
        assert_eq!(flags, ROOT | WALK_MODE);
        assert!(!set_walk(&mut flags, true));
        assert!(set_walk(&mut flags, false));
        assert_eq!(flags, ROOT);
        assert!(!set_walk(&mut flags, false));
    }

    #[test]
    fn pet_return_uses_the_configured_map_distance_and_excludes_the_outer_boundary() {
        for (map, distance) in [
            (0, 100.0_f32),
            (33, 170.0),
            (30, 180.0),
            (489, 180.0),
            (529, 180.0),
        ] {
            assert!(pet_in_range(map, (distance + 0.5).powi(2), 0.75));
            assert!(!pet_in_range(map, (distance + 0.75).powi(2), 0.75));
        }
    }

    #[test]
    fn only_a_charm_control_aura_charms_and_an_area_charm_only_for_chains_of_kelthuzad() {
        let hold = |source, spell| Hold::of_aura(A_CONTROL, M_CHARM, source, spell);
        assert_eq!(hold(6, 1098), Some(Hold::Charm));
        assert_eq!(hold(2, 605), Some(Hold::Possession));
        assert_eq!(hold(128, 1002), Some(Hold::PetPossession));
        assert_eq!(hold(177, CHAINS_OF_KELTHUZAD), Some(Hold::Charm));
        assert_eq!(hold(177, 26740), None);
        assert_eq!(hold(177, 28225), None);
        assert_eq!(Hold::of_aura(A_CONTROL, M_POLY, 6, 1098), None);
    }

    #[test]
    fn a_charm_spell_is_a_charm_or_a_possession_and_not_the_area_charm_or_eyes_of_the_beast() {
        let effect = |source: i32, spell_id| SpellEffect {
            kind: A_CONTROL,
            p0: M_CHARM,
            p1: source,
            ..SpellEffect::blank(spell_id, 0)
        };
        assert!(is_charm_effect(&effect(6, 1098)));
        assert!(is_charm_effect(&effect(2, 605)));
        assert!(!is_charm_effect(&effect(128, 1002)));
        assert!(!is_charm_effect(&effect(177, CHAINS_OF_KELTHUZAD)));
    }
}
