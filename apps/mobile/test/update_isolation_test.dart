import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:omochi_mobile/src/action_input.dart';
import 'package:omochi_mobile/src/hub_session.dart';
import 'package:omochi_mobile/src/models.dart';
import 'package:omochi_mobile/src/native/client_remote.dart';
import 'package:omochi_mobile/src/remote/models.dart';

import 'mobile_rendering_test.dart' show session;
import 'remote_client_test.dart' show Repository, Transport, source;
import 'scoped_renderer_test.dart' show TestClient, TestScope;
import 'support/renderer_fixture.dart';

Json _create(String id, List<Json> components, {Json data = const {}}) => {
  'version': '1.0',
  'createSurface': {
    'surfaceId': id,
    'catalogId':
        'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json',
    'components': components,
    'dataModel': data,
  },
};

class _Sibling extends TestScope {
  _Sibling() : super('other');
  @override
  String get surfaceId => noteId;
}

class _ActionTransport extends Transport {
  final actions = <Json>[];

  @override
  Future<Json> rpc(Json value) async {
    if (value['op'] == 'action') actions.add(value['message']['action']);
    return super.rpc(value);
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  testWidgets('remote event context keys stay literal on receipt and tap', (
    tester,
  ) async {
    final transport = _ActionTransport();
    final hub = HubSession(
      gatewayClientFactory:
          ({
            required store,
            required onMessage,
            required onRetract,
            required onEvent,
          }) => RemoteClient(
            store,
            source,
            onMessage,
            onRetract,
            onEvent,
            repository: Repository(transport),
          ),
    );
    await hub.startNative();
    const context = {
      '@call': 'formatString',
      'catalogId': 'private',
      '@path': 'literal',
      '@@id': 'tag',
    };
    Json button(String id, Json fields) => {
      'id': id,
      'component': 'Button',
      'child': 'label',
      'action': {
        'event': {'name': id, 'context': fields},
      },
    };
    transport.pending
        .removeAt(0)
        .complete(
          RemoteFrame.fromJson({
            'kind': 'message',
            'sequence': '1',
            'lease': 'main',
            'message': _create(
              counterId,
              [
                {
                  'component': 'Column',
                  'id': 'root',
                  'children': ['many', 'one'],
                },
                button('many', {
                  ...context,
                  'amount': {'@path': '/n'},
                }),
                button('one', {'@path': 'literal'}),
                {'component': 'Text', 'id': 'label', 'text': 'Send'},
              ],
              data: {'n': 42},
            ),
          }),
        );
    await tester.pumpAndSettle();
    expect(transport.acks, [null, '1']);
    final model = hub.contextForSurface(counterId);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(body: A2uiSurface(surface: model)),
      ),
    );
    await tester.pumpAndSettle();
    for (final tap in [find.text('Send').first, find.text('Send').last]) {
      await tester.tap(tap);
      await tester.pumpAndSettle();
    }
    expect(transport.actions.map((a) => a['context']), [
      {...context, 'amount': 42},
      {'@path': 'literal'},
    ]);
    expect(hub.surfaceErrors, isEmpty);
    await tester.pumpWidget(const SizedBox());
    await hub.stopNative();
    hub.dispose();
  });
  test(
    'index offsets are data and asynchronous signals are sampled once',
    () async {
      final model = core.DataModel({
        'offset': {'@path': '/n'},
        'n': 7,
      });
      addTearDown(model.dispose);
      final value = core.signal('edited');
      Object? invoke(String name, Json args, core.DataContext context) async =>
          value;
      final resolver = ActionInputFunction(
        core.DataContext(
          model,
          invoke,
          '/',
          index: 3,
          protocolVersion: core.A2uiProtocolVersion.v1_0,
        ),
        invoke,
      );
      final index = {
        '@call': '@index',
        'args': {
          'offset': {'@path': 'offset'},
        },
      };
      await expectLater(resolver.resolve(index), throwsStateError);
      model.set('/offset', 2);
      expect(await resolver.resolve(index), 5);
      expect(await resolver.resolve({'@call': 'formatString'}), 'edited');
    },
  );

  test('inline constructor remains data, not a patch path', () {
    final hub = HubSession();
    addTearDown(hub.dispose);
    hub.receive(
      _create(
        counterId,
        [
          {'id': 'root', 'component': 'Text', 'text': 'ok'},
        ],
        data: {'constructor': 7, 'x': null},
      ),
    );
    expect(hub.error, isNull);
    expect(hub.contextForSurface(counterId).dataModel.get('/'), {
      'constructor': 7,
      'x': null,
    });
  });

  testWidgets(
    'mounted graph cannot grow over the limit even between component replacements',
    (tester) async {
      final hub = HubSession();
      hub.receive(
        _create(
          counterId,
          [
            {'id': 'root', 'component': 'Card', 'child': 'row'},
            {
              'id': 'row',
              'component': 'Column',
              'children': {'path': '/items', 'componentId': 'label'},
            },
            {'id': 'label', 'component': 'Text', 'text': 'ok'},
          ],
          data: {'items': List.filled(100, 1)},
        ),
      );
      expect(hub.error, isNull);
      final model = hub.contextForSurface(counterId);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(body: A2uiSurface(surface: model)),
        ),
      );
      await tester.pumpAndSettle();
      hub.receive({
        'version': '1.0',
        'updateComponents': {
          'surfaceId': counterId,
          'components': [
            {
              'id': 'root',
              'component': 'Column',
              'children': {'path': '/items', 'componentId': 'row'},
            },
            {'id': 'row', 'component': 'Text', 'text': 'new'},
          ],
        },
      });
      expect(hub.error, contains('expansion limit'));
      expect(model.componentsModel.get('root')!.type, 'Card');
      expect(model.componentsModel.get('row')!.type, 'Column');
      await tester.pumpWidget(const SizedBox());
      hub.dispose();
    },
  );
  for (final transientCycle in [true, false]) {
    testWidgets(
      'remote batch keeps both surfaces and ACKs after a valid final graph (temporary cycle: $transientCycle)',
      (tester) async {
        final transport = Transport();
        final hub = HubSession(
          gatewayClientFactory:
              ({
                required store,
                required onMessage,
                required onRetract,
                required onEvent,
              }) => RemoteClient(
                store,
                source,
                onMessage,
                onRetract,
                onEvent,
                repository: Repository(transport),
              ),
        );
        await hub.startNative();
        Future<void> deliver(
          String sequence,
          Json message, {
          String lease = 'main',
        }) async {
          transport.pending
              .removeAt(0)
              .complete(
                RemoteFrame.fromJson({
                  'kind': 'message',
                  'sequence': sequence,
                  'lease': lease,
                  'message': message,
                }),
              );
          await tester.pumpAndSettle();
        }

        Json column(String id, String child) => {
          'id': id,
          'component': 'Column',
          'children': [child],
        };
        await deliver(
          '0',
          _create(noteId, [textComponent('root', 'sibling')]),
          lease: 'other',
        );
        await deliver(
          '1',
          _create(counterId, [
            column('root', 'a'),
            column('a', 'b'),
            textComponent('b', 'before'),
          ]),
        );
        expect(transport.acks, [null, '0', '1']);
        final other = hub.contextForSurface(noteId);
        other.dataModel.set('/draft', 'Edited');
        final old = hub.contextForSurface(counterId);
        old.dataModel.set('/name', 'Edited');
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: ListenableBuilder(
                listenable: hub,
                builder: (_, _) => Column(
                  children: [
                    for (final id in hub.surfaceIds)
                      Expanded(
                        child: A2uiSurface(surface: hub.contextForSurface(id)),
                      ),
                  ],
                ),
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
        expect(find.text('before'), findsOneWidget);
        expect(find.text('sibling'), findsOneWidget);
        final a = textComponent('a', 'after');
        final b = column('b', 'a');
        await deliver('2', {
          'version': '1.0',
          'updateComponents': {
            'surfaceId': counterId,
            'components': [
              column('root', 'b'),
              if (transientCycle) ...[b, a] else ...[a, b],
            ],
          },
        });
        expect(hub.remoteClient!.state, RemoteConnectionState.connected);
        expect(transport.acks, [null, '0', '1', '2']);
        expect(old.isDisposed, transientCycle);
        expect(
          hub.contextForSurface(counterId).dataModel.get('/name'),
          'Edited',
        );
        expect(hub.contextForSurface(noteId), same(other));
        expect(other.dataModel.get('/draft'), 'Edited');
        expect(find.text('after'), findsOneWidget);
        expect(find.text('sibling'), findsOneWidget);
        expect(hub.error, isNull);
        await tester.pumpWidget(const SizedBox());
        await deliver('3', {
          'version': '1.0',
          'updateComponents': {
            'surfaceId': counterId,
            'components': [column('a', 'b')],
          },
        });
        expect(hub.remoteClient!.state, RemoteConnectionState.failed);
        expect(transport.acks, [null, '0', '1', '2']);
        await hub.stopNative();
        hub.dispose();
      },
    );
  }

  testWidgets(
    'scoped overflow detaches only one resolver and keeps applying to both models',
    (tester) async {
      final client = TestClient();
      final hub = session(client);
      await hub.startNative();
      final first = TestScope('limited');
      client.scope = first;
      client.onMessage(
        _create(
          counterId,
          [
            {
              'id': 'root',
              'component': 'Column',
              'children': {'path': '/items', 'componentId': 'label'},
            },
            {'id': 'label', 'component': 'Text', 'text': 'ok'},
          ],
          data: {
            'items': [1],
          },
        ),
      );
      final old = hub.contextForSurface(counterId);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: ListenableBuilder(
              listenable: hub,
              builder: (_, _) => hub.overLimit(counterId)
                  ? const Text('limited')
                  : A2uiSurface(surface: hub.contextForSurface(counterId)),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final sibling = _Sibling();
      client.scope = sibling;
      client.onMessage(
        _create(noteId, [
          {'id': 'root', 'component': 'Text', 'text': 'sibling'},
        ]),
      );
      final other = hub.contextForSurface(noteId);
      other.dataModel.set('/draft', 'edited');
      void patch(TestScope scope, String path, Object value) {
        client.scope = scope;
        client.onMessage({
          'version': '1.0',
          'updateDataModel': {
            'surfaceId': scope.surfaceId,
            'path': path,
            'value': value,
          },
        });
      }

      patch(first, '/items', List.filled(10000, 1));
      await tester.pumpAndSettle();
      expect(old.isDisposed, isTrue);
      expect(find.text('limited'), findsOneWidget);
      final detached = hub.contextForSurface(counterId);
      expect(detached.dataModel.get('/items'), hasLength(10000));
      patch(sibling, '/count', 1);
      expect(other.dataModel.get('/'), {'draft': 'edited', 'count': 1});
      patch(first, '/items', [1]);
      await tester.pumpAndSettle();
      expect(find.text('ok'), findsOneWidget);
      expect(hub.error, isNull);
      await tester.pumpWidget(const SizedBox());
      await hub.stopNative();
      hub.dispose();
    },
  );
}
