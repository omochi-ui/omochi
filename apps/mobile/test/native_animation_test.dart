import 'dart:typed_data';
import 'dart:io';

import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:omochi_mobile/src/native/client_api.dart';
import 'package:omochi_mobile/src/native/image_budget.dart';
import 'package:omochi_mobile/src/native/platform_media.dart';
import 'package:omochi_mobile/src/remote/board_canvas.dart';
import 'package:omochi_mobile/src/remote/board_models.dart';

import 'mobile_rendering_test.dart' show session;
import 'scoped_renderer_test.dart' show TestClient, TestScope;
import 'support/renderer_fixture.dart';

// Two 1x1 GIF frames, red and blue, looping at 10 fps.
Uint8List gif() => Uint8List.fromList([
  ...'GIF89a'.codeUnits,
  1,
  0,
  1,
  0,
  128,
  0,
  0,
  255,
  0,
  0,
  0,
  0,
  255,
  33,
  255,
  11,
  ...'NETSCAPE2.0'.codeUnits,
  3,
  1,
  0,
  0,
  0,
  for (final pixel in [68, 76]) ...[
    33,
    249,
    4,
    0,
    10,
    0,
    0,
    0,
    44,
    0,
    0,
    0,
    0,
    1,
    0,
    1,
    0,
    0,
    2,
    2,
    pixel,
    1,
    0,
  ],
  59,
]);

class _Player extends TestScope implements GatewayMediaSurface {
  _Player() : super('video');
  final clips = <String>[];
  @override
  GatewayImageRequest media(String uri) {
    clips.add(uri);
    return GatewayImageRequest(Future.error(StateError('clip fixture')), () {});
  }
}

Future<void> _wait(WidgetTester tester, bool Function() ready) async {
  for (var i = 0; i < 50 && !ready(); i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 10)),
    );
    await tester.pump();
  }
  expect(ready(), isTrue);
}

void main() {
  test('platform player uses clip bytes and rejects text playlists', () {
    expect(clipExtension('RIFF....WAVE'.codeUnits), 'wav');
    expect(clipExtension('....ftypM4A '.codeUnits), 'm4a');
    expect(clipExtension('....ftypisom'.codeUnits), 'mp4');
    expect(clipExtension([0x1a, 0x45, 0xdf, 0xa3]), 'webm');
    expect(clipExtension('#EXTM3U\nhttps://example.org'.codeUnits), isNull);
    expect(clipExtension([]), isNull);
  });

  testWidgets(
    'a 12 by 4 panel reserves room for play below a large poster',
    (tester) async {
      final client = TestClient();
      final hub = session(client);
      await hub.startNative();
      final scope = _Player()
        ..imageFuture = Future.value(
          File('web/icons/Icon-192.png').readAsBytesSync(),
        );
      client.scope = scope;
      client.onMessage({
        'version': '1.0',
        'createSurface': {
          'surfaceId': counterId,
          'catalogId':
              'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json',
          'components': [
            {
              'id': 'root',
              'component': 'Video',
              'url': 'https://example.com/clip',
              'posterUrl': 'https://example.com/poster',
            },
          ],
        },
      });
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: BoardCanvas(
              session: hub,
              interact: true,
              panels: [
                BoardPanel(
                  id: 'clip',
                  title: 'Clip',
                  reference: SurfaceReference.fromSurfaceId(counterId),
                  x: 0,
                  y: 0,
                  w: 12,
                  h: 4,
                ),
              ],
            ),
          ),
        ),
      );
      final poster = find.byType(RawImage);
      await _wait(tester, () => poster.evaluate().isNotEmpty);
      final play = find.byTooltip('Play');
      expect(tester.getSize(poster).height, inExclusiveRange(0, 192));
      expect(
        tester.getRect(play).bottom,
        lessThanOrEqualTo(tester.getRect(find.byType(Card)).bottom),
      );
      expect(play.hitTestable(), findsOneWidget);
      await tester.tap(play);
      await tester.pumpAndSettle();
      expect(scope.clips, ['https://example.com/clip']);
      await tester.pumpWidget(const SizedBox());
      await hub.stopNative();
      hub.dispose();
    },
    variant: TargetPlatformVariant(const {
      TargetPlatform.linux,
      TargetPlatform.android,
    }),
  );

  for (final video in [false, true]) {
    testWidgets(
      video ? 'video poster is scoped and failure never disables playback' : 'GIF advances only while visible and releases pixels on replacement',
      (tester) async {
        final client = TestClient();
        final hub = session(client);
        await hub.startNative();
        final scope = _Player();
        client.scope = scope;
        scope.imageFuture = Future.value(
          video
              ? File('test/fixtures/resource-image.png').readAsBytesSync()
              : gif(),
        );
        Map<String, dynamic> component(String url) => video
            ? {
                'id': 'root',
                'component': 'Video',
                'description': 'My clip',
                'url': 'https://example.com/clip',
                'posterUrl': url,
              }
            : {'id': 'root', 'component': 'Image', 'url': url};
        client.onMessage({
          'version': '1.0',
          'createSurface': {
            'surfaceId': counterId,
            'catalogId': 'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json',
            'components': [component('https://example.com/first')],
          },
        });
        final scroll = ScrollController();
        addTearDown(scroll.dispose);
        Widget host(bool visible) => MaterialApp(
          home: Scaffold(
            body: TickerMode(
              enabled: visible,
              child: SingleChildScrollView(
                controller: scroll,
                child: Column(
                  children: [
                    SizedBox(
                      height: 400,
                      child: SingleChildScrollView(
                        child: A2uiSurface(
                          surface: hub.contextForSurface(counterId),
                        ),
                      ),
                    ),
                    const SizedBox(height: 1000),
                  ],
                ),
              ),
            ),
          ),
        );
        await tester.pumpWidget(host(true));
        final findImage = find.byType(RawImage);
        await _wait(tester, () => findImage.evaluate().isNotEmpty);
        expect(scope.images, ['https://example.com/first']);
        expect(find.byType(Image), findsNothing);
        final budget = NativeImageBudget.shared;
        if (video) {
          expect(scope.clips, isEmpty);
          expect(find.text('My clip'), findsOneWidget);
          expect(find.byTooltip('Play'), findsOneWidget);
        } else {
          expect(budget.decodedBytes, 8);
          expect(budget.animatedBytes, gif().length);
          final first = tester.widget<RawImage>(findImage).image;
          scroll.jumpTo(650);
          await tester.pump();
          await tester.pump(const Duration(milliseconds: 250));
          expect(budget.loading, 0);
          expect(tester.widget<RawImage>(findImage).image, same(first));
          scroll.jumpTo(0);
          await tester.pumpWidget(host(false));
          await tester.pump(const Duration(milliseconds: 500));
          expect(tester.widget<RawImage>(findImage).image, same(first));
          await tester.pumpWidget(host(true));
          await tester.pump(const Duration(milliseconds: 150));
          await _wait(
            tester,
            () => !identical(tester.widget<RawImage>(findImage).image, first),
          );
        }
        scope.imageFuture = null;
        client.onMessage({
          'version': '1.0',
          'updateComponents': {
            'surfaceId': counterId,
            'components': [component('https://example.com/changed')],
          },
        });
        await tester.pumpAndSettle();
        expect(scope.images.last, 'https://example.com/changed');
        await _wait(tester, () => budget.loading == 0);
        expect(budget.decodedBytes, 0);
        expect(budget.animatedBytes, 0);
        if (video) {
          await tester.tap(find.byTooltip('Play'));
          await tester.pumpAndSettle();
          expect(scope.clips, ['https://example.com/clip']);
        }
        await tester.pumpWidget(const SizedBox());
        await hub.stopNative();
        hub.dispose();
      },
      variant: TargetPlatformVariant(const {
        TargetPlatform.linux,
        TargetPlatform.windows,
        TargetPlatform.android,
      }),
    );
  }
}
