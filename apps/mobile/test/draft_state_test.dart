import 'dart:convert';
import 'dart:io';

import 'package:a2ui_core/a2ui_core.dart' as core;
import 'package:flutter_test/flutter_test.dart';
import 'package:omochi_mobile/src/draft_state.dart';
import 'package:omochi_mobile/src/models.dart';
import 'package:omochi_mobile/src/surface_update.dart';

void main() {
  final examples = jsonDecode(
    File('../../spec/fixtures/a2ui-v1/draft-state.json').readAsStringSync(),
  ) as List;
  const source = (
    base: '/',
    component: 'input',
    options: null,
    eligible: false,
  );
  test(
    'sparse row retains only the external edit made after a standalone write',
    () {
      final live = core.DataModel({
        'groups': [],
        'selection': 'original',
        'other': 'original2',
      });
      addTearDown(live.dispose);
      var state = DraftState(live.get('/'));
      void edit(String path, Object value, {bool owned = false}) {
        final result = state.edit(
          live,
          path,
          value,
          source,
          owners: owned
              ? [(template: 'list', collection: '/groups', row: '/groups/0')]
              : [],
        );
        live.set('/', result.data);
        state = result.state;
      }

      edit('/groups/1/name', 'later');
      edit('/selection', 'memo1', owned: true);
      edit('/groups/0/note', 'standalone');
      edit('/other', 'memo2', owned: true);
      final next = state.server(live, {'path': '/groups/0/name', 'value': 'A'});
      expect(next.data['selection'], 'original');
      expect(next.data['other'], 'memo2');
    },
  );

  for (final (local, name, expected) in [
    (true, 'A', 'original'),
    (true, 'D', 'draft'),
    (false, 'C', 'original'),
    (false, 'D', 'draft'),
  ]) {
    test('compare projected siblings ($local, $name)', () {
      final live = core.DataModel({
        'groups': [
          {'name': 'A'},
          {'name': 'B'},
        ],
        'selection': 'original',
      });
      addTearDown(live.dispose);
      var state = DraftState(live.get('/'));
      if (!local) {
        final old = state.edit(live, '/groups/0/name', 'C', source);
        state = old.state;
        live.set('/', old.data);
      }
      final draft = state.edit(
        live,
        '/selection',
        'draft',
        source,
        owners: [(template: 'groups', collection: '/groups', row: '/groups/0')],
      );
      live.set('/', draft.data);
      final plan = local
          ? draft.state.edit(live, '/groups/1/name', name, source)
          : draft.state.server(live, {'path': '/groups/1/name', 'value': name});
      expect(plan.data['selection'], expected);
    });
  }

  test(
    'a temporary ID from another row hides the old draft until rollback',
    () {
      final live = core.DataModel({
        'groups': [
          {'id': 'A', 'name': 'initial'},
        ],
        'orders': [
          {'id': 'X'},
        ],
        'selection': 'original',
      });
      addTearDown(live.dispose);
      const groups = [
        (template: 'groups', collection: '/groups', row: '/groups/0'),
      ];
      const orders = [
        (template: 'orders', collection: '/orders', row: '/orders/0'),
      ];
      final original = DraftState(live.get('/'))
          .edit(live, '/selection', 'for A', source, owners: groups);
      live.set('/', original.data);
      final name = original.state.edit(
        live,
        '/groups/0/name',
        'standalone',
        source,
      );
      live.set('/', name.data);
      final changed = name.state.edit(
        live,
        '/groups/0/id',
        'B',
        source,
        owners: orders,
      );
      expect(changed.data['groups'], [
        {'id': 'B', 'name': 'initial'},
      ]);
      expect(changed.data['selection'], 'original');
      expect(changed.state.canRead(orders, '/selection'), isTrue);
      live.set('/', changed.data);
      final progress = changed.state.server(live, {
        'path': '/progress',
        'value': 1,
      });
      expect(progress.data['selection'], 'original');
      live.set('/', progress.data);
      final restored = progress.state.server(live, {
        'path': '/orders/0/id',
        'value': 'Y',
      });
      expect(restored.data['groups'], [
        {'id': 'A', 'name': 'standalone'},
      ]);
      expect(restored.data['selection'], 'for A');
    },
  );

  test('an inactive identity provider hides its dependent draft', () {
    final live = core.DataModel({
      'groups': [
        {'id': 'A'},
      ],
      'orders': [
        {'id': 'X'},
      ],
      'boxes': [
        {'id': 'Q'},
      ],
      'selection': 'original',
      'selectionBefore': 'original',
    });
    addTearDown(live.dispose);
    var state = DraftState(live.get('/'));
    void edit(String path, String value, String collection) {
      final plan = state.edit(
        live,
        path,
        value,
        source,
        owners: [
          (
            template: collection,
            collection: '/$collection',
            row: '/$collection/0',
          ),
        ],
      );
      live.set('/', plan.data);
      state = plan.state;
    }

    edit('/selectionBefore', 'for A', 'groups');
    edit('/groups/0/id', 'B', 'orders');
    expect(live.get('/selectionBefore'), 'original');
    edit('/selection', 'for B', 'groups');
    edit('/orders/0/id', 'Y', 'boxes');
    expect(live.get('/groups/0/id'), 'A');
    expect(live.get('/selectionBefore'), 'for A');
    expect(live.get('/selection'), 'original');
    edit('/orders/0/id', 'X', 'boxes');
    expect(live.get('/groups/0/id'), 'B');
    expect(live.get('/selection'), 'for B');
  });

  for (final mode in ['self', 'self-null', 'vacant', 'collection']) {
    test('displayed row ownership across a temporary ID ($mode)', () {
      final self = mode.startsWith('self');
      final initial = mode == 'self-null' ? null : 'Red';
      final vacant = mode == 'vacant';
      final live = core.DataModel({
        'groups': [
          {
            'id': 'A',
            'choices': [initial],
          },
        ],
        'flags': [
          {'id': 'X'},
        ],
        'choices': vacant ? [null] : {'0': 'A', 'id': 'X'},
        'selection': 'original',
      });
      addTearDown(live.dispose);
      var state = DraftState(live.get('/'));
      void write(String path, Object value, String parent) {
        final plan = state.edit(
          live,
          path,
          value,
          source,
          owners: [(template: parent, collection: parent, row: '$parent/0')],
        );
        live.set('/', plan.data);
        state = plan.state;
      }

      if (self) {
        write('/groups/0/choices/0', 'Blue', '/groups/0/choices');
      } else if (vacant) {
        write('/choices/0/name', 'Blue', '/groups');
      } else {
        write('/choices', ['A'], '/groups');
        write('/selection', 'draft', '/choices');
      }
      write('/groups/0/id', 'B', '/flags');
      expect(live.get('/selection'), 'original');
      if (self) expect(live.get('/groups/0/choices/0'), initial);
      if (vacant) write('/selection', 'draft', '/choices');
      write('/groups/0/id', 'A', '/flags');
      expect(live.get('/selection'), 'original');
      if (self) expect(live.get('/groups/0/choices/0'), 'Blue');
      if (vacant) expect(live.get('/choices/0/name'), 'Blue');
    });
  }
  for (final duplicated in [false, true]) {
    test('an overlay cannot hide a confirmed collision ($duplicated)', () {
      final live = core.DataModel({
        'groups': [
          {'name': 'A'},
          {'name': 'B'},
        ],
        'memo': 'initial',
      });
      addTearDown(live.dispose);
      final first = DraftState(live.get('/')).edit(
        live,
        '/groups/0/name',
        'C',
        source,
        owners: [(template: 'groups', collection: '/groups', row: '/groups/0')],
      );
      live.set('/', first.data);
      final memo = first.state.edit(live, '/memo', 'draft', source);
      live.set('/', memo.data);
      final display = memo.state.displayedRows(live, memo.state.changes.keys);
      final next = DraftState({
        'groups': [
          {'name': 'A'},
          {'name': duplicated ? 'A' : 'D'},
        ],
        'memo': 'initial',
      });
      final result = next.restore(memo.state.changes, displayedRows: display);
      expect(result.data['groups'][0]['name'], duplicated ? 'A' : 'C');
      expect(result.data['memo'], 'draft');
    });
  }
  test('scalar ownership follows the displayed choice in both directions', () {
    final live = core.DataModel({
      'groups': [
        {'id': 'A'},
      ],
      'flags': [
        {'id': 'X'},
      ],
      'choices': ['Red'],
      'selection': 'original',
    });
    addTearDown(live.dispose);
    var state = DraftState(live.get('/'));
    void write(String path, String value, String list) {
      final plan = state.edit(
        live,
        path,
        value,
        source,
        owners: [(template: list, collection: '/$list', row: '/$list/0')],
      );
      live.set('/', plan.data);
      state = plan.state;
    }

    write('/choices/0', 'Blue', 'groups');
    write('/selection', 'for Blue', 'choices');
    write('/groups/0/id', 'B', 'flags');
    expect(live.get('/choices/0'), 'Red');
    expect(live.get('/selection'), 'original');
    write('/selection', 'for Red', 'choices');
    final restored = state.components(live, [
      {
        'id': 'flags',
        'children': {'path': '/boxes', 'componentId': 'field'},
      },
    ])!;
    expect(restored.data['choices'], ['Blue']);
    expect(restored.data['selection'], 'original');
  });

  test('matching first named ID releases its dependency', () {
    final live = core.DataModel({
      'items': {'A': null},
      'selection': 'original',
    });
    addTearDown(live.dispose);
    const owners = [(template: 'items', collection: '/items', row: '/items/A')];
    final id = DraftState(live.get('/'))
        .edit(live, '/items/A/id', 'X', source, owners: owners);
    live.set('/', id.data);
    final memo = id.state.edit(
      live,
      '/selection',
      'memo',
      source,
      owners: owners,
    );
    live.set('/', memo.data);
    final plan = memo.state.server(live, {'path': '/items/A/id', 'value': 'X'});
    expect(plan.data['selection'], 'memo');
    expect(plan.state.changes['/selection']!.dependencies, isEmpty);
    live.set('/', plan.data);
    final repeated = plan.state.server(live, {
      'path': '/items/A/id',
      'value': 'X',
    });
    expect(repeated.data['selection'], 'memo');
  });

  test('stop sibling capture when the comparison budget is exhausted', () {
    final live = core.DataModel({
      'groups': ['A', 'x' * DraftState.maxSize, 'B', 'C'],
      'selection': 'original',
    });
    addTearDown(live.dispose);
    final state = DraftState(live.get('/'));
    final plan = state.edit(
      live,
      '/selection',
      'draft',
      source,
      owners: [(template: 'groups', collection: '/groups', row: '/groups/0')],
    );
    final display = plan.state.displayedRows(live, ['/selection']);
    expect(display.keys, ['/groups/0']);
    expect(display['/groups/0']!.displayed, 'A');
    expect(
      state
          .restore(plan.state.changes, displayedRows: display)
          .data['selection'],
      'draft',
    );
  });

  for (final collision in [false, true]) {
    test(
      'compare siblings changed on the server during disconnect ($collision)',
      () {
        final live = core.DataModel({
          'groups': [
            {'name': 'C'},
            {'name': 'A'},
          ],
          'selection': 'original',
        });
        addTearDown(live.dispose);
        final plan = DraftState(live.get('/')).edit(
          live,
          '/selection',
          'draft',
          source,
          owners: [
            (template: 'groups', collection: '/groups', row: '/groups/1'),
          ],
        );
        live.set('/', plan.data);
        final display = plan.state.displayedRows(live, ['/selection']);
        final next = DraftState({
          'groups': [
            {'name': collision ? 'A' : 'D'},
            {'name': 'A'},
          ],
          'selection': 'original',
        });
        final restored = next.restore(
          plan.state.changes,
          displayedRows: display,
        );
        expect(restored.data['selection'], collision ? 'original' : 'draft');
      },
    );
  }

  for (final vacant in [true, false]) {
    test('partial restore compares the previous display (vacant: $vacant)', () {
      final live = core.DataModel({
        'groups': vacant
            ? [null]
            : [
                {'name': 'A'},
                {'name': 'A'},
              ],
        'selection': 'original',
        'memo': 'before',
      });
      addTearDown(live.dispose);
      final state = DraftState(live.get('/'));
      final first = state.edit(live, '/groups/0/name', 'C', source);
      live.set('/', first.data);
      final selection = first.state.edit(
        live,
        '/selection',
        'draft',
        source,
        owners: [
          (
            template: 'groups',
            collection: '/groups',
            row: vacant ? '/groups/0' : '/groups/1',
          ),
        ],
      );
      live.set('/', selection.data);
      final memo = selection.state.edit(live, '/memo', 'after', source);
      final result = state.restore(
        Map.of(memo.state.changes)..remove('/groups/0/name'),
        displayedRows: memo.state.displayedRows(live, ['/selection', '/memo']),
      );
      expect(result.data['selection'], 'original');
      expect(result.data['memo'], 'after');
    });
  }
  for (final trigger in ['server', 'local', 'rebind']) {
    test(
      'revoking a draft checks projected siblings outside the write path ($trigger)',
      () {
        final live = core.DataModel({
          'groups': [
            {'name': 'A'},
            {'name': 'B'},
          ],
          'flags': [
            {'id': 'X'},
          ],
          'boxes': [{}],
          'selection': 'original',
        });
        addTearDown(live.dispose);
        final initial = DraftState(live.get('/')).edit(
          live,
          '/groups/0/name',
          'C',
          source,
          owners: [(template: 'flags', collection: '/flags', row: '/flags/0')],
        );
        live.set('/', initial.data);
        final sibling = initial.state.edit(live, '/groups/1/name', 'A', source);
        live.set('/', sibling.data);
        final external = sibling.state.edit(
          live,
          '/selection',
          'draft',
          source,
          owners: [
            (template: 'groups', collection: '/groups', row: '/groups/1'),
          ],
        );
        live.set('/', external.data);
        final plan = trigger == 'rebind'
            ? external.state.components(live, [
                {
                  'id': 'flags',
                  'children': {'path': '/boxes', 'componentId': 'first'},
                },
              ])!
            : trigger == 'local'
            ? external.state.edit(
                live,
                '/flags/0/id',
                'Y',
                source,
                owners: [
                  (template: 'boxes', collection: '/boxes', row: '/boxes/0'),
                ],
              )
            : external.state.server(live, {
                'path': '/flags/0/id',
                'value': 'Y',
              });
        expect(plan.data['selection'], 'original');
      },
    );
  }

  for (final wasMap in [false, true]) {
    test('a sibling becomes identical after hiding a list (map: $wasMap)', () {
      final live = core.DataModel({
        'items': [
          {'id': 'common', 'ja': 'A'},
          {'id': 'common', 'ja': 'B'},
        ],
      });
      addTearDown(live.dispose);
      final edit = DraftState(live.get('/')).edit(
        live,
        '/items/0/ja',
        'draft',
        source,
        collections: {
          if (wasMap) ...['/items/0', '/items/1'],
        },
      );
      live.set('/', edit.data);
      final newRecord = edit.state.edit(live, '/items/1/n', 'memo', source);
      live.set('/', newRecord.data);
      final plan = newRecord.state.server(live, {
        'path': '/items/1/ja',
        'value': 'A',
      });
      expect(plan.state.changes.containsKey('/items/0/ja'), !wasMap);
      expect(plan.state.changes['/items/1/n']?.value, 'memo');
    });
  }

  for (final (initial, key, external) in [
    ([null], '0', 'original'),
    ([<String, Object?>{}], '0', 'memo'),
    ({'A': null}, 'A', 'memo'),
  ]) {
    test('a local child write protects only the current owner ($initial)', () {
      final live = core.DataModel({'groups': initial, 'selection': 'original'});
      addTearDown(live.dispose);
      final row = '/groups/$key';
      final owners = [(template: 'rows', collection: '/groups', row: row)];
      final owned = DraftState(live.get('/'))
          .edit(live, '/selection', 'memo', source, owners: owners);
      live.set('/', owned.data);
      final note = owned.state.edit(
        live,
        '$row/note',
        'added',
        source,
        owners: owners,
      );
      live.set('/', note.data);
      expect(live.get('/selection'), external);
      expect(live.get('$row/note'), 'added');
      expect(
        note.invalidated.filledRows,
        external == 'original' ? {row} : isEmpty,
      );
    });
  }

  test('retiring a watcher does not interrupt the remaining callbacks', () {
    final live = core.DataModel({});
    addTearDown(live.dispose);
    var calls = 0;
    late final void Function() stop;
    stop = watchDraftVersion(live, {}, {}, (_, _) => stop());
    addTearDown(watchDraftVersion(live, {}, {}, (_, _) => calls++));
    advanceDraftVersion(live);
    advanceDraftVersion(live);
    expect(calls, 2);
  });

  test('watchers without vacancies share the common invalidation paths', () {
    final live = core.DataModel({});
    addTearDown(live.dispose);
    final paths = {for (var i = 0; i < 10000; i++) '/items/$i'};
    final changes = DraftInvalidation.patch(
      paths,
      null,
      filledRows: {'/groups/0'},
    );
    final seen = <Set<String>>[];
    for (var i = 0; i < 2; i++) {
      addTearDown(
        watchDraftVersion(live, {}, {}, (paths, _) => seen.add(paths)),
      );
    }
    addTearDown(
      watchDraftVersion(live, {}, {'/groups/0'}, (paths, _) => seen.add(paths)),
    );
    advanceDraftVersion(live, invalidated: changes);
    expect(seen, hasLength(3));
    expect(seen[0], same(paths));
    expect(seen[1], same(paths));
    expect(seen[2], contains('/groups/0'));
  });

  for (final sparse in [false, true]) {
    test(
      'a child write filling a null row discards only its owned draft ($sparse)',
      () {
        final live = core.DataModel({
          'groups': sparse ? [] : [null],
          'selection': 'original',
          'memo': 'initial',
        });
        addTearDown(live.dispose);
        var state = DraftState(live.get('/'));
        if (sparse) {
          final later = state.edit(live, '/groups/1/name', 'later', source);
          live.set('/', later.data);
          state = later.state;
        }
        final unrelated = state.edit(live, '/memo', 'pending', source);
        live.set('/', unrelated.data);
        final owned = unrelated.state.edit(
          live,
          '/selection',
          'for null row',
          source,
          owners: [(template: 'rows', collection: '/groups', row: '/groups/0')],
        );
        live.set('/', owned.data);
        final relative = owned.state.edit(
          live,
          '/groups/0/note',
          'local note',
          source,
        );
        live.set('/', relative.data);
        final plan = relative.state.server(live, {
          'path': '/groups/0/n',
          'value': 1,
        });
        expect(plan.data['selection'], 'original');
        expect(plan.data['memo'], 'pending');
        expect(plan.data['groups'], [
          {'note': 'local note', 'n': 1},
          if (sparse) {'name': 'later'},
        ]);
      },
    );
  }

  for (final local in [true, false]) {
    test(
      'child confirmation updates registered and rule owners (local: $local)',
      () {
        final confirmed = core.DataModel({
          'groups': [null],
        });
        addTearDown(confirmed.dispose);
        var state = DraftState(confirmed.get('/'));
        if (local) {
          final edit = state.edit(confirmed, '/groups/0/name', 'local', source);
          confirmed.set('/', edit.data);
          state = edit.state;
        }
        final plan = state.server(
          confirmed,
          {'path': '/groups/0/n', 'value': 1},
          templateRows: ['/groups/0'],
        );
        expect(plan.invalidated.retiredRows!.contains('/groups/0'), !local);
        expect(plan.invalidated.forMaps({}).contains('/groups/0'), !local);
        if (local) {
          expect(plan.data['groups'], [
            {'name': 'local', 'n': 1},
          ]);
        }
      },
    );
  }

  test('a child update preserves an owner in a locally created array', () {
    final live = core.DataModel({});
    addTearDown(live.dispose);
    final draft = DraftState(live.get('/'))
        .edit(live, '/groups/0/name', 'created', source);
    live.set('/', draft.data);
    final plan = draft.state.server(
      live,
      {'path': '/groups/0/n', 'value': 1},
      templateRows: ['/groups/0'],
    );
    expect(plan.invalidated.retiredRows, isEmpty);
    expect(plan.data['groups'], [
      {'name': 'created', 'n': 1},
    ]);
  });

  test('adding a map does not detach edits from a temporary ID', () {
    final live = core.DataModel({
      'labels': {'id': 'A', 'name': 'A', 'ja': 'a'},
    });
    var state = DraftState(live.get('/'));
    void edit(String key, String value, {bool mapped = false}) {
      final plan = state.edit(
        live,
        '/labels/$key',
        value,
        source,
        collections: {if (mapped) '/labels'},
      );
      live.set('/', plan.data);
      state = plan.state;
    }

    edit('id', 'B');
    edit('name', 'for B');
    edit('ja', 'draft', mapped: true);
    edit('id', 'C', mapped: true);
    expect(live.get('/labels'), {'id': 'C', 'name': 'A', 'ja': 'draft'});
  });

  test('a former map and a new record use their own id semantics', () {
    final live = core.DataModel({
      'labels': {'id': 'A', 'ja': '氏名', 'es': 'Nombre'},
    });
    final first = DraftState(live.get('/'))
        .edit(live, '/labels/ja', '名前', source, collections: {'/labels'});
    live.set('/', first.data);
    final second = first.state.edit(live, '/labels/es', 'nuevo', source);
    live.set('/', second.data);
    final plan = second.state.server(live, {
      'path': '/labels/id',
      'value': 'B',
    });
    expect(plan.data['labels'], {'id': 'B', 'ja': '名前', 'es': 'Nombre'});
  });

  test(
    'rolling back an edited collection also releases its dependent inputs',
    () {
      final live = core.DataModel({
        'groups': [
          {'id': 'A'},
        ],
        'choices': ['Red'],
        'selection': 'original',
      });
      var state = DraftState(live.get('/'));
      void edit(String collection, String path, Object value) {
        final plan = state.edit(
          live,
          path,
          value,
          source,
          owners: [
            (template: 'rows', collection: collection, row: '$collection/0'),
          ],
        );
        state = plan.state;
        live.set('/', plan.data);
      }

      edit('/groups', '/choices', ['Blue']);
      edit('/choices', '/selection', 'for Blue');
      final plan = state.server(live, {'path': '/groups/0/id', 'value': 'B'});
      expect(plan.data['choices'], ['Red']);
      expect(plan.data['selection'], 'original');
      expect(plan.state.changes, isEmpty);
    },
  );
  final delivery = jsonDecode(
    File('../../spec/fixtures/a2ui-v1/draft-delivery.json').readAsStringSync(),
  ) as Json;
  for (final (index, example)
      in (delivery['rows'] as List).cast<Json>().indexed) {
    final patches = example['patches'] as List?;
    if (patches == null) continue;
    test('SDK row order retains the draft after each message $index', () {
      final initial = {'rows': example['before']};
      final live = core.DataModel(initial);
      const path = '/rows/0/name';
      var plan = DraftState(initial).edit(live, path, 'Tea', source);
      live.set('/', plan.data);
      for (final patch in patches.cast<List>()) {
        plan = plan.state.server(live, {'path': patch[0], 'value': patch[1]});
        live.set('/', plan.data);
        expect(live.get(path), 'Tea');
        expect(plan.state.confirmed.hasPath(path), isFalse);
      }
      expect(plan.state.confirmed.get('/rows'), example['after']);
    });
  }

  for (final temporaryId in [false, true]) {
    test(
      'cancel a row edit with a surviving owner (temporary ID: $temporaryId)',
      () {
        const row = {'id': 'A', 'name': 'original'};
        final live = core.DataModel({
          'groups': [row],
          'selection': 'original',
          'note': '',
        });
        var state = DraftState(live.get('/'));
        void edit(String path, Object value, {bool inRow = false}) {
          final plan = state.edit(
            live,
            path,
            value,
            source,
            owners: [
              if (inRow)
                (template: 'list', collection: '/groups', row: '/groups/0'),
            ],
          );
          state = plan.state;
          live.set('/', plan.data);
        }

        final owner = {...row, if (temporaryId) 'id': 'B'};
        if (temporaryId) edit('/groups', [owner]);
        edit('/groups/0', {...owner, 'name': 'changed'});
        edit('/selection', 'edited', inRow: true);
        edit('/groups/0/name', 'original');
        expect(state.changes, isNot(contains('/groups/0')));
        expect(live.get('/selection'), 'edited');
        edit('/note', 'confirmed');
        final plan = state.server(live, {
          'path': '/note',
          'value': 'confirmed',
        });
        expect(plan.data['selection'], 'edited');
        live.set('/', plan.data);
        final rollback = plan.state.server(live, {
          'path': '/groups/0/id',
          'value': 'A',
        });
        expect(rollback.data['selection'], temporaryId ? 'original' : 'edited');
      },
    );
  }

  test('recompute missing owners until all remaining rows exist', () {
    final live = core.DataModel({
      'orders': [],
      'options': [],
      'selection': 'original',
    });
    var state = DraftState(live.get('/'));
    void edit(String path, String? collection) {
      final plan = state.edit(
        live,
        path,
        'edited',
        source,
        owners: [
          if (collection != null)
            (template: 'rows', collection: collection, row: '$collection/0'),
        ],
      );
      state = plan.state;
      live.set('/', plan.data);
    }

    edit('/orders/0/name', null);
    edit('/orders/0/note', null);
    edit('/options/0/title', '/orders');
    edit('/selection', '/options');
    final first = state.server(live, {'path': '/orders/0/name', 'value': null});
    expect(first.data['selection'], 'edited');
    live.set('/', first.data);
    final last = first.state.server(live, {
      'path': '/orders/0/note',
      'value': null,
    });
    expect(last.data, {'orders': [], 'options': [], 'selection': 'original'});
    expect(last.state.changes, isEmpty);
  });

  for (final localGap in [true, false]) {
    test('returning an occupied row to a null slot (local gap: $localGap)', () {
      final live = core.DataModel({
        'orders': [if (!localGap) null],
        'selection': 'base',
        'other': 'base',
      });
      var state = DraftState(live.get('/'));
      void edit(String path, String value, [int? row]) {
        final plan = state.edit(
          live,
          path,
          value,
          source,
          owners: [
            if (row != null)
              (template: 'rows', collection: '/orders', row: '/orders/$row'),
          ],
        );
        state = plan.state;
        live.set('/', plan.data);
      }

      edit('/orders/0/name', 'A');
      edit('/orders/1/name', 'B');
      edit('/selection', 'for A', 0);
      edit('/other', 'for B', 1);
      final plan = state.server(live, {
        'path': '/orders/0/name',
        'value': null,
      });
      expect(plan.data, {
        'orders': [
          null,
          {'name': 'B'},
        ],
        'selection': 'base',
        'other': 'for B',
      });
    });
  }

  for (final (target, value) in [
    ('/profile', ['old']),
    ('/profile/0', 'old'),
  ]) {
    test('an array edit at $target cannot block a server object', () {
      final live = core.DataModel({'note': 'base'});
      var state = DraftState(live.get('/'));
      for (final (key, input) in [
        ('/note', ['other']),
        (target, value),
      ]) {
        final plan = state.edit(live, key, input, source);
        state = plan.state;
        live.set('/', plan.data);
      }
      expect(
        () => state.server(live, {'path': '/note/0', 'value': 'bad'}),
        throwsFormatException,
      );
      final plan = state.server(live, {
        'path': '/profile/name',
        'value': 'Alice',
      });
      expect(plan.data, {
        'profile': {'name': 'Alice'},
        'note': ['other'],
      });
      expect(plan.state.changes.keys, ['/note']);
    });
  }

  test(
    'rolling back a long chain preserves sparse rows up to the last write',
    () {
      final state = DraftState({'orders': [], 'selection': 'original'});
      DraftChange edit(
        String? row, {
        String? requires,
        Object value = 'edited',
      }) => (
        value: value,
        source: source,
        owners: [
          if (row != null)
            (
              template: 'rows',
              collection: row.substring(0, row.lastIndexOf('/')),
              row: row,
            ),
        ],
        maps: const {},
        vacantRows: const {},
        dependencies: requires == null ? {} : {requires: requires},
        incomplete: false,
        size: 1,
      );
      final plan = state.restore({
        // Alternate child writes and direct dependencies on a picker.
        for (var i = 1; i <= 512; i++) ...{
          '/picker$i': edit('/n${i - 1}/0', value: ['A']),
          '/n$i/0/name': edit('/picker$i/0', requires: '/picker$i'),
        },
        '/orders/3/name': edit('/n512/0'),
        '/orders/2/name': edit(null),
        '/selection': edit('/orders/1'),
        '/gone': edit('/orders/3'),
      });
      expect(
        plan.state.changes.keys,
        unorderedEquals(['/orders/2/name', '/selection']),
      );
      expect(plan.data['orders'], [
        null,
        null,
        {'name': 'edited'},
      ]);
    },
  );

  test('equivalent row pointers retain restore eligibility', () {
    final model = core.DataModel();
    var state = DraftState(model.get('/'));
    for (final base in ['/items//0', '/items/0']) {
      final plan = state.edit(model, '/items/0/note', base, (
        base: base,
        component: 'note',
        options: null,
        eligible: true,
      ));
      state = plan.state;
      model.set('/', plan.data);
      expect(state.changes.values.single.source.base, '/items/0');
      expect(state.changes.values.single.source.eligible, isTrue);
    }
  });
  for (final example in examples.cast<Json>()) {
    test(example['name'] as String, () {
      var state = DraftState(example['initial']);
      final live = core.DataModel(example['initial']);
      var replay = example['initial'] as Json;
      for (final step in (example['steps'] as List).cast<Json>()) {
        final edit = step['edit'] as Json?;
        final server = step['server'] as Json?;
        if (server != null) replay = patchedModel(replay, server);
        final plan = edit != null
            ? state.edit(live, edit['path'] as String, edit['value'], source)
            : state.server(live, server!);
        live.set('/', plan.data);
        state = plan.state;
        expect(replay, step['confirmed']);
        expect(state.confirmed.get('/'), replay);
        expect(live.get('/'), step['display']);
        final path = example['inputPath'] as String? ?? '/';
        expect(live.hasPath(path), !step.containsKey('blocked'));
        if (step.containsKey('input')) expect(live.get(path), step['input']);
        if (step.containsKey('draftCount')) {
          expect(state.changes, hasLength(step['draftCount'] as int));
        }
        if (sameValue(step['display'], replay)) expect(state.changes, isEmpty);
      }
    });
  }
}
