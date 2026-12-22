// The Basic controls edit only the date and HH:mm. Keep all other ISO fields
// as text, including fractional precision beyond JavaScript milliseconds.
const isoClock =
  /^(?:(\d{4}-\d{2}-\d{2})([Tt ]))?(\d{2}:\d{2})(:\d{2})?([.,]\d+)?([Zz]|[+-]\d{2}(?::?\d{2})?)?$/;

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

function zoneMinutes(zone: string) {
  if (zone.length <= 1) return 0;
  const hours = Number(zone.slice(1, 3));
  const minutes = Number(zone.slice(3).replace(':', ''));
  return (zone[0] === '-' ? -1 : 1) * (hours * 60 + minutes);
}

type Clock = NonNullable<ReturnType<typeof parseClock>>;

// Both input limits and final validation use the displayed offset. A
// floating limit is in that offset, never in the browser's local timezone.
export function clockLimit(raw: unknown, source: Clock) {
  const bound = parseClock(raw);
  if (!bound || !!bound.date !== !!source.date) return;
  if (!bound.zone || bound.zone === source.zone) return bound;
  const date = bound.date || '1970-01-01';
  const stamp = Date.parse(
    date + 'T' + bound.time + (bound.seconds || ':00') + 'Z',
  );
  if (!Number.isFinite(stamp)) return;
  const delta = zoneMinutes(source.zone) - zoneMinutes(bound.zone);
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
function comparable(clock: Clock) {
  const fraction = clock.fraction.slice(1).replace(/0+$/, '');
  return clock.date + clock.time + (clock.seconds || ':00') + fraction;
}

export function limitClock(value: string, min: unknown, max: unknown) {
  const clock = parseClock(value);
  if (!clock || (!min && !max)) return value;
  const lower = clockLimit(min, clock);
  const upper = clockLimit(max, clock);
  if (lower && upper && comparable(lower) > comparable(upper)) return value;
  const current = comparable(clock);
  const limit =
    lower && current < comparable(lower)
      ? lower
      : upper && current > comparable(upper)
        ? upper
        : undefined;
  if (!limit) return value;
  const day = limit.date ? limit.date + clock.separator : '';
  return (
    day + limit.time + (limit.seconds || ':00') + limit.fraction + clock.zone
  );
}
