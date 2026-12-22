//! A creature's rest state: what vmangos `Creature::LoadCreatureAddon` shows outside combat.

use lyracore_shared::constants::{self, creature_traits, sheath_state, unit_dynamic_flags};
use lyracore_shared::spell::taxonomy::KIND_AURA_BIT;
use spacetimedb::{table, ReducerContext, Table};

use super::presentation::game_creature_presentation;
use super::spawn::{CreatureSpawn, CreatureTemplate};
use crate::spell::cast::resolve::{cast_self_aura, CastOrigin};
use crate::{
    game_creature_spawn, game_creature_template, game_spell_effect, game_world_entity, WorldEntity,
};

// Creature::LoadCreatureAddon keeps the original mount for this life, even
// after the event that supplied the creating template stops.
#[table(accessor = game_creature_event_mount, name = "volatile_game_creature_event_mount")]
pub struct CreatureEventMount {
    #[primary_key]
    pub creature_guid: u64,
    pub display_id: u32,
}
crate::outside_table_catalog!(game_creature_event_mount);

pub(super) fn remember_event_mount(ctx: &ReducerContext, creature_guid: u64, display_id: u32) {
    ctx.db
        .game_creature_event_mount()
        .insert(CreatureEventMount {
            creature_guid,
            display_id,
        });
}

const STAND_STATE_MASK: u32 = 0xFF;

impl WorldEntity {
    /// Shows `spawn`'s rest state and notes whether it has one; `holds` picks the spells that count.
    pub(crate) fn take_rest(
        &mut self,
        spawn: &CreatureSpawn,
        template: &CreatureTemplate,
        holds: impl Fn(u32) -> bool,
    ) {
        self.take_rest_with_mount(spawn, template, spawn.rest_mount(template), holds);
    }

    fn take_rest_with_mount(
        &mut self,
        spawn: &CreatureSpawn,
        template: &CreatureTemplate,
        mount: u32,
        holds: impl Fn(u32) -> bool,
    ) {
        self.unit_bytes_1 = (self.unit_bytes_1 & !STAND_STATE_MASK) | u32::from(spawn.stand_state);
        self.unit_bytes_2 = sheath_state::packed_with(self.unit_bytes_2, spawn.sheath_state);
        self.emote_state = spawn.emote_state;
        // vmangos `Creature::LoadCreatureAddon` mounts a default mount and never dismounts.
        if mount != 0 {
            self.mount_display_id = mount;
        }
        if template.traits & creature_traits::APPEARS_DEAD != 0 {
            self.dynamic_flags |= unit_dynamic_flags::DEAD;
        }
        let rests = spawn.stand_state != 0
            || spawn.sheath_state != sheath_state::MELEE
            || spawn.emote_state != 0
            || mount != 0
            || spawn.rest_auras(template).into_iter().any(holds);
        self.traits = if rests {
            self.traits | creature_traits::RESTS
        } else {
            self.traits & !creature_traits::RESTS
        };
    }

    /// vmangos `Creature::OnEnterCombat`: a creature stands up, drops its emote state and dismounts.
    pub(crate) fn leave_rest(&mut self) {
        self.unit_bytes_1 &= !STAND_STATE_MASK;
        self.emote_state = 0;
        self.mount_display_id = 0;
    }

    /// Even without an addon, a script can leave a combat pose to reset at home.
    #[cfg(test)]
    pub(crate) fn needs_rest_reset(&self) -> bool {
        self.has_trait(creature_traits::RESTS)
            || self.unit_bytes_1 & STAND_STATE_MASK != 0
            || self.unit_bytes_2 & 0xff != u32::from(sheath_state::MELEE)
            || self.emote_state != 0
    }

    /// A move ends a held emote. Moving or turning a possessed creature also stands it up.
    pub(crate) fn rise_on_move(&mut self, movement_flags: u32) -> bool {
        use lyracore_shared::movement_flags::{MASK_MOVING, MASK_MOVING_OR_TURN};
        let before = (self.unit_bytes_1, self.emote_state);
        if movement_flags & MASK_MOVING != 0 {
            self.emote_state = 0;
        }
        if !self.is_player() && movement_flags & MASK_MOVING_OR_TURN != 0 {
            self.unit_bytes_1 &= !STAND_STATE_MASK;
        }
        before != (self.unit_bytes_1, self.emote_state)
    }

    /// vmangos `Pet::Create` gives a pet no rest state; `EffectSummonGuardian` loads a guardian's.
    pub(crate) fn forgo_rest(&mut self) {
        self.leave_rest();
        self.traits &= !creature_traits::RESTS;
    }
}

fn loads_default_auras(creature: &WorldEntity) -> bool {
    creature.has_trait(creature_traits::RESTS)
        || super::mini_pet::is_mini_pet(creature.guid, creature.owner_guid)
}

fn spawning(creature: &mut WorldEntity, active: bool) {
    if active {
        creature.unit_flags |= constants::unit_flags::SPAWNING;
    } else {
        creature.unit_flags &= !constants::unit_flags::SPAWNING;
    }
}

pub(crate) fn finish_spawn(ctx: &ReducerContext, guid: u64) {
    if let Some(mut creature) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|unit| !unit.is_player())
    {
        spawning(&mut creature, false);
        creature.traits &= !creature_traits::INVISIBLE;
        creature.update(ctx);
    }
}

/// Casts a new creature's rest Auras and spawn spell.
pub(crate) fn settle_at_spawn(ctx: &ReducerContext, creature: &WorldEntity) {
    let Some(template) = ctx.db.game_creature_template().entry().find(creature.entry) else {
        return;
    };
    if loads_default_auras(creature) {
        let spawn = ctx.db.game_creature_spawn().guid().find(creature.guid);
        hold_rest_auras(
            ctx,
            creature,
            rest_auras(spawn.as_ref(), &template),
            CastOrigin::Unseen,
        );
    }
    // Totem::Summon adds the unit to the map, plays its spawn animation,
    // then casts the passive, including on an immediate replacement.
    if creature.owner_guid != 0
        && super::eventai::mobility::totem_slot(ctx, creature.guid).is_some()
    {
        crate::native::object::spawn_anim(ctx, creature.guid);
    }
    if template.totem_spell_id != 0 {
        super::totem::activate(ctx, creature, &template);
    }
    if template.spawn_spell_id == 0 {
        return;
    }
    use crate::spell::{
        self, CreatureSpellCasterAdmission, CreatureSpellStart, CreatureSpellStartMode,
        CreatureSpellTarget,
    };
    let Some(mut creature) = ctx.db.game_world_entity().guid().find(creature.guid) else {
        return;
    };
    spawning(&mut creature, true);
    let creature = creature.update(ctx);
    if let Err(reason) = spell::start_creature_spell(
        ctx,
        CreatureSpellStart {
            caster_guid: creature.guid,
            caster_level: creature.level as u8,
            spell_id: template.spawn_spell_id,
            mode: CreatureSpellStartMode::Direct,
            target: CreatureSpellTarget::Unit(creature.guid),
            interrupt_previous: false,
            admission: CreatureSpellCasterAdmission::Living,
        },
    ) {
        if let Some(mut current) = ctx.db.game_world_entity().guid().find(creature.guid) {
            spawning(&mut current, false);
            current.update(ctx);
        }
        spacetimedb::log::warn!(
            "creature {} cannot cast its spawn spell {}: {reason}",
            creature.guid,
            template.spawn_spell_id
        );
    }
}

/// Death clears the whole motion stack. Random, waypoint and cyclic generators
/// restore the default gait on finalization, even under a chase. Idle does not.
pub(crate) fn clear_death_motion(
    ctx: &ReducerContext,
    guid: u64,
    template: Option<&CreatureTemplate>,
) {
    let movement = ctx
        .db
        .game_creature_spawn()
        .guid()
        .find(guid)
        .map(|spawn| spawn.movement_type)
        .or_else(|| template.map(|row| row.movement_type));
    if matches!(
        movement,
        Some(super::MOVEMENT_RANDOM | super::MOVEMENT_WAYPOINT | 3)
    ) {
        super::cycle::set_chase_mode(ctx, guid, false);
    }
}

/// vmangos `HomeMovementGenerator::Finalize`: shows the rest state again and recasts its Auras.
pub(crate) fn take_back(ctx: &ReducerContext, creature_guid: u64) {
    super::cycle::set_chase_mode(ctx, creature_guid, false);
    if let Some(spawn) = rest_spawn(ctx, creature_guid) {
        reload(ctx, &spawn);
    }
}

fn reload(ctx: &ReducerContext, spawn: &CreatureSpawn) {
    let creature_guid = spawn.guid;
    let Some(mut creature) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return;
    };
    let Some(template) = rest_template(ctx, spawn, creature.entry) else {
        return;
    };
    let pose = |unit: &WorldEntity| {
        (
            unit.unit_bytes_1,
            unit.unit_bytes_2,
            unit.emote_state,
            unit.mount_display_id,
            unit.dynamic_flags,
            unit.traits,
        )
    };
    let before = pose(&creature);
    let mount = ctx
        .db
        .game_creature_presentation()
        .creature_guid()
        .find(creature_guid)
        .and_then(|state| state.default_mount_override)
        .unwrap_or_else(|| spawn.rest_mount(&template));
    creature.take_rest_with_mount(spawn, &template, mount, |spell_id| {
        holds_aura(ctx, spell_id)
    });
    let creature = if pose(&creature) == before {
        creature
    } else {
        creature.update(ctx)
    };
    hold_rest_auras(
        ctx,
        &creature,
        spawn.rest_auras(&template),
        CastOrigin::Triggered,
    );
}

// A summon has no database addon. Its GUID retains the creating template even
// after UpdateEntry, so reloads keep that template's mount and use the new Auras.
fn rest_spawn(ctx: &ReducerContext, guid: u64) -> Option<CreatureSpawn> {
    ctx.db.game_creature_spawn().guid().find(guid).or_else(|| {
        use super::eventai::mobility::game_creature_ai_summon_origin;
        ctx.db
            .game_creature_ai_summon_origin()
            .creature_guid()
            .find(guid)?;
        Some(CreatureSpawn {
            entry: (lyracore_shared::guid::low(guid) >> 24) as u32,
            ..crate::world_rows::defaulted(guid)
        })
    })
}

/// vmangos `Creature::UpdateEntry`: a spawn with no rest state of its own takes the new template's.
pub(crate) fn follow_template(ctx: &ReducerContext, creature_guid: u64, left: &CreatureTemplate) {
    let Some(spawn) = rest_spawn(ctx, creature_guid).filter(|spawn| !spawn.has_own_rest_state())
    else {
        return;
    };
    let left = [left.aura_1, left.aura_2, left.aura_3, left.aura_4];
    let shed = crate::spell::auras_on(ctx, creature_guid)
        .filter(|aura| left.contains(&aura.spell_id))
        .collect();
    crate::spell::shed_auras(ctx, shed);
    reload(ctx, &spawn);
}

// A template change replaces the Auras but leaves the creating template's mount.
fn rest_template(
    ctx: &ReducerContext,
    spawn: &CreatureSpawn,
    entry: u32,
) -> Option<CreatureTemplate> {
    let templates = ctx.db.game_creature_template();
    let mut template = templates.entry().find(entry)?;
    if let Some(mount) = ctx
        .db
        .game_creature_event_mount()
        .creature_guid()
        .find(spawn.guid)
    {
        template.mount_display_id = mount.display_id;
    } else if spawn.entry != entry {
        if let Some(own) = templates.entry().find(spawn.entry) {
            template.mount_display_id = own.mount_display_id;
        }
    }
    Some(template)
}

/// vmangos `HandleEmote`: a creature holds a state emote, 0 clears it, others play once.
pub(crate) fn play_emote(
    ctx: &ReducerContext,
    mut unit: WorldEntity,
    emote_id: u32,
    target_guid: u64,
) -> Result<(), crate::Refusal> {
    if unit.is_player() || constants::emote::is_one_shot(emote_id) {
        return crate::chat::emit_emote(ctx, unit, 0, emote_id, target_guid, None);
    }
    if emote_id != 0 && !constants::emote::is_state(emote_id) {
        return Ok(());
    }
    if unit.dead {
        return Err("a dead creature cannot emote".into());
    }
    if unit.emote_state != emote_id {
        unit.emote_state = emote_id;
        unit.update(ctx);
    }
    Ok(())
}

/// Whether `unit_guid` is a creature that keeps its positive Auras through an evade.
pub(crate) fn keeps_positive_auras_on_evade(ctx: &ReducerContext, unit_guid: u64) -> bool {
    ctx.db
        .game_world_entity()
        .guid()
        .find(unit_guid)
        .is_some_and(|unit| unit.has_trait(creature_traits::KEEPS_POSITIVE_AURAS))
}

/// The squared distance from spawn that counts as home: the leash, or a longer wander.
pub(crate) fn home_leash_sq(wander_distance: f32) -> f32 {
    super::ai::RETURN_LEASH_SQ.max(wander_distance * wander_distance)
}

fn rest_auras(spawn: Option<&CreatureSpawn>, template: &CreatureTemplate) -> [u32; 4] {
    match spawn {
        Some(spawn) => spawn.rest_auras(template),
        None => [
            template.aura_1,
            template.aura_2,
            template.aura_3,
            template.aura_4,
        ],
    }
}

// Casting a spell that leaves no Aura would fire it at once, where vmangos holds its Aura.
pub(crate) fn holds_aura(ctx: &ReducerContext, spell_id: u32) -> bool {
    spell_id != 0
        && ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(&spell_id)
            .any(|effect| effect.kind & KIND_AURA_BIT != 0)
}

// As vmangos `LoadDefaultAuras`, casts each spell whose Aura the creature does not hold.
fn hold_rest_auras(
    ctx: &ReducerContext,
    creature: &WorldEntity,
    spells: [u32; 4],
    origin: CastOrigin,
) {
    for spell_id in spells
        .into_iter()
        .filter(|&spell_id| holds_aura(ctx, spell_id))
    {
        if crate::spell::auras_on(ctx, creature.guid).any(|aura| aura.spell_id == spell_id) {
            continue;
        }
        if let Err(reason) =
            cast_self_aura(ctx, creature.guid, spell_id, creature.level as u8, origin)
        {
            spacetimedb::log::warn!(
                "creature {} cannot cast its rest Aura {spell_id}: {reason}",
                creature.guid
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mini_pets_load_template_auras_without_a_rest_pose() {
        let mut pet = WorldEntity::blank(lyracore_shared::guid::character_pet(7), 0, 0, [0.0; 4]);
        pet.owner_guid = 7;
        pet.forgo_rest();
        assert!(!loads_default_auras(&pet));
        pet.guid |= 1 << 46;
        assert!(loads_default_auras(&pet));
        assert!(!pet.has_trait(creature_traits::RESTS));
    }

    #[test]
    fn spawn_protection_lasts_until_landing_and_preserves_other_flags() {
        let mut unit = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        unit.unit_flags = constants::unit_flags::PACIFIED;
        spawning(&mut unit, true);
        assert_ne!(unit.unit_flags & constants::unit_flags::SPAWNING, 0);
        spawning(&mut unit, false);
        assert_eq!(unit.unit_flags, constants::unit_flags::PACIFIED);
    }

    fn spawn() -> CreatureSpawn {
        crate::world_rows::defaulted(7)
    }

    fn template() -> CreatureTemplate {
        CreatureTemplate::blank(1, "Rester")
    }

    fn every_spell(spell_id: u32) -> bool {
        spell_id != 0
    }

    #[test]
    fn an_empty_addon_blocks_template_rest_reload() {
        let mut row = spawn();
        assert!(!row.has_own_rest_state());
        row.has_addon = true;
        assert!(row.has_own_rest_state());
    }

    #[test]
    fn a_rest_aura_shows_its_launch_only_on_visible_recasts() {
        let mut aura = crate::Spell::blank(11966, "Rest Aura");
        assert!(!CastOrigin::Triggered.sends_launch(&aura));
        for (visual, speed, flags) in [
            (1, 0.0, 0),
            (0, 20.0, 0),
            (0, 0.0, crate::spell::CAST_FLAG_CHANNELED),
        ] {
            aura.visual_id = visual;
            aura.speed_yps = speed;
            aura.cast_flags = flags;
            assert!(!CastOrigin::Unseen.sends_launch(&aura));
            assert!(CastOrigin::Triggered.sends_launch(&aura));
        }
    }

    #[test]
    fn a_spawn_with_no_rest_state_stands_armed_and_rides_its_templates_mount() {
        let mut creature = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        creature.take_rest(
            &spawn(),
            &CreatureTemplate {
                mount_display_id: 2_404,
                ..template()
            },
            every_spell,
        );
        assert_eq!(creature.unit_bytes_1 & STAND_STATE_MASK, 0);
        assert_eq!(creature.unit_bytes_2 & 0xFF, u32::from(sheath_state::MELEE));
        assert_eq!(creature.emote_state, 0);
        assert_eq!(creature.mount_display_id, 2_404);
        assert_ne!(creature.traits & creature_traits::RESTS, 0);
        creature.forgo_rest();
        assert_eq!((creature.mount_display_id, creature.traits), (0, 0));
        creature.take_rest(&spawn(), &template(), every_spell);
        assert_eq!(creature.traits, 0, "a creature with no rest state");
    }

    #[test]
    fn returning_home_uses_the_script_default_even_when_it_clears_a_template_mount() {
        let mut creature = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        let mounted = CreatureTemplate {
            mount_display_id: 2404,
            ..template()
        };
        creature.take_rest_with_mount(&spawn(), &mounted, 239, every_spell);
        assert_eq!(creature.mount_display_id, 239);
        creature.leave_rest();
        creature.take_rest_with_mount(&spawn(), &mounted, 0, every_spell);
        assert_eq!(creature.mount_display_id, 0);
    }

    #[test]
    fn a_combat_pose_or_a_custom_sheath_alone_needs_a_reset() {
        let mut creature = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        creature.take_rest(&spawn(), &template(), every_spell);
        assert!(!creature.needs_rest_reset());
        creature.emote_state = 233;
        assert!(creature.needs_rest_reset());
        creature.emote_state = 0;
        creature.unit_bytes_1 = 3;
        assert!(creature.needs_rest_reset());
        creature.unit_bytes_1 = 0;
        creature.unit_bytes_2 = u32::from(sheath_state::RANGED);
        assert!(creature.needs_rest_reset());
        let unarmed = CreatureSpawn {
            sheath_state: sheath_state::UNARMED,
            ..spawn()
        };
        creature.take_rest(&unarmed, &template(), every_spell);
        creature.unit_bytes_2 = u32::from(sheath_state::MELEE);
        assert!(creature.needs_rest_reset());
    }

    #[test]
    fn a_rest_state_with_no_default_mount_leaves_a_scripts_mount_on() {
        let mut creature = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        creature.mount_display_id = 207;
        creature.take_rest(&spawn(), &template(), every_spell);
        assert_eq!(creature.mount_display_id, 207);
        assert_eq!(creature.traits, 0, "a script's mount is no rest state");
    }

    #[test]
    fn a_spawn_that_names_any_part_of_a_rest_state_has_its_own() {
        assert!(!spawn().has_own_rest_state());
        for named in [
            CreatureSpawn {
                stand_state: 3,
                ..spawn()
            },
            CreatureSpawn {
                sheath_state: sheath_state::UNARMED,
                ..spawn()
            },
            CreatureSpawn {
                emote_state: 233,
                ..spawn()
            },
            CreatureSpawn {
                mount_display_id: 0,
                ..spawn()
            },
            CreatureSpawn {
                aura_4: 11_966,
                ..spawn()
            },
        ] {
            assert!(named.has_own_rest_state());
        }
    }

    #[test]
    fn a_rest_spell_that_leaves_no_aura_is_no_rest_state() {
        let named = CreatureSpawn {
            aura_1: 11_966,
            ..spawn()
        };
        let mut creature = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        creature.take_rest(&named, &template(), |_| false);
        assert_eq!(creature.traits, 0);
        creature.take_rest(&named, &template(), every_spell);
        assert_ne!(creature.traits & creature_traits::RESTS, 0);
    }

    #[test]
    fn a_spawns_own_rest_state_replaces_its_templates() {
        let resting = CreatureSpawn {
            stand_state: 3,
            sheath_state: sheath_state::UNARMED,
            emote_state: 233,
            mount_display_id: 0,
            aura_1: 11_966,
            ..spawn()
        };
        let mounted = CreatureTemplate {
            mount_display_id: 2_404,
            aura_1: 3_616,
            aura_2: 8_876,
            ..template()
        };
        let mut creature = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        creature.unit_bytes_1 = 0x0100_0000;
        creature.take_rest(&resting, &mounted, every_spell);
        assert_eq!(creature.unit_bytes_1, 0x0100_0003, "the other bytes stay");
        assert_eq!(creature.unit_bytes_2 & 0xFF, 0);
        assert_eq!(creature.emote_state, 233);
        assert_eq!(creature.mount_display_id, 0, "0 rides no mount");
        assert_eq!(resting.rest_auras(&mounted), [11_966, 0, 0, 0]);
        assert_eq!(spawn().rest_auras(&mounted), [3_616, 8_876, 0, 0]);
    }

    #[test]
    fn combat_stands_a_creature_up_and_takes_its_emote_state_and_mount() {
        let mut creature = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        creature.unit_bytes_1 = 0x0100_0008;
        creature.unit_bytes_2 = u32::from(sheath_state::MELEE);
        creature.emote_state = 233;
        creature.mount_display_id = 2_404;
        creature.leave_rest();
        assert_eq!(creature.unit_bytes_1, 0x0100_0000);
        assert_eq!(creature.unit_bytes_2, u32::from(sheath_state::MELEE));
        assert_eq!((creature.emote_state, creature.mount_display_id), (0, 0));
    }

    #[test]
    fn a_possessed_creature_stands_on_a_turn_and_ends_its_emote_only_on_a_move() {
        use lyracore_shared::movement_flags::{FORWARD, TURN_LEFT};
        let mut creature = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        creature.unit_bytes_1 = 0x0100_0008;
        creature.emote_state = 233;
        creature.mount_display_id = 2_404;
        assert!(!creature.rise_on_move(0), "a stop changes nothing");
        assert!(creature.rise_on_move(TURN_LEFT));
        assert_eq!(
            (creature.unit_bytes_1, creature.emote_state),
            (0x0100_0000, 233)
        );
        assert!(creature.rise_on_move(FORWARD));
        assert_eq!(creature.emote_state, 0);
        assert_eq!(
            creature.mount_display_id, 2_404,
            "a possessed creature keeps its mount"
        );
        assert!(!creature.rise_on_move(FORWARD));
    }

    #[test]
    fn a_template_that_appears_dead_spawns_with_the_dead_flag() {
        let mut creature = WorldEntity::blank(7, 0, 0, [0.0; 4]);
        creature.take_rest(
            &spawn(),
            &CreatureTemplate {
                traits: creature_traits::APPEARS_DEAD,
                ..template()
            },
            every_spell,
        );
        assert_eq!(creature.dynamic_flags, unit_dynamic_flags::DEAD);
    }

    #[test]
    fn spawn_flags_hide_only_the_named_copy_and_scale_only_the_respawn_delay() {
        use constants::creature_spawn_flags::{
            DYNAMIC_RESPAWN_TIME, NOT_VISIBLE, RANDOM_RESPAWN_TIME,
        };
        let mut copy = spawn();
        copy.respawn_secs = 300;
        let visible = |spawn: &CreatureSpawn| {
            !crate::creatures::spawn::build_creature_from_template(spawn, &template(), 0, 0)
                .has_trait(creature_traits::INVISIBLE)
        };
        assert!(visible(&copy));
        assert_eq!(copy.population_delay(300, || unreachable!()), 300);
        copy.spawn_flags = NOT_VISIBLE | DYNAMIC_RESPAWN_TIME | RANDOM_RESPAWN_TIME;
        assert!(!visible(&copy));
        let (base, spread) = copy.respawn_delays(0, 20);
        assert_eq!(base, 300);
        assert_eq!(copy.population_delay(spread, || 2500), 330);
        assert_eq!(copy.population_delay(spread, || 5000), 165);
    }

    #[test]
    fn a_death_rolls_its_respawn_delay_across_the_spawns_range() {
        let ranged = CreatureSpawn {
            respawn_secs: 300,
            respawn_max_secs: 600,
            ..spawn()
        };
        assert_eq!(ranged.respawn_delays(0, 0), (300, 300));
        assert_eq!(ranged.respawn_delays(300, 0), (600, 600));
        assert_eq!(ranged.respawn_delays(301, 0), (300, 300));
        let fixed = CreatureSpawn {
            respawn_secs: 300,
            ..spawn()
        };
        assert_eq!(fixed.respawn_delays(12_345, 0), (300, 300));
        let spread = CreatureSpawn {
            spawn_flags: constants::creature_spawn_flags::RANDOM_RESPAWN_TIME,
            ..fixed
        };
        assert_eq!(spread.respawn_delays(0, 0), (300, 270));
        assert_eq!(spread.respawn_delays(0, 20), (300, 330));
        assert_eq!(spread.respawn_delays(0, 21), (300, 270));
    }

    #[test]
    fn an_operators_new_respawn_delay_drops_the_spawns_range() {
        let ranged = CreatureSpawn {
            respawn_secs: 300,
            respawn_max_secs: 600,
            ..spawn()
        };
        let mut moved = ranged.clone();
        moved.set_respawn_secs(300);
        assert_eq!((moved.respawn_secs, moved.respawn_max_secs), (300, 600));
        let mut retimed = ranged;
        retimed.set_respawn_secs(120);
        assert_eq!((retimed.respawn_secs, retimed.respawn_max_secs), (120, 0));
    }

    #[test]
    fn a_long_wander_widens_the_home_leash() {
        assert_eq!(home_leash_sq(0.0), super::super::ai::RETURN_LEASH_SQ);
        assert_eq!(home_leash_sq(5.0), super::super::ai::RETURN_LEASH_SQ);
        assert_eq!(home_leash_sq(20.0), 400.0);
    }
}
