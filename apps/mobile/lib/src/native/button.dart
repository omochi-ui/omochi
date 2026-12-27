import 'dart:convert';

import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:flutter/material.dart';

import '../action_input.dart';
import '../context_codec.dart';
import '../draft_state.dart';
import '../messages.dart';
import 'map_template.dart';

class _OtherRow implements Exception {}

ComponentWidgetBuilder nativeButton(
  CatalogImplementation catalog,
  FormRead canRead,
  bool Function(LayoutNode) canSubmit,
) => (context, node, props, buildChild) {
  final owner = node.context!;
  final action = owner.componentModel.properties['action'] as Map?;
  final event = action?['event'];
  final child = props.child('child');
  final label = child == null ? const SizedBox.shrink() : buildChild(child);
  final version = draftVersion(owner.surface.dataModel);
  Future<void> submit() async {
    if (draftVersion(owner.surface.dataModel) != version) return;
    if (node.disposed || owner.surface.isDisposed) return;
    if (event is! Map) {
      props.action('action')?.call();
      return;
    }
    try {
      final resolver = ActionInputFunction(
        owner.dataContext.withUserActivation(),
        catalog.invoke,
        functions: catalog.functions.keys.toSet(),
        checkRead: owner.dataContext.atLeastV10
            ? (path) {
                if (!canRead(node, path)) throw _OtherRow();
              }
            : null,
      );
      final fields = eventContext(event, legacy: !owner.dataContext.atLeastV10);
      final input = await resolver.resolveFields(fields);
      final summary = await resolver.resolve(event['userMessage']);
      if (node.disposed ||
          owner.surface.isDisposed ||
          !context.mounted ||
          draftVersion(owner.surface.dataModel) != version ||
          !identical(action, owner.componentModel.properties['action'])) {
        return;
      }
      await owner.surface.dispatchAction({
        'event': {
          ...event,
          'context': input,
          if (event.containsKey('userMessage'))
            'userMessage': summary is Map || summary is List
                ? jsonEncode(summary)
                : ComponentProps.asString(summary),
        },
      }, node.componentId);
    } on _OtherRow {
      return;
    } catch (error) {
      if (!context.mounted || node.disposed || owner.surface.isDisposed) return;
      await owner.surface.dispatchError(
        core.A2uiRendererError(
          code: 'INVALID_ACTION',
          surfaceId: owner.surface.id,
          message: messagesFor(context)
              .errorActionFailed(describeFailure(error)),
        ),
      );
    }
  }

  final onPressed = props.isValid && canSubmit(node) ? submit : null;
  return switch (props.string('variant')) {
    'primary' => FilledButton(onPressed: onPressed, child: label),
    'borderless' => TextButton(onPressed: onPressed, child: label),
    _ => OutlinedButton(onPressed: onPressed, child: label),
  };
};
