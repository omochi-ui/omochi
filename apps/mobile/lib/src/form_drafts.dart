import 'dart:convert';

import 'package:a2ui_core/a2ui_core.dart' as core;

import 'models.dart';
import 'surface_update.dart';

typedef _Edit = ({
  Object? original,
  Object? value,
  String component,
  String? options,
  DraftBinding binding,
});
typedef _Draft = ({String? form, Map<String, _Edit> edits});

typedef DraftRow = ({bool snapshot, String identity});
typedef DraftBinding = ({
  String base,
  Map<String, DraftRow>? rows,
  bool present,
});

bool _same(Object? a, Object? b) {
  if (a is List && b is List) {
    return a.length == b.length &&
        a.indexed.every((item) => _same(item.$2, b[item.$1]));
  }
  if (a is Map && b is Map) {
    return a.length == b.length &&
        a.keys.every((key) => b.containsKey(key) && _same(a[key], b[key]));
  }
  return a == b;
}

// JSON object property order is not part of a row's identity. Compare
// decoded snapshots only if the compact representations differ.
bool sameDraftRows(Map<String, DraftRow>? a, Map<String, DraftRow>? b) {
  if (a == null || b == null || a.length != b.length) return false;
  return a.entries.every((entry) {
    final row = b[entry.key];
    return row == entry.value ||
        row != null &&
            row.snapshot == entry.value.snapshot &&
            _same(jsonDecode(row.identity), jsonDecode(entry.value.identity));
  });
}

// Capture before the first write: null and an absent property are different
// defaults. A map key identifies its row. For positional arrays, also check
// the row's ID, or the original row when no ID is provided.
DraftBinding draftBinding(core.DataModel model, String base, String path) {
  final rows = <String, DraftRow>{};
  final present = model.hasPath(path);
  var size = 0;
  // An absolute binding can reach an array outside its template, even
  // when the field itself is at the root. Check both sets of ancestors.
  for (final target in {base, path}) {
    var prefix = '';
    for (final segment in target.split('/').where((s) => s.isNotEmpty)) {
      final parent = model.get(prefix);
      prefix = '$prefix/$segment';
      if (rows.containsKey(prefix) || (parent is! List && prefix != base)) {
        continue;
      }
      final row = model.get(prefix);
      final key = row is Map ? row['id'] : null;
      final snapshot = parent is List && key is! String && key is! num;
      final identity = jsonEncode([parent is List, snapshot ? row : key]);
      size += prefix.length + identity.length;
      if (size > 32768) return (base: base, rows: null, present: present);
      rows[prefix] = (snapshot: snapshot, identity: identity);
    }
  }
  return (base: base, rows: rows, present: present);
}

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
        else if (component.type == 'Text')
          // Progress and other changing display text do not alter bindings,
          // parent edges, or the action destination.
          (component.toJson()..remove('text'))
        else
          component.toJson(),
    ]);
    return signature.length <= 65536 ? signature : null;
  }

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
    DraftBinding location,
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
        binding: (base: '/', rows: null, present: false),
      );
      return;
    }
    final picker = component.type == 'ChoicePicker';
    final options = picker ? _options(component) : null;
    bool supported(Object? v) => picker
        ? options != null && v is List && v.every((item) => item is String)
        : v is String || v is num || v is bool;
    final binding = component.properties['value'];
    final initial = old?.binding ?? location;
    // A second edit in the same positional row sees the first edit in
    // the live model. Compare each shared ancestor with its first snapshot.
    final rows = location.rows;
    if (old == null && rows != null) {
      rows.updateAll((prefix, row) {
        if (!row.snapshot) return row;
        for (final edit in fields.values) {
          final first = edit.binding.rows?[prefix];
          if (first != null && first.snapshot) return first;
        }
        return row;
      });
    }
    final safe =
        initial.present &&
        initial.rows != null &&
        initial.base == location.base &&
        (original == null || supported(original)) &&
        supported(value) &&
        (old == null ||
            old.value != null &&
                old.options == options &&
                old.component == component.id) &&
        _matches(binding, initial.base, path) &&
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
      binding: initial,
    );
  }

  bool _matches(Object? binding, String base, String path) =>
      binding is Map &&
      binding['@path'] is String &&
      core.DataModel.resolvePath(binding['@path'] as String, base) == path;

  // Plan the server write and any stale-row rollbacks as one candidate.
  // Keep the draft intact if validation or delivery of that candidate fails.
  ({Json data, void Function() commit}) planUpdate(
    String id,
    core.DataModel model,
    Json body,
  ) {
    var data = patchedModel(model.get('/'), body);
    final edits = _active[id]?.edits;
    if (edits == null) return (data: data, commit: () {});

    String normalized(String pointer) =>
        pointer.split('/').where((s) => s.isNotEmpty).join('/');
    final path = body['path'] as String? ?? '/';
    final update = normalized(path);
    bool affects(String pointer) {
      final target = normalized(pointer);
      return update.isEmpty ||
          target == update ||
          target.startsWith('$update/') ||
          target.isNotEmpty && update.startsWith('$target/');
    }

    final value = body['value'];
    // A null patch deletes a property, so deleting an explicit null changes
    // the row, whereas deleting a missing property leaves it untouched.
    final repeated = value == null
        ? !model.hasPath(path)
        : _same(model.get(path), value);
    final reset = edits.entries
        .where((item) => normalized(item.key) == update)
        .firstOrNull
        ?.value;
    final restoring =
        reset != null &&
        reset.value != null &&
        value != null &&
        _same(reset.original, value);
    final removed = <String>{};
    for (final entry in edits.entries) {
      final key = entry.key;
      final edit = entry.value;
      if (affects(key)) {
        removed.add(key);
        continue;
      }
      if (repeated) continue;
      final changed =
          edit.binding.rows?.entries.any((row) {
            if (!affects(row.value.snapshot ? row.key : '${row.key}/id')) {
              return false;
            }
            // Resetting one edited field to its original value is not a
            // replacement of the unkeyed row shared with a sibling draft.
            return !(restoring && reset.binding.rows?[row.key] == row.value);
          }) ??
          false;
      if (!changed) continue;
      removed.add(key);
      data = patchedModel(data, {
        'path': key,
        'value': edit.original,
      }, preserveNull: edit.binding.present);
    }
    return (
      data: data,
      commit: () {
        edits.removeWhere((key, _) => removed.contains(key));
        if (edits.isEmpty) _active.remove(id);
      },
    );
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
      final current = draftBinding(
        surface.dataModel,
        edit.binding.base,
        entry.key,
      );
      if (edit.value == null ||
          component == null ||
          !_matches(binding, edit.binding.base, entry.key) ||
          !current.present ||
          !sameDraftRows(current.rows, edit.binding.rows) ||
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
