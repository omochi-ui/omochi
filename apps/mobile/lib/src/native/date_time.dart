import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:material_ui/material_ui.dart';

import '../draft_state.dart';
import '../form_drafts.dart';
import '../surface_update.dart';
import '../wall_clock.dart';
import 'map_template.dart';

WallClock _clock(ComponentProps props) => WallClock(
  props.string('value') ?? '',
  enableDate: props.boolean('enableDate') == true,
  time: props.boolean('enableTime') == true,
  min: props.string('min'),
  max: props.string('max'),
);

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
    final owners = draftOwners(owner.dataContext);
    final initial = draftBinding(model, base, path, owners: owners);
    var stale = false;
    bool stillCurrent() {
      if (stale ||
          !mounted ||
          surface.isDisposed ||
          widget.node.disposed ||
          !identical(owner, widget.node.context) ||
          model.get(path) != binding.value) {
        return false;
      }
      if (initial.rows == null) return true;
      final next = draftBinding(model, base, path, owners: owners);
      return next.present == initial.present &&
          sameDraftRows(next.rows, initial.rows);
    }

    final clock = _clock(widget.props);
    if (clock.hasEmptyRange) return;
    // A row can disappear and return while a dialog is open. Once the
    // owner changes, the result stays stale even if the original returns.
    final watched = {canonicalPointer(path), ...?initial.rows?.keys};
    final stopWatching = watchDraftVersion(model, (invalidated) {
      stale =
          initial.rows == null ||
          watched.any((key) => invalidatesDraft(invalidated, key)) ||
          !stillCurrent();
    });
    try {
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
      final value = _clock(widget.props)
          .combine(day, time?.hour ?? 0, time?.minute ?? 0);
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
      stopWatching();
    }
  }

  @override
  Widget build(BuildContext context) {
    final props = widget.props;
    final clock = _clock(props);
    final moment = clock.initial;
    final labels = MaterialLocalizations.of(context);
    final enabled = props.writable('value') != null && !clock.hasEmptyRange;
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
