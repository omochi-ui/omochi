import 'package:material_ui/material_ui.dart' as modern;

import 'dart:async';
import 'dart:convert';
import 'dart:ui' as ui;

import 'package:flutter/rendering.dart' show RenderAbstractViewport;

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';

import 'package:a2ui_flutter/basic_catalog.dart' as current;
import 'package:a2ui_flutter/v0_9/basic_catalog.dart' as legacy;

import '../messages.dart';
import 'button.dart';
import 'catalog_actions.dart';
import 'client_api.dart';
import 'column.dart';
import 'date_time.dart';
import 'desktop_media.dart';
import 'image_budget.dart';
import 'map_template.dart';
import 'modal.dart';
import 'platform_media.dart';
import 'row.dart';
import 'slider.dart';
import 'surface_interaction.dart';

List<CatalogImplementation> nativeCatalogs(
  GatewayImageRequest Function(String, String) read, {
  required core.ReadonlySignal<String> language,
  required LinkLauncher launchLink,
  required bool Function() useHub,
  required NativeModalRegistry modals,
  required FormEdit onEdit,
  required FormRead canRead,
  required bool Function(String) canPlay,
  required GatewayImageRequest Function(String, String) media,
}) {
  final clipNumbers = Expando<int>();
  var nextClip = 1;

  CatalogImplementation adapt(CatalogImplementation base, bool v1) {
    final overrides = <String, ComponentWidgetBuilder>{
      'Button': nativeButton(base, canRead),
      'Column': nativeColumn,
      'Row': nativeRow,
      'Modal': modals.builder,
      if (v1)
        'List': (context, node, data, buildChild) {
          final style =
              node.context!.componentModel.extensions?['omochiListStyle'];
          final children = layoutChildren(node, data);
          if (style != 'ordered' && style != 'unordered') {
            return base.components['List']!.builder(
              context,
              node,
              ComponentProps({...data, 'children': children}),
              buildChild,
            );
          }
          final horizontal = data.string('direction') == 'horizontal';
          final axis = horizontal ? Axis.horizontal : Axis.vertical;
          return LayoutBuilder(
            builder: (context, constraints) {
              final crossBounded = horizontal
                  ? constraints.hasBoundedHeight
                  : constraints.hasBoundedWidth;
              final align = switch (data.string('align')) {
                'start' => CrossAxisAlignment.start,
                'center' => CrossAxisAlignment.center,
                'end' => CrossAxisAlignment.end,
                _ =>
                  crossBounded
                      ? CrossAxisAlignment.stretch
                      : CrossAxisAlignment.start,
              };
              return SingleChildScrollView(
                primary: false,
                scrollDirection: axis,
                child: Flex(
                  direction: axis,
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: align,
                  children: [
                    for (final (index, child) in children.indexed)
                      Row(
                        key: NodeKey(child.instanceId),
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Text(style == 'ordered' ? '${index + 1}. ' : '• '),
                          Flexible(child: buildChild(child)),
                        ],
                      ),
                  ],
                ),
              );
            },
          );
        },
      'Text': (context, node, data, buildChild) {
        final surface = node.context!.surface.id;
        final text = data.string('text') ?? '';
        final heading =
            node.context!.componentModel.extensions?['omochiHeading'];
        final markdown =
            node.context!.componentModel.extensions?['omochiMarkdown'];
        final renderMarkdown =
            !v1 ||
            markdown == true ||
            (markdown != false &&
                RegExp(r'!\[[^\]]*\]\([^)]+\)').hasMatch(text));
        final variant = heading ?? data.string('variant');
        final theme = Theme.of(context);
        final style = switch (variant) {
          'h1' => theme.textTheme.headlineLarge,
          'h2' => theme.textTheme.headlineMedium,
          'h3' => theme.textTheme.headlineSmall,
          'h4' => theme.textTheme.titleLarge,
          'h5' => theme.textTheme.titleMedium,
          'caption' => theme.textTheme.bodySmall,
          _ => DefaultTextStyle.of(context).style,
        };
        final padding = switch (variant) {
          'h1' => 20.0,
          'h2' => 16.0,
          'h3' => 12.0,
          'h4' => 8.0,
          'h5' => 4.0,
          _ => 0.0,
        };
        return Semantics(
          header: heading != null,
          child: Padding(
            padding: EdgeInsets.symmetric(vertical: padding),
            child: !renderMarkdown
                ? Text(text, style: style)
                : MarkdownBody(
                    data: text,
                    onTapLink: (_, href, _) async {
                      if (href == null ||
                          node.disposed ||
                          !context.mounted ||
                          node.context!.surface.isDisposed) {
                        return;
                      }
                      try {
                        await openWebLink(Uri.parse(href), launchLink);
                      } catch (_) {
                        if (context.mounted) {
                          ScaffoldMessenger.maybeOf(context)?.showSnackBar(
                            SnackBar(
                              content: Text(
                                messagesFor(context).linkUnavailable,
                              ),
                            ),
                          );
                        }
                      }
                    },
                    styleSheet: MarkdownStyleSheet.fromTheme(theme)
                        .copyWith(p: style),
                    imageBuilder: (uri, title, alt) => _ResourceImage(
                      key: ValueKey('$surface/$uri'),
                      load: () => read(surface, uri.toString()),
                      description:
                          alt ?? title ?? messagesFor(context).appImage,
                      fit: BoxFit.contain,
                    ),
                  ),
          ),
        );
      },
      'Image': (context, node, data, buildChild) {
        final url = data.string('url');
        if (!useHub() && !(url?.startsWith('omochi://resources/') ?? false)) {
          return base.components['Image']!.builder(
            context,
            node,
            data,
            buildChild,
          );
        }
        if (url == null) return const SizedBox.shrink();
        final surface = node.context!.surface.id;
        Widget child = _ResourceImage(
          key: ValueKey('$surface/$url'),
          load: () => read(surface, url),
          fit:
              BoxFit.values.where((f) => f.name == data['fit']).firstOrNull ??
              BoxFit.contain,
        );
        if (data['variant'] == 'avatar') {
          child = ClipOval(child: child);
        }
        if (data['variant'] == 'header') {
          child = SizedBox(width: double.infinity, child: child);
        } else {
          final size = switch (data['variant']) {
            'icon' || 'avatar' => 32.0,
            'smallFeature' => 50.0,
            'largeFeature' => 400.0,
            _ => 150.0,
          };
          child = SizedBox(width: size, height: size, child: child);
        }

        final label = data.string('description');
        return Semantics(
          label: label == null || label.isEmpty
              ? messagesFor(context).appImage
              : label,
          image: true,
          child: child,
        );
      },
    };
    return base.copyWith(
      components: [
        for (final component in base.components.values)
          ComponentImplementation(
            name: component.name,
            schema: component.schema,
            allowedParents: component.allowedParents,
            allowedChildren: component.allowedChildren,
            builder: (context, node, props, buildChild) {
              // Convert display properties only. Preserve writable bindings
              // and the original JSON values consumed by Actions.
              if (v1) {
                for (final key in const [
                  'text',
                  'label',
                  'description',
                  'placeholder',
                ]) {
                  final value = props.value(key);
                  if (value is List || value is Map) {
                    props = ComponentProps({...props, key: jsonEncode(value)});
                  }
                }
              }
              Widget? poster;
              if (component.name == 'Video' && useHub()) {
                final uri = props.string('posterUrl');
                // The built-in player passes posterUrl directly to Image.network.
                props = ComponentProps({...props}..remove('posterUrl'));
                if (uri != null && uri.isNotEmpty) {
                  final surface = node.context!.surface;
                  poster = ConstrainedBox(
                    constraints: const BoxConstraints(
                      maxHeight: 240,
                      maxWidth: 360,
                    ),
                    child: SurfaceInteraction.guard(
                      context,
                      _ResourceImage(
                        key: ValueKey((surface, uri)),
                        load: () => read(surface.id, uri),
                        fit: BoxFit.contain,
                      ),
                    ),
                  );
                }
              }
              if (component.name == 'Video' ||
                  component.name == 'AudioPlayer') {
                final uri = props.string('url') ?? '';
                final surface = node.context!.surface;
                final video = component.name == 'Video';
                final key = ValueKey((surface, node.instanceId, uri, video));
                final load = canPlay(surface.id)
                    ? () => media(surface.id, uri)
                    : null;
                final description = props.string('description');
                final label =
                    description != null && description.trim().isNotEmpty
                    ? description
                    : '#${clipNumbers[node] ??= nextClip++}';
                if (defaultTargetPlatform == TargetPlatform.linux ||
                    defaultTargetPlatform == TargetPlatform.windows) {
                  return DesktopMedia(
                    key: key,
                    video: video,
                    poster: poster,
                    description: label,
                    load: load,
                  );
                }
                if (useHub()) {
                  return PlatformMedia(
                    key: key,
                    description: label,
                    video: video,
                    poster: poster,
                    load: load,
                  );
                }
              }
              props = guardFormBinding(node, props, onEdit);
              final input = !v1
                  ? null
                  : switch (component.name) {
                      'DateTimeInput' => WallTimeInput(props, node),
                      'Slider' => outOfRangeSlider(context, props, node),
                      _ => null,
                    };
              final custom = overrides[component.name];
              final body = custom != null
                  ? custom(context, node, props, buildChild)
                  : Localizations.override(
                      context: context,
                      delegates: const [
                        modern.GlobalMaterialLocalizations.delegate,
                      ],
                      child: modern.Material(
                        type: modern.MaterialType.transparency,
                        child:
                            input ??
                            component.builder(context, node, props, buildChild),
                      ),
                    );
              // Guard each child of a layout independently so a player can
              // receive input without enabling adjacent forms or actions.
              final layout = const {
                'Column',
                'Row',
                'List',
                'Card',
                'Tabs',
                'Modal',
              }.contains(component.name);
              return KeyedSubtree(
                key: ValueKey(node.componentId),
                child: layout ? body : SurfaceInteraction.guard(context, body),
              );
            },
          ),
      ],
    );
  }

  final base = current.basicCatalog(
    locale: language.value,
    openUrl: (uri) => openWebLink(uri, launchLink),
  );
  final dates = {language.value: base.functions['formatDate']!};
  final localized = base.copyWith(
    functions: [
      for (final f in base.functions.values)
        if (f.name == 'formatDate')
          LocalDateFunction(
            f,
            language,
            (locale) => dates.putIfAbsent(
              locale,
              () =>
                  current.basicCatalog(locale: locale).functions['formatDate']!,
            ),
          )
        else
          f,
    ],
  );
  return [
    adapt(legacy.basicCatalog(locale: language.value), false),
    adapt(localized, true),
  ];
}

class _ResourceImage extends StatefulWidget {
  const _ResourceImage({
    super.key,
    required this.load,
    this.description,
    required this.fit,
  });
  final GatewayImageRequest Function() load;
  final String? description;
  final BoxFit fit;
  @override
  State<_ResourceImage> createState() => _ResourceImageState();
}

class _ResourceImageState extends State<_ResourceImage> {
  GatewayImageRequest? _request;
  NativeDecodedImage? _image;
  int _generation = 0;
  Timer? _frame;
  bool _enabled = false;
  bool _decoding = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _enabled =
        TickerMode.valuesOf(context).enabled &&
        !MediaQuery.disableAnimationsOf(context);
    _schedule();
  }

  bool _visible() {
    final state = WidgetsBinding.instance.lifecycleState;
    if (state != null && state != AppLifecycleState.resumed) return false;
    final box = context.findRenderObject();
    if (box is! RenderBox ||
        !box.attached ||
        !box.hasSize ||
        box.size.isEmpty) {
      return false;
    }
    for (
      var ancestor = box.parent;
      ancestor != null;
      ancestor = ancestor.parent
    ) {
      if (ancestor is RenderAbstractViewport) {
        final bounds = MatrixUtils.transformRect(
          box.getTransformTo(ancestor),
          box.paintBounds,
        );
        if (!bounds.overlaps(ancestor.paintBounds)) return false;
      }
    }
    return true;
  }

  void _schedule({bool offscreen = false}) {
    _frame?.cancel();
    final image = _image;
    if (!_enabled || _decoding || image == null || !image.animated) return;
    final delay = offscreen ? const Duration(milliseconds: 250) : image.delay;
    _frame = Timer(
      delay.inMilliseconds < 20 ? const Duration(milliseconds: 20) : delay,
      () async {
        if (!mounted || !_enabled || !identical(_image, image)) return;
        if (!_visible()) {
          _schedule(offscreen: true);
          return;
        }
        _decoding = true;
        await image.advance();
        _decoding = false;
        if (!mounted || !identical(_image, image)) return;
        setState(() {});
        _schedule();
      },
    );
  }

  late Future<NativeDecodedImage> _future = _load();
  Future<NativeDecodedImage> _load() async {
    final generation = ++_generation;
    _request?.cancel();
    _image?.dispose();
    _image = null;
    final budget = NativeImageBudget.shared;
    final finishLoad = budget.acquireLoad();
    ui.ImmutableBuffer? buffer;
    ui.ImageDescriptor? descriptor;
    ui.Codec? codec;
    void Function()? releasePixels;
    try {
      final request = widget.load();
      _request = request;
      final bytes = await request.bytes.whenComplete(() {
        // Completed futures retain their byte buffers.
        if (identical(_request, request)) _request = null;
      });
      if (!mounted || generation != _generation) {
        throw StateError('Image request cancelled');
      }
      if (bytes.length > NativeImageBudget.maxEncodedBytes) {
        throw StateError('Image exceeds capacity');
      }
      buffer = await ui.ImmutableBuffer.fromUint8List(bytes);
      descriptor = await ui.ImageDescriptor.encoded(buffer);
      releasePixels = budget.reservePixels(descriptor.width, descriptor.height);
      codec = await descriptor.instantiateCodec();
      final frame = await codec.getNextFrame();
      final result = NativeDecodedImage(frame.image, releasePixels);
      releasePixels = null;
      if (!mounted || generation != _generation) {
        result.dispose();
        throw StateError('Image request cancelled');
      }
      if (codec.frameCount > 1) {
        try {
          final extra = budget.reserveAnimation(
            bytes.length,
            descriptor.width,
            descriptor.height,
          );
          result.animate(codec, frame.duration, extra);
          codec = null;
        } on StateError {
          // The static frame is still useful when a second frame cannot fit.
        }
      }
      _image = result;
      _schedule();
      return result;
    } finally {
      codec?.dispose();
      descriptor?.dispose();
      buffer?.dispose();
      releasePixels?.call();
      finishLoad();
    }
  }

  @override
  void dispose() {
    _generation++;
    _frame?.cancel();
    _request?.cancel();
    _image?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => FutureBuilder<NativeDecodedImage>(
    future: _future,
    builder: (context, snapshot) {
      if (snapshot.connectionState == ConnectionState.done &&
          snapshot.hasError) {
        return TextButton.icon(
          onPressed: () {
            final retry = _load();
            setState(() {
              _future = retry;
            });
          },
          icon: const Icon(Icons.broken_image_outlined),
          label: Text(messagesFor(context).retryImage),
        );
      }
      if (snapshot.connectionState != ConnectionState.done ||
          !snapshot.hasData) {
        return const SizedBox(
          height: 80,
          child: Center(child: CircularProgressIndicator()),
        );
      }
      final child = RawImage(image: snapshot.data!.image, fit: widget.fit);
      if (widget.description == null) return child;
      return Semantics(label: widget.description, image: true, child: child);
    },
  );
}
