import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:flutter/foundation.dart' show listEquals;
import 'package:material_ui/material_ui.dart';

import '../form_drafts.dart';
import '../wall_clock.dart';
import 'map_template.dart';

typedef _BindingWatch = ({bool Function() current, void Function() stop});

/// The standard builder combines the selected hour and day in the device
/// zone. Read TimeOfDay directly so the original wall time and offset survive.
class WallTimeInput extends StatefulWidget {
  WallTimeInput(this.props, this.node)
    : super(
        key: ValueKey((
          node.dataPath,
          props.writable('value')?.path,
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
  ({String value, _BindingWatch owner})? _cleared;

  // Clearing commits an empty string. Keep the old wall time as a picker
  // default, including its hidden seconds and zone, only for this owner.
  WallClock get _clock {
    final props = widget.props;
    final current = props.string('value') ?? '';
    final prior = _cleared;
    return WallClock(
      current.isEmpty && prior != null && prior.owner.current()
          ? prior.value
          : current,
      enableDate: props.boolean('enableDate') == true,
      time: props.boolean('enableTime') == true,
      min: props.string('min'),
      max: props.string('max'),
    );
  }

  @override
  void didUpdateWidget(WallTimeInput oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.props.value('value') != widget.props.value('value')) {
      _dismiss();
    }
    if (widget.props.value('value') != '' ||
        _cleared?.owner.current() == false) {
      _cleared?.owner.stop();
      _cleared = null;
    }
  }

  void _dismiss() {
    final route = _picker;
    if (route != null) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (route.isActive) route.navigator?.removeRoute(route);
      });
    }
  }

  @override
  void dispose() {
    _dismiss();
    _cleared?.owner.stop();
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

  _BindingWatch _watch(String path, Object? expected) {
    final owner = widget.node.context!;
    final surface = owner.surface;
    final model = surface.dataModel;
    final base = owner.dataContext.resolvePath('.');
    final owners = draftOwners(owner.dataContext);
    final initial = draftBinding(model, base, path, owners: owners);
    var stale = false;
    bool stillCurrent() {
      final current = widget.node.context;
      final binding = current?.componentModel.properties['value'];
      if (stale ||
          !mounted ||
          surface.isDisposed ||
          widget.node.disposed ||
          current == null ||
          !identical(current.surface, surface) ||
          binding is! Map ||
          binding['@path'] is! String ||
          current.dataContext.resolvePath(binding['@path'] as String) != path ||
          !listEquals(owners, draftOwners(current.dataContext)) ||
          model.get(path) != expected) {
        return false;
      }
      if (initial.rows == null) return true;
      final next = draftBinding(
        model,
        base,
        path,
        owners: owners,
        collections: initial.maps,
      );
      return next.present == initial.present &&
          sameDraftRows(next.rows, initial.rows);
    }

    // A row can disappear and return while a dialog is open. Once the
    // owner changes, the result stays stale even if the original returns.
    final stopWatching = watchDraftBinding(surface, path, initial, owners, (
      invalidated,
    ) {
      stale = initial.rows == null || invalidated || !stillCurrent();
    });
    return (current: stillCurrent, stop: stopWatching);
  }

  bool get _boundsReady => resolvedBounds(
    widget.node.context!.componentModel.properties,
    widget.props.value('min'),
    widget.props.value('max'),
  );

  Future<void> _edit({bool clear = false}) async {
    if (_picker != null || widget.node.disposed) return;
    if (!clear && !_boundsReady) return;
    final owner = widget.node.context!;
    final surface = owner.surface;
    final binding = widget.props.writable('value');
    if (binding == null || surface.isDisposed) return;
    final path = owner.dataContext.resolvePath(binding.path);
    if (surface.dataModel.get(path) != binding.value) return;
    _BindingWatch? watch;
    try {
      if (clear) {
        final value = widget.props.string('value') ?? '';
        binding.set('');
        _cleared?.owner.stop();
        _cleared = (value: value, owner: _watch(path, ''));
        return;
      }
      final clock = _clock;
      if (clock.hasEmptyRange) return;
      watch = _watch(path, binding.value);
      final current = clock.initial ?? DateTime.now();
      var day = current;
      if (clock.date) {
        final first = DateUtils.dateOnly(clock.firstDay ?? DateTime(1));
        final last = DateUtils.dateOnly(
          clock.lastDay ?? DateTime(9999, 12, 31),
        );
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
        if (selected == null || !watch.current()) return;
        day = selected;
      }
      TimeOfDay? time;
      if (clock.time) {
        time = await _show<TimeOfDay>(
          TimePickerDialog(initialTime: TimeOfDay.fromDateTime(current)),
        );
        if (time == null || !watch.current()) return;
      }
      final currentOwner = widget.node.context!;
      final props = currentOwner.componentModel.properties;
      if (!resolvedBounds(
        props,
        currentOwner.dataContext.resolveDynamicValue(props['min']),
        currentOwner.dataContext.resolveDynamicValue(props['max']),
      )) {
        return;
      }
      final value = _clock.combine(day, time?.hour ?? 0, time?.minute ?? 0);
      if (value != null) widget.props.writable('value')?.set(value);
    } on core.A2uiDataError catch (error) {
      await surface.dispatchError(
        core.A2uiRendererError(
          code: error.code,
          surfaceId: surface.id,
          message: error.message,
          path: error.path,
        ),
      );
    } finally {
      watch?.stop();
    }
  }

  @override
  Widget build(BuildContext context) {
    final props = widget.props;
    final clock = _clock;
    final moment = props.string('value') == '' ? null : clock.initial;
    final labels = MaterialLocalizations.of(context);
    final writable = props.writable('value') != null;
    final enabled = writable && _boundsReady && !clock.hasEmptyRange;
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
        onTap: enabled ? _edit : null,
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
            suffixIcon: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                if (writable && text.isNotEmpty)
                  IconButton(
                    tooltip: labels.clearButtonTooltip,
                    icon: const Icon(Icons.clear),
                    onPressed: () => _edit(clear: true),
                  ),
                SizedBox.square(
                  dimension: 48,
                  child: Icon(
                    clock.date ? Icons.calendar_today : Icons.access_time,
                  ),
                ),
              ],
            ),
          ),
          child: Text(text),
        ),
      ),
    );
  }
}
