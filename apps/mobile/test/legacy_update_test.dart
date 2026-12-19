import 'package:flutter_test/flutter_test.dart';
import 'package:omochi_mobile/src/hub_session.dart';

import 'support/renderer_fixture.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  test(
    'legacy explicit null survives and repeated IDs inherit the last type',
    () {
      final hub = HubSession();
      addTearDown(hub.dispose);
      for (final m in surfaceMessages(
        counterId,
        [
          textComponent('root', 'A'),
          {'id': 'root', 'text': 'B'},
        ],
        {'x': 2},
      )) {
        hub.receive(m);
      }
      expect(hub.error, isNull);
      final surface = hub.contextForSurface(counterId);
      expect(surface.componentsModel.get('root')!.properties['text'], 'B');
      hub.receive({
        'version': 'v0.9',
        'updateDataModel': {
          'surfaceId': counterId,
          'path': '/x',
          'value': null,
        },
      });
      expect(hub.error, isNull);
      expect(surface.dataModel.get('/'), {'x': null});
      hub.receive({
        'version': 'v0.9',
        'updateDataModel': {'surfaceId': counterId, 'path': '/x'},
      });
      expect(hub.error, isNull);
      expect(surface.dataModel.hasPath('/x'), isFalse);
    },
  );
}
