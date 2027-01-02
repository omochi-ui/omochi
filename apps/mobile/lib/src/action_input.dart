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
  Object? _read(String binding, {bool optional = false}) {
    final path = context.resolvePath(binding);
    checkRead?.call(path);
    if (!context.dataModel.hasPath(path)) {
      if (optional) return null;
      throw StateError('Missing action input reference: $binding');
    }
    return context.dataModel.get(path);
  }

  Future<Object?> resolveMessage(Object? value) async {
    if (value case {'@path': final String binding} when context.atLeastV10) {
      return _read(binding, optional: true);
    }
    return resolve(value);
  }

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
    if (binding is String) return _read(binding);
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
      // A nested formatter can expand another template fetched from data.
      // Guard the catalog's actual reads, including those made by signals.
      final reads = name == 'formatString' && v1
          ? _TemplateReads(context.dataModel, checkRead)
          : null;
      final callContext = reads != null
          ? DataContext(
              reads,
              invoke,
              context.path,
              parent: context.parent,
              index: context.index,
              protocolVersion: context.protocolVersion,
              isUserActivated: context.isUserActivated,
            )
          : context;
      final output = invoke(name, fields, callContext);
      final result = output is Future ? await output : output;
      final resolved = result is ReadonlySignal ? result.value : result;
      if (reads?.missing == true) {
        throw StateError('Missing interpolation binding');
      }
      return resolved;
    }
    return _fields(value, depth);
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

class _TemplateReads extends DataModel {
  _TemplateReads(this.source, this.checkRead);

  final DataModel source;
  final void Function(String)? checkRead;
  bool missing = false;
  void check(String path) {
    checkRead?.call(path);
    if (!source.hasPath(path)) missing = true;
  }

  @override
  Object? get(String path) {
    check(path);
    return source.get(path);
  }

  @override
  bool hasPath(String path) {
    check(path);
    return source.hasPath(path);
  }

  @override
  ReadonlySignal<T?> watch<T extends Object?>(String path) {
    check(path);
    return source.watch<T>(path);
  }
}
