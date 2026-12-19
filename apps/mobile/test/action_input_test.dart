import 'package:flutter_test/flutter_test.dart';
import 'package:a2ui_core/a2ui_core.dart';
import 'package:a2ui_flutter/v0_9/basic_catalog.dart';
import 'package:omochi_mobile/src/action_input.dart';
import 'package:omochi_mobile/src/context_codec.dart';

final _catalog = basicCatalog();
Object? _invoke(String name, Map<String, dynamic> args, DataContext context) =>
    name == 'echo' ? args['value'] : _catalog.invoke(name, args, context);

void main() {
  test(
    'codec rejects missing references at every expression boundary',
    () async {
      final model = DataModel();
      addTearDown(model.dispose);
      model.set('/', {
        'rows': [
          {'nullable': null, 'scalar': true},
        ],
      });
      final context = DataContext(model, _invoke, '/rows/0');

      Future<Object?> resolve(Object? expression) async {
        final incoming = prepareMessage({
          'updateComponents': {
            'surfaceId': 's',
            'components': [
              {
                'id': 'button',
                'action': {
                  'event': {
                    'context': {'input': expression},
                  },
                },
              },
            ],
          },
        });
        final event =
            incoming['updateComponents']['components'][0]['action']['event'];
        final resolved = await ActionInputFunction(
          context,
          _invoke,
        ).resolve(eventContext(event, legacy: true)) as Map;
        return resolved['input'];
      }

      for (final reference in [
        '/missing',
        'missing',
        'nullable/child',
        'scalar/child',
        '/rows/1',
        '/rows/-1',
        '/rows/not-an-index',
      ]) {
        final binding = {'path': reference};
        for (final expression in [
          binding,
          {
            'nested': [binding],
          },
          {
            'call': 'echo',
            'args': {
              'value': {
                'nested': [binding],
              },
            },
          },
        ]) {
          await expectLater(
            resolve(expression),
            throwsA(
              isA<StateError>().having(
                (error) => error.message,
                'message',
                'Missing action input reference: $reference',
              ),
            ),
          );
        }
      }
      // Existing null is data, both through a reference and a function result.
      expect(await resolve({'path': 'nullable'}), isNull);
      expect(
        await resolve({
          'call': 'echo',
          'args': {
            'value': {'path': 'nullable'},
          },
        }),
        isNull,
      );
      expect(await resolve({'path': 'scalar'}), true);
    },
  );

  test(
    'references follow model JSON Pointer semantics and keep null entries',
    () async {
      final model = DataModel();
      addTearDown(model.dispose);
      final payload = {'path': '/missing', 'call': 'unknown'};
      model.set('/', {
        'rows': {
          'item/key': {
            '~value': [null, payload],
          },
        },
      });
      final context = DataContext(model, _invoke, '/rows/item~1key');
      Future<Object?> resolve(String path) =>
          ActionInputFunction(context, _invoke).resolve({'path': path});
      expect(await resolve('~0value/0'), isNull);
      expect(await resolve('~0value/1'), payload);
      expect(await resolve(''), {
        '~value': [null, payload],
      });
      expect(await resolve('/'), model.get('/'));
    },
  );

  test(
    'nested arguments use relative paths and preserve resolved data',
    () async {
      final model = DataModel();
      addTearDown(model.dispose);
      final payload = {'path': '/not-an-expression', 'call': 'not-a-function'};
      model.set('/', {
        'rows': [
          {'enabled': false, 'payload': payload},
        ],
      });
      final context = DataContext(model, _invoke, '/rows/0');
      final expression = {
        'call': 'echo',
        'args': {
          'value': {
            'array': [
              {'path': 'enabled'},
              {
                'call': 'not',
                'args': {
                  'value': {'path': 'enabled'},
                },
              },
            ],
            'object': {
              'child': {'path': 'payload'},
            },
            'result': {
              'call': 'echo',
              'args': {
                'value': {'path': 'payload'},
              },
            },
            'empty': <String, Object?>{},
            'null': null,
          },
        },
      };
      final resolver = ActionInputFunction(context, _invoke);
      final expected = {
        'array': [false, true],
        'object': {'child': payload},
        'result': payload,
        'empty': {},
        'null': null,
      };
      expect(await resolver.resolve(expression), expected);
      context.set('enabled', true);
      expect(await resolver.resolve(expression), {
        ...expected,
        'array': [true, false],
      });
      expect(expression['args'], containsPair('value', isA<Map>()));
      expect((expression['args'] as Map)['value']['array'][0], {
        'path': 'enabled',
      });
    },
  );

  test('action expression recursion is bounded', () async {
    final model = DataModel();
    addTearDown(model.dispose);
    final context = DataContext(model, _invoke, '/');
    Object? value = true;
    for (var i = 0; i < 102; i++) {
      value = [value];
    }
    await expectLater(
      ActionInputFunction(context, _invoke).resolve({
        'call': 'echo',
        'args': {'value': value},
      }),
      throwsStateError,
    );
  });
}
