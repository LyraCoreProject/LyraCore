# Confirmed differences on Core 1263a9aefff4a01265a23b80bc06f78b8675cebc

## Seated casts

vMaNGOS [Spell.cpp lines 5307–5309](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L5307-L5309) rejects non-triggered casts while seated unless the spell permits sitting. The [prepare path](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L3403-L3411) sends the failure before starting the spell.

| Draw | Spell | Checkpoint and field | Reference | Core |
| --- | --- | --- | --- | --- |
| 2 | 8004 Lesser Healing Wave | refuse_seated, SMSG_CAST_RESULT (304) result and reason | 2 and 62, no start | Missing refusal, SMSG_SPELL_START (305) instead |
| 2 | 8004 Lesser Healing Wave | cast, SMSG_UPDATE_OBJECT (169) field_23, mana | 2440 | 2335 |

Both sides acknowledged sitting. Core completed the seated cast during the stand checkpoint. The player paid the 105 mana cost twice. The two reference captures first differed only in the legal noncritical heal amounts 193 and 191. The amount varies independently of the refusal.
