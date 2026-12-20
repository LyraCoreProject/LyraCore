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

// Substitute only the placeholders from the server template. A staff note can
// itself contain a percent sign or a printf directive.
fn render(template: &str, values: &[&str]) -> String {
    let mut args = values.iter();
    let mut chars = template.chars().peekable();
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            match chars.peek() {
                Some('%') => {
                    chars.next();
                }
                Some('s' | 'u' | 'd' | 'i') => {
                    chars.next();
                    if let Some(value) = args.next() {
                        out.push_str(value);
                    }
                    continue;
                }
                _ => {}
            }
        }
        out.push(ch);
    }
    out
}

fn text(ctx: &ReducerContext, viewer: u64, id: u32, fallback: &str, values: &[&str]) -> String {
    let template = super::super::locale::system(ctx, viewer, id);
    render(
        if template.is_empty() {
            fallback
        } else {
            &template
        },
        values,
    )
}

fn name(ctx: &ReducerContext, guid: u64) -> String {
    crate::helpers::character_by_guid(ctx, guid).map_or_else(|| guid.to_string(), |c| c.name)
}

fn heading(ctx: &ReducerContext, gm: u64, ticket: &GmTicket) -> String {
    let mut line = text(ctx, gm, 2017, "#%u ", &[&ticket.ticket_number.to_string()]);
    line += &text(ctx, gm, 2018, "%s ", &[&name(ctx, ticket.character_guid)]);
    line
}

fn report(ctx: &ReducerContext, gm: u64, header: u32, mut rows: Vec<GmTicket>) -> String {
    rows.sort_unstable_by_key(|t| t.ticket_number);
    let title = match header {
        2010 => "Online tickets",
        2011 => "Closed tickets",
        2026 => "Escalated tickets",
        _ => "Open tickets",
    };
    let mut result = text(ctx, gm, header, title, &[]);
    for ticket in rows {
        result.push('\n');
        result += &heading(ctx, gm, &ticket);
        result += &text(ctx, gm, 2022, "%s", &[&ticket.message]);
    }
    result
}

fn announce(ctx: &ReducerContext, gm: u64, ticket: &GmTicket, parts: &[(u32, &str, &[&str])]) {
    let mut line = heading(ctx, gm, ticket);
    for &(id, fallback, args) in parts {
        line += &text(ctx, gm, id, fallback, args);
    }
    broadcast(ctx, |_| line.clone());
}

#[test]
fn ticket_command_translations_do_not_reinterpret_staff_notes() {
    assert_eq!(
        render("Ticket %u (100%%) %s: %s", &["12", "Ada", "%s %d"]),
        "Ticket 12 (100%) Ada: %s %d"
    );
    assert_eq!(render("Numéro %d", &["83"]), "Numéro 83");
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

fn reconcile(queue: &mut GmTicketSystem, number: u32, changed: u64) -> bool {
    let previous = (queue.next_number, queue.last_change_micros);
    if queue.next_number != 0 {
        queue.next_number = queue.next_number.max(u64::from(number) + 1);
    }
    queue.last_change_micros = queue.last_change_micros.max(changed);
    previous != (queue.next_number, queue.last_change_micros)
}

#[test]
fn reloading_a_ticket_never_rewinds_the_queue_or_reuses_an_imported_number() {
    let mut queue = GmTicketSystem {
        id: 0,
        enabled: true,
        min_level: 0,
        admin_security: 7,
        next_number: 0,
        last_change_micros: 50,
    };
    assert!(!reconcile(&mut queue, 8, 20));
    assert_eq!(queue.next_number, 0);
    queue.next_number = 2;
    assert!(reconcile(&mut queue, 8, 90));
    assert!(!reconcile(&mut queue, 8, 90));
    assert!(!reconcile(&mut queue, 3, 20));
    assert_eq!((queue.take_number(), queue.last_change_micros), (9, 90));
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep ticket subcommand parsing and dispatch in one command table"
)]
pub(in crate::native) fn command(ctx: &ReducerContext, gm: u64, level: u8, args: &str) -> String {
    if level < 2 {
        return "This command is not available to you.".into();
    }
    let message = |id, fallback: &str| text(ctx, gm, id, fallback, &[]);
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
        "reload" => {
            // The command normally queues a DB read to refresh the GM's in-memory
            // copy. Here every lookup already reads the authoritative ticket row.
            let Ok(number) = args.parse::<u32>() else {
                return message(2005, "Ticket not found.");
            };
            // Refresh the derived queue metadata too, including numbers inserted
            // outside the allocator after a queue reset.
            if let Some(ticket) = tickets
                .iter()
                .find(|row| row.ticket_number == u64::from(number))
            {
                let mut queue = system(ctx);
                let changed = ticket.created_at_micros.max(ticket.modified_at_micros);
                if reconcile(&mut queue, number, changed) {
                    save_system(ctx, queue);
                    queue::publish(ctx);
                }
            }
            return format!("Ticket #{number} added to reload list.");
        }
        "notify" => {
            let Some(player) = crate::helpers::character_by_guid(ctx, gm) else {
                return "No Character.".into();
            };
            let enabled = match args {
                "on" => true,
                "off" => false,
                _ => return message(259, "Use on or off."),
            };
            let listeners = ctx.db.game_gm_ticket_listener();
            listeners.character_guid().delete(gm);
            if enabled {
                listeners.insert(GmTicketListener {
                    character_guid: gm,
                    account_id: player.account_id,
                });
            }
            return if enabled {
                message(2049, "Ticket notifications on.")
            } else {
                message(2050, "Ticket notifications off.")
            };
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
            return text(
                ctx,
                gm,
                2051,
                "Ticket counter set to %u.",
                &[&number.to_string()],
            );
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
        "closedlist" => return report(ctx, gm, 2011, closed.iter().map(|c| c.ticket).collect()),
        "list" | "onlinelist" | "escalatedlist" => {
            if lower == "escalatedlist" && level < SEC_GAMEMASTER {
                return "This command is not available to you.".into();
            }
            let filter = category(args);
            return report(
                ctx,
                gm,
                match lower.as_str() {
                    "onlinelist" => 2010,
                    "escalatedlist" => 2026,
                    _ => 2009,
                },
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
                return if tickets
                    .iter()
                    .any(|t| Some(t.ticket_number) == args.parse().ok())
                {
                    message(2006, "Close the ticket first.")
                } else {
                    message(2005, "Ticket not found.")
                };
            };
            announce(
                ctx,
                gm,
                &row.ticket,
                &[(2004, "Deleted by %s", &[&name(ctx, gm)])],
            );
            closed.id().delete(row.id);
            record_change(ctx);
            return String::new();
        }
        "togglesystem" if level >= 6 => {
            let mut settings = system(ctx);
            settings.enabled = !settings.enabled;
            let enabled = settings.enabled;
            queue::configure(ctx, enabled, settings.min_level);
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
            queue::publish(ctx);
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
    if ticket.as_ref().is_some_and(|t| t.answer.is_some()) {
        return message(2043, "Ticket already archived.");
    }
    let Some(ticket) = ticket else {
        return message(2005, "Ticket not found.");
    };
    let guid = ticket.character_guid;
    let mut review = get(ctx, guid);
    let number = ticket.ticket_number;
    let other = review.assigned_to != 0 && review.assigned_to != gm;
    let viewing = matches!(action, "view" | "viewid" | "viewname");
    if other && !viewing && action != "unassign" && !(action == "complete" && body.is_empty()) {
        return if action == "close" {
            text(
                ctx,
                gm,
                2016,
                "Cannot close ticket %u.",
                &[&number.to_string()],
            )
        } else {
            text(
                ctx,
                gm,
                2007,
                "Ticket %u is assigned to another GM.",
                &[&number.to_string(), body],
            )
        };
    }
    if action == "close" {
        announce(
            ctx,
            gm,
            &ticket,
            &[(2003, "Closed by %s", &[&name(ctx, gm)])],
        );
        archive(ctx, ticket, TicketCloser::Player(gm));
        record_change(ctx);
        let (opcode, body) = codec::build_gm_ticket_result(GmTicketResult::Deleted);
        super::super::send_raw_to_character(ctx, guid, opcode, body);
        return String::new();
    }
    let result = match action {
        "view" | "viewid" | "viewname" => {
            review.viewed = true;
            let mut line = heading(ctx, gm, &ticket);
            if review.assigned_to != 0 {
                line += &text(
                    ctx,
                    gm,
                    2020,
                    "Assigned to %s ",
                    &[&name(ctx, review.assigned_to)],
                );
            }
            line += &text(ctx, gm, 2022, "%s", &[&ticket.message]);
            if !review.comment.is_empty() {
                line += &text(ctx, gm, 2023, "\n%s", &[&review.comment]);
            }
            if !review.response.is_empty() {
                line += &text(ctx, gm, 2029, "\n%s", &[&review.response]);
            }
            line
        }
        "assign" => {
            let target = if body.is_empty() {
                crate::helpers::character_by_guid(ctx, gm)
            } else {
                crate::helpers::character_by_name(ctx, body)
            };
            let Some(target) = target else {
                return message(330, "Unknown character.");
            };
            let security = crate::auth::gm_level(ctx, target.account_id);
            if security < 2 || review.assigned_to == target.guid {
                return text(
                    ctx,
                    gm,
                    2013,
                    "Cannot assign ticket %u.",
                    &[&number.to_string()],
                );
            }
            review.assign(target.guid, security == system(ctx).admin_security);
            announce(
                ctx,
                gm,
                &ticket,
                &[(2020, "Assigned to %s", &[&target.name])],
            );
            String::new()
        }
        "unassign" => {
            if review.assigned_to == 0 {
                return text(
                    ctx,
                    gm,
                    2014,
                    "Ticket %u is not assigned.",
                    &[&number.to_string()],
                );
            }
            if crate::helpers::character_by_guid(ctx, review.assigned_to)
                .is_some_and(|c| crate::auth::gm_level(ctx, c.account_id) > level)
            {
                return message(2015, "Cannot unassign this ticket.");
            }
            announce(
                ctx,
                gm,
                &ticket,
                &[
                    (2020, "Assigned to %s ", &[&name(ctx, review.assigned_to)]),
                    (2021, "Unassigned by %s", &[&name(ctx, gm)]),
                ],
            );
            review.unassign();
            String::new()
        }
        "escalate" if review.status == 0 => {
            review.status = 2;
            text(
                ctx,
                gm,
                2045,
                "Escalated ticket %u.",
                &[&number.to_string()],
            )
        }
        "escalate" => return message(2044, "Ticket already assigned."),
        "comment" if !body.is_empty() => {
            review.comment = body.into();
            announce(
                ctx,
                gm,
                &ticket,
                &[(2024, "Comment by %s: %s", &[&name(ctx, gm), body])],
            );
            String::new()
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
            String::new()
        }
        "reset" if level >= SEC_GAMEMASTER => {
            review.response.clear();
            text(
                ctx,
                gm,
                2042,
                "Response cleared for %s",
                &[&heading(ctx, gm, &ticket)],
            )
        }
        _ => return "Invalid ticket command.".into(),
    };
    let reviews = ctx.db.game_gm_ticket_review();
    reviews.character_guid().delete(guid);
    let review = reviews.insert(review);
    if action == "complete" {
        announce(
            ctx,
            gm,
            &ticket,
            &[(2030, "Completed by %s", &[&name(ctx, gm)])],
        );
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
