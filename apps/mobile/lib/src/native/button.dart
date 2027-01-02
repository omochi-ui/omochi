import 'dart:convert';

import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:flutter/material.dart';

import '../action_input.dart';
import '../context_codec.dart';
import '../draft_state.dart';
import '../messages.dart';
import 'map_template.dart';

class _BlockedInput implements Exception {}

ComponentWidgetBuilder nativeButton(
  CatalogImplementation catalog,
  FormRead canRead,
) => (context, node, props, buildChild) {
  final owner = node.context!;
  final action = owner.componentModel.properties['action'] as Map?;
  final event = action?['event'];
  final child = props.child('child');
  final label = child == null ? const SizedBox.shrink() : buildChild(child);
  final version = draftVersion(owner.surface.dataModel);
  bool current() =>
      !node.disposed &&
      !owner.surface.isDisposed &&
      context.mounted &&
      draftVersion(owner.surface.dataModel) == version &&
      identical(action, owner.componentModel.properties['action']);

  Future<void> submit() async {
    if (!current()) return;
    try {
      final resolver = ActionInputFunction(
        owner.dataContext.withUserActivation(),
        (name, args, context) {
          if (!current()) throw _BlockedInput();
          return catalog.invoke(name, args, context);
        },
        functions: catalog.functions.keys.toSet(),
        checkRead: owner.dataContext.atLeastV10
            ? (path) {
                if (!canRead(node, path)) throw _BlockedInput();
              }
            : null,
      );
      if (event is! Map) {
        if (owner.dataContext.atLeastV10 && action?['functionCall'] is Map) {
          await resolver.resolve(action!['functionCall']);
        } else {
          props.action('action')?.call();
        }
        return;
      }
      final fields = eventContext(event, legacy: !owner.dataContext.atLeastV10);
      final input = await resolver.resolveFields(fields);
      final summary = await resolver.resolveMessage(event['userMessage']);
      if (!current()) return;
      await owner.surface.dispatchAction({
        'event': {
          ...(Map.of(event)..remove('userMessage')),
          'context': input,
          if (summary != null)
            'userMessage': summary is Map || summary is List
                ? jsonEncode(summary)
                : ComponentProps.asString(summary),
        },
      }, node.componentId);
    } on _BlockedInput {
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

  final onPressed = props.isValid ? submit : null;
  return switch (props.string('variant')) {
    'primary' => FilledButton(onPressed: onPressed, child: label),
    'borderless' => TextButton(onPressed: onPressed, child: label),
    _ => OutlinedButton(onPressed: onPressed, child: label),
  };
};
