import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:material_ui/material_ui.dart';

import '../form_drafts.dart';
import 'map_template.dart';

final _isoClock = RegExp(
  r'^(?:(\d{4}-\d\d-\d\d)[Tt ])?((?:[01]\d|2[0-3]):[0-5]\d)(:[0-5]\d(?:[.,]\d+)?)?([zZ]|[+-]\d\d(?::?\d\d)?)?$',
);

// UTC here is a calendar for wall-clock arithmetic, not the user's zone.
// A device-local DateTime would normalize a valid 02:30 to 03:30 in a DST gap.
class _WallClock {
  _WallClock(this.props) {
    final raw = props.string('value') ?? '';
    final match = _isoClock.firstMatch(raw);
    if (!time) {
      initial = DateTime.tryParse(raw)?.toLocal();
    } else if (match != null && (match[1] != null) == date) {
      final local = '${match[1] ?? '1970-01-01'}T${match[2]}${match[3] ?? ''}';
      initial = DateTime.tryParse('${local}Z');
      if (date) separator = raw[10];
      seconds = match[3] ?? '';
      zone = match[4] ?? '';
      if (zone.isNotEmpty && initial != null) {
        offset = initial!.difference(DateTime.parse('$local$zone'));
      }
    }
    min = _bound('min');
    max = _bound('max');
    if (min != null && max != null && min!.isAfter(max!)) min = max = null;
  }

  final ComponentProps props;
  bool get time => props.boolean('enableTime') == true;
  bool get date => !time || props.boolean('enableDate') == true;
  DateTime? initial, min, max;
  String seconds = ':00', zone = '', separator = 'T';
  Duration offset = Duration.zero;

  DateTime? _bound(String key) {
    final value = props.string(key);
    if (value == null) return null;
    if (!time) return DateTime.tryParse(value)?.toLocal();
    // DateTime.parse also accepts an hour alone, and silently carries
    // values like 42 into the following day.
    if (!date) {
      final match = _isoClock.firstMatch(value);
      if (match == null || match[1] != null) return null;
    }
    final stamp = date ? value.replaceFirst('t', 'T') : '1970-01-01T$value';
    final parsed = DateTime.tryParse(stamp);
    if (parsed == null) return null;
    if (parsed.isUtc) return parsed.add(offset);
    return DateTime.tryParse(
      stamp.length == 10 ? '${stamp}T00:00Z' : '${stamp}Z',
    );
  }

  String combine(DateTime day, TimeOfDay? time) {
    if (time == null) {
      final bound = min != null && day.isBefore(min!)
          ? min!
          : max != null && day.isAfter(max!)
          ? max!
          : day;
      return bound.toIso8601String().substring(0, 10);
    }
    final calendar = date
        ? day.toIso8601String().substring(0, 10)
        : '1970-01-01';
    final clock =
        '${time.hour.toString().padLeft(2, '0')}:${time.minute.toString().padLeft(2, '0')}';
    final stamp = '${calendar}T$clock$seconds';
    final picked = DateTime.parse('${stamp}Z');
    final bounded = min != null && picked.isBefore(min!)
        ? min!
        : max != null && picked.isAfter(max!)
        ? max!
        : picked;
    if (bounded == initial) return props.string('value')!;
    final result = bounded == picked
        ? stamp
        : bounded.toIso8601String().split('Z').first;
    return '${date ? result.replaceRange(10, 11, separator) : result.substring(11)}$zone';
  }
}

/// The standard builder combines the selected hour and day in the device
/// zone. Read TimeOfDay directly so the original wall time and offset survive.
class WallTimeInput extends StatefulWidget {
  // Replacing the binding or its value invalidates a picker already open.
  WallTimeInput(this.props, this.node)
    : super(
        key: ValueKey((
          props.writable('value')?.path,
          props.string('value'),
          props.boolean('enableDate'),
          props.boolean('enableTime'),
        )),
      );
  final ComponentProps props;
  final LayoutNode node;

  @override
  State<WallTimeInput> createState() => _WallTimeInputState();
}

class _WallTimeInputState extends State<WallTimeInput> {
  Route<Object?>? _picker;

  @override
  void dispose() {
    final route = _picker;
    if (route != null) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (route.isActive) route.navigator?.removeRoute(route);
      });
    }
    super.dispose();
  }

  Future<T?> _show<T>(Widget dialog) async {
    final navigator = Navigator.of(context, rootNavigator: true);
    final route = DialogRoute<T>(
      context: context,
      themes: InheritedTheme.capture(from: context, to: navigator.context),
      builder: (_) => dialog,
    );
    _picker = route;
    try {
      return await navigator.push(route);
    } finally {
      _picker = null;
    }
  }

  Future<void> _pick() async {
    if (_picker != null || widget.node.disposed) return;
    final owner = widget.node.context!;
    final surface = owner.surface;
    final binding = widget.props.writable('value');
    if (binding == null || surface.isDisposed) return;
    final model = surface.dataModel;
    final path = owner.dataContext.resolvePath(binding.path);
    final base = owner.dataContext.resolvePath('.');
    final initial = draftBinding(model, base, path);
    final root = initial.rows == null ? model.get('/') : null;
    bool stillCurrent() {
      if (!mounted ||
          surface.isDisposed ||
          widget.node.disposed ||
          !identical(owner, widget.node.context) ||
          model.get(path) != binding.value) {
        return false;
      }
      // The resolved value alone cannot identify a row after a reorder.
      // Oversized snapshots are usable only while the root is unchanged.
      if (initial.rows == null) return identical(root, model.get('/'));
      final next = draftBinding(model, base, path);
      return next.present == initial.present &&
          sameDraftRows(next.rows, initial.rows);
    }

    final clock = _WallClock(widget.props);
    final current = clock.initial ?? DateTime.now();
    var day = current;
    if (clock.date) {
      final first = DateUtils.dateOnly(clock.min ?? DateTime(1));
      final last = DateUtils.dateOnly(clock.max ?? DateTime(9999, 12, 31));
      final today = DateUtils.dateOnly(current);
      final selected = await _show<DateTime>(
        DatePickerDialog(
          firstDate: first,
          lastDate: last,
          initialDate: today.isBefore(first)
              ? first
              : today.isAfter(last)
              ? last
              : today,
        ),
      );
      if (selected == null || !stillCurrent()) return;
      day = selected;
    }
    TimeOfDay? time;
    if (clock.time) {
      time = await _show<TimeOfDay>(
        TimePickerDialog(initialTime: TimeOfDay.fromDateTime(current)),
      );
      if (time == null || !stillCurrent()) return;
    }
    try {
      widget.props
          .writable('value')
          ?.set(_WallClock(widget.props).combine(day, time));
    } on core.A2uiDataError catch (error) {
      await surface.dispatchError(
        core.A2uiRendererError(
          code: error.code,
          surfaceId: surface.id,
          message: error.message,
          path: error.path,
        ),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final props = widget.props;
    final clock = _WallClock(props);
    final moment = clock.initial;
    final labels = MaterialLocalizations.of(context);
    final enabled = props.writable('value') != null;
    final text = moment == null
        ? props.string('value') ?? ''
        : [
            if (clock.date) labels.formatShortDate(moment),
            if (clock.time)
              labels.formatTimeOfDay(
                TimeOfDay.fromDateTime(moment),
                alwaysUse24HourFormat: MediaQuery.alwaysUse24HourFormatOf(
                  context,
                ),
              ),
          ].join(' ');
    return LimitedBox(
      maxWidth: MediaQuery.maybeSizeOf(context)?.width ?? 400,
      child: InkWell(
        onTap: enabled ? _pick : null,
        child: InputDecorator(
          isEmpty: text.isEmpty,
          decoration: InputDecoration(
            enabled: enabled,
            labelText: props.string('label'),
            helperText: [
              for (final result in props.validationResults)
                if (result.severity == 'warning' || result.severity == 'info')
                  ?result.message,
            ].firstOrNull,
            errorText: props.validationErrors.firstOrNull,
            border: const OutlineInputBorder(),
            suffixIcon: Icon(
              clock.date ? Icons.calendar_today : Icons.access_time,
            ),
          ),
          child: Text(text),
        ),
      ),
    );
  }
}
