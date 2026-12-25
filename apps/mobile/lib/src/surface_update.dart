import 'dart:convert';

import 'package:a2ui_core/a2ui_core.dart' as core;

import 'models.dart';
import 'xid.dart';

Never _invalid() => throw const FormatException('Invalid A2UI surface update');

void _validate(Object? value, String? catalog, int depth) {
  if (value is! Map && value is! List) return;
  if (depth >= 127) _invalid();
  if (value is Map) {
    if (catalog != null &&
        (value.containsKey('@path') || value.containsKey('@call'))) {
      if (!_expression(value) ||
          value.containsKey('catalogId') && value['catalogId'] != catalog) {
        _invalid();
      }
      // Argument names, like event context keys, are fields. Validate
      // their values as expressions without interpreting the map itself.
      if (value['args'] case final Map args) {
        for (final arg in args.values) {
          _validate(arg, catalog, depth + 2);
        }
      }
      return;
    }
    for (final child in value.values) {
      _validate(child, catalog, depth + 1);
    }
  } else {
    for (final child in value as List) {
      _validate(child, catalog, depth + 1);
    }
  }
}

const _basic =
    'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';

bool _expression(Object? value) =>
    value is Map &&
    (value['@path'] is String && value.length == 1 ||
        value['@call'] is String &&
            (!value.containsKey('args') || value['args'] is Map) &&
            value.keys.every(const {'@call', 'args', 'catalogId'}.contains));

// Core recursively interprets @call and @path even on the context map
// itself. Escape only its field names for Core, leaving each expression
// intact. ActionInputFunction decodes this layer when dispatching the event.
Json _protectContext(Json component) {
  final action = component['action'];
  if (component['component'] != 'Button' || action is! Map) return component;
  final event = action['event'];
  if (event is! Map || event['context'] is! Map) return component;
  final fields = (event['context'] as Map).cast<String, dynamic>();
  if (!fields.keys.any((key) => key.startsWith('@'))) return component;
  return {
    ...component,
    'action': <String, dynamic>{
      ...action,
      'event': <String, dynamic>{
        ...event,
        'context': {
          for (final entry in fields.entries)
            (entry.key.startsWith('@') ? '@${entry.key}' : entry.key):
                entry.value,
        },
      },
    },
  };
}

// a2ui_core 0.11 validates metadata again using the engine's Unicode tables.
// Keep the wire names in the input and encode names unknown to that engine
// only in its private model. Escape our prefix too, so aliases never collide.
Json metadataForCore(Object? metadata) {
  if (metadata is! Map || metadata.keys.any((key) => key != 'extensions')) {
    _invalid();
  }
  if (!metadata.containsKey('extensions')) return {};
  final fields = metadata['extensions'];
  if (fields is! Map) _invalid();
  const prefix = '_omochiXid_';
  final extensions = <String, dynamic>{};
  for (final entry in fields.entries) {
    final key = entry.key;
    if (key is! String || !identifier.hasMatch(key)) _invalid();
    final encoded = key.startsWith(prefix) || !core.isValidUax31Identifier(key)
        ? prefix +
              key.codeUnits
                  .map((n) => n.toRadixString(16).padLeft(4, '0'))
                  .join()
        : key;
    extensions[encoded] = entry.value;
  }
  return {'extensions': extensions};
}

List<Json> validateComponents(Object? components, String catalog) {
  if (components is! List || components.isEmpty) _invalid();
  final ids = <String>{};
  final validated = <Json>[];
  for (final component in components) {
    if (component is! Json) _invalid();
    var item = catalog == _basic ? _protectContext(component) : component;
    if (!identifier.hasMatch(item['component'] as String) ||
        !identifier.hasMatch(item['id'] as String) ||
        !ids.add(item['id']) ||
        catalog == _basic && item.containsKey('catalogId') ||
        item.containsKey('@catalogId') && item['@catalogId'] != catalog) {
      _invalid();
    }
    if (item.containsKey('@metadata')) {
      item = {...item, '@metadata': metadataForCore(item['@metadata'])};
    }
    if (item.containsKey('@accessibility')) {
      final access = item['@accessibility'];
      if (access is! Map) _invalid();
      for (final entry in access.entries) {
        final value = entry.value;
        final valid = switch (entry.key) {
          'live' => const {'assertive', 'polite', 'off'}.contains(value),
          'hidden' => value is bool || _expression(value),
          'label' || 'description' => value is String || _expression(value),
          _ => false,
        };
        if (!valid) _invalid();
      }
    }
    if (item.containsKey('@checks')) {
      final checks = item['@checks'];
      if (checks is! List) _invalid();
      for (final check in checks) {
        if (check is! Map ||
            !_expression(check['condition']) ||
            check.containsKey('message') && check['message'] is! String ||
            !check.keys.every(const {'condition', 'message'}.contains)) {
          _invalid();
        }
      }
    }
    // Opaque metadata and unknown custom properties can contain arbitrary JSON.
    for (final entry in item.entries) {
      final expressions =
          entry.key == '@accessibility' ||
          entry.key == '@checks' ||
          catalog == _basic && entry.key != '@metadata';
      _validate(entry.value, expressions ? catalog : null, 5);
    }
    validated.add(item);
  }
  return validated;
}

class ExpansionExceeded extends FormatException {
  const ExpansionExceeded() : super('Surface expansion limit exceeded');
}

/// Count instances, including repeated references and every template row,
/// before passing a candidate to Core's resolver or the object-list adapter.
/// Only the active branch is a cycle: shared children remain legal.
void validateExpansion(
  core.SurfaceModel? surface, {
  List? components,
  Object? data,
  ({String path, Object? value})? edit,
  int maxNodes = 10000,
}) {
  final changes = <String, Map>{};
  final ancestors = <String>{};
  core.DataModel? candidate;
  var remaining = maxNodes;
  var checkingPrefix = false;
  void visit(String id, String path) {
    if (--remaining < 0) throw const ExpansionExceeded();
    if (ancestors.length > 50 || !ancestors.add(id)) {
      // A prefix can grow without bound even though the completed graph
      // fits. Only the mounted resolver needs to avoid seeing that prefix.
      if (checkingPrefix) throw const ExpansionExceeded();
      throw const FormatException('Surface depth limit or cycle');
    }
    final props = changes[id] ?? surface?.componentsModel.get(id)?.properties;
    if (props != null) {
      for (final key in const ['child', 'trigger', 'content']) {
        if (props[key] case final String child) visit(child, path);
      }
      if (props['tabs'] case final List tabs) {
        for (final tab in tabs) {
          visit(tab['child'] as String, path);
        }
      }
      final children = props['children'];
      if (children is List) {
        for (final child in children) {
          visit(child as String, path);
        }
      } else if (children is Map) {
        final template = children['componentId'] as String;
        final base = core.DataModel.resolvePath(
          children['path'] as String,
          path,
        );
        // Only clone for forms whose graph actually reads a template.
        if (candidate == null && edit != null) {
          candidate = core.DataModel(surface!.dataModel.get('/'));
          candidate!.set(edit.path, edit.value);
        } else if (data != null) {
          candidate ??= core.DataModel(data);
        }
        final rows = (candidate ?? surface?.dataModel)?.get(base);
        if (rows is List) {
          for (var i = 0; i < rows.length; i++) {
            visit(template, core.DataModel.resolvePath('$i', base));
          }
        } else if (rows is Map) {
          for (final key in rows.keys.cast<String>()) {
            final segment = key.replaceAll('~', '~0').replaceAll('/', '~1');
            visit(template, '${base == '/' ? '' : base}/$segment');
          }
        }
      }
    }
    ancestors.remove(id);
  }

  try {
    // Always validate the complete graph before considering whether to
    // detach. A real cycle must fail before any component is applied.
    for (final item in components ?? const []) {
      changes[item['id'] as String] = item as Map;
    }
    visit(surface?.rootId ?? 'root', '/');
    if (surface == null || components == null || components.length < 2) return;

    checkingPrefix = true;
    changes.clear();
    // Only replacing an existing branch can shrink a graph: placeholders
    // already count as leaf instances. Check a growing prefix before it can
    // shrink, avoiding a walk per new definition.
    bool branch(Map? props) =>
        props != null &&
        const [
          'child',
          'children',
          'trigger',
          'content',
          'tabs',
        ].any(props.containsKey);
    var grew = false;
    for (final item in components) {
      final id = item['id'] as String;
      if (grew && branch(surface.componentsModel.get(id)?.properties)) {
        remaining = maxNodes;
        visit(surface.rootId, '/');
        grew = false;
      }
      changes[id] = item as Map;
      grew |= branch(item);
    }
  } finally {
    candidate?.dispose();
  }
}

// A form write may have turned a null/absent parent into a container, or
// extended an array. Only the first such slot needs a before-image: every
// remaining ancestor on that path was created by the same write.
typedef FormCreation = ({int depth, bool present, int? length});

FormCreation firstCreatedSlot(core.DataModel model, String path) {
  var prefix = '';
  var depth = 0;
  for (final part in path.split('/').where((part) => part.isNotEmpty)) {
    final parent = model.get(prefix);
    prefix = '$prefix/$part';
    if (model.get(prefix) == null) {
      return (
        depth: depth,
        present: model.hasPath(prefix),
        length: parent is List ? parent.length : null,
      );
    }
    depth++;
  }
  throw StateError('No missing slot');
}

// Core's patch semantics differ for object deletion and sparse arrays. Build a
// replacement root without writing into the renderer's live data on failure.
Json patchedModel(
  Object? current,
  Json body, {
  bool legacyNull = false,
  FormCreation? rollback,
}) {
  final path = body['path'] ?? '/';
  final value = body['value'];
  final deleting = value == null && !legacyNull;
  if (!body.containsKey('value') ||
      path is! String ||
      path.isNotEmpty && !path.startsWith('/') ||
      utf8.encode(path).length > 8192) {
    _invalid();
  }
  final parts = path
      .split('/')
      .where((s) => s.isNotEmpty)
      .map((s) => s.replaceAll('~1', '/').replaceAll('~0', '~'))
      .toList();
  if (parts.length > 127 ||
      parts.any(
        (s) =>
            utf8.encode(s).length > 1024 ||
            const {'__proto__', 'prototype', 'constructor'}.contains(s),
      )) {
    _invalid();
  }
  var gaps = 100000;
  final numeric = RegExp(r'^(0|[1-9][0-9]*)$');
  Object? patch(Object? node, int depth) {
    if (depth == parts.length) return value;
    if (deleting && node == null) return null;
    final key = parts[depth];
    final last = depth + 1 == parts.length;
    final created = rollback != null && depth >= rollback.depth;
    // Collapse only empty containers introduced by this edit. A subsequent
    // server write may have added siblings that must survive rollback.
    Object? child(Object? current) {
      final next = patch(current, depth + 1);
      if (created &&
          (next is List && next.isEmpty || next is Map && next.isEmpty)) {
        return null;
      }
      return next;
    }

    if (node is List || node == null && numeric.hasMatch(key)) {
      final list = node is List ? List<dynamic>.of(node) : <dynamic>[];
      final index = int.tryParse(key);
      if (!numeric.hasMatch(key) ||
          index == null ||
          index > 10000 ||
          last && deleting && !created) {
        _invalid();
      }
      if (index >= list.length) {
        if (deleting) return node;
        gaps -= index - list.length;
        if (gaps < 0) _invalid();
        list.length = index + 1;
      }
      list[index] = child(list[index]);
      if (created) {
        final length = depth == rollback.depth ? rollback.length ?? 0 : 0;
        while (list.length > length && list.last == null) {
          list.removeLast();
        }
      }
      return list;
    }
    if (node != null && node is! Map) {
      if (deleting) return node;
      _invalid();
    }
    final map = node is Map
        ? Map<String, dynamic>.from(node)
        : <String, dynamic>{};
    if (created) {
      final next = child(map[key]);
      if (next != null || depth == rollback.depth && rollback.present) {
        map[key] = next;
      } else {
        map.remove(key);
      }
    } else if (deleting && last) {
      map.remove(key);
    } else if (!deleting || map[key] != null) {
      map[key] = child(map[key]);
    }
    return map;
  }

  final root = patch(current ?? <String, dynamic>{}, 0);
  if (root is! Map) _invalid();
  // Replay nests the model in updateDataModel, the message and ServiceFrame.
  _validate(root, null, 3);
  return Map<String, dynamic>.from(root);
}
