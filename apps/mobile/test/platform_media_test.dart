import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:omochi_mobile/src/native/client_api.dart';
import 'package:omochi_mobile/src/native/platform_media.dart';
import 'package:path_provider_platform_interface/path_provider_platform_interface.dart';
import 'package:video_player/video_player.dart';
import 'package:video_player_platform_interface/video_player_platform_interface.dart';

class _Paths extends PathProviderPlatform {
  _Paths(this.directory);
  final Directory directory;

  @override
  Future<String> getTemporaryPath() async => directory.path;
}

class _VideoBackend extends VideoPlayerPlatform {
  final files = <File>[];
  final events = <StreamController<VideoEvent>>[];
  final disposed = <int>[];
  final played = <int>[];
  Completer<void>? pendingPause;
  Completer<void>? pendingPlay;
  bool waitForInitialization = false;
  bool failResume = false;

  @override
  Future<void> init() async {}
  @override
  Future<int> createWithOptions(VideoCreationOptions options) async {
    final id = files.length;
    files.add(File.fromUri(Uri.parse(options.dataSource.uri!)));
    events.add(StreamController<VideoEvent>());
    if (!waitForInitialization) {
      events.last.add(
        VideoEvent(
          eventType: VideoEventType.initialized,
          duration: const Duration(seconds: 5),
          size: const Size(640, 360),
        ),
      );
    }
    return id;
  }

  @override
  Stream<VideoEvent> videoEventsFor(int playerId) => events[playerId].stream;
  @override
  Future<void> dispose(int playerId) async {
    disposed.add(playerId);
    await events[playerId].close();
  }

  @override
  Widget buildViewWithOptions(VideoViewOptions options) =>
      const SizedBox.expand();
  @override
  Future<void> play(int playerId) async {
    played.add(playerId);
    if (playerId == 0) await pendingPlay?.future;
    if (failResume && played.length == 2) throw PlatformException(code: 'play');
  }

  @override
  Future<void> pause(int playerId) async {
    if (playerId == 0) await pendingPause?.future;
  }

  @override
  Future<void> setLooping(int playerId, bool looping) async {}
  @override
  Future<void> setVolume(int playerId, double volume) async {}
  @override
  Future<void> setPlaybackSpeed(int playerId, double speed) async {}
  @override
  Future<Duration> getPosition(int playerId) async => Duration.zero;
}

Future<void> _waitForIO(WidgetTester tester, bool Function() ready) async {
  for (var i = 0; i < 100 && !ready(); i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 10)),
    );
    await tester.pump();
  }
  expect(ready(), isTrue);
}

enum _Failure { event, pause, resume, stalePause }

void main() {
  for (final initializing in [true, false]) {
    for (final pause in [true, false]) {
      testWidgets(
        'release pending ${initializing ? "initialization" : "first play"} on ${pause ? "pause" : "dispose"}',
        (tester) async {
          final directory = Directory.systemTemp.createTempSync(
            'omochi-pending-',
          );
          final paths = PathProviderPlatform.instance;
          final backend = VideoPlayerPlatform.instance;
          final player = _VideoBackend()
            ..waitForInitialization = initializing
            ..pendingPlay = initializing ? null : Completer<void>();
          PathProviderPlatform.instance = _Paths(directory);
          VideoPlayerPlatform.instance = player;
          addTearDown(() {
            PathProviderPlatform.instance = paths;
            VideoPlayerPlatform.instance = backend;
            directory.deleteSync(recursive: true);
          });
          await tester.pumpWidget(
            MaterialApp(
              home: Scaffold(
                body: PlatformMedia(
                  key: const ValueKey('pending'),
                  video: true,
                  description: 'Sample',
                  load: () => GatewayImageRequest(
                    Future.value(Uint8List.fromList('....ftypisom'.codeUnits)),
                    () {},
                  ),
                ),
              ),
            ),
          );
          await tester.tap(find.byTooltip('Play'));
          await _waitForIO(
            tester,
            () => initializing
                ? player.events.isNotEmpty
                : player.played.isNotEmpty,
          );
          expect(player.files.single.existsSync(), isTrue);
          expect(find.byType(CircularProgressIndicator), findsOneWidget);
          if (pause) {
            tester.binding.handleAppLifecycleStateChanged(
              AppLifecycleState.paused,
            );
            await tester.pump();
          } else {
            await tester.pumpWidget(const SizedBox());
          }
          await _waitForIO(tester, () => directory.listSync().isEmpty);
          expect(player.disposed, [0]);
          if (pause) {
            player.pendingPlay?.complete();
          } else {
            player.pendingPlay?.completeError(
              PlatformException(code: 'cancelled'),
            );
          }
          if (pause) {
            tester.binding.handleAppLifecycleStateChanged(
              AppLifecycleState.resumed,
            );
            await tester.pump();
            expect(find.byTooltip('Play'), findsOneWidget);
            expect(
              find.text('This media format is not supported.'),
              findsNothing,
            );
            await tester.pumpWidget(const SizedBox());
          }
          await tester.pump(const Duration(seconds: 16));
          expect(player.disposed, [0]);
        },
        variant: TargetPlatformVariant.only(TargetPlatform.android),
      );
    }
  }
  for (final failure in _Failure.values) {
    _testPlaybackRecovery(failure);
  }
}

void _testPlaybackRecovery(_Failure failure) {
  testWidgets(
    'a playback error ($failure) releases the file and controller and permits another fetch',
    (tester) async {
      final directory = Directory.systemTemp.createTempSync(
        'omochi-media-test-',
      );
      final paths = PathProviderPlatform.instance;
      final backend = VideoPlayerPlatform.instance;
      final player = _VideoBackend();
      PathProviderPlatform.instance = _Paths(directory);
      VideoPlayerPlatform.instance = player;
      addTearDown(() {
        PathProviderPlatform.instance = paths;
        VideoPlayerPlatform.instance = backend;
        directory.deleteSync(recursive: true);
      });
      var requests = 0;
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SizedBox(
              width: 768,
              height: 160,
              child: PlatformMedia(
                key: const ValueKey('clip'),
                description: 'Sample',
                video: true,
                load: () {
                  requests++;
                  final bytes = Uint8List.fromList('....ftypisom'.codeUnits);
                  return GatewayImageRequest(Future.value(bytes), () {});
                },
              ),
            ),
          ),
        ),
      );
      await tester.tap(find.byTooltip('Play'));
      await _waitForIO(
        tester,
        () => find.byTooltip('Pause').evaluate().isNotEmpty,
      );
      expect(requests, 1);
      expect(player.played, [0]);
      expect(player.files.single.existsSync(), isTrue);
      expect(
        tester.getSize(find.byType(VideoPlayer)).height,
        inExclusiveRange(0, 160),
      );
      expect(find.byTooltip('Pause').hitTestable(), findsOneWidget);
      if (failure == _Failure.pause || failure == _Failure.stalePause) {
        player.pendingPause = Completer<void>();
      }
      player.failResume = failure == _Failure.resume;
      await tester.tap(find.byTooltip('Pause'));
      await tester.pump();
      if (failure == _Failure.pause) {
        player.pendingPause!.completeError(PlatformException(code: 'pause'));
      } else if (failure != _Failure.stalePause) {
        await tester.tap(find.byTooltip('Resume'));
        await tester.pump();
        expect(player.played, [0, 0]);
      }
      if (failure == _Failure.event || failure == _Failure.stalePause) {
        player.events.single.addError(
          PlatformException(code: 'decode', message: 'Bad frame'),
        );
      }
      await tester.pump();
      expect(find.byTooltip('Resume'), findsNothing);
      expect(find.byType(VideoProgressIndicator), findsNothing);
      expect(find.text('This media format is not supported.'), findsOneWidget);
      expect(find.byTooltip('Play').hitTestable(), findsOneWidget);
      await _waitForIO(tester, () => !player.files.single.parent.existsSync());
      expect(player.disposed, [0]);

      await tester.tap(find.byTooltip('Play'));
      expect(requests, 2);
      await _waitForIO(
        tester,
        () => find.byTooltip('Pause').evaluate().isNotEmpty,
      );
      if (failure == _Failure.stalePause) {
        player.pendingPause!.completeError(PlatformException(code: 'pause'));
        await tester.pump();
        expect(find.byTooltip('Pause'), findsOneWidget);
        expect(player.disposed, [0]);
      }
      expect(player.played.last, 1);
      expect(find.text('This media format is not supported.'), findsNothing);
      expect(player.files.last.path, isNot(player.files.first.path));
      await tester.pumpWidget(const SizedBox());
      await _waitForIO(tester, () => directory.listSync().isEmpty);
      expect(player.disposed, [0, 1]);
    },
    variant: TargetPlatformVariant(const {
      TargetPlatform.android,
      TargetPlatform.iOS,
      TargetPlatform.macOS,
    }),
  );
}
