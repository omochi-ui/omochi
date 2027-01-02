import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:material_ui/material_ui.dart' as modern;
import 'package:omochi_mobile/src/app.dart';
import 'package:omochi_mobile/src/hub_session.dart';
import 'package:omochi_mobile/src/models.dart';

import 'mobile_rendering_test.dart' show session;
import 'scoped_renderer_test.dart' show TestClient, TestScope;
import 'support/renderer_fixture.dart';

Json _message(List<Json> components) => {
  'version': '1.0',
  'createSurface': {
    'surfaceId': counterId,
    'catalogId':
        'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json',
    'components': components,
  },
};

void main() {
  Future<List<Uri>> mount(
    WidgetTester tester,
    Object url,
    Json companion,
  ) async {
    final launched = <Uri>[];
    final hub = HubSession(
      launchLink: (uri) async {
        launched.add(uri);
        return true;
      },
    );
    addTearDown(hub.dispose);
    hub.receive(
      _message([
        {
          'id': 'root',
          'component': 'Column',
          'children': ['button', companion['id']],
        },
        {
          'id': 'button',
          'component': 'Button',
          'child': 'label',
          'action': {
            'functionCall': {
              '@call': 'openUrl',
              'args': {'url': url},
            },
          },
        },
        textComponent('label', 'Open'),
        companion,
      ]),
    );
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: A2uiSurface(surface: hub.contextForSurface(counterId)),
        ),
      ),
    );
    await tester.pumpAndSettle();
    return launched;
  }

  testWidgets(
    'a local function action checks the inputs read by its formatter',
    (tester) async {
      final launched = await mount(
        tester,
        {
          '@call': 'formatString',
          'args': {'value': r'https://example.com/${/amount}'},
        },
        {
          'id': 'amount',
          'component': 'TextField',
          'variant': 'number',
          'label': 'Amount',
          'value': {'@path': '/amount'},
        },
      );
      for (final amount in ['-', '-2']) {
        await tester.enterText(find.byType(modern.TextField), amount);
        await tester.pumpAndSettle();
        await tester.tap(find.text('Open'));
        await tester.pumpAndSettle();
        expect(launched, [
          if (amount == '-2') Uri.parse('https://example.com/-2'),
        ]);
      }
      await tester.pumpWidget(const SizedBox());
    },
  );

  for (final url in [
    'https://example.com/docs',
    'javascript:alert',
    'file:///tmp/test',
    'https://me@example.com/',
    'http://example.com/',
  ]) {
    testWidgets('Button and Markdown require an explicit safe link tap $url', (
      tester,
    ) async {
      final launched = await mount(tester, url, {
        'id': 'md',
        'component': 'Text',
        'text': '[Manual]($url)',
        '@metadata': {
          'extensions': {'omochiMarkdown': true},
        },
      });
      expect(launched, isEmpty);
      await tester.tap(find.text('Open'));
      await tester.pumpAndSettle();
      final expected = url == 'https://example.com/docs'
          ? [Uri.parse(url)]
          : <Uri>[];
      expect(launched, expected);
      expect(
        tester.widget<MarkdownBody>(find.byType(MarkdownBody)).onTapLink,
        isNotNull,
      );
      await tester.tap(find.text('Manual', findRichText: true));
      await tester.pumpAndSettle();
      expect(launched, [...expected, ...expected]);
      await tester.pumpWidget(const SizedBox());
    });
  }

  testWidgets('date follows locale changes without replacing the form', (
    tester,
  ) async {
    final platform = tester.binding.platformDispatcher;
    platform.localesTestValue = [const Locale('ja')];
    addTearDown(platform.clearLocalesTestValue);
    final client = TestClient();
    final hub = session(client);
    await tester.pumpWidget(
      MobileApp(links: const Stream.empty(), session: hub),
    );
    await tester.pumpAndSettle();
    client.scope = TestScope('one');
    client.onMessage(
      _message([
        {
          'id': 'root',
          'component': 'Text',
          'text': {
            '@call': 'formatDate',
            'args': {'value': '2026-12-19T12:00:00Z', 'format': 'MMMM EEEE'},
          },
        },
      ]),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('counter'));
    await tester.pumpAndSettle();
    final model = hub.contextForSurface(counterId);
    expect(find.text('12月 土曜日'), findsOneWidget);
    for (final language in ['en', 'ja']) {
      platform.localesTestValue = [Locale(language)];
      await tester.pumpAndSettle();
      expect(hub.contextForSurface(counterId), same(model));
      expect(
        find.text(language == 'ja' ? '12月 土曜日' : 'December Saturday'),
        findsOneWidget,
      );
    }
    await tester.pumpWidget(const SizedBox());
  });
}
