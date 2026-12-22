//! The action bar of a Character's pet or charmed creature, the spells it knows, its commanded
//! casts and its autocast.

use lyracore_shared::spell::taxonomy::{
    A_MOD_DAMAGE_DONE_FLAT, CAST_FLAG_PET_COMBAT_BUFF, T_AREA_ALLY, T_AREA_ENEMY,
    T_AREA_NOT_HOSTILE, T_CHAIN_ALLY, T_CHAIN_ENEMY, T_TARGET_GROUP_CLASS, T_TARGET_SUBGROUP,
};
use lyracore_shared::spell_custom::FACE_TARGET;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, Timestamp};

use super::catalogue::{game_creature_charm_spell, game_pet_create_spell, CreatureCharmSpell};
use super::hunter_pet::PetKind;
use super::pet::{
    CMD_ATTACK, CMD_FOLLOW, CMD_STAY, REACT_AGGRESSIVE, REACT_DEFENSIVE, REACT_PASSIVE,
};
use crate::combat::reach::{in_melee_reach, MeleeBody};
use crate::spell::cast::resolve::LoadedSpell;
use crate::spell::{
    CastGateRefusal, CastRefusalReason, CastRequest, CreatureSpellCasterAdmission, A_CONTROL,
    A_MOD_SPEED, E_DAMAGE, E_HEAL, KIND_AURA_BIT, M_POLY, M_STUN, SPELL_ATTR_PASSIVE, T_PARTY_AREA,
    T_RAID_AREA, T_SELF, T_TARGET_ALLY, T_TARGET_ANY, T_TARGET_ENEMY,
};
use crate::{
    game_melee_attack, game_spell, game_spell_cd, game_spell_chain, game_world_entity, Spell,
    SpellEffect, WorldEntity,
};

// vmangos `ActiveStates`: the state byte of a pet bar button and of a known spell.
const ACT_PASSIVE: u8 = 0x01;
const ACT_DISABLED: u8 = 0x81;
const ACT_ENABLED: u8 = 0xC1;
pub(crate) const ACT_COMMAND: u8 = 0x07;
pub(crate) const ACT_REACTION: u8 = 0x06;

pub(crate) const BAR_BUTTONS: usize = 10;

const SPELL_ATTR_CANCELS_AUTO_ATTACK_COMBAT: u32 = 0x0010_0000;
const SPELL_ATTR_EX_NO_AUTOCAST_AI: u32 = 0x0002_0000;
const SPELL_ATTR_EX_EXCLUDE_CASTER: u32 = 0x0008_0000;

/// A pet's Pet Bar, kept while the pet is away; docs/schema.md says how a row finds its pet.
#[table(
    accessor = game_pet_bar,
    index(accessor = by_owner, btree(columns = [owner_guid]))
)]
pub struct PetBar {
    #[primary_key]
    #[auto_inc]
    id: u64,
    owner_guid: u64,
    /// Zero for a summoned pet.
    hunter_pet_id: u64,
    creature_entry: u32,
    /// The ten buttons, each `action | state << 24`.
    buttons: Vec<u32>,
    /// The spells the pet knows, each `spell | state << 24`.
    spells: Vec<u32>,
    /// Whether this pet was its owner's last pet out, so the pet GUID's cooldowns are its.
    last_out: bool,
    /// Absolute deadlines while another pet uses the live GUID, or during Transfer.
    #[default(None::<Vec<SavedPetCooldown>>)]
    cooldowns: Option<Vec<SavedPetCooldown>>,
    // Summoned pets keep their identity with their per-owner, per-entry bar.
    #[default("")]
    demon_name: String,
    #[default(0u32)]
    name_timestamp: u32,
}

#[derive(spacetimedb::SpacetimeType)]
pub struct SavedPetCooldown {
    spell_id: u32,
    ready_at: spacetimedb::Timestamp,
    category: u32,
    category_ready_micros: i64,
}

#[derive(spacetimedb::SpacetimeType)]
pub(crate) struct LegacyPetBar {
    id: u64,
    owner_guid: u64,
    hunter_pet_id: u64,
    creature_entry: u32,
    buttons: Vec<u32>,
    spells: Vec<u32>,
    last_out: bool,
}

impl From<LegacyPetBar> for PetBar {
    fn from(row: LegacyPetBar) -> Self {
        Self {
            id: row.id,
            owner_guid: row.owner_guid,
            hunter_pet_id: row.hunter_pet_id,
            creature_entry: row.creature_entry,
            buttons: row.buttons,
            spells: row.spells,
            last_out: row.last_out,
            cooldowns: None,
            demon_name: String::new(),
            name_timestamp: 0,
        }
    }
}

/// The autocast due time of a pet in the world; docs/schema.md#pet-autocast says how it moves.
#[table(
    accessor = game_pet_autocast,
    name = "volatile_game_pet_autocast",
    index(accessor = by_due, btree(columns = [due_micros])),
    index(accessor = by_allies_due, btree(columns = [allies_due_micros]))
)]
pub struct PetAutocast {
    #[primary_key]
    pub pet_guid: u64,
    /// Unix microseconds; `NEVER_DUE` while no switched-on spell can be cast without a victim.
    pub due_micros: u64,
    #[default(0u64)]
    pub allies_due_micros: u64,
    #[default(None::<Vec<u64>>)]
    pub ally_guids: Option<Vec<u64>>,
}

pub(crate) const NEVER_DUE: u64 = u64::MAX;

// One pending wake per pet. A new identity protects a replacement timer
// when an earlier callback and a cast completion share the same deadline.
#[table(
    accessor = game_pet_cast_wake,
    name = "volatile_game_pet_cast_wake",
    scheduled(wake_pet_cast),
)]
pub struct PetCastWake {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub pet_guid: u64,
}

crate::outside_table_catalog!(game_pet_bar, game_pet_autocast, game_pet_cast_wake);

fn arm_cast(ctx: &ReducerContext, pet_guid: u64, due: u64) {
    let wakes = ctx.db.game_pet_cast_wake();
    wakes.pet_guid().delete(pet_guid);
    if let Ok(micros) = i64::try_from(due) {
        wakes.insert(PetCastWake {
            scheduled_id: 0,
            scheduled_at: crate::time::schedule_time(
                ctx,
                Timestamp::from_micros_since_unix_epoch(micros),
            ),
            pet_guid,
        });
    }
}

#[reducer]
pub(crate) fn wake_pet_cast(ctx: &ReducerContext, wake: PetCastWake) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_pet_cast_wake()
        .scheduled_id()
        .delete(wake.scheduled_id);
    cast_if_due(ctx, wake.pet_guid);
}

pub(crate) fn cast_if_due(ctx: &ReducerContext, pet_guid: u64) {
    let now = crate::time::now_micros(ctx);
    if ctx
        .db
        .game_pet_autocast()
        .pet_guid()
        .find(pet_guid)
        .is_some_and(|row| row.due_micros <= now)
    {
        super::cycle::visit_autocaster(ctx, pet_guid, now);
    }
}

/// WorldRunnable aims for a 50 ms update. A blocked or instant cast cannot
/// spin at the current timestamp. Cast times and cooldowns have exact deadlines.
fn next_cast_visit(now: u64, due: u64) -> u64 {
    if due <= now {
        now.saturating_add(50_000)
    } else {
        due
    }
}

crate::character_owned!(delete, fn sweep_delete_game_pet_bar(ctx, character_guid) {
    let bars: Vec<u64> = ctx
        .db
        .game_pet_bar()
        .by_owner()
        .filter(&character_guid)
        .map(|row| row.id)
        .collect();
    for id in bars {
        ctx.db.game_pet_bar().id().delete(id);
    }
    forget_cooldowns(ctx, super::pet::last_pet_guid(ctx,character_guid));
});
crate::character_owned!(transfer, fn sweep_transfer_game_pet_bar(ctx, character_guid, io) {
    crate::transfer::move_rows(
        ctx,
        io,
        || {
            ctx.db
                .game_pet_bar()
                .by_owner()
                .filter(character_guid)
                .map(|mut row| {
                    if row.last_out {
                        row.save_cooldowns(ctx, super::pet::last_pet_guid(ctx,character_guid));
                    }
                    row
                })
                .collect()
        },
        |ctx, mut row: PetBar| {
            row.id = 0;
            ctx.db.game_pet_bar().insert(row);
        },
    );
});

const fn button(action: u32, state: u8) -> u32 {
    (action & 0x00FF_FFFF) | (state as u32) << 24
}

pub(super) const fn action_of(button: u32) -> u32 {
    button & 0x00FF_FFFF
}

const fn state_of(button: u32) -> u8 {
    (button >> 24) as u8
}

/// vmangos `UnitActionBarEntry::IsActionBarForSpell`.
pub(crate) const fn holds_spell(button: u32) -> bool {
    matches!(state_of(button), ACT_PASSIVE | ACT_DISABLED | ACT_ENABLED)
}

const fn is_command_or_reaction(button: u32) -> bool {
    matches!(state_of(button), ACT_COMMAND | ACT_REACTION)
}

/// vmangos `CharmInfo::InitPetActionBar`: three commands, four spell buttons, three reactions.
const NEW_BAR: [u32; BAR_BUTTONS] = [
    button(CMD_ATTACK as u32, ACT_COMMAND),
    button(CMD_FOLLOW as u32, ACT_COMMAND),
    button(CMD_STAY as u32, ACT_COMMAND),
    button(0, ACT_DISABLED),
    button(0, ACT_DISABLED),
    button(0, ACT_DISABLED),
    button(0, ACT_DISABLED),
    button(REACT_AGGRESSIVE as u32, ACT_REACTION),
    button(REACT_DEFENSIVE as u32, ACT_REACTION),
    button(REACT_PASSIVE as u32, ACT_REACTION),
];

/// A spell's first rank and its rank number; a spell outside a chain is its own first rank.
type Chain<'a> = &'a dyn Fn(u32) -> (u32, u8);

/// The bar and known spells of one pet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Bar {
    pub(crate) buttons: [u32; BAR_BUTTONS],
    pub(crate) spells: Vec<u32>,
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            buttons: NEW_BAR,
            spells: Vec::new(),
        }
    }
}

/// What a charm's bar needs to know of one spell of the creature's charm spell slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CharmSpell {
    spell_id: u32,
    passive: bool,
    /// vmangos `SpellEntry::IsCharmSpell`: known, and kept off the bar since patch 1.10.
    charms: bool,
    /// Harmful, or each implicit target A the caster or none (`only_self_cast`): the spells
    /// vmangos lets a charm autocast.
    autocast: bool,
}

impl Bar {
    fn knowing(buttons: [u32; BAR_BUTTONS], spells: &[CharmSpell]) -> Self {
        Self {
            buttons,
            spells: spells
                .iter()
                .map(|spell| {
                    let state = if spell.passive {
                        ACT_PASSIVE
                    } else {
                        ACT_DISABLED
                    };
                    button(spell.spell_id, state)
                })
                .collect(),
        }
    }

    /// vmangos `CharmInfo::InitCharmCreateSpells`: a pet's bar with each castable slot spell.
    fn of_charm(spells: &[CharmSpell], chain: Chain<'_>) -> Self {
        let mut bar = Self::knowing(NEW_BAR, spells);
        for spell in spells
            .iter()
            .filter(|spell| !spell.passive && !spell.charms)
        {
            let state = if spell.autocast {
                ACT_DISABLED
            } else {
                ACT_PASSIVE
            };
            bar.place(spell.spell_id, state, chain);
        }
        bar
    }

    /// vmangos `CharmInfo::InitPossessCreateSpells`: Attack, then each castable spell.
    fn of_possession(spells: &[CharmSpell], chain: Chain<'_>) -> Self {
        let mut buttons = [button(0, ACT_PASSIVE); BAR_BUTTONS];
        buttons[0] = button(CMD_ATTACK as u32, ACT_COMMAND);
        let mut bar = Self::knowing(buttons, spells);
        for spell in spells
            .iter()
            .filter(|spell| !spell.passive && !spell.charms)
        {
            bar.place(spell.spell_id, ACT_PASSIVE, chain);
        }
        bar
    }

    fn known(&self, spell_id: u32) -> Option<u8> {
        self.spells
            .iter()
            .find(|&&known| action_of(known) == spell_id)
            .map(|&known| state_of(known))
    }

    pub(crate) fn knows(&self, spell_id: u32) -> bool {
        self.known(spell_id).is_some()
    }

    fn autocast_spells(&self) -> impl Iterator<Item = u32> + '_ {
        self.spells
            .iter()
            .filter(|&&known| state_of(known) == ACT_ENABLED)
            .map(|&known| action_of(known))
    }

    pub(super) fn passives(&self) -> impl Iterator<Item = u32> + '_ {
        self.spells
            .iter()
            .filter(|&&known| state_of(known) == ACT_PASSIVE)
            .map(|&known| action_of(known))
    }

    /// vmangos `Pet::m_petSpells`: the bar's spells, then each of `passives` the bar does not know.
    pub(crate) fn with_passives(mut self, passives: impl IntoIterator<Item = u32>) -> Self {
        for spell_id in passives {
            if !self.knows(spell_id) {
                self.spells.push(button(spell_id, ACT_PASSIVE));
            }
        }
        self
    }

    /// Every spell the pet knows, passive or not.
    pub(super) fn known_spells(&self) -> impl Iterator<Item = u32> + '_ {
        self.spells.iter().map(|&known| action_of(known))
    }

    /// The spells that count against vmangos `ACTIVE_SPELLS_MAX`.
    pub(super) fn active_spells(&self) -> impl Iterator<Item = u32> + '_ {
        self.spells
            .iter()
            .filter(|&&known| state_of(known) != ACT_PASSIVE)
            .map(|&known| action_of(known))
    }

    /// vmangos `Pet::CleanupActionBar`: a button whose spell the pet does not know is emptied.
    fn empty_unknown_buttons(&mut self) {
        let spells = &self.spells;
        for listed in &mut self.buttons {
            let action = action_of(*listed);
            if action != 0
                && holds_spell(*listed)
                && !spells.iter().any(|&known| action_of(known) == action)
            {
                *listed = button(0, ACT_DISABLED);
            }
        }
    }

    /// A Character Migration's saved pet: the spells that exist in a spell state, and the ten saved
    /// buttons in known states (else a new bar), each spell button showing its spell's state.
    fn migrated(spells: &[u32], buttons: &[u32], exists: &dyn Fn(u32) -> bool) -> Self {
        let mut bar = Self {
            buttons: <[u32; BAR_BUTTONS]>::try_from(buttons)
                .ok()
                .filter(|saved| {
                    saved
                        .iter()
                        .all(|&listed| holds_spell(listed) || is_command_or_reaction(listed))
                })
                .unwrap_or(NEW_BAR),
            spells: Vec::new(),
        };
        for &known in spells {
            if holds_spell(known) && exists(action_of(known)) && !bar.knows(action_of(known)) {
                bar.spells.push(known);
            }
        }
        bar.empty_unknown_buttons();
        let known: Vec<u32> = bar.spells.clone();
        for listed in &mut bar.buttons {
            if let Some(&spell) = known
                .iter()
                .find(|&&spell| holds_spell(*listed) && action_of(spell) == action_of(*listed))
            {
                *listed = spell;
            }
        }
        bar
    }

    /// vmangos `HandlePetUnlearnOpcode`: the pet knows no spell and its spell buttons are empty.
    fn forget_spells(&mut self) -> Vec<u32> {
        let forgotten = self.known_spells().collect();
        self.spells.clear();
        self.empty_unknown_buttons();
        forgotten
    }

    /// vmangos `Pet::AddSpell`: a higher rank takes the known rank's place and autocast state.
    fn learn(&mut self, spell_id: u32, passive: bool, chain: Chain<'_>) -> bool {
        if self.knows(spell_id) {
            return false;
        }
        let (first, rank) = chain(spell_id);
        let mut state = if passive { ACT_PASSIVE } else { ACT_DISABLED };
        if let Some(at) = self
            .spells
            .iter()
            .position(|&known| chain(action_of(known)).0 == first)
        {
            let known = self.spells[at];
            if chain(action_of(known)).1 >= rank {
                return false;
            }
            state = state_of(known);
            self.spells.remove(at);
        }
        self.spells.push(button(spell_id, state));
        if !passive {
            self.place(spell_id, state, chain);
        }
        true
    }

    /// vmangos `CharmInfo::AddSpellToActionBar`: another rank's button, else the first empty one.
    fn place(&mut self, spell_id: u32, state: u8, chain: Chain<'_>) {
        let first = chain(spell_id).0;
        if let Some(listed) = self.buttons.iter_mut().find(|listed| {
            action_of(**listed) != 0
                && holds_spell(**listed)
                && chain(action_of(**listed)).0 == first
        }) {
            *listed = button(spell_id, state_of(*listed));
        } else if let Some(empty) = self
            .buttons
            .iter_mut()
            .find(|empty| action_of(**empty) == 0 && holds_spell(**empty))
        {
            *empty = button(spell_id, state);
        }
    }

    /// vmangos `Pet::ToggleAutocast`: a passive or unknown spell keeps its state.
    fn set_known_autocast(&mut self, spell_id: u32, on: bool) -> bool {
        let Some(known) = self
            .spells
            .iter_mut()
            .find(|known| action_of(**known) == spell_id && state_of(**known) != ACT_PASSIVE)
        else {
            return false;
        };
        *known = button(spell_id, if on { ACT_ENABLED } else { ACT_DISABLED });
        true
    }

    /// CMSG_PET_SPELL_AUTOCAST: the known spell and its first bar button take the state.
    pub(crate) fn set_autocast(&mut self, spell_id: u32, on: bool) -> bool {
        if !self.set_known_autocast(spell_id, on) {
            return false;
        }
        let state = if on { ACT_ENABLED } else { ACT_DISABLED };
        if let Some(listed) = self
            .buttons
            .iter_mut()
            .find(|listed| action_of(**listed) == spell_id && holds_spell(**listed))
        {
            *listed = button(spell_id, state);
        }
        true
    }

    /// vmangos `HandlePetSetAction` for `(position, button)` changes; false changes nothing.
    pub(crate) fn set_actions(&mut self, changes: &[(u32, u32)]) -> bool {
        if changes
            .iter()
            .any(|&(position, _)| position as usize >= BAR_BUTTONS)
        {
            return false;
        }
        let moves_command = changes
            .iter()
            .any(|&(_, data)| is_command_or_reaction(data));
        if moves_command {
            // vmangos refuses a lone change that carries a command or reaction button.
            let &[(first_at, first), (second_at, second)] = changes else {
                return false;
            };
            let swaps = |data: u32, from: u32| {
                !is_command_or_reaction(data) || self.buttons[from as usize] == data
            };
            if !swaps(first, second_at) || !swaps(second, first_at) {
                return false;
            }
        }
        for &(position, data) in changes {
            let (spell_id, state) = (action_of(data), state_of(data));
            if holds_spell(data) && spell_id != 0 && !self.knows(spell_id) {
                continue;
            }
            if spell_id != 0 && matches!(state, ACT_ENABLED | ACT_DISABLED) {
                self.set_known_autocast(spell_id, state == ACT_ENABLED);
            }
            self.buttons[position as usize] = data;
        }
        true
    }
}

pub(super) fn spell_chain(ctx: &ReducerContext, spell_id: u32) -> (u32, u8) {
    ctx.db
        .game_spell_chain()
        .spell_id()
        .find(spell_id)
        .map_or((spell_id, 0), |chain| (chain.first_spell, chain.rank))
}

/// Which of its owner's bars is a live pet's: a Hunter pet's `pet_id`, else the creature entry.
#[derive(Clone, Copy)]
pub(super) struct BarOwner {
    pub(super) hunter_pet_id: u64,
    pub(super) creature_entry: u32,
}

impl BarOwner {
    pub(super) fn of(ctx: &ReducerContext, pet: &WorldEntity) -> Self {
        let hunter_pet_id = match super::live_pet_kind(ctx, pet.guid) {
            PetKind::Hunter { pet_id } => pet_id,
            PetKind::Summoned => 0,
        };
        Self {
            hunter_pet_id,
            creature_entry: pet.entry,
        }
    }

    /// Whether a row keyed `hunter_pet_id` and `creature_entry` is this pet's.
    pub(super) fn is(self, hunter_pet_id: u64, creature_entry: u32) -> bool {
        hunter_pet_id == self.hunter_pet_id
            && (self.hunter_pet_id != 0 || creature_entry == self.creature_entry)
    }

    fn owns(self, row: &PetBar) -> bool {
        self.is(row.hunter_pet_id, row.creature_entry)
    }
}

fn stored(ctx: &ReducerContext, pet: &WorldEntity) -> Option<PetBar> {
    let owner = BarOwner::of(ctx, pet);
    ctx.db
        .game_pet_bar()
        .by_owner()
        .filter(&pet.owner_guid)
        .find(|row| owner.owns(row))
}

fn join_name(parts: &[Vec<String>; 2], mut draw: impl FnMut(usize) -> usize) -> Option<String> {
    if parts.iter().any(Vec::is_empty) {
        return None;
    }
    Some(format!(
        "{}{}",
        parts[0][draw(parts[0].len())],
        parts[1][draw(parts[1].len())]
    ))
}

fn name_demon(ctx: &ReducerContext, pet: &WorldEntity) {
    use super::catalogue::game_pet_name_part;
    use spacetimedb::rand::Rng;
    let Some(mut row) = stored(ctx, pet) else {
        return;
    };
    if row.demon_name.is_empty() {
        let mut parts = [vec![], vec![]];
        for part in ctx.db.game_pet_name_part().by_entry().filter(pet.entry) {
            parts[usize::from(part.second)].push(part.word);
        }
        let Some(name) = join_name(&parts, |n| ctx.rng().gen_range(0..n)) else {
            return;
        };
        row.demon_name = name;
        row.name_timestamp = crate::time::now_secs(ctx) as u32;
        ctx.db.game_pet_bar().id().update(row);
    }
    crate::native::pet::demon_built(ctx, pet);
}

pub(crate) fn demon_identity(
    ctx: &ReducerContext,
    pet: &WorldEntity,
) -> Option<(u32, String, u32)> {
    if pet.owner_guid == 0
        || pet.guid != super::pet::last_pet_guid(ctx, pet.owner_guid)
        || !matches!(pet.entry, 416 | 417 | 1860 | 1863)
    {
        return None;
    }
    let row = stored(ctx, pet)?;
    // The bar id identifies one owner and demon entry. Reserve the high bit
    // to distinguish its client cache key from ordinary Hunter pet numbers.
    (!row.demon_name.is_empty()).then_some((
        row.id as u32 | 0x8000_0000,
        row.demon_name,
        row.name_timestamp,
    ))
}

fn bar_from(row: &PetBar) -> Bar {
    Bar {
        buttons: row.buttons.as_slice().try_into().unwrap_or(NEW_BAR),
        spells: row.spells.clone(),
    }
}

/// The buttons a Character sees for a Character it possessed or charmed, which offers no spells.
pub(crate) fn character_bar(possessed: bool) -> [u32; BAR_BUTTONS] {
    if possessed {
        Bar::of_possession(&[], &|spell_id| (spell_id, 0)).buttons
    } else {
        NEW_BAR
    }
}

/// Whether `unit` keeps a bar: a Character's pet, or the creature a Character charmed.
pub(crate) fn has_bar(unit: &WorldEntity) -> bool {
    super::pet_power::is_character_pet(unit) || crate::spell::charm::is_character_charm(unit)
}

/// The bar of a Character's live pet; `None` before the pet's first build stored one.
pub(crate) fn bar_of(ctx: &ReducerContext, pet: &WorldEntity) -> Option<Bar> {
    if crate::spell::charm::is_character_charm(pet) {
        let charm = crate::spell::charm::held(ctx, pet.guid)?;
        return Some(Bar {
            buttons: charm.bar_buttons.as_slice().try_into().ok()?,
            spells: charm.bar_spells,
        });
    }
    stored(ctx, pet).map(|row| bar_from(&row))
}

fn store(ctx: &ReducerContext, pet: &WorldEntity, bar: &Bar) {
    // A charm's bar lives in its `game_charm` row and goes with it.
    if crate::spell::charm::is_character_charm(pet) {
        crate::spell::charm::store_bar(ctx, pet.guid, bar.buttons.to_vec(), bar.spells.clone());
        return;
    }
    let BarOwner {
        hunter_pet_id,
        creature_entry,
    } = BarOwner::of(ctx, pet);
    let (buttons, spells) = (bar.buttons.to_vec(), bar.spells.clone());
    match stored(ctx, pet) {
        Some(row) => {
            ctx.db.game_pet_bar().id().update(PetBar {
                buttons,
                spells,
                ..row
            });
        }
        None => {
            ctx.db.game_pet_bar().insert(PetBar {
                id: 0,
                owner_guid: pet.owner_guid,
                hunter_pet_id,
                creature_entry,
                buttons,
                spells,
                last_out: false,
                cooldowns: None,
                demon_name: String::new(),
                name_timestamp: 0,
            });
        }
    }
}

/// Stores the bar of the Character's live pet when `change` returns true.
pub(crate) fn edit_bar(
    ctx: &ReducerContext,
    pet: &WorldEntity,
    change: impl FnOnce(&ReducerContext, &mut Bar) -> bool,
) {
    let Some(mut bar) = bar_of(ctx, pet) else {
        return;
    };
    let before = bar.clone();
    if change(ctx, &mut bar) && bar != before {
        store(ctx, pet, &bar);
        consider_autocast(ctx, pet, &bar);
    }
}

/// Makes the pet's autocast due now, or never while its bar has no spell switched on.
fn consider_autocast(ctx: &ReducerContext, pet: &WorldEntity, bar: &Bar) {
    let due_micros = if bar.autocast_spells().next().is_some() {
        crate::time::now_micros(ctx)
    } else {
        NEVER_DUE
    };
    arm_cast(ctx, pet.guid, due_micros);
    let autocasts = ctx.db.game_pet_autocast();
    if let Some(row) = autocasts.pet_guid().find(pet.guid) {
        autocasts
            .pet_guid()
            .update(PetAutocast { due_micros, ..row });
    } else {
        autocasts.insert(PetAutocast {
            pet_guid: pet.guid,
            due_micros,
            allies_due_micros: crate::time::now_micros(ctx) + ALLY_REFRESH_MICROS,
            ally_guids: Some(ally_guids(ctx, pet, Vec::new())),
        });
    }
}

/// Gives a Character's pet in the world the due time it lacks, as a pet out at a publish does.
pub(crate) fn watch_autocast(ctx: &ReducerContext, pet_guid: u64) {
    if ctx
        .db
        .game_pet_autocast()
        .pet_guid()
        .find(pet_guid)
        .is_some()
    {
        return;
    }
    let pet = ctx
        .db
        .game_world_entity()
        .guid()
        .find(pet_guid)
        .filter(has_bar);
    if let Some((pet, bar)) = pet.and_then(|pet| bar_of(ctx, &pet).map(|bar| (pet, bar))) {
        consider_autocast(ctx, &pet, &bar);
    }
}

pub(crate) fn stop_autocast(ctx: &ReducerContext, pet_guid: u64) {
    ctx.db.game_pet_cast_wake().pet_guid().delete(pet_guid);
    ctx.db.game_pet_autocast().pet_guid().delete(pet_guid);
}

pub(crate) fn due_autocasts(ctx: &ReducerContext, now_micros: u64) -> Vec<u64> {
    ctx.db
        .game_pet_autocast()
        .by_due()
        .filter(..=now_micros)
        .map(|row| row.pet_guid)
        .collect()
}

/// A pet whose cast time is cut short is due at once.
pub(crate) fn cast_cut_short(ctx: &ReducerContext, pet_guid: u64) {
    let now_micros = crate::time::now_micros(ctx);
    let autocasts = ctx.db.game_pet_autocast();
    let waiting = autocasts
        .pet_guid()
        .find(pet_guid)
        .filter(|row| row.due_micros != NEVER_DUE && row.due_micros > now_micros);
    if let Some(row) = waiting {
        arm_cast(ctx, pet_guid, now_micros);
        autocasts.pet_guid().update(PetAutocast {
            due_micros: now_micros,
            ..row
        });
    }
}

/// A pet that waits for a victim is due as soon as it takes one.
pub(crate) fn victim_taken(ctx: &ReducerContext, pet_guid: u64) {
    let autocasts = ctx.db.game_pet_autocast();
    // A different spell may have put this pet to sleep until its cooldown ends.
    let now_micros = crate::time::now_micros(ctx);
    let waiting = autocasts
        .pet_guid()
        .find(pet_guid)
        .filter(|row| row.due_micros > now_micros);
    if let Some(row) = waiting {
        arm_cast(ctx, pet_guid, now_micros);
        autocasts.pet_guid().update(PetAutocast {
            due_micros: now_micros,
            ..row
        });
    }
}

/// Moves the due time of a pet that is still in the world.
pub(crate) fn set_autocast_due(ctx: &ReducerContext, pet_guid: u64, due_micros: u64) {
    let autocasts = ctx.db.game_pet_autocast();
    if let Some(row) = autocasts.pet_guid().find(pet_guid) {
        let now = crate::time::now_micros(ctx);
        let due_micros = next_cast_visit(now, due_micros);
        arm_cast(ctx, pet_guid, due_micros);
        if row.due_micros != due_micros {
            autocasts
                .pet_guid()
                .update(PetAutocast { due_micros, ..row });
        }
    }
}

fn forget_cooldowns(ctx: &ReducerContext, pet_guid: u64) {
    let cooldowns = ctx.db.game_spell_cd();
    let ids: Vec<u64> = cooldowns
        .by_caster()
        .filter(&pet_guid)
        .map(|row| row.id)
        .collect();
    for id in ids {
        cooldowns.id().delete(id);
    }
}

impl SavedPetCooldown {
    fn active(&self, now: spacetimedb::Timestamp) -> bool {
        let deadline = self.deadline();
        deadline != i64::MAX && deadline.saturating_sub(now.to_micros_since_unix_epoch()) >= 1000
    }

    // Pet::_SaveSpellCooldowns falls back to the category only when the spell
    // has no deadline. Pet::_LoadSpellCooldowns restores it on this spell alone.
    fn deadline(&self) -> i64 {
        match self.ready_at.to_micros_since_unix_epoch() {
            0 => self.category_ready_micros,
            own => own,
        }
    }

    fn restore(self, pet_guid: u64) -> crate::SpellCd {
        crate::SpellCd {
            id: 0,
            caster_guid: pet_guid,
            spell_id: self.spell_id,
            ready_at: spacetimedb::Timestamp::from_micros_since_unix_epoch(self.deadline()),
            category: 0,
            category_ready_micros: 0,
            held_spell_ready_micros: 0,
            item_id: 0,
        }
    }
}

impl PetBar {
    fn save_cooldowns(&mut self, ctx: &ReducerContext, pet_guid: u64) {
        let now = crate::time::now(ctx);
        let saved: Vec<_> = ctx
            .db
            .game_spell_cd()
            .by_caster()
            .filter(pet_guid)
            .map(|row| SavedPetCooldown {
                spell_id: row.spell_id,
                ready_at: row.ready_at,
                category: row.category,
                category_ready_micros: row.category_ready_micros,
            })
            .filter(|cd| cd.active(now))
            .collect();
        self.cooldowns = (!saved.is_empty()).then_some(saved);
        self.last_out = false;
    }
}

/// Snapshot absolute deadlines before allocating a replacement world GUID.
/// An existing bar also identifies owners whose last pet predates the GUID table.
pub(super) fn retire_cooldowns(ctx: &ReducerContext, owner: u64, old: u64) -> bool {
    let bars = ctx.db.game_pet_bar();
    let mut had_bar = false;
    for mut row in bars.by_owner().filter(owner) {
        had_bar = true;
        if row.last_out {
            row.save_cooldowns(ctx, old);
            bars.id().update(row);
        }
    }
    forget_cooldowns(ctx, old);
    had_bar
}

fn take_cooldowns(ctx: &ReducerContext, pet: &WorldEntity) {
    let bars = ctx.db.game_pet_bar();
    if let Some(mut row) = stored(ctx, pet).filter(|row| !row.last_out) {
        let now = crate::time::now(ctx);
        for cd in row.cooldowns.take().unwrap_or_default() {
            if cd.active(now) && ctx.db.game_spell().spell_id().find(cd.spell_id).is_some() {
                ctx.db.game_spell_cd().insert(cd.restore(pet.guid));
            }
        }
        row.last_out = true;
        bars.id().update(row);
    }
}

/// vmangos `SpellEntry::IsAutocastable`.
pub(crate) fn is_autocastable(ctx: &ReducerContext, spell_id: u32) -> bool {
    ctx.db
        .game_spell()
        .spell_id()
        .find(spell_id)
        .is_some_and(|spell| autocastable(&spell))
}

fn autocastable(spell: &Spell) -> bool {
    spell.attributes & SPELL_ATTR_PASSIVE == 0
        && spell.attributes_ex & SPELL_ATTR_EX_NO_AUTOCAST_AI == 0
}

/// vmangos `Pet::LearnSpell`: the pet knows `spell` in place of a lower rank, whose Auras end, and
/// a passive is applied at once. `false` when it already knows the spell or a higher rank.
pub(super) fn learn_spell(ctx: &ReducerContext, pet: &WorldEntity, spell: &Spell) -> bool {
    let mut bar = bar_of(ctx, pet).unwrap_or_default();
    let before: Vec<u32> = bar.known_spells().collect();
    let passive = spell.attributes & SPELL_ATTR_PASSIVE != 0;
    if !bar.learn(spell.spell_id, passive, &|spell_id| {
        spell_chain(ctx, spell_id)
    }) {
        return false;
    }
    let replaced: Vec<u32> = before
        .into_iter()
        .filter(|&known| !bar.knows(known))
        .collect();
    crate::spell::strip_spell_auras(ctx, pet.guid, &replaced);
    store(ctx, pet, &bar);
    consider_autocast(ctx, pet, &bar);
    crate::native::pet::bar_changed(ctx, pet);
    if passive {
        crate::spell::apply_spell_auras(ctx, spell.spell_id, pet.guid, pet.level as u8, 1);
    }
    true
}

/// The pet forgets every spell it was taught or came with, and the Auras of those spells end.
pub(super) fn unlearn_all(ctx: &ReducerContext, pet: &WorldEntity) {
    let Some(mut bar) = bar_of(ctx, pet) else {
        return;
    };
    let forgotten = bar.forget_spells();
    crate::spell::strip_spell_auras(ctx, pet.guid, &forgotten);
    store(ctx, pet, &bar);
    consider_autocast(ctx, pet, &bar);
    crate::native::pet::bar_changed(ctx, pet);
}

/// A built pet: a bar that knows no spell learns the create spells unless the pet was untrained,
/// a stored bar is checked against the spells it knows, and passives are applied.
pub(super) fn pet_built(ctx: &ReducerContext, pet: &WorldEntity) {
    let mut bar = bar_of(ctx, pet).unwrap_or_default();
    // vmangos `Pet::_LoadSpells` drops a spell that no longer exists.
    bar.spells.retain(|&known| {
        ctx.db
            .game_spell()
            .spell_id()
            .find(action_of(known))
            .is_some()
    });
    bar.empty_unknown_buttons();
    if bar.spells.is_empty() && !super::pet_training::was_untrained(ctx, pet) {
        let create_spells = ctx
            .db
            .game_pet_create_spell()
            .creature_entry()
            .find(pet.entry)
            .map_or_else(Vec::new, |row| row.spells().collect());
        for spell_id in create_spells {
            if let Some(spell) = ctx.db.game_spell().spell_id().find(spell_id) {
                let passive = spell.attributes & SPELL_ATTR_PASSIVE != 0;
                bar.learn(spell_id, passive, &|spell_id| spell_chain(ctx, spell_id));
            }
        }
    }
    let previous = stored(ctx, pet);
    let changed = previous
        .as_ref()
        .map_or_else(|| !bar.spells.is_empty(), |row| row.spells != bar.spells);
    if previous.is_none_or(|row| bar_from(&row) != bar) {
        store(ctx, pet, &bar);
    }
    if matches!(pet.entry, 416 | 417 | 1860 | 1863)
        && super::live_pet_kind(ctx, pet.guid) == PetKind::Summoned
    {
        name_demon(ctx, pet);
    }
    consider_autocast(ctx, pet, &bar);
    take_cooldowns(ctx, pet);
    crate::native::pet::restored_cooldowns(ctx, pet);
    if let Some(react) = super::pet_training::stored_react(ctx, pet) {
        super::pet::restore_react(ctx, pet.owner_guid, react);
    }
    crate::native::pet::bar_changed(ctx, pet);
    for spell_id in bar.passives() {
        crate::spell::apply_spell_auras(ctx, spell_id, pet.guid, pet.level as u8, 1);
    }
    super::pet_training::apply_passives(ctx, pet);
    // Aura changes relay their own fields. A changed spell list can also move training points.
    if changed && matches!(super::live_pet_kind(ctx, pet.guid), PetKind::Hunter { .. }) {
        crate::native::pet::sheet_changed(ctx, pet);
    }
}

/// Stores the bar a Character Migration brings with a Hunter pet, before the pet is first built.
pub(crate) fn store_migrated_bar(
    ctx: &ReducerContext,
    owner_guid: u64,
    hunter_pet_id: u64,
    creature_entry: u32,
    pet: &crate::character_migration::MigratedHunterPet,
) {
    let bar = Bar::migrated(&pet.spells, &pet.buttons, &|spell_id| {
        ctx.db.game_spell().spell_id().find(spell_id).is_some()
    });
    let now = crate::time::now(ctx);
    let cooldowns: Vec<_> = pet
        .cooldowns
        .iter()
        .filter_map(|cd| {
            let micros = i64::try_from(cd.ready_at_secs.checked_mul(1_000_000)?).ok()?;
            let ready_at = spacetimedb::Timestamp::from_micros_since_unix_epoch(micros);
            (ready_at > now).then_some(SavedPetCooldown {
                spell_id: cd.spell_id,
                ready_at,
                category: 0,
                category_ready_micros: 0,
            })
        })
        .collect();
    ctx.db.game_pet_bar().insert(PetBar {
        id: 0,
        owner_guid,
        hunter_pet_id,
        creature_entry,
        buttons: bar.buttons.to_vec(),
        spells: bar.spells,
        last_out: false,
        cooldowns: (!cooldowns.is_empty()).then_some(cooldowns),
        demon_name: String::new(),
        name_timestamp: 0,
    });
}

/// Creature::UpdateEntry draws frand(0, 100) and excludes the lower boundary.
fn rolled_candidate(availabilities: &[f32], roll: f32) -> Option<usize> {
    let mut below = 0.0;
    availabilities.iter().position(|&availability| {
        let high = below + availability;
        let taken = roll > below && roll <= high;
        below = high;
        taken
    })
}

fn charm_slot_rows(ctx: &ReducerContext, creature_entry: u32) -> Vec<CreatureCharmSpell> {
    let mut rows: Vec<CreatureCharmSpell> = ctx
        .db
        .game_creature_charm_spell()
        .by_creature_entry()
        .filter(&creature_entry)
        .collect();
    rows.sort_unstable_by_key(|row| row.id);
    rows
}

// Reproduce the same Creature::UpdateEntry draw for the bar and every recovery in
// this life without storing four more fields on every live creature.
fn slot_roll(guid: u64, life: u64, entry: u32, slot: u8) -> f32 {
    use std::hash::{DefaultHasher, Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    (guid, life, entry, slot).hash(&mut hasher);
    (f64::from(hasher.finish() as u32) * 100.0 / 4_294_967_296.0) as f32
}

fn selected_slots(
    ctx: &ReducerContext,
    creature: &WorldEntity,
) -> impl Iterator<Item = CreatureCharmSpell> {
    let mut rows = charm_slot_rows(ctx, creature.entry);
    let guid = creature.guid;
    let entry = creature.entry;
    let life = (!rows.is_empty()).then(|| super::current_life_seq(ctx, guid));
    (0..4u8).filter_map(move |slot| {
        let life = life?;
        let first = rows.iter().position(|row| row.slot == slot)?;
        let chances: Vec<_> = rows[first..]
            .iter()
            .take_while(|row| row.slot == slot)
            .map(|row| row.availability)
            .collect();
        let taken = rolled_candidate(&chances, slot_roll(guid, life, entry, slot))?;
        Some(rows.remove(first + taken))
    })
}

fn charm_spells(ctx: &ReducerContext, charm: &WorldEntity) -> Vec<CharmSpell> {
    selected_slots(ctx, charm)
        .filter_map(|candidate| {
            let spell = LoadedSpell::load(ctx, candidate.spell_id).ok()?;
            Some(CharmSpell {
                spell_id: spell.header.spell_id,
                passive: spell.header.attributes & SPELL_ATTR_PASSIVE != 0,
                charms: spell
                    .effects
                    .iter()
                    .any(crate::spell::charm::is_charm_effect),
                autocast: spell.header.negative() || candidate.only_self_cast,
            })
        })
        .collect()
}

/// Stores the bar of a creature a Character just charmed or possessed and applies its passives.
pub(crate) fn charm_built(ctx: &ReducerContext, charm: &WorldEntity, possessed: bool) {
    let spells = charm_spells(ctx, charm);
    let chain: Chain<'_> = &|spell_id| spell_chain(ctx, spell_id);
    let bar = if possessed {
        Bar::of_possession(&spells, chain)
    } else {
        Bar::of_charm(&spells, chain)
    };
    store(ctx, charm, &bar);
    consider_autocast(ctx, charm, &bar);
    for spell in spells.iter().filter(|spell| spell.passive) {
        crate::spell::apply_spell_auras(ctx, spell.spell_id, charm.guid, charm.level as u8, 1);
    }
}

/// Stops the autocast of a creature freed from a Character's charm; its bar went with the charm.
pub(crate) fn charm_ended(ctx: &ReducerContext, charm: &WorldEntity) {
    stop_autocast(ctx, charm.guid);
}

/// vmangos `Creature::AddCooldown`: a slot spell's cooldown is drawn between the slot's bounds.
pub(crate) fn slot_recovery(
    ctx: &ReducerContext,
    creature: &WorldEntity,
    spell: u32,
) -> Option<u32> {
    let slot = selected_slots(ctx, creature).find(|row| row.spell_id == spell)?;
    Some(crate::spell::charm::slot_cooldown_ms(
        slot.cooldown_min_secs,
        slot.cooldown_max_secs,
        || {
            crate::conformance_rolls::draw(
                ctx,
                crate::conformance_rolls::RollStream::Caster(creature.guid),
            )
        },
    ))
}

/// Deletes the bar of a Hunter pet that is gone for good.
pub(super) fn forget_hunter_pet(ctx: &ReducerContext, owner_guid: u64, pet_id: u64) {
    let bars: Vec<_> = ctx
        .db
        .game_pet_bar()
        .by_owner()
        .filter(&owner_guid)
        .filter(|row| row.hunter_pet_id == pet_id)
        .map(|row| (row.id, row.last_out))
        .collect();
    for (id, last_out) in bars {
        if last_out {
            forget_cooldowns(ctx, super::pet::last_pet_guid(ctx, owner_guid));
        }
        ctx.db.game_pet_bar().id().delete(id);
    }
    super::pet_training::forget_hunter_pet(ctx, owner_guid, pet_id);
}

/// What the pet's owner is told about a pet cast that did not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PetCastRefusal {
    /// vmangos drops the request without a reply.
    Ignored(String),
    NotKnown,
    BadImplicitTargets,
    SpellInProgress,
    Gate(CastGateRefusal),
}

impl std::fmt::Display for PetCastRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ignored(cause) => cause.fmt(f),
            Self::NotKnown => f.write_str("the pet does not know that spell"),
            Self::BadImplicitTargets => f.write_str("the pet spell needs a target"),
            Self::SpellInProgress => f.write_str("the pet is casting another spell"),
            Self::Gate(refusal) => refusal.fmt(f),
        }
    }
}

/// How the owner asked for the cast: a bar button (CMSG_PET_ACTION) or CMSG_PET_CAST_SPELL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PetCastRequest {
    Button,
    CastSpell,
}

/// vmangos `IsExplicitlySelectedUnitTarget`; its target 53 imports as T_SCRIPTED and is not here.
fn selects_unit(target: u8) -> bool {
    matches!(
        target,
        T_TARGET_ENEMY | T_TARGET_ALLY | T_TARGET_ANY | T_CHAIN_ALLY | T_TARGET_GROUP_CLASS
    )
}

/// vmangos `Spell::CheckPetCast`: an effect target that needs a unit; 53 is not here either.
fn needs_unit(target: u8) -> bool {
    matches!(target, T_TARGET_ENEMY | T_TARGET_ALLY | T_TARGET_ANY)
}

fn first_effect_selects_unit(effects: &[SpellEffect]) -> bool {
    effects
        .iter()
        .min_by_key(|effect| effect.effect_index)
        .is_some_and(|effect| selects_unit(effect.target))
}

fn ready(ctx: &ReducerContext, pet: &WorldEntity, spell: &Spell) -> bool {
    crate::items::equip::spell_ready(ctx, pet.guid, spell.spell_id, spell.category)
        && !(spell.silenceable()
            && crate::spell::cast::resolve::school_locked_at(
                ctx,
                pet.guid,
                spell,
                crate::time::now(ctx),
            ))
}

fn pet_combat_blocks(flags: u32, spell: &Spell) -> bool {
    flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0 && spell.non_combat()
}

fn pet_target_allowed(
    positive: bool,
    hostile: bool,
    effects: &[SpellEffect],
    attackable: impl FnOnce() -> bool,
) -> bool {
    if positive {
        return !hostile;
    }
    effects.iter().any(|effect| {
        matches!(
            effect.target,
            T_TARGET_ANY | lyracore_shared::spell::taxonomy::T_CONE_ENEMY
        )
    }) || attackable()
}

/// The action button uses SetFacingTo, which replaces movement with a
/// facing spline. Autocast below uses SetInFront and keeps moving.
fn face_for_button(
    ctx: &ReducerContext,
    mut pet: WorldEntity,
    target: &WorldEntity,
) -> WorldEntity {
    if target.guid == pet.guid || crate::spell::is_action_blocked(ctx, pet.guid) {
        return pet;
    }
    let at = crate::world::position(ctx, &pet);
    let to = crate::world::position(ctx, target);
    if !crate::spell::cast::resolve::spell_faces_target(at.orientation, to.x - at.x, to.y - at.y) {
        super::leg::stop_facing(ctx, &mut pet, (to.x, to.y));
        return pet.update(ctx);
    }
    pet
}

/// A commanded pet cast: vmangos's pet handler checks, then the cast path with the pet as caster.
pub(crate) fn cast_by_command(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    pet_guid: u64,
    spell_id: u32,
    target_guid: u64,
    request: PetCastRequest,
) -> Result<(), PetCastRefusal> {
    let ignored = |cause: &str| PetCastRefusal::Ignored(cause.to_string());
    let refused = |reason, cause: &str| PetCastRefusal::Gate(CastGateRefusal::other(reason, cause));
    let by_button = request == PetCastRequest::Button;
    let pet = super::pet::commanded(ctx, owner, pet_guid)
        .ok_or_else(|| ignored("the Character has no such pet"))?;
    // vmangos `HandlePetAction` drops a dead pet's button; `CheckPetCast` reports the dead caster.
    if pet.dead && by_button {
        return Err(ignored("the pet is dead"));
    }
    let spell = LoadedSpell::load(ctx, spell_id).map_err(PetCastRefusal::Ignored)?;
    let hdr = &spell.header;
    if !ready(ctx, &pet, hdr) {
        return Err(if by_button {
            refused(CastRefusalReason::NotReady, "the pet spell is not ready")
        } else {
            ignored("the pet spell is not ready")
        });
    }
    let known = bar_of(ctx, &pet).is_some_and(|bar| bar.knows(spell_id));
    if !known || hdr.attributes & SPELL_ATTR_PASSIVE != 0 {
        return Err(if by_button {
            PetCastRefusal::NotKnown
        } else {
            ignored("the pet does not know that spell")
        });
    }
    let target = (target_guid != 0)
        .then(|| ctx.db.game_world_entity().guid().find(target_guid))
        .flatten()
        .filter(|unit| crate::helpers::in_same_partition(unit, pet.map_id, pet.instance_id));
    use lyracore_shared::spell::taxonomy::admission::*;
    let raw = hdr.admission_flags & PET_TARGETS_KNOWN != 0;
    let selects_unit = if raw {
        hdr.admission_flags & PET_EXPLICIT != 0
    } else {
        first_effect_selects_unit(&spell.effects)
    };
    let harms_itself =
        selects_unit && hdr.negative() && target.as_ref().is_some_and(|unit| unit.guid == pet.guid);
    let excludes_itself = hdr.attributes_ex & SPELL_ATTR_EX_EXCLUDE_CASTER != 0
        && target.as_ref().is_some_and(|unit| unit.guid == pet.guid);
    let casting = crate::spell::is_non_melee_spell_casting(ctx, pet.guid);
    if by_button {
        // vmangos `HandlePetAction`, then `Spell::prepare`.
        if target.is_none() && selects_unit {
            return Err(PetCastRefusal::BadImplicitTargets);
        }
        if harms_itself || excludes_itself {
            return Err(refused(
                CastRefusalReason::BadTargets,
                "the pet cannot cast that spell on itself",
            ));
        }
        if casting {
            return Err(PetCastRefusal::SpellInProgress);
        }
    } else {
        // vmangos `Spell::CheckPetCast`, in its order.
        if pet.dead {
            return Err(refused(CastRefusalReason::CasterDead, "the pet is dead"));
        }
        if casting {
            return Err(PetCastRefusal::SpellInProgress);
        }
        if pet_combat_blocks(pet.unit_flags, hdr) {
            return Err(refused(
                CastRefusalReason::AffectingCombat,
                "the pet is in combat",
            ));
        }
        if owner.dead {
            return Err(refused(
                CastRefusalReason::CasterDead,
                "the pet's owner is dead",
            ));
        }
        let requires_unit = if raw {
            hdr.admission_flags & PET_NEEDS_UNIT != 0
        } else {
            spell.effects.iter().any(|effect| needs_unit(effect.target))
        };
        if target.is_none() && requires_unit {
            return Err(PetCastRefusal::BadImplicitTargets);
        }
        if let Some(unit) = target.as_ref().filter(|_| selects_unit) {
            let hostile = matches!(
                crate::combat::relation(ctx, &pet, unit),
                crate::combat::Relation::Hostile
            );
            let targetable = if hdr.negative() {
                crate::combat::spell_targetable(ctx, &pet, unit, false)
            } else {
                crate::combat::flags_allow_help(ctx, &pet, unit)
            };
            if unit.dead
                || !targetable
                || !pet_target_allowed(
                    !hdr.negative(),
                    hostile,
                    if raw { &[] } else { &spell.effects },
                    || {
                        if raw && hdr.admission_flags & PET_SKIP_ATTACK != 0 {
                            return true;
                        }
                        !harms_itself && crate::combat::valid_attack_target(ctx, &pet, unit)
                    },
                )
            {
                return Err(refused(
                    CastRefusalReason::BadTargets,
                    "invalid pet spell target",
                ));
            }
        }
    }
    let target = target.filter(|_| selects_unit || !by_button);
    let pet = match &target {
        // PetHandler.cpp:152–159,508–514. Only the action button turns
        // before casting. A direct pet spell must pass CheckPetCast as is.
        Some(unit)
            if by_button
                && (hdr.custom_flags & FACE_TARGET != 0
                    || hdr.admission_flags & COMBAT_RANGE != 0) =>
        {
            face_for_button(ctx, pet, unit)
        }
        _ => pet,
    };
    // HandlePetCastSpellOpcode reacts before prepare. A failed begin_cast rolls back
    // the native reducer, including this packet, and returns only the refusal replies.
    if !by_button && super::pet_power::is_character_pet(&pet) {
        let summoned = super::live_pet_kind(ctx, pet.guid) == PetKind::Summoned;
        crate::native::pet::spell_started(ctx, owner.guid, pet.guid, summoned);
    }
    let cast = CastRequest::new(
        pet.guid,
        spell_id,
        pet.level as u8,
        target.map_or(pet.guid, |unit| unit.guid),
    );
    crate::spell::begin_cast(ctx, &cast, CreatureSpellCasterAdmission::Living)
        .map(|_| {
            super::pet_training::pet_cast(ctx, &pet, spell_id);
        })
        .map_err(PetCastRefusal::Gate)
}

fn owner_is_dead(ctx: &ReducerContext, owner_guid: u64) -> bool {
    ctx.db
        .game_world_entity()
        .guid()
        .find(owner_guid)
        .is_none_or(|owner| owner.dead)
}

/// Whether the pet's spell is off cooldown, when vmangos clears a refused cast's client cooldown.
pub(crate) fn spell_is_ready(ctx: &ReducerContext, pet_guid: u64, spell_id: u32) -> bool {
    let (Some(pet), Some(spell)) = (
        ctx.db.game_world_entity().guid().find(pet_guid),
        ctx.db.game_spell().spell_id().find(spell_id),
    ) else {
        return false;
    };
    ready(ctx, &pet, &spell)
}

fn has_aura_effect(effects: &[SpellEffect]) -> bool {
    effects
        .iter()
        .any(|effect| effect.kind & KIND_AURA_BIT != 0)
}

fn fire_shield(hdr: &Spell) -> bool {
    // SPELLFAMILY_WARLOCK, CF_WARLOCK_IMP_BUFFS and the Fire Shield visual.
    hdr.family_name == 5 && hdr.family_flags & (1 << 23) != 0 && hdr.visual_id == 289
}

/// vmangos `PetAI::UpdateAI`: a positive spell the pet keeps for combat.
fn waits_for_combat(spell: &LoadedSpell) -> bool {
    let hdr = &spell.header;
    if spell
        .effects
        .iter()
        .any(|effect| effect.kind == A_MOD_DAMAGE_DONE_FLAT)
    {
        return true;
    }
    let recovery = hdr.cooldown_ms.max(hdr.category_cooldown_ms);
    !fire_shield(hdr)
        && (hdr.cast_flags & CAST_FLAG_PET_COMBAT_BUFF != 0 || recovery > hdr.duration_ms)
}

/// A spell vmangos autocasts only while the pet has a victim: a harmful one, or a kept buff.
fn needs_victim(spell: &LoadedSpell) -> bool {
    let hdr = &spell.header;
    hdr.negative() || (!hdr.non_combat() && waits_for_combat(spell))
}

/// vmangos `HasBreakableByDamageCrowdControlAura`: a stun, confuse or transform damage ends.
fn damage_breaks_its_control(ctx: &ReducerContext, unit_guid: u64) -> bool {
    crate::spell::auras_on(ctx, unit_guid).any(|aura| {
        aura.eff_kind == A_CONTROL
            && matches!(aura.control_state_mechanic(), M_STUN | M_POLY)
            && ctx
                .db
                .game_spell()
                .spell_id()
                .find(aura.spell_id)
                .is_some_and(|spell| crate::spell::breaks_on_damage(spell.aura_interrupt))
    })
}

/// vmangos `PetAI::CanAttack`, in part; pet_commands.toml records the rules left out.
pub(super) fn can_attack(
    ctx: &ReducerContext,
    pet: &WorldEntity,
    owner: &WorldEntity,
    target: &WorldEntity,
) -> bool {
    if !super::pet::is_valid_pet_target(ctx, owner, pet.guid, target) {
        return false;
    }
    let row = super::pet::current_orders(ctx, owner.guid);
    if row.command_target != 0 {
        return true;
    }
    if row.command_follow
        || row.react == REACT_PASSIVE
        || (!crate::pvp::is_flagged(pet) && crate::pvp::is_flagged(target))
        || damage_breaks_its_control(ctx, target.guid)
    {
        return false;
    }
    if row.command != CMD_STAY
        || in_melee_reach(&MeleeBody::of(ctx, pet), &MeleeBody::of(ctx, target))
    {
        return true;
    }
    // CanAttack checks automatic return before Stay. A pet already fighting
    // has stopped returning, even if it is still away from its saved point.
    row.stay.is_some_and(|stay| {
        let at = crate::world::position(ctx, pet);
        (stay.map_id, stay.instance_id) == (pet.map_id, pet.instance_id)
            && super::pet::away_from_stay(at.x, at.y, stay.x, stay.y)
            && ctx
                .db
                .game_melee_attack()
                .attacker_guid()
                .find(pet.guid)
                .is_none()
    })
}

fn within(ctx: &ReducerContext, pet: &WorldEntity, target: &WorldEntity, radius_yd: f32) -> bool {
    crate::world::distance_sq(ctx, pet, target) <= radius_yd * radius_yd
}

/// Whether an effect aimed at `target` reaches a unit; `may_harm` is `combat::may_harm` of it.
fn effect_reaches(target: u8, itself: bool, may_harm: bool, in_radius: bool) -> bool {
    // `may_harm` holds for a unit and itself, and a pet is never its own enemy.
    let hostile = may_harm && !itself;
    match target {
        T_SELF => itself,
        T_TARGET_ANY => true,
        T_TARGET_ENEMY | T_CHAIN_ENEMY => hostile,
        T_TARGET_ALLY | T_CHAIN_ALLY | T_TARGET_SUBGROUP | T_TARGET_GROUP_CLASS => !hostile,
        T_AREA_ENEMY => hostile && in_radius,
        T_AREA_ALLY | T_AREA_NOT_HOSTILE | T_PARTY_AREA | T_RAID_AREA => {
            !hostile && (itself || in_radius)
        }
        _ => false,
    }
}

/// vmangos `Spell::CanAutoCast`: whether `target` is among the units a cast aimed at it reaches.
fn reaches(
    ctx: &ReducerContext,
    pet: &WorldEntity,
    spell: &LoadedSpell,
    target: &WorldEntity,
) -> bool {
    let itself = target.guid == pet.guid;
    let may_harm = crate::combat::may_harm(ctx, pet, target);
    spell.effects.iter().any(|effect| {
        let in_radius = within(ctx, pet, target, effect.radius_yd);
        effect_reaches(effect.target, itself, may_harm, in_radius)
    })
}

/// vmangos `Unit::GetAttackerForHelper` prefers the victim to an incoming attacker.
fn helper_enemy(ctx: &ReducerContext, guid: u64) -> Option<u64> {
    let attacks = ctx.db.game_melee_attack();
    attacks
        .attacker_guid()
        .find(guid)
        .map(|attack| attack.target_guid)
        .or_else(|| {
            attacks
                .by_target()
                .filter(&guid)
                .next()
                .map(|attack| attack.attacker_guid)
        })
}

/// vmangos `Spell::CanAutoCast`: the reasons a pet keeps a ready spell from `target`.
fn can_autocast(
    ctx: &ReducerContext,
    pet: &WorldEntity,
    spell: &LoadedSpell,
    target: &WorldEntity,
    victim: Option<&WorldEntity>,
) -> bool {
    let hdr = &spell.header;
    if hdr.attributes & SPELL_ATTR_CANCELS_AUTO_ATTACK_COMBAT != 0 && victim.is_some() {
        return false;
    }
    if fire_shield(hdr) && helper_enemy(ctx, target.guid).is_none() {
        return false;
    }
    let deals_damage = spell.effects.iter().any(|effect| effect.kind == E_DAMAGE);
    if !deals_damage && hdr.max_stacks <= 1 && has_aura_effect(&spell.effects) {
        if crate::spell::has_aura(ctx, target.guid, hdr.spell_id) {
            return false;
        }
        let speeds_up = !hdr.negative()
            && spell
                .effects
                .iter()
                .any(|effect| effect.kind == A_MOD_SPEED);
        if speeds_up
            && victim.is_some_and(|victim| {
                in_melee_reach(&MeleeBody::of(ctx, pet), &MeleeBody::of(ctx, victim))
            })
        {
            return false;
        }
        let stuns = spell.effects.iter().any(crate::SpellEffect::applies_stun);
        if stuns
            && (target.unit_flags & lyracore_shared::constants::unit_flags::STUNNED != 0
                || (target.is_player() && crate::spell::holds_stun_aura(ctx, target.guid))
                || crate::spell::is_stunned(ctx, target.guid))
        {
            return false;
        }
    }
    // Spell.cpp:6820 and SpellMgr.cpp:3197–3229. The pet checks the
    // entire spell, including periodic heals.
    use lyracore_shared::spell::taxonomy::{
        A_PERIODIC_HEAL, E_HEAL_MAX_HEALTH, PERIODIC_PERCENT_OF_MAX,
    };
    let heals = (hdr.family_name == 10 && hdr.family_flags & 0xc000_0000 != 0)
        || spell.effects.iter().any(|effect| {
            matches!(effect.kind, E_HEAL | E_HEAL_MAX_HEALTH)
                || (effect.kind == A_PERIODIC_HEAL && effect.p1 != PERIODIC_PERCENT_OF_MAX)
        });
    if heals && target.health >= target.max_health {
        return false;
    }
    if !reaches(ctx, pet, spell, target) {
        return false;
    }
    // Spell::CanAutoCast accepts UNIT_NOT_INFRONT. Only the chosen spell
    // turns the pet, then prepare checks the whole cast again.
    match crate::spell::check_cast_start_gates(
        ctx,
        pet,
        spell,
        target.guid,
        CreatureSpellCasterAdmission::Living,
    ) {
        Ok(()) => true,
        Err(refusal) => refusal.reason == CastRefusalReason::NotInFront,
    }
}

const ALLY_REFRESH_MICROS: u64 = 10_000_000;

/// vmangos `PetAI::UpdateAllies` keeps a non-raid party while its size is unchanged.
fn ally_guids(ctx: &ReducerContext, pet: &WorldEntity, previous: Vec<u64>) -> Vec<u64> {
    let mut guids = vec![pet.guid, pet.owner_guid];
    if let Some(member) = crate::group::active_group_of(ctx, pet.owner_guid) {
        let members = crate::group::members_of(ctx, member.group_id);
        if previous.len() == members.len() + 1 && !crate::group::in_raid(ctx, pet.owner_guid) {
            return previous;
        }
        let subgroup = crate::group::raid_slot_of(&member).subgroup();
        guids.extend(
            members
                .into_iter()
                .filter(|other| {
                    other.character_guid != pet.owner_guid
                        && crate::group::raid_slot_of(other).subgroup() == subgroup
                })
                .map(|other| other.character_guid),
        );
    }
    guids.sort_unstable();
    guids
}

/// PetAI::UpdateAI advances the ally timer even when no spell needs a friendly target.
pub(crate) fn refresh_allies(ctx: &ReducerContext, scope: &super::TickScope, now: u64) {
    let rows = ctx.db.game_pet_autocast();
    let entities = ctx.db.game_world_entity();
    for mut row in rows.by_allies_due().filter(..=now) {
        let Some(pet) = entities.guid().find(row.pet_guid) else {
            stop_autocast(ctx, row.pet_guid);
            continue;
        };
        if !scope.covers(pet.instance_id) || pet.dead || crate::spell::cannot_react(ctx, pet.guid) {
            continue;
        }
        let previous = row.ally_guids.take().unwrap_or_default();
        row.ally_guids = Some(ally_guids(ctx, &pet, previous));
        row.allies_due_micros = now + ALLY_REFRESH_MICROS;
        rows.pet_guid().update(row);
    }
}

/// Cache membership only. Each cast checks the unit's current life and location.
fn allies(ctx: &ReducerContext, pet: &WorldEntity) -> Vec<u64> {
    ctx.db
        .game_pet_autocast()
        .pet_guid()
        .find(pet.guid)
        .and_then(|row| row.ally_guids)
        .unwrap_or_else(|| ally_guids(ctx, pet, Vec::new()))
}

fn autocast_target(
    ctx: &ReducerContext,
    pet: &WorldEntity,
    owner: &WorldEntity,
    spell: &LoadedSpell,
    victim: Option<&WorldEntity>,
) -> Option<u64> {
    let hdr = &spell.header;
    if hdr.negative() {
        let victim = victim?;
        return (!hdr.non_combat()
            && can_attack(ctx, pet, owner, victim)
            && can_autocast(ctx, pet, spell, victim, Some(victim)))
        .then_some(victim.guid);
    }
    let helper = if victim.is_none() {
        helper_enemy(ctx, pet.guid)
            .or_else(|| helper_enemy(ctx, owner.guid))
            .and_then(|guid| ctx.db.game_world_entity().guid().find(guid))
    } else {
        None
    };
    let enemy = victim.or(helper.as_ref()).filter(|enemy| {
        !enemy.dead
            && can_attack(ctx, pet, owner, enemy)
            && can_autocast(ctx, pet, spell, enemy, victim)
    });
    if let Some(enemy) = enemy {
        return Some(enemy.guid);
    }
    allies(ctx, pet)
        .into_iter()
        .filter_map(|guid| ctx.db.game_world_entity().guid().find(guid))
        .filter(|unit| {
            !unit.dead && (unit.map_id, unit.instance_id) == (pet.map_id, pet.instance_id)
        })
        .find(|ally| can_autocast(ctx, pet, spell, ally, victim))
        .map(|ally| ally.guid)
}

/// What a pet's switched-on spells allow at one creature cycle firing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Autocasts {
    /// Each spell the pet could cast now with its target, in the order the pet knows them.
    Ready(Vec<(u32, u64)>),
    Nothing {
        /// The Unix microsecond the first switched-on spell on cooldown comes off it.
        first_cooldown_end: Option<u64>,
        /// A spell is off cooldown and something other than a missing victim holds it back.
        spell_waits: bool,
    },
}

impl Autocasts {
    pub(crate) fn of(
        ready: Vec<(u32, u64)>,
        first_cooldown_end: Option<u64>,
        spell_waits: bool,
    ) -> Self {
        if ready.is_empty() {
            Self::Nothing {
                first_cooldown_end,
                spell_waits,
            }
        } else {
            Self::Ready(ready)
        }
    }
}

/// Whether a pet whose autocast is due may start a cast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AutocastState {
    Free,
    /// In a cast time that ends at this Unix microsecond.
    Casting(u64),
    /// Dead, unable to react or channelling, or its owner is dead or between maps.
    Held,
    /// The pet has no entity.
    Gone,
}

/// When the pet's cooldowns on `spell` end, its global cooldown included, in Unix microseconds.
fn cooldown_end_micros(ctx: &ReducerContext, pet: &WorldEntity, spell: &Spell) -> Option<u64> {
    let global =
        crate::spell::global_cooldown_end(ctx, pet.guid, spell.gcd_category, crate::time::now(ctx))
            .map(|end| end.to_micros_since_unix_epoch());
    let own = crate::items::equip::spell_cooldown_end_micros(
        ctx,
        pet.guid,
        spell.spell_id,
        spell.category,
    );
    global.max(own).and_then(|end| u64::try_from(end).ok())
}

/// An owner between maps has no entity, so it holds its pet as a dead owner does.
pub(crate) fn autocast_state(ctx: &ReducerContext, pet_guid: u64) -> AutocastState {
    let Some(pet) = ctx.db.game_world_entity().guid().find(pet_guid) else {
        return AutocastState::Gone;
    };
    // A possessed unit casts only what its possessor's client asks for.
    if pet.dead
        || !has_bar(&pet)
        || pet.unit_flags & lyracore_shared::constants::unit_flags::POSSESSED != 0
        || owner_is_dead(ctx, pet.owner_guid)
        || crate::spell::cannot_react(ctx, pet.guid)
    {
        return AutocastState::Held;
    }
    if let Some(cast) = crate::spell::pending_cast(ctx, pet.guid) {
        return AutocastState::Casting(u64::try_from(cast.due_micros).unwrap_or(0));
    }
    if crate::spell::is_non_melee_spell_casting(ctx, pet.guid) {
        return AutocastState::Held;
    }
    AutocastState::Free
}

/// vmangos `PetAI::UpdateAI`: what the switched-on spells of a free pet allow now.
pub(crate) fn autocasts(ctx: &ReducerContext, pet_guid: u64) -> Autocasts {
    let entities = ctx.db.game_world_entity();
    let retry = Autocasts::of(Vec::new(), None, true);
    let Some(pet) = entities.guid().find(pet_guid) else {
        return retry;
    };
    let Some(owner) = entities.guid().find(pet.owner_guid) else {
        return retry;
    };
    let Some(bar) = bar_of(ctx, &pet) else {
        return Autocasts::of(Vec::new(), None, false);
    };
    let victim = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(pet.guid)
        .and_then(|attack| entities.guid().find(attack.target_guid))
        .filter(|victim| !victim.dead);
    let mut ready: Vec<(u32, u64)> = Vec::new();
    let mut first_cooldown_end: Option<u64> = None;
    let mut spell_waits = false;
    for spell_id in bar.autocast_spells() {
        let Ok(spell) = LoadedSpell::load(ctx, spell_id) else {
            continue;
        };
        let hdr = &spell.header;
        // vmangos never autocasts a harmful spell that is cast out of combat only.
        if !autocastable(hdr) || (hdr.negative() && hdr.non_combat()) {
            continue;
        }
        if let Some(end) = cooldown_end_micros(ctx, &pet, hdr) {
            first_cooldown_end = Some(first_cooldown_end.map_or(end, |first| first.min(end)));
            continue;
        }
        // `victim_taken` makes the pet due again.
        if victim.is_none() && needs_victim(&spell) {
            continue;
        }
        match autocast_target(ctx, &pet, &owner, &spell, victim.as_ref()) {
            Some(target) => ready.push((spell_id, target)),
            None => spell_waits = true,
        }
    }
    Autocasts::of(ready, first_cooldown_end, spell_waits)
}

/// The Unix microsecond the started cast time ends: the present if no preparation is needed.
pub(crate) fn start_autocast(
    ctx: &ReducerContext,
    pet_guid: u64,
    spell_id: u32,
    target_guid: u64,
) -> Option<u64> {
    let entities = ctx.db.game_world_entity();
    let pet = entities.guid().find(pet_guid)?;
    // PetAI.cpp:320–327 uses HasInArc even at point-blank range.
    if target_guid != pet_guid && !crate::spell::is_action_blocked(ctx, pet_guid) {
        let target = entities.guid().find(target_guid)?;
        let at = crate::world::position(ctx, &pet);
        let to = crate::world::position(ctx, &target);
        let delta = (to.x - at.x, to.y - at.y);
        if !crate::geometry::in_arc(at.orientation, delta, std::f32::consts::PI) {
            let angle = delta.1.atan2(delta.0).rem_euclid(std::f32::consts::TAU);
            return crate::world::Position::with_cast_turn(ctx, pet, angle, |pet| {
                crate::native::pet::turned_for_autocast(ctx, &pet, &target);
                prepare_autocast(ctx, &pet, spell_id, target_guid)
            });
        }
    }
    prepare_autocast(ctx, &pet, spell_id, target_guid)
}

fn prepare_autocast(
    ctx: &ReducerContext,
    pet: &WorldEntity,
    spell_id: u32,
    target_guid: u64,
) -> Option<u64> {
    let pet_guid = pet.guid;
    // PetAI.cpp:326–340. Learning and the owner's reaction precede prepare.
    // Self buffs still cause a reaction but never roll the special attack sound.
    if super::pet_power::is_character_pet(pet) {
        super::pet_training::pet_cast(ctx, pet, spell_id);
        let talk =
            target_guid != pet.guid && super::live_pet_kind(ctx, pet.guid) == PetKind::Summoned;
        crate::native::pet::spell_started(ctx, pet.owner_guid, pet.guid, talk);
    }
    let cast = CastRequest::new(pet.guid, spell_id, pet.level as u8, target_guid);
    let started = crate::spell::begin_cast(ctx, &cast, CreatureSpellCasterAdmission::Living);
    match started {
        Ok(crate::spell::CastStart::Started(cast)) => u64::try_from(cast.due_micros).ok(),
        Ok(_) => Some(crate::time::now_micros(ctx)),
        Err(refusal) => {
            spacetimedb::log::debug!(
                "pet {pet_guid} autocast of {spell_id} did not start: {refusal}"
            );
            None
        }
    }
}

pub(crate) fn cooldowns_left(
    ctx: &ReducerContext,
    pet_guid: u64,
) -> Vec<lyracore_protocol::codec::PetCooldown> {
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    ctx.db
        .game_spell_cd()
        .by_caster()
        .filter(&pet_guid)
        .filter_map(|row| cooldown_view(&row, now))
        .collect()
}

fn cooldown_view(row: &crate::SpellCd, now: i64) -> Option<lyracore_protocol::codec::PetCooldown> {
    let left = |end: i64| (end.saturating_sub(now) / 1000).clamp(0, i64::from(u32::MAX)) as u32;
    let spell_ms = if row.held() {
        0
    } else {
        left(row.ready_at.to_micros_since_unix_epoch())
    };
    let category_ms = if row.held() {
        0x0800_0000
    } else {
        left(row.category_ready_micros)
    };
    (spell_ms != 0 || category_ms != 0).then_some(lyracore_protocol::codec::PetCooldown {
        spell: row.spell_id,
        category: row.category as u16,
        spell_ms,
        category_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BITE_1: u32 = 17253;
    const BITE_2: u32 = 17255;
    const DASH: u32 = 23099;
    const PASSIVE: u32 = 20782;
    const ENSLAVE_DEMON: u32 = 1098;

    fn chain(spell_id: u32) -> (u32, u8) {
        match spell_id {
            BITE_1 => (BITE_1, 1),
            BITE_2 => (BITE_1, 2),
            other => (other, 0),
        }
    }

    #[test]
    fn a_transferred_pet_keeps_absolute_deadlines_and_remints_the_live_cooldown() {
        use spacetimedb::Timestamp;
        let mut bar = PetBar::from(LegacyPetBar {
            id: 1,
            owner_guid: 2,
            hunter_pet_id: 3,
            creature_entry: 4,
            buttons: vec![0; BAR_BUTTONS],
            spells: vec![BITE_1],
            last_out: false,
        });
        assert!(bar.cooldowns.is_none());
        bar.cooldowns = Some(vec![SavedPetCooldown {
            spell_id: BITE_1,
            ready_at: Timestamp::from_micros_since_unix_epoch(2_000_000),
            category: 17,
            category_ready_micros: 4_000_000,
        }]);
        let bytes = spacetimedb::sats::bsatn::to_vec(&bar).unwrap();
        let arrived: PetBar = spacetimedb::sats::bsatn::from_slice(&bytes).unwrap();
        let cd = arrived.cooldowns.unwrap().pop().unwrap();
        assert!(cd.active(Timestamp::from_micros_since_unix_epoch(1_000_000)));
        assert!(!cd.active(Timestamp::from_micros_since_unix_epoch(2_000_000)));
        let row = cd.restore(77);
        assert_eq!((row.id, row.caster_guid, row.spell_id), (0, 77, BITE_1));
        let view = cooldown_view(&row, 1_000_000).unwrap();
        assert_eq!(
            (view.spell_ms, view.category, view.category_ms),
            (1000, 0, 0)
        );
        assert!(cooldown_view(&row, 2_000_000).is_none());
    }

    #[test]
    fn pet_recovery_uses_a_category_only_as_a_fallback_and_skips_permanent_holds() {
        let at = spacetimedb::Timestamp::from_micros_since_unix_epoch;
        let mut cd = SavedPetCooldown {
            spell_id: BITE_1,
            ready_at: at(i64::MAX),
            category: 17,
            category_ready_micros: 4_000_000,
        };
        assert!(!cd.active(at(1_000_000)));
        cd.ready_at = at(0);
        assert!(cd.active(at(3_000_000)));
        let row = cd.restore(77);
        assert_eq!(row.ready_at, at(4_000_000));
        assert_eq!((row.category, row.category_ready_micros), (0, 0));
    }

    #[test]
    fn autocast_deadlines_are_independent_of_creature_slices() {
        let now = 1_037_000;
        assert_eq!(next_cast_visit(now, now + 2_000_000), 3_037_000);
        assert_eq!(next_cast_visit(now, now + 8_000), 1_045_000);
        assert_eq!(next_cast_visit(now, now), 1_087_000);
        assert_eq!(next_cast_visit(now, NEVER_DUE), NEVER_DUE);
    }

    #[test]
    fn a_migrated_bar_keeps_existing_spells_and_shows_each_spell_buttons_state() {
        let mut saved = NEW_BAR;
        saved[3] = button(BITE_2, ACT_DISABLED);
        saved[4] = button(DASH, ACT_DISABLED);
        let spells = [
            button(BITE_2, ACT_ENABLED),
            button(DASH, ACT_DISABLED),
            button(PASSIVE, ACT_PASSIVE),
            button(BITE_1, ACT_COMMAND),
        ];
        let bar = Bar::migrated(&spells, &saved, &|spell_id| spell_id != DASH);
        assert_eq!(
            bar.spells,
            vec![button(BITE_2, ACT_ENABLED), button(PASSIVE, ACT_PASSIVE)]
        );
        assert_eq!(bar.buttons[3], button(BITE_2, ACT_ENABLED));
        assert_eq!(bar.buttons[4], button(0, ACT_DISABLED));
    }

    #[test]
    fn a_migrated_bar_that_is_not_ten_known_buttons_is_a_new_bar() {
        let spells = [button(BITE_1, ACT_DISABLED)];
        assert_eq!(Bar::migrated(&spells, &[], &|_| true).buttons, NEW_BAR);
        let mut saved = NEW_BAR;
        saved[0] = button(CMD_ATTACK as u32, 0x02);
        assert_eq!(Bar::migrated(&spells, &saved, &|_| true).buttons, NEW_BAR);
    }

    fn bar_with(spells: &[u32]) -> Bar {
        let mut bar = Bar::default();
        for &spell_id in spells {
            bar.learn(spell_id, spell_id == PASSIVE, &chain);
        }
        bar
    }

    #[test]
    fn thirds_keep_the_source_precision_at_both_boundaries() {
        let chances = [33.3333; 3];
        assert_eq!(rolled_candidate(&chances, 33.331), Some(0));
        assert_eq!(rolled_candidate(&chances, 66.666), Some(1));
        assert_eq!(rolled_candidate(&chances, 99.999), Some(2));
        assert_eq!(rolled_candidate(&chances, 100.), None);
    }

    #[test]
    fn demon_names_draw_each_half_independently_and_require_both() {
        let parts = [vec!["Aba".into(), "Az".into()], vec!["tik".into()]];
        assert_eq!(join_name(&parts, |n| n - 1).as_deref(), Some("Aztik"));
        assert_eq!(
            join_name(&[vec![], vec!["tik".into()]], |_| unreachable!()),
            None
        );
    }

    fn charm_spell(spell_id: u32) -> CharmSpell {
        CharmSpell {
            spell_id,
            passive: false,
            charms: false,
            autocast: true,
        }
    }

    #[test]
    fn a_charm_bar_knows_every_slot_spell_and_shows_the_castable_ones_that_do_not_charm() {
        let spells = [
            charm_spell(BITE_1),
            CharmSpell {
                passive: true,
                ..charm_spell(PASSIVE)
            },
            CharmSpell {
                charms: true,
                ..charm_spell(ENSLAVE_DEMON)
            },
            CharmSpell {
                autocast: false,
                ..charm_spell(DASH)
            },
        ];
        let bar = Bar::of_charm(&spells, &chain);
        assert_eq!(
            bar.spells,
            [
                button(BITE_1, ACT_DISABLED),
                button(PASSIVE, ACT_PASSIVE),
                button(ENSLAVE_DEMON, ACT_DISABLED),
                button(DASH, ACT_DISABLED),
            ]
        );
        let mut buttons = NEW_BAR;
        // vmangos shows a spell it will not autocast as ACT_PASSIVE.
        buttons[3] = button(BITE_1, ACT_DISABLED);
        buttons[4] = button(DASH, ACT_PASSIVE);
        assert_eq!(bar.buttons, buttons);
    }

    #[test]
    fn a_possess_bar_holds_attack_and_each_castable_spell_with_no_other_command() {
        let spells = [
            charm_spell(BITE_1),
            CharmSpell {
                passive: true,
                ..charm_spell(PASSIVE)
            },
        ];
        let bar = Bar::of_possession(&spells, &chain);
        let mut buttons = [button(0, ACT_PASSIVE); BAR_BUTTONS];
        buttons[0] = button(CMD_ATTACK as u32, ACT_COMMAND);
        buttons[1] = button(BITE_1, ACT_PASSIVE);
        assert_eq!(bar.buttons, buttons);
        assert_eq!(character_bar(true)[1..], [button(0, ACT_PASSIVE); 9]);
        assert_eq!(character_bar(false), NEW_BAR);
    }

    #[test]
    fn a_slot_keeps_its_selection_for_the_creatures_life() {
        let draw = |life, slot| slot_roll(42, life, 1894, slot);
        let choices = |life| {
            (0..4)
                .map(|slot| rolled_candidate(&[22., 78.], draw(life, slot)))
                .collect::<Vec<_>>()
        };
        let original = choices(1);
        assert!((2..100).any(|life| choices(life) != original));
        assert_eq!(choices(1), original);
        assert_ne!(draw(1, 0), draw(1, 1));
    }

    #[test]
    fn a_slot_roll_takes_the_candidate_whose_share_of_the_hundred_percent_holds_it() {
        // vmangos `Creature::UpdateEntry`: `roll > sum && roll <= sum + chance`.
        assert_eq!(rolled_candidate(&[], 1.0), None);
        assert_eq!(rolled_candidate(&[100.], 0.0), None);
        assert_eq!(rolled_candidate(&[100.], 0.001), Some(0));
        assert_eq!(rolled_candidate(&[100.], 100.0), Some(0));
        assert_eq!(rolled_candidate(&[33.33, 33.33], 33.33), Some(0));
        assert_eq!(rolled_candidate(&[33.33, 33.33], 33.331), Some(1));
        assert_eq!(rolled_candidate(&[33.33, 33.33], 66.67), None);
    }

    #[test]
    fn a_new_bar_holds_three_commands_four_empty_spell_buttons_and_three_reactions() {
        let bar = Bar::default();
        assert_eq!(
            bar.buttons,
            [
                0x0700_0002,
                0x0700_0001,
                0x0700_0000,
                0x8100_0000,
                0x8100_0000,
                0x8100_0000,
                0x8100_0000,
                0x0600_0002,
                0x0600_0001,
                0x0600_0000,
            ]
        );
        assert!(bar.spells.is_empty());
    }

    #[test]
    fn a_learned_spell_takes_the_first_empty_button_with_autocast_off_and_a_passive_takes_none() {
        let bar = bar_with(&[BITE_1, PASSIVE, DASH]);
        assert_eq!(bar.buttons[3], button(BITE_1, ACT_DISABLED));
        assert_eq!(bar.buttons[4], button(DASH, ACT_DISABLED));
        assert_eq!(bar.buttons[5], button(0, ACT_DISABLED));
        assert_eq!(
            bar.spells,
            [
                button(BITE_1, ACT_DISABLED),
                button(PASSIVE, ACT_PASSIVE),
                button(DASH, ACT_DISABLED)
            ]
        );
        assert_eq!(bar.passives().collect::<Vec<_>>(), [PASSIVE]);
    }

    #[test]
    fn family_passives_follow_the_known_spells_once_and_take_no_button() {
        let bar = bar_with(&[BITE_1, PASSIVE]).with_passives([8875, PASSIVE, 17223]);
        assert_eq!(
            bar.spells,
            [
                button(BITE_1, ACT_DISABLED),
                button(PASSIVE, ACT_PASSIVE),
                button(8875, ACT_PASSIVE),
                button(17223, ACT_PASSIVE)
            ]
        );
        assert_eq!(bar.buttons, bar_with(&[BITE_1]).buttons);
    }

    #[test]
    fn a_higher_rank_replaces_the_known_rank_on_its_button_and_keeps_its_autocast() {
        let mut bar = bar_with(&[BITE_1]);
        assert!(bar.set_autocast(BITE_1, true));
        assert!(bar.learn(BITE_2, false, &chain));
        assert_eq!(bar.buttons[3], button(BITE_2, ACT_ENABLED));
        assert_eq!(bar.spells, [button(BITE_2, ACT_ENABLED)]);
        assert!(!bar.learn(BITE_1, false, &chain), "a lower rank");
        assert!(!bar.learn(BITE_2, false, &chain), "the same rank");
        assert_eq!(bar.spells, [button(BITE_2, ACT_ENABLED)]);
    }

    #[test]
    fn a_fifth_spell_is_known_but_stays_off_the_full_bar() {
        let bar = bar_with(&[1, 2, 3, 4, 5]);
        assert_eq!(bar.spells.len(), 5);
        assert!(!bar.buttons.iter().any(|&listed| action_of(listed) == 5));
    }

    #[test]
    fn autocast_changes_the_known_spell_and_its_button_and_skips_passive_and_unknown_spells() {
        let mut bar = bar_with(&[BITE_1, PASSIVE]);
        assert!(bar.set_autocast(BITE_1, true));
        assert_eq!(bar.buttons[3], button(BITE_1, ACT_ENABLED));
        assert_eq!(bar.autocast_spells().collect::<Vec<_>>(), [BITE_1]);
        assert!(bar.set_autocast(BITE_1, false));
        assert_eq!(bar.buttons[3], button(BITE_1, ACT_DISABLED));
        assert_eq!(bar.autocast_spells().count(), 0);
        assert!(!bar.set_autocast(PASSIVE, true));
        assert!(!bar.set_autocast(DASH, true));
        assert_eq!(bar.known(PASSIVE), Some(ACT_PASSIVE));
    }

    #[test]
    fn swapping_follow_and_attack_survives_a_lone_command_and_preserves_family_passives() {
        let mut bar = Bar::default()
            .with_passives([8875, 17223, 19589, 19580, 19581, 19582, 19591, 20782, 20784]);
        assert!(bar.set_actions(&[(0, 117_440_513), (1, 117_440_514)]));
        let swapped = bar.clone();
        assert!(!bar.set_actions(&[(3, 117_440_514)]));
        assert_eq!(bar, swapped);
        assert_eq!(
            bar.buttons,
            [
                117_440_513,
                117_440_514,
                117_440_512,
                2_164_260_864,
                2_164_260_864,
                2_164_260_864,
                2_164_260_864,
                100_663_298,
                100_663_297,
                100_663_296
            ]
        );
        assert_eq!(
            bar.spells,
            [
                16_786_091, 16_794_439, 16_796_805, 16_796_796, 16_796_797, 16_796_798, 16_796_807,
                16_797_998, 16_798_000
            ]
        );
    }

    #[test]
    fn two_buttons_swap_places_and_a_spell_button_moves_to_an_empty_one() {
        let mut bar = bar_with(&[BITE_1, DASH]);
        let (bite, dash) = (bar.buttons[3], bar.buttons[4]);
        assert!(bar.set_actions(&[(3, dash), (4, bite)]));
        assert_eq!((bar.buttons[3], bar.buttons[4]), (dash, bite));
        assert!(bar.set_actions(&[(6, bite), (4, button(0, ACT_DISABLED))]));
        assert_eq!(bar.buttons[6], bite);
        assert_eq!(bar.buttons[4], button(0, ACT_DISABLED));
    }

    #[test]
    fn a_command_button_swaps_with_a_spell_button_but_cannot_be_set_alone_or_invented() {
        let mut bar = bar_with(&[BITE_1]);
        let (attack, bite) = (bar.buttons[0], bar.buttons[3]);
        let before = bar.clone();
        assert!(!bar.set_actions(&[(4, attack)]), "a lone command change");
        assert!(
            !bar.set_actions(&[(0, bite), (3, button(1, ACT_COMMAND))]),
            "the command moved is not the one at the other position"
        );
        assert!(!bar.set_actions(&[(10, bite), (3, attack)]), "position 10");
        assert_eq!(bar, before);
        assert!(bar.set_actions(&[(0, bite), (3, attack)]));
        assert_eq!((bar.buttons[0], bar.buttons[3]), (bite, attack));
    }

    #[test]
    fn a_button_for_a_spell_the_pet_does_not_know_is_skipped_and_a_state_sets_autocast() {
        let mut bar = bar_with(&[BITE_1]);
        assert!(bar.set_actions(&[(4, button(DASH, ACT_DISABLED))]));
        assert_eq!(bar.buttons[4], button(0, ACT_DISABLED));
        assert!(bar.set_actions(&[(4, button(BITE_1, ACT_ENABLED))]));
        assert_eq!(bar.buttons[4], button(BITE_1, ACT_ENABLED));
        assert_eq!(bar.known(BITE_1), Some(ACT_ENABLED));
        assert!(bar.set_actions(&[(4, button(0, ACT_DISABLED))]));
        assert_eq!(
            bar.known(BITE_1),
            Some(ACT_ENABLED),
            "removing keeps the state"
        );
    }

    #[test]
    fn a_passive_or_no_autocast_spell_is_not_autocastable() {
        let mut spell = Spell::blank(1, "Fixture");
        assert!(autocastable(&spell));
        spell.attributes = SPELL_ATTR_PASSIVE;
        assert!(!autocastable(&spell));
        spell.attributes = 0;
        spell.attributes_ex = SPELL_ATTR_EX_NO_AUTOCAST_AI;
        assert!(!autocastable(&spell));
    }

    fn spell_with(cooldown_ms: u32, duration_ms: u32, kinds: &[u8]) -> LoadedSpell {
        let mut header = Spell::blank(1, "Fixture");
        header.cooldown_ms = cooldown_ms;
        header.duration_ms = duration_ms;
        let effects = kinds
            .iter()
            .enumerate()
            .map(|(index, &kind)| SpellEffect {
                kind,
                ..SpellEffect::blank(1, index as u8)
            })
            .collect();
        LoadedSpell { header, effects }
    }

    #[test]
    fn a_buff_shorter_than_its_cooldown_or_one_that_adds_flat_damage_waits_for_combat() {
        use lyracore_shared::spell::taxonomy::A_MOD_DAMAGE_DONE_PCT;
        assert!(waits_for_combat(&spell_with(
            30_000,
            15_000,
            &[A_MOD_SPEED]
        )));
        assert!(!waits_for_combat(&spell_with(0, 0, &[A_MOD_SPEED])));
        // Furious Howl: SPELL_AURA_MOD_DAMAGE_DONE, with a cooldown as long as its Aura.
        assert!(waits_for_combat(&spell_with(
            10_000,
            10_000,
            &[A_MOD_DAMAGE_DONE_FLAT]
        )));
        assert!(!waits_for_combat(&spell_with(
            10_000,
            10_000,
            &[A_MOD_DAMAGE_DONE_PCT]
        )));
    }

    #[test]
    fn pet_buffs_respect_category_recovery_permanent_duration_and_fire_shield() {
        let mut buff = spell_with(0, 10_000, &[]);
        buff.header.category_cooldown_ms = 20_000;
        assert!(needs_victim(&buff));
        buff.header.duration_ms = u32::MAX;
        assert!(!needs_victim(&buff));
        buff.header.cast_flags |= CAST_FLAG_PET_COMBAT_BUFF;
        assert!(needs_victim(&buff));
        buff.header.family_name = 5;
        buff.header.family_flags = 1 << 23;
        assert!(needs_victim(&buff));
        buff.header.visual_id = 289;
        assert!(!needs_victim(&buff));
    }

    #[test]
    fn a_harmful_spell_and_a_buff_kept_for_combat_need_a_victim() {
        let mut bite = spell_with(10_000, 0, &[E_DAMAGE]);
        bite.header.is_negative = true;
        assert!(needs_victim(&bite));
        assert!(needs_victim(&spell_with(30_000, 15_000, &[A_MOD_SPEED])));
        assert!(!needs_victim(&spell_with(0, 60_000, &[A_MOD_SPEED])));
    }

    fn effects_aimed_at(targets: &[u8]) -> Vec<SpellEffect> {
        targets
            .iter()
            .enumerate()
            .map(|(index, &target)| SpellEffect {
                target,
                ..SpellEffect::blank(1, index as u8)
            })
            .collect()
    }

    #[test]
    fn a_peaceful_pet_spell_checks_combat_before_the_target() {
        use lyracore_shared::constants::unit_flags::IN_COMBAT;
        let mut spell = Spell::blank(1, "Pet spell");
        assert!(!pet_combat_blocks(IN_COMBAT, &spell));
        spell.attributes = 0x1000_0000;
        assert!(pet_combat_blocks(IN_COMBAT, &spell));
        assert!(!pet_combat_blocks(0, &spell));
    }

    #[test]
    fn pet_targets_distinguish_hostility_from_attack_validity() {
        let enemy = effects_aimed_at(&[T_TARGET_ENEMY]);
        assert!(!pet_target_allowed(true, true, &enemy, || true));
        assert!(pet_target_allowed(true, false, &enemy, || false));
        assert!(!pet_target_allowed(false, false, &enemy, || false));
        assert!(pet_target_allowed(
            false,
            false,
            &effects_aimed_at(&[T_TARGET_ANY]),
            || false
        ));
    }

    #[test]
    fn a_button_cast_needs_a_target_only_when_its_first_effect_selects_a_unit() {
        let selects = |targets: &[u8]| first_effect_selects_unit(&effects_aimed_at(targets));
        for target in [
            T_TARGET_ENEMY,
            T_TARGET_ALLY,
            T_TARGET_ANY,
            T_CHAIN_ALLY,
            T_TARGET_GROUP_CLASS,
        ] {
            assert!(selects(&[target, T_SELF]), "{target}");
        }
        assert!(!selects(&[T_SELF, T_TARGET_ENEMY]));
        assert!(!selects(&[T_PARTY_AREA]));
        assert!(!selects(&[T_TARGET_SUBGROUP]), "target 37 is not selected");
        assert!(!selects(&[]));
    }

    #[test]
    fn cmsg_pet_cast_spell_needs_a_target_when_any_effect_aims_at_a_unit() {
        let needs = |targets: &[u8]| {
            effects_aimed_at(targets)
                .iter()
                .any(|effect| needs_unit(effect.target))
        };
        assert!(needs(&[T_SELF, T_TARGET_ENEMY]));
        assert!(needs(&[T_TARGET_ALLY]));
        assert!(!needs(&[T_SELF, T_PARTY_AREA]));
        assert!(!needs(&[T_CHAIN_ALLY]), "target 45 is not in CheckPetCast");
    }

    #[test]
    fn a_party_buff_reaches_the_pet_itself_and_an_ally_in_its_radius() {
        let (itself, other) = (true, false);
        let (harmable, friend) = (true, false);
        let (inside, outside) = (true, false);
        // `combat::may_harm` holds for the pet and itself.
        assert!(effect_reaches(T_PARTY_AREA, itself, harmable, outside));
        assert!(effect_reaches(T_PARTY_AREA, other, friend, inside));
        assert!(!effect_reaches(T_PARTY_AREA, other, friend, outside));
        assert!(!effect_reaches(T_PARTY_AREA, other, harmable, inside));
    }

    #[test]
    fn an_attack_reaches_an_enemy_and_a_self_buff_only_the_pet() {
        let (itself, other) = (true, false);
        let (harmable, friend) = (true, false);
        assert!(effect_reaches(T_TARGET_ENEMY, other, harmable, false));
        assert!(!effect_reaches(T_TARGET_ENEMY, other, friend, false));
        assert!(!effect_reaches(T_TARGET_ENEMY, itself, harmable, true));
        assert!(effect_reaches(T_AREA_ENEMY, other, harmable, true));
        assert!(!effect_reaches(T_AREA_ENEMY, other, harmable, false));
        assert!(effect_reaches(T_SELF, itself, harmable, true));
        assert!(!effect_reaches(T_SELF, other, friend, true));
        assert!(effect_reaches(T_TARGET_ALLY, itself, harmable, true));
        assert!(!effect_reaches(T_TARGET_ALLY, other, harmable, true));
    }
}
