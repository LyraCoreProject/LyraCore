mod buyback_item_integrity;
mod client_view_consistency;
mod create_kind_matches_freshness;
mod private_fields_stay_private;

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use wire_client::decode::{self, Field};

use client_view_consistency::ClientViews;

#[path = "../property_violation.rs"]
mod property_violation;
pub use property_violation::Violation;

#[derive(Clone, Debug, Default)]
pub struct Projection {
    pub fields: Arc<BTreeMap<u16, u32>>,
    pub object_type: u8,
    pub owner_guid: u64,
    pub same_raid: bool,
    pub special_info: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct CreateContext {
    pub newly_added: bool,
    pub layer: u8,
    pub gameobject_type: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    pub id: u64,
    pub opcode: u16,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Batch {
    pub recipient: u64,
    pub reset: bool,
    pub packets: Vec<Packet>,
    pub projections: BTreeMap<u64, Projection>,
    pub creates: BTreeMap<u64, CreateContext>,
}

#[derive(Clone, Debug)]
pub struct Update {
    pub kind: u8,
    pub guid: u64,
    pub object_type: Option<u8>,
    pub fields: BTreeMap<u16, u32>,
}

fn unsigned(field: &Field) -> Result<u64> {
    match field {
        Field::Unsigned(value) | Field::Guid(value) => Ok(*value),
        _ => bail!("expected unsigned update field"),
    }
}

pub fn updates(opcode: u16, body: &[u8]) -> Result<Vec<Update>> {
    if !matches!(opcode, 0x00a9 | 0x01f6) {
        return Ok(Vec::new());
    }
    let decoded = decode::decode(opcode, body)?;
    let Field::List(objects) = decoded.fields.get("objects").context("update objects")? else {
        bail!("update objects are not a list");
    };
    let mut updates = Vec::new();
    for object in objects {
        let Field::Object(object) = object else {
            bail!("update object is malformed");
        };
        let kind: u8 = unsigned(object.get("kind").context("update kind")?)?.try_into()?;
        if matches!(kind, 4 | 5) {
            let Field::List(guids) = object.get("guids").context("out of range GUIDs")? else {
                bail!("out of range GUIDs are malformed");
            };
            for guid in guids {
                updates.push(Update {
                    kind,
                    guid: unsigned(guid)?,
                    object_type: None,
                    fields: BTreeMap::new(),
                });
            }
            continue;
        }
        let fields = match object.get("values") {
            Some(Field::Object(values)) => values
                .iter()
                .map(|(name, value)| {
                    Ok((
                        name.strip_prefix("field_")
                            .context("update field name")?
                            .parse()?,
                        unsigned(value)?.try_into()?,
                    ))
                })
                .collect::<Result<BTreeMap<_, _>>>()?,
            None => BTreeMap::new(),
            _ => bail!("update values are malformed"),
        };
        updates.push(Update {
            kind,
            guid: unsigned(object.get("guid").context("update GUID")?)?,
            object_type: object
                .get("object_type")
                .map(|value| Ok::<u8, anyhow::Error>(u8::try_from(unsigned(value)?)?))
                .transpose()?,
            fields,
        });
    }
    Ok(updates)
}

pub fn run(batches: &[Batch]) -> Result<Vec<Violation>> {
    let mut previous = BTreeMap::<u64, BTreeMap<u64, Projection>>::new();
    let mut views = BTreeMap::<u64, ClientViews>::new();
    let mut known = BTreeMap::<(u64, u64), Projection>::new();
    let mut violations = Vec::new();
    for batch in batches {
        if batch.reset {
            previous.remove(&batch.recipient);
            views.remove(&batch.recipient);
            known.retain(|(recipient, _), _| *recipient != batch.recipient);
        }
        for (&guid, projection) in &batch.projections {
            known.insert((batch.recipient, guid), projection.clone());
        }
        let view = views.entry(batch.recipient).or_default();
        for packet in &batch.packets {
            for update in updates(packet.opcode, &packet.body)? {
                if matches!(update.kind, 0 | 2 | 3) {
                    if let Some(projection) = known.get(&(batch.recipient, update.guid)) {
                        violations.extend(private_fields_stay_private::check(
                            batch.recipient,
                            &update,
                            projection,
                        ));
                    } else {
                        violations.push(Violation {
                            property: private_fields_stay_private::NAME.into(),
                            recipient: batch.recipient,
                            guid: update.guid,
                            field: None,
                            detail: "update has no visibility context".into(),
                        });
                    }
                }
                violations.extend(create_kind_matches_freshness::check(
                    batch.recipient,
                    &update,
                    batch.creates.get(&packet.id).copied(),
                ));
                view.apply(&update);
            }
            // SMSG_LOGOUT_COMPLETE returns the client to Character selection with no objects.
            if packet.opcode == 0x004d {
                *view = ClientViews::default();
                previous.remove(&batch.recipient);
                known.retain(|(recipient, guid), _| {
                    *recipient != batch.recipient || batch.projections.contains_key(guid)
                });
            }
            // SMSG_NEW_WORLD drops the old map's objects. Items and containers travel with the owner.
            if packet.opcode == 0x003e {
                for (&(recipient, guid), projection) in &known {
                    let carried = matches!(projection.object_type, 1 | 2)
                        && projection.owner_guid == batch.recipient;
                    if recipient == batch.recipient && !carried {
                        view.remove(guid);
                    }
                }
            }
            if packet.opcode == 0x00aa {
                let decoded = decode::decode(packet.opcode, &packet.body)?;
                if let Some(guid) = decoded.fields.get("guid") {
                    view.remove(unsigned(guid)?);
                }
            }
        }
        violations.extend(view.check(batch.recipient, &batch.projections));
        violations.extend(buyback_item_integrity::check(
            batch.recipient,
            previous.get(&batch.recipient),
            &batch.projections,
        ));
        previous.insert(batch.recipient, batch.projections.clone());
    }
    violations.sort();
    violations.dedup();
    Ok(violations)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(id: u64, kind: u8, guid: u8, object_type: u8, fields: &[(u16, u32)]) -> Packet {
        let mut body = vec![1, 0, 0, 0, 0, kind, 1, guid];
        if kind >= 2 {
            body.extend([object_type, 0]);
        }
        let blocks = fields
            .iter()
            .map(|(field, _)| field / 32 + 1)
            .max()
            .unwrap_or(0);
        body.push(blocks as u8);
        for block in 0..blocks {
            let mask = fields
                .iter()
                .filter(|(field, _)| field / 32 == block)
                .fold(0u32, |mask, (field, _)| mask | 1 << (field % 32));
            body.extend(mask.to_le_bytes());
        }
        for (_, value) in fields {
            body.extend(value.to_le_bytes());
        }
        Packet {
            id,
            opcode: 0x00a9,
            body,
        }
    }

    fn batch(packets: Vec<Packet>, object_type: u8, fields: &[(u16, u32)]) -> Batch {
        Batch {
            recipient: 7,
            reset: false,
            packets,
            projections: BTreeMap::from([(
                9,
                Projection {
                    fields: fields.iter().copied().collect::<BTreeMap<_, _>>().into(),
                    object_type,
                    ..Default::default()
                },
            )]),
            creates: BTreeMap::from([(
                1,
                CreateContext {
                    newly_added: false,
                    layer: 0,
                    gameobject_type: 0,
                },
            )]),
        }
    }

    #[test]
    fn a_new_world_drops_the_objects_of_the_old_one() -> Result<()> {
        let mut entered = batch(vec![packet(1, 2, 9, 3, &[])], 3, &[]);
        entered.packets.push(packet(2, 2, 8, 1, &[]));
        entered.projections.insert(
            8,
            Projection {
                object_type: 1,
                owner_guid: 7,
                ..Default::default()
            },
        );
        let mut left = entered.clone();
        left.projections.remove(&9);
        left.packets.clear();
        left.packets.push(Packet {
            id: 3,
            opcode: 0x003e,
            body: Vec::new(),
        });
        assert!(run(&[entered, left])?.is_empty());
        Ok(())
    }

    #[test]
    fn warsong_world_port_discards_players_and_gates_only_for_the_recipient() -> Result<()> {
        let mut first = batch(
            vec![packet(1, 2, 9, 4, &[]), packet(2, 2, 10, 5, &[])],
            4,
            &[],
        );
        first.projections.insert(
            10,
            Projection {
                object_type: 5,
                ..Default::default()
            },
        );
        first.creates.insert(
            2,
            CreateContext {
                newly_added: false,
                layer: 1,
                gameobject_type: 0,
            },
        );
        let mut second = first.clone();
        second.recipient = 8;
        let mut port = first.clone();
        port.packets = vec![Packet {
            id: 3,
            opcode: 0x003e,
            body: vec![],
        }];
        port.projections.clear();
        let mut next = second.clone();
        next.packets.clear();
        assert!(run(&[first.clone(), second.clone(), port.clone(), next.clone()])?.is_empty());
        next.projections.clear();
        let failures = run(&[first, second, port, next])?;
        assert_eq!(
            failures
                .iter()
                .map(|v| (v.recipient, v.guid))
                .collect::<Vec<_>>(),
            [(8, 9), (8, 10)]
        );
        Ok(())
    }

    #[test]
    fn portal_transfer_drops_both_characters_and_only_the_peers_equipment() -> Result<()> {
        let mut opening = batch(
            vec![
                packet(1, 2, 2, 4, &[]),
                packet(2, 2, 7, 4, &[]),
                packet(3, 2, 8, 1, &[]),
                packet(4, 2, 9, 2, &[]),
            ],
            4,
            &[],
        );
        opening.projections.clear();
        for (guid, object_type, owner_guid) in [(2, 4, 2), (7, 4, 7), (8, 1, 2), (9, 2, 7)] {
            opening.projections.insert(
                guid,
                Projection {
                    object_type,
                    owner_guid,
                    ..Default::default()
                },
            );
        }
        let mut port = opening.clone();
        port.packets = [0x014e, 0x003f, 0x003e, 0x032b]
            .into_iter()
            .enumerate()
            .map(|(n, opcode)| Packet {
                id: n as u64 + 5,
                opcode,
                body: vec![],
            })
            .collect();
        port.projections.retain(|&guid, _| guid == 9);
        assert!(run(&[opening.clone(), port.clone()])?.is_empty());
        port.projections.clear();
        let violations = run(&[opening, port])?;
        assert!(violations
            .iter()
            .any(|v| v.guid == 9 && v.detail == "visible object has no fresh projection"));
        Ok(())
    }

    #[test]
    fn private_field_in_a_peer_values_packet_fails_the_pass() -> Result<()> {
        let opening = batch(vec![packet(1, 2, 9, 4, &[])], 4, &[]);
        let change = batch(vec![packet(2, 0, 9, 4, &[(1176, 42)])], 4, &[]);
        let violations = run(&[opening, change])?;
        assert!(violations.iter().any(|violation| violation.property
            == "private_fields_stay_private"
            && violation.field == Some(1176)));
        Ok(())
    }

    #[test]
    fn values_are_checked_even_when_the_projection_is_reused() -> Result<()> {
        let opening = batch(vec![packet(1, 2, 9, 5, &[(14, 1)])], 5, &[(14, 1)]);
        let mut change = opening.clone();
        change.packets = vec![packet(2, 0, 9, 5, &[(14, 0)])];
        let violations = run(&[opening, change])?;
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].property, "client_view_consistency");
        assert_eq!(violations[0].field, Some(14));
        Ok(())
    }

    #[test]
    fn an_omitted_zero_is_reported_before_a_later_update_repairs_it() -> Result<()> {
        let opening = batch(vec![packet(1, 2, 9, 5, &[(14, 1)])], 5, &[(14, 1)]);
        let change = batch(vec![packet(2, 0, 9, 5, &[(8, 4)])], 5, &[(8, 4), (14, 0)]);
        let repair = batch(vec![packet(3, 0, 9, 5, &[(14, 0)])], 5, &[(8, 4), (14, 0)]);
        let violations = run(&[opening, change, repair])?;
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].property, "client_view_consistency");
        assert_eq!(violations[0].field, Some(14));
        Ok(())
    }

    #[test]
    fn an_entirely_missing_update_fails_even_without_a_packet() -> Result<()> {
        let opening = batch(vec![packet(1, 2, 9, 5, &[(14, 1)])], 5, &[(14, 1)]);
        let change = batch(vec![], 5, &[(14, 0)]);
        let violations = run(&[opening, change])?;
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].field, Some(14));
        Ok(())
    }

    #[test]
    fn a_new_creature_encoded_as_known_fails_the_pass() -> Result<()> {
        let mut spawn = batch(vec![packet(1, 2, 9, 3, &[])], 3, &[]);
        spawn.creates.get_mut(&1).unwrap().newly_added = true;
        let violations = run(&[spawn])?;
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].property, "create_kind_matches_freshness");
        Ok(())
    }

    #[test]
    fn a_completed_logout_clears_only_its_recipients_objects() -> Result<()> {
        let opening = batch(vec![packet(1, 2, 9, 5, &[(14, 1)])], 5, &[(14, 1)]);
        let mut logout = batch(
            vec![Packet {
                id: 2,
                opcode: 0x004d,
                body: Vec::new(),
            }],
            5,
            &[],
        );
        logout.projections.clear();
        let mut peer = opening.clone();
        peer.recipient = 8;
        let mut unchanged = peer.clone();
        unchanged.packets.clear();
        assert!(run(&[opening, peer, logout, unchanged])?.is_empty());
        Ok(())
    }

    #[test]
    fn a_despawn_animation_does_not_remove_the_object_view() -> Result<()> {
        let opening = batch(vec![packet(1, 2, 9, 5, &[(14, 1)])], 5, &[(14, 1)]);
        let animation = batch(
            vec![Packet {
                id: 2,
                opcode: 0x0215,
                body: 9u64.to_le_bytes().to_vec(),
            }],
            5,
            &[(14, 1)],
        );
        assert!(run(&[opening, animation])?.is_empty());
        Ok(())
    }
}
