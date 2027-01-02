import 'dart:convert';

import 'package:a2ui_core/a2ui_core.dart' as core;

import 'draft_state.dart';
import 'models.dart';
import 'surface_update.dart';
import 'wall_clock.dart';

// JSON object keys have no order. Lists retain their display order.
String _signature(Object? value) {
  Object? canonical(Object? item) {
    if (item is List) return item.map(canonical).toList();
    if (item is Map) {
      return {
        for (final key in item.keys.cast<String>().toList()..sort())
          key: canonical(item[key]),
      };
    }
    return item;
  }

  return jsonEncode(canonical(value));
}

typedef _Edit = ({Object? original, DraftChange? change, DraftBinding binding});
typedef _Draft = ({
  String? form,
  Map<String, _Edit> edits,
  Map<String, RowHistory> displayedRows,
  bool omitted,
  Map<TemplateScope, DraftBinding> templates,
  List<_ReconnectRule> rules,
  Map<String, Set<_Editor>> projectedRules,
});

typedef _Editor = ({String component, String base, TemplateScope? scope});
typedef _ReconnectRule = ({
  String path,
  _Editor editor,
  _Rule rule,
  DraftBinding binding,
});

typedef FormUpdate = ({
  Json data,
  DraftInvalidation invalidated,
  void Function() commit,
});
typedef DraftRow = ({bool snapshot, String identity});
typedef DraftBinding = ({
  Map<String, DraftRow>? rows,
  bool present,
  Set<String> maps,
});

class _LiveForm {
  _LiveForm(this.form, this.state);
  String? form;
  DraftState state;
  // Older edits still participate in live validation and server acknowledgements,
  // but cannot be replayed against the current screen's signature.
  Set<String> previous = {};
}

// The index belongs to the accepted model, even when the server has
// confirmed its last edit. An action can read an unedited field, or a
// single item of a constrained collection.
final _bindings = Expando<_Bindings>();

// Freeze the binding's map roles at the start of the interaction.
void Function() watchDraftBinding(
  core.SurfaceModel surface,
  String path,
  DraftBinding initial,
  List<DraftOwner> owners,
  void Function(bool) check, {
  bool Function()? isWriting,
}) {
  final model = surface.dataModel;
  final state = _bindings[model]?.state;
  final vacancies = captureVacantRows(
    state?.confirmed ?? model,
    model,
    owners,
    priorChanges: state?.changes ?? const {},
  );
  final target = canonicalPointer(path);
  final watched = {
    target,
    ...?initial.rows?.keys,
    ...owners.map((owner) => owner.row),
  };
  return watchDraftVersion(
    model,
    initial.maps,
    vacancies,
    (invalidated, firstNamedId) {
      final rows = initial.rows;
      if (firstNamedId != null &&
          rows != null &&
          rows[firstNamedId] == (snapshot: false, identity: '[false,null]') &&
          isRecordPath(firstNamedId, owners, initial.maps)) {
        // Keep the captured key through this confirmed fill. Later ID changes
        // still compare against the recorded value and invalidate the owner.
        rows[firstNamedId] = (
          snapshot: false,
          identity: jsonEncode([
            false,
            recordId(model.get('$firstNamedId/id')),
          ]),
        );
      }
      check(
        reboundTemplate(owners, (id) {
              final children = surface.componentsModel
                  .get(id)
                  ?.properties['children'];
              return children is Map ? children['path'] as String? : null;
            }) ||
            invalidated.isNotEmpty &&
                watched.any((key) => invalidatesDraft(invalidated, key)),
      );
    },
    isOwnWrite: isWriting == null
        ? null
        : (path) => target == path && isWriting(),
  );
}

// A rollback can replace rows outside the directly changed subtree.
// Check the final projection after dependent edits have also gone.
DraftInvalidation _invalidatedRows(
  core.DataModel live,
  DraftState previous,
  DraftPlan plan, {
  String? changedPath,
}) {
  final bindings = _bindings[live];
  if (bindings == null || bindings.rows.isEmpty) return plan.invalidated;
  final removed = previous.changes.keys
      .where((key) => !plan.state.changes.containsKey(key))
      .toSet();
  final changesProjectedAncestor =
      changedPath != null &&
      previous.changes.keys.any(
        (key) => key != changedPath && invalidatesDraft({key}, changedPath),
      );
  final visibilityChanged = plan.state.visibilityChanged(previous);
  if (removed.isEmpty && !changesProjectedAncestor && !visibilityChanged) {
    return plan.invalidated;
  }
  final invalidated = {...plan.invalidated.paths};
  final retired = plan.invalidated.retiredRows?.toSet();
  final next = core.DataModel(plan.data);
  try {
    for (final row in bindings.rows) {
      // A server may resend an unchanged confirmed value while replacing
      // the displayed selection. Other rollbacks can replace a whole row.
      final rolledBack =
          invalidatesDraft(removed, row) &&
          (invalidatesDraft(invalidated, row)
              ? replacedRowValue(live.get(row), next.get(row))
              : live.hasPath(row) != next.hasPath(row) ||
                    !sameValue(live.get(row), next.get(row)));
      final replacedByChildWrite =
          changesProjectedAncestor &&
          overlappingDraftPaths(changedPath, row) &&
          !fillsNamedRow(previous.confirmed, next, row, changedPath) &&
          replacedRowValue(live.get(row), next.get(row));
      if (lostDisplayedRow(
            live.get(row),
            next,
            row,
            compareValue: visibilityChanged,
            wasIndexed: indexedDraftRow(live, row),
          ) ||
          rolledBack ||
          replacedByChildWrite) {
        invalidated.add(row);
        retired?.add(row);
      }
    }
    return DraftInvalidation.patch(
      invalidated,
      plan.invalidated.record,
      retiredRows: retired,
      filledRows: plan.invalidated.filledRows,
      firstNamedId: plan.invalidated.firstNamedId,
      templateRecords: plan.invalidated.templateRecords,
      identifiedGroups: plan.invalidated.identifiedGroups,
    );
  } finally {
    next.dispose();
  }
}

String? _target(Object? binding, String base) =>
    binding is Map && binding['@path'] is String
    ? canonicalPointer(
        core.DataModel.resolvePath(binding['@path'] as String, base),
      )
    : null;

String? _editorPath(String type, String base, Map props) =>
    const {'Slider', 'ChoicePicker', 'DateTimeInput'}.contains(type) ||
        type == 'TextField' && props['variant'] == 'number'
    ? _target(props['value'], base)
    : null;

typedef _Rule = ({String type, Map properties});

class _Bindings {
  // Share a single unresolved declaration across the editor's row bindings.
  final rules = <String, _Rule>{};
  void bind(String path, _Editor editor, String type, Map props) {
    (editors[path] ??= {}).add(editor);
    rules.putIfAbsent(
      editor.component,
      () => (
        type: type,
        properties: {
          for (final key in [
            'variant',
            'min',
            'max',
            'steps',
            'enableDate',
            'enableTime',
          ])
            if (props.containsKey(key)) key: props[key],
          if (props.containsKey('options'))
            'options': jsonDecode(jsonEncode(props['options'])),
        },
      ),
    );
  }

  final editors = <String, Set<_Editor>>{};
  final templates = <TemplateScope>{};
  final _templateMaps = <TemplateScope, Set<String>>{};
  final _identities = <_Editor, DraftOwnership>{};
  // Freeze the ownership index only after merging visible and retained
  // bindings. An unrelated editor must not observe a partial set of maps.
  final collections = <String>{};
  final rows = <String>{};
  final vacantRows = <String>{};
  DraftState? state;

  // Convert the expansion chain to the same row owners used by draft edits.
  // An absolute inner collection can still belong to an outer row.
  static List<DraftOwner> _owners(String base, TemplateScope? scope) {
    final owners = <DraftOwner>[];
    for (var template = scope; template != null; template = template.parent) {
      owners.add((
        template: template.id,
        collection: template.collection,
        row: canonicalPointer(base),
      ));
      base = template.base;
    }
    return owners;
  }

  // A confirmation screen may hide any subset of the editors. Keep
  // constraints from earlier projections only while the edit survives.
  void install(
    core.SurfaceModel surface,
    DraftState? state, {
    String? edited,
    Iterable<TemplateScope> restored = const [],
    DraftInvalidation invalidated = const DraftInvalidation(),
  }) {
    final model = surface.dataModel;
    final previous = _bindings[model];
    if (previous != null || restored.isNotEmpty) {
      final prior = previous ?? _Bindings();
      bool live(String base, Set<String> reset) =>
          base == '/' ||
          model.hasPath(base) &&
              !invalidatesDraft(reset, canonicalPointer(base));

      bool retained(TemplateScope? scope, {Set<String>? ruleReset}) {
        for (var owner = scope; owner != null; owner = owner.parent) {
          final reset =
              ruleReset ??
              invalidated.forTemplates(
                prior._templateMaps[owner] ?? prior.collections,
              );
          if (!live(owner.base, reset)) return false;
          final children = surface.componentsModel
              .get(owner.id)
              ?.properties['children'];
          if (children is Map && children['path'] is String) {
            final path = core.DataModel.resolvePath(
              children['path'] as String,
              owner.base,
            );
            if (canonicalPointer(path) != owner.collection) return false;
          } else if (ruleReset == null) {
            // Static children end the collection registration. A hidden
            // field still constrains its edit until a row or binding changes.
            return false;
          }
        }
        return true;
      }

      final pending = state?.changes.keys.toSet() ?? <String>{};
      final ancestors = <String>{};
      for (var path in pending) {
        while (path.isNotEmpty) {
          path = path.substring(0, path.lastIndexOf('/'));
          if (!ancestors.add(path)) break;
        }
      }
      // Replacing an element keeps the rule on its enclosing array.
      // Only a replacement of the whole binding supersedes that rule.
      if (edited != null) pending.remove(edited);
      bool touches(String path) =>
          ancestors.contains(path) || invalidatesDraft(pending, path);
      for (final entry in prior.editors.entries) {
        if (!touches(entry.key)) continue;
        for (final editor in entry.value) {
          // A visible editor can outlive a temporary ID change. An existing
          // constraint keeps its edit-time owner until the edit is replaced.
          final ownership = prior._identities[editor];
          final reset = invalidated.forMaps(ownership?.maps ?? const {});
          if (ownership != null &&
              ownership.vacantRows.any(
                (row) =>
                    invalidated.filledRows.contains(row) &&
                    !invalidatesDraft({row}, entry.key),
              )) {
            continue;
          }
          if (ownership != null &&
              ownership.localIds.entries.any(
                (id) => recordId(model.get(id.key)) != id.value,
              )) {
            continue;
          }
          final field = surface.componentsModel.get(editor.component);
          if (field == null ||
              !live(editor.base, reset) ||
              !retained(editor.scope, ruleReset: reset)) {
            continue;
          }
          if (field.properties.containsKey('value')) {
            if (_editorPath(field.type, editor.base, field.properties) !=
                entry.key) {
              continue;
            }
            bind(entry.key, editor, field.type, field.properties);
          } else {
            // A confirmation label has no binding. Keep the last rule until
            // the field is rebound or its pending edit is replaced.
            rules[editor.component] = prior.rules[editor.component]!;
            (editors[entry.key] ??= {}).add(editor);
          }
          if (ownership != null) _identities[editor] = ownership;
        }
      }
      // A visible occurrence under another parent cannot replace a hidden one.
      templates.addAll(prior.templates.followedBy(restored).where(retained));
    }
    collections.addAll(templates.map((scope) => scope.collection));
    for (final scope in templates) {
      _templateMaps[scope] =
          previous?._templateMaps[scope] ??
          draftMaps(scope.base, _owners(scope.base, scope.parent), collections);
      for (final owner in _owners(scope.base, scope.parent)) {
        rows.add(owner.row);
      }
      final owners = _owners(scope.base, scope.parent);
      vacantRows.addAll(
        captureVacantRows(state?.confirmed ?? model, model, owners),
      );
      vacantRows.addAll(
        owners
            .where(
              (owner) =>
                  previous?.vacantRows.contains(owner.row) == true &&
                  !invalidated.filledRows.contains(owner.row),
            )
            .map((owner) => owner.row),
      );
    }
    for (final entry in editors.entries) {
      for (final editor in entry.value) {
        final owners = _owners(editor.base, editor.scope);
        rows.addAll(owners.map((owner) => owner.row));
        if (state != null && state.changes.isNotEmpty) {
          _identities.putIfAbsent(
            editor,
            () => state.ownership(model, owners, collections, entry.key),
          );
        }
      }
    }
    this.state = state;
    _bindings[model] = this;
  }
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
            sameValue(
              jsonDecode(row.identity),
              jsonDecode(entry.value.identity),
            );
  });
}

// Use the edit's original collection layout on both sides of a reconnect.
// Hidden templates may no longer be registered on the new surface.
class _ReconnectRows {
  _ReconnectRows(this.model);
  final core.DataModel model;
  final _snapshots = <String, DraftRow>{};
  final _ruleSnapshots = <String, DraftRow>{};
  int _ruleSnapshotBudget = DraftState.maxSize;
  bool get ruleSnapshotLimitReached => _ruleSnapshotBudget == 0;
  int get ruleSnapshotBytes => DraftState.maxSize - _ruleSnapshotBudget;

  DraftRow? _cacheRuleSnapshot(String key, DraftRow Function() read) {
    final previous = _ruleSnapshots[key];
    if (previous != null) return previous;
    if (ruleSnapshotLimitReached) return null;
    final row = read();
    final size = utf8.encode(key).length + utf8.encode(row.identity).length;
    if (size > _ruleSnapshotBudget) {
      _ruleSnapshotBudget = 0;
      return null;
    }
    _ruleSnapshotBudget -= size;
    return _ruleSnapshots[key] = row;
  }

  DraftBinding template(TemplateScope scope, Set<String> collections) {
    final owners = _Bindings._owners(scope.base, scope.parent);
    return draftBinding(
      model,
      scope.base,
      scope.base,
      owners: owners,
      collections: draftMaps(scope.base, owners, collections),
      // These snapshots are shared by row and carry no editable value.
      // A large confirmed parent must not lose its child map on reconnect.
      identityLimit: DraftState.maxSize,
      snapshots: _snapshots,
    );
  }

  DraftBinding editor(String path, _Editor editor, Set<String> maps) =>
      draftBinding(
        model,
        editor.base,
        path,
        owners: _Bindings._owners(editor.base, editor.scope),
        collections: maps,
        snapshots: _ruleSnapshots,
        captureSnapshot: _cacheRuleSnapshot,
        identityLimit: DraftState.maxSize,
      );

  DraftBinding capture(String path, DraftChange change) => draftBinding(
    model,
    change.source.base,
    path,
    owners: change.owners,
    collections: change.maps,
    snapshots: _snapshots,
  );
}

// During live updates the server invalidates replaced or ambiguous
// records. A reconnect also needs their complete contents.
DraftBinding draftBinding(
  core.DataModel model,
  String base,
  String path, {
  List<DraftOwner> owners = const [],
  Map<String, DraftRow>? snapshots,
  DraftRow? Function(String, DraftRow Function())? captureSnapshot,
  Set<String>? collections,
  int identityLimit = 32768,
}) {
  collections ??= draftMaps(
    path,
    owners,
    _bindings[model]?.collections ?? const {},
  );
  final rows = <String, DraftRow>{};
  final present = model.hasPath(path);
  // A missing optional field is stable only inside an existing object.
  // An absent row, a gap in a list or a missing parent has no such owner.
  if (!present &&
      snapshots != null &&
      (path.isEmpty ||
          model.get(path.substring(0, path.lastIndexOf('/'))) is! Map)) {
    return (rows: null, present: false, maps: collections);
  }
  // The same parent can be an ID dependency of one field and the full
  // template row of another. Cache those two representations separately.
  DraftRow? capture(String path, bool snapshot, bool indexed, Object? value) {
    final key = snapshot ? path : 'id:$path';
    DraftRow read() =>
        (snapshot: snapshot, identity: jsonEncode([indexed, value]));
    if (captureSnapshot != null) return captureSnapshot(key, read);
    final captured = snapshots?[key] ?? read();
    snapshots?[key] = captured;
    return captured;
  }

  var size = 0;
  final id = recordId(model.get('/id'));
  if (id != null && isRecordPath('', owners, collections)) {
    final root = capture('/', false, false, id);
    if (root == null) return (rows: null, present: present, maps: collections);
    size += root.identity.length;
    if (size <= identityLimit) rows['/'] = root;
  }
  // An absolute binding can reach an array outside its template, even
  // when the field itself is at the root. Check both sets of ancestors.
  final owned = {for (final owner in owners) owner.row, canonicalPointer(base)};
  for (final target in {...owned, canonicalPointer(path)}) {
    if (owned.contains(target) && target.isNotEmpty && !model.hasPath(target)) {
      return (rows: null, present: present, maps: collections);
    }
    var prefix = '';
    for (final segment in target.split('/').where((s) => s.isNotEmpty)) {
      final parent = model.get(prefix);
      final collection = parent is List || collections.contains(prefix);
      prefix = '$prefix/$segment';
      // A full confirmed row already covers every nested record and list.
      // Reuse it for each owner without charging its descendants again.
      if (snapshots != null && rows[prefix]?.snapshot == true) break;
      if (rows.containsKey(prefix)) continue;
      final row = model.get(prefix);
      final key = row is Map && isRecordPath(prefix, owners, collections)
          ? recordId(row['id'])
          : null;
      final template = owned.contains(prefix);
      if (!collection && !template && key == null) {
        continue;
      }
      // A scalar is the entire row. Rolling back an edit from another
      // list can replace it without a server write to this collection.
      final snapshot =
          (collection || template) &&
          (snapshots != null ||
              row is! Map && row is! List && (parent is! Map || row != null));
      if (size > identityLimit) continue;
      final captured = capture(
        prefix,
        snapshot,
        parent is List,
        snapshot ? row : key,
      );
      if (captured == null) {
        return (rows: null, present: present, maps: collections);
      }
      size += prefix.length + captured.identity.length;
      if (size > identityLimit) continue;
      rows[prefix] = captured;
      if (snapshots != null && snapshot) break;
    }
  }
  return (
    rows: size > identityLimit ? null : rows,
    present: present,
    maps: collections,
  );
}

/// Belongs to one Hub session. Keys include the authenticated Gateway ID,
/// service and Surface. No action, renderer or old capability is retained.
class FormDrafts {
  final _active = <String, _LiveForm>{};
  final _pending = <String, _Draft>{};

  // Resolve editors and template collection identities in the same walk
  // that checks the expansion budget. Never rescan the tree per Action read.
  _Bindings _index(
    core.SurfaceModel? surface, {
    List? components,
    Object? data,
  }) {
    final bindings = _Bindings();
    void visit(
      String id,
      String type,
      String base,
      Map props,
      TemplateScope? scope,
    ) {
      final target = _editorPath(type, base, props);
      if (target != null) {
        bindings.bind(
          target,
          (component: id, base: base, scope: scope),
          type,
          props,
        );
      }
    }

    validateExpansion(
      surface,
      components: components,
      data: data,
      onInput: visit,
      onCollection: bindings.templates.add,
    );
    return bindings;
  }

  void Function(core.SurfaceModel) planExpansion(
    String id,
    core.SurfaceModel? surface, {
    List? components,
    Object? data,
    DraftInvalidation invalidated = const DraftInvalidation(),
  }) {
    final bindings = _index(surface, components: components, data: data);
    return (accepted) => bindings.install(
      accepted,
      _active[id]?.state,
      invalidated: invalidated,
    );
  }

  // Keep pruning hidden bindings on each accepted update even when the
  // surface is too large to index. No history of detached writes is needed.
  void pruneDetached(
    String id,
    core.SurfaceModel surface,
    DraftInvalidation invalidated,
  ) {
    _Bindings().install(surface, _active[id]?.state, invalidated: invalidated);
  }

  // A detached resolver continues to receive updates for the same form.
  void rebind(core.DataModel previous, core.DataModel current) {
    _bindings[current] = _bindings[previous];
  }

  // Include parent edges and their order. A field can keep its ID and
  // binding while moving into a different form or becoming unreachable.
  String? _form(core.SurfaceModel surface) {
    final components = surface.componentsModel.all.toList()
      ..sort((a, b) => a.id.compareTo(b.id));
    final signature = _signature([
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

  bool _matchesOptions(String? saved, core.ComponentModel component) =>
      saved != null && saved == _options(component.properties['options']);

  String? _options(Object? options) {
    if (options is! List ||
        options.any(
          (o) => o is! Map || o['value'] is! String || o['label'] is! String,
        )) {
      return null;
    }
    final encoded = _signature(options);
    return encoded.length <= 32768 ? encoded : null;
  }

  void _accept(String id, _LiveForm form, DraftState state) {
    if (state.changes.isEmpty) {
      _active.remove(id);
    } else {
      _active[id] = form..state = state;
    }
  }

  void edit(
    String id,
    core.SurfaceModel surface,
    core.ComponentModel component,
    String path,
    String base,
    Object? value, {
    List<DraftOwner> owners = const [],
  }) {
    if (pending(id)) return;
    final model = surface.dataModel;
    final active =
        _active[id] ?? _LiveForm(_form(surface), DraftState(model.get('/')));
    final target = canonicalPointer(path);
    final picker = component.type == 'ChoicePicker';
    final options = picker ? _options(component.properties['options']) : null;
    final plan = active.state.edit(
      model,
      path,
      value,
      (
        base: base,
        component: component.id,
        options: options,
        eligible:
            (!picker || options != null) &&
            _target(component.properties['value'], base) == target,
      ),
      owners: owners,
      collections: _bindings[model]?.collections ?? const {},
      boundRows: _bindings[model]?.rows ?? const [],
      replacesPreviousSource: active.previous.contains(target),
      incomplete:
          component.type == 'TextField' &&
          component.properties['variant'] == 'number' &&
          !_completeNumber(value),
    );
    // Check the final projection, including any removed owners, before
    // either the live data or the set of edits becomes observable.
    final bindings = _index(surface, data: plan.data);
    final invalidated = _invalidatedRows(model, active.state, plan);
    core.batch(() {
      if (plan.rebuild) {
        model.set('/', plan.data);
      } else {
        model.set(path, value);
      }
      active.previous.remove(target);
      _accept(id, active, plan.state);
      bindings.install(
        surface,
        plan.state,
        edited: target,
        invalidated: invalidated,
      );
      advanceDraftVersion(model, invalidated: invalidated, localWrite: target);
    });
  }

  // A numeric keyboard can leave '-' or '1.' unfinished. An alias can
  // supply a value which the HTML number input cannot display.
  static final _number = RegExp(r'^-?(?:\d+|\d*\.\d+)(?:[eE][+-]?\d+)?$');
  bool _completeNumber(Object? value) =>
      value is num && value.isFinite ||
      value is String &&
          (value.isEmpty ||
              _number.hasMatch(value) &&
                  double.tryParse(value)?.isFinite == true);

  bool canRead(
    String id,
    core.SurfaceModel surface,
    List<DraftOwner> readers,
    String path,
  ) {
    final model = surface.dataModel;
    final active = _active[id];
    if (active != null && !active.state.canRead(readers, path)) return false;
    final bindings = _bindings[model];
    return bindings == null ||
        _validInput(surface, model, canonicalPointer(path), bindings);
  }

  FormUpdate? planComponents(
    String id,
    core.DataModel Function() currentModel,
    List<Json> components,
  ) {
    final active = _active[id];
    final current = currentModel();
    final prior = _bindings[current];
    final plan = active?.state.components(
      current,
      components,
      collections: [
        ...?prior?.collections,
        ...?prior?._templateMaps.values.expand((maps) => maps),
      ],
      templateRows: prior?.rows ?? const [],
    );
    if (active == null || plan == null) return null;
    return (
      data: plan.data,
      invalidated: _invalidatedRows(currentModel(), active.state, plan),
      commit: () {
        // A transient cycle in the batch can detach and replace the model.
        currentModel().set('/', plan.data);
        _accept(id, active, plan.state);
      },
    );
  }

  FormUpdate planUpdate(String id, core.DataModel model, Json body) {
    final active = _active[id];
    // A hidden template still belongs to its parent row before any edit.
    if (active == null &&
        !hasDraftWatchers(model) &&
        (_bindings[model]?.templates.isEmpty ?? true)) {
      return (
        data: patchedModel(model.get('/'), body),
        invalidated: const DraftInvalidation(),
        commit: () {},
      );
    }
    // A picker can be open before the form has any committed local edits.
    final state = active?.state ?? DraftState(model.get('/'));
    final plan = state.server(
      model,
      body,
      collections: _bindings[model]?.collections ?? const {},
      templateRows: _bindings[model]?.rows ?? const [],
      vacantTemplateRows: [
        ...?_bindings[model]?.vacantRows,
        ...?_bindings[model]?._identities.values.expand(
          (owner) => owner.vacantRows,
        ),
      ],
      ruleMaps: [
        ...?_bindings[model]?._identities.values.expand((owner) => owner.maps),
        ...?_bindings[model]?._templateMaps.values.expand((maps) => maps),
      ],
    );
    return (
      data: plan.data,
      invalidated: _invalidatedRows(
        model,
        state,
        plan,
        changedPath: canonicalPointer(body['path'] as String? ?? '/'),
      ),
      commit: () {
        if (active != null) _accept(id, active, plan.state);
      },
    );
  }

  void checkForm(String id, core.SurfaceModel surface) {
    final draft = _active[id];
    if (draft == null) return;
    final next = _form(surface);
    if (draft.form != next) {
      draft.previous = draft.state.changes.keys.toSet();
      draft.form = next;
    }
  }

  // Build reconnect candidates only at detach, from the final confirmed
  // record and the changes still visible to the user.
  void retract(
    String id,
    core.SurfaceModel surface, {
    bool allowRestore = true,
  }) {
    checkForm(id, surface);
    final draft = _active.remove(id);
    if (!allowRestore || draft == null || pending(id)) return;
    final state = draft.state;
    final edits = <String, _Edit>{};
    final rows = _ReconnectRows(state.confirmed);
    final entries = state.changes.entries;
    final current = entries.where((e) => !draft.previous.contains(e.key));
    final previous = entries.where((e) => draft.previous.contains(e.key));
    for (final entry in current.followedBy(previous).take(32)) {
      final path = entry.key;
      final source = entry.value.source;
      final binding = rows.capture(path, entry.value);
      final original = state.confirmed.get(path);
      final value = entry.value.value;
      if (source.options != null && value is List) {
        final options = choiceValues(jsonDecode(source.options!));
        if (!value.every(options.contains)) continue;
      }
      bool supported(Object? v) => source.options != null
          ? v is List && v.every((item) => item is String)
          : v is String || v is num || v is bool;
      final safe =
          !draft.previous.contains(path) &&
          source.eligible &&
          binding.rows != null &&
          path.isNotEmpty &&
          (original == null || supported(original)) &&
          supported(value) &&
          jsonEncode([original, value]).length <= 32768;
      Object? copy(Object? v) => !safe
          ? null
          : v is List
          ? List.unmodifiable(v)
          : v;
      edits[path] = (
        original: copy(original),
        change: safe ? entry.value : null,
        binding: binding,
      );
    }
    final bindings = _bindings[surface.dataModel];
    final restorablePaths = edits.entries
        .where((entry) => entry.value.change != null)
        .map((entry) => entry.key)
        .toList();
    final rules = <_ReconnectRule>[];
    final projectedRules = <String, Set<_Editor>>{};
    _Bindings? visible;
    final retainedRules = <String>{};
    var ruleBudget = DraftState.maxSize;
    if (bindings != null) {
      for (final entry in bindings.editors.entries) {
        final touched = restorablePaths
            .where((path) => overlappingDraftPaths(path, entry.key))
            .toList();
        if (touched.isEmpty) continue;
        for (final editor in entry.value) {
          final maps =
              bindings._identities[editor]?.maps ?? bindings.collections;
          final rule = bindings.rules[editor.component]!;
          final declarationSize = retainedRules.contains(editor.component)
              ? 0
              : utf8.encode(jsonEncode(rule.properties)).length;
          final binding = rows.editor(entry.key, editor, maps);
          final identities = binding.rows;
          var size =
              declarationSize +
              editor.component.length +
              entry.key.length +
              editor.base.length;
          for (var scope = editor.scope; scope != null; scope = scope.parent) {
            size +=
                scope.id.length + scope.base.length + scope.collection.length;
          }
          for (final path in binding.maps) {
            size += path.length;
          }
          if (identities != null) {
            size += identities.keys.fold(
              0,
              (total, path) => total + path.length,
            );
          }
          final projected =
              identities == null &&
              !rows.ruleSnapshotLimitReached &&
              (visible ??= _index(
                    surface,
                  )).editors[entry.key]?.contains(editor) ==
                  true;
          if ((identities == null && !projected) ||
              size + rows.ruleSnapshotBytes > ruleBudget) {
            // Without the previous constraint we cannot safely restore
            // edits that touched its binding.
            for (final path in touched) {
              edits[path] = (
                original: null,
                change: null,
                binding: edits[path]!.binding,
              );
              restorablePaths.remove(path);
            }
            break;
          }
          ruleBudget -= size;
          if (projected) {
            (projectedRules[entry.key] ??= {}).add(editor);
          }
          retainedRules.add(editor.component);
          rules.add((
            path: entry.key,
            editor: editor,
            rule: rule,
            binding: binding,
          ));
        }
      }
    }
    if (_pending.length >= 16) _pending.remove(_pending.keys.first);
    _pending[id] = (
      form: draft.form,
      edits: edits,
      displayedRows: state.displayedRows(surface.dataModel, restorablePaths),
      omitted: state.changes.length > edits.length,
      rules: rules,
      projectedRules: projectedRules,
      templates: {
        if (bindings != null)
          for (final scope in bindings.templates)
            scope: rows.template(
              scope,
              bindings._templateMaps[scope] ?? bindings.collections,
            ),
      },
    );
  }

  bool pending(String id) => _pending.containsKey(id);

  ({DraftPlan? plan, _Bindings bindings}) _restorable(
    String id,
    core.SurfaceModel surface,
  ) {
    final draft = _pending[id];
    if (draft == null || draft.form == null || draft.form != _form(surface)) {
      return (plan: null, bindings: _Bindings());
    }
    final result = <String, DraftChange>{};
    var bindings = _Bindings();
    final rows = _ReconnectRows(surface.dataModel);
    for (final entry in draft.edits.entries) {
      final edit = entry.value;
      final change = edit.change;
      if (change == null) continue;
      final component = surface.componentsModel.get(change.source.component);
      final binding = component?.properties['value'];
      final current = rows.capture(entry.key, change);
      if (component == null ||
          _target(binding, change.source.base) != entry.key ||
          current.present != edit.binding.present ||
          !sameDraftRows(current.rows, edit.binding.rows) ||
          !sameValue(surface.dataModel.get(entry.key), edit.original)) {
        continue;
      }
      if (component.type == 'ChoicePicker') {
        if (!_matchesOptions(change.source.options, component)) {
          continue;
        }
      }
      result[entry.key] = change;
    }
    final unavailable = <String>{};
    final retained = draft.rules.where((saved) {
      final field = surface.componentsModel.get(saved.editor.component);
      if (field == null) return false;
      if (field.properties.containsKey('value') &&
          _editorPath(field.type, saved.editor.base, field.properties) !=
              saved.path) {
        return false;
      }
      if (saved.rule.type == 'ChoicePicker' &&
          field.type == 'ChoicePicker' &&
          !_matchesOptions(_options(saved.rule.properties['options']), field)) {
        unavailable.add(saved.path);
        return false;
      }
      if (saved.binding.rows == null) return false;
      final current = rows.editor(saved.path, saved.editor, saved.binding.maps);
      if (current.rows == null && rows.ruleSnapshotLimitReached) {
        unavailable.add(saved.path);
      }
      return current.present == saved.binding.present &&
          sameDraftRows(current.rows, saved.binding.rows);
    }).toList();
    if (unavailable.isNotEmpty) {
      result.removeWhere(
        (path, _) =>
            unavailable.any((target) => overlappingDraftPaths(path, target)),
      );
    }
    // Dropping an edit can grow a collection. Replay from the server on
    // every pass so each remaining edit must still fit the expansion budget.
    // Each pass removes at least one of the (at most 32) edits or finishes.
    final state = DraftState(surface.dataModel.get('/'));
    while (result.isNotEmpty) {
      Object? model = surface.dataModel.get('/');
      result.removeWhere((path, change) {
        try {
          final candidate = patchedModel(model, {
            'path': path,
            'value': change.value,
          });
          bindings = _index(surface, data: candidate);
          model = candidate;
          return false;
        } on FormatException {
          return true;
        }
      });
      final rejected = <String>{
        for (final entry in result.entries)
          if (!entry.value.dependencies.values.every(result.containsKey))
            entry.key,
      };
      if (rejected.isNotEmpty) {
        result.removeWhere((path, _) => rejected.contains(path));
        continue;
      }
      if (result.isEmpty) break;
      final DraftPlan projection;
      try {
        projection = state.restore(
          result,
          displayedRows: draft.displayedRows,
          collections: bindings.templates.map((scope) => scope.collection),
        );
      } on core.A2uiDataError {
        return (plan: null, bindings: bindings);
      }
      if (projection.state.changes.length != result.length) {
        result.removeWhere(
          (path, _) => !projection.state.changes.containsKey(path),
        );
        continue;
      }
      // Capacity is checked on each write above. Validate constraints
      // against the exact display that the restore decision will install.
      model = projection.data;
      try {
        bindings = _index(surface, data: model);
      } on FormatException {
        // A dormant shrink can mask an oversized visible collection.
        // Replay only active writes to locate the first unsafe prefix.
        Object? prefix = surface.dataModel.get('/');
        for (final entry in projection.state.visibleWrites.entries) {
          try {
            prefix = patchedModel(prefix, {
              'path': entry.key,
              'value': entry.value,
            });
            _index(surface, data: prefix);
          } on FormatException {
            rejected.add(entry.key);
            break;
          }
        }
        if (rejected.isEmpty) return (plan: null, bindings: bindings);
        result.remove(rejected.first);
        continue;
      }
      for (final saved in retained) {
        if (!result.keys.any(
          (path) => overlappingDraftPaths(path, saved.path),
        )) {
          continue;
        }
        final field = surface.componentsModel.get(saved.editor.component)!;
        if (field.properties.containsKey('value')) {
          bindings.bind(saved.path, saved.editor, field.type, field.properties);
        } else {
          (bindings.editors[saved.path] ??= {}).add(saved.editor);
          bindings.rules.putIfAbsent(saved.editor.component, () => saved.rule);
        }
      }
      for (final entry in draft.projectedRules.entries) {
        if (!(bindings.editors[entry.key]?.containsAll(entry.value) ?? false)) {
          rejected.addAll(
            result.keys.where((path) => overlappingDraftPaths(path, entry.key)),
          );
        }
      }
      if (rejected.isEmpty) {
        final candidate = core.DataModel(model);
        try {
          for (final entry in result.entries) {
            if (entry.value.incomplete ||
                !_validInput(surface, candidate, entry.key, bindings)) {
              rejected.add(entry.key);
            }
          }
        } finally {
          candidate.dispose();
        }
      }
      if (rejected.isEmpty) return (plan: projection, bindings: bindings);
      for (final path in rejected) {
        result.remove(path);
      }
    }
    return (plan: null, bindings: bindings);
  }

  // The last writer can be an unconstrained alias of a date or number.
  bool _validInput(
    core.SurfaceModel surface,
    core.DataModel model,
    String path,
    _Bindings bindings,
  ) {
    for (final entry in bindings.editors.entries) {
      final target = entry.key;
      if (!overlappingDraftPaths(path, target)) continue;
      // Required checks handle presence separately from the value constraints.
      final value = model.get(target);
      if (value == null) continue;
      for (final editor in entry.value) {
        final component = bindings.rules[editor.component]!;
        if (!_validEditor(surface, model, component, editor.base, value)) {
          return false;
        }
      }
    }
    return true;
  }

  // Match the native decimal grid even when subtracting two large
  // endpoints loses more than a complete unit of floating-point precision.
  bool _onSliderTick(num lower, num upper, num steps, num value) {
    if (value == lower || value == upper) return true;
    final position = (value - lower) / (upper - lower) * steps;
    const limit = 9007199254740991;
    if (!position.isFinite || steps > limit || steps != steps.truncate()) {
      return false;
    }
    final index = position.round();
    if (index <= 0 || index >= steps) return false;
    final tick = lower + index / steps * (upper - lower);
    final magnitude = lower.abs() > upper.abs() ? lower.abs() : upper.abs();
    final error = (value - tick).abs();
    if (error <= 1.7763568394002505e-15 * magnitude &&
        error <= (upper - lower) / steps * 1e-6) {
      return true;
    }
    for (var scale = 1.0; scale <= 1e15; scale *= 10) {
      final lo = (lower * scale).roundToDouble(),
          hi = (upper * scale).roundToDouble();
      if (lo.abs() + hi.abs() > limit) break;
      if (lo / scale != lower || hi / scale != upper) continue;
      final n = BigInt.from(hi - lo) * BigInt.from(index),
          d = BigInt.from(steps);
      if (n % d == BigInt.zero) {
        return (lo + (n ~/ d).toDouble()) / scale == value;
      }
    }
    return false;
  }

  bool _validEditor(
    core.SurfaceModel surface,
    core.DataModel model,
    _Rule component,
    String base,
    Object? value,
  ) {
    final props = component.properties;
    if (component.type == 'TextField') return _completeNumber(value);
    if (component.type == 'DateTimeInput' && value == '') return true;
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
      if (component.type == 'ChoicePicker') {
        return ChoiceRule(
          context.resolveDynamicValue(props['options']),
          props['variant'],
        ).accepts(value);
      }
      final min = context.resolveDynamicValue(props['min']);
      final max = context.resolveDynamicValue(props['max']);
      if (component.type == 'Slider') {
        final lower = props.containsKey('min') ? min : 0;
        final upper = props.containsKey('max') ? max : 100;
        if (value is! num ||
            lower is! num ||
            upper is! num ||
            value < lower ||
            value > upper) {
          return false;
        }
        final steps = props['steps'];
        if (steps is! num || steps <= 0 || lower == upper) return true;
        return _onSliderTick(lower, upper, steps, value);
      }
      if (!resolvedBounds(props, min, max)) {
        return false;
      }
      return value is String &&
          WallClock(
            value,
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
      _restorable(id, surface).plan != null;

  List<String> skipped(String id, core.SurfaceModel surface) {
    final kept = _restorable(id, surface).plan?.state.changes;
    return [
      for (final path in _pending[id]?.edits.keys ?? const <String>[])
        if (kept?.containsKey(path) != true) path,
      if (_pending[id]?.omitted == true) '…',
    ];
  }

  void decide(String id, core.SurfaceModel surface, {required bool restore}) {
    if (restore) {
      final (:plan, :bindings) = _restorable(id, surface);
      if (plan == null) throw StateError('Form changed');
      final model = surface.dataModel;
      // Compare confirmed rows before replaying any unrelated restored edits.
      final rows = _ReconnectRows(model);
      final restored = [
        for (final entry in _pending[id]!.templates.entries)
          if (sameDraftRows(
            entry.value.rows,
            rows.template(entry.key, entry.value.maps).rows,
          ))
            entry.key,
      ];
      core.batch(() {
        model.set('/', plan.data);
        _active[id] = _LiveForm(_pending[id]!.form, plan.state);
        bindings.install(
          surface,
          plan.state,
          restored: restored,
          invalidated: plan.invalidated,
        );
        advanceDraftVersion(model, invalidated: plan.invalidated);
      });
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
