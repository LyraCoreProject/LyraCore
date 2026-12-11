const HAS_UNREAD_MAIL: f32 = 0.0;
const NO_UNREAD_MAIL: f32 = -86400.0;
pub const MAILBOX_GO_TYPE: u8 = 19;
pub const INBOX_CAPACITY: usize = 50;
// vmangos refuses a send to a recipient that already holds more Mail than this.
pub const RECIPIENT_MAIL_LIMIT: usize = 100;
pub const CHECK_MASK_READ: u32 = 0x01;
pub const CHECK_MASK_RETURNED: u32 = 0x02;
pub const CHECK_MASK_COPIED: u32 = 0x04;
pub const CHECK_MASK_COD_PAYMENT: u32 = 0x08;
pub const CHECK_MASK_HAS_BODY: u32 = 0x10;
// Bits outside CLIENT_CHECK_MASK are durable state only and must stay off the wire.
pub const CLIENT_CHECK_MASK: u32 = CHECK_MASK_READ
    | CHECK_MASK_RETURNED
    | CHECK_MASK_COPIED
    | CHECK_MASK_COD_PAYMENT
    | CHECK_MASK_HAS_BODY;
// This grant survives item destruction or transfer; COPIED only hides the letter button.
pub const CHECK_FLAG_LETTER_GRANTED: u32 = 0x20;
pub const SENDER_KIND_CHARACTER: u8 = 0;
pub const SENDER_KIND_AUCTION: u8 = 2;
pub const SENDER_KIND_CREATURE: u8 = 3;
pub const SENDER_KIND_GAMEOBJECT: u8 = 4;
const STATIONERY_DEFAULT: u32 = 41;
const STATIONERY_AUCTION: u32 = 62;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MailSender {
    Character(u64),
    AuctionHouse(u32),
    Creature(u32),
    Gameobject(u32),
}

impl MailSender {
    pub fn columns(self) -> (u8, u64, u32) {
        match self {
            Self::Character(guid) => (SENDER_KIND_CHARACTER, guid, 0),
            Self::AuctionHouse(house) => (SENDER_KIND_AUCTION, 0, house),
            Self::Creature(entry) => (SENDER_KIND_CREATURE, 0, entry),
            Self::Gameobject(entry) => (SENDER_KIND_GAMEOBJECT, 0, entry),
        }
    }
    // Older rows default to Character mail.
    pub fn from_columns(kind: u8, guid: u64, entry: u32) -> Self {
        match kind {
            SENDER_KIND_AUCTION => Self::AuctionHouse(entry),
            SENDER_KIND_CREATURE => Self::Creature(entry),
            SENDER_KIND_GAMEOBJECT => Self::Gameobject(entry),
            _ => Self::Character(guid),
        }
    }
    pub fn stationery(self) -> u32 {
        match self {
            Self::AuctionHouse(_) => STATIONERY_AUCTION,
            _ => STATIONERY_DEFAULT,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum QuestGiver {
    Creature(u32),
    Gameobject(u32),
}

impl QuestGiver {
    pub fn sender(self) -> MailSender {
        match self {
            Self::Creature(entry) => MailSender::Creature(entry),
            Self::Gameobject(entry) => MailSender::Gameobject(entry),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RewardHeader {
    pub giver: QuestGiver,
    pub mail_template_id: u32,
}

impl RewardHeader {
    pub fn columns(header: Option<Self>) -> (u8, u32, u32) {
        match header {
            None => (SENDER_KIND_CHARACTER, 0, 0),
            Some(header) => {
                let (kind, _, entry) = header.giver.sender().columns();
                (kind, entry, header.mail_template_id)
            }
        }
    }
    pub fn from_columns(
        sender_kind: u8,
        sender_entry: u32,
        mail_template_id: u32,
    ) -> Result<Option<Self>, String> {
        let giver = match sender_kind {
            SENDER_KIND_CHARACTER if (sender_entry, mail_template_id) == (0, 0) => return Ok(None),
            SENDER_KIND_CREATURE => QuestGiver::Creature(sender_entry),
            SENDER_KIND_GAMEOBJECT => QuestGiver::Gameobject(sender_entry),
            _ => {
                return Err(format!(
                    "no letter has sender kind {sender_kind}, entry {sender_entry} and mail \
                     template {mail_template_id}"
                ))
            }
        };
        Ok(Some(Self {
            giver,
            mail_template_id,
        }))
    }
}
const DAY_SECS: i64 = 86_400;
// Delivery time 0 means the mail arrived when created.
pub fn arrived_at_secs(created_secs: i64, deliver_secs: i64) -> i64 {
    created_secs.max(deliver_secs)
}
pub fn expires_at_secs(created_secs: i64, deliver_secs: i64, cod: u32) -> i64 {
    let lifetime_days = if cod > 0 { 3 } else { 30 };
    arrived_at_secs(created_secs, deliver_secs).saturating_add(lifetime_days * DAY_SECS)
}
const POSTAGE_COPPER: u32 = 30;
pub fn postage() -> u32 {
    POSTAGE_COPPER
}
pub fn total_cost(attached_money: u32) -> u32 {
    postage().saturating_add(attached_money)
}
// vmangos HandleSendMail drops, unanswered, a send that exceeds the client's subject and body
// edit boxes (in bytes) or asks more than 10,000 gold cash on delivery.
const MAX_SUBJECT_BYTES: usize = 64;
const MAX_BODY_BYTES: usize = 500;
const MAX_COD_COPPER: u32 = 100_000_000;
pub fn within_send_limits(subject: &str, body: &str, cod: u32) -> bool {
    subject.len() <= MAX_SUBJECT_BYTES && body.len() <= MAX_BODY_BYTES && cod <= MAX_COD_COPPER
}
pub const OVER_SEND_LIMITS: &str =
    "mail: subject, body or cash on delivery exceeds the client's limits";
pub const NOT_ENOUGH_MONEY: &str = "mail: not enough money for postage";
pub const COD_NOT_AFFORDABLE: &str = "mail: not enough money for the cash on delivery";
pub fn cod_at_send(cod: u32, has_attachment: bool) -> u32 {
    if has_attachment {
        cod
    } else {
        0
    }
}
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CodSettlement {
    pub payer_guid: u64,
    pub payee_guid: u64,
    pub copper: u32,
    pub subject: String,
}
pub fn cod_settlement(
    cod: u32,
    sender_guid: u64,
    subject: &str,
    taker_guid: u64,
) -> Option<CodSettlement> {
    if cod == 0 || sender_guid == taker_guid {
        return None;
    }
    // CHECK_MASK_COD_PAYMENT makes the client prepend COD Payment to the subject.
    Some(CodSettlement {
        payer_guid: taker_guid,
        payee_guid: sender_guid,
        copper: cod,
        subject: subject.to_string(),
    })
}
pub fn unread_mail_signal(has_unread: bool) -> f32 {
    if has_unread {
        HAS_UNREAD_MAIL
    } else {
        NO_UNREAD_MAIL
    }
}
/// vmangos `HandleMailMarkAsRead` shortens a read letter's life to three days.
pub fn read_expires_at_secs(read_secs: i64) -> i64 {
    read_secs.saturating_add(3 * DAY_SECS)
}
/// `read_expires_secs` is the end of life reading set, or 0.
pub fn remaining_expires_at_secs(
    created_secs: i64,
    deliver_secs: i64,
    cod: u32,
    read_expires_secs: i64,
) -> i64 {
    let lifetime = expires_at_secs(created_secs, deliver_secs, cod);
    if read_expires_secs == 0 {
        lifetime
    } else {
        lifetime.min(read_expires_secs)
    }
}
pub fn expiration_days(expires_secs: i64, now_secs: i64) -> f32 {
    let left_secs = expires_secs.saturating_sub(now_secs);
    (left_secs as f32 / DAY_SECS as f32).max(0.0)
}
pub fn item_text_id_for(mail_id: u64, body: &str) -> u32 {
    if body.is_empty() {
        return 0;
    }
    u32::try_from(mail_id).unwrap_or(0)
}
pub const NOT_IN_WORLD: &str = "mail: not in world";
pub fn not_at_mailbox(mailbox_guid: u64) -> String {
    format!("mail: not at mailbox {mailbox_guid}")
}
pub const NOTHING_TO_TAKE: &str = "mail: nothing to take from that mail";
pub const NOT_YOUR_ITEM: &str = "mail: that item is not yours to send";
pub const ITEM_IS_SOULBOUND: &str = "mail: soulbound items cannot be mailed";
pub const ITEM_IS_CONJURED: &str = "mail: a conjured item cannot be mailed";
pub const ITEM_HAS_LOOT: &str = "mail: an opened item cannot be mailed";
pub const ITEM_HAS_SPENT_CHARGES: &str = "mail: an item with spent charges cannot be mailed";
pub const ITEM_IN_BANK_OR_BAG_SLOT: &str = "mail: a bank item or an equipped bag cannot be mailed";
pub const ITEM_CANNOT_BE_UNEQUIPPED: &str = "mail: that item cannot be unequipped right now";
pub const RECIPIENT_MAILBOX_FULL: &str = "mail: the recipient mailbox is full";
pub const SENDER_IS_TRADING: &str = "mail: a Character in a trade cannot send mail";
pub const INVENTORY_FULL: &str = "inventory full";
pub const NOT_YOUR_MAIL: &str = "mail: not addressed to you";
pub const NO_SENDER_TO_RETURN_TO: &str = "mail: only a character's mail can be returned";
pub const ALREADY_RETURNED: &str = "mail: a returned mail cannot be returned again";
pub const COD_MAIL_UNDELETABLE: &str =
    "mail: a mail with a cash on delivery price cannot be deleted";

#[cfg(test)]
mod tests {
    #[test]
    fn a_send_is_within_its_limits_up_to_the_client_edit_boxes_and_ten_thousand_gold() {
        let (subject, body) = ("s".repeat(64), "b".repeat(500));
        assert!(within_send_limits(&subject, &body, 100_000_000));
        assert!(!within_send_limits(&"s".repeat(65), "", 0));
        assert!(!within_send_limits("", &"b".repeat(501), 0));
        assert!(!within_send_limits("", "", 100_000_001));
        assert!(
            !within_send_limits(&"é".repeat(33), "", 0),
            "limits count bytes, as vmangos does"
        );
    }

    #[test]
    fn a_reward_header_is_read_back_from_its_columns() {
        let card = RewardHeader {
            giver: QuestGiver::Creature(7_802),
            mail_template_id: 99,
        };
        assert_eq!(RewardHeader::columns(Some(card)), (3, 7_802, 99));
        assert_eq!(RewardHeader::from_columns(3, 7_802, 99), Ok(Some(card)));
        assert_eq!(
            RewardHeader::from_columns(4, 176_582, 99),
            Ok(Some(RewardHeader {
                giver: QuestGiver::Gameobject(176_582),
                mail_template_id: 99,
            }))
        );
        assert_eq!(RewardHeader::columns(None), (0, 0, 0));
        assert_eq!(RewardHeader::from_columns(0, 0, 0), Ok(None));
    }

    #[test]
    fn a_sender_kind_no_letter_uses_is_refused() {
        for (kind, entry, template) in [
            (2, 7, 0),
            (1, 620, 99),
            (5, 620, 99),
            (0, 0, 99),
            (0, 620, 0),
        ] {
            assert!(
                RewardHeader::from_columns(kind, entry, template).is_err(),
                "kind {kind}, entry {entry}, template {template}"
            );
        }
    }

    use super::*;

    #[test]
    fn the_mail_poll_answers_zero_with_unread_mail_and_a_negative_value_without() {
        assert_eq!(unread_mail_signal(true), 0.0);
        assert!(unread_mail_signal(false) < 0.0);
        assert_eq!(unread_mail_signal(false), -86400.0);
    }

    #[test]
    fn the_text_id_is_the_mails_own_id_and_zero_for_an_empty_body() {
        assert_eq!(item_text_id_for(7, "hello"), 7);
        assert_eq!(item_text_id_for(7, ""), 0);
        assert_eq!(item_text_id_for(u64::from(u32::MAX) + 1, "hello"), 0);
    }

    #[test]
    fn a_text_only_letter_costs_the_flat_postage() {
        assert_eq!(postage(), 30);
        assert_eq!(total_cost(0), 30);
    }

    #[test]
    fn attached_money_adds_to_the_postage_and_the_total_saturates() {
        assert_eq!(total_cost(100), 130);
        assert_eq!(total_cost(u32::MAX), u32::MAX);
    }

    #[test]
    fn a_cod_take_debits_the_taker_and_pays_the_letters_sender() {
        let s = cod_settlement(250, 11, "Your sword", 22).expect("a priced letter settles");
        assert_eq!(s.payer_guid, 22, "the taker pays");
        assert_eq!(s.payee_guid, 11, "the seller is paid");
        assert_eq!(s.copper, 250, "exactly the price, no fee either way");
        assert_eq!(
            s.subject, "Your sword",
            "the client adds the \"COD Payment: \" prefix itself"
        );
    }

    #[test]
    fn a_free_letter_and_a_self_addressed_one_settle_nothing() {
        assert_eq!(cod_settlement(0, 11, "Your sword", 22), None);
        assert_eq!(cod_settlement(250, 11, "Your sword", 11), None);
    }

    #[test]
    fn a_cod_price_needs_an_attachment_to_survive_the_send() {
        assert_eq!(cod_at_send(250, true), 250);
        assert_eq!(cod_at_send(250, false), 0);
    }

    #[test]
    fn a_mail_expires_thirty_days_after_it_arrives_and_three_with_a_price() {
        assert_eq!(expires_at_secs(1_000, 0, 0), 1_000 + 2_592_000);
        assert_eq!(expires_at_secs(1_000, 0, 250), 1_000 + 259_200);
    }

    #[test]
    fn a_delivery_after_creation_starts_the_expiry_clock_at_delivery() {
        assert_eq!(expires_at_secs(1_000, 5_000, 0), 5_000 + 2_592_000);
        assert_eq!(
            expires_at_secs(5_000, 1_000, 0),
            5_000 + 2_592_000,
            "a delivery instant before creation cannot shorten the mail's life"
        );
    }

    #[test]
    fn the_expiry_countdown_runs_down_in_days_and_floors_at_zero() {
        assert_eq!(expiration_days(1_000, 0, 0, 1_000), 30.0);
        assert_eq!(expiration_days(0, 0, 0, 86_400), 29.0);
        assert_eq!(expiration_days(0, 0, 250, 86_400), 2.0);
        assert_eq!(expiration_days(0, 0, 0, 86_400 * 400), 0.0);
    }

    #[test]
    fn each_sender_is_stored_under_its_vanilla_message_type_code() {
        assert_eq!(MailSender::Character(42).columns(), (0, 42, 0));
        assert_eq!(MailSender::AuctionHouse(7).columns(), (2, 0, 7));
        assert_eq!(MailSender::Creature(11_811).columns(), (3, 0, 11_811));
        assert_eq!(MailSender::Gameobject(176_582).columns(), (4, 0, 176_582));
    }

    #[test]
    fn a_sender_reads_back_from_its_columns() {
        for sender in [
            MailSender::Character(42),
            MailSender::Character(0),
            MailSender::AuctionHouse(7),
            MailSender::Creature(11_811),
            MailSender::Gameobject(176_582),
        ] {
            let (kind, guid, entry) = sender.columns();
            assert_eq!(MailSender::from_columns(kind, guid, entry), sender);
        }
        assert_eq!(
            MailSender::from_columns(5, 42, 9),
            MailSender::Character(42),
            "a kind the Module never writes renders as the Character mail every legacy row is"
        );
    }

    #[test]
    fn only_auction_mail_is_written_on_auction_house_stationery() {
        assert_eq!(MailSender::AuctionHouse(7).stationery(), 62);
        assert_eq!(MailSender::Character(42).stationery(), 41);
        assert_eq!(MailSender::Creature(11_811).stationery(), 41);
        assert_eq!(MailSender::Gameobject(176_582).stationery(), 41);
    }
}
