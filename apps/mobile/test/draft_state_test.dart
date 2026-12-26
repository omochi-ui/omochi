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
        if (sameValue(step['display'], replay)) expect(state.changes, isEmpty);
      }
    });
  }
}
