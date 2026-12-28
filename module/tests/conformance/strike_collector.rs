use std::sync::Barrier;

use anyhow::{ensure, Context, Result};
use lyracore_test_support::{core_root, NativePacket, ReducerConnection, Standalone};
use serde_json::json;
use wire_client::compare::Difference;
use wire_client::decode::{decode, Packet};
use wire_client::rolls::PUBLIC_SEEDS;
use wire_client::scenario::{FixtureVerb, Scenario};

use super::properties::Packet as RoutedPacket;
use super::rolls::{seed_roll_world, spawn_roll_target};
use super::strike_rolls::{Counts, StrikeContext, TARGET_LEVELS};
use super::transport::Delivery;
use super::weapon_strike_spec;

pub(super) const CMSG_CAST_SPELL: u32 = 0x12e;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(super) enum Sample<const N: usize> {
    Complete { counts: Counts<N> },
    Blocked { counts: Counts<N>, reason: String },
}

impl<const N: usize> Sample<N> {
    pub(super) fn counts(&self) -> &Counts<N> {
        match self {
            Self::Complete { counts } | Self::Blocked { counts, .. } => counts,
        }
    }
}

pub(super) struct Preparation<'a> {
    pub(super) ready: &'a Barrier,
    pub(super) arrived: bool,
}

impl Drop for Preparation<'_> {
    fn drop(&mut self) {
        if !self.arrived {
            self.ready.wait();
        }
    }
}

pub(super) fn cast_request(spell: u32, target: u64) -> Vec<u8> {
    let mut body = spell.to_le_bytes().to_vec();
    body.extend(0x0002u16.to_le_bytes());
    let guid = target.to_le_bytes();
    body.push(
        guid.iter()
            .enumerate()
            .filter(|(_, byte)| **byte != 0)
            .fold(0u8, |mask, (index, _)| mask | 1 << index),
    );
    body.extend(guid.iter().filter(|byte| **byte != 0));
    body
}

pub(super) struct StrikeFixture<'a> {
    pub(super) label: &'a str,
    pub(super) target_name: &'a str,
    pub(super) account: &'a str,
    pub(super) class: &'a str,
    pub(super) distance: f32,
    pub(super) create_character: fn(&Standalone, &str, &str, &FixtureVerb) -> Result<u64>,
    pub(super) prepare_reducer: &'a str,
}

pub(super) struct StrikeSession {
    pub(super) connection: ReducerConnection,
    pub(super) delivery: Delivery,
    pub(super) guid: u64,
    pub(super) target: u64,
}

pub(super) fn prepare_strike_sessions(
    shard: &Standalone,
    shard_name: &str,
    scenario: &Scenario,
    (seed, level_index, part): (u64, usize, usize),
    fixture: StrikeFixture<'_>,
) -> Result<(ReducerConnection, Vec<StrikeSession>)> {
    seed_roll_world(shard, shard_name, fixture.target_name);
    let FixtureVerb::Character { at, .. } = &scenario.fixtures[0] else {
        anyhow::bail!("{} Character fixture", fixture.label)
    };
    let mut participants = Vec::new();
    for (index, name) in super::rolls::NAMES
        .iter()
        .enumerate()
        .filter(|(index, _)| index / 8 == level_index && index % 8 / 4 == part)
    {
        let mut at = at.clone();
        at.y -= index as f32 * 200.0;
        let character = FixtureVerb::Character {
            name: (*name).into(),
            race: "human".into(),
            class: fixture.class.into(),
            level: 60,
            at,
        };
        let account = format!("{}{index}", fixture.account);
        let guid = (fixture.create_character)(shard, shard_name, &account, &character)?;
        let target = spawn_roll_target(
            shard,
            shard_name,
            guid,
            fixture.distance,
            &format!("{} target", fixture.label),
        )?;
        participants.push((index, guid, target));
    }
    let receiver = shard.connect_shard_reducers(shard_name, &["SELECT * FROM game_native_packet"]);
    let mut sessions = Vec::new();
    for (index, guid, target) in participants {
        let mut connection = shard.connect_shard_reducers(shard_name, &[]);
        connection
            .call("native_world_open", json!([42]))
            .map_err(anyhow::Error::msg)?;
        connection
            .call("debug_native_enter_world", json!([guid]))
            .map_err(anyhow::Error::msg)?;
        shard.assert_call_database(
            shard_name,
            fixture.prepare_reducer,
            &[
                &guid.to_string(),
                &target.to_string(),
                &TARGET_LEVELS[level_index].to_string(),
                &seed.to_string(),
                &(index as u64).to_string(),
            ],
        );
        sessions.push(StrikeSession {
            delivery: Delivery::new(connection.connection_id()),
            connection,
            guid,
            target,
        });
    }
    Ok((receiver, sessions))
}

pub(super) fn advance_and_drain(
    receiver: &mut ReducerConnection,
    ticks: u32,
) -> Result<Vec<NativePacket>> {
    receiver
        .call("debug_advance_roll_batch", json!([ticks]))
        .map_err(anyhow::Error::msg)?;
    Ok(receiver.drain_packets())
}

pub(super) fn decode_strike_packets(routed: &[RoutedPacket]) -> Result<Vec<Packet>> {
    routed
        .iter()
        .filter(|packet| matches!(packet.opcode, 0x132 | 0x14a | 0x24b | 0x250))
        .map(|packet| match packet.opcode {
            weapon_strike_spec::SPELL_LOG_MISS => weapon_strike_spec::spell_log_miss(&packet.body),
            opcode => decode(opcode, &packet.body),
        })
        .collect()
}

pub(super) fn cast_at(
    connection: &mut ReducerConnection,
    spell: u32,
    target: u64,
) -> std::result::Result<(), String> {
    connection
        .call(
            "native_world_receive",
            json!([CMSG_CAST_SPELL, cast_request(spell, target)]),
        )
        .map(|_| ())
}

/// Runs one shard of a level's Characters; every collector reaches the barrier once.
pub(super) type Collect<const N: usize> =
    fn(&Standalone, &str, &Scenario, u64, usize, usize, &Barrier) -> Result<Sample<N>>;

pub(super) struct Measurement<const N: usize> {
    pub(super) context: &'static StrikeContext<N>,
    pub(super) shards: &'static str,
    pub(super) collect: Collect<N>,
}

impl<const N: usize> Measurement<N> {
    fn measure(&self, scenario: &Scenario, seed: u64, suffix: &str) -> Result<[Sample<N>; 2]> {
        let (collect, label) = (self.collect, self.context.label());
        let mut shard = Standalone::start_persistent(&format!("{}-{suffix}", self.context.slug()));
        let names = super::rolls::fresh_shards(&mut shard, self.shards, 4);
        let ready = Barrier::new(4);
        let parts =
            std::thread::scope(|scope| -> Result<Vec<Sample<N>>> {
                let mut jobs = Vec::new();
                for level in 0..2 {
                    for part in 0..2 {
                        let shard = &shard;
                        let name = &names[level * 2 + part];
                        let ready = &ready;
                        jobs.push(scope.spawn(move || {
                            collect(shard, name, scenario, seed, level, part, ready)
                        }));
                    }
                }
                jobs.into_iter()
                    .map(|job| {
                        job.join()
                            .map_err(|_| anyhow::anyhow!("{label} collector panicked"))?
                    })
                    .collect()
            })?;
        Ok(std::array::from_fn(|level| {
            let pair = &parts[level * 2..level * 2 + 2];
            let mut counts = pair[0].counts().clone();
            counts.add(pair[1].counts());
            let blockers: Vec<_> = pair
                .iter()
                .filter_map(|sample| match sample {
                    Sample::Blocked { reason, .. } => Some(reason.as_str()),
                    Sample::Complete { .. } => None,
                })
                .collect();
            if blockers.is_empty() {
                Sample::Complete { counts }
            } else {
                Sample::Blocked {
                    counts,
                    reason: blockers.join("; "),
                }
            }
        }))
    }

    fn compare_samples(&self, samples: &[Sample<N>; 2], slot: &str) -> Result<Vec<Difference>> {
        let mut differences = Vec::new();
        for (level, sample) in samples.iter().enumerate() {
            match sample {
                Sample::Complete { counts } => {
                    differences.extend(self.context.compare(counts, level, slot)?);
                }
                Sample::Blocked { counts, reason } => {
                    differences.push(self.context.blocked(counts, level, slot, reason));
                }
            }
        }
        Ok(differences)
    }

    /// Collects both public seeds; their rule signatures join `white_melee_outcomes`.
    pub(super) fn public_seeds(&self, scenario: &Scenario) -> Result<Vec<Difference>> {
        let (slug, label) = (self.context.slug(), self.context.label());
        let mut measurements = Vec::new();
        for seed in PUBLIC_SEEDS {
            measurements.push(self.measure(scenario, seed, "public")?);
        }
        let report = core_root().join(format!(".lyracore/conformance/{slug}-rates.json"));
        std::fs::create_dir_all(
            report
                .parent()
                .with_context(|| format!("{label} report parent"))?,
        )?;
        std::fs::write(&report, serde_json::to_vec_pretty(&measurements)?)?;
        let complete = measurements
            .iter()
            .flatten()
            .all(|sample| matches!(sample, Sample::Complete { .. }));
        if complete && std::env::var_os("LYRACORE_ROLL_REPEATABILITY").is_some() {
            ensure!(
                self.measure(scenario, PUBLIC_SEEDS[0], "repeat")? == measurements[0],
                "same seed changed delivered {label} counts"
            );
        }
        if complete {
            ensure!(
                measurements[0] != measurements[1],
                "different seed did not change delivered {label} counts"
            );
        }
        let mut differences = Vec::new();
        for (slot, samples) in measurements.iter().enumerate() {
            differences.extend(self.compare_samples(samples, &format!("public_{}", slot + 1))?);
        }
        Ok(differences)
    }

    pub(super) fn merge_seed(&self, scenario: &Scenario, seed: u64) -> Result<Vec<Difference>> {
        let samples = self.measure(scenario, seed, "merge")?;
        println!(
            "{} merge {seed:#018x}: {}",
            self.context.label(),
            serde_json::to_string(&samples)?
        );
        self.compare_samples(&samples, "merge")
    }
}
