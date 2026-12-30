//! One call of each action, where a few new reads show, and what a larger Group adds to one.
use super::cases::query;
use super::crowd::{MSG_MOVE_HEARTBEAT, name};
use super::reads::{Reads, World};
use super::*;
use serde_json::json;

const WARRIOR: u8 = 1;
const MAGE: u8 = 8;
const FIREBALL: u64 = 133;
const CREATURE: u32 = 620;
const WANDERERS: usize = 32;
const WANDERS: u8 = 1;
/// The creatures start to walk by chance, so only the mean of many rounds holds still.
const ROUNDS: usize = 200;
// Of the seeded fixtures.
const WOLF: u32 = 51000;
const QUESTGIVER: u32 = 51003;
const WOLF_QUEST: u32 = 50900;
const BLADE: u32 = 5090050;
const CMSG_CAST_SPELL: u32 = 0x12e;

impl World {
    /// Spawns a creature this many yards in front of a Character.
    fn spawn(&mut self, near: u64, entry: u32, yards: f32) -> Result<u64> {
        let spawned = self.call(
            "debug_spawn_at_feet",
            vec![json!(near), json!(entry), json!(yards)],
        )?;
        let units = query(
            &self.def,
            &spawned.observed.inserted,
            "game_world_entity",
            ["guid", "entry"],
        )?;
        let unit = units.into_iter().find(|unit| unit[1] == u64::from(entry));
        Ok(unit.context("no creature spawned")?[0])
    }

    fn health(&mut self, guid: u64) -> Result<u64> {
        let units = self.rows("game_world_entity", ["guid", "health"])?;
        let unit = units.into_iter().find(|unit| unit[0] == guid);
        Ok(unit.context("no such unit")?[1])
    }
}

fn cast_at(spell: u64, target: u64) -> Vec<u8> {
    const AT_UNIT: u16 = 2;
    let bytes = target.to_le_bytes();
    let mut body = (spell as u32).to_le_bytes().to_vec();
    body.extend(AT_UNIT.to_le_bytes());
    // A packed guid: which bytes are not zero, then those.
    body.push((0..8).map(|i| u8::from(bytes[i] != 0) << i).sum());
    body.extend(bytes.into_iter().filter(|byte| *byte != 0));
    body
}

pub fn count(host: &native::Host) -> Result<Vec<(&'static str, Reads)>> {
    let world = &mut World::open(host)?;
    let mut found = Vec::new();
    let place = [3000., 3000.];
    world.enter("Observer", WARRIOR, Some(place))?;
    let spawns: Vec<_> = [10, 1000]
        .into_iter()
        .flat_map(|yards| (0..WANDERERS).map(move |index| (yards + index) as f32))
        .map(|yards| {
            json!([
                0,
                [
                    CREATURE,
                    [0, place[0] + yards, place[1], 0, 0, WANDERS, 300, null]
                ]
            ])
        })
        .collect();
    world.call("operator_apply_spawn_edits", vec![json!(spawns)])?;
    found.push(("creature round", world.rounds(ROUNDS)?));
    ensure!(
        !world.rows("game_creature_spline", ["guid"])?.is_empty(),
        "no creature wanders"
    );

    let mage = world.connect("Caster", MAGE, Some(place))?;
    let entry = world.log_in(mage)?;
    found.push(("world entry", Reads::one(&entry)));
    let step = world.step(mage, MSG_MOVE_HEARTBEAT, 0, [place[0] + 2., place[1], 0.])?;
    found.push(("move", Reads::one(&step)));
    ensure!(
        world.position(mage)?[0] == place[0] + 2.,
        "the mage did not move"
    );

    let wolf = world.spawn(mage, WOLF, 2.)?;
    world.call("debug_engage", vec![json!(mage), json!(wolf)])?;
    let before = world.health(wolf)?;
    let blow = world.fire("tick_melee")?;
    found.push(("melee round", Reads::one(&blow)));
    ensure!(world.health(wolf)? < before, "the mage hit nothing");

    let wolf = world.spawn(mage, WOLF, 15.)?;
    world.call("debug_learn_spell", vec![json!(mage), json!(FIREBALL)])?;
    let before = world.health(wolf)?;
    let cast = world.message(mage, CMSG_CAST_SPELL, cast_at(FIREBALL, wolf))?;
    found.push(("spell cast", Reads::one(&cast)));
    let flying = world.rows("game_pending_spell_impact", ["spell_id", "target_guid"])?;
    ensure!(
        flying == [[FIREBALL, wolf]],
        "no Fireball flies: {flying:?}"
    );
    world.wait(1_000_000);
    let hit = world.fire("fire_spell_impact")?;
    found.push(("spell hit", Reads::one(&hit)));
    ensure!(world.health(wolf)? < before, "the Fireball did nothing");

    world.insert(
        "game_creature_loot",
        json!([
            5090901, WOLF, BLADE, 10000, 1, 0, false, 0, 0, false, false, 0
        ]),
    )?;
    let mut groups = Vec::new();
    for (index, (prefix, size, raid)) in [
        ("Pair", 2, false),
        ("Party", 5, false),
        ("Small", 5, true),
        ("Raid", 40, true),
    ]
    .into_iter()
    .enumerate()
    {
        let place = [4000. + index as f32 * 500., 3000.];
        let members = (0..size).map(|n| world.enter(&name(prefix, n), WARRIOR, Some(place)));
        let members = members.collect::<Result<Vec<_>>>()?;
        let leader = members[0];
        let group = vec![json!(leader), json!(members[1..]), json!(raid)];
        world.call("debug_stage_meeting_stone_group", group)?;
        let action = if raid {
            let rule = vec![json!([leader, null]), json!(1), json!(0), json!(2)];
            let change = world.call("gw_group_loot_method", rule)?;
            let rules = world.rows("game_group", ["leader_guid", "loot_method"])?;
            ensure!(
                rules.contains(&[leader, 1]),
                "the loot rule stayed: {rules:?}"
            );
            change
        } else {
            let giver = world.spawn(leader, QUESTGIVER, 2.)?;
            for member in &members {
                let quest = vec![json!([member, null]), json!(giver), json!(WOLF_QUEST)];
                world.call("gw_accept_quest", quest)?;
            }
            let wolf = world.spawn(leader, WOLF, 2.)?;
            world.call(
                "debug_apply_damage",
                vec![json!(wolf), json!(1), json!(leader)],
            )?;
            let kill = world.call("debug_kill_creature", vec![json!(leader), json!(wolf)])?;
            let loot = world.rows("game_corpse_loot", ["corpse_guid", "withheld"])?;
            ensure!(
                loot.contains(&[wolf, 1]),
                "nobody rolls for the loot: {loot:?}"
            );
            let quests = kill
                .observed
                .inserted
                .get("game_character_quest")
                .map_or(0, Vec::len);
            ensure!(
                quests == size,
                "the kill counts for {quests} of {size} members"
            );
            kill
        };
        groups.push(Reads::one(&action));
    }
    let [pair, party, small, raid] = <[Reads; 4]>::try_from(groups).ok().context("four Groups")?;
    let (three, thirty_five) = (party.beyond(&pair), raid.beyond(&small));
    found.extend([
        ("kill by a party of 2", pair),
        ("kill by a party of 5", party),
        ("kill, for 3 more party members", three),
        ("loot rule of a raid of 5", small),
        ("loot rule of a raid of 40", raid),
        ("loot rule, for 35 more raid members", thirty_five),
    ]);
    Ok(found)
}
