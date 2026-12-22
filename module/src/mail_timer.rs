use lyracore_shared::mail::{MailSender, CHECK_MASK_COD_PAYMENT, CHECK_MASK_RETURNED};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, Timestamp};

use crate::mail::{game_mail, Mail};

const MICROS_PER_SEC: i64 = 1_000_000;

#[table(accessor = game_mail_timer, scheduled(fire_mail_timer))]
pub struct MailTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub mail_id: u64,
}

#[table(
    accessor = game_mail_arrival,
    name = "volatile_game_mail_arrival",
    index(accessor = by_recipient, btree(columns = [recipient_guid]))
)]
pub struct MailArrival {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub recipient_guid: u64,
    pub created_at: Timestamp,
}

// Keep read deadlines separate so existing Mail rows and queued Realm parcels keep their layout.
#[table(accessor = game_mail_read_deadline)]
pub struct MailReadDeadline {
    #[primary_key]
    pub mail_id: u64,
    pub expires: Timestamp,
}
crate::outside_table_catalog!(game_mail_read_deadline);

pub(crate) fn read_deadline(ctx: &ReducerContext, id: u64) -> Option<Timestamp> {
    ctx.db
        .game_mail_read_deadline()
        .mail_id()
        .find(id)
        .map(|row| row.expires)
}

pub(crate) fn clear_deadline(ctx: &ReducerContext, id: u64) {
    ctx.db.game_mail_read_deadline().mail_id().delete(id);
}

pub(crate) fn set_deadline(ctx: &ReducerContext, mail: &Mail, expires: Timestamp) {
    clear_deadline(ctx, mail.id);
    ctx.db.game_mail_read_deadline().insert(MailReadDeadline {
        mail_id: mail.id,
        expires,
    });
    arm_next(ctx, mail);
}

pub(crate) fn mark_read(ctx: &ReducerContext, mail: &Mail) {
    let now = crate::time::now_secs(ctx) as i64;
    let cap =
        Timestamp::from_micros_since_unix_epoch((now + 3 * 86_400).saturating_mul(MICROS_PER_SEC));
    if read_deadline(ctx, mail.id).is_none() {
        set_deadline(ctx, mail, cap.min(expires_at(mail)));
    }
}

pub(crate) fn expires_at(mail: &Mail) -> Timestamp {
    let secs = lyracore_shared::mail::expires_at_secs(
        mail.created_at
            .to_micros_since_unix_epoch()
            .div_euclid(MICROS_PER_SEC),
        mail.deliver_micros
            .saturating_add(MICROS_PER_SEC - 1)
            .div_euclid(MICROS_PER_SEC),
        mail.cod,
    );
    Timestamp::from_micros_since_unix_epoch(secs.saturating_mul(MICROS_PER_SEC))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Expiry {
    Return,
    Delete,
}

pub(crate) fn expiry_of(mail: &Mail) -> Expiry {
    let from_character = matches!(mail.sender(), MailSender::Character(guid) if guid != 0);
    let sent_back_before = mail.check_flags & (CHECK_MASK_RETURNED | CHECK_MASK_COD_PAYMENT) != 0;
    if from_character && !sent_back_before && !mail.snapshot().is_empty() {
        Expiry::Return
    } else {
        Expiry::Delete
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Firing {
    Rearm(Timestamp),
    Deliver { expires: Timestamp },
    Expire(Expiry),
}

// Only a firing armed at the delivery instant may emit the delivery notification.
fn firing(mail: &Mail, due: Timestamp, now: Timestamp, deadline: Option<Timestamp>) -> Firing {
    if !mail.is_delivered(now) {
        return Firing::Rearm(delivery(mail));
    }
    let expires = capped_expiry(mail, deadline);
    // ObjectMgr::ReturnOrDeleteOldMails selects expire_time < basetime in whole seconds.
    if now >= expires {
        let next_second = (expires
            .to_micros_since_unix_epoch()
            .div_euclid(MICROS_PER_SEC)
            + 1)
        .saturating_mul(MICROS_PER_SEC);
        let eligible = Timestamp::from_micros_since_unix_epoch(next_second);
        if now < eligible {
            return Firing::Rearm(eligible);
        }
        Firing::Expire(expiry_of(mail))
    } else if due.to_micros_since_unix_epoch() == mail.deliver_micros {
        Firing::Deliver { expires }
    } else {
        Firing::Rearm(expires)
    }
}

#[table(accessor = game_mail_sweep)]
pub struct MailSweep {
    #[primary_key]
    pub id: u8,
    pub last_check: u64,
    pub skipped: u32,
}
crate::outside_table_catalog!(game_mail_sweep);

fn sweep_due(last_check: u64, now: u64) -> bool {
    now.saturating_sub(last_check) > 30 * 60
}

// OldMailsReturner applies LIMIT before skipping online recipients. The
// offset resets only when a query returns no rows.
fn expiry_batch(
    mut expired: Vec<(Timestamp, u64)>,
    offset: u32,
    limit: u32,
    mut skip: impl FnMut(u64) -> bool,
) -> (Vec<u64>, u32) {
    expired.sort_unstable();
    let mut skipped = offset;
    let mut ids = Vec::new();
    if expired.len() <= offset as usize {
        return (ids, 0);
    }
    for (_, id) in expired
        .into_iter()
        .skip(offset as usize)
        .take(limit.max(1) as usize)
    {
        if skip(id) {
            skipped += 1;
        } else {
            ids.push(id);
        }
    }
    (ids, skipped)
}

pub(crate) fn return_old_mail(ctx: &ReducerContext, offset: u32, limit: u32) -> u32 {
    expire_batch(ctx, Some((offset, limit)))
}

// World.cpp:1740 and ObjectMgr.cpp:7029–7043 process the entire backlog
// before login. Session rows from a previous runtime cannot defer delivery.
pub(crate) fn recover_on_startup(ctx: &ReducerContext) {
    expire_batch(ctx, None);
    let sweeps = ctx.db.game_mail_sweep();
    sweeps.id().delete(0);
    sweeps.insert(MailSweep {
        id: 0,
        last_check: crate::time::now_secs(ctx),
        skipped: 0,
    });
}

fn expire_batch(ctx: &ReducerContext, periodic: Option<(u32, u32)>) -> u32 {
    let (offset, limit) = periodic.unwrap_or((0, u32::MAX));
    let now = crate::time::now(ctx);
    let mails = ctx.db.game_mail();
    let base = now.to_micros_since_unix_epoch().div_euclid(MICROS_PER_SEC);
    let expired = mails
        .iter()
        .filter(|mail| mail.is_delivered(now))
        .filter_map(|mail| {
            let expires = capped_expiry(&mail, read_deadline(ctx, mail.id));
            (expires
                .to_micros_since_unix_epoch()
                .div_euclid(MICROS_PER_SEC)
                < base)
                .then_some((expires, mail.id))
        })
        .collect();
    let (ids, skipped) = expiry_batch(expired, offset, limit, |id| {
        let mail = mails.id().find(id).expect("selected mail");
        (periodic.is_some() && crate::native::has_world_session(ctx, mail.recipient_guid))
            || crate::transfer::is_in_transit(ctx, mail.recipient_guid)
    });
    for id in ids {
        let mail = mails.id().find(id).expect("selected mail");
        match expiry_of(&mail) {
            Expiry::Return => crate::mail::send_back(ctx, mail, 0),
            Expiry::Delete => crate::mail::delete_mail(ctx, id),
        }
    }
    skipped
}

fn delivery(mail: &Mail) -> Timestamp {
    Timestamp::from_micros_since_unix_epoch(mail.deliver_micros)
}

pub(crate) fn capped_expiry(mail: &Mail, deadline: Option<Timestamp>) -> Timestamp {
    let expires = expires_at(mail);
    deadline.map_or(expires, |cap| cap.min(expires))
}

fn next_due(mail: &Mail, now: Timestamp, deadline: Option<Timestamp>) -> Timestamp {
    if mail.is_delivered(now) {
        capped_expiry(mail, deadline)
    } else {
        delivery(mail)
    }
}

pub(crate) fn start(ctx: &ReducerContext, mail: &Mail) {
    if mail.is_delivered(crate::time::now(ctx)) {
        arrive(ctx, mail.recipient_guid);
    }
    arm_next(ctx, mail);
}

pub(crate) fn arm_next(ctx: &ReducerContext, mail: &Mail) {
    arm(
        ctx,
        mail.id,
        next_due(mail, crate::time::now(ctx), read_deadline(ctx, mail.id)),
    );
}

pub(crate) fn resume(ctx: &ReducerContext, guid: u64) {
    if crate::transfer::is_in_transit(ctx, guid) {
        return;
    }
    for mail in ctx.db.game_mail().by_recipient().filter(guid) {
        start(ctx, &mail);
    }
}

pub(crate) fn stop(ctx: &ReducerContext, mail_id: u64) {
    ctx.db.game_mail_timer().mail_id().delete(mail_id);
}

// Fired rows remain until reducer return; delete before inserting the next unique mail_id.
fn arm(ctx: &ReducerContext, mail_id: u64, at: Timestamp) {
    let timers = ctx.db.game_mail_timer();
    timers.mail_id().delete(mail_id);
    timers.insert(MailTimer {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, at),
        mail_id,
    });
}

fn arrive(ctx: &ReducerContext, recipient_guid: u64) {
    ctx.db.game_mail_arrival().insert(MailArrival {
        id: 0,
        recipient_guid,
        created_at: crate::time::now(ctx),
    });
    crate::native::mail::arrived(ctx, recipient_guid);
}

// Stagger overdue timers so a repair cannot unleash the whole backlog in consecutive transactions.
const BACKLOG_SPACING_MICROS: i64 = 10_000;

fn spaced(dues: &[Timestamp], now: Timestamp) -> Vec<Timestamp> {
    let mut past_due = 0;
    dues.iter()
        .map(|&due| {
            if due > now {
                return due;
            }
            past_due += 1;
            Timestamp::from_micros_since_unix_epoch(
                now.to_micros_since_unix_epoch() + past_due * BACKLOG_SPACING_MICROS,
            )
        })
        .collect()
}

pub(crate) fn arm_missing(ctx: &ReducerContext) -> u64 {
    let timers = ctx.db.game_mail_timer();
    let untimed: Vec<Mail> = ctx
        .db
        .game_mail()
        .iter()
        .filter(|mail| timers.mail_id().find(mail.id).is_none())
        .collect();
    let dues: Vec<Timestamp> = untimed
        .iter()
        .map(|mail| next_due(mail, crate::time::now(ctx), read_deadline(ctx, mail.id)))
        .collect();
    for (mail, at) in untimed.iter().zip(spaced(&dues, crate::time::now(ctx))) {
        arm(ctx, mail.id, at);
    }
    untimed.len() as u64
}

#[reducer]
pub fn fire_mail_timer(ctx: &ReducerContext, timer: MailTimer) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".to_string());
    }
    fire(ctx, &timer);
    Ok(())
}

pub(crate) fn fire(ctx: &ReducerContext, timer: &MailTimer) {
    let armed = ctx.db.game_mail_timer().mail_id().find(timer.mail_id);
    if armed.is_some_and(|armed| armed.scheduled_id != timer.scheduled_id) {
        return;
    }
    let Some(mail) = ctx.db.game_mail().id().find(timer.mail_id) else {
        return;
    };
    if crate::transfer::is_in_transit(ctx, mail.recipient_guid) {
        arm(
            ctx,
            mail.id,
            crate::time::now(ctx) + spacetimedb::TimeDuration::from_micros(1_000_000),
        );
        return;
    }
    let due = match timer.scheduled_at {
        ScheduleAt::Time(at) => crate::time::scheduled_time(ctx, at),
        ScheduleAt::Interval(_) => crate::time::now(ctx),
    };
    let now = crate::time::now(ctx);
    let action = firing(&mail, due, now, read_deadline(ctx, mail.id));
    match action {
        Firing::Rearm(at) => arm(ctx, mail.id, at),
        Firing::Deliver { expires } => {
            arrive(ctx, mail.recipient_guid);
            arm(ctx, mail.id, expires);
        }
        // The shared sweep owns expiry, including letters already overdue at delivery.
        Firing::Expire(_) => stop(ctx, mail.id),
    }
}

pub(crate) fn sweep_expired(ctx: &ReducerContext) {
    crate::gc::reap_expired!(ctx, game_mail_arrival, crate::EVENT_TTL_MICROS);
    let state = ctx.db.game_mail_sweep();
    let now = crate::time::now_secs(ctx);
    let mut sweep = state.id().find(0).unwrap_or_else(|| {
        state.insert(MailSweep {
            id: 0,
            last_check: 0,
            skipped: 0,
        })
    });
    if sweep_due(sweep.last_check, now) {
        // The query and mutations run synchronously in this reducer transaction.
        let limit = crate::package_config::config_row(ctx, "mail", "Mail.ReturnedMail.PerTick")
            .and_then(|row| row.value.parse().ok())
            .unwrap_or(5);
        sweep.skipped = return_old_mail(ctx, sweep.skipped, limit);
        sweep.last_check = now;
        state.id().update(sweep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::mail::{CHECK_MASK_COPIED, CHECK_MASK_HAS_BODY};

    const DAY: i64 = 86_400 * MICROS_PER_SEC;
    const SENT: i64 = 1_000 * MICROS_PER_SEC;

    fn at(micros: i64) -> Timestamp {
        Timestamp::from_micros_since_unix_epoch(micros)
    }

    fn mail(sender: MailSender) -> Mail {
        let (sender_kind, sender_guid, sender_entry) = sender.columns();
        Mail {
            id: 1,
            recipient_guid: 7,
            sender_guid,
            subject: "Your sword".into(),
            body: String::new(),
            item_entry: 0,
            item_stack_count: 0,
            item_durability: 0,
            item_enchant_id: 0,
            item_soulbound: false,
            money: 0,
            cod: 0,
            was_read: false,
            created_at: at(SENT),
            random_property_id: 0,
            sender_kind,
            sender_entry,
            check_flags: CHECK_MASK_COPIED,
            mail_template_id: 0,
            deliver_micros: 0,
            item_text_id: 0,
        }
    }

    fn with_item(sender: MailSender) -> Mail {
        Mail {
            item_entry: 509_0070,
            item_stack_count: 1,
            ..mail(sender)
        }
    }

    #[test]
    fn a_characters_mail_with_an_item_goes_back_at_expiry() {
        assert_eq!(
            expiry_of(&with_item(MailSender::Character(9))),
            Expiry::Return
        );
        let with_body = Mail {
            check_flags: CHECK_MASK_HAS_BODY,
            money: 100,
            ..with_item(MailSender::Character(9))
        };
        assert_eq!(
            expiry_of(&with_body),
            Expiry::Return,
            "copper beside an item travels back with it"
        );
    }

    #[test]
    fn returned_mail_cod_payments_and_other_senders_are_deleted_even_with_an_item() {
        let returned = Mail {
            check_flags: CHECK_MASK_RETURNED,
            ..with_item(MailSender::Character(9))
        };
        let cod_payment = Mail {
            check_flags: CHECK_MASK_COD_PAYMENT,
            ..with_item(MailSender::Character(9))
        };
        for (mail, what) in [
            (returned, "a Returned Mail"),
            (cod_payment, "a COD payment"),
            (with_item(MailSender::AuctionHouse(7)), "an Auction mail"),
            (with_item(MailSender::Creature(11_811)), "a Creature mail"),
            (
                with_item(MailSender::Gameobject(176_582)),
                "a Gameobject mail",
            ),
            (with_item(MailSender::Character(0)), "a mail from guid 0"),
        ] {
            assert_eq!(
                expiry_of(&mail),
                Expiry::Delete,
                "{what} (cmangos ObjectMgr.cpp:6205-6210)"
            );
        }
    }

    #[test]
    fn money_only_and_text_only_mail_is_deleted_with_its_copper() {
        let money_only = Mail {
            money: 100,
            ..mail(MailSender::Character(9))
        };
        assert_eq!(expiry_of(&money_only), Expiry::Delete);
        let text_only = Mail {
            body: "meet me at the gate".into(),
            check_flags: CHECK_MASK_HAS_BODY,
            ..mail(MailSender::Character(9))
        };
        assert_eq!(
            expiry_of(&text_only),
            Expiry::Delete,
            "cmangos ObjectMgr.cpp:6188,6232 returns only a mail with items"
        );
    }

    #[test]
    fn a_mail_expires_thirty_days_after_it_arrives_and_three_with_a_price() {
        let plain = with_item(MailSender::Character(9));
        let priced = Mail {
            cod: 250,
            ..with_item(MailSender::Character(9))
        };
        assert_eq!(expires_at(&plain), at(SENT + 30 * DAY));
        assert_eq!(expires_at(&priced), at(SENT + 3 * DAY));
        let delayed = Mail {
            deliver_micros: SENT + DAY,
            ..plain
        };
        assert_eq!(
            expires_at(&delayed),
            at(SENT + DAY + 30 * DAY),
            "the clock starts at delivery"
        );
    }

    #[test]
    fn the_expiry_instant_rounds_as_the_list_countdown_does() {
        let mid_second = Mail {
            created_at: at(SENT + 400_000),
            deliver_micros: SENT + 400_000,
            ..mail(MailSender::Character(9))
        };
        assert_eq!(
            expires_at(&mid_second),
            at(SENT + MICROS_PER_SEC + 30 * DAY),
            "the mail list rounds a delivery up to the next second"
        );
    }

    #[test]
    fn a_read_deadline_survives_rearming_and_cannot_extend_a_letter() {
        let mail = with_item(MailSender::Character(9));
        let cap = at(SENT + 4 * DAY);
        assert_eq!(next_due(&mail, at(SENT + DAY), Some(cap)), cap);
        assert_eq!(
            firing(&mail, cap, at(SENT + 4 * DAY + MICROS_PER_SEC), Some(cap)),
            Firing::Expire(Expiry::Return)
        );
        assert_eq!(
            capped_expiry(&mail, Some(at(SENT + 31 * DAY))),
            at(SENT + 30 * DAY)
        );
    }

    #[test]
    fn a_firing_before_the_end_of_life_waits_and_a_late_firing_expires() {
        let m = with_item(MailSender::Character(9));
        let end = SENT + 30 * DAY;
        assert_eq!(
            firing(&m, at(end), at(end + DAY), None),
            Firing::Expire(Expiry::Return),
            "a late firing still expires the mail"
        );
        assert_eq!(
            firing(&m, at(SENT + 3 * DAY), at(SENT + 3 * DAY), None),
            Firing::Rearm(at(end)),
            "an early timer without a deadline waits for normal expiry"
        );
    }

    #[test]
    fn mail_expires_only_after_the_entire_expiry_second() {
        let end = SENT + 30 * DAY;
        let next = at(end + MICROS_PER_SEC);
        for letter in [
            mail(MailSender::Character(9)),
            with_item(MailSender::Character(9)),
        ] {
            for now in [at(end), at(end + MICROS_PER_SEC - 1)] {
                assert_eq!(firing(&letter, at(end), now, None), Firing::Rearm(next));
            }
            assert_eq!(
                firing(&letter, next, next, None),
                Firing::Expire(expiry_of(&letter))
            );
        }
    }

    #[test]
    fn online_recipients_keep_expired_letters_until_a_pass_after_logout() {
        let (ids, offset) = expiry_batch(vec![(at(1), 1), (at(2), 2)], 0, 1, |_| true);
        assert!(ids.is_empty());
        assert_eq!(offset, 1);
        assert_eq!(
            expiry_batch(vec![(at(1), 1)], offset, 1, |_| false),
            (vec![], 0)
        );
        assert_eq!(
            expiry_batch(vec![(at(1), 1)], 0, 1, |_| false),
            (vec![1], 0)
        );
    }

    #[test]
    fn the_shared_mail_sweep_waits_over_thirty_minutes_and_limits_oldest_first() {
        assert!(!sweep_due(100, 1900));
        assert!(sweep_due(100, 1901));
        let expired = (1..=7).map(|id| (at(8 - id), id as u64)).collect();
        assert_eq!(
            expiry_batch(expired, 0, 5, |_| false),
            (vec![7, 6, 5, 4, 3], 0)
        );
    }

    #[test]
    fn a_mail_delivered_later_announces_itself_at_delivery_and_not_before() {
        let deliver = SENT + 3_600 * MICROS_PER_SEC;
        let delayed = Mail {
            deliver_micros: deliver,
            ..with_item(MailSender::Character(9))
        };
        assert_eq!(
            firing(&delayed, at(deliver - 1), at(deliver - 1), None),
            Firing::Rearm(at(deliver)),
        );
        assert_eq!(
            firing(&delayed, at(deliver), at(deliver), None),
            Firing::Deliver {
                expires: at(deliver + 30 * DAY)
            }
        );
        assert_eq!(
            firing(
                &delayed,
                at(deliver),
                at(deliver + 5 * MICROS_PER_SEC),
                None
            ),
            Firing::Deliver {
                expires: at(deliver + 30 * DAY)
            },
            "a late delivery firing still delivers"
        );
    }

    #[test]
    fn an_undelivered_mail_never_expires_early() {
        let delayed = Mail {
            deliver_micros: SENT + 40 * DAY,
            ..with_item(MailSender::Character(9))
        };
        let now = at(SENT + 31 * DAY);
        assert_eq!(
            firing(&delayed, now, now, None),
            Firing::Rearm(at(SENT + 40 * DAY)),
            "a mail created 31 days ago that arrives on day 40 waits for its delivery"
        );
    }

    #[test]
    fn a_new_mail_arms_at_delivery_when_it_is_not_delivered_yet_else_at_expiry() {
        let now = at(SENT);
        assert_eq!(
            next_due(&with_item(MailSender::Character(9)), now, None),
            at(SENT + 30 * DAY)
        );
        let delayed = Mail {
            deliver_micros: SENT + 3_600 * MICROS_PER_SEC,
            ..with_item(MailSender::Character(9))
        };
        assert_eq!(
            next_due(&delayed, now, None),
            at(SENT + 3_600 * MICROS_PER_SEC)
        );
    }

    #[test]
    fn a_repair_pass_spaces_past_due_timers_10_ms_apart_and_keeps_future_ones() {
        let now_micros = SENT + 40 * DAY;
        let now = at(now_micros);
        assert_eq!(
            spaced(
                &[at(SENT + 30 * DAY), at(SENT + 50 * DAY), now, at(SENT)],
                now
            ),
            [
                at(now_micros + 10_000),
                at(SENT + 50 * DAY),
                at(now_micros + 20_000),
                at(now_micros + 30_000),
            ]
        );
    }

    #[test]
    fn a_mail_returned_at_expiry_lives_thirty_days_from_the_return() {
        let priced = Mail {
            cod: 250,
            ..with_item(MailSender::Character(9))
        };
        let returned_at = at(SENT + 3 * DAY + 5 * MICROS_PER_SEC);
        let back = crate::mail::returned(priced, returned_at);
        assert_eq!(back.cod, 0);
        assert_eq!(
            expires_at(&back),
            at(SENT + 3 * DAY + 5 * MICROS_PER_SEC + 30 * DAY),
            "cmangos ObjectMgr.cpp:6214-6215: expire_time = now + 30 days"
        );
    }
}
