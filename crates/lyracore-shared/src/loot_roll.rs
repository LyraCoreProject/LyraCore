pub mod event_kind {
    pub const ROLL_START: u8 = 4;
    pub const ROLL_VOTE: u8 = 5;
    pub const ROLL_WON: u8 = 6;
    pub const MONEY_SHARE: u8 = 8;
    pub const ALL_PASSED: u8 = 12;
}

// RollVote wire values: Pass = 0, Need = 1, Greed = 2.
pub mod vote_kind {
    pub const PASS: u8 = 0;
    pub const NEED: u8 = 1;
    pub const GREED: u8 = 2;
}

pub fn encode_start(
    corpse_guid: u64,
    slot: u8,
    item_entry: u32,
    countdown_ms: u32,
    random_property_id: u32,
) -> String {
    format!("{corpse_guid},{slot},{item_entry},{countdown_ms},{random_property_id}")
}

pub fn decode_start(payload: &str) -> Option<(u64, u8, u32, u32, u32)> {
    let mut p = payload.split(',');
    let corpse_guid: u64 = p.next()?.parse().ok()?;
    let slot: u8 = p.next()?.parse().ok()?;
    let item_entry: u32 = p.next()?.parse().ok()?;
    let countdown_ms: u32 = p.next()?.parse().ok()?;
    let random_property_id = p.next().map(str::parse).transpose().ok()?.unwrap_or(0);
    if p.next().is_some() {
        return None;
    }
    Some((
        corpse_guid,
        slot,
        item_entry,
        countdown_ms,
        random_property_id,
    ))
}

// The voter guid is GroupEvent.other_guid, outside the payload.
pub fn encode_vote(
    corpse_guid: u64,
    slot: u8,
    item_entry: u32,
    roll_number: u8,
    vote: u8,
    auto_pass: bool,
    random_property_id: u32,
) -> String {
    format!(
        "{corpse_guid},{slot},{item_entry},{roll_number},{vote},{},{random_property_id}",
        auto_pass as u8
    )
}

pub fn decode_vote(payload: &str) -> Option<(u64, u8, u32, u8, u8, bool, u32)> {
    let mut p = payload.split(',');
    let corpse_guid: u64 = p.next()?.parse().ok()?;
    let slot: u8 = p.next()?.parse().ok()?;
    let item_entry: u32 = p.next()?.parse().ok()?;
    let roll_number: u8 = p.next()?.parse().ok()?;
    let vote: u8 = p.next()?.parse().ok()?;
    let auto_pass = p.next()? == "1";
    let random_property_id = p.next().map(str::parse).transpose().ok()?.unwrap_or(0);
    if p.next().is_some() {
        return None;
    }
    Some((
        corpse_guid,
        slot,
        item_entry,
        roll_number,
        vote,
        auto_pass,
        random_property_id,
    ))
}

pub fn encode_won(
    corpse_guid: u64,
    slot: u8,
    item_entry: u32,
    winning_roll: u8,
    winning_vote: u8,
    random_property_id: u32,
) -> String {
    format!("{corpse_guid},{slot},{item_entry},{winning_roll},{winning_vote},{random_property_id}")
}

pub fn decode_won(payload: &str) -> Option<(u64, u8, u32, u8, u8, u32)> {
    let mut p = payload.split(',');
    let corpse_guid: u64 = p.next()?.parse().ok()?;
    let slot: u8 = p.next()?.parse().ok()?;
    let item_entry: u32 = p.next()?.parse().ok()?;
    let winning_roll: u8 = p.next()?.parse().ok()?;
    let winning_vote: u8 = p.next()?.parse().ok()?;
    let random_property_id = p.next().map(str::parse).transpose().ok()?.unwrap_or(0);
    if p.next().is_some() {
        return None;
    }
    Some((
        corpse_guid,
        slot,
        item_entry,
        winning_roll,
        winning_vote,
        random_property_id,
    ))
}

pub fn encode_all_passed(
    corpse_guid: u64,
    slot: u8,
    item_entry: u32,
    random_property_id: u32,
) -> String {
    format!("{corpse_guid},{slot},{item_entry},{random_property_id}")
}

pub fn decode_all_passed(payload: &str) -> Option<(u64, u8, u32, u32)> {
    let mut p = payload.split(',');
    let corpse_guid: u64 = p.next()?.parse().ok()?;
    let slot: u8 = p.next()?.parse().ok()?;
    let item_entry: u32 = p.next()?.parse().ok()?;
    let random_property_id: u32 = p.next()?.parse().ok()?;
    if p.next().is_some() {
        return None;
    }
    Some((corpse_guid, slot, item_entry, random_property_id))
}

pub fn encode_money_share(amount: u32) -> String {
    amount.to_string()
}

pub fn decode_money_share(payload: &str) -> Option<u32> {
    payload.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_properties_cross_events_and_old_events_stay_plain() {
        assert_eq!(encode_start(1, 2, 3, 4000, 117), "1,2,3,4000,117");
        assert_eq!(decode_start("1,2,3,4000,117"), Some((1, 2, 3, 4000, 117)));
        assert_eq!(decode_start("1,2,3,4000"), Some((1, 2, 3, 4000, 0)));
        assert_eq!(encode_vote(1, 2, 3, 99, 1, false, 117), "1,2,3,99,1,0,117");
        assert_eq!(
            decode_vote("1,2,3,99,1,0,117"),
            Some((1, 2, 3, 99, 1, false, 117))
        );
        assert_eq!(
            decode_vote("1,2,3,99,1,0"),
            Some((1, 2, 3, 99, 1, false, 0))
        );
        assert_eq!(encode_won(1, 2, 3, 99, 1, 117), "1,2,3,99,1,117");
        assert_eq!(decode_won("1,2,3,99,1,117"), Some((1, 2, 3, 99, 1, 117)));
    }

    #[test]
    fn start_fails_closed_on_garbage() {
        assert!(decode_start("").is_none());
        assert!(decode_start("1,2,3").is_none());
        assert!(decode_start("1,2,3,4,5,6").is_none());
        assert!(decode_start("x,2,3,4").is_none());
    }

    #[test]
    fn vote_round_trips_including_auto_pass() {
        let wire = encode_vote(555, 2, 1234, 87, vote_kind::NEED, false, 0);
        assert_eq!(wire, "555,2,1234,87,1,0,0");
        assert_eq!(
            decode_vote(&wire),
            Some((555, 2, 1234, 87, vote_kind::NEED, false, 0))
        );
        let auto = encode_vote(555, 2, 1234, 0, vote_kind::PASS, true, 0);
        assert_eq!(auto, "555,2,1234,0,0,1,0");
        assert_eq!(
            decode_vote(&auto),
            Some((555, 2, 1234, 0, vote_kind::PASS, true, 0))
        );
    }

    #[test]
    fn won_round_trips() {
        let wire = encode_won(555, 2, 1234, 96, vote_kind::GREED, 0);
        assert_eq!(wire, "555,2,1234,96,2,0");
        assert_eq!(
            decode_won(&wire),
            Some((555, 2, 1234, 96, vote_kind::GREED, 0))
        );
    }

    #[test]
    fn all_passed_round_trips_and_fails_closed() {
        assert_eq!(encode_all_passed(555, 2, 1234, 117), "555,2,1234,117");
        assert_eq!(
            decode_all_passed("555,2,1234,117"),
            Some((555, 2, 1234, 117))
        );
        assert!(decode_all_passed("555,2,1234").is_none());
        assert!(decode_all_passed("555,2,1234,0,9").is_none());
        assert!(decode_all_passed("x,2,1234,0").is_none());
    }

    #[test]
    fn money_share_round_trips() {
        assert_eq!(encode_money_share(37), "37");
        assert_eq!(decode_money_share("37"), Some(37));
        assert_eq!(encode_money_share(0), "0");
        assert_eq!(decode_money_share("0"), Some(0));
    }

    #[test]
    fn money_share_fails_closed_on_garbage() {
        assert!(decode_money_share("").is_none());
        assert!(decode_money_share("12x").is_none());
        assert!(decode_money_share("-1").is_none());
    }
}

// Preserve legacy basis-point rolls and their deterministic input stream. Below one
// basis point store the cutoff on the full u32 draw, tagged outside 0..=10000.
const FINE_CHANCE: u32 = 1 << 31;

pub fn independent_chance(percent: f64) -> u32 {
    if percent > 0.0 && percent < 0.01 {
        FINE_CHANCE | ((percent / 100.0 * 4294967296.0).round() as u32).max(1)
    } else {
        (percent * 100.0).round().clamp(0.0, 10000.0) as u32
    }
}

pub fn independent_drop(chance: u32, draw: u32) -> bool {
    if chance & FINE_CHANCE != 0 {
        draw < (chance & !FINE_CHANCE)
    } else {
        draw % 10000 < chance
    }
}
