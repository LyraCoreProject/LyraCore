use crate::helpers::same_account;
use lyracore_shared::mail::{MailSender, CHECK_MASK_RETURNED};
use spacetimedb::{reducer, table, ReducerContext, Table, Timestamp};

use crate::game_item_instance;
use crate::game_item_template;

use crate::items::dynflags::{self, DynFlags};
use crate::items::{DetachedItem, ItemSnapshot, StoreRefusal};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MailRefusal {
    CantCarryMore,
    InventoryFull,
    NotEnoughMoney,
    CodNotAffordable,
    RecipientMailboxFull,
    TrialRestricted,
    ItemIsSoulbound,
    NotYourItem,
    Refused(crate::Refusal),
}

impl From<String> for MailRefusal {
    fn from(cause: String) -> Self {
        Self::Refused(cause.into())
    }
}

impl From<crate::Refusal> for MailRefusal {
    fn from(refusal: crate::Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<StoreRefusal> for MailRefusal {
    fn from(refusal: StoreRefusal) -> Self {
        match refusal {
            StoreRefusal::CantCarryMore => Self::CantCarryMore,
            StoreRefusal::InventoryFull => Self::InventoryFull,
            StoreRefusal::Refused(refusal) => Self::Refused(refusal),
        }
    }
}

impl std::fmt::Display for MailRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use lyracore_shared::mail as text;
        match self {
            Self::CantCarryMore => {
                f.write_str(lyracore_shared::item::ItemRefusal::CantCarryMore.as_tag())
            }
            Self::InventoryFull => text::INVENTORY_FULL.fmt(f),
            Self::NotEnoughMoney => text::NOT_ENOUGH_MONEY.fmt(f),
            Self::CodNotAffordable => text::COD_NOT_AFFORDABLE.fmt(f),
            Self::TrialRestricted => f.write_str("mail disabled for trial accounts"),
            Self::RecipientMailboxFull => text::RECIPIENT_MAILBOX_FULL.fmt(f),
            Self::ItemIsSoulbound => text::ITEM_IS_SOULBOUND.fmt(f),
            Self::NotYourItem => text::NOT_YOUR_ITEM.fmt(f),
            Self::Refused(refusal) => refusal.fmt(f),
        }
    }
}

impl From<MailRefusal> for String {
    fn from(refusal: MailRefusal) -> Self {
        refusal.to_string()
    }
}

#[table(accessor = game_mail, public, index(accessor = by_recipient, btree(columns = [recipient_guid])))]
#[derive(Clone)]
pub struct Mail {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub recipient_guid: u64,
    pub sender_guid: u64,
    pub subject: String,
    pub body: String,
    pub item_entry: u32,
    pub item_stack_count: u32,
    pub item_durability: u32,
    pub item_enchant_id: u32,
    pub item_soulbound: bool,
    pub money: u32,
    pub cod: u32,
    pub was_read: bool,
    pub created_at: Timestamp,
    #[default(0)]
    pub random_property_id: u32,
    #[default(0u8)]
    pub sender_kind: u8,
    #[default(0u32)]
    pub sender_entry: u32,
    #[default(0u32)]
    pub check_flags: u32,
    #[default(0u32)]
    pub mail_template_id: u32,
    #[default(0i64)]
    pub deliver_micros: i64,
    #[default(0u32)]
    pub item_text_id: u32,
}
// Keep the original GUID out of the frozen game_mail parcel layout.
#[table(accessor = game_mail_item_guid)]
pub struct MailItemGuid {
    #[primary_key]
    pub mail_id: u64,
    #[unique]
    pub item_guid: u64,
}
crate::outside_table_catalog!(game_mail_item_guid);

pub(crate) fn attached_guid(ctx: &ReducerContext, mail_id: u64) -> u64 {
    ctx.db
        .game_mail_item_guid()
        .mail_id()
        .find(mail_id)
        .map_or(0, |row| row.item_guid)
}

pub(crate) fn attach_item(
    ctx: &ReducerContext,
    mail: &Mail,
    item_guid: u64,
    original: Option<DetachedItem>,
) -> Result<(), String> {
    if item_guid != 0 {
        if crate::items::item_guid_exists(ctx, item_guid) {
            return Err(format!("ITEM_GUID_CONFLICT: item {item_guid}"));
        }
        ctx.db.game_mail_item_guid().insert(MailItemGuid {
            mail_id: mail.id,
            item_guid,
        });
    }
    if let Some(original) = original {
        original.hold(ctx, item_guid, mail.recipient_guid, mail.item_text_id)?;
    }
    Ok(())
}

/// The `game_item_dynflags` state of the Item a Mail carries; no row means none.
#[table(accessor = game_mail_dynflags)]
pub struct MailDynFlags {
    #[primary_key]
    pub mail_id: u64,
    pub dynflags: crate::items::dynflags::StoredFlags,
    #[default(0)]
    pub crafter_guid: u64,
}
crate::outside_table_catalog!(game_mail_dynflags);

pub(crate) fn attached_dynflags(ctx: &ReducerContext, mail_id: u64) -> Option<DynFlags> {
    ctx.db
        .game_mail_dynflags()
        .mail_id()
        .find(mail_id)
        .map(|row| row.dynflags.with_crafter(row.crafter_guid))
}

fn attach_dynflags(ctx: &ReducerContext, mail_id: u64, dynflags: Option<DynFlags>) {
    if let Some(dynflags) = dynflags {
        ctx.db.game_mail_dynflags().insert(MailDynFlags {
            mail_id,
            dynflags: dynflags.stored(),
            crafter_guid: dynflags.crafter_guid,
        });
    }
}

// Deletion and Transfer release Item Text first; deletion sends its Returned Mails before that.
crate::character_owned!(delete, fn sweep_delete_game_mail(ctx, character_guid) {
    let mails = ctx.db.game_mail();
    for r in mails.by_recipient().filter(&character_guid).collect::<Vec<_>>() {
        remove_mail(ctx, r.id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_mail(ctx, character_guid, io) {
    crate::transfer::move_rows(
        ctx, io,
        || ctx.db.game_mail().by_recipient().filter(character_guid).collect::<Vec<_>>(),
        // `transfer::mail_dynflags` handles Mail with attachment state or a read deadline first.
        |ctx, row| { receive_letter(ctx, row, None); },
    );
});
impl Mail {
    pub(crate) fn sender(&self) -> MailSender {
        MailSender::from_columns(self.sender_kind, self.sender_guid, self.sender_entry)
    }
    pub(crate) fn is_delivered(&self, now: Timestamp) -> bool {
        self.deliver_micros <= now.to_micros_since_unix_epoch()
    }
    pub(crate) fn snapshot(&self) -> ItemSnapshot {
        ItemSnapshot {
            entry: self.item_entry,
            stack_count: self.item_stack_count,
            durability: self.item_durability,
            enchant_id: self.item_enchant_id,
            soulbound: self.item_soulbound,
            random_property_id: self.random_property_id,
            item_text_id: self.item_text_id,
            // Read with `attached_dynflags`; the Mail row does not hold them.
            dynflags: None,
        }
    }
}
fn validate_attachment(
    ctx: &ReducerContext,
    sender_guid: u64,
    item_guid: u64,
) -> Result<ItemSnapshot, MailRefusal> {
    if item_guid == 0 {
        return Ok(ItemSnapshot::default());
    }
    let inst = ctx
        .db
        .game_item_instance()
        .guid()
        .find(item_guid)
        .filter(|item| item.owner_guid == sender_guid)
        .ok_or(MailRefusal::NotYourItem)?;
    let equipped = inst.slot <= crate::items::equip_slot::END;
    // vmangos HandleSendMailCallback refuses a bank position and Item::CanBeTraded an equipped bag.
    if !equipped
        && (!crate::items::is_unequipped_carried_slot(inst.slot)
            || crate::items::validate_bag_dest_slot(ctx, sender_guid, inst.slot).is_err())
    {
        return Err(lyracore_shared::mail::ITEM_IN_BANK_OR_BAG_SLOT
            .to_string()
            .into());
    }
    if equipped && !can_unequip_now(ctx, sender_guid, &inst) {
        return Err(lyracore_shared::mail::ITEM_CANNOT_BE_UNEQUIPPED
            .to_string()
            .into());
    }
    if inst.soulbound || crate::items::properties::bound_by_enchantment(ctx, &inst) {
        return Err(MailRefusal::ItemIsSoulbound);
    }
    let templates = ctx.db.game_item_template();
    let template = templates.entry().find(inst.entry);
    if template
        .as_ref()
        .is_some_and(|t| crate::items::is_conjured(t.item_flags))
    {
        return Err(lyracore_shared::mail::ITEM_IS_CONJURED.to_string().into());
    }
    let dynflags = dynflags::carried(ctx, inst.guid);
    if DetachedItem::has_duration(ctx, template.as_ref(), dynflags) {
        return Err(lyracore_shared::mail::ITEM_HAS_DURATION.to_string().into());
    }
    // vmangos HandleSendMailCallback answers MAIL_ERR_INTERNAL_ERROR when Item::CanBeTraded refuses.
    if crate::loot::has_generated_loot(ctx, inst.guid) {
        return Err(lyracore_shared::mail::ITEM_HAS_LOOT.to_string().into());
    }
    // A Mail row cannot carry spent charges; see the item_use Feature Ledger deviation.
    if crate::items::has_spent_charges(ctx, inst.guid) {
        return Err(lyracore_shared::mail::ITEM_HAS_SPENT_CHARGES
            .to_string()
            .into());
    }
    let snapshot = ItemSnapshot {
        dynflags,
        ..ItemSnapshot::from(&inst)
    };
    if snapshot.item_text_id != 0 {
        use crate::mail_text::game_item_text;
        if ctx
            .db
            .game_item_text()
            .id()
            .find(snapshot.item_text_id)
            .is_none()
        {
            return Err("Mail attachment is missing its Item Text"
                .to_string()
                .into());
        }
    }
    Ok(snapshot)
}

// Item::CanBeTraded uses the same unequip checks as an inventory move.
pub(crate) fn can_unequip_now(
    ctx: &ReducerContext,
    character_guid: u64,
    item: &crate::ItemInstance,
) -> bool {
    item.owner_guid == character_guid && crate::items::check_unequip(ctx, item, false).is_ok()
}

pub(crate) fn grant_snapshot(
    ctx: &ReducerContext,
    payee_guid: u64,
    item_guid: u64,
    snapshot: &ItemSnapshot,
) -> Result<(), MailRefusal> {
    if snapshot.is_empty() {
        return Err(lyracore_shared::mail::NOTHING_TO_TAKE.to_string().into());
    }
    let _ = crate::helpers::acting_entity_by_guid(ctx, payee_guid)
        .ok_or_else(|| lyracore_shared::mail::NOT_IN_WORLD.to_string())?;
    let tmpl = ctx
        .db
        .game_item_template()
        .entry()
        .find(snapshot.entry)
        .ok_or_else(|| format!("mail: no template for attached item {}", snapshot.entry))?;
    Ok(crate::items::store_snapshot(
        ctx, payee_guid, &tmpl, item_guid, snapshot,
    )?)
}
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Letter {
    pub recipient_guid: u64,
    pub sender: MailSender,
    pub subject: String,
    pub body: String,
    pub money: u32,
    pub cod: u32,
    pub item: ItemSnapshot,
    pub mail_template_id: u32,
    pub check_flags: u32,
    pub deliver_micros: i64,
}

impl Letter {
    pub(crate) fn from_character(
        sender_guid: u64,
        recipient_guid: u64,
        subject: String,
        body: String,
        money: u32,
        cod: u32,
        item: ItemSnapshot,
    ) -> Self {
        let check_flags = if body.is_empty() {
            lyracore_shared::mail::CHECK_MASK_COPIED
        } else {
            lyracore_shared::mail::CHECK_MASK_HAS_BODY
        };
        Self {
            recipient_guid,
            sender: MailSender::Character(sender_guid),
            subject,
            body,
            money,
            cod,
            item,
            mail_template_id: 0,
            check_flags,
            deliver_micros: 0,
        }
    }
    pub(crate) fn reward(
        header: lyracore_shared::mail::RewardHeader,
        recipient_guid: u64,
        body: String,
        money: u32,
        item: ItemSnapshot,
    ) -> Self {
        Self {
            recipient_guid,
            sender: header.giver.sender(),
            subject: String::new(),
            body,
            money,
            cod: 0,
            item,
            mail_template_id: header.mail_template_id,
            check_flags: lyracore_shared::mail::CHECK_MASK_HAS_BODY,
            deliver_micros: 0,
        }
    }
    pub(crate) fn into_cod_payment(self) -> Self {
        Self {
            check_flags: lyracore_shared::mail::CHECK_MASK_COD_PAYMENT,
            ..self
        }
    }
    pub(crate) fn delayed(self, now_micros: i64, delay_secs: u32) -> Self {
        if delay_secs == 0 {
            return self;
        }
        Self {
            deliver_micros: after_delay(now_micros, delay_secs),
            ..self
        }
    }
}
pub(crate) const MAIL_DELIVERY_DELAY_SECS: u32 = 3_600;
fn return_delay_secs(has_item: bool, same_account: bool) -> u32 {
    if has_item && !same_account {
        MAIL_DELIVERY_DELAY_SECS
    } else {
        0
    }
}
fn after_delay(now_micros: i64, delay_secs: u32) -> i64 {
    now_micros.saturating_add(i64::from(delay_secs) * 1_000_000)
}
/// Sends a new Item in a letter that names it.
pub(crate) fn send_item(
    ctx: &ReducerContext,
    sender: MailSender,
    recipient_guid: u64,
    entry: u32,
    count: u32,
    random_property_id: u32,
) {
    let template = ctx.db.game_item_template().entry().find(entry);
    // A mailbox moves an Item without a template to `game_deleted_mail_item`.
    let (subject, durability) = template.map_or_else(
        || (format!("Item {entry}"), 0),
        |template| (template.name, template.max_durability),
    );
    let item = ItemSnapshot {
        entry,
        stack_count: count,
        durability,
        random_property_id,
        ..Default::default()
    };
    insert_letter(
        ctx,
        Letter {
            sender,
            ..Letter::from_character(0, recipient_guid, subject, String::new(), 0, 0, item)
        },
    );
}

/// Sends a letter with an attachment that has no GUID yet. A mailbox gives one stack for each
/// letter, so what is over follows in letters of its own.
pub(crate) fn insert_letter(ctx: &ReducerContext, mut letter: Letter) -> u64 {
    let stack = ctx
        .db
        .game_item_template()
        .entry()
        .find(letter.item.entry)
        .map_or(u32::MAX, |template| template.max_stack.max(1));
    let over = letter.item.stack_count.saturating_sub(stack);
    letter.item.stack_count -= over;
    let rest = (over != 0).then(|| {
        let mut rest = letter.clone();
        (rest.money, rest.cod, rest.item.stack_count) = (0, 0, over);
        rest
    });
    let id = insert_letter_with_guid(ctx, 0, None, letter)
        .expect("a generated attachment has no GUID conflict");
    if let Some(rest) = rest {
        insert_letter(ctx, rest);
    }
    id
}

pub(crate) fn insert_letter_with_guid(
    ctx: &ReducerContext,
    item_guid: u64,
    original: Option<DetachedItem>,
    letter: Letter,
) -> Result<u64, String> {
    let (sender_kind, sender_guid, sender_entry) = letter.sender.columns();
    let mail = store_letter(
        ctx,
        Mail {
            id: 0,
            recipient_guid: letter.recipient_guid,
            sender_guid,
            subject: letter.subject,
            body: letter.body,
            item_entry: letter.item.entry,
            item_stack_count: letter.item.stack_count,
            item_durability: letter.item.durability,
            item_enchant_id: letter.item.enchant_id,
            item_soulbound: letter.item.soulbound,
            random_property_id: letter.item.random_property_id,
            item_text_id: letter.item.item_text_id,
            money: letter.money,
            cod: letter.cod,
            was_read: false,
            created_at: crate::time::now(ctx),
            sender_kind,
            sender_entry,
            check_flags: letter.check_flags,
            mail_template_id: letter.mail_template_id,
            deliver_micros: letter.deliver_micros,
        },
    );
    attach_item(ctx, &mail, item_guid, original)?;
    attach_dynflags(ctx, mail.id, letter.item.dynflags);
    deliver_or_route(ctx, &mail);
    Ok(mail.id)
}
pub(crate) fn store_letter(ctx: &ReducerContext, mut mail: Mail) -> Mail {
    use crate::mail_text::game_item_text;
    loop {
        mail.id = 0;
        mail = ctx.db.game_mail().insert(mail);
        if u32::try_from(mail.id)
            .ok()
            .is_none_or(|id| ctx.db.game_item_text().id().find(id).is_none())
        {
            return mail;
        }
        ctx.db.game_mail().id().delete(mail.id);
    }
}

pub(crate) fn receive_letter(ctx: &ReducerContext, mail: Mail, dynflags: Option<DynFlags>) -> Mail {
    let mail = store_letter(ctx, mail);
    attach_dynflags(ctx, mail.id, dynflags);
    crate::mail_timer::start(ctx, &mail);
    mail
}

pub(crate) fn deliver_or_route(ctx: &ReducerContext, mail: &Mail) {
    if crate::native::realm_mail::route(ctx, mail) {
        remove_mail(ctx, mail.id);
    } else {
        crate::mail_timer::start(ctx, mail);
    }
}

// Mail and Item Text share IDs; consume a Mail ID before importing a Letter Copy's text.
pub(crate) fn reserve_text_id(ctx: &ReducerContext) -> Result<u32, String> {
    let row = store_letter(
        ctx,
        Mail {
            id: 0,
            recipient_guid: 0,
            sender_guid: 0,
            subject: String::new(),
            body: String::new(),
            item_entry: 0,
            item_stack_count: 0,
            item_durability: 0,
            item_enchant_id: 0,
            item_soulbound: false,
            money: 0,
            cod: 0,
            was_read: false,
            created_at: crate::time::now(ctx),
            random_property_id: 0,
            sender_kind: 0,
            sender_entry: 0,
            check_flags: 0,
            mail_template_id: 0,
            deliver_micros: 0,
            item_text_id: 0,
        },
    );
    ctx.db.game_mail().id().delete(row.id);
    u32::try_from(row.id).map_err(|_| "Item Text id space exhausted".into())
}

pub(crate) fn delivered_mail(ctx: &ReducerContext, mail_id: u64) -> Option<Mail> {
    ctx.db
        .game_mail()
        .id()
        .find(mail_id)
        .filter(|m| m.is_delivered(crate::time::now(ctx)))
}
pub(crate) fn inbox(ctx: &ReducerContext, recipient_guid: u64) -> impl Iterator<Item = Mail> + '_ {
    let now = crate::time::now(ctx);
    ctx.db
        .game_mail()
        .by_recipient()
        .filter(recipient_guid)
        .filter(move |mail| {
            mail.is_delivered(now)
                && crate::mail_timer::capped_expiry(
                    mail,
                    crate::mail_timer::read_deadline(ctx, mail.id),
                ) > now
        })
}

pub(crate) fn has_unread(ctx: &ReducerContext, recipient_guid: u64) -> bool {
    inbox(ctx, recipient_guid).any(|mail| !mail.was_read)
}
#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
pub fn debug_seed_mail(
    ctx: &ReducerContext,
    recipient_guid: u64,
    sender_guid: u64,
    subject: String,
    body: String,
    money: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let id = insert_letter(
        ctx,
        Letter::from_character(
            sender_guid,
            recipient_guid,
            subject,
            body,
            money,
            0,
            ItemSnapshot::default(),
        ),
    );
    spacetimedb::log::info!(
        "debug_seed_mail: mail {id} to {recipient_guid} from {sender_guid} (unread now: {})",
        has_unread(ctx, recipient_guid)
    );
    Ok(())
}
/// Refuses a sender who cannot pay postage and sent money; debits nothing (vmangos checks this before any other send check).
pub(crate) fn check_postage(
    ctx: &ReducerContext,
    sender_guid: u64,
    money: u32,
) -> Result<u32, MailRefusal> {
    let sender = crate::helpers::acting_entity_by_guid(ctx, sender_guid)
        .ok_or_else(|| lyracore_shared::mail::NOT_IN_WORLD.to_string())?;
    let Some(cost) = lyracore_shared::mail::total_cost(money) else {
        spacetimedb::log::warn!(
            "[MailCheck] Character {sender_guid} attempted to send {money} copper, overflowing postage"
        );
        return Err(MailRefusal::NotEnoughMoney);
    };
    if sender.money < cost {
        return Err(MailRefusal::NotEnoughMoney);
    }
    Ok(cost)
}
pub(crate) fn mailbox_count(ctx: &ReducerContext, recipient_guid: u64) -> u32 {
    ctx.db
        .game_mail()
        .by_recipient()
        .filter(&recipient_guid)
        .take(lyracore_shared::mail::RECIPIENT_MAIL_LIMIT + 1)
        .count() as u32
}

pub(crate) fn mailbox_is_full(ctx: &ReducerContext, recipient_guid: u64) -> bool {
    mailbox_count(ctx, recipient_guid) as usize > lyracore_shared::mail::RECIPIENT_MAIL_LIMIT
}
pub(crate) fn debit_purse(
    ctx: &ReducerContext,
    payer_guid: u64,
    copper: u32,
    unaffordable: MailRefusal,
) -> Result<(), MailRefusal> {
    let mut payer = crate::helpers::acting_entity_by_guid(ctx, payer_guid)
        .ok_or_else(|| lyracore_shared::mail::NOT_IN_WORLD.to_string())?;
    if payer.money < copper {
        return Err(unaffordable);
    }
    payer.money -= copper;
    payer.update(ctx);
    Ok(())
}
/// The Mail a Character sends; `item_guid` 0 attaches no item.
#[derive(spacetimedb::SpacetimeType)]
pub struct OutgoingMail {
    pub(crate) recipient_guid: u64,
    pub(crate) subject: String,
    pub(crate) body: String,
    pub(crate) money: u32,
    pub(crate) cod: u32,
    pub(crate) item_guid: u64,
}

pub(crate) fn tag_cod_subject(
    subject: String,
    threshold: u32,
    levels: impl Iterator<Item = u8>,
) -> String {
    match levels.max() {
        Some(highest) if u32::from(highest) < threshold => format!("(COD) {subject}"),
        _ => subject,
    }
}

fn mail_setting(ctx: &ReducerContext, key: &str, default: u32) -> u32 {
    use crate::package_config::game_package_config;
    ctx.db
        .game_package_config()
        .by_package_key()
        .filter(("mail", key))
        .next()
        .and_then(|row| row.value.parse().ok())
        .unwrap_or(default)
}

pub(crate) fn account_level(ctx: &ReducerContext, account: u64) -> u8 {
    use crate::game_character;
    ctx.db
        .game_character()
        .by_account()
        .filter(account)
        .map(|c| c.level)
        .max()
        .unwrap_or_default()
}

// AccountPersistentData::CanMail exempts known recipients even after they age
// out of the count. Keep one timestamp per pair and count only the recent range.
#[table(
    accessor = game_mail_contact,
    index(accessor = by_pair, btree(columns = [sender_account, recipient_account])),
    index(accessor = by_time, btree(columns = [sender_account, sent_secs]))
)]
pub struct MailContact {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub sender_account: u64,
    pub recipient_account: u64,
    pub sent_secs: u64,
}
crate::outside_table_catalog!(game_mail_contact);

// MailHandler takes the first 30 bytes. Keep valid UTF-8 and prevent a sender
// from inserting client formatting or additional lines in a staff message.
fn spam_excerpt(body: &str) -> String {
    body[..body.floor_char_boundary(30)]
        .replace(char::is_control, " ")
        .replace('|', "||")
}

fn check_sender_level(
    ctx: &ReducerContext,
    sender_guid: u64,
    mail: &OutgoingMail,
) -> Result<(), MailRefusal> {
    let sender = crate::helpers::acting_entity_by_guid(ctx, sender_guid)
        .ok_or_else(|| lyracore_shared::mail::NOT_IN_WORLD.to_string())?;
    if mail.item_guid == 0
        && sender.level < mail_setting(ctx, "MailSpam.Level", 1)
        && mail.money < mail_setting(ctx, "MailSpam.Money", 0)
        && crate::package_config::enabled(ctx, "mail", "MailSpam.Item")
    {
        return Err("mail: low level sender must attach an item or money"
            .to_string()
            .into());
    }
    Ok(())
}

#[table(accessor = game_mail_spam_log)]
pub struct MailSpamLog {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub recorded_at: Timestamp,
    pub sender: u64,
    pub recipient: u64,
    pub subject: String,
    pub body: String,
    pub cod: u32,
}
crate::outside_table_catalog!(game_mail_spam_log);

#[derive(spacetimedb::SpacetimeType)]
pub struct MailPolicy {
    pub threshold: u32,
    pub expiry: u32,
    pub limit: u32,
}

impl MailPolicy {
    pub(crate) fn read(ctx: &ReducerContext, cod: u32) -> Self {
        Self {
            threshold: if cod == 0 {
                0
            } else {
                mail_setting(ctx, "Mails.COD.ForceTag.MaxLevel", 0)
            },
            expiry: mail_setting(ctx, "MailSpam.ExpireSecs", 0),
            limit: mail_setting(ctx, "MailSpam.MaxMails", 2),
        }
    }
}

fn spam_report(sender: u64, recipient: u64, body: &str, id: u64) -> String {
    format!("[ChatSpam] Mail limit reached for character {sender} sending to character {recipient} (\"{}...\") [log #{id}]", spam_excerpt(body))
}

pub(crate) fn allow_send(
    ctx: &ReducerContext,
    sender_guid: u64,
    sender_account: u64,
    recipient_account: u64,
    mail: &OutgoingMail,
    policy: &MailPolicy,
) -> bool {
    let contacts = ctx.db.game_mail_contact();
    let sent_secs = crate::time::now_secs(ctx);
    if let Some(mut known) = contacts
        .by_pair()
        .filter((sender_account, recipient_account))
        .next()
    {
        known.sent_secs = sent_secs;
        contacts.id().update(known);
        return true;
    }
    let since = sent_secs.saturating_sub(u64::from(policy.expiry));
    let limit = policy.limit as usize;
    if contacts
        .by_time()
        .filter((sender_account, since..))
        .take(limit)
        .count()
        == limit
    {
        let log = ctx.db.game_mail_spam_log().insert(MailSpamLog {
            id: 0,
            recorded_at: crate::time::now(ctx),
            sender: sender_guid,
            recipient: mail.recipient_guid,
            subject: mail.subject.clone(),
            body: mail.body.clone(),
            cod: mail.cod,
        });
        let report = spam_report(sender_guid, mail.recipient_guid, &mail.body, log.id);
        spacetimedb::log::warn!("{report}");
        crate::native::realm_mail::report_staff(ctx, report);
        return false;
    }
    contacts.insert(MailContact {
        id: 0,
        sender_account,
        recipient_account,
        sent_secs,
    });
    true
}

#[table(
    accessor = game_mail_transaction,
    index(accessor = by_sender, btree(columns = [sender_guid])),
    index(accessor = by_recipient, btree(columns = [recipient_guid]))
)]
pub struct MailTransaction {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub recorded_at: Timestamp,
    pub sender_guid: u64,
    pub recipient_guid: u64,
    pub item_guid: u64,
    pub item_entry: u32,
    pub item_count: u32,
    pub money: u32,
    pub cod: u32,
}
crate::outside_table_catalog!(game_mail_transaction);

fn log_transaction(
    ctx: &ReducerContext,
    sender_guid: u64,
    recipient_guid: u64,
    item_guid: u64,
    item: &ItemSnapshot,
    money: u32,
    cod: u32,
) {
    if !crate::package_config::enabled(ctx, "mail", "LogsDB.Transactions") {
        return;
    }
    ctx.db.game_mail_transaction().insert(MailTransaction {
        id: 0,
        recorded_at: crate::time::now(ctx),
        sender_guid,
        recipient_guid,
        item_guid,
        item_entry: item.entry,
        item_count: item.stack_count,
        money,
        cod,
    });
}

pub(crate) fn validate_send(
    ctx: &ReducerContext,
    sender_guid: u64,
    mail: &OutgoingMail,
) -> Result<(u32, ItemSnapshot), MailRefusal> {
    if !lyracore_shared::mail::within_send_limits(&mail.subject, &mail.body, mail.cod) {
        return Err(lyracore_shared::mail::OVER_SEND_LIMITS.to_string().into());
    }
    validate_current_send(ctx, sender_guid, mail)
}

// The sender checked the client lengths before the Realm prefixed the subject.
pub(crate) fn validate_current_send(
    ctx: &ReducerContext,
    sender_guid: u64,
    mail: &OutgoingMail,
) -> Result<(u32, ItemSnapshot), MailRefusal> {
    if mail.recipient_guid == sender_guid {
        return Err("mail: cannot send to self".to_string().into());
    }
    if crate::auth::trial_restricted(ctx, sender_guid) {
        return Err(MailRefusal::TrialRestricted);
    }
    let cost = check_postage(ctx, sender_guid, mail.money)?;
    if mailbox_is_full(ctx, mail.recipient_guid) {
        return Err(MailRefusal::RecipientMailboxFull);
    }
    // vmangos HandleSendMailCallback refuses any send while the sender has a trade, even a proposed one.
    if crate::trade::session_involving(ctx, sender_guid).is_some() {
        return Err(lyracore_shared::mail::SENDER_IS_TRADING.to_string().into());
    }
    let item = validate_attachment(ctx, sender_guid, mail.item_guid)?;
    // HandleSendMailCallback resolves an offline receiver after checking the attachment.
    if crate::auth::trial_restricted(ctx, mail.recipient_guid)
        && !crate::auth::is_game_master(ctx, sender_guid)
    {
        return Err(MailRefusal::TrialRestricted);
    }
    check_sender_level(ctx, sender_guid, mail)?;
    Ok((cost, item))
}

pub(crate) fn apply_send(
    ctx: &ReducerContext,
    sender_guid: u64,
    mut mail: OutgoingMail,
) -> Result<(), MailRefusal> {
    let (cost, item) = validate_send(ctx, sender_guid, &mail)?;
    let account = crate::helpers::character_account(ctx, sender_guid).unwrap_or_default();
    let recipient = crate::helpers::character_account(ctx, mail.recipient_guid).unwrap_or_default();
    let policy = MailPolicy::read(ctx, mail.cod);
    if policy.threshold != 0 {
        mail.subject = tag_cod_subject(
            mail.subject,
            policy.threshold,
            std::iter::once(account_level(ctx, account)),
        );
    }
    if !allow_send(ctx, sender_guid, account, recipient, &mail, &policy) {
        return Ok(());
    }
    commit_send(ctx, sender_guid, mail, cost, item)
}

pub(crate) fn commit_send(
    ctx: &ReducerContext,
    sender_guid: u64,
    mail: OutgoingMail,
    cost: u32,
    item: ItemSnapshot,
) -> Result<(), MailRefusal> {
    let original = if item.is_empty() {
        None
    } else {
        let row = ctx
            .db
            .game_item_instance()
            .guid()
            .find(mail.item_guid)
            .ok_or(MailRefusal::NotYourItem)?;
        Some(DetachedItem::detach(ctx, row))
    };
    debit_purse(ctx, sender_guid, cost, MailRefusal::NotEnoughMoney)?;
    if mail.cod == 0 && (mail.money > 0 || !item.is_empty()) {
        log_transaction(
            ctx,
            sender_guid,
            mail.recipient_guid,
            mail.item_guid,
            &item,
            mail.money,
            0,
        );
    }
    if mail.cod > 0 && item.is_empty() {
        spacetimedb::log::warn!(
            "[MailCheck] Character {sender_guid} attempted to send COD mail without an item"
        );
    }
    // HandleSendMailCallback delays valuables even between alts. Only returns compare Accounts.
    let delay_secs = if item.is_empty() && mail.money == 0 {
        0
    } else {
        MAIL_DELIVERY_DELAY_SECS
    };
    insert_letter_with_guid(
        ctx,
        mail.item_guid,
        original,
        Letter::from_character(
            sender_guid,
            mail.recipient_guid,
            // The client length limit applies before the server adds the tag.
            mail.subject,
            mail.body,
            mail.money,
            lyracore_shared::mail::cod_at_send(mail.cod, !item.is_empty()),
            item,
        )
        .delayed(
            crate::time::now(ctx).to_micros_since_unix_epoch(),
            delay_secs,
        ),
    )?;
    Ok(())
}

#[table(accessor = game_deleted_mail_item)]
pub struct DeletedMailItem {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub recipient_guid: u64,
    pub item_entry: u32,
    pub stack_count: u32,
}
crate::outside_table_catalog!(game_deleted_mail_item);

fn missing_attachment(mail: &Mail, known: impl FnOnce(u32) -> bool) -> Option<DeletedMailItem> {
    (mail.item_entry != 0 && !known(mail.item_entry)).then_some(DeletedMailItem {
        id: 0,
        recipient_guid: mail.recipient_guid,
        item_entry: mail.item_entry,
        stack_count: mail.item_stack_count,
    })
}

// MasterPlayer::LoadMailedItems also checks undelivered attachments.
pub(crate) fn load_attachments(ctx: &ReducerContext, recipient: u64) {
    let mails = ctx.db.game_mail();
    let lost: Vec<_> = mails
        .by_recipient()
        .filter(recipient)
        .filter_map(|mail| {
            missing_attachment(&mail, |entry| {
                ctx.db.game_item_template().entry().find(entry).is_some()
            })
            .map(|record| (mail, record))
        })
        .collect();
    for (mail, record) in lost {
        spacetimedb::log::error!(
            "mail {}: deleted unknown item {} x{} for {}",
            mail.id,
            record.item_entry,
            record.stack_count,
            recipient
        );
        ctx.db.game_deleted_mail_item().insert(record);
        crate::mail_text::drop_letter_text(ctx, mail.item_text_id);
        clear_mail_item(ctx, mail.id);
    }
}

pub(crate) fn clear_mail_item(ctx: &ReducerContext, mail_id: u64) {
    let mails = ctx.db.game_mail();
    if let Some(row) = mails.id().find(mail_id) {
        mails.id().update(Mail {
            item_entry: 0,
            item_stack_count: 0,
            item_durability: 0,
            item_enchant_id: 0,
            item_soulbound: false,
            random_property_id: 0,
            item_text_id: 0,
            ..row
        });
    }
    release_attachment(ctx, mail_id);
}
pub(crate) fn clear_mail_cod(ctx: &ReducerContext, mail_id: u64) {
    let mails = ctx.db.game_mail();
    if let Some(mut row) = mails.id().find(mail_id) {
        row.cod = 0;
        mails.id().update(row);
    }
}
pub(crate) fn clear_mail_money(ctx: &ReducerContext, mail_id: u64) {
    let mails = ctx.db.game_mail();
    if let Some(mut row) = mails.id().find(mail_id) {
        row.money = 0;
        mails.id().update(row);
    }
}
pub(crate) fn apply_take_money(
    ctx: &ReducerContext,
    recipient_guid: u64,
    mail_id: u64,
) -> Result<(), crate::Refusal> {
    let money = delivered_mail(ctx, mail_id)
        .filter(|mail| mail.recipient_guid == recipient_guid)
        .ok_or(lyracore_shared::mail::NOT_YOUR_MAIL)?
        .money;
    let mut taker = crate::helpers::acting_entity_by_guid(ctx, recipient_guid)
        .ok_or_else(|| lyracore_shared::mail::NOT_IN_WORLD.to_string())?;
    taker.money = taker
        .money
        .checked_add(money)
        .filter(|&sum| sum <= crate::items::MAX_MONEY)
        .ok_or("mail: money cap exceeded")?;
    if money == 0 {
        return Ok(());
    }
    taker.update(ctx);
    clear_mail_money(ctx, mail_id);
    Ok(())
}
pub(crate) fn apply_take_item(
    ctx: &ReducerContext,
    recipient_guid: u64,
    mail_id: u64,
) -> Result<(), MailRefusal> {
    let row = delivered_mail(ctx, mail_id)
        .filter(|mail| mail.recipient_guid == recipient_guid)
        .ok_or_else(|| lyracore_shared::mail::NOT_YOUR_MAIL.to_string())?;
    if row.item_entry == 0 {
        return Err(lyracore_shared::mail::NOTHING_TO_TAKE.to_string().into());
    }
    let settlement = lyracore_shared::mail::cod_settlement(
        row.cod,
        row.sender_guid,
        &row.subject,
        row.recipient_guid,
    );
    if let Some(s) = &settlement {
        debit_purse(ctx, s.payer_guid, s.copper, MailRefusal::CodNotAffordable)?;
    }
    let attached = ItemSnapshot {
        dynflags: attached_dynflags(ctx, mail_id),
        ..row.snapshot()
    };
    let item_guid = attached_guid(ctx, mail_id);
    grant_snapshot(ctx, recipient_guid, item_guid, &attached)?;
    clear_mail_item(ctx, mail_id);
    if let Some(s) = settlement {
        log_transaction(
            ctx,
            row.sender_guid,
            recipient_guid,
            item_guid,
            &attached,
            0,
            s.copper,
        );
        // HandleMailTakeItem clears the price without changing the original expiry.
        if crate::mail_timer::read_deadline(ctx, mail_id).is_none() {
            crate::mail_timer::set_deadline(ctx, &row, crate::mail_timer::expires_at(&row));
        }
        clear_mail_cod(ctx, mail_id);
        insert_letter(
            ctx,
            Letter::from_character(
                s.payer_guid,
                s.payee_guid,
                s.subject,
                String::new(),
                s.copper,
                0,
                ItemSnapshot::default(),
            )
            .into_cod_payment(),
        );
    }
    Ok(())
}
pub(crate) fn apply_mark_read(
    ctx: &ReducerContext,
    recipient_guid: u64,
    mail_id: u64,
) -> Result<(), crate::Refusal> {
    let row = ctx
        .db
        .game_mail()
        .id()
        .find(mail_id)
        .filter(|m| m.recipient_guid == recipient_guid)
        .ok_or_else(|| lyracore_shared::mail::NOT_YOUR_MAIL.to_string())?;
    crate::mail_timer::mark_read(ctx, &row);
    if !row.was_read {
        ctx.db.game_mail().id().update(Mail {
            was_read: true,
            ..row
        });
    }
    Ok(())
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DeletePlan {
    Acknowledge,
    CodPriced,
    Delete,
}
fn plan_delete(row: Option<&Mail>, caller_guid: u64) -> DeletePlan {
    match row.filter(|mail| mail.recipient_guid == caller_guid) {
        None => DeletePlan::Acknowledge,
        Some(m) if m.cod > 0 => DeletePlan::CodPriced,
        Some(_) => DeletePlan::Delete,
    }
}
pub(crate) fn apply_delete(
    ctx: &ReducerContext,
    recipient_guid: u64,
    mail_id: u64,
) -> Result<(), crate::Refusal> {
    // HandleMailDelete looks up the recipient's mail by ID even before delivery.
    let row = ctx.db.game_mail().id().find(mail_id);
    match plan_delete(row.as_ref(), recipient_guid) {
        DeletePlan::Acknowledge => Ok(()),
        DeletePlan::CodPriced => Err(lyracore_shared::mail::COD_MAIL_UNDELETABLE.into()),
        DeletePlan::Delete => {
            delete_mail(ctx, mail_id);
            Ok(())
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ReturnPlan {
    NotYours,
    NoCharacterSender,
    Discard,
    Return,
}
pub(crate) fn plan_return(row: Option<&Mail>, caller_guid: u64) -> ReturnPlan {
    let Some(row) = row.filter(|m| m.recipient_guid == caller_guid) else {
        return ReturnPlan::NotYours;
    };
    match row.sender() {
        MailSender::Character(guid) if guid != 0 => ReturnPlan::Return,
        MailSender::Creature(_) => ReturnPlan::Discard,
        _ => ReturnPlan::NoCharacterSender,
    }
}
pub(crate) fn apply_return(
    ctx: &ReducerContext,
    recipient_guid: u64,
    mail_id: u64,
) -> Result<(), crate::Refusal> {
    let same_account = delivered_mail(ctx, mail_id)
        .is_some_and(|mail| same_account(ctx, recipient_guid, mail.sender_guid));
    return_to_sender(ctx, recipient_guid, mail_id, same_account)
}

fn return_to_sender(
    ctx: &ReducerContext,
    recipient_guid: u64,
    mail_id: u64,
    same_account: bool,
) -> Result<(), crate::Refusal> {
    let row = delivered_mail(ctx, mail_id);
    match plan_return(row.as_ref(), recipient_guid) {
        ReturnPlan::NotYours => return Err(lyracore_shared::mail::NOT_YOUR_MAIL.into()),
        ReturnPlan::NoCharacterSender => {
            return Err(lyracore_shared::mail::NO_SENDER_TO_RETURN_TO.into())
        }
        ReturnPlan::Discard => {
            delete_mail(ctx, mail_id);
            return Ok(());
        }
        ReturnPlan::Return => {}
    }
    let row = row.expect("Return is only reachable with a row");
    let delay_secs = return_delay_secs(!row.snapshot().is_empty(), same_account);
    // A stale delete must not match a letter returned to its original recipient.
    let flags = attached_dynflags(ctx, mail_id);
    let item_guid = attached_guid(ctx, mail_id);
    let original = remove_mail(ctx, mail_id);
    let back = store_letter(ctx, returned_after(ctx, row, delay_secs));
    attach_item(ctx, &back, item_guid, original)?;
    attach_dynflags(ctx, back.id, flags);
    deliver_or_route(ctx, &back);
    Ok(())
}
pub(crate) fn send_back(ctx: &ReducerContext, row: Mail, delay_secs: u32) {
    crate::mail_timer::clear_deadline(ctx, row.id);
    let back = returned_after(ctx, row, delay_secs);
    let back = ctx.db.game_mail().id().update(back);
    let guid = attached_guid(ctx, back.id);
    if let Some(original) = DetachedItem::take(ctx, guid) {
        original
            .hold(ctx, guid, back.recipient_guid, back.item_text_id)
            .expect("return keeps the Item GUID");
    }
    deliver_or_route(ctx, &back);
}

pub(crate) fn returned_after(ctx: &ReducerContext, row: Mail, delay_secs: u32) -> Mail {
    let arrives = Timestamp::from_micros_since_unix_epoch(after_delay(
        crate::time::now(ctx).to_micros_since_unix_epoch(),
        delay_secs,
    ));
    returned(row, arrives)
}
fn can_return_automatically(mail: &Mail) -> bool {
    mail.check_flags & CHECK_MASK_RETURNED == 0
        && plan_return(Some(mail), mail.recipient_guid) == ReturnPlan::Return
}
// vmangos Player::DeleteFromDB returns only a Character's Mail that has an item and a price.
fn returns_at_deletion(mail: &Mail) -> bool {
    can_return_automatically(mail) && !mail.snapshot().is_empty() && mail.cod > 0
}
/// Sends back a deleted Character's priced item Mail; call before `drop_character_letters`.
pub(crate) fn return_before_deletion(ctx: &ReducerContext, character_guid: u64) {
    // A split Realm drops a Returned Mail for a deleted sender where it routes the parcel.
    let one_shard = crate::peer::realm_shard(ctx).is_none();
    let returning: Vec<Mail> = ctx
        .db
        .game_mail()
        .by_recipient()
        .filter(&character_guid)
        .filter(returns_at_deletion)
        .collect();
    for mail in returning {
        if one_shard && crate::helpers::character_by_guid(ctx, mail.sender_guid).is_none() {
            continue;
        }
        let same_account = same_account(ctx, character_guid, mail.sender_guid);
        send_back(ctx, mail, return_delay_secs(true, same_account));
    }
}
pub(crate) fn deletion_return_delay(mail: &Mail, same_account: bool) -> Option<u32> {
    returns_at_deletion(mail).then(|| return_delay_secs(true, same_account))
}

pub(crate) fn delete_mail(ctx: &ReducerContext, mail_id: u64) {
    if let Some(row) = ctx.db.game_mail().id().find(mail_id) {
        crate::mail_text::drop_letter_text(ctx, row.item_text_id);
    }
    remove_mail(ctx, mail_id);
}
fn release_attachment(ctx: &ReducerContext, mail_id: u64) -> Option<DetachedItem> {
    let original = DetachedItem::take(ctx, attached_guid(ctx, mail_id));
    ctx.db.game_mail_item_guid().mail_id().delete(mail_id);
    ctx.db.game_mail_dynflags().mail_id().delete(mail_id);
    original
}
fn remove_mail(ctx: &ReducerContext, mail_id: u64) -> Option<DetachedItem> {
    ctx.db.game_mail().id().delete(mail_id);
    crate::mail_timer::clear_deadline(ctx, mail_id);
    crate::mail_timer::stop(ctx, mail_id);
    release_attachment(ctx, mail_id)
}
pub(crate) fn returned(row: Mail, arrives: Timestamp) -> Mail {
    Mail {
        recipient_guid: row.sender_guid,
        sender_guid: row.recipient_guid,
        was_read: false,
        cod: 0,
        check_flags: CHECK_MASK_RETURNED,
        deliver_micros: arrives.to_micros_since_unix_epoch(),
        ..row
    }
}
/// Removes up to `count` of a Character's oldest letters so a Character too large to move can move;
/// read `docs/danger-zones.md#a-character-too-large-to-move` first. A plain letter is deleted with
/// its Mail Timer and Item Text. A letter with an item, copper or cash on delivery is skipped, or
/// with `include_valuables` returned to its sender; one nobody can take back is always skipped.
#[reducer]
pub fn operator_delete_oldest_mail(
    ctx: &ReducerContext,
    character_guid: u64,
    count: u32,
    include_valuables: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if crate::transfer::is_in_transit(ctx, character_guid) {
        return Err("the Character is in a Transfer".into());
    }
    let mut letters: Vec<Mail> = ctx
        .db
        .game_mail()
        .by_recipient()
        .filter(&character_guid)
        .collect();
    letters.sort_by_key(|mail| (mail.created_at, mail.id));
    let (mut deleted, mut returned) = (0usize, 0usize);
    for mail in letters {
        if deleted + returned == count as usize {
            break;
        }
        let valuable = !mail.snapshot().is_empty() || mail.money > 0 || mail.cod > 0;
        if !valuable {
            delete_mail(ctx, mail.id);
            deleted += 1;
        } else if include_valuables
            && can_return_automatically(&mail)
            && apply_return(ctx, character_guid, mail.id).is_ok()
        {
            returned += 1;
        }
    }
    crate::native::forget_transfer_measurement(character_guid);
    spacetimedb::log::warn!(
        "Operator removed Character {character_guid}'s oldest letters: {deleted} deleted, \
         {returned} returned to their senders"
    );
    Ok(())
}
#[reducer]
pub fn realm_mail_mark_read(
    ctx: &ReducerContext,
    request_actor: crate::account_ownership::SessionActor,
    mail_id: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let recipient_guid = crate::account_ownership::require_actor(ctx, request_actor)?;
    Ok(apply_mark_read(ctx, recipient_guid, mail_id)?)
}
#[reducer]
#[allow(clippy::too_many_arguments)]
pub fn realm_mail_send(
    ctx: &ReducerContext,
    request_actor: crate::account_ownership::SessionActor,
    recipient_guid: u64,
    subject: String,
    body: String,
    money: u32,
    cod: u32,
    item_guid: u64,
    same_account: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let sender_guid = crate::account_ownership::require_actor(ctx, request_actor)?;
    // Keep the reducer signature compatible with existing callers.
    let _ = same_account;
    let mail = OutgoingMail {
        recipient_guid,
        subject,
        body,
        money,
        cod,
        item_guid,
    };
    if let Some(realm) = crate::peer::realm_shard(ctx) {
        validate_send(ctx, sender_guid, &mail).map_err(String::from)?;
        return crate::native::realm_mail::submit(
            ctx,
            realm,
            request_actor,
            None,
            mail,
            crate::native::realm_mail::Decision::Send,
        );
    }
    apply_send(ctx, sender_guid, mail).map_err(String::from)
}
#[reducer]
pub fn realm_mail_take_item(
    ctx: &ReducerContext,
    request_actor: crate::account_ownership::SessionActor,
    mail_id: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let recipient_guid = crate::account_ownership::require_actor(ctx, request_actor)?;
    apply_take_item(ctx, recipient_guid, mail_id).map_err(String::from)
}
#[reducer]
pub fn realm_mail_take_money(
    ctx: &ReducerContext,
    request_actor: crate::account_ownership::SessionActor,
    mail_id: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let recipient_guid = crate::account_ownership::require_actor(ctx, request_actor)?;
    Ok(apply_take_money(ctx, recipient_guid, mail_id)?)
}
#[reducer]
pub fn realm_mail_delete(
    ctx: &ReducerContext,
    request_actor: crate::account_ownership::SessionActor,
    mail_id: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let recipient_guid = crate::account_ownership::require_actor(ctx, request_actor)?;
    Ok(apply_delete(ctx, recipient_guid, mail_id)?)
}
#[reducer]
pub fn realm_mail_return(
    ctx: &ReducerContext,
    request_actor: crate::account_ownership::SessionActor,
    mail_id: u64,
    same_account: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let recipient_guid = crate::account_ownership::require_actor(ctx, request_actor)?;
    Ok(return_to_sender(
        ctx,
        recipient_guid,
        mail_id,
        same_account,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(recipient_guid: u64, sender: MailSender) -> Mail {
        let (sender_kind, sender_guid, sender_entry) = sender.columns();
        Mail {
            id: 1,
            recipient_guid,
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
            created_at: Timestamp::from_micros_since_unix_epoch(1_000_000),
            random_property_id: 0,
            sender_kind,
            sender_entry,
            check_flags: 0,
            mail_template_id: 0,
            deliver_micros: 0,
            item_text_id: 0,
        }
    }

    #[test]
    fn unknown_mailed_items_record_the_recipient_entry_and_entire_stack_for_recovery() {
        let mut mail = row(7, MailSender::Character(9));
        mail.item_entry = 8383;
        mail.item_stack_count = 12;
        let lost = missing_attachment(&mail, |_| false).unwrap();
        assert_eq!(
            (lost.recipient_guid, lost.item_entry, lost.stack_count),
            (7, 8383, 12)
        );
        assert!(missing_attachment(&mail, |entry| entry == 8383).is_none());
        mail.item_entry = 0;
        assert!(missing_attachment(&mail, |_| false).is_none());
    }

    #[test]
    fn returning_a_mail_is_refused_for_a_caller_who_is_not_the_recipient() {
        let mail = row(7, MailSender::Character(9));
        assert_eq!(plan_return(Some(&mail), 7), ReturnPlan::Return);
        assert_eq!(plan_return(Some(&mail), 8), ReturnPlan::NotYours);
        assert_eq!(plan_return(None, 7), ReturnPlan::NotYours);
    }

    #[test]
    fn only_the_recipient_can_discard_a_creature_letter_by_returning_it() {
        let mail = row(7, MailSender::Creature(11_811));
        assert_eq!(plan_return(Some(&mail), 7), ReturnPlan::Discard);
        assert_eq!(plan_return(Some(&mail), 8), ReturnPlan::NotYours);
        assert!(!can_return_automatically(&mail));
    }

    #[test]
    fn only_a_mail_from_a_character_with_a_guid_can_be_returned() {
        for sender in [
            MailSender::Character(0),
            MailSender::AuctionHouse(7),
            MailSender::Gameobject(176_582),
        ] {
            assert_eq!(
                plan_return(Some(&row(7, sender)), 7),
                ReturnPlan::NoCharacterSender,
                "{sender:?} has nobody to take the mail back"
            );
        }
    }

    #[test]
    fn a_returned_item_can_be_returned_by_request_but_is_deleted_at_expiry() {
        let returned = Mail {
            item_entry: 509_0001,
            item_stack_count: 1,
            check_flags: CHECK_MASK_RETURNED,
            ..row(7, MailSender::Character(9))
        };
        assert_eq!(plan_return(Some(&returned), 7), ReturnPlan::Return);
        assert!(!can_return_automatically(&returned));
        assert_eq!(
            crate::mail_timer::expiry_of(&returned),
            crate::mail_timer::Expiry::Delete
        );
        let with_body = Mail {
            check_flags: lyracore_shared::mail::CHECK_MASK_HAS_BODY,
            ..row(7, MailSender::Character(9))
        };
        assert_eq!(plan_return(Some(&with_body), 7), ReturnPlan::Return);
    }

    #[test]
    fn a_mail_with_a_cash_on_delivery_price_cannot_be_deleted() {
        let priced = Mail {
            cod: 250,
            ..row(7, MailSender::Character(9))
        };
        assert_eq!(plan_delete(Some(&priced), 7), DeletePlan::CodPriced);
        let paid = row(7, MailSender::Character(9));
        assert_eq!(plan_delete(Some(&paid), 7), DeletePlan::Delete);
        assert_eq!(plan_delete(Some(&priced), 8), DeletePlan::Acknowledge);
        assert_eq!(plan_delete(Some(&paid), 8), DeletePlan::Acknowledge);
        assert_eq!(plan_delete(None, 7), DeletePlan::Acknowledge);
    }

    #[test]
    fn only_a_characters_priced_item_mail_goes_back_when_its_recipient_is_deleted() {
        let priced = |sender| Mail {
            item_entry: 509_0001,
            item_stack_count: 1,
            cod: 250,
            ..row(7, sender)
        };
        assert!(returns_at_deletion(&priced(MailSender::Character(9))));
        let unpriced = Mail {
            cod: 0,
            money: 100,
            ..priced(MailSender::Character(9))
        };
        let no_item = Mail {
            item_entry: 0,
            item_stack_count: 0,
            ..priced(MailSender::Character(9))
        };
        for mail in [
            unpriced,
            no_item,
            priced(MailSender::Character(0)),
            priced(MailSender::Creature(11_811)),
            priced(MailSender::AuctionHouse(7)),
        ] {
            assert!(!returns_at_deletion(&mail), "{:?}", mail.sender());
        }
    }

    #[test]
    fn a_parcel_in_flight_at_deletion_returns_only_a_priced_item_with_the_account_delay() {
        let mut parcel = Mail {
            money: 100,
            ..row(7, MailSender::Character(9))
        };
        assert_eq!(deletion_return_delay(&parcel, false), None);
        parcel.item_entry = 5043;
        parcel.item_stack_count = 1;
        assert_eq!(deletion_return_delay(&parcel, false), None);
        parcel.cod = 250;
        assert_eq!(deletion_return_delay(&parcel, true), Some(0));
        assert_eq!(deletion_return_delay(&parcel, false), Some(3600));
        parcel.check_flags = CHECK_MASK_RETURNED;
        assert_eq!(deletion_return_delay(&parcel, false), None);
    }

    #[test]
    fn a_mail_spam_report_identifies_the_full_message_without_exposing_the_body() {
        let report = spam_report(7, 9, "123456789012345678901234567890hidden", 41);
        assert!(report.contains("character 7 sending to character 9"));
        assert!(report.ends_with("[log #41]"));
        assert!(!report.contains("hidden"));
    }

    #[test]
    fn a_mail_is_hidden_from_its_recipient_until_its_delivery_instant() {
        let now = Timestamp::from_micros_since_unix_epoch(5_000_000);
        let at = |deliver_micros| Mail {
            deliver_micros,
            ..row(7, MailSender::Character(9))
        };
        assert!(at(0).is_delivered(now), "0 means delivered at creation");
        assert!(at(5_000_000).is_delivered(now));
        assert!(!at(5_000_001).is_delivered(now));
    }

    #[test]
    fn a_row_written_before_the_sender_columns_is_a_character_mail() {
        assert_eq!(
            row(7, MailSender::Character(9)).sender(),
            MailSender::Character(9)
        );
    }

    #[test]
    fn a_character_letter_is_marked_as_having_a_body_or_as_already_copied() {
        let letter = |body: &str| {
            Letter::from_character(
                9,
                7,
                "Hi".into(),
                body.into(),
                0,
                0,
                ItemSnapshot::default(),
            )
        };
        assert_eq!(letter("meet me at the gate").check_flags, 0x10);
        assert_eq!(letter("").check_flags, 0x04);
        assert_eq!(letter("").sender, MailSender::Character(9));
        assert_eq!(
            letter("").deliver_micros,
            0,
            "a character letter arrives at once"
        );
    }

    #[test]
    fn mail_spam_excerpt_stops_before_a_split_character_and_escapes_chat_controls() {
        let prefix = "a".repeat(29);
        assert_eq!(spam_excerpt(&format!("{prefix}øtail")), prefix);
        assert_eq!(spam_excerpt("|Hitem:1\nend"), "||Hitem:1 end");
        assert_eq!(spam_excerpt(&"a".repeat(31)), "a".repeat(30));
    }

    #[test]
    fn cod_tag_uses_the_highest_account_level_and_a_strict_threshold() {
        let subject = "x".repeat(64);
        for (threshold, levels, tagged) in [
            (0, [1, 2], false),
            (10, [9, 1], true),
            (10, [1, 10], false),
            (10, [60, 1], false),
        ] {
            let expected = if tagged {
                format!("(COD) {subject}")
            } else {
                subject.clone()
            };
            assert_eq!(
                tag_cod_subject(subject.clone(), threshold, levels.into_iter()),
                expected
            );
        }
    }

    #[test]
    fn a_cod_payment_keeps_the_letters_subject_and_carries_only_the_payment_bit() {
        let payment = Letter::from_character(
            22,
            11,
            "Your sword".into(),
            String::new(),
            250,
            0,
            ItemSnapshot::default(),
        )
        .into_cod_payment();
        assert_eq!(payment.subject, "Your sword");
        assert_eq!(payment.check_flags, 0x08);
        assert_eq!(payment.money, 250);
    }

    #[test]
    fn a_returned_mail_goes_back_unread_unpriced_and_marked_returned_from_now() {
        let priced = Mail {
            money: 100,
            cod: 250,
            item_entry: 509_0001,
            item_stack_count: 1,
            was_read: true,
            check_flags: lyracore_shared::mail::CHECK_MASK_HAS_BODY,
            ..row(7, MailSender::Character(9))
        };
        let now = Timestamp::from_micros_since_unix_epoch(5_000_000);

        let back = returned(priced, now);

        assert_eq!((back.recipient_guid, back.sender_guid), (9, 7));
        assert!(!back.was_read);
        assert_eq!(
            back.cod, 0,
            "a surviving price would charge the seller for their own item"
        );
        assert_eq!(
            back.check_flags, 0x02,
            "RETURNED only (cmangos Mail.cpp:264)"
        );
        assert_eq!(
            (back.money, back.item_entry, back.item_stack_count),
            (100, 509_0001, 1),
            "the copper and the item travel back"
        );
        assert_eq!(
            lyracore_shared::mail::expires_at_secs(
                back.created_at.to_micros_since_unix_epoch() / 1_000_000,
                back.deliver_micros / 1_000_000,
                back.cod,
            ),
            5 + 30 * 86_400,
            "30 days from the return (cmangos Mail.cpp:299-313)"
        );
    }

    #[test]
    fn only_an_item_returned_to_another_account_waits_an_hour() {
        assert_eq!(
            return_delay_secs(true, false),
            3_600,
            "an item returned to another Account"
        );
        assert_eq!(return_delay_secs(true, true), 0, "an item to an alt");
        assert_eq!(
            return_delay_secs(false, false),
            0,
            "copper or text to another Account"
        );
        assert_eq!(
            return_delay_secs(false, true),
            0,
            "copper or text to an alt"
        );
    }

    #[test]
    fn a_delayed_letter_arrives_after_its_delay_and_an_undelayed_one_from_creation() {
        let letter = || {
            Letter::from_character(
                9,
                7,
                "Your sword".into(),
                String::new(),
                0,
                250,
                ItemSnapshot::default(),
            )
        };
        assert_eq!(
            letter().delayed(5_000_000, 3_600).deliver_micros,
            3_605_000_000
        );
        assert_eq!(letter().delayed(5_000_000, 0).deliver_micros, 0);
    }

    #[test]
    fn a_mail_returned_with_a_delay_arrives_after_it_and_lives_thirty_days_from_then() {
        let with_item = Mail {
            item_entry: 509_0001,
            item_stack_count: 1,
            ..row(7, MailSender::Character(9))
        };
        let arrives = Timestamp::from_micros_since_unix_epoch(5_000_000 + 3_600_000_000);

        let back = returned(with_item, arrives);

        assert_eq!(back.deliver_micros, 3_605_000_000);
        assert!(!back.is_delivered(Timestamp::from_micros_since_unix_epoch(3_604_999_999)));
        assert_eq!(
            crate::mail_timer::expires_at(&back),
            Timestamp::from_micros_since_unix_epoch((3_605 + 30 * 86_400) * 1_000_000),
            "cmangos Mail.cpp:299-313 counts the 30 days from the delivery"
        );
    }
}
