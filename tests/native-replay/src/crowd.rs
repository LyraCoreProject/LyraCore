//! 80 Characters and 200 creatures at one place, where one more read for each neighbour shows.
use super::reads::{Reads, World};
use super::*;
use serde_json::json;

const CHARACTERS: usize = 80;
const CREATURES: usize = 200;
const CREATURE: u32 = 620;
const TURNS: usize = 20;
const MSG_MOVE_START_FORWARD: u32 = 0xb5;
pub const MSG_MOVE_HEARTBEAT: u32 = 0xee;
const FORWARD: u32 = 1;
const YARDS_PER_ROUND: f32 = 3.5;

/// A valid name for each number. The rules refuse three equal letters in a row.
pub fn name(prefix: &str, index: usize) -> String {
    let letters = [index / 26, index % 26].map(|n| char::from(b'a' + n as u8));
    format!("{prefix}{}{}", letters[0], letters[1])
}

pub fn count(host: &native::Host) -> Result<Vec<(&'static str, Reads)>> {
    let mut world = World::open(host)?;
    let characters = (0..CHARACTERS).map(|index| world.enter(&name("Crowd", index), 1, None));
    let characters = characters.collect::<Result<Vec<_>>>()?;
    let [x, y, z] = world.position(characters[0])?;
    let spawns: Vec<_> = (0..CREATURES)
        .map(|index| {
            let (ring, slot) = (index / 20, index % 20);
            let angle = slot as f32 * std::f32::consts::TAU / 20.;
            let radius = 10. + 5. * ring as f32;
            let (x, y) = (x + radius * angle.cos(), y + radius * angle.sin());
            json!([0, [CREATURE, [0, x, y, z, angle, 0, 300, null]]])
        })
        .collect();
    world.call("operator_apply_spawn_edits", vec![json!(spawns)])?;
    let rounds = world.rounds(TURNS)?;
    let mut creatures = world.rows("game_world_entity", ["entry"])?;
    creatures.retain(|[entry]| *entry == u64::from(CREATURE));
    // The seeded world has a few of its own.
    ensure!(
        creatures.len() >= CREATURES,
        "only {} creatures spawned",
        creatures.len()
    );

    let mut moves = Reads::default();
    for turn in 0..TURNS {
        world.round()?;
        for &guid in &characters {
            let opcode = [MSG_MOVE_HEARTBEAT, MSG_MOVE_START_FORWARD][usize::from(turn == 0)];
            let at = [x + turn as f32 * YARDS_PER_ROUND, y, z];
            let step = world.step(guid, opcode, FORWARD, at)?;
            if turn > 0 {
                moves.add(&step);
            }
        }
    }
    let [there, ..] = world.position(characters[0])?;
    ensure!(there > x + YARDS_PER_ROUND, "no Character moved");
    Ok(vec![
        ("creature round of a crowd", rounds),
        ("move in a crowd", moves),
    ])
}
