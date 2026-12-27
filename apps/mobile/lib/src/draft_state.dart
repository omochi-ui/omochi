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
typedef DraftOwner = ({String template, String collection, String row});
typedef DraftChange = ({
  Object? value,
  DraftSource source,
  List<DraftOwner> owners,
  Set<String> requires,
  int size,
});
typedef DraftPlan = ({
  Json data,
  DraftState state,
  bool rebuild,
  Set<String> ambiguous,
});

String draftPath(String path) => canonicalPointer(path);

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
      path != r'/$local/id' &&
      path.endsWith('/id') &&
      (_id(before.get(path)) != _id(after.get(path)) ||
          // A server deletion can also remove a local-only row. Reverting
          // an edit to a confirmed ID leaves that record's siblings intact.
          _id(after.get(path)) == null && _id(live.get(path)) != null);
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
    List<DraftOwner> owners,
    Set<String> requires,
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
        requires.fold<int>(0, (n, key) => n + key.length) +
        owners.fold<int>(
          0,
          (n, owner) =>
              n +
              owner.template.length +
              owner.collection.length +
              owner.row.length,
        ) +
        (source.options?.length ?? 0) +
        (saved > next ? saved : next);
    if (size > maxSize ||
        !changes.containsKey(path) && changes.length >= maxFields) {
      throw core.A2uiDataError('Form edit limit exceeded', path: path);
    }
    changes[path] = (
      value: value,
      source: source,
      owners: owners,
      requires: requires,
      size: size,
    );
  }

  // A picker can supply a template's rows. An edit made under a new or
  // replaced row must not survive the rollback of that picker.
  Set<String> _requirements(
    core.DataModel live,
    List<DraftOwner> owners,
    String target,
  ) {
    final result = <String>{};
    // Only edits made after the local ID changed depend on that ID.
    for (var record in {target, for (final owner in owners) owner.row}) {
      while (true) {
        final id = '$record/id';
        if (id != target &&
            id != r'/$local/id' &&
            changes.containsKey(id) &&
            _id(confirmed.get(id)) != _id(live.get(id))) {
          result.add(id);
        }
        if (record.isEmpty) break;
        record = record.substring(0, record.lastIndexOf('/'));
      }
    }
    for (final owner in owners) {
      var path = owner.row;
      while (path.isNotEmpty) {
        if (changes.containsKey(path)) {
          if (!confirmed.hasPath(owner.row) ||
              !sameValue(confirmed.get(owner.row), live.get(owner.row))) {
            result.add(path);
          }
          break;
        }
        path = path.substring(0, path.lastIndexOf('/'));
      }
    }
    return result;
  }

  // Keep the reverse edges for edits whose owner disappears during projection.
  static Map<String, List<String>> _dropDependents(
    Map<String, DraftChange> edits,
  ) {
    final dependents = <String, List<String>>{};
    for (final entry in edits.entries) {
      for (final path in entry.value.requires) {
        (dependents[path] ??= []).add(entry.key);
      }
    }
    final removed = [
      for (final path in dependents.keys)
        if (!edits.containsKey(path)) path,
    ];
    while (removed.isNotEmpty) {
      for (final path in dependents[removed.removeLast()] ?? const <String>[]) {
        if (edits.remove(path) != null) removed.add(path);
      }
    }
    return dependents;
  }

  // Removing the last child write can remove a locally created row and
  // in turn the child writes of other rows. Follow that chain in one pass.
  static void _dropMissingOwners(
    Map<String, DraftChange> edits,
    core.DataModel server,
    core.DataModel projection,
    Map<String, List<String>> dependents,
  ) {
    final pending = <String>[];
    final readers = <String, List<String>>{};
    final ends = <String, int?>{};
    for (final entry in edits.entries) {
      for (final owner in entry.value.owners) {
        if (!projection.hasPath(owner.row)) {
          pending.add(entry.key);
        } else if (!server.hasPath(owner.row)) {
          (readers[owner.row] ??= []).add(entry.key);
          ends.putIfAbsent(owner.collection, () {
            final rows = projection.get(owner.collection);
            return rows is List ? rows.length : null;
          });
        }
      }
    }
    if (pending.isEmpty) return;
    // Count writes only under the collections that have local-only owners.
    final counts = <String, int>{};
    void count(String path, int delta) {
      while (path.isNotEmpty) {
        final parent = path.substring(0, path.lastIndexOf('/'));
        final end = ends[parent];
        if (end != null || readers.containsKey(path)) {
          final left = counts[path] = (counts[path] ?? 0) + delta;
          if (left == 0 && end == null) {
            pending.addAll(readers[path]!);
          } else if (left == 0 && end != null) {
            // Later writes keep intervening null slots alive. Each list
            // index is retired at most once, from the tail backwards.
            var i = end;
            while (i > 0 && (counts['$parent/${i - 1}'] ?? 0) == 0) {
              i--;
              pending.addAll(readers['$parent/$i'] ?? const []);
            }
            ends[parent] = i;
          }
        }
        path = parent;
      }
    }

    for (final path in edits.keys) {
      count(path, 1);
    }
    while (pending.isNotEmpty) {
      final path = pending.removeLast();
      if (edits.remove(path) == null) continue;
      pending.addAll(dependents[path] ?? const []);
      count(path, -1);
    }
  }

  DraftPlan _plan(
    core.DataModel server,
    Map<String, DraftChange> edits,
    Json? data, {
    Set<String> ambiguous = const {},
  }) {
    final rebuild = data == null;
    final dependents = rebuild
        ? _dropDependents(edits)
        : const <String, List<String>>{};
    if (edits.values.fold(0, (sum, edit) => sum + edit.size) > maxSize) {
      throw core.A2uiDataError('Form edit limit exceeded');
    }
    while (data == null) {
      final projection = core.DataModel(server.get('/'));
      try {
        for (final entry in edits.entries) {
          projection.set(entry.key, entry.value.value);
        }
        // A child edit can create its owning row. Recheck the projected
        // rows after any rollback, including rows created by removed edits.
        final count = edits.length;
        _dropMissingOwners(edits, server, projection, dependents);
        if (edits.length == count) {
          data = Map<String, dynamic>.from(projection.get('/') as Map);
        }
      } finally {
        projection.dispose();
      }
    }
    return (
      data: data,
      state: DraftState._(server, edits),
      rebuild: rebuild,
      ambiguous: ambiguous,
    );
  }

  // Approved edits already contain their final owners and dependencies.
  // Replaying them as user edits could invalidate an earlier field when
  // the collection it depends on appears later in the map.
  DraftPlan restore(Map<String, DraftChange> approved) =>
      _plan(confirmed, approved, null);

  DraftPlan edit(
    core.DataModel live,
    String pointer,
    Object? value,
    DraftSource source, {
    List<DraftOwner> owners = const [],
  }) {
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
    var rebuild = value == null;
    // A choice picker can replace a complete collection. Compare only the
    // actual owning rows, including those whose editors are not mounted.
    core.DataModel? replacement;
    bool replaced(DraftOwner owner) {
      if (!_covers(path, owner.row)) return false;
      final next = replacement ??= core.DataModel({'v': value});
      final row = '/v${owner.row.substring(path.length)}';
      return !next.hasPath(row) ||
          !sameValue(live.get(owner.row), next.get(row));
    }

    for (final entry in changes.entries) {
      final key = entry.key;
      final change = entry.value;
      if (key != path &&
          (_covers(path, key) || _covers(key, path)) &&
          (change.source.base != base || !listEquals(change.owners, owners))) {
        throw core.A2uiDataError(
          'Conflicting row for a nested input',
          path: pointer,
        );
      }
      if (_covers(path, key)) {
        edits.remove(key);
      } else if (_covers(key, path)) {
        target = key;
      } else if (change.owners.any(replaced)) {
        edits.remove(key);
        rebuild = true;
      }
    }
    replacement?.dispose();
    final data = patchedModel(live.get('/'), {'path': pointer, 'value': value});
    final prior = changes[target];
    final next = target == path
        ? value
        : patchedModel(
            {'v': prior!.value},
            {'path': '/v${path.substring(target.length)}', 'value': value},
          )['v'];
    final owner = target == path ? source : prior!.source;
    final binding =
        prior == null ||
            prior.source == owner ||
            prior.source.base != owner.base ||
            !listEquals(prior.owners, owners)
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
      owners,
      _requirements(live, owners, target),
    );
    return _plan(confirmed, edits, rebuild ? null : data);
  }

  // A different instance must not submit a shared field as its own. An
  // action outside the template can still collect the entire form.
  bool canRead(List<DraftOwner> readers, String pointer) {
    if (readers.isEmpty) return true;
    final path = draftPath(pointer);
    for (final entry in changes.entries) {
      if (!_covers(path, entry.key) && !_covers(entry.key, path)) continue;
      for (final (index, owner) in entry.value.owners.indexed) {
        if (index >= readers.length) break;
        final reader = readers[index];
        if (reader.row == owner.row) continue;
        if (!_covers(path, reader.row) ||
            !_covers(path, owner.row) ||
            !_covers(owner.row, entry.key)) {
          return false;
        }
      }
    }
    return true;
  }

  DraftPlan? components(List<Json> components) {
    final paths = <String, String>{
      for (final component in components)
        if (component['children'] case {'path': final String path})
          component['id'] as String: path,
    };
    if (paths.isEmpty) return null;
    final edits = Map.of(changes);
    edits.removeWhere((_, change) {
      var base = '/';
      for (final owner in change.owners) {
        final path = paths[owner.template];
        if (path != null &&
            draftPath(core.DataModel.resolvePath(path, base)) !=
                owner.collection) {
          return true;
        }
        base = owner.row;
      }
      return false;
    });
    return edits.length == changes.length
        ? null
        : _plan(confirmed, edits, null);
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
      if (change.owners.any(
            (owner) =>
                invalidated.any((row) => _covers(row, owner.row)) ||
                _covers(owner.row, path) &&
                    confirmed.hasPath(owner.row) &&
                    !server.hasPath(owner.row),
          ) ||
          ambiguous.any((row) => _covers(row, key) || _covers(row, base)) ||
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
        _put(
          edits,
          server,
          key,
          value.get('/v'),
          change.source,
          change.owners,
          change.requires,
        );
        rebuild = true;
      }
    }
    // The picker may have opened on a locally edited ID. Confirming it
    // changes the owner even if the displayed model appears unchanged.
    if (affected != path) ambiguous.add(affected.isEmpty ? '/' : affected);
    return _plan(server, edits, rebuild ? null : data, ambiguous: ambiguous);
  }
}

class _DraftVersion {
  final number = core.signal(0);
  final watchers = <void Function(Set<String>)>{};
}

final _versions = Expando<_DraftVersion>();
_DraftVersion _version(core.DataModel model) =>
    _versions[model] ??= _DraftVersion();
int draftVersion(core.DataModel model) => _version(model).number.value;
bool hasDraftWatchers(core.DataModel model) =>
    _versions[model]?.watchers.isNotEmpty ?? false;

void Function() watchDraftVersion(
  core.DataModel model,
  void Function(Set<String> ambiguous) check,
) {
  final watchers = _version(model).watchers..add(check);
  return () => watchers.remove(check);
}

void advanceDraftVersion(
  core.DataModel model, {
  Set<String> ambiguous = const {},
}) {
  final version = _version(model);
  version.number.value = version.number.peek() + 1;
  // Check each accepted change, even when two patches land before a frame.
  for (final check in version.watchers) {
    check(ambiguous);
  }
}
