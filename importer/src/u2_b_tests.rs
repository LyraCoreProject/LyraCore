use super::*;
use crate::eventai::vmangos::tests::{source, step};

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
