import 'package:flutter/material.dart';
import 'package:flutter/scheduler.dart';
import 'package:a2ui_flutter/a2ui_flutter.dart';
// a2ui_flutter 0.7 exposes the lookup but not the scope needed by a new route.
// ignore: implementation_imports
import 'package:a2ui_flutter/src/surface_scope.dart';

import 'surface_interaction.dart';

/// One registry per renderer; each token belongs to one Surface generation.
class NativeModalRegistry {
  final _surfaces = <String, _SurfaceModals>{};

  void create(String id) {
    remove(id);
    _surfaces[id] = _SurfaceModals();
  }

  void remove(String id) => _surfaces.remove(id)?.invalidate();

  void clear() {
    final owners = _surfaces.values.toList();
    _surfaces.clear();
    for (final owner in owners) {
      owner.invalidate();
    }
  }

  ComponentWidgetBuilder get builder => (context, node, props, buildChild) {
    final owner = _surfaces[node.context!.surface.id];
    Widget child(String name) {
      final target = props.child(name);
      return target == null ? const SizedBox.shrink() : buildChild(target);
    }

    return _NativeModal(
      key: ObjectKey(owner),
      owner: owner,
      item: child,
      interact: SurfaceInteraction.canInteract(context),
    );
  };
}

class _SurfaceModals {
  bool valid = true;
  final routes = <ModalBottomSheetRoute<void>>{};

  void invalidate() {
    valid = false; // Expire callbacks before scheduling Navigator mutations.
    final closing = routes.toList();
    routes.clear();
    for (final route in closing) {
      _removeRoute(route);
    }
  }
}

void _removeRoute(ModalBottomSheetRoute<void> route) {
  // dispose can run while Navigator is locked or the widget tree is building.
  // Always defer: even SchedulerPhase.idle can occur in Navigator callbacks.
  WidgetsBinding.instance.addPostFrameCallback((_) {
    final navigator = route.navigator;
    if (navigator != null && navigator.mounted && route.isActive) {
      navigator.removeRoute(route);
    }
  });
  SchedulerBinding.instance.ensureVisualUpdate();
}

class _NativeModal extends StatefulWidget {
  const _NativeModal({
    super.key,
    required this.owner,
    required this.item,
    required this.interact,
  });
  final bool interact;
  final _SurfaceModals? owner;
  final Widget Function(String) item;

  @override
  State<_NativeModal> createState() => _NativeModalState();
}

class _NativeModalState extends State<_NativeModal> {
  ModalBottomSheetRoute<void>? _route;
  final _definition = ValueNotifier<int>(0);
  bool _refreshScheduled = false;

  @override
  void didUpdateWidget(covariant _NativeModal oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (_refreshScheduled) return;
    _refreshScheduled = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _refreshScheduled = false;
      if (mounted) _definition.value++;
    });
  }

  @override
  void dispose() {
    final route = _route;
    if (route != null) {
      widget.owner?.routes.remove(route);
      _removeRoute(route);
    }
    _definition.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final item = widget.item;
    final surface = A2uiSurface.of(context);

    final owner = widget.owner;
    return ElevatedButton(
      onPressed: () {
        if (!mounted ||
            owner == null ||
            !owner.valid ||
            !identical(owner, widget.owner) ||
            _route != null) {
          return;
        }
        final navigator = Navigator.of(context);
        final localizations = MaterialLocalizations.of(context);
        final route = ModalBottomSheetRoute<void>(
          isScrollControlled: true,
          useSafeArea: true,
          capturedThemes: InheritedTheme.capture(
            from: context,
            to: navigator.context,
          ),
          barrierLabel: localizations.scrimLabel,
          modalBarrierColor: Theme.of(context)
              .bottomSheetTheme
              .modalBarrierColor,
          builder: (context) {
            if (!mounted || !owner.valid) return const SizedBox.shrink();
            return ListenableBuilder(
              listenable: _definition,
              builder: (context, _) {
                // The route outlives builds of its trigger. Always use the latest
                // Surface definition, including its buildChild closure.
                if (!mounted || !owner.valid) return const SizedBox.shrink();
                final current = widget.item;

                return Padding(
                  padding: EdgeInsets.only(
                    bottom: MediaQuery.viewInsetsOf(context).bottom,
                  ),
                  child: SurfaceScope(
                    surface: surface,
                    // A route inherits neither the source surface nor its
                    // interaction permission from the modal's trigger.
                    child: SurfaceInteraction(
                      interact: widget.interact,
                      child: SafeArea(child: current('content')),
                    ),
                  ),
                );
              },
            );
          },
        );
        _route = route;
        owner.routes.add(route);
        navigator.push(route).whenComplete(() {
          owner.routes.remove(route);
          if (identical(_route, route)) _route = null;
        });
      },
      child: item('trigger'),
    );
  }
}
