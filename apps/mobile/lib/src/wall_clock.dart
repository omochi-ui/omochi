bool resolvedBounds(Map declaration, Object? min, Object? max) =>
    (!declaration.containsKey('min') || min is String) &&
    (!declaration.containsKey('max') || max is String);

final _isoClock = RegExp(
  r'^(?:(\d{4}-\d\d-\d\d)[Tt ])?((?:[01]\d|2[0-3]):[0-5]\d)(:[0-5]\d(?:[.,]\d+)?)?([zZ]|[+-](?:[01]\d|2[0-3])(?::?[0-5]\d)?)?$',
);
final _isoDate = RegExp(r'^\d{4}-\d\d-\d\d$');

// DateTime.parse normalizes impossible dates and converts zoned instants
// to UTC. Validate the written calendar day first, before either operation.
DateTime? _calendar(String value) {
  if (!_isoDate.hasMatch(value)) return null;
  final day = DateTime.tryParse('${value}T00:00:00Z');
  return day != null && day.toIso8601String().startsWith(value) ? day : null;
}

RegExpMatch? _clock(String value) {
  final match = _isoClock.firstMatch(value);
  final day = match?[1];
  return day != null && _calendar(day) == null ? null : match;
}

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

class _Time implements Comparable<_Time> {
  const _Time(this.stamp, this.seconds);

  final DateTime stamp;
  final String seconds;

  @override
  int compareTo(_Time other) {
    final order = stamp.compareTo(other.stamp);
    if (order != 0) return order;
    // DateTime retained the first six digits of :ss.ffffff. Compare the
    // remaining digits as written, padding shorter fractions with zeros.
    for (var i = 10; i < seconds.length || i < other.seconds.length; i++) {
      final a = i < seconds.length ? seconds.codeUnitAt(i) : 0x30;
      final b = i < other.seconds.length ? other.seconds.codeUnitAt(i) : 0x30;
      if (a != b) return a - b;
    }
    return 0;
  }
}

class _Limit {
  const _Limit(this.stamp, {this.daily = false, this.seconds});

  final DateTime stamp;
  final bool daily;
  // A calendar-only limit leaves the selected time of day intact.
  final String? seconds;

  _Time at(_Time value) {
    if (seconds == null) {
      return _Time(_onDay(stamp, value.stamp), value.seconds);
    }
    return _Time(daily ? _onDay(value.stamp, stamp) : stamp, seconds!);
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
    final match = _clock(raw);
    if (!time) {
      initial = _calendar(raw);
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
  }

  final String raw;
  final bool date, time;
  DateTime? initial;
  _Limit? _lower, _upper;
  String _seconds = ':00', _zone = '', _separator = 'T';
  Duration _offset = Duration.zero;

  DateTime? get firstDay => _lower?.daily == true ? null : _lower?.stamp;
  DateTime? get lastDay => _upper?.daily == true ? null : _upper?.stamp;

  // Only daily bounds can wrap at midnight. A crossed pair of dated
  // limits has no valid instant, even within a single calendar day.
  bool get hasEmptyRange {
    final first = firstDay;
    if (first == null || lastDay == null) return false;
    final start = _Time(first, _lower!.seconds ?? '');
    return start.compareTo(_upper!.at(start)) > 0;
  }

  _Limit? _bound(String? value) {
    if (value == null) return null;
    final match = _clock(value);
    if (date && (!time || _isoDate.hasMatch(value))) {
      final day = _calendar(match?[1] ?? value);
      return day == null ? null : _Limit(day);
    }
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
  _Time? _clamp(DateTime picked) {
    if (hasEmptyRange) return null;
    var value = _Time(picked, _seconds);
    // A date-only limit covers its entire day. Compare dates first, so
    // that a separate time limit can still clamp within the boundary day.
    final lower = _lower;
    final upper = _upper;
    if (lower != null &&
        lower.seconds == null &&
        value.stamp.isBefore(lower.stamp)) {
      value = lower.at(value);
    }
    if (upper != null &&
        upper.seconds == null &&
        value.stamp.isAfter(upper.stamp)) {
      value = upper.at(value);
    }
    final start = lower?.seconds == null ? null : lower!.at(value);
    final end = upper?.seconds == null ? null : upper!.at(value);
    if (start != null && end != null && start.compareTo(end) > 0) {
      // A mixed daily/dated pair can leave a day with no permitted time.
      if (!_lower!.daily || !_upper!.daily) return null;
      // A reversed pair of daily bounds spans midnight. Only the open
      // interval from end to start is outside the range.
      if (value.compareTo(start) < 0 && value.compareTo(end) > 0) {
        return start.stamp.difference(value.stamp) <
                value.stamp.difference(end.stamp)
            ? start
            : end;
      }
    } else if (start != null && value.compareTo(start) < 0) {
      return start;
    } else if (end != null && value.compareTo(end) > 0) {
      return end;
    }
    return value;
  }

  bool _matchesInitial(_Time? value) =>
      initial != null && value?.compareTo(_Time(initial!, _seconds)) == 0;

  bool get inRange => initial != null && _matchesInitial(_clamp(initial!));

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
    if (_matchesInitial(bounded)) return raw;
    final stamp = bounded.stamp.toIso8601String();
    final calendar = stamp.substring(0, 10);
    if (!time) return calendar;
    final prefix = date ? '$calendar$_separator' : '';
    return '$prefix${stamp.substring(11, 16)}${bounded.seconds}$_zone';
  }
}
