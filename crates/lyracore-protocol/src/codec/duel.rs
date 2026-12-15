use super::gameobject::{build_gameobject_create_object, GameObjectView};
use super::update_mask;
use super::update_object::ObjectCreate;
use super::values::build_values_update_raw;

/// Spell::EffectDuel creates the flag with the challenger's faction and one level higher.
pub fn build_duel_flag(flag: &GameObjectView, faction: u32, level: u32) -> ObjectCreate {
    let mut create = build_gameobject_create_object(flag);
    let half = flag.orientation * 0.5;
    create
        .fields_mut()
        .set_u32(update_mask::idx::GAMEOBJECT_FACTION, faction)
        .set_u32(update_mask::idx::GAMEOBJECT_LEVEL, level + 1)
        .set_f32(update_mask::idx::GAMEOBJECT_ROTATION + 2, half.sin())
        .set_f32(update_mask::idx::GAMEOBJECT_ROTATION + 3, half.cos());
    create
}

pub fn set_create_duel(create: &mut ObjectCreate, arbiter: u64, team: u32) {
    create
        .fields_mut()
        .set_u64(update_mask::idx::PLAYER_DUEL_ARBITER, arbiter);
    if team != 0 {
        create
            .fields_mut()
            .set_u32(update_mask::idx::PLAYER_DUEL_TEAM, team);
    }
}

pub fn build_duel_player_values(
    guid: u64,
    arbiter: Option<u64>,
    team: Option<u32>,
) -> (u16, Vec<u8>) {
    let mut mask = update_mask::UpdateMaskValues::new();
    if let Some(arbiter) = arbiter {
        mask.set_u64(update_mask::idx::PLAYER_DUEL_ARBITER, arbiter);
    }
    if let Some(team) = team {
        mask.set_u32(update_mask::idx::PLAYER_DUEL_TEAM, team);
    }
    build_values_update_raw(guid, &mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flag_create_carries_its_creator_faction_level_and_rotation() {
        let flag = GameObjectView {
            guid: 0xf110_2000_0000_0063,
            creator_guid: 0x1_0000_002a,
            template_entry: 21680,
            type_id: 16,
            orientation: 1.0,
            ..Default::default()
        };
        let create = build_duel_flag(&flag, 72, 45);
        assert_eq!(
            create.packet().body[5],
            3,
            "a newly placed flag uses CREATE_OBJECT2"
        );
        let fields = create.sent_fields();
        for field in [
            (6, 42),
            (7, 1),
            (12, 0.5f32.sin().to_bits()),
            (13, 0.5f32.cos().to_bits()),
            (20, 72),
            (21, 16),
            (22, 46),
        ] {
            assert!(fields.contains(&field), "{field:?}");
        }
    }

    #[test]
    fn duel_values_are_sparse_and_each_transition_changes_the_wire() {
        let flag_guid = 0xF110_2000_0000_0063;
        let arbiter = build_duel_player_values(1, Some(flag_guid), None);
        let team = build_duel_player_values(1, None, Some(1));
        let clear = build_duel_player_values(1, Some(0), Some(0));
        assert_eq!(arbiter.0, 0x00A9);
        assert_eq!(team.0, 0x00A9);
        assert_ne!(arbiter.1, team.1);
        assert_ne!(team.1, clear.1);

        let arbiter_values = crate::codec::values_mask::parse_values_updates(&arbiter.1);
        assert_eq!(
            arbiter_values[0].fields,
            vec![
                (update_mask::idx::PLAYER_DUEL_ARBITER, flag_guid as u32),
                (
                    update_mask::idx::PLAYER_DUEL_ARBITER + 1,
                    (flag_guid >> 32) as u32
                ),
            ]
        );
        let team_values = crate::codec::values_mask::parse_values_updates(&team.1);
        assert_eq!(
            team_values[0].fields,
            vec![(update_mask::idx::PLAYER_DUEL_TEAM, 1)]
        );
        let clear_values = crate::codec::values_mask::parse_values_updates(&clear.1);
        assert_eq!(
            clear_values[0].fields,
            vec![
                (update_mask::idx::PLAYER_DUEL_ARBITER, 0),
                (update_mask::idx::PLAYER_DUEL_ARBITER + 1, 0),
                (update_mask::idx::PLAYER_DUEL_TEAM, 0),
            ]
        );
        assert!(clear_values[0]
            .fields
            .iter()
            .all(|(index, _)| *index != update_mask::idx::OBJECT_TYPE));
    }
}
