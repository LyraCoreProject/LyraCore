// Writes SQL values as `spacetime sql` 2.14 printed them; expected values in tests use that text.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::Value;

/// The value has a type or shape this module does not write.
#[derive(Debug, PartialEq)]
pub(crate) struct Unsupported;

#[derive(Clone)]
enum Kind {
    Bool,
    Integer(Integer),
    F32,
    String,
    Array(Box<Kind>),
    Product(Vec<Element>),
    Sum(Vec<Element>),
}

#[derive(Clone, Copy, PartialEq)]
enum Integer {
    U8,
    I64,
    U128,
    U256,
    Other,
}

#[derive(Clone)]
struct Element {
    name: Option<String>,
    kind: Kind,
}

#[derive(Clone, Copy)]
struct Place<'a> {
    tuple: &'a [Element],
    field: &'a Element,
}

#[derive(PartialEq)]
enum Format {
    Hex,
    Timestamp,
    Duration,
    Uuid,
    Satn,
}

const IDENTITY_TAG: &str = "__identity__";

fn kind(value: &Value) -> Result<Kind, Unsupported> {
    let (tag, body) = value
        .as_object()
        .filter(|object| object.len() == 1)
        .and_then(|object| object.iter().next())
        .ok_or(Unsupported)?;
    Ok(match tag.as_str() {
        "Bool" => Kind::Bool,
        "U8" => Kind::Integer(Integer::U8),
        "I64" => Kind::Integer(Integer::I64),
        "U128" => Kind::Integer(Integer::U128),
        "U256" => Kind::Integer(Integer::U256),
        "U16" | "U32" | "U64" | "I8" | "I16" | "I32" | "I128" => Kind::Integer(Integer::Other),
        "F32" => Kind::F32,
        "String" => Kind::String,
        "Array" => Kind::Array(Box::new(kind(body)?)),
        "Product" => Kind::Product(elements(&body["elements"])?),
        "Sum" => Kind::Sum(elements(&body["variants"])?),
        _ => return Err(Unsupported),
    })
}

fn elements(value: &Value) -> Result<Vec<Element>, Unsupported> {
    value
        .as_array()
        .ok_or(Unsupported)?
        .iter()
        .map(|element| {
            Ok(Element {
                name: element["name"]["some"].as_str().map(str::to_owned),
                kind: kind(&element["algebraic_type"])?,
            })
        })
        .collect()
}

fn is_newtype(elements: &[Element], tag: &str, inner: Integer) -> bool {
    matches!(
        elements,
        [Element { name: Some(name), kind: Kind::Integer(integer) }] if name == tag && *integer == inner
    )
}

fn format(place: Place) -> Format {
    let is = |tag, inner| {
        is_newtype(place.tuple, tag, inner)
            || matches!(&place.field.kind, Kind::Product(elements) if is_newtype(elements, tag, inner))
    };
    if is(IDENTITY_TAG, Integer::U256) || is("__connection_id__", Integer::U128) {
        Format::Hex
    } else if is("__timestamp_micros_since_unix_epoch__", Integer::I64) {
        Format::Timestamp
    } else if is("__time_duration_micros__", Integer::I64) {
        Format::Duration
    } else if is("__uuid__", Integer::U128) {
        Format::Uuid
    } else {
        Format::Satn
    }
}

fn json<'a, T: Deserialize<'a>>(raw: &'a RawValue) -> Result<T, Unsupported> {
    serde_json::from_str(raw.get()).map_err(|_| Unsupported)
}

fn decimal(raw: &RawValue) -> Result<&str, Unsupported> {
    let token = raw.get();
    let digits = token.strip_prefix('-').unwrap_or(token);
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some(token)
        .ok_or(Unsupported)
}

fn hex(raw: &RawValue) -> Result<String, Unsupported> {
    let text: String = json(raw)?;
    text.bytes()
        .all(|byte| byte.is_ascii_hexdigit())
        .then(|| text.to_ascii_lowercase())
        .ok_or(Unsupported)
}

fn write_integer(
    out: &mut String,
    raw: &RawValue,
    integer: Integer,
    place: Place,
) -> Result<(), Unsupported> {
    match (integer, format(place)) {
        (Integer::U128, Format::Hex) => {
            let value: u128 = decimal(raw)?.parse().map_err(|_| Unsupported)?;
            out.push_str(&format!("0x{value:032x}"));
        }
        // SATS JSON carries a U256 as a hex string without leading zeros.
        (Integer::U256, shown) => {
            let text: String = json(raw)?;
            let digits = text.strip_prefix("0x").ok_or(Unsupported)?;
            if digits.is_empty()
                || digits.len() > 64
                || !digits.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(Unsupported);
            }
            if shown == Format::Hex {
                out.push_str(&format!("0x{:0>64}", digits.to_ascii_lowercase()));
            } else {
                out.push_str(&hex_as_decimal(digits));
            }
        }
        (Integer::U128, Format::Uuid) => return Err(Unsupported),
        (Integer::I64, Format::Duration) => {
            let micros: i64 = decimal(raw)?.parse().map_err(|_| Unsupported)?;
            let sign = if micros < 0 { "-" } else { "+" };
            let magnitude = micros.unsigned_abs();
            out.push_str(&format!(
                "{sign}{}.{:06}",
                magnitude / 1_000_000,
                magnitude % 1_000_000
            ));
        }
        (Integer::I64, Format::Timestamp) => {
            let micros: i64 = decimal(raw)?.parse().map_err(|_| Unsupported)?;
            out.push_str(&rfc3339(micros).ok_or(Unsupported)?);
        }
        _ => out.push_str(decimal(raw)?),
    }
    Ok(())
}

fn hex_as_decimal(digits: &str) -> String {
    let mut value: Vec<u32> = digits
        .chars()
        .map(|digit| digit.to_digit(16).expect("a hex digit"))
        .collect();
    let mut decimal = Vec::new();
    while value.iter().any(|digit| *digit != 0) {
        let mut remainder = 0;
        for digit in &mut value {
            let current = remainder * 16 + *digit;
            *digit = current / 10;
            remainder = current % 10;
        }
        decimal.push(char::from_digit(remainder, 10).expect("a decimal digit"));
    }
    if decimal.is_empty() {
        return "0".to_owned();
    }
    decimal.iter().rev().collect()
}

// chrono's `to_rfc3339`: UTC as `+00:00`, a 0, 3 or 6 digit fraction, a sign on a long year.
fn rfc3339(micros: i64) -> Option<String> {
    let seconds = micros.div_euclid(1_000_000);
    let fraction = micros.rem_euclid(1_000_000);
    let second_of_day = seconds.rem_euclid(86_400);
    // Howard Hinnant's `civil_from_days`, for days since 1970-01-01.
    let shifted = seconds.div_euclid(86_400) + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    // chrono holds no date outside these years, and the CLI panicked on one.
    if !(-262_143..=262_142).contains(&year) {
        return None;
    }
    let year = if (0..=9_999).contains(&year) {
        format!("{year:04}")
    } else {
        format!("{year:+05}")
    };
    let fraction = match fraction {
        0 => String::new(),
        _ if fraction % 1_000 == 0 => format!(".{:03}", fraction / 1_000),
        _ => format!(".{fraction:06}"),
    };
    Some(format!(
        "{year}-{month:02}-{day:02}T{:02}:{:02}:{:02}{fraction}+00:00",
        second_of_day / 3_600,
        second_of_day % 3_600 / 60,
        second_of_day % 60
    ))
}

fn write_value(
    out: &mut String,
    raw: &RawValue,
    kind: &Kind,
    place: Place,
) -> Result<(), Unsupported> {
    match kind {
        Kind::Bool => out.push_str(if json::<bool>(raw)? { "true" } else { "false" }),
        Kind::Integer(integer) => write_integer(out, raw, *integer, place)?,
        Kind::F32 => out.push_str(&(json::<f64>(raw)? as f32).to_string()),
        Kind::String => {
            out.push('"');
            out.push_str(&json::<String>(raw)?);
            out.push('"');
        }
        Kind::Array(element) if matches!(**element, Kind::Integer(Integer::U8)) => {
            out.push_str("0x");
            out.push_str(&hex(raw)?);
        }
        // The CLI wrote the elements of an array with nothing around or between them.
        Kind::Array(element) => {
            for value in json::<Vec<&RawValue>>(raw)? {
                write_value(out, value, element, place)?;
            }
        }
        Kind::Product(fields) => {
            let values: Vec<&RawValue> = json(raw)?;
            if values.len() != fields.len() {
                return Err(Unsupported);
            }
            if format(place) != Format::Satn {
                let place = match &place.field.kind {
                    Kind::Product(inner) => Place {
                        tuple: inner,
                        field: inner.first().ok_or(Unsupported)?,
                    },
                    _ => place,
                };
                for (value, field) in values.into_iter().zip(fields) {
                    write_value(out, value, &field.kind, place)?;
                }
            } else {
                out.push('(');
                for (index, (value, field)) in values.into_iter().zip(fields).enumerate() {
                    if index > 0 {
                        out.push_str(", ");
                    }
                    match &field.name {
                        Some(name) => out.push_str(name),
                        None => out.push_str(&format!("col_{index}")),
                    }
                    out.push_str(" = ");
                    let place = Place {
                        tuple: fields,
                        field,
                    };
                    write_value(out, value, &field.kind, place)?;
                }
                out.push(')');
            }
        }
        Kind::Sum(variants) => {
            let (tag, value): (u8, &RawValue) = json(raw)?;
            let variant = variants.get(usize::from(tag)).ok_or(Unsupported)?;
            let wrapper = [Element {
                name: None,
                kind: kind.clone(),
            }];
            out.push('(');
            match &variant.name {
                Some(name) => out.push_str(name),
                None => out.push_str(&format!("col_{tag}")),
            }
            out.push_str(" = ");
            let place = Place {
                tuple: &wrapper,
                field: &wrapper[0],
            };
            write_value(out, value, &variant.kind, place)?;
            out.push(')');
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct Statement<'a> {
    schema: Value,
    #[serde(borrow)]
    rows: Vec<&'a RawValue>,
}

/// The rows of a `/sql` response body holding one statement, each cell keyed by its column.
pub(crate) fn sql_rows(response: &str) -> Result<Vec<BTreeMap<String, String>>, Unsupported> {
    let statements: Vec<Statement> = serde_json::from_str(response).map_err(|_| Unsupported)?;
    let [statement] = statements.as_slice() else {
        return Err(Unsupported);
    };
    let columns = elements(&statement.schema["elements"])?;
    let mut rows = Vec::with_capacity(statement.rows.len());
    for row in &statement.rows {
        let values: Vec<&RawValue> = json(row)?;
        if values.len() != columns.len() {
            return Err(Unsupported);
        }
        let mut cells = BTreeMap::new();
        for (index, (value, column)) in values.into_iter().zip(&columns).enumerate() {
            let mut cell = String::new();
            let place = Place {
                tuple: &columns,
                field: column,
            };
            write_value(&mut cell, value, &column.kind, place)?;
            let name = column
                .name
                .clone()
                .unwrap_or_else(|| format!("column {index}"));
            cells.insert(name, unquote(&cell));
        }
        rows.push(cells);
    }
    Ok(rows)
}

fn unquote(cell: &str) -> String {
    cell.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(cell)
        .to_owned()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Parameter {
    String,
    Identity,
    Verbatim,
}

/// Each reducer's parameters, from the `/schema?version=10` Module definition.
pub(crate) fn reducer_parameters(schema: &Value) -> Option<BTreeMap<String, Vec<Parameter>>> {
    crate::schema_section(schema, "Reducers")
        .as_array()?
        .iter()
        .map(|reducer| {
            let parameters = reducer["params"]["elements"]
                .as_array()?
                .iter()
                .map(|element| {
                    let kind = &element["algebraic_type"];
                    let fields = kind["Product"]["elements"].as_array();
                    if kind.get("String").is_some() {
                        Parameter::String
                    } else if fields.is_some_and(|fields| {
                        fields.len() == 1
                            && fields[0]["name"]["some"] == IDENTITY_TAG
                            && fields[0]["algebraic_type"].get("U256").is_some()
                    }) {
                        Parameter::Identity
                    } else {
                        Parameter::Verbatim
                    }
                })
                .collect();
            Some((reducer["source_name"].as_str()?.to_owned(), parameters))
        })
        .collect()
}

/// The request body `spacetime call` sent: it quoted bare strings and wrapped identities.
pub(crate) fn reducer_arguments(parameters: &[Parameter], arguments: &[&str]) -> String {
    let shaped: Vec<String> = arguments
        .iter()
        .zip(parameters)
        .map(|(argument, parameter)| match parameter {
            Parameter::Identity => {
                let argument = argument.trim_matches('"');
                match argument.as_bytes() {
                    [b'0', b'x', ..] => format!("[\"{argument}\"]"),
                    [b'c', b'2', b'0', b'0', ..] => format!("[\"0x{argument}\"]"),
                    _ => argument.to_owned(),
                }
            }
            Parameter::String if !argument.starts_with('"') || !argument.ends_with('"') => {
                format!("\"{argument}\"")
            }
            _ => (*argument).to_owned(),
        })
        .collect();
    format!("[{}]", shaped.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(schema: &str, rows: &str) -> String {
        format!(
            r#"[{{"schema":{{"elements":[{schema}]}},"rows":{rows},"total_duration_micros":81,"stats":{{"rows_inserted":0,"rows_deleted":0,"rows_updated":0}}}}]"#
        )
    }

    fn column(name: &str, kind: &str) -> String {
        format!(r#"{{"name":{{"some":"{name}"}},"algebraic_type":{kind}}}"#)
    }

    const IDENTITY: &str = r#"{"Product":{"elements":[{"name":{"some":"__identity__"},"algebraic_type":{"U256":[]}}]}}"#;
    const TIMESTAMP: &str = r#"{"Product":{"elements":[{"name":{"some":"__timestamp_micros_since_unix_epoch__"},"algebraic_type":{"I64":[]}}]}}"#;
    const DURATION: &str = r#"{"Product":{"elements":[{"name":{"some":"__time_duration_micros__"},"algebraic_type":{"I64":[]}}]}}"#;
    const UNIT: &str = r#"{"Product":{"elements":[]}}"#;

    fn cell(kind: &str, value: &str) -> Result<String, Unsupported> {
        let mut rows = sql_rows(&response(&column("c", kind), &format!("[[{value}]]")))?;
        Ok(rows.remove(0).remove("c").expect("the cell"))
    }

    #[test]
    fn rows_key_each_cell_by_its_column() {
        let schema = [
            column("id", r#"{"U64":[]}"#),
            column("username", r#"{"String":[]}"#),
            column("banned", r#"{"Bool":[]}"#),
        ]
        .join(",");
        let rows = sql_rows(&response(&schema, r#"[[1,"TEST",false],[12,"A",true]]"#)).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], "1");
        assert_eq!(rows[1]["username"], "A");
        assert_eq!(rows[1]["banned"], "true");
    }

    #[test]
    fn a_statement_that_selects_nothing_has_no_rows() {
        assert!(sql_rows(&response("", "[]")).unwrap().is_empty());
    }

    #[test]
    fn an_identity_is_sixty_four_hex_digits() {
        assert_eq!(
            cell(IDENTITY, r#"["0xc200e6"]"#).unwrap(),
            format!("0x{:0>64}", "c200e6")
        );
    }

    #[test]
    fn a_bare_u256_is_decimal() {
        assert_eq!(
            cell(
                r#"{"U256":[]}"#,
                r#""0xc200e3b99206190efa80944df903bede55bfb2434fda6b736876c4eea39b1382""#
            )
            .unwrap(),
            "87750264324542637333191156232126282934999889213283091867210751666351398130562"
        );
        assert_eq!(cell(r#"{"U256":[]}"#, r#""0x0""#).unwrap(), "0");
    }

    #[test]
    fn a_connection_id_is_thirty_two_hex_digits() {
        let kind = r#"{"Product":{"elements":[{"name":{"some":"__connection_id__"},"algebraic_type":{"U128":[]}}]}}"#;
        assert_eq!(
            cell(kind, "[255]").unwrap(),
            "0x000000000000000000000000000000ff"
        );
    }

    #[test]
    fn a_timestamp_shows_only_the_fraction_it_needs() {
        assert_eq!(
            cell(TIMESTAMP, "[6090868832432936]").unwrap(),
            "2163-01-05T04:00:32.432936+00:00"
        );
        assert_eq!(
            cell(TIMESTAMP, "[951782400250000]").unwrap(),
            "2000-02-29T00:00:00.250+00:00"
        );
        assert_eq!(cell(TIMESTAMP, "[0]").unwrap(), "1970-01-01T00:00:00+00:00");
    }

    #[test]
    fn a_timestamp_before_1970_or_past_9999_keeps_chronos_form() {
        assert_eq!(
            cell(TIMESTAMP, "[-1]").unwrap(),
            "1969-12-31T23:59:59.999999+00:00"
        );
        assert_eq!(
            cell(TIMESTAMP, "[-62198755200000000]").unwrap(),
            "-0001-01-01T00:00:00+00:00"
        );
        assert_eq!(
            cell(TIMESTAMP, "[253402300800000000]").unwrap(),
            "+10000-01-01T00:00:00+00:00"
        );
        assert_eq!(
            cell(TIMESTAMP, &format!("[{}]", i64::MAX)),
            Err(Unsupported)
        );
    }

    #[test]
    fn a_schedule_names_its_variant_and_formats_the_interval() {
        let kind = format!(
            r#"{{"Sum":{{"variants":[{{"name":{{"some":"Interval"}},"algebraic_type":{DURATION}}},{{"name":{{"some":"Time"}},"algebraic_type":{TIMESTAMP}}}]}}}}"#
        );
        assert_eq!(
            cell(&kind, "[0,[1000000]]").unwrap(),
            "(Interval = (__time_duration_micros__ = +1.000000))"
        );
    }

    #[test]
    fn an_option_shows_its_variant() {
        let kind = format!(
            r#"{{"Sum":{{"variants":[{{"name":{{"some":"some"}},"algebraic_type":{{"U32":[]}}}},{{"name":{{"some":"none"}},"algebraic_type":{UNIT}}}]}}}}"#
        );
        assert_eq!(cell(&kind, "[1,[]]").unwrap(), "(none = ())");
        assert_eq!(cell(&kind, "[0,7]").unwrap(), "(some = 7)");
    }

    #[test]
    fn bytes_are_hex_and_other_arrays_run_together() {
        assert_eq!(
            cell(r#"{"Array":{"U8":[]}}"#, r#""00ff""#).unwrap(),
            "0x00ff"
        );
        assert_eq!(cell(r#"{"Array":{"U32":[]}}"#, "[1,23]").unwrap(), "123");
    }

    #[test]
    fn a_float_prints_as_rust_displays_it() {
        assert_eq!(cell(r#"{"F32":[]}"#, "-8949.95").unwrap(), "-8949.95");
        assert_eq!(cell(r#"{"F32":[]}"#, "1.0").unwrap(), "1");
    }

    #[test]
    fn a_string_keeps_its_text_and_loses_only_the_outer_quotes() {
        assert_eq!(
            cell(r#"{"String":[]}"#, r#""two\nlines | \"café\"""#).unwrap(),
            "two\nlines | \"café\""
        );
        let nested = format!(
            r#"{{"Product":{{"elements":[{}]}}}}"#,
            column("message", r#"{"String":[]}"#)
        );
        assert_eq!(cell(&nested, r#"["A|B"]"#).unwrap(), r#"(message = "A|B")"#);
    }

    #[test]
    fn an_unknown_type_is_refused() {
        assert_eq!(cell(r#"{"Ref":3}"#, "1"), Err(Unsupported));
        assert_eq!(cell(r#"{"F64":[]}"#, "449.5"), Err(Unsupported));
    }

    #[test]
    fn call_arguments_quote_bare_strings_and_wrap_identities() {
        let parameters = [Parameter::String, Parameter::Identity, Parameter::Verbatim];
        assert_eq!(
            reducer_arguments(&parameters, &["Stormwind", "c200ab", "7"]),
            r#"["Stormwind", ["0xc200ab"], 7]"#
        );
        assert_eq!(
            reducer_arguments(&parameters, &[r#""quoted""#, r#""0x01""#, "[1]"]),
            r#"["quoted", ["0x01"], [1]]"#
        );
    }

    #[test]
    fn call_arguments_beyond_the_parameters_are_dropped() {
        assert_eq!(
            reducer_arguments(&[Parameter::Verbatim], &["1", "2"]),
            "[1]"
        );
    }

    #[test]
    fn reducer_parameters_tell_strings_and_identities_apart() {
        let schema = format!(
            r#"{{"sections":[{{"Reducers":[{{"source_name":"greet","params":{{"elements":[{},{},{}]}}}}]}}]}}"#,
            column("name", r#"{"String":[]}"#),
            column("who", IDENTITY),
            column("count", r#"{"U32":[]}"#),
        );
        let schema = serde_json::from_str(&schema).unwrap();
        assert_eq!(
            reducer_parameters(&schema).unwrap()["greet"],
            [Parameter::String, Parameter::Identity, Parameter::Verbatim]
        );
    }
}
