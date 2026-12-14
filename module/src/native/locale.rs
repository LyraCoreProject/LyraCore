//! World Source locale columns follow LocaleConstant, with English in the base template.
use lyracore_protocol::login_messages::all::Locale;
use lyracore_shared::constants::localized_text::key;
use spacetimedb::{table, ReducerContext};

#[table(accessor = game_localized_text)]
pub struct LocalizedText {
    #[primary_key]
    pub id: u64,
    pub loc1: String,
    pub loc2: String,
    pub loc3: String,
    pub loc4: String,
    pub loc5: String,
    pub loc6: String,
    pub loc7: String,
    pub loc8: String,
}
crate::outside_table_catalog!(game_localized_text);

pub(super) fn column(locale: Locale) -> u8 {
    match locale {
        Locale::KoKr => 1,
        Locale::FrFr => 2,
        Locale::DeDe => 3,
        Locale::EnCn => 4,
        Locale::ZhTw | Locale::EnTw => 5,
        Locale::EsEs => 6,
        Locale::EsMx => 7,
        Locale::RuRu => 8,
        _ => 0,
    }
}

pub(super) fn session(ctx: &ReducerContext, account: u64) -> u8 {
    crate::auth::account_locale(ctx, account)
}

pub(super) fn viewer(ctx: &ReducerContext, guid: u64) -> u8 {
    super::world_session(ctx, guid).map_or(0, |p| p.locale)
}

impl LocalizedText {
    fn select(self, locale: u8) -> Option<String> {
        let text = match locale {
            1 => self.loc1,
            2 => self.loc2,
            3 => self.loc3,
            4 => self.loc4,
            5 => self.loc5,
            6 => self.loc6,
            7 => self.loc7,
            8 => self.loc8,
            _ => return None,
        };
        (!text.is_empty()).then_some(text)
    }
}

pub(super) fn item_name(locale: u8, base: &str, suffix: &str) -> String {
    match locale {
        1 => format!("{suffix} {base}"),
        4 | 5 => format!("{suffix}{base}"),
        _ => format!("{base} {suffix}"),
    }
}

pub(super) fn apply(ctx: &ReducerContext, locale: u8, field: u32, entry: u32, base: &mut String) {
    if locale == 0 || entry == 0 {
        return;
    }
    if let Some(text) = lookup(ctx, locale, key(field, entry)) {
        *base = text;
    }
}

pub(crate) fn system(ctx: &ReducerContext, guid: u64, id: u32) -> String {
    use lyracore_shared::constants::localized_text::{SYSTEM, SYSTEM_DEFAULT};
    let mut text = String::new();
    apply(ctx, viewer(ctx, guid), SYSTEM, id, &mut text);
    if text.is_empty() {
        // The World Source's content_default is stored in the first column of its own row.
        apply(ctx, 1, SYSTEM_DEFAULT, id, &mut text);
    }
    text
}

pub(super) fn lookup(ctx: &ReducerContext, locale: u8, id: u64) -> Option<String> {
    if locale == 0 || id == 0 {
        return None;
    }
    ctx.db
        .game_localized_text()
        .id()
        .find(id)
        .and_then(|row| row.select(locale))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> LocalizedText {
        LocalizedText {
            id: key(1, 6),
            loc1: "코볼트 졸개".into(),
            loc2: "Vermine kobold".into(),
            loc3: "Koboldgezücht".into(),
            loc4: String::new(),
            loc5: String::new(),
            loc6: String::new(),
            loc7: String::new(),
            loc8: "Кобольд-вредитель".into(),
        }
    }

    #[test]
    fn logon_locale_selects_the_matching_template_column_or_preserves_base_text() {
        assert_eq!(
            names().select(column(Locale::FrFr)).as_deref(),
            Some("Vermine kobold")
        );
        assert_eq!(
            names().select(column(Locale::RuRu)).as_deref(),
            Some("Кобольд-вредитель")
        );
        assert_eq!(names().select(column(Locale::EnUs)), None);
        assert_eq!(names().select(column(Locale::EsEs)), None);
    }
}
