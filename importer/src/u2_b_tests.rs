use super::*;
use crate::eventai::vmangos::tests::{event, source, step};

#[test]
fn stormwind_patrol_speech_survives_the_formation_and_equipment_steps() {
    let mut source = source();
    for (id, text, members) in [
        (
            7981502,
            1090,
            &[(79817, 1370, 2.19769, 1.9), (79816, 1371, 2.19769, 4.50248)][..],
        ),
        (147803, 431, &[(79753, 1477, 1.1, 1.57)][..]),
    ] {
        let mut commands = vec![speech(&mut source, text)];
        for &(spawn, entry, distance, angle) in members {
            source.world.creature_spawns.insert(spawn, entry);
            let mut join = step(78, [1, 0, 0, 0]);
            join.target = 11;
            join.target_params[0] = spawn;
            join.flags = SWAP_FINAL;
            join.position = [distance, 0.0, 0.0, angle];
            commands.push(join);
        }
        if id == 147803 {
            let mut equip = step(19, [1, 0, 0, 0]);
            equip.target = 11;
            equip.target_params[0] = 79753;
            equip.flags = SWAP_FINAL;
            commands.extend([equip, step(19, [1, 0, 0, 0])]);
        }
        let script = compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::CreatureMovement,
            id,
            &commands,
        )
        .unwrap();
        assert!(script.texts.contains(&text));
        for &(spawn, entry, distance, angle) in members {
            let guid = crate::world_import::world_guid(entry.into(), spawn.into());
            let instruction = format!("creature-guid:{guid}>source,join-patrol:{distance}:{angle}");
            assert!(script.steps.iter().any(|s| s.ends_with(&instruction)));
        }
    }
}

#[test]
fn justin_dismisses_both_followers_before_their_delayed_walks() {
    let mut source = source();
    source
        .world
        .creature_spawns
        .extend([(79817, 1370), (79816, 1371)]);
    for (id, positions) in [
        (
            7981501,
            [
                [-8580.09, 634.187, 96.338, 5.129],
                [-8583.88, 633.127, 96.338, 4.98933],
            ],
        ),
        (
            7981530,
            [
                [-8674.68, 910.761, 96.3384, 2.25631],
                [-8673.38, 911.824, 96.3384, 2.25631],
            ],
        ),
    ] {
        let mut commands = vec![step(79, [0; 4])];
        for (spawn, position) in [79817, 79816].into_iter().zip(positions) {
            let mut walk = step(3, [0, 0, 66, 2]);
            walk.delay = 1;
            walk.target = 11;
            walk.target_params[0] = spawn;
            walk.flags = SWAP_FINAL;
            walk.position = position;
            commands.push(walk);
        }
        let script = compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::CreatureMovement,
            id,
            &commands,
        )
        .unwrap();
        assert!(script.steps[1].ends_with(",leave-patrol"));
        for (i, (entry, spawn)) in [(1370, 79817), (1371, 79816)].into_iter().enumerate() {
            let guid = crate::world_import::world_guid(entry, spawn);
            let [x, y, z, o] = positions[i];
            let walk = format!(
                "creature-guid:{guid}>source,move-inform:0:walk:{x}:{y}:{z}:{o}:0:straight"
            );
            assert!(script.steps[i + 2].starts_with("1000,"));
            assert!(script.steps[i + 2].ends_with(&walk));
        }
    }
}

fn speech(source: &mut Source, text: u32) -> Command {
    source.broadcasts.insert(
        text,
        super::super::Broadcast {
            row: crate::load::Row::new(),
            supported: true,
        },
    );
    let mut say = step(0, [0; 4]);
    say.ints[0] = text as i32;
    say
}

#[test]
fn wildhammer_message_keeps_falstads_speech_and_flags_the_caster() {
    let mut source = source();
    source.world.creature_spawns.insert(92849, 5635);
    let mut say = speech(&mut source, 10009);
    say.target = 11;
    say.target_params[0] = 92849;
    say.flags = SWAP_FINAL;
    let mut flag = step(86, [1, 0, 0, 0]);
    let compile = |flag| {
        compile_script(
            &source,
            &HashSet::new(),
            ScriptTable::Event,
            8608,
            &[say.clone(), flag],
        )
    };
    let script = compile(flag.clone()).unwrap();
    let guid = crate::world_import::world_guid(5635, 92849);
    assert!(script.steps[1].ends_with(&format!("creature-guid:{guid}>source,talk:10009")));
    assert!(script.steps[2].ends_with("source>optional-selected,refresh-pvp"));
    flag.longs[0] = 0;
    assert!(compile(flag).is_err());
}

fn register(source: &mut Source, table: ScriptTable, id: u32, commands: Vec<Command>) {
    source
        .delayed
        .entry(table.source_table())
        .or_default()
        .insert(id, commands);
    if table != ScriptTable::Generic {
        source.world.roots.insert((table, id));
    }
}

#[test]
fn each_pit_boss_sends_the_drinking_spell_to_its_own_crew() {
    for (quest, text, entry, child) in [(1120, 8242, 4430, 443001), (1121, 8244, 4429, 442901)] {
        let mut source = source();
        source.spells.insert(20436);
        let mut shout = step(1, [22, 0, 0, 0]);
        shout.delay = 1;
        let mut say = speech(&mut source, text);
        say.delay = 1;
        let mut send = step(68, [child, 2, entry, 100]);
        send.delay = 2;
        register(
            &mut source,
            ScriptTable::QuestEnd,
            quest,
            vec![shout, say, send],
        );
        let mut drink = step(15, [20436, 0, 0, 0]);
        drink.flags = TARGET_SELF;
        register(&mut source, ScriptTable::Generic, child, vec![drink]);
        let entries = HashSet::from([u64::from(entry)]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert!(plan.scripts.contains(&(ScriptTable::QuestEnd, quest)));
        let rows = plan.relay_definition_rows.join("\n");
        assert!(rows.contains(&format!(
            "2000,0,5,source>optional-selected,start-for-all:{child}:2:{entry}:100"
        )));
        assert!(rows.contains("source>source,cast-options:20436:0:0:0:0:0"));
    }
}

#[test]
fn oox_ambushers_attack_their_own_map_event_source() {
    for (path, text, entry, child, quest, delay, lifetime, position) in [
        (
            778441,
            3821,
            5617,
            64803,
            648,
            0,
            60000,
            [-7486.41, -4791.55, 10.54, 3.26],
        ),
        (
            780731,
            3822,
            5254,
            276703,
            2767,
            3,
            30000,
            [-4428.33, 2080.24, 47.43, 3.87],
        ),
    ] {
        let mut source = source();
        let mut summon = step(10, [entry, lifetime, 0, 0]);
        summon.delay = delay;
        summon.ints = [0, child, -1, 1];
        summon.position = position;
        let say = speech(&mut source, text);
        register(
            &mut source,
            ScriptTable::CreatureMovement,
            path,
            vec![say, summon],
        );
        let mut attack = step(26, [0; 4]);
        attack.target = 22;
        attack.target_params = [quest, 0];
        register(
            &mut source,
            ScriptTable::Generic,
            child as u32,
            vec![attack],
        );
        let entries = HashSet::from([u64::from(entry)]);
        let (plan, _) = source.assemble(&entries, &entries);
        assert!(plan
            .scripts
            .contains(&(ScriptTable::CreatureMovement, path)));
        let rows = plan.relay_definition_rows.join("\n");
        assert!(rows.contains(&format!("summon:{entry}:{lifetime}:")));
        assert!(rows.contains(&format!("source>map-event-source:{quest},attack-start")));
    }
}

#[test]
fn balos_surrenders_at_twenty_percent_before_speaking() {
    let mut source = source();
    let mut surrender = event([508901, 0, 0]);
    surrender.id = 508901;
    surrender.entry = 5089;
    surrender.kind = 2;
    surrender.params = [20, 1, 0, 0];
    source.event_ai_entries.insert(5089);
    source.events.push(surrender);
    let say = speech(&mut source, 1756);
    source.scripts.insert(
        508901,
        vec![
            step(18, [120000, 0, 0, 0]),
            step(73, [0; 4]),
            step(22, [35, 1, 0, 0]),
            say,
        ],
    );
    let entries = HashSet::from([5089]);
    let (plan, _) = source.assemble(&entries, &entries);
    assert!(plan.definition_rows[0].contains("508901,health:1:20,"));
    assert!(plan.definition_rows[0]
        .ends_with("force-despawn:120000+combat-stop:self+faction:35+speak:say:provided:1756"));
}

#[test]
fn serpentis_encounter_tracks_aggro_evade_and_death_in_wailing_caverns() {
    let mut source = source();
    source.source_maps.insert(3673, BTreeSet::from([43]));
    source.event_ai_entries.insert(3673);
    for (id, trigger, state) in [(367303, 4, 1), (367302, 7, 0), (367304, 6, 3)] {
        let mut change = event([id, 0, 0]);
        change.id = id.into();
        change.entry = 3673;
        change.kind = trigger;
        source.events.push(change);
        source.scripts.insert(id, vec![step(37, [3, state, 0, 0])]);
    }
    let entries = HashSet::from([3673]);
    let (plan, _) = source.assemble(&entries, &entries);
    for (trigger, signal) in [
        ("aggro", "begin"),
        ("evade", "reset"),
        ("death:always", "complete"),
    ] {
        assert!(plan.definition_rows[0].contains(&format!(",{trigger},")));
        assert!(plan.definition_rows[0].contains(&format!(
            "notify-encounter:wailing-caverns-serpentis:{signal}"
        )));
    }
}
