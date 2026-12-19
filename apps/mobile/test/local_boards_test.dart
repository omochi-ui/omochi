import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:omochi_mobile/src/local_boards.dart';
import 'package:omochi_mobile/src/native/bridge.dart';
import 'package:omochi_mobile/src/remote/board_layout.dart';
import 'package:omochi_mobile/src/remote/board_models.dart';
import 'package:omochi_mobile/src/remote/boards_controller.dart';

import 'support/renderer_fixture.dart';

void main() {
  test(
    'device boards persist edits by Hub identity and reject stale revisions',
    () async {
      final root = await Directory.systemTemp.createTemp('device-boards-');
      addTearDown(() => root.delete(recursive: true));
      LocalBoards open() => LocalBoards('first', directory: root);
      final editor =
          BoardEditorController(open(), RemoteBoard.empty(), create: true)
            ..rename('Overview')
            ..addPanel(counterId);
      await Future<void>.delayed(const Duration(milliseconds: 1));
      editor.addPanel(noteId);
      final order = editor.panels.reversed.map((p) => p.snapshot()).toList();
      editor.applyLayout(packPanels(order));
      expect(await editor.save(), isTrue);
      editor.dispose();
      expect(await LocalBoards('another', directory: root).list(), isEmpty);
      final saved = (await open().list()).single;
      expect(saved.name, 'Overview');
      expect(readingOrder(saved.panels).map((p) => p.reference.id), [
        noteId,
        counterId,
      ]);
      final next = BoardEditorController(open(), saved);
      next.removePanel(next.panels.first);
      expect(await next.save(), isTrue);
      next.dispose();
      final edited = await open().get(saved.id!);
      expect(edited.panels.single.reference.id, noteId);
      expect(edited.revision, 2);
      await expectLater(open().delete(saved), throwsA(isA<BridgeException>()));
      await open().delete(edited);
      await expectLater(
        open().save(edited, create: false),
        throwsA(isA<BridgeException>()),
      );
      expect(await open().list(), isEmpty);
    },
  );
  test('concurrent board creates reread the stored list', () async {
    final root = await Directory.systemTemp.createTemp('device-boards-');
    addTearDown(() => root.delete(recursive: true));
    await Future.wait([
      for (final name in ['A', 'B'])
        LocalBoards(
          'id',
          directory: root,
        ).save(RemoteBoard(name: name, panels: []), create: true),
    ]);
    expect(
      (await LocalBoards('id', directory: root).list()).map((b) => b.name),
      ['A', 'B'],
    );
  });
}
