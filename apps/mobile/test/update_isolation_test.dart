import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:omochi_mobile/src/action_input.dart';
import 'package:omochi_mobile/src/hub_session.dart';
import 'package:omochi_mobile/src/models.dart';

import 'mobile_rendering_test.dart' show session;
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

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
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
