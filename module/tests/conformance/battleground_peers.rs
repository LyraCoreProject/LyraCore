//! The ordinary Tier 1 comparison still sees every CREATE in its original order.
//! Separately require every returning viewer to receive precisely the reference
//! peers in the same checkpoint, with the same fields under the pinned GUID map.

use std::collections::BTreeMap;

use anyhow::{ensure, Context, Result};
use wire_client::scenario::Observation;
use wire_client::trace::{GoldenTrace, Origin, RecordedField as Field, Trace};

type Peer = (String, String, String); // checkpoint, recipient, subject

fn peers(trace: &Trace) -> Result<Vec<(Peer, usize)>> {
    let mut result = Vec::new();
    for (index, packet) in trace.packets.iter().enumerate() {
        if packet.opcode != 0x00a9 || !packet.checkpoint.starts_with("back") {
            continue;
        }
        let viewer = packet.character.as_ref().context("return recipient")?;
        let Some(Field::List(objects)) = packet.fields.get("objects") else {
            continue;
        };
        for object in objects {
            let Field::Object(fields) = object else {
                continue;
            };
            if !matches!(fields.get("kind"), Some(Field::Unsigned(2 | 3))) {
                continue;
            }
            let Some(Field::Guid(guid)) = fields.get("guid") else {
                continue;
            };
            let Some((name, _)) = trace.header.characters.iter().find(|(_, id)| *id == guid) else {
                continue;
            };
            if name != viewer {
                result.push((
                    (packet.checkpoint.clone(), viewer.clone(), name.clone()),
                    index,
                ));
            }
        }
    }
    Ok(result)
}

pub(super) fn verify(
    golden: &GoldenTrace,
    observations: &[Observation],
    characters: &BTreeMap<String, u64>,
    now: u64,
) -> Result<()> {
    let mut header = golden.trace().header.clone();
    header.character_guid = 0;
    header.characters = characters.clone();
    header.recorded_at_unix_ms = now;
    header.origin = Origin::Candidate {
        adapter: "observations".into(),
    };
    let mut copy = Trace::record(header, observations)?;
    let expected = peers(golden.trace())?;
    let actual = peers(&copy)?;
    ensure!(!expected.is_empty(), "reference has no return peers");
    let mut packets = BTreeMap::new();
    let mut slots = BTreeMap::new();
    for ((checkpoint, viewer, subject), index) in actual {
        let packet = &copy.packets[index];
        let indices = slots
            .entry((checkpoint.clone(), viewer.clone()))
            .or_insert_with(Vec::<usize>::new);
        if let Some(&first) = indices.first() {
            ensure!(
                packet.received_after_ms == copy.packets[first].received_after_ms,
                "split peer delivery for {viewer} at {checkpoint}"
            );
        }
        indices.push(index);
        ensure!(
            packets
                .insert((checkpoint, viewer, subject), packet.clone())
                .is_none(),
            "duplicate peer CREATE on return"
        );
    }
    // Core emits one peer per grant. Reorder only their packets within each
    // recipient's return, keeping each peer's original time and complete payload.
    for indices in slots.values_mut() {
        indices.reverse();
    }
    for (key, _) in expected {
        let packet = packets
            .remove(&key)
            .with_context(|| format!("missing return peer {key:?}"))?;
        let index = slots
            .get_mut(&(key.0, key.1))
            .and_then(Vec::pop)
            .context("missing peer slot")?;
        copy.packets[index] = packet;
    }
    ensure!(
        packets.is_empty(),
        "unexpected peers on return: {:?}",
        packets.keys()
    );
    let check = wire_client::compare::compare(golden, &copy, &[])?;
    for diff in check.differences {
        ensure!(
            !(diff.checkpoint.starts_with("back") && diff.opcode == Some(0x00a9)),
            "peer CREATE changed after GUID matching: {diff:?}"
        );
    }
    Ok(())
}
