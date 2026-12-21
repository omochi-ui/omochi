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
  void write(Object? picked) {
    if (picked is! String || picked.length < 16) return;
    final minute = picked.substring(0, 16);
    final updated = '$minute$seconds';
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
    binding.set(
      minute == match[1]!.replaceFirst(' ', 'T') ? raw : '$updated$zone',
    );
  }

  return ComponentProps({
    ...props,
    if (min != null) 'min': floating(min),
    if (max != null) 'max': floating(max),
    'value': core.WritableBinding<Object?>(local, write, binding.path),
  });
}
