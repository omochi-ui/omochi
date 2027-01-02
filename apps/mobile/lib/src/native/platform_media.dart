import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:path_provider/path_provider.dart';
import 'package:video_player/video_player.dart';

import '../messages.dart';
import 'client_api.dart';

// Sniff common clip containers. Never use an untrusted path or hand a
// text playlist with external URLs to the platform player.
String? clipExtension(List<int> bytes) {
  final header = String.fromCharCodes(bytes.take(12));
  if (header.length >= 12 &&
      header.startsWith('RIFF') &&
      header.startsWith('WAVE', 8)) {
    return 'wav';
  }
  if (header.length >= 12 && header.startsWith('ftyp', 4)) {
    return header.startsWith('M4A ', 8) ? 'm4a' : 'mp4';
  }
  if (header.startsWith('\x1a\x45\xdf\xa3')) return 'webm';
  if (header.startsWith('OggS')) return 'ogg';
  if (header.startsWith('fLaC')) return 'flac';
  if (header.startsWith('ID3')) return 'mp3';
  if (bytes.length >= 2 && bytes[0] == 0xff && bytes[1] & 0xe0 == 0xe0) {
    return bytes[1] & 0x06 == 0 ? 'aac' : 'mp3';
  }
  return null;
}

/// Android, iOS and macOS players take a file, never a service-provided URL.
/// Use the app's temporary directory and remove this clip with its controller.
class PlatformMedia extends StatefulWidget {
  const PlatformMedia({
    required super.key,
    required this.video,
    required this.description,
    required this.load,
    this.poster,
  });
  final bool video;
  final String description;
  final GatewayImageRequest Function()? load;
  final Widget? poster;
  @override
  State<PlatformMedia> createState() => _PlatformMediaState();
}

enum _Failure { load, playback }

class _PlatformMediaState extends State<PlatformMedia>
    with WidgetsBindingObserver {
  GatewayImageRequest? _request;
  Completer<void>? _cancelPreparation;
  VideoPlayerController? _player;
  Directory? _folder;
  _Failure? _failure;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  Future<void> _release(
    VideoPlayerController? player,
    Directory? folder,
  ) async {
    try {
      await player?.dispose().timeout(const Duration(seconds: 3));
    } catch (_) {
      debugPrint('Could not release media controller');
    } finally {
      try {
        if (folder != null && await folder.exists()) {
          await folder.delete(recursive: true);
        }
      } on FileSystemException {
        debugPrint('Could not remove cached media');
      }
    }
  }

  void _close() {
    _cancelPreparation?.complete();
    _cancelPreparation = null;
    _request?.cancel();
    _request = null;
    _player?.removeListener(_checkPlayback);
    unawaited(_release(_player, _folder));
    _player = null;
    _folder = null;
  }

  void _checkPlayback() {
    final player = _player;
    if (player != null && player.value.hasError) _playbackFailed(player);
  }

  // video_player 2.14 installs its position timer *after* the platform
  // responds to play(), even if dispose() ran in the meantime. Keep the
  // guard local to this invocation so a late reply cannot restart polling.
  Future<void> _startPlayback(VideoPlayerController player) => runZoned(
    player.play,
    zoneSpecification: ZoneSpecification(
      createPeriodicTimer: (self, parent, zone, duration, callback) {
        final timer = parent.createPeriodicTimer(zone, duration, callback);
        if (!identical(_player, player)) timer.cancel();
        return timer;
      },
    ),
  );

  Future<void> _togglePlayback(VideoPlayerController player) async {
    if (!identical(player, _player)) return;
    try {
      await (player.value.isPlaying ? player.pause() : _startPlayback(player));
    } catch (_) {
      // Some backends reject the command without sending an error event.
      _playbackFailed(player);
    }
  }

  void _playbackFailed(VideoPlayerController player) {
    if (!mounted || !identical(player, _player)) return;
    setState(() {
      _close();
      _failure = _Failure.playback;
    });
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _close();
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.paused ||
        state == AppLifecycleState.detached) {
      setState(_close);
    }
  }

  Future<void> _play() async {
    final load = widget.load;
    if (load == null || _request != null) return;
    Directory? folder;
    GatewayImageRequest? current;
    bool active() => mounted && identical(current, _request);
    try {
      current = load();
      setState(() {
        _request = current;
        _failure = null;
      });
      final bytes = await current.bytes;
      if (!active()) return;
      final suffix = clipExtension(bytes);
      if (suffix == null) throw const FormatException('Unsupported clip');
      final temporary = await getTemporaryDirectory();
      if (!active()) return;
      folder = await temporary.createTemp('omochi-clip-');
      if (!active()) return;
      final file = File('${folder.path}/clip.$suffix');
      await file.writeAsBytes(bytes);
      if (!active()) return;
      // Transfer ownership before awaiting the backend. A paused app or
      // unmounted widget must be able to release a player even when no
      // initialization event or first play response ever arrives.
      final player = VideoPlayerController.file(file);
      _player = player;
      _folder = folder;
      folder = null;
      final cancel = _cancelPreparation = Completer<void>();
      Future<void> prepare(Future<void> operation) =>
          Future.any([operation, cancel.future])
              .timeout(const Duration(seconds: 15));
      await prepare(player.initialize());
      if (!active()) return;
      await prepare(_startPlayback(player));
      if (!active()) return;
      player.addListener(_checkPlayback);
      setState(() {
        _cancelPreparation = null;
        _request = null;
      });
      // An error event can also have arrived while play() was pending.
      _checkPlayback();
    } catch (_) {
      if (active()) {
        setState(() {
          _close();
          _failure = _Failure.load;
        });
      }
    } finally {
      if (folder != null) await _release(null, folder);
    }
  }

  @override
  Widget build(BuildContext context) {
    final l = messagesFor(context);
    return LimitedBox(
      maxWidth: 300,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(widget.video ? l.mediaVideo : l.mediaAudio),
          Text(widget.description),
          Flexible(child: _controls(context)),
        ],
      ),
    );
  }

  Widget _controls(BuildContext context) {
    final l = messagesFor(context);
    final player = _player;
    if (player == null || _request != null) {
      return Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (_request != null)
            const CircularProgressIndicator()
          else ...[
            if (widget.poster != null) Flexible(child: widget.poster!),
            if (widget.load == null) Text(l.mediaConnectionUnsupported),
            if (_failure case final failure?)
              Text(
                failure == _Failure.load ? l.mediaFailed : l.mediaUnsupported,
              ),
            IconButton(
              tooltip: l.mediaPlay,
              onPressed: widget.load == null ? null : _play,
              icon: const Icon(Icons.play_arrow),
            ),
          ],
        ],
      );
    }
    return ValueListenableBuilder(
      valueListenable: player,
      builder: (context, value, _) => Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (widget.video)
            Flexible(
              child: AspectRatio(
                aspectRatio: value.aspectRatio,
                child: VideoPlayer(player),
              ),
            ),
          Row(
            children: [
              IconButton(
                onPressed: () => _togglePlayback(player),
                tooltip: value.isPlaying ? l.mediaPause : l.mediaResume,
                icon: Icon(value.isPlaying ? Icons.pause : Icons.play_arrow),
              ),
              Expanded(
                child: VideoProgressIndicator(player, allowScrubbing: true),
              ),
            ],
          ),
        ],
      ),
    );
  }
}
