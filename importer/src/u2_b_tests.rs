use super::tests::{aimed, launch_script, script_conditions};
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
    assert!(script.steps[2].ends_with("source>optional-selected,set-pvp:1"));
    flag.longs[0] = 0;
    assert!(compile(flag.clone()).unwrap().steps[2].ends_with("source>optional-selected,set-pvp:0"));
    flag.longs[0] = 2;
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

#[test]
fn thorsen_reopens_quest_giving_after_the_agents_die() {
    let mut source = source();
    script_conditions(
        &mut source,
        "(738,46,0,0,0,0,3),(775,47,738,121,0,0,0),(121,46,0,0,0,0,1)",
    );
    let mut start = step(61, [738, 600, 0, 0]);
    start.delay = 1;
    start.ints[2] = 738;
    let mut call = speech(&mut source, 23);
    call.delay = 2;
    let mut ambush = vec![start, call];
    for (path, position) in [
        (77501, [-11511.1, -445.023, 41.4481, 1.03381]),
        (77502, [-11508.2, -442.857, 41.6781, 2.53693]),
    ] {
        let mut summon = step(10, [775, 300000, 0, 0]);
        summon.delay = 2;
        summon.ints = [3, path, -1, 1];
        summon.position = position;
        ambush.push(summon);
        let mut walk = step(60, [3, 0, 0, 0]);
        walk.ints[1] = path;
        register(
            &mut source,
            ScriptTable::Generic,
            path as u32,
            vec![walk, step(63, [738, 0, 0, 0])],
        );
    }
    let mut edit = step(69, [738, 0, 0, 0]);
    edit.delay = 5;
    edit.ints = [775, 73801, 738, 0];
    ambush.push(edit);
    register(&mut source, ScriptTable::CreatureMovement, 224323, ambush);
    register(
        &mut source,
        ScriptTable::Generic,
        73801,
        vec![step(44, [1, 0, 0, 0])],
    );

    source.event_ai_entries.insert(738);
    let mut rescued = event([73802, 0, 0]);
    rescued.entry = 738;
    rescued.id = 73802;
    rescued.kind = 1;
    rescued.inverse_phases = 1;
    rescued.flags = 1;
    rescued.params = [1000, 1000, 60000, 60000];
    source.events.push(rescued);
    let thanks = speech(&mut source, 100);
    source.scripts.insert(
        73802,
        vec![
            thanks,
            step(22, [0; 4]),
            step(4, [147, 2, 1, 0]),
            step(44, [0; 4]),
        ],
    );
    let entries = HashSet::from([738, 775]);
    let (plan, _) = source.assemble(&entries, &entries);
    assert!(plan
        .scripts
        .contains(&(ScriptTable::CreatureMovement, 224323)));
    let rows = plan.relay_definition_rows.join("\n");
    assert!(rows.contains("map-event:69:738:0:0:0:775:73801:738:0"));
    assert!(rows.contains("creature-control:phase:1"));
    assert!(plan.definition_rows[0]
        .contains("73802,timer-ooc:1000:1000,100,4294967294,repeat:60000:60000"));
    assert!(plan.definition_rows[0]
        .ends_with("speak:say:provided:100+restore-faction+npc-flags:2:add+phase:0"));
}

#[test]
fn valve_summons_keep_the_quest_guard_and_address_the_user() {
    let mut source = source();
    script_conditions(&mut source, "(900,9,900,0,0,0,0)");
    let talk = speech(&mut source, 4704);
    register(&mut source, ScriptTable::Generic, 407201, vec![talk]);
    let worker = |entry, position| {
        let mut summon = step(10, [entry, 180000, 1, 15]);
        summon.flags = SWAP_INITIAL;
        summon.condition = 900;
        summon.ints = [8, 407201, -1, 2];
        summon.position = position;
        summon
    };
    register(
        &mut source,
        ScriptTable::GameObject,
        15722,
        vec![
            worker(3284, [826.776, -2674.53, 91.6667, 5.53466]),
            worker(3285, [824.479, -2678.73, 91.6667, 6.04909]),
        ],
    );
    register(
        &mut source,
        ScriptTable::GameObject,
        15730,
        vec![worker(3285, [843.523, -2669.85, 91.6668, 4.39584])],
    );
    let entries = HashSet::from([3284, 3285]);
    let (plan, _) = source.assemble(&entries, &entries);
    for id in [15722, 15730] {
        assert!(plan.scripts.contains(&(ScriptTable::GameObject, id)));
    }
    let rows = plan.relay_definition_rows.join("\n");
    assert_eq!(rows.matches("selected>source,skip-unless:900").count(), 3);
    assert_eq!(rows.matches("selected>source,summon:3284:").count(), 1);
    assert_eq!(rows.matches("selected>source,summon:3285:").count(), 2);
    assert_eq!(rows.matches("timed-or-corpse:1:15:1:0:407201:0").count(), 3);
    assert!(rows.contains("source>optional-selected,talk:4704"));
}

#[test]
fn caldwells_point_arrival_orders_hallan_to_fire_at_reethe() {
    let mut source = source();
    source.event_ai_entries.insert(5046);
    source.spells.insert(7105);
    let mut arrival = event([504601, 0, 0]);
    arrival.id = 504601;
    arrival.entry = 5046;
    arrival.kind = 29;
    arrival.params = [9, 1, 0, 0];
    source.events.push(arrival);
    source.scripts.insert(504601, vec![launch_script(12738)]);
    let mut hallan = speech(&mut source, 1721);
    hallan.delay = 8;
    hallan.target = 10;
    hallan.target_params = [5045, 30];
    hallan.flags = SWAP_FINAL;
    let mut shoot = launch_script(12739);
    shoot.delay = 11;
    shoot.target = 10;
    shoot.target_params = [5045, 30];
    shoot.flags = SWAP_FINAL;
    register(
        &mut source,
        ScriptTable::Generic,
        12738,
        vec![hallan, shoot],
    );
    register(
        &mut source,
        ScriptTable::Generic,
        12739,
        vec![aimed(15, [7105, 4, 0, 0], (10, [4980, 30]), 0)],
    );
    let entries = HashSet::from([4980, 5045, 5046]);
    let (plan, _) = source.assemble(&entries, &entries);
    assert!(plan.definition_rows[0].contains("504601,movement-inform:point:1,"));
    let rows = plan.relay_definition_rows.join("\n");
    assert!(rows.contains("11000,0,3,nearby-creature:5045:30>source,start-choices:12739"));
    assert!(rows.contains("source>nearby-creature:4980:30,cast-options:7105:0:0:0:0:1"));
}

#[test]
fn gerard_sends_theresa_on_her_route_and_answers_when_she_kneels() {
    let mut source = source();
    script_conditions(&mut source, "(5696,20,5697,5,0,0,2)");
    source.event_ai_entries.insert(5696);
    source.items.insert(2716);
    source
        .world
        .creature_spawns
        .extend([(41840, 5697), (38425, 5696)]);
    let mut idle = event([569602, 0, 0]);
    idle.id = 569602;
    idle.entry = 5696;
    idle.kind = 1;
    idle.flags = 1;
    idle.params = [30000, 45000, 230000, 300000];
    source.events.push(idle);
    let mut start = launch_script(569602);
    start.condition = 5696;
    source.scripts.insert(569602, vec![start]);
    let theresa = (11, [41840, 0]);
    let mut equip = aimed(19, [0; 4], theresa, SWAP_FINAL);
    equip.delay = 2;
    equip.ints[0] = 2716;
    let mut bow = aimed(1, [2, 0, 0, 0], theresa, SWAP_FINAL);
    bow.delay = 3;
    let mut walk = aimed(60, [3, 1, 0, 0], theresa, SWAP_FINAL);
    walk.delay = 6;
    walk.ints[1] = 5697;
    let mut say = speech(&mut source, 1995);
    say.delay = 2;
    register(
        &mut source,
        ScriptTable::Generic,
        569602,
        vec![say, equip, bow, walk],
    );
    let mut reset = step(19, [1, 0, 0, 0]);
    reset.delay = 2;
    let mut kneel = step(28, [8, 0, 0, 0]);
    kneel.delay = 2;
    let mut reply = speech(&mut source, 2011);
    reply.target = 11;
    reply.target_params = [38425, 0];
    reply.flags = SWAP_FINAL;
    reply.delay = 7;
    register(
        &mut source,
        ScriptTable::CreatureMovement,
        569702,
        vec![reset, kneel, reply],
    );
    let entries = HashSet::from([5696, 5697]);
    let (plan, _) = source.assemble(&entries, &entries);
    assert!(plan.definition_rows[0].contains("lists:0:1::5696,"));
    let rows = plan.relay_definition_rows.join("\n");
    let girl = crate::world_import::world_guid(5697, 41840);
    let gerard = crate::world_import::world_guid(5696, 38425);
    for action in [
        "set-equipment:0:2716:0:0",
        "emote:2",
        "start-waypoints:3:1:0:0:0:5697",
    ] {
        assert!(rows.contains(&format!("creature-guid:{girl}>source,{action}")));
    }
    assert!(rows.contains("source>optional-selected,set-equipment:1:0:0:0"));
    assert!(rows.contains("source>optional-selected,set-stand-state:8"));
    assert!(rows.contains(&format!("creature-guid:{gerard}>source,talk:2011")));
}

#[test]
fn michael_garrett_calls_two_felbats_to_attack_his_opponent() {
    let mut source = source();
    let mut aggro = event([455101, 0, 0]);
    aggro.id = 455101;
    aggro.entry = 4551;
    source.event_ai_entries.insert(4551);
    source.events.push(aggro);
    let mut bat = step(10, [9521, 30000, 0, 0]);
    bat.ints = [0, 0, 1, 1];
    let call = speech(&mut source, 4561);
    source.scripts.insert(455101, vec![bat.clone(), bat, call]);
    let (plan, _) = source.assemble(&HashSet::from([4551]), &HashSet::from([4551, 9521]));
    assert_eq!(plan.forced_template_entries, BTreeSet::from([9521]));
    let summon = "spawn-at-actor:9521:opponent:30000:timed-or-dead";
    assert!(
        plan.definition_rows[0].ends_with(&format!("{summon}+{summon}+speak:say:provided:4561"))
    );
}

#[test]
fn norman_clucks_and_grants_credit_on_the_quest_emote() {
    use crate::dump::TableRows;
    let mut source = source();
    script_conditions(&mut source, "(3696,9,8354,0,0,0,0)");
    let db = crate::world_source::fixture_sql(
        "CREATE TABLE broadcast_text (entry INTEGER PRIMARY KEY, male_text TEXT, female_text TEXT,
            chat_type INTEGER, language_id INTEGER, sound_id INTEGER, emote_delay1 INTEGER,
            emote_id1 INTEGER, emote_delay2 INTEGER, emote_id2 INTEGER, emote_delay3 INTEGER,
            emote_id3 INTEGER);
         INSERT INTO broadcast_text VALUES (10798,'Bawk, bawk, bawk!  Happy Hallow''s End, $n!','',0,0,0,0,19,0,0,0,0);",
    );
    let (id, line) = super::super::broadcast(&db.rows("broadcast_text").unwrap()[0]).unwrap();
    source.broadcasts.insert(id, line);
    let mut emote = event([674101, 0, 0]);
    emote.id = 674101;
    emote.entry = 6741;
    emote.kind = 22;
    emote.condition = 3696;
    emote.params[0] = 22;
    emote.flags = 1;
    source.event_ai_entries.insert(6741);
    source.events.push(emote);
    let mut say = step(0, [0; 4]);
    say.ints[0] = id as i32;
    source
        .scripts
        .insert(674101, vec![step(8, [6741, 0, 0, 0]), say]);
    let entries = HashSet::from([6741]);
    let (plan, _) = source.assemble(&entries, &entries);
    let rule = &plan.definition_rows[0];
    assert!(rule.contains("receive-emote:22:always"));
    assert!(rule.contains("quest-taken.8354"));
    assert!(rule.ends_with("kill-credit:6741:selected-character+speak:say:provided:10798"));
    assert_eq!(
        plan.broadcast_rows[0].get("emote_id_1"),
        Some(&crate::load::Value::Int(19))
    );
}
