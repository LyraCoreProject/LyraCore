use super::*;

#[table(accessor = game_gm_ticket_review)]
#[derive(Default)]
pub struct Review {
    #[primary_key]
    pub character_guid: u64,
    pub assigned_to: u64,
    pub status: u8,
    pub viewed: bool,
    pub comment: String,
    pub response: String,
}
crate::outside_table_catalog!(game_gm_ticket_review);
crate::character_owned!(delete, fn sweep_delete_game_gm_ticket_review(ctx, character_guid) {
    ctx.db.game_gm_ticket_review().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_gm_ticket_review(ctx, character_guid, io) {
    table = game_gm_ticket_review,
    primary_key = character_guid,
});

impl Review {
    fn assign(&mut self, guid: u64, admin: bool) {
        self.assigned_to = guid;
        self.status = match self.status {
            0 => 1,
            2 if admin => 3,
            other => other,
        };
    }
    fn unassign(&mut self) {
        self.assigned_to = 0;
        self.status &= !1;
    }
}

pub(super) fn get(ctx: &ReducerContext, guid: u64) -> Review {
    ctx.db
        .game_gm_ticket_review()
        .character_guid()
        .find(guid)
        .unwrap_or(Review {
            character_guid: guid,
            ..Default::default()
        })
}

fn split(s: &str) -> (&str, &str) {
    let (word, rest) = s
        .trim_start()
        .split_once(' ')
        .unwrap_or((s.trim_start(), ""));
    (word, rest.trim_start())
}

#[table(accessor = game_gm_ticket_cursor)]
pub struct Cursor {
    #[primary_key]
    pub character_guid: u64,
    pub number: u64,
}
crate::outside_table_catalog!(game_gm_ticket_cursor);
crate::character_owned!(delete, fn sweep_delete_game_gm_ticket_cursor(ctx, character_guid) {
    ctx.db.game_gm_ticket_cursor().character_guid().delete(character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_gm_ticket_cursor());

fn category(arg: &str) -> Option<u8> {
    match arg {
        "harassment" => Some(2),
        "world" => Some(5),
        "npc" | "creep" => Some(6),
        "questnpc" => Some(7),
        "account" => Some(9),
        _ => CATEGORIES
            .iter()
            .position(|c| c.eq_ignore_ascii_case(arg))
            .filter(|i| *i != 0)
            .map(|i| i as u8),
    }
}

fn adjacent(numbers: impl Iterator<Item = u64>, counter: u64, next: bool) -> Option<u64> {
    if next {
        numbers.filter(|&n| n > counter).min()
    } else {
        numbers.filter(|&n| n < counter).max()
    }
}

fn report(mut rows: Vec<GmTicket>) -> String {
    rows.sort_unstable_by_key(|t| t.ticket_number);
    if rows.is_empty() {
        return "No tickets found.".into();
    }
    rows.into_iter()
        .map(|t| format!("#{} ({}) {}", t.ticket_number, t.character_guid, t.message))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn ticket_navigation_skips_gaps_and_never_wraps() {
    for (counter, next, want) in [
        (0, true, Some(3)),
        (3, true, Some(8)),
        (9, false, Some(8)),
        (3, false, None),
        (9, true, None),
    ] {
        assert_eq!(adjacent([9, 3, 8].into_iter(), counter, next), want);
    }
    assert_eq!(category("questnpc"), Some(7));
    assert_eq!(category("account"), Some(9));
}

pub(in crate::native) fn command(ctx: &ReducerContext, gm: u64, level: u8, args: &str) -> String {
    if level < 2 {
        return "This command is not available to you.".into();
    }
    let message = |id, text: &str| localized(ctx, super::super::locale::viewer(ctx, gm), id, text);
    let (cmd, args) = split(args);
    let lower = cmd.to_ascii_lowercase();
    let cursors = ctx.db.game_gm_ticket_cursor();
    let tickets = ctx.db.game_gm_ticket();
    let closed = ctx.db.game_closed_gm_ticket();
    let store = |number| {
        cursors.character_guid().delete(gm);
        cursors.insert(Cursor {
            character_guid: gm,
            number,
        });
    };
    let mut selected = None;
    match lower.as_str() {
        "notify" => {
            let Some(player) = crate::helpers::character_by_guid(ctx, gm) else {
                return "No Character.".into();
            };
            let enabled = match args {
                "on" => true,
                "off" => false,
                _ => return "Use on or off.".into(),
            };
            let listeners = ctx.db.game_gm_ticket_listener();
            listeners.character_guid().delete(gm);
            if enabled {
                listeners.insert(GmTicketListener {
                    character_guid: gm,
                    account_id: player.account_id,
                });
            }
            return format!("Ticket notifications {args}.");
        }
        "counter" => {
            let Ok(number) = args.parse::<u32>() else {
                return "Expected a ticket number.".into();
            };
            let last = tickets
                .iter()
                .map(|t| t.ticket_number)
                .chain(closed.iter().map(|t| t.ticket.ticket_number))
                .max()
                .unwrap_or(0);
            let number = u64::from(number).min(last);
            store(number);
            return format!("Ticket counter set to {number}.");
        }
        "next" | "previous" => {
            let counter = cursors.character_guid().find(gm).map_or(0, |c| c.number);
            let Some(number) = adjacent(
                tickets
                    .iter()
                    .filter(|t| t.answer.is_none())
                    .map(|t| t.ticket_number),
                counter,
                lower == "next",
            ) else {
                return message(2005, "Ticket not found.");
            };
            store(number);
            selected = Some(number.to_string());
        }
        "closedlist" => return report(closed.iter().map(|c| c.ticket).collect()),
        "list" | "onlinelist" | "escalatedlist" => {
            if lower == "escalatedlist" && level < SEC_GAMEMASTER {
                return "This command is not available to you.".into();
            }
            let filter = category(args);
            return report(
                tickets
                    .iter()
                    .filter(|t| {
                        t.answer.is_none()
                            && filter.is_none_or(|c| c == t.category)
                            && (lower != "onlinelist"
                                || super::super::world_session(ctx, t.character_guid).is_some())
                            && (lower != "escalatedlist" || get(ctx, t.character_guid).status == 2)
                    })
                    .collect(),
            );
        }
        "delete" if level >= SEC_GAMEMASTER => {
            let Some(row) = closed
                .iter()
                .find(|t| Some(t.ticket.ticket_number) == args.parse().ok())
            else {
                return "No closed ticket found.".into();
            };
            closed.id().delete(row.id);
            record_change(ctx);
            return format!("Deleted ticket {args}.");
        }
        "togglesystem" if level >= 6 => {
            let mut settings = system(ctx);
            settings.enabled = !settings.enabled;
            let enabled = settings.enabled;
            save_system(ctx, settings);
            return if enabled {
                message(2040, "Tickets are now allowed")
            } else {
                message(2041, "Tickets are now disabled")
            };
        }
        "reset" if level >= 6 => {
            if tickets.iter().next().is_some() {
                return message(
                    2027,
                    "There are pending open tickets, please close them first!",
                );
            }
            for id in closed.iter().map(|row| row.id).collect::<Vec<_>>() {
                closed.id().delete(id);
            }
            for guid in cursors
                .iter()
                .map(|row| row.character_guid)
                .collect::<Vec<_>>()
            {
                cursors.character_guid().delete(guid);
            }
            save_system(
                ctx,
                GmTicketSystem {
                    next_number: 1,
                    last_change_micros: crate::time::now_micros(ctx),
                    ..system(ctx)
                },
            );
            return message(
                2028,
                "All closed tickets were deleted and counter is reseted to |cffff00ff 1|r",
            );
        }
        _ => {}
    }
    let (action, args) = match lower.as_str() {
        "next" | "previous" => ("viewid", selected.as_deref().unwrap_or_default()),
        "viewname" | "viewid" | "assign" | "unassign" | "escalate" | "comment" | "complete"
        | "close" => (lower.as_str(), args),
        "response" => match split(args) {
            pair @ ("append" | "appendln" | "reset", _) => pair,
            _ => return "Invalid response command.".into(),
        },
        _ => ("view", cmd),
    };
    let (who, body) = split(args);
    let ticket = if action != "viewname" && who.parse::<u64>().is_ok() {
        tickets
            .iter()
            .find(|t| Some(t.ticket_number) == who.parse().ok())
    } else if action != "viewid" {
        crate::helpers::character_by_name(ctx, who)
            .and_then(|c| tickets.character_guid().find(c.guid))
    } else {
        None
    };
    let Some(ticket) = ticket.filter(|t| t.answer.is_none()) else {
        return message(2005, "Ticket not found.");
    };
    let guid = ticket.character_guid;
    let mut review = get(ctx, guid);
    let number = ticket.ticket_number;
    let other = review.assigned_to != 0 && review.assigned_to != gm;
    let viewing = matches!(action, "view" | "viewid" | "viewname");
    if other && !viewing && action != "unassign" && !(action == "complete" && body.is_empty()) {
        return format!("Ticket {number} is assigned to another GM.");
    }
    if action == "close" {
        archive(ctx, ticket, TicketCloser::Player(gm));
        record_change(ctx);
        let (opcode, body) = codec::build_gm_ticket_result(GmTicketResult::Deleted);
        super::super::send_raw_to_character(ctx, guid, opcode, body);
        return format!("Closed ticket {number}.");
    }
    let result = match action {
        "view" | "viewid" | "viewname" => {
            review.viewed = true;
            format!("#{number}: {}\n{}", ticket.message, review.comment)
        }
        "assign" => {
            let target = if body.is_empty() {
                crate::helpers::character_by_guid(ctx, gm)
            } else {
                crate::helpers::character_by_name(ctx, body)
            };
            let Some(target) = target else {
                return "Unknown character.".into();
            };
            let security = crate::auth::gm_level(ctx, target.account_id);
            if security < 2 || review.assigned_to == target.guid {
                return "Cannot assign this ticket.".into();
            }
            review.assign(target.guid, security == system(ctx).admin_security);
            format!("Assigned ticket {number} to {}.", target.name)
        }
        "unassign" => {
            if review.assigned_to == 0
                || crate::helpers::character_by_guid(ctx, review.assigned_to)
                    .is_some_and(|c| crate::auth::gm_level(ctx, c.account_id) > level)
            {
                return "Cannot unassign this ticket.".into();
            }
            review.unassign();
            format!("Unassigned ticket {number}.")
        }
        "escalate" if review.status == 0 => {
            review.status = 2;
            format!("Escalated ticket {number}.")
        }
        "comment" if !body.is_empty() => {
            review.comment = body.into();
            format!("Comment saved for ticket {number}.")
        }
        "append" | "appendln" | "complete" => {
            let newline = action == "appendln";
            if review.response.len() + body.len() + usize::from(newline) > codec::MAX_GMTICKET_BODY
            {
                return "Response too long.".into();
            }
            review.response.push_str(body);
            if newline {
                review.response.push('\n');
            }
            if action == "complete" && review.assigned_to == 0 {
                review.assign(gm, true);
            }
            format!("Updated ticket {number}.")
        }
        "reset" if level >= SEC_GAMEMASTER => {
            review.response.clear();
            format!("Response cleared for ticket {number}.")
        }
        _ => return "Invalid ticket command.".into(),
    };
    let reviews = ctx.db.game_gm_ticket_review();
    reviews.character_guid().delete(guid);
    let review = reviews.insert(review);
    if action == "complete" {
        complete(ctx, ticket, review.response);
    } else if viewing || action == "escalate" {
        let (opcode, body) = ticket_packet(ctx, Some(&ticket));
        super::super::send_raw_to_character(ctx, guid, opcode, body);
    }
    if !viewing && action != "complete" {
        record_change(ctx);
    }
    result
}

#[test]
fn unassigning_an_escalated_ticket_returns_it_to_the_escalation_queue() {
    let mut state = Review::default();
    state.assign(1, false);
    assert_eq!(state.status, 1);
    state.unassign();
    assert_eq!((state.status, state.assigned_to), (0, 0));
    state.status = 2;
    state.assign(2, true);
    assert_eq!(state.status, 3);
    state.unassign();
    assert_eq!((state.status, state.assigned_to), (2, 0));
}
