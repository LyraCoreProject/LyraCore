// ChatHandler::isValidChatMessage checks visible text against the linked
// record, including item quality and the suffix selected by a random property.
use crate::{game_item_enchantment, game_item_random_property, game_item_template, game_spell};
use spacetimedb::ReducerContext;

const COLORS: [u32; 7] = [
    0xff9d9d9d, 0xffffffff, 0xff1eff00, 0xff0070dd, 0xffa335ee, 0xffff8000, 0xffe6cc80,
];

fn each_link(mut text: &str, mut valid: impl FnMut(u32, &str, &str) -> bool) -> bool {
    while let Some((_, tail)) = text.split_once('|') {
        if let Some(after) = tail.strip_prefix('|') {
            text = after;
            continue;
        }
        let Some((hex, link)) = tail.strip_prefix('c').and_then(|s| s.split_once("|H")) else {
            return false;
        };
        if hex.len() != 8
            || !hex
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return false;
        }
        let Ok(color) = u32::from_str_radix(hex, 16) else {
            return false;
        };
        let Some((payload, tail)) = link.split_once("|h[") else {
            return false;
        };
        let Some((caption, after)) = tail.split_once("]|h|r") else {
            return false;
        };
        if payload.contains('|') || caption.contains('|') || !valid(color, payload, caption) {
            return false;
        }
        text = after;
    }
    true
}

fn item_matches(
    color: u32,
    (quality, name, random): (u8, &str, bool),
    properties: &str,
    caption: &str,
    mut enchant: impl FnMut(u32) -> bool,
    mut suffix: impl FnMut(u32) -> Option<String>,
) -> bool {
    if COLORS.get(quality as usize) != Some(&color) {
        return false;
    }
    let mut has_suffix = false;
    let mut enchants = 0;
    let mut parts = properties.split(':').peekable();
    let mut index = 0;
    while let Some(part) = parts.next() {
        let property = index < 3 && parts.peek().is_some();
        index += 1;
        let raw = if property {
            part.strip_prefix('-').unwrap_or(part)
        } else {
            part
        };
        if !raw.bytes().all(|c| c.is_ascii_digit()) {
            return false;
        }
        if !property || part.starts_with('-') || raw.is_empty() {
            continue;
        }
        let Ok(id) = raw.parse::<u32>() else {
            return false;
        };
        if id == 0 {
            continue;
        }
        if random && !has_suffix && suffix(id).is_some_and(|s| format!("{name} {s}") == caption) {
            has_suffix = true;
        } else if !has_suffix {
            enchants += 1;
            if enchants > 2 || !enchant(id) {
                return false;
            }
        }
    }
    if random {
        has_suffix
    } else {
        name == caption
    }
}

pub(super) fn valid(ctx: &ReducerContext, text: &str) -> bool {
    each_link(text, |color, payload, caption| {
        if let Some(id) = payload.strip_prefix("enchant:") {
            return color == 0xffffffff
                && id
                    .parse::<u32>()
                    .ok()
                    .and_then(|spell| ctx.db.game_spell().spell_id().find(spell))
                    .is_some_and(|spell| spell.name == caption);
        }
        let Some((id, properties)) = payload
            .strip_prefix("item:")
            .and_then(|s| s.split_once(':'))
        else {
            return false;
        };
        let Some(item) = id
            .parse::<u32>()
            .ok()
            .and_then(|entry| ctx.db.game_item_template().entry().find(entry))
        else {
            return false;
        };
        item_matches(
            color,
            (item.quality, &item.name, item.random_property != 0),
            properties,
            caption,
            |id| {
                ctx.db
                    .game_item_enchantment()
                    .by_enchant()
                    .filter(id)
                    .next()
                    .is_some()
            },
            |id| {
                ctx.db
                    .game_item_random_property()
                    .property_id()
                    .find(id)
                    .map(|row| row.suffix)
            },
        )
    })
}

#[test]
fn strict_links_close_every_sequence_and_check_item_colors_names_and_properties() {
    let valid = |s: &str| {
        each_link(s, |color, payload, caption| {
            payload.strip_prefix("item:42:").is_some_and(|props| {
                item_matches(
                    color,
                    (2, "Ring", true),
                    props,
                    caption,
                    |id| id == 33,
                    |id| (id == 21).then(|| "of Fire".to_string()),
                )
            })
        })
    };
    let ring = "|cff1eff00|Hitem:42:33:21:0:1|h[Ring of Fire]|h|r";
    assert!(valid(&format!("look || {ring} and {ring}")));
    for bad in [
        ring.replace("ff1eff00", "ffffffff"),
        ring.replace("Fire", "Ice"),
        ring.replace(":33:", ":99:"),
        ring.replace("21:0", "0:0"),
        ring.replace("|r", ""),
        ring.replace("item", "quest"),
    ] {
        assert!(!valid(&bad), "{bad}");
    }
}
