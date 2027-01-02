import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';

import '../messages.dart';
import 'client_api.dart';
import 'desktop_player.dart';

/// Scoped playback begins only after a user gesture and ends with this
/// component (including a URL or Surface-generation change).
class DesktopMedia extends StatefulWidget {
  const DesktopMedia({
    required super.key,
    required this.video,
    this.poster,
    required this.description,
    required this.load,
  });
  final bool video;
  final Widget? poster;
  final String? description;
  final GatewayImageRequest Function()? load;

  @override
  State<DesktopMedia> createState() => _DesktopMediaState();
}

enum _Failure { transfer, format, backend }

class _DesktopMediaState extends State<DesktopMedia>
    with WidgetsBindingObserver {
  GatewayImageRequest? _request;
  DesktopPlayer? _player;
  Timer? _timer;
  ui.Image? _image;
  bool _decoding = false;
  bool _paused = true;
  _Failure? _failure;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.paused ||
        state == AppLifecycleState.detached) {
      _close();
      setState(() {});
    }
  }

  void _close() {
    _timer?.cancel();
    _request?.cancel();
    _request = null;
    _player?.dispose();
    _player = null;
    _image?.dispose();
    _image = null;
    _paused = true;
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _close();
    super.dispose();
  }

  void _tick(Timer timer) {
    final player = _player!;
    if (player.failed) {
      _close();
      setState(() => _failure = _Failure.format);
      return;
    }
    final paused = player.paused;
    if (paused != _paused) setState(() => _paused = paused);
    if (!widget.video || _decoding || paused && _image != null) return;
    final frame = player.frame();
    if (frame == null) return;
    _decoding = true;
    ui.decodeImageFromPixels(
      frame.pixels,
      frame.width,
      frame.height,
      ui.PixelFormat.rgba8888,
      (image) {
        _decoding = false;
        if (!mounted || !identical(player, _player)) {
          image.dispose();
          return;
        }
        _image?.dispose();
        setState(() => _image = image);
      },
    );
  }

  Future<void> _toggle() async {
    final player = _player;
    if (player != null) {
      player.paused = !_paused;
      setState(() => _paused = !_paused);
      return;
    }
    GatewayImageRequest? request;
    try {
      final load = widget.load;
      if (load == null) return;
      request = load();
      setState(() {
        _request = request;
        _failure = null;
      });
      final bytes = await request.bytes;
      if (!mounted || !identical(request, _request)) return;
      final next = DesktopPlayer(bytes, widget.video);
      _request = null;
      _player = next;
      next.paused = false;
      _timer = Timer.periodic(
        Duration(milliseconds: widget.video ? 33 : 200),
        _tick,
      );
      setState(() => _paused = false);
    } catch (error) {
      if (!mounted || request != null && !identical(request, _request)) {
        return;
      }
      final missingBackend =
          error is ArgumentError || error is UnsupportedError;
      _close();
      setState(
        () => _failure = missingBackend ? _Failure.backend : _Failure.transfer,
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final l = messagesFor(context);
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        Text(widget.video ? l.mediaVideo : l.mediaAudio),
        if (widget.description case final String label) Text(label),
        if (_player == null && _request == null && widget.poster != null)
          Flexible(child: widget.poster!),
        if (_image case final ui.Image image)
          Flexible(
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxHeight: 360, maxWidth: 640),
              child: RawImage(image: image, fit: BoxFit.contain),
            ),
          ),
        if (_failure case final failure?)
          Text(switch (failure) {
            _Failure.transfer => l.mediaFailed,
            _Failure.format => l.mediaUnsupported,
            _Failure.backend => l.mediaUnavailable,
          }),
        if (widget.load == null) Text(l.mediaConnectionUnsupported),
        if (_request != null)
          const CircularProgressIndicator()
        else
          IconButton(
            tooltip: _player == null
                ? l.mediaPlay
                : _paused
                ? l.mediaResume
                : l.mediaPause,
            icon: Icon(_paused ? Icons.play_arrow : Icons.pause),
            onPressed: widget.load == null ? null : _toggle,
          ),
      ],
    );
  }
}
