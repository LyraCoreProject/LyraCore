# Player sheet and regeneration at d9173eca

| Reference writes | Core producer and delivery |
| --- | --- |
| StatSystem.cpp 80–164 and Player.h 1506–1518. Five effective stats, separate positive and negative contributions, armor and six magic resistances with modifiers. | spell/effects.rs write_sheet and modifiers/stats.rs split gear, enchants and winning auras before scaling. native/view.rs maps the stored totals. native/aura.rs and native/inventory.rs relay resistance changes. |
| StatSystem.cpp 165–199. Maximum health and power track stamina, intellect and form. | spell/effects.rs recomputes pools, preserves percentages for percentage modifiers and clamps current values. native/health.rs relays vitals. |
| StatSystem.cpp 309–481. Melee and ranged AP base, signed modifiers and multiplier feed main, offhand and ranged damage. | spell/effects.rs caches endpoint fractions and both offhand values. The sheet delta now covers offhand changes without a slot move. Speeds use visible swing times. |
| StatSystem.cpp 507–641. Block, parry, dodge and main and ranged crit depend on capabilities, skill and stats. | combat sheet_avoidance and effective_crit_percent supply floats directly. Level 2 and level 48 warrior fixtures reproduced the recorded crit bits without a basis point round trip. |
| StatSystem.cpp 80–116, 642 onward. School damage bonuses and mana regeneration. | native/world.rs and native/aura.rs project damage and cost modifiers. The server applies healing, resistance and spell crit in resolution. Build 5875 has no separate player spell crit array. |
| Player.cpp 1242–1247, 2269–2390 and Unit.cpp 235–254. Living players tick every two seconds. Combat gates health and rage decay. Mana uses the interrupted rate after payment and while maintaining a paid channel. | combat/regeneration.rs anchors the first update even at full pools. Overdue active ticks carry forward. spell/control.rs releases the channel hold. |

Login calls recompute_sheet in character.rs. Level changes from kills, exploration and quest rewards use xp.rs. Weapon and defense skill gains use skill.rs. Slot changes, repairs and enchantments run through items. Aura application and removal use spell/tables.rs. CREATE uses native/world.rs and changes use native/visibility.rs with the same sheet encoder. Disappearing sparse fields explicitly clear to zero.

Wasm compilation and standalone calculations do not establish live packet timing. Overlapping penalties, broken offhands, form transitions and interrupted channels still need replay.
