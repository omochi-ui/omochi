export function isCalendarDate(value: string): boolean {
  if (!/^[0-9]{4}-[0-9]{2}-[0-9]{2}$/.test(value) || value.startsWith('0000'))
    return false;
  const parsed = new Date(value);
  return (
    Number.isFinite(parsed.valueOf()) &&
    parsed.toISOString().slice(0, 10) === value
  );
}

export function isClockTime(value: string): boolean {
  return /^(?:[01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](?:\.[0-9]+)?(?:[Zz]|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])$/.test(
    value,
  );
}

function dateTime(value: string, separator: RegExp): boolean {
  return (
    isCalendarDate(value.slice(0, 10)) &&
    separator.test(value[10] ?? '') &&
    isClockTime(value.slice(11))
  );
}

export function isDateTime(value: string): boolean {
  return dateTime(value, /^[Tt ]$/);
}

export function isActionTimestamp(value: string): boolean {
  return dateTime(value, /^[Tt]$/);
}
