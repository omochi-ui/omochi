//! Locale-sensitive Basic Catalog functions use CLDR data on every backend.
use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, Timelike};
use fixed_decimal::Decimal;
use icu_calendar::Gregorian;
use icu_datetime::{
    input::{Date, DateTime as CalendarDateTime, Time},
    pattern::{DateTimePattern, FixedCalendarDateTimeNames},
};
use icu_decimal::{DecimalFormatter, options::GroupingStrategy};
use icu_experimental::dimension::currency::formatter::CurrencyFormatter;
use icu_locale_core::Locale;
use icu_plurals::{PluralCategory, PluralRules};
use serde_json::Value;
use writeable::TryWriteable;

pub(super) fn format(name: &str, args: &Value, locale: &Locale) -> Option<String> {
    let value = &args["value"];
    if name == "formatDate" {
        return date(value, args["format"].as_str()?, locale);
    }
    let mut number: Decimal = value.as_number()?.to_string().parse().ok()?;
    number.trim_end();
    if name == "pluralize" {
        let rules = PluralRules::try_new_cardinal(locale.clone().into()).ok()?;
        let category = match rules.category_for(&number) {
            PluralCategory::Zero => "zero",
            PluralCategory::One => "one",
            PluralCategory::Two => "two",
            PluralCategory::Few => "few",
            PluralCategory::Many => "many",
            PluralCategory::Other => "other",
        };
        return args[category]
            .as_str()
            .or_else(|| args["other"].as_str())
            .map(str::to_owned);
    }
    let grouped = args["grouping"].as_bool() != Some(false);
    let grouping = if grouped {
        GroupingStrategy::Auto
    } else {
        GroupingStrategy::Never
    };
    let formatter = DecimalFormatter::try_new(locale.clone().into(), grouping.into()).ok()?;
    let decimals = match args.get("decimals") {
        None => None,
        Some(v) => {
            let n = v.as_f64()?;
            if n.fract() != 0.0 || !(0.0..=100.0).contains(&n) {
                return None;
            }
            Some(n as i16)
        }
    };
    if name == "formatNumber" {
        number.round(-decimals.unwrap_or(3));
        if let Some(n) = decimals {
            number.pad_end(-n)
        } else {
            number.trim_end()
        }
        return Some(formatter.format(&number).to_string());
    }
    let currency = args["currency"]
        .as_str()?
        .to_ascii_uppercase()
        .parse()
        .ok()?;
    let money =
        CurrencyFormatter::try_new_symbol(locale.clone().into(), currency, Default::default())
            .ok()?;
    let mut formatted = money.format_fixed_decimal(&number).to_string();
    if decimals.is_none() && grouped {
        return Some(formatted);
    }
    // ICU currency formatting supplies placement, sign and the currency's native
    // minor-unit precision. Replace only the numeric field for explicit overrides.
    let first = formatted.find(char::is_numeric)?;
    let (last, ch) = formatted.char_indices().rfind(|(_, c)| c.is_numeric())?;
    let default_digits = || {
        money
            .format_fixed_decimal(&0.into())
            .to_string()
            .chars()
            .filter(|c| c.is_numeric())
            .count()
            .saturating_sub(1) as i16
    };
    let digits = decimals.unwrap_or_else(default_digits);
    number.round(-digits);
    number.pad_end(-digits);
    number.sign = fixed_decimal::Sign::None;
    formatted.replace_range(
        first..last + ch.len_utf8(),
        &formatter.format(&number).to_string(),
    );
    Some(formatted)
}

fn zoned_datetime(value: &str) -> Option<DateTime<chrono::FixedOffset>> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(value) {
        return Some(dt);
    }
    // RFC 3339 requires seconds, while ISO 8601 also allows minute precision.
    let (date, time) = value.split_once('T')?;
    let (minutes, zone) = time.split_at_checked(5)?;
    if !zone.starts_with(['Z', '+', '-']) {
        return None;
    }
    DateTime::parse_from_rfc3339(&format!("{date}T{minutes}:00{zone}")).ok()
}

fn date(value: &Value, pattern: &str, locale: &Locale) -> Option<String> {
    let dt = if let Some(millis) = value.as_i64() {
        DateTime::from_timestamp_millis(millis)?
            .with_timezone(&Local)
            .naive_local()
    } else {
        let s = value.as_str()?;
        if let Some(dt) = zoned_datetime(s) {
            dt.naive_local()
        } else if let Ok(dt) = s
            .parse::<NaiveDateTime>()
            .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M"))
        {
            dt
        } else {
            NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)?
        }
    };
    let date = Date::try_new_gregorian(dt.year(), dt.month() as u8, dt.day() as u8).ok()?;
    let time = Time::try_new(
        dt.hour() as u8,
        dt.minute() as u8,
        dt.second() as u8,
        dt.nanosecond(),
    )
    .ok()?;
    let dt = CalendarDateTime { date, time };
    let pattern = DateTimePattern::try_from_pattern_str(pattern).ok()?;
    let mut names = FixedCalendarDateTimeNames::<Gregorian>::try_new(locale.clone().into()).ok()?;
    Some(
        names
            .include_for_pattern(&pattern)
            .ok()?
            .format(&dt)
            .try_write_to_string()
            .ok()?
            .into_owned(),
    )
}
