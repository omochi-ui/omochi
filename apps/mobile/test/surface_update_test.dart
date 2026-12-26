import 'package:flutter_test/flutter_test.dart';
import 'package:omochi_mobile/src/hub_session.dart';
import 'package:omochi_mobile/src/models.dart';
import 'package:omochi_mobile/src/surface_update.dart';

const _catalog =
    'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';

Json _create(List<Json> components, {Json data = const {}}) => {
  'version': '1.0',
  'createSurface': {
    'surfaceId': 'main',
    'catalogId': _catalog,
    'components': components,
    'dataModel': data,
  },
};

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  testWidgets('Unicode 18 extension names survive both validation layers', (
    tester,
  ) async {
    final hub = HubSession();
    addTearDown(hub.dispose);
    final keys = [
      '\u0558',
      '\u058b',
      '\u058c',
      '\u{16ea0}',
      '\u{323b0}',
      '_omochiXid_0558',
      'a\u0301',
    ];
    final metadata = {
      'extensions': {for (final key in keys) key: key},
    };
    final create = _create([
      {
        'id': 'root',
        'component': 'Text',
        'text': 'Ready',
        '@metadata': metadata,
      },
    ]);
    create['createSurface']['metadata'] = metadata;
    hub.receive(create);
    expect(hub.error, isNull);
    expect(hub.surfaceErrors, isEmpty);
    final model = hub.contextForSurface('main');
    expect(model.extensions!.values, unorderedEquals(keys));
    expect(
      model.componentsModel.get('root')!.extensions!.values,
      unorderedEquals(keys),
    );
    for (final key in ['\u0557', '\u058a', '\u058d', '\u0301', 'a-b']) {
      expect(
        () => metadataForCore({
          'extensions': {key: true},
        }),
        throwsFormatException,
      );
    }
  });
  test('the replay envelope leaves 124 model levels for a scalar leaf', () {
    final accepted = patchedModel({}, {'path': '/a' * 124, 'value': 1});
    expect(
      () => patchedModel({}, {'path': '/a' * 125, 'value': 1}),
      throwsFormatException,
    );
    expect(
      () => patchedModel(null, {
        'value': {'a': accepted},
      }),
      throwsFormatException,
    );
  });
  test('a deletion through a null array element does not create a map', () {
    final data = {
      'items': [null],
    };
    expect(patchedModel(data, {'path': '/items/0/name', 'value': null}), data);
  });

  test('metadata and opaque custom props are not function calls', () {
    final hub = HubSession();
    addTearDown(hub.dispose);
    const marker = {'@call': 'f', 'catalogId': 'other'};
    final component = {
      'id': 'root',
      'component': 'Text',
      'text': 'Value',
      '@metadata': {
        'extensions': {'trace': marker},
      },
    };
    hub.receive(_create([component]));
    expect(hub.error, isNull);
    final model = hub.contextForSurface('main');
    expect(model.componentsModel.get('root')!.extensions!['trace'], marker);
    validateComponents([
      {'id': 'root', 'component': 'Inspector', 'payload': marker},
    ], 'custom');
    expect(
      () => validateComponents([
        {...component, 'text': marker},
      ], _catalog),
      throwsFormatException,
    );
    Object deep = marker;
    for (var i = 0; i < 125; i++) {
      deep = [deep];
    }
    expect(
      () => validateComponents([
        {
          ...component,
          '@metadata': {
            'extensions': {'trace': deep},
          },
        },
      ], _catalog),
      throwsFormatException,
    );
  });

  test('count repeated children once per instance and once per path', () {
    final components = [
      {
        'id': 'root',
        'component': 'Column',
        'children': ['row', 'row'],
      },
      {
        'id': 'row',
        'component': 'Row',
        'children': ['label', 'label'],
      },
      {'id': 'label', 'component': 'Text', 'text': 'name'},
    ];
    validateExpansion(null, components: components, maxNodes: 7);
    expect(
      () => validateExpansion(null, components: components, maxNodes: 6),
      throwsFormatException,
    );
  });

  test('reject cycles in map templates and updates before publishing', () {
    final hub = HubSession();
    addTearDown(hub.dispose);
    final root = {
      'id': 'root',
      'component': 'Column',
      'children': {'path': '/items', 'componentId': 'row'},
    };
    final cyclic = {'id': 'row', 'component': 'Card', 'child': 'root'};
    final items = {
      'a': {'text': 'one'},
    };
    hub.receive(_create([root, cyclic], data: {'items': items}));
    expect(hub.surfaceIds, isEmpty);
    expect(hub.error, contains('cycle'));
    hub.error = null;
    hub.receive(
      _create(
        [
          root,
          {'id': 'row', 'component': 'Text', 'text': 'one'},
        ],
        data: {'items': items},
      ),
    );
    expect(hub.error, isNull);
    hub.receive({
      'version': '1.0',
      'updateComponents': {
        'surfaceId': 'main',
        'components': [cyclic],
      },
    });
    expect(hub.error, contains('cycle'));
    final model = hub.contextForSurface('main');
    expect(model.componentsModel.get('row')!.type, 'Text');
  });

  test('nested map and array expansion is bounded on a model patch', () {
    final hub = HubSession();
    addTearDown(hub.dispose);
    hub.receive(
      _create(
        [
          {
            'id': 'root',
            'component': 'Column',
            'children': {'path': '/items', 'componentId': 'item'},
          },
          {
            'id': 'item',
            'component': 'List',
            'children': {'path': 'values', 'componentId': 'text'},
          },
          {'id': 'text', 'component': 'Text', 'text': 'value'},
        ],
        data: {
          'items': {
            'a': {
              'values': [1],
            },
          },
        },
      ),
    );
    expect(hub.error, isNull);
    final model = hub.contextForSurface('main');
    hub.receive({
      'version': '1.0',
      'updateDataModel': {
        'surfaceId': 'main',
        'path': '/items/a/values',
        'value': List.filled(9999, 1),
      },
    });
    expect(hub.error, contains('expansion limit'));
    expect(model.dataModel.get('/items/a/values'), [1]);
  });
}
