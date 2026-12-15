use std::collections::{HashMap, HashSet};

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};

use crate::read::{
    Ban, LegacyAccount, LegacyCharacter, LegacyGuild, LegacyItem, LegacyLetter, LegacyPosition,
    WRAPPED_FLAG,
};

// Older plans omit power4 and otherwise start with fresh vitals.
fn legacy_hidden_energy() -> u32 {
    100
}

pub(crate) const PLAN_FORMAT_VERSION: u32 = 5;
// Linux limits one argv string to 128 KiB; `spacetime call` passes each argument as one.
const MAX_REDUCER_ARGUMENT_BYTES: usize = 120_000;
const SOULBOUND_FLAG: u32 = 0x1;
const UNLOCKED_FLAG: u32 = 0x4;
const VISIBLE_FLAG: u32 = 0x1;
const AT_WAR_FLAG: u32 = 0x2;
const INACTIVE_FLAG: u32 = 0x20;
const ACTION_BUTTONS: u8 = 120;
// Preserve the purchased count through the last row of BankBagSlotPrices.dbc.
const MAX_BANK_BAG_SLOTS: u8 = 12;
const QUEST_STATUS_COMPLETE: u32 = 1;
const QUEST_STATUS_INCOMPLETE: u32 = 3;
const QUEST_STATUS_FAILED: u32 = 5;
const ENCHANTMENT_WORDS_PER_SLOT: usize = 3;
const TEMPORARY_ENCHANTMENT_SLOT: usize = 1;
const HUNTER_CLASS: u8 = 3;
// Vanilla MaNGOS pet slots: 0 active, 1 and 2 stabled, 100 dismissed.
const ACTIVE_PET_SLOT: u32 = 0;
const STABLE_SLOTS: std::ops::RangeInclusive<u32> = 1..=2;
const SOCIAL_FLAG_FRIEND: u32 = 0x1;
const SOCIAL_FLAG_IGNORED: u32 = 0x2;
const MAX_FRIENDS: usize = 50;
const MAX_IGNORED: usize = 25;
const MAIL_NORMAL: u8 = 0;
const MAIL_AUCTION: u8 = 2;
const MAIL_CREATURE: u8 = 3;
const MAIL_GAMEOBJECT: u8 = 4;

// SATS JSON for Option: {"some": value} or {"none": []}.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum SatsOption<T> {
    #[serde(rename = "some")]
    Some(T),
    #[serde(rename = "none")]
    None([(); 0]),
}

impl<T> Default for SatsOption<T> {
    fn default() -> Self {
        Self::None([])
    }
}

impl<T> From<Option<T>> for SatsOption<T> {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::None([]), Self::Some)
    }
}

// Field names and order match module/src/character_migration.rs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct MigratedAccount {
    pub(crate) username: String,
    pub(crate) salt: String,
    pub(crate) verifier: String,
    pub(crate) banned: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct MigratedPosition {
    pub(crate) map_id: u32,
    pub(crate) zone_id: u32,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) z: f32,
    pub(crate) orientation: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MigratedBagSlot {
    pub(crate) bag_slot: u8,
    pub(crate) slot: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MigratedItemLocation {
    Slot(u8),
    Bag(MigratedBagSlot),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MigratedGift {
    pub(crate) entry: u32,
    pub(crate) unlocked: bool,
    pub(crate) creator_source_guid: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MigratedItem {
    pub(crate) entry: u32,
    pub(crate) location: MigratedItemLocation,
    pub(crate) stack_count: u32,
    pub(crate) durability: u32,
    pub(crate) enchant_id: u32,
    pub(crate) random_property_id: u32,
    pub(crate) soulbound: bool,
    pub(crate) text: SatsOption<String>,
    #[serde(default)]
    pub(crate) unlocked: bool,
    #[serde(default)]
    pub(crate) gift: SatsOption<MigratedGift>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct MigratedAttachment {
    pub(crate) entry: u32,
    pub(crate) stack_count: u32,
    pub(crate) durability: u32,
    pub(crate) enchant_id: u32,
    pub(crate) random_property_id: u32,
    pub(crate) soulbound: bool,
    pub(crate) text: SatsOption<String>,
    #[serde(default)]
    pub(crate) unlocked: bool,
    #[serde(default)]
    pub(crate) gift: SatsOption<MigratedGift>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct LetterMigration {
    pub(crate) source: String,
    pub(crate) source_mail_id: u64,
    pub(crate) source_item_guid: u64,
    pub(crate) recipient_source_guid: u64,
    pub(crate) sender_kind: u8,
    pub(crate) sender_source_guid: u64,
    pub(crate) sender_entry: u32,
    pub(crate) subject: String,
    pub(crate) body: String,
    pub(crate) attachment: SatsOption<MigratedAttachment>,
    pub(crate) money: u32,
    pub(crate) cod: u32,
    pub(crate) checked: u32,
    pub(crate) mail_template_id: u32,
    pub(crate) expire_secs: u64,
    pub(crate) deliver_secs: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MigratedPetCooldown {
    pub(crate) spell_id: u32,
    pub(crate) ready_at_secs: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MigratedPetAura {
    /// One-based index in the migration inventory, or zero for no carried cast Item.
    pub(crate) cast_item: u32,
    pub(crate) self_cast: bool,
    pub(crate) caster_guid: u64,
    pub(crate) spell_id: u32,
    pub(crate) effect_index: u8,
    pub(crate) amount: i32,
    pub(crate) period_ms: u32,
    pub(crate) stacks: u8,
    pub(crate) charges: u8,
    pub(crate) max_duration_ms: i32,
    pub(crate) duration_ms: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MigratedHunterPet {
    pub(crate) creature_entry: u32,
    pub(crate) name: String,
    pub(crate) rename_allowed: bool,
    pub(crate) level: u32,
    pub(crate) xp: u32,
    pub(crate) loyalty_level: u8,
    pub(crate) loyalty_progress: u32,
    #[serde(default)]
    pub(crate) training_points: i32,
    pub(crate) happiness: u32,
    /// Each `spell | active << 24`, as the source's `pet_spell` holds them.
    #[serde(default)]
    pub(crate) spells: Vec<u32>,
    /// The ten bar buttons, each `action | state << 24`; empty for a new bar.
    #[serde(default)]
    pub(crate) buttons: Vec<u32>,
    #[serde(default)]
    pub(crate) react_state: u8,
    /// What the pet's last untraining cost in copper, and when, in Unix seconds.
    #[serde(default)]
    pub(crate) untrain_cost: u32,
    #[serde(default)]
    pub(crate) untrained_at_secs: u64,
    #[serde(default)]
    pub(crate) saved_at_secs: u64,
    #[serde(default)]
    pub(crate) cooldowns: Vec<MigratedPetCooldown>,
    #[serde(default)]
    pub(crate) auras: Vec<MigratedPetAura>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MigratedSkill {
    pub(crate) skill_line: u32,
    pub(crate) current: u16,
    pub(crate) max_rank: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MigratedReputation {
    pub(crate) faction_id: u32,
    pub(crate) earned_standing: i32,
    pub(crate) at_war: bool,
    pub(crate) inactive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MigratedAction {
    pub(crate) button: u8,
    pub(crate) action: u32,
    pub(crate) action_type: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MigratedQuestLogEntry {
    pub(crate) event_credit: bool,
    pub(crate) failed: bool,
    pub(crate) deadline_secs: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct MigratedQuest {
    pub(crate) quest_entry: u32,
    pub(crate) rewarded: bool,
    pub(crate) log: SatsOption<MigratedQuestLogEntry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CharacterMigration {
    pub(crate) source: String,
    pub(crate) source_guid: u64,
    pub(crate) account: MigratedAccount,
    pub(crate) name: String,
    pub(crate) race: u8,
    pub(crate) class: u8,
    pub(crate) gender: u8,
    pub(crate) skin: u8,
    pub(crate) face: u8,
    pub(crate) hair_style: u8,
    pub(crate) hair_color: u8,
    pub(crate) facial_hair: u8,
    pub(crate) level: u8,
    pub(crate) xp: u32,
    pub(crate) money: u32,
    pub(crate) position: SatsOption<MigratedPosition>,
    pub(crate) home: MigratedPosition,
    pub(crate) played_total_secs: u32,
    pub(crate) played_level_secs: u32,
    #[serde(default = "legacy_hidden_energy")]
    pub(crate) hidden_energy: u32,
    pub(crate) rested_xp: u32,
    pub(crate) logout_resting: bool,
    pub(crate) last_logout_secs: u64,
    pub(crate) bank_bag_slots: u8,
    pub(crate) watched_faction_index: i32,
    pub(crate) items: Vec<MigratedItem>,
    pub(crate) spells: Vec<u32>,
    pub(crate) skills: Vec<MigratedSkill>,
    pub(crate) reputations: Vec<MigratedReputation>,
    pub(crate) actions: Vec<MigratedAction>,
    pub(crate) quests: Vec<MigratedQuest>,
    pub(crate) explored_zones: Vec<u32>,
    pub(crate) taxi_nodes: Vec<u32>,
    pub(crate) hunter_pet: SatsOption<MigratedHunterPet>,
    // Absent from a plan written before this field: nothing is hidden.
    #[serde(default)]
    pub(crate) hide_equipment_flags: u32,
    // Absent from a plan written before these fields: the Character arrives unflagged.
    #[serde(default)]
    pub(crate) pvp_flagged: bool,
    #[serde(default)]
    pub(crate) pvp_desired: bool,
    // Absent from a plan written before these fields: no chosen ammunition, no extra action bars.
    #[serde(default)]
    pub(crate) ammo_id: u32,
    #[serde(default)]
    pub(crate) action_bars: u8,
    #[serde(default)]
    pub(crate) honor: crate::read::MigratedHonor,
    #[serde(default)]
    pub(crate) ticket: SatsOption<crate::read::MigratedTicket>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MigratedContact {
    pub(crate) target_source_guid: u64,
    pub(crate) ignore: bool,
}

// The arguments of one migrate_contacts call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ContactsMigration {
    pub(crate) source: String,
    pub(crate) source_guid: u64,
    pub(crate) contacts: Vec<MigratedContact>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MigratedGuildRank {
    pub(crate) rank_id: u32,
    pub(crate) name: String,
    pub(crate) rights: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MigratedGuildMember {
    pub(crate) source_guid: u64,
    pub(crate) rank_id: u32,
    pub(crate) public_note: String,
    pub(crate) officer_note: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct GuildMigration {
    pub(crate) source: String,
    pub(crate) source_guild_id: u64,
    pub(crate) name: String,
    pub(crate) leader_source_guid: u64,
    pub(crate) motd: String,
    pub(crate) info: String,
    pub(crate) emblem_style: u32,
    pub(crate) emblem_color: u32,
    pub(crate) border_style: u32,
    pub(crate) border_color: u32,
    pub(crate) background_color: u32,
    pub(crate) ranks: Vec<MigratedGuildRank>,
    pub(crate) members: Vec<MigratedGuildMember>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Refused,
    Skipped,
    Dropped,
    Changed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Finding {
    pub(crate) subject: String,
    pub(crate) outcome: Outcome,
    pub(crate) detail: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PreferenceOwner {
    Account(MigratedAccount),
    Character(u64),
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Preferences {
    pub(crate) owner: PreferenceOwner,
    pub(crate) tutorials: Option<[u32; 8]>,
    pub(crate) sections: std::collections::BTreeMap<u8, Vec<u8>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Plan {
    pub(crate) format_version: u32,
    pub(crate) source: String,
    pub(crate) accounts: Vec<MigratedAccount>,
    pub(crate) characters: Vec<CharacterMigration>,
    #[serde(default)]
    pub(crate) preferences: Vec<Preferences>,
    #[serde(default)]
    pub(crate) honor_victims: std::collections::BTreeMap<u64, Vec<crate::read::MigratedVictim>>,
    pub(crate) letters: Vec<LetterMigration>,
    #[serde(default)]
    pub(crate) restorations: Vec<crate::read::Restoration>,
    pub(crate) contacts: Vec<ContactsMigration>,
    pub(crate) guilds: Vec<GuildMigration>,
    pub(crate) findings: Vec<Finding>,
}

// What the target Shard already holds; plans refer only to content it has.
#[derive(Debug, Default)]
pub(crate) struct Catalogue {
    pub(crate) items: HashSet<u32>,
    pub(crate) spells: HashSet<u32>,
    pub(crate) skills: HashSet<u32>,
    pub(crate) reputation_factions: HashSet<u32>,
    pub(crate) quests: HashSet<u32>,
    pub(crate) area_bits: HashSet<u32>,
    pub(crate) taxi_nodes: HashSet<u32>,
    pub(crate) maps: HashSet<u32>,
    pub(crate) continents: HashSet<u32>,
    pub(crate) beasts: HashSet<u32>,
    pub(crate) character_names: HashSet<String>,
    // Upper-case username to little-endian salt and verifier hex.
    pub(crate) accounts: HashMap<String, (String, String)>,
    pub(crate) migrated: HashSet<String>,
    // The migrated keys whose Character still exists.
    pub(crate) live_migrated: HashSet<String>,
}

impl Catalogue {
    pub(crate) fn migrated_guids(&self, source: &str) -> HashSet<u64> {
        let prefix = format!("{source}/");
        self.live_migrated
            .iter()
            .filter_map(|key| key.strip_prefix(&prefix)?.parse().ok())
            .collect()
    }
}

// realmd stores big-endian hex without leading zeros; the Module wants 32 little-endian bytes.
pub(crate) fn little_endian_hex(big_endian_hex: &str) -> Option<String> {
    let digits = big_endian_hex.trim();
    if digits.is_empty() || digits.len() > 64 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let padded = format!("{digits:0>64}").to_ascii_lowercase();
    let bytes: Vec<&str> = (0..32).map(|i| &padded[i * 2..i * 2 + 2]).collect();
    let little_endian: String = bytes.into_iter().rev().collect();
    (little_endian.bytes().any(|b| b != b'0')).then_some(little_endian)
}

struct Findings<'a>(&'a mut Vec<Finding>);

impl Findings<'_> {
    fn add(&mut self, subject: &str, outcome: Outcome, detail: impl Into<String>) {
        self.0.push(Finding {
            subject: subject.to_string(),
            outcome,
            detail: detail.into(),
        });
    }

    fn dropped_ids(&mut self, subject: &str, what: &str, ids: &[u32]) {
        self.dropped_ids_because(subject, what, "not imported", ids);
    }

    fn dropped_ids_because<T: ToString>(
        &mut self,
        subject: &str,
        what: &str,
        why: &str,
        ids: &[T],
    ) {
        if !ids.is_empty() {
            let list: Vec<String> = ids.iter().map(T::to_string).collect();
            self.add(
                subject,
                Outcome::Dropped,
                format!("{} {what} {why}: {}", ids.len(), list.join(", ")),
            );
        }
    }
}

pub(crate) fn build(
    source: &str,
    catalogue: &Catalogue,
    accounts: &[LegacyAccount],
    characters: &[LegacyCharacter],
    guilds: &[LegacyGuild],
) -> Plan {
    let mut findings = Vec::new();
    let mut report = Findings(&mut findings);
    let mut preferences = Vec::new();
    let mut migrated_accounts: HashMap<u64, MigratedAccount> = HashMap::new();
    for account in accounts {
        let subject = format!("Account {}", account.username);
        if let Some(migrated) = migrated_account(catalogue, account, &subject, &mut report) {
            if account.tutorials.is_some() || !account.sections.is_empty() {
                preferences.push(Preferences {
                    owner: PreferenceOwner::Account(migrated.clone()),
                    tutorials: account.tutorials,
                    sections: account.sections.clone(),
                });
            }
            migrated_accounts.insert(account.id, migrated);
        }
    }
    let mut planned = Vec::new();
    let mut recipients = Vec::new();
    let mut names = HashSet::new();
    for character in characters {
        let subject = format!("Character {} ({})", character.name, character.guid);
        let key = format!("{source}/{}", character.guid);
        if catalogue.migrated.contains(&key) {
            if catalogue.live_migrated.contains(&key) {
                report.add(&subject, Outcome::Skipped, "already migrated");
                recipients.push(character);
            } else {
                report.add(
                    &subject,
                    Outcome::Skipped,
                    "already migrated, and its player deleted it",
                );
            }
            continue;
        }
        let Some(account) = migrated_accounts.get(&character.account) else {
            report.add(&subject, Outcome::Refused, "its Account is refused");
            continue;
        };
        if !names.insert(character.name.to_lowercase()) {
            report.add(
                &subject,
                Outcome::Refused,
                "another source Character has this name",
            );
            continue;
        }
        let mut character_findings = Vec::new();
        let outcome = migrated_character(
            source,
            catalogue,
            account,
            character,
            &subject,
            &mut Findings(&mut character_findings),
        );
        match outcome {
            Ok(migration) => {
                planned.push(migration);
                report.0.append(&mut character_findings);
                recipients.push(character);
            }
            Err(reason) => report.add(&subject, Outcome::Refused, reason.to_string()),
        }
    }
    let mut senders = catalogue.migrated_guids(source);
    senders.extend(recipients.iter().map(|character| character.guid));
    let races: HashMap<u64, u8> = recipients
        .iter()
        .map(|character| (character.guid, character.race))
        .collect();
    let contacts = recipients
        .iter()
        .filter_map(|character| {
            let subject = format!("Character {} ({})", character.name, character.guid);
            contact_list(source, &senders, &races, character, &subject, &mut report)
        })
        .collect();
    let mut honor_victims = std::collections::BTreeMap::new();
    let mut letters = Vec::new();
    let mut restorations = Vec::new();
    for character in recipients {
        if !character.sections.is_empty() {
            preferences.push(Preferences {
                owner: PreferenceOwner::Character(character.guid),
                tutorials: None,
                sections: character.sections.clone(),
            });
        }
        let victims: Vec<_> = character
            .victims
            .iter()
            .filter(|victim| senders.contains(&victim.victim_source_guid))
            .cloned()
            .collect();
        if !victims.is_empty() {
            honor_victims.insert(character.guid, victims);
        }
        for pending in &character.restorations {
            if catalogue.items.contains(&pending.entry) {
                restorations.push(pending.clone());
            } else {
                report.add(
                    &format!("Restoration {} for {}", pending.id, character.name),
                    Outcome::Dropped,
                    format!(
                        "Item {} is unavailable and stays pending at the source",
                        pending.entry
                    ),
                );
            }
        }
        for letter in &character.letters {
            let subject = format!("Letter {} to {}", letter.id, character.name);
            match migrated_letters(
                source,
                catalogue,
                &senders,
                character.guid,
                letter,
                &subject,
                &mut report,
            ) {
                Ok(mut migrated) => letters.append(&mut migrated),
                Err(reason) => report.add(&subject, Outcome::Refused, reason.to_string()),
            }
        }
    }
    let mut accounts: Vec<_> = migrated_accounts.into_values().collect();
    accounts.sort_by(|a, b| a.username.cmp(&b.username));
    Plan {
        format_version: PLAN_FORMAT_VERSION,
        source: source.to_string(),
        accounts,
        characters: planned,
        preferences,
        honor_victims,
        letters,
        restorations,
        contacts,
        guilds: guilds
            .iter()
            .filter_map(|guild| migrated_guild(source, &senders, &races, guild, &mut report))
            .collect(),
        findings,
    }
}

fn migrated_account(
    catalogue: &Catalogue,
    account: &LegacyAccount,
    subject: &str,
    report: &mut Findings,
) -> Option<MigratedAccount> {
    let username = account.username.to_ascii_uppercase();
    let (Some(salt), Some(verifier)) = (
        little_endian_hex(&account.salt_hex),
        little_endian_hex(&account.verifier_hex),
    ) else {
        report.add(
            subject,
            Outcome::Refused,
            "has no SRP salt and verifier; its player must set a password on the source first",
        );
        return None;
    };
    if let Some((existing_salt, existing_verifier)) = catalogue.accounts.get(&username) {
        if *existing_salt != salt || *existing_verifier != verifier {
            report.add(
                subject,
                Outcome::Refused,
                "the Shard already has this Account name with other credentials",
            );
            return None;
        }
    }
    if account.gm_level > 0 {
        report.add(
            subject,
            Outcome::Changed,
            format!("GM level {} does not migrate", account.gm_level),
        );
    }
    if let Some(Ban::Until(expires)) = account.ban {
        report.add(
            subject,
            Outcome::Changed,
            format!("the ban that ends at Unix time {expires} becomes permanent"),
        );
    }
    Some(MigratedAccount {
        username,
        salt,
        verifier,
        banned: account.ban.is_some(),
    })
}

fn migrated_character(
    source: &str,
    catalogue: &Catalogue,
    account: &MigratedAccount,
    character: &LegacyCharacter,
    subject: &str,
    report: &mut Findings,
) -> Result<CharacterMigration> {
    if character.online {
        bail!("is online at the source; stop the source server first");
    }
    if character.locked_for_transfer {
        bail!("is locked or deleted by a character transfer at the source");
    }
    if catalogue
        .character_names
        .contains(&character.name.to_lowercase())
    {
        bail!("the Shard already has a Character with this name");
    }
    let home = character
        .home
        .as_ref()
        .ok_or_else(|| anyhow!("has no home bind"))?;
    if !catalogue.maps.contains(&home.map) {
        bail!("its home bind map {} is not imported", home.map);
    }
    let away = if character.on_transport {
        Some("was on a Transport")
    } else if !catalogue.maps.contains(&character.position.map) {
        Some("was on a map that is not imported")
    } else if !catalogue.continents.contains(&character.position.map) {
        Some("was in an Instance")
    } else {
        None
    };
    let position = match away {
        Some(reason) => {
            report.add(
                subject,
                Outcome::Changed,
                format!("{reason}; arrives at its home bind"),
            );
            None
        }
        None => Some(position_of(&character.position)),
    };
    let migration = CharacterMigration {
        source: source.to_string(),
        source_guid: character.guid,
        account: account.clone(),
        name: character.name.clone(),
        race: character.race,
        class: character.class,
        gender: character.gender,
        skin: character.skin,
        face: character.face,
        hair_style: character.hair_style,
        hair_color: character.hair_color,
        facial_hair: character.facial_hair,
        level: character.level,
        xp: character.xp,
        money: character.money,
        position: position.into(),
        home: MigratedPosition {
            orientation: 0.0,
            ..position_of(home)
        },
        played_total_secs: character.played_total_secs,
        played_level_secs: character.played_level_secs,
        hidden_energy: character.hidden_energy,
        rested_xp: character.rest_bonus.max(0.0) as u32,
        logout_resting: character.logout_resting,
        last_logout_secs: character.logout_secs,
        bank_bag_slots: character.bank_bag_slots.min(MAX_BANK_BAG_SLOTS),
        watched_faction_index: i32::try_from(character.watched_faction)
            .ok()
            .filter(|index| (0..64).contains(index))
            .unwrap_or(-1),
        items: {
            report.dropped_ids_because(
                subject,
                "inventory rows",
                "name an item guid with no item_instance row",
                &character.orphan_items,
            );
            items(catalogue, &character.items, subject, report)?
        },
        spells: kept(
            &character.spells,
            &catalogue.spells,
            |spell| *spell,
            subject,
            "spells",
            report,
        ),
        skills: kept(
            &character.skills,
            &catalogue.skills,
            |skill| skill.skill,
            subject,
            "skills",
            report,
        )
        .into_iter()
        .map(|skill| MigratedSkill {
            skill_line: skill.skill,
            current: skill.value,
            max_rank: skill.max,
        })
        .collect(),
        reputations: reputations(catalogue, character, subject, report),
        actions: {
            let buttons: Vec<u32> = character
                .actions
                .iter()
                .filter(|action| action.button >= ACTION_BUTTONS)
                .map(|action| u32::from(action.button))
                .collect();
            report.dropped_ids_because(
                subject,
                "action buttons",
                "outside the action bar",
                &buttons,
            );
            character
                .actions
                .iter()
                .filter(|action| action.button < ACTION_BUTTONS)
                .map(|action| MigratedAction {
                    button: action.button,
                    action: action.action,
                    action_type: action.action_type,
                })
                .collect()
        },
        quests: kept(
            &character.quests,
            &catalogue.quests,
            |quest| quest.quest,
            subject,
            "quests",
            report,
        )
        .into_iter()
        .filter_map(|quest| {
            // MaNGOS keeps a rewarded quest at COMPLETE; the Module logs it only when repeatable.
            let in_log = matches!(
                quest.status,
                QUEST_STATUS_INCOMPLETE | QUEST_STATUS_FAILED | QUEST_STATUS_COMPLETE
            );
            if in_log && !quest.rewarded && quest.mob_counts.iter().any(|count| *count != 0) {
                report.add(
                    subject,
                    Outcome::Changed,
                    format!("kill and object counters of quest {} restart", quest.quest),
                );
            }
            (in_log || quest.rewarded).then(|| MigratedQuest {
                quest_entry: quest.quest,
                rewarded: quest.rewarded,
                log: in_log
                    .then_some(MigratedQuestLogEntry {
                        event_credit: quest.explored,
                        failed: quest.status == QUEST_STATUS_FAILED,
                        deadline_secs: quest.timer_secs,
                    })
                    .into(),
            })
        })
        .collect(),
        explored_zones: masked_words(
            &character.explored_zones,
            &catalogue.area_bits,
            0,
            subject,
            "explored areas",
            report,
        ),
        taxi_nodes: {
            let known = masked_words(
                &character.taxi_mask,
                &catalogue.taxi_nodes,
                1,
                subject,
                "taxi nodes",
                report,
            );
            set_bits(&known, 1)
        },
        hunter_pet: hunter_pet(catalogue, character, subject, report).into(),
        hide_equipment_flags: character.hide_equipment_flags,
        pvp_flagged: character.pvp_flagged,
        pvp_desired: character.pvp_desired,
        ammo_id: character.ammo_id,
        action_bars: character.action_bars,
        ticket: character.ticket.clone().into(),
        honor: character.honor.clone(),
    };
    fits_one_call(&migration)?;
    Ok(migration)
}

fn reputations(
    catalogue: &Catalogue,
    character: &LegacyCharacter,
    subject: &str,
    report: &mut Findings,
) -> Vec<MigratedReputation> {
    kept(
        &character.reputations,
        &catalogue.reputation_factions,
        |reputation| reputation.faction,
        subject,
        "factions",
        report,
    )
    .into_iter()
    // vmangos saves every faction; LyraCore stores only factions the Character has seen.
    .filter(|reputation| reputation.flags & VISIBLE_FLAG != 0 || reputation.standing != 0)
    .map(|reputation| MigratedReputation {
        faction_id: reputation.faction,
        earned_standing: reputation.standing,
        at_war: reputation.flags & AT_WAR_FLAG != 0,
        inactive: reputation.flags & INACTIVE_FLAG != 0,
    })
    .collect()
}

fn fits_one_call(argument: &impl Serialize) -> Result<()> {
    let size = serde_json::to_string(argument)?.len();
    if size > MAX_REDUCER_ARGUMENT_BYTES {
        bail!("its plan is {size} bytes, more than one reducer call carries");
    }
    Ok(())
}

fn hunter_pet(
    catalogue: &Catalogue,
    character: &LegacyCharacter,
    subject: &str,
    report: &mut Findings,
) -> Option<MigratedHunterPet> {
    let active = character
        .pets
        .iter()
        .filter(|pet| {
            pet.hunter && character.class == HUNTER_CLASS && !STABLE_SLOTS.contains(&pet.slot)
        })
        .min_by_key(|pet| (pet.slot != ACTIVE_PET_SLOT, pet.id));
    for pet in &character.pets {
        let detail = if !pet.hunter {
            format!(
                "summoned pet {} does not migrate; it is summoned again",
                pet.name
            )
        } else if Some(pet) != active {
            format!(
                "pet {} does not migrate, because only the active pet migrates",
                pet.name
            )
        } else if !catalogue.beasts.contains(&pet.entry) {
            format!(
                "pet {}: creature {} is not an imported beast",
                pet.name, pet.entry
            )
        } else {
            continue;
        };
        report.add(subject, Outcome::Dropped, detail);
    }
    active
        .filter(|pet| catalogue.beasts.contains(&pet.entry))
        .map(|pet| MigratedHunterPet {
            creature_entry: pet.entry,
            name: pet.name.clone(),
            rename_allowed: !pet.renamed,
            level: pet.level.min(u32::from(character.level)),
            xp: pet.xp,
            loyalty_level: pet.loyalty.clamp(1, 6),
            loyalty_progress: pet.loyalty_points,
            training_points: pet.training_points,
            happiness: pet.happiness,
            spells: kept(
                &pet.spells,
                &catalogue.spells,
                |spell| spell & 0x00FF_FFFF,
                subject,
                &format!("spells of pet {}", pet.name),
                report,
            ),
            buttons: pet.buttons.clone(),
            react_state: pet.react,
            untrain_cost: pet.untrain_cost,
            untrained_at_secs: pet.untrained_at_secs,
            saved_at_secs: pet.saved_at_secs,
            cooldowns: kept(
                &pet.cooldowns,
                &catalogue.spells,
                |cd| cd.spell_id,
                subject,
                "pet cooldowns",
                report,
            ),
            auras: kept(
                &pet.auras,
                &catalogue.spells,
                |aura| aura.spell_id,
                subject,
                "pet Auras",
                report,
            ),
        })
}

// The Module checks the faction of a target from an earlier run, whose race this run did not read.
fn contact_list(
    source: &str,
    migrated: &HashSet<u64>,
    races: &HashMap<u64, u8>,
    character: &LegacyCharacter,
    subject: &str,
    report: &mut Findings,
) -> Option<ContactsMigration> {
    let mut contacts = Vec::new();
    let mut missing = Vec::new();
    let (mut friends, mut ignored) = (0, 0);
    for contact in &character.contacts {
        if !migrated.contains(&contact.target) {
            missing.push(contact.target);
            continue;
        }
        let race = races.get(&contact.target).copied();
        if contact.flags & SOCIAL_FLAG_FRIEND != 0 {
            if race.is_some_and(|race| !lyracore_shared::faction::same_team(character.race, race)) {
                report.add(
                    subject,
                    Outcome::Dropped,
                    format!("friend {} is of the other faction", contact.target),
                );
            } else if friends == MAX_FRIENDS {
                report.add(
                    subject,
                    Outcome::Dropped,
                    format!("friend {} exceeds {MAX_FRIENDS} friends", contact.target),
                );
            } else {
                friends += 1;
                contacts.push(MigratedContact {
                    target_source_guid: contact.target,
                    ignore: false,
                });
            }
        }
        if contact.flags & SOCIAL_FLAG_IGNORED != 0 {
            if ignored == MAX_IGNORED {
                report.add(
                    subject,
                    Outcome::Dropped,
                    format!("ignore {} exceeds {MAX_IGNORED} ignores", contact.target),
                );
            } else {
                ignored += 1;
                contacts.push(MigratedContact {
                    target_source_guid: contact.target,
                    ignore: true,
                });
            }
        }
    }
    missing.sort_unstable();
    missing.dedup();
    if !missing.is_empty() {
        let list: Vec<String> = missing.iter().map(u64::to_string).collect();
        report.add(
            subject,
            Outcome::Dropped,
            format!(
                "contacts with Characters that do not migrate: {}",
                list.join(", ")
            ),
        );
    }
    (!contacts.is_empty()).then(|| ContactsMigration {
        source: source.to_string(),
        source_guid: character.guid,
        contacts,
    })
}

// The Module checks the team of a member from an earlier run, whose race this run did not read.
fn migrated_guild(
    source: &str,
    migrated: &HashSet<u64>,
    races: &HashMap<u64, u8>,
    guild: &LegacyGuild,
    report: &mut Findings,
) -> Option<GuildMigration> {
    use lyracore_shared::guild::{
        MAX_INFO, MAX_MOTD, MAX_NOTE, MAX_RANKS, MAX_RANK_NAME, MIN_RANKS,
    };
    let subject = format!("Guild {} ({})", guild.name, guild.id);
    if !migrated.contains(&guild.leader) {
        report.add(&subject, Outcome::Refused, "its leader does not migrate");
        return None;
    }
    let leader_race = races.get(&guild.leader).copied();
    let ids = guild.ranks.iter().map(|rank| rank.id);
    if !(MIN_RANKS..=MAX_RANKS).contains(&guild.ranks.len()) || ids.ne(0..guild.ranks.len() as u32)
    {
        report.add(
            &subject,
            Outcome::Refused,
            "its ranks are not 5 to 10 ids from 0 without gaps",
        );
        return None;
    }
    let mut shortened = Vec::new();
    let mut fit = |text: &str, max: usize, what: String| -> String {
        if text.chars().count() <= max {
            return text.to_string();
        }
        shortened.push(what);
        text.chars().take(max).collect()
    };
    let ranks = guild
        .ranks
        .iter()
        .map(|rank| MigratedGuildRank {
            rank_id: rank.id,
            name: fit(&rank.name, MAX_RANK_NAME, format!("rank {} name", rank.id)),
            rights: rank.rights,
        })
        .collect();
    let mut missing = Vec::new();
    let mut members = Vec::new();
    let lowest_rank = guild.ranks.len() as u32 - 1;
    for member in &guild.members {
        if !migrated.contains(&member.guid) {
            missing.push(member.guid.to_string());
            continue;
        }
        let other_team = leader_race
            .zip(races.get(&member.guid))
            .is_some_and(|(leader, &race)| !lyracore_shared::faction::same_team(leader, race));
        if other_team {
            report.add(
                &subject,
                Outcome::Dropped,
                format!("member {} is of the other faction", member.guid),
            );
            continue;
        }
        // MaNGOS leaves members on a deleted rank and demotes a second rank 0 only at Guild load.
        let rank_id = if member.guid == guild.leader {
            0
        } else {
            member.rank.clamp(1, lowest_rank)
        };
        if member.guid != guild.leader && rank_id != member.rank {
            report.add(
                &subject,
                Outcome::Changed,
                format!(
                    "member {} holds rank {}, which it cannot hold; arrives at rank {rank_id}",
                    member.guid, member.rank
                ),
            );
        }
        members.push(MigratedGuildMember {
            source_guid: member.guid,
            rank_id,
            public_note: fit(
                &member.public_note,
                MAX_NOTE,
                format!("note of {}", member.guid),
            ),
            officer_note: fit(
                &member.officer_note,
                MAX_NOTE,
                format!("officer note of {}", member.guid),
            ),
        });
    }
    let motd = fit(&guild.motd, MAX_MOTD, "message of the day".to_string());
    let info = fit(&guild.info, MAX_INFO, "information".to_string());
    if !missing.is_empty() {
        report.add(
            &subject,
            Outcome::Dropped,
            format!("members that do not migrate: {}", missing.join(", ")),
        );
    }
    if !shortened.is_empty() {
        report.add(
            &subject,
            Outcome::Changed,
            format!("shortened to the 1.12 limits: {}", shortened.join(", ")),
        );
    }
    let [emblem_style, emblem_color, border_style, border_color, background_color] = guild.emblem;
    let migration = GuildMigration {
        source: source.to_string(),
        source_guild_id: guild.id,
        name: guild.name.clone(),
        leader_source_guid: guild.leader,
        motd,
        info,
        emblem_style,
        emblem_color,
        border_style,
        border_color,
        background_color,
        ranks,
        members,
    };
    if let Err(reason) = fits_one_call(&migration) {
        report.add(&subject, Outcome::Refused, reason.to_string());
        return None;
    }
    Some(migration)
}

fn position_of(position: &LegacyPosition) -> MigratedPosition {
    MigratedPosition {
        map_id: position.map,
        zone_id: position.zone,
        x: position.x,
        y: position.y,
        z: position.z,
        orientation: position.orientation,
    }
}

fn kept<T: Copy>(
    rows: &[T],
    catalogue: &HashSet<u32>,
    id: impl Fn(&T) -> u32,
    subject: &str,
    what: &str,
    report: &mut Findings,
) -> Vec<T> {
    let (kept, dropped): (Vec<T>, Vec<T>) =
        rows.iter().partition(|row| catalogue.contains(&id(row)));
    let mut dropped: Vec<u32> = dropped.iter().map(&id).collect();
    dropped.sort_unstable();
    dropped.dedup();
    report.dropped_ids(subject, what, &dropped);
    kept
}

// Bit n of the words is id n + first_id.
fn set_bits(words: &[u32], first_id: u32) -> Vec<u32> {
    let mut ids = Vec::new();
    for (index, word) in words.iter().enumerate() {
        for bit in 0..32 {
            if word & (1 << bit) != 0 {
                ids.push(index as u32 * 32 + bit + first_id);
            }
        }
    }
    ids
}

fn masked_words(
    words: &[u32],
    catalogue: &HashSet<u32>,
    first_id: u32,
    subject: &str,
    what: &str,
    report: &mut Findings,
) -> Vec<u32> {
    let mut kept = words.to_vec();
    let mut dropped = Vec::new();
    for id in set_bits(words, first_id) {
        if !catalogue.contains(&id) {
            let bit = id - first_id;
            kept[(bit / 32) as usize] &= !(1 << (bit % 32));
            dropped.push(id);
        }
    }
    report.dropped_ids(subject, what, &dropped);
    kept
}

fn items(
    catalogue: &Catalogue,
    items: &[LegacyItem],
    subject: &str,
    report: &mut Findings,
) -> Result<Vec<MigratedItem>> {
    let bags: HashMap<u64, u8> = items
        .iter()
        .filter(|item| item.bag_guid == 0)
        .map(|item| (item.item_guid, item.slot))
        .collect();
    let mut migrated = Vec::new();
    for item in items {
        let location = if item.bag_guid == 0 {
            MigratedItemLocation::Slot(item.slot)
        } else {
            let bag_slot = *bags.get(&item.bag_guid).ok_or_else(|| {
                anyhow!(
                    "Item {} is in bag {}, which it does not carry",
                    item.item_guid,
                    item.bag_guid
                )
            })?;
            MigratedItemLocation::Bag(MigratedBagSlot {
                bag_slot,
                slot: item.slot,
            })
        };
        let state = attachment(catalogue, item, subject, report)?;
        migrated.push(MigratedItem {
            entry: state.entry,
            location,
            stack_count: state.stack_count,
            durability: state.durability,
            enchant_id: state.enchant_id,
            random_property_id: state.random_property_id,
            soulbound: state.soulbound,
            text: state.text,
            unlocked: state.unlocked,
            gift: state.gift,
        });
    }
    Ok(migrated)
}

fn attachment(
    catalogue: &Catalogue,
    item: &LegacyItem,
    subject: &str,
    report: &mut Findings,
) -> Result<MigratedAttachment> {
    if !catalogue.items.contains(&item.entry) {
        bail!("Item entry {} is not imported", item.entry);
    }
    let random_property_id = u32::try_from(item.random_property_id).map_err(|_| {
        anyhow!(
            "Item {} has random suffix {}, which 1.12 does not have",
            item.item_guid,
            item.random_property_id
        )
    })?;
    let enchantment = |slot: usize| {
        item.enchantments
            .get(slot * ENCHANTMENT_WORDS_PER_SLOT)
            .copied()
            .unwrap_or(0)
    };
    if enchantment(TEMPORARY_ENCHANTMENT_SLOT) != 0 {
        report.add(
            subject,
            Outcome::Dropped,
            format!("temporary enchantment on Item {}", item.item_guid),
        );
    }
    if item.text_id != 0 && item.text.is_none() {
        report.add(
            subject,
            Outcome::Dropped,
            format!(
                "text {} of Item {}, which the source does not hold",
                item.text_id, item.item_guid
            ),
        );
    }
    let gift = match &item.gift {
        Some(gift) if !catalogue.items.contains(&gift.entry) => {
            bail!("Item entry {} is not imported", gift.entry)
        }
        Some(gift) => Some(MigratedGift {
            entry: gift.entry,
            unlocked: gift.flags & UNLOCKED_FLAG != 0,
            creator_source_guid: gift.creator,
        }),
        None => None,
    };
    if gift.is_none() && item.flags & WRAPPED_FLAG != 0 {
        report.add(
            subject,
            Outcome::Dropped,
            format!(
                "contents of gift Item {}, which the source does not hold",
                item.item_guid
            ),
        );
    }
    Ok(MigratedAttachment {
        entry: item.entry,
        stack_count: item.count.max(1),
        durability: item.durability,
        enchant_id: enchantment(0),
        random_property_id,
        soulbound: item.flags & SOULBOUND_FLAG != 0,
        text: item.text.clone().into(),
        unlocked: item.flags & UNLOCKED_FLAG != 0,
        gift: gift.into(),
    })
}

// One letter per attached Item, keyed by its item guid; the lowest guid keeps copper and price.
fn migrated_letters(
    source: &str,
    catalogue: &Catalogue,
    senders: &HashSet<u64>,
    recipient: u64,
    letter: &LegacyLetter,
    subject: &str,
    report: &mut Findings,
) -> Result<Vec<LetterMigration>> {
    let mut cod = letter.cod;
    let (sender_kind, sender_source_guid, sender_entry) = match letter.message_type {
        MAIL_NORMAL => {
            if !senders.contains(&letter.sender) {
                report.add(
                    subject,
                    Outcome::Changed,
                    format!(
                        "its sender {} is not migrated, so it cannot return",
                        letter.sender
                    ),
                );
                if cod > 0 {
                    report.add(
                        subject,
                        Outcome::Dropped,
                        format!("its cash on delivery price of {cod}, which nobody would receive"),
                    );
                    cod = 0;
                }
            }
            (MAIL_NORMAL, letter.sender, 0)
        }
        kind @ (MAIL_AUCTION | MAIL_CREATURE | MAIL_GAMEOBJECT) => (
            kind,
            0,
            u32::try_from(letter.sender)
                .map_err(|_| anyhow!("sender entry {} is out of range", letter.sender))?,
        ),
        other => bail!("message type {other} has no LyraCore sender"),
    };
    report.dropped_ids_because(
        subject,
        "attachments",
        "name an item guid with no item_instance row",
        &letter.orphan_items,
    );
    let mut attachments = Vec::new();
    for item in &letter.attachments {
        attachments.push((
            item.item_guid,
            attachment(catalogue, item, subject, report)?,
        ));
    }
    attachments.sort_by_key(|(item_guid, _)| *item_guid);
    if attachments.len() > 1 {
        report.add(
            subject,
            Outcome::Changed,
            format!(
                "arrives as {} letters, one for each Item",
                attachments.len()
            ),
        );
    }
    let mut parts: Vec<(u64, Option<MigratedAttachment>)> = attachments
        .into_iter()
        .map(|(item_guid, item)| (item_guid, Some(item)))
        .collect();
    if parts.is_empty() {
        parts.push((0, None));
    }
    parts
        .into_iter()
        .enumerate()
        .map(|(index, (source_item_guid, item))| {
            let first = index == 0;
            let migrated = LetterMigration {
                source: source.to_string(),
                source_mail_id: letter.id,
                source_item_guid,
                recipient_source_guid: recipient,
                sender_kind,
                sender_source_guid,
                sender_entry,
                subject: letter.subject.clone(),
                body: letter.body.clone(),
                attachment: item.into(),
                money: if first { letter.money } else { 0 },
                cod: if first { cod } else { 0 },
                checked: letter.checked,
                mail_template_id: letter.mail_template_id,
                expire_secs: letter.expire_secs,
                deliver_secs: letter.deliver_secs,
            };
            fits_one_call(&migrated)?;
            Ok(migrated)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read::{LegacyGift, LegacyPet, LegacyQuest, LegacyReputation};

    fn account() -> LegacyAccount {
        LegacyAccount {
            id: 1,
            username: "migrant".to_string(),
            salt_hex: "AB".to_string(),
            verifier_hex: "0102".to_string(),
            gm_level: 0,
            ban: None,
            tutorials: None,
            sections: Default::default(),
        }
    }

    fn here(map: u32) -> LegacyPosition {
        LegacyPosition {
            map,
            zone: 12,
            x: 1.0,
            y: 2.0,
            z: 3.0,
            orientation: 0.5,
        }
    }

    fn character() -> LegacyCharacter {
        LegacyCharacter {
            guid: 10,
            account: 1,
            name: "Migrant".to_string(),
            race: 1,
            class: 1,
            gender: 0,
            skin: 0,
            face: 0,
            hair_style: 0,
            hair_color: 0,
            facial_hair: 0,
            level: 20,
            xp: 100,
            money: 5,
            position: here(0),
            on_transport: false,
            online: false,
            played_total_secs: 60,
            played_level_secs: 20,
            hidden_energy: 60,
            logout_secs: 1_700_000_000,
            logout_resting: false,
            locked_for_transfer: false,
            hide_equipment_flags: 0,
            pvp_flagged: false,
            pvp_desired: false,
            rest_bonus: 12.7,
            bank_bag_slots: 1,
            watched_faction: -1,
            ammo_id: 0,
            action_bars: 0,
            sections: Default::default(),
            ticket: None,
            honor: Default::default(),
            victims: Vec::new(),
            taxi_mask: vec![0b110],
            explored_zones: vec![0b11],
            home: Some(here(0)),
            items: Vec::new(),
            orphan_items: Vec::new(),
            spells: vec![100, 200],
            skills: Vec::new(),
            reputations: Vec::new(),
            actions: Vec::new(),
            quests: Vec::new(),
            letters: Vec::new(),
            restorations: Vec::new(),
            pets: Vec::new(),
            contacts: Vec::new(),
        }
    }

    fn catalogue() -> Catalogue {
        Catalogue {
            items: [2589, 4500].into(),
            spells: [100].into(),
            reputation_factions: [72].into(),
            quests: [7, 8].into(),
            area_bits: [0].into(),
            taxi_nodes: [2].into(),
            maps: [0, 36].into(),
            continents: [0].into(),
            beasts: [51_000].into(),
            ..Catalogue::default()
        }
    }

    fn plan_one(character: LegacyCharacter) -> Plan {
        build(
            "vmangos-main",
            &catalogue(),
            &[account()],
            &[character],
            &[],
        )
    }

    #[test]
    fn account_preferences_survive_a_plan_round_trip_without_a_character() {
        let mut source = account();
        source.tutorials = Some([u32::MAX; 8]);
        source.sections.insert(4, vec![0, 255]);
        let plan = build("vmangos-main", &catalogue(), &[source], &[], &[]);
        let mut json = serde_json::to_value(plan).unwrap();
        let plan: Plan = serde_json::from_value(json.clone()).unwrap();
        let [preferences] = &plan.preferences[..] else {
            panic!("expected one Account")
        };
        assert_eq!(preferences.tutorials, Some([u32::MAX; 8]));
        assert_eq!(preferences.sections[&4], [0, 255]);
        assert!(
            matches!(&preferences.owner,PreferenceOwner::Account(account) if account.username == "MIGRANT")
        );
        json.as_object_mut().unwrap().remove("preferences");
        let old: Plan = serde_json::from_value(json).unwrap();
        assert!(old.preferences.is_empty());
    }

    #[test]
    fn realmd_hex_becomes_32_little_endian_bytes() {
        assert_eq!(
            little_endian_hex("0A0B").as_deref(),
            Some(format!("0b0a{}", "00".repeat(30)).as_str())
        );
        assert_eq!(little_endian_hex(""), None);
        assert_eq!(little_endian_hex("0"), None);
        assert_eq!(little_endian_hex("xyz"), None);
        assert_eq!(little_endian_hex(&"1".repeat(65)), None);
    }

    #[test]
    fn a_migrated_verifier_accepts_the_source_password() {
        use lyracore_protocol::srp;
        use wow_srp::{
            client::SrpClientChallenge, normalized_string::NormalizedString, server::SrpVerifier,
            PublicKey,
        };

        let username = NormalizedString::new("MIGRANT").unwrap();
        let password = NormalizedString::new("SECRET").unwrap();
        let source = SrpVerifier::from_username_and_password(username.clone(), password.clone());
        // MaNGOS BigNumber::AsHexStr writes the number big-endian without leading zeros.
        let realmd_hex = |bytes: &[u8; 32]| {
            let hex: String = bytes
                .iter()
                .rev()
                .map(|byte| format!("{byte:02X}"))
                .collect();
            hex.trim_start_matches('0').to_string()
        };
        let bytes = |hex: String| -> [u8; 32] {
            std::array::from_fn(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
        };
        let salt = bytes(little_endian_hex(&realmd_hex(source.salt())).unwrap());
        let verifier = bytes(little_endian_hex(&realmd_hex(source.password_verifier())).unwrap());

        let private = [0x42; 32];
        let public = srp::server_public_key(&verifier, &private).unwrap();
        let client = SrpClientChallenge::new(
            username,
            password,
            srp::GENERATOR,
            srp::PRIME,
            PublicKey::from_le_bytes(public).unwrap(),
            salt,
        );
        srp::verify(
            "migrant",
            &salt,
            &verifier,
            &private,
            client.client_public_key(),
            client.client_proof(),
        )
        .unwrap();
    }

    #[test]
    fn content_the_shard_lacks_is_dropped_and_reported() {
        let plan = plan_one(character());
        let migration = &plan.characters[0];
        assert_eq!(migration.spells, [100]);
        assert_eq!(migration.explored_zones, [0b01]);
        assert_eq!(migration.taxi_nodes, [2]);
        let details: Vec<_> = plan.findings.iter().map(|f| f.detail.as_str()).collect();
        assert!(
            details.contains(&"1 spells not imported: 200"),
            "{details:?}"
        );
        assert!(
            details.contains(&"1 explored areas not imported: 1"),
            "{details:?}"
        );
        assert!(
            details.contains(&"1 taxi nodes not imported: 3"),
            "{details:?}"
        );
    }

    #[test]
    fn an_item_in_a_bag_is_addressed_by_the_bag_slot() {
        let mut source = character();
        let item = |item_guid, bag_guid, slot, entry| LegacyItem {
            item_guid,
            bag_guid,
            slot,
            entry,
            count: 1,
            flags: SOULBOUND_FLAG,
            enchantments: vec![15, 0, 0, 0, 0, 0],
            random_property_id: 0,
            durability: 20,
            text_id: 0,
            text: None,
            gift: None,
        };
        source.items = vec![item(500, 0, 20, 4500), item(501, 500, 3, 2589)];
        let items = &plan_one(source).characters[0].items;
        assert_eq!(items[0].location, MigratedItemLocation::Slot(20));
        assert_eq!(
            items[1].location,
            MigratedItemLocation::Bag(MigratedBagSlot {
                bag_slot: 20,
                slot: 3
            })
        );
        assert_eq!(items[1].enchant_id, 15);
        assert!(items[1].soulbound);
    }

    #[test]
    fn an_unknown_item_refuses_the_character() {
        let mut source = character();
        source.items = vec![LegacyItem {
            item_guid: 1,
            bag_guid: 0,
            slot: 23,
            entry: 99_999,
            count: 1,
            flags: 0,
            enchantments: Vec::new(),
            random_property_id: 0,
            durability: 0,
            text_id: 0,
            text: None,
            gift: None,
        }];
        let plan = plan_one(source);
        assert!(plan.characters.is_empty());
        assert_eq!(plan.findings[0].outcome, Outcome::Refused);
        assert_eq!(plan.findings[0].detail, "Item entry 99999 is not imported");
    }

    #[test]
    fn an_online_character_is_refused() {
        let mut source = character();
        source.online = true;
        let plan = plan_one(source);
        assert!(plan.characters.is_empty());
        assert!(plan.findings[0].detail.contains("online at the source"));
    }

    #[test]
    fn a_character_away_from_a_continent_arrives_at_home() {
        for map in [533, 36] {
            let mut source = character();
            source.position = here(map);
            let plan = plan_one(source);
            assert_eq!(plan.characters[0].position, SatsOption::None([]));
            assert_eq!(plan.findings[0].outcome, Outcome::Changed);
        }
    }

    #[test]
    fn a_refused_character_reports_only_its_refusal() {
        let mut source = character();
        source.position = here(533);
        source.home = None;
        let plan = plan_one(source);
        assert_eq!(plan.findings.len(), 1);
        assert_eq!(plan.findings[0].detail, "has no home bind");
    }

    #[test]
    fn quest_log_rewarded_and_failed_quests_keep_their_state() {
        let mut source = character();
        let quest = |quest, status, rewarded| LegacyQuest {
            quest,
            status,
            rewarded,
            explored: true,
            timer_secs: 0,
            mob_counts: [2, 0, 0, 0],
        };
        source.quests = vec![
            quest(7, QUEST_STATUS_FAILED, false),
            quest(8, QUEST_STATUS_COMPLETE, true),
        ];
        let quests = &plan_one(source).characters[0].quests;
        let SatsOption::Some(log) = &quests[0].log else {
            panic!("quest 7 is in the log");
        };
        assert!(log.failed);
        assert!(log.event_credit);
        assert!(matches!(quests[1].log, SatsOption::Some(_)));
        assert!(quests[1].rewarded);
    }

    #[test]
    fn a_character_locked_by_a_source_transfer_is_refused() {
        let mut source = character();
        source.locked_for_transfer = true;
        let plan = plan_one(source);
        assert!(plan.characters.is_empty());
        assert_eq!(plan.findings[0].outcome, Outcome::Refused);
        assert!(plan.findings[0].detail.contains("character transfer"));
    }

    #[test]
    fn bank_bag_purchases_are_capped_at_the_last_priced_row() {
        for (count, expected) in [(7, 7), (12, 12), (13, 12)] {
            let mut source = character();
            source.bank_bag_slots = count;
            assert_eq!(plan_one(source).characters[0].bank_bag_slots, expected);
        }
    }

    #[test]
    fn a_character_keeps_its_hidden_helm_and_cloak_in_the_plan() {
        let mut source = character();
        source.hide_equipment_flags = 0xC00;
        let plan = plan_one(source);
        assert_eq!(plan.characters[0].hide_equipment_flags, 0xC00);
    }

    #[test]
    fn a_plan_written_before_hidden_equipment_still_reads_with_everything_shown() {
        let plan = plan_one(character());
        let mut written = serde_json::to_value(&plan.characters[0]).unwrap();
        assert!(written
            .as_object_mut()
            .unwrap()
            .remove("hide_equipment_flags")
            .is_some());
        let read: CharacterMigration = serde_json::from_value(written).unwrap();
        assert_eq!(read.hide_equipment_flags, 0);
    }

    #[test]
    fn a_character_keeps_its_pvp_flag_and_pvp_desired_in_the_plan() {
        let mut source = character();
        (source.pvp_flagged, source.pvp_desired) = (true, true);
        let plan = plan_one(source);
        assert_eq!(
            (
                plan.characters[0].pvp_flagged,
                plan.characters[0].pvp_desired
            ),
            (true, true)
        );
    }

    #[test]
    fn a_plan_written_before_the_pvp_fields_still_reads_unflagged() {
        let mut source = character();
        (source.pvp_flagged, source.pvp_desired) = (true, true);
        let plan = plan_one(source);
        let mut written = serde_json::to_value(&plan.characters[0]).unwrap();
        for field in ["pvp_flagged", "pvp_desired"] {
            assert!(written.as_object_mut().unwrap().remove(field).is_some());
        }
        let read: CharacterMigration = serde_json::from_value(written).unwrap();
        assert_eq!((read.pvp_flagged, read.pvp_desired), (false, false));
    }

    #[test]
    fn a_character_keeps_its_chosen_ammunition_and_action_bars_in_the_plan() {
        let mut source = character();
        (source.ammo_id, source.action_bars) = (2516, 3);
        let plan = plan_one(source);
        assert_eq!(
            (plan.characters[0].ammo_id, plan.characters[0].action_bars),
            (2516, 3)
        );
        let mut written = serde_json::to_value(&plan.characters[0]).unwrap();
        for field in ["ammo_id", "action_bars"] {
            assert!(written.as_object_mut().unwrap().remove(field).is_some());
        }
        let read: CharacterMigration = serde_json::from_value(written).unwrap();
        assert_eq!((read.ammo_id, read.action_bars), (0, 0));
    }

    #[test]
    fn an_inventory_row_without_its_item_is_dropped_and_reported() {
        let mut source = character();
        source.orphan_items = vec![9_000_000_001];
        let plan = plan_one(source);
        assert_eq!(plan.characters.len(), 1);
        assert!(plan.findings.iter().any(|f| f.outcome == Outcome::Dropped
            && f.detail
                == "1 inventory rows name an item guid with no item_instance row: 9000000001"));
    }

    #[test]
    fn an_account_with_other_credentials_on_the_shard_is_refused() {
        let mut catalogue = catalogue();
        catalogue
            .accounts
            .insert("MIGRANT".to_string(), ("00".repeat(32), "00".repeat(32)));
        let plan = build(
            "vmangos-main",
            &catalogue,
            &[account()],
            &[character()],
            &[],
        );
        assert!(plan.accounts.is_empty());
        assert!(plan.characters.is_empty());
        assert_eq!(plan.findings.len(), 2);
    }

    #[test]
    fn reputation_at_war_comes_from_the_source_flags() {
        let mut source = character();
        source.reputations = vec![LegacyReputation {
            faction: 72,
            standing: 3000,
            flags: AT_WAR_FLAG | 1,
        }];
        let reputations = &plan_one(source).characters[0].reputations;
        assert_eq!(
            reputations,
            &[MigratedReputation {
                faction_id: 72,
                earned_standing: 3000,
                at_war: true,
                inactive: false
            }]
        );
    }

    #[test]
    fn reputation_inactive_comes_from_the_source_flags() {
        let mut source = character();
        source.reputations = vec![LegacyReputation {
            faction: 72,
            standing: 3000,
            flags: INACTIVE_FLAG | 1,
        }];
        let reputations = &plan_one(source).characters[0].reputations;
        assert_eq!(
            reputations,
            &[MigratedReputation {
                faction_id: 72,
                earned_standing: 3000,
                at_war: false,
                inactive: true
            }]
        );
    }

    #[test]
    fn an_unseen_faction_at_its_base_is_not_migrated() {
        let mut source = character();
        source.reputations = vec![
            LegacyReputation {
                faction: 72,
                standing: 0,
                flags: AT_WAR_FLAG,
            },
            LegacyReputation {
                faction: 72,
                standing: -50,
                flags: 0,
            },
        ];
        let reputations = &plan_one(source).characters[0].reputations;
        assert_eq!(
            reputations,
            &[MigratedReputation {
                faction_id: 72,
                earned_standing: -50,
                at_war: false,
                inactive: false
            }]
        );
    }

    fn letter(message_type: u8, sender: u64, attachments: Vec<LegacyItem>) -> LegacyLetter {
        LegacyLetter {
            id: 40,
            message_type,
            mail_template_id: 0,
            sender,
            subject: "Loot".to_string(),
            body: "Here.".to_string(),
            attachments,
            expire_secs: 2_000_000_000,
            deliver_secs: 0,
            money: 900,
            cod: 0,
            checked: 0,
            orphan_items: Vec::new(),
        }
    }

    fn letter_item(item_guid: u64, entry: u32) -> LegacyItem {
        LegacyItem {
            item_guid,
            bag_guid: 0,
            slot: 0,
            entry,
            count: 1,
            flags: 0,
            enchantments: Vec::new(),
            random_property_id: 0,
            durability: 0,
            text_id: 9,
            text: Some("Dear Migrant".to_string()),
            gift: None,
        }
    }

    #[test]
    fn a_gift_brings_what_it_holds_and_a_picked_lockbox_stays_open() {
        let mut source = character();
        source.items = vec![
            LegacyItem {
                slot: 23,
                flags: WRAPPED_FLAG,
                gift: Some(LegacyGift {
                    entry: 4500,
                    flags: UNLOCKED_FLAG,
                    creator: 99,
                }),
                ..letter_item(70, 2589)
            },
            LegacyItem {
                slot: 24,
                flags: UNLOCKED_FLAG,
                ..letter_item(71, 4500)
            },
            LegacyItem {
                slot: 25,
                flags: WRAPPED_FLAG,
                ..letter_item(72, 2589)
            },
        ];
        let plan = plan_one(source);
        let items = &plan.characters[0].items;
        assert_eq!(
            items[0].gift,
            SatsOption::Some(MigratedGift {
                entry: 4500,
                unlocked: true,
                creator_source_guid: 99,
            })
        );
        assert!(!items[0].unlocked && items[1].unlocked);
        assert!(plan
            .findings
            .iter()
            .any(|finding| finding.detail.starts_with("contents of gift Item 72")));
    }

    #[test]
    fn a_mail_with_two_items_becomes_two_letters_and_the_first_keeps_the_copper() {
        let mut source = character();
        source.letters = vec![letter(
            MAIL_CREATURE,
            1234,
            vec![letter_item(71, 4500), letter_item(70, 2589)],
        )];
        let plan = plan_one(source);
        let parts: Vec<_> = plan
            .letters
            .iter()
            .map(|letter| (letter.source_item_guid, letter.money, letter.sender_entry))
            .collect();
        assert_eq!(parts, [(70, 900, 1234), (71, 0, 1234)]);
        let SatsOption::Some(first) = &plan.letters[0].attachment else {
            panic!("the first letter carries the first Item");
        };
        assert_eq!(first.text, SatsOption::Some("Dear Migrant".to_string()));
    }

    #[test]
    fn a_letter_from_a_character_outside_the_migration_cannot_return() {
        let mut source = character();
        source.letters = vec![letter(MAIL_NORMAL, 99, Vec::new())];
        let plan = plan_one(source);
        assert_eq!(plan.letters[0].sender_source_guid, 99);
        assert!(plan
            .findings
            .iter()
            .any(|finding| finding.detail.contains("cannot return")));
    }

    #[test]
    fn a_sender_migrated_in_an_earlier_run_keeps_cash_on_delivery() {
        let mut catalogue = catalogue();
        catalogue.migrated.insert("vmangos-main/99".to_string());
        catalogue
            .live_migrated
            .insert("vmangos-main/99".to_string());
        let mut source = character();
        let mut cod = letter(MAIL_NORMAL, 99, vec![letter_item(70, 2589)]);
        cod.cod = 500;
        source.letters = vec![cod];
        let plan = build("vmangos-main", &catalogue, &[account()], &[source], &[]);
        assert_eq!(plan.letters[0].cod, 500);
    }

    #[test]
    fn a_sender_migrated_earlier_and_since_deleted_counts_as_not_migrated() {
        let mut catalogue = catalogue();
        catalogue.migrated.insert("vmangos-main/99".to_string());
        let mut source = character();
        let mut cod = letter(MAIL_NORMAL, 99, vec![letter_item(70, 2589)]);
        cod.cod = 500;
        source.letters = vec![cod];
        let plan = build("vmangos-main", &catalogue, &[account()], &[source], &[]);
        assert_eq!(plan.letters[0].cod, 0);
    }

    #[test]
    fn cash_on_delivery_from_a_sender_outside_the_migration_is_dropped() {
        let mut source = character();
        let mut cod = letter(MAIL_NORMAL, 99, vec![letter_item(70, 2589)]);
        cod.cod = 500;
        source.letters = vec![cod];
        let plan = plan_one(source);
        assert_eq!(plan.letters[0].cod, 0);
        assert!(plan
            .findings
            .iter()
            .any(|f| f.outcome == Outcome::Dropped
                && f.detail.contains("cash on delivery price of 500")));
    }

    #[test]
    fn a_letter_without_a_lyracore_sender_kind_is_refused() {
        let mut source = character();
        source.letters = vec![letter(5, 1, Vec::new())];
        let plan = plan_one(source);
        assert!(plan.letters.is_empty());
        assert_eq!(
            plan.findings.last().map(|finding| finding.outcome),
            Some(Outcome::Refused)
        );
    }

    fn pet(id: u64, slot: u32, hunter: bool) -> LegacyPet {
        LegacyPet {
            id,
            entry: 51_000,
            hunter,
            slot,
            name: format!("Pet {id}"),
            renamed: true,
            level: 30,
            xp: 10,
            loyalty: 3,
            loyalty_points: 100,
            training_points: -7,
            happiness: 500_000,
            spells: vec![100 | (0xC1 << 24), 300 | (0x01 << 24)],
            buttons: Vec::new(),
            react: 0,
            untrain_cost: 5_000,
            untrained_at_secs: 1_700_000_000,
            saved_at_secs: 0,
            cooldowns: vec![],
            auras: vec![],
        }
    }

    #[test]
    fn a_hunter_keeps_the_active_pet_and_the_stable_is_reported() {
        let mut source = character();
        source.class = HUNTER_CLASS;
        source.pets = vec![pet(1, 1, true), pet(2, ACTIVE_PET_SLOT, true)];
        let plan = plan_one(source);
        let SatsOption::Some(active) = &plan.characters[0].hunter_pet else {
            panic!("the active pet migrates");
        };
        assert_eq!(active.name, "Pet 2");
        assert_eq!(active.level, 20);
        assert_eq!(active.training_points, -7);
        assert!(!active.rename_allowed);
        let details: Vec<_> = plan.findings.iter().map(|f| f.detail.as_str()).collect();
        assert!(
            details.contains(&"pet Pet 1 does not migrate, because only the active pet migrates")
        );
        assert_eq!(active.spells, vec![100 | (0xC1 << 24)]);
        assert_eq!(
            (
                active.react_state,
                active.untrain_cost,
                active.untrained_at_secs
            ),
            (0, 5_000, 1_700_000_000)
        );
        assert!(details.contains(&"1 spells of pet Pet 2 not imported: 300"));
    }

    #[test]
    fn a_summoned_demon_is_reported_and_not_migrated() {
        let mut source = character();
        source.pets = vec![pet(3, ACTIVE_PET_SLOT, false)];
        let plan = plan_one(source);
        assert_eq!(plan.characters[0].hunter_pet, SatsOption::None([]));
        assert!(plan
            .findings
            .iter()
            .any(|f| f.detail.contains("summoned again")));
    }

    #[test]
    fn a_cmangos_unwatched_faction_arrives_as_no_watched_faction() {
        let mut source = character();
        source.watched_faction = i64::from(u32::MAX);
        assert_eq!(plan_one(source).characters[0].watched_faction_index, -1);
    }

    #[test]
    fn quest_counters_that_restart_are_reported() {
        let mut source = character();
        source.quests = vec![LegacyQuest {
            quest: 7,
            status: QUEST_STATUS_INCOMPLETE,
            rewarded: false,
            explored: false,
            timer_secs: 0,
            mob_counts: [2, 0, 0, 0],
        }];
        let plan = plan_one(source);
        assert!(plan
            .findings
            .iter()
            .any(|f| f.detail == "kill and object counters of quest 7 restart"));
    }

    #[test]
    fn contacts_keep_migrated_targets_of_the_same_faction() {
        let friend = |target, flags| crate::read::LegacyContact { target, flags };
        let mut owner = character();
        owner.contacts = vec![
            friend(11, SOCIAL_FLAG_FRIEND | SOCIAL_FLAG_IGNORED),
            friend(12, SOCIAL_FLAG_FRIEND),
            friend(13, SOCIAL_FLAG_FRIEND),
        ];
        let mut ally = character();
        ally.guid = 11;
        ally.name = "Ally".to_string();
        let mut horde = character();
        horde.guid = 12;
        horde.name = "Horde".to_string();
        horde.race = 2;
        let plan = build(
            "vmangos-main",
            &catalogue(),
            &[account()],
            &[owner, ally, horde],
            &[],
        );
        assert_eq!(
            plan.contacts[0].contacts,
            [
                MigratedContact {
                    target_source_guid: 11,
                    ignore: false
                },
                MigratedContact {
                    target_source_guid: 11,
                    ignore: true
                }
            ]
        );
        let details: Vec<_> = plan.findings.iter().map(|f| f.detail.as_str()).collect();
        assert!(
            details.contains(&"friend 12 is of the other faction"),
            "{details:?}"
        );
        assert!(details.contains(&"contacts with Characters that do not migrate: 13"));
    }

    fn guild(leader: u64, members: &[(u64, u32)]) -> LegacyGuild {
        LegacyGuild {
            id: 3,
            name: "Old Friends".to_string(),
            leader,
            emblem: [1, 2, 3, 4, 5],
            info: String::new(),
            motd: "x".repeat(200),
            ranks: (0..5)
                .map(|id| crate::read::LegacyGuildRank {
                    id,
                    name: format!("Rank {id}"),
                    rights: 0,
                })
                .collect(),
            members: members
                .iter()
                .map(|&(guid, rank)| crate::read::LegacyGuildMember {
                    guid,
                    rank,
                    public_note: String::new(),
                    officer_note: String::new(),
                })
                .collect(),
        }
    }

    #[test]
    fn a_guild_keeps_migrated_members_and_shortens_text_to_the_limits() {
        let source = guild(10, &[(10, 0), (77, 4)]);
        let plan = build(
            "vmangos-main",
            &catalogue(),
            &[account()],
            &[character()],
            &[source],
        );
        let migrated = &plan.guilds[0];
        assert_eq!(migrated.members.len(), 1);
        assert_eq!(migrated.motd.chars().count(), 128);
        assert_eq!(migrated.emblem_style, 1);
        let details: Vec<_> = plan.findings.iter().map(|f| f.detail.as_str()).collect();
        assert!(
            details.contains(&"members that do not migrate: 77"),
            "{details:?}"
        );
        assert!(details.contains(&"shortened to the 1.12 limits: message of the day"));
    }

    #[test]
    fn a_member_of_the_other_faction_is_dropped_and_stale_ranks_are_moved() {
        let mut leader = character();
        leader.guid = 10;
        let mut horde = character();
        horde.guid = 11;
        horde.name = "Horde".to_string();
        horde.race = 2;
        let mut officer = character();
        officer.guid = 12;
        officer.name = "Officer".to_string();
        let mut recruit = character();
        recruit.guid = 13;
        recruit.name = "Recruit".to_string();
        let plan = build(
            "vmangos-main",
            &catalogue(),
            &[account()],
            &[leader, horde, officer, recruit],
            &[guild(10, &[(10, 0), (11, 2), (12, 0), (13, 7)])],
        );
        let ranks: Vec<_> = plan.guilds[0]
            .members
            .iter()
            .map(|member| (member.source_guid, member.rank_id))
            .collect();
        assert_eq!(ranks, [(10, 0), (12, 1), (13, 4)]);
        let details: Vec<_> = plan.findings.iter().map(|f| f.detail.as_str()).collect();
        assert!(
            details.contains(&"member 11 is of the other faction"),
            "{details:?}"
        );
    }

    #[test]
    fn a_guild_whose_leader_does_not_migrate_is_refused() {
        let plan = build(
            "vmangos-main",
            &catalogue(),
            &[account()],
            &[character()],
            &[guild(77, &[(77, 0), (10, 4)])],
        );
        assert!(plan.guilds.is_empty());
        assert!(plan
            .findings
            .iter()
            .any(|f| f.detail == "its leader does not migrate"));
    }

    #[test]
    fn a_contact_migrated_in_an_earlier_run_is_kept() {
        let mut catalogue = catalogue();
        catalogue.migrated.insert("vmangos-main/13".to_string());
        catalogue
            .live_migrated
            .insert("vmangos-main/13".to_string());
        let mut owner = character();
        owner.contacts = vec![crate::read::LegacyContact {
            target: 13,
            flags: SOCIAL_FLAG_FRIEND,
        }];
        let plan = build("vmangos-main", &catalogue, &[account()], &[owner], &[]);
        assert_eq!(
            plan.contacts[0].contacts,
            [MigratedContact {
                target_source_guid: 13,
                ignore: false
            }]
        );
    }

    #[test]
    fn a_plan_links_honor_victims_only_when_the_target_also_migrates() {
        let mut world = catalogue();
        world.migrated.insert("vmangos-main/13".to_string());
        world.live_migrated.insert("vmangos-main/13".to_string());
        let mut owner = character();
        let guid = owner.guid;
        let victim = |victim_source_guid| crate::read::MigratedVictim {
            day: 20000,
            victim_source_guid,
            kills: 2,
        };
        owner.victims = vec![victim(13), victim(14)];
        let plan = build("vmangos-main", &world, &[account()], &[owner], &[]);
        let json = serde_json::to_string(&plan).unwrap();
        let restored: Plan = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.honor_victims[&guid], [victim(13)]);
    }

    #[test]
    fn the_reducer_argument_uses_sats_json() {
        let mut source = character();
        source.position = here(533);
        let json = serde_json::to_value(&plan_one(source).characters[0]).unwrap();
        assert_eq!(json["position"], serde_json::json!({"none": []}));
        assert_eq!(json["account"]["username"], "MIGRANT");
        assert_eq!(json["account"]["salt"], format!("ab{}", "00".repeat(31)));
        assert_eq!(json["rested_xp"], 12);
        assert_eq!(
            serde_json::to_value(MigratedItemLocation::Slot(20)).unwrap(),
            serde_json::json!({"slot": 20})
        );
        assert_eq!(
            serde_json::to_value(MigratedItemLocation::Bag(MigratedBagSlot {
                bag_slot: 20,
                slot: 3
            }))
            .unwrap(),
            serde_json::json!({"bag": {"bag_slot": 20, "slot": 3}})
        );
    }
}
