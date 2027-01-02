import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:a2ui_flutter/a2ui_flutter.dart';

import '../draft_state.dart';
import '../form_drafts.dart';
import '../surface_update.dart';

typedef LayoutNode = core.ComponentNode<ComponentImplementation>;

// Core expands arrays only. Omochi also iterates objects, where each
// key denotes a single JSON Pointer segment. Keep the original model so edits,
// absolute references and actions all address the same surface.
final _instances = Expando<_Children>();
final _templateIds = Expando<String>();

// DataContext.parent preserves the actual expansion chain even when an
// inner template starts again at an absolute collection path.
List<DraftOwner> draftOwners(core.DataContext context) {
  final owners = <DraftOwner>[];
  while (context.parent != null) {
    final parent = context.parent!;
    final template = _templateIds[parent];
    if (template != null) {
      final row = canonicalPointer(context.path);
      owners.add((
        template: template,
        collection: row.substring(0, row.lastIndexOf('/')),
        row: row,
      ));
    }
    context = parent;
  }
  return owners.reversed.toList(growable: false);
}

// Core writes form edits straight to DataModel. Preflight those bindings
// before a selection or a write to an array index creates any new children.
typedef FormEdit = void Function(LayoutNode node, String path, Object? value);
typedef FormRead = bool Function(LayoutNode node, String path);

final _bindingWatches = Expando<void Function()>();

ComponentProps guardFormBinding(
  LayoutNode node,
  ComponentProps props,
  FormEdit onEdit,
) {
  final previous = _bindingWatches[node];
  previous?.call();
  final binding = props.writable('value');
  if (binding == null) return props;
  final context = node.context!;
  if (context.surface.protocolVersion != '1.0') return props;
  final path = context.dataContext.resolvePath(binding.path);
  final model = context.surface.dataModel;
  final owners = draftOwners(context.dataContext);
  DraftBinding capture([Set<String>? maps]) => draftBinding(
    model,
    node.dataPath,
    path,
    owners: owners,
    collections: maps,
  );
  var active = capture();
  late void Function() stopWatching;
  // A replacement can reuse both the row ID and the displayed value.
  // Observe each accepted patch until this binding is rendered again.
  var stale = false;
  var writing = false;
  if (previous == null) node.addCleanup(() => _bindingWatches[node]?.call());
  void observe() {
    stopWatching = watchDraftBinding(context.surface, path, active, owners, (
      invalidated,
    ) {
      if (invalidated) stale = true;
    }, isWriting: () => writing);
    _bindingWatches[node] = stopWatching;
  }

  observe();
  var version = draftVersion(model);
  var expected = binding.value;
  final choice = node.type == 'ChoicePicker'
      ? ChoiceRule(props.list('options'), props.string('variant'))
      : null;
  final single = choice != null && !choice.multiple;
  final display = single && expected is List && expected.length > 1
      ? const <String>[]
      : expected;
  return ComponentProps({
    ...props,
    'value': core.WritableBinding<Object?>(display, (value) {
      // A platform edit can arrive after a patch but before the next frame.
      if (stale ||
          node.disposed ||
          context.surface.isDisposed ||
          _bindingWatches[node] != stopWatching) {
        return;
      }
      if (draftVersion(model) != version) {
        final target = context.surface.componentsModel
            .get(node.componentId)
            ?.properties['value'];
        if (target is! Map ||
            target['@path'] != binding.path ||
            !sameValue(model.get(path), expected) ||
            !sameDraftRows(active.rows, capture(active.maps).rows)) {
          return;
        }
      }
      try {
        // The catalog toggles from the original list, including options
        // removed by an update. Keep only choices still shown in this row.
        if (choice != null && value is List) {
          final current = context.surface.componentsModel
              .get(node.componentId)
              ?.properties;
          if (current == null ||
              !choice.matches(
                ChoiceRule(
                  context.dataContext.resolveDynamicValue(current['options']),
                  current['variant'],
                ),
              )) {
            return;
          }
          value = value.where(choice.values.contains).toList();
          if (!choice.accepts(value)) return;
        }
        final beforeWrite = draftVersion(model);
        writing = true;
        onEdit(node, path, value);
        // More than one keystroke can belong to the same frame.
        version = draftVersion(model);
        if (version != beforeWrite &&
            !stale &&
            !node.disposed &&
            _bindingWatches[node] == stopWatching) {
          // The accepted value may have changed the writer's own row.
          // Observe subsequent patches from that row's new identity.
          expected = model.get(path);
          active = capture(active.maps);
          stopWatching();
          observe();
        }
      } on FormatException catch (error) {
        // Use the same error path as a rejected DataModel.set.
        throw core.A2uiDataError(error.message, path: path);
      } finally {
        writing = false;
      }
    }, binding.path),
  });
}

// Direct changes to the model bypass form bindings. Check the graph once
// per change, shared across rows.
final _expansions = Expando<core.ReadonlySignal<bool>>();

bool _canExpand(core.SurfaceModel surface) {
  final valid = _expansions[surface] ??= core.computed(() {
    surface.dataModel.watch<Object?>('/').value;
    try {
      validateExpansion(surface);
      return true;
    } on FormatException {
      return false;
    }
  });
  return valid.value;
}

List<LayoutNode> layoutChildren(LayoutNode parent, ComponentProps props) {
  final context = parent.context!;
  final template = context.componentModel.properties['children'];
  _templateIds[context.dataContext] = template is Map
      ? parent.componentId
      : null;
  if (template is! Map) {
    _instances[parent]?.clear();
    return props.children('children');
  }
  final path = context.dataContext.resolvePath(template['path'] as String);
  final rows = context.dataContext.dataModel.watch<Object?>(path).value;
  if ((rows is Map || context.surface.protocolVersion == '1.0') &&
      !_canExpand(context.surface)) {
    _instances[parent]?.clear();
    return const [];
  }
  if (rows is! Map) {
    _instances[parent]?.clear();
    return props.children('children');
  }
  final children = _instances[parent] ??= _Children(parent);
  children.begin();
  final result = <LayoutNode>[];
  final base = path == '/' ? '' : path;
  for (final segment in mapTemplateSegments(rows)) {
    final child = children.get(
      template['componentId'] as String,
      '$base/$segment',
      index: result.length,
    );
    if (child != null) result.add(child);
  }
  children.end();
  return result;
}

class _Children {
  _Children(this.parent) {
    final model = parent.context!.surface.componentsModel;
    final added = model.onCreated.subscribe((_) {
      revision.value++;
    });
    final deleted = model.onDeleted.subscribe((_) {
      revision.value++;
    });
    parent.addCleanup(() {
      added.unsubscribe();
      deleted.unsubscribe();
      clear();
    });
  }
  final LayoutNode parent;
  final revision = core.signal(0);
  final _active = <String, _Item>{};
  final _seen = <String>{};
  final _counts = <String, int>{};
  void begin() {
    revision.value;
    _counts.clear();
    _seen.clear();
  }

  _Item? get(String id, String path, {int? index}) {
    final context = parent.context!;
    final component = context.surface.componentsModel.get(id);
    if (component == null) return null;
    final impl = context.surface.defaultCatalog?.components[component.type];
    if (impl is! ComponentImplementation) return null;
    final base = '${id.length}:$id:$path';
    final occurrence = _counts.update(base, (n) => n + 1, ifAbsent: () => 0);
    index ??= context.dataContext.index;
    // Keep the element when an earlier row disappears. Core's DataContext
    // has an immutable index, so renew only its bindings when it moves.
    final key = '$base:$occurrence';
    _seen.add(key);
    final old = _active[key];
    if (identical(old?.context.componentModel, component) &&
        old?.context.dataContext.index == index) {
      return old;
    }
    old?.dispose();
    return _active[key] = _Item(
      key,
      impl,
      core.ComponentContext(
        context.surface,
        component,
        basePath: path,
        index: index,
        parentDataContext: context.dataContext,
      ),
    );
  }

  void end() {
    _active.removeWhere((key, item) {
      if (_seen.contains(key)) return false;
      item.dispose();
      return true;
    });
  }

  void clear() {
    _seen.clear();
    end();
  }
}

class _Item implements LayoutNode {
  _Item(this.instanceId, this.impl, this.context) {
    final binder = core.GenericBinder(
      context,
      context.surface.defaultCatalog!.resolvedComponentSchema(type)!,
    );
    addCleanup(binder.dispose);
    final children = _Children(this);
    props = core.computed(() {
      final values = Map<String, Object?>.of(binder.resolvedProps.value);
      children.begin();
      for (final field in ['child', 'trigger', 'content']) {
        if (values[field] case final String id) {
          values[field] = children.get(id, dataPath);
        }
      }
      if (values['tabs'] case final List tabs) {
        values['tabs'] = [
          for (final tab in tabs)
            <String, dynamic>{
              ...tab as Map<String, dynamic>,
              'child': children.get(tab['child'] as String, dataPath),
            },
        ];
      }
      if (values['children'] case final List entries) {
        values['children'] = [
          for (final entry in entries)
            if (entry is core.ChildNode)
              children.get(entry.id, entry.basePath, index: entry.index)
            else if (entry is String)
              children.get(entry, dataPath),
        ];
      }
      children.end();
      return values;
    });
  }
  @override
  final String instanceId;
  @override
  final ComponentImplementation impl;
  @override
  final core.ComponentContext context;
  @override
  String get componentId => context.componentModel.id;
  @override
  String get type => impl.name;
  @override
  String get dataPath => context.dataContext.path;
  @override
  core.NodeState get state => core.NodeState.resolved;
  @override
  bool get isPlaceholder => false;
  @override
  bool disposed = false;
  @override
  late final core.ReadonlySignal<core.NodeProps> props;
  @override
  late final metadata = core.signal(context.componentModel.metadata);
  @override
  final core.EventNotifier<void> onDestroyed = core.EventNotifier<void>();
  final _cleanup = <void Function()>[];
  @override
  void addCleanup(void Function() cleanup) => _cleanup.add(cleanup);
  @override
  Map<String, dynamic> toJson() => {
    'id': componentId,
    'component': type,
    'path': dataPath,
  };
  void dispose() {
    if (disposed) return;
    disposed = true;
    onDestroyed.emit(null);
    onDestroyed.dispose();
    for (final cleanup in _cleanup) {
      cleanup();
    }
  }
}
