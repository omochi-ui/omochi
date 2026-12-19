import 'dart:convert';

import 'package:a2ui_core/a2ui_core.dart' as core;

import 'surface_update.dart';

typedef _Edit = ({Object? original, Object value, String component});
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
      for (final component in components) component.toJson(),
    ]);
    return signature.length <= 65536 ? signature : null;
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
    final original = fields.containsKey(path) ? fields[path]!.original : before;
    if (value == original) {
      fields.remove(path);
      if (fields.isEmpty) _active.remove(id);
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
    _active[id]?.edits.removeWhere(
      (key, _) =>
          path.isEmpty ||
          path == '/' ||
          key == path ||
          key.startsWith('$path/'),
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
      final value = component?.properties['value'];
      return value is Map &&
          value['@path'] == entry.key &&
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
      _active[id] = _pending[id]!;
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
