import 'package:flutter_test/flutter_test.dart';
import 'package:a2ui_core/a2ui_core.dart';
import 'package:omochi_mobile/src/action_input.dart';
import 'package:omochi_mobile/src/context_codec.dart';

void main() {
  test(
    'nested arrays, bindings and empty structures round-trip without mutation',
    () async {
      final original = {
        'version': 'v0.9',
        'updateComponents': {
          'surfaceId': 's',
          'components': [
            {
              'id': 'b',
              'component': 'Button',
              'action': {
                'event': {
                  'name': 'run',
                  'context': {
                    'input': {
                      'rows': [
                        {'path': 'relative/name'},
                        7,
                      ],
                      'empty': <String, dynamic>{},
                    },
                  },
                },
              },
            },
          ],
        },
      };
      final incoming = prepareMessage(original);
      final event =
          incoming['updateComponents']['components'][0]['action']['event'];
      final model = DataModel({
        'relative': {'name': 'resolved'},
      });
      addTearDown(model.dispose);
      Object? failCall(
        String name,
        Map<String, dynamic> args,
        DataContext ctx,
      ) => throw UnsupportedError(name);
      final restored = await ActionInputFunction(
        DataContext(model, failCall, '/'),
        failCall,
      ).resolve(eventContext(event, legacy: true));
      expect(restored, {
        'input': {
          'rows': ['resolved', 7],
          'empty': {},
        },
      });
      expect(
        original['updateComponents'].toString(),
        contains('relative/name'),
      );
      expect(
        eventContext({
          'context': {'native': 1},
        }, legacy: true),
        {'native': 1},
      );
    },
  );
}
