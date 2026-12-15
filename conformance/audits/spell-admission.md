# Spell admission in build 5875

Read [preparation and CheckCast](spell-check-cast.tsv) in source order. A delegated
check expands at its call site in [specialized checks](../spell-special-checks.tsv).
Both use vMaNGOS d9173eca. The mappings name the corresponding gate or the limit of
the audit. They do not assert that every combination of two failures has been tested.

Preparation checks the pending cast and spell availability before strict admission.
A timed cast rechecks at completion. The distinction matters for skinning, where
the skill roll can still fail after a successful start. Pet command checks precede
the ordinary cast checks. Item use also has inventory and equipment checks before
the first spell. See [packet delivery](spell-packets.md) for who sees a refusal
and [field writes](../spell-fields.tsv) for subsequent state changes.

## Skinning a creature

The 1.12.1 client prioritizes ordinary loot. After the loot is gone, the skinnable
flag, learned skill and reach control the skin cursor. The interaction takes the
skin branch at 0x60c01f. The spell sender writes CMSG_CAST_SPELL (0x12e) at
0x6e5840 and sends at 0x6e5872. See benilla-re 1a97971,
systems/ui/worldcursor.md lines 184–199, systems/objectlayer/interaction.md
lines 143–156, systems/spell/cast.md line 266 and tables/opcode_sends.tsv line 159.

LootHandler.cpp lines 341–380 requests corpse loot. An empty corpse does not turn
that request into a skinning cast. Spell.cpp lines 5940–5965 checks the corpse,
skill and roll. SpellEffects.cpp EffectSkinning opens skinning loot and updates
the skill. Test the interrupted cast before a successful completion so a premature
flag clear or a second route to the skinning window is visible.
