import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:material_ui/material_ui.dart';

import '../messages.dart';
import 'map_template.dart';

// A clamped thumb does not fire onChanged when tapped at its endpoint.
// Keep the invalid value visible until the user confirms a correction.
Widget? outOfRangeSlider(
  BuildContext context,
  ComponentProps props,
  LayoutNode node,
) {
  final binding = props.writable('value');
  final value = props.number('value');
  final min = props.number('min') ?? 0;
  final max = props.number('max') ?? 100;
  final range = max - min;
  if (binding == null ||
      value == null ||
      !range.isFinite ||
      range < 0 ||
      value >= min && value <= max) {
    return null;
  }
  final limit = value.clamp(min, max);
  final steps = props.number('steps');
  final divisions = steps != null && steps.isFinite && steps >= 1
      ? steps.floor()
      : range > 1 && range <= 1000 && range == range.round()
      ? range.round()
      : null;
  Future<void> commit(double next) async {
    try {
      binding.set(
        next == next.roundToDouble() && next.abs() < 9007199254740992
            ? next.toInt()
            : next,
      );
    } on core.A2uiDataError catch (error) {
      final surface = node.context!.surface;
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

  var position = limit;
  return LimitedBox(
    maxWidth: MediaQuery.maybeSizeOf(context)?.width ?? 400,
    child: Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(
          props.string('label') ?? '',
          style: Theme.of(context).textTheme.titleSmall,
        ),
        StatefulBuilder(
          builder: (context, setState) => Slider(
            value: position,
            min: min,
            max: max,
            divisions: divisions,
            onChanged: (next) => setState(() => position = next),
            onChangeEnd: commit,
          ),
        ),
        TextButton(
          onPressed: () => commit(limit),
          child: Text(
            messagesFor(context).correctSlider(
              ComponentProps.asString(limit)!,
              ComponentProps.asString(value)!,
            ),
          ),
        ),
        if (props.validationErrors.firstOrNull case final error?)
          Text(
            error,
            style: TextStyle(color: Theme.of(context).colorScheme.error),
          ),
      ],
    ),
  );
}
