import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:a2ui_flutter/a2ui_flutter.dart';

// The standard pickers edit only the date, hour and minute. Give them
// wall-clock values in the original offset and restore the remaining ISO
// fields before the guarded binding records or publishes the edit.
ComponentProps dateTimeProps(ComponentProps props) {
  final binding = props.writable('value');
  final raw = props.string('value');
  if (binding == null ||
      raw == null ||
      props.boolean('enableDate') != true ||
      props.boolean('enableTime') != true) {
    return props;
  }
  final match = RegExp(
    r'^(\d{4}-\d\d-\d\d[T ]\d\d:\d\d)(:\d\d(?:[.,]\d+)?)?([zZ]|[+-]\d\d:?\d\d)?$',
  ).firstMatch(raw);
  final instant = DateTime.tryParse(raw);
  if (match == null || instant == null) return props;
  final zone = match[3] ?? '';
  final seconds = match[2] ?? '';
  final local = '${match[1]}$seconds';
  final offset = DateTime.parse('${local}Z').difference(instant);
  String floating(DateTime time) => time.toIso8601String().split('Z').first;
  DateTime? bound(String key) {
    final value = DateTime.tryParse(props.string(key) ?? '');
    if (value == null) return null;
    return value.isUtc
        ? value.add(offset)
        : DateTime.parse('${floating(value)}Z');
  }

  final min = bound('min');
  final max = bound('max');
  final initial = DateTime.parse(local);
  final initialDay = floating(initial).substring(0, 10);
  void write(Object? picked) {
    if (picked is! String || picked.length < 16) return;
    // The standard builder combines the selected day and time in the
    // device zone. Recreate its unchanged clock on that day so a DST gap
    // during either initial display or a date-only edit isn't a time edit.
    final selectedDay = picked.substring(0, 10);
    final selected = DateTime.parse(picked);
    final unchanged = DateTime(
      selected.year,
      selected.month,
      selected.day,
      initial.hour,
      initial.minute,
    );
    final sameTime = selected == unchanged;
    final sameDay = selectedDay == initialDay;
    final day = sameDay ? local.substring(0, 10) : selectedDay;
    final time = sameTime ? local.substring(11, 16) : picked.substring(11, 16);
    final updated = '${day}T$time$seconds';
    final next = DateTime.parse('${updated}Z');
    if (min == null || max == null || !min.isAfter(max)) {
      if (min != null && next.isBefore(min)) {
        binding.set('${floating(min)}$zone');
        return;
      }
      if (max != null && next.isAfter(max)) {
        binding.set('${floating(max)}$zone');
        return;
      }
    }
    binding.set(sameDay && sameTime ? raw : '$updated$zone');
  }

  return ComponentProps({
    ...props,
    // Constrain the calendar here. Clamping the time in the device zone
    // could turn an unchanged 02:30 into 03:00 after a DST jump to 03:30.
    // Apply the exact bounds in the source offset only after restoring seconds.
    if (min != null) 'min': floating(min).substring(0, 10),
    if (max != null) 'max': '${floating(max).substring(0, 10)}T23:59:59.999',
    'value': core.WritableBinding<Object?>(local, write, binding.path),
  });
}
