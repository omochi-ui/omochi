import 'dart:convert';

import 'package:a2ui_core/a2ui_core.dart' as core;

import 'package:flutter/foundation.dart';

import 'surface_update.dart';

typedef _Edit = ({
  Object? original,
  Object? value,
  String component,
  String? options,
});
typedef _Draft = ({String? form, Map<String, _Edit> edits});

/// Belongs to one Hub session. Keys include the authenticated Gateway ID,
/// service and Surface. No action, renderer or old capability is retained.
class FormDrafts {
  final _active = <String, _Draft>{};
  final _pending = <String, _Draft>{};

  // Include parent edges and their order. A field can keep its ID and
  // binding while moving into a different form or becoming unreachable.
  String? _form(core.SurfaceModel surface) {
    final components = surface.componentsModel.all.toList()
      ..sort((a, b) => a.id.compareTo(b.id));
    final signature = jsonEncode([
      surface.rootId,
      surface.defaultCatalog?.id,
      surface.protocolVersion,
      for (final component in components)
        // A change to picker options invalidates just its own edit.
        if (component.type == 'ChoicePicker')
          (component.toJson()..remove('options'))
        else
          component.toJson(),
    ]);
    return signature.length <= 65536 ? signature : null;
  }

  bool _same(Object? a, Object? b) =>
      a is List && b is List ? listEquals(a, b) : a == b;

  String? _options(core.ComponentModel component) {
    final options = component.properties['options'];
    if (options is! List ||
        options.any(
          (o) => o is! Map || o['value'] is! String || o['label'] is! String,
        )) {
      return null;
    }
    final encoded = jsonEncode(options);
    return encoded.length <= 32768 ? encoded : null;
  }

  void edit(
    String id,
    core.SurfaceModel surface,
    core.ComponentModel component,
    String path,
    Object? before,
    Object? value,
  ) {
    if (pending(id)) return;
    final fields = _active
        .putIfAbsent(id, () => (form: _form(surface), edits: <String, _Edit>{}))
        .edits;
    final old = fields[path];
    final original = old == null ? before : old.original;
    if (_same(value, original)) {
      fields.remove(path);
      if (fields.isEmpty) _active.remove(id);
      return;
    }
    if (fields.length >= 32 && old == null) {
      // Warn about omitted entries without evicting the first 32 edits.
      fields[''] ??= (
        original: null,
        value: null,
        component: '',
        options: null,
      );
      return;
    }
    final picker = component.type == 'ChoicePicker';
    final options = picker ? _options(component) : null;
    bool supported(Object? v) => picker
        ? options != null && v is List && v.every((item) => item is String)
        : v is String || v is num || v is bool;
    final binding = component.properties['value'];
    final safe =
        supported(original) &&
        supported(value) &&
        (old == null ||
            old.options == options && old.component == component.id) &&
        binding is Map &&
        binding['@path'] == path &&
        path != '/' &&
        jsonEncode([original, value]).length <= 32768;
    Object? copy(Object? v) => !safe
        ? null
        : v is List
        ? List.unmodifiable(v)
        : v;
    fields[path] = (
      original: copy(original),
      value: copy(value),
      component: component.id,
      options: options,
    );
  }

  void reset(String id, String path) {
    _active[id]?.edits.removeWhere(
      (key, _) =>
          path.isEmpty ||
          path == '/' ||
          key == path ||
          key.startsWith('$path/') ||
          key.isNotEmpty && path.startsWith('$key/'),
    );
    if (_active[id]?.edits.isEmpty == true) _active.remove(id);
  }

  void checkForm(String id, core.SurfaceModel surface) {
    final draft = _active[id];
    if (draft != null && draft.form != null && draft.form != _form(surface)) {
      _active[id] = (form: null, edits: draft.edits);
    }
  }

  void retract(String id, core.SurfaceModel surface) {
    checkForm(id, surface);
    final draft = _active.remove(id);
    if (draft == null || draft.edits.isEmpty || pending(id)) return;
    if (_pending.length >= 16) _pending.remove(_pending.keys.first);
    _pending[id] = draft;
  }

  bool pending(String id) => _pending.containsKey(id);

  ({Map<String, _Edit> fields, Object? data}) _restorable(
    String id,
    core.SurfaceModel surface,
  ) {
    final draft = _pending[id];
    if (draft == null || draft.form == null || draft.form != _form(surface)) {
      return (fields: <String, _Edit>{}, data: null);
    }
    Object? model = surface.dataModel.get('/');
    final result = <String, _Edit>{};
    for (final entry in draft.edits.entries) {
      final edit = entry.value;
      final component = surface.componentsModel.get(edit.component);
      final binding = component?.properties['value'];
      if (edit.value == null ||
          component == null ||
          binding is! Map ||
          binding['@path'] != entry.key ||
          !surface.dataModel.hasPath(entry.key) ||
          !_same(surface.dataModel.get(entry.key), edit.original)) {
        continue;
      }
      if (component.type == 'ChoicePicker') {
        if (edit.options == null || _options(component) != edit.options) {
          continue;
        }
        final values = {
          for (final item in component.properties['options'] as List)
            item['value'],
        };
        if (!(edit.value as List).every(values.contains)) continue;
      }
      // New surrounding data can make a previously safe edit over-expand.
      try {
        final candidate = patchedModel(model, {
          'path': entry.key,
          'value': edit.value,
        });
        validateExpansion(surface, data: candidate);
        model = candidate;
        result[entry.key] = edit;
      } on FormatException {
        continue;
      }
    }
    return (fields: result, data: model);
  }

  bool canRestore(String id, core.SurfaceModel surface) =>
      _restorable(id, surface).fields.isNotEmpty;

  List<String> skipped(String id, core.SurfaceModel surface) {
    final kept = _restorable(id, surface).fields;
    return [
      for (final item
          in _pending[id]?.edits.entries ?? <MapEntry<String, _Edit>>[])
        if (!kept.containsKey(item.key)) item.key.isEmpty ? '…' : item.key,
    ];
  }

  void decide(String id, core.SurfaceModel surface, {required bool restore}) {
    if (restore) {
      final (:fields, :data) = _restorable(id, surface);
      if (fields.isEmpty) throw StateError('Form changed');
      surface.dataModel.set('/', data);
      _active[id] = (form: _pending[id]!.form, edits: fields);
    }
    _pending.remove(id);
  }

  void forget(String gateway) {
    _pending.removeWhere((id, _) => id.startsWith('$gateway~'));
    _active.removeWhere((id, _) => id.startsWith('$gateway~'));
  }

  void clear() {
    _pending.clear();
    _active.clear();
  }
}
