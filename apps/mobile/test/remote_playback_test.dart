import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:omochi_mobile/src/app.dart';
import 'package:omochi_mobile/src/hub_session.dart';
import 'package:omochi_mobile/src/native/client_remote.dart';
import 'package:omochi_mobile/src/remote/board_canvas.dart';
import 'package:omochi_mobile/src/remote/board_models.dart';
import 'package:omochi_mobile/src/remote/models.dart';

import 'remote_client_test.dart' show Repository, Transport;
import 'support/renderer_fixture.dart';

void main() {
  for (final (board, modal) in [
    (true, true),
    (true, false),
    (false, true),
    (false, false),
  ]) {
    testWidgets(
      'read-only ${board ? "board" : "app"} allows playback in ${modal ? "a modal" : "tabs"} but blocks form edits and actions',
      (tester) async {
        final transport = Transport()..supportsMedia = true;
        final hub = HubSession(
          gatewayClientFactory:
              ({
                required store,
                required onMessage,
                required onRetract,
                required onEvent,
              }) => RemoteClient(
                store,
                const RemoteSource(
                  id: 'hub/grant',
                  hubId: 'hub',
                  grantId: 'grant',
                  mode: RemoteAccessMode.share,
                ),
                onMessage,
                onRetract,
                onEvent,
                repository: Repository(transport),
              ),
        );
        if (board) {
          await hub.startNative();
        } else {
          await tester.pumpWidget(
            MobileApp(links: const Stream.empty(), session: hub),
          );
          await tester.pumpAndSettle();
        }
        expect(hub.remoteClient!.interact, isFalse);
        transport.pending
            .removeAt(0)
            .complete(
              RemoteFrame.fromJson({
                'kind': 'message',
                'sequence': '1',
                'lease': 'lease',
                'message': {
                  'version': '1.0',
                  'createSurface': {
                    'surfaceId': counterId,
                    'catalogId': 'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json',
                    'components': [
                      if (modal)
                        {
                          'id': 'root',
                          'component': 'Modal',
                          'trigger': 'details',
                          'content': 'panel',
                        }
                      else
                        {
                          'id': 'root',
                          'component': 'Tabs',
                          'tabs': [
                            {'title': 'Preview', 'child': 'panel'},
                            {'title': 'Details', 'child': 'details'},
                          ],
                        },
                      textComponent('details', 'Clip information'),
                      {
                        'id': 'panel',
                        'component': 'Column',
                        'children': ['video', 'input', 'submit'],
                      },
                      {
                        'id': 'video',
                        'component': 'Video',
                        'url': 'https://example.com/clip',
                      },
                      {
                        'id': 'input',
                        'component': 'TextField',
                        'label': 'Name',
                        'value': {'@path': '/name'},
                      },
                      buttonComponent('submit', 'label', 'send'),
                      textComponent('label', 'Send'),
                    ],
                    'dataModel': {'name': 'Original'},
                  },
                },
              }),
            );
        await tester.pumpAndSettle();
        if (board) {
          await tester.pumpWidget(
            MaterialApp(
              home: Scaffold(
                body: BoardCanvas(
                  session: hub,
                  interact: hub.remoteClient!.interact,
                  panels: [
                    BoardPanel(
                      id: 'panel',
                      title: 'Shared',
                      reference: SurfaceReference.fromSurfaceId(counterId),
                      x: 0,
                      y: 0,
                      w: 12,
                      h: 8,
                    ),
                  ],
                ),
              ),
            ),
          );
        } else {
          await tester.tap(find.text('counter'));
        }
        await tester.pumpAndSettle();

        if (modal) {
          expect(find.byTooltip('Play'), findsNothing);
          final trigger = find.widgetWithText(
            ElevatedButton,
            'Clip information',
          );
          expect(trigger.hitTestable(), findsOneWidget);
          await tester.tap(trigger);
          await tester.pumpAndSettle();
        }
        final input = find.byType(EditableText);
        expect(
          tester.widget<EditableText>(input).focusNode.canRequestFocus,
          isFalse,
        );
        expect(input.hitTestable(), findsNothing);
        final submit = find.text('Send');
        expect(submit, findsOneWidget);
        expect(submit.hitTestable(), findsNothing);
        expect(Focus.of(tester.element(submit)).canRequestFocus, isFalse);
        await tester.tapAt(tester.getCenter(input));
        await tester.tapAt(tester.getCenter(submit));
        await tester.pumpAndSettle();
        expect(tester.testTextInput.isVisible, isFalse);
        expect(transport.resources, isEmpty);
        final play = find.byTooltip('Play');
        expect(play.hitTestable(), findsOneWidget);
        if (!modal) {
          await tester.tap(find.text('Details'));
          await tester.pumpAndSettle();
          expect(find.text('Clip information'), findsOneWidget);
          await tester.tap(find.text('Preview'));
          await tester.pumpAndSettle();
        }
        expect(input.hitTestable(), findsNothing);
        expect(submit.hitTestable(), findsNothing);
        expect(
          Focus.of(tester.element(find.byIcon(Icons.play_arrow)))
              .canRequestFocus,
          isTrue,
        );
        await tester.tap(play);
        await tester.pumpAndSettle();
        expect(transport.resources, ['true/lease/https://example.com/clip']);
        expect(
          hub.contextForSurface(counterId).dataModel.get('/name'),
          'Original',
        );
        expect(hub.log.where((e) => e.direction == 'OUT'), isEmpty);
        if (modal) {
          await tester.binding.handlePopRoute();
          await tester.pumpAndSettle();
          expect(find.byTooltip('Play'), findsNothing);
          expect(find.text('Clip information'), findsOneWidget);
        }
        await tester.pumpWidget(const SizedBox());
        if (board) {
          await hub.stopNative();
          hub.dispose();
        }
        await tester.pump(Duration.zero);
      },
      variant: TargetPlatformVariant(const {
        TargetPlatform.linux,
        TargetPlatform.android,
      }),
    );
  }
}
