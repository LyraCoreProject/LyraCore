use spacetimedb::Timestamp;

use lyracore_shared::group::GROUP_MAX_MEMBERS;

use super::MeetingStoneSeeker;

mod class {
    pub const WARRIOR: u8 = 1;
    pub const PALADIN: u8 = 2;
    pub const HUNTER: u8 = 3;
    pub const ROGUE: u8 = 4;
    pub const PRIEST: u8 = 5;
    pub const SHAMAN: u8 = 7;
    pub const MAGE: u8 = 8;
    pub const WARLOCK: u8 = 9;
    pub const DRUID: u8 = 11;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Tank,
    Healer,
    Damage,
}

const ROLE_ORDER: [Role; 3] = [Role::Tank, Role::Healer, Role::Damage];

const DAMAGE_ROLES: u8 = 3;

fn role_priority(class: u8, role: Role) -> u8 {
    use class::*;
    const LOW: u8 = 1;
    const NORMAL: u8 = 2;
    const HIGH: u8 = 3;
    match (role, class) {
        (Role::Tank, WARRIOR) => HIGH,
        (Role::Tank, DRUID | PALADIN) => NORMAL,
        (Role::Healer, DRUID | PALADIN | PRIEST | SHAMAN) => HIGH,
        (Role::Damage, HUNTER | MAGE | ROGUE | WARLOCK) => HIGH,
        (Role::Damage, DRUID | PALADIN | SHAMAN | WARRIOR) => NORMAL,
        (Role::Damage, PRIEST) => LOW,
        _ => 0,
    }
}

pub(super) fn preferred_tree(class: u8, level: u8, points: [u32; 3]) -> u8 {
    use self::class::*;
    if level < 10 {
        return match class {
            SHAMAN | DRUID | WARRIOR => 2,
            PRIEST => 1,
            _ => 0,
        };
    }
    // Ties, including three empty trees, go to the leftmost tab.
    if points[0] >= points[1] && points[0] >= points[2] {
        0
    } else if points[1] >= points[2] {
        1
    } else {
        2
    }
}

fn accepts(class: u8, tree: u8, role: Role) -> bool {
    use self::class::*;
    if tree > 2 {
        return fills(class, role);
    }
    match (class, tree) {
        (PRIEST, 0 | 1) | (SHAMAN | DRUID, 2) | (PALADIN, 0) => role == Role::Healer,
        (WARRIOR, 2) | (PALADIN, 1) => role == Role::Tank,
        (DRUID, 1) => role != Role::Healer,
        _ => role == Role::Damage && fills(class, role),
    }
}

fn fills(class: u8, role: Role) -> bool {
    role_priority(class, role) > 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OpenRoles {
    tank: bool,
    healer: bool,
    damage: u8,
}

impl OpenRoles {
    const ALL: Self = Self {
        tank: true,
        healer: true,
        damage: DAMAGE_ROLES,
    };

    fn is_open(self, role: Role) -> bool {
        match role {
            Role::Tank => self.tank,
            Role::Healer => self.healer,
            Role::Damage => self.damage > 0,
        }
    }

    fn fill(&mut self, role: Role) {
        match role {
            Role::Tank => self.tank = false,
            Role::Healer => self.healer = false,
            Role::Damage => self.damage = self.damage.saturating_sub(1),
        }
    }
}

#[cfg(test)]
fn open_roles(classes: &[u8]) -> OpenRoles {
    open_party_roles(
        &classes
            .iter()
            .map(|&class| (class, u8::MAX))
            .collect::<Vec<_>>(),
    )
}

pub(super) fn open_party_roles(classes: &[(u8, u8)]) -> OpenRoles {
    let mut open = OpenRoles::ALL;
    let mut placed = vec![false; classes.len()];
    for (seat, &(class, tree)) in classes.iter().enumerate() {
        let outranked = |role: Role| {
            classes
                .iter()
                .enumerate()
                .any(|(other, &(other_class, other_tree))| {
                    other != seat
                        && !placed[other]
                        && accepts(other_class, other_tree, role)
                        && role_priority(other_class, role) > role_priority(class, role)
                })
        };
        let taken = ROLE_ORDER
            .into_iter()
            .find(|&role| accepts(class, tree, role) && open.is_open(role) && !outranked(role));
        if let Some(role) = taken {
            open.fill(role);
            placed[seat] = true;
        }
    }
    open
}

fn wait_order(seeker: &MeetingStoneSeeker) -> (Timestamp, u64) {
    (seeker.queued_at, seeker.character_guid)
}

// cmangos treats class priority as a bool, so waiting time decides the next Stone Add.
pub(super) fn next_stone_add(open: OpenRoles, solos: &[MeetingStoneSeeker]) -> Option<usize> {
    ROLE_ORDER
        .into_iter()
        .filter(|&role| open.is_open(role))
        .find_map(|role| {
            solos
                .iter()
                .enumerate()
                .filter(|(_, seeker)| accepts(seeker.class, seeker.talent_tree, role))
                .min_by_key(|(_, seeker)| wait_order(seeker))
                .map(|(index, _)| index)
        })
}

pub(super) fn formation(
    solos: &[MeetingStoneSeeker],
) -> Option<(&MeetingStoneSeeker, &MeetingStoneSeeker)> {
    if solos.len() < GROUP_MAX_MEMBERS {
        return None;
    }
    let mut waiting: Vec<&MeetingStoneSeeker> = solos.iter().collect();
    waiting.sort_unstable_by_key(|seeker| seeker.character_guid);
    Some((waiting[0], waiting[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_role_table_is_the_cmangos_class_table() {
        use class::*;
        let row = |class: u8| ROLE_ORDER.map(|role| role_priority(class, role));
        assert_eq!(row(WARRIOR), [3, 0, 2]);
        assert_eq!(row(PALADIN), [2, 3, 2]);
        assert_eq!(row(HUNTER), [0, 0, 3]);
        assert_eq!(row(ROGUE), [0, 0, 3]);
        assert_eq!(row(PRIEST), [0, 3, 1]);
        assert_eq!(row(SHAMAN), [0, 3, 2]);
        assert_eq!(row(MAGE), [0, 0, 3]);
        assert_eq!(row(WARLOCK), [0, 0, 3]);
        assert_eq!(row(DRUID), [2, 3, 2]);
        assert_eq!(row(0), [0, 0, 0], "an unknown class fills nothing");
        assert_eq!(row(6), [0, 0, 0], "class 6 does not exist in 1.12");
    }

    fn open(tank: bool, healer: bool, damage: u8) -> OpenRoles {
        OpenRoles {
            tank,
            healer,
            damage,
        }
    }

    #[test]
    fn a_paladin_then_a_warrior_leave_three_damage_roles_open() {
        use class::*;
        assert_eq!(open_roles(&[PALADIN, WARRIOR]), open(false, false, 3));
    }

    #[test]
    fn two_warriors_leave_the_healer_and_two_damage_roles_open() {
        use class::*;
        assert_eq!(open_roles(&[WARRIOR, WARRIOR]), open(false, true, 2));
    }

    #[test]
    fn a_full_party_has_no_open_role() {
        use class::*;
        assert_eq!(
            open_roles(&[WARRIOR, PRIEST, MAGE, ROGUE, HUNTER]),
            open(false, false, 0)
        );
    }

    #[test]
    fn a_member_of_unknown_class_holds_a_seat_and_no_role() {
        use class::*;
        assert_eq!(open_roles(&[]), OpenRoles::ALL);
        assert_eq!(open_roles(&[0, MAGE]), open(true, true, 2));
    }

    #[test]
    fn a_member_whose_roles_are_taken_fills_nothing() {
        use class::*;
        assert_eq!(open_roles(&[MAGE, MAGE, MAGE, MAGE]), open(true, true, 0));
    }

    fn seeker(character_guid: u64, class: u8, waited_secs: i64) -> MeetingStoneSeeker {
        MeetingStoneSeeker {
            character_guid,
            area_id: 1581,
            team: 469,
            talent_tree: u8::MAX,
            class,
            group_id: 0,
            queued_at: Timestamp::from_micros_since_unix_epoch(
                1_000_000_000_000 - waited_secs * 1_000_000,
            ),
        }
    }

    #[test]
    fn a_shadow_priest_waits_for_damage_until_the_talent_preference_expires() {
        let mut priest = seeker(1, class::PRIEST, 0);
        priest.talent_tree = preferred_tree(priest.class, 60, [10, 0, 31]);
        assert_eq!(
            open_party_roles(&[(priest.class, priest.talent_tree)]),
            open(true, true, 2)
        );
        let mut queue = [priest];
        assert_eq!(picked(open(false, true, 0), &queue), None);
        assert_eq!(picked(open(false, true, 1), &queue), Some(1));
        queue[0].talent_tree = u8::MAX;
        assert_eq!(picked(open(false, true, 0), &queue), Some(1));
        assert_eq!(preferred_tree(class::WARRIOR, 9, [0; 3]), 2);
        assert_eq!(preferred_tree(class::WARRIOR, 10, [0; 3]), 0);
        assert!(accepts(class::DRUID, 1, Role::Tank));
        assert!(accepts(class::DRUID, 1, Role::Damage));
        assert!(!accepts(class::DRUID, 1, Role::Healer));
    }

    fn picked(open: OpenRoles, solos: &[MeetingStoneSeeker]) -> Option<u64> {
        next_stone_add(open, solos).map(|index| solos[index].character_guid)
    }

    #[test]
    fn the_next_stone_add_takes_tank_then_healer_then_damage() {
        use class::*;
        let solos = [
            seeker(1, MAGE, 90),
            seeker(2, PRIEST, 10),
            seeker(3, WARRIOR, 5),
        ];
        assert_eq!(picked(OpenRoles::ALL, &solos), Some(3));
        assert_eq!(picked(open(false, true, 3), &solos), Some(2));
        assert_eq!(picked(open(false, false, 3), &solos), Some(1));
        assert_eq!(picked(open(false, false, 0), &solos), None);
    }

    #[test]
    fn the_longest_wait_takes_a_role_and_the_lower_guid_breaks_a_tie() {
        use class::*;
        let solos = [
            seeker(7, PRIEST, 30),
            seeker(5, DRUID, 60),
            seeker(4, SHAMAN, 60),
        ];
        assert_eq!(picked(open(false, true, 0), &solos), Some(4));
        let solos = [
            seeker(7, PRIEST, 61),
            seeker(5, DRUID, 60),
            seeker(4, SHAMAN, 60),
        ];
        assert_eq!(picked(open(false, true, 0), &solos), Some(7));
    }

    #[test]
    fn a_seeker_of_unknown_class_is_never_a_stone_add() {
        assert_eq!(picked(OpenRoles::ALL, &[seeker(1, 0, 600)]), None);
    }

    #[test]
    fn five_solo_seekers_form_a_party_with_the_two_lowest_guids() {
        use class::*;
        let waiting = || {
            vec![
                seeker(1, MAGE, 10),
                seeker(2, MAGE, 50),
                seeker(3, MAGE, 40),
                seeker(4, MAGE, 40),
            ]
        };
        assert!(formation(&waiting()).is_none());
        let mut five = waiting();
        five.push(seeker(5, MAGE, 5));
        five.reverse();
        let (leader, member) = formation(&five).expect("five Seekers form a party");
        assert_eq!((leader.character_guid, member.character_guid), (1, 2));
    }
}
