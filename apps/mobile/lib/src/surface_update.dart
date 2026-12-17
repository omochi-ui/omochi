import 'dart:convert';

import 'models.dart';

Never _invalid() => throw const FormatException('Invalid A2UI surface update');

void _validate(Object? value, String? catalog, int depth) {
  if (value is! Map && value is! List) return;
  if (depth > 125) _invalid();
  if (value is Map) {
    if (catalog != null &&
        value.containsKey('@call') &&
        value.containsKey('catalogId') &&
        value['catalogId'] != catalog) {
      _invalid();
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

void validateComponents(Object? components, String catalog) {
  if (components is! List) _invalid();
  for (final item in components) {
    if (item is! Map ||
        !RegExp(r'^[A-Za-z_][A-Za-z0-9_]*$')
            .hasMatch(item['component'] as String) ||
        item.containsKey('@catalogId') && item['@catalogId'] != catalog) {
      _invalid();
    }
    final access = item['@accessibility'];
    if (access is Map &&
        access.containsKey('live') &&
        !const {'assertive', 'polite', 'off'}.contains(access['live'])) {
      _invalid();
    }
    _validate(item, catalog, 1);
  }
}

// Core's patch semantics differ for object deletion and sparse arrays. Build a
// replacement root without writing into the renderer's live data on failure.
Json patchedModel(Object? current, Json body) {
  final path = body['path'] ?? '/';
  final value = body['value'];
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
    final key = parts[depth];
    final last = depth + 1 == parts.length;
    if (node is List || node == null && numeric.hasMatch(key)) {
      final list = node is List ? List<dynamic>.of(node) : <dynamic>[];
      final index = int.tryParse(key);
      if (!numeric.hasMatch(key) ||
          index == null ||
          index > 10000 ||
          last && value == null) {
        _invalid();
      }
      if (index >= list.length) {
        if (value == null) return node;
        gaps -= index - list.length;
        if (gaps < 0) _invalid();
        list.length = index + 1;
      }
      list[index] = patch(list[index], depth + 1);
      return list;
    }
    if (node != null && node is! Map) {
      if (value == null) return node;
      _invalid();
    }
    final map = node is Map
        ? Map<String, dynamic>.from(node)
        : <String, dynamic>{};
    if (value == null && last) {
      map.remove(key);
    } else if (value != null || map[key] != null) {
      map[key] = patch(map[key], depth + 1);
    }
    return map;
  }

  final root = patch(current ?? <String, dynamic>{}, 0);
  if (root is! Map) _invalid();
  _validate(root, null, 1);
  return Map<String, dynamic>.from(root);
}
