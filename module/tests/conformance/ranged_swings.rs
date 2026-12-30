use std::sync::Barrier;
use std::time::{Duration, Instant};

use anyhow::{ensure, Result};
use lyracore_test_support::{NativePacket, ReducerConnection, Standalone};
use wire_client::compare::Difference;
use wire_client::decode::Packet;
use wire_client::rolls::PUBLIC_SEEDS;
use wire_client::scenario::Scenario;

use super::ranged_swing_spec::{self as spec, Counts, Flight, RangedSwing};
use super::rolls::Pose;
use super::strike_collector::{
    advance_and_drain, cast_at, decode_strike_packets, prepare_strike_sessions, Measurement,
    Preparation, Sample, StrikeFixture,
};
use super::strike_rolls::{SAMPLES_PER_LEVEL, TARGET_LEVELS};
use super::transport::{prepare_character, Delivery};

const READY_SHOTS: u32 = 2;
const READY_BATCHES: u32 = 12;

/// How a shooter keeps firing: one auto-repeat cast, or a cast for each shot.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Firing {
    AutoRepeat,
    EachShot,
}

/// One ranged shot's Tier 1 setup; each batch spans one shot, longer than its flight.
struct Shooter {
    swing: &'static RangedSwing,
    firing: Firing,
    class: &'static str,
    class_id: u8,
    account: &'static str,
    prepare: &'static str,
    items: &'static [(u32, u8)],
    skill: u32,
    distance: f32,
    ticks_per_shot: u32,
}

// A 300 ms gun delay outlasts Auto Shot's 250 ms flight over 10 yd at 40 yd/s.
const AUTO_SHOT: Shooter = Shooter {
    swing: &spec::AUTO_SHOT,
    firing: Firing::AutoRepeat,
    class: "warrior",
    class_id: 1,
    account: "AUTOSHOT",
    prepare: "debug_prepare_auto_shot_character",
    items: &[(2508, 17), (2516, 23)],
    skill: 46,
    distance: 10.0,
    ticks_per_shot: 6,
};

// A 400 ms wand delay outlasts Shoot's 300 ms flight over 6 yd at 20 yd/s.
const WAND_SHOT: Shooter = Shooter {
    swing: &spec::WAND_SHOT,
    firing: Firing::AutoRepeat,
    class: "priest",
    class_id: 5,
    account: "WANDSHOT",
    prepare: "debug_prepare_wand_shot_character",
    items: &[(11287, 17)],
    skill: 228,
    distance: 6.0,
    ticks_per_shot: 8,
};

// Allow the fixture knife’s 2 s recovery and one scheduler tick between throws.
const THROW: Shooter = Shooter {
    swing: &spec::THROW,
    firing: Firing::EachShot,
    class: "warrior",
    class_id: 1,
    account: "THROW",
    prepare: "debug_prepare_throw_character",
    items: &[(2947, 17)],
    skill: 176,
    distance: 10.0,
    ticks_per_shot: 41,
};

struct Character {
    connection: ReducerConnection,
    guid: u64,
    target: u64,
    delivery: Delivery,
    flight: Flight,
    counts: Counts,
    /// Shots counted when the last cast went out; an each-shot shooter waits for it to count.
    cast_at: Option<u32>,
}

impl Character {
    fn cast(&mut self, shooter: &Shooter) -> Result<()> {
        self.cast_at = Some(self.counts.trials());
        cast_at(&mut self.connection, shooter.swing.spell, self.target).map_err(anyhow::Error::msg)
    }

    /// Casts an each-shot shooter's next shot once its last one is counted.
    fn fire(&mut self, shooter: &Shooter, quota: u32) -> Result<()> {
        let trials = self.counts.trials();
        if shooter.firing == Firing::EachShot
            && trials < quota
            && self.cast_at.is_none_or(|cast_at| trials > cast_at)
        {
            self.cast(shooter)?;
        }
        Ok(())
    }

    fn observe(&mut self, shooter: &Shooter, packets: &[Packet], quota: u32) -> Result<()> {
        shooter.swing.observe(
            &mut self.flight,
            &mut self.counts,
            packets,
            (self.guid, self.target),
            quota,
        )?;
        ensure!(
            shooter.firing == Firing::AutoRepeat
                || self.cast_at != Some(self.counts.trials())
                || !self.flight.is_empty(),
            "an instant {} drew no SMSG_SPELL_GO in its batch; the cast was refused",
            shooter.swing.context.label()
        );
        Ok(())
    }
}

fn own_packets(character: &mut Character, rows: &[NativePacket]) -> Result<Vec<Packet>> {
    decode_strike_packets(&character.delivery.route_rows(rows)?)
}

// Unretained readiness: two shots per Character; one still in flight is counted in the sample.
fn ready_shots(
    shooter: &Shooter,
    receiver: &mut ReducerConnection,
    characters: &mut [Character],
) -> Result<()> {
    if shooter.firing == Firing::AutoRepeat {
        for character in characters.iter_mut() {
            character.cast(shooter)?;
        }
    }
    for _ in 0..READY_BATCHES {
        for character in characters.iter_mut() {
            character.fire(shooter, u32::MAX)?;
        }
        let rows = advance_and_drain(receiver, shooter.ticks_per_shot)?;
        for character in characters.iter_mut() {
            let packets = own_packets(character, &rows)?;
            character.observe(shooter, &packets, u32::MAX)?;
        }
        if characters
            .iter()
            .all(|character| character.counts.trials() >= READY_SHOTS)
        {
            for character in characters.iter_mut() {
                let waiting = character.cast_at == Some(character.counts.trials());
                character.counts = Counts::default();
                character.cast_at = waiting.then_some(0);
            }
            return Ok(());
        }
    }
    let shots: Vec<_> = characters
        .iter()
        .map(|character| character.counts.trials())
        .collect();
    anyhow::bail!(
        "{} readiness counted {shots:?} shots in {READY_BATCHES} batches",
        shooter.swing.context.label()
    )
}

fn prepare(
    shooter: &Shooter,
    shard: &Standalone,
    shard_name: &str,
    scenario: &Scenario,
    (seed, level_index, part): (u64, usize, usize),
) -> Result<(ReducerConnection, Vec<Character>)> {
    let (mut receiver, sessions) = prepare_strike_sessions(
        shard,
        shard_name,
        scenario,
        (seed, level_index, part),
        StrikeFixture {
            label: "ranged swing",
            target_name: "Ranged swing target",
            account: shooter.account,
            class: shooter.class,
            distance: shooter.distance,
            create_character: prepare_character,
            prepare_reducer: shooter.prepare,
        },
    )?;
    let mut characters = Vec::new();
    for session in sessions {
        characters.push(Character {
            delivery: session.delivery,
            connection: session.connection,
            guid: session.guid,
            target: session.target,
            flight: Flight::default(),
            counts: Counts::default(),
            cast_at: None,
        });
    }
    let opening = advance_and_drain(&mut receiver, 1)?;
    for character in &mut characters {
        character.delivery.route_rows(&opening)?;
    }
    ready_shots(shooter, &mut receiver, &mut characters)?;
    verify_context(shooter, shard, shard_name, &characters, level_index)?;
    Ok((receiver, characters))
}

fn verify_context(
    shooter: &Shooter,
    shard: &Standalone,
    shard_name: &str,
    characters: &[Character],
    level_index: usize,
) -> Result<()> {
    let items = shard.query_database_rows(
        shard_name,
        "SELECT owner_guid,entry,slot FROM game_item_instance",
    );
    ensure!(
        items.len() == characters.len() * shooter.items.len()
            && characters.iter().all(|character| {
                shooter.items.iter().all(|(entry, slot)| {
                    items.iter().any(|item| {
                        item["owner_guid"] == character.guid.to_string()
                            && item["entry"] == entry.to_string()
                            && item["slot"] == slot.to_string()
                    })
                })
            }),
        "each {} Character must hold only its ranged weapon and any ammo: {items:?}",
        shooter.swing.context.label()
    );
    let participants: Vec<_> = characters
        .iter()
        .map(|character| (character.guid, character.target))
        .collect();
    super::rolls::verify_participants(
        shard,
        shard_name,
        &participants,
        TARGET_LEVELS[level_index],
        &[95, 162, shooter.skill],
        None,
        &Pose {
            class: shooter.class_id,
            distance: shooter.distance,
        },
    )
}

fn collect(
    shooter: &Shooter,
    shard: &Standalone,
    shard_name: &str,
    scenario: &Scenario,
    (seed, level_index, part): (u64, usize, usize),
    ready: &Barrier,
) -> Result<Sample<4>> {
    let label = shooter.swing.context.label();
    let mut preparation = Preparation {
        ready,
        arrived: false,
    };
    let setup = Instant::now();
    let (mut receiver, mut characters) = prepare(
        shooter,
        shard,
        shard_name,
        scenario,
        (seed, level_index, part),
    )?;
    println!(
        "{label} {shard_name}: setup {:.3}s",
        setup.elapsed().as_secs_f64()
    );
    preparation.arrived = true;
    ready.wait();
    let warm = Instant::now();
    let total = |characters: &[Character]| {
        let mut counts = Counts::default();
        for character in characters {
            counts.add(&character.counts);
        }
        counts
    };
    let quota = SAMPLES_PER_LEVEL / 8;
    for batch in 1..=quota + READY_BATCHES {
        if characters
            .iter()
            .all(|character| character.counts.trials() == quota)
        {
            break;
        }
        for character in &mut characters {
            character
                .connection
                .keep_alive()
                .map_err(anyhow::Error::msg)?;
        }
        if let Some(refusal) = characters
            .iter_mut()
            .find_map(|character| character.fire(shooter, quota).err())
        {
            return Ok(Sample::Blocked {
                counts: total(&characters),
                reason: format!("batch {batch}: {label} was refused: {refusal:#}"),
            });
        }
        let rows = advance_and_drain(&mut receiver, shooter.ticks_per_shot)?;
        for character in &mut characters {
            let packets = own_packets(character, &rows)?;
            if let Err(gap) = character.observe(shooter, &packets, quota) {
                let reason = format!(
                    "batch {batch} for Character {}: {gap:#}; packets {packets:?}",
                    character.guid
                );
                println!("{label} {shard_name}: blocked: {reason}");
                return Ok(Sample::Blocked {
                    counts: total(&characters),
                    reason,
                });
            }
        }
        if batch % 1250 == 0 {
            println!(
                "{label} {shard_name}: {batch} batches; {:.3}s warm",
                warm.elapsed().as_secs_f64()
            );
        }
    }
    let shots: Vec<_> = characters
        .iter()
        .map(|character| character.counts.trials())
        .collect();
    if shots.iter().any(|shots| *shots < quota) {
        return Ok(Sample::Blocked {
            counts: total(&characters),
            reason: format!("shooting stopped after {shots:?} counted shots"),
        });
    }
    verify_context(shooter, shard, shard_name, &characters, level_index)?;
    let counts = total(&characters);
    println!(
        "{label} {shard_name}: seed {seed}; warm {:.3}s; counts {}",
        warm.elapsed().as_secs_f64(),
        serde_json::to_string(&counts)?
    );
    Ok(Sample::Complete { counts })
}

fn collect_auto_shot(
    shard: &Standalone,
    shard_name: &str,
    scenario: &Scenario,
    seed: u64,
    level_index: usize,
    part: usize,
    ready: &Barrier,
) -> Result<Sample<4>> {
    let run = (seed, level_index, part);
    collect(&AUTO_SHOT, shard, shard_name, scenario, run, ready)
}

fn collect_wand_shot(
    shard: &Standalone,
    shard_name: &str,
    scenario: &Scenario,
    seed: u64,
    level_index: usize,
    part: usize,
    ready: &Barrier,
) -> Result<Sample<4>> {
    let run = (seed, level_index, part);
    collect(&WAND_SHOT, shard, shard_name, scenario, run, ready)
}

fn collect_throw(
    shard: &Standalone,
    shard_name: &str,
    scenario: &Scenario,
    seed: u64,
    level_index: usize,
    part: usize,
    ready: &Barrier,
) -> Result<Sample<4>> {
    let run = (seed, level_index, part);
    collect(&THROW, shard, shard_name, scenario, run, ready)
}

const MEASUREMENTS: [Measurement<4>; 3] = [
    Measurement {
        context: &spec::AUTO_SHOT.context,
        shards: "autoshot",
        collect: collect_auto_shot,
    },
    Measurement {
        context: &spec::WAND_SHOT.context,
        shards: "wandshot",
        collect: collect_wand_shot,
    },
    Measurement {
        context: &spec::THROW.context,
        shards: "throw",
        collect: collect_throw,
    },
];

pub(super) fn public_seeds(scenario: &Scenario) -> Result<Vec<Difference>> {
    let mut differences = Vec::new();
    for measurement in &MEASUREMENTS {
        differences.extend(measurement.public_seeds(scenario)?);
    }
    Ok(differences)
}

pub(super) fn merge_seed(scenario: &Scenario, seed: u64) -> Result<Vec<Difference>> {
    let mut differences = Vec::new();
    for measurement in &MEASUREMENTS {
        differences.extend(measurement.merge_seed(scenario, seed)?);
    }
    Ok(differences)
}

// SpacetimeDB 2.14 drops a WebSocket 40 s after the last frame from a client that reads nothing.
const PAST_IDLE_TEARDOWN: Duration = Duration::from_secs(45);

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_shooter_whose_connection_only_waits_keeps_its_auto_repeat_past_the_idle_teardown() -> Result<()>
{
    let golden = wire_client::catalogue::get("white_melee_outcomes")?;
    let mut shard = Standalone::start("ranged-swing-idle-connection");
    shard.publish_module();
    let shard_name = shard.shard_name().to_string();
    let (mut receiver, mut characters) = prepare(
        &AUTO_SHOT,
        &shard,
        &shard_name,
        golden.scenario(),
        (PUBLIC_SEEDS[0], 0, 0),
    )?;
    let waiting = Instant::now();
    while waiting.elapsed() < PAST_IDLE_TEARDOWN {
        receiver.keep_alive().map_err(anyhow::Error::msg)?;
        for character in &mut characters {
            character
                .connection
                .keep_alive()
                .map_err(anyhow::Error::msg)?;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    for _ in 0..2 {
        let rows = advance_and_drain(&mut receiver, AUTO_SHOT.ticks_per_shot)?;
        for character in &mut characters {
            let packets = own_packets(character, &rows)?;
            character.observe(&AUTO_SHOT, &packets, u32::MAX)?;
        }
    }
    let shots: Vec<_> = characters
        .iter()
        .map(|character| character.counts.trials())
        .collect();
    ensure!(
        shots.iter().all(|shots| *shots > 0),
        "a shooter stopped while its connection waited: {shots:?}"
    );
    Ok(())
}
