import 'dart:convert';

import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:flutter/foundation.dart';

import 'models.dart';
import 'surface_update.dart';

typedef DraftSource = ({
  String base,
  String component,
  String? options,
  bool eligible,
});
typedef DraftChange = ({Object? value, DraftSource source, int size});
typedef DraftPlan = ({Json data, DraftState state});

String draftPath(String path) =>
    path.split('/').where((s) => s.isNotEmpty).map((s) => '/$s').join();

bool _covers(String parent, String target) =>
    target == parent || target.startsWith('$parent/');

bool sameValue(Object? a, Object? b) {
  if (identical(a, b)) return true;
  if (a is List && b is List) {
    return listEquals(a, b) ||
        a.length == b.length &&
            a.indexed.every((item) => sameValue(item.$2, b[item.$1]));
  }
  if (a is Map && b is Map) {
    return a.length == b.length &&
        a.keys.every((key) => b.containsKey(key) && sameValue(a[key], b[key]));
  }
  return a == b;
}

Object? _id(Object? value) => value is num || value is String ? value : null;

// A changed ID identifies the entire record. If an anonymous row becomes
// indistinguishable from a sibling, a positional swap cannot be ruled out.
String _affected(
  core.DataModel before,
  core.DataModel after,
  core.DataModel live,
  String path,
  Set<String> ambiguous,
) {
  final changedId =
      path.endsWith('/id') &&
      (_id(before.get(path)) != _id(after.get(path)) ||
          _id(live.get(path)) != _id(after.get(path)));
  var prefix = '';
  for (final segment in path.split('/').where((s) => s.isNotEmpty)) {
    final rows = after.get(prefix);
    prefix = '$prefix/$segment';
    if (rows is! List || rows.length < 2) continue;
    final row = after.get(prefix);
    if (row is! Map ||
        _id(row['id']) != null ||
        sameValue(before.get(prefix), row)) {
      continue;
    }
    for (final (index, sibling) in rows.indexed) {
      if (index.toString() != segment && sameValue(row, sibling)) {
        ambiguous.add(prefix);
        ambiguous.add('${prefix.substring(0, prefix.lastIndexOf('/'))}/$index');
      }
    }
  }
  return changedId ? path.substring(0, path.lastIndexOf('/')) : path;
}

/// One immutable candidate per operation. The model has no subscriptions,
/// and is never shared with the mutable renderer or a reconnect prompt.
class DraftState {
  DraftState(Object? initial) : this._(core.DataModel(initial), {});
  DraftState._(this.confirmed, this.changes);
  final core.DataModel confirmed;
  final Map<String, DraftChange> changes;

  static const maxFields = 10000;
  static const maxSize = 4 * 1024 * 1024;

  static void _put(
    Map<String, DraftChange> changes,
    core.DataModel server,
    String path,
    Object? value,
    DraftSource source,
  ) {
    final original = server.get(path);
    if (sameValue(original, value) && server.hasPath(path) == (value != null)) {
      changes.remove(path);
      return;
    }
    final saved = jsonEncode(original).length;
    final next = jsonEncode(value).length;
    final size =
        path.length +
        source.base.length +
        source.component.length +
        (source.options?.length ?? 0) +
        (saved > next ? saved : next);
    if (size > maxSize ||
        !changes.containsKey(path) && changes.length >= maxFields) {
      throw core.A2uiDataError('Form edit limit exceeded', path: path);
    }
    changes[path] = (value: value, source: source, size: size);
  }

  DraftPlan _plan(
    core.DataModel server,
    Map<String, DraftChange> edits,
    Json? data,
  ) {
    if (edits.values.fold(0, (sum, edit) => sum + edit.size) > maxSize) {
      throw core.A2uiDataError('Form edit limit exceeded');
    }
    if (data == null) {
      // Recompose only when a write invalidated other paths. One pass over
      // disjoint active fields, regardless of the number of past edits.
      final projection = core.DataModel(server.get('/'));
      try {
        for (final entry in edits.entries) {
          projection.set(entry.key, entry.value.value);
        }
        data = Map<String, dynamic>.from(projection.get('/') as Map);
      } finally {
        projection.dispose();
      }
    }
    return (data: data, state: DraftState._(server, edits));
  }

  DraftPlan edit(
    core.DataModel live,
    String pointer,
    Object? value,
    DraftSource source,
  ) {
    final path = draftPath(pointer);
    final edits = Map.of(changes);
    final canonical = draftPath(source.base);
    final base = canonical.isEmpty ? '/' : canonical;
    source = (
      base: base,
      component: source.component,
      options: source.options,
      eligible: source.eligible,
    );
    var target = path;
    for (final key in changes.keys) {
      if ((_covers(path, key) || _covers(key, path)) &&
          changes[key]!.source.base != base) {
        throw core.A2uiDataError(
          'Conflicting row for a nested input',
          path: pointer,
        );
      }
      if (_covers(path, key)) {
        edits.remove(key);
      } else if (_covers(key, path)) {
        target = key;
      }
    }
    final data = patchedModel(live.get('/'), {'path': pointer, 'value': value});
    final prior = changes[target];
    final next = target == path
        ? value
        : patchedModel(
            {'v': prior!.value},
            {'path': '/v${path.substring(target.length)}', 'value': value},
          )['v'];
    final owner = target == path ? source : prior!.source;
    final binding = prior == null || prior.source == owner
        ? owner
        : (
            base: owner.base,
            component: owner.component,
            options: null,
            eligible: false,
          );
    _put(
      edits,
      confirmed,
      target,
      next is Map || next is List
          ? core.DataModel({'v': next}).get('/v')
          : next,
      binding,
    );
    return _plan(confirmed, edits, value == null ? null : data);
  }

  DraftPlan server(core.DataModel live, Json body) {
    final data = patchedModel(live.get('/'), body);
    final path = draftPath(body['path'] as String? ?? '/');
    final server = core.DataModel(patchedModel(confirmed.get('/'), body));
    final ambiguous = <String>{};
    final affected = _affected(confirmed, server, live, path, ambiguous);
    final edits = Map.of(changes);
    final invalidated = {...ambiguous, affected};
    var rebuild = false;
    for (final entry in changes.entries) {
      final key = entry.key;
      final change = entry.value;
      final base = draftPath(change.source.base);
      if (ambiguous.any((row) => _covers(row, key) || _covers(row, base)) ||
          _covers(affected, key) ||
          base.isNotEmpty && _covers(affected, base)) {
        edits.remove(key);
        rebuild = true;
      } else {
        final replacements = invalidated.where((row) => _covers(key, row));
        if (replacements.isEmpty) continue;
        final value = core.DataModel({'v': change.value});
        for (final row in replacements) {
          value.set('/v${row.substring(key.length)}', server.get(row));
        }
        _put(edits, server, key, value.get('/v'), change.source);
        rebuild = true;
      }
    }
    return _plan(server, edits, rebuild ? null : data);
  }
}

final _versions = Expando<core.Signal<int>>();
core.Signal<int> _version(core.DataModel model) =>
    _versions[model] ??= core.signal(0);
int draftVersion(core.DataModel model) => _version(model).value;
void advanceDraftVersion(core.DataModel model) {
  final version = _version(model);
  version.value = version.peek() + 1;
}
