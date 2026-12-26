import 'package:a2ui_core/a2ui_core.dart';

/// Evaluate the event in the clicked template instance, exactly once.
class ActionInputFunction {
  const ActionInputFunction(
    this.context,
    this.invoke, {
    this.functions,
    this.checkRead,
  });
  final DataContext context;
  final Set<String>? functions;
  final void Function(String path)? checkRead;
  final Object? Function(String, Map<String, dynamic>, DataContext) invoke;
  Future<Object?> resolve(Object? value, [int depth = 0]) async {
    if (depth > 100) {
      throw StateError('Action input exceeds maximum expression depth');
    }
    if (value is List) {
      return [for (final child in value) await resolve(child, depth + 1)];
    }
    if (value is! Map) return value;
    final v1 = context.atLeastV10;
    final binding = value[v1 ? '@path' : 'path'];
    if (binding is String) {
      final path = context.resolvePath(binding);
      checkRead?.call(path);
      if (!context.dataModel.hasPath(path)) {
        throw StateError('Missing action input reference: $binding');
      }
      return context.dataModel.get(path);
    }
    final name = value[v1 ? '@call' : 'call'];
    if (name is String) {
      final args = value['args'] as Map? ?? const {};
      if (v1 && name == '@index') {
        if (context.index == null) {
          throw StateError('@index requires a template instance');
        }
        if (args.isEmpty) return context.index;
        // Numeric TextFields also write strings. Parse only this argument
        // with the decimal grammar, leaving other references untouched.
        final raw = await resolve(args['offset'], depth + 1);
        final offset = raw is String ? double.tryParse(raw) : raw;
        if (args.length != 1 || offset is! num || !offset.isFinite) {
          throw StateError('@index requires a finite offset');
        }
        return context.index! + offset;
      }
      if (functions != null && !functions!.contains(name)) {
        throw StateError('Unsupported action input function: $name');
      }
      final fields = await _fields(args, depth);
      if (name == 'formatString' &&
          checkRead != null &&
          fields['value'] is String) {
        _checkTemplate(ExpressionParser().parse(fields['value'] as String));
      }
      final output = invoke(name, fields, context);
      final result = output is Future ? await output : output;
      return result is ReadonlySignal ? result.value : result;
    }
    return _fields(value, depth);
  }

  // The catalog resolves interpolated paths internally. Check these reads
  // with its parser as well as the explicit @path expressions above.
  void _checkTemplate(Object? part) {
    if (part is List) {
      part.forEach(_checkTemplate);
    } else if (part is Map) {
      if (part['path'] case final String path) {
        checkRead!(context.resolvePath(path));
      }
      if (part['args'] case final Map args) {
        args.values.forEach(_checkTemplate);
      }
    }
  }

  /// The context is a collection of named expressions, never a binding or call.
  Future<Map<String, dynamic>> resolveFields(Map values) => _fields(values, 0);

  Future<Map<String, dynamic>> _fields(Map values, int depth) async => {
    for (final entry in values.entries)
      _key(entry.key as String): await resolve(entry.value, depth + 1),
  };
  String _key(String key) =>
      context.atLeastV10 && key.startsWith('@@') ? key.substring(1) : key;
}
