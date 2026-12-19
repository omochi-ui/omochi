import 'dart:convert';

import 'package:a2ui_core/a2ui_core.dart' as core;

import 'surface_update.dart';

typedef _Edit = ({Object? original, Object value, String component});
typedef _Draft = ({String? form, Map<String, _Edit> edits});

/// Belongs to one Hub session. Keys include the authenticated Gateway ID,
/// service and Surface. No action, renderer or old capability is retained.
class FormDrafts {
  final _active = <String, Map<String, _Edit>>{};
  final _pending = <String, _Draft>{};

  // Only restore fixed, absolute fields with the same component and action
  // declarations. A recycled row or new server default is ambiguous.
  String? _form(core.SurfaceModel surface) {
    final signature = jsonEncode([
      surface.defaultCatalog?.id,
      surface.protocolVersion,
      for (final component in surface.componentsModel.all)
        if (component.properties.containsKey('action') ||
            component.properties.containsKey('value'))
          component.toJson(),
    ]);
    return signature.length <= 65536 ? signature : null;
  }

  void edit(
    String id,
    core.ComponentModel component,
    String path,
    Object? before,
    Object? value,
  ) {
    final fields = _active.putIfAbsent(id, () => {});
    if (pending(id)) return;
    final original = fields.containsKey(path) ? fields[path]!.original : before;
    if (value == original) {
      fields.remove(path);
      return;
    }
    if (value is! String && value is! num && value is! bool ||
        original is! String && original is! num && original is! bool ||
        component.properties['value'] is! Map ||
        component.properties['value']['@path'] != path ||
        path == '/' ||
        fields.length >= 32 && !fields.containsKey(path) ||
        jsonEncode([original, value]).length > 32768) {
      // Retain a warning only when exact restoration is not safe.
      fields.clear();
      fields[''] = (original: null, value: false, component: '');
      return;
    }
    fields[path] = (original: original, value: value!, component: component.id);
  }

  void reset(String id, String path) {
    _active[id]?.removeWhere(
      (key, _) =>
          path.isEmpty ||
          path == '/' ||
          key == path ||
          key.startsWith('$path/'),
    );
  }

  void retract(String id, core.SurfaceModel surface) {
    final fields = _active.remove(id);
    if (fields == null || fields.isEmpty || pending(id)) return;
    if (_pending.length >= 16) _pending.remove(_pending.keys.first);
    _pending[id] = (form: _form(surface), edits: fields);
  }

  bool pending(String id) => _pending.containsKey(id);

  bool canRestore(String id, core.SurfaceModel surface) {
    final draft = _pending[id];
    if (draft == null ||
        draft.form == null ||
        draft.edits.containsKey('') ||
        draft.form != _form(surface)) {
      return false;
    }
    return draft.edits.entries.every((entry) {
      final component = surface.componentsModel.get(entry.value.component);
      return component != null &&
          surface.dataModel.hasPath(entry.key) &&
          surface.dataModel.get(entry.key) == entry.value.original;
    });
  }

  void decide(String id, core.SurfaceModel surface, {required bool restore}) {
    if (restore) {
      if (!canRestore(id, surface)) throw StateError('Form changed');
      final fields = _pending[id]!.edits;
      Object? candidate = surface.dataModel.get('/');
      for (final entry in fields.entries) {
        candidate = patchedModel(candidate, {
          'path': entry.key,
          'value': entry.value.value,
        });
      }
      validateExpansion(surface, data: candidate);
      surface.dataModel.set('/', candidate);
      _active[id] = fields;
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
