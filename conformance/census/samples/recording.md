# Recording the frozen samples

Apply [recording.patch](recording.patch) to a disposable wire-harness checkout at dc846e1489e94487084000d8e893c35abc3118c4. It also applies on top of the quest adapter. It decodes the full caster GUID and millisecond delay in SMSG_SPELL_DELAYED, following vMaNGOS [Spell.cpp lines 656–660](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Server/Packets/Spell.cpp#L656-L660).

From the harness checkout, use the helper on a private copy before assigning isolated coordinates.

    python3 tools/census_replies.py "$case" > "scenarios/$(basename "$case")"

Schema 3 requires the complete ordered list of reply opcodes, including multiplicity. The frozen spell list combines required packets with possible channel, item and kill events. The helper moves those optional packets into observed streams. It also declares emotes, aura durations and spell delays. For the fixture finisher it puts the death and reward messages before spell go. The helper checks that only reply and broadcast declarations changed. It leaves the frozen files untouched.

This is the shared first step for recording. A capture still needs its positive assertions, independent repeat, timing and causal order checks, and source-based roll adjudication under [the protocol](RULES.md). A loot error cannot establish a successful loot window. A checkpoint with no automatic release gets its release response on the later explicit request.
