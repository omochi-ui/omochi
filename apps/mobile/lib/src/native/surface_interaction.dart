import 'package:flutter/widgets.dart';

/// The share's interaction permission applies to application controls.
/// Media playback is local and authorized by its own scoped resource handle.
class SurfaceInteraction extends InheritedWidget {
  const SurfaceInteraction({
    super.key,
    required this.interact,
    required super.child,
  });

  final bool interact;

  @override
  bool updateShouldNotify(SurfaceInteraction oldWidget) =>
      interact != oldWidget.interact;

  static Widget guard(BuildContext context, Widget child) {
    final scope = context
        .dependOnInheritedWidgetOfExactType<SurfaceInteraction>();
    if (scope?.interact != false) return child;
    return ExcludeFocus(child: IgnorePointer(child: child));
  }
}
