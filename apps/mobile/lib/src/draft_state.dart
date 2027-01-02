import 'dart:collection';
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
typedef RowHistory = ({Object? confirmed, Object? displayed, bool indexed});
typedef DraftOwner = ({String template, String collection, String row});
bool reboundTemplate(
  List<DraftOwner> owners,
  String? Function(String) pathFor,
) {
  var base = '/';
  for (final owner in owners) {
    final path = pathFor(owner.template);
    if (path != null &&
        canonicalPointer(core.DataModel.resolvePath(path, base)) !=
            owner.collection) {
      return true;
    }
    base = owner.row;
  }
  return false;
}

typedef DraftOwnership = ({
  Set<String> maps,
  Map<String, Object?> localIds,
  Set<String> vacantRows,
});

Set<String> captureVacantRows(
  core.DataModel confirmed,
  core.DataModel live,
  Iterable<DraftOwner> owners, {
  Map<String, DraftChange> priorChanges = const {},
}) {
  bool vacant(String row) {
    if (confirmed.hasPath(row)) return confirmed.get(row) == null;
    if (live.get(row) == null) return true;
    var retained = false;
    for (final MapEntry(key: path, value: change) in priorChanges.entries) {
      retained |= change.vacantRows.contains(row);
      if (change.owners.any((owner) => owner.row == row)) continue;
      final value = change.value;
      if (value == null) continue;
      if (_covers(row, path)) return false;
      if (_covers(path, row)) {
        final projection = core.DataModel(value);
        try {
          if (projection.get(row.substring(path.length)) != null) return false;
        } finally {
          projection.dispose();
        }
      }
    }
    return retained;
  }

  return {
    for (final owner in owners)
      if (live.get(owner.collection) is List && vacant(owner.row)) owner.row,
  };
}

bool fillsDraftVacancy(
  String row,
  String path,
  Object? before,
  bool populated,
) => row != path && _covers(row, path) && before == null && populated;

// A child write fills the value of a named map row without changing its key.
bool fillsNamedRow(
  core.DataModel before,
  core.DataModel after,
  String row,
  String path,
) => _fillsNamedSlot(before, row, path, after.get(row) != null);

bool _fillsNamedSlot(
  core.DataModel before,
  String row,
  String path,
  bool populated,
) =>
    row.isNotEmpty &&
    before.hasPath(row) &&
    fillsDraftVacancy(row, path, before.get(row), populated) &&
    before.get(_parent(row)) is Map;

// After a template is replaced by static children, an earlier edit may
// still refer to a map while a new edit sees a record at the same path.
class DraftInvalidation {
  const DraftInvalidation([this.paths = const {}])
    : record = null,
      retiredRows = null,
      filledRows = const {},
      firstNamedId = null,
      templateRecords = const {},
      identifiedGroups = const {},
      _recordPaths = paths;
  DraftInvalidation.patch(
    this.paths,
    this.record, {
    this.retiredRows,
    this.filledRows = const {},
    this.firstNamedId,
    this.templateRecords = const {},
    this.identifiedGroups = const {},
  }) : _recordPaths = record == null ? paths : {...paths, record};
  final Set<String> paths;
  final String? record;
  final Set<String> _recordPaths;
  // A write supersedes edits below it, but can preserve template owners.
  final Set<String>? retiredRows;
  final Set<String> filledRows;
  final String? firstNamedId;
  final Set<String> templateRecords;
  final Map<String, Set<String>> identifiedGroups;

  bool keepsNamedRow(Set<String> maps) =>
      firstNamedId != null && maps.contains(_parent(firstNamedId!));

  String? replacedRecord(Set<String> maps) =>
      record == null || maps.contains(record) || keepsNamedRow(maps)
      ? null
      : record;

  Set<String> forMaps(Set<String> maps) {
    final common = replacedRecord(maps) == null ? paths : _recordPaths;
    if (identifiedGroups.isEmpty) return common;
    Set<String>? expanded;
    Set<Set<String>>? groups;
    for (final map in maps) {
      final group = identifiedGroups[map];
      if (group != null && (groups ??= {}).add(group)) {
        (expanded ??= {...common}).addAll(group);
      }
    }
    return expanded ?? common;
  }

  Set<String> forTemplates(Set<String> maps) {
    final common = retiredRows;
    if (common == null) return {...forMaps(maps), ...filledRows};
    if (filledRows.isEmpty &&
        templateRecords.isEmpty &&
        identifiedGroups.isEmpty) {
      return common;
    }
    return {
      ...common,
      ...filledRows,
      for (final record in templateRecords)
        if (!maps.contains(record) &&
            !(record == firstNamedId && keepsNamedRow(maps)))
          record,
      for (final map in maps) ...?identifiedGroups[map],
    };
  }

  Set<String> forSite(
    Set<String> maps,
    Set<String> vacantRows, {
    String? ownWrite,
  }) {
    final common = forMaps(maps);
    Set<String>? reset;
    // An editor can replace its own row. Other callbacks still belong
    // to the previous row, even when they write to the same path.
    if (ownWrite != null) {
      if (common.contains(ownWrite)) reset = {...common}..remove(ownWrite);
      final record = replacedRecord(maps);
      if (record != null &&
          ownWrite == '$record/id' &&
          !paths.contains(record)) {
        (reset ??= {...common}).remove(record);
      }
    }
    for (final row in vacantRows) {
      if (filledRows.contains(row) &&
          !common.contains(row) &&
          (ownWrite == null || !_covers(row, ownWrite))) {
        (reset ??= {...common}).add(row);
      }
    }
    return reset ?? common;
  }
}

typedef DraftChange = ({
  Set<String> maps,
  Set<String> vacantRows,
  Object? value,
  DraftSource source,
  List<DraftOwner> owners,
  Map<String, String> dependencies,
  bool incomplete,
  int size,
});
typedef DraftPlan = ({
  Json data,
  DraftState state,
  bool rebuild,
  DraftInvalidation invalidated,
});

bool _covers(String parent, String target) =>
    target == parent || target.startsWith('$parent/');

bool overlappingDraftPaths(String a, String b) =>
    _covers(a, b) || _covers(b, a);

String _parent(String path) => path.substring(0, path.lastIndexOf('/'));

String? _recordForId(String path) {
  if (!path.endsWith('/id')) return null;
  final parent = _parent(path);
  return _recordCandidate(parent) ? parent : null;
}

// Inspect the path itself and all enclosing records, including the root.
String? _nearest(String path, bool Function(String) matches) {
  while (true) {
    if (matches(path)) return path;
    if (path.isEmpty) return null;
    path = _parent(path);
  }
}

bool invalidatesDraft(Set<String> paths, String target) =>
    _nearest(target, paths.contains) != null;

// A slot can remain present after the last child is rolled back.
// A row that was already a gap can still own edits.
bool indexedDraftRow(core.DataModel model, String row) =>
    row.isNotEmpty && model.get(_parent(row)) is List;

bool lostDisplayedRow(
  Object? old,
  core.DataModel next,
  String row, {
  bool compareValue = true,
  bool suspended = false,
  bool? wasIndexed,
  bool external = true,
}) {
  if (!next.hasPath(row)) return true;
  final indexed = indexedDraftRow(next, row);
  if (wasIndexed != null && wasIndexed != indexed) return true;
  if (suspended) return false;
  final current = next.get(row);
  if (old == null) {
    return compareValue && external && indexed && current != null;
  }
  return current == null || compareValue && replacedRowValue(old, current);
}

// Container kind and scalar values identify the row in both the confirmed
// data and the projection before a local edit is rolled back.
bool replacedRowValue(Object? old, Object? next) {
  bool scalar(Object? value) => value is! Map && value is! List;
  return (old is List) != (next is List) ||
      (scalar(old) || scalar(next)) && old != next;
}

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

// Companion to sameValue for grouping records without relying on map order.
int _valueHash(Object? value) => switch (value) {
  List items => Object.hashAll(items.map(_valueHash)),
  Map fields => Object.hashAllUnordered(
    fields.entries.map((e) => Object.hash(e.key, _valueHash(e.value))),
  ),
  _ => value.hashCode,
};

Object? recordId(Object? value) =>
    value is num || value is String ? value : null;

// An "id" key can name a form field or a map row (e.g. the language
// Indonesian). Only an ID on the record itself identifies its siblings.
bool _isMapPath(
  String path,
  Iterable<DraftOwner> owners,
  Set<String> collections,
) =>
    collections.contains(path) ||
    owners.any((owner) => owner.collection == path);

bool _recordCandidate(String path) => path != r'/$local' && path != '/inputs';

bool isRecordPath(
  String path,
  Iterable<DraftOwner> owners,
  Set<String> collections,
) => _recordCandidate(path) && !_isMapPath(path, owners, collections);

Iterable<String> _ancestors(String target, List<DraftOwner> owners) sync* {
  final seen = <String>{};
  for (var record in [target, for (final owner in owners) owner.row]) {
    while (seen.add(record)) {
      yield record;
      if (record.isEmpty) break;
      record = _parent(record);
    }
  }
}

class ChoiceRule {
  ChoiceRule(Object? options, Object? variant)
    : values = choiceValues(options),
      multiple = variant == 'multipleSelection';
  final Set<String> values;
  final bool multiple;
  bool matches(ChoiceRule other) =>
      multiple == other.multiple &&
      values.length == other.values.length &&
      values.containsAll(other.values);
  bool accepts(Object? value) =>
      value is List &&
      (multiple || value.length <= 1) &&
      value.toSet().length == value.length &&
      value.every(values.contains);
}

Set<String> choiceValues(Object? options) => {
  if (options is List)
    for (final option in options)
      if (option case {'value': final String value}) value,
};

// Local edits and server projections use the same sibling comparison.
(Set<String>, Map<String, Set<String>>) _invalidatedRows(
  Object? Function(String) before,
  core.DataModel after,
  Iterable<String> paths,
  Set<String> rowMaps,
  Iterable<String> templateRows, {
  core.DataModel? live,
}) {
  final invalidated = <String>{};
  final identifiedGroups = <String, Set<String>>{};
  final arrays = <String>{};
  for (final path in paths) {
    var prefix = '';
    for (final segment in path.split('/').where((s) => s.isNotEmpty)) {
      final rows = after.get(prefix);
      // A local child write may have created a list where the first server
      // child creates a map, or vice versa. Never reinterpret its row keys.
      final local = live?.get(prefix);
      if (live != null &&
          (rows is Map && local is List || rows is List && local is Map) &&
          after.hasPath(path)) {
        invalidated.add(prefix);
        break;
      }
      if (rows is List) arrays.add(prefix);
      prefix = '$prefix/$segment';
    }
    // Compare the final siblings for both leaf patches and array replacements.
    arrays.addAll(
      rowMaps
          .followedBy(templateRows)
          .where((entry) => _covers(path, entry))
          .expand((entry) => _ancestors(entry, const []))
          .where((entry) => _covers(path, entry)),
    );
  }
  for (final parent in arrays) {
    final rows = after.get(parent);
    if (rows is! List || rows.length < 2) continue;
    final groups = HashMap<Map, List<int>>(
      equals: sameValue,
      hashCode: _valueHash,
    );
    for (final (i, row) in rows.indexed) {
      if (row is Map) (groups[row] ??= []).add(i);
    }
    for (final entry in groups.entries) {
      final indices = entry.value;
      if (indices.length < 2) continue;
      final paths = {for (final i in indices) '$parent/$i'};
      if (paths.any((key) => !sameValue(before(key), entry.key))) {
        if (recordId(entry.key['id']) == null) {
          invalidated.addAll(paths);
        } else if (paths.any(rowMaps.contains)) {
          for (final row in paths) {
            identifiedGroups[row] = paths;
          }
        }
      }
    }
  }
  return (invalidated, identifiedGroups);
}

// A changed ID identifies the entire record. If an anonymous row becomes
// indistinguishable from a sibling, a positional swap cannot be ruled out.
DraftInvalidation _invalidated(
  core.DataModel before,
  core.DataModel after,
  core.DataModel live,
  String path,
  Iterable<DraftOwner> owners,
  Set<String> collections,
  Iterable<String> previousMaps,
  Iterable<String> templateRows,
  Set<String> filledRows,
) {
  // Either sibling can carry the last reference to a retired map.
  late final rowMaps = {
    ...collections,
    ...previousMaps,
    for (final owner in owners) owner.collection,
  };
  bool fillsKnownNamedRow(String row) =>
      row.isNotEmpty && fillsNamedRow(before, after, row, path);
  final observedRecord = _recordForId(path);
  final firstNamedId =
      observedRecord != null && fillsKnownNamedRow(observedRecord)
      ? observedRecord
      : null;
  final changedId =
      observedRecord != null &&
      (recordId(before.get(path)) != recordId(after.get(path)) ||
          // Reverting a temporary ID removes a local-only record, but
          // earlier edits on an existing anonymous row still belong to it.
          before.get(observedRecord) == null &&
              recordId(after.get(path)) == null &&
              recordId(live.get(path)) != null);
  final (invalidated, identifiedGroups) = _invalidatedRows(
    before.get,
    after,
    [path],
    rowMaps,
    templateRows,
    live: live,
  );
  // Compare enclosing records on the confirmed models, including when the
  // server replaced a whole array. A retained map's id is still a row key.
  final retired = {...invalidated};
  final templateRecords = <String>{};
  for (final row in templateRows) {
    if (!overlappingDraftPaths(path, row)) continue;
    if (before.hasPath(row) &&
        lostDisplayedRow(before.get(row), after, row, compareValue: false)) {
      retired.add(row);
      continue;
    }
    for (final record in _ancestors(row, const [])) {
      if (!overlappingDraftPaths(path, record)) break;
      final childWrite = record != path && _covers(record, path);
      final old = before.get(record);
      final next = after.get(record);
      final replaced = record == row
          ? replacedRowValue(old, next) &&
                (!childWrite ||
                    !fillsNamedRow(before, after, record, path) &&
                        replacedRowValue(live.get(record), next))
          : (old is List) != (next is List) &&
                (!childWrite || (live.get(record) is List) != (next is List));
      if (replaced) {
        if (childWrite) invalidated.add(record);
        retired.add(record);
        break;
      }
      if (_recordCandidate(record) &&
          !fillsKnownNamedRow(record) &&
          recordId(before.get('$record/id')) !=
              recordId(after.get('$record/id'))) {
        templateRecords.add(record);
      }
    }
  }
  final record = changedId ? observedRecord : null;
  if (record != null) templateRecords.add(record);
  return DraftInvalidation.patch(
    invalidated..add(path),
    record,
    retiredRows: retired,
    templateRecords: templateRecords,
    filledRows: filledRows,
    firstNamedId: firstNamedId,
    identifiedGroups: identifiedGroups,
  );
}

/// One immutable candidate per operation. The model has no subscriptions,
/// and is never shared with the mutable renderer or a reconnect prompt.
class DraftState {
  DraftState(Object? initial) : this._(core.DataModel(initial), {});
  DraftState._(this.confirmed, this.changes, [this._inactive = const {}]);
  final Set<String> _inactive;
  final core.DataModel confirmed;
  final Map<String, DraftChange> changes;

  // Candidate owners and their siblings can change on either side of reconnect.
  // Capture them once from the actual display. Omitted writes must never be
  // replayed into a possibly different server data structure.
  Map<String, RowHistory> displayedRows(
    core.DataModel live,
    Iterable<String> candidates,
  ) {
    final rows = <String, RowHistory>{};
    final arrays = <String>{};
    var remaining = maxSize;
    void capture(String row) {
      if (remaining <= 0 || rows.containsKey(row)) return;
      final original = confirmed.get(row);
      final value = live.get(row);
      final encoded = jsonEncode(value);
      final different = sameValue(original, value)
          ? null
          : jsonEncode(original);
      remaining -= row.length + encoded.length + (different?.length ?? 0);
      if (remaining < 0) return;
      final displayed = jsonDecode(encoded);
      rows[row] = (
        confirmed: different == null ? displayed : jsonDecode(different),
        displayed: displayed,
        indexed: indexedDraftRow(live, row),
      );
    }

    for (final key in candidates) {
      if (remaining <= 0) break;
      final owners = changes[key]!.owners;
      for (final owner in owners) {
        capture(owner.row);
      }
      for (final path in _ancestors(key, owners)) {
        if (path.isEmpty) continue;
        final parent = _parent(path);
        final list = live.get(parent);
        if (list is List && arrays.add(parent)) {
          for (var i = 0; remaining > 0 && i < list.length; i++) {
            capture('$parent/$i');
          }
        }
      }
    }
    return rows;
  }

  bool visibilityChanged(DraftState previous) =>
      _inactive.length != previous._inactive.length ||
      !_inactive.containsAll(previous._inactive);

  Map<String, Object?> get visibleWrites => {
    for (final entry in changes.entries)
      if (!_inactive.contains(entry.key)) entry.key: entry.value.value,
  };

  static const maxFields = 10000;
  static const maxSize = 4 * 1024 * 1024;

  static (Object?, bool) _inherited(
    Map<String, DraftChange> changes,
    core.DataModel server,
    String path,
  ) {
    // A child write overrides its nearest edited ancestor. Keep its own
    // binding and dependencies so it can be rolled back independently.
    var original = server.get(path);
    var present = server.hasPath(path);
    final at = path.isEmpty
        ? null
        : _nearest(_parent(path), changes.containsKey);
    if (at != null) {
      final parent = core.DataModel({'v': changes[at]!.value});
      final relative = '/v${path.substring(at.length)}';
      original = parent.get(relative);
      present = parent.hasPath(relative);
      parent.dispose();
    }
    return (original, present);
  }

  static void _put(
    Map<String, DraftChange> changes,
    core.DataModel server,
    String path,
    Object? value,
    DraftSource source,
    List<DraftOwner> owners,
    Map<String, String> dependencies, {
    required Set<String> maps,
    required Set<String> vacantRows,
    bool incomplete = false,
  }) {
    final (original, present) = _inherited(changes, server, path);
    if (sameValue(original, value) && present == (value != null)) {
      changes.remove(path);
      return;
    }
    final saved = jsonEncode(original).length;
    final next = jsonEncode(value).length;
    final size =
        path.length +
        source.base.length +
        source.component.length +
        maps.fold<int>(0, (size, path) => size + path.length) +
        vacantRows.fold<int>(0, (size, path) => size + path.length) +
        dependencies.entries.fold<int>(
          0,
          (n, entry) => n + entry.key.length + entry.value.length,
        ) +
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
      maps: maps,
      vacantRows: vacantRows,
      value: value,
      source: source,
      owners: owners,
      dependencies: dependencies,
      incomplete: incomplete,
      size: size,
    );
  }

  // Only temporary identities depend on local edits. A constraint from the
  // confirmed row must survive typing and then reverting a temporary ID.
  DraftOwnership ownership(
    core.DataModel live,
    List<DraftOwner> owners,
    Set<String> collections,
    String target,
  ) {
    final maps = <String>{};
    final localIds = <String, Object?>{};
    for (final record in _ancestors(target, owners)) {
      final id = '$record/id';
      if (_isMapPath(record, owners, collections)) {
        maps.add(record);
      } else if (_recordCandidate(record) &&
          !_covers(target, id) &&
          recordId(confirmed.get(id)) != recordId(live.get(id))) {
        localIds[id] = recordId(live.get(id));
      }
    }
    return (
      maps: maps,
      localIds: localIds,
      vacantRows: captureVacantRows(
        confirmed,
        live,
        owners,
        priorChanges: changes,
      ),
    );
  }

  // Each dependency records both the observed path and the edit supplying
  // it. Replacing either invalidates only fields entered under that owner.
  Map<String, String> _dependencies(
    core.DataModel live,
    List<DraftOwner> owners,
    DraftOwnership ownership,
  ) {
    final result = <String, String>{};
    for (final id in ownership.localIds.keys) {
      final provider = _nearest(id, changes.containsKey);
      if (provider != null) result[id] = provider;
    }
    for (final owner in owners) {
      final provider = _nearest(owner.row, changes.containsKey);
      if (provider != null &&
          (!confirmed.hasPath(owner.row) ||
              !sameValue(confirmed.get(owner.row), live.get(owner.row)))) {
        result[owner.row] = provider;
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
      for (final path in entry.value.dependencies.values) {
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
  void _dropMissingOwners(
    Map<String, DraftChange> edits,
    core.DataModel server,
    core.DataModel projection,
    Object? Function(String) previous,
    Map<String, List<String>> dependents,
    String? ownWrite,
    Set<String> inactive,
    bool? Function(String) wasIndexed,
  ) {
    final pending = <String>[];
    final readers = <String, List<String>>{};
    final ends = <String, int?>{};
    for (final entry in edits.entries) {
      for (final owner in entry.value.owners) {
        // Suspending the row's own value never transfers it to the
        // replacement. Other bindings still belong to their old row.
        final suspended =
            entry.key == owner.row &&
            changes.containsKey(entry.key) &&
            inactive.contains(entry.key) != _inactive.contains(entry.key);
        final old = previous(owner.row);
        if (lostDisplayedRow(
          old,
          projection,
          owner.row,
          suspended: suspended,
          compareValue: entry.key != ownWrite,
          external: !_covers(owner.row, entry.key),
          wasIndexed: wasIndexed(owner.row),
        )) {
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

  static bool _losesOwner(String key, DraftChange edit, Set<String> paths) =>
      invalidatesDraft(paths, key) ||
      edit.owners.any((owner) => invalidatesDraft(paths, owner.row));

  static Set<String> _inactiveEdits(
    Map<String, DraftChange> edits,
    core.DataModel server,
    core.DataModel projection,
    Set<String> inactive,
  ) {
    bool isInactive(String path, DraftChange edit) {
      bool losesRecord(String record, {required bool ownsRow}) {
        final key = '$record/id';
        if (_covers(path, key) ||
            edit.dependencies.containsKey(key) ||
            !isRecordPath(record, const [], edit.maps) ||
            recordId(server.get(key)) == recordId(projection.get(key))) {
          return false;
        }
        if (edit.maps.contains(record.isEmpty ? '' : _parent(record)) &&
            server.hasPath(record) &&
            server.get(record) == null) {
          return false;
        }
        if (ownsRow) return true;
        final provider = _nearest(key, edits.containsKey);
        final owners = edits[provider]?.owners;
        return owners != null &&
            owners.isNotEmpty &&
            !owners.any((owner) => overlappingDraftPaths(record, owner.row));
      }

      return edit.dependencies.values.any(inactive.contains) ||
          (edit.owners.isNotEmpty &&
              _ancestors(
                edit.owners.first.row,
                edit.owners,
              ).any((record) => losesRecord(record, ownsRow: true))) ||
          _ancestors(
            path,
            const [],
          ).any((record) => losesRecord(record, ownsRow: false));
    }

    return {
      for (final entry in edits.entries)
        if (isInactive(entry.key, entry.value)) entry.key,
    };
  }

  DraftPlan _plan(
    core.DataModel server,
    Map<String, DraftChange> edits,
    Json? data, {
    required Object? Function(String) previous,
    Iterable<String> previousOwners = const [],
    Map<String, RowHistory>? history,
    String? changedPath,
    DraftInvalidation invalidated = const DraftInvalidation(),
    Iterable<String> projectionMaps = const [],
    Iterable<String> templateRows = const [],
    String? ownWrite,
  }) {
    // Reproject dormant edits when the provider of a temporary ID is
    // changed or removed. Only confirm edits against the server model.
    if (_inactive.isNotEmpty) data = null;
    var rebuild = data == null;
    var dependents = rebuild
        ? _dropDependents(edits)
        : const <String, List<String>>{};
    if (edits.values.fold(0, (sum, edit) => sum + edit.size) > maxSize) {
      throw core.A2uiDataError('Form edit limit exceeded');
    }
    var inactive = <String>{};
    var identityPasses = edits.length + 1;
    var collisions = invalidated;
    late final capturedMaps = {
      ...projectionMaps,
      ...changes.values.expand((change) => change.maps),
      ...edits.values.expand((change) => change.maps),
    };
    while (data == null || edits.isNotEmpty || changes.isNotEmpty) {
      final projection = core.DataModel(data ?? server.get('/'));
      try {
        if (data == null) {
          for (final entry in edits.entries) {
            if (!inactive.contains(entry.key)) {
              projection.set(entry.key, entry.value.value);
            }
          }
        }
        final hidden = _inactiveEdits(edits, server, projection, inactive);
        if (hidden.length != inactive.length || !inactive.containsAll(hidden)) {
          if (--identityPasses == 0) {
            throw core.A2uiDataError('Conflicting temporary row owners');
          }
          inactive = hidden;
          data = null;
          rebuild = true;
          continue;
        }
        if (data == null) {
          // A child edit can create its owning row. Recheck the projected
          // rows after any rollback, including rows created by removed edits.
          final count = edits.length;
          _dropMissingOwners(
            edits,
            server,
            projection,
            previous,
            dependents,
            ownWrite,
            inactive,
            (row) => history == null
                ? previous(_parent(row)) is List
                : history[row]?.indexed,
          );
          if (edits.length != count) {
            inactive = {};
            identityPasses = edits.length + 1;
            continue;
          }
        }
        if (ownWrite == null || data == null) {
          final (rows, groups) = _invalidatedRows(
            previous,
            projection,
            {
              ...previousOwners,
              ?changedPath,
              for (final key in edits.keys)
                if (!changes.containsKey(key)) key,
              for (final key in changes.keys)
                if (!edits.containsKey(key) ||
                    inactive.contains(key) != _inactive.contains(key))
                  key,
            },
            capturedMaps,
            templateRows,
          );
          if (rows.isNotEmpty || groups.isNotEmpty) {
            final ambiguity = DraftInvalidation.patch(
              rows,
              null,
              identifiedGroups: groups,
            );
            collisions = DraftInvalidation.patch(
              {...collisions.paths, ...rows},
              collisions.record,
              retiredRows: {...?collisions.retiredRows, ...rows},
              templateRecords: collisions.templateRecords,
              filledRows: collisions.filledRows,
              firstNamedId: collisions.firstNamedId,
              identifiedGroups: {...collisions.identifiedGroups, ...groups},
            );
            final count = edits.length;
            edits.removeWhere(
              (key, edit) =>
                  key != ownWrite &&
                  _losesOwner(key, edit, ambiguity.forMaps(edit.maps)),
            );
            if (count != edits.length) {
              dependents = _dropDependents(edits);
              inactive = {};
              identityPasses = edits.length + 1;
              data = null;
              rebuild = true;
              continue;
            }
          }
        }
        data ??= Map<String, dynamic>.from(projection.get('/') as Map);
        break;
      } finally {
        projection.dispose();
      }
    }
    // A parent edit and a later child override can cancel each other.
    if (inactive.isEmpty &&
        edits.length > 1 &&
        sameValue(data, server.get('/'))) {
      edits.clear();
    }
    // A nested write can undo just one branch of a larger form.
    final before = edits.length;
    core.DataModel? projection;
    for (var key = changedPath ?? ''; key.isNotEmpty;) {
      key = _parent(key);
      if (!edits.containsKey(key)) continue;
      final model = projection ??= core.DataModel(data);
      final (original, present) = _inherited(edits, server, key);
      if (model.hasPath(key) == present &&
          sameValue(model.get(key), original)) {
        edits.removeWhere((target, _) => _covers(key, target));
      }
    }
    final state = DraftState._(server, edits, inactive);
    if (edits.length != before) {
      // Removing a redundant branch leaves the displayed rows unchanged.
      // Their edits now depend on a surviving ancestor or on the server.
      // Never add a dependency on an ID entered after the original edit.
      final affected = edits.entries
          .where((e) => !e.value.dependencies.values.every(edits.containsKey))
          .toList();
      for (final entry in affected) {
        final change = entry.value;
        final current = state._dependencies(
          projection!,
          change.owners,
          state.ownership(projection, change.owners, change.maps, entry.key),
        );
        final next = <String, String>{
          for (final dep in change.dependencies.entries)
            if (edits.containsKey(dep.value))
              dep.key: dep.value
            else
              dep.key: ?current[dep.key],
        };
        _put(
          edits,
          server,
          entry.key,
          change.value,
          change.source,
          change.owners,
          next,
          maps: change.maps,
          vacantRows: change.vacantRows,
          incomplete: change.incomplete,
        );
      }
    }
    projection?.dispose();
    return (
      data: data,
      state: state,
      rebuild: rebuild,
      invalidated: collisions,
    );
  }

  // Approved edits already contain their final owners and dependencies.
  // Replaying them as user edits could invalidate an earlier field when
  // the collection it depends on appears later in the map.
  DraftPlan restore(
    Map<String, DraftChange> approved, {
    Iterable<String> collections = const [],
    Iterable<String> templateRows = const [],
    Map<String, RowHistory>? displayedRows,
  }) {
    final edits = Map.of(approved);
    final owners = approved.values
        .expand((change) => change.owners.map((owner) => owner.row))
        .toSet();
    final maps = {
      ...collections,
      ...approved.values.expand((edit) => edit.maps),
    };
    var reset = const DraftInvalidation();
    if (displayedRows != null) {
      // A local value may mask a newly ambiguous confirmed row. Compare
      // the two server snapshots before overlaying any approved edits.
      final (rows, groups) = _invalidatedRows(
        (row) => displayedRows[row]?.confirmed,
        confirmed,
        {...owners, ...approved.keys},
        maps,
        templateRows,
      );
      reset = DraftInvalidation.patch(rows, null, identifiedGroups: groups);
      edits.removeWhere(
        (key, edit) => _losesOwner(key, edit, reset.forMaps(edit.maps)),
      );
    }
    return _plan(
      confirmed,
      edits,
      null,
      invalidated: reset,
      previous: displayedRows == null
          ? confirmed.get
          : (row) => displayedRows.containsKey(row)
                ? displayedRows[row]!.displayed
                : const Object(),
      history: displayedRows,
      previousOwners: owners,
      projectionMaps: maps,
      templateRows: templateRows,
    );
  }

  DraftPlan edit(
    core.DataModel live,
    String pointer,
    Object? value,
    DraftSource source, {
    List<DraftOwner> owners = const [],
    Set<String> collections = const {},
    Iterable<String> boundRows = const [],
    bool incomplete = false,
    bool replacesPreviousSource = false,
  }) {
    final path = canonicalPointer(pointer);
    final edits = Map.of(changes);
    final canonical = canonicalPointer(source.base);
    final base = canonical.isEmpty ? '/' : canonical;
    source = (
      base: base,
      component: source.component,
      options: source.options,
      eligible: source.eligible,
    );
    final record = _recordForId(path);
    final changedId =
        record != null && recordId(live.get(path)) != recordId(value);
    // A temporary identity written by a different row can roll back when
    // that row disappears. Keep edits made before that temporary change.
    final retiredRecord =
        changedId &&
            (owners.isEmpty ||
                owners.any((owner) => overlappingDraftPaths(record, owner.row)))
        ? record
        : null;
    final firstNamedId =
        changedId &&
            recordId(live.get(path)) == null &&
            _fillsNamedSlot(confirmed, record, path, value != null)
        ? record
        : null;
    final identityChange = DraftInvalidation.patch(
      const {},
      retiredRecord,
      firstNamedId: firstNamedId,
    );
    var rebuild = value == null;
    final data = patchedModel(live.get('/'), {'path': pointer, 'value': value});
    final rowMaps = {
      ...collections,
      ...changes.values.expand((edit) => edit.maps),
      ...?_versions[live]?.watchers.values.expand((site) => site.maps),
    };
    final proposed = core.DataModel(data);
    final (ambiguous, groups) = _invalidatedRows(
      live.get,
      proposed,
      [path],
      rowMaps,
      boundRows,
    );
    proposed.dispose();
    final ambiguity = DraftInvalidation.patch(
      ambiguous,
      null,
      identifiedGroups: groups,
    );

    final filledRows = <String>{};
    for (var row = path; row.isNotEmpty;) {
      row = _parent(row);
      if (row.isNotEmpty &&
          live.get(_parent(row)) is List &&
          fillsDraftVacancy(row, path, live.get(row), value != null)) {
        filledRows.add(row);
      }
    }
    // A choice picker can replace a complete collection. Compare only the
    // actual owning rows, including those whose editors are not mounted.
    core.DataModel? replacement;
    bool replaced(String base) {
      if (!_covers(path, base)) return false;
      if (value == null) return true;
      final next = replacement ??= core.DataModel({'v': value});
      final row = '/v${base.substring(path.length)}';
      return !next.hasPath(row) ||
          !sameValue(live.get(base), next.get(row)) ||
          base.isNotEmpty &&
              _covers(path, _parent(base)) &&
              (live.get(_parent(base)) is List) !=
                  (next.get(_parent(row)) is List);
    }

    final Set<String> invalidated;
    try {
      for (final entry in changes.entries) {
        final key = entry.key;
        final change = entry.value;
        if (key != path &&
            overlappingDraftPaths(path, key) &&
            (change.source.base != base ||
                !listEquals(change.owners, owners))) {
          throw core.A2uiDataError(
            'Conflicting row for a nested input',
            path: pointer,
          );
        }
        final replacedRecord = identityChange.replacedRecord(change.maps);
        if (_covers(path, key) ||
            _losesOwner(key, change, ambiguity.forMaps(change.maps)) ||
            changedId && change.dependencies.containsKey(path) ||
            change.owners.any(
              (owner) =>
                  replaced(owner.row) ||
                  replacedRecord != null && _covers(replacedRecord, owner.row),
            ) ||
            change.vacantRows.any(
              (row) => filledRows.contains(row) && !_covers(row, key),
            )) {
          edits.remove(key);
          if (key != path) rebuild = true;
        }
      }
      invalidated = {...boundRows.where(replaced), ...ambiguous};
    } finally {
      replacement?.dispose();
    }
    final prior = changes[path];
    final binding =
        replacesPreviousSource ||
            prior == null ||
            prior.source == source ||
            prior.source.component == source.component &&
                prior.source.eligible &&
                prior.source.options != null &&
                source.options != null ||
            prior.source.base != source.base ||
            !listEquals(prior.owners, owners)
        ? source
        : (
            base: source.base,
            component: source.component,
            options: null,
            eligible: false,
          );
    final owner = ownership(live, owners, collections, path);
    _put(
      edits,
      confirmed,
      path,
      value is Map || value is List
          ? core.DataModel({'v': value}).get('/v')
          : value,
      binding,
      owners,
      _dependencies(live, owners, owner),
      maps: owner.maps,
      vacantRows: owner.vacantRows,
      incomplete: incomplete,
    );
    final reverted = prior != null && !edits.containsKey(path);
    return _plan(
      confirmed,
      edits,
      rebuild || reverted ? null : data,
      previous: live.get,
      changedPath: path,
      invalidated: DraftInvalidation.patch(
        invalidated,
        retiredRecord,
        filledRows: filledRows,
        firstNamedId: firstNamedId,
        identifiedGroups: groups,
      ),
      projectionMaps: rowMaps,
      templateRows: boundRows,
      ownWrite: path,
    );
  }

  // A different instance must not submit a shared field as its own. An
  // action outside the template can still collect the entire form.
  bool canRead(List<DraftOwner> readers, String pointer) {
    final path = canonicalPointer(pointer);
    for (final entry in changes.entries) {
      if (_inactive.contains(entry.key) ||
          !overlappingDraftPaths(path, entry.key)) {
        continue;
      }
      if (entry.value.incomplete) return false;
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

  DraftPlan? components(
    core.DataModel live,
    List<Json> components, {
    Iterable<String> collections = const [],
    Iterable<String> templateRows = const [],
  }) {
    final paths = <String, String>{
      for (final component in components)
        if (component['children'] case {'path': final String path})
          component['id'] as String: path,
    };
    if (paths.isEmpty) return null;
    final edits = Map.of(changes);
    edits.removeWhere(
      (_, change) => reboundTemplate(change.owners, (id) => paths[id]),
    );
    return edits.length == changes.length
        ? null
        : _plan(
            confirmed,
            edits,
            null,
            previous: live.get,
            projectionMaps: collections,
            templateRows: templateRows,
          );
  }

  DraftPlan server(
    core.DataModel live,
    Json body, {
    Set<String> collections = const {},
    Iterable<String> ruleMaps = const [],
    Iterable<String> templateRows = const [],
    Iterable<String> vacantTemplateRows = const [],
  }) {
    // Only the confirmed model can determine whether a server write is legal.
    final data = patchedModel(confirmed.get('/'), body);
    final path = canonicalPointer(body['path'] as String? ?? '/');
    final server = core.DataModel(data);
    final owners = changes.values.expand((change) => change.owners);
    final watchers = _versions[live]?.watchers.values;
    final watchedMaps =
        watchers?.expand((site) => site.maps) ?? const <String>[];
    final filledRows = {
      for (final row in vacantTemplateRows.followedBy(
        watchers?.expand((site) => site.vacantRows) ?? const <String>[],
      ))
        if (fillsDraftVacancy(
          row,
          path,
          confirmed.get(row),
          server.get(row) != null,
        ))
          row,
    };
    final reset = _invalidated(
      confirmed,
      server,
      live,
      path,
      owners,
      collections,
      changes.values
          .expand((change) => change.maps)
          .followedBy(ruleMaps)
          .followedBy(watchedMaps),
      templateRows,
      filledRows,
    );
    final edits = Map.of(changes);
    var rebuild = false;
    for (final entry in changes.entries) {
      final key = entry.key;
      final change = entry.value;
      final base = change.source.base;
      final invalidated = reset.forMaps(change.maps);
      final confirmedProvider =
          reset.keepsNamedRow(change.maps) &&
          change.dependencies[path] == path &&
          recordId(live.get(path)) == recordId(server.get(path));
      if (invalidatesDraft(invalidated, key) ||
          invalidatesDraft(invalidated, base) ||
          change.dependencies.containsKey(path) && !confirmedProvider ||
          change.owners.any(
            (owner) =>
                invalidatesDraft(invalidated, owner.row) ||
                _covers(owner.row, path) &&
                    (confirmed.hasPath(owner.row) &&
                            !server.hasPath(owner.row) ||
                        body['value'] != null &&
                            server.get(owner.row) != null &&
                            (!fillsNamedRow(
                                      confirmed,
                                      server,
                                      owner.row,
                                      path,
                                    ) &&
                                    replacedRowValue(
                                      live.get(owner.row),
                                      server.get(owner.row),
                                    ) ||
                                change.vacantRows.contains(owner.row) &&
                                    !_covers(owner.row, key) &&
                                    fillsDraftVacancy(
                                      owner.row,
                                      path,
                                      confirmed.get(owner.row),
                                      server.get(owner.row) != null,
                                    ))),
          )) {
        edits.remove(key);
        rebuild = true;
      } else {
        final replacements = invalidated.where((row) => _covers(key, row));
        if (confirmedProvider) {
          _put(
            edits,
            server,
            key,
            change.value,
            change.source,
            change.owners,
            Map.of(change.dependencies)..remove(path),
            maps: change.maps,
            vacantRows: change.vacantRows,
            incomplete: change.incomplete,
          );
        }
        if (replacements.isEmpty) continue;
        final value = core.DataModel({'v': change.value});
        final Object? merged;
        try {
          for (final row in replacements) {
            final relative = '/v${row.substring(key.length)}';
            if (!server.hasPath(row) && !value.hasPath(relative)) continue;
            value.set(relative, server.get(row));
          }
          merged = value.get('/v');
        } on core.A2uiDataError {
          // A local scalar or array cannot always accept the descendant.
          // Discard just that ancestor and reapply the surviving edits.
          edits.remove(key);
          rebuild = true;
          continue;
        } finally {
          value.dispose();
        }
        _put(
          edits,
          server,
          key,
          merged,
          change.source,
          change.owners,
          change.dependencies,
          maps: change.maps,
          vacantRows: change.vacantRows,
          incomplete: change.incomplete,
        );
        rebuild = true;
      }
    }
    // Deletion can be a no-op in the confirmed model but address a
    // non-index key in a local-only list. Reproject surviving edits.
    Json? projected;
    if (edits.isEmpty) {
      projected = data;
    } else if (!rebuild && body['value'] != null) {
      projected = patchedModel(live.get('/'), body);
    }
    return _plan(
      server,
      edits,
      projected,
      previous: live.get,
      changedPath: path,
      invalidated: reset,
      projectionMaps: {...collections, ...ruleMaps, ...watchedMaps},
      templateRows: templateRows,
    );
  }
}

class _DraftVersion {
  final number = core.signal(0);
  final watchers =
      <
        void Function(Set<String>, String?),
        ({
          Set<String> maps,
          Set<String> vacantRows,
          bool Function(String)? isOwnWrite,
        })
      >{};
}

final _versions = Expando<_DraftVersion>();
_DraftVersion _version(core.DataModel model) =>
    _versions[model] ??= _DraftVersion();
int draftVersion(core.DataModel model) => _version(model).number.value;
bool hasDraftWatchers(core.DataModel model) =>
    _versions[model]?.watchers.isNotEmpty ?? false;

Set<String> draftMaps(
  String path,
  List<DraftOwner> owners,
  Set<String> collections,
) => {
  for (final record in _ancestors(canonicalPointer(path), owners))
    if (_isMapPath(record, owners, collections)) record,
};

void Function() watchDraftVersion(
  core.DataModel model,
  Set<String> maps,
  Set<String> vacantRows,
  void Function(Set<String> invalidated, String? firstNamedId) check, {
  bool Function(String)? isOwnWrite,
}) {
  final watchers = _version(model).watchers
    ..[check] = (maps: maps, vacantRows: vacantRows, isOwnWrite: isOwnWrite);
  return () => watchers.remove(check);
}

void advanceDraftVersion(
  core.DataModel model, {
  DraftInvalidation invalidated = const DraftInvalidation(),
  String? localWrite,
}) {
  final version = _version(model);
  version.number.value = version.number.peek() + 1;
  // Check each accepted change, even when two patches land before a frame.
  for (final watcher in version.watchers.keys.toList(growable: false)) {
    final site = version.watchers[watcher];
    if (site == null) continue;
    watcher(
      invalidated.forSite(
        site.maps,
        site.vacantRows,
        ownWrite:
            localWrite != null && site.isOwnWrite?.call(localWrite) == true
            ? localWrite
            : null,
      ),
      invalidated.keepsNamedRow(site.maps) ? invalidated.firstNamedId : null,
    );
  }
}
