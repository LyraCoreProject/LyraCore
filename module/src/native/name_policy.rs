use std::cell::RefCell;

use lyracore_protocol::codec::CharCreateOutcome as Outcome;
use lyracore_shared::guild::Script;
use regex::{RegexSet, RegexSetBuilder};
use spacetimedb::{reducer, table, ReducerContext, Table};

#[table(accessor = game_player_name_policy)]
pub struct PlayerNamePolicy {
    #[primary_key]
    pub id: u8,
    pub minimum: u8,
    pub strict: u32,
    pub realm_zone: u32,
    pub profane: Vec<String>,
    pub reserved: Vec<String>,
}

impl Default for PlayerNamePolicy {
    fn default() -> Self {
        Self {
            id: 0,
            minimum: 2,
            strict: 0,
            realm_zone: 1,
            profane: Vec::new(),
            reserved: Vec::new(),
        }
    }
}

#[table(accessor = game_reserved_name)]
pub struct ReservedName {
    #[primary_key]
    pub name: String,
}

crate::outside_table_catalog!(game_player_name_policy, game_reserved_name);

/// Apply on the Realm and each World Shard. Patterns come from NamesProfanity
/// and NamesReserved, in their original DBC spelling.
#[reducer]
pub fn native_set_player_name_policy(
    ctx: &ReducerContext,
    minimum: u8,
    strict: u32,
    realm_zone: u32,
    profane: Vec<String>,
    reserved: Vec<String>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if !(2..=12).contains(&minimum) {
        return Err("MinPlayerName must be between 2 and 12".into());
    }
    let policy = PlayerNamePolicy {
        id: 0,
        minimum,
        strict,
        realm_zone,
        profane,
        reserved,
    };
    policy.compile().map_err(|error| error.to_string())?;
    let policies = ctx.db.game_player_name_policy();
    policies.id().delete(0);
    policies.insert(policy);
    Ok(())
}

/// Install both DBC lists and the exact database names in one transaction.
/// Keep the Shard's length, language settings and additional operator reservations.
#[reducer]
pub fn native_import_name_policy(
    ctx: &ReducerContext,
    profane: Vec<String>,
    reserved: Vec<String>,
    exact: Vec<String>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let current = ctx
        .db
        .game_player_name_policy()
        .id()
        .find(0)
        .unwrap_or_default();
    native_set_player_name_policy(
        ctx,
        current.minimum,
        current.strict,
        current.realm_zone,
        profane,
        reserved,
    )?;
    native_set_reserved_names(ctx, exact, true)
}

/// Exact reserved_name entries apply to ordinary players and all Hunter pet renames.
#[reducer]
pub fn native_set_reserved_names(
    ctx: &ReducerContext,
    names: Vec<String>,
    reserved: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let table = ctx.db.game_reserved_name();
    for name in names {
        let name = name.to_lowercase();
        table.name().delete(&name);
        if reserved {
            table.insert(ReservedName { name });
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum Usage {
    Create,
    Login,
}

// Cache only derived data. A rolled-back settings change or another database
// cannot select the wrong matcher because the complete sources are the key.
thread_local! {
    static MATCHER: RefCell<Option<(PlayerNamePolicy, RegexSet)>> = const { RefCell::new(None) };
}

impl PlayerNamePolicy {
    fn compile(&self) -> Result<RegexSet, regex::Error> {
        let patterns = self
            .profane
            .iter()
            .chain(&self.reserved)
            .map(|pattern| pattern.replacen(r"\<", "^", 1).replacen(r"\>", "$", 1));
        RegexSetBuilder::new(patterns)
            .case_insensitive(true)
            .build()
    }

    fn allows(&self, name: &str, usage: Usage) -> bool {
        let holds = |script: Script| name.chars().all(|c| script.holds(c));
        let any = || Script::ALL.into_iter().any(holds);
        if self.strict == 0 {
            return any();
        }
        if self.strict & 1 != 0 && name.bytes().all(|b| b.is_ascii_alphabetic()) {
            return true;
        }
        if self.strict & 2 == 0 {
            return false;
        }
        // ObjectMgr::GetRealmLanguageType returns a zero mask for tournament
        // creation. Basic Latin still needs the independent low bit above.
        match self.realm_zone {
            0 | 1 | 26 | 28 => any(),
            2..=4 | 8..=11 => holds(Script::Latin),
            6 | 14 | 16 => holds(Script::EastAsian),
            12 => holds(Script::Cyrillic),
            _ => matches!(usage, Usage::Login) && any(),
        }
    }

    pub(super) fn check(
        self,
        name: &str,
        usage: Usage,
        security: u8,
        reserved: impl FnOnce(String) -> bool,
    ) -> Result<(), Outcome> {
        let length = name.chars().count();
        if length > 12 {
            return Err(Outcome::TooLong);
        }
        if length < usize::from(self.minimum) {
            return Err(Outcome::TooShort);
        }
        let mut previous = None;
        let mut run = 0;
        for letter in name.chars() {
            run = if previous == Some(letter) { run + 1 } else { 1 };
            if run == 3 {
                return Err(Outcome::ThreeConsecutive);
            }
            previous = Some(letter);
        }
        if !self.allows(name, usage) {
            return Err(Outcome::MixedLanguages);
        }
        self.check_lists(name, |key| security == 0 && reserved(key))
    }

    fn check_lists(self, name: &str, reserved: impl FnOnce(String) -> bool) -> Result<(), Outcome> {
        if !self.profane.is_empty() || !self.reserved.is_empty() {
            let first = MATCHER.with_borrow_mut(|cache| {
                if cache.as_ref().is_none_or(|(old, _)| {
                    old.profane != self.profane || old.reserved != self.reserved
                }) {
                    let set = self.compile().map_err(|_| Outcome::Failed)?;
                    *cache = Some((self, set));
                }
                let (policy, set) = cache.as_ref().expect("matcher initialized");
                Ok::<_, Outcome>(set.matches(name).into_iter().next().map(|i| {
                    if i < policy.profane.len() {
                        Outcome::Profane
                    } else {
                        Outcome::Reserved
                    }
                }))
            })?;
            if let Some(reason) = first {
                return Err(reason);
            }
        }
        if reserved(name.to_lowercase()) {
            return Err(Outcome::Reserved);
        }
        Ok(())
    }
}

pub(super) fn check(
    ctx: &ReducerContext,
    name: &str,
    usage: Usage,
    security: u8,
) -> Result<(), Outcome> {
    ctx.db
        .game_player_name_policy()
        .id()
        .find(0)
        .unwrap_or_default()
        .check(name, usage, security, |key| {
            ctx.db.game_reserved_name().name().find(key).is_some()
        })
}

/// Pet names have their own length and script rules. Only the name lists are shared.
pub(crate) fn pet_name_allowed(ctx: &ReducerContext, name: &str) -> bool {
    ctx.db
        .game_player_name_policy()
        .id()
        .find(0)
        .unwrap_or_default()
        .check_lists(name, |key| {
            ctx.db.game_reserved_name().name().find(key).is_some()
        })
        .is_ok()
}

pub(super) fn requires_rename(
    ctx: &ReducerContext,
    character: &crate::Character,
    security: u8,
) -> bool {
    character.rename_required || check(ctx, &character.name, Usage::Login, security).is_err()
}

pub(super) fn mark_for_rename(ctx: &ReducerContext, mut character: crate::Character) {
    use crate::game_character;
    if !character.rename_required {
        character.rename_required = true;
        ctx.db.game_character().guid().update(character);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Usage::{Create, Login};

    #[test]
    fn strict_masks_combine_basic_latin_with_the_realm_script() {
        let mut p = PlayerNamePolicy {
            strict: 2,
            realm_zone: 12,
            ..Default::default()
        };
        assert!(p.allows("Ёж", Create));
        assert!(!p.allows("Test", Create));
        p.strict = 3;
        assert!(p.allows("Test", Create));
        assert!(!p.allows("Éloïse", Create));
        p.realm_zone = 8;
        assert!(p.allows("Éloïse", Create));
        p.realm_zone = 6;
        assert!(p.allows("東京", Login));
        assert!(!p.allows("東a", Login));
        p.realm_zone = 5;
        p.strict = 2;
        assert!(!p.allows("Test", Create));
        assert!(p.allows("Test", Login));
        p.minimum = 4;
        assert_eq!(p.check("aaa", Login, 0, |_| false), Err(Outcome::TooShort));
    }

    #[test]
    fn patterns_precede_exact_reservations_and_apply_to_staff() {
        let policy = || PlayerNamePolicy {
            profane: vec!["bad".into()],
            reserved: vec![r"\<badger\>".into(), r"\<keeper\>".into()],
            ..Default::default()
        };
        for usage in [Create, Login] {
            assert_eq!(
                policy().check("Badger", usage, 1, |_| false),
                Err(Outcome::Profane)
            );
            assert_eq!(
                policy().check("Notbad", usage, 0, |_| true),
                Err(Outcome::Profane)
            );
            assert_eq!(
                policy().check("KEEPER", usage, 1, |_| false),
                Err(Outcome::Reserved)
            );
            assert!(policy().check("Keepers", usage, 0, |_| false).is_ok());
            assert_eq!(
                policy().check("Éloïse", usage, 0, |key| key == "éloïse"),
                Err(Outcome::Reserved)
            );
            assert!(policy().check("Éloïse", usage, 1, |_| panic!()).is_ok());
        }
        let changed = PlayerNamePolicy {
            reserved: vec!["bad".into()],
            ..Default::default()
        };
        assert_eq!(
            changed.check("Badger", Login, 0, |_| false),
            Err(Outcome::Reserved)
        );
    }

    #[test]
    fn login_checks_stored_case_without_normalizing_again() {
        assert_eq!(
            PlayerNamePolicy::default().check("aaa", Login, 0, |_| false),
            Err(Outcome::ThreeConsecutive)
        );
        assert!(PlayerNamePolicy::default()
            .check("Aaa", Login, 0, |_| false)
            .is_ok());
    }
}
