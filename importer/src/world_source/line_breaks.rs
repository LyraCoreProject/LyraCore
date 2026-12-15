//! The SQLite export drops CR before LF. Restore only English fields whose
//! break sequences were checked against the reference World database.
use super::{Cell, TableStorage};

pub(super) fn restore(columns: &TableStorage, cells: &mut [Cell]) {
    let table = columns.table.as_str();
    let fields: &[&str] = match table {
        "quest_template" => &["Details", "Objectives"],
        "broadcast_text" => &["male_text", "female_text"],
        "mail_text_template" => &["content_default"],
        "page_text" => &["text"],
        _ => return,
    };
    let number = |name: &str| match cells.get(*columns.indices.get(name)?)? {
        Cell::Number(value) => value.parse::<u32>().ok(),
        _ => None,
    };
    let Some(entry) = number("entry") else { return };
    let patch = number("patch").unwrap_or_default();
    for &field in fields {
        let Some(&index) = columns.indices.get(field) else {
            continue;
        };
        let Some(pattern) = breaks(table, field, entry, patch) else {
            continue;
        };
        let Cell::Text(text) = &mut cells[index] else {
            continue;
        };
        if let Some(restored) = expand(text, pattern) {
            *text = restored.into_boxed_str();
        } else {
            eprintln!("warning: unexpected line breaks in {table}.{field} entry {entry} patch {patch}, preserving source");
        }
    }
}

// C = CRLF, L = LF, R = a separate CR immediately following the last LF.
// Consume an existing CR only when the reference has one at that position.
fn expand(text: &str, pattern: &str) -> Option<String> {
    let mut result = String::with_capacity(text.len() + pattern.len());
    let mut rest = text;
    for code in pattern.bytes() {
        if code == b'R' {
            rest = rest.strip_prefix('\r').unwrap_or(rest);
            result.push('\r');
            continue;
        }
        let (line, tail) = rest.split_once('\n')?;
        result.push_str(line);
        if code == b'C' && !line.ends_with('\r') {
            result.push('\r');
        }
        result.push('\n');
        rest = tail;
    }
    if rest.contains('\n') {
        return None;
    }
    result.push_str(rest);
    Some(result)
}

fn breaks(table: &str, field: &str, entry: u32, patch: u32) -> Option<&'static str> {
    Some(match (table, field) {
        ("quest_template", "Details") => match (entry, patch) {
            (172, 0) => "CCCC",
            (4542, 0) => "LCL",
            (7876, 6)
            | (7874, 6)
            | (7789, 6)
            | (8305, 7)
            | (8584, 7)
            | (8606, 7)
            | (8736, 7)
            | (8987, 8)
            | (8741, 7)
            | (7875, 6)
            | (8294, 6) => "C",
            _ => return None,
        },
        ("quest_template", "Objectives") => match (entry, patch) {
            (8519, 7) | (8598, 7) | (8736, 7) | (8943, 8) | (9241, 9) | (8741, 7) => "C",
            _ => return None,
        },
        ("broadcast_text", "male_text" | "female_text") => match entry {
            9881 | 9927 => "C",
            _ => return None,
        },
        ("mail_text_template", "content_default") => match entry {
            87 => "CCCCCC",
            101 | 107 => "CCCCC",
            112 | 114 | 115 | 116 => "CCCC",
            _ => return None,
        },
        ("page_text", "text") => match entry {
            49 | 51 | 300 | 1312 | 1431 | 1435 => "LCRLCR",
            52 => "LCRLCRLR",
            229 | 449 => "CCCCCCC",
            230 | 232 | 233 | 234 | 448 | 1731 | 2153 | 2172 | 2711 | 2786 | 2840 => "CCCCCC",
            231 | 261 | 373 | 410 | 1432 | 1652 | 2131 | 2693 | 2694 | 2819 | 2828 | 2838 => "CCCC",
            262 => "CCCCCCCCCCCCCCCCCCCCCC",
            263 => "CCCCCCCCCCCCCCCC",
            265 => "CCCCCCCCCCCCC",
            286 => "LRLCRLRLRLCRLCRLCR",
            293 | 297 => "LCCRLCR",
            294 | 296 | 298 | 299 | 301 | 308 | 395 | 953 | 954 | 1433 => "LCR",
            295 => "LCRLCCRLCR",
            302 => "LCCR",
            371 => "CCCCCCCCCCCCCC",
            372 | 374 | 375 | 1591 | 2611 | 2797 | 2829 | 2830 | 2831 | 2832 | 2833 | 2834 => "CC",
            452 | 454 | 455 | 456 | 458 => "LR",
            528 => "LRLRLRLRLR",
            571 | 2695 | 2822 => "CCCCCCCC",
            850 => "CCC",
            931 | 2802 => "CCCCCCCCC",
            1311 => "LCRLCRLCRLCRLCR",
            1633 | 1634 => "LCRLCRLCRLCRLCRLCR",
            2171 => "LRLRLR",
            2514 => "LCRLRLRLRLR",
            2515 => "LCRLRLRLRLRLCR",
            2633 | 2635 => "CCCCCCCCCCCC",
            2691 => "CCCCCCCCCCC",
            2692 => "CCCCCCCCCC",
            2794 | 2795 | 2796 | 2803 => "C",
            2807 | 2808 | 2809 => "CCCCC",
            _ => return None,
        },
        _ => return None,
    })
}
