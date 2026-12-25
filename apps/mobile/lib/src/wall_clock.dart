final _isoClock = RegExp(
  r'^(?:(\d{4}-\d\d-\d\d)[Tt ])?((?:[01]\d|2[0-3]):[0-5]\d)(:[0-5]\d(?:[.,]\d+)?)?([zZ]|[+-]\d\d(?::?\d\d)?)?$',
);
final _isoDate = RegExp(r'^\d{4}-\d\d-\d\d$');

DateTime _onDay(DateTime day, DateTime clock) => DateTime.utc(
  day.year,
  day.month,
  day.day,
  clock.hour,
  clock.minute,
  clock.second,
  clock.millisecond,
  clock.microsecond,
);

class _Limit {
  const _Limit(this.stamp, {this.daily = false, this.seconds});

  final DateTime stamp;
  final bool daily;
  // A calendar-only limit leaves the selected time of day intact.
  final String? seconds;

  DateTime at(DateTime value) {
    if (daily) return _onDay(value, stamp);
    if (seconds == null) return _onDay(stamp, value);
    return stamp;
  }
}

// UTC here is a calendar for wall-clock arithmetic, not the user's zone.
// A device-local DateTime would normalize a valid 02:30 to 03:30 in a DST gap.
class WallClock {
  WallClock(
    this.raw, {
    required bool enableDate,
    required this.time,
    String? min,
    String? max,
  }) : date = !time || enableDate {
    final match = _isoClock.firstMatch(raw);
    if (!time) {
      final day = DateTime.tryParse(raw);
      if (day != null) initial = DateTime.utc(day.year, day.month, day.day);
    } else if (match != null && (match[1] != null) == date) {
      final local = '${match[1] ?? '1970-01-01'}T${match[2]}${match[3] ?? ''}';
      initial = DateTime.tryParse('${local}Z');
      if (date) _separator = raw[10];
      _seconds = match[3] ?? '';
      _zone = match[4] ?? '';
      if (_zone.isNotEmpty && initial != null) {
        _offset = initial!.difference(DateTime.parse('$local$_zone'));
      }
    }
    _lower = _bound(min);
    _upper = _bound(max);
    final first = firstDay;
    if (first != null && lastDay != null && first.isAfter(_upper!.at(first))) {
      _lower = _upper = null;
    }
  }

  final String raw;
  final bool date, time;
  DateTime? initial;
  _Limit? _lower, _upper;
  String _seconds = ':00', _zone = '', _separator = 'T';
  Duration _offset = Duration.zero;

  DateTime? get firstDay => _lower?.daily == true ? null : _lower?.stamp;
  DateTime? get lastDay => _upper?.daily == true ? null : _upper?.stamp;

  _Limit? _bound(String? value) {
    if (value == null) return null;
    if (date && (_isoDate.hasMatch(value) || !time)) {
      final day = DateTime.tryParse(value);
      return day == null
          ? null
          : _Limit(DateTime.utc(day.year, day.month, day.day));
    }
    final match = _isoClock.firstMatch(value);
    if (match == null || !date && match[1] != null) return null;
    final stamp = match[1] == null
        ? '1970-01-01T$value'
        : value.replaceFirst('t', 'T');
    final parsed = DateTime.tryParse(match[4] == null ? '${stamp}Z' : stamp);
    if (parsed == null) return null;
    return _Limit(
      match[4] == null ? parsed : parsed.add(_offset),
      daily: match[1] == null,
      seconds: match[3] ?? ':00',
    );
  }

  // Both editing and draft restoration compare against the same limits,
  // including the seconds hidden by the picker.
  ({DateTime stamp, String seconds})? _clamp(DateTime value) {
    // A date-only limit covers its entire day. Compare dates first, so
    // that a separate time limit can still clamp within the boundary day.
    final lower = _lower;
    final upper = _upper;
    if (lower != null && lower.seconds == null && value.isBefore(lower.stamp)) {
      value = lower.at(value);
    }
    if (upper != null && upper.seconds == null && value.isAfter(upper.stamp)) {
      value = upper.at(value);
    }
    final start = lower?.seconds == null ? null : lower!.at(value);
    final end = upper?.seconds == null ? null : upper!.at(value);
    _Limit? limit;
    if (start != null && end != null && start.isAfter(end)) {
      // A mixed daily/dated pair can leave a day with no permitted time.
      if (!_lower!.daily || !_upper!.daily) return null;
      // A reversed pair of daily bounds spans midnight. Only the open
      // interval from end to start is outside the range.
      if (value.isBefore(start) && value.isAfter(end)) {
        limit = start.difference(value) < value.difference(end)
            ? _lower
            : _upper;
      }
    } else if (start != null && value.isBefore(start)) {
      limit = _lower;
    } else if (end != null && value.isAfter(end)) {
      limit = _upper;
    }
    return (
      stamp: limit?.at(value) ?? value,
      seconds: limit?.seconds ?? _seconds,
    );
  }

  bool get inRange => initial != null && _clamp(initial!)?.stamp == initial;

  String? combine(DateTime day, int hour, int minute) {
    final picked = DateTime.utc(
      date ? day.year : 1970,
      date ? day.month : 1,
      date ? day.day : 1,
      hour,
      minute,
      initial?.second ?? 0,
      initial?.millisecond ?? 0,
      initial?.microsecond ?? 0,
    );
    final bounded = _clamp(picked);
    if (bounded == null) return null;
    if (bounded.stamp == initial) return raw;
    final stamp = bounded.stamp.toIso8601String();
    final calendar = stamp.substring(0, 10);
    if (!time) return calendar;
    final prefix = date ? '$calendar$_separator' : '';
    return '$prefix${stamp.substring(11, 16)}${bounded.seconds}$_zone';
  }
}
