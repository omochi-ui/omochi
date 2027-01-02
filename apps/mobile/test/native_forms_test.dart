import 'dart:convert';
import 'dart:io';

import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:a2ui_flutter/a2ui_flutter.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart' as modern;
import 'package:omochi_mobile/src/app.dart';
import 'package:omochi_mobile/src/form_drafts.dart';
import 'package:omochi_mobile/src/hub_session.dart';
import 'package:omochi_mobile/src/models.dart';
import 'package:omochi_mobile/src/wall_clock.dart';

import 'mobile_rendering_test.dart' show session;
import 'scoped_renderer_test.dart' show TestClient, TestScope;
import 'support/renderer_fixture.dart';

Json _create(List<Json> components, {Json data = const {}}) => {
  'version': '1.0',
  'createSurface': {
    'surfaceId': counterId,
    'catalogId':
        'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json',
    'components': components,
    'dataModel': data,
  },
};

// Two rows at every level would exceed the 10,000-node limit.
List<Json> _layers(String Function(int) path) => [
  for (var i = 0; i < 13; i++)
    {
      'id': 'layer$i',
      'component': 'Column',
      'children': {'componentId': 'layer${i + 1}', 'path': path(i)},
    },
  textComponent('layer13', 'Selected'),
];

Future<void> _mount(WidgetTester tester, HubSession hub) async {
  expect(hub.error, isNull);
  await tester.pumpWidget(
    MaterialApp(
      localizationsDelegates: const [
        modern.GlobalMaterialLocalizations.delegate,
      ],
      home: Scaffold(
        body: A2uiSurface(surface: hub.contextForSurface(counterId)),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

Future<void> _pickTime(
  WidgetTester tester, {
  required int hour,
  required int minute,
  bool date = false,
}) async {
  await tester.tap(
    find.byIcon(date ? modern.Icons.calendar_today : modern.Icons.access_time),
  );
  await tester.pumpAndSettle();
  if (date) {
    final calendar = tester.element(find.byType(modern.DatePickerDialog));
    await tester.tap(
      find.text(modern.MaterialLocalizations.of(calendar).okButtonLabel),
    );
    await tester.pumpAndSettle();
  }
  final clock = tester.element(find.byType(modern.TimePickerDialog));
  Navigator.of(clock).pop(modern.TimeOfDay(hour: hour, minute: minute));
  await tester.pumpAndSettle();
}

void main() {
  group('draft ownership', _ownershipTests);
  for (final (nested, change) in [
    (true, 'none'),
    (false, 'none'),
    (false, 'title'),
    (false, 'confirm title'),
    (false, 'list'),
    (false, 'map'),
    (false, 'absent'),
    (false, 'nullable'),
  ]) {
    testWidgets('array row drafts (nested=$nested, change=$change)', (
      tester,
    ) async {
      final client = TestClient();
      final hub = session(client);
      await tester.pumpWidget(
        MobileApp(links: const Stream.empty(), session: hub),
      );
      await tester.pumpAndSettle();
      void replay(bool fresh) {
        client.scope = TestScope(fresh ? 'new' : 'old');
        client.onMessage(
          _create(
            [
              {
                'id': 'root',
                'component': 'Column',
                'children': {
                  'componentId': nested ? 'inner' : 'row',
                  'path': '/groups',
                },
              },
              if (nested)
                {
                  'id': 'inner',
                  'component': 'Column',
                  'children': {'componentId': 'row', 'path': 'rows'},
                },
              {
                'id': 'row',
                'component': 'Column',
                'children': ['note', 'title'],
              },
              for (final name in ['note', 'title'])
                {
                  'id': name,
                  'component': 'TextField',
                  'label': name,
                  'value': {'@path': name},
                },
            ],
            data: {
              'groups': [
                if (nested)
                  for (final id in fresh ? ['B', 'A'] : ['A', 'B'])
                    {
                      'id': id,
                      'rows': {
                        'x': {'note': 'before', 'title': 'original'},
                      },
                    }
                else
                  {
                    'note': 'before',
                    'title': fresh && change == 'confirm title'
                        ? 'edited title'
                        : 'original',
                    'list': [
                      'red',
                      {'color': 'green'},
                    ],
                    if (change == 'nullable' && !fresh) 'nullable': null,
                    'map': {
                      if (change == 'map' && fresh) 'b': null,
                      'a': ['red'],
                      if (change != 'map' || !fresh) 'b': null,
                    },
                  },
              ],
            },
          ),
        );
      }

      replay(false);
      await tester.pumpAndSettle();
      await tester.tap(find.text('counter'));
      await tester.pumpAndSettle();
      final fields = find.byType(modern.TextField);
      await tester.enterText(fields.at(0), 'unsaved');
      await tester.pumpAndSettle();
      await tester.enterText(fields.at(1), 'edited title');
      await tester.pumpAndSettle();
      if (change != 'none') {
        client.onMessage({
          'version': '1.0',
          'updateDataModel': {
            'surfaceId': counterId,
            'path': change == 'confirm title'
                ? '/groups/0/title'
                : '/groups/0/$change',
            'value': switch (change) {
              'title' => 'original',
              'confirm title' => 'edited title',
              'list' => [
                'red',
                {'color': 'green'},
              ],
              'map' => {
                'b': null,
                'a': ['red'],
              },
              _ => null,
            },
          },
        });
        await tester.pumpAndSettle();
        expect(
          hub.contextForSurface(counterId).dataModel.get('/groups/0/note'),
          'unsaved',
        );
      }
      client.onRetract(channelOf(counterId));
      await tester.pumpAndSettle();
      replay(true);
      await tester.pumpAndSettle();
      final base = nested ? '/groups/0/rows/x' : '/groups/0';
      expect(
        hub.skippedDrafts(counterId),
        nested ? ['$base/note', '$base/title'] : isEmpty,
      );
      expect(hub.canRestore(counterId), !nested);
      await tester.tap(
        find.text(nested ? 'Use current values' : 'Restore edits'),
      );
      await tester.pumpAndSettle();
      final data = hub.contextForSurface(counterId).dataModel;
      expect(data.get('$base/note'), nested ? 'before' : 'unsaved');
      expect(
        data.get('$base/title'),
        nested || change == 'title' ? 'original' : 'edited title',
      );
      await tester.pumpWidget(const SizedBox());
    });
  }

  for (final (scenario, direct, swapped, identity, patch) in [
    for (final name in [
      'split',
      'relative',
      'map',
      'reordered components',
      'null',
      'removed',
      'progress',
      'destination',
    ])
      (name, false, false, 'id', null),
    ('swapped', false, true, 'id', null),
    ('direct', true, false, 'id', null),
    ('direct swapped', true, true, 'id', null),
    ('reconnect B', true, false, 'id', true),
    for (final key in ['id', 'name'])
      for (final change in [true, false])
        (
          'direct ${change ? "changed" : "repeated"} $key',
          true,
          false,
          key,
          change,
        ),
  ]) {
    testWidgets('replay preserves safe drafts for $scenario', (tester) async {
      final client = TestClient();
      final hub = session(client);
      await tester.pumpWidget(
        MobileApp(links: const Stream.empty(), session: hub),
      );
      await tester.pumpAndSettle();
      final map = scenario == 'map';
      final array = swapped && !direct;
      final reassign = patch == true;
      final reconnectB = scenario == 'reconnect B';
      final progress = scenario == 'progress';
      final relative = map || array || scenario == 'relative';
      final path = direct
          ? '/items/0/note'
          : progress
          ? r'/$local/note'
          : relative
          ? 'note'
          : '/note';
      final absolute = map
          ? '/items/b/note'
          : array || direct
          ? '/items/0/note'
          : progress
          ? path
          : '/note';
      Json status(bool fresh) => {
        'id': 'progress',
        'component': 'Text',
        'text': fresh ? '1 completed' : '0 completed',
      };
      Json form(bool fresh) => _create(
        [
          {
            'id': 'root',
            'component': 'Column',
            'children': [map || array ? 'rows' : 'note', 'progress', 'send'],
          },
          if (map || array)
            {
              'id': 'rows',
              'component': 'Column',
              'children': {'componentId': 'note', 'path': '/items'},
            },
          {
            'id': 'note',
            'component': 'TextField',
            'label': 'Note',
            'value': {'@path': path},
          },
          status(fresh && progress),
          {
            'id': 'send',
            'component': 'Button',
            'child': 'label',
            'action': {
              'event': {
                'name': fresh && scenario == 'destination' ? 'other' : 'save',
                if (direct)
                  'context': {
                    'input': {'@path': '/items/0'},
                  },
              },
            },
          },
          {'id': 'label', 'component': 'Text', 'text': 'Save'},
        ],
        data: {
          if (map)
            'items': {
              'b': {'note': 'before'},
            },
          if (array || direct)
            'items': [
              {
                identity: fresh && (swapped || reconnectB) ? 2 : 1,
                'note': 'before',
              },
              {
                identity: fresh && (swapped || reconnectB) ? 1 : 2,
                'note': 'before',
              },
            ],
          if (progress) r'$local': {'note': 'before'},
          if (!map &&
              !array &&
              !direct &&
              !progress &&
              !(fresh && scenario == 'removed'))
            'note': ['null', 'removed'].contains(scenario) ? null : 'before',
        },
      );
      client.scope = TestScope('old');
      client.onMessage(form(false));
      await tester.pumpAndSettle();
      await tester.tap(find.text('counter'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(modern.TextField).first, 'unsaved');
      await tester.pumpAndSettle();
      if (progress) {
        client.onMessage({
          'version': '1.0',
          'updateComponents': {
            'surfaceId': counterId,
            'components': [status(true)],
          },
        });
        await tester.pumpAndSettle();
      }
      expect(
        hub.contextForSurface(counterId).dataModel.get(absolute),
        'unsaved',
      );
      if (patch != null) {
        for (final index in [0, 1]) {
          client.onMessage({
            'version': '1.0',
            'updateDataModel': {
              'surfaceId': counterId,
              'path': '/items/$index/$identity',
              'value': reassign ? 2 - index : 1 + index,
            },
          });
        }
        await tester.pumpAndSettle();
      }
      if (patch != null) {
        final expected = reassign ? 'before' : 'unsaved';
        final field = tester.widget<modern.TextField>(
          find.byType(modern.TextField).first,
        );
        expect(field.controller!.text, expected);
        expect(
          hub.contextForSurface(counterId).dataModel.get(absolute),
          expected,
        );
        await tester.tap(find.text('Save'));
        await tester.pumpAndSettle();
        expect(client.scope!.actions.last['action']['context']['input'], {
          identity: reassign ? 2 : 1,
          'note': expected,
        });
      }
      if (reassign) {
        await tester.enterText(find.byType(modern.TextField).first, 'for B');
        await tester.pumpAndSettle();
        expect(
          hub.contextForSurface(counterId).dataModel.get(absolute),
          'for B',
        );
      }
      client.onRetract(channelOf(counterId));
      await tester.pumpAndSettle();
      client.scope = TestScope('new');
      final replay = form(true);
      if (scenario == 'reordered components') {
        final nodes = replay['createSurface']['components'] as List;
        for (final node in nodes.cast<Map>()) {
          if (node.containsKey('label')) node['label'] = node.remove('label');
        }
      }
      if (scenario == 'split') {
        final components = replay['createSurface'].remove('components');
        final data = replay['createSurface'].remove('dataModel');
        for (final frame in [
          replay,
          {
            'version': '1.0',
            'updateComponents': {
              'surfaceId': counterId,
              'components': components,
            },
          },
        ]) {
          client.onMessage(frame);
          await tester.pumpAndSettle();
          expect(find.text('Use current values'), findsNothing);
          expect(find.textContaining('Cannot restore'), findsNothing);
          expect(find.text('Restore edits'), findsNothing);
          expect(hub.skippedDrafts(counterId), isEmpty);
          hub.reviewInput(counterId, restore: false);
          expect(hub.needsReview(counterId), isTrue);
        }
        await tester.tap(find.text('Discard edits'));
        await tester.pumpAndSettle();
        await tester.tap(find.text('Cancel'));
        await tester.pumpAndSettle();
        client.onMessage({
          'version': '1.0',
          'updateDataModel': {
            'surfaceId': counterId,
            'path': '/',
            'value': data,
          },
        });
      } else {
        client.onMessage(replay);
      }
      await tester.pumpAndSettle();
      if (scenario == 'reordered components') {
        expect(hub.canRestore(counterId), isTrue);
        final initial = hub.contextForSurface(counterId);
        // The prefix root → label → send → label requires a detached model.
        for (final components in [
          [
            {
              'id': 'root',
              'component': 'Column',
              'children': ['label'],
            },
            {
              'id': 'label',
              'component': 'Column',
              'children': ['send'],
            },
            {'id': 'send', 'component': 'Text', 'text': 'Pending'},
          ],
          replay['createSurface']['components'],
        ]) {
          client.onMessage({
            'version': '1.0',
            'updateComponents': {
              'surfaceId': counterId,
              'components': components,
            },
          });
          await tester.pumpAndSettle();
          expect(hub.awaitingDraftData(counterId), isFalse);
        }
        expect(initial.isDisposed, isTrue);
      }
      final skipped =
          reassign && !reconnectB ||
          swapped ||
          ['removed', 'destination'].contains(scenario);
      expect(hub.skippedDrafts(counterId), skipped ? [absolute] : isEmpty);
      expect(hub.canRestore(counterId), !skipped);
      await tester.tap(
        find.text(skipped ? 'Use current values' : 'Restore edits'),
      );
      await tester.pumpAndSettle();
      expect(
        hub.contextForSurface(counterId).dataModel.get(absolute),
        skipped
            ? scenario == 'removed'
                  ? null
                  : 'before'
            : reconnectB
            ? 'for B'
            : 'unsaved',
      );
      if (direct) {
        final data = hub.contextForSurface(counterId).dataModel;
        expect(data.get('/items/0/$identity'), swapped || reconnectB ? 2 : 1);
        expect(data.get('/items/1/note'), 'before');
        if (reconnectB) {
          client.onMessage({
            'version': '1.0',
            'updateDataModel': {
              'surfaceId': counterId,
              'path': '/items/0/id',
              'value': 3,
            },
          });
          await tester.pumpAndSettle();
          expect(data.get(absolute), 'before');
        }
      }
      await tester.pumpWidget(const SizedBox());
    });
  }

  for (final scenario in [
    '33rd field',
    'large ID',
    'large unkeyed row',
    'shared path',
    'server restores edited ID',
    'server confirms edited ID',
    'missing note',
    'null note',
  ]) {
    testWidgets('live row rollback for $scenario', (tester) async {
      final client = TestClient();
      final hub = session(client);
      await hub.startNative();
      final extra = [
        if (scenario == '33rd field')
          for (var i = 0; i < 32; i++) 'field$i',
      ];
      if (extra.isNotEmpty) {
        tester.view.physicalSize = const Size(2400, 14000);
        addTearDown(tester.view.resetPhysicalSize);
      }
      final alias = scenario == 'shared path';
      final resetId = scenario == 'server restores edited ID';
      final rowId = resetId ? 'A' : 'B';
      final confirmId = scenario == 'server confirms edited ID';
      final inputs = [
        'note',
        if (alias) 'alias',
        if (resetId || confirmId) 'identity',
      ];
      const note = '/items/0/note';
      final original = {
        if (scenario != 'missing note')
          'note': scenario == 'null note' ? null : 'before',
      };
      Json form(bool fresh) => _create(
        [
          {
            'id': 'root',
            'component': 'Column',
            'children': [...inputs, 'send', ...extra],
          },
          for (final name in [...inputs, ...extra])
            {
              'id': name,
              'component': 'TextField',
              'label': name,
              'value': {
                '@path': name == 'identity'
                    ? '/items/0/id'
                    : extra.contains(name)
                    ? '/$name'
                    : note,
              },
            },
          buttonComponent(
            'send',
            'label',
            'save',
            context: {
              'input': {'@path': '/items/0'},
            },
          ),
          textComponent('label', 'Save'),
        ],
        data: {
          for (final name in extra) name: 'original',
          'items': [
            {
              ...original,
              if (fresh)
                'id': rowId
              else if (scenario == 'large ID')
                'id': 'A' * 32768
              else if (scenario != 'large unkeyed row')
                'id': 'A',
              if (scenario == 'large unkeyed row') 'padding': 'x' * 32768,
            },
          ],
        },
      );
      client.scope = TestScope('old');
      client.onMessage(form(false));
      await _mount(tester, hub);
      final fields = find.byType(modern.TextField);
      for (var i = 0; i < extra.length; i++) {
        await tester.enterText(fields.at(i + 1), 'edited');
      }
      if (resetId) await tester.enterText(fields.at(1), 'B');
      final draft = resetId ? 'for B' : 'for A';
      await tester.enterText(fields.first, draft);
      if (confirmId) await tester.enterText(fields.at(1), 'B');
      if (alias) await tester.enterText(fields.at(1), 'still for A');
      await tester.pumpAndSettle();
      final model = hub.contextForSurface(counterId).dataModel;
      expect(model.get(note), alias ? 'still for A' : draft);
      if (resetId || confirmId) expect(model.get('/items/0/id'), 'B');
      final stale = tester
          .widget<FilledButton>(find.widgetWithText(FilledButton, 'Save'))
          .onPressed!;
      client.onMessage({
        'version': '1.0',
        'updateDataModel': {
          'surfaceId': counterId,
          'path': '/items/0/id',
          'value': rowId,
        },
      });
      stale();
      await tester.pumpAndSettle();
      expect(client.scope!.actions, isEmpty);
      expect(model.get(note), original['note']);
      expect(model.hasPath(note), original.containsKey('note'));
      expect(
        tester.widget<modern.TextField>(fields.first).controller!.text,
        original['note'] ?? '',
      );
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();
      final input = client.scope!.actions.single['action']['context']['input'];
      expect(input, form(true)['createSurface']['dataModel']['items'][0]);
      if (extra.isNotEmpty) {
        await tester.enterText(fields.first, 'for B');
        await tester.pumpWidget(const SizedBox());
        client.onRetract(channelOf(counterId));
        client.scope = TestScope('new');
        client.onMessage(form(true));
        expect(hub.skippedDrafts(counterId), ['…']);
        hub.reviewInput(counterId, restore: true);
        final restored = hub.contextForSurface(counterId).dataModel;
        expect(restored.get(note), 'before');
        for (final name in extra) {
          expect(restored.get('/$name'), 'edited');
        }
      }
      await tester.pumpWidget(const SizedBox());
      await hub.stopNative();
      hub.dispose();
    });
  }

  for (final (scenario, fields, initial, sibling) in [
    ('appended item', ['extra/0'], {'extra': []}, null),
    ('null parent', ['extra/desc'], {'extra': null}, null),
    ('missing parent', ['extra/desc'], <String, dynamic>{}, null),
    (
      'two writes',
      ['extra/1', 'extra/3/value'],
      {
        'extra': [null],
      },
      null,
    ),
    ('new map with sibling', ['extra/desc'], {'extra': null}, 'extra/server'),
    ('new list with sibling', ['extra/0'], {'extra': []}, 'extra/1'),
  ]) {
    testWidgets('restore the row structure after $scenario', (tester) async {
      final client = TestClient();
      final hub = session(client);
      await hub.startNative();
      client.scope = TestScope('old');
      client.onMessage(
        _create(
          [
            {
              'id': 'root',
              'component': 'Column',
              'children': [
                for (var i = 0; i < fields.length; i++) 'field$i',
                'send',
              ],
            },
            for (final (i, field) in fields.indexed)
              {
                'id': 'field$i',
                'component': 'TextField',
                'label': 'Note',
                'value': {'@path': '/items/0/$field'},
              },
            buttonComponent(
              'send',
              'label',
              'save',
              context: {
                'input': {'@path': '/items/0'},
              },
            ),
            textComponent('label', 'Save'),
          ],
          data: {
            'items': [
              {'id': 'A', ...initial},
              {'id': 'C', 'note': 'unchanged'},
            ],
          },
        ),
      );
      await _mount(tester, hub);
      for (final (i, field) in fields.indexed) {
        await tester.enterText(find.byType(modern.TextField).at(i), 'for A');
        await tester.pumpAndSettle();
        expect(
          hub.contextForSurface(counterId).dataModel.get('/items/0/$field'),
          'for A',
        );
      }
      void update(String field, String value) => client.onMessage({
        'version': '1.0',
        'updateDataModel': {
          'surfaceId': counterId,
          'path': '/items/0/$field',
          'value': value,
        },
      });
      if (sibling != null) update(sibling, 'new');
      update('id', 'B');
      await tester.pumpAndSettle();
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();
      expect(client.scope!.actions.single['action']['context']['input'], {
        'id': 'B',
        ...initial,
        if (sibling == 'extra/server') 'extra': {'server': 'new'},
        if (sibling == 'extra/1') 'extra': [null, 'new'],
      });
      expect(
        hub.contextForSurface(counterId).dataModel.get('/items/1/note'),
        'unchanged',
      );
      await tester.pumpWidget(const SizedBox());
      await hub.stopNative();
      hub.dispose();
    });
  }

  for (final change in [
    'replace ID',
    'edit child then replace ID',
    'reset picker then replace ID',
    'reset child then reconnect',
    'reset both then reconnect',
    'edit child twice and reset both then reconnect',
    'reconnect',
    'confirm',
  ]) {
    testWidgets('partial selection patch before $change', (tester) async {
      final resetPicker = change == 'reset picker then replace ID';
      final reedit = change == 'edit child twice and reset both then reconnect';
      final resetBoth = change == 'reset both then reconnect' || reedit;
      final resetChild = change == 'reset child then reconnect';
      final childFirst = resetChild || resetBoth;
      final parentFirst = change == 'edit child then replace ID' || resetPicker;
      final replace = parentFirst || change == 'replace ID';
      final nested = childFirst || parentFirst;
      if (nested) {
        tester.view.physicalSize = const Size(1600, 2400);
        addTearDown(tester.view.resetPhysicalSize);
      }
      final client = TestClient();
      final hub = session(client);
      await hub.startNative();
      void replay(bool fresh) {
        client.scope = TestScope(fresh ? 'fresh' : 'old');
        client.onMessage(
          _create(
            [
              {
                'id': 'root',
                'component': 'List',
                'children': {'componentId': 'row', 'path': '/items'},
              },
              {
                'id': 'row',
                'component': 'Column',
                'children': ['picker', if (nested) 'field', 'save'],
              },
              {
                'id': 'picker',
                'component': 'ChoicePicker',
                'variant': 'multipleSelection',
                'options': [
                  for (final value in ['a', 'b', 'c', 'd', if (nested) 'e'])
                    {'label': value.toUpperCase(), 'value': value},
                ],
                'value': {'@path': 'choices'},
              },
              if (nested)
                {
                  'id': 'field',
                  'component': 'TextField',
                  'label': 'Second choice',
                  'value': {'@path': 'choices/1'},
                },
              buttonComponent(
                'save',
                'label',
                'save',
                context: {
                  'input': {'@path': '.'},
                },
              ),
              textComponent('label', 'Save'),
            ],
            data: {
              'items': [
                {
                  'id': 'A',
                  'choices': [fresh ? 'd' : 'a', 'b'],
                },
              ],
            },
          ),
        );
      }

      void update(String field, String value) => client.onMessage({
        'version': '1.0',
        'updateDataModel': {
          'surfaceId': counterId,
          'path': '/items/0/$field',
          'value': value,
        },
      });

      replay(false);
      await _mount(tester, hub);
      final model = hub.contextForSurface(counterId).dataModel;
      Future<void> setChild(String value) async {
        await tester.enterText(find.byType(modern.TextField), value);
        await tester.pumpAndSettle();
      }

      Future<void> changeChoice(String from, String to) async {
        for (final label in [from, to]) {
          await tester.tap(find.text(label));
          await tester.pumpAndSettle();
        }
      }

      if (childFirst) {
        await setChild('c');
        await changeChoice('C', 'E');
        if (reedit) await setChild('d');
        await setChild('b');
      } else {
        await changeChoice('B', 'C');
        expect(model.get('/items/0/choices'), ['a', 'c']);
        if (nested) await setChild('e');
      }
      final second = childFirst
          ? 'b'
          : nested
          ? 'e'
          : 'c';
      expect(model.get('/items/0/choices'), ['a', second]);
      update('choices/0', 'd');
      expect(model.get('/items/0/choices'), ['d', second]);
      if (resetPicker || resetBoth) {
        await tester.pumpAndSettle();
        if (resetBoth) {
          await changeChoice('B', 'C');
        } else {
          await changeChoice('E', 'B');
        }
        expect(model.get('/items/0/choices'), ['d', resetBoth ? 'c' : 'b']);
      }
      if (replace) {
        update('id', 'B');
      } else {
        if (change == 'confirm') update('choices/1', 'c');
        await tester.pumpWidget(const SizedBox());
        client.onRetract(channelOf(counterId));
        replay(true);
        if (change == 'confirm') {
          expect(hub.needsReview(counterId), isFalse);
          await hub.stopNative();
          hub.dispose();
          return;
        }
        expect(hub.canRestore(counterId), !resetChild);
        if (hub.needsReview(counterId)) {
          hub.reviewInput(counterId, restore: !resetChild);
        }
        await _mount(tester, hub);
      }
      await tester.pumpAndSettle();
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();
      expect(client.scope!.actions.single['action']['context']['input'], {
        'id': replace ? 'B' : 'A',
        'choices': ['d', replace || resetChild ? 'b' : 'c'],
      });
      await tester.pumpWidget(const SizedBox());
      await hub.stopNative();
      hub.dispose();
    });
  }

  group('partial rollback', () {
    const base = '/items/0';
    late HubSession hub;
    late core.SurfaceModel surface;
    late core.DataModel model;
    late FormDrafts drafts;

    setUp(() async {
      final client = TestClient();
      hub = session(client);
      await hub.startNative();
      client.scope = TestScope('partial');
      client.onMessage(
        _create([
          {
            'id': 'root',
            'component': 'TextField',
            'label': 'Note',
            'value': {'@path': 'note'},
          },
        ]),
      );
      surface = hub.contextForSurface(counterId);
      model = surface.dataModel;
      drafts = FormDrafts();
    });

    tearDown(() async {
      await hub.stopNative();
      hub.dispose();
    });

    void begin(Object? extra) => model.set('/items', [
      {'id': 'A', 'extra': extra},
    ]);
    void edit(String key, Object value) => drafts.edit(
      counterId,
      surface,
      surface.componentsModel.get('root')!,
      '$base/$key',
      base,
      value,
    );
    void update(String key, Object? value) {
      final update = drafts.planUpdate(counterId, model, {
        'path': '$base/$key',
        'value': value,
      });
      model.set('/', update.data);
      update.commit();
    }

    for (final prefix in ['', '/record']) {
      test('restore checks confirmed owner at $prefix', () {
        final path = '$prefix/note';
        final owner = '$prefix/id';
        final model = core.DataModel()
          ..set(owner, 'A')
          ..set(path, 'before');
        final binding = draftBinding(model, '/', path);
        model.set(owner, 'B');
        expect(
          sameDraftRows(binding.rows, draftBinding(model, '/', path).rows),
          isFalse,
        );
      });
    }

    test('reconnect shares IDs separately from full row snapshots', () {
      final model = core.DataModel({
        'id': 'X' * 8192,
        'order': {
          'id': 'Y' * 8192,
          'groups': [{}, {}],
        },
      });
      final snapshots = <String, DraftRow>{};
      DraftBinding capture(String base) =>
          draftBinding(model, base, base, snapshots: snapshots);
      final first = capture('/order/groups/0').rows!;
      final second = capture('/order/groups/1').rows!;
      for (final path in ['/', '/order']) {
        expect(
          identical(first[path]!.identity, second[path]!.identity),
          isTrue,
        );
      }
      expect(first['/order']!.snapshot, isFalse);
      expect(capture('/order').rows!['/order']!.snapshot, isTrue);
      model.dispose();
    });

    test('restore counts a nested row only once in the parent snapshot', () {
      final model = core.DataModel({
        'groups': [
          {
            'rows': [
              {'padding': 'x' * 20000, 'name': 'before'},
            ],
          },
        ],
      });
      DraftBinding capture() => draftBinding(
        model,
        '/groups/0/rows/0',
        '/groups/0/rows/0/name',
        snapshots: {},
      );
      final saved = capture();
      expect(sameDraftRows(saved.rows, capture().rows), isTrue);
      model.set('/groups/0/rows/0/name', 'after');
      expect(sameDraftRows(saved.rows, capture().rows), isFalse);
      model.dispose();
    });

    test('opposite row owners cannot share a parent and child draft', () {
      for (final childFirst in [true, false]) {
        final state = FormDrafts();
        model.set('/choices', ['a', 'b']);
        void write(bool child, String base) => state.edit(
          counterId,
          surface,
          surface.componentsModel.get('root')!,
          child ? '/choices/1' : '/choices',
          base,
          child ? 'c' : ['x', 'c'],
        );
        write(childFirst, '/items/0');
        expect(
          () => write(!childFirst, '/items/1'),
          throwsA(isA<core.A2uiDataError>()),
        );
        write(!childFirst, '/items//0');
      }
    });

    test('a child edit can temporarily cancel its parent selection', () {
      begin(['a', 'b']);
      edit('extra', ['a', 'c']);
      edit('extra/1', 'b');
      update('extra/0', 'd');
      update('id', 'B');
      expect(model.get('$base/extra'), ['d', 'b']);
    });

    test(
      'resetting a parent keeps older child edits and removes newer ones',
      () {
        begin(['a', 'b', 'c']);
        edit('extra/1', 'old');
        edit('extra', ['a', 'x', 'y']);
        edit('extra/2', 'new');
        update('extra/0', 'd');
        edit('extra', ['d', 'old', 'c']);
        update('id', 'B');
        expect(model.get('$base/extra'), ['d', 'b', 'c']);
      },
    );

    for (final resetParent in [false, true]) {
      test(
        'a reset child predating its parent still rolls back (resetParent=$resetParent)',
        () {
          begin(['a', 'b']);
          edit('extra/1', 'c');
          edit('extra', ['a', 'e']);
          edit('extra/1', 'b');
          update('extra/0', 'd');
          if (resetParent) edit('extra', ['d', 'c']);
          update('id', 'B');
          expect(model.get('$base/extra'), ['d', 'b']);
        },
      );
    }

    test('replacement charges only the new rollback value', () {
      final large = 'x' * (2 * 1024 * 1024);
      begin(['a', 'b']);
      model.set('$base/note', large);
      edit('extra', ['a', 'c']);
      update('extra/0', large);
      expect(() => edit('note', 'edited'), throwsA(isA<core.A2uiDataError>()));
      expect(model.get('$base/note'), large);
      update('extra/0', 'd');
      edit('note', 'edited');
      expect(model.get('$base/note'), 'edited');
      update('id', 'B');
      expect(model.get('$base/note'), large);
      expect(model.get('$base/extra'), ['d', 'b']);
    });

    for (final field in ['name', 'profile/name']) {
      for (final sibling in [false, true]) {
        test(
          'server deletes a local addition at $field (sibling=$sibling)',
          () {
            begin([]);
            edit('extra/0/$field', 'for A');
            if (sibling) update('extra/0/server', 'new');
            update('extra/0/${field.split('/').first}', null);
            final expected = [
              if (sibling) {'server': 'new'},
            ];
            expect(model.get('$base/extra'), expected);
            update('id', 'B');
            expect(model.get(base), {'id': 'B', 'extra': expected});
          },
        );
      }
    }

    for (final (a, b, original) in [
      ('a', 'b', null),
      ('nested/a', 'nested/b', null),
      ('0', '1', <Object?>[]),
      ('2', '0', <Object?>[]),
      ('1', '2', <Object?>[null]),
    ]) {
      for (final sibling in [false, true]) {
        test('of $a then $b with server sibling=$sibling', () {
          begin(original);
          edit('extra/$a', 'for A');
          edit('id', 'B');
          edit('extra/$b', 'still for A');
          update('id', 'B');
          expect(model.get('$base/extra/$a'), isNull);
          expect(model.get('$base/extra/$b'), isNull);
          if (sibling) {
            update(original == null ? 'extra/server' : 'extra/3', 'new');
          }
          update('id', 'C');
          expect(model.get(base), {
            'id': 'C',
            'extra': !sibling
                ? original
                : original == null
                ? {'server': 'new'}
                : [null, null, null, 'new'],
          });
        });
      }
    }

    for (final array in [false, true]) {
      for (final server in <Json>[
        {},
        {'name': null, 'version': 1},
      ]) {
        test('preserves server object $server (array=$array)', () {
          begin(array ? [] : null);
          final first = array ? '0' : 'a';
          final sibling = array ? '1' : 'server';
          edit('extra/$first', 'for A');
          update('extra/$sibling', {...server});
          edit('extra/$sibling/name', 'for A');
          edit('extra/$sibling/note', 'for A');
          update('id', 'B');
          expect(model.get(base), {
            'id': 'B',
            'extra': array ? [null, server] : {'server': server},
          });
        });
      }
    }
  });

  test(
    'rollback storage is bounded before a write and released on reset',
    () async {
      final client = TestClient();
      final hub = session(client);
      await hub.startNative();
      client.scope = TestScope('large');
      client.onMessage(
        _create([
          {
            'id': 'root',
            'component': 'TextField',
            'label': 'Note',
            'value': {'@path': 'note'},
          },
        ]),
      );
      final surface = hub.contextForSurface(counterId);
      final model = surface.dataModel;
      final large = 'x' * (2 * 1024 * 1024);
      model.set('/items', [
        for (final id in ['A', 'B']) {'id': id, 'note': large},
      ]);
      final drafts = FormDrafts();
      void edit(int index) {
        final base = '/items/$index';
        drafts.edit(
          counterId,
          surface,
          surface.componentsModel.get('root')!,
          '$base/note',
          base,
          'edited',
        );
      }

      edit(0);
      expect(() => edit(1), throwsA(isA<core.A2uiDataError>()));
      expect(model.get('/items/1/note'), same(large));
      final update = drafts.planUpdate(counterId, model, {
        'path': '/items/0/id',
        'value': 'C',
      });
      model.set('/', update.data);
      update.commit();
      expect(model.get('/items/0/note'), same(large));
      edit(1);
      expect(model.get('/items/1/note'), 'edited');
      await hub.stopNative();
      hub.dispose();
    },
  );

  for (final dateOnly in [true, false]) {
    testWidgets(
      'a picker cannot edit a replacement row with the same value (dateOnly=$dateOnly)',
      (tester) async {
        final client = TestClient();
        final hub = session(client);
        await hub.startNative();
        client.scope = TestScope('time');
        final value = dateOnly ? '2026-10-20' : '08:00:33+09:00';
        hub.receive(
          _create(
            [
              {
                'id': 'root',
                'component': 'Column',
                'children': ['time', 'labels'],
              },
              {
                'id': 'labels',
                'component': 'List',
                'children': {'path': '/items/0', 'componentId': 'label'},
              },
              {
                'id': 'label',
                'component': 'Text',
                'text': {'@path': '.'},
              },
              {
                'id': 'time',
                'component': 'DateTimeInput',
                'value': {'@path': '/items/0/time'},
                'enableTime': !dateOnly,
                'enableDate': dateOnly,
              },
            ],
            data: {
              'items': [
                {'id': 'A', 'time': value},
                {'id': 'B', 'time': value},
              ],
            },
          ),
        );
        await _mount(tester, hub);
        final icon = find.byIcon(
          dateOnly ? modern.Icons.calendar_today : modern.Icons.access_time,
        );
        await tester.tap(icon);
        await tester.pumpAndSettle();
        final picker = find.byType(
          dateOnly ? modern.DatePickerDialog : modern.TimePickerDialog,
        );
        void confirm() {
          if (dateOnly) {
            Navigator.of(tester.element(picker)).pop(DateTime(2026, 10, 21));
          } else {
            Navigator.of(tester.element(picker))
                .pop(const modern.TimeOfDay(hour: 11, minute: 55));
          }
        }

        expect(picker, findsOneWidget);
        hub.receive({
          'version': '1.0',
          'updateDataModel': {
            'surfaceId': counterId,
            'path': '/items',
            'value': [
              {'id': 'B', 'time': value},
              {'id': 'A', 'time': value},
            ],
          },
        });
        await tester.pumpAndSettle();
        if (picker.evaluate().isNotEmpty) {
          confirm();
          await tester.pumpAndSettle();
        }
        final data = hub.contextForSurface(counterId).dataModel;
        expect(data.get('/items/0/id'), 'B');
        expect(data.get('/items/0/time'), value);
        expect(data.get('/items/1/time'), value);
        // A fresh picker on B still accepts the edit when the map key 'id' changes.
        await tester.tap(icon);
        await tester.pumpAndSettle();
        hub.receive({
          'version': '1.0',
          'updateDataModel': {
            'surfaceId': counterId,
            'path': '/items/0/id',
            'value': 'C',
          },
        });
        await tester.pumpAndSettle();
        expect(data.get('/items/0/id'), 'C');
        hub.receive({
          'version': '1.0',
          'updateComponents': {
            'surfaceId': counterId,
            'components': [
              {'id': 'labels', 'component': 'List', 'children': []},
            ],
          },
        });
        await tester.pumpAndSettle();
        confirm();
        await tester.pumpAndSettle();
        expect(
          data.get('/items/0/time'),
          dateOnly ? '2026-10-21' : '11:55:33+09:00',
        );
        await tester.pumpWidget(const SizedBox());
        await hub.stopNative();
        hub.dispose();
      },
    );
  }

  for (final (key, change) in [
    ('a', 'same'),
    ('a/~', 'same'),
    ('1', 'lower max'),
    ('0', 'insert before'),
  ]) {
    testWidgets('restore time by displayed map index for $key ($change)', (
      tester,
    ) async {
      final client = TestClient();
      final hub = session(client);
      await hub.startNative();
      final segment = key.replaceAll('~', '~0').replaceAll('/', '~1');
      final path = '/items/$segment/time';
      const initial = '09:00:00Z';
      const edited = '17:00:00Z';
      void replay(bool fresh) {
        client.scope = TestScope(fresh ? 'fresh' : 'old');
        client.onMessage(
          _create(
            [
              {
                'id': 'root',
                'component': 'Column',
                'children': ['rows', 'save'],
              },
              {
                'id': 'rows',
                'component': 'List',
                'children': {'componentId': 'time', 'path': '/items'},
              },
              {
                'id': 'time',
                'component': 'DateTimeInput',
                'value': {'@path': 'time'},
                'enableDate': false,
                'enableTime': true,
                'max': {
                  '@call': 'pluralize',
                  'args': {
                    'value': {'@call': '@index', 'args': <String, dynamic>{}},
                    'zero': {'@path': '/limit'},
                    'other': change == 'lower max' ? '18:00:00Z' : '12:00:00Z',
                  },
                },
              },
              buttonComponent(
                'save',
                'label',
                'save',
                context: {
                  'input': {'@path': path},
                },
              ),
              textComponent('label', 'Save'),
            ],
            data: {
              'items': {
                if (fresh && change == 'insert before')
                  'new': {'time': initial},
                key: {'time': initial},
              },
              'limit': fresh && change == 'lower max'
                  ? '12:00:00Z'
                  : '18:00:00Z',
            },
          ),
        );
      }

      replay(false);
      await _mount(tester, hub);
      await _pickTime(tester, hour: 17, minute: 0);
      expect(hub.contextForSurface(counterId).dataModel.get(path), edited);
      await tester.pumpWidget(const SizedBox());
      client.onRetract(channelOf(counterId));
      replay(true);
      final restore = change == 'same';
      expect(hub.canRestore(counterId), restore);
      expect(hub.skippedDrafts(counterId), restore ? isEmpty : [path]);
      hub.reviewInput(counterId, restore: restore);
      await _mount(tester, hub);
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();
      expect(
        client.scope!.actions.single['action']['context']['input'],
        restore ? edited : initial,
      );
      await tester.pumpWidget(const SizedBox());
      await hub.stopNative();
      hub.dispose();
    });
  }

  test('calendar and clock limits match the shared submission cases', () {
    final cases = jsonDecode(
      File('../../spec/fixtures/a2ui-v1/datetime-limits.json')
          .readAsStringSync(),
    ) as List;
    for (final entry in cases.cast<Json>()) {
      final clock = WallClock(
        entry['value'],
        enableDate: entry['mode'] == 'date' || entry['mode'] == 'datetime',
        time: entry['mode'] == 'time' || entry['mode'] == 'datetime',
        min: entry['min'],
        max: entry['max'],
      );
      expect(clock.inRange, entry['valid'], reason: '$entry');
    }
  });

  test('crossed date limits leave no valid selection', () {
    final date = WallClock(
      '2026-12-22',
      enableDate: true,
      time: false,
      min: '2026-12-24',
      max: '2026-12-23',
    );
    expect(date.inRange, isFalse);
    expect(date.combine(DateTime.utc(2026, 12, 28), 0, 0), isNull);
    for (final (min, max) in [
      ('2026-12-24', '2026-12-23'),
      ('2026-12-24T00:00:00Z', '2026-12-23'),
      ('2026-12-24', '2026-12-23T23:59:59Z'),
      ('2026-12-22T10:00:00.0000002Z', '2026-12-22T10:00:00.0000001Z'),
    ]) {
      final clock = WallClock(
        '2026-12-22T09:00:00Z',
        enableDate: true,
        time: true,
        min: min,
        max: max,
      );
      expect(clock.inRange, isFalse);
      expect(clock.combine(DateTime.utc(2026, 12, 28), 17, 0), isNull);
    }
  });

  testWidgets(
    'crossed date limits block restoration and disable the picker until corrected',
    (tester) async {
      final client = TestClient();
      final hub = session(client);
      await hub.startNative();
      const original = '2026-12-22T09:00:00Z';
      void replay(bool fresh) {
        client.scope = TestScope(fresh ? 'fresh' : 'old');
        client.onMessage(
          _create(
            [
              {
                'id': 'root',
                'component': 'DateTimeInput',
                'value': {'@path': '/time'},
                'enableDate': true,
                'enableTime': true,
                'min': {'@path': '/lower'},
                'max': '2026-12-23',
              },
            ],
            data: {
              'time': original,
              'lower': fresh ? '2026-12-24' : '2026-12-21',
            },
          ),
        );
      }

      replay(false);
      await _mount(tester, hub);
      await _pickTime(tester, hour: 17, minute: 0, date: true);
      await tester.pumpWidget(const SizedBox());
      client.onRetract(channelOf(counterId));
      replay(true);
      expect(hub.canRestore(counterId), isFalse);
      expect(hub.skippedDrafts(counterId), ['/time']);
      hub.reviewInput(counterId, restore: false);
      await _mount(tester, hub);
      await tester.tap(find.byIcon(modern.Icons.calendar_today));
      await tester.pumpAndSettle();
      expect(find.byType(modern.DatePickerDialog), findsNothing);
      final model = hub.contextForSurface(counterId).dataModel;
      expect(model.get('/time'), original);
      client.onMessage({
        'version': '1.0',
        'updateDataModel': {
          'surfaceId': counterId,
          'path': '/lower',
          'value': '2026-12-21',
        },
      });
      await tester.pumpAndSettle();
      await _pickTime(tester, hour: 12, minute: 0, date: true);
      expect(model.get('/time'), '2026-12-22T12:00:00Z');
      await tester.pumpWidget(const SizedBox());
      await hub.stopNative();
      hub.dispose();
    },
  );

  test('sub-microsecond limits apply even when the displayed minute stays unchanged', () {
    final day = DateTime.utc(2026, 12, 21);
    for (final lower in [true, false]) {
      const bound = '15:30:35.1234561Z';
      final value = lower ? '15:30:35.12345609Z' : '15:30:35.1234569Z';
      WallClock clock(String source) => WallClock(
        source,
        enableDate: false,
        time: true,
        min: lower ? bound : null,
        max: lower ? null : bound,
      );
      expect(clock(value).inRange, isFalse);
      expect(clock(value).combine(day, 15, 30), bound);
      const equivalent = '15:30:35,1234561000Z';
      expect(clock(equivalent).inRange, isTrue);
      expect(clock(equivalent).combine(day, 15, 30), equivalent);
    }
  });

  for (final (initial, min, max, hour, minute, expected) in [
    (
      '14:20:35.1234569Z',
      null,
      '15:30:35.1234561Z',
      15,
      30,
      '15:30:35.1234561Z',
    ),
    ('2026-12-21T14:20:35Z', null, '15:30:00Z', 15, 30, '2026-12-21T15:30:00Z'),
    (
      '2026-12-21T14:20:35Z',
      null,
      '2026-12-21',
      15,
      30,
      '2026-12-21T15:30:35Z',
    ),
    ('2026-12-21T14:20:35Z', '13:00:50Z', null, 13, 0, '2026-12-21T13:00:50Z'),
    (
      '2026-12-21T14:20:35Z',
      '2026-12-21T12:30:45Z',
      '2026-12-21',
      12,
      0,
      '2026-12-21T12:30:45Z',
    ),
    (
      '2026-12-21T14:20:35Z',
      '2026-12-21',
      '16:30:00Z',
      17,
      0,
      '2026-12-21T16:30:00Z',
    ),
    for (final day in ['', '2026-12-21T'])
      for (final (hour, minute, time) in [
        (0, 15, '00:15:35'),
        (0, 30, '00:30:00'),
        (23, 30, '23:30:50.123456'),
      ])
        (
          '${day}23:50:35+09:00',
          '14:30:50.123456Z',
          '15:30:00Z',
          hour,
          minute,
          '$day$time+09:00',
        ),
  ]) {
    testWidgets('wall time bounds preserve day and offset for $expected', (
      tester,
    ) async {
      final client = TestClient();
      final hub = session(client);
      await hub.startNative();
      client.scope = TestScope('clock');
      final date = initial.contains('T');
      client.onMessage(
        _create(
          [
            {
              'id': 'root',
              'component': 'Column',
              'children': ['time', 'save'],
            },
            {
              'id': 'time',
              'component': 'DateTimeInput',
              'value': {'@path': '/time'},
              'enableDate': date,
              'enableTime': true,
              'min': ?min,
              'max': ?max,
            },
            buttonComponent(
              'save',
              'label',
              'save',
              context: {
                'input': {'@path': '/time'},
              },
            ),
            textComponent('label', 'Save'),
          ],
          data: {'time': initial},
        ),
      );
      await _mount(tester, hub);
      await _pickTime(tester, hour: hour, minute: minute, date: date);
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();
      expect(
        client.scope!.actions.single['action']['context']['input'],
        expected,
      );
      await tester.pumpWidget(const SizedBox());
      await hub.stopNative();
      hub.dispose();
    });
  }

  for (final change in [
    'none',
    'lower max',
    'restored max',
    'raise min',
    'computed max',
    'fractional max',
  ]) {
    testWidgets('check restored times against dynamic limits ($change)', (
      tester,
    ) async {
      final client = TestClient();
      final hub = session(client);
      await hub.startNative();
      final fractional = change == 'fractional max';
      final original = fractional ? '09:00:35.1234569Z' : '09:00:00Z';
      void replay(bool fresh) {
        client.scope = TestScope(fresh ? 'fresh' : 'old');
        client.onMessage(
          _create(
            [
              {
                'id': 'root',
                'component': 'Column',
                'children': ['time', 'note', 'upper', 'save'],
              },
              {
                'id': 'time',
                'component': 'DateTimeInput',
                'value': {'@path': '/time'},
                'enableDate': false,
                'enableTime': true,
                'min': {'@path': '/lower'},
                'max': change == 'computed max'
                    ? {
                        '@call': 'formatString',
                        'args': {'value': r'${/upper}'},
                      }
                    : {'@path': '/upper'},
              },
              for (final name in ['note', 'upper'])
                {
                  'id': name,
                  'component': 'TextField',
                  'label': name,
                  'value': {'@path': '/$name'},
                },
              buttonComponent(
                'save',
                'label',
                'save',
                context: {
                  'input': {'@path': '/time'},
                },
              ),
              textComponent('label', 'Save'),
            ],
            data: {
              'time': original,
              'note': 'before',
              'lower': fresh && change == 'raise min'
                  ? '08:45:00Z'
                  : '08:00:00Z',
              'upper': switch (fresh ? change : null) {
                'fractional max' => '17:00:35.1234561Z',
                'lower max' || 'computed max' => '12:00:00Z',
                _ => '18:00:00Z',
              },
            },
          ),
        );
      }

      replay(false);
      await _mount(tester, hub);
      final early = change == 'raise min';
      await _pickTime(tester, hour: early ? 8 : 17, minute: early ? 30 : 0);
      expect(
        hub.contextForSurface(counterId).dataModel.get('/time'),
        original.replaceRange(0, 5, early ? '08:30' : '17:00'),
      );
      final fields = find.byType(modern.TextField);
      await tester.enterText(fields.first, 'memo');
      if (change == 'restored max') {
        await tester.enterText(fields.last, '12:00:00Z');
      }
      await tester.pumpAndSettle();
      await tester.pumpWidget(const SizedBox());
      client.onRetract(channelOf(counterId));
      replay(true);
      expect(hub.canRestore(counterId), isTrue);
      expect(
        hub.skippedDrafts(counterId),
        change == 'none' ? isEmpty : ['/time'],
      );
      hub.reviewInput(counterId, restore: true);
      final model = hub.contextForSurface(counterId).dataModel;
      expect(model.get('/note'), 'memo');
      if (change == 'restored max') expect(model.get('/upper'), '12:00:00Z');
      await _mount(tester, hub);
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();
      expect(
        client.scope!.actions.single['action']['context']['input'],
        change == 'none' ? '17:00:00Z' : original,
      );
      await tester.pumpWidget(const SizedBox());
      await hub.stopNative();
      hub.dispose();
    });
  }

  for (final (value, max) in [
    ('01:30', null),
    ('01:30:45.9+09', null),
    ('2026-03-08T01:30:45+09', null),
    ('2026-03-08t01:30:45+09', null),
    ('2026-03-08t01:30:45+09:00', '2026-03-08t01:39:10.500+09:00'),
    ('2026-03-08 01:30:45+09', null),
    ('01:30:45', null),
    ('01:30:45.9+09:00', null),
    ('01:30:45.9+09:00', '01:39:10.500+09:00'),
    ('01:30:45z', null),
    ('2026-03-08T01:30:45+09:00', null),
  ]) {
    testWidgets(
      'pick wall time without losing seconds or zone in $value max=$max',
      (tester) async {
        final client = TestClient();
        final hub = session(client);
        await hub.startNative();
        client.scope = TestScope('time');
        final date = value.startsWith('2026-');
        hub.receive(
          _create(
            [
              {
                'id': 'root',
                'component': 'DateTimeInput',
                'value': {'@path': '/time'},
                'enableDate': date,
                'enableTime': true,
                if (value == '01:30') 'min': {'@path': '/lower'},
                if (date && max != null)
                  'max': {'@path': '/upper'}
                else
                  'max': ?max,
              },
            ],
            data: {'time': value, 'lower': '42', 'upper': ?max},
          ),
        );
        await _mount(tester, hub);
        final picker = find.byType(modern.TimePickerDialog);
        Future<void> openPicker() async {
          await tester.tap(
            find.byIcon(
              date ? modern.Icons.calendar_today : modern.Icons.access_time,
            ),
          );
          await tester.pumpAndSettle();
          if (date) {
            final calendar = tester.element(
              find.byType(modern.DatePickerDialog),
            );
            await tester.tap(
              find.text(
                modern.MaterialLocalizations.of(calendar).okButtonLabel,
              ),
            );
            await tester.pumpAndSettle();
          }
        }

        for (final edit in [false, true]) {
          await openPicker();
          final time = tester.widget<modern.TimePickerDialog>(picker);
          expect(time.initialTime, const modern.TimeOfDay(hour: 1, minute: 30));
          final context = tester.element(picker);
          if (edit) {
            Navigator.of(
              context,
            ).pop(modern.TimeOfDay(hour: date ? 2 : 1, minute: date ? 30 : 42));
          } else {
            await tester.tap(
              find.text(modern.MaterialLocalizations.of(context).okButtonLabel),
            );
          }
          await tester.pumpAndSettle();
          expect(
            hub.contextForSurface(counterId).dataModel.get('/time'),
            edit
                ? max ?? value.replaceFirst('01:30', date ? '02:30' : '01:42')
                : value,
          );
        }
        if (date && max == null) {
          await openPicker();
          expect(
            tester.widget<modern.TimePickerDialog>(picker).initialTime,
            const modern.TimeOfDay(hour: 2, minute: 30),
          );
          const updated = '2026-03-08T02:15:36-03:00';
          hub.receive({
            'version': '1.0',
            'updateDataModel': {
              'surfaceId': counterId,
              'path': '/time',
              'value': updated,
            },
          });
          await tester.pumpAndSettle();
          expect(picker, findsNothing);
          expect(
            hub.contextForSurface(counterId).dataModel.get('/time'),
            updated,
          );
          await openPicker();
          expect(
            tester.widget<modern.TimePickerDialog>(picker).initialTime,
            const modern.TimeOfDay(hour: 2, minute: 15),
          );
          Navigator.of(tester.element(picker)).pop();
          await tester.pumpAndSettle();
        }
        await tester.pumpWidget(const SizedBox());
        await hub.stopNative();
        hub.dispose();
      },
    );
  }

  for (final (date, max, targetDay) in [
    ('2026-10-20T01:30:45+09:00', null, '21'),
    ('2026-03-08T02:30:45+09:00', null, '21'),
    ('2026-03-08T02:30:45+09:00', '2026-03-08T03:00:00+09:00', null),
    ('2026-03-07T02:30:45+09:00', null, '08'),
    ('2026-03-07T02:30:45+09:00', '2026-03-08T02:30:20.000+09:00', '08'),
  ]) {
    testWidgets(
      'datetime confirmation preserves the original seconds and offset for $date max=$max',
      (tester) async {
        final client = TestClient();
        final hub = session(client);
        await hub.startNative();
        client.scope = TestScope('date');
        hub.receive(
          _create(
            [
              {
                'id': 'root',
                'component': 'Column',
                'children': ['field', 'go'],
              },
              {
                'id': 'field',
                'component': 'DateTimeInput',
                'label': 'Appointment',
                'value': {'@path': '/date'},
                'enableDate': true,
                'enableTime': true,
                'max': ?max,
              },
              {
                'id': 'go',
                'component': 'Button',
                'child': 'label',
                'action': {
                  'event': {
                    'name': 'save',
                    'context': {
                      'input': {'@path': '/date'},
                    },
                  },
                },
              },
              {'id': 'label', 'component': 'Text', 'text': 'Submit'},
            ],
            data: {'date': date},
          ),
        );
        await _mount(tester, hub);
        for (final day in [null, ?targetDay]) {
          await tester.tap(find.byIcon(modern.Icons.calendar_today));
          await tester.pumpAndSettle();
          final picker = tester.element(find.byType(modern.DatePickerDialog));
          final ok = modern.MaterialLocalizations.of(picker).okButtonLabel;
          if (day != null) {
            await tester.tap(find.text(int.parse(day).toString()));
          }
          await tester.tap(find.text(ok));
          await tester.pumpAndSettle();
          final time = tester.widget<modern.TimePickerDialog>(
            find.byType(modern.TimePickerDialog),
          );
          expect(time.initialTime.hour, int.parse(date.substring(11, 13)));
          expect(time.initialTime.minute, 30);
          await tester.tap(find.text(ok));
          await tester.pumpAndSettle();
          await tester.tap(find.text('Submit'));
          await tester.pumpAndSettle();
          final edited = day == null ? date : date.replaceRange(8, 10, day);
          expect(
            client.scope!.actions.last['action']['context']['input'],
            max != null && DateTime.parse(edited).isAfter(DateTime.parse(max))
                ? max
                : edited,
          );
        }
        await tester.pumpWidget(const SizedBox());
        await hub.stopNative();
        hub.dispose();
      },
    );
  }
  testWidgets('client edits cannot over-expand an object template', (
    tester,
  ) async {
    final hub = HubSession();
    hub.receive(
      _create(
        [
          {
            'id': 'root',
            'component': 'Column',
            'children': {'componentId': 'row', 'path': '/items'},
          },
          {'id': 'row', 'component': 'Text', 'text': 'one'},
        ],
        data: {
          'items': {'a': true},
        },
      ),
    );
    await _mount(tester, hub);
    expect(find.text('one'), findsOneWidget);
    final data = hub.contextForSurface(counterId).dataModel;
    data.set('/items', {for (var i = 0; i < 10000; i++) 'row$i': true});
    await tester.pumpAndSettle();
    expect(find.text('one'), findsNothing);
    data.set('/items', {'b': true});
    await tester.pumpAndSettle();
    expect(find.text('one'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    hub.dispose();
  });
  testWidgets('a picker cannot over-expand nested array templates', (
    tester,
  ) async {
    final hub = HubSession();
    hub.receive(
      _create(
        [
          {
            'id': 'root',
            'component': 'Column',
            'children': ['picker', 'layer0'],
          },
          {
            'id': 'picker',
            'component': 'ChoicePicker',
            'variant': 'multipleSelection',
            'options': [
              {'label': 'First', 'value': 'a'},
              {'label': 'Second', 'value': 'b'},
            ],
            'value': {'@path': '/picks'},
          },
          ..._layers((_) => '/picks'),
        ],
        data: {
          'picks': ['a'],
        },
      ),
    );
    await _mount(tester, hub);
    expect(find.text('Selected'), findsOneWidget);
    final data = hub.contextForSurface(counterId).dataModel;
    await tester.tap(find.text('Second'));
    await tester.pumpAndSettle();
    expect(hub.surfaceErrors[counterId], contains('expansion limit'));
    expect(data.get('/picks'), ['a']);
    expect(find.text('Selected'), findsOneWidget);
    await tester.tap(find.text('First'));
    await tester.pumpAndSettle();
    expect(data.get('/picks'), isEmpty);
    expect(find.text('Selected'), findsNothing);
    await tester.pumpWidget(const SizedBox());
    hub.dispose();
  });

  for (final language in ['ja', 'en']) {
    testWidgets(
      '$language form can edit bound values and confirm a date in a modal',
      (tester) async {
        final platform = tester.binding.platformDispatcher;
        platform.localesTestValue = [Locale(language)];
        addTearDown(platform.clearLocalesTestValue);
        final client = TestClient();
        final hub = session(client);
        await tester.pumpWidget(
          MobileApp(links: const Stream.empty(), session: hub),
        );
        await tester.pumpAndSettle();
        client.scope = TestScope('modal');
        client.onMessage(
          _create(
            [
              {
                'id': 'root',
                'component': 'Modal',
                'trigger': 'open',
                'content': 'form',
              },
              {'id': 'open', 'component': 'Text', 'text': 'Open form'},
              {
                'id': 'form',
                'component': 'Column',
                'children': ['name', 'active', 'date'],
              },
              {
                'id': 'name',
                'component': 'TextField',
                'label': 'Name',
                'value': {'@path': '/name'},
              },
              {
                'id': 'active',
                'component': 'CheckBox',
                'label': 'Active',
                'value': {'@path': '/active'},
              },
              {
                'id': 'date',
                'component': 'DateTimeInput',
                'label': 'Date',
                'value': {'@path': '/date'},
              },
            ],
            data: {'name': 'Original', 'active': false, 'date': '2026-10-20'},
          ),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.text('counter'));
        await tester.pumpAndSettle();
        await tester.tap(find.text('Open form'));
        await tester.pumpAndSettle();
        await tester.enterText(find.byType(modern.TextField), 'Edited');
        await tester.tap(find.text('Active'));
        await tester.pumpAndSettle();
        final data = hub.contextForSurface(counterId).dataModel;
        expect(data.get('/name'), 'Edited');
        expect(data.get('/active'), true);
        await tester.tap(find.byIcon(modern.Icons.calendar_today));
        await tester.pumpAndSettle();
        final picker = tester.element(find.byType(modern.DatePickerDialog));
        expect(Localizations.localeOf(picker).languageCode, language);
        final localizations = modern.MaterialLocalizations.of(picker);
        expect(
          localizations.cancelButtonLabel,
          language == 'ja' ? 'キャンセル' : 'Cancel',
        );
        await tester.tap(find.text('21'));
        await tester.pumpAndSettle();
        await tester.tap(find.text(localizations.okButtonLabel));
        await tester.pumpAndSettle();
        expect(data.get('/date'), '2026-10-21');
        expect(tester.takeException(), isNull);
        await tester.pumpWidget(const SizedBox());
        await tester.pumpAndSettle();
      },
    );
  }

  testWidgets(
    'index accepts decimal field edits without changing the typed input',
    (tester) async {
      final client = TestClient();
      final hub = session(client);
      await hub.startNative();
      client.scope = TestScope('index');
      const field = {'@path': 'offset'};
      hub.receive(
        _create(
          [
            {
              'id': 'root',
              'component': 'Column',
              'children': {'componentId': 'row', 'path': '/items'},
            },
            {
              'id': 'row',
              'component': 'Column',
              'children': ['offset', 'go'],
            },
            {
              'id': 'offset',
              'component': 'TextField',
              'variant': 'number',
              'label': 'Offset',
              'value': field,
            },
            buttonComponent(
              'go',
              'label',
              'send',
              context: {
                'input': {
                  '@call': '@index',
                  'args': {'offset': field},
                },
                'raw': field,
              },
            ),
            {'id': 'label', 'component': 'Text', 'text': 'Send'},
          ],
          data: {
            'items': [
              {'offset': 0},
              {'offset': 2.5},
            ],
          },
        ),
      );
      await _mount(tester, hub);
      final actions = client.scope!.actions;
      for (final value in [
        2.5,
        '2.5',
        '-.5',
        '4.2e-1',
        ' -.5 ',
        '+4.2e-1',
        '',
        '  ',
        'Infinity',
        'NaN',
        '0x10',
        '2x',
      ]) {
        if (value == '2.5') {
          final input = find.byType(modern.TextField).last;
          await tester.enterText(input, '2');
          await tester.pumpAndSettle();
          await tester.enterText(input, '2.5');
          await tester.pumpAndSettle();
        } else if (value is String) {
          // The numeric keyboard filters malformed text. A server can
          // still supply such a string at the same binding.
          hub
              .contextForSurface(counterId)
              .dataModel
              .set('/items/1/offset', value);
          await tester.pumpAndSettle();
        }
        final before = actions.length;
        await tester.tap(find.text('Send').last);
        await tester.pumpAndSettle();
        if ([2.5, '2.5', '-.5', '4.2e-1'].contains(value)) {
          expect(actions, hasLength(before + 1));
          expect(actions.last['action']['context'], {
            'input': 1 + double.parse('$value'),
            'raw': value,
          });
        } else {
          expect(actions, hasLength(before));
        }
      }
      await tester.pumpWidget(const SizedBox());
      await hub.stopNative();
      hub.dispose();
    },
  );

  testWidgets('index outside a template never dispatches an action', (
    tester,
  ) async {
    final client = TestClient();
    final hub = session(client);
    await hub.startNative();
    client.scope = TestScope('index');
    client.onMessage(
      _create([
        buttonComponent(
          'root',
          'label',
          'send',
          context: {
            'input': {'@call': '@index', 'args': <String, dynamic>{}},
          },
        ),
        {'id': 'label', 'component': 'Text', 'text': 'Send'},
      ]),
    );
    await _mount(tester, hub);
    await tester.tap(find.text('Send'));
    await tester.pumpAndSettle();
    expect(client.scope!.actions, isEmpty);
    expect(hub.surfaceErrors[counterId], contains('@index'));
    await tester.pumpWidget(const SizedBox());
    await hub.stopNative();
    hub.dispose();
  });

  testWidgets('map rows keep focus and use the new position after removal', (
    tester,
  ) async {
    final client = TestClient();
    final hub = session(client);
    await hub.startNative();
    client.scope = TestScope('rows');
    client.onMessage(
      _create(
        [
          {
            'id': 'root',
            'component': 'List',
            'children': {'componentId': 'row', 'path': '/items'},
          },
          {
            'id': 'row',
            'component': 'Row',
            'children': ['name', 'pick'],
          },
          {
            'id': 'name',
            'component': 'TextField',
            'label': 'Name',
            'value': {'@path': 'name'},
          },
          buttonComponent(
            'pick',
            'label',
            'pick',
            context: {
              'input': {'@call': '@index', 'args': <String, dynamic>{}},
            },
          ),
          {'id': 'label', 'component': 'Text', 'text': 'Pick'},
        ],
        data: {
          'items': {
            'a': {'name': 'Tea'},
            'b': {'name': 'Water'},
          },
        },
      ),
    );
    await _mount(tester, hub);
    await tester.tap(find.text('Pick').last);
    await tester.pumpAndSettle();
    expect(client.scope!.actions.single['action']['context']['input'], 1);
    await tester.tap(find.text('Water'));
    await tester.pumpAndSettle();
    final focus = FocusManager.instance.primaryFocus;
    expect(tester.testTextInput.isVisible, isTrue);
    client.onMessage({
      'version': '1.0',
      'updateDataModel': {
        'surfaceId': counterId,
        'path': '/items/a',
        'value': null,
      },
    });
    await tester.pumpAndSettle();
    expect(find.text('Tea'), findsNothing);
    expect(find.text('Water'), findsOneWidget);
    expect(FocusManager.instance.primaryFocus, same(focus));
    await tester.tap(find.text('Pick'));
    await tester.pumpAndSettle();
    expect(client.scope!.actions.last['action']['context']['input'], 0);
    await tester.pumpWidget(const SizedBox());
    await hub.stopNative();
    hub.dispose();
  });

  for (final change in [
    'none',
    'options',
    'original',
    'overflow',
    'patch',
    'dynamic',
  ]) {
    testWidgets('restore memo independently of picker change=$change', (
      tester,
    ) async {
      final client = TestClient();
      final hub = session(client);
      await tester.pumpWidget(
        MobileApp(links: const Stream.empty(), session: hub),
      );
      await tester.pumpAndSettle();
      void show(bool fresh) {
        client.scope = TestScope(fresh ? 'new' : 'old');
        client.onMessage(
          _create(
            [
              {
                'id': 'root',
                'component': 'Column',
                'children': [
                  'memo',
                  'picker',
                  if (change == 'overflow') 'group',
                ],
              },
              if (change == 'overflow') ...[
                {
                  'id': 'group',
                  'component': 'Column',
                  'children': {'componentId': 'layer0', 'path': '/groups'},
                },
                ..._layers((_) => '/picks'),
              ],

              {
                'id': 'memo',
                'component': 'TextField',
                'label': 'Memo',
                'value': {'@path': '/memo'},
              },
              {
                'id': 'picker',
                'component': 'ChoicePicker',
                'variant': 'multipleSelection',
                'options': [
                  {'label': 'First', 'value': 'a'},
                  {
                    'label': change == 'dynamic'
                        ? {'@path': '/choiceName'}
                        : fresh && change == 'options'
                        ? 'Different'
                        : 'Second',
                    'value': 'b',
                  },
                ],
                'value': {'@path': '/picks'},
              },
            ],
            data: {
              'memo': 'original',
              'groups': [if (fresh) {}],
              'choiceName': fresh ? 'Different' : 'Second',
              'picks': [if (!(fresh && change == 'original')) 'a'],
            },
          ),
        );
      }

      show(false);
      await tester.pumpAndSettle();
      await tester.tap(find.text('counter'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(modern.TextField), 'unsaved');
      await tester.pumpAndSettle();
      await tester.tap(find.text('Second'));
      await tester.pumpAndSettle();
      expect(hub.contextForSurface(counterId).dataModel.get('/picks'), [
        'a',
        'b',
      ]);
      if (change == 'patch') {
        client.onMessage({
          'version': '1.0',
          'updateDataModel': {
            'surfaceId': counterId,
            'path': '/picks/0',
            'value': 'c',
          },
        });
      }
      client.onRetract(channelOf(counterId));
      await tester.pumpAndSettle();
      show(true);
      await tester.pumpAndSettle();
      expect(
        find.textContaining('/picks'),
        change == 'none' || change == 'patch' ? findsNothing : findsOneWidget,
      );
      await tester.tap(find.text('Restore edits'));
      await tester.pumpAndSettle();
      final data = hub.contextForSurface(counterId).dataModel;
      expect(data.get('/memo'), 'unsaved');
      expect(data.get('/picks'), [
        if (change != 'original') 'a',
        if (change == 'none') 'b',
      ]);
      expect(client.scope!.actions, isEmpty);
      await tester.pumpWidget(const SizedBox());
    });
  }

  for (final change in [
    'none',
    'default',
    'parent',
    'before retract',
    'absent',
    'added null',
  ]) {
    testWidgets('review unsent edits after reconnect with change=$change', (
      tester,
    ) async {
      final changed = change != 'none' && change != 'absent';
      final client = TestClient();
      final hub = session(client);
      await tester.pumpWidget(
        MobileApp(links: const Stream.empty(), session: hub),
      );
      await tester.pumpAndSettle();
      void show(TestScope scope, String initial) {
        client.scope = scope;
        client.onMessage(
          _create(
            [
              {
                'id': 'root',
                'component': 'Column',
                'children':
                    scope.renderId == 'new' &&
                        (change == 'parent' || change == 'before retract')
                    ? ['go']
                    : ['entry', 'go'],
              },
              {
                'id': 'entry',
                'component': 'TextField',
                'label': 'Note',
                'value': {'@path': '/note'},
              },
              {
                'id': 'go',
                'component': 'Button',
                'child': 'label',
                'action': {
                  'event': {
                    'name': 'run',
                    'userMessage': {
                      '@call': 'formatString',
                      'args': {'value': r'Selected ${/note}'},
                    },
                  },
                },
              },
              {'id': 'label', 'component': 'Text', 'text': 'Run'},
            ],
            data: {
              'id': 'stable',
              if (change == 'added null' && scope.renderId == 'new')
                'note': null,
              if (change != 'absent' && change != 'added null') 'note': initial,
            },
          ),
        );
      }

      show(TestScope('old'), 'Original');
      await tester.pumpAndSettle();
      await tester.tap(find.text('counter'));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(modern.TextField), '編集');
      await tester.pumpAndSettle();
      expect(hub.contextForSurface(counterId).dataModel.get('/note'), '編集');
      if (change == 'before retract') {
        client.onMessage({
          'version': '1.0',
          'updateComponents': {
            'surfaceId': counterId,
            'components': [
              {
                'id': 'root',
                'component': 'Column',
                'children': ['go'],
              },
            ],
          },
        });
      }
      client.onRetract(channelOf(counterId));
      await tester.pumpAndSettle();
      expect(find.textContaining('Reconnecting'), findsOneWidget);
      final fresh = TestScope('new');
      final initial = change == 'default'
          ? 'Changed'
          : change == 'added null'
          ? ''
          : 'Original';
      show(fresh, initial);
      await tester.pumpAndSettle();
      expect(find.text('Run'), findsNothing);
      expect(
        find.text('Restore edits'),
        changed ? findsNothing : findsOneWidget,
      );
      expect(fresh.actions, isEmpty);
      await tester.tap(
        find.text(changed ? 'Use current values' : 'Restore edits'),
      );
      await tester.pumpAndSettle();
      expect(fresh.actions, isEmpty);
      await tester.tap(find.text('Run'));
      await tester.pumpAndSettle();
      expect(
        fresh.actions.single['action']['userMessage'],
        changed ? 'Selected $initial' : 'Selected 編集',
      );
      await tester.pumpWidget(const SizedBox());
    });
  }

  testWidgets(
    'another connected peer does not mask the selected app disconnect',
    (tester) async {
      final client = TestClient();
      final hub = session(client);
      await tester.pumpWidget(
        MobileApp(links: const Stream.empty(), session: hub),
      );
      await tester.pumpAndSettle();
      client.show(TestScope('old'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('counter'));
      await tester.pumpAndSettle();
      expect(find.text('Run'), findsOneWidget);
      hub.connections = [
        {'id': demoNode, 'status': 'Reconnecting'},
        {'id': 'other', 'status': 'Connected'},
      ];
      client.onRetract(channelOf(counterId));
      await tester.pumpAndSettle();
      expect(hub.connected, isTrue);
      expect(find.textContaining('Reconnecting'), findsOneWidget);
      client.show(TestScope('new'));
      await tester.pumpAndSettle();
      expect(find.text('Run'), findsNothing);
      await client.start();
      await tester.pumpAndSettle();
      expect(find.text('Connected'), findsOneWidget);
      expect(find.text('Run'), findsOneWidget);
      await tester.pumpWidget(const SizedBox());
    },
  );

  testWidgets('Hub video never loads its network poster', (tester) async {
    final hub = HubSession();
    hub.receive(
      _create([
        {
          'id': 'root',
          'component': 'Video',
          'url': '',
          'posterUrl': 'https://example.org/poster.png',
        },
      ]),
    );
    await _mount(tester, hub);
    expect(find.byType(Image), findsNothing);
    expect(find.byTooltip('Play'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    hub.dispose();
  });

  testWidgets(
    'desktop media waits for a user gesture and does not bypass the Hub',
    (tester) async {
      final hub = HubSession();
      hub.receive(
        _create([
          {
            'id': 'root',
            'component': 'Column',
            'children': ['audio', 'video', 'second'],
          },
          {
            'id': 'video',
            'component': 'Video',
            'url': 'https://example.org/video.mp4',
          },
          {
            'id': 'second',
            'component': 'Video',
            'url': 'https://example.org/second.mp4?token=private',
          },
          {
            'id': 'audio',
            'component': 'AudioPlayer',
            'url': 'https://example.org/clip.mp3',
            'description': 'Clip',
          },
        ]),
      );
      await _mount(tester, hub);
      expect(find.text('Clip'), findsOneWidget);
      expect(find.text('Audio'), findsOneWidget);
      expect(find.text('Video'), findsNWidgets(2));
      expect(find.text('#1'), findsOneWidget);
      expect(find.text('#2'), findsOneWidget);
      expect(find.textContaining('private'), findsNothing);
      expect(find.byTooltip('Play'), findsNWidgets(3));
      expect(
        tester.widget<IconButton>(find.byType(IconButton).first).onPressed,
        isNull,
      );
      expect(
        find.textContaining('Media playback is unavailable on this connection'),
        findsNWidgets(3),
      );
      await tester.pumpWidget(const SizedBox());
      hub.dispose();
    },
    variant: TargetPlatformVariant(const {
      TargetPlatform.linux,
      TargetPlatform.windows,
    }),
  );
}

enum _HideMap { never, afterEdit, beforeEdit, withField }

enum _ParentUpdate {
  id,
  sameArray,
  newArray,
  vacancy,
  localVacancy,
  reconnect,
  reconnectNew;

  bool get reconnecting => this == reconnect || this == reconnectNew;
  bool get replaced => this != sameArray && this != reconnect;
}

void _ownershipTests() {
  final fixture = jsonDecode(
    File('../../spec/fixtures/a2ui-v1/draft-ownership.json').readAsStringSync(),
  ) as Json;
  late TestClient client;
  late HubSession hub;
  late List<Json> components;
  late Json data;
  setUp(() async {
    client = TestClient();
    hub = session(client);
    await hub.startNative();
    client.scope = TestScope('first');
    final surface = jsonDecode(jsonEncode(fixture['surface'])) as Json;
    components = (surface['components'] as List).cast<Json>();
    data = surface['dataModel'] as Json;
  });
  tearDown(() async {
    await hub.stopNative();
    hub.dispose();
  });

  Json component(String id) =>
      components.firstWhere((item) => item['id'] == id);
  Future<void> mount(WidgetTester tester) async {
    client.onMessage(_create(components, data: data));
    await _mount(tester, hub);
  }

  Future<void> edit(
    WidgetTester tester, {
    int index = 0,
    String value = 'for A',
  }) async {
    await tester.enterText(find.byType(modern.TextField).at(index), value);
    await tester.pumpAndSettle();
  }

  void update(String path, Object? value) => client.onMessage({
    'version': '1.0',
    'updateDataModel': {'surfaceId': counterId, 'path': path, 'value': value},
  });
  void replace(Json node) => client.onMessage({
    'version': '1.0',
    'updateComponents': {
      'surfaceId': counterId,
      'components': [node],
    },
  });
  Future<void> save(WidgetTester tester, {int index = 0}) async {
    await tester.tap(find.text('Save').at(index));
    await tester.pumpAndSettle();
  }

  Json saved() => client.scope!.actions.single['action']['context'] as Json;
  String displayed(WidgetTester tester) => tester
      .widget<modern.TextField>(find.byType(modern.TextField).first)
      .controller!
      .text;

  final delivery = jsonDecode(
    File('../../spec/fixtures/a2ui-v1/draft-delivery.json').readAsStringSync(),
  ) as Json;
  for (final (index, example)
      in (delivery['rows'] as List)
          .cast<Json>()
          .where((c) => c['saveEachStep'] == true)
          .indexed) {
    testWidgets('save the edited row after each SDK row update $index', (
      tester,
    ) async {
      data = {'rows': example['before']};
      component('root')['component'] = 'Column';
      component('root')['children'] = ['inner', 'save'];
      component('inner')['children'] = {
        'componentId': 'field',
        'path': '/rows',
      };
      component('field')['value'] = {'@path': 'name'};
      component('save')['action']['event']['context'] = {
        'input': {'@path': '/rows'},
      };
      await mount(tester);
      await edit(tester, value: 'Tea');
      final expected = jsonDecode(jsonEncode(example['before'])) as List;
      expected[0]['name'] = 'Tea';
      for (final (step, patch)
          in (example['patches'] as List).cast<List>().indexed) {
        final path = patch[0] as String;
        update(path, patch[1]);
        final parts = path.split('/');
        final row = expected[int.parse(parts[2])] as Json;
        if (patch[1] == null) {
          row.remove(parts[3]);
        } else {
          row[parts[3]] = patch[1];
        }
        await tester.pumpAndSettle();
        expect(displayed(tester), 'Tea');
        await save(tester);
        expect(client.scope!.actions, hasLength(step + 1));
        expect(
          client.scope!.actions.last['action']['context']['input'],
          expected,
        );
      }
    });
  }

  void control(Object selection, Json props) {
    data['selection'] = selection;
    component('root').addAll({
      'component': 'Column',
      'children': ['field', 'save', 'cancel'],
    });
    component('field').addAll(props);
    component('save')['action']['event']['context'] = {
      'input': {'@path': '/selection'},
    };
    components.addAll([
      buttonComponent('cancel', 'cancelLabel', 'cancel'),
      textComponent('cancelLabel', 'Cancel'),
    ]);
  }

  for (final local in [false, true]) {
    testWidgets('a record ID change retires its row draft (local=$local)', (
      tester,
    ) async {
      control('initial', {
        'value': {'@path': '/selection'},
      });
      data['groups'] = [
        {'id': 'A'},
      ];
      component('root')['children'] = ['list', 'writer', 'save'];
      components.addAll([
        {
          'component': 'List',
          'id': 'list',
          'children': {'path': '/groups', 'componentId': 'field'},
        },
        {
          ...component('field'),
          'id': 'writer',
          'value': {'@path': '/groups/0/id'},
        },
      ]);
      await mount(tester);
      await edit(tester, value: 'draft');
      expect(displayed(tester), 'draft');
      if (local) {
        await edit(tester, index: 1, value: 'B');
      } else {
        update('/groups/0/id', 'B');
        await tester.pumpAndSettle();
      }
      expect(
        hub.contextForSurface(counterId).dataModel.get('/groups/0/id'),
        'B',
      );
      await save(tester);
      expect(saved()['input'], 'initial');
    });

    for (final newMap in [false, true]) {
      testWidgets(
        'an ancestor ID change retires a hidden map (local=$local, newMap=$newMap)',
        (tester) async {
          control(
            {'id': 'A', 'ja': 'initial'},
            {
              'value': {'@path': '/selection/ja'},
            },
          );
          data['parent'] = {
            'id': 'X',
            'groups': [{}],
          };
          component('root')['children'] = ['list', 'writer', 'field', 'save'];
          components.addAll([
            {
              'component': 'List',
              'id': 'list',
              'children': {'path': '/parent/groups', 'componentId': 'map'},
            },
            {
              'component': 'List',
              'id': 'map',
              'children': {'path': '/selection', 'componentId': 'label'},
            },
            {
              ...component('field'),
              'id': 'writer',
              'value': {'@path': '/parent/id'},
            },
          ]);
          await mount(tester);
          component('root')['children'] = ['writer', 'field', 'save'];
          replace(component('root'));
          await tester.pumpAndSettle();
          if (newMap) {
            component('root')['children'] = [
              'writer',
              'field',
              'save',
              'parentMap',
            ];
            replace(component('root'));
            replace({
              'id': 'parentMap',
              'component': 'List',
              'children': {'path': '/parent', 'componentId': 'label'},
            });
            await tester.pumpAndSettle();
          }
          if (local) {
            await edit(tester, value: 'Y');
          } else {
            update('/parent/id', 'Y');
            await tester.pumpAndSettle();
          }
          expect(
            hub.contextForSurface(counterId).dataModel.get('/parent/id'),
            'Y',
          );
          await edit(tester, index: 1, value: 'draft');
          update('/selection/id', 'B');
          await tester.pumpAndSettle();
          await save(tester);
          expect(saved()['input'], {'id': 'B', 'ja': 'initial'});
        },
      );
    }
  }

  Future<void> onlyCancel(WidgetTester tester) async {
    await tester.pumpAndSettle();
    await save(tester);
    expect(client.scope!.actions, isEmpty);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(client.scope!.actions.single['action']['name'], 'cancel');
    client.scope!.actions.clear();
  }

  for (final reconnect in [false, true]) {
    testWidgets('a text alias respects the date bound (reconnect=$reconnect)', (
      tester,
    ) async {
      control('', {
        'value': {'@path': '/form/date'},
      });
      data['form'] = {'date': '2026-12-10'};
      data['min'] = '2026-12-01';
      component('root')['children'] = ['field', 'date', 'save', 'cancel'];
      component('save')['action']['event']['context']['input'] = {
        '@path': '/form',
      };
      components.add({
        'id': 'date',
        'component': 'DateTimeInput',
        'enableDate': true,
        'value': {'@path': '/form/date'},
        'min': {'@path': '/min'},
      });
      await mount(tester);
      await edit(tester, value: '2026-11-15');
      if (reconnect) {
        await tester.pumpWidget(const SizedBox());
        client.onRetract(channelOf(counterId));
        client.scope = TestScope('second');
        client.onMessage(_create(components, data: data));
        expect(hub.skippedDrafts(counterId), ['/form/date']);
        update('/min', '2026-11-15');
        expect(hub.canRestore(counterId), isTrue);
        hub.reviewInput(counterId, restore: true);
        await _mount(tester, hub);
        update('/min', '2026-12-01');
      }
      await onlyCancel(tester);
      replace({
        ...component('root'),
        'children': ['save', 'cancel'],
      });
      await onlyCancel(tester);
      update('/min', '2026-11-15');
      await tester.pumpAndSettle();
      await save(tester);
      expect(saved()['input'], {'date': '2026-11-15'});
    });
  }

  testWidgets(
    'a newly mounted date alias uses its own row for relative bounds',
    (tester) async {
      const target = {'@path': '/rows/ja/date'};
      control('', {'value': target});
      data['rows'] = {
        'ja': {'date': '2026-12-10', 'min': '2026-12-01'},
        'id': {'date': '2026-12-31', 'min': '2026-12-31'},
      };
      component('save')['action']['event']['context']['input'] = target;
      components.addAll([
        {
          'id': 'dates',
          'component': 'List',
          'children': {'componentId': 'date', 'path': '/rows'},
        },
        {
          'id': 'date',
          'component': 'DateTimeInput',
          'enableDate': true,
          'value': {'@path': 'date'},
          'min': {'@path': 'min'},
        },
      ]);
      await mount(tester);
      await edit(tester, value: '2026-11-15');
      await save(tester);
      expect(saved()['input'], '2026-11-15');
      client.scope!.actions.clear();
      replace({
        ...component('root'),
        'children': ['field', 'dates', 'save', 'cancel'],
      });
      await onlyCancel(tester);
      update('/rows/ja/min', '2026-11-15');
      await tester.pumpAndSettle();
      await save(tester);
      expect(saved()['input'], '2026-11-15');
    },
  );

  testWidgets(
    'revalidate a selected instant and allow clearing an empty range',
    (tester) async {
      const day = '2026-12-21';
      data['start'] = '${day}T12:00:00Z';
      control('${day}T12:30:00Z', {
        'component': 'DateTimeInput',
        'enableDate': true,
        'enableTime': true,
        'min': {'@path': '/start'},
        'max': '${day}T15:00:00Z',
      });
      await mount(tester);
      await _pickTime(tester, hour: 13, minute: 30, date: true);
      for (final hour in [14, 16]) {
        update('/start', '${day}T$hour:00:00Z');
        await onlyCancel(tester);
      }
      update('/start', '${day}T13:30:00Z');
      await tester.pumpAndSettle();
      await save(tester);
      expect(saved()['input'], '${day}T13:30:00Z');
      client.scope!.actions.clear();
      update('/start', '${day}T16:00:00Z');
      await tester.pumpAndSettle();
      await tester.tap(find.byIcon(modern.Icons.clear));
      await tester.pumpAndSettle();
      await save(tester);
      expect(saved()['input'], '');
    },
  );

  testWidgets('a cleared time keeps its seconds and zone only for its owner', (
    tester,
  ) async {
    control('2026-12-21T14:20:35+09:00', {
      'component': 'DateTimeInput',
      'enableDate': true,
      'enableTime': true,
      'min': '2026-12-21',
      'max': '2026-12-21T07:00:00Z',
    });
    await mount(tester);
    for (final reset in [false, true]) {
      await tester.tap(find.byIcon(modern.Icons.clear));
      await tester.pumpAndSettle();
      expect(find.byIcon(modern.Icons.clear), findsNothing);
      if (reset) update('/selection', '');
      await _pickTime(tester, hour: 15, minute: 30, date: true);
      await save(tester);
      expect(
        saved()['input'],
        reset ? '2026-12-21T07:00:00' : '2026-12-21T15:30:35+09:00',
      );
      client.scope!.actions.clear();
    }
  });

  for (final present in [true, false]) {
    testWidgets('optional slider allows a parent read (present=$present)', (
      tester,
    ) async {
      control(0, {'component': 'Slider', 'max': 100});
      component('save')['action']['event']['context']['input'] = {'@path': '/'};
      if (present) {
        data['selection'] = null;
      } else {
        data.remove('selection');
      }
      await mount(tester);
      await save(tester);
      final input = saved()['input'] as Map;
      expect(input.containsKey('selection'), present);
      expect(input['selection'], isNull);
    });
  }

  testWidgets('a slider bound change also blocks a whole-form read', (
    tester,
  ) async {
    control(0, {'component': 'Slider', 'min': 0, 'max': 100});
    component('save')['action']['event']['context']['input'] = {'@path': '/'};
    await mount(tester);
    final slider = find.byType(modern.Slider);
    Future<void> tapMax() =>
        tester.tapAt(tester.getRect(slider).centerRight - const Offset(1, 0));
    await tapMax();
    await tester.pumpAndSettle();
    replace({...component('field'), 'max': 50});
    await onlyCancel(tester);
    update('/selection', 80);
    await onlyCancel(tester);
    expect(tester.widget<modern.Slider>(slider).value, 50);
    expect(find.text('80 is out of range. Use 50'), findsOneWidget);
    await tapMax();
    await tester.pumpAndSettle();
    await save(tester);
    expect(saved()['input']['selection'], 50);
    expect(find.textContaining('out of range'), findsNothing);
  });

  testWidgets('an empty map key cannot register a slider on its parent', (
    tester,
  ) async {
    data['orders'] = {'ja': 20, '': 0};
    component('root')['children']['componentId'] = 'row';
    component('field').addAll({
      'component': 'Slider',
      'value': {'@path': '.'},
      'min': 0,
      'max': 100,
    });
    component('save')['action']['event']['context'] = {
      'input': {'@path': '/orders/ja'},
    };
    await mount(tester);
    expect(find.byType(modern.Slider), findsOneWidget);
    await save(tester);
    expect(saved()['input'], 20);
  });

  const rollbacks = {
    'rollback': (field: '/options/0', owner: '/options/0', expected: 'Red'),
    'vacant': (field: '/options/0/name', owner: '/options/0', expected: null),
    'ancestor rollback': (
      field: '/group/id',
      owner: '/group/id',
      expected: 'A',
    ),
  };
  for (final change in [
    'field',
    'template',
    'row',
    'choice',
    'nested choice',
    ...rollbacks.keys,
    'temporary id',
    'temporary id before hiding',
    'detached',
  ]) {
    final row = change != 'field';
    final nested = change == 'nested choice';
    final rollback = rollbacks[change];
    final beforeHiding = change == 'temporary id before hiding';
    final temporary = beforeHiding || change == 'temporary id';
    final withId = rollback?.owner == '/group/id' || temporary;
    final choice = nested || change == 'choice';
    testWidgets(
      'a hidden constraint applies until the owner changes ($change)',
      (tester) async {
        control(0, {'component': 'Slider', 'min': 0, 'max': 100});
        data['other'] = 30;
        component('root')['children'] = [
          'field',
          if (row) 'inner' else 'limit',
          if (rollback != null || temporary) 'orders',
          'save',
          'cancel',
        ];
        final limit = {...component('field'), 'id': 'limit', 'max': 50};
        components.add(limit);
        if (choice) {
          data['orders'] = ['A'];
          components.add({
            'id': 'choice',
            'component': 'ChoicePicker',
            'variant': 'mutuallyExclusive',
            'value': {'@path': '/orders'},
            'options': [
              for (final v in ['A', 'B']) {'label': v, 'value': v},
            ],
          });
        }
        if (rollback != null || temporary) {
          if (withId) {
            data['group'] = {
              'id': 'A',
              'options': [
                {'id': 'item'},
              ],
            };
          } else {
            data['options'] = [rollback!.expected];
          }
          components.addAll([
            {
              'id': 'orders',
              'component': 'List',
              'children': {'componentId': 'option', 'path': '/orders'},
            },
            {
              'id': 'option',
              'component': 'TextField',
              'label': 'Color',
              'value': {'@path': rollback?.field ?? '/group/options/0/id'},
            },
          ]);
        }
        if (change == 'detached') components.addAll(_layers((_) => '/rows'));
        if (nested) {
          data['items'] = ['x'];
          components.add({
            'id': 'inside',
            'component': 'List',
            'children': {'componentId': 'limit', 'path': '/items'},
          });
        }
        if (row) {
          component('inner')['children'] = {
            'componentId': nested ? 'inside' : 'limit',
            'path': withId
                ? '/group/options'
                : rollback != null
                ? '/options'
                : '/orders',
          };
        }
        await mount(tester);
        if (rollback != null) await edit(tester, value: 'Blue');
        final slider = tester.widget<modern.Slider>(
          find.byType(modern.Slider).first,
        );
        slider.onChanged!(80);
        await onlyCancel(tester);
        if (beforeHiding) await edit(tester, value: 'Blue');
        replace({
          ...component('root'),
          'children': [
            'field',
            if (choice) 'choice',
            if (change == 'detached') 'layer0',
            if (temporary) 'orders',
            'save',
            'cancel',
          ],
        });
        if (nested) replace({...component('inner'), 'children': <String>[]});
        await onlyCancel(tester);
        if (temporary) {
          if (!beforeHiding) await edit(tester, value: 'Blue');
          await edit(tester, value: 'item');
          await onlyCancel(tester);
          update('/group/options/0/id', 'replacement');
        } else if (choice) {
          await tester.tap(find.text('B'));
          await tester.pumpAndSettle();
          expect(hub.contextForSurface(counterId).dataModel.get('/orders'), [
            'B',
          ]);
        } else if (change == 'detached') {
          await tester.pumpWidget(const SizedBox());
          update('/rows', [0, 1]);
          expect(hub.overLimit(counterId), isTrue);
          update('/orders/0/id', 'B');
          update('/rows', []);
          expect(hub.overLimit(counterId), isFalse);
          await _mount(tester, hub);
        } else if (change == 'row' || rollback != null) {
          update('/orders/0/id', 'B');
          if (rollback != null) {
            expect(
              hub.contextForSurface(counterId).dataModel.get(rollback.owner),
              rollback.expected,
            );
          }
        } else if (row) {
          replace({...component('inner'), 'children': <String>[]});
          await onlyCancel(tester);
          replace({
            ...component('inner'),
            'children': {'componentId': 'limit', 'path': '/otherRows'},
          });
        } else {
          replace({'id': 'limit', 'component': 'Text', 'text': 'Review'});
          await onlyCancel(tester);
          replace({
            ...limit,
            'value': {'@path': '/other'},
          });
          // Returning the hidden definition to its old path cannot resurrect
          // a constraint that stopped owning this edit.
          replace(limit);
        }
        await tester.pumpAndSettle();
        await save(tester);
        expect(saved()['input'], 80);
      },
    );
  }

  test('an obsolete map path cannot prevent restoring a separate memo', () {
    final fields = <Json>[
      {
        'id': 'root',
        'component': 'Column',
        'children': ['name', 'memo'],
      },
      {...component('field'), 'id': 'memo'},
      {
        ...component('field'),
        'id': 'name',
        'value': {'@path': '/items/A/name'},
      },
    ];
    data['items'] = {
      'A': {'name': 'initial'},
    };
    client.onMessage(_create(fields, data: data));
    final surface = hub.contextForSurface(counterId);
    final drafts = FormDrafts();
    for (final (id, path) in [
      ('name', '/items/A/name'),
      ('memo', '/selection'),
    ]) {
      drafts.edit(
        counterId,
        surface,
        surface.componentsModel.get(id)!,
        path,
        '/',
        'draft',
      );
    }
    drafts.retract(counterId, surface);
    surface.dataModel.set('/', {...data, 'items': []});
    expect(drafts.skipped(counterId, surface), ['/items/A/name']);
    drafts.decide(counterId, surface, restore: true);
    expect(surface.dataModel.get('/selection'), 'draft');
  });

  test('restore checks expansion after a temporary ID hides a shrink', () {
    final fields = <Json>[
      {
        'id': 'root',
        'component': 'Column',
        'children': ['groups', 'b', 'flags', 'memo', 'layer0'],
      },
      for (final (list, child) in [('groups', 'a'), ('flags', 'identity')])
        {
          'id': list,
          'component': 'List',
          'children': {'componentId': child, 'path': '/$list'},
        },
      {...component('field'), 'id': 'memo'},
      {
        ...component('field'),
        'id': 'identity',
        'value': {'@path': '/groups/0/id'},
      },
      for (final id in ['a', 'b'])
        {
          'id': id,
          'component': 'ChoicePicker',
          'variant': 'multipleSelection',
          'value': {'@path': '/$id'},
          'options': [
            for (final v in ['1', '2']) {'value': v, 'label': v},
          ],
        },
      ..._layers((i) => ['/a', '/b', '/c'][i % 3]),
    ];
    data.addAll({
      'a': ['1', '2'],
      'b': ['1'],
      'c': ['1'],
      'groups': [
        {'id': 'A'},
      ],
      'flags': [
        {'id': 'X'},
      ],
    });
    client.onMessage(_create(fields, data: data));
    final surface = hub.contextForSurface(counterId);
    final drafts = FormDrafts();
    void write(String id, String path, Object value, [String? list]) =>
        drafts.edit(
          counterId,
          surface,
          surface.componentsModel.get(id)!,
          path,
          list == null ? '/' : '/$list/0',
          value,
          owners: [
            if (list != null)
              (template: list, collection: '/$list', row: '/$list/0'),
          ],
        );
    write('a', '/a', ['1'], 'groups');
    write('b', '/b', ['1', '2']);
    write('identity', '/groups/0/id', 'B', 'flags');
    write('memo', '/selection', 'draft');
    expect(surface.dataModel.get('/a'), ['1', '2']);
    drafts.retract(counterId, surface);
    surface.dataModel.set('/', {
      ...data,
      'c': ['1', '2'],
    });
    expect(drafts.canRestore(counterId, surface), isTrue);
    expect(drafts.skipped(counterId, surface), contains('/b'));
    drafts.decide(counterId, surface, restore: true);
    expect(surface.dataModel.get('/b'), ['1']);
    expect(surface.dataModel.get('/selection'), 'draft');
  });

  test(
    'dropping a restored selection can make another exceed the node budget',
    () {
      const first = '2026-01-01';
      const last = '2026-01-02';
      final fields = <Json>[
        {
          'id': 'root',
          'component': 'Column',
          'children': ['memo', 'a', 'b', 'date', 'layer0'],
        },
        {...component('field'), 'id': 'memo'},
        for (final id in ['a', 'b'])
          {
            'id': id,
            'component': 'ChoicePicker',
            'variant': 'multipleSelection',
            'value': {'@path': '/$id'},
            'options': [
              for (final day in [first, last]) {'value': day, 'label': day},
            ],
          },
        {
          'id': 'date',
          'component': 'DateTimeInput',
          'enableDate': true,
          'value': {'@path': '/a/0'},
          'max': {'@path': '/limit'},
        },
        ..._layers((i) => i.isEven ? '/a' : '/b'),
      ];
      data.addAll({
        'a': [first, last],
        'b': [first],
        'limit': last,
      });
      client.onMessage(_create(fields, data: data));
      final surface = hub.contextForSurface(counterId);
      final drafts = FormDrafts();
      void write(String id, String path, Object value) => drafts.edit(
        counterId,
        surface,
        surface.componentsModel.get(id)!,
        path,
        '/',
        value,
      );
      write('a', '/a', [last]);
      write('b', '/b', [first, last]);
      write('memo', '/selection', 'unsaved');
      drafts.retract(counterId, surface);
      surface.dataModel.set('/', {...data, 'limit': first});
      expect(drafts.canRestore(counterId, surface), isTrue);
      expect(drafts.skipped(counterId, surface), ['/a', '/b']);
      drafts.decide(counterId, surface, restore: true);
      expect(surface.dataModel.get('/selection'), 'unsaved');
      expect(surface.dataModel.get('/a'), [first, last]);
      expect(surface.dataModel.get('/b'), [first]);
    },
  );

  testWidgets('filling a vacant row releases its hidden slider bound', (
    tester,
  ) async {
    control(0, {'component': 'Slider', 'min': 0, 'max': 100});
    data['groups'] = [null];
    component('root')['children'] = ['field', 'list', 'save', 'cancel'];
    components.addAll([
      {
        'id': 'list',
        'component': 'List',
        'children': {'componentId': 'vacantRow', 'path': '/groups'},
      },
      {
        'id': 'vacantRow',
        'component': 'Column',
        'children': ['limit', 'note'],
      },
      {...component('field'), 'id': 'limit', 'max': 50},
      {
        'id': 'note',
        'component': 'TextField',
        'label': 'Note',
        'variant': 'shortText',
        'value': {'@path': 'note'},
      },
    ]);
    await mount(tester);
    tester.widget<modern.Slider>(find.byType(modern.Slider).first).onChanged!(
      80,
    );
    await onlyCancel(tester);
    await tester.enterText(find.byType(modern.TextField), 'local note');
    await tester.pumpAndSettle();
    replace({
      ...component('root'),
      'children': ['field', 'save', 'cancel'],
    });
    await onlyCancel(tester);
    update('/groups/0/n', 1);
    await tester.pumpAndSettle();
    expect(
      hub.contextForSurface(counterId).dataModel.get('/groups/0/note'),
      'local note',
    );
    await save(tester);
    expect(saved()['input'], 80);
  });

  for (final (named, child) in [(false, 'n'), (true, 'n'), (true, 'id')]) {
    testWidgets(
      'a date picker keeps only the current row owner (named=$named, child=$child)',
      (tester) async {
        const day = '2026-10-20';
        control(day, {
          'component': 'DateTimeInput',
          'enableDate': true,
          'enableTime': false,
        });
        data['groups'] = named ? {'A': null} : [null];
        component('root')['children'] = ['pickerList', 'save', 'cancel'];
        components.addAll([
          {
            'id': 'pickerList',
            'component': 'List',
            'children': {'componentId': 'pickerRow', 'path': '/groups'},
          },
          {
            'id': 'pickerRow',
            'component': 'Column',
            'children': ['field', 'rowNote'],
          },
          {
            'id': 'rowNote',
            'component': 'TextField',
            'label': 'Note',
            'value': {'@path': 'note'},
          },
        ]);
        await mount(tester);
        if (!named) {
          await tester.enterText(find.byType(modern.TextField), 'local note');
          await tester.pumpAndSettle();
        }
        await tester.tap(find.byIcon(modern.Icons.calendar_today));
        await tester.pumpAndSettle();
        update('/groups/${named ? 'A' : '0'}/$child', 1);
        await tester.pumpAndSettle();
        await tester.tap(find.text('21'));
        await tester.tap(find.text('OK'));
        await tester.pumpAndSettle();
        await save(tester);
        expect(saved()['input'], named ? '2026-10-21' : day);
      },
    );
  }

  for (final removed in ['A', 'B']) {
    testWidgets('a date picker follows its named row after removing $removed', (
      tester,
    ) async {
      const day = '2026-10-20';
      control(day, {
        'component': 'DateTimeInput',
        'enableDate': true,
        'enableTime': false,
      });
      data['groups'] = {'A': {}, 'B': {}};
      component('root')['children'] = ['pickerList', 'save', 'cancel'];
      components.add({
        'id': 'pickerList',
        'component': 'List',
        'children': {'componentId': 'field', 'path': '/groups'},
      });
      await mount(tester);
      await tester.tap(find.byIcon(modern.Icons.calendar_today).at(1));
      await tester.pumpAndSettle();
      update('/groups/$removed', null);
      await tester.pumpAndSettle();
      if (removed == 'A') {
        await tester.tap(find.text('21'));
        await tester.tap(find.text('OK'));
        await tester.pumpAndSettle();
      } else {
        expect(find.text('21'), findsNothing);
      }
      await save(tester);
      expect(saved()['input'], removed == 'A' ? '2026-10-21' : day);
    });
  }

  testWidgets('an old map edit cannot preserve an unrelated new record', (
    tester,
  ) async {
    control('original', {});
    data['groups'] = {'A': null, 'B': {}};
    component('root')['children'] = ['mapList', 'save', 'cancel'];
    component('field')['value'] = {'@path': '/groups/A/n'};
    component('save')['action']['event']['context'] = {
      'input': {'@path': '/groups/A'},
    };
    components.addAll([
      {
        'id': 'mapList',
        'component': 'Column',
        'children': {'componentId': 'note', 'path': '/groups'},
      },
      {
        'id': 'note',
        'component': 'TextField',
        'label': 'Note',
        'value': {'@path': 'note'},
      },
    ]);
    await mount(tester);
    await edit(tester, index: 1, value: 'memoB');
    replace({
      'id': 'mapList',
      'component': 'Column',
      'children': ['field'],
    });
    await tester.pumpAndSettle();
    await edit(tester, value: 'old');
    update('/groups/A/id', 1);
    await tester.pumpAndSettle();
    await save(tester);
    expect(saved()['input'], {'id': 1});
    expect(
      hub.contextForSurface(counterId).dataModel.get('/groups/B/note'),
      'memoB',
    );
  });

  for (final child in ['name', 'id']) {
    testWidgets('a named null row keeps its external edit ($child)', (
      tester,
    ) async {
      control('original', {});
      data['groups'] = {'A': null};
      component('root')['children'] = ['namedList', 'save', 'cancel'];
      components.add({
        'id': 'namedList',
        'component': 'List',
        'children': {'componentId': 'field', 'path': '/groups'},
      });
      await mount(tester);
      await edit(tester, value: 'memo');
      update('/groups/A/$child', 'A');
      await tester.pumpAndSettle();
      await save(tester);
      expect(saved()['input'], 'memo');
    });
  }

  testWidgets('restore the first selection alongside its date constraint', (
    tester,
  ) async {
    const day = '2026-01-02';
    control([], {
      'component': 'ChoicePicker',
      'variant': 'multipleSelection',
      'options': [
        {'label': day, 'value': day},
      ],
    });
    component('root')['children'] = ['field', 'date', 'save', 'cancel'];
    components.add({
      'id': 'date',
      'component': 'DateTimeInput',
      'value': {'@path': '/selection/0'},
      'enableDate': true,
      'enableTime': false,
    });
    await mount(tester);
    await tester.tap(find.text(day));
    await tester.pumpAndSettle();
    await tester.pumpWidget(const SizedBox());
    client.onRetract(channelOf(counterId));
    client.scope = TestScope('second');
    client.onMessage(_create(components, data: data));
    expect(hub.canRestore(counterId), isTrue);
    hub.reviewInput(counterId, restore: true);
    await _mount(tester, hub);
    await save(tester);
    expect(saved()['input'], [day]);
  });

  for (final (restoredValue, largeOwner, count) in [
    ('b', false, 1),
    ('c', false, 1),
    ('b', true, 1),
    ('c', true, 1),
    ('c', true, 128),
  ]) {
    testWidgets(
      'a hidden choice validates a restored item edit ($restoredValue, large owner: $largeOwner, controls: $count)',
      (tester) async {
        if (count > 1) {
          await tester.binding.setSurfaceSize(const Size(1200, 30000));
          addTearDown(() => tester.binding.setSurfaceSize(null));
        }
        control(
          ['a', 'b'],
          {
            'value': {'@path': '/selection/0'},
          },
        );
        component('root')['children'] = [
          'field',
          largeOwner ? 'choiceList' : 'choice',
          'save',
          'cancel',
        ];
        if (largeOwner) {
          data['choiceRows'] = [
            {'extra': 'x' * 32768},
          ];
          components.add({
            'id': 'choiceList',
            'component': 'List',
            'children': {'path': '/choiceRows', 'componentId': 'choices'},
          });
          components.add({
            'id': 'choices',
            'component': 'Column',
            'children': ['choice', for (var i = 1; i < count; i++) 'choice$i'],
          });
        }
        components.add({
          'id': 'choice',
          'component': 'ChoicePicker',
          'variant': 'multipleSelection',
          'value': {'@path': '/selection'},
          'options': [
            for (final value in ['a', 'b', 'c'])
              {'label': value, 'value': value},
          ],
        });
        for (var i = 1; i < count; i++) {
          components.add({...component('choice'), 'id': 'choice$i'});
        }
        await mount(tester);
        await edit(tester, value: 'x');
        await onlyCancel(tester);
        replace({
          ...component('root'),
          'children': ['field', 'save', 'cancel'],
        });
        await tester.pumpAndSettle();
        await edit(tester, value: 'b');
        await onlyCancel(tester);
        if (restoredValue != 'b') await edit(tester, value: restoredValue);
        await tester.pumpWidget(const SizedBox());
        client.onRetract(channelOf(counterId));
        client.scope = TestScope('second');
        component('root')['children'] = ['field', 'save', 'cancel'];
        client.onMessage(_create(components, data: data));
        expect(hub.canRestore(counterId), restoredValue == 'c');
        if (restoredValue == 'b') {
          expect(hub.skippedDrafts(counterId), ['/selection/0']);
        } else {
          hub.reviewInput(counterId, restore: true);
          await _mount(tester, hub);
          await save(tester);
          expect(saved()['input'], ['c', 'b']);
        }
      },
    );
  }

  testWidgets('missing numeric interpolation blocks only one click', (
    tester,
  ) async {
    control('x', {});
    data['total'] = 1;
    component('save')['action']['event']['context'] = {
      'input': {
        '@call': 'formatString',
        'args': {'value': r'${formatNumber(value:/total)}'},
      },
    };
    await mount(tester);
    for (final value in [1, null, 42]) {
      update('/total', value);
      await tester.pumpAndSettle();
      await save(tester);
    }
    expect(client.scope!.actions.map((m) => m['action']['context']['input']), [
      '1',
      '42',
    ]);
  });

  testWidgets('a slider without steps keeps fractional values', (tester) async {
    control(0, {'component': 'Slider', 'max': 10});
    await mount(tester);
    final slider = tester.widget<modern.Slider>(find.byType(modern.Slider));
    expect(slider.divisions, isNull);
    slider.onChanged!(2.25);
    await tester.pumpAndSettle();
    await save(tester);
    expect(saved()['input'], 2.25);
  });

  testWidgets('unweighted checkboxes scroll to the last row', (tester) async {
    data['rows'] = [
      for (var i = 0; i < 30; i++) {'label': 'Row $i', 'value': false},
    ];
    component('root').addAll({
      'component': 'Column',
      'children': {'componentId': 'field', 'path': '/rows'},
    });
    component('field').addAll({
      'component': 'CheckBox',
      'label': {'@path': 'label'},
      'value': {'@path': 'value'},
    });
    await mount(tester);
    await tester.ensureVisible(find.text('Row 29'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Row 29'));
    await tester.pumpAndSettle();
    expect(
      hub.contextForSurface(counterId).dataModel.get('/rows/29/value'),
      true,
    );
  });

  for (final alias in [false, true]) {
    for (final change in ['same', 'changed', 'dynamic']) {
      final changed = change != 'same';
      final dynamicLabel = change == 'dynamic';
      testWidgets('picker options on reconnect alias=$alias change=$change', (
        tester,
      ) async {
        control(
          ['a'],
          {
            'component': 'ChoicePicker',
            'variant': 'mutuallyExclusive',
            'options': [
              for (final v in ['a', 'b'])
                {
                  'label': dynamicLabel && v == 'b'
                      ? {'@path': '/choiceName'}
                      : v,
                  'value': v,
                },
            ],
          },
        );
        data['choiceName'] = 'Second';
        component('root')['children'] = ['field', 'alias', 'note', 'save'];
        data['note'] = '';
        for (final id in ['alias', 'note']) {
          components.add({
            'id': id,
            'component': 'TextField',
            'label': id,
            'value': {'@path': id == 'alias' ? '/selection/0' : '/note'},
          });
        }
        await mount(tester);
        if (alias) {
          await edit(tester, value: 'b');
        } else {
          await tester.tap(find.text(dynamicLabel ? 'Second' : 'b'));
          await tester.pumpAndSettle();
        }
        await edit(tester, index: 1, value: 'memo');
        await tester.pumpWidget(const SizedBox());
        client.onRetract(channelOf(counterId));
        client.scope = TestScope('second');
        if (dynamicLabel) {
          data['choiceName'] = 'Different';
        } else if (changed) {
          component('field')['options'][1]['label'] = 'Changed';
        }
        client.onMessage(_create(components, data: data));
        expect(hub.canRestore(counterId), true);
        hub.reviewInput(counterId, restore: true);
        await _mount(tester, hub);
        expect(hub.contextForSurface(counterId).dataModel.get('/note'), 'memo');
        await save(tester);
        expect(saved()['input'], [changed ? 'a' : 'b']);
      });
    }
  }

  testWidgets('missing date bound disables selection until it resolves', (
    tester,
  ) async {
    control('', {
      'component': 'DateTimeInput',
      'max': {'@path': '/upper'},
    });
    await mount(tester);
    bool enabled() => tester
        .widget<modern.InputDecorator>(find.byType(modern.InputDecorator).first)
        .decoration
        .enabled;
    expect(enabled(), false);
    update('/upper', '2100-01-01');
    await tester.pumpAndSettle();
    expect(enabled(), true);
    await tester.tap(find.byIcon(modern.Icons.calendar_today));
    await tester.pumpAndSettle();
    update('/upper', null);
    await tester.pumpAndSettle();
    await tester.tap(find.text('OK'));
    await tester.pumpAndSettle();
    expect(hub.contextForSurface(counterId).dataModel.get('/selection'), '');
  });

  for (final tick in fixture['sliderTicks']) {
    for (final key in ['valid', 'invalid']) {
      testWidgets(
        'slider tick ${tick[key]} at minimum ${tick["min"]} is $key',
        (tester) async {
          control(tick[key], {
            'component': 'Slider',
            for (final k in ['min', 'max', 'steps']) k: tick[k],
          });
          await mount(tester);
          await save(tester);
          expect(client.scope!.actions.length, key == 'valid' ? 1 : 0);
        },
      );
    }
  }
  testWidgets('a stale choice cannot reintroduce a removed option', (
    tester,
  ) async {
    List<Json> options(String next) => [
      for (final v in ['a', next]) {'label': v, 'value': v},
    ];
    control(
      ['a'],
      {
        'component': 'ChoicePicker',
        'variant': 'multipleSelection',
        'options': options('b'),
      },
    );
    await mount(tester);
    replace({...component('field'), 'options': options('c')});
    await tester.tap(find.text('b'));
    await tester.pumpAndSettle();
    await save(tester);
    expect(saved()['input'], ['a']);
  });

  testWidgets('numeric aliases require a displayable number', (tester) async {
    control('3', {'variant': 'number'});
    component('root')['children'] = ['field', 'alias', 'save', 'cancel'];
    components.add({
      ...component('field'),
      'id': 'alias',
      'variant': 'shortText',
    });
    await mount(tester);
    final samples = fixture['numericInput'];
    for (final value in samples['invalid']) {
      await edit(tester, index: 1, value: value);
      await onlyCancel(tester);
    }
    await edit(tester, index: 1, value: samples['valid']);
    await save(tester);
    expect(saved()['input'], samples['valid']);
  });

  for (final depth in [49, 50]) {
    testWidgets('depth $depth recovers when a row disappears', (tester) async {
      components.clear();
      components.addAll([
        {
          'id': 'root',
          'component': 'List',
          'children': {'componentId': 'c0', 'path': '/rows'},
        },
        for (var i = 0; i < depth; i++)
          {
            'id': 'c$i',
            'component': 'Column',
            'children': ['c${i + 1}'],
          },
        textComponent('c$depth', 'Row'),
      ]);
      data['rows'] = [];
      client.onMessage(_create(components, data: data));
      update('/rows', [1]);
      expect(hub.overLimit(counterId), depth == 50);
      update('/rows', []);
      expect(hub.overLimit(counterId), isFalse);
    });
  }

  testWidgets('reselecting drops obsolete choices but keeps available ones', (
    tester,
  ) async {
    List<Json> options(String second) => [
      for (final value in ['a', second]) {'label': value, 'value': value},
    ];
    control(
      ['a'],
      {
        'component': 'ChoicePicker',
        'variant': 'multipleSelection',
        'options': options('b'),
      },
    );
    await mount(tester);
    await tester.tap(find.text('b'));
    await tester.pumpAndSettle();
    replace({...component('field'), 'options': options('c')});
    await onlyCancel(tester);
    await tester.tap(find.text('c'));
    await tester.pumpAndSettle();
    await tester.pumpWidget(const SizedBox());
    client.onRetract(channelOf(counterId));
    client.scope = TestScope('second');
    component('field')['options'] = options('c');
    client.onMessage(_create(components, data: data));
    expect(hub.canRestore(counterId), isTrue);
    hub.reviewInput(counterId, restore: true);
    await _mount(tester, hub);
    await save(tester);
    expect(saved()['input'], ['a', 'c']);
    client.scope!.actions.clear();
    replace({
      ...component('field'),
      'variant': 'mutuallyExclusive',
      'options': options('c').take(1).toList(),
    });
    await onlyCancel(tester);
    await tester.tap(find.text('a'));
    await tester.pumpAndSettle();
    await save(tester);
    expect(saved()['input'], ['a']);
  });

  testWidgets('a repeated map key does not identify an anonymous array row', (
    tester,
  ) async {
    control('', {
      'value': {'@path': '/orders/0/ja'},
    });
    data['orders'] = [
      {'id': 'common', 'ja': 'A'},
      {'id': 'common', 'ja': 'B'},
    ];
    component('root')['children'] = ['list', 'field', 'save'];
    components.addAll([
      {
        'id': 'list',
        'component': 'List',
        'children': {'path': '/orders', 'componentId': 'inner'},
      },
      {
        'id': 'text',
        'component': 'Text',
        'text': {'@path': '.'},
      },
    ]);
    component('inner')['children'] = {'path': '.', 'componentId': 'text'};
    component('save')['action']['event']['context'] = {
      'input': {'@path': '/orders/0/ja'},
    };
    await mount(tester);
    await edit(tester);
    expect(displayed(tester), 'for A');
    update('/orders/1/ja', 'A');
    await tester.pumpAndSettle();
    await save(tester);
    expect(saved()['input'], 'A');
  });

  testWidgets('an absent optional message does not suppress the action', (
    tester,
  ) async {
    control('ok', {});
    data['profile'] = <String, dynamic>{};
    final event = component('save')['action']['event'];
    event['userMessage'] = {'@path': '/profile/name'};
    await mount(tester);
    await save(tester);
    expect(saved()['input'], 'ok');
    expect(
      client.scope!.actions.single['action'],
      isNot(contains('userMessage')),
    );
    client.scope!.actions.clear();
    update('/profile/name', 'message');
    await tester.pumpAndSettle();
    await save(tester);
    expect(client.scope!.actions.single['action']['userMessage'], 'message');
    client.scope!.actions.clear();
    event['userMessage'] = {
      '@call': 'formatString',
      'args': {
        'value': {'@path': '/profile/missing'},
      },
    };
    replace(component('save'));
    await onlyCancel(tester);
  });

  for (final confirm in ['before', 'after', 'pending']) {
    testWidgets(
      'a new form can restore its edit with previous confirmation $confirm',
      (tester) async {
        control('A', {});
        data['next'] = 'B';
        components.add({
          ...component('field'),
          'id': 'next',
          'value': {'@path': '/next'},
        });
        await mount(tester);
        await edit(tester, value: 'pending A');
        component('root')['children'] = ['next', 'save'];
        replace(component('root'));
        void accept() {
          data['selection'] = 'pending A';
          update('/selection', 'pending A');
        }

        if (confirm == 'before') accept();
        await tester.pumpAndSettle();
        await edit(tester, value: 'pending B');
        if (confirm == 'after') accept();
        await tester.pumpWidget(const SizedBox());
        client.onRetract(channelOf(counterId));
        client.scope = TestScope('restore');
        client.onMessage(_create(components, data: data));
        expect(hub.canRestore(counterId), isTrue);
        hub.reviewInput(counterId, restore: true);
        await _mount(tester, hub);
        expect(displayed(tester), 'pending B');
        await save(tester);
        expect(saved()['input'], data['selection']);
      },
    );
  }

  testWidgets('a new form restores a replacement edit to the same path', (
    tester,
  ) async {
    control('A', {});
    components.add({...component('field'), 'id': 'next'});
    await mount(tester);
    await edit(tester, value: 'pending A');
    component('root')['children'] = ['next', 'save'];
    replace(component('root'));
    await tester.pumpAndSettle();
    await edit(tester, value: 'pending B');
    await tester.pumpWidget(const SizedBox());
    client.onRetract(channelOf(counterId));
    client.scope = TestScope('restore');
    client.onMessage(_create(components, data: data));
    expect(hub.canRestore(counterId), isTrue);
    hub.reviewInput(counterId, restore: true);
    await _mount(tester, hub);
    expect(displayed(tester), 'pending B');
  });

  testWidgets('a replacement editor in the same template row can restore', (
    tester,
  ) async {
    control('unused', {});
    data['rows'] = [
      {'id': 'A', 'name': 'initial'},
    ];
    component('root')['children'] = ['rows', 'save'];
    component('field')['value'] = {'@path': 'name'};
    final rows = {
      'id': 'rows',
      'component': 'List',
      'children': {'path': '/rows', 'componentId': 'field'},
    };
    components.addAll([
      rows,
      {...component('field'), 'id': 'next'},
    ]);
    await mount(tester);
    await edit(tester, value: 'pending A');
    rows['children'] = {'path': '/rows', 'componentId': 'next'};
    replace(rows);
    await tester.pumpAndSettle();
    await edit(tester, value: 'pending B');
    await tester.pumpWidget(const SizedBox());
    client.onRetract(channelOf(counterId));
    client.scope = TestScope('restore');
    client.onMessage(_create(components, data: data));
    expect(hub.canRestore(counterId), isTrue);
    hub.reviewInput(counterId, restore: true);
    await _mount(tester, hub);
    expect(displayed(tester), 'pending B');
  });

  void checkMapOwnership(
    String scenario, {
    bool outside = true,
    _HideMap hide = _HideMap.never,
    _ParentUpdate? parent,
    Json? transition,
    bool localFill = false,
    bool shared = false,
    String? rebind,
  }) {
    testWidgets(
      'an id key belongs to the retained map template until its last reference changes ($scenario)',
      (tester) async {
        final selection = transition?['selection'] == true;
        final nested =
            transition != null || parent != null || shared || rebind == "outer";
        final relative = nested && transition == null;
        final hidden = hide != _HideMap.never;
        final hideBoth = hide == _HideMap.withField;
        final hideFirst =
            hideBoth || hide == _HideMap.beforeEdit || rebind != null;
        final replaceParent =
            parent?.replaced ?? transition?['expected'] == 'initial';
        final local = parent == _ParentUpdate.localVacancy;
        final reconnect = parent?.reconnecting ?? false;
        data['orders'] = {'ja': '氏名', 'id': 'A'};
        if (outside) {
          // Indexing an unrelated editor must not freeze the set of maps
          // before the hidden templates have been retained.
          data['ratings'] = [
            {'rating': 1},
          ];
          components.addAll([
            {
              'id': 'ratings',
              'component': 'List',
              'children': {'path': '/ratings', 'componentId': 'rating'},
            },
            {
              'id': 'rating',
              if (selection) ...{
                'component': 'ChoicePicker',
                'variant': transition?['multiple'] == true
                    ? 'multipleSelection'
                    : 'mutuallyExclusive',
                'value': {'@path': '/groups'},
                'options': [
                  for (final v in ['Red', 'Blue']) {'label': v, 'value': v},
                ],
              } else ...{
                'component': 'Slider',
                'max': 5,
                'value': {'@path': 'rating'},
              },
            },
          ]);
          component('root').addAll({
            'component': 'Column',
            'children': [
              'ratings',
              nested ? 'outer' : 'inner',
              if (shared) 'second',
              'field',
              'save',
            ],
          });
          if (nested) {
            data['groups'] =
                transition?['before'] ??
                [
                  {
                    if (!local && parent != _ParentUpdate.vacancy) 'id': 'X',
                    if (reconnect) 'padding': 'x' * 32768,
                    'orders': data.remove('orders'),
                  },
                ];
            data['other'] = [];
            if (shared) {
              data['other'] = [
                {
                  'orders': {'en': 'Name'},
                },
              ];
              components.add({
                'id': 'second',
                'component': 'List',
                'children': {'path': '/other', 'componentId': 'inner'},
              });
            }
            components.add({
              'id': 'outer',
              'component': 'List',
              'children': {
                'path': transition?['outer'] ?? '/groups',
                'componentId': 'inner',
              },
            });
          }
          component('inner')['children'] = {
            'path': relative ? 'orders' : '/orders',
            'componentId': 'text',
          };
          components.add({
            'id': 'text',
            'component': 'Text',
            'text': {'@path': '.'},
          });
        } else {
          component('root')['children']['componentId'] = 'row';
        }
        final orders = relative ? '/groups/0/orders' : '/orders';
        component('field')['value'] = {'@path': outside ? '$orders/ja' : '.'};
        component('save')['action']['event']['context'] = {
          'input': {'@path': orders},
        };
        if (localFill) {
          components.add({
            ...component('field'),
            'id': 'fill',
            'value': {'@path': transition!['path']},
          });
        }
        if (reconnect) {
          data['memo'] = '';
          components.add({
            ...component('field'),
            'id': 'memo',
            'value': {'@path': '/memo'},
          });
        }
        if (local) {
          final groups = data['groups'];
          data['groups'] = [null];
          await mount(tester);
          data['groups'] = groups;
          await edit(tester, value: 'created');
          await tester.pumpAndSettle();
        } else if (scenario == 'outside') {
          final root = component('root');
          final children = root['children'];
          root['children'] = ['field', 'save'];
          await mount(tester);
          await edit(tester, value: 'draft A');
          replace({...root, 'children': children});
          await tester.pumpAndSettle();
          update('$orders/id', 'new');
          await tester.pumpAndSettle();
          await save(tester);
          expect(saved()['input'], {'ja': '氏名', 'id': 'new'});
          client.scope!.actions.clear();
        } else {
          await mount(tester);
        }
        if (selection) {
          await tester.tap(
            find.text(transition?['multiple'] == true ? 'Red' : 'Blue'),
          );
          await tester.pumpAndSettle();
          expect(hub.contextForSurface(counterId).dataModel.get('/groups'), [
            'Blue',
          ]);
        }
        if (!outside) await edit(tester, index: 1, value: 'temporary');
        // An edit after redirection must use its new owner, even when
        // replacing a draft made while the map was still registered.
        if (rebind != null) await edit(tester, value: 'first');
        if (!hideFirst) await edit(tester, value: '名前');
        if (hideBoth) {
          component('root')['children'] = [
            if (reconnect) 'memo',
            if (localFill) 'fill',
            'save',
          ];
          replace(component('root'));
          update('/progress', 1);
          await tester.pumpAndSettle();
        }
        if (reconnect) {
          await edit(tester, value: 'memo');
          await tester.pumpWidget(const SizedBox());
          client.onRetract(channelOf(counterId));
          client.scope = TestScope('restore');
          if (replaceParent) data['groups'][0]['id'] = 'Y';
          client.onMessage(_create(components, data: data));
          expect(hub.canRestore(counterId), isTrue);
          hub.reviewInput(counterId, restore: true);
          await _mount(tester, hub);
          expect(displayed(tester), 'memo');
          update('/memo', 'memo');
        } else if (transition != null) {
          if (localFill) {
            await edit(tester, value: 'X');
            expect(
              hub
                  .contextForSurface(counterId)
                  .dataModel
                  .get(transition['path']),
              'X',
            );
          } else {
            update(transition['path'] ?? '/groups', transition['after']);
          }
          await tester.pumpAndSettle();
          if (selection) {
            expect(hub.contextForSurface(counterId).dataModel.get('/groups'), [
              'Red',
            ]);
          }
        } else if (parent == _ParentUpdate.id) {
          update('/groups/0/id', 'Y');
          await tester.pumpAndSettle();
        } else if (parent != null) {
          if (local || parent == _ParentUpdate.vacancy) {
            update('/groups', [null]);
          }
          if (parent == _ParentUpdate.newArray) data['groups'][0]['id'] = 'Y';
          update('/groups', data['groups']);
          await tester.pumpAndSettle();
        }
        if (rebind != null) {
          replace({
            ...component(rebind),
            'children': {
              'path': '/other',
              'componentId': nested ? 'inner' : 'text',
            },
          });
        }
        if (hidden) {
          replace({
            ...component('root'),
            'children': ['ratings', if (shared) 'second', 'field', 'save'],
          });
        }
        if (hideFirst) {
          await tester.pumpAndSettle();
          await edit(tester, value: '名前');
        }
        update('$orders/id', 'B');
        await tester.pumpAndSettle();
        await save(tester);
        expect(saved()['input'], {
          'ja': rebind != null || replaceParent ? '氏名' : '名前',
          'id': 'B',
        });
        if (hidden) {
          client.scope!.actions.clear();
          await edit(tester, value: 'お名前');
          update('$orders/id', 'C');
          await tester.pumpAndSettle();
          await save(tester);
          expect(saved()['input'], {
            'ja': replaceParent ? '氏名' : 'お名前',
            'id': 'C',
          });
        }
      },
    );
  }

  final transitions = jsonDecode(
    File('../../spec/fixtures/a2ui-v1/template-owners.json').readAsStringSync(),
  ) as List;
  for (final transition in transitions.cast<Json>()) {
    checkMapOwnership(
      transition['name'],
      hide: _HideMap.withField,
      transition: transition,
    );
  }
  for (final direct in [true, false]) {
    checkMapOwnership(
      'selection rollback direct=$direct',
      hide: _HideMap.withField,
      transition: {
        'selection': true,
        'before': ['Red'],
        'expected': 'initial',
        if (!direct) 'path': '/ratings/0/id',
        'after': direct ? ['Red'] : 'B',
      },
    );
  }
  checkMapOwnership(
    'child selection confirmation',
    hide: _HideMap.withField,
    transition: {
      'selection': true,
      'multiple': true,
      'before': ['Red', 'Blue'],
      'path': '/groups/0',
      'after': 'Red',
      'expected': 'initial',
    },
  );
  for (final localFill in [false, true]) {
    checkMapOwnership(
      'child write fills a vacancy (local: $localFill)',
      localFill: localFill,
      hide: _HideMap.withField,
      transition: {
        'before': [null],
        'path': '/groups/0/n',
        'after': 1,
        'expected': 'initial',
      },
    );
  }
  checkMapOwnership(
    'ancestor array replacement',
    hide: _HideMap.withField,
    transition: {
      'outer': '/groups/0/items',
      'before': [
        {
          'n': 1,
          'items': ['a'],
        },
        {
          'n': 2,
          'items': ['a'],
        },
      ],
      'after': [
        {
          'n': 1,
          'items': ['a'],
        },
        {
          'n': 1,
          'items': ['a'],
        },
      ],
      'expected': 'initial',
    },
  );
  checkMapOwnership('row', outside: false);
  checkMapOwnership('outside');
  checkMapOwnership('hide', hide: _HideMap.afterEdit);
  checkMapOwnership('shared child', shared: true, hide: _HideMap.beforeEdit);
  checkMapOwnership('hide first', hide: _HideMap.beforeEdit);
  checkMapOwnership('hide both', hide: _HideMap.withField);
  for (final parent in _ParentUpdate.values) {
    checkMapOwnership(
      'parent ${parent.name}',
      hide: _HideMap.withField,
      parent: parent,
    );
  }
  checkMapOwnership('rebind', rebind: 'inner');
  checkMapOwnership('rebind outer', rebind: 'outer');

  for (final (change, id, note) in [
    ('replacement', 'B', 'new'),
    ('reused ID', 'A', 'old'),
    ('same value', 'B', 'old'),
    ('unrelated', 'A', 'old!!'),
  ]) {
    testWidgets('check row ownership before the next frame ($change)', (
      tester,
    ) async {
      data['orders'][0]['note'] = 'old';
      component('root')['children']['componentId'] = 'row';
      component('field')['value'] = {'@path': 'note'};
      component('save')['action']['event']['context'] = {
        'input': {'@path': '.'},
      };
      await mount(tester);
      await tester.showKeyboard(find.byType(modern.TextField));
      if (change == 'unrelated') {
        update('/progress', 1);
      } else {
        update('/orders/0', {'id': id, 'note': note});
      }
      tester.testTextInput.enterText('old!');
      tester.testTextInput.enterText('old!!');
      await tester.pumpAndSettle();
      expect(displayed(tester), note);
      await save(tester);
      expect(saved()['input'], {'id': id, 'note': note});
      await edit(tester, value: 'fresh');
      expect(displayed(tester), 'fresh');
    });
  }

  for (final changedOwner in [false, true]) {
    testWidgets('restored drafts recheck sibling collisions ($changedOwner)', (
      tester,
    ) async {
      control('original', {
        'value': {'@path': '/selection'},
      });
      data['groups'] = [
        {'name': 'A'},
        {'name': 'B'},
      ];
      data['flags'] = [
        {'id': 'X'},
      ];
      data['memo'] = 'initial';
      component('root')['children'] = [
        'flags',
        'second',
        'groups',
        'memo',
        'save',
      ];
      components.addAll([
        {
          'id': 'flags',
          'component': 'List',
          'children': {'path': '/flags', 'componentId': 'first'},
        },
        {
          'id': 'groups',
          'component': 'List',
          'children': {'path': '/groups', 'componentId': 'field'},
        },
        {
          ...component('field'),
          'id': 'first',
          'value': {'@path': '/groups/0/name'},
        },
        {
          ...component('field'),
          'id': 'second',
          'value': {'@path': '/groups/1/name'},
        },
        {
          ...component('field'),
          'id': 'memo',
          'value': {'@path': '/memo'},
        },
      ]);
      await mount(tester);
      await edit(tester, index: 0, value: 'C');
      await edit(tester, index: 1, value: 'A');
      await edit(tester, index: 3, value: 'draft');
      await edit(tester, index: 4, value: 'memo');
      await tester.pumpWidget(const SizedBox());
      client.onRetract(channelOf(counterId));
      client.scope = TestScope('new');
      if (changedOwner) {
        data['flags'] = [
          {'id': 'Y'},
        ];
      }
      client.onMessage(_create(components, data: data));
      expect(
        hub.skippedDrafts(counterId),
        unorderedEquals(
          changedOwner
              ? ['/groups/0/name', '/groups/1/name', '/selection']
              : [],
        ),
      );
      expect(hub.canRestore(counterId), isTrue);
      hub.reviewInput(counterId, restore: true);
      await _mount(tester, hub);
      await save(tester);
      final model = hub.contextForSurface(counterId).dataModel;
      expect(model.get('/memo'), 'memo');
      expect(
        model.get('/groups'),
        changedOwner
            ? [
                {'name': 'A'},
                {'name': 'B'},
              ]
            : [
                {'name': 'C'},
                {'name': 'A'},
              ],
      );
      expect(saved()['input'], changedOwner ? 'original' : 'draft');
    });
  }

  for (final hide in [false, true]) {
    testWidgets(
      'a standalone edit needs an unchanged confirmed map row on reconnect (hidden: $hide)',
      (tester) async {
        control('', {
          'value': {'@path': '/orders/a/note'},
        });
        data['orders'] = {
          'a': {'id': 7, 'name': 'A', 'note': ''},
        };
        data['memo'] = '';
        components.add({
          ...component('field'),
          'id': 'memo',
          'value': {'@path': '/memo'},
        });
        component('root')['children'] = ['inner', 'field', 'memo', 'save'];
        component('inner')['children'] = {
          'path': '/orders',
          'componentId': 'label',
        };
        await mount(tester);
        if (hide) {
          component('root')['children'] = ['field', 'memo', 'save'];
          replace(component('root'));
          await tester.pumpAndSettle();
        }
        // Restoring an unrelated edit must keep the live row registration.
        await edit(tester, index: 1, value: 'memo');
        await tester.pumpWidget(const SizedBox());
        client.onRetract(channelOf(counterId));
        client.scope = TestScope('memo');
        client.onMessage(_create(components, data: data));
        expect(hub.canRestore(counterId), isTrue);
        hub.reviewInput(counterId, restore: true);
        update('/memo', 'memo');
        await _mount(tester, hub);
        await edit(tester);
        await tester.pumpWidget(const SizedBox());
        client.onRetract(channelOf(counterId));
        client.scope = TestScope('second');
        data['orders']['a']['name'] = 'B';
        client.onMessage(_create(components, data: data));
        expect(hub.canRestore(counterId), isFalse);
        expect(hub.skippedDrafts(counterId), ['/orders/a/note']);
        update('/orders/a/name', 'A');
        expect(hub.canRestore(counterId), isTrue);
        hub.reviewInput(counterId, restore: true);
        expect(
          hub.contextForSurface(counterId).dataModel.get('/orders/a/note'),
          'for A',
        );
        await _mount(tester, hub);
        await edit(tester, value: 'revised');
        await tester.pumpWidget(const SizedBox());
        client.onRetract(channelOf(counterId));
        client.scope = TestScope('third');
        client.onMessage(_create(components, data: data));
        expect(hub.canRestore(counterId), isFalse);
        expect(hub.skippedDrafts(counterId), ['/orders/a/note']);
      },
    );
  }

  for (final example in (fixture['cases'] as List).cast<Json>()) {
    testWidgets('nested ${example['name']}', (tester) async {
      final input = fixture['edit'] as Json;
      final click = fixture['click'] as Json;
      expect(component(input['id'])['component'], 'TextField');
      expect(component(click['id'])['component'], 'Button');
      await mount(tester);
      await edit(tester, index: input['index'], value: input['value']);
      expect(displayed(tester), input['value']);
      update(example['server']['path'], example['server']['value']);
      await tester.pumpAndSettle();
      expect(displayed(tester), example['display']);
      await save(tester, index: click['index']);
      expect(saved(), example['context']);
    });
  }

  for (final change in [
    'same',
    'different',
    'duplicate',
    'missing',
    'null',
    'confirmed',
  ]) {
    testWidgets('reconnect outer row with $change', (tester) async {
      final array = ['different', 'duplicate', 'confirmed'].contains(change);
      void rows(bool fresh) {
        data['orders'] = array
            ? [
                for (final name
                    in fresh && change != 'confirmed' ? ['B', 'A'] : ['A', 'B'])
                  {
                    'id': change == 'different' && name == 'B' ? 8 : 7,
                    'name': fresh && change == 'confirmed' && name == 'A'
                        ? 'new'
                        : name,
                  },
              ]
            : {
                if (!fresh || change != 'missing')
                  'a': change == 'null' ? null : {'name': 'A'},
                if (fresh && change == 'missing') 'b': {'name': 'A'},
              };
      }

      component('save')['action']['event']['context'] = {
        'input': {'@path': '/selection'},
      };
      rows(false);
      await mount(tester);
      await edit(tester);
      if (change == 'confirmed') update('/orders/0/name', 'new');
      await tester.pumpWidget(const SizedBox());
      client.onRetract(channelOf(counterId));
      client.scope = TestScope('second');
      rows(true);
      final create = _create(components);
      create['createSurface'].remove('dataModel');
      client.onMessage(create);
      expect(hub.awaitingDraftData(counterId), isTrue);
      update('/', data);
      final restore = ['same', 'null', 'confirmed'].contains(change);
      expect(hub.canRestore(counterId), restore);
      expect(hub.skippedDrafts(counterId), restore ? isEmpty : ['/selection']);
      hub.reviewInput(counterId, restore: restore);
      await _mount(tester, hub);
      await save(tester);
      expect(saved()['input'], restore ? 'for A' : 'original');
      if (restore) {
        if (array) {
          update('/orders/0/id', 8);
        } else {
          update('/orders/a', {'name': 'replacement'});
        }
        await tester.pumpAndSettle();
        expect(displayed(tester), 'original');
      }
    });
  }

  for (final change in ['hide', 'replace', 'rebind', 'reedit']) {
    testWidgets('outer template while hidden: $change', (tester) async {
      data['other'] = [
        {'id': 'C'},
      ];
      await mount(tester);
      await edit(tester);
      replace({
        'id': 'root',
        'component': 'Column',
        'children': ['field', 'save'],
      });
      await tester.pumpAndSettle();
      expect(displayed(tester), 'for A');
      if (change == 'reedit') await edit(tester, value: 'standalone');
      if (change == 'replace' || change == 'reedit') {
        update('/orders/0/id', 'B');
      }
      if (change == 'rebind') component('root')['children']['path'] = '/other';
      replace(component('root'));
      await tester.pumpAndSettle();
      final expected = switch (change) {
        'hide' => 'for A',
        'reedit' => 'standalone',
        _ => 'original',
      };
      expect(displayed(tester), expected);
      await save(tester);
      expect(saved()['input'], expected);
    });
  }

  for (final input in [
    {'@path': '/selection'},
    {
      '@call': 'formatString',
      'args': {'value': r'${/selection}'},
    },
    {
      '@call': 'formatString',
      'args': {'value': r'${formatString(value: /pattern)}'},
    },
  ]) {
    testWidgets('another outer row cannot submit $input', (tester) async {
      data['orders'].add({'id': 'B'});
      data['pattern'] = r'${/selection}';
      component('save')['action']['event']['context'] = {'input': input};
      await mount(tester);
      await edit(tester);
      await save(tester, index: 1);
      expect(client.scope!.actions, isEmpty);
      await edit(tester, index: 1, value: 'for B');
      await save(tester);
      expect(client.scope!.actions, isEmpty);
      await save(tester, index: 1);
      expect(saved()['input'], 'for B');
    });
  }

  for (final delete in [true, false]) {
    testWidgets(
      'local-only row edits follow the projected row (delete=$delete)',
      (tester) async {
        data['orders'] = [];
        component('root')['id'] = 'orders';
        component('orders')['children']['componentId'] = 'field';
        component('save')['action']['event']['context'] = {
          'input': {'@path': '/selection'},
        };
        components.addAll([
          {
            'id': 'root',
            'component': 'Column',
            'children': ['name', 'orders', 'save'],
          },
          {
            'id': 'name',
            'component': 'TextField',
            'label': 'Name',
            'value': {'@path': '/orders/0/name'},
          },
        ]);
        await mount(tester);
        await edit(tester, value: 'A');
        await edit(tester, index: 1);
        if (delete) {
          update('/orders/0/name', null);
        } else {
          update('/orders/0/score', 1);
        }
        await tester.pumpAndSettle();
        expect(find.byType(modern.TextField), findsNWidgets(delete ? 1 : 2));
        await save(tester);
        expect(saved()['input'], delete ? 'original' : 'for A');
      },
    );
  }

  testWidgets('an equivalent tilde path permanently confirms an edit', (
    tester,
  ) async {
    data.addAll({'a~': 'old', 'b': 'other'});
    component('root')
      ..remove('children')
      ..addAll({
        'component': 'Column',
        'children': ['field', 'other', 'save'],
      });
    component('field')['value'] = {'@path': '/a~0'};
    components.add({
      ...component('field'),
      'id': 'other',
      'value': {'@path': '/b'},
    });
    component('save')['action']['event']['context'] = {
      'input': {'@path': '/a~0'},
    };
    await mount(tester);
    await edit(tester);
    await edit(tester, index: 1, value: 'second');
    update('/a~', 'server');
    await tester.pumpAndSettle();
    update('/b', 'confirmed');
    await tester.pumpAndSettle();
    await save(tester);
    expect(saved()['input'], 'server');
  });

  testWidgets('a numeric field can be submitted only when complete', (
    tester,
  ) async {
    control('2', {'variant': 'number'});
    await mount(tester);
    for (final value in ['-', '1.', '-.']) {
      await edit(tester, value: value);
      expect(displayed(tester), value);
      await onlyCancel(tester);
    }
    await edit(tester, value: '-.5');
    await save(tester);
    expect(saved()['input'], '-.5');
  });

  final timePicker = find.byType(modern.TimePickerDialog);
  Future<void> openTimePicker(WidgetTester tester, {String? editValue}) async {
    data['selection'] = '11:00:45Z';
    component('field').addAll({
      'component': 'DateTimeInput',
      'enableDate': false,
      'enableTime': true,
    });
    await mount(tester);
    if (editValue != null) await edit(tester, value: editValue);
    await tester.tap(find.byIcon(modern.Icons.access_time).first);
    await tester.pumpAndSettle();
    expect(timePicker, findsOneWidget);
  }

  Future<void> confirmTimeAndSave(WidgetTester tester) async {
    await tester.pumpAndSettle();
    if (timePicker.evaluate().isNotEmpty) {
      Navigator.of(tester.element(timePicker))
          .pop(const modern.TimeOfDay(hour: 12, minute: 5));
      await tester.pumpAndSettle();
    }
    await save(tester);
  }

  testWidgets(
    'a picker expires when a map template switches away and back before paint',
    (tester) async {
      for (final key in ['orders', 'other']) {
        data[key] = {
          'a': {'id': 'A'},
        };
      }
      component('save')['action']['event']['context']['order'] = {
        '@path': '/orders/a/id',
      };
      await openTimePicker(tester);
      for (final path in ['/other', '/orders']) {
        component('root')['children']['path'] = path;
        replace(component('root'));
      }
      await confirmTimeAndSave(tester);
      expect(saved()['input'], '11:00:45Z');
    },
  );

  for (final path in ['/id', '/', '/other']) {
    testWidgets('a picker watches the confirmed root ID (update $path)', (
      tester,
    ) async {
      data['id'] = 'A';
      component('root').addAll({
        'component': 'Column',
        'children': ['identity', 'field', 'save'],
      });
      components.add({
        'id': 'identity',
        'component': 'TextField',
        'label': 'ID',
        'value': {'@path': '/id'},
      });
      component('save')['action']['event']['context'] = {
        'input': {'@path': '/selection'},
        'id': {'@path': '/id'},
      };
      await openTimePicker(tester, editValue: 'B');
      update(path, path == '/' ? {...data, 'id': 'B'} : 'B');
      await confirmTimeAndSave(tester);
      expect(saved()['id'], 'B');
      expect(saved()['input'], path == '/other' ? '12:05:45Z' : '11:00:45Z');
    });
  }

  for (final rollback in [true, false]) {
    testWidgets(
      'a picker follows a scalar row edited from another list (rollback=$rollback)',
      (tester) async {
        data['options'] = ['Red'];
        component('root')['id'] = 'orders';
        component('orders')['children']['componentId'] = 'choice';
        components.addAll([
          {
            'id': 'root',
            'component': 'Column',
            'children': ['orders', 'inner'],
          },
          {
            'id': 'choice',
            'component': 'TextField',
            'label': 'Choice',
            'value': {'@path': '/options/0'},
          },
        ]);
        component('save')['action']['event']['context'] = {
          'input': {'@path': '/selection'},
        };
        await openTimePicker(tester, editValue: 'Blue');
        final model = hub.contextForSurface(counterId).dataModel;
        expect(model.get('/options/0'), 'Blue');
        update(
          rollback ? '/orders/0/id' : '/orders/0/progress',
          rollback ? 'B' : 1,
        );
        await confirmTimeAndSave(tester);
        expect(model.get('/options/0'), rollback ? 'Red' : 'Blue');
        expect(saved()['input'], rollback ? '11:00:45Z' : '12:05:45Z');
      },
    );
  }

  testWidgets('redirecting a list clears edits on the reattached model', (
    tester,
  ) async {
    data['other'] = [
      {'id': 'B'},
    ];
    Json column(String id, String child) => {
      'id': id,
      'component': 'Column',
      'children': [child],
    };
    component('root')['children']['componentId'] = 'a';
    components.addAll([column('a', 'b'), column('b', 'row')]);
    component('save')['action']['event']['context'] = {
      'order': {'@path': 'id'},
      'input': {'@path': '/selection'},
    };
    await mount(tester);
    await edit(tester);
    final old = hub.contextForSurface(counterId);
    client.onMessage({
      'version': '1.0',
      'updateComponents': {
        'surfaceId': counterId,
        'components': [
          {
            ...component('root'),
            'children': {'componentId': 'b', 'path': '/other'},
          },
          column('b', 'a'),
          column('a', 'row'),
        ],
      },
    });
    await tester.pumpAndSettle();
    expect(hub.contextForSurface(counterId), isNot(same(old)));
    await tester.pumpWidget(const SizedBox());
    await _mount(tester, hub);
    await save(tester);
    expect(saved(), {'order': 'B', 'input': 'original'});
  });

  for (final scenario in [
    'hidden',
    'restore',
    'picker last',
    'changed options',
  ]) {
    testWidgets('local picker replaces an outer row ($scenario)', (
      tester,
    ) async {
      final hidden = scenario == 'hidden';
      data['orders'] = ['A'];
      component('root')['id'] = 'orders';
      final root = {
        'id': 'root',
        'component': 'Column',
        'children': ['picker', 'orders'],
      };
      components.addAll([
        root,
        {
          'id': 'picker',
          'component': 'ChoicePicker',
          'variant': 'multipleSelection',
          'value': {'@path': '/orders'},
          'options': [
            for (final name in ['A', 'B', 'C']) {'label': name, 'value': name},
          ],
        },
      ]);
      component('save')['action']['event']['context']['order'] = {
        '@path': '/orders/0',
      };
      await mount(tester);
      await edit(tester);
      if (hidden) {
        replace({
          ...root,
          'children': ['picker'],
        });
        await tester.pumpAndSettle();
      }
      await tester.tap(find.text('B'));
      await tester.pumpAndSettle();
      final model = hub.contextForSurface(counterId).dataModel;
      expect(model.get('/orders'), ['A', 'B']);
      expect(model.get('/selection'), 'for A');
      await tester.tap(find.text('A'));
      await tester.pumpAndSettle();
      if (hidden) {
        replace(root);
        await tester.pumpAndSettle();
      }
      expect(displayed(tester), 'original');
      await save(tester);
      expect(saved(), {'order': 'B', 'option': 'Red', 'input': 'original'});
      if (hidden) return;
      await edit(tester, value: 'for B');
      if (scenario == 'picker last') {
        await tester.tap(find.text('C'));
        await tester.pumpAndSettle();
        expect(model.get('/orders'), ['B', 'C']);
        expect(model.get('/selection'), 'for B');
      }
      await tester.pumpWidget(const SizedBox());
      client.onRetract(channelOf(counterId));
      client.scope = TestScope('second');
      final restore = scenario != 'changed options';
      if (!restore) component('picker')['options'][1]['label'] = 'Changed';
      client.onMessage(_create(components, data: data));
      expect(hub.canRestore(counterId), restore);
      expect(
        hub.skippedDrafts(counterId),
        restore ? isEmpty : ['/orders', '/selection'],
      );
      hub.reviewInput(counterId, restore: restore);
      await _mount(tester, hub);
      await save(tester);
      expect(saved()['order'], restore ? 'B' : 'A');
      expect(saved()['input'], restore ? 'for B' : 'original');
      if (scenario == 'picker last') {
        await tester.tap(find.text('B'));
        await tester.pumpAndSettle();
        expect(displayed(tester), 'original');
        client.scope!.actions.clear();
        await save(tester);
        expect(saved()['order'], 'C');
        expect(saved()['input'], 'original');
      }
    });
  }

  for (final (change, accepted) in [
    ('new ID', false),
    ('same ID', false),
    ('round trip', false),
    ('other row', true),
    ('same record', true),
    ('anonymous duplicate', false),
    ('anonymous round trip', false),
    ('anonymous sibling', true),
    ('anonymous progress', true),
  ]) {
    testWidgets('a picker open in a nested row checks its owner ($change)', (
      tester,
    ) async {
      final anonymous = change.startsWith('anonymous');
      data['orders'] = [
        {'name': 'A', if (!anonymous) 'id': 7},
        {'name': 'B', if (!anonymous) 'id': change == 'same record' ? 8 : 7},
      ];
      if (anonymous) {
        component('save')['action']['event']['context']['order'] = {
          '@path': '/orders/0/name',
        };
      }
      await openTimePicker(tester);
      switch (change) {
        case 'new ID':
          update('/orders/0/id', 8);
        case 'same ID':
          update('/orders', [
            {'id': 7, 'name': 'B'},
            {'id': 7, 'name': 'A'},
          ]);
        case 'round trip':
          update('/orders/0/id', 8);
          update('/orders/0/id', 7);
        case 'other row':
          update('/orders/1/id', 8);
        case 'same record':
        case 'anonymous progress':
          update('/orders/0/progress', 1);
        case 'anonymous duplicate':
          update('/orders/1/name', 'A');
        case 'anonymous round trip':
          update('/orders/1/name', 'A');
          update('/orders/1/name', 'B');
        case 'anonymous sibling':
          update('/orders/1/name', 'C');
      }
      await confirmTimeAndSave(tester);
      expect(saved()['input'], accepted ? '12:05:45Z' : '11:00:45Z');
    });
  }

  for (final map in [true, false]) {
    testWidgets('save a collection of row-specific drafts (map=$map)', (
      tester,
    ) async {
      final rows = [
        for (final id in ['A', 'B']) {'id': id, 'note': 'before'},
      ];
      data['orders'] = map ? {'a': rows[0], 'b': rows[1]} : rows;
      component('root')['children']['componentId'] = 'row';
      component('field')['value'] = {'@path': 'note'};
      component('save')['action']['event']['context'] = {
        'input': {'@path': '/orders'},
      };
      await mount(tester);
      await edit(tester);
      await edit(tester, index: 1, value: 'for B');
      await save(tester);
      final expected = [
        for (final id in ['A', 'B']) {'id': id, 'note': 'for $id'},
      ];
      expect(
        saved()['input'],
        map ? {'a': expected[0], 'b': expected[1]} : expected,
      );
    });
  }

  for (final base in [
    r'/$local',
    r'/$local/order',
    '/inputs',
    '/inputs/order',
    '',
  ]) {
    testWidgets('record ID at $base', (tester) async {
      final record = {'id': 'A', 'note': 'before'};
      data = switch (base) {
        '' => record,
        r'/$local' => {r'$local': record},
        '/inputs' => {'inputs': record},
        '/inputs/order' => {
          'inputs': {'order': record},
        },
        _ => {
          r'$local': {'order': record},
        },
      };
      final path = {'@path': '$base/note'};
      component('root')['children'] = ['field', 'save'];
      component('field')['value'] = path;
      component('save')['action']['event']['context'] = {'input': path};
      await mount(tester);
      await edit(tester);
      update('$base/id', 'B');
      await tester.pumpAndSettle();
      await save(tester);
      final independent = base == r'/$local' || base == '/inputs';
      expect(saved()['input'], independent ? 'for A' : 'before');
    });
  }
}
