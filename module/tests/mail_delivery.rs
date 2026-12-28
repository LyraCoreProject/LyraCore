mod support;

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use lyracore_shared::mail::NOT_YOUR_MAIL;
use support::{actor, Standalone};

const TESTER: &str = "1";
const FRIEND: &str = "5090075";
const PURSE: u64 = 1_000;
const BLADE: &str = "5090050";
const JERKY: &str = "5090052";
const HOUR_MICROS: i64 = 3_600 * 1_000_000;

fn now_micros() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is past 1970")
        .as_micros() as i64
}

fn quoted(text: &str) -> String {
    format!("\"{text}\"")
}

fn letter(standalone: &Standalone, recipient: &str, subject: &str) -> BTreeMap<String, String> {
    let rows: Vec<_> = standalone
        .query_rows(&format!(
            "SELECT id, recipient_guid, sender_guid, item_entry, money, cod, check_flags, deliver_micros \
             FROM game_mail WHERE subject = '{subject}'"
        ))
        .into_iter()
        .filter(|row| row["recipient_guid"] == recipient)
        .collect();
    assert_eq!(rows.len(), 1, "{recipient} holds one {subject}: {rows:?}");
    rows.into_iter().next().expect("one row")
}

fn deliver_micros(row: &BTreeMap<String, String>) -> i64 {
    row["deliver_micros"].parse().expect("a delivery instant")
}

fn blades(standalone: &Standalone) -> Vec<String> {
    standalone
        .query_rows(&format!(
            "SELECT guid, entry FROM game_item_instance WHERE owner_guid = {TESTER}"
        ))
        .into_iter()
        .filter(|row| row["entry"] == BLADE)
        .map(|row| row["guid"].clone())
        .collect()
}

fn tester_with_purse(test_name: &str) -> Standalone {
    let mut standalone = Standalone::start(test_name);
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("install_guid_range", &["0"]);
    standalone.assert_call("debug_spawn_player_entity", &[TESTER]);
    standalone.assert_call("debug_set_money", &[TESTER, &PURSE.to_string()]);
    standalone
}

fn assert_take_refused(standalone: &Standalone, recipient: &str, mail_id: &str) {
    let output = standalone.call("realm_mail_take_item", &[recipient, mail_id]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !output.status.success() && text.contains(NOT_YOUR_MAIL),
        "an undelivered item cannot be taken: {text}"
    );
    let attached = standalone.query_rows(&format!(
        "SELECT item_entry FROM game_mail WHERE id = {mail_id}"
    ));
    assert_eq!(attached[0]["item_entry"], BLADE, "the item stays attached");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn valuables_wait_an_hour_on_send_and_only_cross_account_items_wait_on_return() {
    let standalone = tester_with_purse("mail-delivery-send");
    let tester = actor(TESTER);
    let friend = actor(FRIEND);
    support::refused(
        &standalone,
        "realm_mail_send",
        &[&tester, TESTER, "\"Self\"", "\"\"", "0", "0", "0", "true"],
        "mail: cannot send to self",
    );
    let owned = blades(&standalone);
    for _ in 0..3 {
        standalone.assert_call("debug_grant_item", &[TESTER, BLADE, "1"]);
    }
    let swords: Vec<String> = blades(&standalone)
        .into_iter()
        .filter(|guid| !owned.contains(guid))
        .collect();
    assert_eq!(swords.len(), 3, "{swords:?}");

    let send = |subject: &str, money: &str, item: &str, same_account: &str| {
        let from = now_micros();
        standalone.assert_call(
            "realm_mail_send",
            &[
                &tester,
                FRIEND,
                &quoted(subject),
                "\"\"",
                money,
                "0",
                item,
                same_account,
            ],
        );
        (from, now_micros(), letter(&standalone, FRIEND, subject))
    };

    let delayed = |subject: &str, money: &str, item: &str, same_account: &str| {
        let (from, by, row) = send(subject, money, item, same_account);
        assert!(
            (from + HOUR_MICROS..=by + HOUR_MICROS).contains(&deliver_micros(&row)),
            "{subject}: {row:?}"
        );
        row
    };
    let waits = delayed("delivery: item", "0", &swords[0], "false");
    assert_take_refused(&standalone, &friend, &waits["id"]);
    support::refused(
        &standalone,
        "realm_mail_mark_read",
        &[&tester, &waits["id"]],
        NOT_YOUR_MAIL,
    );
    standalone.assert_call("realm_mail_mark_read", &[&friend, &waits["id"]]);
    let pending = standalone.query_rows(&format!(
        "SELECT was_read FROM game_mail WHERE id = {}",
        waits["id"]
    ));
    assert_eq!(pending[0]["was_read"], "true");
    assert_eq!(
        standalone
            .query_rows(&format!(
                "SELECT expires FROM game_mail_read_deadline WHERE mail_id = {}",
                waits["id"]
            ))
            .len(),
        1
    );
    assert_take_refused(&standalone, &friend, &waits["id"]);
    let alt = delayed("delivery: alt", "0", &swords[1], "true");
    assert_take_refused(&standalone, &friend, &alt["id"]);
    let copper = delayed("delivery: copper", "100", "0", "false");
    support::refused(
        &standalone,
        "realm_mail_take_money",
        &[&friend, &copper["id"]],
        NOT_YOUR_MAIL,
    );
    delayed("delivery: alt copper", "100", "0", "true");
    let kept = delayed("delivery: kept", "0", &swords[2], "true");
    let (_, _, text) = send("delivery: text", "0", "0", "false");
    assert_eq!(deliver_micros(&text), 0);

    for row in [&alt, &kept] {
        standalone.assert_sql(&format!(
            "UPDATE game_mail SET deliver_micros = 0 WHERE id = {}",
            row["id"]
        ));
    }
    let from = now_micros();
    standalone.assert_call("realm_mail_return", &[&friend, &alt["id"], "false"]);
    let by = now_micros();
    let back = letter(&standalone, TESTER, "delivery: alt");
    assert!(
        (from + HOUR_MICROS..=by + HOUR_MICROS).contains(&deliver_micros(&back)),
        "an item returned to another Account waits an hour (cmangos Mail.cpp:241-261): {back:?}"
    );
    assert_take_refused(&standalone, &tester, &back["id"]);

    let from = now_micros();
    standalone.assert_call("realm_mail_return", &[&friend, &kept["id"], "true"]);
    let by = now_micros();
    let back = letter(&standalone, TESTER, "delivery: kept");
    assert!(
        (from..=by).contains(&deliver_micros(&back)),
        "an item returned to an alt arrives at once: {back:?}"
    );
    standalone.assert_call("realm_mail_take_item", &[&tester, &back["id"]]);
    assert!(blades(&standalone).contains(&swords[2]));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn taking_money_respects_the_cap_and_an_empty_letter_succeeds() {
    let shard = tester_with_purse("mail-money-cap");
    shard.assert_call(
        "debug_seed_mail",
        &[TESTER, FRIEND, "\"Copper\"", "\"\"", "1"],
    );
    let row = letter(&shard, TESTER, "Copper");
    let tester = actor(TESTER);
    let args = [tester.as_str(), row["id"].as_str()];
    shard.assert_call("debug_set_money", &[TESTER, "2147483646"]);
    support::refused(
        &shard,
        "realm_mail_take_money",
        &args,
        "mail: money cap exceeded",
    );
    assert_eq!(letter(&shard, TESTER, "Copper")["money"], "1");
    shard.assert_call("debug_set_money", &[TESTER, "2147483645"]);
    for _ in 0..2 {
        shard.assert_call("realm_mail_take_money", &args);
        assert_eq!(letter(&shard, TESTER, "Copper")["money"], "0");
        assert_eq!(
            shard.query_rows("SELECT money FROM game_world_entity WHERE guid = 1")[0]["money"],
            "2147483646"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_the_recipient_can_return_a_delivered_item_again() {
    let shard = tester_with_purse("mail-return-again");
    let account = provision(&shard, "POSTERS");
    let sender = create(&shard, &account, "Poster");
    let recipient = create(&shard, &account, "Reader");
    seed_with_item(&shard, [&recipient, &sender, "Again"], 0, "");
    let sent = letter(&shard, &recipient, "Again");
    shard.assert_call(
        "realm_mail_return",
        &[&actor(&recipient), &sent["id"], "true"],
    );
    let back = letter(&shard, &sender, "Again");
    assert_eq!(back["check_flags"], "2");

    shard.assert_call("operator_delete_oldest_mail", &[&sender, "1", "true"]);
    assert!(!shard
        .call(
            "realm_mail_return",
            &[&actor(&recipient), &back["id"], "true"]
        )
        .status
        .success());
    shard.assert_call("realm_mail_return", &[&actor(&sender), &back["id"], "true"]);
    let again = letter(&shard, &recipient, "Again");
    assert_ne!(sent["id"], back["id"]);
    assert_ne!(back["id"], again["id"]);
    // HandleMailDelete acknowledges a missing ID. The returned item stays in its new letter.
    shard.assert_call("realm_mail_delete", &[&actor(&recipient), &sent["id"]]);
    assert!(shard
        .query_rows(&format!(
            "SELECT id FROM game_mail WHERE id = {}",
            sent["id"]
        ))
        .is_empty());
    assert_eq!(letter(&shard, &recipient, "Again"), again);
    assert_eq!(again["sender_guid"], sender);
    assert_eq!(again["check_flags"], "2");
    assert_eq!(again["item_entry"], BLADE);
}

fn provision(standalone: &Standalone, username: &str) -> String {
    let credentials = serde_json::to_string(&vec![0u8; 32]).expect("credentials");
    standalone.assert_call(
        "provision_account",
        &[&quoted(username), &credentials, &credentials],
    );
    standalone.query_rows(&format!(
        "SELECT id FROM game_account WHERE username = '{username}'"
    ))[0]["id"]
        .clone()
}

fn create(standalone: &Standalone, account: &str, name: &str) -> String {
    standalone.assert_call(
        "create_character",
        &[
            account,
            &quoted(name),
            "1",
            "1",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    standalone.query_rows(&format!(
        "SELECT guid FROM game_character WHERE name = '{name}'"
    ))[0]["guid"]
        .clone()
}

fn seed_with_item(
    standalone: &Standalone,
    [recipient, sender, subject]: [&str; 3],
    cod: u32,
    columns: &str,
) {
    standalone.assert_call(
        "debug_seed_mail",
        &[recipient, sender, &quoted(subject), "\"\"", "0"],
    );
    let id = letter(standalone, recipient, subject)["id"].clone();
    standalone.assert_sql(&format!(
        "UPDATE game_mail SET item_entry = {BLADE}, item_stack_count = 1, cod = {cod}{columns} \
         WHERE id = {id}"
    ));
}

fn item_text(standalone: &Standalone, id: u32) -> Vec<BTreeMap<String, String>> {
    standalone.query_rows(&format!(
        "SELECT letters FROM game_item_text WHERE id = {id}"
    ))
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn deleting_a_character_returns_only_its_priced_item_mail_from_characters() {
    const NO_CHARACTER: &str = "5090999";
    const KEPT_TEXT: u32 = 5_090_001;
    const DROPPED_TEXT: u32 = 5_090_002;
    let standalone = tester_with_purse("mail-delivery-deleted-recipient");
    let account = provision(&standalone, "DOOMED");
    let doomed = create(&standalone, &account, "Doomed");
    let alt = create(&standalone, &account, "Doomedalt");
    for id in [KEPT_TEXT, DROPPED_TEXT] {
        standalone.insert_row(
            "game_item_text",
            &[("id", &id), ("text", &"a note"), ("letters", &1u32)],
        );
    }

    let owned = blades(&standalone);
    standalone.assert_call("debug_grant_item", &[TESTER, BLADE, "1"]);
    let sword = blades(&standalone)
        .into_iter()
        .find(|guid| !owned.contains(guid))
        .expect("the granted Blade");
    standalone.assert_call(
        "realm_mail_send",
        &[
            &actor(TESTER),
            &doomed,
            "\"priced\"",
            "\"\"",
            "40",
            "250",
            &sword,
            "false",
        ],
    );
    let kept_text = format!(", item_text_id = {KEPT_TEXT}");
    seed_with_item(&standalone, [&doomed, &alt, "from alt"], 250, &kept_text);
    seed_with_item(&standalone, [&doomed, NO_CHARACTER, "sender gone"], 250, "");
    let from_a_creature = ", sender_kind = 3";
    seed_with_item(
        &standalone,
        [&doomed, TESTER, "creature"],
        250,
        from_a_creature,
    );
    let dropped_text = format!(", item_text_id = {DROPPED_TEXT}");
    seed_with_item(&standalone, [&doomed, TESTER, "gift"], 0, &dropped_text);
    standalone.assert_call(
        "debug_seed_mail",
        &[&doomed, TESTER, "\"copper\"", "\"\"", "100"],
    );

    let from = now_micros();
    standalone.assert_call("delete_character", &[&account, &actor(&doomed)]);
    let by = now_micros();

    let mut left: Vec<String> = standalone
        .query_rows("SELECT subject FROM game_mail")
        .into_iter()
        .map(|row| row["subject"].clone())
        .collect();
    left.sort();
    assert_eq!(left, ["from alt", "priced"]);

    let priced = letter(&standalone, TESTER, "priced");
    assert_eq!(
        [
            &priced["sender_guid"],
            &priced["money"],
            &priced["cod"],
            &priced["check_flags"],
        ],
        [doomed.as_str(), "40", "0", "2"],
        "a Returned Mail with its copper and no price: {priced:?}"
    );
    assert!(
        (from + HOUR_MICROS..=by + HOUR_MICROS).contains(&deliver_micros(&priced)),
        "an item returned to another Account waits an hour: {priced:?}"
    );
    let from_alt = letter(&standalone, &alt, "from alt");
    assert!(
        (from..=by).contains(&deliver_micros(&from_alt)),
        "an item returned to an alt arrives at once: {from_alt:?}"
    );
    for id in [&priced["id"], &from_alt["id"]] {
        let item = standalone.query_rows(&format!(
            "SELECT item_entry, item_stack_count FROM game_mail WHERE id = {id}"
        ));
        assert_eq!(
            [&item[0]["item_entry"], &item[0]["item_stack_count"]],
            [BLADE, "1"],
        );
    }
    assert_eq!(item_text(&standalone, KEPT_TEXT)[0]["letters"], "1");
    assert!(item_text(&standalone, DROPPED_TEXT).is_empty());
    let mut timed: Vec<String> = standalone
        .query_rows("SELECT mail_id FROM game_mail_timer")
        .into_iter()
        .map(|row| row["mail_id"].clone())
        .collect();
    timed.sort();
    let mut returned = [priced["id"].clone(), from_alt["id"].clone()];
    returned.sort();
    assert_eq!(timed, returned, "a deleted Mail keeps no Mail Timer");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn taking_an_item_tops_up_a_partial_stack_when_no_slot_is_empty() {
    let standalone = tester_with_purse("mail-take-tops-up");
    standalone.assert_sql(&format!(
        "DELETE FROM game_item_instance WHERE owner_guid = {TESTER}"
    ));
    standalone.assert_call("debug_grant_item", &[TESTER, BLADE, "15"]);
    standalone.assert_call("debug_grant_item", &[TESTER, JERKY, "12"]);
    standalone.assert_call(
        "debug_seed_mail",
        &[TESTER, FRIEND, "\"jerky\"", "\"\"", "0"],
    );
    let id = letter(&standalone, TESTER, "jerky")["id"].clone();
    standalone.assert_sql(&format!(
        "UPDATE game_mail SET item_entry = {JERKY}, item_stack_count = 5 WHERE id = {id}"
    ));

    standalone.assert_call("realm_mail_take_item", &[&actor(TESTER), &id]);

    let jerky = standalone.query_rows(&format!(
        "SELECT slot, stack_count FROM game_item_instance \
         WHERE owner_guid = {TESTER} AND entry = {JERKY}"
    ));
    assert_eq!(jerky.len(), 1, "no new stack: {jerky:?}");
    assert_eq!([&jerky[0]["slot"], &jerky[0]["stack_count"]], ["38", "17"]);
    let attached =
        standalone.query_rows(&format!("SELECT item_entry FROM game_mail WHERE id = {id}"));
    assert_eq!(attached[0]["item_entry"], "0");
}

fn configure_mail(shard: &Standalone, key: &str, value: &str) {
    shard.assert_call(
        "set_package_config",
        &["\"mail\"", &quoted(key), &quoted(value), "true"],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn mail_spam_counts_accounts_and_drops_a_new_recipient_before_charging() {
    let shard = tester_with_purse("mail-spam");
    let first = provision(&shard, "FIRSTMAIL");
    let one = create(&shard, &first, "Firstmail");
    let alt = create(&shard, &first, "Othermail");
    let two = create(&shard, &provision(&shard, "NEXTMAIL"), "Nextmail");
    let three = create(&shard, &provision(&shard, "LASTMAIL"), "Lastmail");
    configure_mail(&shard, "MailSpam.ExpireSecs", "3600");
    configure_mail(&shard, "MailSpam.MaxMails", "2");
    configure_mail(&shard, "MailSpam.Level", "100");
    configure_mail(&shard, "MailSpam.Money", "10");
    configure_mail(&shard, "MailSpam.Item", "1");
    let tester = actor(TESTER);
    support::refused(
        &shard,
        "realm_mail_send",
        &[&tester, &one, "\"Thin\"", "\"\"", "9", "0", "0", "false"],
        "low level sender",
    );
    assert!(shard
        .query_rows("SELECT id FROM game_mail_contact")
        .is_empty());
    let send = |to: &str, subject: &str, money: &str, item: &str| {
        shard.assert_call(
            "realm_mail_send",
            &[
                &tester,
                to,
                &quoted(subject),
                "\"\"",
                money,
                "0",
                item,
                "false",
            ],
        );
    };
    send(&one, "First", "10", "0");
    send(&two, "Second", "10", "0");
    send(&alt, "Repeat", "10", "0");
    assert_eq!(letter(&shard, &alt, "Repeat")["money"], "10");
    let purse = || shard.query_rows("SELECT money FROM game_world_entity WHERE guid = 1");
    let before = purse();
    shard.assert_call("debug_grant_item", &[TESTER, BLADE, "1"]);
    let sword = blades(&shard).pop().unwrap();
    send(&three, "Blocked", "0", &sword);
    assert_eq!(purse(), before);
    assert!(blades(&shard).contains(&sword));
    assert!(shard
        .query_rows("SELECT id FROM game_mail WHERE subject = 'Blocked'")
        .is_empty());
    assert_eq!(
        shard.query_rows("SELECT id FROM game_mail_contact").len(),
        2
    );
    shard.assert_sql("UPDATE game_mail_contact SET sent_secs = 0 WHERE sent_secs > 0");
    send(&three, "Allowed", "0", &sword);
    assert_eq!(letter(&shard, &three, "Allowed")["item_entry"], BLADE);
    assert!(shard
        .query_rows("SELECT id FROM game_mail_transaction")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_mail_record_stays_until_the_operator_sets_an_age_and_then_goes_at_that_age() {
    const START: i64 = 1_800_000_000_000_000;
    const DAY: i64 = 86_400_000_000;
    let shard = tester_with_purse("mail-record-age");
    let friend = create(&shard, &provision(&shard, "FRIEND"), "Friend");
    configure_mail(&shard, "LogsDB.Transactions", "true");
    shard.assert_call("debug_start_virtual_clock", &[&START.to_string()]);
    let set_time = |micros: i64| {
        shard.assert_sql(&format!(
            "UPDATE game_conformance_clock SET now_micros = {micros} WHERE id = 0"
        ));
    };
    let send = |subject: &str, money: &str| {
        shard.assert_call(
            "realm_mail_send",
            &[
                &actor(TESTER),
                &friend,
                &quoted(subject),
                "\"\"",
                money,
                "0",
                "0",
                "false",
            ],
        );
    };
    // `record_cleanup::sweep` walks one table in each of the first seconds of a minute.
    let records_after = |days: i64| {
        for second in 0..5 {
            set_time(START + days * DAY + second * 1_000_000);
            shard.assert_call(
                "reap_movement_events",
                &[r#"{"scheduled_id":0,"scheduled_at":{"Interval":{"__time_duration_micros__":1000000}}}"#],
            );
        }
        let mut money: Vec<_> = shard
            .query_rows("SELECT money FROM game_mail_transaction")
            .into_iter()
            .map(|row| row["money"].clone())
            .collect();
        money.sort();
        money
    };

    send("First", "10");
    set_time(START + 20 * DAY);
    send("Second", "20");
    assert_eq!(records_after(1_000), ["10", "20"], "no age is set");
    configure_mail(&shard, "LogsDB.Transactions.KeepDays", "30");
    assert_eq!(records_after(29), ["10", "20"]);
    assert_eq!(records_after(31), ["20"]);
    assert!(records_after(51).is_empty());
    set_time(START + 52 * DAY);
    send("Third", "30");
    assert_eq!(records_after(53), ["30"]);
    assert!(records_after(83).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn mail_logs_gifts_at_send_and_cod_at_collection_without_extending_expiry() {
    let shard = tester_with_purse("mail-transactions");
    let buyer = create(&shard, &provision(&shard, "BUYER"), "Buyer");
    shard.assert_call("debug_spawn_player_entity", &[&buyer]);
    shard.assert_call("debug_set_money", &[&buyer, "250"]);
    configure_mail(&shard, "LogsDB.Transactions", "true");
    let tester = actor(TESTER);
    let send = |subject: &str, money: &str, cod: &str| {
        shard.assert_call("debug_grant_item", &[TESTER, BLADE, "1"]);
        let sword = blades(&shard).pop().unwrap();
        shard.assert_call(
            "realm_mail_send",
            &[
                &tester,
                &buyer,
                &quoted(subject),
                "\"\"",
                money,
                cod,
                &sword,
                "false",
            ],
        );
        sword
    };
    let gift = send("Gift", "17", "0");
    let sale = send("timer: sale", "0", "250");
    let records = || {
        shard.query_rows("SELECT sender_guid, recipient_guid, item_guid, item_entry, item_count, money, cod FROM game_mail_transaction")
    };
    let sent = records();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["item_guid"], gift);
    assert_eq!(sent[0]["money"], "17");
    assert_eq!(sent[0]["cod"], "0");

    let id = letter(&shard, &buyer, "timer: sale")["id"].clone();
    shard.assert_sql(&format!(
        "UPDATE game_mail SET deliver_micros = 0 WHERE id = {id}"
    ));
    shard.assert_call(
        "debug_age_mail_fixture",
        &[&buyer, "\"timer: sale\"", "86400"],
    );
    let timer = || {
        shard.query_rows(&format!(
            "SELECT scheduled_at FROM game_mail_timer WHERE mail_id = {id}"
        ))
    };
    let due = timer();
    assert_eq!(due.len(), 1);
    shard.assert_call("realm_mail_take_item", &[&actor(&buyer), &id]);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT money FROM game_world_entity WHERE guid = {buyer}"
        ))[0]["money"],
        "0"
    );
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT owner_guid FROM game_item_instance WHERE guid = {sale}"
        ))[0]["owner_guid"],
        buyer
    );
    assert_eq!(timer(), due);
    let deadline = || {
        shard.query_rows(&format!(
            "SELECT expires FROM game_mail_read_deadline WHERE mail_id = {id}"
        ))
    };
    let original = deadline();
    assert_eq!(original.len(), 1);
    // Reading a day-old letter after paying must not start a fresh three-day clock.
    shard.assert_call("realm_mail_mark_read", &[&actor(&buyer), &id]);
    assert_eq!(timer(), due);
    assert_eq!(deadline(), original);
    assert_eq!(letter(&shard, &buyer, "timer: sale")["cod"], "0");
    assert_eq!(letter(&shard, TESTER, "timer: sale")["money"], "250");
    let settled = records();
    assert_eq!(settled.len(), 2);
    for row in &settled {
        assert_eq!(row["sender_guid"], TESTER);
        assert_eq!(row["recipient_guid"], buyer);
        assert_eq!(row["item_entry"], BLADE);
        assert_eq!(row["item_count"], "1");
    }
    let paid = settled.iter().find(|row| row["item_guid"] == sale).unwrap();
    assert_eq!(paid["money"], "0");
    assert_eq!(paid["cod"], "250");
}
