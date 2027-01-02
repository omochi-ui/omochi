//! ISO calendar and wall-clock rules shared by native editors and submission.
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime};
use fancy_regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

/// A missing calendar or clock is empty. Basic also permits lower-case t
/// and a space as the separator.
pub fn split_input_datetime(value: &str) -> (&str, &str) {
    if let Some((date, time)) = value.split_once(['T', 't', ' ']) {
        (date, time)
    } else if value.contains(':') {
        ("", value)
    } else {
        (value, "")
    }
}

// A bound inherits the editor's offset unless it names its own. A
// calendar-only bound never names an instant, even at a day's upper edge.
#[derive(Clone, Copy)]
struct Clock<'a> {
    day: Option<NaiveDate>,
    time: Option<NaiveTime>,
    fraction: &'a str,
    zone: &'a str,
    offset: FixedOffset,
}

impl<'a> Clock<'a> {
    fn parse(value: &'a str) -> Option<Self> {
        // Enforce the wire shape before parsing. Chrono alone accepts
        // incomplete calendar dates and can ignore a trailing offset suffix.
        static ISO: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"^(?:([0-9]{4}-[0-9]{2}-[0-9]{2})(?:[Tt ]|\z))?",
                r"([0-9]{2}:[0-9]{2}(?::[0-5][0-9]([.,][0-9]+)?)?)?",
                r"([Zz]|[+-][0-9]{2}(?::?[0-9]{2})?)?\z",
            ))
            .unwrap()
        });
        let parts = ISO.captures(value).ok()??;
        let part = |i| parts.get(i).map(|m| m.as_str()).unwrap_or_default();
        let (date, clock, fraction, zone) = (part(1), part(2), part(3), part(4));
        let day = if date.is_empty() {
            None
        } else {
            Some(date.parse().ok()?)
        };
        let parsed = match clock.len() {
            0 if day.is_some() && date == value => None,
            0 => return None,
            5 => Some(NaiveTime::parse_from_str(clock, "%H:%M").ok()?),
            _ => Some(NaiveTime::parse_from_str(&clock.replace(',', "."), "%H:%M:%S%.f").ok()?),
        };
        let offset = match zone {
            "" | "Z" | "z" => FixedOffset::east_opt(0)?,
            s if s.len() == 3 => format!("{s}:00").parse().ok()?,
            s => s.parse().ok()?,
        };
        Some(Self {
            day,
            time: parsed,
            fraction,
            zone,
            offset,
        })
    }

    fn stamp(self) -> DateTime<FixedOffset> {
        self.day
            .unwrap_or(DateTime::UNIX_EPOCH.date_naive())
            .and_time(self.time.unwrap_or_default())
            .and_local_timezone(self.offset)
            .unwrap()
    }

    // Compare all supplied fractional digits, including sub-nanoseconds.
    fn key(self) -> (NaiveDateTime, &'a str) {
        (
            self.stamp().naive_local(),
            self.fraction.get(10..).unwrap_or("").trim_end_matches('0'),
        )
    }

    fn project(mut self, date: bool, time: bool, offset: FixedOffset) -> Option<Self> {
        if !date && self.day.is_some() {
            return None;
        }
        if !time {
            self.day?;
            self.time = None;
            self.fraction = "";
        } else if !self.zone.is_empty() {
            let wall = self.stamp().with_timezone(&offset);
            self.day = self.day.map(|_| wall.date_naive());
            self.time = Some(wall.time());
        }
        self.offset = offset;
        Some(self)
    }

    fn limit(self, raw: &'a str) -> Option<Self> {
        Self::parse(raw)?.project(self.day.is_some(), self.time.is_some(), self.offset)
    }

    fn wall(self) -> String {
        let mut text = self.day.map(|day| day.to_string()).unwrap_or_default();
        if let Some(time) = self.time {
            if self.day.is_some() {
                text.push('T');
            }
            text.push_str(&time.format("%H:%M:%S").to_string());
        }
        text
    }

    // Project a daily limit onto the selected day, or move only the day
    // for a calendar boundary. A pair of daily limits can span midnight.
    fn exceeded<'b: 'a>(self, min: &'b str, max: &'b str) -> Option<(&'b str, Self)> {
        let lower = self.limit(min);
        let upper = self.limit(max);
        let mut value = self;
        let day_change = lower
            .filter(|b| b.time.is_none() && self.day < b.day)
            .map(|b| (min, b.day))
            .or_else(|| {
                upper
                    .filter(|b| b.time.is_none() && self.day > b.day)
                    .map(|b| (max, b.day))
            });
        if let Some((_, day)) = day_change {
            value.day = day;
        }
        let at_day = |mut b: Self| {
            b.time?;
            b.day = b.day.or(value.day);
            Some(b)
        };
        let start = lower.and_then(at_day);
        let end = upper.and_then(at_day);
        if let (Some(lo), Some(hi)) = (start, end)
            && lo.key() > hi.key()
            && lower?.day.is_none()
            && upper?.day.is_none()
        {
            if value.key() >= lo.key() || value.key() <= hi.key() {
                return None;
            }
            return Some(if lo.stamp() - value.stamp() < value.stamp() - hi.stamp() {
                (min, lo)
            } else {
                (max, hi)
            });
        }
        start
            .filter(|lo| value.key() < lo.key())
            .map(|lo| (min, lo))
            .or_else(|| end.filter(|hi| value.key() > hi.key()).map(|hi| (max, hi)))
            .or_else(|| day_change.map(|(raw, _)| (raw, value)))
    }
}

/// Parse an ISO datetime with an explicit UTC offset and preserve wall time.
pub fn parse_zoned_datetime(value: &str) -> Option<DateTime<FixedOffset>> {
    let clock = Clock::parse(value)?;
    (clock.day.is_some() && !clock.zone.is_empty()).then(|| clock.stamp())
}

/// Normalize a Basic input to UTC. Bare times use the epoch's calendar date.
pub fn parse_input_datetime(value: &str) -> Option<NaiveDateTime> {
    Some(Clock::parse(value)?.stamp().naive_utc())
}

/// Return the exceeded bound in the editor's offset.
pub fn exceeded_datetime_limit<'a>(
    value: &str,
    min: &'a str,
    max: &'a str,
) -> Option<(&'a str, DateTime<FixedOffset>)> {
    let (raw, clock) = Clock::parse(value)?.exceeded(min, max)?;
    Some((raw, clock.stamp()))
}

// A control with neither flag enabled defaults to a calendar date.
pub(super) fn mode(props: &Value) -> (bool, bool) {
    let time = props["enableTime"] == true;
    (props["enableDate"] == true || !time, time)
}

pub(super) fn accepts(props: &Value, value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    let Some(clock) = Clock::parse(value) else {
        return false;
    };
    let (date, time) = mode(props);
    if date != clock.day.is_some() || time != clock.time.is_some() {
        return false;
    }
    let bound = |key: &str| props.get(key).map_or(Some(""), Value::as_str);
    let (Some(min), Some(max)) = (bound("min"), bound("max")) else {
        return false;
    };
    clock.exceeded(min, max).is_none()
}

/// A date editor renders the same calendar boundaries as the input checker.
pub fn calendar_bound_day(bound: &str, time: &str, with_time: bool) -> Option<NaiveDate> {
    let offset = Clock::parse(time)
        .map(|clock| clock.offset)
        .unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
    Clock::parse(bound)?.project(true, with_time, offset)?.day
}

/// Keep the original clock, including subsecond digits and offset, when
/// only the day changes. Only the explicitly edited fields are replaced.
pub fn input_clock(value: &str) -> Option<(NaiveTime, &str)> {
    let clock = Clock::parse(value)?;
    let suffix = &value[value.len() - clock.zone.len() - clock.fraction.len()..];
    Some((clock.time?, suffix))
}

pub fn bounded_datetime(value: &str, min: &str, max: &str) -> String {
    let Some(clock) = Clock::parse(value) else {
        return value.into();
    };
    let Some((raw, bound)) = clock.exceeded(min, max) else {
        return value.into();
    };
    if clock.day.is_none() && clock.zone.is_empty() && bound.zone.is_empty() {
        return raw.into();
    }
    let mut result = bound.wall();
    if clock.time.is_some() {
        result.push_str(bound.fraction);
        result.push_str(clock.zone);
    }
    result
}

/// Qt and ImGui edit whole wall-clock seconds. Supply their display fields
/// and the remaining suffix separately, without converting to the OS zone.
pub fn datetime_editor(props: &Value) -> Value {
    let (date, time) = mode(props);
    let value = props["value"].as_str().unwrap_or_default();
    let clock = Clock::parse(value);
    // ImGui edits one field at a time. Start within the limits without
    // filling an empty model or changing Qt's empty-value display.
    let start = clock.is_none().then(|| {
        let initial = match (date, time) {
            (true, true) => "2000-01-01T00:00:00",
            (false, true) => "00:00:00",
            _ => "2000-01-01",
        };
        bounded_datetime(
            initial,
            props["min"].as_str().unwrap_or_default(),
            props["max"].as_str().unwrap_or_default(),
        )
    });
    let offset = clock
        .map(|c| c.offset)
        .unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
    let bound = |key: &str| {
        Clock::parse(props[key].as_str()?)?
            .project(date, time, offset)
            .map(Clock::wall)
    };
    json!({
        "value":clock.map(Clock::wall),
        "start":start,
        "suffix":input_clock(start.as_deref().unwrap_or(value)).map(|(_, suffix)|suffix).unwrap_or_default(),
        "min":bound("min"),
        "max":bound("max")
    })
}
