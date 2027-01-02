import 'dart:ffi';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:omochi_mobile/src/native/desktop_player.dart';

/// Supply a 3-second WAV and WebM with audio for desktop release checks.
void main() {
  final library = Platform.environment['OMOCHI_RENDERER_LIBRARY'];
  for (final video in [false, true]) {
    final source =
        Platform.environment[video ? 'OMOCHI_TEST_WEBM' : 'OMOCHI_TEST_WAV'];
    test(
      'desktop ${video ? "video" : "audio"} decodes, pauses and resumes',
      () async {
        final player = DesktopPlayer(
          File(source!).readAsBytesSync(),
          video,
          library: DynamicLibrary.open(library!),
        );
        addTearDown(player.dispose);
        Future<void> waitUntil(bool Function() ready) async {
          final deadline = DateTime.now().add(const Duration(seconds: 8));
          while (!ready()) {
            expect(player.failed, isFalse);
            expect(
              DateTime.now().isBefore(deadline),
              isTrue,
              reason: 'Playback timed out',
            );
            await Future<void>.delayed(const Duration(milliseconds: 30));
          }
        }

        player.paused = false;
        await waitUntil(() => player.position > 0.1);
        if (video) {
          await waitUntil(
            () => player.frame()?.pixels.any((c) => c > 0 && c < 255) ?? false,
          );
        }
        player.paused = true;
        await waitUntil(() => player.paused);
        final stopped = player.position;
        await Future<void>.delayed(const Duration(milliseconds: 180));
        expect(player.position, closeTo(stopped, 0.06));
        player.paused = false;
        await waitUntil(() => player.position > stopped + 0.1);
      },
      skip: source == null || library == null
          ? 'Requires desktop decoder and media fixtures'
          : false,
    );
  }
}
