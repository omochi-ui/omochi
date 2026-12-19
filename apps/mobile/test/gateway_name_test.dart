import 'package:flutter_test/flutter_test.dart';
import 'package:omochi_mobile/src/app.dart';
import 'package:omochi_mobile/src/models.dart';
import 'package:omochi_mobile/src/native/protocol.dart';

import 'mobile_rendering_test.dart' show session;
import 'scoped_renderer_test.dart' show TestClient;
import 'support/renderer_fixture.dart';

class _PeerClient extends TestClient {
  @override
  List<HubService> get services => [];

  @override
  List<GatewayPeer> get peers => [
    GatewayPeer(
      GatewayAddress(id: demoNode, ips: [], relays: []),
      'Gateway 00000000',
    ),
  ];

  @override
  List<Json> get connections => [
    {'id': demoNode, 'status': 'Connected', 'name': '検証用 PC'},
  ];
}

void main() {
  testWidgets(
    'shows the Gateway name and verified ID even before a service opens',
    (tester) async {
      final client = _PeerClient();
      await tester.pumpWidget(
        MobileApp(links: const Stream.empty(), session: session(client)),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Connections'));
      await tester.pumpAndSettle();
      expect(find.text('検証用 PC · 00000000'), findsOneWidget);
    },
  );
}
