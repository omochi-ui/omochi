import 'dart:convert';

import 'package:a2ui_core/a2ui_core.dart' as core;

import 'draft_state.dart';
import 'models.dart';
import 'surface_update.dart';
import 'wall_clock.dart';

typedef _Edit = ({Object? original, DraftChange? change, DraftBinding binding});
typedef _Draft = ({String? form, Map<String, _Edit> edits, bool omitted});
typedef _Editor = ({String component, String base});
typedef _Editors = Map<String, Set<_Editor>>;

typedef FormUpdate = ({
  Json data,
  Set<String> invalidated,
  void Function() commit,
});
typedef DraftRow = ({bool snapshot, String identity});
typedef DraftBinding = ({Map<String, DraftRow>? rows, bool present});

class _LiveForm {
  _LiveForm(this.form, this.state);
  String? form;
  DraftState state;
  final editors = <String, Set<_Editor>>{};

  // A confirmation screen may hide the entire form. Keep the constraints
  // of the last mounted editors until the path is edited or confirmed.
  void remember(_Editors mounted, {String? edited}) {
    editors.removeWhere(
      (path, _) => path == edited || !state.changes.containsKey(path),
    );
    for (final entry in mounted.entries) {
      if (entry.value.isNotEmpty && state.changes.containsKey(entry.key)) {
        editors[entry.key] = entry.value;
      }
    }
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

// During live updates the server invalidates replaced or ambiguous
// records. A reconnect also needs their complete contents.
DraftBinding draftBinding(
  core.DataModel model,
  String base,
  String path, {
  List<DraftOwner> owners = const [],
  Map<String, DraftRow>? snapshots,
}) {
  final rows = <String, DraftRow>{};
  final present = model.hasPath(path);
  var size = 0;
  final id = recordId(model.get('/id'));
  if (id != null && isRecordPath('', owners)) {
    final identity = jsonEncode([false, id]);
    size += identity.length;
    if (size <= 32768) rows['/'] = (snapshot: false, identity: identity);
  }
  // An absolute binding can reach an array outside its template, even
  // when the field itself is at the root. Check both sets of ancestors.
  final owned = {for (final owner in owners) owner.row, canonicalPointer(base)};
  for (final target in {...owned, canonicalPointer(path)}) {
    var prefix = '';
    for (final segment in target.split('/').where((s) => s.isNotEmpty)) {
      final parent = model.get(prefix);
      prefix = '$prefix/$segment';
      if (rows.containsKey(prefix)) continue;
      final row = model.get(prefix);
      final key = row is Map && isRecordPath(prefix, owners)
          ? recordId(row['id'])
          : null;
      final template = owned.contains(prefix);
      if (template && !model.hasPath(prefix)) {
        return (rows: null, present: present);
      }
      if (parent is! List && !template && key == null) {
        continue;
      }
      // A scalar is the entire row. Rolling back an edit from another
      // list can replace it without a server write to this collection.
      final snapshot =
          (parent is List || template) &&
          (snapshots != null || row is! Map && row is! List);
      if (size > 32768) continue;
      final shared = snapshot ? snapshots : null;
      final captured =
          shared?[prefix] ??
          (
            snapshot: snapshot,
            identity: jsonEncode([parent is List, snapshot ? row : key]),
          );
      size += prefix.length + captured.identity.length;
      if (size > 32768) continue;
      shared?[prefix] = captured;
      rows[prefix] = captured;
    }
  }
  return (rows: size > 32768 ? null : rows, present: present);
}

/// Belongs to one Hub session. Keys include the authenticated Gateway ID,
/// service and Surface. No action, renderer or old capability is retained.
class FormDrafts {
  final _active = <String, _LiveForm>{};
  final _pending = <String, _Draft>{};

  // Index only constrained editors on edited paths, resolving relative
  // references in each editor's own template instance. Share the existing
  // expansion walk instead of rescanning the graph for every action read.
  _Editors _index(
    core.SurfaceModel? surface,
    Map<String, DraftChange> changes, {
    List? components,
    Object? data,
    String? adding,
  }) {
    final editors = <String, Set<_Editor>>{};
    void visit(String id, String type, String base, Map props) {
      if (!_constrained(type, props)) return;
      if (props['value'] case {'@path': final String binding}) {
        final target = canonicalPointer(
          core.DataModel.resolvePath(binding, base),
        );
        if (target == adding || changes.containsKey(target)) {
          (editors[target] ??= {}).add((component: id, base: base));
        }
      }
    }

    validateExpansion(
      surface,
      components: components,
      data: data,
      onInput: changes.isEmpty && adding == null ? null : visit,
    );
    return editors;
  }

  bool _constrained(String type, Map props) =>
      const {'Slider', 'ChoicePicker', 'DateTimeInput'}.contains(type) ||
      type == 'TextField' && props['variant'] == 'number';

  void Function()? planExpansion(
    String id,
    core.SurfaceModel? surface, {
    List? components,
    Object? data,
  }) {
    final active = surface == null ? null : _active[id];
    final editors = _index(
      surface,
      active?.state.changes ?? const {},
      components: components,
      data: data,
    );
    return active == null ? null : () => active.remember(editors);
  }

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
    final picker = component.type == 'ChoicePicker';
    final options = picker ? _options(component) : null;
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
            _matches(component.properties['value'], base, path),
      ),
      owners: owners,
      incomplete:
          component.type == 'TextField' &&
          component.properties['variant'] == 'number' &&
          !_completeNumber(value),
    );
    // Check the final projection, including any removed owners, before
    // either the live data or the set of edits becomes observable.
    final editors = _index(surface, plan.state.changes, data: plan.data);
    core.batch(() {
      if (plan.rebuild) {
        model.set('/', plan.data);
      } else {
        model.set(path, value);
      }
      _accept(id, active, plan.state);
      active.remember(editors, edited: canonicalPointer(path));
      advanceDraftVersion(model);
    });
  }

  // A numeric keyboard can leave '-' or '1.' unfinished. An alias can
  // also supply a complete signed decimal with an exponent, as in @index.
  static final _number = RegExp(r'^[+-]?(?:\d+|\d*\.\d+)(?:[eE][+-]?\d+)?$');
  bool _completeNumber(Object? value) =>
      value is num && value.isFinite ||
      value is String &&
          (value.isEmpty ||
              _number.hasMatch(value.trim()) &&
                  double.tryParse(value)?.isFinite == true);

  bool canRead(
    String id,
    core.SurfaceModel surface,
    List<DraftOwner> readers,
    String path,
  ) {
    final active = _active[id];
    if (active == null) return true;
    return active.state.canRead(
      readers,
      path,
      (key, change) =>
          _validInput(surface, surface.dataModel, key, change, active.editors),
    );
  }

  FormUpdate? planComponents(
    String id,
    core.DataModel Function() currentModel,
    List<Json> components,
  ) {
    final active = _active[id];
    final plan = active?.state.components(currentModel(), components);
    if (active == null || plan == null) return null;
    return (
      data: plan.data,
      invalidated: plan.invalidated,
      commit: () {
        // A transient cycle in the batch can detach and replace the model.
        currentModel().set('/', plan.data);
        _accept(id, active, plan.state);
      },
    );
  }

  bool _matches(Object? binding, String base, String path) =>
      binding is Map &&
      binding['@path'] is String &&
      canonicalPointer(
            core.DataModel.resolvePath(binding['@path'] as String, base),
          ) ==
          canonicalPointer(path);

  FormUpdate planUpdate(String id, core.DataModel model, Json body) {
    final active = _active[id];
    if (active == null && !hasDraftWatchers(model)) {
      return (
        data: patchedModel(model.get('/'), body),
        invalidated: const <String>{},
        commit: () {},
      );
    }
    // A picker can be open before the form has any committed local edits.
    final state = active?.state ?? DraftState(model.get('/'));
    final plan = state.server(model, body);
    return (
      data: plan.data,
      invalidated: plan.invalidated,
      commit: () {
        if (active != null) _accept(id, active, plan.state);
      },
    );
  }

  void checkForm(String id, core.SurfaceModel surface) {
    final draft = _active[id];
    if (draft != null && draft.form != null && draft.form != _form(surface)) {
      draft.form = null;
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
    final snapshots = <String, DraftRow>{};
    for (final entry in state.changes.entries.take(32)) {
      final path = entry.key;
      final source = entry.value.source;
      final binding = draftBinding(
        state.confirmed,
        source.base,
        path,
        owners: entry.value.owners,
        snapshots: snapshots,
      );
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
          source.eligible &&
          binding.present &&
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
    if (_pending.length >= 16) _pending.remove(_pending.keys.first);
    _pending[id] = (
      form: draft.form,
      edits: edits,
      omitted: state.changes.length > edits.length,
    );
  }

  bool pending(String id) => _pending.containsKey(id);

  ({Map<String, DraftChange> fields, _Editors editors}) _restorable(
    String id,
    core.SurfaceModel surface,
  ) {
    final draft = _pending[id];
    if (draft == null || draft.form == null || draft.form != _form(surface)) {
      return (fields: {}, editors: {});
    }
    Object? model = surface.dataModel.get('/');
    final result = <String, DraftChange>{};
    _Editors editors = {};
    final snapshots = <String, DraftRow>{};
    for (final entry in draft.edits.entries) {
      final edit = entry.value;
      final change = edit.change;
      if (change == null) continue;
      final component = surface.componentsModel.get(change.source.component);
      final binding = component?.properties['value'];
      final current = draftBinding(
        surface.dataModel,
        change.source.base,
        entry.key,
        owners: change.owners,
        snapshots: snapshots,
      );
      if (component == null ||
          !_matches(binding, change.source.base, entry.key) ||
          !current.present ||
          !sameDraftRows(current.rows, edit.binding.rows) ||
          !sameValue(surface.dataModel.get(entry.key), edit.original)) {
        continue;
      }
      if (component.type == 'ChoicePicker') {
        if (change.source.options == null ||
            _options(component) != change.source.options) {
          continue;
        }
      }
      // New surrounding data can make a previously safe edit over-expand.
      try {
        final candidate = patchedModel(model, {
          'path': entry.key,
          'value': change.value,
        });
        editors = _index(surface, result, adding: entry.key, data: candidate);
        model = candidate;
        result[entry.key] = change;
      } on FormatException {
        continue;
      }
    }
    // A bound can itself be a restored input. Check the complete model
    // and recheck dependencies after dropping a field. Each pass removes
    // at least one of the (at most 32) edits or finishes.
    while (result.isNotEmpty) {
      final rejected = <String>{
        for (final entry in result.entries)
          if (!entry.value.dependencies.values.every(result.containsKey))
            entry.key,
      };
      if (rejected.isEmpty) {
        final candidate = core.DataModel(model);
        try {
          for (final entry in result.entries) {
            if (!_validInput(
              surface,
              candidate,
              entry.key,
              entry.value,
              editors,
            )) {
              rejected.add(entry.key);
            }
          }
        } finally {
          candidate.dispose();
        }
      }
      if (rejected.isEmpty) break;
      for (final path in rejected) {
        result.remove(path);
        model = patchedModel(model, {
          'path': path,
          'value': draft.edits[path]!.original,
        }, preserveNull: true);
      }
      if (result.isNotEmpty) {
        editors = _index(surface, result, data: model);
      }
    }
    return (fields: result, editors: editors);
  }

  // The last writer can be an unconstrained alias of a date or number.
  bool _validInput(
    core.SurfaceModel surface,
    core.DataModel model,
    String path,
    DraftChange edit,
    _Editors editors,
  ) {
    if (edit.incomplete) return false;
    for (final editor in editors[path] ?? const <_Editor>{}) {
      final component = surface.componentsModel.get(editor.component);
      if (component == null ||
          !model.hasPath(editor.base) ||
          !_constrained(component.type, component.properties) ||
          !_matches(component.properties['value'], editor.base, path)) {
        continue;
      }
      if (!_validEditor(
        surface,
        model,
        component,
        editor.base,
        model.get(path),
      )) {
        return false;
      }
    }
    return true;
  }

  bool _validEditor(
    core.SurfaceModel surface,
    core.DataModel model,
    core.ComponentModel component,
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
        final options = choiceValues(
          context.resolveDynamicValue(props['options']),
        );
        return value is List &&
            (props['variant'] == 'multipleSelection' || value.length <= 1) &&
            value.every(options.contains);
      }
      final min = context.resolveDynamicValue(props['min']);
      final max = context.resolveDynamicValue(props['max']);
      if (component.type == 'Slider') {
        final lower = props.containsKey('min') ? min : 0;
        final upper = props.containsKey('max') ? max : 100;
        return value is num &&
            lower is num &&
            upper is num &&
            value >= lower &&
            value <= upper;
      }
      if (props.containsKey('min') && min is! String ||
          props.containsKey('max') && max is! String) {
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
      final (:fields, :editors) = _restorable(id, surface);
      if (fields.isEmpty) throw StateError('Form changed');
      final model = surface.dataModel;
      final plan = DraftState(model.get('/')).restore(fields);
      core.batch(() {
        model.set('/', plan.data);
        _active[id] = _LiveForm(_pending[id]!.form, plan.state)
          ..remember(editors);
        advanceDraftVersion(model);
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
