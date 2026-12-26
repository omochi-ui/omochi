import 'dart:convert';

import 'package:a2ui_core/a2ui_core.dart' as core;

import 'models.dart';
import 'surface_update.dart';
import 'wall_clock.dart';

typedef _Edit = ({
  Object? original,
  Object? value,
  String component,
  String? options,
  DraftBinding binding,
});
typedef _Draft = ({String? form, Map<String, _Edit> edits, bool omitted});

typedef DraftRow = ({bool snapshot, String identity});
typedef DraftBinding = ({
  String base,
  Map<String, DraftRow>? rows,
  bool present,
});

// The server can reassign a row while it is visible, including fields that
// will never be offered on reconnect. Keep just one original per live path
// and the pointers whose replacement would change its row.
typedef _Original = ({
  Object? value,
  bool present,
  Map<String, Object?> guards,
  FormCreation? creation,
  int size,
});

String _normalized(String pointer) =>
    pointer.split('/').where((s) => s.isNotEmpty).join('/');

bool _covers(String parent, String target) =>
    parent.isEmpty || target == parent || target.startsWith('$parent/');

class _LiveForm {
  _LiveForm(this.form);
  String? form;
  final edits = <String, _Edit>{};
  final originals = <String, _Original>{};
  final _created = <String, ({FormCreation slot, int count})>{};
  int _size = 0;

  // Keep the original parent until the last edit under it goes away. A
  // later edit can outlive the first one when the server confirms a new ID.
  FormCreation? createdSlot(core.DataModel model, String path) {
    if (model.get(path) != null) return null;
    FormCreation? inherited;
    var prefix = '';
    var depth = 0;
    for (final part in path.split('/').where((part) => part.isNotEmpty)) {
      final slot = _created[prefix]?.slot;
      if (slot != null) {
        // A sparse write also created the null slots between the old end
        // and the new index. Earlier indices keep their own originals.
        if (slot.length == null ||
            slot.present ||
            (int.tryParse(part) ?? -1) >= slot.length!) {
          inherited = slot;
        }
      }
      final child = '$prefix/$part';
      if (model.get(child) == null) {
        // A server patch can add a new branch under a locally created
        // parent. Only reuse the original when an edit with that history
        // also created the deepest existing container on this path.
        if (inherited != null &&
            (inherited.path == prefix ||
                originals.entries.any(
                  (edit) =>
                      edit.value.creation == inherited &&
                      edit.key.startsWith('$prefix/'),
                ))) {
          return inherited;
        }
        final present = model.hasPath(child);
        if (present && child == path) return null;
        final parent = model.get(prefix);
        return (
          path: parent is List && !present ? prefix : child,
          depth: depth,
          present: present,
          length: parent is List ? parent.length : null,
        );
      }
      prefix = child;
      depth++;
    }
    return null;
  }

  _Original capture(
    String path,
    Object? value,
    bool present,
    Map<String, Object?> guards, {
    FormCreation? creation,
    int pendingSizeChange = 0,
  }) {
    final size =
        path.length + jsonEncode(value).length + jsonEncode(guards).length;
    // Bound even a long-lived surface that continually changes bindings.
    // Reject before writing if the next edit could not be rolled back.
    final previous = originals[path];
    if ((previous == null && originals.length >= 10000) ||
        _size + pendingSizeChange - (previous?.size ?? 0) + size >
            4 * 1024 * 1024) {
      throw core.A2uiDataError('Form edit limit exceeded', path: path);
    }
    return (
      value: value,
      present: present,
      guards: guards,
      creation: creation,
      size: size,
    );
  }

  void put(String path, _Original original) {
    // Replacing an existing entry preserves insertion order. A later
    // edit of a child must still roll back before its parent.
    _release(originals[path]);
    _size += original.size;
    originals[path] = original;
    if (original.creation case final slot?) {
      final count = _created[slot.path]?.count ?? 0;
      _created[slot.path] = (slot: slot, count: count + 1);
    }
  }

  Iterable<String> _laterPaths(String path) =>
      originals.keys.skipWhile((key) => key != path).skip(1);

  // A later parent captured this path's edited value. Even when the
  // user resets the child, undoing that parent will bring the edit back.
  bool neededByParent(String path) {
    final target = _normalized(path);
    return _laterPaths(path).any((key) => _covers(_normalized(key), target));
  }

  void reset(String path, core.DataModel model) {
    // Preserve earlier edits included in the restored value. Any newer
    // descendants were overwritten by this reset.
    final parent = _normalized(path);
    final overwritten = _laterPaths(path)
        .where((key) => _covers(parent, _normalized(key)))
        .toList();
    overwritten.forEach(remove);
    if (!neededByParent(path)) remove(path);

    // A picker reset reinstates the selection it captured, including any
    // older text edits. Keep their original bindings and rollback values
    // and update only the value offered on reconnect.
    if (model.get(path) is! List) return;
    edits.updateAll((key, edit) {
      if (edit.value is! String || !_normalized(key).startsWith('$parent/')) {
        return edit;
      }
      final restored = model.get(key);
      if (restored is! String ||
          restored == edit.value ||
          restored == edit.original ||
          jsonEncode([edit.original, restored]).length > 32768) {
        return edit;
      }
      return (
        original: edit.original,
        value: restored,
        component: edit.component,
        options: edit.options,
        binding: edit.binding,
      );
    });
  }

  void remove(String path) {
    _release(originals.remove(path));
    edits.remove(path);
  }

  void _release(_Original? original) {
    _size -= original?.size ?? 0;
    if (original?.creation case final slot?) {
      final count = _created[slot.path]!.count;
      if (count == 1) {
        _created.remove(slot.path);
      } else {
        _created[slot.path] = (slot: slot, count: count - 1);
      }
    }
  }
}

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

String _rowGuard(String path, bool snapshot) => snapshot ? path : '$path/id';

// Capture before the first write: null and an absent property are different
// defaults. A map key identifies its row. For positional arrays, also check
// the row's ID, or the original row when no ID is provided.
DraftBinding draftBinding(
  core.DataModel model,
  String base,
  String path, {
  Map<String, Object?>? guards,
}) {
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
      // An ID can itself be edited. Keep the identity at the first write
      // even when this field exceeds the reconnect budget.
      guards?[_rowGuard(prefix, snapshot)] = key is String || key is num
          ? key
          : null;
      if (size > 32768) continue;
      final identity = jsonEncode([parent is List, snapshot ? row : key]);
      size += prefix.length + identity.length;
      if (size > 32768) continue;
      rows[prefix] = (snapshot: snapshot, identity: identity);
    }
  }
  return (base: base, rows: size > 32768 ? null : rows, present: present);
}

/// Belongs to one Hub session. Keys include the authenticated Gateway ID,
/// service and Surface. No action, renderer or old capability is retained.
class FormDrafts {
  final _active = <String, _LiveForm>{};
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
    String base,
    void Function() write,
  ) {
    if (pending(id)) return;
    final active = _active[id] ?? _LiveForm(_form(surface));
    final fields = active.edits;
    final old = fields[path];
    final first = active.originals[path];
    final model = surface.dataModel;
    final guards = <String, Object?>{};
    final initial = first == null
        ? draftBinding(model, base, path, guards: guards)
        : old?.binding;
    final saved =
        first ??
        active.capture(
          path,
          model.get(path),
          initial!.present,
          guards,
          creation: active.createdSlot(model, path),
        );
    write();
    final value = model.get(path);
    final original = saved.value;
    if (_same(value, original) && model.hasPath(path) == saved.present) {
      if (first != null) active.reset(path, model);
      if (active.originals.isEmpty) _active.remove(id);
      return;
    }
    _active[id] = active;
    if (first == null) active.put(path, saved);
    // A path omitted at its first write has no pre-edit row snapshot.
    if (initial == null || old == null && fields.length >= 32) return;
    final picker = component.type == 'ChoicePicker';
    final options = picker ? _options(component) : null;
    bool supported(Object? v) => picker
        ? options != null && v is List && v.every((item) => item is String)
        : v is String || v is num || v is bool;
    final binding = component.properties['value'];
    // A second edit in the same positional row sees the first edit in
    // the live model. Compare each shared ancestor with its first snapshot.
    final snapshots = initial.rows;
    if (old == null && snapshots != null) {
      snapshots.updateAll((prefix, row) {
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
        initial.base == base &&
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

  // Apply only the server's patch to a saved subtree. Reading the whole
  // row from the live model would fold in unrelated, unconfirmed edits.
  Object? _patchChild(Object? current, String suffix, Object? value) =>
      patchedModel({'v': current}, {'path': '/v$suffix', 'value': value})['v'];

  _Edit? _patchEdit(
    _Edit edit,
    String update,
    Object? value, {
    ({Object? original, Object? live})? selection,
  }) {
    final binding = edit.binding;
    final rows = binding.rows;
    if (rows == null || edit.value == null) return null;
    if (selection != null) {
      final (:original, :live) = selection;
      if (edit.options == null ||
          original is! List ||
          live is! List ||
          jsonEncode([original, live]).length > 32768) {
        return null;
      }
      final options = (jsonDecode(edit.options!) as List)
          .map((item) => item['value'])
          .toSet();
      if (!live.every(options.contains)) return null;
    }
    final next = <String, DraftRow>{};
    var size = 0;
    for (final entry in rows.entries) {
      final prefix = entry.key;
      var row = entry.value;
      if (row.snapshot && update.startsWith('$prefix/')) {
        final saved = jsonDecode(row.identity) as List;
        saved[1] = _patchChild(
          saved[1],
          update.substring(prefix.length),
          value,
        );
        row = (snapshot: true, identity: jsonEncode(saved));
      }
      size += prefix.length + row.identity.length;
      if (size > 32768) break;
      next[prefix] = row;
    }
    return (
      original: selection?.original ?? edit.original,
      value: selection?.live ?? edit.value,
      component: edit.component,
      options: edit.options,
      binding: (
        base: binding.base,
        rows: size <= 32768 ? next : null,
        present: binding.present,
      ),
    );
  }

  // Plan the server write and any stale-row rollbacks as one candidate.
  // Keep the draft intact if validation or delivery of that candidate fails.
  ({Json data, void Function() commit}) planUpdate(
    String id,
    core.DataModel model,
    Json body,
  ) {
    var data = patchedModel(model.get('/'), body);
    final active = _active[id];
    if (active == null) return (data: data, commit: () {});

    final path = body['path'] as String? ?? '/';
    final update = _normalized(path);
    bool affects(String pointer) {
      final target = _normalized(pointer);
      return _covers(update, target) ||
          target.isNotEmpty && update.startsWith('$target/');
    }

    final value = body['value'];
    // A null patch deletes a property, so deleting an explicit null changes
    // the row, whereas deleting a missing property leaves it untouched.
    final repeated = value == null
        ? !model.hasPath(path)
        : _same(model.get(path), value);
    final reset = active.originals.entries
        .where((item) => _normalized(item.key) == update)
        .firstOrNull
        ?.value;
    // Validate the ordinary deletion first. Only the cleanup pass may
    // trim an array, and then only the tail introduced by the local edit.
    if (value == null) {
      // Deleting an ancestor can also leave behind a locally created
      // container. Only clean up slots above the deleted path.
      final creation = active.originals.entries
          .where((entry) => _covers(update, _normalized(entry.key)))
          .map((entry) => entry.value.creation)
          .whereType<FormCreation>()
          .where((slot) => update.startsWith('${_normalized(slot.path)}/'))
          .firstOrNull;
      if (creation != null) data = patchedModel(data, body, rollback: creation);
    }
    final restoring =
        reset != null &&
        (value == null ? !reset.present : _same(reset.value, value));
    final removed = <String>{};
    final rebased = <String, _Original>{};
    var pendingSizeChange = 0;
    final edits = <String, _Edit>{};
    // Undo later additions under a shared parent before the edit that
    // created that parent.
    for (final entry in active.originals.entries.toList().reversed) {
      final key = entry.key;
      final original = entry.value;
      final target = _normalized(key);
      if (_covers(update, target)) {
        removed.add(key);
        continue;
      }
      if (target.isNotEmpty && update.startsWith('$target/')) {
        // ChoicePicker writes the whole selection. An indexed server
        // patch takes ownership of just that part, even if the client
        // previously changed the length of the list.
        final suffix = update.substring(target.length);
        final baseline = _patchChild(original.value, suffix, value);
        final live = _patchChild(model.get(key), suffix, value);
        if (_same(baseline, live) &&
            !active.neededByParent(key) &&
            !active.originals.keys.any(
              (child) =>
                  !removed.contains(child) &&
                  _normalized(child).startsWith('$target/'),
            )) {
          removed.add(key);
          continue;
        }
        final nextOriginal = active.capture(
          key,
          baseline,
          true,
          original.guards,
          pendingSizeChange: pendingSizeChange,
        );
        pendingSizeChange += nextOriginal.size - original.size;
        rebased[key] = nextOriginal;
        if (active.edits[key] case final edit?) {
          final next = _patchEdit(
            edit,
            '/$update',
            value,
            selection: (original: baseline, live: live),
          );
          if (next != null) edits[key] = next;
        }
        continue;
      }
      final changed = original.guards.entries.any((guard) {
        if (!affects(guard.key)) return false;
        final target = _normalized(guard.key);
        // The live ID may already equal the server's new ID even though
        // this draft belongs to its predecessor.
        if (target == update && guard.value != null) {
          return guard.value != value;
        }
        if (guard.value == null && update == '$target/id' && value != null) {
          return true;
        }
        if (repeated) return false;
        if (target == update) return true;
        return !(restoring && reset.guards.containsKey(guard.key));
      });
      if (!changed) {
        // An acknowledgement changes the positional row's baseline
        // even when the new value already matches the visible one.
        final edit = active.edits[key];
        if (edit != null && repeated && original.guards.keys.any(affects)) {
          final next = _patchEdit(edit, '/$update', value);
          if (next != null) edits[key] = next;
        }
        continue;
      }
      removed.add(key);
      data = patchedModel(
        data,
        {'path': key, 'value': original.value},
        preserveNull: original.present,
        rollback: original.creation,
      );
    }
    return (
      data: data,
      commit: () {
        removed.forEach(active.remove);
        rebased.forEach(active.put);
        for (final key in rebased.keys) {
          if (!edits.containsKey(key)) active.edits.remove(key);
        }
        active.edits.addAll(edits);
        if (active.originals.isEmpty) _active.remove(id);
      },
    );
  }

  void checkForm(String id, core.SurfaceModel surface) {
    final draft = _active[id];
    if (draft != null && draft.form != null && draft.form != _form(surface)) {
      draft.form = null;
    }
  }

  void retract(String id, core.SurfaceModel surface) {
    checkForm(id, surface);
    final draft = _active.remove(id);
    if (draft == null || draft.originals.isEmpty || pending(id)) return;
    // An older child can still be needed for live rollback after a parent
    // overwrites it. Never offer a value no longer visible at disconnect.
    draft.edits.removeWhere(
      (path, edit) =>
          edit.value != null && !_same(surface.dataModel.get(path), edit.value),
    );
    if (_pending.length >= 16) _pending.remove(_pending.keys.first);
    _pending[id] = (
      form: draft.form,
      edits: draft.edits,
      omitted: draft.originals.length > draft.edits.length,
    );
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
    // A bound can itself be a restored input. Check the complete model
    // and recheck dependencies after dropping a time. Each pass removes
    // at least one of the (at most 32) edits or finishes.
    final clocks = {
      for (final entry in result.entries)
        if (surface.componentsModel.get(entry.value.component)?.type ==
            'DateTimeInput')
          entry.key,
    };
    while (clocks.isNotEmpty) {
      final candidate = core.DataModel(model);
      final rejected = <String>[];
      try {
        for (final path in clocks) {
          if (!_validTime(surface, candidate, result[path]!)) {
            rejected.add(path);
          }
        }
      } finally {
        candidate.dispose();
      }
      if (rejected.isEmpty) break;
      for (final path in rejected) {
        clocks.remove(path);
        final edit = result.remove(path)!;
        model = patchedModel(model, {
          'path': path,
          'value': edit.original,
        }, preserveNull: true);
      }
    }
    return (fields: result, data: model);
  }

  bool _validTime(core.SurfaceModel surface, core.DataModel model, _Edit edit) {
    final props = surface.componentsModel.get(edit.component)!.properties;
    final base = edit.binding.base;
    int? index;
    if (base != '/') {
      final split = base.lastIndexOf('/');
      final rows = model.get(base.substring(0, split));
      if (rows is Map) {
        // DataContext otherwise treats a numeric map key as an array index.
        final key = base.substring(split + 1);
        index = mapTemplateSegments(rows).indexed
            .where((entry) => entry.$2 == key)
            .firstOrNull
            ?.$1;
        if (index == null) return false;
      }
    }
    final context = core.DataContext(
      model,
      surface.resolveCatalog(null).invoke,
      base,
      index: index,
      protocolVersion: core.A2uiProtocolVersion.v1_0,
      invokerForCatalog: (id) => surface.resolveCatalog(id).invoke,
    );
    try {
      final min = context.resolveDynamicValue(props['min']);
      final max = context.resolveDynamicValue(props['max']);
      if (props.containsKey('min') && min is! String ||
          props.containsKey('max') && max is! String) {
        return false;
      }
      return edit.value is String &&
          WallClock(
            edit.value as String,
            enableDate: props['enableDate'] == true,
            time: props['enableTime'] == true,
            min: min as String?,
            max: max as String?,
          ).inRange;
    } on core.A2uiError {
      return false;
    }
  }

  bool canRestore(String id, core.SurfaceModel surface) =>
      _restorable(id, surface).fields.isNotEmpty;

  List<String> skipped(String id, core.SurfaceModel surface) {
    final kept = _restorable(id, surface).fields;
    return [
      for (final path in _pending[id]?.edits.keys ?? const <String>[])
        if (!kept.containsKey(path)) path,
      if (_pending[id]?.omitted == true) '…',
    ];
  }

  void decide(String id, core.SurfaceModel surface, {required bool restore}) {
    if (restore) {
      final (:fields, :data) = _restorable(id, surface);
      if (fields.isEmpty) throw StateError('Form changed');
      final active = _LiveForm(_pending[id]!.form);
      for (final entry in fields.entries) {
        final edit = entry.value;
        final original = active.capture(
          entry.key,
          edit.original,
          edit.binding.present,
          {
            for (final row in edit.binding.rows!.entries)
              _rowGuard(row.key, row.value.snapshot): row.value.snapshot
                  ? null
                  : surface.dataModel.get('${row.key}/id'),
          },
        );
        active.put(entry.key, original);
      }
      surface.dataModel.set('/', data);
      _active[id] = active..edits.addAll(fields);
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
