import "package:material_ui/material_ui.dart" as modern;

import 'dart:convert';
import 'dart:io';

import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:omochi_mobile/src/hub_session.dart';
import 'package:omochi_mobile/src/models.dart';

import 'mobile_rendering_test.dart' show session;
import 'scoped_renderer_test.dart' show TestClient, TestScope;
import 'support/renderer_fixture.dart';

dynamic fixture(String name) => jsonDecode(
  File('../../spec/fixtures/a2ui-v1/$name.json').readAsStringSync(),
);

Iterable<dynamic> catalogCases() sync* {
  for (final entry in fixture('catalog') as List) {
    yield entry;
    if (entry['root']['component'] == 'List') {
      final variant = jsonDecode(jsonEncode(entry));
      variant['expected'].first['@metadata']['extensions']['omochiMarkdown'] =
          true;
      yield variant;
    }
    for (final pattern in entry['patterns'] ?? const []) {
      final variant = jsonDecode(jsonEncode(entry));
      final check = variant['expected'].single['@checks'].single;
      check['condition']['args']['pattern'] = pattern;
      yield variant;
    }
  }
}

void main() {
  final basic = fixture('basic');
  testWidgets(
    'shared expressions resolve as typed action inputs and userMessage is text',
    (tester) async {
      final expressions = fixture('expressions') as List;
      final client = TestClient();
      final hub = session(client);
      await hub.startNative();
      final scope = TestScope('expressions');
      client.scope = scope;
      final input = {'@path': '/count'};
      const data = {
        'count': 42,
        'draft': 'Edited',
        'title': 'Hello',
        'form': {'text': 'Submitted'},
      };
      client.onMessage({
        'version': '1.0',
        'createSurface': {
          ...basic['initialMessages'][0]['createSurface'],
          'surfaceId': counterId,
          'dataModel': data,
          'components': [
            {
              'id': 'root',
              'component': 'Button',
              'child': 'label',
              'action': {
                'event': {
                  'name': 'save',
                  'userMessage': input,
                  'context': {
                    'input': input,
                    'expressions': [
                      for (final item in expressions) item['expected'],
                    ],
                  },
                },
              },
            },
            {'id': 'label', 'component': 'Text', 'text': 'Send'},
          ],
        },
      });
      expect(hub.error, isNull);
      final surface = hub.contextForSurface(counterId);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(body: A2uiSurface(surface: surface)),
        ),
      );
      for (final value in [42, true, false, 'hello']) {
        surface.dataModel.set('/count', value);
        await tester.pumpAndSettle();
        await tester.tap(find.text('Send'));
        await tester.pumpAndSettle();
        final action = scope.actions.last['action'];
        expect(action['userMessage'], '$value');
        expect(action['context']['input'], value);
        expect(action['context']['expressions'], [
          'Edited',
          'Hello',
          {'@path': 'literal', '@@call': 'text', 'path': 'plain', 'other': 3},
          [
            data['form'],
            {'call': 'literal', 'other': true},
          ],
          {'call': 'literal'},
        ]);
      }
      expect(hub.surfaceErrors, isEmpty);
      await tester.pumpWidget(const SizedBox());
      await hub.stopNative();
      hub.dispose();
    },
  );
  for (final (i, entry) in catalogCases().indexed) {
    testWidgets('shared catalog case $i renders metadata and checks', (
      tester,
    ) async {
      final hub = HubSession();
      hub.receive({
        'version': '1.0',
        'createSurface': {
          ...basic['initialMessages'][0]['createSurface'],
          'components': entry['expected'],
          'dataModel': {
            'items': [
              {'name': '**plain**'},
            ],
            'name': 'BAD',
            'input': 'BAD',
          },
        },
      });
      expect(hub.error, isNull);
      final model = hub.contextForSurface('main');
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(body: A2uiSurface(surface: model)),
        ),
      );
      await tester.pumpAndSettle();
      final root = (entry['expected'] as List).singleWhere(
        (c) => c['id'] == 'root',
      );
      if (root['component'] == 'List') {
        final extensions = entry['expected'].first['@metadata']['extensions'];
        final markdown = extensions['omochiMarkdown'] == true;
        final heading = find.text(
          markdown ? 'plain' : '**plain**',
          findRichText: true,
        );
        expect(heading, findsOneWidget);
        expect(find.text('1. '), findsOneWidget);
        expect(tester.getSemantics(heading).flagsCollection.isHeader, isTrue);
      } else if (root['component'] == 'CheckBox') {
        expect(find.text('OK'), findsOneWidget);
        final box = tester.widget<modern.Checkbox>(
          find.byType(modern.Checkbox),
        );
        expect(box.value, isFalse);
      } else if (root['component'] == 'ChoicePicker') {
        expect(find.text('S'), findsOneWidget);
        final group = tester.widget<modern.RadioGroup<String>>(
          find.byType(modern.RadioGroup<String>),
        );
        expect(group.groupValue, 's');
      } else if (root['value'] is Map && root['value']['@call'] != null) {
        final input = tester.widget<modern.TextField>(
          find.byType(modern.TextField),
        );
        expect(input.controller?.text, 'OK');
      } else if (entry['root']['props']['isValid'] is bool) {
        final props = entry['root']['props'];
        final input = find.byType(modern.TextField);
        await tester.enterText(input, 'edited');
        await tester.pumpAndSettle();
        final error = tester
            .widget<modern.TextField>(input)
            .decoration
            ?.errorText;
        if (props['isValid'] as bool) {
          expect(error, isNull);
        } else {
          expect(error, isNotNull);
          final errors = props['validationErrors'] as List;
          if (errors.isNotEmpty) expect(error, contains(errors.first));
        }
      } else {
        final input = find.byType(modern.TextField);
        final path = root['value']['@path'] as String;
        // The other two checks in the combined case are constant successes.
        // Verify their wire names, then exercise the live regex as usual.
        final checks = root['@checks'] as List;
        final declared = entry['root']['props']['checks'] as List?;
        expect(
          checks.map((c) => c['condition']['@call']),
          declared?.map((c) => c['condition']['call']) ?? ['regex'],
        );
        final condition = checks.singleWhere(
          (c) => c['condition']['@call'] == 'regex',
        )['condition'];
        final pattern = condition['args']['pattern'] as String;
        final regex = RegExp(pattern, unicode: true);
        // Exercise the mounted check against an independent ECMAScript
        // matcher. An optional unanchored group can match every input.
        final samples = [
          'valid',
          '{abc}',
          '\t',
          'BAD',
          '1234567890',
          r'\Ab',
          'かな',
          'カタカナ',
          '123abc',
          'a~~',
          '１２３abc',
          'cat',
          'かなX',
          '<',
          '😀',
          '[ABC]',
          '-',
          '-./0',
          'a' * 512,
          'a' * 513,
        ];
        final valid = samples.where(regex.hasMatch);
        final invalid = samples.where((s) => !regex.hasMatch(s));
        expect(
          valid,
          isNotEmpty,
          reason: 'Add an accepted sample for $pattern',
        );
        for (final sample in {
          ...invalid.take(1),
          valid.first,
          '１２３abc',
          if (pattern.contains('512')) ...['a' * 512, 'a' * 513],
        }) {
          await tester.enterText(input, sample);
          await tester.pumpAndSettle();
          expect(
            tester.widget<modern.TextField>(input).decoration?.errorText,
            regex.hasMatch(sample) ? isNull : isNotNull,
            reason: '$pattern with $sample',
          );
          expect(model.dataModel.get(path), sample);
        }
      }
      expect(hub.surfaceErrors, isEmpty);
      await tester.pumpWidget(const SizedBox());
      hub.dispose();
    });
  }
  testWidgets('submit edited gap through SDK confirmation messages', (
    tester,
  ) async {
    final sample = (fixture('data-model') as List).singleWhere(
      (item) => item['name'] == 'submit a list with multiple gaps and confirm all rows except the first gap',
    );
    final client = TestClient();
    final hub = session(client);
    await hub.startNative();
    addTearDown(() async {
      await hub.stopNative();
      hub.dispose();
    });
    final scope = TestScope('gaps');
    client.scope = scope;
    void replay(List messages) {
      for (final message in messages) {
        final key = (message as Map).keys.singleWhere(
          (key) => key != 'version',
        );
        client.onMessage({
          'version': message['version'],
          key: {...message[key], 'surfaceId': counterId},
        });
        expect(hub.error, isNull);
      }
    }

    replay(sample['initialMessages']);
    final surface = hub.contextForSurface(counterId);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(body: A2uiSurface(surface: surface)),
      ),
    );
    await tester.pumpAndSettle();
    final fields = find.byType(modern.TextField);
    expect(fields, findsNWidgets(3));
    await tester.enterText(fields.first, 'Tea');
    await tester.pumpAndSettle();
    expect(fields, findsNWidgets(6));
    await tester.enterText(fields.at(3), 'Edited');
    await tester.pumpAndSettle();
    expect(surface.dataModel.get('/profile/rows/1/detail/name'), 'Edited');
    replay(sample['messages']);
    await tester.pumpAndSettle();
    expect(fields, findsNothing);
    expect(scope.actions, isEmpty);
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    expect(
      scope.actions.single['action']['context']['input'],
      sample['expectedInputs']['rows'],
    );
    expect(hub.surfaceErrors, isEmpty);
    await tester.pumpWidget(const SizedBox());
  });

  for (final (i, entry) in (fixture('data-model') as List).indexed) {
    test('shared data-model updates $i preserve edits and replacements', () {
      final hub = HubSession();
      addTearDown(hub.dispose);
      hub.receive({
        'version': '1.0',
        'createSurface': {
          ...basic['initialMessages'][0]['createSurface'],
          'dataModel': <String, dynamic>{
            ...entry['before'],
            if (entry.containsKey('locals'))
              r'$local': {
                for (final local in (entry['locals'] as Map).entries)
                  local.key: local.value['initial'],
              },
          },
        },
      });
      expect(hub.error, isNull);
      final edits = entry['edit'];
      for (final message in [
        if (edits is List) ...edits else ?edits,
        ...entry['messages'],
      ]) {
        hub.receive(message);
        expect(hub.error, isNull);
      }
      final model = hub.contextForSurface('main').dataModel.get('/') as Map;
      if (entry.containsKey('expectedInputs')) {
        final key = entry.containsKey('expectedKey')
            ? entry['expectedKey']
            : 'inputs';
        expect(key == null ? model : model[key], entry['expectedInputs']);
      } else {
        expect(model, entry['after']);
      }
    });
  }
  test(
    'reject RPC and mismatched operations before changing a live surface',
    () {
      final hub = HubSession();
      addTearDown(hub.dispose);
      hub.receive(basic['initialMessages'][0]);
      final model = hub.contextForSurface('main');
      for (final message in [
        {
          'version': 'v0.9',
          'deleteSurface': {'surfaceId': 'main'},
        },
        {
          'version': '1.0',
          'callRendererFunction': {'surfaceId': 'main'},
        },
        {
          'version': '1.0',
          'updateDataModel': {'surfaceId': 'main', 'path': '/x'},
        },
      ]) {
        final count = hub.log.where((e) => e.direction == 'ERROR').length;
        hub.receive(message);
        expect(
          hub.log.where((e) => e.direction == 'ERROR'),
          hasLength(count + 1),
        );
        expect(hub.contextForSurface('main'), same(model));
      }
    },
  );
  final snapshot = fixture('snapshot');
  test('resetting the form preserves an unsent local edit', () {
    final hub = HubSession();
    addTearDown(hub.dispose);
    final messages = snapshot['messages'] as List;
    for (final message in messages.take(messages.length - 1)) {
      hub.receive(message);
    }
    final data = hub.contextForSurface('main').dataModel;
    final edit = snapshot['clientEdit'];
    expect(data.get(edit['path']), isNot(edit['value']));
    data.set(edit['path'], edit['value']);
    hub.receive(messages.last);
    expect(hub.error, isNull);
    expect(data.get(r'/$local/form'), 'reset');
    expect(data.get(edit['path']), edit['value']);
  });
  for (final (i, message) in (fixture('invalid')['state'] as List).indexed) {
    test('reject invalid state $i before updating the live model', () {
      final hub = HubSession();
      addTearDown(hub.dispose);
      for (final m in snapshot['messages']) {
        hub.receive(m);
      }
      expect(hub.error, isNull);
      final model = hub.contextForSurface('main');
      final root = model.componentsModel.get('root');
      hub.receive(message);
      expect(hub.error, isNotNull);
      expect(hub.surfaceIds, ['main']);
      expect(model.dataModel.get('/'), snapshot['expectedData']);
      expect(model.componentsModel.get('root'), same(root));
    });
  }
  for (final style in [null, 'none', 'ordered', 'unordered']) {
    testWidgets(
      '$style object rows preserve repeated children, indices and actions',
      (tester) async {
        final client = TestClient();
        final hub = session(client);
        await hub.startNative();
        final scope = TestScope('rows');
        client.scope = scope;
        final rows = {
          '42': {'name': 'Tea', 'offset': 3},
          'a/b': {'name': 'Water'},
        };
        client.onMessage({
          'version': '1.0',
          'createSurface': {
            'surfaceId': counterId,
            'catalogId': snapshot['messages'][0]['createSurface']['catalogId'],
            'dataModel': {'items': rows},
            'components': [
              {
                'id': 'root',
                'component': 'List',
                if (style != null)
                  '@metadata': {
                    'extensions': {'omochiListStyle': style},
                  },
                'children': {'path': '/items', 'componentId': 'row'},
              },
              {
                'id': 'row',
                'component': 'Row',
                'align': 'stretch',
                'children': ['star', 'pick', 'star'],
              },
              {'id': 'star', 'component': 'Text', 'text': '★'},
              {
                'id': 'label',
                'component': 'Text',
                'text': {'@path': 'name'},
              },
              {
                'id': 'pick',
                'component': 'Button',
                'child': 'label',
                'action': {
                  'event': {
                    'name': 'choose',
                    'userMessage': {'@path': 'name'},
                    'context': {
                      'position': {
                        '@call': '@index',
                        'args': {
                          'offset': {'@path': 'offset'},
                        },
                      },
                    },
                  },
                },
              },
            ],
          },
        });
        expect(hub.error, isNull);
        final model = hub.contextForSurface(counterId);
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: SizedBox(width: 360, child: A2uiSurface(surface: model)),
            ),
          ),
        );
        await tester.pumpAndSettle();
        expect(find.text('★'), findsNWidgets(4));
        expect(find.text('Water'), findsOneWidget);
        await tester.tap(find.text('Tea'));
        await tester.pumpAndSettle();
        expect(scope.actions.single['action']['context']['position'], 3);
        expect(scope.actions.single['action']['userMessage'], 'Tea');
        await tester.tap(find.text('Water'));
        await tester.pumpAndSettle();
        expect(scope.actions, hasLength(1));
        model.dataModel.set('/items', {
          'a/b': {'name': 'Water', 'offset': 1},
          '42': rows['42'],
        });
        await tester.pumpAndSettle();
        await tester.tap(find.text('Tea'));
        await tester.pumpAndSettle();
        expect(scope.actions.last['action']['context']['position'], 4);
        await tester.pumpWidget(const SizedBox());
        await hub.stopNative();
        hub.dispose();
      },
    );
  }

  for (final vacant in [true, false]) {
    testWidgets(
      'a field can keep typing after editing its row (vacant: $vacant)',
      (tester) async {
        final hub = HubSession();
        addTearDown(hub.dispose);
        hub.receive({
          'version': '1.0',
          'createSurface': {
            'surfaceId': counterId,
            'catalogId': snapshot['messages'][0]['createSurface']['catalogId'],
            'components': [
              {
                'id': 'root',
                'component': 'List',
                'children': {'path': '/groups', 'componentId': 'row'},
              },
              {
                'id': 'row',
                'component': 'Column',
                'children': ['note', 'selection'],
              },
              {
                'id': 'note',
                'component': 'TextField',
                'label': 'Note',
                if (!vacant) 'variant': 'number',
                'value': {'@path': vacant ? 'note' : '.'},
              },
              {
                'id': 'selection',
                'component': 'TextField',
                'label': 'Selection',
                'value': {'@path': '/selection'},
              },
            ],
            'dataModel': {
              'groups': [vacant ? null : '0'],
              'selection': 'initial',
            },
          },
        });
        expect(hub.error, isNull);
        final surface = hub.contextForSurface(counterId);
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(body: A2uiSurface(surface: surface)),
          ),
        );
        await tester.pumpAndSettle();
        final fields = tester.widgetList<modern.TextField>(
          find.byType(modern.TextField),
        );
        final note = fields.first.onChanged!;
        final selection = fields.last.onChanged!;
        final model = surface.dataModel;
        final path = vacant ? '/groups/0/note' : '/groups/0';
        final first = vacant ? 'a' : '1';
        final next = vacant ? 'ab' : '12';
        selection('memo');
        expect(model.get('/selection'), 'memo');
        note(first);
        expect(model.get(path), first);
        expect(model.get('/selection'), 'initial');

        // A new patch can land before Flutter renders the locally changed row.
        hub.receive({
          'version': '1.0',
          'updateDataModel': {
            'surfaceId': counterId,
            'path': '/progress',
            'value': 1,
          },
        });
        expect(hub.error, isNull);
        selection('late');
        note(next);
        expect(model.get('/selection'), 'initial');
        expect(model.get(path), next);
        await tester.pumpWidget(const SizedBox());
      },
    );
  }

  for (final style in [null, 'ordered', 'unordered']) {
    testWidgets('$style horizontal List gives weighted rows natural width', (
      tester,
    ) async {
      final hub = HubSession();
      addTearDown(hub.dispose);
      hub.receive({
        'version': '1.0',
        'createSurface': {
          'surfaceId': counterId,
          'catalogId': snapshot['messages'][0]['createSurface']['catalogId'],
          'components': [
            {
              'id': 'root',
              'component': 'List',
              'direction': 'horizontal',
              'children': ['row'],
              if (style != null)
                '@metadata': {
                  'extensions': {'omochiListStyle': style},
                },
            },
            {
              'id': 'row',
              'component': 'Row',
              'children': ['text'],
            },
            {
              'id': 'text',
              'component': 'Text',
              'text': 'Weighted',
              'weight': 1,
            },
          ],
        },
      });
      expect(hub.error, isNull);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: Center(
              child: SizedBox(
                width: 360,
                height: 80,
                child: A2uiSurface(surface: hub.contextForSurface(counterId)),
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      final width = tester.getSize(find.text('Weighted')).width;
      expect(width, greaterThan(0));
      expect(width, lessThan(180));
      await tester.pumpWidget(const SizedBox());
    });

    testWidgets('$style List honors end alignment for unequal labels', (
      tester,
    ) async {
      final hub = HubSession();
      addTearDown(hub.dispose);
      hub.receive({
        'version': '1.0',
        'createSurface': {
          'surfaceId': counterId,
          'catalogId': snapshot['messages'][0]['createSurface']['catalogId'],
          'components': [
            {
              'id': 'root',
              'component': 'List',
              'align': 'end',
              'children': ['short', 'long'],
              if (style != null)
                '@metadata': {
                  'extensions': {'omochiListStyle': style},
                },
            },
            {'id': 'short', 'component': 'Text', 'text': 'Tea'},
            {'id': 'long', 'component': 'Text', 'text': 'Watermelon'},
          ],
        },
      });
      expect(hub.error, isNull);
      final model = hub.contextForSurface(counterId);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SizedBox(width: 360, child: A2uiSurface(surface: model)),
          ),
        ),
      );
      await tester.pumpAndSettle();
      for (final label in ['Tea', 'Watermelon']) {
        expect(tester.getTopRight(find.text(label)).dx, 360);
      }
      await tester.pumpWidget(const SizedBox());
    });
  }

  testWidgets('object templates resolve tab children in their own row', (
    tester,
  ) async {
    final hub = HubSession();
    hub.receive({
      'version': '1.0',
      'createSurface': {
        'surfaceId': 'main',
        'catalogId': snapshot['messages'][0]['createSurface']['catalogId'],
        'components': [
          {
            'id': 'root',
            'component': 'Column',
            'children': {'path': '/items', 'componentId': 'tabs'},
          },
          {
            'id': 'tabs',
            'component': 'Tabs',
            'tabs': [
              {'title': 'Name', 'child': 'name'},
              {'title': 'Price', 'child': 'price'},
            ],
          },
          {
            'id': 'name',
            'component': 'Text',
            'text': {'@path': 'name'},
          },
          {
            'id': 'price',
            'component': 'Text',
            'text': {'@path': 'price'},
          },
        ],
        'dataModel': {
          'items': {
            'a/b': {'name': 'Tea', 'price': '120'},
            'b': {'name': 'Water', 'price': '100'},
          },
        },
      },
    });
    expect(hub.error, isNull);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: A2uiSurface(surface: hub.contextForSurface('main')),
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('Tea'), findsOneWidget);
    await tester.tap(find.text('Price').last);
    await tester.pumpAndSettle();
    expect(find.text('100'), findsOneWidget);
    expect(find.text('Tea'), findsOneWidget);
    hub.contextForSurface('main').dataModel.set('/items/a~1b', null);
    await tester.pumpAndSettle();
    expect(find.text('100'), findsOneWidget);
    expect(find.text('Tea'), findsNothing);
    await tester.pumpWidget(const SizedBox());
    hub.dispose();
  });
  testWidgets(
    'Markdown images use the surface resolver and plain Text stays literal',
    (tester) async {
      final client = TestClient();
      final hub = session(client);
      await hub.startNative();
      final scope = TestScope('markdown');
      client.scope = scope;
      const uri = 'omochi://resources/icon';
      client.onMessage({
        'version': '1.0',
        'createSurface': {
          'surfaceId': counterId,
          'catalogId': snapshot['messages'][0]['createSurface']['catalogId'],
          'components': [
            {
              'id': 'root',
              'component': 'Column',
              'children': ['plain', 'log', 'icon'],
            },
            {'id': 'plain', 'component': 'Text', 'text': '**literal**'},
            {
              'id': 'log',
              'component': 'Text',
              '@metadata': {
                'extensions': {'omochiMarkdown': false},
              },
              'text': '![log](report.png) **failed**',
            },
            {
              'id': 'icon',
              'component': 'Text',
              '@metadata': {
                'extensions': {'omochiMarkdown': true},
              },
              'text': '![Icon]($uri)',
            },
          ],
        },
      });
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: A2uiSurface(surface: hub.contextForSurface(counterId)),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('**literal**'), findsOneWidget);
      expect(find.text('![log](report.png) **failed**'), findsOneWidget);
      expect(scope.images, [uri]);
      final surface = hub.contextForSurface(counterId);
      client.onMessage({
        'version': '1.0',
        'updateComponents': {
          'surfaceId': counterId,
          'components': [
            {
              'id': 'plain',
              'component': 'Text',
              'text': {'@path': '/label'},
            },
          ],
        },
      });
      for (final label in <Object>[
        ['a', 2],
        {'x': 1},
      ]) {
        surface.dataModel.set('/label', label);
        await tester.pumpAndSettle();
        expect(find.text(jsonEncode(label)), findsOneWidget);
        expect(surface.dataModel.get('/label'), label);
      }
      await tester.pumpWidget(const SizedBox());
      await hub.stopNative();
      hub.dispose();
    },
  );
  final actions = fixture('actions');
  testWidgets('1.0 action uses the active lease and omits all model metadata', (
    tester,
  ) async {
    final client = TestClient();
    final hub = session(client);
    await hub.startNative();
    client.show(TestScope('old'));
    final old = hub.contextForSurface(counterId);
    final scope = TestScope('new');
    client.scope = scope;
    for (final Json message in basic['initialMessages']) {
      final key = message.keys.singleWhere((k) => k != 'version');
      client.onMessage({
        ...message,
        key: {...message[key], 'surfaceId': counterId},
      });
    }
    expect(old.isDisposed, isTrue);
    final model = hub.contextForSurface(counterId);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(body: A2uiSurface(surface: model)),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('Hello'), findsOneWidget);
    model.dataModel.set(r'/$local/form/temperature', 75);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Run'));
    await tester.pumpAndSettle();
    expect(hub.surfaceErrors, isEmpty);
    final action = scope.actions.single;
    expect(action, {
      'version': '1.0',
      'action': {
        ...actions.single['action'],
        'surfaceId': counterId,
        'timestamp': action['action']['timestamp'],
      },
    });
    client.onRetract(channelOf(counterId));
    expect(hub.surfaceIds, isEmpty);
    await tester.pumpWidget(const SizedBox());
    await hub.stopNative();
    hub.dispose();
  });
  testWidgets(
    'inline 1.0 templates and null fields survive patches alongside another surface',
    (tester) async {
      final hub = HubSession();
      for (final m in surfaceMessages('sibling', [
        textComponent('root', 'Sibling'),
      ], {})) {
        hub.receive(m);
      }
      for (final Json message in snapshot['messages']) {
        hub.receive(message);
        expect(hub.error, isNull);
      }
      final model = hub.contextForSurface('main');
      expect(model.dataModel.get('/'), snapshot['expectedData']);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: Column(
              children: [
                for (final id in hub.surfaceIds)
                  Expanded(
                    child: A2uiSurface(surface: hub.contextForSurface(id)),
                  ),
              ],
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('tea'), findsOneWidget);
      expect(find.text('Sibling'), findsOneWidget);
      expect(find.text('water'), findsNothing);
      expect(hub.surfaceErrors, isEmpty);
      await tester.pumpWidget(const SizedBox());
      hub.dispose();
    },
  );
}
