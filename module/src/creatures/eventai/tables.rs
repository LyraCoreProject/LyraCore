use crate::creatures::tick::CreaturePathPoint;
use spacetimedb::table;

// The flat EventAI row shape the cycle harness decodes; runtime uses CreatureAiDefinition.
#[cfg(test)]
#[derive(Clone)]
pub struct CreatureAiEvent {
    pub id: u64,
    pub creature_entry: u32,
    pub event_type: u8,
    pub action_type: u8,
    pub text: String,
    pub spell_id: u32,
    pub initial_min_ms: u32,
    pub initial_max_ms: u32,
    pub repeat_min_ms: u32,
    pub repeat_max_ms: u32,
    pub source_rule_id: u64,
    pub action_order: u8,
    pub creature_guid: u64,
    pub chance_pct: u8,
    pub allowed_phase_mask: u32,
    pub source_flags: u32,
    pub repeat_policy: u8,
    pub event_param_1: u32,
    pub event_param_2: u32,
    pub event_param_3: u32,
    pub event_param_4: u32,
    pub event_param_5: u32,
    pub event_param_6: u32,
    pub action_param_1: u32,
    pub action_param_2: u32,
    pub action_param_3: u32,
    pub target_policy: u8,
    pub cast_options: u32,
}

#[table(
    accessor = game_creature_ai_definition,
    index(accessor = by_entry, btree(columns = [creature_entry])),
    index(accessor = by_guid, btree(columns = [creature_guid]))
)]
pub struct CreatureAiDefinition {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub creature_entry: u32,
    pub creature_guid: u64,
    pub definition_revision: u64,
    pub rules: Vec<super::stored::StoredEventAiRule>,
}

#[table(accessor = game_creature_ai_broadcast_text)]
pub struct CreatureAiBroadcastText {
    #[primary_key]
    pub id: u32,
    pub male_text: String,
    pub female_text: String,
    pub chat_type: u8,
    pub language_id: u8,
    pub emote_delay_1_ms: u32,
    pub emote_id_1: u32,
    pub emote_delay_2_ms: u32,
    pub emote_id_2: u32,
    pub emote_delay_3_ms: u32,
    pub emote_id_3: u32,
    #[default(0u32)]
    pub sound_id: u32,
}

impl CreatureAiBroadcastText {
    pub(crate) fn text_for_gender(&self, gender: u8) -> &str {
        if matches!(gender, 1 | 2) && !self.female_text.is_empty() {
            &self.female_text
        } else {
            &self.male_text
        }
    }
}

#[table(accessor = game_creature_ai_spell_metadata)]
pub struct CreatureAiSpellMetadata {
    #[primary_key]
    pub spell_id: u32,
    pub exclude_caster: bool,
    // SpellEntry::HasAura checks all three EffectApplyAuraName slots on the incoming spell.
    #[default(0u32)]
    pub aura_1: u32,
    #[default(0u32)]
    pub aura_2: u32,
    #[default(0u32)]
    pub aura_3: u32,
    // SpellEntry metadata before effect normalization. 1 batches player casts, 2 also
    // batches triggered and creature casts (Spirit Heal).
    #[default(0u8)]
    pub effect_delay: u8,
    // SetTargetMap may select a caster source after the explicit unit effect.
    #[default(false)]
    pub later_source: bool,
}

#[table(
    accessor = game_creature_ai_state,
    name = "volatile_game_creature_ai_state",
    index(accessor = by_active_object, btree(columns = [active_object]))
)]
pub struct CreatureAiState {
    #[primary_key]
    pub creature_guid: u64,
    pub phase: u8,
    pub lifecycle_id: u64,
    pub engagement_id: u64,
    pub ranged_distance: f32,
    pub ranged_angle: f32,
    #[default(false)]
    pub ranged_posture_active: bool,
    #[default(0u64)]
    pub definition_revision: u64,
    #[default(false)]
    pub active_object: bool,
    #[default(2u8)]
    pub react_state: u8,
    #[default(true)]
    pub melee_enabled: bool,
    /// Command 27 retains the existing AI until respawn. Zero follows the live entry.
    #[default(0u32)]
    pub original_ai_entry: u32,
    /// Guardians have individual orders even when several share an owner.
    #[default(false)]
    pub guardian_stay: bool,
    #[default(0u32)]
    pub camp_finders: u32,
    #[default(false)]
    pub mule_died: bool,
    #[default(None::<u64>)]
    pub channel_shard: Option<u64>,
    #[default(0u64)]
    pub fog_retarget_ms: u64,
    #[default(None::<u64>)]
    pub called_guard: Option<u64>,
    #[default(None::<CreaturePathPoint>)]
    pub combat_start: Option<CreaturePathPoint>,
    #[default(false)]
    pub interrupted_route: bool,
    #[default(0u32)]
    pub arcing_remaining_ms: u32,
    /// SetMeleeAttack overrides the template for this combat only. Existing
    /// rows keep the template default and their encounter's melee gate.
    #[default(None::<bool>)]
    pub melee_explicit: Option<bool>,
    /// This active object also keeps the creatures around it awake, as a player does.
    #[default(false)]
    pub wakes_cells: bool,
}

impl CreatureAiState {
    /// A scripted phase can suspend attacks independently of the creature
    /// template (e.g. NullCreatureAI.h:34–38 has no AttackStart at all).
    pub(crate) fn set_encounter_melee(&mut self, enabled: bool) {
        self.melee_enabled = enabled;
        self.melee_explicit = None;
    }
}

#[table(
    accessor = game_creature_ai_rule_state,
    name = "volatile_game_creature_ai_rule_state",
    index(accessor = by_creature, btree(columns = [creature_guid]))
)]
pub struct CreatureAiRuleState {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub creature_guid: u64,
    pub source_rule_id: u64,
    pub next_eligible_ms: u64,
    pub consumed: bool,
    pub lifecycle_id: u64,
    pub engagement_id: u64,
    #[default(0u64)]
    pub invocation_seed: u64,
    #[default(false)]
    pub invocation_started: bool,
    // Prevent synchronous spell or action hooks from re-entering this rule.
    #[default(false)]
    pub executing: bool,
    #[default(0u32)]
    pub invocation_branch: u32,
    #[default(0u64)]
    pub paused_at_ms: u64,
}

#[table(accessor = game_creature_ai_summon)]
pub struct CreatureAiSummon {
    #[primary_key]
    pub id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub lifetime_ms: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creature_broadcast_uses_female_text_for_female_or_unspecified_gender() {
        let mut text = CreatureAiBroadcastText {
            id: 1,
            male_text: "male".into(),
            female_text: "female".into(),
            chat_type: 0,
            language_id: 0,
            emote_delay_1_ms: 0,
            emote_id_1: 0,
            emote_delay_2_ms: 0,
            emote_id_2: 0,
            emote_delay_3_ms: 0,
            emote_id_3: 0,
            sound_id: 0,
        };
        assert_eq!(text.text_for_gender(0), "male");
        assert_eq!(text.text_for_gender(1), "female");
        assert_eq!(text.text_for_gender(2), "female");
        text.female_text.clear();
        assert_eq!(text.text_for_gender(1), "male");
        text.female_text = "female".into();
        text.male_text.clear();
        assert_eq!(text.text_for_gender(0), "");
        assert_eq!(text.text_for_gender(1), "female");
    }
}
