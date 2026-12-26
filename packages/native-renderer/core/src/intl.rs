//! Locale-sensitive Basic Catalog functions use CLDR data on every backend.
use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, SecondsFormat, Timelike};
use fixed_decimal::{Decimal, SignedRoundingMode, UnsignedRoundingMode};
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

// Intl.NumberFormat rounds ties away from zero, including negative amounts.
const HALF_EXPAND: SignedRoundingMode =
    SignedRoundingMode::Unsigned(UnsignedRoundingMode::HalfExpand);

pub(super) fn format(name: &str, args: &Value, locale: &Locale) -> Option<String> {
    let value = args.get("value")?;
    // The Web number formatters accept null, but the date argument schema
    // only accepts a cleared string. Unresolved bindings fail before this call.
    if name == "formatDate" {
        let pattern = args["format"].as_str()?;
        if value == "" {
            return Some(String::new());
        }
        return date(value, pattern, locale);
    }
    if value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty()) {
        // A cleared count selects the fallback even if a zero form is present.
        return match name {
            "pluralize" => args["other"].as_str().map(str::to_owned),
            "formatNumber" | "formatCurrency" => Some(String::new()),
            _ => None,
        };
    }
    let mut number: Decimal = if let Some(n) = value.as_number() {
        n.to_string()
    } else {
        crate::expressions::number(value)?.to_string()
    }
    .parse()
    .ok()?;
    number.trim_end();
    if name == "pluralize" {
        // Explicit forms for these counts take precedence over CLDR.
        let explicit = match crate::expressions::number(value)? {
            0.0 => args["zero"].as_str(),
            1.0 => args["one"].as_str(),
            2.0 => args["two"].as_str(),
            _ => None,
        };
        if let Some(form) = explicit {
            return Some(form.to_owned());
        }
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
    let grouped = args.get("grouping").is_none_or(crate::expressions::boolean);
    let grouping = if grouped {
        GroupingStrategy::Auto
    } else {
        GroupingStrategy::Never
    };
    let formatter = DecimalFormatter::try_new(locale.clone().into(), grouping.into()).ok()?;
    let decimals = match args.get("decimals") {
        None => None,
        Some(v) => {
            let n = crate::expressions::number(v)?;
            if n.fract() != 0.0 || !(0.0..=100.0).contains(&n) {
                return None;
            }
            Some(n as i16)
        }
    };
    if name == "formatNumber" {
        number.round_with_mode(-decimals.unwrap_or(3), HALF_EXPAND);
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
    // Keep ICU placement and sign, but use Web Core's two decimal places
    // by default even for currencies with different minor-unit precision.
    let first = formatted.find(char::is_numeric)?;
    let (last, ch) = formatted.char_indices().rfind(|(_, c)| c.is_numeric())?;
    let digits = decimals.unwrap_or(2);
    number.round_with_mode(-digits, HALF_EXPAND);
    number.pad_end(-digits);
    number.sign = fixed_decimal::Sign::None;
    formatted.replace_range(
        first..last + ch.len_utf8(),
        &formatter.format(&number).to_string(),
    );
    Some(formatted)
}

fn date(value: &Value, pattern: &str, locale: &Locale) -> Option<String> {
    // Web Core treats unzoned timestamps as UTC. ISO describes the instant,
    // whereas ordinary TR35 patterns format the written wall-clock fields.
    let iso = pattern == "ISO";
    let dt = if let Some(millis) = value.as_i64() {
        let instant = DateTime::from_timestamp_millis(millis)?;
        if iso {
            instant.naive_utc()
        } else {
            instant.with_timezone(&Local).naive_local()
        }
    } else {
        let s = value.as_str()?;
        if let Some(dt) = crate::parse_zoned_datetime(s) {
            if iso {
                dt.naive_utc()
            } else {
                dt.naive_local()
            }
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
    if iso {
        return Some(dt.and_utc().to_rfc3339_opts(SecondsFormat::Millis, true));
    }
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
