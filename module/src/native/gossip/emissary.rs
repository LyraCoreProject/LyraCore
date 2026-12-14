//! GossipHello/Select_npc_argent_emissary in scourge_invasion.cpp.
use spacetimedb::{rand::Rng, ConnectionId, ReducerContext};

use super::{codec, scripted_menu, Refusal};
use crate::{game_events::scourge, saved_variable::get};

pub(super) fn handles(entry: u32) -> bool {
    matches!(entry, 16285 | 16359)
}

const ROOT: u32 = 8434;
const ZONES: u32 = 8573;
const CLEAR: u32 = 8481;
const BACK: &str = "I have another question.";
const QUESTIONS: [&str; 4] = [
    "What's happening?",
    "What can I do?",
    "Where are we battling the Scourge?",
    "How many battles have we won?",
];

// Menu order differs from world state order for Tanaris and Eastern Plaguelands.
const REPORTS: [(&str, u32, u32); 6] = [
    (
        "Is Azshara currently under attack?",
        scourge::REMAINING[0],
        8593,
    ),
    (
        "Are the Blasted Lands currently under attack?",
        scourge::REMAINING[1],
        8483,
    ),
    (
        "Are the Burning Steppes currently under attack?",
        scourge::REMAINING[2],
        8484,
    ),
    (
        "Is Tanaris currently under attack?",
        scourge::REMAINING[4],
        8482,
    ),
    (
        "Are the Eastern Plaguelands currently under attack?",
        scourge::REMAINING[3],
        8594,
    ),
    (
        "Is Winterspring currently under attack?",
        scourge::REMAINING[5],
        8480,
    ),
];

pub(super) fn hello(
    ctx: &ReducerContext,
    connection: ConnectionId,
    npc: u64,
) -> Result<(), Refusal> {
    for (state, count) in scourge::counters(|id| get(ctx, id)) {
        let (opcode, body) = codec::build_update_world_state(state, count);
        super::super::send_raw(ctx, connection, opcode, body, false);
    }
    scripted_menu(ctx, connection, npc, ROOT, ROOT, QUESTIONS)
}

// The server keeps the displayed text id as the page. The client supplies only
// a list index already checked against that page's offered options.
fn reply(
    page: u32,
    index: u32,
    read: impl FnOnce(u32) -> u32,
    roll: impl FnOnce() -> usize,
) -> u32 {
    match (page, index) {
        (ROOT, 0) => 8471,
        (ROOT, 1) => 8486,
        (ROOT, 2) => ZONES,
        (ROOT, 3) => [8555, 8551, 8554][roll()],
        (ZONES, 0..=5) => {
            let (_, counter, active) = REPORTS[index as usize];
            if read(counter) > 0 {
                active
            } else {
                CLEAR
            }
        }
        (ZONES | 8471 | 8486 | 8555 | 8551 | 8554, _) => ROOT,
        _ => ZONES,
    }
}

pub(super) fn select(
    ctx: &ReducerContext,
    connection: ConnectionId,
    npc: u64,
    page: u32,
    index: u32,
) -> Result<(), Refusal> {
    let text = reply(page, index, |id| get(ctx, id), || ctx.rng().gen_range(0..3));
    match text {
        ROOT => scripted_menu(ctx, connection, npc, text, text, QUESTIONS),
        ZONES => scripted_menu(
            ctx,
            connection,
            npc,
            text,
            text,
            REPORTS.into_iter().map(|r| r.0).chain([BACK]),
        ),
        _ => scripted_menu(ctx, connection, npc, text, text, [BACK]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_the_emissary_and_messenger_offer_the_invasion_report() {
        assert!(handles(16285));
        assert!(handles(16359));
        assert!(!handles(16360));
    }

    #[test]
    fn zone_reports_read_only_the_selected_counter_and_return_to_the_zone_list() {
        let click = |page, index| reply(page, index, |_| panic!(), || panic!());
        assert_eq!(click(ROOT, 2), ZONES);
        for (index, (variable, text)) in [
            (17092, 8593),
            (17093, 8483),
            (17095, 8484),
            (17091, 8482),
            (17094, 8594),
            (17090, 8480),
        ]
        .into_iter()
        .enumerate()
        {
            for (remaining, expected) in [(0, CLEAR), (1, text)] {
                let answer = reply(
                    ZONES,
                    index as u32,
                    |id| {
                        assert_eq!(id, variable);
                        remaining
                    },
                    || panic!(),
                );
                assert_eq!(answer, expected);
                assert_eq!(click(answer, 0), ZONES);
            }
        }
        assert_eq!(click(ZONES, 6), ROOT);
        for (roll, text) in [8555, 8551, 8554].into_iter().enumerate() {
            assert_eq!(reply(ROOT, 3, |_| panic!(), || roll), text);
            assert_eq!(click(text, 0), ROOT);
        }
    }
}
