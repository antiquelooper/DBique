//! Reading the type text `format_type` writes (`character varying(100)`, `numeric(10,2)`,
//! `timestamp(3) with time zone`, `text[]`), for two questions the sync asks of a type change: what
//! to cast to, and whether it can lose values.

/// `data_type` without its modifiers, and the modifiers (the text inside the first parentheses
/// outside double quotes). `timestamp(3) with time zone` is `timestamp with time zone` and `3`.
fn split(data_type: &str) -> (String, Vec<&str>) {
    let mut base = String::with_capacity(data_type.len());
    let mut mods = Vec::new();
    let (mut quoted, mut depth, mut from) = (false, 0usize, 0);
    for (at, ch) in data_type.char_indices() {
        match ch {
            '"' => {
                quoted = !quoted;
                if depth == 0 {
                    base.push(ch);
                }
            }
            '(' if !quoted => {
                if depth == 0 {
                    from = at + 1;
                }
                depth += 1;
            }
            ')' if !quoted && depth > 0 => {
                depth -= 1;
                if depth == 0 && mods.is_empty() {
                    mods = data_type[from..at].split(',').map(str::trim).collect();
                }
            }
            _ if depth == 0 => base.push(ch),
            _ => {}
        }
    }
    (base, mods)
}

/// `data_type` without its length, precision and scale: what a cast has to name so the new
/// type's own check (which refuses a value that does not fit) decides, not the cast's, which
/// would cut `varchar(5)` values to length.
pub(super) fn base_type(data_type: &str) -> String {
    split(data_type).0
}

/// A number the modifiers hold at `at`.
fn number(mods: &[&str], at: usize) -> Option<u32> {
    mods.get(at).and_then(|m| m.parse().ok())
}

/// Types that hold any value of the source with no loss and no failing: wider whole numbers and
/// floats, and a date as a timestamp.
const WIDER: [(&str, &str); 11] = [
    ("smallint", "integer"),
    ("smallint", "bigint"),
    ("integer", "bigint"),
    ("smallint", "numeric"),
    ("integer", "numeric"),
    ("bigint", "numeric"),
    ("smallint", "double precision"),
    ("integer", "double precision"),
    ("real", "double precision"),
    ("date", "timestamp without time zone"),
    ("date", "timestamp with time zone"),
];

/// Whether changing a column from type `from` to `to` can lose or round a value, or fail on one
/// that does not fit: a shorter length, fewer digits or fractional seconds, or another type that
/// is not known to hold all of the first's values. Text is the exception: any value has a text
/// form.
pub(super) fn narrows(from: &str, to: &str) -> bool {
    let (from_base, from_mods) = split(from);
    let (to_base, to_mods) = split(to);
    if from_base != to_base {
        let element = to_base.as_str();
        let text = to_mods.is_empty() && matches!(element, "text" | "character varying");
        let wider = to_mods.is_empty()
            && WIDER
                .iter()
                .any(|&(f, t)| f == from_base.as_str() && t == element);
        return !(text || wider);
    }
    let kind = from_base.trim_end_matches("[]");
    match kind {
        "character varying" | "bit varying" | "character" | "bit" => {
            // `character` and `bit` alone are one long; the varying ones have no limit.
            let unset = matches!(kind, "character" | "bit").then_some(1);
            let len = |m: &[&str]| number(m, 0).or(unset);
            match (len(&from_mods), len(&to_mods)) {
                (_, None) => false,
                (None, Some(_)) => true,
                (Some(f), Some(t)) => t < f,
            }
        }
        "numeric" => match (number(&from_mods, 0), number(&to_mods, 0)) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some(fp), Some(tp)) => {
                let (fs, ts) = (
                    number(&from_mods, 1).unwrap_or(0),
                    number(&to_mods, 1).unwrap_or(0),
                );
                // Digits before the point and digits after it must both fit.
                ts < fs || tp.saturating_sub(ts) < fp.saturating_sub(fs)
            }
        },
        // Fractional seconds: no precision means the default, 6.
        _ if kind.starts_with("timestamp")
            || kind.starts_with("time")
            || kind.starts_with("interval") =>
        {
            number(&to_mods, 0).unwrap_or(6) < number(&from_mods, 0).unwrap_or(6)
        }
        // Any other modifier (a geometry's type and SRID) is not known to widen.
        _ => from_mods != to_mods,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_leave_the_type_name() {
        for (full, base) in [
            ("character varying(100)", "character varying"),
            ("numeric(10,2)", "numeric"),
            ("timestamp(3) with time zone", "timestamp with time zone"),
            ("character varying(5)[]", "character varying[]"),
            ("integer", "integer"),
            ("public.\"We(ird)\"", "public.\"We(ird)\""),
            ("interval day to second(3)", "interval day to second"),
        ] {
            assert_eq!(base_type(full), base, "{full}");
        }
        assert_eq!(split("numeric(10, 2)").1, ["10", "2"]);
    }

    #[test]
    fn a_shorter_length_or_fewer_digits_narrow() {
        for (from, to) in [
            ("character varying(20)", "character varying(5)"),
            ("character varying", "character varying(5)"),
            ("character(5)", "character"),
            ("character varying(1)", "character"),
            ("bit varying(8)", "bit varying(4)"),
            ("numeric(10,2)", "numeric(5,2)"),
            ("numeric(10,2)", "numeric(10,1)"),
            ("numeric", "numeric(10,2)"),
            (
                "timestamp without time zone",
                "timestamp(3) without time zone",
            ),
            ("timestamp(6) with time zone", "timestamp(0) with time zone"),
            ("character varying(20)[]", "character varying(5)[]"),
            ("bigint", "integer"),
            ("integer", "smallint"),
            ("text", "character varying(5)"),
            ("text", "integer"),
            ("integer", "character"),
            ("timestamp without time zone", "timestamp with time zone"),
            ("double precision", "real"),
            ("geometry(Point,4326)", "geometry(Point,3857)"),
        ] {
            assert!(narrows(from, to), "{from} -> {to}");
        }
    }

    #[test]
    fn longer_wider_or_unlimited_do_not_narrow() {
        for (from, to) in [
            ("character varying(5)", "character varying(20)"),
            ("character varying(5)", "character varying"),
            ("character varying(5)", "text"),
            ("character(1)", "character"),
            ("character", "character(3)"),
            ("numeric(5,2)", "numeric(10,2)"),
            ("numeric(5,2)", "numeric"),
            (
                "timestamp(3) without time zone",
                "timestamp without time zone",
            ),
            ("integer", "bigint"),
            ("smallint", "integer"),
            ("integer", "numeric"),
            ("integer", "text"),
            ("jsonb", "text"),
            ("real", "double precision"),
            ("date", "timestamp without time zone"),
            ("text", "text"),
        ] {
            assert!(!narrows(from, to), "{from} -> {to}");
        }
    }
}
