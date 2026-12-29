// The Basic controls edit only the date and HH:mm. Keep all other ISO fields
// as text, including fractional precision beyond JavaScript milliseconds.
const isoClock =
  /^(?:(\d{4}-\d{2}-\d{2})([Tt ]))?((?:[01]\d|2[0-3]):[0-5]\d)(?:(:[0-5]\d)([.,]\d+)?)?([Zz]|[+-](?:[01]\d|2[0-3])(?::?[0-5]\d)?)?$/;

export function parseClock(value: unknown) {
  if (typeof value !== 'string') return;
  const match = isoClock.exec(value);
  if (!match) return;
  const [
    ,
    date = '',
    separator = 'T',
    time,
    seconds = '',
    fraction = '',
    zone = '',
  ] = match;
  if (date && !calendarDate(date)) return;
  return {
    date,
    separator,
    time,
    seconds,
    fraction,
    zone,
    suffix: seconds + fraction + zone,
  };
}

export function calendarDate(value: unknown) {
  if (typeof value !== 'string' || !/^\d{4}-\d{2}-\d{2}$/.test(value)) return;
  const day = Date.parse(value);
  if (Number.isFinite(day) && new Date(day).toISOString().startsWith(value))
    return value;
}

function zoneMinutes(zone: string) {
  if (zone.length <= 1) return 0;
  const hours = Number(zone.slice(1, 3));
  const minutes = Number(zone.slice(3).replace(':', ''));
  return (zone[0] === '-' ? -1 : 1) * (hours * 60 + minutes);
}

type Clock = NonNullable<ReturnType<typeof parseClock>>;

// Both input limits and final validation use the displayed offset. A
// floating limit is in that offset, never in the browser's local timezone.
export function clockLimit(raw: unknown, zone: string, dated: boolean) {
  const bound = parseClock(raw);
  if (!bound || (bound.date && !dated)) return;
  if (!bound.zone || bound.zone === zone) return bound;
  const date = bound.date || '1970-01-01';
  const stamp = Date.parse(
    date + 'T' + bound.time + (bound.seconds || ':00') + 'Z',
  );
  if (!Number.isFinite(stamp)) return;
  const delta = zoneMinutes(zone) - zoneMinutes(bound.zone);
  const wall = new Date(stamp + delta * 60_000).toISOString();
  return {
    ...bound,
    date: bound.date ? wall.slice(0, 10) : '',
    time: wall.slice(11, 16),
    seconds: wall.slice(16, 19),
  };
}

// ISO fields in one offset compare lexically. Keep the entire fractional
// part instead of rounding to JavaScript's millisecond precision.
function comparable(clock: Clock, selectedDate = '') {
  const fraction = clock.fraction.slice(1).replace(/0+$/, '');
  return (
    (clock.date || selectedDate) +
    clock.time +
    (clock.seconds || ':00') +
    fraction
  );
}

// Used only to choose the closer endpoint once the exact comparison fails.
function secondsOfDay(clock: Clock) {
  const [hours, minutes] = clock.time.split(':').map(Number);
  const seconds = Number(clock.seconds.slice(1));
  return (
    hours * 3600 +
    minutes * 60 +
    seconds +
    Number('0.' + clock.fraction.slice(1))
  );
}

// A fully empty range blocks submission until the limits or input change.
// A date that misses a daily limit can instead revert to the previous day.
export const emptyRange = Symbol('empty clock range');
// Requiring the complete shape here makes alias writes obey the same rules
// as edits made in the date/time controls. A clear is always explicit.
export function limitDateTime(
  value: string,
  {
    enableDate,
    enableTime,
    min,
    max,
  }: {
    enableDate?: boolean;
    enableTime?: boolean;
    min?: unknown;
    max?: unknown;
  },
) {
  if (value === '') return value;
  if (!enableTime) {
    if (!calendarDate(value)) return;
    const first = calendarDate(min) ?? parseClock(min)?.date;
    const last = calendarDate(max) ?? parseClock(max)?.date;
    return (!first || value >= first) && (!last || value <= last)
      ? value
      : undefined;
  }
  const clock = parseClock(value);
  if (!clock || Boolean(clock.date) !== Boolean(enableDate)) return;
  if (!min && !max) return value;
  // A date without a clock includes the entire calendar day. Clamp only
  // the day first, then enforce any time bound on that day.
  const lower = clockLimit(min, clock.zone, !!clock.date);
  const upper = clockLimit(max, clock.zone, !!clock.date);
  if (clock.date) {
    const first = calendarDate(min);
    const last = calendarDate(max);
    const firstDay = first ?? lower?.date;
    const lastDay = last ?? upper?.date;
    if (firstDay && lastDay && firstDay > lastDay) return emptyRange;
    if (first && clock.date < first) clock.date = first;
    if (last && clock.date > last) clock.date = last;
    value = clock.date + value.slice(10);
  }
  const current = comparable(clock);
  const start = lower ? comparable(lower, clock.date) : '';
  const end = upper ? comparable(upper, clock.date) : '';
  let limit: Clock | undefined;
  if (lower && upper && start > end) {
    // A daily limit may leave no selectable time on a dated boundary.
    if (lower.date && upper.date) return emptyRange;
    if (lower.date || upper.date) return;
    // A reversed pair of time-only bounds spans midnight. The open gap
    // between max and min is the only part of the day outside that range.
    if (current <= end || current >= start) return value;
    const now = secondsOfDay(clock);
    limit =
      secondsOfDay(lower) - now < now - secondsOfDay(upper) ? lower : upper;
  } else if (lower && current < start) {
    limit = lower;
  } else if (upper && current > end) {
    limit = upper;
  }
  if (!limit) return value;
  const date = limit.date || clock.date;
  const day = date ? date + clock.separator : '';
  return (
    day + limit.time + (limit.seconds || ':00') + limit.fraction + clock.zone
  );
}
